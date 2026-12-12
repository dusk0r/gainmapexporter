//! Headless CLI (`gmexport`) for converting HDR master images (16/32-bit TIFF,
//! OpenEXR, 8-bit Ultra-HDR) into web-optimized Ultra-HDR JPEG or HDR AVIF.

use gainmapexporter::colorspace::ColorPrimaries;
use gainmapexporter::export::avif::{self, AvifExportOptions};
use gainmapexporter::export::gainmap_gen::{self, GainMapConfig, GainMapMode};
use gainmapexporter::export::jpeg::{self, JpegExportOptions};
use gainmapexporter::input;
use gainmapexporter::tonemap::{SdrParams, ToneMapper};
use std::path::PathBuf;

fn print_usage() {
    eprintln!(
        "Verwendung: gmexport <input> -o <output.jpg|output.avif> [Optionen]\n\
         \n\
         Optionen:\n\
           --max-edge <px>       Maximale Kantenlänge fürs Web (0 = Original, Default: 0)\n\
           --quality <1..100>    Qualität Basisbild (Default: 85 JPEG / 75 AVIF)\n\
           --gm-quality <1..100> Qualität Gain Map (Default: 80 JPEG / 70 AVIF)\n\
           --tonemap <mode>      neutral | reinhard | aces | agx | clamp (Default: neutral)\n\
           --exposure <EV>       Belichtung in EV (Default: automatisch)\n\
           --contrast <f>        Kontrast (0.5..2.0, Default: 1.0)\n\
           --highlights <f>      Lichter (-1.0..+1.0, Default: 0.0)\n\
           --shadows <f>         Schatten (-1.0..+1.0, Default: 0.0)\n\
           --saturation <f>      Sättigung (0.0..2.0, Default: 1.0)\n\
           --vibrance <f>        Dynamik (-1.0..+1.0, Default: 0.0)\n\
           --hue-preserve <f>    Farb-Erhalt Lichter (0.0..1.0, Default: 0.35)\n\
           --white-point <f>     Roll-Off / Weisspunkt (1.2..16.0, Default: auto)\n\
           --max-headroom <EV>   Max. HDR-Headroom-Limit in EV (Default: auto P99.98)\n\
           --sdr-space <cs>      srgb | p3 (Default: srgb)\n\
           --gm-mode <m>         mono | rgb (Default: mono)\n\
           --gm-scale <1|2|4>    Gain-Map-Skalierung (Default: 2)\n\
           --avif-speed <1..10>  AVIF-Encode-Speed (Default: 6)"
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        print_usage();
        std::process::exit(if args.is_empty() { 2 } else { 0 });
    }

    let mut input_path: Option<PathBuf> = None;
    let mut output_path: Option<PathBuf> = None;
    let mut max_edge: u32 = 0;
    let mut quality: Option<u8> = None;
    let mut gm_quality: Option<u8> = None;
    let mut tm_mode = ToneMapper::Neutral;
    let mut exposure_override: Option<f32> = None;
    let mut contrast = 1.0f32;
    let mut highlights = 0.0f32;
    let mut shadows = 0.0f32;
    let mut saturation = 1.0f32;
    let mut vibrance = 0.0f32;
    let mut hue_preserve = 0.35f32;
    let mut white_point_override: Option<f32> = None;
    let mut max_headroom_ev: Option<f32> = None;
    let mut sdr_space = ColorPrimaries::Srgb;
    let mut gm_mode = GainMapMode::Mono;
    let mut gm_scale = 2u32;
    let mut avif_speed = 6u8;

    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let next = |i: &mut usize| -> String {
            *i += 1;
            args.get(*i).cloned().unwrap_or_else(|| {
                eprintln!("Fehlender Wert für {a}");
                std::process::exit(2);
            })
        };
        match a {
            "-o" | "--output" => output_path = Some(PathBuf::from(next(&mut i))),
            "--max-edge" => max_edge = next(&mut i).parse().expect("ungültige --max-edge"),
            "--quality" => quality = Some(next(&mut i).parse().expect("ungültige --quality")),
            "--gm-quality" => {
                gm_quality = Some(next(&mut i).parse().expect("ungültige --gm-quality"))
            }
            "--tonemap" => {
                tm_mode = match next(&mut i).to_ascii_lowercase().as_str() {
                    "neutral" => ToneMapper::Neutral,
                    "reinhard" => ToneMapper::ReinhardExtended,
                    "aces" => ToneMapper::AcesFilmic,
                    "agx" => ToneMapper::AgX,
                    "clamp" => ToneMapper::LinearClamp,
                    other => {
                        eprintln!("Unbekannter Tone-Mapper: {other}");
                        std::process::exit(2);
                    }
                };
            }
            "--exposure" => {
                exposure_override = Some(next(&mut i).parse().expect("ungültige --exposure"))
            }
            "--contrast" => contrast = next(&mut i).parse().expect("ungültiger --contrast"),
            "--highlights" => highlights = next(&mut i).parse().expect("ungültige --highlights"),
            "--shadows" => shadows = next(&mut i).parse().expect("ungültige --shadows"),
            "--saturation" => saturation = next(&mut i).parse().expect("ungültige --saturation"),
            "--vibrance" => vibrance = next(&mut i).parse().expect("ungültige --vibrance"),
            "--hue-preserve" => {
                hue_preserve = next(&mut i).parse().expect("ungültiger --hue-preserve")
            }
            "--white-point" => {
                white_point_override = Some(next(&mut i).parse().expect("ungültiger --white-point"))
            }
            "--max-headroom" => {
                max_headroom_ev = Some(next(&mut i).parse().expect("ungültiger --max-headroom"))
            }
            "--sdr-space" => {
                sdr_space = match next(&mut i).to_ascii_lowercase().as_str() {
                    "srgb" => ColorPrimaries::Srgb,
                    "p3" | "displayp3" => ColorPrimaries::DisplayP3,
                    other => {
                        eprintln!("Unbekannter --sdr-space: {other}");
                        std::process::exit(2);
                    }
                };
            }
            "--gm-mode" => {
                gm_mode = match next(&mut i).to_ascii_lowercase().as_str() {
                    "mono" => GainMapMode::Mono,
                    "rgb" => GainMapMode::Rgb,
                    other => {
                        eprintln!("Unbekannter --gm-mode: {other}");
                        std::process::exit(2);
                    }
                };
            }
            "--gm-scale" => gm_scale = next(&mut i).parse().expect("ungültige --gm-scale"),
            "--avif-speed" => avif_speed = next(&mut i).parse().expect("ungültiger --avif-speed"),
            _ if !a.starts_with('-') && input_path.is_none() => {
                input_path = Some(PathBuf::from(a));
            }
            other => {
                eprintln!("Unbekannte Option: {other}");
                print_usage();
                std::process::exit(2);
            }
        }
        i += 1;
    }

    let in_path = input_path.unwrap_or_else(|| {
        print_usage();
        std::process::exit(2);
    });
    let out_path = output_path.unwrap_or_else(|| {
        eprintln!("Bitte Ausgabe mit -o <datei.jpg|datei.avif> angeben.");
        std::process::exit(2);
    });

    let mut hdr = input::load(&in_path).unwrap_or_else(|e| {
        eprintln!("Fehler beim Laden von {}: {e}", in_path.display());
        std::process::exit(1);
    });
    let stats = hdr.stats();
    println!(
        "Eingabe: {} ({}×{}, {}, Farbraum: {}, Headroom: {:+.2} EV, HDR-Pixel: {:.1}%)",
        in_path.display(),
        hdr.width,
        hdr.height,
        hdr.source_format,
        hdr.source_color_space
            .as_deref()
            .unwrap_or(hdr.primaries.short_label()),
        stats.headroom_ev,
        stats.hdr_pixel_percent
    );
    if hdr.is_sdr_only {
        eprintln!(
            "Warnung: Eingabedatei ist reines 8-Bit-SDR ohne Gain Map (kein HDR-Headroom vorhanden)."
        );
    }

    if max_edge > 0 {
        hdr = hdr.resize_max_edge(max_edge);
    }

    let mut sdr_params = SdrParams::auto_for(&stats, sdr_space);
    sdr_params.tone_mapper = tm_mode;
    if let Some(ev) = exposure_override {
        sdr_params.exposure_ev = ev;
    }
    sdr_params.contrast = contrast;
    sdr_params.highlights = highlights;
    sdr_params.shadows = shadows;
    sdr_params.saturation = saturation;
    sdr_params.vibrance = vibrance;
    sdr_params.highlight_hue_preserve = hue_preserve;
    if let Some(wp) = white_point_override {
        sdr_params.white_point = wp;
    }

    let hdr_primaries = if hdr.primaries == ColorPrimaries::Srgb {
        ColorPrimaries::Srgb
    } else {
        ColorPrimaries::DisplayP3
    };
    let gm_cfg = GainMapConfig {
        mode: gm_mode,
        downscale: gm_scale,
        hdr_primaries,
        max_headroom_ev,
        ..Default::default()
    };

    let synth = gainmap_gen::synthesize(&hdr, &sdr_params, &gm_cfg);
    let is_avif = out_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("avif"));

    let out_bytes = if is_avif {
        let opts = AvifExportOptions {
            base_quality: quality.unwrap_or(75) as f32,
            gainmap_quality: gm_quality.unwrap_or(70) as f32,
            speed: avif_speed,
        };
        avif::encode(&synth, opts)
    } else {
        let opts = JpegExportOptions {
            base_quality: quality.unwrap_or(85),
            gainmap_quality: gm_quality.unwrap_or(80),
        };
        jpeg::encode(&synth, opts)
    }
    .unwrap_or_else(|e| {
        eprintln!("Export fehlgeschlagen: {e}");
        std::process::exit(1);
    });

    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    std::fs::write(&out_path, &out_bytes).unwrap_or_else(|e| {
        eprintln!("Schreibfehler {}: {e}", out_path.display());
        std::process::exit(1);
    });
    println!(
        "Exportiert: {} ({}×{}, {:.1} KB, Gain Map {}×{} [{:+.2} .. {:+.2} EV])",
        out_path.display(),
        hdr.width,
        hdr.height,
        out_bytes.len() as f64 / 1024.0,
        synth.gm_width,
        synth.gm_height,
        synth.metadata.gain_map_min,
        synth.metadata.gain_map_max
    );
}
