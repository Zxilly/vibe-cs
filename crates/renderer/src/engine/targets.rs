//! Offscreen HDR/depth/water/bloom/readback target allocation and actor frame bind-group helper.

use crate::{
    pipelines::{DEPTH_FORMAT, HDR_FORMAT, OPAQUE_DEPTH_COPY_FORMAT, PipelineSet},
    post_gpu::PostProcessStack,
};

use super::{
    depth_pyramid::DepthPyramidPass, karis_resolve::KarisResolve, post_passes::PostFramePasses,
    viewmodel_pass::ViewmodelComposite, world_passes::WorldFramePasses,
};

pub(super) struct ViewmodelMsaaTargets {
    pub(super) hdr_view: wgpu::TextureView,
    pub(super) resolve_hdr_view: wgpu::TextureView,
    pub(super) depth_view: wgpu::TextureView,
    pub(super) depth_copy_bg: wgpu::BindGroup,
    pub(super) composite: ViewmodelComposite,
}

pub(super) struct OffscreenTargets {
    pub(super) world_passes: WorldFramePasses,
    pub(super) render_width: u32,
    pub(super) render_height: u32,
    pub(super) output_width: u32,
    pub(super) output_height: u32,
    pub(super) sample_count: u32,
    pub(super) padded_bpr: u32,
    pub(super) msaa_hdr_view: Option<wgpu::TextureView>,
    /// Karis-weighted MSAA color resolve into `resolve_hdr_view` (MSAA only).
    karis_resolve: Option<KarisResolve>,
    pub(super) resolve_hdr_tex: wgpu::Texture,
    pub(super) resolve_hdr_view: wgpu::TextureView,
    pub(super) opaque_color_tex: wgpu::Texture,
    pub(super) opaque_color_view: wgpu::TextureView,
    pub(super) opaque_depth_view: wgpu::TextureView,
    water_filter: std::sync::OnceLock<(wgpu::RenderPipeline, wgpu::BindGroup)>,
    pub(super) depth_view: wgpu::TextureView,
    /// Dedicated depth attachment for 3D skybox geometry so `#6` prepass depth is never clobbered.
    pub(super) sky_depth_view: wgpu::TextureView,
    /// GPU Hi-Z depth pyramid (`depth_pyramid_cs:c120ced0`, audit #7) built right after depth prepass.
    pub(super) depth_pyramid: DepthPyramidPass,
    /// Half-resolution early inferno influence surface (`inferno:7acbf73d`, audit #8).
    pub(super) inferno_influence_width: u32,
    pub(super) inferno_influence_height: u32,
    pub(super) inferno_influence_view: wgpu::TextureView,
    /// Single-sample depth resolve (MSAA only); see [`OffscreenTargets::sampled_depth_view`].
    pub(super) resolved_depth_view: Option<wgpu::TextureView>,
    pub(super) vm_depth_view: wgpu::TextureView,
    pub(super) vm_msaa: Option<ViewmodelMsaaTargets>,
    pub(super) fire_bloom_width: u32,
    pub(super) fire_bloom_height: u32,
    pub(super) fire_bloom_view: wgpu::TextureView,
    pub(super) depth_copy_bg: wgpu::BindGroup,
    pub(super) output_tex: wgpu::Texture,
    pub(super) output_view: wgpu::TextureView,
    pub(super) staging_buf: wgpu::Buffer,
    pub(super) post_passes: PostFramePasses,
}

impl OffscreenTargets {
    /// The material samples depth through a filtering sampler; the hook emits unfilterable R32F.
    pub(super) fn filterable_water_depth(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
    ) {
        let (pipe, group) = self.water_filter.get_or_init(|| {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("water-depth-r16"),
                source: wgpu::ShaderSource::Wgsl(
                    r"
                    @group(0) @binding(0) var depth: texture_2d<f32>;
                    @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
                        return vec4f(array(vec2f(-1,-1), vec2f(3,-1), vec2f(-1,3))[i], 0, 1);
                    }
                    @fragment fn fs(@builtin(position) p: vec4f) -> @location(0) f32 {
                        return textureLoad(depth, vec2i(p.xy), 0).x;
                    }
                "
                    .into(),
                ),
            });
            let pipe = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("water-depth-r16"),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: None,
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: None,
                    targets: &[Some(OPAQUE_DEPTH_COPY_FORMAT.into())],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("water-depth-r16"),
                layout: &pipe.get_bind_group_layout(0),
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(depth),
                }],
            });
            (pipe, group)
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("water-depth-r16"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.opaque_depth_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(pipe);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }

    pub(super) fn copy_opaque_color(&self, encoder: &mut wgpu::CommandEncoder) {
        self.resolve_msaa_hdr(encoder);
        encoder.copy_texture_to_texture(
            self.resolve_hdr_tex.as_image_copy(),
            self.opaque_color_tex.as_image_copy(),
            self.resolve_hdr_tex.size(),
        );
    }

    pub(super) fn world_pass<'a>(
        &self,
        encoder: &'a mut wgpu::CommandEncoder,
        label: &str,
        aperture: super::ApertureRect,
        sky: Option<&wgpu::TextureView>,
        clear: bool,
        load_z: bool,
    ) -> wgpu::RenderPass<'a> {
        let (color, depth) = match sky {
            Some(layer) => (layer, &self.sky_depth_view),
            None => (
                self.msaa_hdr_view
                    .as_ref()
                    .unwrap_or(&self.resolve_hdr_view),
                &self.depth_view,
            ),
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: if clear {
                        wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.08,
                            g: 0.10,
                            b: 0.13,
                            a: 1.0,
                        })
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations {
                    load: if load_z {
                        wgpu::LoadOp::Load
                    } else {
                        wgpu::LoadOp::Clear(1.0)
                    },
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_viewport(
            aperture.vp_x as f32,
            aperture.vp_y as f32,
            aperture.vp_w as f32,
            aperture.vp_h as f32,
            0.0,
            1.0,
        );
        pass.set_scissor_rect(aperture.vp_x, aperture.vp_y, aperture.vp_w, aperture.vp_h);
        pass
    }

    /// Single-sample scene depth for depth-sampling passes (fire, combat FX, smoke): the scene
    /// depth itself at 1x, the MSAA resolve target otherwise.
    pub(super) fn sampled_depth_view(&self) -> &wgpu::TextureView {
        self.resolved_depth_view
            .as_ref()
            .unwrap_or(&self.depth_view)
    }

    pub(super) fn viewmodel_depth_attachment(&self) -> &wgpu::TextureView {
        self.vm_msaa
            .as_ref()
            .map_or(&self.vm_depth_view, |msaa| &msaa.depth_view)
    }

    /// Karis-resolves the multisampled HDR color into `resolve_hdr_view`; no-op at 1x.
    pub(super) fn resolve_msaa_hdr(&self, encoder: &mut wgpu::CommandEncoder) {
        if let Some(karis) = &self.karis_resolve {
            karis.encode(encoder, &self.resolve_hdr_view);
        }
    }
}

pub(super) fn resolve_msaa_depth(
    encoder: &mut wgpu::CommandEncoder,
    pipelines: &PipelineSet,
    source_bg: &wgpu::BindGroup,
    destination: &wgpu::TextureView,
    label: &str,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: destination,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(1.0),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        ..Default::default()
    });
    pass.set_pipeline(&pipelines.depth_resolve_msaa);
    pass.set_bind_group(0, source_bg, &[]);
    pass.draw(0..3, 0..1);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn create_offscreen_targets(
    device: &wgpu::Device,
    pipelines: &PipelineSet,
    output_format: wgpu::TextureFormat,
    render_width: u32,
    render_height: u32,
    output_width: u32,
    output_height: u32,
    sample_count: u32,
) -> OffscreenTargets {
    let rw = render_width.max(2);
    let rh = render_height.max(2);
    let ow = output_width.max(2);
    let oh = output_height.max(2);
    let render_size = wgpu::Extent3d {
        width: rw,
        height: rh,
        depth_or_array_layers: 1,
    };
    let output_size = wgpu::Extent3d {
        width: ow,
        height: oh,
        depth_or_array_layers: 1,
    };

    let msaa_hdr_view = (sample_count > 1).then(|| {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hdr-msaa"),
            size: render_size,
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        tex.create_view(&wgpu::TextureViewDescriptor::default())
    });
    let karis_resolve = msaa_hdr_view.as_ref().map(|v| KarisResolve::new(device, v));

    let resolve_hdr_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("hdr-resolve"),
        size: render_size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let resolve_hdr_view = resolve_hdr_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let opaque_color_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("scene-opaque-color"),
        size: render_size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let opaque_color_view = opaque_color_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let world_passes = WorldFramePasses::new(device, pipelines, render_size, sample_count);
    let opaque_depth_view = device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("water-opaque-depth"),
            size: render_size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: OPAQUE_DEPTH_COPY_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
        .create_view(&wgpu::TextureViewDescriptor::default());

    let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("scene-depth"),
        size: render_size,
        mip_level_count: 1,
        sample_count,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let sky_depth_view = device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("sky-depth"),
            size: render_size,
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
        .create_view(&wgpu::TextureViewDescriptor::default());

    let depth_pyramid = DepthPyramidPass::new(device, &depth_view, rw, rh, sample_count);

    let inferno_influence_width = rw.div_ceil(2).max(1);
    let inferno_influence_height = rh.div_ceil(2).max(1);
    let inferno_influence_view = device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("inferno-influence-half-hdr"),
            size: wgpu::Extent3d {
                width: inferno_influence_width,
                height: inferno_influence_height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
        .create_view(&wgpu::TextureViewDescriptor::default());

    // MSAA only: single-sample depth resolve target sampled by fire/FX/smoke. At 1x those
    // consumers sample `depth_view` directly (read-only attachment in Pass 3), so no copy.
    let resolved_depth_view = (sample_count > 1).then(|| {
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("scene-depth-resolved"),
                size: render_size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default())
    });

    let vm_depth_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("viewmodel-depth"),
        size: render_size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let vm_depth_view = vm_depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let vm_msaa = (sample_count > 1).then(|| {
        let make_view = |label, format, sample_count| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: render_size,
                    mip_level_count: 1,
                    sample_count,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        let hdr_view = make_view("viewmodel-hdr-msaa", HDR_FORMAT, sample_count);
        let resolve_hdr_view = make_view("viewmodel-hdr-resolved", HDR_FORMAT, 1);
        let depth_view = make_view("viewmodel-depth-msaa", DEPTH_FORMAT, sample_count);
        let depth_copy_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("viewmodel-depth-copy-bg"),
            layout: &pipelines.depth_copy_msaa_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&depth_view),
            }],
        });
        let composite = ViewmodelComposite::new(device, &resolve_hdr_view);
        ViewmodelMsaaTargets {
            hdr_view,
            resolve_hdr_view,
            depth_view,
            depth_copy_bg,
            composite,
        }
    });

    let (fire_bloom_width, fire_bloom_height) = PostProcessStack::fire_bloom_target_size(rw, rh);
    let fire_bloom_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("fire-bloom-isolated-hdr"),
        size: wgpu::Extent3d {
            width: fire_bloom_width,
            height: fire_bloom_height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let fire_bloom_view = fire_bloom_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let depth_copy_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("depth-copy-bg"),
        layout: if sample_count > 1 {
            &pipelines.depth_copy_msaa_bgl
        } else {
            &pipelines.depth_copy_single_bgl
        },
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&depth_view),
        }],
    });

    let output_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("offscreen-output"),
        size: output_size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: output_format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let output_view = output_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let unpadded_bpr = ow * 4;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded_bpr = unpadded_bpr.div_ceil(align) * align;
    let staging_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("offscreen-readback"),
        size: u64::from(padded_bpr) * u64::from(oh),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let post_passes = PostFramePasses::new(
        device,
        &pipelines.actor_pbr.frame_bgl,
        output_format,
        rw,
        rh,
        ow,
        oh,
        sample_count,
    );

    OffscreenTargets {
        world_passes,
        water_filter: std::sync::OnceLock::new(),
        render_width: rw,
        render_height: rh,
        output_width: ow,
        output_height: oh,
        sample_count,
        padded_bpr,
        msaa_hdr_view,
        karis_resolve,
        resolve_hdr_tex,
        resolve_hdr_view,
        opaque_color_tex,
        opaque_color_view,
        opaque_depth_view,
        depth_view,
        sky_depth_view,
        depth_pyramid,
        inferno_influence_width,
        inferno_influence_height,
        inferno_influence_view,
        resolved_depth_view,
        vm_depth_view,
        vm_msaa,
        fire_bloom_width,
        fire_bloom_height,
        fire_bloom_view,
        depth_copy_bg,
        output_tex,
        output_view,
        staging_buf,
        post_passes,
    }
}
