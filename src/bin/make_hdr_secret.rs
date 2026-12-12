//! Generate `hdr_secret.jpg` and `hdr_secret.avif`: a simple white card on a
//! dark background where the bold text "HDR" is 100% invisible in SDR (flat
//! white 255,255,255) and only becomes visible in Ultra-HDR mode (+2.6 EV).

use gainmapexporter::colorspace::ColorPrimaries;
use gainmapexporter::export::avif::{self, AvifExportOptions};
use gainmapexporter::export::gainmap_gen::{synthesize, GainMapConfig, GainMapMode};
use gainmapexporter::export::jpeg::{self, JpegExportOptions};
use gainmapexporter::hdr_image::HdrImage;
use gainmapexporter::tonemap::{SdrParams, ToneMapper};
use std::path::PathBuf;

/// Returns `true` if `(x, y)` lies inside the bold geometric letters "HDR".
fn is_hdr_text(x: u32, y: u32) -> bool {
    // Letters live in y = 170..430 (height 260), stroke thickness = 44 px
    let y0 = 170u32;
    let y1 = 430u32;
    let t = 44u32;
    if y < y0 || y >= y1 {
        return false;
    }
    let ly = y - y0; // 0..260
    let h = y1 - y0; // 260

    // --- 'H': x = 230..410 (width 180) ---
    if (230..410).contains(&x) {
        let lx = x - 230;
        let left_bar = lx < t;
        let right_bar = lx >= 180 - t;
        let mid_bar = ly >= (h / 2 - t / 2) && ly < (h / 2 + t / 2);
        return left_bar || right_bar || mid_bar;
    }

    // --- 'D': x = 500..690 (width 190) ---
    if (500..690).contains(&x) {
        let lx = x - 500;
        if lx < t {
            return true; // left vertical stem
        }
        // Semi-circular outer/inner right bowl centered at (60, 130)
        let cx = 60.0f32;
        let cy = (h as f32) * 0.5;
        let dx = (lx as f32 - cx).max(0.0);
        let dy = ly as f32 - cy;
        let r = (dx * dx + dy * dy).sqrt();
        let r_outer = cy; // 130
        let r_inner = cy - t as f32; // 86
        let in_stem_bars = lx < 60 && (ly < t || ly >= h - t);
        let in_arc = lx >= 60 && r <= r_outer && r >= r_inner;
        return in_stem_bars || in_arc;
    }

    // --- 'R': x = 780..970 (width 190) ---
    if (780..970).contains(&x) {
        let lx = x - 780;
        if lx < t {
            return true; // left vertical stem
        }
        // Upper bowl (ly in 0..150, center at (82, 75), outer radius 75)
        let bowl_h = 152.0f32;
        let cy = bowl_h * 0.5; // 76
        let cx = 104.0f32;
        if (ly as f32) < bowl_h {
            let in_bars = (lx as f32) < cx && (ly < t || (ly as f32) >= bowl_h - t as f32);
            let dx = (lx as f32 - cx).max(0.0);
            let dy = ly as f32 - cy;
            let r = (dx * dx + dy * dy).sqrt();
            let in_arc = (lx as f32) >= cx && r <= cy && r >= (cy - t as f32);
            if in_bars || in_arc {
                return true;
            }
        }
        // Diagonal leg from (95, 135) to (185, 260)
        if ly >= 130 {
            let frac = (ly as f32 - 130.0) / (h as f32 - 130.0);
            let leg_center = 90.0 + frac * 76.0;
            if ((lx as f32) - leg_center).abs() <= (t as f32) * 0.55 {
                return true;
            }
        }
    }

    false
}

fn main() {
    let out_dir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));

    let w = 1200u32;
    let h = 600u32;
    let mut pixels = vec![[0.05f32, 0.05, 0.05]; (w * h) as usize];

    // Central white card (linear 1.0 = SDR white) with "HDR" text at linear 6.0 (+2.58 EV)
    let card_x0 = 120u32;
    let card_x1 = w - 120;
    let card_y0 = 80u32;
    let card_y1 = h - 80;
    let hdr_peak = 6.0f32; // +2.58 EV (~1218 cd/m²)

    for y in card_y0..card_y1 {
        for x in card_x0..card_x1 {
            let v = if is_hdr_text(x, y) { hdr_peak } else { 1.0 };
            pixels[(y * w + x) as usize] = [v, v, v];
        }
    }

    let hdr = HdrImage {
        width: w,
        height: h,
        pixels,
        primaries: ColorPrimaries::Srgb,
        source_format: "Synthetic HDR Text".into(),
        source_color_space: Some("sRGB".into()),
        is_sdr_only: false,
    };

    // LinearClamp maps both card (1.0) and "HDR" text (6.0) to identical SDR white (255,255,255)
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

    let jpg_path = out_dir.join("hdr_secret.jpg");
    let jpg = jpeg::encode(
        &synth,
        JpegExportOptions {
            base_quality: 95,
            gainmap_quality: 92,
        },
    )
    .expect("JPEG encode failed");
    std::fs::write(&jpg_path, &jpg).expect("write hdr_secret.jpg failed");
    println!(
        "JPEG: {} ({:.1} KB, Gain {:+.2}..{:+.2} EV)",
        jpg_path.display(),
        jpg.len() as f64 / 1024.0,
        synth.metadata.gain_map_min,
        synth.metadata.gain_map_max
    );

    let avif_path = out_dir.join("hdr_secret.avif");
    let avif_bytes = avif::encode(
        &synth,
        AvifExportOptions {
            base_quality: 90.0,
            gainmap_quality: 88.0,
            speed: 6,
        },
    )
    .expect("AVIF encode failed");
    std::fs::write(&avif_path, &avif_bytes).expect("write hdr_secret.avif failed");
    println!(
        "AVIF: {} ({:.1} KB, Gain {:+.2}..{:+.2} EV)",
        avif_path.display(),
        avif_bytes.len() as f64 / 1024.0,
        synth.metadata.gain_map_min,
        synth.metadata.gain_map_max
    );
}
