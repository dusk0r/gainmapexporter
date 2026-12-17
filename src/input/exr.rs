//! Pure-Rust OpenEXR loader (`exr` crate, BSD-3-Clause) with chromaticities detection.

use crate::colorspace::{
    ColorPrimaries, ACESCG_PRIMARIES_XY, ADOBE_RGB_PRIMARIES_XY, BT2020_PRIMARIES_XY,
    P3_PRIMARIES_XY, PROPHOTO_PRIMARIES_XY,
};
use crate::hdr_image::HdrImage;
use exr::prelude::*;
use std::io::Cursor;

pub fn is_exr(data: &[u8]) -> bool {
    data.len() >= 4 && data[0..4] == [0x76, 0x2F, 0x31, 0x01]
}

fn match_primaries(red: [f32; 2], green: [f32; 2]) -> (ColorPrimaries, &'static str) {
    let close = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 0.02 && (a[1] - b[1]).abs() < 0.02;
    if close(red, P3_PRIMARIES_XY[0]) && close(green, P3_PRIMARIES_XY[1]) {
        (ColorPrimaries::DisplayP3, "Display P3 (EXR)")
    } else if close(red, ACESCG_PRIMARIES_XY[0]) && close(green, ACESCG_PRIMARIES_XY[1]) {
        (ColorPrimaries::AcesCg, "ACEScg (EXR)")
    } else if close(red, BT2020_PRIMARIES_XY[0]) && close(green, BT2020_PRIMARIES_XY[1]) {
        (ColorPrimaries::Bt2020, "BT.2020 (EXR)")
    } else if close(red, PROPHOTO_PRIMARIES_XY[0]) && close(green, PROPHOTO_PRIMARIES_XY[1]) {
        (ColorPrimaries::ProPhotoRgb, "ProPhoto / ROMM RGB (EXR)")
    } else if close(red, ADOBE_RGB_PRIMARIES_XY[0]) && close(green, ADOBE_RGB_PRIMARIES_XY[1]) {
        (ColorPrimaries::AdobeRgb, "Adobe RGB (EXR)")
    } else {
        (ColorPrimaries::Srgb, "sRGB / Rec. 709 linear (EXR)")
    }
}

pub fn decode(data: &[u8]) -> std::result::Result<HdrImage, String> {
    // Use `exr::prelude::read()` so we get both header chromaticities and exact dimensions.
    let image = exr::prelude::read()
        .no_deep_data()
        .largest_resolution_level()
        .rgba_channels(
            |res, _| {
                (
                    res.width(),
                    res.height(),
                    vec![[0.0f32; 3]; res.width() * res.height()],
                )
            },
            |(w, _h, pixels), pos, (r, g, b, _a): (f32, f32, f32, f32)| {
                let idx = pos.y() * *w + pos.x();
                pixels[idx] = [
                    if r.is_finite() { r.max(0.0) } else { 0.0 },
                    if g.is_finite() { g.max(0.0) } else { 0.0 },
                    if b.is_finite() { b.max(0.0) } else { 0.0 },
                ];
            },
        )
        .first_valid_layer()
        .all_attributes()
        .from_buffered(Cursor::new(data))
        .map_err(|e| format!("OpenEXR-Dekode fehlgeschlagen: {e}"))?;

    let (primaries, cs_label) = match image.attributes.chromaticities {
        Some(ch) => match_primaries([ch.red.0, ch.red.1], [ch.green.0, ch.green.1]),
        None => (ColorPrimaries::Srgb, "sRGB / Rec. 709 linear (EXR)"),
    };
    let (w, h, pixels) = image.layer_data.channel_data.pixels;
    Ok(HdrImage {
        width: w as u32,
        height: h as u32,
        pixels,
        primaries,
        source_format: "OpenEXR".to_string(),
        source_color_space: Some(cs_label.to_string()),
        is_sdr_only: false,
    })
}
