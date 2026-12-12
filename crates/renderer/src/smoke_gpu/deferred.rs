//! ParticleShadowsCollectWorld, client.dll 11eb382..11eb4da. The particle caster
//! atlas is not the world sun depth array or the smoke voxel projection.
use wgpu::util::DeviceExt;

/// Per-draw inputs for deferred_particle_shadows SID 0, D_MSAA_DEPTH_BUFFER=0.
/// All positions, directions and transforms must use the same world basis.
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct ParticleShadowParams {
    /// TEXCOORD0 rays for clip vertices (-1,-1), (3,-1), (-1,3), padded to vec4.
    pub rays: [[f32; 4]; 3],
    pub eye: [f32; 4],
    pub forward: [f32; 4],
    /// PerView c23.xy depth range and c16.zw inverse-depth coefficients.
    pub depth: [f32; 4],
    /// PerView c22.xy, g_vDepthBufferSize.xy.
    pub viewport: [f32; 4],
    /// SunLightShaderParamsCB c2.zw atlas offset and c3.zw edge fade.
    pub atlas_edge: [f32; 4],
    /// c4.xy: fade start and reciprocal span.
    pub distance_fade: [f32; 2],
    /// c29.x, 0..=4.
    pub count: u32,
    pub padding: u32,
    /// c5..20, column-major.
    pub world_to_shadow: [[[f32; 4]; 4]; 4],
    /// c21..24: atlas tile origin.xy, scale.zw.
    pub tiles: [[f32; 4]; 4],
}

/// Final filtered visibility, not the intermediate CollectWorld attachment.
#[derive(Debug, Clone, Copy)]
pub struct ParticleShadowBuffer<'a> {
    pub view: &'a wgpu::TextureView,
    /// PerView c22.xy for the consuming pass (dispatch pixels for smoke).
    pub inverse_view_size: [f32; 2],
    /// PerViewLighting distance fade intercept and slope, not the caster fade.
    pub distance_fade: [f32; 2],
}

#[derive(Debug)]
pub struct DeferredParticleShadows(wgpu::RenderPipeline);

impl DeferredParticleShadows {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("deferred-particle-shadows"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/smoke_deferred.wgsl").into()),
        });
        Self(
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("particle-shadows-collect-world"),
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
                    targets: &[Some(format.into())],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            }),
        )
    }

    /// Render the raw visibility scalar. The comparison sampler must use the
    /// atlas producer's depth convention and clamp addressing on both axes.
    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        params: &ParticleShadowParams,
        depth: &wgpu::TextureView,
        atlas: &wgpu::TextureView,
        comparison: &wgpu::Sampler,
        output: &wgpu::TextureView,
    ) {
        assert!(params.count <= 4);
        let uniforms = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("particle-shadow-params"),
            contents: bytemuck::bytes_of(params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("particle-shadow-inputs"),
            layout: &self.0.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(atlas),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(comparison),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("particle-shadows-collect-world"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations::default(),
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.0);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }
}
