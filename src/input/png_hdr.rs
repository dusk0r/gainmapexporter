//! 16-bit HDR PNG loader (Rec.2100 / Display P3 PQ ST 2084 & HLG via `cICP` or
//! `iCCP` chunks, as exported by Affinity Photo 2, Photoshop, Lightroom, or
//! Windows HDR screenshots), with fallback to Android Gain-Map PNG (`gmAP`/`gdAT`).

use crate::colorspace::{self, ColorPrimaries};
use crate::exif;
use crate::hdr_image::{hlg_to_linear_sdr_rel, pq_to_linear_sdr_rel, HdrImage};
use crate::input::ultrahdr;
use crate::png::{parse_chunks, PNG_SIG};

pub fn is_png(data: &[u8]) -> bool {
    data.len() >= 8 && data[..8] == PNG_SIG
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HdrTransfer {
    None,
    Pq,
    Hlg,
}

pub fn decode(name: &str, data: &[u8]) -> Result<HdrImage, String> {
    let chunks = parse_chunks(data)?;

    // Detect HDR transfer curve & primaries from `cICP` (PNG Third Edition) or `iCCP`
    let mut transfer = HdrTransfer::None;
    let mut primaries = ColorPrimaries::Srgb;
    let mut cs_label: Option<String> = None;

    if let Some(cicp) = chunks.iter().find(|c| &c.ctype == b"cICP") {
        if cicp.data.len() >= 2 {
            let cp = cicp.data[0];
            let tc = cicp.data[1];
            primaries = match cp {
                9 => ColorPrimaries::Bt2020,
                12 => ColorPrimaries::DisplayP3,
                _ => ColorPrimaries::Srgb,
            };
            transfer = match tc {
                16 => HdrTransfer::Pq,
                18 => HdrTransfer::Hlg,
                _ => HdrTransfer::None,
            };
            cs_label = Some(colorspace::cicp_description(cp as u16, tc as u16));
        }
    } else if let Some(iccp) = chunks.iter().find(|c| &c.ctype == b"iCCP") {
        if let Some(nul) = iccp.data.iter().position(|&b| b == 0) {
            let profile_name = String::from_utf8_lossy(&iccp.data[..nul])
                .trim()
                .to_string();
            let up = profile_name.to_ascii_uppercase();
            if up.contains("PQ") || up.contains("2084") {
                transfer = HdrTransfer::Pq;
            } else if up.contains("HLG") {
                transfer = HdrTransfer::Hlg;
            }
            primaries = ColorPrimaries::from_description(Some(&profile_name));
            if !profile_name.is_empty() {
                cs_label = Some(format!("{profile_name} (iCCP)"));
            }
        }
    }

    // If not PQ/HLG, delegate to the Gain-Map / SDR PNG loader
    if transfer == HdrTransfer::None {
        return ultrahdr::decode(name, data);
    }

    // Decode full 16-bit RGB precision via `image` crate
    let dyn_img = image::load_from_memory_with_format(data, image::ImageFormat::Png)
        .map_err(|e| format!("PNG-HDR-Dekode fehlgeschlagen: {e}"))?;
    let rgb16 = dyn_img.to_rgb16();
    let (width, height) = rgb16.dimensions();
    let raw = rgb16.as_raw();
    let n = (width as usize) * (height as usize);
    let mut pixels = Vec::with_capacity(n);

    let to_lin = |v: f32| -> f32 {
        match transfer {
            HdrTransfer::Pq => pq_to_linear_sdr_rel(v),
            HdrTransfer::Hlg => hlg_to_linear_sdr_rel(v),
            HdrTransfer::None => v,
        }
    };
    for i in 0..n {
        let r = raw[i * 3] as f32 / 65535.0;
        let g = raw[i * 3 + 1] as f32 / 65535.0;
        let b = raw[i * 3 + 2] as f32 / 65535.0;
        pixels.push([to_lin(r), to_lin(g), to_lin(b)]);
    }

    // Apply eXIf orientation if present
    let orient = chunks
        .iter()
        .find(|c| &c.ctype == b"eXIf")
        .and_then(|c| exif::orientation_from_tiff(&c.data))
        .unwrap_or(1);
    let (final_w, final_h, final_px) = orient_hdr(width, height, pixels, orient);

    let tf_name = match transfer {
        HdrTransfer::Pq => "PQ",
        HdrTransfer::Hlg => "HLG",
        HdrTransfer::None => "SDR",
    };
    Ok(HdrImage {
        width: final_w,
        height: final_h,
        pixels: final_px,
        primaries,
        source_format: format!("PNG 16-Bit ({tf_name})"),
        source_color_space: cs_label.or_else(|| Some(primaries.short_label().to_string())),
        is_sdr_only: false,
    })
}

fn orient_hdr(w: u32, h: u32, px: Vec<[f32; 3]>, orient: u16) -> (u32, u32, Vec<[f32; 3]>) {
    if orient <= 1 || orient > 8 {
        return (w, h, px);
    }
    let (nw, nh) = if matches!(orient, 5..=8) {
        (h, w)
    } else {
        (w, h)
    };
    let mut out = vec![[0.0f32; 3]; (nw as usize) * (nh as usize)];
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = match orient {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (h - 1 - y, x),
                7 => (h - 1 - y, w - 1 - x),
                8 => (y, w - 1 - x),
                _ => (x, y),
            };
            out[(dy * nw + dx) as usize] = px[(y * w + x) as usize];
        }
    }
    (nw, nh, out)
}
