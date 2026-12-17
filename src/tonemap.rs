//! Interactive & automatic HDR-to-SDR tone-mapping engine.

use crate::colorspace::ColorPrimaries;
use crate::gainmap::{linear_to_srgb, srgb_to_linear};
use crate::hdr_image::{HdrImage, HdrStats};
use crate::masks::MaskLayer;
use image::{Rgb, RgbImage};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToneMapper {
    /// Khronos PBR Neutral: faithful midtones & hue with gentle highlight roll-off.
    Neutral,
    /// Luminance-preserving Extended Reinhard calibrated to `white_point`.
    ReinhardExtended,
    /// Narkowicz ACES Filmic curve.
    AcesFilmic,
    /// Highlight-desaturating AgX-inspired filmic curve.
    AgX,
    /// Direct linear exposure + clamp (no shoulder curve).
    LinearClamp,
}

impl ToneMapper {
    pub const ALL: [ToneMapper; 5] = [
        ToneMapper::Neutral,
        ToneMapper::ReinhardExtended,
        ToneMapper::AcesFilmic,
        ToneMapper::AgX,
        ToneMapper::LinearClamp,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ToneMapper::Neutral => "Neutral (PBR)",
            ToneMapper::ReinhardExtended => "Reinhard Extended",
            ToneMapper::AcesFilmic => "ACES Filmic",
            ToneMapper::AgX => "AgX",
            ToneMapper::LinearClamp => "Linear Clamp",
        }
    }
}

/// User-adjustable SDR development parameters.
#[derive(Clone, Debug)]
pub struct SdrParams {
    pub tone_mapper: ToneMapper,
    /// Global exposure adjustment in EV (`-4.0 .. +4.0`).
    pub exposure_ev: f32,
    /// Contrast multiplier pivoted around 18 % linear mid-gray (`0.5 .. 2.0`).
    pub contrast: f32,
    /// Highlight compression (`-1.0 .. +1.0`; negative compresses highlights further).
    pub highlights: f32,
    /// Shadow lift/crush (`-1.0 .. +1.0`; positive lifts shadows).
    pub shadows: f32,
    /// Display-domain white point adjustment (`-1.0 .. +1.0`; positive pushes highlights closer to SDR white).
    pub whites: f32,
    /// Display-domain black point adjustment (`-1.0 .. +1.0`; negative deepens blacks, positive lifts blacks).
    pub blacks: f32,
    /// White-balance temperature offset (`-1.0 .. +1.0`; positive = warmer, negative = cooler).
    pub temperature: f32,
    /// White-balance tint offset (`-1.0 .. +1.0`; positive = magenta, negative = green).
    pub tint: f32,
    /// Soft wide-gamut compression strength (`0.0` = hard channel clip, `1.0` = full ACES-style soft compression).
    pub gamut_compress: f32,
    /// Saturation multiplier (`0.0 .. 2.0`).
    pub saturation: f32,
    /// Vibrance boost (`-1.0 .. +1.0`; boosts muted colors while protecting saturated ones).
    pub vibrance: f32,
    /// Highlight hue preservation (`0.0 .. 1.0`; 0 = path-to-white, 1 = luminance-preserving hue).
    pub highlight_hue_preserve: f32,
    /// Reference highlight roll-off / white point (`1.2 .. 16.0`, auto-set from HDR P99.9).
    pub white_point: f32,
    /// Free-form display-domain tone curve control points (`x, y in [0, 1]`, sorted by `x`, at least 2 points).
    pub curve_points: Vec<(f32, f32)>,
    /// Target primaries of the SDR base image (`Srgb` or `DisplayP3`).
    pub sdr_primaries: ColorPrimaries,
    /// Optional local adjustment mask layers (brush / linear gradient).
    pub masks: Vec<MaskLayer>,
}

impl Default for SdrParams {
    fn default() -> Self {
        Self {
            tone_mapper: ToneMapper::Neutral,
            exposure_ev: 0.0,
            contrast: 1.0,
            highlights: 0.0,
            shadows: 0.0,
            whites: 0.0,
            blacks: 0.0,
            temperature: 0.0,
            tint: 0.0,
            gamut_compress: 0.75,
            saturation: 1.0,
            vibrance: 0.0,
            highlight_hue_preserve: 0.35,
            white_point: 4.0,
            curve_points: vec![(0.0, 0.0), (1.0, 1.0)],
            sdr_primaries: ColorPrimaries::Srgb,
            masks: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurvePreset {
    Linear,
    SCurve,
    SoftHighlights,
}

impl CurvePreset {
    pub fn points(self) -> Vec<(f32, f32)> {
        match self {
            CurvePreset::Linear => vec![(0.0, 0.0), (1.0, 1.0)],
            CurvePreset::SCurve => vec![
                (0.0, 0.0),
                (0.25, 0.20),
                (0.50, 0.50),
                (0.75, 0.80),
                (1.0, 1.0),
            ],
            CurvePreset::SoftHighlights => {
                vec![(0.0, 0.0), (0.50, 0.52), (0.80, 0.82), (1.0, 0.96)]
            }
        }
    }
}

impl SdrParams {
    /// Compute an automatic starting point calibrated to the input HDR image's headroom.
    pub fn auto_for(stats: &HdrStats, sdr_primaries: ColorPrimaries) -> Self {
        let wp = stats.p999_lum.clamp(1.2, 16.0);
        // Gently pull exposure down slightly if the image has very high HDR headroom
        // so highlights retain texture in the SDR rendition.
        let auto_ev = if stats.headroom_ev > 2.5 {
            -0.35
        } else if stats.headroom_ev > 1.2 {
            -0.15
        } else {
            0.0
        };
        Self {
            tone_mapper: ToneMapper::Neutral,
            exposure_ev: auto_ev,
            white_point: wp,
            sdr_primaries,
            ..Default::default()
        }
    }

    /// Evaluate the free-form tone curve into a 256-entry LUT using a
    /// Fritsch-Carlson monotone cubic Hermite spline (C1-smooth, overshoot-free).
    pub fn curve_lut(&self) -> [f32; 256] {
        let mut lut = [0.0f32; 256];
        let n = self.curve_points.len();
        if n < 2 {
            for (i, out) in lut.iter_mut().enumerate() {
                *out = i as f32 / 255.0;
            }
            return lut;
        }
        let pts = &self.curve_points;

        // Secant slopes d[k] = (y[k+1] - y[k]) / (x[k+1] - x[k])
        let mut h = vec![0.0f32; n - 1];
        let mut d = vec![0.0f32; n - 1];
        for k in 0..n - 1 {
            h[k] = (pts[k + 1].0 - pts[k].0).max(1e-5);
            d[k] = (pts[k + 1].1 - pts[k].1) / h[k];
        }

        // Tangents m[k] initialized to average of adjacent secants
        let mut m = vec![0.0f32; n];
        m[0] = d[0];
        m[n - 1] = d[n - 2];
        for k in 1..n - 1 {
            if d[k - 1] * d[k] <= 0.0 {
                m[k] = 0.0;
            } else {
                m[k] = 0.5 * (d[k - 1] + d[k]);
            }
        }

        // Fritsch-Carlson monotonicity constraint (prevents ringing/overshoot)
        for k in 0..n - 1 {
            if d[k].abs() < 1e-6 {
                m[k] = 0.0;
                m[k + 1] = 0.0;
            } else {
                let a = m[k] / d[k];
                let b = m[k + 1] / d[k];
                let r2 = a * a + b * b;
                if r2 > 9.0 {
                    let tau = 3.0 / r2.sqrt();
                    m[k] = tau * a * d[k];
                    m[k + 1] = tau * b * d[k];
                }
            }
        }

        for (i, out) in lut.iter_mut().enumerate() {
            let x = i as f32 / 255.0;
            if x <= pts[0].0 {
                *out = pts[0].1.clamp(0.0, 1.0);
                continue;
            }
            if x >= pts[n - 1].0 {
                *out = pts[n - 1].1.clamp(0.0, 1.0);
                continue;
            }
            let mut seg = 0usize;
            while seg + 2 < n && x > pts[seg + 1].0 {
                seg += 1;
            }
            let t = ((x - pts[seg].0) / h[seg]).clamp(0.0, 1.0);
            let t2 = t * t;
            let t3 = t2 * t;
            let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
            let h10 = t3 - 2.0 * t2 + t;
            let h01 = -2.0 * t3 + 3.0 * t2;
            let h11 = t3 - t2;
            let y = h00 * pts[seg].1
                + h10 * h[seg] * m[seg]
                + h01 * pts[seg + 1].1
                + h11 * h[seg] * m[seg + 1];
            *out = y.clamp(0.0, 1.0);
        }
        lut
    }
}

/// Khronos PBR Neutral tone mapper (preserves base color below 0.8, smooth highlight desaturation).
#[inline]
fn tonemap_pbr_neutral(mut color: [f32; 3]) -> [f32; 3] {
    const START_COMPRESSION: f32 = 0.8 - 0.04;
    const DESATURATION: f32 = 0.15;
    let x = color[0].min(color[1]).min(color[2]);
    let offset = if x < 0.08 { x - 6.25 * x * x } else { 0.04 };
    for c in &mut color {
        *c = (*c - offset).max(0.0);
    }
    let peak = color[0].max(color[1]).max(color[2]);
    if peak < START_COMPRESSION {
        return color;
    }
    let d = 1.0 - START_COMPRESSION;
    let new_peak = 1.0 - d * d / (peak + d - START_COMPRESSION);
    let scale = new_peak / peak.max(1e-6);
    for c in &mut color {
        *c *= scale;
    }
    let g = 1.0 - 1.0 / (DESATURATION * (peak - new_peak) + 1.0);
    for c in &mut color {
        *c = *c * (1.0 - g) + new_peak * g;
    }
    color
}

#[inline]
fn tonemap_aces(rgb: [f32; 3]) -> [f32; 3] {
    rgb.map(|x| {
        let x = x.max(0.0);
        ((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14)).clamp(0.0, 1.0)
    })
}

#[inline]
fn tonemap_reinhard_extended(rgb: [f32; 3], luma_w: [f32; 3], white_point: f32) -> [f32; 3] {
    let y = (luma_w[0] * rgb[0] + luma_w[1] * rgb[1] + luma_w[2] * rgb[2]).max(0.0);
    if y <= 1e-6 {
        return [0.0; 3];
    }
    let wp2 = white_point.max(1.01).powi(2);
    let y_out = y * (1.0 + y / wp2) / (1.0 + y);
    let scale = y_out / y;
    rgb.map(|c| (c * scale).clamp(0.0, 1.0))
}

#[inline]
fn tonemap_agx(rgb: [f32; 3]) -> [f32; 3] {
    // Simplified AgX inset -> sigmoid -> outset in linear space
    let inset = [
        0.842479 * rgb[0] + 0.078434 * rgb[1] + 0.079224 * rgb[2],
        0.042328 * rgb[0] + 0.878469 * rgb[1] + 0.079166 * rgb[2],
        0.042376 * rgb[0] + 0.078434 * rgb[1] + 0.879143 * rgb[2],
    ];
    let sig = inset.map(|v| {
        let log_v = ((v.max(1e-6).log2() + 10.0) / 16.5).clamp(0.0, 1.0);
        let x2 = log_v * log_v;
        let x4 = x2 * x2;
        (15.5 * x4 * x2 - 40.14 * x4 * log_v + 31.96 * x4 - 6.868 * x2 * log_v
            + 0.4298 * x2
            + 0.1191 * log_v
            - 0.00232)
            .clamp(0.0, 1.0)
    });
    let lin = sig.map(|v| v.powf(2.2));
    [
        (1.196879 * lin[0] - 0.098021 * lin[1] - 0.099030 * lin[2]).clamp(0.0, 1.0),
        (-0.052897 * lin[0] + 1.151903 * lin[1] - 0.098961 * lin[2]).clamp(0.0, 1.0),
        (-0.052972 * lin[0] - 0.098043 * lin[1] + 1.151074 * lin[2]).clamp(0.0, 1.0),
    ]
}

#[inline]
fn tonemap_reinhard_per_channel(rgb: [f32; 3], white_point: f32) -> [f32; 3] {
    let wp2 = white_point.max(1.01).powi(2);
    rgb.map(|c| {
        let c = c.max(0.0);
        (c * (1.0 + c / wp2) / (1.0 + c)).clamp(0.0, 1.0)
    })
}

/// Effective per-pixel scalar parameters after combining global `SdrParams` with local masks.
#[derive(Clone, Copy)]
struct EffectiveLocalParams {
    exposure_ev: f32,
    highlights: f32,
    shadows: f32,
    contrast: f32,
    vibrance: f32,
    saturation: f32,
    temperature: f32,
    tint: f32,
}

/// Hue-preserving ACES-style soft gamut compression for linear RGB in the target SDR primaries.
///
/// Colors well inside the target gamut (`d <= 0.815`) are left untouched; highly saturated and
/// out-of-gamut colors (negative channel values after converting from P3 / BT.2020 / ProPhoto / ACEScg)
/// are smoothly compressed toward the achromatic axis so hue and tonal gradients survive in SDR.
#[inline]
pub fn soft_gamut_compress(rgb: [f32; 3], strength: f32) -> [f32; 3] {
    let clipped = rgb.map(|v| v.max(0.0));
    let s = strength.clamp(0.0, 1.0);
    if s <= 1e-4 {
        return clipped;
    }
    let ach = rgb[0].max(rgb[1]).max(rgb[2]);
    if ach <= 1e-6 {
        return [0.0; 3];
    }
    const THRESHOLD: f32 = 0.815;
    const SPAN: f32 = 1.0 - THRESHOLD;
    let compressed = rgb.map(|c| {
        let d = (ach - c) / ach;
        let d_out = if d <= THRESHOLD {
            d
        } else {
            let excess = d - THRESHOLD;
            THRESHOLD + SPAN * (excess / (SPAN + excess))
        };
        (ach * (1.0 - d_out)).max(0.0)
    });
    if s >= 0.9999 {
        compressed
    } else {
        [
            clipped[0] + (compressed[0] - clipped[0]) * s,
            clipped[1] + (compressed[1] - clipped[1]) * s,
            clipped[2] + (compressed[2] - clipped[2]) * s,
        ]
    }
}

/// Apply display-domain black/white endpoint anchoring (`e` in `[0, 1]`).
/// Exact identity when `whites == 0.0 && blacks == 0.0`.
#[inline]
fn apply_whites_blacks(e: f32, whites: f32, blacks: f32) -> f32 {
    if whites.abs() <= 1e-4 && blacks.abs() <= 1e-4 {
        return e;
    }
    let lo = (-blacks).max(0.0) * 0.14;
    let lift = blacks.max(0.0) * 0.12;
    let hi = 1.0 - whites.max(0.0) * 0.22;
    let cap = 1.0 + whites.min(0.0) * 0.18;
    let stretched = ((e - lo) / (hi - lo).max(0.05)).clamp(0.0, 1.0);
    (lift + stretched * (cap - lift)).clamp(0.0, 1.0)
}

#[inline]
fn eval_pixel_with_local(
    rgb: [f32; 3],
    params: &SdrParams,
    eff: EffectiveLocalParams,
    curve_lut: &[f32; 256],
) -> [f32; 3] {
    let luma_w = params.sdr_primaries.luma_weights();
    let in_gamut = soft_gamut_compress(rgb, params.gamut_compress);
    let exp_mul = 2f32.powf(eff.exposure_ev);
    let mut c = in_gamut.map(|v| (v * exp_mul).max(0.0));

    // Luminance-neutral linear white-balance adjustment (temperature & tint)
    if eff.temperature.abs() > 1e-4 || eff.tint.abs() > 1e-4 {
        let r_g = 2f32.powf(eff.temperature * 0.35 + eff.tint * 0.15);
        let g_g = 2f32.powf(-eff.tint * 0.25);
        let b_g = 2f32.powf(-eff.temperature * 0.35 + eff.tint * 0.15);
        let norm = 1.0 / (luma_w[0] * r_g + luma_w[1] * g_g + luma_w[2] * b_g).max(1e-4);
        c = [c[0] * r_g * norm, c[1] * g_g * norm, c[2] * b_g * norm];
    }

    // Shadows / Highlights adjustment in linear luminance domain
    if eff.shadows.abs() > 1e-4 || eff.highlights.abs() > 1e-4 {
        let y = (luma_w[0] * c[0] + luma_w[1] * c[1] + luma_w[2] * c[2]).max(1e-6);
        let shadow_w = (1.0 / (1.0 + y * 5.0)).powi(2);
        let high_w = (y / (y + 0.6)).powi(2);
        let adj_ev = eff.shadows * 1.5 * shadow_w + eff.highlights * 1.5 * high_w;
        let mul = 2f32.powf(adj_ev);
        c = c.map(|v| v * mul);
    }

    // Contrast around 18% linear mid-gray
    if (eff.contrast - 1.0).abs() > 1e-4 {
        const PIVOT: f32 = 0.18;
        c = c.map(|v| {
            if v <= 1e-6 {
                0.0
            } else {
                PIVOT * (v / PIVOT).powf(eff.contrast)
            }
        });
    }

    // Tone mapping curve into [0, 1] with universal white-point normalization and
    // highlight hue preservation (blending path-to-white vs. luminance-ratio scaling).
    let wp = params.white_point.max(1.05);
    let keep = params.highlight_hue_preserve.clamp(0.0, 1.0);
    let mut mapped = if params.tone_mapper == ToneMapper::LinearClamp {
        c.map(|v| v.clamp(0.0, 1.0))
    } else {
        let eval_tm = |v: [f32; 3]| -> [f32; 3] {
            match params.tone_mapper {
                ToneMapper::Neutral => tonemap_pbr_neutral(v),
                ToneMapper::ReinhardExtended => tonemap_reinhard_per_channel(v, wp),
                ToneMapper::AcesFilmic => tonemap_aces(v),
                ToneMapper::AgX => tonemap_agx(v),
                ToneMapper::LinearClamp => v.map(|x| x.clamp(0.0, 1.0)),
            }
        };
        let wp_norm = eval_tm([wp, wp, wp])[1].max(0.25);
        let ch_mapped = eval_tm(c).map(|v| (v / wp_norm).clamp(0.0, 1.0));
        if keep <= 1e-4 {
            ch_mapped
        } else {
            let y = (luma_w[0] * c[0] + luma_w[1] * c[1] + luma_w[2] * c[2]).max(0.0);
            let lum_mapped = if y <= 1e-6 {
                [0.0; 3]
            } else if params.tone_mapper == ToneMapper::ReinhardExtended {
                tonemap_reinhard_extended(c, luma_w, wp)
            } else {
                let y_out = (eval_tm([y, y, y])[1] / wp_norm).clamp(0.0, 1.0);
                let scale = y_out / y;
                c.map(|v| (v * scale).clamp(0.0, 1.0))
            };
            [
                ch_mapped[0] * (1.0 - keep) + lum_mapped[0] * keep,
                ch_mapped[1] * (1.0 - keep) + lum_mapped[1] * keep,
                ch_mapped[2] * (1.0 - keep) + lum_mapped[2] * keep,
            ]
        }
    };

    // Vibrance + Saturation in linear space
    if (eff.saturation - 1.0).abs() > 1e-4 || eff.vibrance.abs() > 1e-4 {
        let y = luma_w[0] * mapped[0] + luma_w[1] * mapped[1] + luma_w[2] * mapped[2];
        let max_c = mapped[0].max(mapped[1]).max(mapped[2]);
        let min_c = mapped[0].min(mapped[1]).min(mapped[2]);
        let cur_sat = (max_c - min_c).clamp(0.0, 1.0);
        let vib_mul = (1.0 + eff.vibrance * (1.0 - (cur_sat * 1.6).min(1.0))).max(0.0);
        let total_sat = eff.saturation * vib_mul;
        mapped = mapped.map(|v| (y + (v - y) * total_sat).clamp(0.0, 1.0));
    }

    // Display-domain whites/blacks anchoring + tone curve LUT
    mapped.map(|v| {
        let enc = apply_whites_blacks(
            linear_to_srgb(v.clamp(0.0, 1.0)),
            params.whites,
            params.blacks,
        );
        let idx = (enc * 255.0).clamp(0.0, 255.0);
        let i0 = (idx.floor() as usize).min(255);
        let i1 = (i0 + 1).min(255);
        let f = idx - i0 as f32;
        let curved = curve_lut[i0] * (1.0 - f) + curve_lut[i1] * f;
        srgb_to_linear(curved)
    })
}

/// Apply tone mapping and global SDR adjustments to a single linear RGB pixel in `params.sdr_primaries`.
#[inline]
pub fn eval_pixel(rgb: [f32; 3], params: &SdrParams, curve_lut: &[f32; 256]) -> [f32; 3] {
    let eff = EffectiveLocalParams {
        exposure_ev: params.exposure_ev,
        highlights: params.highlights,
        shadows: params.shadows,
        contrast: params.contrast,
        vibrance: params.vibrance,
        saturation: params.saturation,
        temperature: params.temperature,
        tint: params.tint,
    };
    eval_pixel_with_local(rgb, params, eff, curve_lut)
}

/// Apply tone mapping and global + local masked SDR adjustments at normalized image UV `(u, v)`.
#[inline]
pub fn eval_pixel_at(
    rgb: [f32; 3],
    u: f32,
    v: f32,
    aspect: f32,
    params: &SdrParams,
    curve_lut: &[f32; 256],
) -> [f32; 3] {
    let mut eff = EffectiveLocalParams {
        exposure_ev: params.exposure_ev,
        highlights: params.highlights,
        shadows: params.shadows,
        contrast: params.contrast,
        vibrance: params.vibrance,
        saturation: params.saturation,
        temperature: params.temperature,
        tint: params.tint,
    };
    if !params.masks.is_empty() {
        let luma_w = params.sdr_primaries.luma_weights();
        let hdr_luma = (luma_w[0] * rgb[0].max(0.0)
            + luma_w[1] * rgb[1].max(0.0)
            + luma_w[2] * rgb[2].max(0.0))
        .max(1e-5);
        for m in &params.masks {
            let w = m.sample_uv(u, v, aspect, hdr_luma);
            if w <= 1e-4 {
                continue;
            }
            eff.exposure_ev += w * m.adjustments.exposure_ev;
            eff.highlights += w * m.adjustments.highlights;
            eff.shadows += w * m.adjustments.shadows;
            eff.contrast += w * m.adjustments.contrast;
            eff.vibrance += w * m.adjustments.vibrance;
            eff.saturation += w * m.adjustments.saturation;
            eff.temperature += w * m.adjustments.temperature;
            eff.tint += w * m.adjustments.tint;
        }
        eff.exposure_ev = eff.exposure_ev.clamp(-8.0, 8.0);
        eff.highlights = eff.highlights.clamp(-1.5, 1.5);
        eff.shadows = eff.shadows.clamp(-1.5, 1.5);
        eff.contrast = eff.contrast.clamp(0.25, 3.0);
        eff.vibrance = eff.vibrance.clamp(-1.5, 1.5);
        eff.saturation = eff.saturation.clamp(0.0, 3.0);
        eff.temperature = eff.temperature.clamp(-1.5, 1.5);
        eff.tint = eff.tint.clamp(-1.5, 1.5);
    }
    eval_pixel_with_local(rgb, params, eff, curve_lut)
}

/// Render an 8-bit SDR [`RgbImage`] (and its exact quantized linear RGB values) from `hdr`.
pub fn render_sdr(hdr: &HdrImage, params: &SdrParams) -> (RgbImage, Vec<[f32; 3]>) {
    let curve_lut = params.curve_lut();
    let mut sdr_img = RgbImage::new(hdr.width, hdr.height);
    let mut sdr_lin_q = Vec::with_capacity(hdr.pixels.len());
    let inv_w = 1.0 / hdr.width.max(1) as f32;
    let inv_h = 1.0 / hdr.height.max(1) as f32;
    let aspect = hdr.width.max(1) as f32 / hdr.height.max(1) as f32;

    for (idx, &src_rgb) in hdr.pixels.iter().enumerate() {
        let x = (idx as u32) % hdr.width;
        let y = (idx as u32) / hdr.width;
        let u = (x as f32 + 0.5) * inv_w;
        let v = (y as f32 + 0.5) * inv_h;
        // Keep unclipped wide-gamut components so `soft_gamut_compress` can roll them in smoothly.
        let in_target = HdrImage::convert_rgb(src_rgb, hdr.primaries, params.sdr_primaries);
        let lin = eval_pixel_at(in_target, u, v, aspect, params, &curve_lut);
        let r8 = (linear_to_srgb(lin[0].clamp(0.0, 1.0)) * 255.0).round() as u8;
        let g8 = (linear_to_srgb(lin[1].clamp(0.0, 1.0)) * 255.0).round() as u8;
        let b8 = (linear_to_srgb(lin[2].clamp(0.0, 1.0)) * 255.0).round() as u8;
        sdr_img.put_pixel(x, y, Rgb([r8, g8, b8]));
        sdr_lin_q.push([
            srgb_to_linear(r8 as f32 / 255.0),
            srgb_to_linear(g8 as f32 / 255.0),
            srgb_to_linear(b8 as f32 / 255.0),
        ]);
    }
    (sdr_img, sdr_lin_q)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neutral_tonemap_keeps_sdr_and_compresses_hdr() {
        let params = SdrParams::default();
        let lut = params.curve_lut();
        let mid = eval_pixel([0.18, 0.18, 0.18], &params, &lut);
        assert!((mid[0] - 0.18).abs() < 0.05, "midtone preserved: {mid:?}");
        let bright = eval_pixel([4.0, 4.0, 4.0], &params, &lut);
        assert!(
            bright[0] > 0.7 && bright[0] <= 1.0,
            "HDR compressed: {bright:?}"
        );
    }

    #[test]
    fn freeform_curve_lut_is_monotone_and_interpolates_points() {
        let params = SdrParams {
            curve_points: vec![(0.0, 0.0), (0.3, 0.2), (0.7, 0.85), (1.0, 1.0)],
            ..Default::default()
        };
        let lut = params.curve_lut();
        assert!((lut[0] - 0.0).abs() < 1e-5);
        assert!((lut[255] - 1.0).abs() < 1e-5);
        // Must remain monotonically non-decreasing without ringing
        for w in lut.windows(2) {
            assert!(w[1] >= w[0] - 1e-5, "non-monotone segment: {w:?}");
        }
        // Must pass close to interior control points
        assert!((lut[(0.3 * 255.0) as usize] - 0.2).abs() < 0.02);
        assert!((lut[(0.7 * 255.0) as usize] - 0.85).abs() < 0.02);
    }

    #[test]
    fn vibrance_and_hue_preserve_affect_output_predictably() {
        let base = SdrParams::default();
        let lut = base.curve_lut();

        // Vibrance boosts muted color more than already-saturated color
        let muted = [0.22, 0.18, 0.16];
        let mut vib_p = base.clone();
        vib_p.vibrance = 0.8;
        let m0 = eval_pixel(muted, &base, &lut);
        let m1 = eval_pixel(muted, &vib_p, &lut);
        assert!(
            (m1[0] - m1[2]) > (m0[0] - m0[2]),
            "vibrance must widen chroma spread on muted color"
        );

        // Higher highlight_hue_preserve preserves orange/red ratio in bright highlights
        let sunset = [5.0, 2.0, 0.4];
        let mut p_low = base.clone();
        p_low.highlight_hue_preserve = 0.0;
        let mut p_high = base.clone();
        p_high.highlight_hue_preserve = 1.0;
        let s_low = eval_pixel(sunset, &p_low, &lut);
        let s_high = eval_pixel(sunset, &p_high, &lut);
        assert!(
            (s_high[0] - s_high[2]) > (s_low[0] - s_low[2]),
            "hue preservation must keep stronger chroma in bright highlights: low={s_low:?}, high={s_high:?}"
        );
    }

    #[test]
    fn local_mask_adjusts_only_masked_region() {
        let mut grad = MaskLayer::new_linear_gradient(1, "Top".into());
        grad.kind = crate::masks::MaskKind::LinearGradient {
            start: [0.5, 0.0],
            end: [0.5, 0.5],
        };
        grad.adjustments.exposure_ev = 1.5;

        let base = SdrParams::default();
        let mut masked = base.clone();
        masked.masks.push(grad);
        let lut = base.curve_lut();

        let neutral_px = [0.18, 0.18, 0.18];
        let unmasked_ref = eval_pixel(neutral_px, &base, &lut);
        let top_px = eval_pixel_at(neutral_px, 0.5, 0.05, 1.5, &masked, &lut);
        let bot_px = eval_pixel_at(neutral_px, 0.5, 0.90, 1.5, &masked, &lut);

        assert!(
            top_px[0] > unmasked_ref[0] * 1.8,
            "masked top should be much brighter: top={top_px:?}, ref={unmasked_ref:?}"
        );
        assert!(
            (bot_px[0] - unmasked_ref[0]).abs() < 1e-5,
            "unmasked bottom should be unchanged: bot={bot_px:?}, ref={unmasked_ref:?}"
        );
    }

    #[test]
    fn soft_gamut_compress_preserves_in_gamut_and_rolls_in_wide_gamut() {
        // In-gamut skin/neutral color must be completely untouched
        let in_gamut = [0.45, 0.32, 0.25];
        let out = soft_gamut_compress(in_gamut, 1.0);
        for c in 0..3 {
            assert!((out[c] - in_gamut[c]).abs() < 1e-6);
        }

        // Two distinct out-of-gamut P3/BT.2020 reds (negative G/B in sRGB) must stay distinct
        // instead of collapsing to the same hard-clipped [1.0, 0.0, 0.0]
        let oog_a = [1.0, -0.05, -0.02];
        let oog_b = [1.0, -0.35, -0.15];
        let ca = soft_gamut_compress(oog_a, 1.0);
        let cb = soft_gamut_compress(oog_b, 1.0);
        assert!(ca[1] >= 0.0 && cb[1] >= 0.0);
        assert!(
            ca[1] > cb[1] + 0.01,
            "gradations in out-of-gamut reds must stay distinct: a={ca:?}, b={cb:?}"
        );
    }

    #[test]
    fn whites_blacks_and_white_balance_behave_predictably() {
        let base = SdrParams::default();
        let lut = base.curve_lut();

        // Whites/Blacks identity at 0
        assert!((apply_whites_blacks(0.5, 0.0, 0.0) - 0.5).abs() < 1e-6);
        assert!(apply_whites_blacks(0.85, 0.8, 0.0) > 0.95);
        assert!(apply_whites_blacks(0.05, 0.0, -0.8) < 0.01);
        assert!(apply_whites_blacks(0.0, 0.0, 0.5) > 0.05);

        // Warm temperature shifts R > B while preserving neutral gray luminance
        let mut warm = base.clone();
        warm.temperature = 0.8;
        let gray = [0.2, 0.2, 0.2];
        let g0 = eval_pixel(gray, &base, &lut);
        let gw = eval_pixel(gray, &warm, &lut);
        let w = base.sdr_primaries.luma_weights();
        let y0 = w[0] * g0[0] + w[1] * g0[1] + w[2] * g0[2];
        let yw = w[0] * gw[0] + w[1] * gw[1] + w[2] * gw[2];
        assert!(
            gw[0] > gw[2] * 1.3,
            "warm shift should increase R/B: {gw:?}"
        );
        assert!(
            (yw - y0).abs() < 0.02,
            "temperature should keep mid-gray luminance nearly constant: y0={y0}, yw={yw}"
        );
    }
}
