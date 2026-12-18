//! CS2 Render Graph #5: Independent Volumetric / Gradient Fog Target & Composite Hook.
//!
//! Provenance: `client.dll` RVA `0x121dd49`, `scenesystem.dll` RVA `0x18f27a`,
//! `official_cs2_shader_truth.md:67-69`, `csgo_static_overlay_vulkan_50_ps.vcs`.
//!
//! Evaluates attenuation (alpha = transmittance `1 - f`) and inscattering (`rgb = fog_color * f`)
//! into an independent `Rgba16Float` screen-space target and provides a hardware-blended
//! composite hook (`dst = src.rgb + dst.rgb * src.a`) onto linear HDR.

use bytemuck::{Pod, Zeroable};

use crate::pipelines::HDR_FORMAT;

/// GPU uniform parameters matching `PerViewConstantBufferCsgo_t` gradient fog fields.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct VolumetricFogParams {
    pub inv_view_proj: [[f32; 4]; 4],
    /// `[cam_x, cam_y, cam_z, enabled (> 0.5)]`.
    pub camera_pos_enabled: [f32; 4],
    /// `[dist_bias, height_bias, dist_inv_range, height_inv_range]` (`_m1`).
    pub start_inv_range: [f32; 4],
    /// `[dist_exponent, height_exponent, 0.0, 0.0]` (`_m2`).
    pub exponents: [f32; 4],
    /// `[fog_r, fog_g, fog_b, max_opacity]` (`_m3`).
    pub fog_color_max: [f32; 4],
    /// `[min_dist_sq, height_limit, height_sign, 0.0]` (`_m4`).
    pub cull_params: [f32; 4],
}

impl Default for VolumetricFogParams {
    fn default() -> Self {
        Self::zeroed()
    }
}

struct FogTarget {
    width: u32,
    height: u32,
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
}

/// Independent volumetric fog target evaluator and HDR composite pass (`#5`).
pub struct VolumetricFogPass {
    eval_bgl: wgpu::BindGroupLayout,
    eval_pipeline: wgpu::RenderPipeline,
    comp_bgl: wgpu::BindGroupLayout,
    comp_pipeline: wgpu::RenderPipeline,
    uniform_buf: wgpu::Buffer,
    linear_clamp: wgpu::Sampler,
    target: Option<FogTarget>,
}

impl std::fmt::Debug for VolumetricFogPass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VolumetricFogPass")
            .field(
                "target_size",
                &self.target.as_ref().map(|t| (t.width, t.height)),
            )
            .finish_non_exhaustive()
    }
}

impl VolumetricFogPass {
    /// Creates the `#5` volumetric fog evaluation and HDR composite pipelines.
    #[must_use]
    pub fn new(device: &wgpu::Device, hdr_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("volumetric-fog-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/volumetric_fog.wgsl").into()),
        });

        let eval_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("volumetric-fog-eval-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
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
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let comp_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("volumetric-fog-comp-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let eval_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("volumetric-fog-eval-layout"),
            bind_group_layouts: &[Some(&eval_bgl)],
            immediate_size: 0,
        });
        let eval_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("volumetric-fog-eval-pipeline"),
            layout: Some(&eval_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_fullscreen"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_evaluate_fog"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let comp_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("volumetric-fog-comp-layout"),
            bind_group_layouts: &[Some(&comp_bgl)],
            immediate_size: 0,
        });
        let comp_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("volumetric-fog-comp-pipeline"),
            layout: Some(&comp_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_fullscreen"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_composite_fog"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: hdr_format,
                    // dst = inscattering (src.rgb * 1) + scene (dst.rgb * transmittance src.a)
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::SrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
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

        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("volumetric-fog-ubo"),
            size: std::mem::size_of::<VolumetricFogParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let linear_clamp = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("volumetric-fog-linear-clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        Self {
            eval_bgl,
            eval_pipeline,
            comp_bgl,
            comp_pipeline,
            uniform_buf,
            linear_clamp,
            target: None,
        }
    }

    /// Allocates or resizes the `Rgba16Float` fog attenuation/inscattering target.
    pub fn ensure_target(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> &wgpu::TextureView {
        let w = width.max(1);
        let h = height.max(1);
        let realloc = self
            .target
            .as_ref()
            .is_none_or(|t| t.width != w || t.height != h);
        if realloc {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("volumetric-fog-target"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: HDR_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            self.target = Some(FogTarget {
                width: w,
                height: h,
                _texture: texture,
                view,
            });
        }
        &self.target.as_ref().expect("fog target allocated").view
    }

    /// Returns the current fog target view if allocated.
    #[must_use]
    pub fn fog_view(&self) -> Option<&wgpu::TextureView> {
        self.target.as_ref().map(|t| &t.view)
    }

    /// Evaluates fog attenuation/inscattering from `scene_depth_view` into the independent fog target.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_evaluate(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        width: u32,
        height: u32,
        params: &VolumetricFogParams,
        scene_depth_view: &wgpu::TextureView,
    ) -> &wgpu::TextureView {
        self.ensure_target(device, width, height);
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(params));
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("volumetric-fog-eval-bg"),
            layout: &self.eval_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(scene_depth_view),
                },
            ],
        });
        let target_view = &self.target.as_ref().expect("fog target allocated").view;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("volumetric-fog-evaluate"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.eval_pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        &self.target.as_ref().expect("fog target allocated").view
    }

    /// Composites the evaluated fog target onto `target_hdr_view`.
    pub fn encode_composite(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target_hdr_view: &wgpu::TextureView,
    ) {
        let Some(target) = &self.target else {
            return;
        };
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("volumetric-fog-comp-bg"),
            layout: &self.comp_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&target.view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.linear_clamp),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("volumetric-fog-composite"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target_hdr_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.comp_pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::GpuContext;

    #[test]
    fn volumetric_fog_evaluate_and_composite_execute_on_gpu() {
        let Ok(gpu) = GpuContext::new(None) else {
            return;
        };
        let mut fog = VolumetricFogPass::new(&gpu.device, HDR_FORMAT);
        let depth_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-fog-depth"),
            size: wgpu::Extent3d {
                width: 16,
                height: 16,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let hdr_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-fog-hdr"),
            size: wgpu::Extent3d {
                width: 16,
                height: 16,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let hdr_view = hdr_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let mut enc = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        fog.encode_evaluate(
            &gpu.device,
            &gpu.queue,
            &mut enc,
            16,
            16,
            &VolumetricFogParams::default(),
            &depth_view,
        );
        fog.encode_composite(&gpu.device, &mut enc, &hdr_view);
        gpu.queue.submit([enc.finish()]);
        let _ = gpu.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        assert!(fog.fog_view().is_some());
    }
}
