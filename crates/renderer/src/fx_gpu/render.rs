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
        if self.prepared_frame_bg.is_none() || self.prepared_frame_depth.as_ref() != scene_depth_view {
            self.prepared_frame_bg = Some(self.pipelines.create_frame_bind_group(
                device,
                &self.frame_buf,
                scene_depth_view,
            ));
            self.prepared_frame_depth = scene_depth_view.cloned();
        }
        if self.prepared_mesh_frame_bg.is_none() {
            self.prepared_mesh_frame_bg =
                Some(self.pipelines.create_frame_bind_group(device, &self.frame_buf, None));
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
                    for p in &self.particles {
                        if p.pov_overlay != pov_overlay
                            || p.additive != additive
                            || (p.sheet as usize) != sheet_idx
                        {
                            continue;
                        }
                        if self.cpu_sprite_indices.len() / 6 >= MAX_SPRITE_QUADS {
                            break;
                        }
                        let t = (p.age / p.life.max(1e-4)).clamp(0.0, 1.0);
                        let size = p.size_start + (p.size_end - p.size_start) * t;
                        let fade = 1.0 - smoothstep(0.65, 1.0, t);
                        let color = [p.color[0], p.color[1], p.color[2], p.color[3] * fade];
                        let uv = self.sheets[sheet_idx].uv_at_seq(p.seq_seed, t);
                        let vp = [p.soft_depth, p.mode, p.lit_factor, 0.0];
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
                        });
                    }
                }
            }
        }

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
            let fade = 1.0 - smoothstep((b.life - 0.35).max(0.0), b.life, b.age);
            let mat = Mat4::from_scale_rotation_translation(b.scale, b.rot, b.pos);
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
            let fade = 1.0 - smoothstep((d.life - 0.5).max(0.0), d.life, d.age);
            let mat = Mat4::from_scale_rotation_translation(d.scale, d.rot, d.pos);
            self.debris_instances.push(FxMeshInstance {
                model: mat.to_cols_array_2d(),
                color: [d.color[0], d.color[1], d.color[2], d.color[3] * fade],
                material: [d.metalness, d.roughness, 0.0, 0.0],
            });
        }

        let mut all_instances = Vec::with_capacity(
            self.casing_instances.len() + self.mag_instances.len() + self.debris_instances.len(),
        );
        all_instances.extend_from_slice(&self.casing_instances);
        all_instances.extend_from_slice(&self.mag_instances);
        all_instances.extend_from_slice(&self.debris_instances);
        all_instances.truncate(MAX_MESH_INSTANCES);

        if !all_instances.is_empty() {
            queue.write_buffer(&self.instance_buf, 0, bytemuck::cast_slice(&all_instances));
        }
    }

    fn append_c4_led_quad(&mut self, cam_right: Vec3, cam_up: Vec3) {
        let Some(c4) = self.planted_c4 else { return };
        if c4.defused || c4.detonated_age_sec.is_some() {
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

    fn append_c4_cookie_quad(&mut self) {
        let Some(c4) = self.planted_c4 else { return };
        if c4.defused || c4.detonated_age_sec.is_some() {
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
            pass.draw_indexed(batch.index_start..(batch.index_start + batch.index_count), 0, 0..1);
        }
    }

    /// True when POV muzzle flash batches are ready for Pass 4c (after smoke & viewmodel).
    #[must_use]
    pub fn has_pov_overlay(&self) -> bool {
        self.draw_batches.iter().any(|b| b.pov_overlay)
    }

    /// Renders POV muzzle flash sprites over smoke and viewmodel on 1x `resolve_hdr_view` (Pass 4c).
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
            pass.draw_indexed(batch.index_start..(batch.index_start + batch.index_count), 0, 0..1);
        }
    }
}
