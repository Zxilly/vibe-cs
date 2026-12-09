//! Pass 4b viewmodel depth and color, followed by Pass 4c muzzle sprites.

use crate::{pipelines::HDR_FORMAT, post_gpu::SaoLayer};

use super::{
    NativeSceneEngine,
    targets::resolve_msaa_depth,
    types::{ApertureRect, ModelRef},
};

impl NativeSceneEngine {
    pub(super) fn encode_viewmodel_and_muzzle(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        viewport_id: &str,
        aperture: ApertureRect,
        arms_ref: Option<&ModelRef>,
        weapon_ref: Option<&ModelRef>,
    ) {
        let Some(arms) = arms_ref.and_then(|r| self.resolve_model_ref(r)) else {
            return;
        };
        let weapon = weapon_ref.and_then(|r| self.resolve_model_ref(r));
        let session = self.sessions.get(viewport_id).expect("session exists");
        let targets = session.targets.as_ref().expect("targets initialized");
        let rect = (aperture.vp_x, aperture.vp_y, aperture.vp_w, aperture.vp_h);

        if session.viewmodel.visible {
            let actor_pbr = &self.pipelines.actor_pbr;
            let depth = targets.viewmodel_depth_attachment();
            let samples = targets.sample_count;
            let (color, resolve) = targets
                .vm_msaa
                .as_ref()
                .map_or((&targets.resolve_hdr_view, None), |msaa| {
                    (&msaa.hdr_view, Some(&msaa.resolve_hdr_view))
                });
            let probes = self
                .map
                .as_ref()
                .map_or(&self.fallback_actor_lighting.lighting_bg, |map| {
                    &map.lighting.lighting_bg
                });
            let shadow_bg = self.shadows.bind_group();
            session
                .viewmodel
                .render_depth_prepass(encoder, depth, actor_pbr, arms, weapon, samples, rect);
            let contact_ao_bg = session
                .post
                .run_sao(encoder, SaoLayer::Viewmodel)
                .unwrap_or(shadow_bg);
            session.viewmodel.render_color(
                encoder,
                color,
                resolve,
                depth,
                actor_pbr,
                probes,
                shadow_bg,
                contact_ao_bg,
                arms,
                weapon,
                samples,
                Some(rect),
            );
            if let Some(msaa) = &targets.vm_msaa {
                // Color adds the surviving cutout depth. Contact SAO reads the MSAA prepass
                // directly, so motion vectors and the post stack share just this one resolve.
                resolve_msaa_depth(
                    encoder,
                    &self.pipelines,
                    &msaa.depth_copy_bg,
                    &targets.vm_depth_view,
                    "viewmodel-depth-resolve",
                );
                msaa.composite
                    .encode(encoder, &targets.resolve_hdr_view, rect);
            }
        }

        if session.combat_fx.has_pov_overlay() {
            let (x, y, w, h) = rect;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("hdr-pov-muzzle-fx-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.resolve_hdr_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_viewport(x as f32, y as f32, w as f32, h as f32, 0.0, 1.0);
            pass.set_scissor_rect(x, y, w, h);
            session.combat_fx.render_pov_overlay(&mut pass);
        }
    }
}

pub(super) struct ViewmodelComposite {
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
}

impl ViewmodelComposite {
    pub(super) fn new(device: &wgpu::Device, source: &wgpu::TextureView) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("viewmodel-composite"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../shaders/viewmodel_composite.wgsl").into(),
            ),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("viewmodel-composite"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent::OVER,
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::Zero,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("viewmodel-composite"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(source),
            }],
        });
        Self {
            pipeline,
            bind_group,
        }
    }

    fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        destination: &wgpu::TextureView,
        (x, y, w, h): (u32, u32, u32, u32),
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("hdr-viewmodel-composite-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: destination,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_scissor_rect(x, y, w, h);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}
