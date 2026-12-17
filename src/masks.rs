//! Local adjustment masks (brush & linear gradient) for SDR development.

use std::sync::Arc;

/// Maximum number of simultaneous mask layers supported by both CPU and GPU pipelines.
pub const MAX_MASKS: usize = 8;

/// Maximum edge length (in pixels) of a rasterized brush mask.
/// Keeps memory and GPU upload tiny while remaining visually indistinguishable for soft masks.
pub const MAX_BRUSH_MASK_EDGE: u32 = 1024;

/// Per-mask local offsets applied on top of global `SdrParams` before tone mapping.
#[derive(Clone, Debug, PartialEq)]
pub struct LocalAdjustments {
    /// Local exposure offset in EV (`-4.0 .. +4.0`).
    pub exposure_ev: f32,
    /// Local highlights offset (`-1.0 .. +1.0`).
    pub highlights: f32,
    /// Local shadows offset (`-1.0 .. +1.0`).
    pub shadows: f32,
    /// Local contrast offset added to global contrast (`-1.0 .. +1.0`).
    pub contrast: f32,
    /// Local vibrance offset (`-1.0 .. +1.0`).
    pub vibrance: f32,
    /// Local saturation offset added to global saturation (`-1.0 .. +1.0`).
    pub saturation: f32,
}

impl Default for LocalAdjustments {
    fn default() -> Self {
        Self {
            exposure_ev: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            contrast: 0.0,
            vibrance: 0.0,
            saturation: 0.0,
        }
    }
}

impl LocalAdjustments {
    pub fn is_neutral(&self) -> bool {
        self.exposure_ev.abs() <= 1e-4
            && self.highlights.abs() <= 1e-4
            && self.shadows.abs() <= 1e-4
            && self.contrast.abs() <= 1e-4
            && self.vibrance.abs() <= 1e-4
            && self.saturation.abs() <= 1e-4
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Geometry / backing storage of a mask layer.
#[derive(Clone, Debug)]
pub enum MaskKind {
    /// Analytical linear gradient in normalized image UV coordinates `[0, 1]^2`.
    /// `start` has full weight (1.0), `end` has zero weight (0.0), with a smoothstep transition.
    LinearGradient { start: [f32; 2], end: [f32; 2] },
    /// 8-bit rasterized brush alpha mask (`0 = unmasked`, `255 = full`).
    /// Stored behind `Arc` so cloning `SdrParams` per frame for the GPU callback is O(1).
    Brush {
        width: u32,
        height: u32,
        data: Arc<Vec<u8>>,
    },
}

/// A single local adjustment mask layer.
#[derive(Clone, Debug)]
pub struct MaskLayer {
    pub id: u64,
    pub name: String,
    pub enabled: bool,
    pub inverted: bool,
    /// Overall strength multiplier (`0.0 ..= 1.0`).
    pub opacity: f32,
    pub kind: MaskKind,
    pub adjustments: LocalAdjustments,
}

/// Compute brush mask dimensions preserving the source image aspect ratio,
/// capped to [`MAX_BRUSH_MASK_EDGE`].
pub fn brush_mask_dimensions(img_width: u32, img_height: u32) -> (u32, u32) {
    let w = img_width.max(1);
    let h = img_height.max(1);
    let max_dim = w.max(h);
    if max_dim <= MAX_BRUSH_MASK_EDGE {
        (w, h)
    } else {
        let scale = MAX_BRUSH_MASK_EDGE as f32 / max_dim as f32;
        (
            ((w as f32 * scale).round() as u32).max(1),
            ((h as f32 * scale).round() as u32).max(1),
        )
    }
}

impl MaskLayer {
    pub fn new_linear_gradient(id: u64, name: String) -> Self {
        Self {
            id,
            name,
            enabled: true,
            inverted: false,
            opacity: 1.0,
            kind: MaskKind::LinearGradient {
                start: [0.5, 0.15],
                end: [0.5, 0.55],
            },
            adjustments: LocalAdjustments::default(),
        }
    }

    pub fn new_brush(id: u64, name: String, img_width: u32, img_height: u32) -> Self {
        let (w, h) = brush_mask_dimensions(img_width, img_height);
        Self {
            id,
            name,
            enabled: true,
            inverted: false,
            opacity: 1.0,
            kind: MaskKind::Brush {
                width: w,
                height: h,
                data: Arc::new(vec![0u8; (w as usize) * (h as usize)]),
            },
            adjustments: LocalAdjustments::default(),
        }
    }

    pub fn is_brush(&self) -> bool {
        matches!(self.kind, MaskKind::Brush { .. })
    }

    pub fn is_gradient(&self) -> bool {
        matches!(self.kind, MaskKind::LinearGradient { .. })
    }

    /// Evaluate the raw (un-inverted, full-opacity) mask value at normalized UV `(u, v)`.
    /// `aspect` is `image_width / image_height` so gradient isolines are strictly perpendicular
    /// to the `start -> end` line in pixel space.
    #[inline]
    pub fn sample_raw_uv(&self, u: f32, v: f32, aspect: f32) -> f32 {
        match &self.kind {
            MaskKind::LinearGradient { start, end } => {
                let ax = start[0] * aspect;
                let ay = start[1];
                let bx = end[0] * aspect;
                let by = end[1];
                let dx = bx - ax;
                let dy = by - ay;
                let len2 = dx * dx + dy * dy;
                if len2 <= 1e-8 {
                    return 0.0;
                }
                let px = u * aspect - ax;
                let py = v - ay;
                let t = ((px * dx + py * dy) / len2).clamp(0.0, 1.0);
                // Smoothstep from 1.0 at `start` (t=0) to 0.0 at `end` (t=1)
                let s = t * t * (3.0 - 2.0 * t);
                1.0 - s
            }
            MaskKind::Brush {
                width,
                height,
                data,
            } => {
                if *width == 0 || *height == 0 || data.is_empty() {
                    return 0.0;
                }
                let w = *width as usize;
                let h = *height as usize;
                // Match GPU textureSample (texel centers at (i + 0.5) / N, ClampToEdge)
                let fx = (u * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
                let fy = (v * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
                let x0 = fx.floor() as usize;
                let y0 = fy.floor() as usize;
                let x1 = (x0 + 1).min(w - 1);
                let y1 = (y0 + 1).min(h - 1);
                let tx = fx - x0 as f32;
                let ty = fy - y0 as f32;

                let v00 = data[y0 * w + x0] as f32 / 255.0;
                let v10 = data[y0 * w + x1] as f32 / 255.0;
                let v01 = data[y1 * w + x0] as f32 / 255.0;
                let v11 = data[y1 * w + x1] as f32 / 255.0;

                let top = v00 + (v10 - v00) * tx;
                let bot = v01 + (v11 - v01) * tx;
                top + (bot - top) * ty
            }
        }
    }

    /// Evaluate the effective mask weight in `[0, 1]` including `enabled`, `inverted`, and `opacity`.
    #[inline]
    pub fn sample_uv(&self, u: f32, v: f32, aspect: f32) -> f32 {
        if !self.enabled || self.opacity <= 1e-4 {
            return 0.0;
        }
        let raw = self.sample_raw_uv(u, v, aspect);
        let val = if self.inverted { 1.0 - raw } else { raw };
        (val * self.opacity).clamp(0.0, 1.0)
    }

    /// Paint a continuous stroke segment from `from_uv` to `to_uv` into a brush mask.
    ///
    /// - `radius_rel`: brush radius as a fraction of the shorter image edge (`0.005 .. 0.5`).
    /// - `feather`: softness (`0.0` = hard edge, `1.0` = smooth falloff from center to edge).
    /// - `flow`: per-dab opacity (`0.05 .. 1.0`).
    /// - `erase`: if `true`, removes mask paint instead of adding.
    ///
    /// Returns `true` if any pixel in the brush mask was modified.
    pub fn paint_stroke(
        &mut self,
        from_uv: [f32; 2],
        to_uv: [f32; 2],
        radius_rel: f32,
        feather: f32,
        flow: f32,
        erase: bool,
    ) -> bool {
        let MaskKind::Brush {
            width,
            height,
            data,
        } = &mut self.kind
        else {
            return false;
        };
        let w = *width as i32;
        let h = *height as i32;
        if w <= 0 || h <= 0 {
            return false;
        }
        let data = Arc::make_mut(data);
        let min_edge = (w.min(h)) as f32;
        let radius_px = (radius_rel.clamp(0.002, 0.5) * min_edge).max(1.0);
        let feather = feather.clamp(0.0, 1.0);
        let flow = flow.clamp(0.02, 1.0);

        let x0 = from_uv[0] * w as f32;
        let y0 = from_uv[1] * h as f32;
        let x1 = to_uv[0] * w as f32;
        let y1 = to_uv[1] * h as f32;

        let dist = ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt();
        let step_px = (radius_px * 0.22).max(1.0);
        let steps = (dist / step_px).ceil().max(1.0) as usize;

        let inner_r = radius_px * (1.0 - feather);
        let span = (radius_px - inner_r).max(1e-4);
        let mut modified = false;

        for s in 0..=steps {
            let t = if steps == 0 {
                1.0
            } else {
                s as f32 / steps as f32
            };
            let cx = x0 + (x1 - x0) * t;
            let cy = y0 + (y1 - y0) * t;

            let min_x = ((cx - radius_px).floor() as i32).max(0);
            let max_x = ((cx + radius_px).ceil() as i32).min(w - 1);
            let min_y = ((cy - radius_px).floor() as i32).max(0);
            let max_y = ((cy + radius_px).ceil() as i32).min(h - 1);

            for py in min_y..=max_y {
                let dy = (py as f32 + 0.5) - cy;
                let dy2 = dy * dy;
                let row = (py * w) as usize;
                for px in min_x..=max_x {
                    let dx = (px as f32 + 0.5) - cx;
                    let d = (dx * dx + dy2).sqrt();
                    if d >= radius_px {
                        continue;
                    }
                    let falloff = if d <= inner_r {
                        1.0
                    } else {
                        let u = ((d - inner_r) / span).clamp(0.0, 1.0);
                        // Smooth cubic falloff
                        let sm = u * u * (3.0 - 2.0 * u);
                        1.0 - sm
                    };
                    let alpha = (falloff * flow).clamp(0.0, 1.0);
                    let idx = row + px as usize;
                    let cur = data[idx] as f32 / 255.0;
                    let next = if erase {
                        cur * (1.0 - alpha)
                    } else {
                        cur + (1.0 - cur) * alpha
                    };
                    let next_u8 = (next.clamp(0.0, 1.0) * 255.0).round() as u8;
                    if next_u8 != data[idx] {
                        data[idx] = next_u8;
                        modified = true;
                    }
                }
            }
        }
        modified
    }

    /// Clear all paint in a brush mask.
    pub fn clear_brush(&mut self) -> bool {
        if let MaskKind::Brush { data, .. } = &mut self.kind {
            if data.iter().any(|&v| v != 0) {
                Arc::make_mut(data).fill(0);
                return true;
            }
        }
        false
    }

    /// Swap start and end points of a linear gradient mask.
    pub fn reverse_gradient(&mut self) -> bool {
        if let MaskKind::LinearGradient { start, end } = &mut self.kind {
            std::mem::swap(start, end);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_gradient_weights_and_invert() {
        let mut m = MaskLayer::new_linear_gradient(1, "Grad".into());
        m.kind = MaskKind::LinearGradient {
            start: [0.0, 0.0],
            end: [0.0, 1.0],
        };
        assert!((m.sample_uv(0.5, 0.0, 1.5) - 1.0).abs() < 1e-5);
        assert!((m.sample_uv(0.5, 0.5, 1.5) - 0.5).abs() < 1e-5);
        assert!((m.sample_uv(0.5, 1.0, 1.5) - 0.0).abs() < 1e-5);

        m.inverted = true;
        assert!((m.sample_uv(0.5, 0.0, 1.5) - 0.0).abs() < 1e-5);
        assert!((m.sample_uv(0.5, 1.0, 1.5) - 1.0).abs() < 1e-5);

        m.opacity = 0.5;
        assert!((m.sample_uv(0.5, 1.0, 1.5) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn brush_paint_and_erase_stroke() {
        let mut m = MaskLayer::new_brush(2, "Brush".into(), 200, 100);
        assert_eq!(m.sample_uv(0.5, 0.5, 2.0), 0.0);

        let changed = m.paint_stroke([0.5, 0.5], [0.5, 0.5], 0.2, 0.5, 1.0, false);
        assert!(changed);
        let center = m.sample_uv(0.5, 0.5, 2.0);
        let far = m.sample_uv(0.05, 0.05, 2.0);
        assert!(center > 0.95, "center should be strongly painted: {center}");
        assert!(far < 0.01, "far corner should remain unpainted: {far}");

        // Erase center
        let erased = m.paint_stroke([0.5, 0.5], [0.5, 0.5], 0.2, 0.0, 1.0, true);
        assert!(erased);
        let after = m.sample_uv(0.5, 0.5, 2.0);
        assert!(after < 0.05, "center should be erased: {after}");
    }

    #[test]
    fn brush_dimensions_preserve_aspect_and_cap() {
        assert_eq!(brush_mask_dimensions(4000, 2000), (1024, 512));
        assert_eq!(brush_mask_dimensions(600, 400), (600, 400));
    }
}
