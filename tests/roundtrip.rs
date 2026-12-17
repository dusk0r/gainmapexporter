//! End-to-end roundtrip tests: synthetic HDR (ROMM/P3/OpenEXR/TIFF) -> tone-mapped SDR +
//! ISO 21496-1 gain map -> Ultra-HDR JPEG & HDR AVIF -> reload and verify HDR reconstruction.

use gainmapexporter::colorspace::ColorPrimaries;
use gainmapexporter::export::avif::{self, AvifExportOptions};
use gainmapexporter::export::gainmap_gen::{self, GainMapConfig, GainMapMode};
use gainmapexporter::export::jpeg::{self, JpegExportOptions};
use gainmapexporter::hdr_image::HdrImage;
use gainmapexporter::{input, model, tonemap::SdrParams};

fn synthetic_hdr_image(w: u32, h: u32, primaries: ColorPrimaries) -> HdrImage {
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let xn = x as f32 / (w - 1).max(1) as f32;
            let yn = y as f32 / (h - 1).max(1) as f32;
            // Left half: SDR midtones; Right half: bright HDR highlights up to 4.0 (+2 EV)
            let p = if xn > 0.55 {
                [3.8, 3.2 * (1.0 - 0.3 * yn), 2.8]
            } else {
                [0.15 + 0.4 * xn, 0.20 + 0.3 * yn, 0.18]
            };
            pixels.push(p);
        }
    }
    HdrImage {
        width: w,
        height: h,
        pixels,
        primaries,
        source_format: "Synthetic".into(),
        source_color_space: Some(primaries.short_label().into()),
        is_sdr_only: false,
    }
}

#[test]
fn jpeg_mono_and_rgb_roundtrip_reconstructs_hdr() {
    let hdr = synthetic_hdr_image(64, 48, ColorPrimaries::ProPhotoRgb);
    let stats = hdr.stats();
    assert!(
        stats.headroom_ev > 1.5,
        "input headroom: {}",
        stats.headroom_ev
    );

    for (mode, sdr_cs, hdr_cs) in [
        (
            GainMapMode::Mono,
            ColorPrimaries::DisplayP3,
            ColorPrimaries::DisplayP3,
        ),
        (
            GainMapMode::Rgb,
            ColorPrimaries::Srgb,
            ColorPrimaries::DisplayP3,
        ),
    ] {
        let sdr_params = SdrParams::auto_for(&stats, sdr_cs);
        let cfg = GainMapConfig {
            mode,
            downscale: 2,
            hdr_primaries: hdr_cs,
            ..Default::default()
        };
        let synth = gainmap_gen::synthesize(&hdr, &sdr_params, &cfg);
        let jpg = jpeg::encode(&synth, JpegExportOptions::default()).expect("JPEG encode");

        let loaded = model::load_from_bytes("out.jpg", &jpg).expect("reload Ultra-HDR JPEG");
        assert_eq!(loaded.format, "JPEG");
        assert!(loaded.gain_map.is_some());
        assert!(loaded.metadata.is_some());
        assert!(loaded.iso21496_raw.is_some());
        if mode == GainMapMode::Rgb {
            assert!(loaded.metadata.as_ref().unwrap().multichannel);
            assert!(!loaded.metadata.as_ref().unwrap().use_base_colour_space);
        }

        let reloaded_hdr = input::load_from_bytes("out.jpg", &jpg).expect("HDR reload");
        let rstats = reloaded_hdr.stats();
        assert!(
            rstats.headroom_ev > 1.3,
            "{mode:?}: reconstructed headroom too low: {}",
            rstats.headroom_ev
        );
    }
}

#[test]
fn avif_tmap_roundtrip_reconstructs_hdr() {
    let hdr = synthetic_hdr_image(64, 48, ColorPrimaries::DisplayP3);
    let stats = hdr.stats();
    let sdr_params = SdrParams::auto_for(&stats, ColorPrimaries::DisplayP3);
    let cfg = GainMapConfig {
        mode: GainMapMode::Mono,
        downscale: 2,
        hdr_primaries: ColorPrimaries::DisplayP3,
        ..Default::default()
    };
    let synth = gainmap_gen::synthesize(&hdr, &sdr_params, &cfg);
    let avif_bytes = avif::encode(
        &synth,
        AvifExportOptions {
            base_quality: 80.0,
            gainmap_quality: 80.0,
            speed: 10,
        },
    )
    .expect("AVIF encode");

    // Verify ISOBMFF container, tmap gain-map item, and ISO 21496-1 metadata directly
    let iso = gainmapexporter::isobmff::parse_container(&avif_bytes).expect("parse AVIF ISOBMFF");
    let matched = iso.find_iso_gain_map(&avif_bytes, &[b"av01"]);
    assert!(matched.gm_item.is_some(), "AVIF gain map item missing");
    let meta = matched
        .metadata
        .expect("AVIF tmap ISO 21496-1 metadata missing");
    assert!(
        meta.hdr_capacity_max > 1.3,
        "AVIF tmap hdr_capacity_max too low: {}",
        meta.hdr_capacity_max
    );
}

#[test]
fn tiff_float32_and_openexr_loaders_preserve_hdr_headroom() {
    // 1. 32-bit float TIFF in memory
    let mut tiff_buf = std::io::Cursor::new(Vec::<u8>::new());
    {
        let mut enc = tiff::encoder::TiffEncoder::new(&mut tiff_buf).unwrap();
        let px: Vec<f32> = vec![0.2, 0.2, 0.2, 4.0, 3.5, 3.0, 0.5, 0.4, 0.3, 2.5, 2.5, 2.5];
        enc.write_image::<tiff::encoder::colortype::RGB32Float>(2, 2, &px)
            .unwrap();
    }
    let decoded_tiff = input::load_from_bytes("test.tif", tiff_buf.get_ref()).expect("TIFF decode");
    assert_eq!((decoded_tiff.width, decoded_tiff.height), (2, 2));
    assert!(decoded_tiff.stats().headroom_ev > 1.5);

    // 2. OpenEXR in memory
    let mut exr_buf = std::io::Cursor::new(Vec::<u8>::new());
    {
        use exr::prelude::*;
        let layer = Layer::new(
            (2, 2),
            LayerAttributes::named("rgb"),
            Encoding::FAST_LOSSLESS,
            SpecificChannels::rgb(|pos: Vec2<usize>| {
                if pos.x() == 1 {
                    (4.0f32, 3.5f32, 3.0f32)
                } else {
                    (0.2f32, 0.2f32, 0.2f32)
                }
            }),
        );
        Image::from_layer(layer)
            .write()
            .to_buffered(&mut exr_buf)
            .unwrap();
    }
    let decoded_exr = input::load_from_bytes("test.exr", exr_buf.get_ref()).expect("EXR decode");
    assert_eq!((decoded_exr.width, decoded_exr.height), (2, 2));
    assert!(decoded_exr.stats().headroom_ev > 1.5);
    assert!(!decoded_exr.is_sdr_only);
}

#[test]
fn sdr_8bit_jpeg_flags_is_sdr_only() {
    let mut jpg = Vec::new();
    jpeg_encoder::Encoder::new(&mut jpg, 90)
        .encode(&[128u8; 4 * 4 * 3], 4, 4, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    let loaded = input::load_from_bytes("plain_sdr.jpg", &jpg).expect("SDR JPEG decode");
    assert!(loaded.is_sdr_only, "plain 8-bit JPEG must set is_sdr_only");
}

#[test]
fn png_16bit_pq_cicp_preserves_hdr_headroom() {
    // Encode a 2x2 16-bit RGB PNG where right pixels have PQ ~0.75 (~1000 cd/m² -> ~4.9x SDR)
    let mut img = image::ImageBuffer::<image::Rgb<u16>, Vec<u16>>::new(2, 2);
    img.put_pixel(0, 0, image::Rgb([30000, 30000, 30000]));
    img.put_pixel(1, 0, image::Rgb([49200, 49200, 49200]));
    img.put_pixel(0, 1, image::Rgb([30000, 30000, 30000]));
    img.put_pixel(1, 1, image::Rgb([49200, 49200, 49200]));
    let mut raw_png = Vec::new();
    image::DynamicImage::ImageRgb16(img)
        .write_to(
            &mut std::io::Cursor::new(&mut raw_png),
            image::ImageFormat::Png,
        )
        .unwrap();

    // Inject a `cICP` chunk (BT.2020=9, PQ=16, Identity=0, Full=1) right after IHDR (byte 33)
    let mut cicp_chunk = Vec::new();
    cicp_chunk.extend_from_slice(&4u32.to_be_bytes());
    cicp_chunk.extend_from_slice(b"cICP");
    cicp_chunk.extend_from_slice(&[9, 16, 0, 1]);
    cicp_chunk.extend_from_slice(&0u32.to_be_bytes()); // CRC not checked by chunk parser

    let mut hdr_png = Vec::with_capacity(raw_png.len() + cicp_chunk.len());
    hdr_png.extend_from_slice(&raw_png[..33]);
    hdr_png.extend_from_slice(&cicp_chunk);
    hdr_png.extend_from_slice(&raw_png[33..]);

    let decoded = input::load_from_bytes("hdr_pq.png", &hdr_png).expect("16-bit PQ PNG decode");
    assert_eq!((decoded.width, decoded.height), (2, 2));
    assert_eq!(decoded.primaries, ColorPrimaries::Bt2020);
    assert!(!decoded.is_sdr_only);
    assert!(
        decoded.stats().headroom_ev > 2.0,
        "PQ PNG headroom too low: {}",
        decoded.stats().headroom_ev
    );
}

#[test]
fn acescg_openexr_is_detected_and_preserves_white() {
    use exr::prelude::*;
    let mut exr_buf = std::io::Cursor::new(Vec::<u8>::new());
    let layer = Layer::new(
        (2, 2),
        LayerAttributes::named("rgb"),
        Encoding::FAST_LOSSLESS,
        SpecificChannels::rgb(|_pos: Vec2<usize>| (1.0f32, 1.0f32, 1.0f32)),
    );
    let mut img = Image::from_layer(layer);
    img.attributes.chromaticities = Some(exr::meta::attribute::Chromaticities {
        red: Vec2(0.713, 0.293),
        green: Vec2(0.165, 0.830),
        blue: Vec2(0.128, 0.044),
        white: Vec2(0.32168, 0.33767),
    });
    img.write().to_buffered(&mut exr_buf).unwrap();

    let decoded = input::load_from_bytes("acescg.exr", exr_buf.get_ref()).expect("ACEScg EXR");
    assert_eq!(decoded.primaries, ColorPrimaries::AcesCg);
    let srgb_w = HdrImage::convert_rgb(
        decoded.pixels[0],
        ColorPrimaries::AcesCg,
        ColorPrimaries::Srgb,
    );
    for c in srgb_w {
        assert!((c - 1.0).abs() < 1e-3, "ACEScg white -> sRGB: {srgb_w:?}");
    }
}
