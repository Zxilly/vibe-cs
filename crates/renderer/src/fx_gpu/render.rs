use glam::{Mat4, Vec3};

use super::{
    CombatFxSystem,
    geometry::{c4_led_blink_pulse, smoothstep},
    pipeline::{FxFrameUniforms, FxMeshInstance},
    sprite_sheet::{
        append_barrel_aligned_quad, append_billboard_quad, append_oriented_quad,
        append_tapered_ribbon_quad,
    },
    types::{
        DrawBatch, FxRenderParams, MAX_MESH_INSTANCES, MAX_SPRITE_QUADS, SHEET_COUNT, SheetId,
        StaticMeshGpu,
    },
};

/// Seconds over which a dropped magazine shrinks away at the end of its life.
pub(super) const MAG_FADE_WINDOW_SEC: f32 = 0.35;
/// Seconds over which an HE debris chunk shrinks away at the end of its life.
pub(super) const DEBRIS_FADE_WINDOW_SEC: f32 = 0.5;

/// Uniform scale multiplier that dissolves an instanced rigid-body prop over the last `window`
/// seconds of its life. `fs_mesh` writes alpha 1.0 into the `blend: None` opaque mesh pipeline, so
/// an instance-colour alpha fade is discarded and mags/debris would pop out; shrinking the
/// instance hides them smoothly instead. Round-persistent brass (`life = INFINITY`) and
/// non-finite inputs always return 1.0.
#[must_use]
pub(super) fn mesh_fade_scale(life: f32, age: f32, window: f32) -> f32 {
    if !life.is_finite() || !age.is_finite() {
        return 1.0;
    }
    let start = (life - window.max(0.0)).max(0.0);
    (1.0 - smoothstep(start, life, age)).clamp(0.0, 1.0)
}

/// Clamped `(first_instance, count)` ranges for the casing -> mag -> debris instance groups, in
/// the same order and `MAX_MESH_INSTANCES` clamp that `render_opaque_meshes` draws them.
#[must_use]
pub(super) fn mesh_instance_ranges(counts: [usize; 3]) -> [(usize, usize); 3] {
    let mut cursor = 0usize;
    counts.map(|c| {
        let n = c.min(MAX_MESH_INSTANCES - cursor);
        let range = (cursor, n);
        cursor += n;
        range
    })
}

/// True while the CPU sprite index list still has room for another quad in `sprite_vb`/`sprite_ib`.
#[must_use]
pub(super) fn sprite_quad_budget_left(index_len: usize) -> bool {
    index_len / 6 < MAX_SPRITE_QUADS
}

impl CombatFxSystem {
    /// Prepares GPU vertex/index/instance buffers and uniforms for this frame.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        params: &FxRenderParams,
        scene_depth_view: Option<&wgpu::TextureView>,
    ) {
        let u = FxFrameUniforms {
            view_proj: params.view_proj.to_cols_array_2d(),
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
                params.viewport_width as f32,
            ],
            ground_color: [
                params.ground_color.x,
                params.ground_color.y,
                params.ground_color.z,
                params.viewport_height as f32,
            ],
            clip_plane: params.clip_plane,
            fog_grad: self.map_fog[0],
            fog_height: self.map_fog[1],
            fog_color: self.map_fog[2],
            flags: [
                if params.soft_depth_enabled && scene_depth_view.is_some() {
                    1.0
                } else {
                    0.0
                },
                0.0,
                0.0,
                0.0,
            ],
        };
        queue.write_buffer(&self.frame_buf, 0, bytemuck::bytes_of(&u));
        if self.prepared_frame_bg.is_none()
            || self.prepared_frame_depth.as_ref() != scene_depth_view
        {
            self.prepared_frame_bg = Some(self.pipelines.create_frame_bind_group(
                device,
                &self.frame_buf,
                scene_depth_view,
            ));
            self.prepared_frame_depth = scene_depth_view.cloned();
        }
        if self.prepared_mesh_frame_bg.is_none() {
            self.prepared_mesh_frame_bg = Some(self.pipelines.create_frame_bind_group(
                device,
                &self.frame_buf,
                None,
            ));
        }

        // 1) Build sprite/ribbon batches grouped by `(sheet, additive)`.
        self.cpu_sprite_verts.clear();
        self.cpu_sprite_indices.clear();
        self.draw_batches.clear();

        // World pass batches (`pov_overlay = false`), then POV muzzle overlay batches (`pov_overlay = true`).
        for &pov_overlay in &[false, true] {
            for &additive in &[false, true] {
                if pov_overlay && !additive {
                    continue;
                }
                for sheet_idx in 0..SHEET_COUNT {
                    let idx_start = self.cpu_sprite_indices.len() as u32;
                    let mut muzzle_indices = 0;
                    for (i, p) in self
                        .muzzle_flashes
                        .iter()
                        .chain(&self.particles)
                        .enumerate()
                    {
                        if p.age >= p.life
                            || p.pov_overlay != pov_overlay
                            || p.additive != additive
                            || (p.sheet as usize) != sheet_idx
                        {
                            continue;
                        }
                        if !sprite_quad_budget_left(self.cpu_sprite_indices.len()) {
                            break;
                        }
                        let t = (p.age / p.life.max(1e-4)).clamp(0.0, 1.0);
                        let size = p.size_start + (p.size_end - p.size_start) * t;
                        let mut fade = p.fade_out_sec.map_or_else(
                            || 1.0 - smoothstep(0.65, 1.0, t),
                            |duration| ((p.life - p.age) / duration.max(1e-5)).clamp(0., 1.),
                        );
                        if matches!(p.sheet, SheetId::MuzzleSmoke)
                            && let Some([start, end]) =
                                self.profiles.get("muzzleSmoke").and_then(|p| p.fade_size)
                        {
                            // Large near-eye smoke sprites fade by projected size.
                            let clip = params.view_proj * p.pos.extend(1.0);
                            let scale = (params.view_proj * params.camera_up.extend(0.0)).y.abs();
                            fade *= 1.0 - smoothstep(start, end, size * scale / clip.w.max(1e-4));
                        }
                        let color = [p.color[0], p.color[1], p.color[2], p.color[3] * fade];
                        let uv = self.sheets[sheet_idx]
                            .uv_at_seq(p.seq_seed, p.manual_frame.unwrap_or(t));
                        let vp = [p.soft_depth, p.mode, p.lit_factor, p.bloom_ratio];
                        if p.velocity_streak > 0.0 && p.vel.length_squared() > 1.0 {
                            let tail = p.pos - p.vel * p.velocity_streak;
                            append_tapered_ribbon_quad(
                                &mut self.cpu_sprite_verts,
                                &mut self.cpu_sprite_indices,
                                tail,
                                p.pos,
                                params.eye_pos,
                                size,
                                0.22,
                                uv,
                                color,
                                vp,
                            );
                        } else if let Some(barrel_dir) = p.barrel_axis {
                            append_barrel_aligned_quad(
                                &mut self.cpu_sprite_verts,
                                &mut self.cpu_sprite_indices,
                                p.pos,
                                barrel_dir,
                                params.camera_right,
                                params.camera_up,
                                size,
                                uv,
                                color,
                                vp,
                            );
                        } else if p.ground_aligned {
                            append_oriented_quad(
                                &mut self.cpu_sprite_verts,
                                &mut self.cpu_sprite_indices,
                                p.pos,
                                Vec3::X * size,
                                Vec3::Z * size,
                                uv,
                                color,
                                vp,
                            );
                        } else {
                            append_billboard_quad(
                                &mut self.cpu_sprite_verts,
                                &mut self.cpu_sprite_indices,
                                p.pos,
                                params.camera_right,
                                params.camera_up,
                                size,
                                size,
                                p.roll,
                                uv,
                                color,
                                vp,
                            );
                        }
                        if !pov_overlay && i < self.muzzle_flashes.len() && p.bloom_ratio > 0.0 {
                            muzzle_indices = self.cpu_sprite_indices.len() as u32 - idx_start;
                        }
                    }

                    // Append bullet tracers & C4 LED/cookie in their world additive sheets.
                    if !pov_overlay && additive && sheet_idx == SheetId::Tracer as usize {
                        self.append_tracer_quads(params.eye_pos);
                    }
                    if !pov_overlay && additive && sheet_idx == SheetId::C4Led as usize {
                        self.append_c4_led_quad(params.camera_right, params.camera_up);
                    }
                    if !pov_overlay && additive && sheet_idx == SheetId::C4Cookie as usize {
                        self.append_c4_cookie_quad();
                    }

                    let idx_count = self.cpu_sprite_indices.len() as u32 - idx_start;
                    if idx_count > 0 {
                        self.draw_batches.push(DrawBatch {
                            sheet_idx,
                            additive,
                            pov_overlay,
                            index_start: idx_start,
                            index_count: idx_count,
                            muzzle_indices,
                        });
                    }
                }
            }
        }

        self.append_screen_damage(params.viewport_width, params.viewport_height);
        if !self.cpu_sprite_verts.is_empty() {
            queue.write_buffer(
                &self.sprite_vb,
                0,
                bytemuck::cast_slice(&self.cpu_sprite_verts),
            );
            queue.write_buffer(
                &self.sprite_ib,
                0,
                bytemuck::cast_slice(&self.cpu_sprite_indices),
            );
        }

        // 2) Pack instanced 3D mesh transforms (casings, mags, debris; flying grenades use VPK world models).
        self.casing_instances.clear();
        self.mag_instances.clear();
        self.debris_instances.clear();

        for b in &self.casings_and_mags {
            let fade = mesh_fade_scale(b.life, b.age, MAG_FADE_WINDOW_SEC);
            if fade <= 1e-3 {
                continue;
            }
            let mat = Mat4::from_scale_rotation_translation(b.scale * fade, b.rot, b.pos);
            let inst = FxMeshInstance {
                model: mat.to_cols_array_2d(),
                color: [b.color[0], b.color[1], b.color[2], b.color[3] * fade],
                material: [b.metalness, b.roughness, 0.0, 0.0],
            };
            if b.is_mag {
                self.mag_instances.push(inst);
            } else {
                self.casing_instances.push(inst);
            }
        }

        for d in &self.debris_shards {
            let fade = mesh_fade_scale(d.life, d.age, DEBRIS_FADE_WINDOW_SEC);
            if fade <= 1e-3 {
                continue;
            }
            let mat = Mat4::from_scale_rotation_translation(d.scale * fade, d.rot, d.pos);
            self.debris_instances.push(FxMeshInstance {
                model: mat.to_cols_array_2d(),
                color: [d.color[0], d.color[1], d.color[2], d.color[3] * fade],
                material: [d.metalness, d.roughness, 0.0, 0.0],
            });
        }

        // Upload casing -> mag -> debris slices at running offsets (same order & clamp as
        // `render_opaque_meshes`) without a per-frame concatenation allocation.
        let stride = std::mem::size_of::<FxMeshInstance>();
        let groups = [
            &self.casing_instances,
            &self.mag_instances,
            &self.debris_instances,
        ];
        let ranges = mesh_instance_ranges(groups.map(Vec::len));
        for (group, (first, n)) in groups.into_iter().zip(ranges) {
            if n > 0 {
                queue.write_buffer(
                    &self.instance_buf,
                    (first * stride) as u64,
                    bytemuck::cast_slice(&group[..n]),
                );
            }
        }
    }

    pub(super) fn append_c4_led_quad(&mut self, cam_right: Vec3, cam_up: Vec3) {
        let Some(c4) = self.planted_c4 else { return };
        if c4.defused
            || c4.detonated_age_sec.is_some()
            || !sprite_quad_budget_left(self.cpu_sprite_indices.len())
        {
            return;
        }
        let pulse = c4_led_blink_pulse(c4.planted_age_sec, c4.timer_sec.max(5.0));
        if pulse <= 0.01 {
            return;
        }
        let led_pos = c4.position_world + Vec3::new(3.5, 6.2, 1.75);
        append_billboard_quad(
            &mut self.cpu_sprite_verts,
            &mut self.cpu_sprite_indices,
            led_pos,
            cam_right,
            cam_up,
            7.0 * (0.7 + 0.3 * pulse),
            7.0 * (0.7 + 0.3 * pulse),
            0.0,
            [0.0, 0.0, 1.0, 1.0],
            [5.3 * pulse, 0.08 * pulse, 0.02 * pulse, pulse],
            [4.0, 0.0, 0.0, 0.0],
        );
    }

    pub(super) fn append_c4_cookie_quad(&mut self) {
        let Some(c4) = self.planted_c4 else { return };
        if c4.defused
            || c4.detonated_age_sec.is_some()
            || !sprite_quad_budget_left(self.cpu_sprite_indices.len())
        {
            return;
        }
        let pulse = c4_led_blink_pulse(c4.planted_age_sec, c4.timer_sec.max(5.0));
        if pulse <= 0.01 {
            return;
        }
        append_oriented_quad(
            &mut self.cpu_sprite_verts,
            &mut self.cpu_sprite_indices,
            c4.position_world + Vec3::Y * 0.8,
            Vec3::X * 31.0,
            Vec3::Z * 31.0,
            [0.0, 0.0, 1.0, 1.0],
            [1.8 * pulse, 0.04 * pulse, 0.02 * pulse, 0.48 * pulse],
            [0.0, 0.0, 0.0, 0.0],
        );
    }

    /// Depth-writing instanced rigid-body props (casings, mags, flying grenades, debris); drawn
    /// inside the opaque world pass.
    pub fn render_opaque_meshes<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        let Some(frame_bg) = &self.prepared_mesh_frame_bg else {
            return;
        };
        let mut inst_cursor = 0u32;
        let mesh_groups: [(&StaticMeshGpu, usize); 3] = [
            (&self.casing_mesh, self.casing_instances.len()),
            (&self.mag_mesh, self.mag_instances.len()),
            (&self.debris_mesh, self.debris_instances.len()),
        ];
        let any_mesh = mesh_groups.iter().any(|(_, c)| *c > 0);
        if any_mesh {
            pass.set_pipeline(&self.pipelines.mesh_opaque);
            pass.set_bind_group(0, frame_bg, &[]);
            pass.set_vertex_buffer(1, self.instance_buf.slice(..));
            for (mesh, count) in mesh_groups {
                if count == 0 || inst_cursor as usize >= MAX_MESH_INSTANCES {
                    continue;
                }
                let draw_n = (count as u32).min(MAX_MESH_INSTANCES as u32 - inst_cursor);
                pass.set_vertex_buffer(0, mesh.vb.slice(..));
                pass.set_index_buffer(mesh.ib.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..mesh.index_count, 0, inst_cursor..(inst_cursor + draw_n));
                inst_cursor += draw_n;
            }
        }
    }

    /// Soft-depth sprite billboards, ribbons & C4 glow; drawn in the read-only-depth Pass 3.
    pub fn render_translucent<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        let Some(frame_bg) = &self.prepared_frame_bg else {
            return;
        };
        let mut bound = false;
        for batch in self.draw_batches.iter().filter(|b| !b.pov_overlay) {
            if !bound {
                pass.set_vertex_buffer(0, self.sprite_vb.slice(..));
                pass.set_index_buffer(self.sprite_ib.slice(..), wgpu::IndexFormat::Uint32);
                bound = true;
            }
            pass.set_pipeline(if batch.additive {
                &self.pipelines.sprite_additive
            } else {
                &self.pipelines.sprite_alpha
            });
            pass.set_bind_group(0, frame_bg, &[]);
            pass.set_bind_group(1, &self.sheets[batch.sheet_idx].bind_group, &[]);
            pass.draw_indexed(
                batch.index_start..(batch.index_start + batch.index_count),
                0,
                0..1,
            );
        }
    }

    #[must_use]
    pub fn has_world_bloom(&self) -> bool {
        self.draw_batches.iter().any(|b| b.muzzle_indices != 0)
    }

    /// The quarter-resolution target has no depth attachment. Sample the
    /// resolved full-resolution world depth so a wall still hides the flash.
    pub fn render_world_bloom<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        let Some(frame_bg) = &self.prepared_frame_bg else {
            return;
        };
        pass.set_pipeline(&self.pipelines.sprite_world_bloom);
        pass.set_bind_group(0, frame_bg, &[]);
        pass.set_vertex_buffer(0, self.sprite_vb.slice(..));
        pass.set_index_buffer(self.sprite_ib.slice(..), wgpu::IndexFormat::Uint32);
        for batch in self.draw_batches.iter().filter(|b| b.muzzle_indices != 0) {
            pass.set_bind_group(1, &self.sheets[batch.sheet_idx].bind_group, &[]);
            pass.draw_indexed(
                batch.index_start..batch.index_start + batch.muzzle_indices,
                0,
                0..1,
            );
        }
    }

    #[must_use]
    pub fn has_pov_overlay(&self) -> bool {
        self.draw_batches.iter().any(|b| b.pov_overlay)
    }

    /// Renders POV muzzle flash sprites after smoke on 1x `resolve_hdr_view`.
    pub fn render_pov_overlay<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        let Some(frame_bg) = &self.prepared_mesh_frame_bg else {
            return;
        };
        let mut bound = false;
        for batch in self.draw_batches.iter().filter(|b| b.pov_overlay) {
            if !bound {
                pass.set_pipeline(&self.pipelines.sprite_additive_pov);
                pass.set_bind_group(0, frame_bg, &[]);
                pass.set_vertex_buffer(0, self.sprite_vb.slice(..));
                pass.set_index_buffer(self.sprite_ib.slice(..), wgpu::IndexFormat::Uint32);
                bound = true;
            }
            pass.set_bind_group(1, &self.sheets[batch.sheet_idx].bind_group, &[]);
            pass.draw_indexed(
                batch.index_start..(batch.index_start + batch.index_count),
                0,
                0..1,
            );
        }
    }
}
