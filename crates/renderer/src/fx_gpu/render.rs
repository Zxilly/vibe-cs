use glam::{Mat4, Quat, Vec3};

use super::{
    CombatFxSystem,
    geometry::{c4_led_blink_pulse, smoothstep},
    pipeline::{FxFrameUniforms, FxMeshInstance, FxSpriteVertex},
    sprite_sheet::{
        append_barrel_aligned_quad, append_billboard_quad, append_oriented_quad,
        append_tapered_ribbon_quad,
    },
    types::{
        DrawBatch, FxRenderParams, GrenadeKind, MAX_MESH_INSTANCES, MAX_SPRITE_QUADS, SHEET_COUNT,
        SheetId, StaticMeshGpu,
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

        // Alpha-blended particles first, then additive particles/ribbons/C4 LED.
        for &additive in &[false, true] {
            for sheet_idx in 0..SHEET_COUNT {
                let idx_start = self.cpu_sprite_indices.len() as u32;
                for p in &self.particles {
                    if p.additive != additive || (p.sheet as usize) != sheet_idx {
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
                    let extra = if (p.mode - 3.0).abs() < 0.1 {
                        0.15 + 0.72 * t
                    } else {
                        0.0
                    };
                    let vp = [p.soft_depth, p.mode, p.lit_factor, extra];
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

                // Append bullet tracers, grenade ribbon trails & C4 LED/cookie in their additive sheets.
                if additive && sheet_idx == SheetId::Tracer as usize {
                    self.append_tracer_quads(params.eye_pos);
                }
                if additive && sheet_idx == SheetId::Procedural as usize {
                    self.append_ribbon_quads(params.eye_pos);
                }
                if additive && sheet_idx == SheetId::C4Led as usize {
                    self.append_c4_led_quad(params.camera_right, params.camera_up);
                }
                if additive && sheet_idx == SheetId::C4Cookie as usize {
                    self.append_c4_cookie_quad();
                }

                let idx_count = self.cpu_sprite_indices.len() as u32 - idx_start;
                if idx_count > 0 {
                    self.draw_batches.push(DrawBatch {
                        sheet_idx,
                        additive,
                        index_start: idx_start,
                        index_count: idx_count,
                    });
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

        // 2) Pack instanced 3D mesh transforms (casings, mags, flying grenades, debris).
        self.casing_instances.clear();
        self.mag_instances.clear();
        self.grenade_instances.clear();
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

        for g in &self.flying_grenades {
            let spin = Quat::from_euler(
                glam::EulerRot::XYZ,
                g.age_sec * 9.5,
                g.age_sec * 6.2,
                g.age_sec * 4.1,
            );
            let mat = Mat4::from_scale_rotation_translation(Vec3::ONE, spin, g.position_world);
            self.grenade_instances.push(FxMeshInstance {
                model: mat.to_cols_array_2d(),
                color: g.kind.mesh_color(),
                material: [0.55, 0.38, 0.05, 0.0],
            });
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
            self.casing_instances.len()
                + self.mag_instances.len()
                + self.grenade_instances.len()
                + self.debris_instances.len(),
        );
        all_instances.extend_from_slice(&self.casing_instances);
        all_instances.extend_from_slice(&self.mag_instances);
        all_instances.extend_from_slice(&self.grenade_instances);
        all_instances.extend_from_slice(&self.debris_instances);
        all_instances.truncate(MAX_MESH_INSTANCES);

        if !all_instances.is_empty() {
            queue.write_buffer(&self.instance_buf, 0, bytemuck::cast_slice(&all_instances));
        }
    }

    fn append_ribbon_quads(&mut self, eye_pos: Vec3) {
        for ribbon in self.ribbons.values() {
            let n = ribbon.points.len();
            if n < 2 {
                continue;
            }
            let base_rgb = match ribbon.kind {
                GrenadeKind::Molotov | GrenadeKind::Incendiary => [2.2, 0.68, 0.14],
                _ if ribbon.team_ct => [0.42, 0.78, 1.35],
                _ => [1.35, 0.86, 0.36],
            };
            for i in 0..(n - 1) {
                if self.cpu_sprite_indices.len() / 6 >= MAX_SPRITE_QUADS {
                    break;
                }
                let p0 = ribbon.points[i].0;
                let p1 = ribbon.points[i + 1].0;
                let seg = p1 - p0;
                if seg.length_squared() < 1e-3 {
                    continue;
                }
                let mid = (p0 + p1) * 0.5;
                let to_cam = (eye_pos - mid).normalize_or_zero();
                let side = seg.cross(to_cam).normalize_or_zero();
                if side.length_squared() < 0.25 {
                    continue;
                }
                let t0 = i as f32 / (n - 1) as f32;
                let t1 = (i + 1) as f32 / (n - 1) as f32;
                let w0 = 0.8 + 2.4 * t0;
                let w1 = 0.8 + 2.4 * t1;
                let a0 = t0 * 0.52;
                let a1 = t1 * 0.52;

                let base = self.cpu_sprite_verts.len() as u32;
                let params = [0.0, 2.0, 0.0, 0.0];
                let c0 = [base_rgb[0], base_rgb[1], base_rgb[2], a0];
                let c1 = [base_rgb[0], base_rgb[1], base_rgb[2], a1];
                self.cpu_sprite_verts.push(FxSpriteVertex {
                    pos: (p0 - side * w0).to_array(),
                    uv: [t0, 0.0],
                    color: c0,
                    params,
                });
                self.cpu_sprite_verts.push(FxSpriteVertex {
                    pos: (p0 + side * w0).to_array(),
                    uv: [t0, 1.0],
                    color: c0,
                    params,
                });
                self.cpu_sprite_verts.push(FxSpriteVertex {
                    pos: (p1 + side * w1).to_array(),
                    uv: [t1, 1.0],
                    color: c1,
                    params,
                });
                self.cpu_sprite_verts.push(FxSpriteVertex {
                    pos: (p1 - side * w1).to_array(),
                    uv: [t1, 0.0],
                    color: c1,
                    params,
                });
                self.cpu_sprite_indices
                    .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            }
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
        let mesh_groups: [(&StaticMeshGpu, usize); 4] = [
            (&self.casing_mesh, self.casing_instances.len()),
            (&self.mag_mesh, self.mag_instances.len()),
            (&self.grenade_mesh, self.grenade_instances.len()),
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
        if !self.draw_batches.is_empty() {
            pass.set_vertex_buffer(0, self.sprite_vb.slice(..));
            pass.set_index_buffer(self.sprite_ib.slice(..), wgpu::IndexFormat::Uint32);
            for batch in &self.draw_batches {
                if batch.additive {
                    pass.set_pipeline(&self.pipelines.sprite_additive);
                } else {
                    pass.set_pipeline(&self.pipelines.sprite_alpha);
                }
                pass.set_bind_group(0, frame_bg, &[]);
                pass.set_bind_group(1, &self.sheets[batch.sheet_idx].bind_group, &[]);
                pass.draw_indexed(
                    batch.index_start..(batch.index_start + batch.index_count),
                    0,
                    0..1,
                );
            }
        }
    }
}
