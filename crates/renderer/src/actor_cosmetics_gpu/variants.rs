use vibe_cs_source_assets::NativeAlphaMode;

use crate::{
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};

use super::{
    ActorPbrPipelines, ActorPbrVariant, ActorVertexFull, FLAG_IS_CUTOUT, GpuCosmeticModel,
};

impl ActorPbrPipelines {
    pub(crate) fn draw_opaque_depth(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        model: &GpuCosmeticModel,
        base_slot: u32,
        samples: u32,
        left_handed: bool,
    ) {
        let variant = self.variant(samples);
        pass.set_vertex_buffer(0, model.vertex_buffer.slice(..));
        pass.set_index_buffer(model.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        for draw in &model.draws {
            let has_cutout = draw.base_uniforms.flags[0] & FLAG_IS_CUTOUT != 0;
            if draw.additive || draw.alpha_mode != NativeAlphaMode::Opaque || has_cutout {
                continue;
            }
            let pipeline = if draw.two_sided {
                &variant.depth_double
            } else if left_handed {
                &variant.depth_left_hand
            } else {
                &variant.depth_front
            };
            pass.set_pipeline(pipeline);
            pass.draw_indexed(
                draw.first_index..draw.first_index + draw.index_count,
                0,
                base_slot..base_slot + 1,
            );
        }
    }

    pub(super) fn compile_variant(&self, gpu: &GpuContext, samples: u32) -> ActorPbrVariant {
        let device = &gpu.device;
        let cache = gpu.pipeline_cache.as_ref();

        let make = |label: &str,
                    front_face: wgpu::FrontFace,
                    cull_mode: Option<wgpu::Face>,
                    depth_write: bool,
                    blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&self.pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &self.shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(ActorVertexFull::LAYOUT)],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.shader,
                    entry_point: Some("fs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    strip_index_format: None,
                    front_face,
                    cull_mode,
                    unclipped_depth: false,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    conservative: false,
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(depth_write),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview_mask: None,
                cache,
            })
        };

        let make_depth = |label, front_face, cull_mode| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&self.depth_pl),
                vertex: wgpu::VertexState {
                    module: &self.shader,
                    entry_point: Some("vs_depth_only"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(ActorVertexFull::LAYOUT)],
                },
                fragment: None,
                primitive: wgpu::PrimitiveState {
                    front_face,
                    cull_mode,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    ..Default::default()
                },
                multiview_mask: None,
                cache,
            })
        };

        let add_blend = Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            // Additive emission leaves destination coverage unchanged.
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        });

        ActorPbrVariant {
            depth_front: make_depth(
                "actor-depth-front",
                wgpu::FrontFace::Ccw,
                Some(wgpu::Face::Back),
            ),
            depth_double: make_depth("actor-depth-double", wgpu::FrontFace::Ccw, None),
            depth_left_hand: make_depth(
                "actor-depth-lh",
                wgpu::FrontFace::Cw,
                Some(wgpu::Face::Back),
            ),
            opaque_front: make(
                "actor-pbr-opaque-front",
                wgpu::FrontFace::Ccw,
                Some(wgpu::Face::Back),
                true,
                None,
            ),
            opaque_double: make(
                "actor-pbr-opaque-double",
                wgpu::FrontFace::Ccw,
                None,
                true,
                None,
            ),
            opaque_left_hand: make(
                "actor-pbr-opaque-lh",
                wgpu::FrontFace::Cw,
                Some(wgpu::Face::Back),
                true,
                None,
            ),
            blend_front: make(
                "actor-pbr-blend-front",
                wgpu::FrontFace::Ccw,
                Some(wgpu::Face::Back),
                false,
                Some(wgpu::BlendState::ALPHA_BLENDING),
            ),
            blend_double: make(
                "actor-pbr-blend-double",
                wgpu::FrontFace::Ccw,
                None,
                false,
                Some(wgpu::BlendState::ALPHA_BLENDING),
            ),
            blend_left_hand: make(
                "actor-pbr-blend-lh",
                wgpu::FrontFace::Cw,
                Some(wgpu::Face::Back),
                false,
                Some(wgpu::BlendState::ALPHA_BLENDING),
            ),
            additive_front: make(
                "actor-pbr-add-front",
                wgpu::FrontFace::Ccw,
                Some(wgpu::Face::Back),
                false,
                add_blend,
            ),
            additive_double: make(
                "actor-pbr-add-double",
                wgpu::FrontFace::Ccw,
                None,
                false,
                add_blend,
            ),
            additive_left_hand: make(
                "actor-pbr-add-lh",
                wgpu::FrontFace::Cw,
                Some(wgpu::Face::Back),
                false,
                add_blend,
            ),
        }
    }
}
