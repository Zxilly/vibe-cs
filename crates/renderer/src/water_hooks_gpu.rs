//! CS2 Render Graph #24/#25: Water Reflection, Effects-Depth & Smoke-Depth Hooks.
//!
//! Provenance:
//! - `client.dll` RVAs `0x11de2f6..0x11da899` (#24 water refraction copies & reflection view)
//! - `client.dll` RVAs `0x11df3ab..0x11f66f3` (#25 water forward, effects & depth write)
//! - `write_smoke_depth_water_reflection_vulkan_50_ps.vcs` (`fc7723f4`, `w10c_smoke_write_depth_water_vrf.vfx:86-117`)
//! - `csgo_water_fancy_vulkan_50_ps.vcs` (`02b71130`, `w10g1_water_fancy_vrf.vfx:191-195`)

use bytemuck::{Pod, Zeroable};

use crate::pipelines::{DEPTH_FORMAT, HDR_FORMAT};

/// Uniforms for `write_smoke_depth_water_reflection` (`fc7723f4`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct WaterSmokeDepthParams {
    pub view_proj: [[f32; 4]; 4],
    /// `[eye_x, eye_y, eye_z, force_mixed_res (> 0.5)]`.
    pub eye_and_mixed: [f32; 4],
    /// `[fwd_x, fwd_y, fwd_z, 0.0]`.
    pub forward_and_pad: [f32; 4],
    /// `[z_min, z_max, near_plane, far_plane]`.
    pub depth_planes: [f32; 4],
    /// `[proj_m7_x, proj_m7_y, proj_m7_z, 0.0]`.
    pub depth_remap: [f32; 4],
    /// `[blue_noise_mask_x, blue_noise_mask_y, 0, 0]`.
    pub noise_mask: [u32; 4],
}

impl Default for WaterSmokeDepthParams {
    fn default() -> Self {
        Self {
            view_proj: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            eye_and_mixed: [0.0; 4],
            forward_and_pad: [1.0, 0.0, 0.0, 0.0],
            depth_planes: [0.0, 1.0, 4.0, 16384.0],
            depth_remap: [1.0, 1.0, 0.0, 0.0],
            noise_mask: [0; 4],
        }
    }
}

/// Computes the Source 2 Z-up planar reflection matrix across horizontal plane `z = water_z`:
/// `p' = (x, y, 2 * water_z - z)`.
#[must_use]
pub fn water_planar_reflection_matrix(water_z: f32) -> [[f32; 4]; 4] {
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, -1.0, 0.0],
        [0.0, 0.0, 2.0 * water_z, 1.0],
    ]
}

/// Reflects a column-major `view_proj` matrix across horizontal water plane `z = water_z`
/// (`view_proj * M_reflect`).
#[must_use]
pub fn water_reflected_view_proj(view_proj: &[[f32; 4]; 4], water_z: f32) -> [[f32; 4]; 4] {
    let r = water_planar_reflection_matrix(water_z);
    let mut out = [[0.0_f32; 4]; 4];
    for col in 0..4 {
        for row in 0..4 {
            out[col][row] = view_proj[0][row] * r[col][0]
                + view_proj[1][row] * r[col][1]
                + view_proj[2][row] * r[col][2]
                + view_proj[3][row] * r[col][3];
        }
    }
    out
}

struct WaterTargets {
    width: u32,
    height: u32,
    _reflection_color: wgpu::Texture,
    reflection_color_view: wgpu::TextureView,
    _reflection_depth: wgpu::Texture,
    reflection_depth_view: wgpu::TextureView,
    _water_effects: wgpu::Texture,
    water_effects_view: wgpu::TextureView,
    _water_depth_copy: wgpu::Texture,
    water_depth_copy_view: wgpu::TextureView,
}

/// Manages `#24/#25` water reflection, water effects (`g_tWaterEffectsMap`), water depth copy
/// (`g_tSceneDepth`), and `write_smoke_depth_water_reflection` (`fc7723f4`) GPU resources.
pub struct WaterHooksPass {
    smoke_depth_bgl: wgpu::BindGroupLayout,
    smoke_depth_pipeline: wgpu::RenderPipeline,
    depth_copy_bgl: wgpu::BindGroupLayout,
    depth_copy_pipeline: wgpu::RenderPipeline,
    uniform_buf: wgpu::Buffer,
    targets: Option<WaterTargets>,
}

impl std::fmt::Debug for WaterHooksPass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WaterHooksPass")
            .field(
                "target_size",
                &self.targets.as_ref().map(|t| (t.width, t.height)),
            )
            .finish_non_exhaustive()
    }
}

impl WaterHooksPass {
    /// Creates `#24/#25` water depth-copy and `write_smoke_depth_water_reflection` pipelines.
    #[must_use]
    pub fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("water-hooks-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/water_hooks.wgsl").into()),
        });

        let tex2d_non_filter = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };

        let smoke_depth_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("water-smoke-depth-bgl"),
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
                tex2d_non_filter(1),
                tex2d_non_filter(2),
                tex2d_non_filter(3),
                tex2d_non_filter(4),
            ],
        });

        let depth_copy_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("water-depth-copy-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 5,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });

        let smoke_depth_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("water-smoke-depth-layout"),
            bind_group_layouts: &[Some(&smoke_depth_bgl)],
            immediate_size: 0,
        });
        let smoke_depth_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("water-smoke-depth-pipeline"),
            layout: Some(&smoke_depth_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_fullscreen"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_write_smoke_depth_water_reflection"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let depth_copy_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("water-depth-copy-layout"),
            bind_group_layouts: &[Some(&depth_copy_bgl)],
            immediate_size: 0,
        });
        let depth_copy_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("water-depth-copy-pipeline"),
            layout: Some(&depth_copy_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_fullscreen"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_copy_water_depth"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::R32Float,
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

        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("water-smoke-depth-ubo"),
            size: std::mem::size_of::<WaterSmokeDepthParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            smoke_depth_bgl,
            smoke_depth_pipeline,
            depth_copy_bgl,
            depth_copy_pipeline,
            uniform_buf,
            targets: None,
        }
    }

    /// Allocates or resizes the reflection color/depth, water effects, and water depth copy targets.
    pub fn ensure_targets(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        let realloc = self
            .targets
            .as_ref()
            .is_none_or(|t| t.width != w || t.height != h);
        if !realloc {
            return;
        }
        let make_tex = |label: &str, format: wgpu::TextureFormat| {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            (tex, view)
        };
        let (reflection_color, reflection_color_view) =
            make_tex("water-reflection-color", HDR_FORMAT);
        let (reflection_depth, reflection_depth_view) =
            make_tex("water-reflection-depth", DEPTH_FORMAT);
        let (water_effects, water_effects_view) = make_tex("water-effects-map", HDR_FORMAT);
        let (water_depth_copy, water_depth_copy_view) =
            make_tex("water-depth-copy-r32f", wgpu::TextureFormat::R32Float);
        self.targets = Some(WaterTargets {
            width: w,
            height: h,
            _reflection_color: reflection_color,
            reflection_color_view,
            _reflection_depth: reflection_depth,
            reflection_depth_view,
            _water_effects: water_effects,
            water_effects_view,
            _water_depth_copy: water_depth_copy,
            water_depth_copy_view,
        });
    }

    #[must_use]
    pub fn reflection_color_view(&self) -> Option<&wgpu::TextureView> {
        self.targets.as_ref().map(|t| &t.reflection_color_view)
    }

    #[must_use]
    pub fn reflection_depth_view(&self) -> Option<&wgpu::TextureView> {
        self.targets.as_ref().map(|t| &t.reflection_depth_view)
    }

    #[must_use]
    pub fn water_effects_view(&self) -> Option<&wgpu::TextureView> {
        self.targets.as_ref().map(|t| &t.water_effects_view)
    }

    #[must_use]
    pub fn water_depth_copy_view(&self) -> Option<&wgpu::TextureView> {
        self.targets.as_ref().map(|t| &t.water_depth_copy_view)
    }

    /// Copies a 1x `Depth32Float` scene depth view into the `R32Float` water depth target (`g_tSceneDepth`).
    pub fn encode_depth_copy(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        width: u32,
        height: u32,
        src_depth_view: &wgpu::TextureView,
    ) -> &wgpu::TextureView {
        self.ensure_targets(device, width, height);
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("water-depth-copy-bg"),
            layout: &self.depth_copy_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(src_depth_view),
            }],
        });
        let dst = &self
            .targets
            .as_ref()
            .expect("water targets")
            .water_depth_copy_view;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("water-depth-copy"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: dst,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.depth_copy_pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        &self
            .targets
            .as_ref()
            .expect("water targets")
            .water_depth_copy_view
    }

    /// Writes smoke depth into `target_depth_view` (e.g. `reflection_depth_view`) via CS2's
    /// `write_smoke_depth_water_reflection` (`fc7723f4`) shader.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_smoke_depth_for_reflection(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        params: &WaterSmokeDepthParams,
        zeroth_moment: &wgpu::TextureView,
        blue_noise: &wgpu::TextureView,
        smoke_depth_half: &wgpu::TextureView,
        smoke_depth_quarter: &wgpu::TextureView,
        target_depth_view: &wgpu::TextureView,
    ) {
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(params));
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("water-smoke-depth-bg"),
            layout: &self.smoke_depth_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(zeroth_moment),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(blue_noise),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(smoke_depth_half),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(smoke_depth_quarter),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("water-smoke-depth-reflection"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: target_depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&self.smoke_depth_pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::GpuContext;

    #[test]
    fn planar_reflection_mirrors_z_around_water_plane() {
        let m = water_planar_reflection_matrix(32.0);
        // Point (10, -5, 50, 1) -> z' = -50 + 64 = 14
        let x = m[0][0] * 10.0 + m[1][0] * -5.0 + m[2][0] * 50.0 + m[3][0];
        let y = m[0][1] * 10.0 + m[1][1] * -5.0 + m[2][1] * 50.0 + m[3][1];
        let z = m[0][2] * 10.0 + m[1][2] * -5.0 + m[2][2] * 50.0 + m[3][2];
        assert!((x - 10.0).abs() < 1e-5);
        assert!((y - -5.0).abs() < 1e-5);
        assert!((z - 14.0).abs() < 1e-5);
    }

    #[test]
    fn water_hooks_depth_copy_and_smoke_depth_execute_on_gpu() {
        let Ok(gpu) = GpuContext::new(None) else {
            return;
        };
        let mut hooks = WaterHooksPass::new(&gpu.device);
        let make_r32 = |label: &str| {
            let t = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: 8,
                    height: 8,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let v = t.create_view(&wgpu::TextureViewDescriptor::default());
            (t, v)
        };
        let depth_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-water-src-depth"),
            size: wgpu::Extent3d {
                width: 8,
                height: 8,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let (_t0, v0) = make_r32("zm");
        let (_t1, v1) = make_r32("bn");
        let (_t2, v2) = make_r32("dh");
        let (_t3, v3) = make_r32("dq");

        let mut enc = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        hooks.encode_depth_copy(&gpu.device, &mut enc, 8, 8, &depth_view);
        let refl_depth = hooks
            .reflection_depth_view()
            .expect("reflection depth")
            .clone();
        hooks.encode_smoke_depth_for_reflection(
            &gpu.device,
            &gpu.queue,
            &mut enc,
            &WaterSmokeDepthParams::default(),
            &v0,
            &v1,
            &v2,
            &v3,
            &refl_depth,
        );
        gpu.queue.submit([enc.finish()]);
        let _ = gpu.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        assert!(hooks.reflection_color_view().is_some());
        assert!(hooks.water_effects_view().is_some());
        assert!(hooks.water_depth_copy_view().is_some());
    }
}
