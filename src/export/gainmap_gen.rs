//! ISO 21496-1 gain-map computation from a linear [`HdrImage`] and a tone-mapped SDR base.

use crate::colorspace::ColorPrimaries;
use crate::gainmap::{ChannelParams, GainCurve, GainMapMetadata};
use crate::hdr_image::HdrImage;
use crate::iso21496_meta;
use crate::tonemap::{self, SdrParams};
use image::RgbImage;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GainMapMode {
    /// 1-channel grayscale gain map (smallest file size, universal compatibility).
    Mono,
    /// 3-channel RGB gain map (can also recover Display P3 gamut from an sRGB base).
    Rgb,
}

#[derive(Clone, Debug)]
pub struct GainMapConfig {
    pub mode: GainMapMode,
    /// Downscale factor for the gain map (`1`, `2`, or `4`).
    pub downscale: u32,
    /// ISO 21496-1 offset (`1/64 = 0.015625` standard).
    pub offset: f32,
    /// Target HDR primaries (`DisplayP3` or `Srgb`).
    pub hdr_primaries: ColorPrimaries,
    /// Optional explicit upper HDR headroom cap in EV (`None` = outlier-robust P99.98 auto cap).
    pub max_headroom_ev: Option<f32>,
}

impl Default for GainMapConfig {
    fn default() -> Self {
        Self {
            mode: GainMapMode::Mono,
            downscale: 2,
            offset: 1.0 / 64.0,
            hdr_primaries: ColorPrimaries::DisplayP3,
            max_headroom_ev: None,
        }
    }
}

/// Compute outlier-robust `[min, max]` bounds (P0.02 .. P99.98) on a strided sample so
/// single-pixel EXR fireflies do not waste 8-bit gain-map quantization precision.
fn robust_bounds(vals: &[f32]) -> (f32, f32) {
    if vals.is_empty() {
        return (0.0, 0.01);
    }
    let step = (vals.len() / 200_000).max(1);
    let mut sample: Vec<f32> = vals
        .iter()
        .step_by(step)
        .copied()
        .filter(|v| v.is_finite())
        .collect();
    if sample.is_empty() {
        return (0.0, 0.01);
    }
    sample.sort_by(|a, b| a.total_cmp(b));
    let n = sample.len();
    let lo_idx = if n >= 5000 {
        (n as f64 * 0.0002) as usize
    } else {
        0
    };
    let hi_idx = if n >= 5000 {
        ((n - 1) as f64 * 0.9998).round() as usize
    } else {
        n - 1
    };
    (sample[lo_idx.min(n - 1)], sample[hi_idx.min(n - 1)])
}

pub enum GainMapPixels {
    Mono(Vec<u8>),
    Rgb(Vec<u8>),
}

/// Complete synthesized SDR base + quantized gain map + ISO 21496-1 metadata,
/// ready to be written as Ultra-HDR JPEG or HDR AVIF.
pub struct SynthesizedGainMap {
    pub sdr_base: RgbImage,
    pub sdr_primaries: ColorPrimaries,
    pub hdr_primaries: ColorPrimaries,
    pub gm_width: u32,
    pub gm_height: u32,
    pub gm_pixels: GainMapPixels,
    pub metadata: GainMapMetadata,
    pub iso21496_bytes: Vec<u8>,
}

/// Synthesize an SDR base image and exact ISO 21496-1 gain map that reconstructs `hdr`.
pub fn synthesize(
    hdr: &HdrImage,
    sdr_params: &SdrParams,
    cfg: &GainMapConfig,
) -> SynthesizedGainMap {
    let (sdr_base, sdr_lin_q) = tonemap::render_sdr(hdr, sdr_params);
    let w = hdr.width;
    let h = hdr.height;
    let n = (w as usize) * (h as usize);
    let off = cfg.offset.max(1e-5);
    let ds = cfg.downscale.clamp(1, 4);
    let gw = (w / ds).max(1);
    let gh = (h / ds).max(1);

    let sdr_prim = sdr_params.sdr_primaries;
    // For Mono gain maps, evaluate in the base color space (standard ISO 21496-1).
    let hdr_prim = match cfg.mode {
        GainMapMode::Mono => sdr_prim,
        GainMapMode::Rgb => cfg.hdr_primaries,
    };
    let use_base_cs = sdr_prim == hdr_prim;

    let stats = hdr.stats();
    let base_headroom = stats.headroom_ev.max(0.01);
    let alt_headroom = match cfg.max_headroom_ev {
        Some(cap) => base_headroom.min(cap.max(0.1)),
        None => base_headroom,
    };

    match cfg.mode {
        GainMapMode::Mono => {
            let luma_w = sdr_prim.luma_weights();
            let mut log2_g = vec![0.0f32; n];
            let max_lin_cap = cfg.max_headroom_ev.map(|ev| 2f32.powf(ev.max(0.1)));

            for i in 0..n {
                let hdr_rgb = HdrImage::convert_rgb(hdr.pixels[i], hdr.primaries, sdr_prim)
                    .map(|v| v.max(0.0));
                let mut y_hdr =
                    (luma_w[0] * hdr_rgb[0] + luma_w[1] * hdr_rgb[1] + luma_w[2] * hdr_rgb[2])
                        .max(0.0);
                if let Some(cap) = max_lin_cap {
                    y_hdr = y_hdr.min(cap);
                }
                let sdr_rgb = sdr_lin_q[i];
                let y_sdr =
                    (luma_w[0] * sdr_rgb[0] + luma_w[1] * sdr_rgb[1] + luma_w[2] * sdr_rgb[2])
                        .max(0.0);
                log2_g[i] = ((y_hdr + off) / (y_sdr + off)).max(1e-4).log2();
            }
            let (g_min, mut g_max) = robust_bounds(&log2_g);
            if (g_max - g_min).abs() < 1e-4 {
                g_max = g_min + 0.01;
            }
            let span = g_max - g_min;

            // Box-filter downsample to (gw, gh)
            let mut gm_u8 = vec![0u8; (gw as usize) * (gh as usize)];
            for gy in 0..gh {
                let y0 = (gy * h / gh).min(h - 1);
                let y1 = (((gy + 1) * h / gh).min(h)).max(y0 + 1);
                for gx in 0..gw {
                    let x0 = (gx * w / gw).min(w - 1);
                    let x1 = (((gx + 1) * w / gw).min(w)).max(x0 + 1);
                    let mut sum = 0.0f32;
                    let mut cnt = 0.0f32;
                    for sy in y0..y1 {
                        for sx in x0..x1 {
                            sum += log2_g[(sy * w + sx) as usize];
                            cnt += 1.0;
                        }
                    }
                    let avg = sum / cnt.max(1.0);
                    let norm = ((avg - g_min) / span).clamp(0.0, 1.0);
                    gm_u8[(gy * gw + gx) as usize] = (norm * 255.0).round() as u8;
                }
            }

            let iso_bytes = iso21496_meta::write_annex_c2_mono(
                g_min as f64,
                g_max as f64,
                1.0,
                off as f64,
                off as f64,
                0.0,
                alt_headroom as f64,
            );
            let metadata = GainMapMetadata {
                version: "1.0".into(),
                gain_map_min: g_min,
                gain_map_max: g_max,
                gamma: 1.0,
                offset_sdr: off,
                offset_hdr: off,
                hdr_capacity_min: 0.0,
                hdr_capacity_max: alt_headroom,
                base_rendition_is_hdr: false,
                weight: None,
                multichannel: false,
                channels: None,
                use_base_colour_space: true,
                curve: GainCurve::Iso21496,
            };
            SynthesizedGainMap {
                sdr_base,
                sdr_primaries: sdr_prim,
                hdr_primaries: hdr_prim,
                gm_width: gw,
                gm_height: gh,
                gm_pixels: GainMapPixels::Mono(gm_u8),
                metadata,
                iso21496_bytes: iso_bytes,
            }
        }
        GainMapMode::Rgb => {
            let mut log2_g = vec![[0.0f32; 3]; n];
            let max_lin_cap = cfg.max_headroom_ev.map(|ev| 2f32.powf(ev.max(0.1)));

            for i in 0..n {
                let mut hdr_rgb = HdrImage::convert_rgb(hdr.pixels[i], hdr.primaries, hdr_prim)
                    .map(|v| v.max(0.0));
                if let Some(cap) = max_lin_cap {
                    let peak = hdr_rgb[0].max(hdr_rgb[1]).max(hdr_rgb[2]);
                    if peak > cap {
                        let s = cap / peak;
                        hdr_rgb = [hdr_rgb[0] * s, hdr_rgb[1] * s, hdr_rgb[2] * s];
                    }
                }
                let sdr_in_hdr =
                    HdrImage::convert_rgb(sdr_lin_q[i], sdr_prim, hdr_prim).map(|v| v.max(0.0));
                let mut g = [0.0f32; 3];
                for c in 0..3 {
                    g[c] = ((hdr_rgb[c] + off) / (sdr_in_hdr[c] + off))
                        .max(1e-4)
                        .log2();
                }
                log2_g[i] = g;
            }
            let mut g_min = [0.0f32; 3];
            let mut g_max = [0.0f32; 3];
            for c in 0..3 {
                let ch_vals: Vec<f32> = log2_g.iter().map(|p| p[c]).collect();
                let (lo, mut hi) = robust_bounds(&ch_vals);
                if (hi - lo).abs() < 1e-4 {
                    hi = lo + 0.01;
                }
                g_min[c] = lo;
                g_max[c] = hi;
            }

            let mut gm_rgb = vec![0u8; (gw as usize) * (gh as usize) * 3];
            for gy in 0..gh {
                let y0 = (gy * h / gh).min(h - 1);
                let y1 = (((gy + 1) * h / gh).min(h)).max(y0 + 1);
                for gx in 0..gw {
                    let x0 = (gx * w / gw).min(w - 1);
                    let x1 = (((gx + 1) * w / gw).min(w)).max(x0 + 1);
                    let mut sum = [0.0f32; 3];
                    let mut cnt = 0.0f32;
                    for sy in y0..y1 {
                        for sx in x0..x1 {
                            let p = log2_g[(sy * w + sx) as usize];
                            sum[0] += p[0];
                            sum[1] += p[1];
                            sum[2] += p[2];
                            cnt += 1.0;
                        }
                    }
                    let dst = ((gy * gw + gx) * 3) as usize;
                    for c in 0..3 {
                        let avg = sum[c] / cnt.max(1.0);
                        let norm = ((avg - g_min[c]) / (g_max[c] - g_min[c])).clamp(0.0, 1.0);
                        gm_rgb[dst + c] = (norm * 255.0).round() as u8;
                    }
                }
            }

            let iso_bytes = iso21496_meta::write_annex_c2_rgb(
                [g_min[0] as f64, g_min[1] as f64, g_min[2] as f64],
                [g_max[0] as f64, g_max[1] as f64, g_max[2] as f64],
                [1.0; 3],
                [off as f64; 3],
                [off as f64; 3],
                0.0,
                alt_headroom as f64,
                use_base_cs,
            );
            let channels = std::array::from_fn(|c| ChannelParams {
                gain_map_min: g_min[c],
                gain_map_max: g_max[c],
                gamma: 1.0,
                offset_sdr: off,
                offset_hdr: off,
            });
            let metadata = GainMapMetadata {
                version: "1.0".into(),
                gain_map_min: g_min[0],
                gain_map_max: g_max[0],
                gamma: 1.0,
                offset_sdr: off,
                offset_hdr: off,
                hdr_capacity_min: 0.0,
                hdr_capacity_max: alt_headroom,
                base_rendition_is_hdr: false,
                weight: None,
                multichannel: true,
                channels: Some(channels),
                use_base_colour_space: use_base_cs,
                curve: GainCurve::Iso21496,
            };
            SynthesizedGainMap {
                sdr_base,
                sdr_primaries: sdr_prim,
                hdr_primaries: hdr_prim,
                gm_width: gw,
                gm_height: gh,
                gm_pixels: GainMapPixels::Rgb(gm_rgb),
                metadata,
                iso21496_bytes: iso_bytes,
            }
        }
    }
}
