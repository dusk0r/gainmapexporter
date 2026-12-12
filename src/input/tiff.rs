//! 8/16/32-bit TIFF HDR loader with ICC profile detection (sRGB, Display P3,
//! BT.2020, Adobe RGB, ProPhoto/ROMM RGB) and PQ (ST 2084) transfer support.

use crate::colorspace::{self, ColorPrimaries};
use crate::hdr_image::{pq_to_linear_sdr_rel, HdrImage};
use std::io::Cursor;
use tiff::decoder::{Decoder, DecodingResult};
use tiff::tags::Tag;

const TIFF_TAG_ICC_PROFILE: u16 = 34675;

pub fn is_tiff(data: &[u8]) -> bool {
    if data.len() < 4 {
        return false;
    }
    let le = data[0] == b'I' && data[1] == b'I' && (data[2] == 42 || data[2] == 43) && data[3] == 0;
    let be = data[0] == b'M' && data[1] == b'M' && data[2] == 0 && (data[3] == 42 || data[3] == 43);
    le || be
}

pub fn decode(data: &[u8]) -> Result<HdrImage, String> {
    let mut dec = Decoder::new(Cursor::new(data))
        .map_err(|e| format!("TIFF-Header ungültig: {e}"))?
        .with_limits(tiff::decoder::Limits::unlimited());
    let (width, height) = dec
        .dimensions()
        .map_err(|e| format!("TIFF-Dimensionen fehlen: {e}"))?;
    let color_type = dec
        .colortype()
        .map_err(|e| format!("TIFF-Farbtyp ungültig: {e}"))?;

    // Extract ICC profile (tag 34675) if present
    let icc_desc = dec
        .get_tag_u8_vec(Tag::Unknown(TIFF_TAG_ICC_PROFILE))
        .ok()
        .map(|bytes| colorspace::format_icc(&bytes));
    let primaries = ColorPrimaries::from_description(icc_desc.as_deref());
    let is_pq = icc_desc.as_deref().is_some_and(|s| {
        let up = s.to_ascii_uppercase();
        up.contains("PQ") || up.contains("2084")
    });
    let tf = primaries.transfer();

    let spp: usize = match color_type {
        tiff::ColorType::Gray(_) => 1,
        tiff::ColorType::GrayA(_) => 2,
        tiff::ColorType::RGB(_) => 3,
        tiff::ColorType::RGBA(_) => 4,
        other => return Err(format!("TIFF-Farbtyp {other:?} nicht unterstützt")),
    };

    let decoded = dec
        .read_image()
        .map_err(|e| format!("TIFF-Dekode fehlgeschlagen: {e}"))?;
    let is_sdr_only = matches!(decoded, DecodingResult::U8(_)) && !is_pq;

    let n = (width as usize) * (height as usize);
    let mut pixels = Vec::with_capacity(n);
    let format_label;

    let to_lin = |v: f32| -> f32 {
        if is_pq {
            pq_to_linear_sdr_rel(v)
        } else {
            tf.to_linear(v)
        }
    };

    match decoded {
        DecodingResult::F32(buf) => {
            format_label = "TIFF 32-Bit Float";
            for i in 0..n {
                let base = i * spp;
                let rgb = if spp >= 3 {
                    [buf[base], buf[base + 1], buf[base + 2]]
                } else {
                    let g = buf[base];
                    [g, g, g]
                };
                pixels.push(rgb.map(|c| if c.is_finite() { c.max(0.0) } else { 0.0 }));
            }
        }
        DecodingResult::F64(buf) => {
            format_label = "TIFF 64-Bit Float";
            for i in 0..n {
                let base = i * spp;
                let rgb = if spp >= 3 {
                    [buf[base] as f32, buf[base + 1] as f32, buf[base + 2] as f32]
                } else {
                    let g = buf[base] as f32;
                    [g, g, g]
                };
                pixels.push(rgb.map(|c| if c.is_finite() { c.max(0.0) } else { 0.0 }));
            }
        }
        DecodingResult::U16(buf) => {
            format_label = if is_pq {
                "TIFF 16-Bit (PQ)"
            } else {
                "TIFF 16-Bit"
            };
            let inv = 1.0 / 65535.0;
            for i in 0..n {
                let base = i * spp;
                let rgb = if spp >= 3 {
                    [
                        to_lin(buf[base] as f32 * inv),
                        to_lin(buf[base + 1] as f32 * inv),
                        to_lin(buf[base + 2] as f32 * inv),
                    ]
                } else {
                    let g = to_lin(buf[base] as f32 * inv);
                    [g, g, g]
                };
                pixels.push(rgb);
            }
        }
        DecodingResult::U8(buf) => {
            format_label = "TIFF 8-Bit";
            let inv = 1.0 / 255.0;
            for i in 0..n {
                let base = i * spp;
                let rgb = if spp >= 3 {
                    [
                        to_lin(buf[base] as f32 * inv),
                        to_lin(buf[base + 1] as f32 * inv),
                        to_lin(buf[base + 2] as f32 * inv),
                    ]
                } else {
                    let g = to_lin(buf[base] as f32 * inv);
                    [g, g, g]
                };
                pixels.push(rgb);
            }
        }
        other => {
            return Err(format!(
                "TIFF-Sampleformat {:?} nicht unterstützt",
                std::mem::discriminant(&other)
            ))
        }
    }

    Ok(HdrImage {
        width,
        height,
        pixels,
        primaries,
        source_format: format_label.to_string(),
        source_color_space: icc_desc,
        is_sdr_only,
    })
}
