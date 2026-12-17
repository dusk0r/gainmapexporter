//! Ultra-HDR JPEG exporter (ISO 21496-1 Annex C.2 + XMP `hdrgm` + APP2 MPF).

use crate::colorspace::{ColorPrimaries, ICC_MAGIC};
use crate::export::gainmap_gen::{GainMapPixels, SynthesizedGainMap};
use crate::iso21496::URN as ISO21496_URN;
use crate::mpf::MPF_MAGIC;
use crate::xmp::XMP_HEADER;

#[derive(Clone, Copy, Debug)]
pub struct JpegExportOptions {
    /// JPEG quality for the SDR base image (`1..=100`).
    pub base_quality: u8,
    /// JPEG quality for the gain map (`1..=100`).
    pub gainmap_quality: u8,
}

impl Default for JpegExportOptions {
    fn default() -> Self {
        Self {
            base_quality: 85,
            gainmap_quality: 80,
        }
    }
}

fn write_seg(out: &mut Vec<u8>, marker: u8, payload: &[u8]) {
    out.push(0xFF);
    out.push(marker);
    let len = (payload.len() + 2) as u16;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(payload);
}

fn icc_app2_payload(primaries: ColorPrimaries) -> Vec<u8> {
    let icc = crate::colorspace::build_matrix_icc(primaries);
    let mut payload = Vec::with_capacity(ICC_MAGIC.len() + 2 + icc.len());
    payload.extend_from_slice(ICC_MAGIC);
    payload.push(1);
    payload.push(1);
    payload.extend_from_slice(&icc);
    payload
}

/// Encode `synth` into a complete ISO-21496-1 Ultra-HDR JPEG byte vector.
pub fn encode(synth: &SynthesizedGainMap, opts: JpegExportOptions) -> Result<Vec<u8>, String> {
    let (w, h) = synth.sdr_base.dimensions();
    let mut base_jpg = Vec::new();
    jpeg_encoder::Encoder::new(&mut base_jpg, opts.base_quality.clamp(1, 100))
        .encode(
            synth.sdr_base.as_raw(),
            w as u16,
            h as u16,
            jpeg_encoder::ColorType::Rgb,
        )
        .map_err(|e| format!("JPEG-Basis-Encode fehlgeschlagen: {e}"))?;

    let mut gm_raw_jpg = Vec::new();
    match &synth.gm_pixels {
        GainMapPixels::Mono(px) => {
            jpeg_encoder::Encoder::new(&mut gm_raw_jpg, opts.gainmap_quality.clamp(1, 100))
                .encode(
                    px,
                    synth.gm_width as u16,
                    synth.gm_height as u16,
                    jpeg_encoder::ColorType::Luma,
                )
                .map_err(|e| format!("JPEG-Gain-Map-Encode fehlgeschlagen: {e}"))?;
        }
        GainMapPixels::Rgb(px) => {
            jpeg_encoder::Encoder::new(&mut gm_raw_jpg, opts.gainmap_quality.clamp(1, 100))
                .encode(
                    px,
                    synth.gm_width as u16,
                    synth.gm_height as u16,
                    jpeg_encoder::ColorType::Rgb,
                )
                .map_err(|e| format!("JPEG-RGB-Gain-Map-Encode fehlgeschlagen: {e}"))?;
        }
    }

    let m = &synth.metadata;
    let gm_xmp_xml = if let Some(chs) = &m.channels {
        format!(
            "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
 <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
  <rdf:Description rdf:about=\"\" xmlns:hdrgm=\"http://ns.adobe.com/hdr-gain-map/1.0/\"\n\
    hdrgm:Version=\"1.0\"\n\
    hdrgm:HDRCapacityMin=\"{:.6}\" hdrgm:HDRCapacityMax=\"{:.6}\"\n\
    hdrgm:BaseRenditionIsHDR=\"False\">\n\
   <hdrgm:GainMapMin><rdf:Seq><rdf:li>{:.6}</rdf:li><rdf:li>{:.6}</rdf:li><rdf:li>{:.6}</rdf:li></rdf:Seq></hdrgm:GainMapMin>\n\
   <hdrgm:GainMapMax><rdf:Seq><rdf:li>{:.6}</rdf:li><rdf:li>{:.6}</rdf:li><rdf:li>{:.6}</rdf:li></rdf:Seq></hdrgm:GainMapMax>\n\
   <hdrgm:Gamma><rdf:Seq><rdf:li>1.000000</rdf:li><rdf:li>1.000000</rdf:li><rdf:li>1.000000</rdf:li></rdf:Seq></hdrgm:Gamma>\n\
   <hdrgm:OffsetSDR><rdf:Seq><rdf:li>{:.6}</rdf:li><rdf:li>{:.6}</rdf:li><rdf:li>{:.6}</rdf:li></rdf:Seq></hdrgm:OffsetSDR>\n\
   <hdrgm:OffsetHDR><rdf:Seq><rdf:li>{:.6}</rdf:li><rdf:li>{:.6}</rdf:li><rdf:li>{:.6}</rdf:li></rdf:Seq></hdrgm:OffsetHDR>\n\
  </rdf:Description>\n\
 </rdf:RDF>\n\
</x:xmpmeta>\n\
<?xpacket end=\"w\"?>",
            m.hdr_capacity_min,
            m.hdr_capacity_max,
            chs[0].gain_map_min,
            chs[1].gain_map_min,
            chs[2].gain_map_min,
            chs[0].gain_map_max,
            chs[1].gain_map_max,
            chs[2].gain_map_max,
            chs[0].offset_sdr,
            chs[1].offset_sdr,
            chs[2].offset_sdr,
            chs[0].offset_hdr,
            chs[1].offset_hdr,
            chs[2].offset_hdr,
        )
    } else {
        format!(
            "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
 <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
  <rdf:Description rdf:about=\"\" xmlns:hdrgm=\"http://ns.adobe.com/hdr-gain-map/1.0/\"\n\
    hdrgm:Version=\"1.0\" hdrgm:GainMapMin=\"{:.6}\" hdrgm:GainMapMax=\"{:.6}\"\n\
    hdrgm:Gamma=\"{:.6}\" hdrgm:OffsetSDR=\"{:.6}\" hdrgm:OffsetHDR=\"{:.6}\"\n\
    hdrgm:HDRCapacityMin=\"{:.6}\" hdrgm:HDRCapacityMax=\"{:.6}\"\n\
    hdrgm:BaseRenditionIsHDR=\"False\"/>\n\
 </rdf:RDF>\n\
</x:xmpmeta>\n\
<?xpacket end=\"w\"?>",
            m.gain_map_min,
            m.gain_map_max,
            m.gamma,
            m.offset_sdr,
            m.offset_hdr,
            m.hdr_capacity_min,
            m.hdr_capacity_max,
        )
    };

    // Build gain-map JPEG with BOTH APP1 XMP (`hdrgm:*` required by Android Ultra HDR v1.0)
    // and APP2 ISO 21496-1 metadata (URN + NUL + payload, required by ISO 21496-1 / Android 15+).
    let mut gm_jpg = Vec::with_capacity(gm_raw_jpg.len() + gm_xmp_xml.len() + 512);
    gm_jpg.extend_from_slice(&gm_raw_jpg[..2]); // SOI
    let mut gm_xmp_payload = Vec::with_capacity(XMP_HEADER.len() + gm_xmp_xml.len());
    gm_xmp_payload.extend_from_slice(XMP_HEADER);
    gm_xmp_payload.extend_from_slice(gm_xmp_xml.as_bytes());
    write_seg(&mut gm_jpg, 0xE1, &gm_xmp_payload);

    let mut iso_payload = Vec::with_capacity(ISO21496_URN.len() + 1 + synth.iso21496_bytes.len());
    iso_payload.extend_from_slice(ISO21496_URN);
    iso_payload.push(0); // NUL terminator required by ISO 21496-1 Annex C.2
    iso_payload.extend_from_slice(&synth.iso21496_bytes);
    write_seg(&mut gm_jpg, 0xE2, &iso_payload);
    if synth.hdr_primaries != synth.sdr_primaries {
        write_seg(&mut gm_jpg, 0xE2, &icc_app2_payload(synth.hdr_primaries));
    }
    gm_jpg.extend_from_slice(&gm_raw_jpg[2..]);

    // Primary JPEG XMP: Container:Directory pointing to the GainMap item + hdrgm:Version="1.0"
    let primary_xmp_xml = format!(
        "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
 <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
  <rdf:Description rdf:about=\"\" xmlns:hdrgm=\"http://ns.adobe.com/hdr-gain-map/1.0/\"\n\
    xmlns:Container=\"http://ns.google.com/photos/1.0/container/\"\n\
    xmlns:Item=\"http://ns.google.com/photos/1.0/container/item/\"\n\
    hdrgm:Version=\"1.0\">\n\
   <Container:Directory><rdf:Seq>\n\
    <rdf:li rdf:parseType=\"Resource\"><Container:Item Item:Semantic=\"Primary\" Item:Mime=\"image/jpeg\"/></rdf:li>\n\
    <rdf:li rdf:parseType=\"Resource\"><Container:Item Item:Semantic=\"GainMap\" Item:Mime=\"image/jpeg\" Item:Length=\"{}\"/></rdf:li>\n\
   </rdf:Seq></Container:Directory>\n\
  </rdf:Description>\n\
 </rdf:RDF>\n\
</x:xmpmeta>\n\
<?xpacket end=\"w\"?>",
        gm_jpg.len()
    );

    // Assemble final Ultra-HDR JPEG: SOI + XMP + ICC + ISO version + MPF + base[2..] + gm_jpg
    let mut out = Vec::with_capacity(base_jpg.len() + gm_jpg.len() + 2048);
    out.extend_from_slice(&base_jpg[..2]); // SOI

    let mut xmp_payload = Vec::with_capacity(XMP_HEADER.len() + primary_xmp_xml.len());
    xmp_payload.extend_from_slice(XMP_HEADER);
    xmp_payload.extend_from_slice(primary_xmp_xml.as_bytes());
    write_seg(&mut out, 0xE1, &xmp_payload);

    write_seg(&mut out, 0xE2, &icc_app2_payload(synth.sdr_primaries));

    // Base-image APP2 ISO 21496-1 version header (URN + NUL + min=0, writer=0)
    let mut iso_hdr = Vec::with_capacity(ISO21496_URN.len() + 5);
    iso_hdr.extend_from_slice(ISO21496_URN);
    iso_hdr.push(0); // NUL terminator required by ISO 21496-1 Annex C.2
    iso_hdr.extend_from_slice(&[0, 0, 0, 0]);
    write_seg(&mut out, 0xE2, &iso_hdr);

    // APP2 MPF (MPFVersion "0100" + NumberOfImages=2 + MPEntry[2]) pointing to the appended gain-map JPEG
    let app2_payload_start = out.len() + 4;
    let tiff_start = app2_payload_start + 4;
    let app2_len = 4 + 8 + 2 + 12 * 3 + 4 + 16 * 2;
    let gm_abs = app2_payload_start + app2_len + (base_jpg.len() - 2);
    let gm_off = (gm_abs - tiff_start) as u32;

    let mut mpf = Vec::with_capacity(app2_len);
    mpf.extend_from_slice(MPF_MAGIC);
    mpf.extend_from_slice(b"II");
    mpf.extend_from_slice(&42u16.to_le_bytes());
    mpf.extend_from_slice(&8u32.to_le_bytes());
    mpf.extend_from_slice(&3u16.to_le_bytes());
    // 0xB000 MPFVersion = "0100"
    mpf.extend_from_slice(&0xB000u16.to_le_bytes());
    mpf.extend_from_slice(&7u16.to_le_bytes());
    mpf.extend_from_slice(&4u32.to_le_bytes());
    mpf.extend_from_slice(b"0100");
    // 0xB001 NumberOfImages = 2
    mpf.extend_from_slice(&0xB001u16.to_le_bytes());
    mpf.extend_from_slice(&4u16.to_le_bytes());
    mpf.extend_from_slice(&1u32.to_le_bytes());
    mpf.extend_from_slice(&2u32.to_le_bytes());
    // 0xB002 MPEntry
    let mpentry_off = (8 + 2 + 12 * 3 + 4) as u32;
    mpf.extend_from_slice(&0xB002u16.to_le_bytes());
    mpf.extend_from_slice(&7u16.to_le_bytes());
    mpf.extend_from_slice(&32u32.to_le_bytes());
    mpf.extend_from_slice(&mpentry_off.to_le_bytes());
    mpf.extend_from_slice(&0u32.to_le_bytes());
    let primary_size = gm_abs as u32;
    for (attr, size, off) in [
        (0x0003_0000u32, primary_size, 0u32),
        (0x0000_0000u32, gm_jpg.len() as u32, gm_off),
    ] {
        mpf.extend_from_slice(&attr.to_le_bytes());
        mpf.extend_from_slice(&size.to_le_bytes());
        mpf.extend_from_slice(&off.to_le_bytes());
        mpf.extend_from_slice(&0u16.to_le_bytes());
        mpf.extend_from_slice(&0u16.to_le_bytes());
    }
    write_seg(&mut out, 0xE2, &mpf);

    out.extend_from_slice(&base_jpg[2..]);
    out.extend_from_slice(&gm_jpg);
    Ok(out)
}
