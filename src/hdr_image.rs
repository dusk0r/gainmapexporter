//! Core linear-light HDR image representation (`1.0` = SDR white 203 cd/m²).

use crate::colorspace::{mat3_mul, ColorPrimaries, XYZ_TO_SRGB};

/// CIE 1931 XYZ (D65) -> Display P3 (D65) linear 3x3 matrix (inverse of `P3_TO_XYZ`).
pub const XYZ_TO_P3: [[f32; 3]; 3] = [
    [2.493_497, -0.931_383_6, -0.402_710_8],
    [-0.829_489, 1.762_664_1, 0.023_624_7],
    [0.035_845_8, -0.076_172_4, 0.956_884_5],
];

/// SMPTE ST 2084 (PQ) EOTF: `[0, 1]` -> linear luminance relative to SDR white (`203 cd/m²`,
/// so `10_000 cd/m²` maps to `10000 / 203 ≈ 49.26`).
pub fn pq_to_linear_sdr_rel(v: f32) -> f32 {
    const M1: f32 = 2610.0 / 16384.0;
    const M2: f32 = 2523.0 / 4096.0 * 128.0;
    const C1: f32 = 3424.0 / 4096.0;
    const C2: f32 = 2413.0 / 4096.0 * 32.0;
    const C3: f32 = 2392.0 / 4096.0 * 32.0;
    let v = v.clamp(0.0, 1.0);
    let vp = v.powf(1.0 / M2);
    let num = (vp - C1).max(0.0);
    let den = (C2 - C3 * vp).max(1e-9);
    let nits = (num / den).powf(1.0 / M1) * 10_000.0;
    nits / crate::gainmap::SDR_WHITE_NITS
}

/// ITU-R BT.2100 HLG inverse OETF scaled to 1000 cd/m² nominal peak (`1.0 = 203 cd/m²`).
pub fn hlg_to_linear_sdr_rel(v: f32) -> f32 {
    const A: f32 = 0.178_832_77;
    const B: f32 = 1.0 - 4.0 * A;
    const C: f32 = 0.559_910_7; // 0.5 - A * ln(4 * A)
    let v = v.clamp(0.0, 1.0);
    let scene = if v <= 0.5 {
        (v * v) / 3.0
    } else {
        (((v - C) / A).exp() + B) / 12.0
    };
    scene * (1000.0 / crate::gainmap::SDR_WHITE_NITS)
}

/// Summary luminance statistics of an [`HdrImage`].
#[derive(Clone, Copy, Debug)]
pub struct HdrStats {
    pub max_lum: f32,
    pub p99_lum: f32,
    pub p999_lum: f32,
    /// Peak headroom above SDR white in log2 stops (`>= 0.0`).
    pub headroom_ev: f32,
    /// Percentage of pixels with linear luminance strictly above `1.0`.
    pub hdr_pixel_percent: f64,
}

/// Linear-light floating-point HDR image.
///
/// Pixel values are scene/display-referred linear RGB in `primaries`, where
/// `1.0` represents SDR diffuse white (`203 cd/m²`) and values `> 1.0` represent
/// HDR headroom.
#[derive(Clone, Debug)]
pub struct HdrImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[f32; 3]>,
    pub primaries: ColorPrimaries,
    pub source_format: String,
    pub source_color_space: Option<String>,
    /// True if the input was an 8-bit SDR image without a gain map or HDR transfer curve.
    pub is_sdr_only: bool,
}

impl HdrImage {
    pub fn pixel_count(&self) -> usize {
        (self.width as usize) * (self.height as usize)
    }

    /// Compute peak, P99.9, P99 linear luminance and HDR pixel ratio.
    pub fn stats(&self) -> HdrStats {
        let n = self.pixels.len();
        if n == 0 {
            return HdrStats {
                max_lum: 0.0,
                p99_lum: 0.0,
                p999_lum: 0.0,
                headroom_ev: 0.0,
                hdr_pixel_percent: 0.0,
            };
        }
        let w = self.primaries.luma_weights();
        let mut lums = Vec::with_capacity(n);
        let mut max_lum = 0.0f32;
        let mut hdr_cnt = 0usize;
        for &[r, g, b] in &self.pixels {
            let y = (w[0] * r + w[1] * g + w[2] * b).max(0.0);
            if y > 1.0005 {
                hdr_cnt += 1;
            }
            if y > max_lum {
                max_lum = y;
            }
            lums.push(y);
        }
        let idx999 = ((n - 1) as f64 * 0.999).round() as usize;
        let (_, p999, _) = lums.select_nth_unstable_by(idx999, f32::total_cmp);
        let p999_lum = *p999;
        let idx99 = ((n - 1) as f64 * 0.99).round() as usize;
        let (_, p99, _) = lums[..=idx999].select_nth_unstable_by(idx99, f32::total_cmp);
        let p99_lum = *p99;
        let headroom_ev = max_lum.max(1.0).log2();
        HdrStats {
            max_lum,
            p99_lum,
            p999_lum,
            headroom_ev,
            hdr_pixel_percent: hdr_cnt as f64 / n as f64 * 100.0,
        }
    }

    /// Convert a single linear RGB triplet from `src` primaries to `dst` (`Srgb` or `DisplayP3`).
    #[inline]
    pub fn convert_rgb(rgb: [f32; 3], src: ColorPrimaries, dst: ColorPrimaries) -> [f32; 3] {
        if src == dst {
            return rgb;
        }
        match dst {
            ColorPrimaries::Srgb => src.to_srgb_linear(rgb),
            ColorPrimaries::DisplayP3 => {
                let xyz = src.to_xyz(rgb);
                mat3_mul(&XYZ_TO_P3, xyz)
            }
            _ => {
                let xyz = src.to_xyz(rgb);
                mat3_mul(&XYZ_TO_SRGB, xyz)
            }
        }
    }

    /// Convert this image into `target` primaries (`Srgb` or `DisplayP3`) in linear light.
    pub fn to_primaries(&self, target: ColorPrimaries) -> HdrImage {
        if self.primaries == target {
            return self.clone();
        }
        let pixels = self
            .pixels
            .iter()
            .map(|&rgb| Self::convert_rgb(rgb, self.primaries, target).map(|c| c.max(0.0)))
            .collect();
        HdrImage {
            width: self.width,
            height: self.height,
            pixels,
            primaries: target,
            source_format: self.source_format.clone(),
            source_color_space: self.source_color_space.clone(),
            is_sdr_only: self.is_sdr_only,
        }
    }

    /// Downscale in linear light so `max(width, height) <= max_edge` (no-op if already smaller).
    /// Uses box-filtered area averaging for clean, alias-free web downsampling.
    pub fn resize_max_edge(&self, max_edge: u32) -> HdrImage {
        let cur_max = self.width.max(self.height);
        if max_edge == 0 || cur_max <= max_edge || self.width == 0 || self.height == 0 {
            return self.clone();
        }
        let scale = max_edge as f64 / cur_max as f64;
        let nw = ((self.width as f64 * scale).round() as u32).max(1);
        let nh = ((self.height as f64 * scale).round() as u32).max(1);
        let mut out = vec![[0.0f32; 3]; (nw as usize) * (nh as usize)];

        let sw = self.width as f64;
        let sh = self.height as f64;
        for dy in 0..nh {
            let y0 = (dy as f64 * sh / nh as f64).floor() as u32;
            let y1 = (((dy + 1) as f64 * sh / nh as f64).ceil() as u32)
                .min(self.height)
                .max(y0 + 1);
            for dx in 0..nw {
                let x0 = (dx as f64 * sw / nw as f64).floor() as u32;
                let x1 = (((dx + 1) as f64 * sw / nw as f64).ceil() as u32)
                    .min(self.width)
                    .max(x0 + 1);
                let mut acc = [0.0f64; 3];
                let mut cnt = 0.0f64;
                for sy in y0..y1 {
                    let row = (sy as usize) * (self.width as usize);
                    for sx in x0..x1 {
                        let p = self.pixels[row + sx as usize];
                        acc[0] += p[0] as f64;
                        acc[1] += p[1] as f64;
                        acc[2] += p[2] as f64;
                        cnt += 1.0;
                    }
                }
                let inv = 1.0 / cnt.max(1.0);
                out[(dy as usize) * (nw as usize) + dx as usize] = [
                    (acc[0] * inv) as f32,
                    (acc[1] * inv) as f32,
                    (acc[2] * inv) as f32,
                ];
            }
        }
        HdrImage {
            width: nw,
            height: nh,
            pixels: out,
            primaries: self.primaries,
            source_format: self.source_format.clone(),
            source_color_space: self.source_color_space.clone(),
            is_sdr_only: self.is_sdr_only,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prophoto_to_p3_preserves_white() {
        let p3_w = HdrImage::convert_rgb(
            [1.0, 1.0, 1.0],
            ColorPrimaries::ProPhotoRgb,
            ColorPrimaries::DisplayP3,
        );
        for c in p3_w {
            assert!((c - 1.0).abs() < 1e-3, "ProPhoto white -> P3: {p3_w:?}");
        }
    }
}
