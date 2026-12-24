//! Recorded death state, corpse baking, and third-person action timers.

use std::sync::Arc;

use glam::Vec3;

use crate::{
    animation_rig::{
        AnimRig, FlinchSample, PlayerAnimManager, WeaponActionKind, WeaponActionSample,
        third_person_action_window_sec,
    },
    ragdoll::{RagdollHitZone, RagdollSurfaceQuery, RecordedDeaths, RecordedPlayerDeath},
    scene::{RenderCombatEvent, RenderPlayerState, weapon_name_to_item_def},
};

use super::{NativeSceneEngine, session::ViewportSession, types::BvhRagdollSurface};

/// Client-side ragdolls keep the damage vector's direction and select the
/// impulse magnitude from the killing weapon and its headshot flag.
fn damage_impulse(force: [f32; 3], weapon: Option<&str>, headshot: bool) -> [f32; 3] {
    let Some(weapon) = weapon.filter(|s| !s.is_empty()) else {
        return force;
    };
    let (head, body) = match weapon {
        "hegrenade" => (45_000.0, 45_000.0),
        "planted_c4" | "c4" => (100_000.0, 100_000.0),
        "taser" => (1.0, 1.0),
        "ak47" | "aug" | "famas" | "galilar" | "m249" | "m4a1" | "m4a1_silencer"
        | "m4a1_silencer_off" | "negev" | "sg556" | "ssg08" => (28_000.0, 38_000.0),
        "awp" | "g3sg1" | "scar20" => (30_000.0, 40_000.0),
        "deagle" | "revolver" => (28_000.0, 23_000.0),
        "mag7" | "nova" | "xm1014" | "sawedoff" => (27_000.0, 60_000.0),
        "bizon" | "mp9" | "mp5sd" | "mac10" | "mp7" | "p90" | "ump45" | "cz75a" | "elite"
        | "fiveseven" | "glock" | "p250" | "usp_silencer" | "usp_silencer_off" | "tec9"
        | "hkp2000" => (25_000.0, 20_000.0),
        name if name.contains("knife") => (25_000.0, 20_000.0),
        _ => (1_000.0, 1_000.0),
    };
    (Vec3::from_array(force).normalize_or_zero() * if headshot { head } else { body }).to_array()
}

pub(super) fn bake_player_corpses(
    engine: &mut NativeSceneEngine,
    viewport_id: &str,
    rig: &AnimRig,
    tick_rate: f64,
    prediction: Option<&RecordedPlayerDeath>,
) {
    let Some(ragdoll_rig) = &rig.ragdoll_rig else {
        return;
    };
    let session = engine
        .sessions
        .get_mut(viewport_id)
        .expect("session exists");
    let ragdolls = &mut session.camera.ragdoll_manager;
    let animations = &session.anim_manager;
    let deaths: &RecordedDeaths = &session.camera.recorded_deaths;
    let skeleton = rig.world_skeleton();
    let mut pending = Vec::new();
    if prediction.is_none() {
        pending.extend(deaths.players.iter().filter_map(|(id, death)| {
            let player = death.player.as_ref()?;
            ragdolls
                .get(id)
                .is_none_or(|corpse| corpse.death_tick != death.tick)
                .then_some((death, player))
        }));
        pending.sort_unstable_by(|(a, p), (b, q)| {
            a.tick.total_cmp(&b.tick).then_with(|| p.id.cmp(&q.id))
        });
    }

    let preview = prediction.and_then(|death| death.player.as_ref().map(|player| (death, player)));
    for (death, player) in pending.into_iter().chain(preview) {
        let hit_zone = death.hit_zone();
        let strength = if hit_zone == RagdollHitZone::Head {
            115.0
        } else {
            82.0
        };
        let attacker_direction = death
            .attacker_position
            .map(|position| {
                (Vec3::from_array(player.position) - Vec3::from_array(position))
                    .with_z(0.0)
                    .normalize_or_zero()
            })
            .filter(|direction| *direction != Vec3::ZERO);
        let fallback_impulse = attacker_direction.map_or_else(
            || {
                let yaw = player.yaw.to_radians();
                [-60.0 * yaw.cos(), -60.0 * yaw.sin(), 0.0]
            },
            |direction| {
                (direction * strength
                    + Vec3::Z
                        * if hit_zone == RagdollHitZone::Head {
                            12.0
                        } else {
                            0.0
                        })
                .to_array()
            },
        );
        let mut impulse = fallback_impulse;
        let mut native_impact = false;
        let mut velocity = player.velocity;
        let mut force_bone = None;
        let mut impact_position = None;
        if let Some(RenderCombatEvent::Kill {
            ragdoll_force,
            force_is_direction,
            ragdoll_velocity,
            force_bone: bone,
            impact_position: impact,
            weapon,
            headshot,
            ..
        }) = death.event.as_ref()
        {
            if let Some(force) = ragdoll_force {
                native_impact = !force_is_direction;
                impulse = if native_impact {
                    damage_impulse(*force, weapon.as_deref(), *headshot)
                } else {
                    (Vec3::from_array(*force).normalize_or_zero() * strength).to_array()
                };
            }
            velocity = deaths
                .airborne_velocity(&player.id, death.tick, tick_rate)
                .or(*ragdoll_velocity)
                .unwrap_or(velocity);
            force_bone = bone.and_then(|index| usize::try_from(index).ok());
            impact_position = *impact;
        }

        let [x, y, z] = player.position;
        let surface = engine.map.as_ref().map(|map| {
            Arc::new(BvhRagdollSurface {
                bvh: map.collision_bvh.clone(),
            }) as Arc<dyn RagdollSurfaceQuery>
        });
        let ground_z = surface
            .as_deref()
            .and_then(|s| s.sample_ground(x, y, z, Some(death.tick)))
            .unwrap_or(z);
        let fallback_pose;
        // Keep the world orientation of the animated skeleton. The death
        // camera's eye angles can differ from the body yaw while aiming.
        let (launch_local, launch_yaw) = if let Some(pose) = animations.last_live_pose(&player.id) {
            pose
        } else {
            let item = player
                .weapon_item_def
                .and_then(|v| u16::try_from(v).ok())
                .or_else(|| player.weapon.as_deref().and_then(weapon_name_to_item_def));
            fallback_pose = PlayerAnimManager::fallback_live_pose(
                rig,
                item,
                player.weapon.as_deref(),
                player.duck,
                player.yaw,
                player.pitch,
            );
            (fallback_pose.as_slice(), player.yaw)
        };
        let physics = if player.team.eq_ignore_ascii_case("ct") {
            engine.ct_ragdoll_physics.as_ref()
        } else if player.team.eq_ignore_ascii_case("t") {
            engine.t_ragdoll_physics.as_ref()
        } else {
            None
        };
        let authored_rig =
            physics.and_then(|spec| ragdoll_rig.clone().with_physics_spec(spec.clone()));
        // Launch from the pelvis height the last live frame was rendered at: foot IK drops the
        // pelvis toward the lower foot on stairs/slopes, so the hull origin alone pops the body.
        let pelvis = animations.last_live_pelvis_offset(&player.id, death.tick, tick_rate);
        let launch_origin = [x, y, z + pelvis];
        ragdolls.ensure_corpse(
            &player.id,
            &player.team,
            authored_rig.as_ref().unwrap_or(ragdoll_rig),
            skeleton,
            launch_local,
            launch_origin,
            launch_yaw,
            death.tick,
            tick_rate,
            velocity,
            impulse,
            native_impact,
            hit_zone,
            force_bone,
            impact_position,
            ground_z,
            surface,
            prediction.is_some(),
        );
    }
}

pub(super) fn resolve_player_action_and_flinch(
    session: &mut ViewportSession,
    player: &RenderPlayerState,
    tick: f64,
    tick_rate: f64,
) -> (Option<WeaponActionSample>, Option<FlinchSample>) {
    // Upper-body draw: weapon switch or respawn (seen on a previous frame) plays `draw`.
    let item_now = player
        .weapon_item_def
        .and_then(|v| u16::try_from(v).ok())
        .or_else(|| player.weapon.as_deref().and_then(weapon_name_to_item_def));
    let entity_now = player.active_weapon_entity;
    let mut switched = false;
    if let Some((prev_item, prev_entity, prev_alive)) = session
        .third_person_loadout
        .insert(player.id.clone(), (item_now, entity_now, player.alive))
    {
        let respawned = player.alive && !prev_alive;
        let entity_changed =
            entity_now.is_some() && prev_entity.is_some() && prev_entity != entity_now;
        switched = player.alive && item_now.is_some() && (prev_item != item_now || entity_changed);
        // Protect an active grenade throw follow-through (`< 0.28s`) from being immediately
        // clobbered by the auto-switch `Deploy` onto the primary weapon.
        let active_throw_follow_through = matches!(
            session.action_timers.get(&player.id),
            Some((t, WeaponActionKind::GrenadeThrow { .. }))
                if ((tick - *t) / tick_rate) < 0.28
        );
        if respawned || (switched && !active_throw_follow_through) {
            session
                .action_timers
                .insert(player.id.clone(), (tick, WeaponActionKind::Deploy));
        }
    }
    let w_act = if player.reloading {
        let (start_t, kind) =
            if let Some((t, k @ (WeaponActionKind::Reload | WeaponActionKind::ReloadEmpty))) =
                session.action_timers.get(&player.id)
            {
                (*t, k.clone())
            } else {
                let k = if player.active_weapon_ammo == Some(0) {
                    WeaponActionKind::ReloadEmpty
                } else {
                    WeaponActionKind::Reload
                };
                session
                    .action_timers
                    .insert(player.id.clone(), (tick, k.clone()));
                (tick, k)
            };
        Some(WeaponActionSample {
            kind,
            age: ((tick - start_t) / tick_rate).max(0.0) as f32,
            remaining: f32::INFINITY,
            hold: false,
        })
    } else if player.pin_pulled {
        let start_t = if let Some((t, WeaponActionKind::GrenadePullpin)) =
            session.action_timers.get(&player.id)
        {
            *t
        } else {
            session
                .action_timers
                .insert(player.id.clone(), (tick, WeaponActionKind::GrenadePullpin));
            tick
        };
        Some(WeaponActionSample {
            kind: WeaponActionKind::GrenadePullpin,
            age: ((tick - start_t) / tick_rate).max(0.0) as f32,
            remaining: f32::INFINITY,
            hold: true,
        })
    } else {
        // Falling edge of `pin_pulled` (without a weapon-switch cancel) triggers 3P GrenadeThrow.
        if matches!(
            session.action_timers.get(&player.id),
            Some((_, WeaponActionKind::GrenadePullpin))
        ) {
            if !switched || player.firing {
                let underhand = player.throw_strength.is_some_and(|s| s < 0.35);
                session.action_timers.insert(
                    player.id.clone(),
                    (tick, WeaponActionKind::GrenadeThrow { underhand }),
                );
            } else {
                session.action_timers.remove(&player.id);
            }
        } else if matches!(
            session.action_timers.get(&player.id),
            Some((_, WeaponActionKind::Reload | WeaponActionKind::ReloadEmpty))
        ) {
            session.action_timers.remove(&player.id);
        }
        let timed = session
            .action_timers
            .get(&player.id)
            .and_then(|(ev_tick, kind)| {
                let age = ((tick - *ev_tick) / tick_rate).max(0.0) as f32;
                (age < third_person_action_window_sec(kind, item_now)).then(|| WeaponActionSample {
                    kind: kind.clone(),
                    age,
                    remaining: f32::INFINITY,
                    hold: false,
                })
            });
        timed.or_else(|| {
            if !player.firing {
                return None;
            }
            session
                .action_timers
                .insert(player.id.clone(), (tick, WeaponActionKind::Fire));
            Some(WeaponActionSample {
                kind: WeaponActionKind::Fire,
                age: 0.0,
                remaining: f32::INFINITY,
                hold: false,
            })
        })
    };
    let fl = session
        .flinch_timers
        .get(&player.id)
        .and_then(|(ev_t, zone, direction)| {
            let age = ((tick - *ev_t) / tick_rate).max(0.0) as f32;
            (age < 0.45).then_some(FlinchSample {
                zone: *zone,
                direction: *direction,
                age,
            })
        });
    (w_act, fl)
}

#[cfg(test)]
mod tests {
    use super::damage_impulse;
    use vibe_cs_source_assets::{
        NativeRagdollBody, NativeRagdollCapsule, NativeRagdollDynamics, NativeRagdollJoint,
        NativeRagdollSphere,
    };

    use std::collections::BTreeMap;

    use glam::{Quat, Vec3};
    use vibe_cs_source_assets::{
        NativeBoneTransform, NativeKitSkeleton, NativeRagdollJointKind, NativeRagdollPhysics,
    };

    use crate::ragdoll::{
        RAGDOLL_BONE_NAMES, RagdollJointLimits, RagdollPhysicsSpec, RagdollRig,
        RagdollShape::{Capsule, ConvexHull, Sphere},
        node::{
            ANKLE_L, ANKLE_R, CHEST, ELBOW_L, ELBOW_R, HAND_L, HAND_R, HEAD, HIP_L, HIP_R, KNEE_L,
            KNEE_R, PELVIS, SHOULDER_L, SHOULDER_R,
        },
    };

    #[test]
    fn damage_impulse_uses_weapon_and_headshot_without_changing_direction() {
        let force = [3.0, -4.0, 0.0];
        for (weapon, head, body) in [
            ("mp7", 25_000.0, 20_000.0),
            ("usp_silencer", 25_000.0, 20_000.0),
            ("knife_kukri", 25_000.0, 20_000.0),
            ("m4a1_silencer", 28_000.0, 38_000.0),
            ("awp", 30_000.0, 40_000.0),
            ("deagle", 28_000.0, 23_000.0),
            ("nova", 27_000.0, 60_000.0),
            ("hegrenade", 45_000.0, 45_000.0),
            ("c4", 100_000.0, 100_000.0),
            ("taser", 1.0, 1.0),
            ("other", 1_000.0, 1_000.0),
        ] {
            for (headshot, length) in [(true, head), (false, body)] {
                let impulse = Vec3::from_array(damage_impulse(force, Some(weapon), headshot));
                assert!(impulse.abs_diff_eq(Vec3::new(0.6, -0.8, 0.0) * length, 0.01));
            }
        }
        assert_eq!(damage_impulse(force, None, true), force);
        assert_eq!(damage_impulse(force, Some(""), true), force);
        assert_eq!(damage_impulse([0.0; 3], Some("mp7"), true), [0.0; 3]);
    }

    #[test]
    fn converts_fifteen_valve_parts_without_changing_joint_indices() {
        let kit_rotation = Quat::from_rotation_y(0.3);
        let names: Vec<_> = RAGDOLL_BONE_NAMES.into_iter().map(str::to_owned).collect();
        let mut bind = vec![
            NativeBoneTransform {
                translation: [10.0, 20.0, 30.0],
                ..NativeBoneTransform::IDENTITY
            };
            names.len()
        ];
        bind[HIP_L].rotation = kit_rotation.to_array();
        let rig = RagdollRig::from_kit_skeleton(&NativeKitSkeleton {
            path: "worldmodel.vnmskel".to_owned(),
            parents: vec![None; names.len()],
            names,
            bind,
            secondary_mounts: BTreeMap::new(),
        })
        .unwrap();
        let offset = Vec3::new(2.0, -3.0, 4.0);
        let rotation = Quat::from_rotation_z(1.1);
        let joint_rotation = Quat::from_rotation_x(0.5);
        let point = |p| kit_rotation.conjugate() * (offset + rotation * p);
        let slots = [
            HIP_L, KNEE_L, HIP_R, KNEE_R, HEAD, PELVIS, CHEST, SHOULDER_L, ELBOW_L, SHOULDER_R,
            ELBOW_R, HAND_L, HAND_R, ANKLE_L, ANKLE_R,
        ];
        let capsule = NativeRagdollCapsule {
            start: [1.0, 0.0, 0.0],
            end: [8.0, 0.0, 0.0],
            radius: 2.0,
        };
        let sphere = NativeRagdollSphere {
            center: [0.0, 1.0, 0.0],
            radius: 3.0,
        };
        let hull = [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z];
        // Parent by child part index. The pelvis (part 5) is the root.
        let pairs: Vec<_> = [5, 0, 5, 2, 6, 5, 5, 6, 7, 6, 9, 8, 10, 1, 3]
            .into_iter()
            .enumerate()
            .filter(|&(child, _)| child != 5)
            .map(|(child, parent)| [parent, child as u16])
            .collect();
        let mut native = NativeRagdollPhysics {
            bodies: slots
                .iter()
                .map(|&slot| NativeRagdollBody {
                    bone_name: RAGDOLL_BONE_NAMES[slot].to_ascii_uppercase(),
                    mass: 1.0 + slot as f32,
                    dynamics: NativeRagdollDynamics {
                        inertia_scale: 4.0,
                        linear_damping: 0.0,
                        angular_damping: 2.0,
                        friction: 0.8,
                        restitution: 0.25,
                    },
                    bind_translation: (Vec3::new(10.0, 20.0, 30.0) + offset).to_array(),
                    bind_rotation: rotation.to_array(),
                    capsules: vec![capsule.clone()],
                    spheres: vec![sphere.clone()],
                    hull_points: vec![hull.map(|v| v.to_array()).to_vec()],
                })
                .collect(),
            joints: pairs
                .iter()
                .map(|&[parent_body, child_body]| {
                    let hinge = matches!(child_body, 1 | 3);
                    NativeRagdollJoint {
                        parent_body,
                        child_body,
                        kind: if hinge {
                            NativeRagdollJointKind::Revolute
                        } else {
                            NativeRagdollJointKind::Conical
                        },
                        parent_frame_pos: [1.0, 0.0, 0.0],
                        parent_frame_rot: joint_rotation.to_array(),
                        child_frame_pos: [0.0, 1.0, 0.0],
                        child_frame_rot: joint_rotation.to_array(),
                        swing_limit_rad: (!hinge).then_some([0.0, 0.25]),
                        twist_limit_rad: Some([-0.5, 1.25]),
                        friction: 0.0,
                        linear_damping_ratio: 0.0,
                        angular_damping_ratio: 0.0,
                    }
                })
                .collect(),
            disabled_collision_pairs: pairs.clone(),
        };

        let spec = RagdollPhysicsSpec::from_native(&native, &rig).unwrap();
        for ((body, &bone), part) in spec.bodies.iter().zip(&slots).zip(&native.bodies) {
            assert_eq!((body.bone, body.mass), (bone, part.mass));
            assert_eq!(body.dynamics, Some(part.dynamics));
        }
        let pairs: Vec<_> = pairs.iter().map(|pair| pair.map(usize::from)).collect();
        assert_eq!(spec.disabled_collision_pairs, pairs);
        let shapes = spec.bodies[0].shapes.as_slice();
        let [
            Capsule { start, end, radius },
            Sphere {
                center,
                radius: ball,
            },
            ConvexHull { vertices },
        ] = shapes
        else {
            panic!("part collider sequence changed");
        };
        assert_eq!((*radius, *ball), (2.0, 3.0));
        assert!(start.abs_diff_eq(point(Vec3::X), 1e-5));
        assert!(end.abs_diff_eq(point(8.0 * Vec3::X), 1e-5));
        assert!(center.abs_diff_eq(point(Vec3::Y), 1e-5));
        for (vertex, original) in vertices.iter().zip(hull) {
            assert!(vertex.abs_diff_eq(point(original), 1e-5));
        }
        let cone = spec.joints[0];
        assert_eq!([cone.parent, cone.child], [5, 0]);
        assert!(cone.child_frame.anchor.abs_diff_eq(point(Vec3::Y), 1e-5));
        let expected_frame = kit_rotation.conjugate() * rotation * joint_rotation;
        assert!((cone.child_frame.rotation * Vec3::X).abs_diff_eq(expected_frame * Vec3::Z, 1e-5));
        let expected_anchor = offset + rotation * Vec3::X;
        assert!(cone.parent_frame.anchor.abs_diff_eq(expected_anchor, 1e-5));
        let RagdollJointLimits::Cone { swing, twist } = cone.limits else {
            panic!("expected cone")
        };
        assert_eq!((swing, twist), (Some([0.0, 0.25]), Some([-0.5, 1.25])));
        let RagdollJointLimits::Hinge { angle } = spec.joints[1].limits else {
            panic!("expected hinge")
        };
        assert_eq!(angle, Some([-0.5, 1.25]));
        let hinge = spec.joints[1];
        let parent_axis = kit_rotation * hinge.parent_frame.rotation * Vec3::X;
        let child_axis = hinge.child_frame.rotation * Vec3::X;
        assert!(parent_axis.abs_diff_eq(rotation * joint_rotation * Vec3::Z, 1e-5));
        assert!(child_axis.abs_diff_eq(parent_axis, 1e-5));
        native.joints[0].child_body = 15;
        assert!(RagdollPhysicsSpec::from_native(&native, &rig).is_none());
    }

    #[test]
    fn grenade_release_triggers_3p_throw_and_survives_auto_switch_deploy() {
        use super::{ViewportSession, WeaponActionKind, resolve_player_action_and_flinch};
        use crate::{gpu::GpuContext, pipelines::PipelineSet, scene::RenderPlayerState};

        let gpu = GpuContext::new(None).expect("headless GPU");
        let pipelines = PipelineSet::new(&gpu);
        let mut session = ViewportSession::new(
            &gpu,
            &pipelines,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            None,
            0,
            None,
            0,
        );
        let mut player = RenderPlayerState {
            id: "p1".to_owned(),
            alive: true,
            weapon_item_def: Some(45),
            pin_pulled: true,
            throw_strength: Some(0.2),
            ..Default::default()
        };
        let (a1, _) = resolve_player_action_and_flinch(&mut session, &player, 100.0, 64.0);
        assert_eq!(a1.unwrap().kind, WeaponActionKind::GrenadePullpin);

        // Release pin on next tick -> transitions to underhand GrenadeThrow.
        player.pin_pulled = false;
        let (a2, _) = resolve_player_action_and_flinch(&mut session, &player, 102.0, 64.0);
        assert_eq!(
            a2.unwrap().kind,
            WeaponActionKind::GrenadeThrow { underhand: true }
        );

        // Auto-switch to AK-47 2 ticks later (< 0.28s) must NOT clobber the active throw with Deploy.
        player.weapon_item_def = Some(7);
        let (a3, _) = resolve_player_action_and_flinch(&mut session, &player, 104.0, 64.0);
        assert_eq!(
            a3.unwrap().kind,
            WeaponActionKind::GrenadeThrow { underhand: true }
        );
    }
}
