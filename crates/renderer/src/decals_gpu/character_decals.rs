//! CS2 #19 Character Decal Projection (`csgo_decal_renderer:095f9ce0`) and
//! Decal Normal Generation (`generate_decal_normals:f1ffdce7`).

use bytemuck::{Pod, Zeroable};

use crate::actor_cosmetics_gpu::ActorVertexFull;

/// Decal projection volume parameters matching `csgo_decal_renderer_vs` (`d134fe2d`).
#[derive(Debug, Clone, Copy)]
pub struct CharacterDecalParams {
    pub decal_center: [f32; 3],
    pub decal_size: f32,
    pub basis_x: [f32; 3],
    pub basis_y: [f32; 3],
    pub basis_z: [f32; 3],
    pub project_to_backfaces: bool,
}

/// Skinned mesh slice for character UV2 decal projection.
#[derive(Debug, Clone, Copy)]
pub struct CharacterDecalMesh<'a> {
    pub vertex_buffer: &'a wgpu::Buffer,
    pub index_buffer: &'a wgpu::Buffer,
    pub first_index: u32,
    pub index_count: u32,
    pub base_bone_slot: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct CharacterDecalUniforms {
    center_and_size: [f32; 4],
    basis_x_and_backface: [f32; 4],
    basis_y: [f32; 4],
    basis_z: [f32; 4],
}

/// GPU pipeline set for CS2 character decal UV2 projection and normal-map derivation.
pub struct CharacterDecalProjector {
    project_pipeline: wgpu::RenderPipeline,
    project_first_pipeline: wgpu::RenderPipeline,
    normals_pipeline: wgpu::RenderPipeline,
    project_bgl: wgpu::BindGroupLayout,
    normals_bgl: wgpu::BindGroupLayout,
    uniform_buf: wgpu::Buffer,
    sampler_clamp: wgpu::Sampler,
    dummy_prev_view: wgpu::TextureView,
}

impl std::fmt::Debug for CharacterDecalProjector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CharacterDecalProjector")
            .finish_non_exhaustive()
    }
}

impl CharacterDecalProjector {
    /// Creates both `csgo_decal_renderer` and `generate_decal_normals` pipelines.
    pub fn new(device: &wgpu::Device, actor_frame_bgl: &wgpu::BindGroupLayout) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("decal-character-wgsl"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../shaders/decal_character.wgsl").into(),
            ),
        });

        let project_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("character-decal-project-bgl"),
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
                tex_2d_filterable(1),
                tex_2d_filterable(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let project_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("character-decal-project-pl"),
            bind_group_layouts: &[Some(actor_frame_bgl), Some(&project_bgl)],
            immediate_size: 0,
        });

        let make_project = |label: &str, fs_entry: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&project_pl),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_decal_project"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(ActorVertexFull::LAYOUT)],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs_entry),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };

        let project_pipeline = make_project("csgo-decal-renderer-accum", "fs_decal_project");
        let project_first_pipeline =
            make_project("csgo-decal-renderer-first", "fs_decal_project_first");

        let normals_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("generate-decal-normals-bgl"),
            entries: &[
                tex_2d_filterable(0),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let normals_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("generate-decal-normals-pl"),
            bind_group_layouts: &[Some(&normals_bgl)],
            immediate_size: 0,
        });
        let normals_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("generate-decal-normals-pipeline"),
            layout: Some(&normals_pl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_generate_normals"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_generate_normals"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("character-decal-uniforms"),
            size: std::mem::size_of::<CharacterDecalUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler_clamp = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("character-decal-clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let dummy_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("character-decal-dummy-prev"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let dummy_prev_view = dummy_tex.create_view(&wgpu::TextureViewDescriptor::default());

        Self {
            project_pipeline,
            project_first_pipeline,
            normals_pipeline,
            project_bgl,
            normals_bgl,
            uniform_buf,
            sampler_clamp,
            dummy_prev_view,
        }
    }

    /// Projects a world-space decal onto the character's UV2 atlas (`csgo_decal_renderer:095f9ce0`).
    #[allow(clippy::too_many_arguments)]
    pub fn encode_projection(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        params: &CharacterDecalParams,
        prev_rt: Option<&wgpu::TextureView>,
        decal_tex: &wgpu::TextureView,
        target_rt: &wgpu::TextureView,
        actor_frame_bg: &wgpu::BindGroup,
        mesh: &CharacterDecalMesh<'_>,
    ) {
        if mesh.index_count == 0 {
            return;
        }
        let u = CharacterDecalUniforms {
            center_and_size: [
                params.decal_center[0],
                params.decal_center[1],
                params.decal_center[2],
                params.decal_size,
            ],
            basis_x_and_backface: [
                params.basis_x[0],
                params.basis_x[1],
                params.basis_x[2],
                if params.project_to_backfaces {
                    1.0
                } else {
                    0.0
                },
            ],
            basis_y: [params.basis_y[0], params.basis_y[1], params.basis_y[2], 0.0],
            basis_z: [params.basis_z[0], params.basis_z[1], params.basis_z[2], 0.0],
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&u));

        let is_first = prev_rt.is_none();
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("character-decal-project-bg"),
            layout: &self.project_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        prev_rt.unwrap_or(&self.dummy_prev_view),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(decal_tex),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.sampler_clamp),
                },
            ],
        });

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("csgo-decal-renderer-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target_rt,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: if is_first {
                        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            ..Default::default()
        });
        pass.set_pipeline(if is_first {
            &self.project_first_pipeline
        } else {
            &self.project_pipeline
        });
        pass.set_bind_group(0, actor_frame_bg, &[]);
        pass.set_bind_group(1, &bg, &[]);
        pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
        pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(
            mesh.first_index..mesh.first_index + mesh.index_count,
            0,
            mesh.base_bone_slot..mesh.base_bone_slot + 1,
        );
    }

    /// Generates tangent-space decal normals from the projected heightfield (`generate_decal_normals:f1ffdce7`).
    pub fn encode_generate_normals(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        heightfield_view: &wgpu::TextureView,
        output_normals_view: &wgpu::TextureView,
    ) {
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("generate-decal-normals-bg"),
            layout: &self.normals_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(heightfield_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler_clamp),
                },
            ],
        });

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("generate-decal-normals-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output_normals_view,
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
        pass.set_pipeline(&self.normals_pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn tex_2d_filterable(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}
