//! HDR input loaders: OpenEXR, 16-bit HDR PNG (PQ/HLG & Gain Map), 16/32-bit TIFF,
//! and Ultra-HDR JPEG.

pub mod exr;
pub mod png_hdr;
pub mod tiff;
pub mod ultrahdr;

use crate::hdr_image::HdrImage;
use std::path::Path;

/// Load any supported HDR or Ultra-HDR image from disk into a linear [`HdrImage`].
pub fn load(path: &Path) -> Result<HdrImage, String> {
    let data = std::fs::read(path).map_err(|e| format!("Lesefehler: {e}"))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    load_from_bytes(&name, &data)
}

/// Sniff format from magic bytes and decode into a linear [`HdrImage`].
pub fn load_from_bytes(name: &str, data: &[u8]) -> Result<HdrImage, String> {
    if exr::is_exr(data) {
        return exr::decode(data);
    }
    if png_hdr::is_png(data) {
        return png_hdr::decode(name, data);
    }
    if tiff::is_tiff(data) {
        return tiff::decode(data);
    }
    ultrahdr::decode(name, data)
}
