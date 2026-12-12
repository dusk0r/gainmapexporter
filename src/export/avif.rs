//! Pure-Rust HDR AVIF (`tmap`, ISO 21496-1) exporter using `ravif` / `rav1e`
//! (BSD-2/3-Clause) and an ISOBMFF `tmap` muxer.

use crate::colorspace::ColorPrimaries;
use crate::export::gainmap_gen::{GainMapPixels, SynthesizedGainMap};
use crate::isobmff;
use ravif::{Encoder, Img};
use rgb::RGB8;

#[derive(Clone, Copy, Debug)]
pub struct AvifExportOptions {
    /// AVIF quality for the SDR base image (`1..=100`).
    pub base_quality: f32,
    /// AVIF quality for the gain map (`1..=100`).
    pub gainmap_quality: f32,
    /// Encoding speed (`1` = slowest/smallest .. `10` = fastest; default `6`).
    pub speed: u8,
}

impl Default for AvifExportOptions {
    fn default() -> Self {
        Self {
            base_quality: 75.0,
            gainmap_quality: 70.0,
            speed: 6,
        }
    }
}

struct EncodedAv1Item {
    obu_bytes: Vec<u8>,
    av1c_payload: Vec<u8>,
    pixi_payload: Vec<u8>,
    colr_payload: Option<Vec<u8>>,
}

/// Encode an RGB8 buffer via `ravif` and extract its raw AV1 OBU payload, `av1C`, `pixi`, and `colr`.
fn encode_av1_rgb(
    rgb: &[u8],
    width: usize,
    height: usize,
    quality: f32,
    speed: u8,
) -> Result<EncodedAv1Item, String> {
    let pixels: Vec<RGB8> = rgb
        .as_chunks::<3>()
        .0
        .iter()
        .map(|c| RGB8::new(c[0], c[1], c[2]))
        .collect();
    let img = Img::new(&pixels[..], width, height);
    let encoded = Encoder::new()
        .with_quality(quality.clamp(1.0, 100.0))
        .with_speed(speed.clamp(1, 10))
        .with_bit_depth(ravif::BitDepth::Eight)
        .encode_rgb(img)
        .map_err(|e| format!("AV1-Encode fehlgeschlagen: {e}"))?;

    let avif = &encoded.avif_file;
    let iso = isobmff::parse_container(avif)
        .map_err(|e| format!("ravif-Ausgabe konnte nicht geparst werden: {e}"))?;
    let prim_id = iso.base_id;
    let obu_bytes = iso
        .item_extent(avif, prim_id)
        .ok_or_else(|| "ravif-AV1-Codestream fehlt".to_string())?;
    let av1c_payload = iso
        .prop_of(prim_id, b"av1C")
        .ok_or_else(|| "ravif-av1C-Box fehlt".to_string())?
        .payload
        .clone();
    let pixi_payload = iso
        .prop_of(prim_id, b"pixi")
        .map(|p| p.payload.clone())
        .unwrap_or_else(|| vec![0, 0, 0, 0, 3, 8, 8, 8]);
    let colr_payload = iso.prop_of(prim_id, b"colr").map(|p| p.payload.clone());

    Ok(EncodedAv1Item {
        obu_bytes,
        av1c_payload,
        pixi_payload,
        colr_payload,
    })
}

fn box_bytes(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(8 + payload.len());
    b.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
    b.extend_from_slice(fourcc);
    b.extend_from_slice(payload);
    b
}

fn fullbox(fourcc: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(4 + payload.len());
    p.push(version);
    p.push(((flags >> 16) & 0xFF) as u8);
    p.push(((flags >> 8) & 0xFF) as u8);
    p.push((flags & 0xFF) as u8);
    p.extend_from_slice(payload);
    box_bytes(fourcc, &p)
}

fn colr_for_av1(primaries: ColorPrimaries) -> Vec<u8> {
    if primaries == ColorPrimaries::Srgb {
        nclx_colr(ColorPrimaries::Srgb)
    } else {
        // ravif writes BT.709/sRGB (1, 13, 6) into the AV1 sequence header;
        // signal wider primaries on the base AV1 item via an ICC (`prof`) `colr` box
        // so strict AVIF decoders never reject an `nclx` vs. AV1 header mismatch.
        let icc = crate::export::jpeg::build_matrix_icc(primaries);
        let mut p = Vec::with_capacity(4 + icc.len());
        p.extend_from_slice(b"prof");
        p.extend_from_slice(&icc);
        box_bytes(b"colr", &p)
    }
}

fn nclx_colr(primaries: ColorPrimaries) -> Vec<u8> {
    let cp: u16 = match primaries {
        ColorPrimaries::DisplayP3 => 12,
        ColorPrimaries::Bt2020 => 9,
        _ => 1,
    };
    let mut p = Vec::with_capacity(11);
    p.extend_from_slice(b"nclx");
    p.extend_from_slice(&cp.to_be_bytes()); // colour_primaries
    p.extend_from_slice(&13u16.to_be_bytes()); // transfer_characteristics = sRGB
    p.extend_from_slice(&6u16.to_be_bytes()); // matrix_coefficients = BT.601
    p.push(0x80); // full_range_flag = 1
    box_bytes(b"colr", &p)
}

fn ispe_box(w: u32, h: u32) -> Vec<u8> {
    let mut p = Vec::with_capacity(8);
    p.extend_from_slice(&w.to_be_bytes());
    p.extend_from_slice(&h.to_be_bytes());
    fullbox(b"ispe", 0, 0, &p)
}

/// Encode `synth` into a standards-compliant ISO-21496-1 `tmap` AVIF container.
pub fn encode(synth: &SynthesizedGainMap, opts: AvifExportOptions) -> Result<Vec<u8>, String> {
    let (w, h) = synth.sdr_base.dimensions();
    let base_av1 = encode_av1_rgb(
        synth.sdr_base.as_raw(),
        w as usize,
        h as usize,
        opts.base_quality,
        opts.speed,
    )?;

    let gm_rgb_buf: Vec<u8> = match &synth.gm_pixels {
        GainMapPixels::Mono(px) => px.iter().flat_map(|&v| [v, v, v]).collect(),
        GainMapPixels::Rgb(px) => px.clone(),
    };
    let gm_av1 = encode_av1_rgb(
        &gm_rgb_buf,
        synth.gm_width as usize,
        synth.gm_height as usize,
        opts.gainmap_quality,
        opts.speed,
    )?;

    // Build ftyp box (avif + mif1 + miaf + MA1B/MA1A matching av1C seq_profile + tmap)
    let is_main_profile = base_av1.av1c_payload.get(1).is_none_or(|b| (b >> 5) == 0)
        && gm_av1.av1c_payload.get(1).is_none_or(|b| (b >> 5) == 0);
    let profile_brand: &[u8; 4] = if is_main_profile { b"MA1B" } else { b"MA1A" };
    let mut ftyp_p = Vec::new();
    ftyp_p.extend_from_slice(b"avif");
    ftyp_p.extend_from_slice(&0u32.to_be_bytes());
    for brand in [b"avif", b"mif1", b"miaf", profile_brand, b"tmap"] {
        ftyp_p.extend_from_slice(brand);
    }
    let ftyp = box_bytes(b"ftyp", &ftyp_p);

    // hdlr (pict)
    let mut hdlr_p = vec![0u8; 4]; // pre_defined
    hdlr_p.extend_from_slice(b"pict");
    hdlr_p.extend_from_slice(&[0u8; 12]);
    hdlr_p.push(0); // empty name
    let hdlr = fullbox(b"hdlr", 0, 0, &hdlr_p);

    // pitm: primary item = 1 (SDR base, backward compatible with non-HDR AVIF decoders)
    let pitm = fullbox(b"pitm", 0, 0, &1u16.to_be_bytes());

    // iinf: 3 items (1 = base av01, 2 = gainmap av01, 3 = tmap derived item)
    let make_infe = |id: u16, itype: &[u8; 4], flags: u32| -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(&id.to_be_bytes());
        p.extend_from_slice(&0u16.to_be_bytes()); // protection_index
        p.extend_from_slice(itype);
        p.push(0); // item_name
        fullbox(b"infe", 2, flags, &p)
    };
    let mut iinf_p = Vec::new();
    iinf_p.extend_from_slice(&3u16.to_be_bytes());
    iinf_p.extend_from_slice(&make_infe(1, b"av01", 0));
    iinf_p.extend_from_slice(&make_infe(2, b"av01", 1)); // hidden gain map
    iinf_p.extend_from_slice(&make_infe(3, b"tmap", 0));
    let iinf = fullbox(b"iinf", 0, 0, &iinf_p);

    // iref: dimg from item 3 (tmap) -> [1 (base), 2 (gainmap)]
    let mut dimg_p = Vec::new();
    dimg_p.extend_from_slice(&3u16.to_be_bytes()); // from_item_ID
    dimg_p.extend_from_slice(&2u16.to_be_bytes()); // reference_count
    dimg_p.extend_from_slice(&1u16.to_be_bytes()); // base
    dimg_p.extend_from_slice(&2u16.to_be_bytes()); // gainmap
    let iref = fullbox(b"iref", 0, 0, &box_bytes(b"dimg", &dimg_p));

    // grpl -> altr entity group (required by ISO 21496-1 / libavif / Chrome):
    // preferred entity = 3 (tmap HDR), fallback = 1 (SDR primary).
    let mut altr_p = Vec::new();
    altr_p.extend_from_slice(&4u32.to_be_bytes()); // group_id (unique, > max item_id)
    altr_p.extend_from_slice(&2u32.to_be_bytes()); // num_entities_in_group
    altr_p.extend_from_slice(&3u32.to_be_bytes()); // entity 0: tmap
    altr_p.extend_from_slice(&1u32.to_be_bytes()); // entity 1: base primary
    let grpl = box_bytes(b"grpl", &fullbox(b"altr", 0, 0, &altr_p));

    // ipco properties (1-indexed), using exact `av1C`/`pixi` from ravif so bit depth
    // and channel layout always match the AV1 sequence header (required by libavif/Chrome):
    // 1: ispe(base), 2: av1C(base), 3: colr(base), 4: pixi(base)
    // 5: ispe(gm),   6: av1C(gm),   7: pixi(gm),   8: colr(hdr/alt)
    let base_colr = if synth.sdr_primaries == ColorPrimaries::Srgb {
        base_av1
            .colr_payload
            .as_deref()
            .map(|p| box_bytes(b"colr", p))
            .unwrap_or_else(|| nclx_colr(ColorPrimaries::Srgb))
    } else {
        colr_for_av1(synth.sdr_primaries)
    };
    let mut ipco_p = Vec::new();
    ipco_p.extend_from_slice(&ispe_box(w, h));
    ipco_p.extend_from_slice(&box_bytes(b"av1C", &base_av1.av1c_payload));
    ipco_p.extend_from_slice(&base_colr);
    ipco_p.extend_from_slice(&box_bytes(b"pixi", &base_av1.pixi_payload));
    ipco_p.extend_from_slice(&ispe_box(synth.gm_width, synth.gm_height));
    ipco_p.extend_from_slice(&box_bytes(b"av1C", &gm_av1.av1c_payload));
    ipco_p.extend_from_slice(&box_bytes(b"pixi", &gm_av1.pixi_payload));
    ipco_p.extend_from_slice(&nclx_colr(synth.hdr_primaries));
    let ipco = box_bytes(b"ipco", &ipco_p);

    // ipma associating properties to items 1, 2, 3
    let mut ipma_p = Vec::new();
    ipma_p.extend_from_slice(&3u32.to_be_bytes()); // 3 items
                                                   // Item 1 (base): 1(ispe), 2(av1C, essential), 3(colr), 4(pixi)
    ipma_p.extend_from_slice(&1u16.to_be_bytes());
    ipma_p.push(4);
    ipma_p.extend_from_slice(&[1, 0x80 | 2, 3, 4]);
    // Item 2 (gainmap): 5(ispe), 6(av1C, essential), 7(pixi)
    ipma_p.extend_from_slice(&2u16.to_be_bytes());
    ipma_p.push(3);
    ipma_p.extend_from_slice(&[5, 0x80 | 6, 7]);
    // Item 3 (tmap): 1(ispe), 4(pixi), 8(colr hdr/alt)
    ipma_p.extend_from_slice(&3u16.to_be_bytes());
    ipma_p.push(3);
    ipma_p.extend_from_slice(&[1, 4, 8]);
    let ipma = fullbox(b"ipma", 0, 0, &ipma_p);

    let mut iprp_p = Vec::new();
    iprp_p.extend_from_slice(&ipco);
    iprp_p.extend_from_slice(&ipma);
    let iprp = box_bytes(b"iprp", &iprp_p);

    // ISO 21496-1 `tmap` item payload: 1-byte version (0) + Annex C.2 metadata
    let mut tmap_payload = Vec::with_capacity(1 + synth.iso21496_bytes.len());
    tmap_payload.push(0u8);
    tmap_payload.extend_from_slice(&synth.iso21496_bytes);

    // Build iloc (version 0, offset_size=4, length_size=4, base_offset_size=0)
    // Two passes: first with dummy offsets to compute exact mdat_data_start.
    let build_iloc = |off1: u32, off2: u32, off3: u32| -> Vec<u8> {
        let mut p = Vec::new();
        p.push(0x44); // offset_size=4, length_size=4
        p.push(0x00); // base_offset_size=0
        p.extend_from_slice(&3u16.to_be_bytes()); // 3 items
        for (id, off, len) in [
            (1u16, off1, base_av1.obu_bytes.len() as u32),
            (2u16, off2, gm_av1.obu_bytes.len() as u32),
            (3u16, off3, tmap_payload.len() as u32),
        ] {
            p.extend_from_slice(&id.to_be_bytes());
            p.extend_from_slice(&0u16.to_be_bytes()); // data_reference_index
            p.extend_from_slice(&1u16.to_be_bytes()); // extent_count = 1
            p.extend_from_slice(&off.to_be_bytes());
            p.extend_from_slice(&len.to_be_bytes());
        }
        fullbox(b"iloc", 0, 0, &p)
    };

    let build_meta = |iloc: &[u8]| -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(&hdlr);
        p.extend_from_slice(&pitm);
        p.extend_from_slice(&iinf);
        p.extend_from_slice(&iref);
        p.extend_from_slice(&grpl);
        p.extend_from_slice(&iprp);
        p.extend_from_slice(iloc);
        fullbox(b"meta", 0, 0, &p)
    };

    let dummy_meta = build_meta(&build_iloc(0, 0, 0));
    let mdat_data_start = (ftyp.len() + dummy_meta.len() + 8) as u32;
    let off1 = mdat_data_start;
    let off2 = off1 + base_av1.obu_bytes.len() as u32;
    let off3 = off2 + gm_av1.obu_bytes.len() as u32;

    let meta = build_meta(&build_iloc(off1, off2, off3));
    let mut mdat_p =
        Vec::with_capacity(base_av1.obu_bytes.len() + gm_av1.obu_bytes.len() + tmap_payload.len());
    mdat_p.extend_from_slice(&base_av1.obu_bytes);
    mdat_p.extend_from_slice(&gm_av1.obu_bytes);
    mdat_p.extend_from_slice(&tmap_payload);
    let mdat = box_bytes(b"mdat", &mdat_p);

    let mut out = Vec::with_capacity(ftyp.len() + meta.len() + mdat.len());
    out.extend_from_slice(&ftyp);
    out.extend_from_slice(&meta);
    out.extend_from_slice(&mdat);
    Ok(out)
}
