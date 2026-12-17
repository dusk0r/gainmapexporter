# AGENTS.md – gainmapexporter (HDR-zu-Web Gain-Map-Exporter)

## Projektziel
Rust-Desktop-App und CLI zum Einlesen von HDR-Masterbildern (OpenEXR, 16-Bit HDR-PNG PQ/HLG & Gain Map, 16/32-Bit TIFF sowie Ultra-HDR-JPEG), interaktiver
SDR-Entwicklung auf einem HDR-fähigen UI (`winit` + `wgpu` `Rgba16Float` + `egui-wgpu`)
und Web-Export als **Ultra-HDR-JPEG** oder **HDR-AVIF (`tmap`)** mit **ISO-21496-1-Gain-Map**.

## Sprache & Konventionen
- Gespräch, Doku und UI-Texte auf **Schweizer Hochdeutsch** (konsequent ohne Eszett, immer „ss“ – z. B. Weiss, Grösse, ausserhalb; Tastaturbegriffe wie „Ctrl“ statt „Strg“).
- Code, Kommentare, Identifikatoren, Commit-Messages auf **Englisch**.
- **Reine Rust-Crates mit permissiven Lizenzen bevorzugen** (MIT / Apache-2.0 / BSD; keine C-Toolchain, kein GPL/LGPL im Default-Build).
- HEIF/HEIC-Support ist nicht erforderlich.
- Input-Farbräume inkl. **sRGB**, **Display P3**, **BT.2020**, **Adobe RGB**, **ProPhoto / ROMM RGB** (Bradford D50→D65) und **ACEScg** (Bradford D60→D65) müssen unterstützt werden.

## Architektur
- `src/hdr_image.rs` – Internes lineares `HdrImage` (`Vec<[f32; 3]>`, `1.0` = SDR-Weiss 203 cd/m², `ColorPrimaries`)
- `src/input/` – Eingabe-Loader (`exr.rs`, `png_hdr.rs`, `tiff.rs`, `ultrahdr.rs`)
- `src/tonemap.rs` – Auto-Tone-Mapping (Neutral, ACES, AgX, Reinhard) + Belichtung, Kontrast, Lichter/Schatten, Sättigung, Tonkurve
- `src/export/` – ISO-21496-1 Gain-Map-Generator (`gainmap_gen.rs`), JPEG-Exporter (`jpeg.rs`), AVIF-`tmap`-Exporter (`avif.rs`)
- `src/bin/gmexport.rs` – Headless-CLI für Export und Automatisierung
- `src/i18n.rs` – Mehrsprachige GUI (`DE`/`EN`/`FR`/`IT`, Fallback `EN`, automatische Locale-Erkennung via `sys-locale` + Umschalter in der Top-Leiste)
- `tools/gen_licenses.rs` / `licenses.txt` – Drittanbieter-Lizenzen, Copyright-Vermerke, `NOTICE`-Dateien & Font-Lizenzen (angezeigt über „Lizenzen“ in der Top-Leiste; neu generieren mit `cargo run --bin gen_licenses`)
- `src/colorspace.rs`, `src/iso21496_meta.rs`, `src/gainmap.rs`, `src/isobmff.rs`, … – übernommene Kernmodule aus `hdrmapviewer`

## Build & Test
- `cargo test` – Unit- und Roundtrip-Tests
- `cargo clippy --all-targets -- -D warnings` und `cargo fmt` vor jedem Commit
- `cargo run --release --bin gmexport -- <input> -o <output.jpg|output.avif>`
