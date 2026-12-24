use glam::{Mat4, Vec3};
use vibe_cs_source_assets::MuzzleLayer;

use super::{
    CombatFxSystem,
    geometry::{c4_led_blink_pulse, particle_bias, particle_curve, smoothstep},
    muzzle_bloom,
    pipeline::{FxFrameUniforms, FxMeshInstance},
    sprite_sheet::{
        append_barrel_aligned_quad, append_billboard_quad, append_oriented_quad,
        append_tapered_ribbon_quad, fit_sprite_quad, sample_blended_card,
    },
    types::{
        ActiveParticle, DrawBatch, FlashExposure, FxRenderParams, HE_LENS_MODE, HE_LENS_OFFSET,
        MAX_MESH_INSTANCES, MAX_SPRITE_QUADS, SHEET_COUNT, SheetId, StaticMeshGpu, TrailTime,
    },
};

impl ActiveParticle {
    // Sample the visible part of a flash's exposure. The absolute lifetime
    // still clips that exposure on the original shot clock.
    pub(super) fn animation_age(&self) -> f32 {
        let FlashExposure::Locked { step, hold } = self.exposure else {
            return self.age;
        };
        let start = (self.age - step).max(0.);
        f32::midpoint(start, self.age.min(self.life)) - hold.min(start)
    }

    pub(super) fn radius_at(&self, fraction: f32) -> f32 {
        let weight = particle_bias(fraction, self.growth_bias);
        self.size_start + (self.size_end - self.size_start) * weight
    }

    pub(super) fn fade_at(&self, fraction: f32) -> f32 {
        let Some(duration) = self.fade_out_sec else {
            return 1. - smoothstep(0.65, 1., fraction);
        };
        let remaining = self.life - self.age;
        match self.exposure {
            // Detached bursts already advanced to presentation time. Sample
            // C_OP_FadeOut at that same age as size and animation. Integrating
            // a further output frame erases short fades at low frame rates.
            FlashExposure::Detached { .. } => smoothstep(0., duration, remaining),
            FlashExposure::Locked { step, .. } => {
                absolute_fade(remaining, duration, step.min(self.age))
            }
            FlashExposure::Instant => absolute_fade(remaining, duration, 0.),
        }
    }

    pub(super) fn streak_at(&self, age: f32) -> f32 {
        self.muzzle_trail
            .as_ref()
            .map_or(self.velocity_streak, |trail| {
                let [min, max] = trail.time_limits;
                let duration = match &trail.time {
                    TrailTime::Ramp(rate) => self.velocity_streak + age * rate,
                    TrailTime::Curve { knots, scale } => {
                        particle_curve(knots, age / self.life) * scale
                    }
                };
                let weight = if trail.length_fade_in > 0. {
                    (age / trail.length_fade_in).min(1.)
                } else {
                    1.
                };
                (duration * weight).clamp(min, max)
            })
    }
}

// A short VPCF fade can begin and end between two captured frames.
// Average its linear opacity over the first simulation step of this frame.
fn absolute_fade(remaining: f32, duration: f32, exposure: f32) -> f32 {
    let duration = duration.max(1e-5);
    if exposure <= 0. {
        return (remaining / duration).clamp(0., 1.);
    }
    let area = |time: f32| {
        let ramp = time.clamp(0., duration);
        (time - duration).max(0.) + ramp * ramp / (2. * duration)
    };
    ((area(remaining + exposure) - area(remaining)) / exposure).clamp(0., 1.)
}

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
pub(super) fn mesh_instance_ranges(
    counts: impl IntoIterator<Item = usize>,
) -> impl Iterator<Item = (usize, usize)> {
    let mut cursor = 0usize;
    counts.into_iter().map(move |c| {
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
    /// Keep upload and draw ranges identical when more than one weapon ejects brass.
    fn mesh_batches(&self) -> impl Iterator<Item = (&StaticMeshGpu, usize, usize)> {
        let meshes = self
            .casing_meshes
            .iter()
            .chain([&self.mag_mesh, &self.debris_mesh]);
        let ranges = mesh_instance_ranges(meshes.clone().map(|mesh| mesh.instances.len()));
        meshes
            .zip(ranges)
            .filter_map(|(mesh, (first, count))| (count != 0).then_some((mesh, first, count)))
    }

    /// Prepares GPU vertex/index/instance buffers and uniforms for this frame.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        params: &FxRenderParams,
        scene_depth_view: Option<&wgpu::TextureView>,
    ) {
        let uniforms = FxFrameUniforms {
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
        queue.write_buffer(&self.frame_buf, 0, bytemuck::bytes_of(&uniforms));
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
            let mut beams = Vec::new();
            let camera = usize::from(pov_overlay);
            self.muzzle_bloom[camera].clear();
            for &additive in &[false, true] {
                if pov_overlay && !additive {
                    continue;
                }
                for sheet_idx in 0..SHEET_COUNT {
                    let mut normal_ranges = Vec::new();
                    let mut normal_start = None;
                    for p in self
                        .muzzle_flashes
                        .iter()
                        .chain(&self.particles)
                        .chain(&self.sampled_particles)
                    {
                        if p.age < 0.
                            || !p.visible()
                            || p.pov_overlay != pov_overlay
                            || p.additive != additive
                            || (p.sheet as usize) != sheet_idx
                        {
                            continue;
                        }
                        if !sprite_quad_budget_left(self.cpu_sprite_indices.len()) {
                            break;
                        }
                        let age = p.animation_age();
                        let t = (age / p.life.max(1e-4)).clamp(0.0, 1.0);
                        let mut size = p.radius_at(t);
                        if let Some(max_size) =
                            p.muzzle_trail.as_ref().and_then(|trail| trail.max_size)
                        {
                            let clip = params.view_proj * p.pos.extend(1.);
                            let scale = (params.view_proj * params.camera_up.extend(0.)).y.abs();
                            size = size.min(max_size * clip.w.max(0.) / scale);
                        }
                        let mut fade = p.fade_at(t);
                        let mut lens_centre = None;
                        if p.mode == HE_LENS_MODE {
                            // Visibility is sampled at CP0, not at each pixel of the streak.
                            let cp = p.pos - HE_LENS_OFFSET;
                            let clip = params.view_proj * cp.extend(1.);
                            if clip.w <= 0. {
                                continue;
                            }
                            lens_centre = Some([clip.x / clip.w, clip.y / clip.w]);
                            if let Some(curve) = self
                                .profiles
                                .get("heLens")
                                .and_then(|profile| profile.distance_alpha.as_ref())
                            {
                                let [near, far] = curve.input;
                                let [start, end] = curve.output;
                                let distance = params.eye_pos.distance(cp);
                                let fraction = ((distance - near) / (far - near)).clamp(0., 1.);
                                fade *=
                                    particle_curve(&curve.curve, start + (end - start) * fraction);
                            }
                        }
                        if let Some([start, end]) = p.fade_size {
                            // Large near-eye smoke sprites fade by projected size.
                            let clip = params.view_proj * p.pos.extend(1.0);
                            let scale = (params.view_proj * params.camera_up.extend(0.0)).y.abs();
                            fade *= 1.0 - smoothstep(start, end, size * scale / clip.w.max(1e-4));
                        }
                        let color = [p.color[0], p.color[1], p.color[2], p.color[3] * fade];
                        let frame = p.manual_frame.map_or_else(
                            || particle_bias(t, p.frame_bias),
                            |[start, rate]| (start + age * rate).clamp(0., 1.),
                        );
                        let fit_card = p.muzzle_layer.is_some()
                            || p.ribbon_tail.is_some()
                            || matches!(p.sheet, SheetId::BloodTop | SheetId::BloodCore)
                            || p.sheet == SheetId::MuzzleAlternate
                                && p.mode == super::blood::BLOOD_MIST_MODE
                            || p.sheet == SheetId::MuzzleBeam
                            || p.sheet == SheetId::MuzzleFire && p.manual_frame.is_some();
                        let card = self.sheets[sheet_idx].sample_card(p.seq_seed, frame, fit_card);
                        let uv = card.frame.cropped;
                        // SHEET point crops are timed, fully transparent frames.
                        if fit_card && uv[0] >= uv[2] {
                            continue;
                        }
                        let first_vertex = self.cpu_sprite_verts.len();
                        let first_index = self.cpu_sprite_indices.len() as u32;
                        let extra = if p.sheet == SheetId::BloodTop || p.ribbon_tail.is_some() {
                            p.source_alpha_zero
                        } else {
                            p.bloom_ratio
                        };
                        // Negative depth marks a first-person sprite. Its full-size
                        // colour is drawn before the gun, its bloom after the gun.
                        let depth = if pov_overlay { -1. } else { p.soft_depth };
                        let vp = match p.muzzle_layer {
                            Some(MuzzleLayer::Ring(blend)) => [depth, 6., blend, extra],
                            Some(MuzzleLayer::BloomSteam(blend)) => [depth, 7., blend, extra],
                            None => [depth, p.mode, p.lit_factor, extra],
                        };
                        let streak = p.streak_at(age);
                        if p.muzzle_trail.is_some() && streak <= 0. {
                            continue;
                        }
                        let mut trail_taper = None;
                        if let Some(tail) = p.ribbon_tail {
                            append_tapered_ribbon_quad(
                                &mut self.cpu_sprite_verts,
                                &mut self.cpu_sprite_indices,
                                tail,
                                p.pos,
                                params.eye_pos,
                                size,
                                1.,
                                uv,
                                [color, color],
                                vp,
                            );
                        } else if streak > 0.0 && p.vel.length_squared() > 1.0 {
                            let tail = p.pos - p.vel * streak;
                            let (taper, tail_color, uv) = match &p.muzzle_trail {
                                // Both wispy_steam_set and spark.vtex reverse V for trails.
                                Some(trail) => {
                                    if matches!(p.sheet, SheetId::MuzzleBeam | SheetId::Tracer) {
                                        trail_taper = Some(trail.radius_taper);
                                    }
                                    if let Some(layers) = &trail.bloom_layers {
                                        beams.push(muzzle_bloom::Beam {
                                            tail,
                                            head: p.pos,
                                            width: size,
                                            alpha: color[3],
                                            soft_depth: depth,
                                            card: card.clone(),
                                            seq_seed: p.seq_seed,
                                            frame,
                                            layers: layers.clone(),
                                        });
                                    }
                                    let [red, green, blue] = trail.tail_color;
                                    (
                                        trail.radius_taper,
                                        [red, green, blue, color[3]],
                                        [uv[0], uv[3], uv[2], uv[1]],
                                    )
                                }
                                None => (0.22, color, uv),
                            };
                            append_tapered_ribbon_quad(
                                &mut self.cpu_sprite_verts,
                                &mut self.cpu_sprite_indices,
                                tail,
                                p.pos,
                                params.eye_pos,
                                size,
                                taper,
                                uv,
                                [tail_color, color],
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
                                p.pos - p.vel * (p.age - age),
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
                        if let Some(centre) = lens_centre {
                            for v in &mut self.cpu_sprite_verts[first_vertex..] {
                                v.card_uv = centre;
                            }
                        }
                        if (fit_card || trail_taper.is_some())
                            && let Some(quad) =
                                self.cpu_sprite_verts[first_vertex..].first_chunk_mut()
                        {
                            fit_sprite_quad(quad, &card, trail_taper);
                            if card.weight > 0.
                                && let Some(scale) = p.motion_scale
                            {
                                self.sheets[sheet_idx].apply_motion(quad, p.seq_seed, frame, scale);
                            }
                            if let Some(MuzzleLayer::BloomSteam(_)) = p.muzzle_layer
                                && let Some(steam) = &self.pipelines.steam_sequence
                            {
                                muzzle_bloom::place_steam(quad, &sample_blended_card(steam, frame));
                            }
                        }
                        if p.bloom_ratio > 0. {
                            muzzle_bloom::record(
                                &mut self.muzzle_bloom[camera],
                                p.sheet,
                                first_index..self.cpu_sprite_indices.len() as u32,
                                p.bloom_lighten,
                            );
                        }
                        if p.bloom_only {
                            if let Some(start) = normal_start.take() {
                                normal_ranges.push(start..first_index);
                            }
                        } else if normal_start.is_none() {
                            normal_start = Some(first_index);
                        }
                    }

                    if let Some(start) = normal_start {
                        normal_ranges.push(start..self.cpu_sprite_indices.len() as u32);
                    }

                    if !pov_overlay && additive && sheet_idx == SheetId::C4Led as usize {
                        self.append_c4_led_quad(params.camera_right, params.camera_up);
                    }
                    if !pov_overlay && additive && sheet_idx == SheetId::C4Cookie as usize {
                        self.append_c4_cookie_quad();
                    }

                    for range in normal_ranges {
                        if range.is_empty() {
                            continue;
                        }
                        self.draw_batches.push(DrawBatch {
                            sheet_idx,
                            additive,
                            pov_overlay,
                            index_start: range.start,
                            index_count: range.end - range.start,
                        });
                    }
                }
            }
            muzzle_bloom::append_beams(
                &mut self.muzzle_bloom[camera],
                &beams,
                pov_overlay,
                &self.sheets[SheetId::MuzzleFlame as usize],
                params.eye_pos,
                &mut self.cpu_sprite_verts,
                &mut self.cpu_sprite_indices,
            );
        }

        // Shared sheets also carry impact and muzzle sparks. Keep the actual
        // bullets together so smoke can defer only the flying trails and ropes.
        let tracer_start = self.draw_batches.len();
        self.append_tracer_quads(params.eye_pos);
        self.tracer_batches = tracer_start..self.draw_batches.len();
        self.append_screen_damage();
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
        for mesh in self
            .casing_meshes
            .iter_mut()
            .chain([&mut self.mag_mesh, &mut self.debris_mesh])
        {
            mesh.instances.clear();
        }

        for b in &self.casings_and_mags {
            let fade = mesh_fade_scale(b.life, b.age, MAG_FADE_WINDOW_SEC);
            if fade <= 1e-3 {
                continue;
            }
            let mat =
                Mat4::from_scale_rotation_translation(b.scale * fade, b.model_rotation(), b.pos);
            let mesh = match b.casing {
                Some(casing) => &mut self.casing_meshes[casing.model],
                None => &mut self.mag_mesh,
            };
            mesh.instances.push(FxMeshInstance {
                model: mat.to_cols_array_2d(),
                color: [b.color[0], b.color[1], b.color[2], b.color[3] * fade],
                material: [
                    b.metalness,
                    b.roughness,
                    0.0,
                    if mesh.material.is_some() { 1. } else { 0. },
                ],
            });
        }

        for d in &self.debris_shards {
            let fade = mesh_fade_scale(d.life, d.age, DEBRIS_FADE_WINDOW_SEC);
            if fade <= 1e-3 {
                continue;
            }
            let mat = Mat4::from_scale_rotation_translation(d.scale * fade, d.rot, d.pos);
            self.debris_mesh.instances.push(FxMeshInstance {
                model: mat.to_cols_array_2d(),
                color: [d.color[0], d.color[1], d.color[2], d.color[3] * fade],
                material: [d.metalness, d.roughness, 0.0, 0.0],
            });
        }

        // Upload casing -> mag -> debris slices at running offsets (same order & clamp as
        // `render_opaque_meshes`) without a per-frame concatenation allocation.
        let stride = std::mem::size_of::<FxMeshInstance>();
        for (mesh, first, count) in self.mesh_batches() {
            queue.write_buffer(
                &self.instance_buf,
                (first * stride) as u64,
                bytemuck::cast_slice(&mesh.instances[..count]),
            );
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
    pub fn render_opaque_meshes<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        map_lighting: &'a wgpu::BindGroup,
        shadows: &'a wgpu::BindGroup,
    ) {
        let Some(frame_bg) = &self.prepared_mesh_frame_bg else {
            return;
        };
        let mut batches = self.mesh_batches().peekable();
        if batches.peek().is_some() {
            pass.set_pipeline(&self.pipelines.mesh_opaque);
            pass.set_bind_group(0, frame_bg, &[]);
            pass.set_bind_group(1, map_lighting, &[]);
            pass.set_bind_group(3, shadows, &[]);
            pass.set_vertex_buffer(1, self.instance_buf.slice(..));
            for (mesh, first, count) in batches {
                let material = mesh
                    .material
                    .as_ref()
                    .map_or(&self.pipelines.untextured_mesh, |(bg, _)| bg);
                pass.set_bind_group(2, material, &[]);
                pass.set_vertex_buffer(0, mesh.vb.slice(..));
                pass.set_index_buffer(mesh.ib.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..mesh.index_count, 0, first as u32..(first + count) as u32);
            }
        }
    }

    /// Soft-depth sprite billboards, ribbons & C4 glow; drawn in the read-only-depth Pass 3.
    pub fn render_translucent<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, defer_tracers: bool) {
        let Some(frame_bg) = &self.prepared_frame_bg else {
            return;
        };
        let mut bound = false;
        let batches = if defer_tracers {
            &self.draw_batches[..self.tracer_batches.start]
        } else {
            &self.draw_batches
        };
        for (index, batch) in batches.iter().enumerate().filter(|(_, b)| !b.pov_overlay) {
            if !bound {
                pass.set_vertex_buffer(0, self.sprite_vb.slice(..));
                pass.set_index_buffer(self.sprite_ib.slice(..), wgpu::IndexFormat::Uint32);
                bound = true;
            }
            pass.set_pipeline(if batch.additive {
                &self.pipelines.sprite_additive
            } else if self.tracer_batches.contains(&index) {
                &self.pipelines.tracer_blend_add
            } else {
                &self.pipelines.sprite_alpha
            });
            pass.set_bind_group(0, frame_bg, &[]);
            pass.set_bind_group(1, &self.sheets[batch.sheet_idx].bind_group, &[]);
            pass.draw_indexed(
                batch.index_start..batch.index_start + batch.index_count,
                0,
                0..1,
            );
        }
    }

    pub(crate) fn has_tracers(&self) -> bool {
        !self.tracer_batches.is_empty()
    }

    pub(crate) fn render_smoke_tracers(
        &mut self,
        device: &wgpu::Device,
        pass: &mut wgpu::RenderPass<'_>,
        moments: &wgpu::TextureView,
    ) {
        if self
            .tracer_smoke_bg
            .as_ref()
            .is_none_or(|(view, _)| view != moments)
        {
            let bg = super::sprite_sheet::create_sheet_bind_group(
                device,
                &self.pipelines.tracer_smoke_bgl,
                [moments],
                "fx-tracer-smoke-bg",
            );
            self.tracer_smoke_bg = Some((moments.clone(), bg));
        }
        let (_, smoke) = self
            .tracer_smoke_bg
            .as_ref()
            .expect("prepared smoke moments");
        // As in the world pass, rope fragments soften against the resolved
        // read-only depth. The mesh binding has a zero-depth placeholder.
        let frame = self.prepared_frame_bg.as_ref().expect("prepared frame");
        pass.set_vertex_buffer(0, self.sprite_vb.slice(..));
        pass.set_index_buffer(self.sprite_ib.slice(..), wgpu::IndexFormat::Uint32);
        for batch in &self.draw_batches[self.tracer_batches.clone()] {
            pass.set_pipeline(if batch.additive {
                &self.pipelines.tracer_smoke
            } else {
                &self.pipelines.tracer_smoke_alpha
            });
            pass.set_bind_group(0, frame, &[]);
            pass.set_bind_group(1, &self.sheets[batch.sheet_idx].bind_group, &[]);
            pass.set_bind_group(2, smoke, &[]);
            pass.draw_indexed(
                batch.index_start..batch.index_start + batch.index_count,
                0,
                0..1,
            );
        }
    }

    #[must_use]
    pub fn has_world_bloom(&self) -> bool {
        !self.muzzle_bloom[0].is_empty()
    }

    /// In the quarter-resolution pass, world and POV particles sample the
    /// resolved depth of their own camera before the bloom pyramid blurs them.
    pub(crate) fn render_muzzle_bloom(
        &mut self,
        device: &wgpu::Device,
        pass: &mut wgpu::RenderPass<'_>,
        pov_depth: Option<&wgpu::TextureView>,
    ) {
        let Some(frame_bg) = &self.prepared_frame_bg else {
            return;
        };
        if let Some(depth) = pov_depth
            && self
                .pov_bloom_bg
                .as_ref()
                .is_none_or(|(view, _)| view != depth)
        {
            let bg = self
                .pipelines
                .create_frame_bind_group(device, &self.frame_buf, Some(depth));
            self.pov_bloom_bg = Some((depth.clone(), bg));
        }
        let pov = pov_depth.and(self.pov_bloom_bg.as_ref()).map(|(_, bg)| bg);
        let frames = std::iter::once(frame_bg).chain(pov).enumerate();
        pass.set_vertex_buffer(0, self.sprite_vb.slice(..));
        pass.set_index_buffer(self.sprite_ib.slice(..), wgpu::IndexFormat::Uint32);
        for (camera, bg) in frames {
            let batches = &self.muzzle_bloom[camera];
            if batches.is_empty() {
                continue;
            }
            pass.set_bind_group(0, bg, &[]);
            for group in batches.chunk_by(|a, b| a.lighten == b.lighten) {
                pass.set_pipeline(if group[0].lighten {
                    &self.pipelines.sprite_lighten_bloom
                } else {
                    &self.pipelines.sprite_world_bloom
                });
                for batch in group {
                    pass.set_bind_group(1, &self.sheets[batch.sheet as usize].bind_group, &[]);
                    pass.draw_indexed(batch.indices.clone(), 0, 0..1);
                }
            }
        }
    }

    #[must_use]
    pub fn has_pov_overlay(&self) -> bool {
        self.draw_batches.iter().any(|b| b.pov_overlay)
    }

    /// Renders POV muzzle flash sprites after smoke on 1x `resolve_hdr_view`.
    pub fn render_pov_overlay(&self, pass: &mut wgpu::RenderPass<'_>) {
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

#[test]
fn capture_integrates_the_locked_muzzle_fade_and_preserves_instant_samples() {
    assert!((absolute_fade(0.005, 0.01, 0.) - 0.5).abs() < 1e-6);
    // The frame contains 10 ms at full strength, a 10 ms linear fade, and 10 ms of darkness.
    assert!((absolute_fade(-0.01, 0.01, 0.03) - 0.5).abs() < 1e-6);
    assert_eq!(absolute_fade(-0.04, 0.01, 0.03), 0.);
}
