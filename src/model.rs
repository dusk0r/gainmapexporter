//! Format-independent 8-bit Ultra-HDR image model, magic-byte sniffing, and the
//! [`FormatBackend`] trait implemented by the JPEG and PNG backends.

use crate::gainmap::GainMapMetadata;
use crate::jpeg::JpegBackend;
use crate::png::PngBackend;
use crate::{colorspace, exif, rotate};
use image::{imageops, GrayImage, RgbImage};
use std::path::{Path, PathBuf};

/// Raw (unrotated, native-resolution) gain-map image returned by a [`FormatBackend`].
pub enum RawGainMap {
    Mono(GrayImage),
    Rgb(RgbImage),
}

/// Format-independent intermediate output returned by a [`FormatBackend`] before
/// shared post-processing (EXIF orientation + bilinear gain-map resampling).
pub struct DecodedImage {
    pub format_name: &'static str,
    pub base: RgbImage,
    pub gain_map: Option<RawGainMap>,
    pub gain_map_bytes: Option<usize>,
    pub metadata: Option<GainMapMetadata>,
    pub color_space: Option<String>,
    pub alt_color_space: Option<String>,
    pub raw_meta: Vec<(String, String)>,
    pub iso21496_raw: Option<Vec<u8>>,
    pub orientation: u16,
}

/// Common interface implemented by every 8-bit Ultra-HDR input backend.
pub trait FormatBackend {
    fn decode(data: &[u8]) -> Result<DecodedImage, String>;
}

/// Gain map resampled (bilinear) to the base image size, samples in `[0, 1]`.
pub struct GainMap {
    pub width: u32,
    pub height: u32,
    pub native_width: u32,
    pub native_height: u32,
    pub samples: Vec<f32>,
    pub rgb_samples: Option<Vec<[f32; 3]>>,
}

pub struct LoadedImage {
    pub path: PathBuf,
    pub format: String,
    pub file_bytes: usize,
    pub color_space: Option<String>,
    pub alt_color_space: Option<String>,
    pub base: RgbImage,
    pub gain_map: Option<GainMap>,
    pub gain_map_bytes: Option<usize>,
    pub metadata: Option<GainMapMetadata>,
    pub raw_meta: Vec<(String, String)>,
    pub iso21496_raw: Option<Vec<u8>>,
}

impl LoadedImage {
    pub fn gain_color_space(&self) -> colorspace::GainColorSpace {
        let use_base = self
            .metadata
            .as_ref()
            .map(|m| m.use_base_colour_space)
            .unwrap_or(true);
        colorspace::resolve_gain_color_space(
            use_base,
            self.color_space.as_deref(),
            self.alt_color_space.as_deref(),
        )
    }

    pub fn base_primaries(&self) -> colorspace::ColorPrimaries {
        colorspace::ColorPrimaries::from_description(self.color_space.as_deref())
    }

    pub fn hdr_primaries(&self) -> colorspace::ColorPrimaries {
        match self.gain_color_space() {
            colorspace::GainColorSpace::AlternateDisplayP3 => colorspace::ColorPrimaries::DisplayP3,
            colorspace::GainColorSpace::Base => self.base_primaries(),
        }
    }

    pub fn gain_map_size_percent(&self) -> Option<f32> {
        let gm = self.gain_map_bytes?;
        let rest = self.file_bytes.checked_sub(gm)?;
        if rest == 0 {
            return None;
        }
        Some(gm as f32 / rest as f32 * 100.0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Jpeg,
    Png,
    Unknown,
}

pub fn sniff(data: &[u8]) -> Format {
    if data.len() >= 3 && data[0] == 0xFF && data[1] == 0xD8 && data[2] == 0xFF {
        return Format::Jpeg;
    }
    if data.len() >= 8 && data[..8] == crate::png::PNG_SIG {
        return Format::Png;
    }
    Format::Unknown
}

pub fn load(path: &Path) -> Result<LoadedImage, String> {
    let data = std::fs::read(path).map_err(|e| format!("Lesefehler: {e}"))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    load_from_bytes(&name, &data)
}

pub fn load_from_bytes(name: &str, data: &[u8]) -> Result<LoadedImage, String> {
    let decoded = match sniff(data) {
        Format::Jpeg => JpegBackend::decode(data)?,
        Format::Png => PngBackend::decode(data)?,
        Format::Unknown => {
            return Err("Format nicht unterstützt (erwartet: OpenEXR, PNG, TIFF oder JPEG)".into())
        }
    };
    Ok(finalize_decoded(Path::new(name), data.len(), decoded))
}

fn finalize_decoded(path: &Path, file_bytes: usize, dec: DecodedImage) -> LoadedImage {
    let orient = dec.orientation;
    let base = rotate::orient_owned(dec.base, orient);
    let (w, h) = base.dimensions();

    let gain_map = dec.gain_map.map(|gm| match gm {
        RawGainMap::Mono(gray) => build_gain_map(rotate::orient_owned(gray, orient), w, h),
        RawGainMap::Rgb(rgb) => build_gain_map_rgb(rotate::orient_owned(rgb, orient), w, h),
    });

    let mut raw_meta = dec.raw_meta;
    if orient != 1 {
        raw_meta.insert(
            0,
            (
                "EXIF-Orientierung".into(),
                format!(
                    "{} (wurde angewendet)",
                    exif::orientation_description(orient)
                ),
            ),
        );
    }

    LoadedImage {
        path: path.to_path_buf(),
        format: dec.format_name.into(),
        file_bytes,
        color_space: dec.color_space,
        alt_color_space: dec.alt_color_space,
        base,
        gain_map,
        gain_map_bytes: dec.gain_map_bytes,
        metadata: dec.metadata,
        raw_meta,
        iso21496_raw: dec.iso21496_raw,
    }
}

pub fn build_gain_map(gray: GrayImage, w: u32, h: u32) -> GainMap {
    let (native_width, native_height) = gray.dimensions();
    let resized = imageops::resize(&gray, w, h, imageops::FilterType::Triangle);
    let samples = resized.iter().map(|&v| v as f32 / 255.0).collect();
    GainMap {
        width: w,
        height: h,
        native_width,
        native_height,
        samples,
        rgb_samples: None,
    }
}

pub fn build_gain_map_rgb(rgb: RgbImage, w: u32, h: u32) -> GainMap {
    let (native_width, native_height) = rgb.dimensions();
    let resized = imageops::resize(&rgb, w, h, imageops::FilterType::Triangle);
    let raw = resized.as_raw();
    let n = (w as usize) * (h as usize);
    let mut samples = Vec::with_capacity(n);
    let mut rgb_samples = Vec::with_capacity(n);
    for px in raw.as_chunks::<3>().0 {
        let r = px[0] as f32 / 255.0;
        let g = px[1] as f32 / 255.0;
        let b = px[2] as f32 / 255.0;
        samples.push((r + g + b) / 3.0);
        rgb_samples.push([r, g, b]);
    }
    GainMap {
        width: w,
        height: h,
        native_width,
        native_height,
        samples,
        rgb_samples: Some(rgb_samples),
    }
}
