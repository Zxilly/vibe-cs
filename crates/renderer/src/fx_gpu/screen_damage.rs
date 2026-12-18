//! Local damage uses the screen-space VPCF path. Unlike world blood, it must
//! still render when seeking into the middle of a hit, without a new emitter.
use glam::Vec3;
use vibe_cs_source_assets::ParticleProfile;

use super::{
    CombatFxSystem, ScreenHit,
    geometry::{hash01, particle_curve, vpcf_rgb_to_linear},
    render::sprite_quad_budget_left,
    sprite_sheet::append_billboard_quad,
    types::SheetId,
};

fn damage_splat(
    hit: ScreenHit,
    profile: &ParticleProfile,
    index: u32,
    count: u32,
    side: f32,
) -> Option<(Vec3, f32, f32, u32)> {
    let seed = hit.seed ^ (index + 1).wrapping_mul(0x9e37_79b9) ^ side.to_bits();
    let [min_life, max_life] = profile.life?;
    let t = hash01(seed);
    // C_INIT_InitFloat uses biased random lifetime on the front emitters.
    let t = if hit.rear {
        t
    } else {
        t / (1. + (1. / 0.65 - 2.) * (1. - t))
    };
    let life = (min_life + (max_life - min_life) * t)
        * particle_curve(profile.damage_lifetime.as_ref()?, hit.damage);
    if !(0.0..life).contains(&hit.age_sec) {
        return None;
    }
    // The graph fades the sprite alpha separately from the field-39 curve.
    let fraction = hit.age_sec / life;
    let fade = 0.5 + 0.5 * hash01(seed ^ 0x56de_21aa);
    let opacity = particle_curve(profile.opacity_curve.as_ref()?, fraction)
        * ((1. - fraction) / fade).min(1.);
    let radius = particle_curve(profile.radius_curve.as_ref()?, index as f32)
        * particle_curve(profile.damage_radius.as_ref()?, hit.damage)
        * 0.01;
    // The front controllers run from (+/-100,100) to (+/-100,-50)
    // in 7 steps. The rear controller crosses the bottom of the frame.
    let center = if hit.rear {
        Vec3::new(-1. + 2. * index as f32 / (count - 1) as f32, -1., 0.)
    } else {
        Vec3::new(side, 1. - 1.5 * (index % 7) as f32 / 6., 0.)
    };
    Some((center, radius, opacity, seed))
}

impl CombatFxSystem {
    pub(super) fn append_screen_damage(&mut self, width: u32, height: u32) {
        let start = self.cpu_sprite_indices.len() as u32;
        let sheet = &self.sheets[SheetId::ScreenBlood as usize];
        let right = Vec3::X * (height as f32 / width as f32);
        let rgb = vpcf_rgb_to_linear([228., 33., 33.]);
        for &hit in &self.screen_hits {
            let id = if hit.rear {
                "screenHitRear"
            } else {
                "screenHitFront"
            };
            let Some(profile) = self.profiles.get(id) else {
                continue;
            };
            // C_OP_InstantaneousEmitter remaps CP damage 15..65 to 5..10 splats.
            let count = if hit.rear {
                10
            } else {
                (5. + (hit.damage - 15.).clamp(0., 50.) * 0.1).round() as u32
            };
            let sides: &[f32] = if hit.rear { &[0.] } else { &[-1., 1.] };
            for &side in sides {
                for index in 0..count {
                    let Some((center, radius, opacity, seed)) =
                        damage_splat(hit, profile, index, count, side)
                    else {
                        continue;
                    };
                    if !sprite_quad_budget_left(self.cpu_sprite_indices.len()) {
                        break;
                    }
                    let uv = sheet.uv_at_seq(5 + seed % 6, 0.);
                    let angle = hash01(seed ^ 0x7513_6df2) * std::f32::consts::TAU;
                    // The glow renderer covers 1.5 times the splatter radius.
                    append_billboard_quad(
                        &mut self.cpu_sprite_verts,
                        &mut self.cpu_sprite_indices,
                        center,
                        right,
                        Vec3::Y,
                        radius * 1.5,
                        radius * 1.5,
                        angle,
                        [0., 0., 1., 1.],
                        [rgb[0], rgb[1], rgb[2], opacity],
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
        "radius_curve": [[0, 15, 0, 0]],
        "opacity_curve": [[0, 1, 0, 0]],
        "birth_times": [],
        "fade_out_absolute": false
    }))
    .unwrap();
    let hit = ScreenHit {
        age_sec: 0.0,
        damage: 50.,
        seed: 4,
        rear: false,
    };
    let (pos, radius, opacity, _) = damage_splat(hit, &profile, 6, 7, -1.).unwrap();
    assert_eq!(pos, Vec3::new(-1., -0.5, 0.));
    assert!((radius - 0.3).abs() < 1e-6);
    let tail = ScreenHit {
        age_sec: 1.,
        rear: true,
        ..hit
    };
    let sample = damage_splat(tail, &profile, 3, 7, 1.).unwrap();
    assert_eq!(sample.0, Vec3::new(0., -1., 0.));
    assert!(sample.2 > 0. && sample.2 < opacity);
    assert_eq!(damage_splat(tail, &profile, 3, 7, 1.), Some(sample));
    let expired = ScreenHit {
        age_sec: 1.125,
        ..tail
    };
    assert!(damage_splat(expired, &profile, 3, 7, 1.).is_none());
}
