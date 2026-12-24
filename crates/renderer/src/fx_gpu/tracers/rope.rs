//! The SMG, scoped assault rifle and machine gun graphs use a fixed path
//! with scrolling art. Both colour and bloom share the same geometry and UVs.

use glam::{Vec2, Vec3};
use vibe_cs_source_assets::{ParticleProfile, ParticleRope};

use super::{
    TracerInput, append_tapered_ribbon_quad, fraction, hash01, range_sample, sprite_color,
    tracer_alpha,
};
use crate::fx_gpu::{
    geometry::particle_curve, pipeline::FxSpriteVertex, render::sprite_quad_budget_left,
};

// Rope V is in world units. Place an unatlased layer about the centre of
// the card, then let its own sampler clamp (tracer) or tile (distortion).
fn place(value: f32, scale: f32, offset: f32) -> f32 {
    (value - 0.5) / scale + (0.5 + offset).rem_euclid(1.)
}

fn lifetime(rope: &ParticleRope, length: f32) -> (f32, f32) {
    let cp2 = (length / rope.life_distance).min(1.) * rope.max_life;
    let cp5 = rope.min_scale + (1. - rope.min_scale) * (length / rope.scale_distance).min(1.);
    (cp2 * cp5, cp5)
}

fn colors(profile: &ParticleProfile, time: f32, bloom_tint: Vec3) -> (Vec3, Vec3) {
    let initial = Vec3::from_array(profile.color.map_or([255.; 3], |r| r[0]));
    let target = profile.color_fade.map_or(initial, Vec3::from_array);
    // ColorInterpolate has a reversed window on all three rope graphs.
    let t = fraction(time, profile.color_fade_window.unwrap_or([0., 1.]));
    let raw = initial.lerp(target, t * t * (3. - 2. * t));
    // Each draw quantizes only after applying its own renderer tint.
    let main = sprite_color(raw);
    let bloom = sprite_color(raw * (bloom_tint / 255.));
    (
        main * profile.overbright.unwrap_or(1.),
        bloom / main.max(Vec3::splat(f32::MIN_POSITIVE)),
    )
}

/// The shader interpolates position and radius with a clamped Catmull-Rom
/// spline. Texture distance and color use the linear segment parameter.
fn spline([prev, start, end, next]: [Vec2; 4], t: f32) -> Vec2 {
    let u = 1. - t;
    start.lerp(end, t * t * (3. - 2. * t)) + ((end - prev) * u - (next - start) * t) * (0.5 * t * u)
}

pub(super) fn append(
    shot: &TracerInput,
    profile: &ParticleProfile,
    exposure: f32,
    eye: Vec3,
    verts: &mut Vec<FxSpriteVertex>,
    indices: &mut Vec<u32>,
) {
    let Some(rope) = profile.rope.as_deref() else {
        return;
    };
    let path = shot.end_world - shot.start_world;
    let length = path.length();
    let (life, cp5) = lifetime(rope, length);
    let age = shot.exposure_start(exposure) + exposure;
    if age >= life || shot.reached_body(-rope.scroll_rate) {
        return;
    }
    let seed = shot.seed();
    let time = age / life;
    let steps = rope.nodes - 1;
    let node = |index: u32| {
        let t = index as f32 / steps as f32;
        let r = match &profile.radius_curve {
            Some(knots) => particle_curve(knots, t),
            None => profile.radius.map_or(1., |r| r[0]),
        };
        Vec2::new(t, r * profile.radius_scale.unwrap_or(1.))
    };
    let (color, bloom) = colors(profile, time, Vec3::from_array(rope.bloom_tint));
    let bloom_gb = [bloom.y, bloom.z].map(|c| (c * f32::from(u16::MAX)).round() as u16);
    // PF_TYPE_PARTICLE_NUMBER remaps the integer node index over [0, 1].
    // Only node zero has reduced alpha. All later nodes clamp to the end.
    let [first_alpha, alpha] = rope.node_alpha.map(tracer_alpha);
    let [su, sv] = rope.texture_scale;
    let [du, dv] = rope.texture_offset;
    let scroll = rope.offset + rope.scroll_rate * age;
    let v = |t| (length * t + scroll) / rope.world_size;
    let [min, max] = rope.distortion_bounds;
    let strength = particle_curve(&rope.distortion, age).clamp(min, max);
    let extra_v = cp5 * particle_curve(&rope.noise_v, time);
    let shift = [hash01(seed ^ 0x11), hash01(seed ^ 0x13)];
    // Node radius follows PF_TYPE_PARTICLE_NUMBER_NORMALIZED on AUG and
    // machine guns. The six SMG particles all carry the same literal radius.
    for i in 0..steps {
        let points = [i.saturating_sub(1), i, i + 1, (i + 2).min(steps)].map(node);
        // The distortion layer uses the starting particle's shader data.
        let extra_u = range_sample(Some(rope.noise_u), [1.; 2], seed ^ i);
        let [sx, sy] = rope.noise_scale;
        let [dx, dy] = rope.noise_offset;
        let a0 = if i == 0 { first_alpha } else { alpha };
        let mut tail = points[1];
        let mut t0 = tail.x;
        let mut tail_alpha = a0;
        for part in 1..=rope.subdivisions {
            if !sprite_quad_budget_left(indices.len()) {
                return;
            }
            // The signed byte strip encodes its middle pair at -1/127.
            let u = (part * 127 / rope.subdivisions) as f32 / 127.;
            let t1 = (i as f32 + u) / steps as f32;
            let head = spline(points, u);
            let head_alpha = a0 + (alpha - a0) * u;
            let first = verts.len();
            append_tapered_ribbon_quad(
                verts,
                indices,
                shot.start_world + path * tail.x,
                shot.start_world + path * head.x,
                eye,
                head.y,
                tail.y / head.y,
                [
                    place(1., su, du),
                    place(v(t1), sv, dv),
                    place(0., su, du),
                    place(v(t0), sv, dv),
                ],
                [tail_alpha, head_alpha].map(|a| color.extend(a).to_array()),
                [1., 9., strength, bloom.x],
            );
            for (vertex, [x, t, radius]) in verts[first..].iter_mut().zip([
                [1., t0, tail.y],
                [0., t0, tail.y],
                [0., t1, head.y],
                [1., t1, head.y],
            ]) {
                vertex.params[0] = radius;
                vertex.frame_blend = bloom_gb;
                vertex.card_uv = [
                    place(x, sx, dx * extra_u) + shift[0],
                    place(v(t), sy, dy * extra_v) + shift[1],
                ];
            }
            tail = head;
            t0 = t1;
            tail_alpha = head_alpha;
        }
    }
}

#[cfg(test)]
fn smg_rope_profile() -> ParticleProfile {
    serde_json::from_value(serde_json::json!({
        "birth_times": [0.], "fade_out_absolute": false,
        "color": [[247., 210., 185.], [247., 210., 185.]],
        "color_fade": [229., 172., 112.], "color_fade_window": [1., 0.],
        "overbright": 2.,
        "radius": [2.5, 2.5], "radius_scale": 0.75,
        "rope": {
            "nodes": 6, "subdivisions": 2, "world_size": 100., "scroll_rate": -18000., "offset": 150.,
            "texture_scale": [0.75, 4.], "texture_offset": [1., 1.],
            "noise_scale": [15., 5.], "noise_offset": [0.3, 15.], "noise_u": [1., 2.],
            "noise_v": [[0., 1., 0., 0.]], "distortion": [[0., 0.4, 0., 0.]],
            "distortion_bounds": [0.,4.],
            "life_distance": 180., "max_life": 1.1, "scale_distance": 22000.,
            "min_scale": 0.05, "node_alpha": [0.25, 1.], "bloom_tint": [255., 227., 227.]
        }
    }))
    .unwrap()
}

#[test]
fn rope_color_and_bloom_quantize_after_interpolating_the_shared_particle() {
    let profile = smg_rope_profile();
    let rope = profile.rope.as_deref().unwrap();
    for (length, age, main, bloom) in [
        (
            537.745_36,
            0.035_164_25,
            [236., 187., 141.],
            [236., 166., 126.],
        ),
        (
            1_737.370_7,
            0.048_729_386,
            [234., 182., 133.],
            [234., 162., 118.],
        ),
        (
            513.558_04,
            0.043_562_01,
            [239., 193., 153.],
            [239., 172., 136.],
        ),
    ] {
        let (life, _) = lifetime(rope, length);
        let (color, ratio) = colors(&profile, age / life, Vec3::from_array(rope.bloom_tint));
        assert!(color.abs_diff_eq(sprite_color(Vec3::from_array(main)) * 2., 1e-6));
        assert!((color * ratio).abs_diff_eq(sprite_color(Vec3::from_array(bloom)) * 2., 1e-6));
    }
}

#[test]
fn rope_art_moves_along_fixed_nodes_and_clears_the_muzzle() {
    let profile = smg_rope_profile();
    let frame = 1. / 30.;
    let sample = |age_sec, length: f32| {
        let shot = TracerInput {
            start_world: Vec3::ZERO,
            end_world: Vec3::X * length,
            body_distance: None,
            pov: true,
            age_sec,
            simulation_step_sec: 1. / 64.,
            weapon_item_def: Some(33),
            suppressed: false,
            shot_index: Some(0),
        };
        let mut verts = Vec::new();
        let mut indices = Vec::new();
        append(
            &shot,
            &profile,
            frame,
            Vec3::Y * 50.,
            &mut verts,
            &mut indices,
        );
        assert_eq!(verts.len() * 3, indices.len() * 2);
        verts
    };
    let first = sample(0., 1200.);
    let second = sample(frame, 1200.);
    assert_eq!((first.len(), second.len()), (40, 40));
    assert_eq!(first[0].color[3], 63. / 255.);
    assert!((first[2].color[3] - 0.620_565_06).abs() < 1e-6);
    assert!(first[6..].iter().all(|v| v.color[3] == 1.));
    // Clamped end tangents move the first and last midpoints away from
    // the linear UV centers. Interior segments have constant velocity.
    let u = 63. / 127.;
    let start = u - 0.5 * u * (1. - u) * (1. - u);
    let end = u + 0.5 * (1. - u) * u * u;
    assert!((first[2].pos[0] - 240. * start).abs() < 1e-4);
    assert!((first[10].pos[0] - 240. * (1. + u)).abs() < 1e-4);
    assert!((first[34].pos[0] - 240. * (4. + end)).abs() < 2e-4);
    for (i, (a, b)) in first.iter().zip(second).enumerate() {
        assert_eq!(a.pos, b.pos);
        assert!((a.pos[2].abs() - 1.875).abs() < 1e-6);
        let t = (i / 8) as f32 + [0., u, u, 1.][(i / 2) % 4];
        assert!((a.uv[1] - (0.75 + (240. * t - 600.) / 400.)).abs() < 1e-6);
        assert!((a.uv[1] - b.uv[1] - 1.5).abs() < 1e-6);
        assert_eq!(a.params[1], 9.);
        assert_eq!(a.color[3], b.color[3]);
    }
    // A near impact never brings the clamped image back to the muzzle.
    assert!(sample(0., 244.).iter().all(|v| v.uv[1] < 0.));
    assert!(sample(frame, 244.).is_empty());
}

#[test]
fn variable_radius_ropes_share_a_width_at_each_node() {
    let mut profile = smg_rope_profile();
    profile.radius = None;
    profile.radius_scale = Some(1.25);
    profile.radius_curve = Some(vec![[0., 1., 2., 2.], [1., 3., 2., 2.]]);
    let rope = profile.rope.as_mut().unwrap();
    rope.nodes = 3;
    rope.node_alpha = [1.; 2];
    let shot = TracerInput {
        start_world: Vec3::ZERO,
        end_world: Vec3::X * 1200.,
        body_distance: None,
        pov: false,
        age_sec: 0.,
        simulation_step_sec: 1. / 64.,
        weapon_item_def: Some(14),
        suppressed: false,
        shot_index: Some(1),
    };
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    append(
        &shot,
        &profile,
        1. / 60.,
        Vec3::Y * 50.,
        &mut vertices,
        &mut indices,
    );
    assert_eq!(vertices.len(), 16);
    for i in [4, 8, 12] {
        assert_eq!(vertices[i - 1].pos, vertices[i].pos);
        assert_eq!(vertices[i - 2].pos, vertices[i + 1].pos);
    }
    for vertex in vertices {
        let radius = 1.25 + 2.5 * vertex.pos[0] / 1200.;
        assert!((vertex.pos[2].abs() - radius).abs() < 1e-5);
        assert!((vertex.params[0] - radius).abs() < 1e-5);
    }
}

#[test]
fn tracer_layers_respect_scene_depth_and_blend_add_through_smoke() {
    use crate::{
        fx_gpu::{
            CombatFrameInput, CombatFxSystem, FxRenderParams, GpuSpriteSheet,
            sprite_sheet::make_soft_radial_texture, types::SheetId,
        },
        gpu::{
            GpuContext,
            test_textures::{read_texture, texture},
        },
        pipelines::{DEPTH_FORMAT, HDR_FORMAT},
    };
    use wgpu::{LoadOp, Operations, StoreOp, TextureUsages as Usage};

    let gpu = GpuContext::new(None).unwrap();
    let mut fx = CombatFxSystem::new_procedural(&gpu, 1);
    fx.profiles.0.insert("tracerSmg".into(), smg_rope_profile());
    fx.step(
        &CombatFrameInput {
            tick: 100.,
            tick_rate: 64.,
            capture_frame_sec: 1. / 120.,
            tracers: vec![TracerInput {
                start_world: Vec3::new(-20., 0., -40.),
                end_world: Vec3::new(20., 0., -40.),
                body_distance: None,
                pov: true,
                age_sec: 0.004,
                simulation_step_sec: 1. / 64.,
                weapon_item_def: Some(33),
                suppressed: false,
                shot_index: Some(1),
            }],
            ..Default::default()
        },
        None,
    );
    let view = |label, size, format, usage| {
        texture(&gpu, label, size, 1, format, usage)
            .create_view(&wgpu::TextureViewDescriptor::default())
    };
    let color = view(
        "tracer HDR",
        [64, 64],
        HDR_FORMAT,
        Usage::RENDER_ATTACHMENT | Usage::COPY_SRC,
    );
    let depth = view(
        "tracer depth",
        [64, 64],
        DEPTH_FORMAT,
        Usage::RENDER_ATTACHMENT | Usage::TEXTURE_BINDING,
    );
    let smoke = view(
        "tracer smoke",
        [32, 32],
        HDR_FORMAT,
        Usage::TEXTURE_BINDING | Usage::RENDER_ATTACHMENT,
    );
    let proj = crate::camera::perspective_rh(60_f32.to_radians(), 1., 2., 2000.);
    let params = FxRenderParams {
        view_proj: proj,
        eye_pos: Vec3::ZERO,
        camera_right: Vec3::X,
        camera_up: Vec3::Y,
        sun_dir: Vec3::Y,
        sun_color: Vec3::ONE,
        sky_color: Vec3::ONE,
        ground_color: Vec3::ZERO,
        clip_plane: [0., -1., 0., 1e9],
        z_near: 2.,
        z_far: 2000.,
        viewport_width: 64,
        viewport_height: 64,
        time_sec: 0.,
        soft_depth_enabled: true,
    };
    fx.prepare(&gpu.device, &gpu.queue, &params, Some(&depth));
    let peak = |fx: &mut CombatFxSystem, z, opacity: Option<f64>, background| {
        let mut enc = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let attachment = |depth_ops| wgpu::RenderPassDepthStencilAttachment {
            view: &depth,
            depth_ops,
            stencil_ops: None,
        };
        enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            depth_stencil_attachment: Some(attachment(Some(Operations {
                load: LoadOp::Clear(z),
                store: StoreOp::Store,
            }))),
            ..Default::default()
        });
        if let Some(a) = opacity {
            enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &smoke,
                    resolve_target: None,
                    depth_slice: None,
                    ops: Operations {
                        load: LoadOp::Clear(wgpu::Color {
                            r: 0.,
                            g: 1.,
                            b: 0.,
                            a,
                        }),
                        store: StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
        }
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &color,
                    resolve_target: None,
                    depth_slice: None,
                    ops: Operations {
                        load: LoadOp::Clear(background),
                        store: StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(attachment(None)),
                ..Default::default()
            });
            if opacity.is_some() {
                fx.render_smoke_tracers(&gpu.device, &mut pass, &smoke);
            } else {
                fx.render_translucent(&mut pass, false);
            }
        }
        gpu.queue.submit(Some(enc.finish()));
        read_texture::<[u16; 4]>(&gpu, color.texture())
            .into_iter()
            .map(|p| p[0])
            .max()
            .unwrap()
    };
    // Positive half floats retain their ordering when read as u16.
    let black = wgpu::Color::TRANSPARENT;
    let clear = peak(&mut fx, 1., Some(0.), black);
    let near = peak(
        &mut fx,
        proj.project_point3(Vec3::NEG_Z * 40.25).z,
        Some(0.),
        black,
    );
    assert!(clear > near && near > 0);
    assert_eq!(peak(&mut fx, 0.5, Some(0.), black), 0);

    // A flying pistol trail has two coincident layers. On unit-white
    // textures their red output is 1 + a over black and 2 over white.
    // Neither path may multiply the blend-add layer by its alpha twice.
    fx.tracers[0].weapon_item_def = Some(4);
    let white = make_soft_radial_texture(&gpu.device, &gpu.queue, 1);
    for id in [SheetId::ImpactSpark, SheetId::TracerTrail] {
        fx.sheets[id as usize] = GpuSpriteSheet::single_frame(
            &gpu,
            &fx.pipelines.sheet_bgl,
            Some(white.clone()),
            Some(&white),
            "white tracer layer",
        );
    }
    fx.prepare(&gpu.device, &gpu.queue, &params, Some(&depth));
    let full = peak(&mut fx, 1., None, black);
    assert!((0x3c00..0x4000).contains(&full));
    assert_eq!(peak(&mut fx, 1., Some(0.), black), full);
    assert!(peak(&mut fx, 1., None, wgpu::Color::WHITE).abs_diff(0x4000) <= 1);
    // Halving a normal binary16 value decrements the exponent by one.
    let half = peak(&mut fx, 1., Some(0.5), black);
    assert!(half.abs_diff(full - 0x400) <= 1);
    assert_eq!(peak(&mut fx, 1., Some(1.), black), 0);

    // The overlay squares texture alpha, so (10/255)^2 is below 0.002.
    // Its RGB must survive on black. The additive layer derives alpha from
    // RGB, and the gradient reads only RGB, so both remain unchanged.
    gpu.queue.write_texture(
        white.texture().as_image_copy(),
        &[255, 255, 255, 10],
        wgpu::TexelCopyBufferLayout::default(),
        white.texture().size(),
    );
    assert_eq!(peak(&mut fx, 1., None, black), full);
    assert_eq!(peak(&mut fx, 1., Some(0.5), black), half);
    assert_eq!(peak(&mut fx, 1., Some(1.), black), 0);
}
