use glam::{Mat4, Vec3};

use crate::map_gpu::{GpuBatch, GpuDynamicProp};

use super::{
    LOCAL_ATLAS_TILES, LOCAL_SHADOW_ATLAS_SIZE, MAX_DYNAMIC_POINT_LIGHTS, MAX_LOCAL_SHADOW_SLOTS,
    MAX_SMOKE_SHADOW_CASTERS, SUN_CASCADE_0_SIZE, SUN_CASCADE_1_SIZE, SUN_DIR_LEN_SQ_EPS,
    ShadowActorRenderList, ShadowFrameInput, ShadowFrameReport, ShadowPassUniforms, ShadowQuality,
    ShadowSystem, ShadowSystemUniforms,
    frustum::{
        SUN_CASCADE_CROSSFADE, SUN_DEFAULT_ANGULAR_DIAMETER_DEG, SUN_PENUMBRA_CASTER_DISTANCE,
        aabb_contains, build_light_basis, fit_receiver_bounds, fit_texel_snapped_cascade,
    },
    local_shadows::{
        draw_actor_shadow_list, draw_map_shadow_batches, select_dynamic_point_lights,
        select_local_shadow_lights,
    },
    uniforms::LocalShadowSlotState,
};

impl ShadowSystem {
    /// Computes texel-snapped sun cascade frustums, checks static-world depth cache validity,
    /// selects up to 4 local shadow-casting lights, selects up to 4 combat point lights, and
    /// uploads all uniforms and smoke caster instances to the GPU.
    pub fn prepare_frame(
        &mut self,
        queue: &wgpu::Queue,
        input: &ShadowFrameInput<'_>,
    ) -> ShadowFrameReport {
        let sun_len_sq = input.sun_dir.length_squared();
        let sun_casts = input.sun_shadow.is_none_or(|s| s.cast_shadows);
        let sun_valid = input.quality != ShadowQuality::Off
            && sun_casts
            && sun_len_sq.is_finite()
            && sun_len_sq >= SUN_DIR_LEN_SQ_EPS;

        let sun_dir = if sun_valid {
            input.sun_dir / sun_len_sq.sqrt()
        } else {
            Vec3::Y
        };
        let (right, up) = build_light_basis(sun_dir);

        let angular_deg = input
            .sun_shadow
            .map_or(SUN_DEFAULT_ANGULAR_DIAMETER_DEG, |s| s.angular_diameter)
            .clamp(0.05, 10.0);
        let penumbra_world =
            SUN_PENUMBRA_CASTER_DISTANCE * (angular_deg * std::f32::consts::PI / 360.0).tan();

        let active_cascades = if !sun_valid {
            0
        } else if input.quality == ShadowQuality::Fast {
            1
        } else {
            2
        };
        self.sun_enabled = sun_valid;
        self.active_sun_cascades = active_cascades;

        let near_dist = input
            .near_receiver_distance
            .max(input.camera_near + 8.0)
            .min(input.camera_far);
        let far_dist = input
            .far_receiver_distance
            .max(near_dist + 32.0)
            .min(input.camera_far);
        let cascade_distances = [near_dist, far_dist];

        let mut static_redraw_needed = [false; 2];

        for c in 0..active_cascades {
            let (recv_min, recv_max) = fit_receiver_bounds(
                input.camera,
                input.camera_near,
                cascade_distances[c],
                right,
                up,
                sun_dir,
            );
            let cascade = &mut self.cascades[c];
            let cache_hit = cascade.static_valid
                && cascade.cached_map_generation == input.map_generation
                && cascade.cached_sun_dir.distance_squared(sun_dir) < 1e-8
                && cascade.cached_clip_plane == input.clip_plane
                && aabb_contains(
                    cascade.cached_receiver_min,
                    cascade.cached_receiver_max,
                    recv_min,
                    recv_max,
                );

            if cache_hit {
                cascade.needs_static_redraw = false;
                static_redraw_needed[c] = false;
            } else {
                let fitted = fit_texel_snapped_cascade(
                    cascade.size,
                    recv_min,
                    recv_max,
                    right,
                    up,
                    sun_dir,
                );
                cascade.static_valid = false;
                cascade.combined_is_static = false;
                cascade.needs_static_redraw = true;
                cascade.cached_receiver_min = fitted.cached_min;
                cascade.cached_receiver_max = fitted.cached_max;
                cascade.cached_sun_dir = sun_dir;
                cascade.cached_clip_plane = input.clip_plane;
                cascade.cached_map_generation = input.map_generation;
                cascade.light_view_proj = fitted.light_view_proj;
                cascade.shadow_matrix = fitted.shadow_matrix;
                cascade.texel_world = fitted.texel_world;
                cascade.depth_range = fitted.depth_range;
                static_redraw_needed[c] = true;
            }

            let pass_u = ShadowPassUniforms {
                light_view_proj: cascade.light_view_proj.to_cols_array_2d(),
                clip_plane: input.clip_plane,
                light_dir_flags: [sun_dir.x, sun_dir.y, sun_dir.z, 1.0],
            };
            queue.write_buffer(&self.sun_pass_uniform_bufs[c], 0, bytemuck::bytes_of(&pass_u));
        }

        // Local 2x2 512px dynamic shadow atlas selection.
        self.local_slots = [LocalShadowSlotState::default(); MAX_LOCAL_SHADOW_SLOTS];
        let local_enabled = input.quality != ShadowQuality::Off && input.enable_local_shadows;
        let selected_local = if local_enabled && !input.local_lights.is_empty() {
            select_local_shadow_lights(
                input.local_lights,
                input.camera.eye,
                input.dynamic_casters,
            )
        } else {
            Vec::new()
        };
        self.active_local_count = selected_local.len();
        for (slot, cand) in selected_local.into_iter().enumerate() {
            self.local_slots[slot] = cand;
            let pass_u = ShadowPassUniforms {
                light_view_proj: cand.light_view_proj.to_cols_array_2d(),
                clip_plane: [0.0, -1.0, 0.0, 1e9],
                light_dir_flags: [cand.light_dir.x, cand.light_dir.y, cand.light_dir.z, 0.0],
            };
            queue.write_buffer(
                &self.local_pass_uniform_bufs[slot],
                0,
                bytemuck::bytes_of(&pass_u),
            );
        }

        // Select up to 4 closest active combat dynamic point lights.
        let selected_points = select_dynamic_point_lights(input.point_lights, input.camera.eye);

        // Pack up to 16 volumetric smoke shadow spheres for analytic fallback (when voxel atlas is inactive).
        let mut smoke_pos_radius = [[0.0_f32; 4]; MAX_SMOKE_SHADOW_CASTERS];
        let mut smoke_opacities = [[0.0_f32; 4]; 4];
        let mut smoke_count = 0usize;
        for sphere in input.smoke_spheres {
            if smoke_count >= MAX_SMOKE_SHADOW_CASTERS {
                break;
            }
            if !sphere.radius.is_finite()
                || sphere.radius <= 1.0
                || !sphere.opacity.is_finite()
                || sphere.opacity <= 0.02
            {
                continue;
            }
            let opacity = sphere.opacity.clamp(0.0, 1.0);
            smoke_pos_radius[smoke_count] = [
                sphere.center.x,
                sphere.center.y,
                sphere.center.z,
                sphere.radius,
            ];
            smoke_opacities[smoke_count / 4][smoke_count % 4] = opacity;
            smoke_count += 1;
        }

        // Preserve any active voxel-projected smoke shadow uniforms unless sun shadows are disabled.
        let (smoke_shadow_u, smoke_shadow_v, smoke_shadow_sun, smoke_shadow_rects, smoke_shadow_depths) =
            if sun_valid {
                (
                    self.uniforms.smoke_shadow_u,
                    self.uniforms.smoke_shadow_v,
                    self.uniforms.smoke_shadow_sun,
                    self.uniforms.smoke_shadow_rects,
                    self.uniforms.smoke_shadow_depths,
                )
            } else {
                self.active_smoke_voxel_count = 0;
                (
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                    [[0.0; 4]; MAX_SMOKE_SHADOW_CASTERS],
                    [[0.0; 4]; MAX_SMOKE_SHADOW_CASTERS],
                )
            };

        // Assemble final `ShadowSystemUniforms`.
        let view_r2 = input.camera.view.row(2);
        let sun_view_depth = [-view_r2.x, -view_r2.y, -view_r2.z, -view_r2.w];
        let (crossfade_start, crossfade_end) = if active_cascades >= 2 {
            ((near_dist - SUN_CASCADE_CROSSFADE).max(0.0), near_dist)
        } else {
            (0.0, 0.0)
        };

        let mut local_matrices = [Mat4::IDENTITY.to_cols_array_2d(); MAX_LOCAL_SHADOW_SLOTS];
        let mut local_slots = [-1_i32; MAX_LOCAL_SHADOW_SLOTS];
        for (i, slot) in self.local_slots.iter().enumerate() {
            local_matrices[i] = slot.shadow_matrix.to_cols_array_2d();
            local_slots[i] = slot.light_index;
        }

        let mut point_pos_radius = [[0.0_f32; 4]; MAX_DYNAMIC_POINT_LIGHTS];
        let mut point_color_intensity = [[0.0_f32; 4]; MAX_DYNAMIC_POINT_LIGHTS];
        for (i, pt) in selected_points.iter().enumerate() {
            point_pos_radius[i] = [pt.position.x, pt.position.y, pt.position.z, pt.radius];
            point_color_intensity[i] = [pt.color.x, pt.color.y, pt.color.z, pt.intensity];
        }

        let mode_f32 = if sun_valid {
            input.quality.mode_f32()
        } else {
            0.0
        };

        self.uniforms = ShadowSystemUniforms {
            sun_cascade_matrices: [
                self.cascades[0].shadow_matrix.to_cols_array_2d(),
                self.cascades[1].shadow_matrix.to_cols_array_2d(),
            ],
            sun_cascade_params: [
                [
                    self.cascades[0].texel_world,
                    self.cascades[0].texel_world / self.cascades[0].depth_range.max(1.0),
                    1.0,
                    SUN_CASCADE_0_SIZE as f32,
                ],
                [
                    self.cascades[1].texel_world,
                    self.cascades[1].texel_world / self.cascades[1].depth_range.max(1.0),
                    SUN_CASCADE_1_SIZE as f32 / SUN_CASCADE_0_SIZE as f32,
                    SUN_CASCADE_1_SIZE as f32,
                ],
            ],
            sun_dir_penumbra: [sun_dir.x, sun_dir.y, sun_dir.z, penumbra_world],
            sun_right_mode: [right.x, right.y, right.z, mode_f32],
            sun_up_local_count: [up.x, up.y, up.z, self.active_local_count as f32],
            sun_view_depth,
            sun_crossfade_counts: [
                crossfade_start,
                crossfade_end,
                selected_points.len() as f32,
                smoke_count as f32,
            ],
            local_matrices,
            local_tiles: LOCAL_ATLAS_TILES,
            local_slots,
            local_atlas_params: [
                1.0 / LOCAL_SHADOW_ATLAS_SIZE as f32,
                LOCAL_SHADOW_ATLAS_SIZE as f32,
                0.0,
                0.0,
            ],
            point_pos_radius,
            point_color_intensity,
            smoke_pos_radius,
            smoke_opacities,
            smoke_shadow_u,
            smoke_shadow_v,
            smoke_shadow_sun,
            smoke_shadow_rects,
            smoke_shadow_depths,
        };
        queue.write_buffer(&self.sample_uniform_buf, 0, bytemuck::bytes_of(&self.uniforms));

        ShadowFrameReport {
            sun_enabled: sun_valid,
            active_cascades,
            static_redraw_needed,
            local_shadow_count: self.active_local_count,
            local_light_indices: local_slots,
            point_light_count: selected_points.len(),
            smoke_sphere_count: smoke_count,
        }
    }

    /// Renders active sun cascades using the static-world depth cache plus dynamic props,
    /// skinned actors, and volumetric smoke casters.
    pub fn render_sun_cascades(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        static_batches: &[GpuBatch],
        dynamic_props: &[GpuDynamicProp],
        actors: Option<ShadowActorRenderList<'_>>,
    ) {
        if !self.sun_enabled || self.active_sun_cascades == 0 {
            return;
        }
        let has_dynamic_props = dynamic_props.iter().any(|p| p.visible && !p.batches.is_empty());
        let has_actors = actors.is_some_and(|a| !a.draws.is_empty());
        let has_dynamic = has_dynamic_props || has_actors;

        for c in 0..self.active_sun_cascades {
            let size = self.cascades[c].size;
            let redraw_static = self.cascades[c].needs_static_redraw;
            let combined_is_static = self.cascades[c].combined_is_static;

            if !redraw_static && !has_dynamic && combined_is_static {
                continue;
            }

            // 1. Redraw static-world depth cache only when invalidated.
            if redraw_static {
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some(if c == 0 {
                            "shadow-sun-static-cascade0"
                        } else {
                            "shadow-sun-static-cascade1"
                        }),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &self.static_sun_depth_layer_views[c],
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(1.0),
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        ..Default::default()
                    });
                    pass.set_viewport(0.0, 0.0, size as f32, size as f32, 0.0, 1.0);
                    pass.set_scissor_rect(0, 0, size, size);
                    draw_map_shadow_batches(
                        &mut pass,
                        &self.map_opaque_pipeline,
                        &self.map_cutout_pipeline,
                        &self.sun_pass_bgs[c],
                        static_batches,
                    );
                }
                self.cascades[c].static_valid = true;
                self.cascades[c].needs_static_redraw = false;
                self.cascades[c].combined_is_static = false;
            }

            // 2. Hardware DMA copy cached static depth into active cascade layer.
            // WebGPU/Vulkan requires full-subresource extents when copying Depth32Float textures.
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.static_sun_depth_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: c as u32,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &self.sun_depth_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: c as u32,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: SUN_CASCADE_0_SIZE,
                    height: SUN_CASCADE_0_SIZE,
                    depth_or_array_layers: 1,
                },
            );

            // 3. Composite dynamic props, skinned actors, and smoke clouds on top of static depth.
            if has_dynamic {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(if c == 0 {
                        "shadow-sun-dynamic-cascade0"
                    } else {
                        "shadow-sun-dynamic-cascade1"
                    }),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.sun_depth_layer_views[c],
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                pass.set_viewport(0.0, 0.0, size as f32, size as f32, 0.0, 1.0);
                pass.set_scissor_rect(0, 0, size, size);

                for prop in dynamic_props {
                    if prop.visible && !prop.batches.is_empty() {
                        draw_map_shadow_batches(
                            &mut pass,
                            &self.map_opaque_pipeline,
                            &self.map_cutout_pipeline,
                            &self.sun_pass_bgs[c],
                            &prop.batches,
                        );
                    }
                }
                if let Some(actor_list) = actors {
                    draw_actor_shadow_list(
                        &mut pass,
                        &self.actor_cutout_pipeline,
                        &self.sun_pass_bgs[c],
                        actor_list,
                    );
                }
                self.cascades[c].combined_is_static = false;
            } else {
                self.cascades[c].combined_is_static = true;
            }
        }
    }
}
