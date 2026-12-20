use super::*;
use glam::Vec3;
use vibe_cs_source_assets::{Cs2AssetStore, NativePoseClass, NativeSkinnedModel};

// Mirror actor_pbr's normalized skin weights on referenced vertices, not the skeleton bounds.
fn lowest(model: &NativeSkinnedModel, palette: &[[[f32; 4]; 4]]) -> f32 {
    let rows: Vec<_> = palette
        .iter()
        .map(|m| Mat4::from_cols_array_2d(m).row(1))
        .collect();
    model
        .indices
        .iter()
        .map(|&idx| {
            let i = idx as usize;
            let p = Vec3::from_array(model.positions[i]).extend(1.0);
            let w = Vec4::from_array(model.weights[i].map(f32::from));
            let y = Vec4::from_array(model.joints[i].map(|j| rows[j as usize].dot(p)));
            y.dot(w / w.element_sum())
        })
        .reduce(f32::min)
        .unwrap()
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL and the installed third-person agents"]
fn installed_agent_floor_clearance() {
    let store = Cs2AssetStore::open(std::env::var_os("VIBE_CS2_INSTALL").unwrap()).unwrap();
    let rig = AnimRig::from_kit(store.load_native_animation_kit().unwrap()).unwrap();
    let set = &rig.classes[&NativePoseClass::Rifle];
    let lut = store.load_native_ao_lut().unwrap().unwrap();
    assert_eq!(lut.red.len(), 64 * 32 * 19);
    for id in [5036, 5037] {
        let model = store.load_native_agent(id, None, None, false).unwrap();
        for ankle in ["ankle_l", "ankle_r"] {
            assert!(
                model
                    .ao_capsules
                    .iter()
                    .any(|c| model.bones[c.bone].name.eq_ignore_ascii_case(ankle))
            );
        }
        let parents: Vec<_> = model.bones.iter().map(|b| b.parent).collect();
        let binds: Vec<_> = model.bones.iter().map(|b| b.bind).collect();
        let names: Vec<_> = model.bones.iter().map(|b| b.name.clone()).collect();
        let inv: Vec<_> = model
            .inverse_binds
            .iter()
            .copied()
            .map(math::rows3x4_to_mat4)
            .collect();
        let measure = |pose: &EvaluatedPlayerPose| {
            lowest(
                &model,
                &rig.build_agent_skin_palette(
                    pose,
                    &parents,
                    &binds,
                    &names,
                    &model.twist_constraints,
                    &inv,
                )
                .1,
            )
        };
        for (index, duck, speed) in [
            (set.idle, 0., 0.),
            (set.idle_crouch, 1., 0.),
            (set.walk.unwrap()[0], 0., set.walk_speed.unwrap()),
            (set.run.unwrap()[0], 0., set.run_speed.unwrap()),
            (set.crouch.unwrap()[0], 1., set.walk_speed.unwrap()),
        ] {
            let clip = &rig.kit.class_clips[index];
            let mut manager = PlayerAnimManager::new();
            let mut heights = Vec::new();
            for step in 0..clip.frames.len() {
                let t = step as f32 / (clip.frames.len() - 1).max(1) as f32;
                let time = t * math::gait_stride(set, speed, duck) / speed.max(1.);
                let mut pose = manager.update_player(
                    &rig,
                    &PlayerAnimInput {
                        recorded_pose: None,
                        player_id: "agent",
                        tick: f64::from(time) * 64.,
                        tick_rate: 64.,
                        round_id: Some(1),
                        alive: true,
                        position: [speed * time, 0., 0.],
                        velocity: Some([speed, 0., 0.]),
                        yaw: 0.,
                        pitch: 0.,
                        duck,
                        on_ground: true,
                        on_ladder: false,
                        planting: false,
                        defusing: false,
                        flashed: false,
                        weapon_item: Some(7),
                        weapon_name: None,
                        weapon_action: None,
                        flinch: None,
                        corpse: None,
                        death_age_sec: 0.,
                        death_hit_zone: crate::ragdoll::RagdollHitZone::Chest,
                    },
                );
                let before = measure(&pose);
                assert_eq!(pose.player_world.w_axis.y, 0.);
                plant_feet_on_ground(&rig, &mut pose, 0., 0., |_| Some(0.));
                let after = measure(&pose);
                assert_eq!(before, after);
                assert!(after.is_finite());
                heights.push(after);
            }
            println!(
                "{} {} samples={} start={} min={} max={}",
                model.model_path,
                clip.name,
                heights.len(),
                heights[0],
                heights.iter().copied().reduce(f32::min).unwrap(),
                heights.iter().copied().reduce(f32::max).unwrap()
            );
        }
    }
}
