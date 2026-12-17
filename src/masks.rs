//! Local adjustment masks (brush, linear gradient, radial gradient, luminance)
//! for SDR development.

use std::sync::Arc;

/// Maximum number of simultaneous mask layers supported by both CPU and GPU pipelines.
pub const MAX_MASKS: usize = 8;

/// Maximum edge length (in pixels) of a rasterized brush mask.
/// Keeps memory and GPU upload tiny while remaining visually indistinguishable for soft masks.
pub const MAX_BRUSH_MASK_EDGE: u32 = 1024;

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let span = (edge1 - edge0).max(1e-5);
    let t = ((x - edge0) / span).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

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
    /// Local white-balance temperature offset (`-1.0 .. +1.0`; positive = warmer).
    pub temperature: f32,
    /// Local white-balance tint offset (`-1.0 .. +1.0`; positive = magenta, negative = green).
    pub tint: f32,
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
            temperature: 0.0,
            tint: 0.0,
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
            && self.temperature.abs() <= 1e-4
            && self.tint.abs() <= 1e-4
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Quick EV range presets for luminance masks and luminance range filters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LumaPreset {
    /// HDR pixels above SDR white (`0.0 .. +6.0 EV`).
    HdrHighlights,
    /// Bright regions (`-1.0 .. +6.0 EV`).
    Highlights,
    /// Midtones (`-3.5 .. -0.5 EV`).
    Midtones,
    /// Deep shadows (`-8.0 .. -2.5 EV`).
    Shadows,
}

impl LumaPreset {
    pub fn range_ev(self) -> (f32, f32, f32) {
        match self {
            LumaPreset::HdrHighlights => (0.0, 6.0, 0.75),
            LumaPreset::Highlights => (-1.0, 6.0, 0.8),
            LumaPreset::Midtones => (-3.5, -0.5, 0.8),
            LumaPreset::Shadows => (-8.0, -2.5, 0.8),
        }
    }
}

/// EV-based HDR luminance bandpass filter.
/// Used both as the primary selector for [`MaskKind::Luminance`] and as an optional
/// range constraint on brush, linear-gradient, and radial-gradient masks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LumaRangeFilter {
    pub enabled: bool,
    /// Lower EV threshold (`-8.0 ..= +6.0`, where `0.0` = SDR white 1.0). Values `<= -7.9` are open-ended below.
    pub min_ev: f32,
    /// Upper EV threshold (`-8.0 ..= +6.0`). Values `>= 5.9` are open-ended above.
    pub max_ev: f32,
    /// Softness of the EV transition in stops (`0.05 ..= 4.0`).
    pub feather_ev: f32,
}

impl Default for LumaRangeFilter {
    fn default() -> Self {
        let (min_ev, max_ev, feather_ev) = LumaPreset::HdrHighlights.range_ev();
        Self {
            enabled: false,
            min_ev,
            max_ev,
            feather_ev,
        }
    }
}

impl LumaRangeFilter {
    pub fn apply_preset(&mut self, preset: LumaPreset) {
        let (lo, hi, f) = preset.range_ev();
        self.min_ev = lo;
        self.max_ev = hi;
        self.feather_ev = f;
    }

    /// Evaluate the luminance bandpass weight in `[0, 1]` from linear HDR luminance (`1.0` = SDR white).
    #[inline]
    pub fn evaluate_raw(&self, hdr_luma: f32) -> f32 {
        let ev = hdr_luma.max(1e-4).log2();
        let lo = self.min_ev.min(self.max_ev);
        let hi = self.max_ev.max(self.min_ev);
        let f = self.feather_ev.max(0.05);
        let low_w = if lo <= -7.9 {
            1.0
        } else {
            smoothstep(lo - f, lo, ev)
        };
        let high_w = if hi >= 5.9 {
            1.0
        } else {
            1.0 - smoothstep(hi, hi + f, ev)
        };
        (low_w * high_w).clamp(0.0, 1.0)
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
    /// Analytical elliptical radial gradient in normalized image UV coordinates `[0, 1]^2`.
    /// Full weight (1.0) inside `(1.0 - feather)` of radius, smoothstep falloff to 0.0 at radius.
    RadialGradient {
        center: [f32; 2],
        radius: [f32; 2],
        feather: f32,
    },
    /// Pure HDR luminance-range mask (driven by [`MaskLayer::luma_filter`]).
    Luminance,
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
    /// Primary selector for [`MaskKind::Luminance`], optional range filter for all other mask types.
    pub luma_filter: LumaRangeFilter,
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
            luma_filter: LumaRangeFilter::default(),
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
            luma_filter: LumaRangeFilter::default(),
            adjustments: LocalAdjustments::default(),
        }
    }

    pub fn new_radial_gradient(id: u64, name: String, aspect: f32) -> Self {
        let a = aspect.max(0.2);
        let (rx, ry) = if a >= 1.0 {
            (0.24 / a, 0.24)
        } else {
            (0.24, 0.24 * a)
        };
        Self {
            id,
            name,
            enabled: true,
            inverted: false,
            opacity: 1.0,
            kind: MaskKind::RadialGradient {
                center: [0.5, 0.5],
                radius: [rx.clamp(0.05, 0.45), ry.clamp(0.05, 0.45)],
                feather: 0.5,
            },
            luma_filter: LumaRangeFilter::default(),
            adjustments: LocalAdjustments::default(),
        }
    }

    pub fn new_luminance(id: u64, name: String) -> Self {
        let luma_filter = LumaRangeFilter {
            enabled: true,
            ..Default::default()
        };
        Self {
            id,
            name,
            enabled: true,
            inverted: false,
            opacity: 1.0,
            kind: MaskKind::Luminance,
            luma_filter,
            adjustments: LocalAdjustments::default(),
        }
    }

    pub fn is_brush(&self) -> bool {
        matches!(self.kind, MaskKind::Brush { .. })
    }

    pub fn is_gradient(&self) -> bool {
        matches!(self.kind, MaskKind::LinearGradient { .. })
    }

    pub fn is_radial(&self) -> bool {
        matches!(self.kind, MaskKind::RadialGradient { .. })
    }

    pub fn is_luminance(&self) -> bool {
        matches!(self.kind, MaskKind::Luminance)
    }

    /// Evaluate the raw geometric mask value at normalized UV `(u, v)`.
    /// `aspect` is `image_width / image_height` so gradient isolines are strictly perpendicular
    /// to the `start -> end` line in pixel space.
    #[inline]
    pub fn sample_geom_uv(&self, u: f32, v: f32, aspect: f32) -> f32 {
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
            MaskKind::RadialGradient {
                center,
                radius,
                feather,
            } => {
                let rx = radius[0].max(1e-4);
                let ry = radius[1].max(1e-4);
                let dx = (u - center[0]) / rx;
                let dy = (v - center[1]) / ry;
                let d = (dx * dx + dy * dy).sqrt();
                let inner = (1.0 - feather.clamp(0.0, 1.0)).clamp(0.0, 0.999);
                1.0 - smoothstep(inner, 1.0, d)
            }
            MaskKind::Luminance => 1.0,
        }
    }

    /// Evaluate the effective mask weight in `[0, 1]` including geometry, luminance filter,
    /// `enabled`, `inverted`, and `opacity`.
    #[inline]
    pub fn sample_uv(&self, u: f32, v: f32, aspect: f32, hdr_luma: f32) -> f32 {
        if !self.enabled || self.opacity <= 1e-4 {
            return 0.0;
        }
        let mut raw = self.sample_geom_uv(u, v, aspect);
        if self.is_luminance() || self.luma_filter.enabled {
            raw *= self.luma_filter.evaluate_raw(hdr_luma);
        }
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
        assert!((m.sample_uv(0.5, 0.0, 1.5, 0.5) - 1.0).abs() < 1e-5);
        assert!((m.sample_uv(0.5, 0.5, 1.5, 0.5) - 0.5).abs() < 1e-5);
        assert!((m.sample_uv(0.5, 1.0, 1.5, 0.5) - 0.0).abs() < 1e-5);

        m.inverted = true;
        assert!((m.sample_uv(0.5, 0.0, 1.5, 0.5) - 0.0).abs() < 1e-5);
        assert!((m.sample_uv(0.5, 1.0, 1.5, 0.5) - 1.0).abs() < 1e-5);

        m.opacity = 0.5;
        assert!((m.sample_uv(0.5, 1.0, 1.5, 0.5) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn radial_gradient_center_falloff_and_outside() {
        let mut m = MaskLayer::new_radial_gradient(3, "Radial".into(), 1.0);
        m.kind = MaskKind::RadialGradient {
            center: [0.5, 0.5],
            radius: [0.25, 0.25],
            feather: 0.5,
        };
        assert!((m.sample_uv(0.5, 0.5, 1.0, 0.5) - 1.0).abs() < 1e-5);
        let mid = m.sample_uv(0.5 + 0.1875, 0.5, 1.0, 0.5);
        assert!(
            (mid - 0.5).abs() < 1e-3,
            "expected ~0.5 at mid-feather: {mid}"
        );
        assert!(m.sample_uv(0.8, 0.5, 1.0, 0.5) < 1e-5);
    }

    #[test]
    fn luminance_mask_and_combined_gradient_luma_filter() {
        let lum = MaskLayer::new_luminance(4, "HDR".into());
        // Default HdrHighlights: 0.0 .. +6.0 EV (feather 0.75 EV)
        assert!(lum.sample_uv(0.5, 0.5, 1.0, 2.0) > 0.99);
        assert!(lum.sample_uv(0.5, 0.5, 1.0, 0.18) < 1e-4);

        // Linear gradient restricted to bright sky only
        let mut sky = MaskLayer::new_linear_gradient(5, "Sky".into());
        sky.kind = MaskKind::LinearGradient {
            start: [0.5, 0.0],
            end: [0.5, 0.6],
        };
        sky.luma_filter.enabled = true;
        sky.luma_filter.apply_preset(LumaPreset::HdrHighlights);

        // Bright pixel at top -> masked; dark tree pixel at top -> spared
        assert!(sky.sample_uv(0.5, 0.05, 1.5, 2.5) > 0.95);
        assert!(sky.sample_uv(0.5, 0.05, 1.5, 0.08) < 1e-4);
    }

    #[test]
    fn brush_paint_and_erase_stroke() {
        let mut m = MaskLayer::new_brush(2, "Brush".into(), 200, 100);
        assert_eq!(m.sample_uv(0.5, 0.5, 2.0, 0.5), 0.0);

        let changed = m.paint_stroke([0.5, 0.5], [0.5, 0.5], 0.2, 0.5, 1.0, false);
        assert!(changed);
        let center = m.sample_uv(0.5, 0.5, 2.0, 0.5);
        let far = m.sample_uv(0.05, 0.05, 2.0, 0.5);
        assert!(center > 0.95, "center should be strongly painted: {center}");
        assert!(far < 0.01, "far corner should remain unpainted: {far}");

        // Erase center
        let erased = m.paint_stroke([0.5, 0.5], [0.5, 0.5], 0.2, 0.0, 1.0, true);
        assert!(erased);
        let after = m.sample_uv(0.5, 0.5, 2.0, 0.5);
        assert!(after < 0.05, "center should be erased: {after}");
    }

    #[test]
    fn brush_dimensions_preserve_aspect_and_cap() {
        assert_eq!(brush_mask_dimensions(4000, 2000), (1024, 512));
        assert_eq!(brush_mask_dimensions(600, 400), (600, 400));
    }
}
