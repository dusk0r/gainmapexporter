//! GPU `Rgba16Float` HDR viewport renderer integrated with `egui-wgpu` via `CallbackTrait`.

use crate::colorspace::ColorPrimaries;
use crate::hdr_image::HdrImage;
use crate::masks::{brush_mask_dimensions, MaskKind, MaskLayer, MAX_MASKS};
use crate::tonemap::{SdrParams, ToneMapper};
use bytemuck::{Pod, Zeroable};
use half::f16;
use std::sync::Arc;
use wgpu::util::DeviceExt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewMode {
    HdrOriginal,
    SdrPreview,
    SplitHdrSdr,
    SideBySide,
    GainMap,
    HeadroomHighlight,
}

impl PreviewMode {
    pub const ALL: [PreviewMode; 6] = [
        PreviewMode::HdrOriginal,
        PreviewMode::SdrPreview,
        PreviewMode::SplitHdrSdr,
        PreviewMode::SideBySide,
        PreviewMode::GainMap,
        PreviewMode::HeadroomHighlight,
    ];

    pub fn short_label(self, s: &crate::i18n::Strings) -> &'static str {
        match self {
            PreviewMode::HdrOriginal => s.mode_hdr,
            PreviewMode::SdrPreview => s.mode_sdr,
            PreviewMode::SplitHdrSdr => s.mode_split,
            PreviewMode::SideBySide => s.mode_sbs,
            PreviewMode::GainMap => s.mode_gm,
            PreviewMode::HeadroomHighlight => s.mode_over,
        }
    }

    fn as_u32(self) -> u32 {
        match self {
            PreviewMode::HdrOriginal => 0,
            PreviewMode::SdrPreview => 1,
            PreviewMode::SplitHdrSdr => 2,
            PreviewMode::SideBySide => 3,
            PreviewMode::GainMap => 4,
            PreviewMode::HeadroomHighlight => 5,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct HdrUniforms {
    pub view_mode: u32,
    pub tone_mapper: u32,
    pub is_hdr_surface: u32,
    pub split_pos: f32,

    pub exposure_ev: f32,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,

    pub saturation: f32,
    pub vibrance: f32,
    pub highlight_hue_preserve: f32,
    pub white_point: f32,

    pub whites: f32,
    pub blacks: f32,
    pub temperature: f32,
    pub tint: f32,

    pub gamut_compress: f32,
    pub hdr_headroom: f32,
    pub sim_headroom_ev: f32,
    pub gm_offset: f32,

    pub flags: u32,
    pub _pad0: u32,
    pub _pad1: u32,
    pub _pad2: u32,

    pub uv_rect: [f32; 4],
    pub curve_lut: [[f32; 4]; 64],
}

pub struct ViewUniformConfig<'a> {
    pub mode: PreviewMode,
    pub params: &'a SdrParams,
    pub is_hdr_surface: bool,
    pub split_pos: f32,
    pub hdr_headroom: f32,
    pub sim_headroom_ev: Option<f32>,
    pub gm_offset: f32,
    pub show_clipping: bool,
    pub sbs_vertical: bool,
    pub uv_rect: [f32; 4],
}

impl HdrUniforms {
    pub fn build(cfg: ViewUniformConfig<'_>) -> Self {
        let tm = match cfg.params.tone_mapper {
            ToneMapper::Neutral => 0,
            ToneMapper::ReinhardExtended => 1,
            ToneMapper::AcesFilmic => 2,
            ToneMapper::AgX => 3,
            ToneMapper::LinearClamp => 4,
        };
        let lut256 = cfg.params.curve_lut();
        let mut curve_lut = [[0.0f32; 4]; 64];
        for i in 0..64 {
            curve_lut[i] = [
                lut256[i * 4],
                lut256[i * 4 + 1],
                lut256[i * 4 + 2],
                lut256[i * 4 + 3],
            ];
        }
        let mut flags = 0u32;
        if cfg.show_clipping {
            flags |= 1;
        }
        if cfg.sbs_vertical {
            flags |= 2;
        }
        if cfg.params.sdr_primaries == ColorPrimaries::DisplayP3 {
            flags |= 4;
        }
        Self {
            view_mode: cfg.mode.as_u32(),
            tone_mapper: tm,
            is_hdr_surface: u32::from(cfg.is_hdr_surface),
            split_pos: cfg.split_pos,
            exposure_ev: cfg.params.exposure_ev,
            contrast: cfg.params.contrast,
            highlights: cfg.params.highlights,
            shadows: cfg.params.shadows,
            saturation: cfg.params.saturation,
            vibrance: cfg.params.vibrance,
            highlight_hue_preserve: cfg.params.highlight_hue_preserve,
            white_point: cfg.params.white_point,
            whites: cfg.params.whites,
            blacks: cfg.params.blacks,
            temperature: cfg.params.temperature,
            tint: cfg.params.tint,
            gamut_compress: cfg.params.gamut_compress,
            hdr_headroom: cfg.hdr_headroom.max(0.5),
            sim_headroom_ev: cfg.sim_headroom_ev.unwrap_or(-1.0),
            gm_offset: cfg.gm_offset,
            flags,
            _pad0: 0,
            _pad1: 0,
            _pad2: 0,
            uv_rect: cfg.uv_rect,
            curve_lut,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct GpuMaskEntry {
    /// 0 = LinearGradient, 1 = Brush, 2 = RadialGradient, 3 = Luminance
    pub kind: u32,
    /// bit 0 = enabled, bit 1 = inverted, bit 2 = luma_filter_enabled
    pub flags: u32,
    /// Texture2DArray layer index for Brush masks (0..MAX_MASKS-1)
    pub layer_idx: u32,
    pub opacity: f32,

    /// Linear: `(start.x, start.y, end.x, end.y)`; Radial: `(center.x, center.y, rx, ry)`
    pub geom: [f32; 4],
    /// `(min_ev, max_ev, feather_ev, radial_feather)`
    pub luma_params: [f32; 4],

    pub exposure_ev: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub contrast: f32,

    pub vibrance: f32,
    pub saturation: f32,
    pub temperature: f32,
    pub tint: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct MaskUniforms {
    pub mask_count: u32,
    /// `-1` = disabled, `0..MAX_MASKS-1` = show rubylith overlay for that mask
    pub overlay_index: i32,
    /// Image aspect ratio (`width / height`) for aspect-correct gradient isolines
    pub aspect: f32,
    pub _pad: f32,
    pub masks: [GpuMaskEntry; MAX_MASKS],
}

impl MaskUniforms {
    pub fn build(masks: &[MaskLayer], overlay_index: Option<usize>, aspect: f32) -> Self {
        let mut entries = [GpuMaskEntry::zeroed(); MAX_MASKS];
        let count = masks.len().min(MAX_MASKS);
        for (i, m) in masks.iter().take(count).enumerate() {
            let mut flags = 0u32;
            if m.enabled {
                flags |= 1;
            }
            if m.inverted {
                flags |= 2;
            }
            if m.is_luminance() || m.luma_filter.enabled {
                flags |= 4;
            }
            let (kind, geom, radial_feather) = match &m.kind {
                MaskKind::LinearGradient { start, end } => {
                    (0u32, [start[0], start[1], end[0], end[1]], 0.0)
                }
                MaskKind::Brush { .. } => (1u32, [0.0; 4], 0.0),
                MaskKind::RadialGradient {
                    center,
                    radius,
                    feather,
                } => (2u32, [center[0], center[1], radius[0], radius[1]], *feather),
                MaskKind::Luminance => (3u32, [0.0; 4], 0.0),
            };
            entries[i] = GpuMaskEntry {
                kind,
                flags,
                layer_idx: i as u32,
                opacity: m.opacity.clamp(0.0, 1.0),
                geom,
                luma_params: [
                    m.luma_filter.min_ev,
                    m.luma_filter.max_ev,
                    m.luma_filter.feather_ev,
                    radial_feather,
                ],
                exposure_ev: m.adjustments.exposure_ev,
                highlights: m.adjustments.highlights,
                shadows: m.adjustments.shadows,
                contrast: m.adjustments.contrast,
                vibrance: m.adjustments.vibrance,
                saturation: m.adjustments.saturation,
                temperature: m.adjustments.temperature,
                tint: m.adjustments.tint,
            };
        }
        let ov = match overlay_index {
            Some(idx) if idx < count => idx as i32,
            _ => -1,
        };
        Self {
            mask_count: count as u32,
            overlay_index: ov,
            aspect: aspect.max(1e-3),
            _pad: 0.0,
            masks: entries,
        }
    }
}

/// Persistent GPU resources stored in `egui_wgpu::Renderer::callback_resources`.
pub struct HdrGpuResources {
    pipeline: wgpu::RenderPipeline,
    bgl: wgpu::BindGroupLayout,
    uniform_buf: wgpu::Buffer,
    mask_uniform_buf: wgpu::Buffer,
    sampler: wgpu::Sampler,
    hdr_tex_view: wgpu::TextureView,
    mask_tex: wgpu::Texture,
    mask_tex_view: wgpu::TextureView,
    mask_tex_size: (u32, u32),
    bind_group: wgpu::BindGroup,
    image_gen: u64,
    masks_gen: u64,
}

impl HdrGpuResources {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target_format: wgpu::TextureFormat,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("hdr_pass_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("hdr_pass.wgsl").into()),
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hdr_pass_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("hdr_pass_layout"),
            bind_group_layouts: &[&bgl],
            push_constant_ranges: &[],
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("hdr_pass_pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let init_uniform = HdrUniforms::zeroed();
        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("hdr_uniform_buf"),
            contents: bytemuck::bytes_of(&init_uniform),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let init_mask_uniform = MaskUniforms::zeroed();
        let mask_uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mask_uniform_buf"),
            contents: bytemuck::bytes_of(&init_mask_uniform),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("hdr_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });

        // 1x1 dummy Rgba16Float texture until the first image is loaded
        let hdr_tex_view = upload_hdr_f16_texture(
            device,
            queue,
            1,
            1,
            &[
                f16::from_f32(0.0).to_bits(),
                0,
                0,
                f16::from_f32(1.0).to_bits(),
            ],
        );
        let (mask_tex, mask_tex_view) = create_mask_array_texture(device, queue, 1, 1);
        let bind_group = create_bind_group(
            device,
            &bgl,
            &uniform_buf,
            &hdr_tex_view,
            &sampler,
            &mask_uniform_buf,
            &mask_tex_view,
        );

        Self {
            pipeline,
            bgl,
            uniform_buf,
            mask_uniform_buf,
            sampler,
            hdr_tex_view,
            mask_tex,
            mask_tex_view,
            mask_tex_size: (1, 1),
            bind_group,
            image_gen: 0,
            masks_gen: 0,
        }
    }

    pub fn upload_if_needed(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        gen_id: u64,
        hdr: &HdrImage,
    ) {
        if self.image_gen == gen_id {
            return;
        }
        // Cap the GPU preview texture to both the device's 2D texture limit and
        // 4096 px max edge so very large masters (e.g. 124 MP TIFF/JP2) upload
        // fast with modest VRAM. Export always uses the full-resolution HdrImage.
        const MAX_PREVIEW_EDGE: u32 = 4096;
        let max_dim = device
            .limits()
            .max_texture_dimension_2d
            .clamp(1, MAX_PREVIEW_EDGE);
        let scaled;
        let src: &HdrImage = if hdr.width > max_dim || hdr.height > max_dim {
            scaled = hdr.resize_max_edge(max_dim);
            &scaled
        } else {
            hdr
        };

        // Convert to linear scRGB (sRGB primaries with full float range, preserving
        // both HDR values > 1.0 and wide-gamut negative components on scRGB surfaces).
        let mut half_data = Vec::with_capacity(src.pixels.len() * 4);
        let one = f16::from_f32(1.0).to_bits();
        for &px in &src.pixels {
            let scrgb = HdrImage::convert_rgb(px, src.primaries, ColorPrimaries::Srgb);
            half_data.push(f16::from_f32(scrgb[0]).to_bits());
            half_data.push(f16::from_f32(scrgb[1]).to_bits());
            half_data.push(f16::from_f32(scrgb[2]).to_bits());
            half_data.push(one);
        }
        let view = upload_hdr_f16_texture(device, queue, src.width, src.height, &half_data);
        self.hdr_tex_view = view;
        self.bind_group = create_bind_group(
            device,
            &self.bgl,
            &self.uniform_buf,
            &self.hdr_tex_view,
            &self.sampler,
            &self.mask_uniform_buf,
            &self.mask_tex_view,
        );
        self.image_gen = gen_id;
    }

    pub fn upload_masks_if_needed(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        masks_gen: u64,
        img_width: u32,
        img_height: u32,
        masks: &[MaskLayer],
    ) {
        if self.masks_gen == masks_gen {
            return;
        }
        let has_brush = masks.iter().any(|m| m.is_brush());
        if has_brush {
            let target_size = brush_mask_dimensions(img_width, img_height);
            if self.mask_tex_size != target_size {
                let (tex, view) =
                    create_mask_array_texture(device, queue, target_size.0, target_size.1);
                self.mask_tex = tex;
                self.mask_tex_view = view;
                self.mask_tex_size = target_size;
                self.bind_group = create_bind_group(
                    device,
                    &self.bgl,
                    &self.uniform_buf,
                    &self.hdr_tex_view,
                    &self.sampler,
                    &self.mask_uniform_buf,
                    &self.mask_tex_view,
                );
            }
            for (i, m) in masks.iter().take(MAX_MASKS).enumerate() {
                if let MaskKind::Brush {
                    width,
                    height,
                    data,
                } = &m.kind
                {
                    if (*width, *height) == self.mask_tex_size
                        && data.len() == (*width as usize) * (*height as usize)
                    {
                        queue.write_texture(
                            wgpu::TexelCopyTextureInfo {
                                texture: &self.mask_tex,
                                mip_level: 0,
                                origin: wgpu::Origin3d {
                                    x: 0,
                                    y: 0,
                                    z: i as u32,
                                },
                                aspect: wgpu::TextureAspect::All,
                            },
                            data,
                            wgpu::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: Some(*width),
                                rows_per_image: Some(*height),
                            },
                            wgpu::Extent3d {
                                width: *width,
                                height: *height,
                                depth_or_array_layers: 1,
                            },
                        );
                    }
                }
            }
        }
        self.masks_gen = masks_gen;
    }
}

fn create_mask_array_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let w = width.max(1);
    let h = height.max(1);
    let size = wgpu::Extent3d {
        width: w,
        height: h,
        depth_or_array_layers: MAX_MASKS as u32,
    };
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("brush_mask_array_tex"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let zeros = vec![0u8; (w as usize) * (h as usize)];
    for layer in 0..MAX_MASKS as u32 {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: layer,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &zeros,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
    }
    let view = tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    (tex, view)
}

fn upload_hdr_f16_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    width: u32,
    height: u32,
    half_rgba: &[u16],
) -> wgpu::TextureView {
    let size = wgpu::Extent3d {
        width: width.max(1),
        height: height.max(1),
        depth_or_array_layers: 1,
    };
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("hdr_source_tex"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytemuck::cast_slice(half_rgba),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width.max(1) * 8),
            rows_per_image: Some(height.max(1)),
        },
        size,
    );
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

fn create_bind_group(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    uniform_buf: &wgpu::Buffer,
    tex_view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    mask_uniform_buf: &wgpu::Buffer,
    mask_tex_view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("hdr_pass_bg"),
        layout: bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(tex_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: mask_uniform_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(mask_tex_view),
            },
        ],
    })
}

/// `egui_wgpu::CallbackTrait` invoked inside the central viewport rect.
pub struct HdrViewportCallback {
    pub uniforms: HdrUniforms,
    pub mask_uniforms: MaskUniforms,
    pub image_gen: u64,
    pub masks_gen: u64,
    pub image: Arc<HdrImage>,
    pub masks: Vec<MaskLayer>,
}

impl egui_wgpu::CallbackTrait for HdrViewportCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen_descriptor: &egui_wgpu::ScreenDescriptor,
        _egui_encoder: &mut wgpu::CommandEncoder,
        callback_resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(res) = callback_resources.get_mut::<HdrGpuResources>() {
            res.upload_if_needed(device, queue, self.image_gen, &self.image);
            res.upload_masks_if_needed(
                device,
                queue,
                self.masks_gen,
                self.image.width,
                self.image.height,
                &self.masks,
            );
            queue.write_buffer(&res.uniform_buf, 0, bytemuck::bytes_of(&self.uniforms));
            queue.write_buffer(
                &res.mask_uniform_buf,
                0,
                bytemuck::bytes_of(&self.mask_uniforms),
            );
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        callback_resources: &egui_wgpu::CallbackResources,
    ) {
        if let Some(res) = callback_resources.get::<HdrGpuResources>() {
            render_pass.set_pipeline(&res.pipeline);
            render_pass.set_bind_group(0, &res.bind_group, &[]);
            render_pass.draw(0..6, 0..1);
        }
    }
}
