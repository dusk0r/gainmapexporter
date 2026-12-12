//! GPU `Rgba16Float` HDR viewport renderer integrated with `egui-wgpu` via `CallbackTrait`.

use crate::colorspace::ColorPrimaries;
use crate::hdr_image::HdrImage;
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

    pub hdr_headroom: f32,
    pub sim_headroom_ev: f32,
    pub gm_offset: f32,
    pub flags: u32,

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
            hdr_headroom: cfg.hdr_headroom.max(0.5),
            sim_headroom_ev: cfg.sim_headroom_ev.unwrap_or(-1.0),
            gm_offset: cfg.gm_offset,
            flags,
            uv_rect: cfg.uv_rect,
            curve_lut,
        }
    }
}

/// Persistent GPU resources stored in `egui_wgpu::Renderer::callback_resources`.
pub struct HdrGpuResources {
    pipeline: wgpu::RenderPipeline,
    bgl: wgpu::BindGroupLayout,
    uniform_buf: wgpu::Buffer,
    sampler: wgpu::Sampler,
    bind_group: wgpu::BindGroup,
    image_gen: u64,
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

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("hdr_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });

        // 1x1 dummy Rgba16Float texture until the first image is loaded
        let tex_view = upload_hdr_f16_texture(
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
        let bind_group = create_bind_group(device, &bgl, &uniform_buf, &tex_view, &sampler);

        Self {
            pipeline,
            bgl,
            uniform_buf,
            sampler,
            bind_group,
            image_gen: 0,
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
        self.bind_group =
            create_bind_group(device, &self.bgl, &self.uniform_buf, &view, &self.sampler);
        self.image_gen = gen_id;
    }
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
        ],
    })
}

/// `egui_wgpu::CallbackTrait` invoked inside the central viewport rect.
pub struct HdrViewportCallback {
    pub uniforms: HdrUniforms,
    pub image_gen: u64,
    pub image: Arc<HdrImage>,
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
            queue.write_buffer(&res.uniform_buf, 0, bytemuck::bytes_of(&self.uniforms));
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
