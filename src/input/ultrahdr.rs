//! 8-bit Ultra-HDR input loader (JPEG & Gain-Map PNG) reconstructing a linear [`HdrImage`].

use crate::gainmap::HdrEvaluator;
use crate::hdr_image::HdrImage;
use crate::model;

pub fn decode(name: &str, data: &[u8]) -> Result<HdrImage, String> {
    let img = model::load_from_bytes(name, data)?;
    let (width, height) = img.base.dimensions();
    let n = (width as usize) * (height as usize);
    let eval = HdrEvaluator::new(&img);
    let raw = img.base.as_raw();
    let mut pixels = Vec::with_capacity(n);
    for i in 0..n {
        let rgb = [raw[i * 3], raw[i * 3 + 1], raw[i * 3 + 2]];
        let hp = eval.eval_pixel(i, rgb);
        pixels.push(hp.hdr_primaries_rgb);
    }
    let has_gm = img.gain_map.is_some();
    let fmt = if has_gm {
        format!("{} (Ultra HDR)", img.format)
    } else {
        format!("{} (SDR)", img.format)
    };
    let cs = img
        .alt_color_space
        .clone()
        .or_else(|| img.color_space.clone());
    Ok(HdrImage {
        width,
        height,
        pixels,
        primaries: img.hdr_primaries(),
        source_format: fmt,
        source_color_space: cs,
        is_sdr_only: !has_gm,
    })
}
