use std::collections::HashMap;

use glam::{Mat4, Vec3};
use vibe_cs_source_assets::{
    NativeAtmosphere, NativeMapScene, NativeSkyEffectAddress, NativeSkyEffectBlend,
    NativeSkyEffects,
};
use wgpu::util::DeviceExt;

use crate::{
    camera::source_to_world,
    gpu::GpuContext,
    map_gpu::{upload_fallback_textures, upload_native_texture_2d},
};

use super::{MapFullPipelines, SkyEffectUniforms, SkyEffectVertex};

// 鈹€鈹€ 3D Skybox Cloud & Beam Effect Layers (`GpuSkyEffects`) 鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€

#[derive(Debug)]
pub struct GpuSkyEffectLayer {
    pub render_order: i32,
    pub additive: bool,
    pub depth_test: bool,
    pub vertex_buf: wgpu::Buffer,
    pub index_buf: wgpu::Buffer,
    pub index_count: u32,
    pub uniform_buf: wgpu::Buffer,
    pub bind_group: wgpu::BindGroup,
    pub base_uniforms: SkyEffectUniforms,
}

/// GPU 3D skybox cloud/beam effect layers rendered in the sky pass.
#[derive(Debug, Default)]
pub struct GpuSkyEffects {
    pub layers: Vec<GpuSkyEffectLayer>,
}

impl GpuSkyEffects {
    pub fn upload(
        gpu: &GpuContext,
        pipelines: &MapFullPipelines,
        scene: &NativeMapScene,
        effects: &NativeSkyEffects,
        sky_fog: Option<&NativeAtmosphere>,
        sky_scale: f32,
    ) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let fallbacks = upload_fallback_textures(device, queue);
        let fallback_depth = create_fallback_r32f_depth(device, queue);
        let mut tex_cache: HashMap<(usize, bool), wgpu::TextureView> = HashMap::new();

        let mut get_tex = |idx: usize, srgb: bool| -> Option<wgpu::TextureView> {
            if let Some(v) = tex_cache.get(&(idx, srgb)) {
                return Some(v.clone());
            }
            let desc = scene.textures.get(idx)?;
            let v = upload_native_texture_2d(device, queue, desc, srgb, gpu.has_bc_compression)?;
            tex_cache.insert((idx, srgb), v.clone());
            Some(v)
        };

        let (fog_grad, fog_col) = sky_fog
            .and_then(|f| f.gradient.filter(|g| g.enabled && g.max_opacity > 0.0))
            .map_or(([0.0; 4], [0.0, 0.0, 0.0, sky_scale]), |g| {
                let span = (g.end - g.start).max(1e-3);
                (
                    [
                        -g.start / span,
                        1.0 / span,
                        g.max_opacity,
                        g.exponent.max(1e-4),
                    ],
                    [g.color[0], g.color[1], g.color[2], sky_scale],
                )
            });

        let mut layers = Vec::with_capacity(effects.layers.len());
        for layer in &effects.layers {
            if layer.positions.is_empty() || layer.indices.is_empty() {
                continue;
            }
            let verts: Vec<SkyEffectVertex> = (0..layer.positions.len())
                .map(|i| {
                    let wp = source_to_world(layer.positions[i]);
                    let n = layer
                        .normals
                        .get(i)
                        .copied()
                        .map_or([0.0, 1.0, 0.0], |v| [v[0], v[2], -v[1]]);
                    let uv = layer.uvs.get(i).copied().unwrap_or([0.0, 0.0]);
                    let tint = layer.tints.get(i).copied().unwrap_or([255, 255, 255, 255]);
                    SkyEffectVertex {
                        pos: wp.to_array(),
                        normal: n,
                        uv,
                        tint,
                    }
                })
                .collect();

            let p = &layer.params;
            let color_v = p
                .color_texture
                .and_then(|i| get_tex(i, true))
                .unwrap_or_else(|| fallbacks.white_view.clone());
            let m0 = p.masks[0].texture.and_then(|i| get_tex(i, false));
            let m1 = p.masks[1].texture.and_then(|i| get_tex(i, false));
            let m2 = p.masks[2].texture.and_then(|i| get_tex(i, false));
            let tm = p.tint_mask.and_then(|i| get_tex(i, false));

            let additive = p.blend == NativeSkyEffectBlend::Additive;
            let mut flags: u32 = 0;
            if additive {
                flags |= 1;
            }
            if p.fog_enabled {
                flags |= 2;
            }
            if p.flip_backface_normals {
                flags |= 4;
            }
            if m0.is_some() {
                flags |= 8;
            }
            if m1.is_some() {
                flags |= 16;
            }
            if m2.is_some() {
                flags |= 32;
            }
            if tm.is_some() {
                flags |= 64;
            }
            if p.fade_distance.abs() > 1e-4 {
                flags |= 128;
            }
            if p.depth_feather.is_some() {
                flags |= 256;
            }

            let to_addr = |a: NativeSkyEffectAddress| match a {
                NativeSkyEffectAddress::Repeat => wgpu::AddressMode::Repeat,
                NativeSkyEffectAddress::Mirror => wgpu::AddressMode::MirrorRepeat,
                NativeSkyEffectAddress::Clamp => wgpu::AddressMode::ClampToEdge,
            };
            let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("sky-fx-sampler"),
                address_mode_u: to_addr(p.address[0]),
                address_mode_v: to_addr(p.address[1]),
                address_mode_w: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            });

            let base_uniforms = SkyEffectUniforms {
                view_proj: Mat4::IDENTITY.to_cols_array_2d(),
                inv_proj: Mat4::IDENTITY.to_cols_array_2d(),
                eye_time: [0.0; 4],
                color_tint: [
                    p.color_tint[0],
                    p.color_tint[1],
                    p.color_tint[2],
                    p.color_boost,
                ],
                scroll_opacity: [
                    p.color_scroll[0],
                    p.color_scroll[1],
                    p.opacity_scale,
                    flags as f32,
                ],
                fresnel_params: [
                    p.fresnel.min,
                    p.fresnel.max,
                    p.fresnel.falloff,
                    p.fresnel_exponent,
                ],
                fade_params: [p.fade.min, p.fade.max, p.fade.falloff, p.fade_distance],
                mask0_params: [
                    p.masks[0].scale[0],
                    p.masks[0].scale[1],
                    p.masks[0].pan_speed[0],
                    p.masks[0].pan_speed[1],
                ],
                mask1_params: [
                    p.masks[1].scale[0],
                    p.masks[1].scale[1],
                    p.masks[1].pan_speed[0],
                    p.masks[1].pan_speed[1],
                ],
                mask2_params: [
                    p.masks[2].scale[0],
                    p.masks[2].scale[1],
                    p.masks[2].pan_speed[0],
                    p.masks[2].pan_speed[1],
                ],
                feather_vp: [
                    p.depth_feather.map_or(0.0, |f| f.distance),
                    p.depth_feather.map_or(1.0, |f| f.falloff),
                    1.0,
                    1.0,
                ],
                fog_grad,
                fog_color: fog_col,
            };

            let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("sky-fx-ubo"),
                contents: bytemuck::bytes_of(&base_uniforms),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("sky-fx-bg"),
                layout: &pipelines.sky_effect_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&color_v),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(
                            m0.as_ref().unwrap_or(&fallbacks.white_view),
                        ),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(
                            m1.as_ref().unwrap_or(&fallbacks.white_view),
                        ),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(
                            m2.as_ref().unwrap_or(&fallbacks.white_view),
                        ),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::TextureView(
                            tm.as_ref().unwrap_or(&fallbacks.white_view),
                        ),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: wgpu::BindingResource::TextureView(&fallback_depth),
                    },
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: wgpu::BindingResource::Sampler(&sampler),
                    },
                ],
            });
            let vertex_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("sky-fx-vb"),
                contents: bytemuck::cast_slice(&verts),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let index_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("sky-fx-ib"),
                contents: bytemuck::cast_slice(&layer.indices),
                usage: wgpu::BufferUsages::INDEX,
            });

            layers.push(GpuSkyEffectLayer {
                render_order: layer.render_order,
                additive,
                depth_test: p.depth_test,
                vertex_buf,
                index_buf,
                index_count: layer.indices.len() as u32,
                uniform_buf,
                bind_group,
                base_uniforms,
            });
        }

        layers.sort_by_key(|l| l.render_order);
        Self { layers }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_camera(
        &mut self,
        queue: &wgpu::Queue,
        view_proj: Mat4,
        inv_proj: Mat4,
        sky_eye: Vec3,
        time_sec: f32,
        vp_w: f32,
        vp_h: f32,
    ) {
        let vp_arr = view_proj.to_cols_array_2d();
        let inv_arr = inv_proj.to_cols_array_2d();
        for layer in &mut self.layers {
            layer.base_uniforms.view_proj = vp_arr;
            layer.base_uniforms.inv_proj = inv_arr;
            layer.base_uniforms.eye_time = [sky_eye.x, sky_eye.y, sky_eye.z, time_sec];
            layer.base_uniforms.feather_vp[2] = vp_w.max(1.0);
            layer.base_uniforms.feather_vp[3] = vp_h.max(1.0);
            queue.write_buffer(
                &layer.uniform_buf,
                0,
                bytemuck::bytes_of(&layer.base_uniforms),
            );
        }
    }
}

fn create_fallback_r32f_depth(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("sky-fx-fallback-depth"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let one = 1.0f32;
    queue.write_texture(
        tex.as_image_copy(),
        bytemuck::bytes_of(&one),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}
