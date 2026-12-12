use wgpu::util::DeviceExt;

use super::ShadowSystem;
use crate::smoke_gpu::ParticleShadowBuffer;

pub(super) struct ShadowSampleTextures {
    pub(super) sun: wgpu::TextureView,
    pub(super) local: wgpu::TextureView,
    pub(super) comparison: wgpu::Sampler,
    pub(super) smoke: wgpu::TextureView,
    pub(super) linear_clamp: wgpu::Sampler,
    pub(super) static_sun: wgpu::TextureView,
}

impl ShadowSampleTextures {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn bind_group(
        &self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniforms: &wgpu::Buffer,
        sao: &wgpu::TextureView,
        [width, height]: [u32; 2],
        particle: Option<ParticleShadowBuffer<'_>>,
        proxy: Option<(&wgpu::TextureView, &wgpu::TextureView)>,
    ) -> wgpu::BindGroup {
        let mut params = [
            [1.0 / width as f32, 1.0 / height as f32, 0.0, 0.0],
            [0.0; 4],
        ];
        if let Some(buffer) = particle {
            params[0][2..].copy_from_slice(&buffer.inverse_view_size);
            params[1][..2].copy_from_slice(&buffer.distance_fade);
            params[1][2] = 1.0;
        }
        params[1][3] = f32::from(proxy.is_some());
        let (cones, depth) = proxy.unwrap_or((sao, sao));
        let screen_params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("screen-shadow-params"),
            contents: bytemuck::bytes_of(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shadow-sample-bg"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.sun),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self.local),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.comparison),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&self.smoke),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&self.linear_clamp),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&self.static_sun),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(sao),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: screen_params.as_entire_binding(),
                },
                // A binding is required even when the shader's particle branch is off.
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::TextureView(particle.map_or(sao, |p| p.view)),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: wgpu::BindingResource::TextureView(cones),
                },
                wgpu::BindGroupEntry {
                    binding: 11,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
            ],
        })
    }
}

impl ShadowSystem {
    /// Lighting group for a view with SAO and optional filtered particle visibility.
    pub fn bind_group_with_screen_shadows(
        &self,
        device: &wgpu::Device,
        sao: &wgpu::TextureView,
        render_size: [u32; 2],
        particle: Option<ParticleShadowBuffer<'_>>,
    ) -> wgpu::BindGroup {
        self.sample_textures.bind_group(
            device,
            &self.sample_bgl,
            &self.sample_uniform_buf,
            sao,
            render_size,
            particle,
            None,
        )
    }

    pub(crate) fn bind_group_with_ao_proxy(
        &self,
        device: &wgpu::Device,
        sao: &wgpu::TextureView,
        cones: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        self.bind_group_with_ao_proxy_and_particle(device, sao, cones, depth, None)
    }

    /// Preserve both independent screen-shadow inputs when AO proxies are active.
    pub fn bind_group_with_ao_proxy_and_particle(
        &self,
        device: &wgpu::Device,
        sao: &wgpu::TextureView,
        cones: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        particle: Option<ParticleShadowBuffer<'_>>,
    ) -> wgpu::BindGroup {
        let size = depth.texture().size();
        self.sample_textures.bind_group(
            device,
            &self.sample_bgl,
            &self.sample_uniform_buf,
            sao,
            [size.width, size.height],
            particle,
            Some((cones, depth)),
        )
    }
}

pub(super) fn create_white_sao_view(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("screen-sao-white"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        texture.as_image_copy(),
        &[255; 4],
        wgpu::TexelCopyBufferLayout::default(),
        texture.size(),
    );
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}
