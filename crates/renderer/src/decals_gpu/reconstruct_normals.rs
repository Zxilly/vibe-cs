//! CS2 #21 Depth-to-Linear-Depth (`depthtolineardepth:b95d5a60`) and
//! Screen-Space Normal Reconstruction (`reconstruct_normals:cd43c91e`).

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

/// Camera projection inputs for [`DepthNormalReconstructor`].
#[derive(Debug, Clone, Copy)]
pub struct ReconstructNormalsParams {
    pub inv_view_proj: Mat4,
    pub eye_pos: Vec3,
    pub cam_forward: Vec3,
    /// Viewport depth bounds `[z_min, z_max]` (typically `[0.0, 1.0]`).
    pub depth_range: [f32; 2],
    /// Linear-depth projection coefficients `[proj_z, proj_w]` such that
    /// `linear_z = 1.0 / (ndc_z * proj_z + proj_w)`.
    pub proj_zw: [f32; 2],
}

impl ReconstructNormalsParams {
    /// Computes standard forward-Z `[0, 1]` linear-depth coefficients from `(near, far)`.
    #[must_use]
    pub fn proj_zw_from_near_far(near: f32, far: f32) -> [f32; 2] {
        let inv_near = 1.0 / near.max(1e-4);
        let inv_far = 1.0 / far.max(near + 1e-3);
        [inv_far - inv_near, inv_near]
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct ReconstructNormalsUniforms {
    inv_view_proj: [[f32; 4]; 4],
    eye_and_zmin: [f32; 4],
    forward_and_zmax: [f32; 4],
    proj_zw: [f32; 4],
}

/// GPU pipeline set for CS2's depth-to-linear-depth and normal reconstruction passes.
pub struct DepthNormalReconstructor {
    linear_depth_pipeline: wgpu::RenderPipeline,
    normals_fast_pipeline: wgpu::RenderPipeline,
    normals_hq_pipeline: wgpu::RenderPipeline,
    bgl: wgpu::BindGroupLayout,
    uniform_buf: wgpu::Buffer,
}

impl std::fmt::Debug for DepthNormalReconstructor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DepthNormalReconstructor")
            .finish_non_exhaustive()
    }
}

impl DepthNormalReconstructor {
    /// Creates the `depthtolineardepth` (`R32Float`) and `reconstruct_normals` (`Rg16Float`) pipelines.
    pub fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("reconstruct-normals-wgsl"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../shaders/reconstruct_normals.wgsl").into(),
            ),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("reconstruct-normals-bgl"),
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
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("reconstruct-normals-pl"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });

        let make_pipe = |label: &str, fs_entry: &str, format: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs_entry),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };

        let linear_depth_pipeline = make_pipe(
            "depthtolineardepth-pipeline",
            "fs_depth_to_linear",
            wgpu::TextureFormat::R32Float,
        );
        let normals_fast_pipeline = make_pipe(
            "reconstruct-normals-fast-pipeline",
            "fs_reconstruct_normals_fast",
            wgpu::TextureFormat::Rg16Float,
        );
        let normals_hq_pipeline = make_pipe(
            "reconstruct-normals-hq-pipeline",
            "fs_reconstruct_normals_hq",
            wgpu::TextureFormat::Rg16Float,
        );

        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("reconstruct-normals-uniforms"),
            size: std::mem::size_of::<ReconstructNormalsUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            linear_depth_pipeline,
            normals_fast_pipeline,
            normals_hq_pipeline,
            bgl,
            uniform_buf,
        }
    }

    fn write_params(&self, queue: &wgpu::Queue, params: &ReconstructNormalsParams) {
        let fwd = params.cam_forward.normalize_or_zero();
        let u = ReconstructNormalsUniforms {
            inv_view_proj: params.inv_view_proj.to_cols_array_2d(),
            eye_and_zmin: [
                params.eye_pos.x,
                params.eye_pos.y,
                params.eye_pos.z,
                params.depth_range[0],
            ],
            forward_and_zmax: [fwd.x, fwd.y, fwd.z, params.depth_range[1]],
            proj_zw: [0.0, 0.0, params.proj_zw[0], params.proj_zw[1]],
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&u));
    }

    fn make_bg(&self, device: &wgpu::Device, scene_depth: &wgpu::TextureView) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("reconstruct-normals-bg"),
            layout: &self.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(scene_depth),
                },
            ],
        })
    }

    /// Encodes `depthtolineardepth:b95d5a60` into an `R32Float` linear-depth target.
    pub fn encode_linear_depth(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        params: &ReconstructNormalsParams,
        scene_depth: &wgpu::TextureView,
        linear_depth_out: &wgpu::TextureView,
    ) {
        self.write_params(queue, params);
        let bg = self.make_bg(device, scene_depth);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("depthtolineardepth-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: linear_depth_out,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            ..Default::default()
        });
        pass.set_pipeline(&self.linear_depth_pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Encodes `reconstruct_normals:cd43c91e` (D_METHOD=0 or D_METHOD=1) into an `Rg16Float` target.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_normals(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        params: &ReconstructNormalsParams,
        scene_depth: &wgpu::TextureView,
        normals_out: &wgpu::TextureView,
        high_quality: bool,
    ) {
        self.write_params(queue, params);
        let bg = self.make_bg(device, scene_depth);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("reconstruct-normals-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: normals_out,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            ..Default::default()
        });
        pass.set_pipeline(if high_quality {
            &self.normals_hq_pipeline
        } else {
            &self.normals_fast_pipeline
        });
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
    }
}
