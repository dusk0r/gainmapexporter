//! HDR-capable desktop UI built on `winit` + `wgpu` (`Rgba16Float` scRGB HDR
//! swapchain with automatic SDR fallback) + `egui-wgpu`.

pub mod display_hdr;
pub mod gpu_view;

use crate::colorspace::ColorPrimaries;
use crate::export::avif::{self, AvifExportOptions};
use crate::export::gainmap_gen::{self, GainMapConfig, GainMapMode};
use crate::export::jpeg::{self, JpegExportOptions};
use crate::gainmap::{linear_to_srgb, SDR_WHITE_NITS};
use crate::hdr_image::{HdrImage, HdrStats};
use crate::i18n::{Lang, Strings};
use crate::input;
use crate::masks::{LumaPreset, MaskKind, MaskLayer, MAX_MASKS};
use crate::tonemap::{self, CurvePreset, SdrParams, ToneMapper};
use display_hdr::DisplayHdrStatus;
use gpu_view::{
    HdrGpuResources, HdrUniforms, HdrViewportCallback, MaskUniforms, PreviewMode, ViewUniformConfig,
};
use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Icon, Theme, Window, WindowId};

const LICENSES_TEXT: &str = include_str!("../../licenses.txt");

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExportFormat {
    Jpeg,
    Avif,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SimDisplay {
    Full,
    Monitor2Ev,
    Laptop1Ev,
    Sdr0Ev,
}

impl SimDisplay {
    const ALL: [SimDisplay; 4] = [
        SimDisplay::Full,
        SimDisplay::Monitor2Ev,
        SimDisplay::Laptop1Ev,
        SimDisplay::Sdr0Ev,
    ];

    fn label(self, s: &Strings) -> &'static str {
        match self {
            SimDisplay::Full => s.sim_full,
            SimDisplay::Monitor2Ev => s.sim_monitor,
            SimDisplay::Laptop1Ev => s.sim_laptop,
            SimDisplay::Sdr0Ev => s.sim_sdr,
        }
    }

    fn headroom_ev(self) -> Option<f32> {
        match self {
            SimDisplay::Full => None,
            SimDisplay::Monitor2Ev => Some(2.0),
            SimDisplay::Laptop1Ev => Some(1.0),
            SimDisplay::Sdr0Ev => Some(0.0),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GradientHandle {
    Start,
    End,
    Center,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RadialHandle {
    Center,
    RadiusX,
    RadiusY,
    Create,
}

enum BgResult {
    Loaded(PathBuf, Result<HdrImage, String>),
    Exported(PathBuf, Result<usize, String>),
    Estimated(Result<(usize, usize, f32, f32), String>),
}

/// Application state independent of the wgpu surface.
struct ExporterState {
    image: Option<Arc<HdrImage>>,
    stats: Option<HdrStats>,
    hdr_hist: [u32; 128],
    sdr_hist: [u32; 128],
    sdr_hist_dirty: bool,
    hdr_hist_max_ev: f32,
    image_gen: u64,
    source_path: Option<PathBuf>,
    pending_title: Option<String>,

    preview_mode: PreviewMode,
    sbs_vertical: bool,
    sim_display: SimDisplay,
    show_clipping: bool,
    split_pos: f32,
    dragging_split: bool,
    zoom_fit: bool,
    zoom_scale: f32,
    pan: egui::Vec2,
    hover_readout: Option<String>,

    sdr_params: SdrParams,
    auto_defaults: SdrParams,
    dragging_curve_pt: Option<usize>,

    // Local masks (experimental)
    next_mask_id: u64,
    masks_gen: u64,
    selected_mask: Option<usize>,
    mask_edit_active: bool,
    show_mask_overlay: bool,
    brush_radius: f32,
    brush_feather: f32,
    brush_flow: f32,
    brush_erase: bool,
    last_brush_uv: Option<[f32; 2]>,
    dragging_gradient_handle: Option<GradientHandle>,
    gradient_drag_anchor: Option<([f32; 2], [f32; 2], [f32; 2])>,
    dragging_radial_handle: Option<RadialHandle>,
    radial_drag_anchor: Option<([f32; 2], [f32; 2])>,

    export_format: ExportFormat,
    max_edge: u32,
    gm_mode: GainMapMode,
    gm_downscale: u32,
    use_headroom_cap: bool,
    headroom_cap_ev: f32,
    base_quality: u8,
    gm_quality: u8,
    avif_speed: u8,
    size_estimate: Option<String>,

    busy_msg: Option<String>,
    status_msg: Option<String>,
    lang: Lang,
    show_licenses: bool,
    tx: mpsc::Sender<BgResult>,
    rx: mpsc::Receiver<BgResult>,
}

impl ExporterState {
    fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            image: None,
            stats: None,
            hdr_hist: [0; 128],
            sdr_hist: [0; 128],
            sdr_hist_dirty: false,
            hdr_hist_max_ev: 2.0,
            image_gen: 0,
            source_path: None,
            pending_title: None,
            preview_mode: PreviewMode::SideBySide,
            sbs_vertical: false,
            sim_display: SimDisplay::Full,
            show_clipping: false,
            split_pos: 0.5,
            dragging_split: false,
            zoom_fit: true,
            zoom_scale: 1.0,
            pan: egui::Vec2::ZERO,
            hover_readout: None,
            sdr_params: SdrParams::default(),
            auto_defaults: SdrParams::default(),
            dragging_curve_pt: None,
            next_mask_id: 1,
            masks_gen: 1,
            selected_mask: None,
            mask_edit_active: false,
            show_mask_overlay: true,
            brush_radius: 0.08,
            brush_feather: 0.5,
            brush_flow: 0.7,
            brush_erase: false,
            last_brush_uv: None,
            dragging_gradient_handle: None,
            gradient_drag_anchor: None,
            dragging_radial_handle: None,
            radial_drag_anchor: None,
            export_format: ExportFormat::Jpeg,
            max_edge: 0,
            gm_mode: GainMapMode::Mono,
            gm_downscale: 2,
            use_headroom_cap: false,
            headroom_cap_ev: 3.5,
            base_quality: 85,
            gm_quality: 80,
            avif_speed: 6,
            size_estimate: None,
            busy_msg: None,
            status_msg: None,
            lang: Lang::detect(),
            show_licenses: false,
            tx,
            rx,
        }
    }

    fn start_load(&mut self, path: PathBuf) {
        let s = self.lang.strings();
        self.busy_msg = Some(format!(
            "{} {} …",
            s.busy_loading,
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        ));
        self.size_estimate = None;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let res = input::load(&path);
            let _ = tx.send(BgResult::Loaded(path, res));
        });
    }

    fn build_gm_config(&self, hdr: &HdrImage) -> GainMapConfig {
        let hdr_primaries = if hdr.primaries == ColorPrimaries::Srgb {
            ColorPrimaries::Srgb
        } else {
            ColorPrimaries::DisplayP3
        };
        GainMapConfig {
            mode: self.gm_mode,
            downscale: self.gm_downscale,
            hdr_primaries,
            max_headroom_ev: if self.use_headroom_cap {
                Some(self.headroom_cap_ev)
            } else {
                None
            },
            ..Default::default()
        }
    }

    fn start_export(&mut self, out_path: PathBuf) {
        let Some(hdr) = self.image.clone() else {
            return;
        };
        let max_edge = self.max_edge;
        let sdr_params = self.sdr_params.clone();
        let gm_cfg = self.build_gm_config(&hdr);
        let fmt = self.export_format;
        let base_q = self.base_quality;
        let gm_q = self.gm_quality;
        let speed = self.avif_speed;
        let s = self.lang.strings();
        self.busy_msg = Some(format!(
            "{} {} …",
            s.busy_exporting,
            out_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        ));
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let work = if max_edge > 0 {
                hdr.resize_max_edge(max_edge)
            } else {
                (*hdr).clone()
            };
            let synth = gainmap_gen::synthesize(&work, &sdr_params, &gm_cfg);
            let bytes = match fmt {
                ExportFormat::Jpeg => jpeg::encode(
                    &synth,
                    JpegExportOptions {
                        base_quality: base_q,
                        gainmap_quality: gm_q,
                    },
                ),
                ExportFormat::Avif => avif::encode(
                    &synth,
                    AvifExportOptions {
                        base_quality: base_q as f32,
                        gainmap_quality: gm_q as f32,
                        speed,
                    },
                ),
            };
            let res = bytes.and_then(|b| {
                let len = b.len();
                std::fs::write(&out_path, &b)
                    .map(|()| len)
                    .map_err(|e| format!("Schreibfehler: {e}"))
            });
            let _ = tx.send(BgResult::Exported(out_path, res));
        });
    }

    fn start_estimate(&mut self) {
        let Some(hdr) = self.image.clone() else {
            return;
        };
        let max_edge = self.max_edge;
        let sdr_params = self.sdr_params.clone();
        let gm_cfg = self.build_gm_config(&hdr);
        let fmt = self.export_format;
        let base_q = self.base_quality;
        let gm_q = self.gm_quality;
        let speed = self.avif_speed;
        self.busy_msg = Some(self.lang.strings().busy_estimating.into());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let work = if max_edge > 0 {
                hdr.resize_max_edge(max_edge)
            } else {
                (*hdr).clone()
            };
            let synth = gainmap_gen::synthesize(&work, &sdr_params, &gm_cfg);
            let g_min = synth.metadata.gain_map_min;
            let g_max = synth.metadata.gain_map_max;
            let res = match fmt {
                ExportFormat::Jpeg => jpeg::encode(
                    &synth,
                    JpegExportOptions {
                        base_quality: base_q,
                        gainmap_quality: gm_q,
                    },
                )
                .map(|b| {
                    let gm_len = match &synth.gm_pixels {
                        gainmap_gen::GainMapPixels::Mono(p) => {
                            let mut v = Vec::new();
                            let _ = jpeg_encoder::Encoder::new(&mut v, gm_q.clamp(1, 100)).encode(
                                p,
                                synth.gm_width as u16,
                                synth.gm_height as u16,
                                jpeg_encoder::ColorType::Luma,
                            );
                            v.len()
                        }
                        gainmap_gen::GainMapPixels::Rgb(p) => {
                            let mut v = Vec::new();
                            let _ = jpeg_encoder::Encoder::new(&mut v, gm_q.clamp(1, 100)).encode(
                                p,
                                synth.gm_width as u16,
                                synth.gm_height as u16,
                                jpeg_encoder::ColorType::Rgb,
                            );
                            v.len()
                        }
                    };
                    (b.len(), gm_len, g_min, g_max)
                }),
                ExportFormat::Avif => avif::encode(
                    &synth,
                    AvifExportOptions {
                        base_quality: base_q as f32,
                        gainmap_quality: gm_q as f32,
                        speed,
                    },
                )
                .map(|b| (b.len(), 0, g_min, g_max)),
            };
            let _ = tx.send(BgResult::Estimated(res));
        });
    }

    fn poll_bg(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            self.busy_msg = None;
            match msg {
                BgResult::Loaded(path, Ok(hdr)) => {
                    let stats = hdr.stats();
                    let sdr_cs = if hdr.primaries == ColorPrimaries::Srgb {
                        ColorPrimaries::Srgb
                    } else {
                        ColorPrimaries::DisplayP3
                    };
                    let auto = SdrParams::auto_for(&stats, sdr_cs);
                    self.sdr_params = auto.clone();
                    self.auto_defaults = auto;
                    self.compute_hdr_hist(&hdr, &stats);
                    self.compute_sdr_hist(&hdr);
                    self.sdr_hist_dirty = false;
                    let fname = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    self.pending_title = Some(format!("{fname} – Gain-Map Exporter"));
                    self.status_msg = Some(format!(
                        "{fname} · {}×{} · {} · Headroom {:+.2} EV ({:.0} cd/m²)",
                        hdr.width,
                        hdr.height,
                        hdr.source_format,
                        stats.headroom_ev,
                        stats.max_lum * SDR_WHITE_NITS
                    ));
                    self.source_path = Some(path);
                    self.image = Some(Arc::new(hdr));
                    self.stats = Some(stats);
                    self.image_gen = self.image_gen.wrapping_add(1);
                    self.masks_gen = self.masks_gen.wrapping_add(1);
                    self.selected_mask = None;
                    self.mask_edit_active = false;
                    self.last_brush_uv = None;
                    self.dragging_gradient_handle = None;
                    self.dragging_radial_handle = None;
                    self.gradient_drag_anchor = None;
                    self.dragging_radial_handle = None;
                    self.radial_drag_anchor = None;
                    self.zoom_fit = true;
                    self.zoom_scale = 1.0;
                    self.pan = egui::Vec2::ZERO;
                    self.size_estimate = None;
                }
                BgResult::Loaded(_, Err(e)) => {
                    self.status_msg =
                        Some(format!("{}: {e}", self.lang.strings().load_error_prefix));
                }
                BgResult::Exported(path, Ok(bytes)) => {
                    self.status_msg = Some(format!(
                        "{}: {} ({:.1} KB)",
                        self.lang.strings().exported_prefix,
                        path.display(),
                        bytes as f64 / 1024.0
                    ));
                }
                BgResult::Exported(_, Err(e)) => {
                    self.status_msg =
                        Some(format!("{}: {e}", self.lang.strings().export_error_prefix));
                }
                BgResult::Estimated(Ok((total, gm, g_min, g_max))) => {
                    let kb = total as f64 / 1024.0;
                    if gm > 0 && total > gm {
                        let pct = gm as f64 / (total - gm) as f64 * 100.0;
                        self.size_estimate = Some(format!(
                            "{kb:.1} KB · GM +{pct:.1} % ({g_min:+.2}..{g_max:+.2} EV)"
                        ));
                    } else {
                        self.size_estimate =
                            Some(format!("{kb:.1} KB · Gain {g_min:+.2}..{g_max:+.2} EV"));
                    }
                }
                BgResult::Estimated(Err(e)) => {
                    self.size_estimate = Some(format!("{}: {e}", self.lang.strings().error_prefix));
                }
            }
        }
    }

    fn compute_hdr_hist(&mut self, hdr: &HdrImage, stats: &HdrStats) {
        self.hdr_hist = [0; 128];
        let lo = -10.0f32;
        let hi = stats.headroom_ev.max(0.5);
        self.hdr_hist_max_ev = hi;
        let span = (hi - lo).max(1e-4);
        let w = hdr.primaries.luma_weights();
        let step = (hdr.pixels.len() / 160_000).max(1);
        for px in hdr.pixels.iter().step_by(step) {
            let y = (w[0] * px[0] + w[1] * px[1] + w[2] * px[2]).max(1e-4);
            let ev = y.log2();
            let bin = (((ev - lo) / span) * 127.0).clamp(0.0, 127.0).round() as usize;
            self.hdr_hist[bin] += 1;
        }
    }

    fn compute_sdr_hist(&mut self, hdr: &HdrImage) {
        self.sdr_hist = [0; 128];
        let lo = -10.0f32;
        let hi = self.hdr_hist_max_ev.max(0.5);
        let span = (hi - lo).max(1e-4);
        let lut = self.sdr_params.curve_lut();
        let luma_w = self.sdr_params.sdr_primaries.luma_weights();
        let w = hdr.width.max(1);
        let h = hdr.height.max(1);
        let inv_w = 1.0 / w as f32;
        let inv_h = 1.0 / h as f32;
        let aspect = w as f32 / h as f32;
        // Fast strided sample (~32k pixels) so SDR histogram updates instantaneously while dragging sliders
        let step = (hdr.pixels.len() / 32_000).max(1);
        for (idx, &px) in hdr.pixels.iter().enumerate().step_by(step) {
            let x = (idx as u32) % w;
            let y = (idx as u32) / w;
            let u = (x as f32 + 0.5) * inv_w;
            let v = (y as f32 + 0.5) * inv_h;
            let in_cs = HdrImage::convert_rgb(px, hdr.primaries, self.sdr_params.sdr_primaries);
            let sdr = tonemap::eval_pixel_at(in_cs, u, v, aspect, &self.sdr_params, &lut);
            let y = (luma_w[0] * sdr[0] + luma_w[1] * sdr[1] + luma_w[2] * sdr[2]).max(1e-4);
            let ev = y.log2();
            let bin = (((ev - lo) / span) * 127.0).clamp(0.0, 127.0).round() as usize;
            self.sdr_hist[bin] += 1;
        }
    }

    /// Helper for a compact slider row with label, slider, and single-value reset (`↺` + double-click).
    /// When `active_drag` is `Some`, sets it to `true` while the user holds/drags this slider so
    /// mask overlays auto-hide during tonal/color adjustments.
    #[allow(clippy::too_many_arguments)]
    fn param_slider_ex(
        ui: &mut egui::Ui,
        s: &Strings,
        label: &str,
        val: &mut f32,
        range: std::ops::RangeInclusive<f32>,
        default_val: f32,
        log_scale: bool,
        tooltip: &str,
        active_drag: Option<&mut bool>,
    ) -> bool {
        let mut changed = false;
        let mut interacting = false;
        ui.horizontal(|ui| {
            let lbl = ui
                .add_sized(
                    [118.0, 18.0],
                    egui::Label::new(label).sense(egui::Sense::click()),
                )
                .on_hover_text(format!("{tooltip}\n{}", s.dblclick_reset_hint));
            if lbl.double_clicked() && (*val - default_val).abs() > 1e-5 {
                *val = default_val;
                changed = true;
            }
            let mut slider = egui::Slider::new(val, range).clamping(egui::SliderClamping::Always);
            if log_scale {
                slider = slider.logarithmic(true);
            }
            let sr = ui.add(slider);
            if sr.dragged() || sr.is_pointer_button_down_on() {
                interacting = true;
            }
            if sr.changed() {
                changed = true;
            }
            if sr.double_clicked() && (*val - default_val).abs() > 1e-5 {
                *val = default_val;
                changed = true;
            }
            let is_modified = (*val - default_val).abs() > 1e-3;
            if ui
                .add_enabled(is_modified, egui::Button::new("↺").small().frame(false))
                .on_hover_text(s.btn_reset_one_tooltip)
                .clicked()
            {
                *val = default_val;
                changed = true;
            }
        });
        if interacting {
            if let Some(flag) = active_drag {
                *flag = true;
            }
        }
        changed
    }

    #[allow(clippy::too_many_arguments)]
    fn param_slider(
        ui: &mut egui::Ui,
        s: &Strings,
        label: &str,
        val: &mut f32,
        range: std::ops::RangeInclusive<f32>,
        default_val: f32,
        log_scale: bool,
        tooltip: &str,
    ) -> bool {
        Self::param_slider_ex(
            ui,
            s,
            label,
            val,
            range,
            default_val,
            log_scale,
            tooltip,
            None,
        )
    }

    fn build_ui(&mut self, ctx: &egui::Context, hdr_status: DisplayHdrStatus) {
        let is_hdr_surface = hdr_status == DisplayHdrStatus::Active;
        self.poll_bg();
        let s = self.lang.strings();

        // Global shortcuts (1..6 preview modes, C clipping, 0/F Fit, = 1:1),
        // hold-to-compare (Ctrl/Space), and hold-to-bypass-masks (M).
        let mut hold_compare = false;
        let mut hold_bypass_masks = false;
        let mut hide_overlay_for_drag = self.dragging_curve_pt.is_some();
        if !ctx.wants_keyboard_input() {
            ctx.input(|i| {
                hold_compare = i.modifiers.ctrl || i.key_down(egui::Key::Space);
                hold_bypass_masks = i.key_down(egui::Key::M);
                if i.key_pressed(egui::Key::Num1) {
                    self.preview_mode = PreviewMode::HdrOriginal;
                } else if i.key_pressed(egui::Key::Num2) {
                    self.preview_mode = PreviewMode::SdrPreview;
                } else if i.key_pressed(egui::Key::Num3) {
                    self.preview_mode = PreviewMode::SplitHdrSdr;
                } else if i.key_pressed(egui::Key::Num4) {
                    self.preview_mode = PreviewMode::SideBySide;
                } else if i.key_pressed(egui::Key::Num5) {
                    self.preview_mode = PreviewMode::GainMap;
                } else if i.key_pressed(egui::Key::Num6) {
                    self.preview_mode = PreviewMode::HeadroomHighlight;
                } else if i.key_pressed(egui::Key::C) {
                    self.show_clipping = !self.show_clipping;
                } else if i.key_pressed(egui::Key::Num0) || i.key_pressed(egui::Key::F) {
                    self.zoom_fit = true;
                    self.zoom_scale = 1.0;
                    self.pan = egui::Vec2::ZERO;
                } else if i.key_pressed(egui::Key::Equals) {
                    self.zoom_fit = false;
                    self.zoom_scale = 1.0;
                    self.pan = egui::Vec2::ZERO;
                } else if i.key_pressed(egui::Key::O) && self.selected_mask.is_some() {
                    self.show_mask_overlay = !self.show_mask_overlay;
                } else if i.key_pressed(egui::Key::Escape) {
                    self.mask_edit_active = false;
                    self.last_brush_uv = None;
                    self.dragging_gradient_handle = None;
                    self.gradient_drag_anchor = None;
                    self.dragging_radial_handle = None;
                    self.radial_drag_anchor = None;
                } else if i.key_pressed(egui::Key::OpenBracket) {
                    self.brush_radius = (self.brush_radius * 0.85).clamp(0.008, 0.45);
                } else if i.key_pressed(egui::Key::CloseBracket) {
                    self.brush_radius = (self.brush_radius / 0.85).clamp(0.008, 0.45);
                }
            });
        }

        // === TOP BAR ===
        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button(s.open_file).clicked() {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter(s.file_filter, &["exr", "png", "tif", "tiff", "jpg", "jpeg"])
                        .pick_file()
                    {
                        self.start_load(p);
                    }
                }
                ui.separator();

                // Direct segmented view buttons (1..6)
                for m in PreviewMode::ALL {
                    if ui
                        .selectable_label(self.preview_mode == m, m.short_label(s))
                        .clicked()
                    {
                        self.preview_mode = m;
                    }
                }
                if self.preview_mode == PreviewMode::SideBySide {
                    let orient_lbl = if self.sbs_vertical {
                        s.sbs_tb
                    } else {
                        s.sbs_lr
                    };
                    if ui
                        .small_button(orient_lbl)
                        .on_hover_text(s.sbs_tooltip)
                        .clicked()
                    {
                        self.sbs_vertical = !self.sbs_vertical;
                    }
                }

                ui.separator();
                ui.label(s.sim_label);
                egui::ComboBox::from_id_salt("sim_display")
                    .width(126.0)
                    .selected_text(self.sim_display.label(s))
                    .show_ui(ui, |ui| {
                        for d in SimDisplay::ALL {
                            ui.selectable_value(&mut self.sim_display, d, d.label(s));
                        }
                    });

                ui.checkbox(&mut self.show_clipping, s.clipping)
                    .on_hover_text(s.clipping_tooltip);

                ui.separator();
                if ui.selectable_label(self.zoom_fit, s.zoom_fit).clicked() {
                    self.zoom_fit = true;
                    self.zoom_scale = 1.0;
                    self.pan = egui::Vec2::ZERO;
                }
                if ui
                    .selectable_label(
                        !self.zoom_fit && (self.zoom_scale - 1.0).abs() < 1e-3,
                        "1:1",
                    )
                    .clicked()
                {
                    self.zoom_fit = false;
                    self.zoom_scale = 1.0;
                    self.pan = egui::Vec2::ZERO;
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // Language selector (DE / EN / FR / IT)
                    egui::ComboBox::from_id_salt("lang_selector")
                        .width(46.0)
                        .selected_text(self.lang.code())
                        .show_ui(ui, |ui| {
                            for l in Lang::ALL {
                                ui.selectable_value(&mut self.lang, l, l.native_name());
                            }
                        })
                        .response
                        .on_hover_text(s.lang_tooltip);

                    if ui.small_button(s.licenses_button).clicked() {
                        self.show_licenses = !self.show_licenses;
                    }
                    ui.separator();

                    match hdr_status {
                        DisplayHdrStatus::Active => {
                            ui.colored_label(
                                egui::Color32::from_rgb(95, 220, 120),
                                egui::RichText::new(s.hdr_active).monospace().small(),
                            );
                        }
                        DisplayHdrStatus::OsHdrDisabled => {
                            ui.colored_label(
                                egui::Color32::from_rgb(245, 185, 65),
                                egui::RichText::new(s.win_hdr_off).monospace().small(),
                            )
                            .on_hover_text(s.win_hdr_off_tooltip);
                        }
                        DisplayHdrStatus::SurfaceSdrFallback => {
                            ui.colored_label(
                                egui::Color32::from_rgb(245, 185, 65),
                                egui::RichText::new(s.sdr_fallback).monospace().small(),
                            );
                        }
                    }
                    if let Some(msg) = &self.busy_msg {
                        ui.separator();
                        ui.add(egui::Spinner::new().size(14.0));
                        ui.label(egui::RichText::new(msg).small());
                    }
                });
            });
        });

        // === BOTTOM STATUS BAR + LIVE PIXEL INSPECTOR ===
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                let st = self.status_msg.as_deref().unwrap_or(s.empty_status);
                ui.label(egui::RichText::new(st).small().monospace());
                if let Some(readout) = &self.hover_readout {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(readout)
                                .small()
                                .monospace()
                                .color(egui::Color32::from_gray(220)),
                        );
                    });
                }
            });
        });

        // === RIGHT CONTROL PANEL ===
        egui::SidePanel::right("controls")
            .default_width(365.0)
            .width_range(320.0..=480.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_space(4.0);

                        // --- Section 1: Source & Dual Histogram ---
                        if let (Some(img), Some(stats)) = (&self.image, &self.stats) {
                            egui::CollapsingHeader::new(egui::RichText::new(s.sec_source).strong())
                                .default_open(true)
                                .show(ui, |ui| {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{} · {}×{} px",
                                            img.source_format, img.width, img.height
                                        ))
                                        .monospace()
                                        .small(),
                                    );
                                    if let Some(cs) = &img.source_color_space {
                                        ui.label(egui::RichText::new(cs).small().weak());
                                    }
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "Peak: {:.0} cd/m² ({:+.2} EV) · {}: {:.1} %",
                                            stats.max_lum * SDR_WHITE_NITS,
                                            stats.headroom_ev,
                                            s.hdr_pixels_label,
                                            stats.hdr_pixel_percent
                                        ))
                                        .small()
                                        .monospace(),
                                    );
                                    if img.is_sdr_only {
                                        ui.add_space(4.0);
                                        ui.colored_label(
                                            egui::Color32::from_rgb(245, 185, 65),
                                            s.warn_sdr_only,
                                        );
                                    }
                                    if hdr_status == DisplayHdrStatus::OsHdrDisabled {
                                        ui.add_space(2.0);
                                        ui.colored_label(
                                            egui::Color32::from_rgb(245, 185, 65),
                                            s.warn_win_hdr,
                                        );
                                    }
                                    self.draw_dual_histogram(ui, s);
                                });
                            ui.separator();
                        }

                        // --- Section 2: SDR Development ---
                        let mut sdr_changed = false;
                        egui::CollapsingHeader::new(egui::RichText::new(s.sec_sdr).strong())
                            .default_open(true)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    egui::ComboBox::from_id_salt("tone_mapper")
                                        .width(175.0)
                                        .selected_text(self.sdr_params.tone_mapper.name())
                                        .show_ui(ui, |ui| {
                                            for tm in ToneMapper::ALL {
                                                if ui
                                                    .selectable_value(
                                                        &mut self.sdr_params.tone_mapper,
                                                        tm,
                                                        tm.name(),
                                                    )
                                                    .changed()
                                                {
                                                    sdr_changed = true;
                                                }
                                            }
                                        });
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .small_button("↺")
                                                .on_hover_text(s.btn_reset_all_tooltip)
                                                .clicked()
                                            {
                                                let cs = self.sdr_params.sdr_primaries;
                                                let masks =
                                                    std::mem::take(&mut self.sdr_params.masks);
                                                self.sdr_params = SdrParams {
                                                    sdr_primaries: cs,
                                                    masks,
                                                    ..Default::default()
                                                };
                                                self.dragging_curve_pt = None;
                                                sdr_changed = true;
                                            }
                                            if ui
                                                .small_button(s.btn_auto)
                                                .on_hover_text(s.btn_auto_tooltip)
                                                .clicked()
                                            {
                                                if let Some(stats) = &self.stats {
                                                    let masks =
                                                        std::mem::take(&mut self.sdr_params.masks);
                                                    let auto = SdrParams::auto_for(
                                                        stats,
                                                        self.sdr_params.sdr_primaries,
                                                    );
                                                    self.sdr_params = SdrParams {
                                                        masks,
                                                        ..auto.clone()
                                                    };
                                                    self.auto_defaults = auto;
                                                    self.dragging_curve_pt = None;
                                                    sdr_changed = true;
                                                }
                                            }
                                        },
                                    );
                                });

                                ui.add_space(4.0);
                                let def = self.auto_defaults.clone();
                                sdr_changed |= Self::param_slider_ex(
                                    ui,
                                    s,
                                    s.sl_exposure,
                                    &mut self.sdr_params.exposure_ev,
                                    -4.0..=4.0,
                                    def.exposure_ev,
                                    false,
                                    s.sl_exposure_tip,
                                    Some(&mut hide_overlay_for_drag),
                                );
                                sdr_changed |= Self::param_slider_ex(
                                    ui,
                                    s,
                                    s.sl_highlights,
                                    &mut self.sdr_params.highlights,
                                    -1.0..=1.0,
                                    0.0,
                                    false,
                                    s.sl_highlights_tip,
                                    Some(&mut hide_overlay_for_drag),
                                );
                                sdr_changed |= Self::param_slider_ex(
                                    ui,
                                    s,
                                    s.sl_shadows,
                                    &mut self.sdr_params.shadows,
                                    -1.0..=1.0,
                                    0.0,
                                    false,
                                    s.sl_shadows_tip,
                                    Some(&mut hide_overlay_for_drag),
                                );
                                sdr_changed |= Self::param_slider_ex(
                                    ui,
                                    s,
                                    s.sl_whites,
                                    &mut self.sdr_params.whites,
                                    -1.0..=1.0,
                                    0.0,
                                    false,
                                    s.sl_whites_tip,
                                    Some(&mut hide_overlay_for_drag),
                                );
                                sdr_changed |= Self::param_slider_ex(
                                    ui,
                                    s,
                                    s.sl_blacks,
                                    &mut self.sdr_params.blacks,
                                    -1.0..=1.0,
                                    0.0,
                                    false,
                                    s.sl_blacks_tip,
                                    Some(&mut hide_overlay_for_drag),
                                );
                                sdr_changed |= Self::param_slider_ex(
                                    ui,
                                    s,
                                    s.sl_contrast,
                                    &mut self.sdr_params.contrast,
                                    0.5..=2.0,
                                    1.0,
                                    false,
                                    s.sl_contrast_tip,
                                    Some(&mut hide_overlay_for_drag),
                                );
                                sdr_changed |= Self::param_slider_ex(
                                    ui,
                                    s,
                                    s.sl_temperature,
                                    &mut self.sdr_params.temperature,
                                    -1.0..=1.0,
                                    0.0,
                                    false,
                                    s.sl_temperature_tip,
                                    Some(&mut hide_overlay_for_drag),
                                );
                                sdr_changed |= Self::param_slider_ex(
                                    ui,
                                    s,
                                    s.sl_tint,
                                    &mut self.sdr_params.tint,
                                    -1.0..=1.0,
                                    0.0,
                                    false,
                                    s.sl_tint_tip,
                                    Some(&mut hide_overlay_for_drag),
                                );
                                if self.sdr_params.tone_mapper != ToneMapper::LinearClamp {
                                    sdr_changed |= Self::param_slider_ex(
                                        ui,
                                        s,
                                        s.sl_white_point,
                                        &mut self.sdr_params.white_point,
                                        1.2..=16.0,
                                        def.white_point,
                                        true,
                                        s.sl_white_point_tip,
                                        Some(&mut hide_overlay_for_drag),
                                    );
                                    let mut hue_pct =
                                        self.sdr_params.highlight_hue_preserve * 100.0;
                                    if Self::param_slider_ex(
                                        ui,
                                        s,
                                        s.sl_hue_preserve,
                                        &mut hue_pct,
                                        0.0..=100.0,
                                        35.0,
                                        false,
                                        s.sl_hue_preserve_tip,
                                        Some(&mut hide_overlay_for_drag),
                                    ) {
                                        self.sdr_params.highlight_hue_preserve = hue_pct / 100.0;
                                        sdr_changed = true;
                                    }
                                }
                                let mut gc_pct = self.sdr_params.gamut_compress * 100.0;
                                if Self::param_slider_ex(
                                    ui,
                                    s,
                                    s.sl_gamut_compress,
                                    &mut gc_pct,
                                    0.0..=100.0,
                                    75.0,
                                    false,
                                    s.sl_gamut_compress_tip,
                                    Some(&mut hide_overlay_for_drag),
                                ) {
                                    self.sdr_params.gamut_compress =
                                        (gc_pct / 100.0).clamp(0.0, 1.0);
                                    sdr_changed = true;
                                }
                                sdr_changed |= Self::param_slider_ex(
                                    ui,
                                    s,
                                    s.sl_vibrance,
                                    &mut self.sdr_params.vibrance,
                                    -1.0..=1.0,
                                    0.0,
                                    false,
                                    s.sl_vibrance_tip,
                                    Some(&mut hide_overlay_for_drag),
                                );
                                sdr_changed |= Self::param_slider_ex(
                                    ui,
                                    s,
                                    s.sl_saturation,
                                    &mut self.sdr_params.saturation,
                                    0.0..=2.0,
                                    1.0,
                                    false,
                                    s.sl_saturation_tip,
                                    Some(&mut hide_overlay_for_drag),
                                );

                                ui.horizontal(|ui| {
                                    ui.label(s.sdr_colorspace);
                                    if ui
                                        .selectable_value(
                                            &mut self.sdr_params.sdr_primaries,
                                            ColorPrimaries::Srgb,
                                            "sRGB",
                                        )
                                        .changed()
                                    {
                                        sdr_changed = true;
                                    }
                                    if ui
                                        .selectable_value(
                                            &mut self.sdr_params.sdr_primaries,
                                            ColorPrimaries::DisplayP3,
                                            "Display P3",
                                        )
                                        .changed()
                                    {
                                        sdr_changed = true;
                                    }
                                });

                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new(s.tone_curve).strong());
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            for (preset, lbl) in [
                                                (CurvePreset::SoftHighlights, s.preset_soft),
                                                (CurvePreset::SCurve, s.preset_scurve),
                                                (CurvePreset::Linear, s.preset_linear),
                                            ] {
                                                if ui.small_button(lbl).clicked() {
                                                    self.sdr_params.curve_points = preset.points();
                                                    self.dragging_curve_pt = None;
                                                    sdr_changed = true;
                                                }
                                            }
                                        },
                                    );
                                });
                                if self.draw_tone_curve_editor(ui, s) {
                                    sdr_changed = true;
                                }
                            });

                        ui.separator();

                        // --- Section 3: Local Masks (Experimental) ---
                        if self.draw_masks_section(ui, s, &mut hide_overlay_for_drag) {
                            sdr_changed = true;
                        }

                        if sdr_changed {
                            self.sdr_hist_dirty = true;
                            self.size_estimate = None;
                        }
                        if self.sdr_hist_dirty {
                            if let Some(img) = self.image.clone() {
                                self.compute_sdr_hist(&img);
                                self.sdr_hist_dirty = false;
                            }
                        }

                        ui.separator();

                        // --- Section 4: Web Export (Gain Map) ---
                        egui::CollapsingHeader::new(egui::RichText::new(s.sec_export).strong())
                            .default_open(true)
                            .show(ui, |ui| {
                                let mut exp_changed = false;
                                ui.horizontal(|ui| {
                                    ui.label(s.format_label);
                                    exp_changed |= ui
                                        .selectable_value(
                                            &mut self.export_format,
                                            ExportFormat::Jpeg,
                                            "Ultra-HDR JPEG",
                                        )
                                        .changed();
                                    exp_changed |= ui
                                        .selectable_value(
                                            &mut self.export_format,
                                            ExportFormat::Avif,
                                            "HDR AVIF (tmap)",
                                        )
                                        .changed();
                                });
                                ui.horizontal(|ui| {
                                    ui.label(s.max_length_label).on_hover_text(s.max_length_tip);
                                    for (px, lbl) in [
                                        (0, "Orig"),
                                        (3840, "3840"),
                                        (2560, "2560"),
                                        (1920, "1920"),
                                        (1280, "1280"),
                                    ] {
                                        exp_changed |= ui
                                            .selectable_value(&mut self.max_edge, px, lbl)
                                            .changed();
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label(s.gm_label);
                                    exp_changed |= ui
                                        .selectable_value(
                                            &mut self.gm_mode,
                                            GainMapMode::Mono,
                                            "1ch Mono",
                                        )
                                        .changed();
                                    exp_changed |= ui
                                        .selectable_value(
                                            &mut self.gm_mode,
                                            GainMapMode::Rgb,
                                            "3ch RGB",
                                        )
                                        .changed();
                                });
                                ui.horizontal(|ui| {
                                    ui.label(s.gm_scale_label);
                                    for (ds, lbl) in [(1, "1/1"), (2, "1/2"), (4, "1/4")] {
                                        exp_changed |= ui
                                            .selectable_value(&mut self.gm_downscale, ds, lbl)
                                            .changed();
                                    }
                                });
                                ui.horizontal(|ui| {
                                    exp_changed |= ui
                                        .checkbox(&mut self.use_headroom_cap, s.headroom_limit)
                                        .on_hover_text(s.headroom_limit_tip)
                                        .changed();
                                    if self.use_headroom_cap {
                                        exp_changed |= ui
                                            .add(
                                                egui::Slider::new(
                                                    &mut self.headroom_cap_ev,
                                                    1.0..=5.0,
                                                )
                                                .suffix(" EV"),
                                            )
                                            .changed();
                                    } else {
                                        ui.label(
                                            egui::RichText::new("Auto (P99.98)").small().weak(),
                                        );
                                    }
                                });
                                exp_changed |= ui
                                    .add(
                                        egui::Slider::new(&mut self.base_quality, 30..=100)
                                            .text(s.quality_base),
                                    )
                                    .changed();
                                exp_changed |= ui
                                    .add(
                                        egui::Slider::new(&mut self.gm_quality, 30..=100)
                                            .text(s.quality_gm),
                                    )
                                    .changed();
                                if self.export_format == ExportFormat::Avif {
                                    exp_changed |= ui
                                        .add(
                                            egui::Slider::new(&mut self.avif_speed, 1..=10)
                                                .text(s.avif_speed),
                                        )
                                        .changed();
                                }
                                if exp_changed {
                                    self.size_estimate = None;
                                }

                                if let Some(est) = &self.size_estimate {
                                    ui.add_space(4.0);
                                    ui.label(
                                        egui::RichText::new(format!("{}: {est}", s.preview_prefix))
                                            .small()
                                            .monospace(),
                                    );
                                }

                                ui.add_space(6.0);
                                let can_export = self.image.is_some() && self.busy_msg.is_none();
                                ui.horizontal(|ui| {
                                    if ui
                                        .add_enabled(
                                            can_export,
                                            egui::Button::new(s.btn_check_size)
                                                .min_size(egui::Vec2::new(105.0, 32.0)),
                                        )
                                        .on_hover_text(s.btn_check_size_tip)
                                        .clicked()
                                    {
                                        self.start_estimate();
                                    }
                                    if ui
                                        .add_enabled(
                                            can_export,
                                            egui::Button::new(s.btn_export).min_size(
                                                egui::Vec2::new(ui.available_width(), 32.0),
                                            ),
                                        )
                                        .clicked()
                                    {
                                        let ext = match self.export_format {
                                            ExportFormat::Jpeg => "jpg",
                                            ExportFormat::Avif => "avif",
                                        };
                                        let default_name = self
                                            .source_path
                                            .as_ref()
                                            .and_then(|p| p.file_stem())
                                            .map(|st| format!("{}_hdr.{ext}", st.to_string_lossy()))
                                            .unwrap_or_else(|| format!("export_hdr.{ext}"));
                                        if let Some(out) = rfd::FileDialog::new()
                                            .set_file_name(default_name)
                                            .add_filter(ext.to_uppercase(), &[ext])
                                            .save_file()
                                        {
                                            self.start_export(out);
                                        }
                                    }
                                });
                            });
                    });
            });

        // === CENTRAL HDR GPU VIEWPORT ===
        self.hover_readout = None;
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(egui::Color32::from_rgb(18, 18, 22)))
            .show(ctx, |ui| {
                let panel_rect = ui.max_rect();
                if let (Some(img), Some(stats)) = (self.image.clone(), self.stats) {
                    let eff_mode = if hold_compare {
                        if self.preview_mode == PreviewMode::SdrPreview {
                            PreviewMode::HdrOriginal
                        } else {
                            PreviewMode::SdrPreview
                        }
                    } else {
                        self.preview_mode
                    };

                    let resp = ui.allocate_rect(panel_rect, egui::Sense::click_and_drag());
                    let avail = panel_rect.size();

                    // Effective pane size (half width/height in Side-by-Side so both halves keep exact aspect ratio)
                    let pane_size = if eff_mode == PreviewMode::SideBySide {
                        if self.sbs_vertical {
                            egui::Vec2::new(avail.x, avail.y * 0.5)
                        } else {
                            egui::Vec2::new(avail.x * 0.5, avail.y)
                        }
                    } else {
                        avail
                    };

                    let fit_scale = (pane_size.x / img.width.max(1) as f32)
                        .min(pane_size.y / img.height.max(1) as f32)
                        .clamp(0.05, 1.0);
                    let eff_scale = if self.zoom_fit {
                        fit_scale
                    } else {
                        self.zoom_scale.clamp(0.05, 16.0)
                    };

                    // Map a screen position inside panel_rect to coordinates relative to the active pane center
                    let pane_local_offset = |pos: egui::Pos2| -> egui::Vec2 {
                        let rel = pos - panel_rect.min;
                        if eff_mode == PreviewMode::SideBySide {
                            if !self.sbs_vertical {
                                let half_w = avail.x * 0.5;
                                let lx = if rel.x < half_w {
                                    rel.x
                                } else {
                                    rel.x - half_w
                                };
                                egui::Vec2::new(lx - pane_size.x * 0.5, rel.y - pane_size.y * 0.5)
                            } else {
                                let half_h = avail.y * 0.5;
                                let ly = if rel.y < half_h {
                                    rel.y
                                } else {
                                    rel.y - half_h
                                };
                                egui::Vec2::new(rel.x - pane_size.x * 0.5, ly - pane_size.y * 0.5)
                            }
                        } else {
                            egui::Vec2::new(rel.x - avail.x * 0.5, rel.y - avail.y * 0.5)
                        }
                    };

                    let active_mask_idx = if self.mask_edit_active
                        && !hold_compare
                        && !hold_bypass_masks
                    {
                        self.selected_mask
                            .filter(|&i| i < self.sdr_params.masks.len())
                    } else {
                        None
                    };
                    let active_is_brush = active_mask_idx
                        .is_some_and(|i| self.sdr_params.masks[i].is_brush());
                    let active_is_gradient = active_mask_idx
                        .is_some_and(|i| self.sdr_params.masks[i].is_gradient());
                    let active_is_radial = active_mask_idx
                        .is_some_and(|i| self.sdr_params.masks[i].is_radial());
                    let active_has_viewport_tool =
                        active_is_brush || active_is_gradient || active_is_radial;

                    // Double-click toggles Fit <-> 1:1 (only when not actively editing a mask geometry)
                    if resp.double_clicked() && !active_has_viewport_tool {
                        if self.zoom_fit {
                            self.zoom_fit = false;
                            self.zoom_scale = 1.0;
                            self.pan = egui::Vec2::ZERO;
                        } else {
                            self.zoom_fit = true;
                            self.zoom_scale = 1.0;
                            self.pan = egui::Vec2::ZERO;
                        }
                    }

                    // Cursor-centered scroll zoom (or Shift+Scroll for brush size)
                    if resp.hovered() {
                        let (scroll_y, shift_down) =
                            ctx.input(|i| (i.smooth_scroll_delta.y, i.modifiers.shift));
                        if scroll_y.abs() > 0.1 {
                            if shift_down && active_is_brush {
                                self.brush_radius = (self.brush_radius * 1.003f32.powf(scroll_y))
                                    .clamp(0.008, 0.45);
                            } else {
                                let new_scale =
                                    (eff_scale * 1.0022f32.powf(scroll_y)).clamp(0.05, 16.0);
                                if let Some(pos) = resp.hover_pos() {
                                    let c = pane_local_offset(pos);
                                    let ratio = new_scale / eff_scale.max(1e-4);
                                    self.pan = c - (c - self.pan) * ratio;
                                }
                                self.zoom_fit = false;
                                self.zoom_scale = new_scale;
                            }
                        }
                    }

                    // Middle-button drag always pans the image (even while editing a mask)
                    if resp.dragged_by(egui::PointerButton::Middle) {
                        if self.zoom_fit {
                            self.zoom_scale = eff_scale;
                            self.zoom_fit = false;
                        }
                        self.pan += resp.drag_delta();
                    }

                    // Direct Split-Curtain drag vs. Mask Tools vs. Image Pan
                    let split_x = panel_rect.left() + self.split_pos * avail.x;
                    let near_split = eff_mode == PreviewMode::SplitHdrSdr
                        && resp
                            .hover_pos()
                            .is_some_and(|p| (p.x - split_x).abs() <= 9.0);
                    if near_split || self.dragging_split {
                        ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                    }

                    let pre_scale = if self.zoom_fit {
                        fit_scale
                    } else {
                        self.zoom_scale.clamp(0.05, 16.0)
                    };
                    let pre_img_w = img.width as f32 * pre_scale;
                    let pre_img_h = img.height as f32 * pre_scale;
                    let screen_to_uv = |pos: egui::Pos2| -> [f32; 2] {
                        let c = pane_local_offset(pos);
                        [
                            (c.x - self.pan.x) / pre_img_w.max(1.0) + 0.5,
                            (c.y - self.pan.y) / pre_img_h.max(1.0) + 0.5,
                        ]
                    };
                    let sdr_pane_center = if eff_mode == PreviewMode::SideBySide {
                        if self.sbs_vertical {
                            panel_rect.min + egui::Vec2::new(avail.x * 0.5, avail.y * 0.75)
                        } else {
                            panel_rect.min + egui::Vec2::new(avail.x * 0.75, avail.y * 0.5)
                        }
                    } else {
                        panel_rect.center()
                    };
                    let uv_to_sdr_screen =
                        |uv: [f32; 2], pan: egui::Vec2, iw: f32, ih: f32| -> egui::Pos2 {
                            sdr_pane_center
                                + pan
                                + egui::Vec2::new((uv[0] - 0.5) * iw, (uv[1] - 0.5) * ih)
                        };

                    let mut mask_modified = false;
                    let alt_down = ctx.input(|i| i.modifiers.alt);
                    let shift_down = ctx.input(|i| i.modifiers.shift);
                    let primary_down = ctx.input(|i| i.pointer.primary_down());
                    let secondary_down = ctx.input(|i| i.pointer.secondary_down());
                    let aspect = img.width.max(1) as f32 / img.height.max(1) as f32;

                    if resp.drag_started_by(egui::PointerButton::Primary) {
                        self.dragging_split = near_split;
                        if !near_split && active_is_gradient {
                            if let (Some(idx), Some(pos)) =
                                (active_mask_idx, resp.interact_pointer_pos())
                            {
                                if let MaskKind::LinearGradient { start, end } =
                                    self.sdr_params.masks[idx].kind
                                {
                                    let p_start =
                                        uv_to_sdr_screen(start, self.pan, pre_img_w, pre_img_h);
                                    let p_end =
                                        uv_to_sdr_screen(end, self.pan, pre_img_w, pre_img_h);
                                    let p_mid = egui::Pos2::new(
                                        (p_start.x + p_end.x) * 0.5,
                                        (p_start.y + p_end.y) * 0.5,
                                    );
                                    const HIT_R: f32 = 13.0;
                                    let uv = screen_to_uv(pos);
                                    if pos.distance(p_start) <= HIT_R {
                                        self.dragging_gradient_handle = Some(GradientHandle::Start);
                                        self.gradient_drag_anchor = None;
                                    } else if pos.distance(p_end) <= HIT_R {
                                        self.dragging_gradient_handle = Some(GradientHandle::End);
                                        self.gradient_drag_anchor = None;
                                    } else if pos.distance(p_mid) <= HIT_R {
                                        self.dragging_gradient_handle =
                                            Some(GradientHandle::Center);
                                        self.gradient_drag_anchor = Some((start, end, uv));
                                    } else {
                                        // Dragging anywhere else starts a fresh gradient from click point
                                        if let MaskKind::LinearGradient { start: s, end: e } =
                                            &mut self.sdr_params.masks[idx].kind
                                        {
                                            *s = uv;
                                            *e = uv;
                                        }
                                        self.dragging_gradient_handle = Some(GradientHandle::End);
                                        self.gradient_drag_anchor = None;
                                        mask_modified = true;
                                    }
                                }
                            }
                        } else if !near_split && active_is_radial {
                            if let (Some(idx), Some(pos)) =
                                (active_mask_idx, resp.interact_pointer_pos())
                            {
                                if let MaskKind::RadialGradient { center, radius, .. } =
                                    self.sdr_params.masks[idx].kind
                                {
                                    let p_c =
                                        uv_to_sdr_screen(center, self.pan, pre_img_w, pre_img_h);
                                    let p_rx_pos = uv_to_sdr_screen(
                                        [center[0] + radius[0], center[1]],
                                        self.pan,
                                        pre_img_w,
                                        pre_img_h,
                                    );
                                    let p_rx_neg = uv_to_sdr_screen(
                                        [center[0] - radius[0], center[1]],
                                        self.pan,
                                        pre_img_w,
                                        pre_img_h,
                                    );
                                    let p_ry_pos = uv_to_sdr_screen(
                                        [center[0], center[1] + radius[1]],
                                        self.pan,
                                        pre_img_w,
                                        pre_img_h,
                                    );
                                    let p_ry_neg = uv_to_sdr_screen(
                                        [center[0], center[1] - radius[1]],
                                        self.pan,
                                        pre_img_w,
                                        pre_img_h,
                                    );
                                    const HIT_R: f32 = 13.0;
                                    let uv = screen_to_uv(pos);
                                    if pos.distance(p_c) <= HIT_R {
                                        self.dragging_radial_handle = Some(RadialHandle::Center);
                                        self.radial_drag_anchor = Some((center, uv));
                                    } else if pos.distance(p_rx_pos) <= HIT_R
                                        || pos.distance(p_rx_neg) <= HIT_R
                                    {
                                        self.dragging_radial_handle = Some(RadialHandle::RadiusX);
                                        self.radial_drag_anchor = None;
                                    } else if pos.distance(p_ry_pos) <= HIT_R
                                        || pos.distance(p_ry_neg) <= HIT_R
                                    {
                                        self.dragging_radial_handle = Some(RadialHandle::RadiusY);
                                        self.radial_drag_anchor = None;
                                    } else {
                                        // Dragging anywhere else draws a fresh radial mask from click point
                                        if let MaskKind::RadialGradient {
                                            center: c,
                                            radius: r,
                                            ..
                                        } = &mut self.sdr_params.masks[idx].kind
                                        {
                                            *c = uv;
                                            *r = [0.02, 0.02];
                                        }
                                        self.dragging_radial_handle = Some(RadialHandle::Create);
                                        self.radial_drag_anchor = None;
                                        mask_modified = true;
                                    }
                                }
                            }
                        }
                    }

                    if self.dragging_split {
                        if resp.dragged_by(egui::PointerButton::Primary) {
                            if let Some(pos) = resp.interact_pointer_pos() {
                                self.split_pos = ((pos.x - panel_rect.left()) / avail.x.max(1.0))
                                    .clamp(0.05, 0.95);
                            }
                        } else {
                            self.dragging_split = false;
                        }
                    } else if active_is_brush {
                        let painting =
                            (resp.dragged_by(egui::PointerButton::Primary) || resp.clicked())
                                && !near_split;
                        let erasing_btn = resp.dragged_by(egui::PointerButton::Secondary)
                            || resp.secondary_clicked();
                        if painting || erasing_btn {
                            if let (Some(idx), Some(pos)) =
                                (active_mask_idx, resp.interact_pointer_pos())
                            {
                                let cur_uv = screen_to_uv(pos);
                                let prev_uv = self.last_brush_uv.unwrap_or(cur_uv);
                                let erase = erasing_btn || self.brush_erase || alt_down;
                                if self.sdr_params.masks[idx].paint_stroke(
                                    prev_uv,
                                    cur_uv,
                                    self.brush_radius,
                                    self.brush_feather,
                                    self.brush_flow,
                                    erase,
                                ) {
                                    self.masks_gen = self.masks_gen.wrapping_add(1);
                                    mask_modified = true;
                                }
                                self.last_brush_uv = Some(cur_uv);
                            }
                        }
                        if !primary_down && !secondary_down {
                            self.last_brush_uv = None;
                        }
                    } else if active_is_gradient {
                        if resp.dragged_by(egui::PointerButton::Primary) {
                            if let (Some(idx), Some(handle), Some(pos)) = (
                                active_mask_idx,
                                self.dragging_gradient_handle,
                                resp.interact_pointer_pos(),
                            ) {
                                let uv = screen_to_uv(pos);
                                if let MaskKind::LinearGradient { start, end } =
                                    &mut self.sdr_params.masks[idx].kind
                                {
                                    match handle {
                                        GradientHandle::Start => {
                                            *start = uv;
                                            mask_modified = true;
                                        }
                                        GradientHandle::End => {
                                            *end = uv;
                                            mask_modified = true;
                                        }
                                        GradientHandle::Center => {
                                            if let Some((orig_s, orig_e, grab)) =
                                                self.gradient_drag_anchor
                                            {
                                                let du = uv[0] - grab[0];
                                                let dv = uv[1] - grab[1];
                                                *start = [orig_s[0] + du, orig_s[1] + dv];
                                                *end = [orig_e[0] + du, orig_e[1] + dv];
                                                mask_modified = true;
                                            }
                                        }
                                    }
                                }
                            }
                        } else if !primary_down {
                            self.dragging_gradient_handle = None;
                            self.gradient_drag_anchor = None;
                        }
                    } else if active_is_radial {
                        if resp.dragged_by(egui::PointerButton::Primary) {
                            if let (Some(idx), Some(handle), Some(pos)) = (
                                active_mask_idx,
                                self.dragging_radial_handle,
                                resp.interact_pointer_pos(),
                            ) {
                                let uv = screen_to_uv(pos);
                                if let MaskKind::RadialGradient { center, radius, .. } =
                                    &mut self.sdr_params.masks[idx].kind
                                {
                                    match handle {
                                        RadialHandle::Center => {
                                            if let Some((orig_c, grab)) = self.radial_drag_anchor {
                                                *center = [
                                                    orig_c[0] + (uv[0] - grab[0]),
                                                    orig_c[1] + (uv[1] - grab[1]),
                                                ];
                                                mask_modified = true;
                                            }
                                        }
                                        RadialHandle::RadiusX => {
                                            let rx = (uv[0] - center[0]).abs().clamp(0.015, 1.5);
                                            radius[0] = rx;
                                            if shift_down {
                                                radius[1] = (rx * aspect).clamp(0.015, 1.5);
                                            }
                                            mask_modified = true;
                                        }
                                        RadialHandle::RadiusY => {
                                            let ry = (uv[1] - center[1]).abs().clamp(0.015, 1.5);
                                            radius[1] = ry;
                                            if shift_down {
                                                radius[0] =
                                                    (ry / aspect.max(0.1)).clamp(0.015, 1.5);
                                            }
                                            mask_modified = true;
                                        }
                                        RadialHandle::Create => {
                                            let dx = (uv[0] - center[0]).abs().clamp(0.015, 1.5);
                                            let dy = (uv[1] - center[1]).abs().clamp(0.015, 1.5);
                                            if shift_down {
                                                let r_px = (dx * aspect).hypot(dy);
                                                radius[0] =
                                                    (r_px / aspect.max(0.1)).clamp(0.015, 1.5);
                                                radius[1] = r_px.clamp(0.015, 1.5);
                                            } else {
                                                radius[0] = dx;
                                                radius[1] = dy;
                                            }
                                            mask_modified = true;
                                        }
                                    }
                                }
                            }
                        } else if !primary_down {
                            self.dragging_radial_handle = None;
                            self.radial_drag_anchor = None;
                        }
                    } else if resp.dragged_by(egui::PointerButton::Primary) {
                        if self.zoom_fit {
                            self.zoom_scale = eff_scale;
                            self.zoom_fit = false;
                        }
                        self.pan += resp.drag_delta();
                    } else {
                        self.dragging_split = false;
                    }

                    if mask_modified {
                        self.sdr_hist_dirty = true;
                        self.size_estimate = None;
                    }

                    let scale = if self.zoom_fit {
                        fit_scale
                    } else {
                        self.zoom_scale.clamp(0.05, 16.0)
                    };
                    let img_w = img.width as f32 * scale;
                    let img_h = img.height as f32 * scale;
                    let half_w = pane_size.x * 0.5;
                    let half_h = pane_size.y * 0.5;
                    let u_min = ((-half_w - self.pan.x) / img_w) + 0.5;
                    let u_max = ((half_w - self.pan.x) / img_w) + 0.5;
                    let v_min = ((-half_h - self.pan.y) / img_h) + 0.5;
                    let v_max = ((half_h - self.pan.y) / img_h) + 0.5;

                    // Live pixel readout under mouse cursor
                    if let Some(pos) = resp.hover_pos() {
                        let c = pane_local_offset(pos);
                        let u = (c.x - self.pan.x) / img_w + 0.5;
                        let v = (c.y - self.pan.y) / img_h + 0.5;
                        if (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v) {
                            let px = ((u * img.width as f32).floor() as u32).min(img.width - 1);
                            let py = ((v * img.height as f32).floor() as u32).min(img.height - 1);
                            let hdr_rgb = img.pixels[(py * img.width + px) as usize];
                            let w_h = img.primaries.luma_weights();
                            let y_h = (w_h[0] * hdr_rgb[0] + w_h[1] * hdr_rgb[1] + w_h[2] * hdr_rgb[2])
                                .max(1e-5);
                            let in_sdr_cs = HdrImage::convert_rgb(
                                hdr_rgb,
                                img.primaries,
                                self.sdr_params.sdr_primaries,
                            );
                            let lut = self.sdr_params.curve_lut();
                            let sdr_lin = if hold_bypass_masks {
                                tonemap::eval_pixel(in_sdr_cs, &self.sdr_params, &lut)
                            } else {
                                tonemap::eval_pixel_at(
                                    in_sdr_cs,
                                    u,
                                    v,
                                    aspect,
                                    &self.sdr_params,
                                    &lut,
                                )
                            };
                            let w_s = self.sdr_params.sdr_primaries.luma_weights();
                            let y_s = (w_s[0] * sdr_lin[0] + w_s[1] * sdr_lin[1] + w_s[2] * sdr_lin[2])
                                .max(0.0);
                            let off = 1.0 / 64.0;
                            let gain_ev = ((y_h + off) / (y_s + off)).max(1e-4).log2();
                            let r8 = (linear_to_srgb(sdr_lin[0]) * 255.0).round() as u8;
                            let g8 = (linear_to_srgb(sdr_lin[1]) * 255.0).round() as u8;
                            let b8 = (linear_to_srgb(sdr_lin[2]) * 255.0).round() as u8;
                            self.hover_readout = Some(format!(
                                "XY ({px}, {py}) · HDR: {:.0} cd/m² ({:+.2} EV) → SDR: rgb({r8},{g8},{b8}) · Gain: {gain_ev:+.2} EV · Zoom {:.0} %",
                                y_h * SDR_WHITE_NITS,
                                y_h.log2(),
                                scale * 100.0
                            ));
                        }
                    }

                    let uniforms = HdrUniforms::build(ViewUniformConfig {
                        mode: eff_mode,
                        params: &self.sdr_params,
                        is_hdr_surface,
                        split_pos: self.split_pos,
                        hdr_headroom: stats.headroom_ev,
                        sim_headroom_ev: self.sim_display.headroom_ev(),
                        gm_offset: 1.0 / 64.0,
                        show_clipping: self.show_clipping,
                        sbs_vertical: self.sbs_vertical,
                        uv_rect: [u_min, v_min, u_max, v_max],
                    });
                    let overlay_idx = if self.show_mask_overlay
                        && !hold_compare
                        && !hold_bypass_masks
                        && !hide_overlay_for_drag
                    {
                        self.selected_mask
                    } else {
                        None
                    };
                    let active_masks: &[MaskLayer] = if hold_bypass_masks {
                        &[]
                    } else {
                        &self.sdr_params.masks
                    };
                    let mask_uniforms = MaskUniforms::build(active_masks, overlay_idx, aspect);
                    let cb = egui_wgpu::Callback::new_paint_callback(
                        panel_rect,
                        HdrViewportCallback {
                            uniforms,
                            mask_uniforms,
                            image_gen: self.image_gen,
                            masks_gen: self.masks_gen,
                            image: img,
                            masks: self.sdr_params.masks.clone(),
                        },
                    );
                    ui.painter().add(cb);

                    // Draw active mask tool overlays (brush cursor, gradient/radial handles)
                    if let Some(idx) = active_mask_idx.filter(|_| !hide_overlay_for_drag) {
                        let painter = ui.painter().with_clip_rect(panel_rect);
                        match &self.sdr_params.masks[idx].kind {
                            MaskKind::Brush { .. } => {
                                if let Some(pos) = resp.hover_pos() {
                                    let min_edge_px = img_w.min(img_h);
                                    let outer_r = (self.brush_radius * min_edge_px).max(2.0);
                                    let inner_r = outer_r * (1.0 - self.brush_feather);
                                    let erasing = self.brush_erase || alt_down || secondary_down;
                                    let ring_col = if erasing {
                                        egui::Color32::from_rgb(255, 110, 110)
                                    } else {
                                        egui::Color32::from_rgb(245, 245, 250)
                                    };
                                    painter.circle_stroke(
                                        pos,
                                        outer_r,
                                        egui::Stroke::new(
                                            2.0_f32,
                                            egui::Color32::from_rgba_unmultiplied(0, 0, 0, 180),
                                        ),
                                    );
                                    painter.circle_stroke(
                                        pos,
                                        outer_r,
                                        egui::Stroke::new(1.2_f32, ring_col),
                                    );
                                    if inner_r > 2.0 && (outer_r - inner_r) > 2.0 {
                                        painter.circle_stroke(
                                            pos,
                                            inner_r,
                                            egui::Stroke::new(
                                                0.9_f32,
                                                egui::Color32::from_rgba_unmultiplied(
                                                    ring_col.r(),
                                                    ring_col.g(),
                                                    ring_col.b(),
                                                    150,
                                                ),
                                            ),
                                        );
                                    }
                                }
                            }
                            MaskKind::LinearGradient { start, end } => {
                                let p_start = uv_to_sdr_screen(*start, self.pan, img_w, img_h);
                                let p_end = uv_to_sdr_screen(*end, self.pan, img_w, img_h);
                                let p_mid = egui::Pos2::new(
                                    (p_start.x + p_end.x) * 0.5,
                                    (p_start.y + p_end.y) * 0.5,
                                );
                                let dir = p_end - p_start;
                                let len = dir.length();
                                if len > 2.0 {
                                    let perp = egui::Vec2::new(-dir.y / len, dir.x / len);
                                    let guide_half = (img_w.max(img_h) * 0.5).min(420.0);
                                    let guide_stroke = egui::Stroke::new(
                                        1.0_f32,
                                        egui::Color32::from_rgba_unmultiplied(235, 240, 255, 115),
                                    );
                                    painter.line_segment(
                                        [p_start - perp * guide_half, p_start + perp * guide_half],
                                        guide_stroke,
                                    );
                                    painter.line_segment(
                                        [p_end - perp * guide_half, p_end + perp * guide_half],
                                        guide_stroke,
                                    );
                                }
                                painter.line_segment(
                                    [p_start, p_end],
                                    egui::Stroke::new(
                                        2.2_f32,
                                        egui::Color32::from_rgba_unmultiplied(0, 0, 0, 175),
                                    ),
                                );
                                painter.line_segment(
                                    [p_start, p_end],
                                    egui::Stroke::new(
                                        1.2_f32,
                                        egui::Color32::from_rgb(230, 240, 255),
                                    ),
                                );
                                // Start (100%), Center (move), End (0%) handles
                                let draw_handle =
                                    |p: egui::Pos2, r: f32, fill: egui::Color32| {
                                        painter.circle_filled(p, r, fill);
                                        painter.circle_stroke(
                                            p,
                                            r,
                                            egui::Stroke::new(1.4_f32, egui::Color32::from_gray(20)),
                                        );
                                    };
                                draw_handle(p_start, 6.5, egui::Color32::from_rgb(95, 220, 145));
                                draw_handle(p_mid, 5.0, egui::Color32::from_rgb(130, 195, 255));
                                draw_handle(p_end, 6.5, egui::Color32::from_rgb(245, 245, 250));
                            }
                            MaskKind::RadialGradient {
                                center,
                                radius,
                                feather,
                            } => {
                                let p_c = uv_to_sdr_screen(*center, self.pan, img_w, img_h);
                                let rx_px = radius[0] * img_w;
                                let ry_px = radius[1] * img_h;
                                let draw_ellipse =
                                    |rx: f32, ry: f32, stroke: egui::Stroke| {
                                        const SEGS: usize = 64;
                                        let pts: Vec<egui::Pos2> = (0..SEGS)
                                            .map(|k| {
                                                let ang = (k as f32 / SEGS as f32)
                                                    * std::f32::consts::TAU;
                                                egui::Pos2::new(
                                                    p_c.x + ang.cos() * rx,
                                                    p_c.y + ang.sin() * ry,
                                                )
                                            })
                                            .collect();
                                        painter.add(egui::Shape::closed_line(pts, stroke));
                                    };
                                draw_ellipse(
                                    rx_px,
                                    ry_px,
                                    egui::Stroke::new(
                                        2.2_f32,
                                        egui::Color32::from_rgba_unmultiplied(0, 0, 0, 175),
                                    ),
                                );
                                draw_ellipse(
                                    rx_px,
                                    ry_px,
                                    egui::Stroke::new(
                                        1.2_f32,
                                        egui::Color32::from_rgb(235, 242, 255),
                                    ),
                                );
                                let inner_f = (1.0 - feather.clamp(0.0, 1.0)).clamp(0.0, 1.0);
                                if inner_f > 0.02 && inner_f < 0.98 {
                                    draw_ellipse(
                                        rx_px * inner_f,
                                        ry_px * inner_f,
                                        egui::Stroke::new(
                                            1.0_f32,
                                            egui::Color32::from_rgba_unmultiplied(
                                                235, 242, 255, 130,
                                            ),
                                        ),
                                    );
                                }
                                let draw_handle =
                                    |p: egui::Pos2, r: f32, fill: egui::Color32| {
                                        painter.circle_filled(p, r, fill);
                                        painter.circle_stroke(
                                            p,
                                            r,
                                            egui::Stroke::new(
                                                1.4_f32,
                                                egui::Color32::from_gray(20),
                                            ),
                                        );
                                    };
                                draw_handle(p_c, 5.5, egui::Color32::from_rgb(130, 195, 255));
                                draw_handle(
                                    egui::Pos2::new(p_c.x + rx_px, p_c.y),
                                    5.5,
                                    egui::Color32::from_rgb(245, 245, 250),
                                );
                                draw_handle(
                                    egui::Pos2::new(p_c.x - rx_px, p_c.y),
                                    4.5,
                                    egui::Color32::from_rgb(220, 225, 235),
                                );
                                draw_handle(
                                    egui::Pos2::new(p_c.x, p_c.y + ry_px),
                                    5.5,
                                    egui::Color32::from_rgb(245, 245, 250),
                                );
                                draw_handle(
                                    egui::Pos2::new(p_c.x, p_c.y - ry_px),
                                    4.5,
                                    egui::Color32::from_rgb(220, 225, 235),
                                );
                            }
                            MaskKind::Luminance => {}
                        }
                    }

                    // Subtle floating corner badges for clear HDR/SDR orientation
                    let draw_badge = |pos: egui::Pos2, text: &str| {
                        let font = egui::FontId::monospace(11.5);
                        let galley = ui
                            .painter()
                            .layout_no_wrap(text.to_string(), font, egui::Color32::from_gray(235));
                        let bg = egui::Rect::from_min_size(
                            pos,
                            galley.size() + egui::Vec2::new(12.0, 6.0),
                        );
                        ui.painter().rect_filled(
                            bg,
                            3.0,
                            egui::Color32::from_rgba_unmultiplied(12, 12, 16, 195),
                        );
                        ui.painter().galley(
                            pos + egui::Vec2::new(6.0, 3.0),
                            galley,
                            egui::Color32::WHITE,
                        );
                    };
                    let hdr_lbl = match self.sim_display.headroom_ev() {
                        Some(ev) => format!("HDR (Sim {ev:+.1} EV)"),
                        None => format!("HDR ({:+.2} EV)", stats.headroom_ev),
                    };
                    match eff_mode {
                        PreviewMode::SideBySide => {
                            draw_badge(panel_rect.left_top() + egui::Vec2::new(10.0, 10.0), &hdr_lbl);
                            let second_pos = if self.sbs_vertical {
                                egui::Pos2::new(
                                    panel_rect.left() + 10.0,
                                    panel_rect.top() + avail.y * 0.5 + 10.0,
                                )
                            } else {
                                egui::Pos2::new(
                                    panel_rect.left() + avail.x * 0.5 + 10.0,
                                    panel_rect.top() + 10.0,
                                )
                            };
                            draw_badge(second_pos, s.badge_sdr);
                        }
                        PreviewMode::SplitHdrSdr => {
                            draw_badge(panel_rect.left_top() + egui::Vec2::new(10.0, 10.0), &hdr_lbl);
                            draw_badge(
                                egui::Pos2::new(panel_rect.right() - 140.0, panel_rect.top() + 10.0),
                                s.badge_sdr,
                            );
                        }
                        PreviewMode::HdrOriginal if hold_compare => {
                            draw_badge(
                                panel_rect.left_top() + egui::Vec2::new(10.0, 10.0),
                                &format!("{}: {hdr_lbl}", s.badge_compare),
                            );
                        }
                        PreviewMode::SdrPreview if hold_compare => {
                            draw_badge(
                                panel_rect.left_top() + egui::Vec2::new(10.0, 10.0),
                                &format!("{}: SDR", s.badge_compare),
                            );
                        }
                        PreviewMode::HeadroomHighlight => {
                            Self::draw_headroom_legend(ui.painter(), panel_rect, stats.headroom_ev, s);
                        }
                        _ => {}
                    }
                    if hold_bypass_masks && !self.sdr_params.masks.is_empty() {
                        draw_badge(
                            egui::Pos2::new(panel_rect.left() + 10.0, panel_rect.bottom() - 32.0),
                            s.badge_masks_bypassed,
                        );
                    }
                } else {
                    ui.centered_and_justified(|ui| {
                        ui.label(egui::RichText::new(s.empty_viewport).weak());
                    });
                }
            });

        // === LICENSES WINDOW ===
        if self.show_licenses {
            let mut open = self.show_licenses;
            egui::Window::new(s.licenses_window_title)
                .open(&mut open)
                .default_size([720.0, 520.0])
                .resizable(true)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut LICENSES_TEXT.to_string())
                                    .font(egui::TextStyle::Monospace)
                                    .desired_width(f32::INFINITY)
                                    .interactive(true),
                            );
                        });
                });
            self.show_licenses = open;
        }
    }

    /// Floating color-scale legend for view 6 (`PreviewMode::HeadroomHighlight`),
    /// matching the style of `hdrmapviewer` in the bottom-right corner of the viewport.
    fn draw_headroom_legend(
        painter: &egui::Painter,
        panel_rect: egui::Rect,
        hdr_headroom_ev: f32,
        s: &Strings,
    ) {
        let p = painter.with_clip_rect(panel_rect);
        let compact = panel_rect.width() < 520.0;
        let margin = if compact { 8.0 } else { 16.0 };
        let pad = if compact { 6.0 } else { 8.0 };
        let title_h = 14.0;
        let bar_h = 10.0;
        let label_h = 12.0;
        let note_h = 13.0;
        let card_w = if compact {
            (panel_rect.width() - margin * 2.0).clamp(180.0, 240.0)
        } else {
            (panel_rect.width() - margin * 2.0).clamp(240.0, 340.0)
        };
        let card_h = pad + title_h + 4.0 + bar_h + 4.0 + label_h + 5.0 + note_h + pad;
        let card = egui::Rect::from_min_size(
            egui::Pos2::new(
                (panel_rect.right() - margin - card_w).max(panel_rect.left() + 4.0),
                (panel_rect.bottom() - margin - card_h).max(panel_rect.top() + 4.0),
            ),
            egui::Vec2::new(card_w, card_h),
        );
        p.rect(
            card,
            egui::CornerRadius::same(6),
            egui::Color32::from_rgba_unmultiplied(20, 20, 24, 215),
            egui::Stroke::new(
                1.0_f32,
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 45),
            ),
            egui::StrokeKind::Inside,
        );

        let inner_left = card.left() + pad;
        let inner_right = card.right() - pad;
        let title_y = card.top() + pad;
        p.text(
            egui::Pos2::new(inner_left, title_y),
            egui::Align2::LEFT_TOP,
            s.legend_over_title,
            egui::FontId::proportional(11.0),
            egui::Color32::from_gray(230),
        );

        // Gradient bar matching `hdr_pass.wgsl`: linear mix(amber (1.0, 0.55, 0.05), magenta (1.0, 0.10, 0.55), t)
        let bar_top = title_y + title_h + 4.0;
        let bar = egui::Rect::from_min_max(
            egui::Pos2::new(inner_left, bar_top),
            egui::Pos2::new(inner_right, bar_top + bar_h),
        );
        const STEPS: usize = 64;
        for i in 0..STEPS {
            let t = i as f32 / (STEPS - 1) as f32;
            let lr = 1.0_f32;
            let lg = 0.55 * (1.0 - t) + 0.10 * t;
            let lb = 0.05 * (1.0 - t) + 0.55 * t;
            let col = egui::Color32::from_rgb(
                (linear_to_srgb(lr) * 255.0).round() as u8,
                (linear_to_srgb(lg) * 255.0).round() as u8,
                (linear_to_srgb(lb) * 255.0).round() as u8,
            );
            let x0 = bar.left() + i as f32 * bar.width() / STEPS as f32;
            let x1 = bar.left() + (i + 1) as f32 * bar.width() / STEPS as f32;
            p.rect_filled(
                egui::Rect::from_min_max(
                    egui::Pos2::new(x0, bar.top()),
                    egui::Pos2::new(x1, bar.bottom()),
                ),
                egui::CornerRadius::ZERO,
                col,
            );
        }

        let span = hdr_headroom_ev.max(0.5);
        let max_nits = 2f32.powf(span) * SDR_WHITE_NITS;
        let label_y = bar.bottom() + 4.0;
        p.text(
            egui::Pos2::new(inner_left, label_y),
            egui::Align2::LEFT_TOP,
            format!("0.00 EV ({SDR_WHITE_NITS:.0} cd/m²)"),
            egui::FontId::proportional(10.0),
            egui::Color32::from_gray(215),
        );
        p.text(
            egui::Pos2::new(bar.center().x, label_y),
            egui::Align2::CENTER_TOP,
            format!("{:+.1} EV", span * 0.5),
            egui::FontId::proportional(10.0),
            egui::Color32::from_gray(175),
        );
        p.text(
            egui::Pos2::new(inner_right, label_y),
            egui::Align2::RIGHT_TOP,
            format!("{span:+.2} EV ({max_nits:.0} cd/m²)"),
            egui::FontId::proportional(10.0),
            egui::Color32::from_gray(215),
        );

        let note_y = label_y + label_h + 5.0;
        let swatch = egui::Rect::from_min_size(
            egui::Pos2::new(inner_left, note_y + 1.5),
            egui::Vec2::new(9.0, 9.0),
        );
        p.rect_filled(
            swatch,
            egui::CornerRadius::same(2),
            egui::Color32::from_gray(95),
        );
        p.text(
            egui::Pos2::new(inner_left + 14.0, note_y),
            egui::Align2::LEFT_TOP,
            s.legend_over_sdr_note,
            egui::FontId::proportional(10.0),
            egui::Color32::from_gray(175),
        );
    }

    /// Renders the experimental local masks section in the right control panel.
    /// Returns `true` if any mask parameter or geometry changed.
    fn draw_masks_section(
        &mut self,
        ui: &mut egui::Ui,
        s: &Strings,
        hide_overlay_for_drag: &mut bool,
    ) -> bool {
        let mut changed = false;
        let can_add = self.image.is_some() && self.sdr_params.masks.len() < MAX_MASKS;
        let header_title = if self.sdr_params.masks.is_empty() {
            s.sec_masks.to_string()
        } else {
            format!("{} ({})", s.sec_masks, self.sdr_params.masks.len())
        };

        egui::CollapsingHeader::new(egui::RichText::new(header_title).strong())
            .id_salt("sec_masks")
            .default_open(true)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(can_add, egui::Button::new(s.mask_add_brush))
                        .clicked()
                    {
                        if let Some(img) = &self.image {
                            let id = self.next_mask_id;
                            self.next_mask_id += 1;
                            let name = format!("{} {id}", s.mask_brush_name);
                            self.sdr_params
                                .masks
                                .push(MaskLayer::new_brush(id, name, img.width, img.height));
                            self.selected_mask = Some(self.sdr_params.masks.len() - 1);
                            self.mask_edit_active = true;
                            self.show_mask_overlay = true;
                            self.brush_erase = false;
                            self.masks_gen = self.masks_gen.wrapping_add(1);
                            changed = true;
                        }
                    }
                    if ui
                        .add_enabled(can_add, egui::Button::new(s.mask_add_gradient))
                        .clicked()
                    {
                        let id = self.next_mask_id;
                        self.next_mask_id += 1;
                        let name = format!("{} {id}", s.mask_gradient_name);
                        self.sdr_params
                            .masks
                            .push(MaskLayer::new_linear_gradient(id, name));
                        self.selected_mask = Some(self.sdr_params.masks.len() - 1);
                        self.mask_edit_active = true;
                        self.show_mask_overlay = true;
                        self.masks_gen = self.masks_gen.wrapping_add(1);
                        changed = true;
                    }
                    if ui
                        .add_enabled(can_add, egui::Button::new(s.mask_add_radial))
                        .clicked()
                    {
                        if let Some(img) = &self.image {
                            let id = self.next_mask_id;
                            self.next_mask_id += 1;
                            let name = format!("{} {id}", s.mask_radial_name);
                            let aspect = img.width.max(1) as f32 / img.height.max(1) as f32;
                            self.sdr_params
                                .masks
                                .push(MaskLayer::new_radial_gradient(id, name, aspect));
                            self.selected_mask = Some(self.sdr_params.masks.len() - 1);
                            self.mask_edit_active = true;
                            self.show_mask_overlay = true;
                            self.masks_gen = self.masks_gen.wrapping_add(1);
                            changed = true;
                        }
                    }
                    if ui
                        .add_enabled(can_add, egui::Button::new(s.mask_add_luma))
                        .clicked()
                    {
                        let id = self.next_mask_id;
                        self.next_mask_id += 1;
                        let name = format!("{} {id}", s.mask_luma_name);
                        self.sdr_params
                            .masks
                            .push(MaskLayer::new_luminance(id, name));
                        self.selected_mask = Some(self.sdr_params.masks.len() - 1);
                        self.mask_edit_active = true;
                        self.show_mask_overlay = true;
                        self.masks_gen = self.masks_gen.wrapping_add(1);
                        changed = true;
                    }
                });

                if self.sdr_params.masks.is_empty() {
                    return;
                }

                ui.add_space(4.0);
                let mut remove_idx: Option<usize> = None;
                for i in 0..self.sdr_params.masks.len() {
                    let is_sel = self.selected_mask == Some(i);
                    ui.horizontal(|ui| {
                        if ui
                            .checkbox(&mut self.sdr_params.masks[i].enabled, "")
                            .changed()
                        {
                            changed = true;
                        }
                        let prefix = match self.sdr_params.masks[i].kind {
                            MaskKind::Brush { .. } => "●",
                            MaskKind::LinearGradient { .. } => "◧",
                            MaskKind::RadialGradient { .. } => "◎",
                            MaskKind::Luminance => "☀",
                        };
                        let lbl = format!("{prefix} {}", self.sdr_params.masks[i].name);
                        if ui.selectable_label(is_sel, lbl).clicked() {
                            self.selected_mask = Some(i);
                            self.mask_edit_active = true;
                            self.last_brush_uv = None;
                            self.dragging_gradient_handle = None;
                            self.dragging_radial_handle = None;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .small_button("✕")
                                .on_hover_text(s.mask_delete_tip)
                                .clicked()
                            {
                                remove_idx = Some(i);
                            }
                            let inv = self.sdr_params.masks[i].inverted;
                            if ui
                                .selectable_label(inv, "◐")
                                .on_hover_text(s.mask_invert_tip)
                                .clicked()
                            {
                                self.sdr_params.masks[i].inverted = !inv;
                                changed = true;
                            }
                        });
                    });
                }

                if let Some(rm) = remove_idx {
                    self.sdr_params.masks.remove(rm);
                    self.masks_gen = self.masks_gen.wrapping_add(1);
                    self.last_brush_uv = None;
                    self.dragging_gradient_handle = None;
                    self.dragging_radial_handle = None;
                    if self.sdr_params.masks.is_empty() {
                        self.selected_mask = None;
                        self.mask_edit_active = false;
                    } else if let Some(sel) = self.selected_mask {
                        if sel == rm {
                            self.selected_mask = Some(rm.min(self.sdr_params.masks.len() - 1));
                        } else if sel > rm {
                            self.selected_mask = Some(sel - 1);
                        }
                    }
                    changed = true;
                }

                let Some(sel) = self
                    .selected_mask
                    .filter(|&i| i < self.sdr_params.masks.len())
                else {
                    return;
                };

                ui.add_space(4.0);
                ui.separator();

                // Active mask controls (overlay, edit toggle, opacity)
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.show_mask_overlay, s.mask_overlay)
                        .on_hover_text(s.mask_overlay_tip);
                    ui.checkbox(&mut self.mask_edit_active, s.mask_edit_toggle)
                        .on_hover_text(s.mask_edit_toggle_tip);
                });

                let mut op_pct = self.sdr_params.masks[sel].opacity * 100.0;
                if Self::param_slider_ex(
                    ui,
                    s,
                    s.mask_opacity,
                    &mut op_pct,
                    0.0..=100.0,
                    100.0,
                    false,
                    s.mask_opacity,
                    Some(hide_overlay_for_drag),
                ) {
                    self.sdr_params.masks[sel].opacity = (op_pct / 100.0).clamp(0.0, 1.0);
                    changed = true;
                }

                // Tool-specific controls
                let is_luma_only = self.sdr_params.masks[sel].is_luminance();
                if self.sdr_params.masks[sel].is_brush() {
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut self.brush_erase, false, s.mask_brush_paint);
                        ui.selectable_value(&mut self.brush_erase, true, s.mask_brush_erase);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button(s.mask_brush_clear).clicked()
                                && self.sdr_params.masks[sel].clear_brush()
                            {
                                self.masks_gen = self.masks_gen.wrapping_add(1);
                                changed = true;
                            }
                        });
                    });
                    let mut size_pct = self.brush_radius * 100.0;
                    if Self::param_slider(
                        ui,
                        s,
                        s.mask_brush_size,
                        &mut size_pct,
                        0.8..=45.0,
                        8.0,
                        false,
                        s.mask_brush_size,
                    ) {
                        self.brush_radius = (size_pct / 100.0).clamp(0.008, 0.45);
                    }
                    let mut feather_pct = self.brush_feather * 100.0;
                    if Self::param_slider(
                        ui,
                        s,
                        s.mask_brush_feather,
                        &mut feather_pct,
                        0.0..=100.0,
                        50.0,
                        false,
                        s.mask_brush_feather,
                    ) {
                        self.brush_feather = (feather_pct / 100.0).clamp(0.0, 1.0);
                    }
                    let mut flow_pct = self.brush_flow * 100.0;
                    if Self::param_slider(
                        ui,
                        s,
                        s.mask_brush_flow,
                        &mut flow_pct,
                        5.0..=100.0,
                        70.0,
                        false,
                        s.mask_brush_flow,
                    ) {
                        self.brush_flow = (flow_pct / 100.0).clamp(0.05, 1.0);
                    }
                    ui.label(
                        egui::RichText::new(s.mask_brush_hint)
                            .small()
                            .color(egui::Color32::from_gray(145)),
                    );
                } else if self.sdr_params.masks[sel].is_gradient() {
                    ui.horizontal(|ui| {
                        if ui.small_button(s.mask_grad_reverse).clicked()
                            && self.sdr_params.masks[sel].reverse_gradient()
                        {
                            changed = true;
                        }
                    });
                    ui.label(
                        egui::RichText::new(s.mask_grad_hint)
                            .small()
                            .color(egui::Color32::from_gray(145)),
                    );
                } else if let MaskKind::RadialGradient { feather, .. } =
                    &mut self.sdr_params.masks[sel].kind
                {
                    let mut feather_pct = *feather * 100.0;
                    if Self::param_slider(
                        ui,
                        s,
                        s.mask_brush_feather,
                        &mut feather_pct,
                        0.0..=100.0,
                        50.0,
                        false,
                        s.mask_brush_feather,
                    ) {
                        *feather = (feather_pct / 100.0).clamp(0.0, 1.0);
                        changed = true;
                    }
                    ui.label(
                        egui::RichText::new(s.mask_radial_hint)
                            .small()
                            .color(egui::Color32::from_gray(145)),
                    );
                }

                // Luminance range selector (primary for Luminance mask, optional filter for all others)
                ui.add_space(4.0);
                if !is_luma_only
                    && ui
                        .checkbox(
                            &mut self.sdr_params.masks[sel].luma_filter.enabled,
                            s.mask_luma_filter,
                        )
                        .on_hover_text(s.mask_luma_filter_tip)
                        .changed()
                {
                    changed = true;
                }
                if is_luma_only || self.sdr_params.masks[sel].luma_filter.enabled {
                    let lf = &mut self.sdr_params.masks[sel].luma_filter;
                    ui.horizontal_wrapped(|ui| {
                        for (preset, lbl) in [
                            (LumaPreset::HdrHighlights, s.mask_luma_preset_hdr),
                            (LumaPreset::Highlights, s.mask_luma_preset_high),
                            (LumaPreset::Midtones, s.mask_luma_preset_mid),
                            (LumaPreset::Shadows, s.mask_luma_preset_shad),
                        ] {
                            if ui.small_button(lbl).clicked() {
                                lf.apply_preset(preset);
                                changed = true;
                            }
                        }
                    });
                    if Self::param_slider(
                        ui,
                        s,
                        s.mask_luma_min,
                        &mut lf.min_ev,
                        -8.0..=6.0,
                        0.0,
                        false,
                        s.mask_luma_filter_tip,
                    ) {
                        if lf.min_ev > lf.max_ev {
                            lf.max_ev = lf.min_ev;
                        }
                        changed = true;
                    }
                    if Self::param_slider(
                        ui,
                        s,
                        s.mask_luma_max,
                        &mut lf.max_ev,
                        -8.0..=6.0,
                        6.0,
                        false,
                        s.mask_luma_filter_tip,
                    ) {
                        if lf.max_ev < lf.min_ev {
                            lf.min_ev = lf.max_ev;
                        }
                        changed = true;
                    }
                    changed |= Self::param_slider(
                        ui,
                        s,
                        s.mask_luma_feather,
                        &mut lf.feather_ev,
                        0.05..=4.0,
                        0.75,
                        false,
                        s.mask_luma_filter_tip,
                    );
                }

                // Local adjustment sliders
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(s.mask_local_adj).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let non_neutral = !self.sdr_params.masks[sel].adjustments.is_neutral();
                        if ui
                            .add_enabled(non_neutral, egui::Button::new("↺").small().frame(false))
                            .on_hover_text(s.mask_reset_adj_tip)
                            .clicked()
                        {
                            self.sdr_params.masks[sel].adjustments.reset();
                            changed = true;
                        }
                    });
                });

                let adj = &mut self.sdr_params.masks[sel].adjustments;
                changed |= Self::param_slider_ex(
                    ui,
                    s,
                    s.sl_exposure,
                    &mut adj.exposure_ev,
                    -4.0..=4.0,
                    0.0,
                    false,
                    s.sl_exposure_tip,
                    Some(hide_overlay_for_drag),
                );
                changed |= Self::param_slider_ex(
                    ui,
                    s,
                    s.sl_highlights,
                    &mut adj.highlights,
                    -1.0..=1.0,
                    0.0,
                    false,
                    s.sl_highlights_tip,
                    Some(hide_overlay_for_drag),
                );
                changed |= Self::param_slider_ex(
                    ui,
                    s,
                    s.sl_shadows,
                    &mut adj.shadows,
                    -1.0..=1.0,
                    0.0,
                    false,
                    s.sl_shadows_tip,
                    Some(hide_overlay_for_drag),
                );
                changed |= Self::param_slider_ex(
                    ui,
                    s,
                    s.sl_contrast,
                    &mut adj.contrast,
                    -1.0..=1.0,
                    0.0,
                    false,
                    s.sl_contrast_tip,
                    Some(hide_overlay_for_drag),
                );
                changed |= Self::param_slider_ex(
                    ui,
                    s,
                    s.sl_temperature,
                    &mut adj.temperature,
                    -1.0..=1.0,
                    0.0,
                    false,
                    s.sl_temperature_tip,
                    Some(hide_overlay_for_drag),
                );
                changed |= Self::param_slider_ex(
                    ui,
                    s,
                    s.sl_tint,
                    &mut adj.tint,
                    -1.0..=1.0,
                    0.0,
                    false,
                    s.sl_tint_tip,
                    Some(hide_overlay_for_drag),
                );
                changed |= Self::param_slider_ex(
                    ui,
                    s,
                    s.sl_vibrance,
                    &mut adj.vibrance,
                    -1.0..=1.0,
                    0.0,
                    false,
                    s.sl_vibrance_tip,
                    Some(hide_overlay_for_drag),
                );
                changed |= Self::param_slider_ex(
                    ui,
                    s,
                    s.sl_saturation,
                    &mut adj.saturation,
                    -1.0..=1.0,
                    0.0,
                    false,
                    s.sl_saturation_tip,
                    Some(hide_overlay_for_drag),
                );
            });
        changed
    }

    fn draw_dual_histogram(&self, ui: &mut egui::Ui, s: &Strings) {
        let w = ui.available_width().max(180.0);
        let h = 68.0;
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::new(w, h), egui::Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, 4.0, egui::Color32::from_gray(24));
        let max_hdr = self.hdr_hist.iter().copied().max().unwrap_or(1);
        let max_sdr = self.sdr_hist.iter().copied().max().unwrap_or(1);
        let max_v = max_hdr.max(max_sdr).max(1) as f32;
        let lo = -10.0f32;
        let hi = self.hdr_hist_max_ev;
        let zero_x =
            rect.left() + ((0.0 - lo) / (hi - lo).max(1e-4)).clamp(0.0, 1.0) * rect.width();
        let bw = rect.width() / self.hdr_hist.len() as f32;

        // 1. HDR input distribution (amber above 0 EV, muted gray-blue below 0 EV)
        for (i, &c) in self.hdr_hist.iter().enumerate() {
            if c == 0 {
                continue;
            }
            let norm = (1.0 + c as f32).ln() / (1.0 + max_v).ln();
            let bh = norm * (rect.height() - 6.0);
            let x0 = rect.left() + i as f32 * bw;
            let col = if x0 >= zero_x {
                egui::Color32::from_rgba_unmultiplied(255, 165, 50, 215)
            } else {
                egui::Color32::from_rgba_unmultiplied(135, 150, 175, 110)
            };
            p.rect_filled(
                egui::Rect::from_min_max(
                    egui::Pos2::new(x0, rect.bottom() - bh),
                    egui::Pos2::new(x0 + bw.max(1.0), rect.bottom()),
                ),
                0.0,
                col,
            );
        }

        // 2. Live SDR output distribution overlay (crisp sky-blue)
        for (i, &c) in self.sdr_hist.iter().enumerate() {
            if c == 0 {
                continue;
            }
            let norm = (1.0 + c as f32).ln() / (1.0 + max_v).ln();
            let bh = norm * (rect.height() - 6.0);
            let x0 = rect.left() + i as f32 * bw;
            p.rect_filled(
                egui::Rect::from_min_max(
                    egui::Pos2::new(x0, rect.bottom() - bh),
                    egui::Pos2::new(x0 + bw.max(1.0), rect.bottom()),
                ),
                0.0,
                egui::Color32::from_rgba_unmultiplied(95, 175, 250, 165),
            );
        }

        // SDR white (0 EV) divider
        p.line_segment(
            [
                egui::Pos2::new(zero_x, rect.top()),
                egui::Pos2::new(zero_x, rect.bottom()),
            ],
            egui::Stroke::new(1.0_f32, egui::Color32::from_gray(225)),
        );
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(s.hist_sdr_live)
                    .small()
                    .color(egui::Color32::from_rgb(95, 175, 250)),
            );
            ui.label(
                egui::RichText::new(s.hist_hdr_over)
                    .small()
                    .color(egui::Color32::from_rgb(255, 165, 50)),
            );
        });
    }

    /// Returns `true` if the tone curve was modified by user interaction.
    fn draw_tone_curve_editor(&mut self, ui: &mut egui::Ui, s: &Strings) -> bool {
        const MAX_POINTS: usize = 16;
        const HIT_RADIUS_PX: f32 = 11.0;
        const MIN_X_GAP: f32 = 0.015;
        let mut changed = false;

        let w = ui.available_width().max(180.0);
        let h = 118.0;
        let (rect, resp) =
            ui.allocate_exact_size(egui::Vec2::new(w, h), egui::Sense::click_and_drag());
        let p = ui.painter();
        p.rect_filled(rect, 4.0, egui::Color32::from_gray(24));

        let grid_stroke = egui::Stroke::new(0.6_f32, egui::Color32::from_gray(40));
        for k in 1..4 {
            let f = k as f32 * 0.25;
            let gx = rect.left() + f * rect.width();
            let gy = rect.top() + f * rect.height();
            p.line_segment(
                [
                    egui::Pos2::new(gx, rect.top()),
                    egui::Pos2::new(gx, rect.bottom()),
                ],
                grid_stroke,
            );
            p.line_segment(
                [
                    egui::Pos2::new(rect.left(), gy),
                    egui::Pos2::new(rect.right(), gy),
                ],
                grid_stroke,
            );
        }
        p.line_segment(
            [rect.left_bottom(), rect.right_top()],
            egui::Stroke::new(0.8_f32, egui::Color32::from_gray(60)),
        );

        let to_screen = |cx: f32, cy: f32| -> egui::Pos2 {
            egui::Pos2::new(
                rect.left() + cx * rect.width(),
                rect.bottom() - cy * rect.height(),
            )
        };
        let to_norm = |pos: egui::Pos2| -> (f32, f32) {
            (
                ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0),
                (1.0 - (pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0),
            )
        };
        let find_near = |pts: &[(f32, f32)], pos: egui::Pos2| -> Option<usize> {
            let mut best = None;
            let mut best_d = HIT_RADIUS_PX;
            for (i, &(cx, cy)) in pts.iter().enumerate() {
                let d = to_screen(cx, cy).distance(pos);
                if d <= best_d {
                    best_d = d;
                    best = Some(i);
                }
            }
            best
        };

        if self.sdr_params.curve_points.len() < 2 {
            self.sdr_params.curve_points = vec![(0.0, 0.0), (1.0, 1.0)];
        }

        if resp.secondary_clicked() || resp.double_clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let len = self.sdr_params.curve_points.len();
                if let Some(idx) = find_near(&self.sdr_params.curve_points, pos) {
                    if idx > 0 && idx + 1 < len {
                        self.sdr_params.curve_points.remove(idx);
                        self.dragging_curve_pt = None;
                        changed = true;
                    }
                }
            }
        } else {
            let primary_down = ui.input(|i| i.pointer.primary_down());
            if resp.drag_started_by(egui::PointerButton::Primary)
                || (resp.clicked() && self.dragging_curve_pt.is_none())
            {
                if let Some(pos) = resp.interact_pointer_pos() {
                    if let Some(idx) = find_near(&self.sdr_params.curve_points, pos) {
                        self.dragging_curve_pt = Some(idx);
                    } else if self.sdr_params.curve_points.len() < MAX_POINTS {
                        let (nx, ny) = to_norm(pos);
                        let pts = &mut self.sdr_params.curve_points;
                        let ins = pts.partition_point(|&(px, _)| px < nx);
                        if ins > 0 && ins < pts.len() {
                            let lo = pts[ins - 1].0 + MIN_X_GAP;
                            let hi = pts[ins].0 - MIN_X_GAP;
                            if lo <= hi {
                                pts.insert(ins, (nx.clamp(lo, hi), ny));
                                self.dragging_curve_pt = Some(ins);
                                changed = true;
                            }
                        }
                    }
                }
            }

            if primary_down {
                if let (Some(idx), Some(pos)) =
                    (self.dragging_curve_pt, resp.interact_pointer_pos())
                {
                    let len = self.sdr_params.curve_points.len();
                    if idx < len {
                        let (nx, ny) = to_norm(pos);
                        let min_x = if idx == 0 {
                            0.0
                        } else {
                            self.sdr_params.curve_points[idx - 1].0 + MIN_X_GAP
                        };
                        let max_x = if idx + 1 == len {
                            1.0
                        } else {
                            self.sdr_params.curve_points[idx + 1].0 - MIN_X_GAP
                        };
                        let new_pt = (nx.clamp(min_x, max_x), ny);
                        if (self.sdr_params.curve_points[idx].0 - new_pt.0).abs() > 1e-4
                            || (self.sdr_params.curve_points[idx].1 - new_pt.1).abs() > 1e-4
                        {
                            self.sdr_params.curve_points[idx] = new_pt;
                            changed = true;
                        }
                    }
                }
            } else {
                self.dragging_curve_pt = None;
            }
        }

        let lut = self.sdr_params.curve_lut();
        let pts: Vec<egui::Pos2> = (0..=64)
            .map(|i| {
                let idx = (i * 255 / 64).min(255);
                let x = rect.left() + (i as f32 / 64.0) * rect.width();
                let y = rect.bottom() - lut[idx] * rect.height();
                egui::Pos2::new(x, y)
            })
            .collect();
        for seg in pts.windows(2) {
            p.line_segment(
                [seg[0], seg[1]],
                egui::Stroke::new(1.8_f32, egui::Color32::from_rgb(130, 195, 255)),
            );
        }

        let hovered_idx = resp
            .hover_pos()
            .and_then(|pos| find_near(&self.sdr_params.curve_points, pos));
        for (i, &(cx, cy)) in self.sdr_params.curve_points.iter().enumerate() {
            let pos = to_screen(cx, cy);
            let active = self.dragging_curve_pt == Some(i) || hovered_idx == Some(i);
            let radius = if active { 5.5 } else { 4.5 };
            let fill = if active {
                egui::Color32::from_rgb(130, 195, 255)
            } else {
                egui::Color32::from_rgb(245, 245, 250)
            };
            p.circle_filled(pos, radius, fill);
            p.circle_stroke(
                pos,
                radius,
                egui::Stroke::new(1.2_f32, egui::Color32::from_gray(25)),
            );
        }

        ui.label(
            egui::RichText::new(s.curve_hint)
                .small()
                .color(egui::Color32::from_gray(145)),
        );
        changed
    }
}

/// Build a clean 32x32 RGBA window icon (amber-to-sky HDR gradient badge) so Windows
/// displays a crisp application icon in the title bar and taskbar.
fn build_app_icon() -> Option<Icon> {
    const S: u32 = 32;
    let mut rgba = vec![0u8; (S * S * 4) as usize];
    for y in 0..S {
        for x in 0..S {
            let idx = ((y * S + x) * 4) as usize;
            // Rounded square mask
            let cx = (x as f32 - 15.5).abs();
            let cy = (y as f32 - 15.5).abs();
            let corner_d = ((cx - 10.5).max(0.0).powi(2) + (cy - 10.5).max(0.0).powi(2)).sqrt();
            if corner_d > 5.0 {
                continue;
            }
            let t = (x as f32 + y as f32) / (2.0 * (S - 1) as f32);
            // Warm HDR amber (top-left) -> cool SDR sky-blue (bottom-right)
            let mut r = (255.0 * (1.0 - t) + 65.0 * t) as u8;
            let mut g = (180.0 * (1.0 - t) + 165.0 * t) as u8;
            let mut b = (45.0 * (1.0 - t) + 245.0 * t) as u8;
            // Crisp dark "H" glyph in the center
            let in_h = (8..24).contains(&y)
                && ((9..13).contains(&x)
                    || (19..23).contains(&x)
                    || ((14..18).contains(&y) && (9..23).contains(&x)));
            if in_h {
                r = 18;
                g = 20;
                b = 26;
            }
            rgba[idx] = r;
            rgba[idx + 1] = g;
            rgba[idx + 2] = b;
            rgba[idx + 3] = 255;
        }
    }
    Icon::from_rgba(rgba, S, S).ok()
}

struct GpuState {
    window: Arc<Window>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    hdr_status: DisplayHdrStatus,
    egui_ctx: egui::Context,
    egui_state: egui_winit::State,
    egui_renderer: egui_wgpu::Renderer,
}

impl GpuState {
    fn new(window: Arc<Window>) -> Self {
        // On Windows, prefer DirectX 12 first so the HDR swapchain uses Microsoft's
        // native DXGI Flip-Model compositor (preserves Windows 11 DWM title bar & frame).
        let (surface, adapter) = {
            #[cfg(target_os = "windows")]
            let primary_backends = [wgpu::Backends::DX12, wgpu::Backends::PRIMARY];
            #[cfg(not(target_os = "windows"))]
            let primary_backends = [wgpu::Backends::PRIMARY];

            let mut chosen = None;
            for backends in primary_backends {
                let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
                    backends,
                    ..Default::default()
                });
                if let Ok(surf) = instance.create_surface(window.clone()) {
                    if let Ok(ad) =
                        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                            power_preference: wgpu::PowerPreference::HighPerformance,
                            compatible_surface: Some(&surf),
                            force_fallback_adapter: false,
                        }))
                    {
                        chosen = Some((surf, ad));
                        break;
                    }
                }
            }
            chosen.expect("no compatible GPU adapter found")
        };

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("gainmapexporter_device"),
            ..Default::default()
        }))
        .expect("create wgpu device");

        let caps = surface.get_capabilities(&adapter);
        let (format, is_hdr_surface) = if caps.formats.contains(&wgpu::TextureFormat::Rgba16Float) {
            (wgpu::TextureFormat::Rgba16Float, true)
        } else {
            let sdr = caps
                .formats
                .iter()
                .copied()
                .find(|f| f.is_srgb())
                .unwrap_or(caps.formats[0]);
            (sdr, false)
        };

        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let egui_ctx = egui::Context::default();
        egui_ctx.set_visuals(egui::Visuals::dark());
        let egui_state = egui_winit::State::new(
            egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );
        let mut egui_renderer =
            egui_wgpu::Renderer::new(&device, format, egui_wgpu::RendererOptions::default());
        egui_renderer
            .callback_resources
            .insert(HdrGpuResources::new(&device, &queue, format));

        let hdr_status = DisplayHdrStatus::detect(is_hdr_surface);
        Self {
            window,
            device,
            queue,
            surface,
            config,
            hdr_status,
            egui_ctx,
            egui_state,
            egui_renderer,
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(&self.device, &self.config);
        }
    }

    fn render(&mut self, app: &mut ExporterState) {
        let raw_input = self.egui_state.take_egui_input(&self.window);
        let hdr_status = self.hdr_status;
        let full_output = self.egui_ctx.run(raw_input, |ctx| {
            app.build_ui(ctx, hdr_status);
        });
        if let Some(title) = app.pending_title.take() {
            self.window.set_title(&title);
        }
        self.egui_state
            .handle_platform_output(&self.window, full_output.platform_output);

        let paint_jobs = self
            .egui_ctx
            .tessellate(full_output.shapes, self.window.scale_factor() as f32);
        let screen_desc = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.config.width, self.config.height],
            pixels_per_point: self.window.scale_factor() as f32,
        };

        let frame = match self.surface.get_current_texture() {
            Ok(f) => f,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                self.surface.configure(&self.device, &self.config);
                return;
            }
            Err(_) => return,
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("gainmapexporter_encoder"),
            });

        for (id, delta) in &full_output.textures_delta.set {
            self.egui_renderer
                .update_texture(&self.device, &self.queue, *id, delta);
        }
        let user_cmds = self.egui_renderer.update_buffers(
            &self.device,
            &self.queue,
            &mut encoder,
            &paint_jobs,
            &screen_desc,
        );

        {
            let rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("gainmapexporter_rpass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.012,
                            g: 0.012,
                            b: 0.015,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            let mut rpass = rpass.forget_lifetime();
            self.egui_renderer
                .render(&mut rpass, &paint_jobs, &screen_desc);
        }

        self.queue.submit(
            user_cmds
                .into_iter()
                .chain(std::iter::once(encoder.finish())),
        );
        frame.present();

        for id in &full_output.textures_delta.free {
            self.egui_renderer.free_texture(id);
        }
        if app.busy_msg.is_some() {
            self.window.request_redraw();
        }
    }
}

struct AppRunner {
    gpu: Option<GpuState>,
    state: ExporterState,
    initial_file: Option<PathBuf>,
}

impl ApplicationHandler for AppRunner {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_none() {
            let mut attrs = Window::default_attributes()
                .with_title("Gain-Map Exporter")
                .with_theme(Some(Theme::Dark))
                .with_inner_size(winit::dpi::LogicalSize::new(1400.0, 880.0));
            if let Some(icon) = build_app_icon() {
                attrs = attrs.with_window_icon(Some(icon));
            }
            let win = Arc::new(event_loop.create_window(attrs).expect("create window"));
            self.gpu = Some(GpuState::new(win));
            if let Some(p) = self.initial_file.take() {
                self.state.start_load(p);
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(gpu) = &mut self.gpu else {
            return;
        };
        let resp = gpu.egui_state.on_window_event(&gpu.window, &event);
        if resp.repaint {
            gpu.window.request_redraw();
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(sz) => {
                gpu.resize(sz.width, sz.height);
                gpu.window.request_redraw();
            }
            WindowEvent::DroppedFile(path) => {
                self.state.start_load(path);
                gpu.window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                gpu.render(&mut self.state);
            }
            _ => {}
        }
    }
}

pub fn run(initial_file: Option<PathBuf>) {
    let event_loop = EventLoop::new().expect("create event loop");
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut runner = AppRunner {
        gpu: None,
        state: ExporterState::new(),
        initial_file,
    };
    event_loop.run_app(&mut runner).expect("run event loop");
}
