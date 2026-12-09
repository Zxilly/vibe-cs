use bytemuck::Zeroable;

use super::{
    VolumetricSmokeSystem,
    types::{
        HalfResTargets, MAX_SMOKE_BLAST_HOLES, MAX_SMOKE_BULLET_TUNNELS, MAX_SMOKE_POINT_LIGHTS,
        ResolveUniforms, SMOKE_HE_CORE_RADIUS,
        SmokeBlastHoleGpu, SmokeBulletTunnelGpu, SmokeFrameUniforms, SmokeRenderParams,
        SmokeSceneBuffer,
    },
};
use crate::pipelines::HDR_FORMAT;

impl VolumetricSmokeSystem {
    /// Renders half-resolution volumetric raymarching (`smoke_ray.wgsl`) followed by full-res
    /// depth-aware bilateral resolve & composite (`smoke_resolve.wgsl`) onto `hdr_target_view`.
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        params: &SmokeRenderParams,
        scene_depth_view: &wgpu::TextureView,
        hdr_target_view: &wgpu::TextureView,
    ) {
        if self.gpu_cloud_count == 0 || params.full_width == 0 || params.full_height == 0 {
            return;
        }
        self.ensure_targets(device, params.full_width, params.full_height);
        self.frame_index = self.frame_index.wrapping_add(1);
        let half_width = self.targets.as_ref().expect("half-res targets initialized").half_width;
        let half_height = self.targets.as_ref().expect("half-res targets initialized").half_height;

        let mut blasts = [SmokeBlastHoleGpu::zeroed(); MAX_SMOKE_BLAST_HOLES];
        let mut blast_count = 0usize;
        for hole in &self.blast_holes {
            if blast_count >= MAX_SMOKE_BLAST_HOLES {
                break;
            }
            let carve = hole.carve_strength();
            if carve <= 0.001 {
                continue;
            }
            blasts[blast_count] = SmokeBlastHoleGpu {
                pos_radius: [
                    hole.position_world.x,
                    hole.position_world.y,
                    hole.position_world.z,
                    SMOKE_HE_CORE_RADIUS,
                ],
                params: [carve, 0.0, 0.0, 0.0],
            };
            blast_count += 1;
        }

        let mut bullets = [SmokeBulletTunnelGpu::zeroed(); MAX_SMOKE_BULLET_TUNNELS];
        let mut bullet_count = 0usize;
        for tun in &self.bullet_tunnels {
            if bullet_count >= MAX_SMOKE_BULLET_TUNNELS {
                break;
            }
            let age_frac = tun.age_fraction();
            if age_frac >= 1.0 {
                continue;
            }
            let delta = tun.end_world - tun.start_world;
            let len_sq = delta.length_squared();
            if len_sq < 1e-4 {
                continue;
            }
            bullets[bullet_count] = SmokeBulletTunnelGpu {
                start_radius: [
                    tun.start_world.x,
                    tun.start_world.y,
                    tun.start_world.z,
                    age_frac,
                ],
                end_strength: [delta.x, delta.y, delta.z, 1.0 / len_sq],
                params: [if tun.is_fresh() { 1.0 } else { 0.0 }, tun.radius, 0.0, 0.0],
            };
            bullet_count += 1;
        }

        let frame_u = SmokeFrameUniforms {
            inv_view_proj: params.inv_view_proj.to_cols_array_2d(),
            eye_pos: [
                params.eye_pos.x,
                params.eye_pos.y,
                params.eye_pos.z,
                params.time_sec,
            ],
            sun_dir: [
                params.sun_dir.x,
                params.sun_dir.y,
                params.sun_dir.z,
                params.z_near,
            ],
            sun_color: [
                params.sun_color.x,
                params.sun_color.y,
                params.sun_color.z,
                params.z_far,
            ],
            sky_color: [
                params.sky_color.x,
                params.sky_color.y,
                params.sky_color.z,
                half_width as f32,
            ],
            ground_color: [
                params.ground_color.x,
                params.ground_color.y,
                params.ground_color.z,
                half_height as f32,
            ],
            counts: [
                self.gpu_cloud_count,
                blast_count as u32,
                bullet_count as u32,
                self.frame_index,
            ],
            full_dims: [
                params.full_width as f32,
                params.full_height as f32,
                1.0 / params.full_width as f32,
                1.0 / params.full_height as f32,
            ],
            point_pos_radius: params.point_pos_radius,
            point_color_intensity: params.point_color_intensity,
            point_counts: [
                params.point_light_count.min(MAX_SMOKE_POINT_LIGHTS as u32),
                0,
                0,
                0,
            ],
        };
        let scene_u = SmokeSceneBuffer {
            clouds: self.gpu_clouds,
            blasts,
            bullets,
        };
        let resolve_u = ResolveUniforms {
            dims: [
                params.full_width as f32,
                params.full_height as f32,
                half_width as f32,
                half_height as f32,
            ],
            depth: [params.z_near, params.z_far, 0.0012, 1.0],
        };

        queue.write_buffer(&self.frame_uniform_buf, 0, bytemuck::bytes_of(&frame_u));
        queue.write_buffer(&self.scene_uniform_buf, 0, bytemuck::bytes_of(&scene_u));
        queue.write_buffer(&self.resolve_uniform_buf, 0, bytemuck::bytes_of(&resolve_u));

        let targets = self.targets.as_mut().expect("half-res targets initialized");
        if targets.cached_depth_view.as_ref() != Some(scene_depth_view)
            || targets.cached_ray_bg.is_none()
            || targets.cached_resolve_bg.is_none()
        {
            targets.cached_ray_bg = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("smoke-ray-bg"),
                layout: &self.ray_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.frame_uniform_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: self.scene_uniform_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&self.atlas_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(&self.noise_3d_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(&self.blue_noise_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::TextureView(scene_depth_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: wgpu::BindingResource::Sampler(&self.linear_clamp),
                    },
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: wgpu::BindingResource::Sampler(&self.linear_repeat),
                    },
                    wgpu::BindGroupEntry {
                        binding: 8,
                        resource: wgpu::BindingResource::TextureView(&self.light_atlas_view),
                    },
                ],
            }));
            targets.cached_resolve_bg = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("smoke-resolve-bg"),
                layout: &self.resolve_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.resolve_uniform_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&targets.color_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&targets.moments_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(scene_depth_view),
                    },
                ],
            }));
            targets.cached_depth_view = Some(scene_depth_view.clone());
        }
        let ray_bg = targets.cached_ray_bg.as_ref().expect("smoke ray bg cached");
        let resolve_bg = targets.cached_resolve_bg.as_ref().expect("smoke resolve bg cached");

        // Pass 1: Half-resolution volumetric raymarch.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("smoke-raymarch-pass"),
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
                        view: &targets.color_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &targets.moments_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                ],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.ray_pipeline);
            pass.set_bind_group(0, ray_bg, &[]);
            pass.draw(0..3, 0..1);
        }

        // Pass 2: Full-resolution depth-aware bilateral resolve & premultiplied HDR composite
        // plus exact depth-resolved R8 smoke coverage mask for post-process SAO occlusion.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("smoke-resolve-pass"),
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
                        view: hdr_target_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &targets.mask_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                ],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.resolve_pipeline);
            pass.set_bind_group(0, resolve_bg, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    fn ensure_targets(&mut self, device: &wgpu::Device, full_w: u32, full_h: u32) {
        if let Some(t) = &self.targets
            && t.full_width == full_w
            && t.full_height == full_h
        {
            return;
        }
        let half_w = full_w.div_ceil(2).max(1);
        let half_h = full_h.div_ceil(2).max(1);

        let color_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("smoke-half-color"),
            size: wgpu::Extent3d {
                width: half_w,
                height: half_h,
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
        let color_view = color_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let moments_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("smoke-half-moments"),
            size: wgpu::Extent3d {
                width: half_w,
                height: half_h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let moments_view = moments_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let mask_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("smoke-full-mask"),
            size: wgpu::Extent3d {
                width: full_w,
                height: full_h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let mask_view = mask_tex.create_view(&wgpu::TextureViewDescriptor::default());

        self.targets = Some(HalfResTargets {
            full_width: full_w,
            full_height: full_h,
            half_width: half_w,
            half_height: half_h,
            _color_tex: color_tex,
            color_view,
            _moments_tex: moments_tex,
            moments_view,
            _mask_tex: mask_tex,
            mask_view,
            cached_depth_view: None,
            cached_ray_bg: None,
            cached_resolve_bg: None,
        });
    }
}
