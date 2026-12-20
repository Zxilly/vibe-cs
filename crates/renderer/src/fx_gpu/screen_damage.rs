//! Local damage uses the screen-space VPCF path. Unlike world blood, it must
//! still render when seeking into the middle of a hit, without a new emitter.
use glam::Vec3;
use std::f32::consts::TAU;
use vibe_cs_source_assets::ParticleProfile;

use super::{
    CombatFxSystem, ScreenHit,
    geometry::{hash01, particle_curve},
    render::sprite_quad_budget_left,
    sprite_sheet::append_billboard_quad,
    types::SheetId,
};
use crate::scene::ScreenHitStyle;

#[derive(Debug, PartialEq)]
struct Splat {
    center: Vec3,
    radius: f32,
    opacity: f32,
    glow: f32,
    seed: u32,
}

fn damage_splat(
    hit: ScreenHit,
    profile: &ParticleProfile,
    index: u32,
    count: u32,
    side: f32,
) -> Option<Splat> {
    let seed = hit.seed ^ (index + 1).wrapping_mul(0x9e37_79b9) ^ side.to_bits();
    let [min_life, max_life] = profile.life?;
    let t = hash01(seed);
    // C_INIT_InitFloat uses biased random lifetime on the front emitters.
    let t = if matches!(hit.style, ScreenHitStyle::Front | ScreenHitStyle::Simple) {
        t / (1. + (1. / 0.65 - 2.) * (1. - t))
    } else {
        t
    };
    let life = (min_life + (max_life - min_life) * t)
        * particle_curve(profile.damage_lifetime.as_ref()?, hit.damage);
    if !(0.0..life).contains(&hit.age_sec) {
        return None;
    }
    // Field 39 fades on particle age. Glow alpha and colour use collection seconds.
    let fraction = hit.age_sec / life;
    let fade = ((1. - fraction) / (0.5 + 0.5 * hash01(seed ^ 0x56de_21aa))).min(1.);
    let opacity = profile
        .opacity_curve
        .as_ref()
        .map_or(0., |curve| particle_curve(curve, fraction))
        * fade;
    // m_vecColorScale interpolates between linear white and black.
    let tint = 1. - particle_curve(profile.screen_glow_fade.as_ref()?, hit.age_sec);
    let glow = particle_curve(profile.screen_glow_alpha.as_ref()?, hit.age_sec)
        * tint.clamp(0., 1.)
        * fade;
    let radius_curve = profile.radius_curve.as_ref()?;
    let radius = match hit.style {
        ScreenHitStyle::Directional { facing, .. } => {
            profile.radius?[0] + particle_curve(radius_curve, (facing + 1.) * 50.)
        }
        _ => particle_curve(radius_curve, index as f32),
    } * particle_curve(profile.damage_radius.as_ref()?, hit.damage)
        * 0.01;
    let mut center = match hit.style {
        // Sequential paths run down both sides in seven steps or across the rear edge.
        ScreenHitStyle::Front => Vec3::new(side, 1. - 1.5 * (index % 7) as f32 / 6., 0.),
        ScreenHitStyle::Rear { above } => Vec3::new(
            -1. + 2. * index as f32 / (count - 1) as f32,
            if above { 1. } else { -1. },
            0.,
        ),
        ScreenHitStyle::Directional { edge, .. } => Vec3::new(edge[0], edge[1], 0.),
        ScreenHitStyle::Simple => {
            let angle = TAU * (hash01(hit.seed) + index as f32 / count as f32);
            Vec3::new(angle.cos(), angle.sin(), 0.) * 1.2
        }
    };
    // C_INIT_PositionWarpScalar scales the entire path around CP6. Heavy
    // frontal hits reach farther inward without changing the vertical spacing.
    if let Some(warp) = &profile.screen_warp {
        let fraction = particle_curve(&warp.damage_curve, hit.damage);
        center *= Vec3::from_array(warp.min).lerp(Vec3::from_array(warp.max), fraction);
    }
    Some(Splat {
        center,
        radius,
        opacity,
        glow,
        seed,
    })
}

impl CombatFxSystem {
    pub(super) fn append_screen_damage(&mut self) {
        let start = self.cpu_sprite_indices.len() as u32;
        let sheet = &self.sheets[SheetId::ScreenBlood as usize];
        for &hit in &self.screen_hits {
            // C_OP_InstantaneousEmitter remaps CP1 damage to each graph's burst.
            let (id, count, sides, splat_brightness, glow_brightness): (_, _, &[f32], _, _) =
                match hit.style {
                    ScreenHitStyle::Front => (
                        "screenHitFront",
                        5. + (hit.damage - 15.) * 0.1,
                        &[-1., 1.],
                        3.,
                        3.5,
                    ),
                    ScreenHitStyle::Rear { .. } => ("screenHitRear", 10., &[0.], 2., 4.),
                    // lp_spray caps this instantaneous emitter at one particle
                    // per frame even when CP1 requests a burst of three to six.
                    ScreenHitStyle::Directional { .. } => {
                        ("screenHitDirectional", 1., &[0.], 2., 4.)
                    }
                    ScreenHitStyle::Simple => (
                        "screenHitSimple",
                        3. + (hit.damage - 15.) * 0.04,
                        &[0.],
                        0.,
                        3.,
                    ),
                };
            let count = count.round() as u32;
            let Some(profile) = self.profiles.get(id) else {
                continue;
            };
            let Some(scale) = profile.screen_glow_radius else {
                continue;
            };
            for &side in sides {
                for index in 0..count {
                    let Some(splat) = damage_splat(hit, profile, index, count, side) else {
                        continue;
                    };
                    if !sprite_quad_budget_left(self.cpu_sprite_indices.len()) {
                        break;
                    }
                    let sequence = match hit.style {
                        ScreenHitStyle::Front => 5 + splat.seed % 6,
                        _ => splat.seed % 16,
                    };
                    let uv = sheet.frame_at_seq(sequence, 0.).cropped;
                    let angle = hash01(splat.seed ^ 0x7513_6df2) * TAU;
                    append_billboard_quad(
                        &mut self.cpu_sprite_verts,
                        &mut self.cpu_sprite_indices,
                        splat.center,
                        Vec3::X,
                        Vec3::Y,
                        splat.radius * scale,
                        splat.radius * scale,
                        angle,
                        [0., 0., 1., 1.],
                        [
                            splat.glow * glow_brightness,
                            splat.opacity,
                            scale,
                            splat_brightness,
                        ],
                        uv,
                    );
                }
            }
        }
        self.screen_indices = start..self.cpu_sprite_indices.len() as u32;
    }

    pub(crate) fn has_screen_damage(&self) -> bool {
        !self.screen_indices.is_empty()
    }

    pub(crate) fn render_screen_damage(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        half: &wgpu::TextureView,
    ) {
        let Some(frame_bg) = &self.prepared_mesh_frame_bg else {
            return;
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("LocalDamageParticles"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: half,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipelines.screen_damage);
        pass.set_bind_group(0, frame_bg, &[]);
        pass.set_bind_group(
            1,
            &self.sheets[SheetId::ScreenBlood as usize].bind_group,
            &[],
        );
        pass.set_bind_group(
            2,
            &self.sheets[SheetId::ScreenGlow as usize].bind_group,
            &[],
        );
        pass.set_vertex_buffer(0, self.sprite_vb.slice(..));
        pass.set_index_buffer(self.sprite_ib.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(self.screen_indices.clone(), 0, 0..1);
    }
}

#[test]
fn screen_damage_resumes_at_the_recorded_age_and_respects_direction() {
    let profile: ParticleProfile = serde_json::from_value(serde_json::json!({
        "life": [0.75, 0.75],
        "damage_lifetime": [[0, 1.5, 0, 0]],
        "damage_radius": [[0, 2, 0, 0]],
        "screen_warp": {
            "min": [0.8, 1, 1],
            "max": [1, 1, 1],
            "damage_curve": [[15, 1, 0, 0], [85, 0, 0, 0]]
        },
        "radius_curve": [[0, 15, 0, 0]],
        "opacity_curve": [[0, 1, 0, 0]],
        "screen_glow_alpha": [[0, 0.5, 0, 0]],
        "screen_glow_fade": [[0, 0, 0, 0]],
        "birth_times": [],
        "fade_out_absolute": false
    }))
    .unwrap();
    let hit = ScreenHit {
        age_sec: 0.0,
        damage: 50.,
        seed: 4,
        style: ScreenHitStyle::Front,
    };
    let front = damage_splat(hit, &profile, 6, 7, -1.).unwrap();
    assert!(front.center.abs_diff_eq(Vec3::new(-0.9, -0.5, 0.), 1e-6));
    let light = ScreenHit { damage: 10., ..hit };
    let light = damage_splat(light, &profile, 6, 7, 1.).unwrap();
    assert_eq!(light.center, Vec3::new(1., -0.5, 0.));
    assert!((front.radius - 0.3).abs() < 1e-6);
    let tail = ScreenHit {
        age_sec: 1.,
        style: ScreenHitStyle::Rear { above: false },
        ..hit
    };
    let sample = damage_splat(tail, &profile, 3, 7, 1.).unwrap();
    assert_eq!(sample.center, Vec3::new(0., -1., 0.));
    assert!(sample.opacity > 0. && sample.opacity < front.opacity);
    assert_eq!(damage_splat(tail, &profile, 3, 7, 1.), Some(sample));
    let expired = ScreenHit {
        age_sec: 1.125,
        ..tail
    };
    assert!(damage_splat(expired, &profile, 3, 7, 1.).is_none());
    let mut directional = profile;
    let warp = directional.screen_warp.as_mut().unwrap();
    warp.min = [0.8; 3];
    warp.max = [0.9; 3];
    directional.radius = Some([30.; 2]);
    directional.radius_curve = Some(vec![[0., 40., 0., 0.], [100., 5., 0., 0.]]);
    let spray = ScreenHit {
        style: ScreenHitStyle::Directional {
            edge: [0.1, 1.],
            facing: 0.,
        },
        ..hit
    };
    let sample = damage_splat(spray, &directional, 0, 3, 0.).unwrap();
    assert!(sample.center.abs_diff_eq(Vec3::new(0.085, 0.85, 0.), 1e-6));
    assert!((sample.radius - 1.05).abs() < 1e-6);
    directional.opacity_curve = None;
    directional.screen_warp = None;
    let repeat = ScreenHit {
        style: ScreenHitStyle::Simple,
        ..hit
    };
    let sample = damage_splat(repeat, &directional, 1, 3, 0.).unwrap();
    assert_eq!(sample.opacity, 0.);
    assert_eq!(sample.glow, 0.5);
    assert!((sample.center.length() - 1.2).abs() < 1e-6);
}
