//! Generate a calibrated synthetic Ultra-HDR JPEG (`test_ultrahdr.jpg`) to
//! unmistakably verify Ultra-HDR rendering on Android / Google Photos / Chrome.
//!
//! Layout (`1600x900`, dark neutral background for maximum OLED headroom):
//! - Top row: 5 white blocks at 0 EV (SDR white), +1 EV, +2 EV, +3 EV, +3.5 EV.
//!   In SDR all 5 blocks are identical pure white (255, 255, 255); with working
//!   Ultra-HDR each block visibly glows brighter than the previous one.
//! - Bottom row: smooth HDR ramp (0.0 -> +3.0 EV) and 3 glowing HDR color bars
//!   (Red, Green, Blue at +2.5 EV).

use gainmapexporter::colorspace::ColorPrimaries;
use gainmapexporter::export::gainmap_gen::{synthesize, GainMapConfig, GainMapMode};
use gainmapexporter::export::jpeg::{encode, JpegExportOptions};
use gainmapexporter::hdr_image::HdrImage;
use gainmapexporter::tonemap::{SdrParams, ToneMapper};
use std::path::PathBuf;

fn main() {
    let out_path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("test_ultrahdr.jpg"));

    let w = 1600u32;
    let h = 900u32;
    let mut pixels = vec![[0.06f32, 0.06, 0.06]; (w * h) as usize];

    // 5 calibrated white steps: 0 EV (1x), +1 EV (2x), +2 EV (4x), +3 EV (8x), +3.5 EV (11.3x)
    let ev_steps = [0.0f32, 1.0, 2.0, 3.0, 3.5];
    let margin_x = 80u32;
    let gap = 32u32;
    let box_w = (w - 2 * margin_x - 4 * gap) / 5;
    let box_y0 = 100u32;
    let box_y1 = 420u32;

    for (i, &ev) in ev_steps.iter().enumerate() {
        let lin = 2f32.powf(ev);
        let x0 = margin_x + (i as u32) * (box_w + gap);
        let x1 = x0 + box_w;
        for y in box_y0..box_y1 {
            for x in x0..x1 {
                pixels[(y * w + x) as usize] = [lin, lin, lin];
            }
        }
    }

    // Smooth HDR ramp (0.0 -> 8.0 linear) in the middle-bottom band
    let ramp_y0 = 500u32;
    let ramp_y1 = 640u32;
    for y in ramp_y0..ramp_y1 {
        for x in margin_x..(w - margin_x) {
            let t = (x - margin_x) as f32 / (w - 2 * margin_x) as f32;
            let lin = (2f32.powf(t * 5.0 - 2.0)).clamp(0.0, 8.0); // 0.25 .. 8.0 (-2 EV .. +3 EV)
            pixels[(y * w + x) as usize] = [lin, lin, lin];
        }
    }

    // 3 HDR primary color bars at +2.5 EV (5.66x) at the bottom
    let bar_y0 = 700u32;
    let bar_y1 = 820u32;
    let bar_w = (w - 2 * margin_x - 2 * gap) / 3;
    let colors = [
        [5.66f32, 0.25, 0.25],
        [0.25, 5.66, 0.25],
        [0.25, 0.25, 5.66],
    ];
    for (i, &col) in colors.iter().enumerate() {
        let x0 = margin_x + (i as u32) * (bar_w + gap);
        let x1 = x0 + bar_w;
        for y in bar_y0..bar_y1 {
            for x in x0..x1 {
                pixels[(y * w + x) as usize] = col;
            }
        }
    }

    let hdr = HdrImage {
        width: w,
        height: h,
        pixels,
        primaries: ColorPrimaries::Srgb,
        source_format: "Synthetic HDR Test".into(),
        source_color_space: Some("sRGB".into()),
        is_sdr_only: false,
    };

    // LinearClamp keeps all 5 top boxes at identical SDR white (255, 255, 255),
    // so the brightness steps ONLY appear when Ultra-HDR gain map rendering is active!
    let sdr_params = SdrParams {
        tone_mapper: ToneMapper::LinearClamp,
        exposure_ev: 0.0,
        sdr_primaries: ColorPrimaries::Srgb,
        ..Default::default()
    };
    let gm_cfg = GainMapConfig {
        mode: GainMapMode::Mono,
        downscale: 1,
        hdr_primaries: ColorPrimaries::Srgb,
        ..Default::default()
    };
    let synth = synthesize(&hdr, &sdr_params, &gm_cfg);
    let jpg = encode(
        &synth,
        JpegExportOptions {
            base_quality: 92,
            gainmap_quality: 90,
        },
    )
    .expect("Ultra-HDR JPEG encode failed");

    std::fs::write(&out_path, &jpg).expect("Failed to write output JPEG");
    println!(
        "Erzeugt: {} ({}x{}, {:.1} KB, Gain Map {:+.2}..{:+.2} EV, HDRCapacityMax {:+.2} EV)",
        out_path.display(),
        w,
        h,
        jpg.len() as f64 / 1024.0,
        synth.metadata.gain_map_min,
        synth.metadata.gain_map_max,
        synth.metadata.hdr_capacity_max,
    );
}
