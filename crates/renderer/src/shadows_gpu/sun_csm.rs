use glam::{Mat4, Vec3};

use crate::map_gpu::{GpuBatch, GpuDynamicProp};

use super::omni_shadows::LocalShadowSelection;
use super::{
    BAKED_SHADOW_CASCADES, CLIP_TO_TEX_WGPU, LOCAL_ATLAS_TILES, LOCAL_SHADOW_ATLAS_SIZE,
    MAX_DYNAMIC_POINT_LIGHTS, MAX_LOCAL_SHADOW_SLOTS, MAX_SUN_CASCADES, NEAR_STATIC_LAYER,
    SUN_CASCADE_0_SIZE, SUN_DIR_LEN_SQ_EPS, ShadowActorRenderList, ShadowFrameInput,
    ShadowFrameReport, ShadowPassUniforms, ShadowQuality, ShadowSystem, ShadowSystemUniforms,
    VIEWMODEL_SUN_LAYER, VIEWMODEL_SUN_ORIGIN, VIEWMODEL_SUN_SIZE,
    frustum::{
        SUN_CASCADE_CROSSFADE, aabb_contains, build_light_basis, fit_receiver_bounds,
        fit_texel_snapped_cascade, sun_cascade_split_distances, viewmodel_sun_projection,
        viewmodel_sun_tile,
    },
    local_shadows::{
        draw_actor_shadow_list, draw_map_shadow_batches, select_dynamic_point_lights,
        select_local_shadow_lights, stabilize_local_selection,
    },
    uniforms::{CSM_RECEIVER_BIAS, LocalShadowSlotState},
};

impl ShadowSystem {
    /// Computes texel-snapped sun cascade frustums, checks static-world depth cache validity,
    /// selects up to 4 local shadow-casting lights, selects up to 4 combat point lights, and
    /// uploads lighting and cascade transforms to the GPU.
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

        let active_cascades = if sun_valid {
            input.quality.sun_cascade_count()
        } else {
            0
        };
        self.sun_enabled = sun_valid;
        self.active_sun_cascades = active_cascades;

        let viewmodel_sun_tile = viewmodel_sun_tile(input.viewmodel_visible, active_cascades);
        let viewmodel_sun_matrix = if viewmodel_sun_tile[1] > 0.0 {
            let projection = viewmodel_sun_projection(input.camera, sun_dir);
            let pass = ShadowPassUniforms {
                light_view_proj: projection.to_cols_array_2d(),
                clip_plane: [0.0; 4],
                light_dir_flags: [0.0; 4],
            };
            queue.write_buffer(&self.viewmodel_sun_buf, 0, bytemuck::bytes_of(&pass));
            CLIP_TO_TEX_WGPU * projection
        } else {
            Mat4::IDENTITY
        };

        let near_dist = input
            .near_receiver_distance
            .max(input.camera_near + 8.0)
            .min(input.camera_far);
        let far_dist = input
            .far_receiver_distance
            .max(near_dist + 32.0)
            .min(input.camera_far);
        let cascade_distances =
            sun_cascade_split_distances(near_dist, far_dist, input.camera_far, active_cascades);

        let mut static_redraw_needed = [false; MAX_SUN_CASCADES];

        for c in 0..active_cascades {
            let receiver_near = if c == 0 {
                input.camera_near.min(crate::viewmodel_gpu::VIEWMODEL_NEAR)
            } else {
                input.camera_near
            };
            let (recv_min, recv_max) = fit_receiver_bounds(
                input.camera,
                receiver_near,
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
                // Reserve another quarter of the receiver span inside the fitted
                // cascade so the cached depth covers follow-camera movement.
                let margin = (recv_max - recv_min) * 0.125;
                let fitted = fit_texel_snapped_cascade(
                    cascade.size,
                    recv_min - margin,
                    recv_max + margin,
                    right,
                    up,
                    sun_dir,
                );
                cascade.static_valid = false;
                cascade.dynamic_cleared = false;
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
            queue.write_buffer(
                &self.sun_pass_uniform_bufs[c],
                0,
                bytemuck::bytes_of(&pass_u),
            );
        }
        // Keep inactive cascades clean so quality-tier changes never leave stale redraw flags.
        for c in active_cascades..MAX_SUN_CASCADES {
            self.cascades[c].needs_static_redraw = false;
        }

        // Local 4x4 512px (2048x2048) dynamic shadow atlas selection with stable slot pinning.
        let prev_directional: [i32; MAX_LOCAL_SHADOW_SLOTS] =
            std::array::from_fn(|i| self.local_slots[i].light_index);
        let prev_omni = self.omni_light_indices();
        self.local_slots = [LocalShadowSlotState::default(); MAX_LOCAL_SHADOW_SLOTS];
        let local_enabled = input.quality != ShadowQuality::Off && input.enable_local_shadows;
        let mut selected_local = if local_enabled && !input.local_lights.is_empty() {
            select_local_shadow_lights(input.local_lights, input.camera.eye, input.dynamic_casters)
        } else {
            LocalShadowSelection::default()
        };
        stabilize_local_selection(&mut selected_local, &prev_directional, prev_omni);
        self.active_local_count = selected_local.directional.len();
        self.write_omni_shadow_passes(queue, &selected_local.omni);
        for (slot, cand) in selected_local.directional.into_iter().enumerate() {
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

        // Assemble final `ShadowSystemUniforms`.
        let view_r2 = input.camera.view.row(2);
        let sun_view_depth = [-view_r2.x, -view_r2.y, -view_r2.z, -view_r2.w];

        let mut local_matrices = [Mat4::IDENTITY.to_cols_array_2d(); MAX_LOCAL_SHADOW_SLOTS];
        let mut local_slots = [-1_i32; MAX_LOCAL_SHADOW_SLOTS];
        for (i, slot) in self.local_slots.iter().enumerate() {
            local_matrices[i] = slot.shadow_matrix.to_cols_array_2d();
            local_slots[i] = slot.light_index;
        }

        let mut point_pos_radius = [[0.0_f32; 4]; MAX_DYNAMIC_POINT_LIGHTS];
        let mut point_color_intensity = [[0.0_f32; 4]; MAX_DYNAMIC_POINT_LIGHTS];
        let mut point_inverse_square = [0; MAX_DYNAMIC_POINT_LIGHTS];
        for (i, pt) in selected_points.iter().enumerate() {
            point_inverse_square[i] = u32::from(pt.inverse_square);
            point_pos_radius[i] = [pt.position.x, pt.position.y, pt.position.z, pt.radius];
            point_color_intensity[i] = [pt.color.x, pt.color.y, pt.color.z, pt.intensity];
        }

        let mode_f32 = if sun_valid {
            input.quality.mode_f32()
        } else {
            0.0
        };

        self.uniforms = ShadowSystemUniforms {
            sun_cascade_matrices: std::array::from_fn(|c| {
                self.cascades[c].shadow_matrix.to_cols_array_2d()
            }),
            sun_cascade_params: std::array::from_fn(|c| {
                let cascade = &self.cascades[c];
                [
                    cascade.texel_world,
                    cascade.texel_world / cascade.depth_range.max(1.0),
                    cascade.size as f32 / SUN_CASCADE_0_SIZE as f32,
                    cascade.size as f32,
                ]
            }),
            sun_dir_bias: [sun_dir.x, sun_dir.y, sun_dir.z, CSM_RECEIVER_BIAS],
            sun_right_mode: [right.x, right.y, right.z, mode_f32],
            sun_up_local_count: [up.x, up.y, up.z, self.active_local_count as f32],
            sun_view_depth,
            sun_crossfade_counts: [
                SUN_CASCADE_CROSSFADE,
                active_cascades as f32,
                selected_points.len() as f32,
                f32::from(input.has_lm_shadows),
            ],
            sun_cascade_splits: cascade_distances,
            local_matrices,
            local_tiles: LOCAL_ATLAS_TILES,
            local_slots,
            omni: self.omni_uniforms(),
            local_atlas_params: [
                1.0 / LOCAL_SHADOW_ATLAS_SIZE as f32,
                LOCAL_SHADOW_ATLAS_SIZE as f32,
                0.0,
                0.0,
            ],
            point_pos_radius,
            point_color_intensity,
            point_inverse_square,
            viewmodel_sun_matrix: viewmodel_sun_matrix.to_cols_array_2d(),
            viewmodel_sun_tile,
        };
        queue.write_buffer(
            &self.sample_uniform_buf,
            0,
            bytemuck::bytes_of(&self.uniforms),
        );

        ShadowFrameReport {
            sun_enabled: sun_valid,
            active_cascades,
            static_redraw_needed,
            local_shadow_count: self.active_local_count,
            local_light_indices: local_slots,
            omni_shadow_count: self.active_omni_count,
            omni_light_indices: self.omni_light_indices(),
            point_light_count: selected_points.len(),
        }
    }

    /// Renders active sun cascades using the static-world depth cache plus dynamic props,
    /// volumetric smoke and skinned actors. Lightmapped maps also cache the two nearest world cascades.
    #[allow(clippy::too_many_arguments)]
    pub fn render_sun_cascades(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        static_batches: &[GpuBatch],
        near_static_batches: &[GpuBatch],
        dynamic_props: &[GpuDynamicProp],
        actors: Option<ShadowActorRenderList<'_>>,
        viewmodel: Option<ShadowActorRenderList<'_>>,
        smoke: Option<&crate::smoke_gpu::VolumetricSmokeSystem>,
    ) {
        if !self.sun_enabled || self.active_sun_cascades == 0 {
            return;
        }
        let has_dynamic_props = dynamic_props
            .iter()
            .any(|p| p.visible && !p.batches.is_empty());
        let has_actors = actors.is_some_and(|a| !a.draws.is_empty());
        let smoke = smoke.and_then(|s| s.sun_caster());
        let viewmodel =
            viewmodel.filter(|v| self.uniforms.viewmodel_sun_tile[1] > 0.0 && !v.draws.is_empty());

        for c in 0..self.active_sun_cascades {
            let viewmodel = viewmodel.filter(|_| c == VIEWMODEL_SUN_LAYER);
            let has_dynamic =
                has_dynamic_props || has_actors || viewmodel.is_some() || smoke.is_some();
            let size = self.cascades[c].size;
            let redraw_static = self.cascades[c].needs_static_redraw;
            let dynamic_cleared = self.cascades[c].dynamic_cleared;

            if !redraw_static && !has_dynamic && dynamic_cleared {
                continue;
            }

            // 1. Redraw static-world depth cache only when invalidated.
            if redraw_static {
                self.render_static_sun_depth(encoder, c, c, static_batches);
                if c < BAKED_SHADOW_CASCADES {
                    self.render_static_sun_depth(
                        encoder,
                        c,
                        NEAR_STATIC_LAYER + c,
                        near_static_batches,
                    );
                }
                self.cascades[c].static_valid = true;
                self.cascades[c].needs_static_redraw = false;
            }

            // 2. Dynamic props and skinned actors own a separate layer that shading
            //    combines with the static cache, so the static depth is never copied.
            //    The layer is cleared once more after the last dynamic caster leaves.
            if has_dynamic || !dynamic_cleared {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("shadow-sun-dynamic-cascade"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.sun_depth_layer_views[c],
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
                if let Some((scene, count)) = smoke {
                    pass.set_pipeline(&self.smoke_pipeline);
                    pass.set_bind_group(0, scene, &[]);
                    pass.set_bind_group(1, &self.sun_pass_bgs[c], &[]);
                    pass.draw(0..4, 0..count);
                }
                // Never mix the eye-space rig into world or local-light depth.
                if let Some(viewmodel) = viewmodel {
                    let origin = VIEWMODEL_SUN_ORIGIN;
                    let edge = VIEWMODEL_SUN_SIZE;
                    pass.set_viewport(
                        origin as f32,
                        origin as f32,
                        edge as f32,
                        edge as f32,
                        0.0,
                        1.0,
                    );
                    pass.set_scissor_rect(origin, origin, edge, edge);
                    draw_actor_shadow_list(
                        &mut pass,
                        &self.actor_cutout_pipeline,
                        &self.viewmodel_sun_bg,
                        viewmodel,
                    );
                }
            }
            self.cascades[c].dynamic_cleared = !has_dynamic;
        }
    }

    fn render_static_sun_depth(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        cascade: usize,
        layer: usize,
        batches: &[GpuBatch],
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("shadow-sun-static-cascade"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.static_sun_depth_layer_views[layer],
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        // Thin static casters need the full layer even where the dynamic
        // cascade uses a smaller viewport on the same projection.
        let size = if layer >= NEAR_STATIC_LAYER {
            SUN_CASCADE_0_SIZE
        } else {
            self.cascades[cascade].size
        };
        pass.set_viewport(0.0, 0.0, size as f32, size as f32, 0.0, 1.0);
        pass.set_scissor_rect(0, 0, size, size);
        draw_map_shadow_batches(
            &mut pass,
            &self.map_opaque_pipeline,
            &self.map_cutout_pipeline,
            &self.sun_pass_bgs[cascade],
            batches,
        );
    }
}
