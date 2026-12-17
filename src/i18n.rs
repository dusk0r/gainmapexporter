//! Lightweight static internationalization (DE / EN / FR / IT, fallback EN)
//! with automatic OS locale detection via `sys-locale`.
//!
//! German strings strictly follow Swiss Standard German orthography (no Eszett,
//! `Ctrl` instead of `Strg`).

/// Supported UI languages.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Lang {
    De,
    En,
    Fr,
    It,
}

impl Lang {
    pub const ALL: [Lang; 4] = [Lang::De, Lang::En, Lang::Fr, Lang::It];

    pub fn code(self) -> &'static str {
        match self {
            Lang::De => "DE",
            Lang::En => "EN",
            Lang::Fr => "FR",
            Lang::It => "IT",
        }
    }

    pub fn native_name(self) -> &'static str {
        match self {
            Lang::De => "Deutsch",
            Lang::En => "English",
            Lang::Fr => "Français",
            Lang::It => "Italiano",
        }
    }

    /// Map a BCP-47 or POSIX locale tag (e.g. `de-CH`, `de_DE.UTF-8`, `gsw-CH`,
    /// `fr-FR`, `it_CH`, `en-US`) to a supported [`Lang`].
    pub fn from_locale_tag(tag: &str) -> Option<Self> {
        let primary = tag
            .trim()
            .split(['-', '_', '.', '@'])
            .next()?
            .to_ascii_lowercase();
        match primary.as_str() {
            "de" | "gsw" => Some(Lang::De),
            "en" => Some(Lang::En),
            "fr" => Some(Lang::Fr),
            "it" => Some(Lang::It),
            _ => None,
        }
    }

    pub fn resolve_from_tags<'a, I>(tags: I) -> Self
    where
        I: IntoIterator<Item = &'a str>,
    {
        for tag in tags {
            if let Some(lang) = Self::from_locale_tag(tag) {
                return lang;
            }
        }
        Lang::En
    }

    /// Detect preferred UI language from the OS, falling back to [`Lang::En`].
    pub fn detect() -> Self {
        let mut tags: Vec<String> = sys_locale::get_locales().collect();
        if tags.is_empty() {
            if let Some(single) = sys_locale::get_locale() {
                tags.push(single);
            }
        }
        Self::resolve_from_tags(tags.iter().map(String::as_str))
    }

    pub fn strings(self) -> &'static Strings {
        match self {
            Lang::De => &DE,
            Lang::En => &EN,
            Lang::Fr => &FR,
            Lang::It => &IT,
        }
    }
}

/// Complete set of localized GUI strings (checked at compile time across DE/EN/FR/IT).
pub struct Strings {
    // Top bar & dialogs
    pub open_file: &'static str,
    pub file_filter: &'static str,
    pub mode_hdr: &'static str,
    pub mode_sdr: &'static str,
    pub mode_split: &'static str,
    pub mode_sbs: &'static str,
    pub mode_gm: &'static str,
    pub mode_over: &'static str,
    pub sbs_lr: &'static str,
    pub sbs_tb: &'static str,
    pub sbs_tooltip: &'static str,
    pub sim_label: &'static str,
    pub sim_full: &'static str,
    pub sim_monitor: &'static str,
    pub sim_laptop: &'static str,
    pub sim_sdr: &'static str,
    pub clipping: &'static str,
    pub clipping_tooltip: &'static str,
    pub zoom_fit: &'static str,
    pub hdr_active: &'static str,
    pub win_hdr_off: &'static str,
    pub win_hdr_off_tooltip: &'static str,
    pub sdr_fallback: &'static str,
    pub licenses_button: &'static str,
    pub licenses_window_title: &'static str,
    pub lang_tooltip: &'static str,

    // Status & busy messages
    pub empty_status: &'static str,
    pub empty_viewport: &'static str,
    pub busy_loading: &'static str,
    pub busy_exporting: &'static str,
    pub busy_estimating: &'static str,
    pub exported_prefix: &'static str,
    pub load_error_prefix: &'static str,
    pub export_error_prefix: &'static str,
    pub error_prefix: &'static str,

    // Section 1: Source & Histogram
    pub sec_source: &'static str,
    pub hdr_pixels_label: &'static str,
    pub warn_sdr_only: &'static str,
    pub warn_win_hdr: &'static str,
    pub hist_sdr_live: &'static str,
    pub hist_hdr_over: &'static str,

    // Section 2: SDR Development
    pub sec_sdr: &'static str,
    pub btn_auto: &'static str,
    pub btn_auto_tooltip: &'static str,
    pub btn_reset_all_tooltip: &'static str,
    pub btn_reset_one_tooltip: &'static str,
    pub dblclick_reset_hint: &'static str,
    pub sl_exposure: &'static str,
    pub sl_exposure_tip: &'static str,
    pub sl_highlights: &'static str,
    pub sl_highlights_tip: &'static str,
    pub sl_shadows: &'static str,
    pub sl_shadows_tip: &'static str,
    pub sl_contrast: &'static str,
    pub sl_contrast_tip: &'static str,
    pub sl_white_point: &'static str,
    pub sl_white_point_tip: &'static str,
    pub sl_hue_preserve: &'static str,
    pub sl_hue_preserve_tip: &'static str,
    pub sl_vibrance: &'static str,
    pub sl_vibrance_tip: &'static str,
    pub sl_saturation: &'static str,
    pub sl_saturation_tip: &'static str,
    pub sdr_colorspace: &'static str,
    pub tone_curve: &'static str,
    pub preset_linear: &'static str,
    pub preset_scurve: &'static str,
    pub preset_soft: &'static str,
    pub curve_hint: &'static str,

    // Section 3: Local Masks (Experimental)
    pub sec_masks: &'static str,
    pub mask_add_brush: &'static str,
    pub mask_add_gradient: &'static str,
    pub mask_brush_name: &'static str,
    pub mask_gradient_name: &'static str,
    pub mask_overlay: &'static str,
    pub mask_overlay_tip: &'static str,
    pub mask_edit_toggle: &'static str,
    pub mask_edit_toggle_tip: &'static str,
    pub mask_opacity: &'static str,
    pub mask_invert_tip: &'static str,
    pub mask_delete_tip: &'static str,
    pub mask_brush_paint: &'static str,
    pub mask_brush_erase: &'static str,
    pub mask_brush_size: &'static str,
    pub mask_brush_feather: &'static str,
    pub mask_brush_flow: &'static str,
    pub mask_brush_clear: &'static str,
    pub mask_brush_hint: &'static str,
    pub mask_grad_reverse: &'static str,
    pub mask_grad_hint: &'static str,
    pub mask_local_adj: &'static str,
    pub mask_reset_adj_tip: &'static str,

    // Section 4: Web Export
    pub sec_export: &'static str,
    pub format_label: &'static str,
    pub max_length_label: &'static str,
    pub max_length_tip: &'static str,
    pub gm_label: &'static str,
    pub gm_scale_label: &'static str,
    pub headroom_limit: &'static str,
    pub headroom_limit_tip: &'static str,
    pub quality_base: &'static str,
    pub quality_gm: &'static str,
    pub avif_speed: &'static str,
    pub preview_prefix: &'static str,
    pub btn_check_size: &'static str,
    pub btn_check_size_tip: &'static str,
    pub btn_export: &'static str,

    // Viewport badges
    pub badge_sdr: &'static str,
    pub badge_compare: &'static str,
}

static DE: Strings = Strings {
    open_file: "Bild öffnen …",
    file_filter: "HDR & Bilder (EXR, PNG, TIFF, JPEG)",
    mode_hdr: "1 · HDR",
    mode_sdr: "2 · SDR",
    mode_split: "3 · Split",
    mode_sbs: "4 · Nebeneinander",
    mode_gm: "5 · Gain Map",
    mode_over: "6 · >SDR",
    sbs_lr: "Links | Rechts",
    sbs_tb: "Oben | Unten",
    sbs_tooltip: "Side-by-Side-Aufteilung umschalten",
    sim_label: "Ziel-Display:",
    sim_full: "Voll (Original)",
    sim_monitor: "Monitor (+2.0 EV)",
    sim_laptop: "Laptop (+1.0 EV)",
    sim_sdr: "SDR (0.0 EV)",
    clipping: "Clipping",
    clipping_tooltip:
        "Markiert in der SDR-Ansicht geclippte Lichter (rot) und Tiefen (blau) [Taste C]",
    zoom_fit: "Einpassen",
    hdr_active: "● HDR aktiv",
    win_hdr_off: "⚠ Windows-HDR aus",
    win_hdr_off_tooltip: "Windows-HDR ist in den Anzeigeeinstellungen deaktiviert. Die Vorschau wird auf SDR begrenzt (Einstellungen → System → Bildschirm → HDR).",
    sdr_fallback: "⚠ SDR-Ausgabe",
    licenses_button: "Lizenzen",
    licenses_window_title: "Lizenzen & Drittanbieter-Hinweise",
    lang_tooltip: "Sprache wählen",

    empty_status: "Kein Bild geladen – OpenEXR, HDR-PNG, TIFF oder Ultra-HDR-JPEG öffnen oder ins Fenster ziehen.",
    empty_viewport: "HDR-Bild hierher ziehen (OpenEXR, 16-Bit HDR-PNG, TIFF, Ultra-HDR-JPEG)\noder oben auf «Bild öffnen …» klicken.",
    busy_loading: "Lade",
    busy_exporting: "Exportiere",
    busy_estimating: "Berechne Dateigrösse …",
    exported_prefix: "Exportiert",
    load_error_prefix: "Ladefehler",
    export_error_prefix: "Exportfehler",
    error_prefix: "Fehler",

    sec_source: "Quellbild & Histogramm",
    hdr_pixels_label: "HDR-Pixel",
    warn_sdr_only: "⚠ Kein HDR-Quellmaterial (8-Bit SDR ohne Gain Map).",
    warn_win_hdr:
        "⚠ Windows-HDR ist deaktiviert – echtes HDR erst nach Aktivierung in Windows sichtbar.",
    hist_sdr_live: "■ SDR live",
    hist_hdr_over: "■ HDR (> 0 EV)",

    sec_sdr: "SDR-Entwicklung",
    btn_auto: "Auto",
    btn_auto_tooltip: "Automatischer Startpunkt anhand HDR-Headroom",
    btn_reset_all_tooltip: "Alle SDR-Regler auf Neutral zurücksetzen",
    btn_reset_one_tooltip: "Diesen Regler zurücksetzen",
    dblclick_reset_hint: "(Doppelklick setzt Regler zurück)",
    sl_exposure: "Belichtung (EV)",
    sl_exposure_tip: "Globale Belichtungskorrektur der SDR-Version",
    sl_highlights: "Lichter",
    sl_highlights_tip: "Helle Bildbereiche abdunkeln oder anheben",
    sl_shadows: "Schatten",
    sl_shadows_tip: "Dunkle Bildbereiche aufhellen oder vertiefen",
    sl_contrast: "Kontrast",
    sl_contrast_tip: "Kontrast um 18 % lineares Mittelgrau",
    sl_white_point: "Roll-Off / Weiss",
    sl_white_point_tip: "HDR-Pegel, ab dem Spitzlichter sanft auf SDR-Weiss auslaufen",
    sl_hue_preserve: "Farb-Erhalt (%)",
    sl_hue_preserve_tip:
        "0 % = natürliche Entsättigung nach Weiss, 100 % = strikter Farbton-Erhalt",
    sl_vibrance: "Dynamik",
    sl_vibrance_tip: "Hebt blasse Mitteltöne an und schützt bereits gesättigte Farben",
    sl_saturation: "Sättigung",
    sl_saturation_tip: "Globale Farbsättigung der SDR-Version",
    sdr_colorspace: "SDR-Farbraum:",
    tone_curve: "Tonkurve",
    preset_linear: "Linear",
    preset_scurve: "S-Kurve",
    preset_soft: "Weiche Lichter",
    curve_hint: "Klick: Punkt setzen · Ziehen: verschieben · Rechts-/Doppelklick: entfernen",

    sec_masks: "Masken (Experimentell)",
    mask_add_brush: "+ Pinsel",
    mask_add_gradient: "+ Verlauf",
    mask_brush_name: "Pinsel",
    mask_gradient_name: "Verlauf",
    mask_overlay: "Overlay (O)",
    mask_overlay_tip: "Zeigt die ausgewählte Maske als rotes Overlay im Bild [Taste O]",
    mask_edit_toggle: "Bearbeiten",
    mask_edit_toggle_tip:
        "Werkzeug im Bild aktivieren/pausieren [Esc] – Mittelklick verschiebt das Bild jederzeit",
    mask_opacity: "Deckkraft (%)",
    mask_invert_tip: "Maske invertieren",
    mask_delete_tip: "Maske löschen",
    mask_brush_paint: "Malen",
    mask_brush_erase: "Radieren",
    mask_brush_size: "Grösse",
    mask_brush_feather: "Weichheit",
    mask_brush_flow: "Fluss",
    mask_brush_clear: "Leeren",
    mask_brush_hint:
        "Linksklick: malen · Alt/Rechtsklick: radieren · [ / ] oder Shift+Rad: Grösse",
    mask_grad_reverse: "Richtung umkehren",
    mask_grad_hint: "Start-/Endpunkt im Bild ziehen · Mitte verschiebt den Verlauf",
    mask_local_adj: "Lokale Anpassungen",
    mask_reset_adj_tip: "Lokale Anpassungen dieser Maske zurücksetzen",

    sec_export: "Web-Export (Gain Map)",
    format_label: "Format:",
    max_length_label: "Max. Länge:",
    max_length_tip: "Maximale Länge der längeren Bildseite in Pixeln",
    gm_label: "Gain Map:",
    gm_scale_label: "GM-Skalierung:",
    headroom_limit: "Headroom-Limit",
    headroom_limit_tip: "Begrenzt den maximalen HDR-Headroom der Gain Map (standardmässig automatisch Ausreisser-bereinigt via P99.98)",
    quality_base: "Qualität Basis",
    quality_gm: "Qualität Gain Map",
    avif_speed: "AVIF-Speed",
    preview_prefix: "Vorschau",
    btn_check_size: "Grösse prüfen",
    btn_check_size_tip: "Berechnet die exakte komprimierte Dateigrösse im Hintergrund",
    btn_export: "Für Web exportieren …",

    badge_sdr: "SDR (Tone-Mapped)",
    badge_compare: "Direktvergleich",
};

static EN: Strings = Strings {
    open_file: "Open Image …",
    file_filter: "HDR & Images (EXR, PNG, TIFF, JPEG)",
    mode_hdr: "1 · HDR",
    mode_sdr: "2 · SDR",
    mode_split: "3 · Split",
    mode_sbs: "4 · Side-by-Side",
    mode_gm: "5 · Gain Map",
    mode_over: "6 · >SDR",
    sbs_lr: "Left | Right",
    sbs_tb: "Top | Bottom",
    sbs_tooltip: "Toggle Side-by-Side layout",
    sim_label: "Target display:",
    sim_full: "Full (Original)",
    sim_monitor: "Monitor (+2.0 EV)",
    sim_laptop: "Laptop (+1.0 EV)",
    sim_sdr: "SDR (0.0 EV)",
    clipping: "Clipping",
    clipping_tooltip: "Highlight clipped whites (red) and crushed blacks (blue) in SDR [Key C]",
    zoom_fit: "Fit",
    hdr_active: "● HDR active",
    win_hdr_off: "⚠ Windows HDR off",
    win_hdr_off_tooltip:
        "Windows HDR is disabled in Display Settings. Preview is limited to SDR (Settings → System → Display → HDR).",
    sdr_fallback: "⚠ SDR output",
    licenses_button: "Licenses",
    licenses_window_title: "Licenses & Third-Party Notices",
    lang_tooltip: "Choose language",

    empty_status:
        "No image loaded – open an OpenEXR, HDR PNG, TIFF, or Ultra-HDR JPEG, or drop it onto the window.",
    empty_viewport:
        "Drop an HDR image here (OpenEXR, 16-bit HDR PNG, TIFF, Ultra-HDR JPEG)\nor click \"Open Image …\" above.",
    busy_loading: "Loading",
    busy_exporting: "Exporting",
    busy_estimating: "Calculating file size …",
    exported_prefix: "Exported",
    load_error_prefix: "Load error",
    export_error_prefix: "Export error",
    error_prefix: "Error",

    sec_source: "Source & Histogram",
    hdr_pixels_label: "HDR pixels",
    warn_sdr_only: "⚠ Not HDR source material (8-bit SDR without gain map).",
    warn_win_hdr: "⚠ Windows HDR is disabled – true HDR requires enabling HDR in Windows.",
    hist_sdr_live: "■ SDR live",
    hist_hdr_over: "■ HDR (> 0 EV)",

    sec_sdr: "SDR Development",
    btn_auto: "Auto",
    btn_auto_tooltip: "Automatic starting point based on HDR headroom",
    btn_reset_all_tooltip: "Reset all SDR sliders to neutral",
    btn_reset_one_tooltip: "Reset this slider",
    dblclick_reset_hint: "(Double-click resets slider)",
    sl_exposure: "Exposure (EV)",
    sl_exposure_tip: "Global exposure adjustment for the SDR rendition",
    sl_highlights: "Highlights",
    sl_highlights_tip: "Compress or lift bright areas",
    sl_shadows: "Shadows",
    sl_shadows_tip: "Lift or deepen dark areas",
    sl_contrast: "Contrast",
    sl_contrast_tip: "Contrast around 18 % linear mid-gray",
    sl_white_point: "Roll-Off / White",
    sl_white_point_tip: "HDR level where specular highlights gently roll off to SDR white",
    sl_hue_preserve: "Hue Preserve (%)",
    sl_hue_preserve_tip: "0 % = natural path-to-white desaturation, 100 % = strict hue retention",
    sl_vibrance: "Vibrance",
    sl_vibrance_tip: "Boosts muted midtones while protecting already saturated colors",
    sl_saturation: "Saturation",
    sl_saturation_tip: "Global color saturation of the SDR rendition",
    sdr_colorspace: "SDR color space:",
    tone_curve: "Tone Curve",
    preset_linear: "Linear",
    preset_scurve: "S-Curve",
    preset_soft: "Soft Highlights",
    curve_hint: "Click: add point · Drag: move · Right-/Double-click: remove",

    sec_masks: "Masks (Experimental)",
    mask_add_brush: "+ Brush",
    mask_add_gradient: "+ Gradient",
    mask_brush_name: "Brush",
    mask_gradient_name: "Gradient",
    mask_overlay: "Overlay (O)",
    mask_overlay_tip: "Show the selected mask as a red rubylith overlay [Key O]",
    mask_edit_toggle: "Edit tool",
    mask_edit_toggle_tip:
        "Enable/pause viewport mask tool [Esc] – middle-drag always pans the image",
    mask_opacity: "Opacity (%)",
    mask_invert_tip: "Invert mask",
    mask_delete_tip: "Delete mask",
    mask_brush_paint: "Paint",
    mask_brush_erase: "Erase",
    mask_brush_size: "Size",
    mask_brush_feather: "Feather",
    mask_brush_flow: "Flow",
    mask_brush_clear: "Clear",
    mask_brush_hint: "Left-drag: paint · Alt/Right-drag: erase · [ / ] or Shift+Scroll: size",
    mask_grad_reverse: "Reverse direction",
    mask_grad_hint: "Drag Start/End handles on the image · Center moves the gradient",
    mask_local_adj: "Local adjustments",
    mask_reset_adj_tip: "Reset local adjustments for this mask",

    sec_export: "Web Export (Gain Map)",
    format_label: "Format:",
    max_length_label: "Max. length:",
    max_length_tip: "Maximum length of the longer image side in pixels",
    gm_label: "Gain Map:",
    gm_scale_label: "GM scale:",
    headroom_limit: "Headroom limit",
    headroom_limit_tip:
        "Caps maximum HDR headroom in the gain map (default: automatic outlier clamping via P99.98)",
    quality_base: "Base quality",
    quality_gm: "Gain map quality",
    avif_speed: "AVIF speed",
    preview_prefix: "Estimate",
    btn_check_size: "Check size",
    btn_check_size_tip: "Computes the exact compressed file size in the background",
    btn_export: "Export for Web …",

    badge_sdr: "SDR (Tone-Mapped)",
    badge_compare: "Compare",
};

static FR: Strings = Strings {
    open_file: "Ouvrir une image …",
    file_filter: "HDR & Images (EXR, PNG, TIFF, JPEG)",
    mode_hdr: "1 · HDR",
    mode_sdr: "2 · SDR",
    mode_split: "3 · Partagé",
    mode_sbs: "4 · Côte à côte",
    mode_gm: "5 · Gain Map",
    mode_over: "6 · >SDR",
    sbs_lr: "Gauche | Droite",
    sbs_tb: "Haut | Bas",
    sbs_tooltip: "Basculer la disposition côte à côte",
    sim_label: "Écran cible :",
    sim_full: "Complet (Original)",
    sim_monitor: "Moniteur (+2.0 EV)",
    sim_laptop: "Portable (+1.0 EV)",
    sim_sdr: "SDR (0.0 EV)",
    clipping: "Écrêtage",
    clipping_tooltip:
        "Signale les hautes lumières écrêtées (rouge) et les noirs bouchés (bleu) en SDR [Touche C]",
    zoom_fit: "Ajuster",
    hdr_active: "● HDR actif",
    win_hdr_off: "⚠ HDR Windows désactivé",
    win_hdr_off_tooltip:
        "Le HDR Windows est désactivé dans les paramètres d'affichage. L'aperçu est limité au SDR.",
    sdr_fallback: "⚠ Sortie SDR",
    licenses_button: "Licences",
    licenses_window_title: "Licences et mentions tierces",
    lang_tooltip: "Choisir la langue",

    empty_status:
        "Aucune image chargée – ouvrez un fichier OpenEXR, PNG HDR, TIFF ou JPEG Ultra-HDR ou déposez-le ici.",
    empty_viewport:
        "Déposez une image HDR ici (OpenEXR, PNG HDR 16 bits, TIFF, JPEG Ultra-HDR)\nou cliquez sur « Ouvrir une image … » ci-dessus.",
    busy_loading: "Chargement de",
    busy_exporting: "Exportation de",
    busy_estimating: "Calcul de la taille …",
    exported_prefix: "Exporté",
    load_error_prefix: "Erreur de chargement",
    export_error_prefix: "Erreur d'exportation",
    error_prefix: "Erreur",

    sec_source: "Source et histogramme",
    hdr_pixels_label: "Pixels HDR",
    warn_sdr_only: "⚠ Source non HDR (SDR 8 bits sans gain map).",
    warn_win_hdr: "⚠ HDR Windows désactivé – activez-le dans Windows pour voir le vrai HDR.",
    hist_sdr_live: "■ SDR en direct",
    hist_hdr_over: "■ HDR (> 0 EV)",

    sec_sdr: "Développement SDR",
    btn_auto: "Auto",
    btn_auto_tooltip: "Point de départ automatique selon le headroom HDR",
    btn_reset_all_tooltip: "Réinitialiser tous les réglages SDR",
    btn_reset_one_tooltip: "Réinitialiser ce curseur",
    dblclick_reset_hint: "(Double-clic pour réinitialiser)",
    sl_exposure: "Exposition (EV)",
    sl_exposure_tip: "Correction globale d'exposition de la version SDR",
    sl_highlights: "Hautes lumières",
    sl_highlights_tip: "Compresser ou relever les zones claires",
    sl_shadows: "Ombres",
    sl_shadows_tip: "Éclaircir ou assombrir les zones sombres",
    sl_contrast: "Contraste",
    sl_contrast_tip: "Contraste autour du gris moyen linéaire (18 %)",
    sl_white_point: "Roll-Off / Blanc",
    sl_white_point_tip: "Niveau HDR où les hautes lumières rejoignent doucement le blanc SDR",
    sl_hue_preserve: "Teinte lumières (%)",
    sl_hue_preserve_tip:
        "0 % = désaturation naturelle vers le blanc, 100 % = préservation stricte de la teinte",
    sl_vibrance: "Vibrance",
    sl_vibrance_tip: "Renforce les tons ternes tout en protégeant les couleurs déjà saturées",
    sl_saturation: "Saturation",
    sl_saturation_tip: "Saturation globale de la version SDR",
    sdr_colorspace: "Espace SDR :",
    tone_curve: "Courbe tonale",
    preset_linear: "Linéaire",
    preset_scurve: "Courbe en S",
    preset_soft: "Lumières douces",
    curve_hint: "Clic : ajouter · Glisser : déplacer · Clic droit / double-clic : supprimer",

    sec_masks: "Masques (Expérimental)",
    mask_add_brush: "+ Pinceau",
    mask_add_gradient: "+ Dégradé",
    mask_brush_name: "Pinceau",
    mask_gradient_name: "Dégradé",
    mask_overlay: "Masque (O)",
    mask_overlay_tip: "Affiche le masque sélectionné en superposition rouge [Touche O]",
    mask_edit_toggle: "Éditer",
    mask_edit_toggle_tip:
        "Activer/mettre en pause l'outil de masque [Échap] – clic milieu déplace toujours l'image",
    mask_opacity: "Opacité (%)",
    mask_invert_tip: "Inverser le masque",
    mask_delete_tip: "Supprimer le masque",
    mask_brush_paint: "Peindre",
    mask_brush_erase: "Effacer",
    mask_brush_size: "Taille",
    mask_brush_feather: "Contour prog.",
    mask_brush_flow: "Flux",
    mask_brush_clear: "Effacer tout",
    mask_brush_hint:
        "Clic gauche : peindre · Alt/Clic droit : effacer · [ / ] ou Maj+Molette : taille",
    mask_grad_reverse: "Inverser le sens",
    mask_grad_hint: "Glissez les points Début/Fin sur l'image · Le centre déplace le dégradé",
    mask_local_adj: "Réglages locaux",
    mask_reset_adj_tip: "Réinitialiser les réglages locaux de ce masque",

    sec_export: "Export Web (Gain Map)",
    format_label: "Format :",
    max_length_label: "Longueur max. :",
    max_length_tip: "Longueur maximale du plus grand côté de l'image en pixels",
    gm_label: "Gain Map :",
    gm_scale_label: "Échelle GM :",
    headroom_limit: "Limite headroom",
    headroom_limit_tip:
        "Plafonne le headroom HDR de la gain map (par défaut : filtrage automatique P99.98)",
    quality_base: "Qualité base",
    quality_gm: "Qualité gain map",
    avif_speed: "Vitesse AVIF",
    preview_prefix: "Estimation",
    btn_check_size: "Vérifier taille",
    btn_check_size_tip: "Calcule la taille compressée exacte en arrière-plan",
    btn_export: "Exporter pour le Web …",

    badge_sdr: "SDR (Tone-Mapped)",
    badge_compare: "Comparaison",
};

static IT: Strings = Strings {
    open_file: "Apri immagine …",
    file_filter: "HDR & Immagini (EXR, PNG, TIFF, JPEG)",
    mode_hdr: "1 · HDR",
    mode_sdr: "2 · SDR",
    mode_split: "3 · Diviso",
    mode_sbs: "4 · Affiancato",
    mode_gm: "5 · Gain Map",
    mode_over: "6 · >SDR",
    sbs_lr: "Sinistra | Destra",
    sbs_tb: "Sopra | Sotto",
    sbs_tooltip: "Cambia layout affiancato",
    sim_label: "Display target:",
    sim_full: "Completo (Originale)",
    sim_monitor: "Monitor (+2.0 EV)",
    sim_laptop: "Portatile (+1.0 EV)",
    sim_sdr: "SDR (0.0 EV)",
    clipping: "Clipping",
    clipping_tooltip:
        "Evidenzia alte luci bruciate (rosso) e ombre chiuse (blu) in SDR [Tasto C]",
    zoom_fit: "Adatta",
    hdr_active: "● HDR attivo",
    win_hdr_off: "⚠ HDR Windows disattivato",
    win_hdr_off_tooltip:
        "HDR di Windows è disattivato nelle impostazioni schermo. L'anteprima è limitata a SDR.",
    sdr_fallback: "⚠ Uscita SDR",
    licenses_button: "Licenze",
    licenses_window_title: "Licenze e note di terze parti",
    lang_tooltip: "Scegli lingua",

    empty_status:
        "Nessuna immagine caricata – apri un file OpenEXR, PNG HDR, TIFF o JPEG Ultra-HDR o trascinalo qui.",
    empty_viewport:
        "Trascina qui un'immagine HDR (OpenEXR, PNG HDR 16 bit, TIFF, JPEG Ultra-HDR)\noppure clicca su «Apri immagine …» sopra.",
    busy_loading: "Caricamento di",
    busy_exporting: "Esportazione di",
    busy_estimating: "Calcolo dimensione …",
    exported_prefix: "Esportato",
    load_error_prefix: "Errore di caricamento",
    export_error_prefix: "Errore di esportazione",
    error_prefix: "Errore",

    sec_source: "Sorgente e istogramma",
    hdr_pixels_label: "Pixel HDR",
    warn_sdr_only: "⚠ Sorgente non HDR (SDR 8 bit senza gain map).",
    warn_win_hdr: "⚠ HDR Windows disattivato – attivalo in Windows per vedere il vero HDR.",
    hist_sdr_live: "■ SDR live",
    hist_hdr_over: "■ HDR (> 0 EV)",

    sec_sdr: "Sviluppo SDR",
    btn_auto: "Auto",
    btn_auto_tooltip: "Punto di partenza automatico in base all'headroom HDR",
    btn_reset_all_tooltip: "Ripristina tutti i cursori SDR",
    btn_reset_one_tooltip: "Ripristina questo cursore",
    dblclick_reset_hint: "(Doppio clic per ripristinare)",
    sl_exposure: "Esposizione (EV)",
    sl_exposure_tip: "Regolazione globale dell'esposizione della versione SDR",
    sl_highlights: "Alte luci",
    sl_highlights_tip: "Comprimi o solleva le zone luminose",
    sl_shadows: "Ombre",
    sl_shadows_tip: "Schiarisci o approfondisci le zone scure",
    sl_contrast: "Contrasto",
    sl_contrast_tip: "Contrasto attorno al grigio medio lineare (18 %)",
    sl_white_point: "Roll-Off / Bianco",
    sl_white_point_tip: "Livello HDR oltre il quale le luci sfumano dolcemente verso il bianco SDR",
    sl_hue_preserve: "Tonalità luci (%)",
    sl_hue_preserve_tip:
        "0 % = desaturazione naturale verso il bianco, 100 % = conservazione rigorosa della tonalità",
    sl_vibrance: "Vividezza",
    sl_vibrance_tip: "Esalta i colori tenui proteggendo quelli già saturi",
    sl_saturation: "Saturazione",
    sl_saturation_tip: "Saturazione globale della versione SDR",
    sdr_colorspace: "Spazio colore SDR:",
    tone_curve: "Curva tonale",
    preset_linear: "Lineare",
    preset_scurve: "Curva a S",
    preset_soft: "Luci morbide",
    curve_hint: "Clic: aggiungi · Trascina: sposta · Clic destro / doppio clic: rimuovi",

    sec_masks: "Maschere (Sperimentale)",
    mask_add_brush: "+ Pennello",
    mask_add_gradient: "+ Gradiente",
    mask_brush_name: "Pennello",
    mask_gradient_name: "Gradiente",
    mask_overlay: "Overlay (O)",
    mask_overlay_tip: "Mostra la maschera selezionata come overlay rosso [Tasto O]",
    mask_edit_toggle: "Modifica",
    mask_edit_toggle_tip:
        "Attiva/pausa strumento maschera [Esc] – tasto centrale sposta sempre l'immagine",
    mask_opacity: "Opacità (%)",
    mask_invert_tip: "Inverti maschera",
    mask_delete_tip: "Elimina maschera",
    mask_brush_paint: "Dipingi",
    mask_brush_erase: "Cancella",
    mask_brush_size: "Dimensione",
    mask_brush_feather: "Sfumatura",
    mask_brush_flow: "Flusso",
    mask_brush_clear: "Pulisci",
    mask_brush_hint:
        "Tasto sinistro: dipingi · Alt/Destro: cancella · [ / ] o Shift+Rotella: dimensione",
    mask_grad_reverse: "Inverti direzione",
    mask_grad_hint: "Trascina i punti Inizio/Fine sull'immagine · Il centro sposta il gradiente",
    mask_local_adj: "Regolazioni locali",
    mask_reset_adj_tip: "Ripristina le regolazioni locali di questa maschera",

    sec_export: "Esportazione Web (Gain Map)",
    format_label: "Formato:",
    max_length_label: "Lunghezza max:",
    max_length_tip: "Lunghezza massima del lato lungo dell'immagine in pixel",
    gm_label: "Gain Map:",
    gm_scale_label: "Scala GM:",
    headroom_limit: "Limite headroom",
    headroom_limit_tip:
        "Limita l'headroom HDR massimo nella gain map (predefinito: filtro automatico P99.98)",
    quality_base: "Qualità base",
    quality_gm: "Qualità gain map",
    avif_speed: "Velocità AVIF",
    preview_prefix: "Stima",
    btn_check_size: "Verifica dim.",
    btn_check_size_tip: "Calcola la dimensione compressa esatta in background",
    btn_export: "Esporta per il Web …",

    badge_sdr: "SDR (Tone-Mapped)",
    badge_compare: "Confronto",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_tag_mapping_and_fallback() {
        assert_eq!(Lang::from_locale_tag("de-CH"), Some(Lang::De));
        assert_eq!(Lang::from_locale_tag("gsw_CH.UTF-8"), Some(Lang::De));
        assert_eq!(Lang::from_locale_tag("fr-CH"), Some(Lang::Fr));
        assert_eq!(Lang::from_locale_tag("it_IT"), Some(Lang::It));
        assert_eq!(Lang::from_locale_tag("en-US"), Some(Lang::En));
        assert_eq!(Lang::from_locale_tag("ja-JP"), None);
        assert_eq!(Lang::resolve_from_tags(["ja-JP", "es-ES"]), Lang::En);
        assert_eq!(Lang::resolve_from_tags(["ja-JP", "de-CH"]), Lang::De);
    }

    #[test]
    fn swiss_german_has_no_eszett() {
        let s = Lang::De.strings();
        for txt in [
            s.open_file,
            s.empty_status,
            s.empty_viewport,
            s.busy_estimating,
            s.sl_white_point,
            s.sl_white_point_tip,
            s.sl_hue_preserve_tip,
            s.btn_check_size,
            s.btn_check_size_tip,
            s.headroom_limit_tip,
            s.mask_brush_size,
            s.mask_brush_hint,
            s.mask_grad_hint,
            s.mask_edit_toggle_tip,
        ] {
            assert!(!txt.contains('ß'), "Swiss German must not contain ß: {txt}");
        }
    }
}
