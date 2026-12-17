# gainmapexporter

Rust-Desktop-App und CLI zum Exportieren von HDR-Masterbildern als weboptimierte **Ultra-HDR-JPEGs** und **HDR-AVIFs (`tmap`)** mit **ISO-21496-1-Gain-Map** – komplett in reinem Rust mit permissiven Lizenzen (MIT / Apache-2.0 / BSD).

## Funktionen
- **Eingabeformate:**
  - **OpenEXR (`.exr`)** – 16-Bit Half-Float & 32-Bit Float linear (inkl. `chromaticities`-Erkennung für sRGB/Rec.709, Display P3, BT.2020, Adobe RGB, ProPhoto/ROMM RGB & ACEScg)
  - **16-Bit HDR-PNG (`.png`)** – Rec.2100 / Display P3 mit PQ (ST 2084) oder HLG (`cICP` / `iCCP`) sowie Android Gain-Map-PNG (`gmAP`/`gdAT`)
  - **TIFF (`.tif`/`.tiff`)** – 32-Bit Float linear & 16-Bit PQ/ICC
  - **Ultra-HDR JPEG (`.jpg`/`.jpeg`)** – Re-Encoding & Web-Skalierung bestehender Ultra-HDR-Bilder
- **HDR-fähiges Desktop-UI (`winit` + `wgpu` DX12 scRGB + `egui`):**
  - Echte HDR-Anzeige auf HDR-fähigen Displays (`Rgba16Float`), inkl. Warnung bei deaktiviertem Windows-HDR oder 8-Bit-SDR-Quellmaterial
  - Ansichten: **1 · HDR**, **2 · SDR**, **3 · Split** (direkt im Bild ziehbar), **4 · Nebeneinander** (synchronisiert, Links|Rechts & Oben|Unten), **5 · Gain Map**, **6 · >SDR**
  - **Ziel-Display-Simulator** (`Voll`, `Monitor +2.0 EV`, `Laptop +1.0 EV`, `SDR 0.0 EV`), **Clipping-Warnung** (`C`), A/B-Direktvergleich (`Ctrl` / `Leertaste`), Dual-Histogramm (HDR + Live-SDR) & Live-Pixel-Inspektor
  - **SDR-Entwicklung:** Auto-Tone-Mapping (*Neutral PBR*, *AgX*, *ACES Filmic*, *Reinhard Extended*, *Linear Clamp*), Belichtung, Lichter/Schatten, Kontrast, Roll-Off/Weiss, Farb-Erhalt in Lichtern, Dynamik (Vibrance), Sättigung, freier Spline-Tonkurven-Editor mit Presets
  - **Web-Export:** Ultra-HDR JPEG (ISO 21496-1 + XMP `hdrgm` + MPF) & HDR AVIF (`tmap` + `grpl`/`altr`), 1ch Mono oder 3ch RGB Gain Map, Ausreisser-robuste Quantisierung (`P99.98` / Headroom-Limit), Dateigrössen-Prüfung vor dem Export
  - **Mehrsprachig:** DE (Schweizer Hochdeutsch), EN, FR, IT mit automatischer System-Locale-Erkennung (`sys-locale`)

## Bauen & Ausführen
```powershell
# GUI starten
cargo run --release --bin gainmapexporter

# Headless CLI
cargo run --release --bin gmexport -- eingabe.exr -o ausgabe.jpg --max-edge 2560

# Tests & Lints
cargo test
cargo clippy --all-targets -- -D warnings

# Drittanbieter-Lizenzen (licenses.txt) aktualisieren
cargo run --bin gen_licenses
```

## Releases (GitHub Actions)
- Ein Push eines Versions-Tags (z. B. `git tag v0.1.0 && git push origin v0.1.0`) baut automatisch ein Windows-x86_64-Release-Archiv (`gainmapexporter-<tag>-windows-x86_64.zip` inkl. `gainmapexporter.exe`, `gmexport.exe`, `LICENSE`, `licenses.txt` und `SHA256SUMS.txt`) und veröffentlicht es als GitHub Release.
- Über *Actions → Windows Release → Run workflow* lässt sich jederzeit manuell ein Release-Artefakt bauen.

## Lizenz
MIT-Lizenz – siehe [LICENSE](LICENSE) sowie die vollständige Drittanbieter-Lizenzdokumentation in [licenses.txt](licenses.txt).

## AI-Verwendung
Dieses Projekt wurde mit KI-Unterstützung entwickelt.
