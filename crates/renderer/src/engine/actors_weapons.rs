//! Stage 3b: queueing third-person agent skinning, held/secondary weapons, dropped weapons, and C4.

use std::collections::HashMap;

use glam::{Mat4, Vec3};

use crate::{
    animation_rig::{AnimRig, EvaluatedPlayerPose, dropped_weapon_world_matrix},
    camera::{source_angles_to_forward, source_to_world},
    scene::{RenderPlayerState, SceneFrameSnapshot, weapon_name_to_item_def},
    shadows_gpu::ShadowCasterBounds,
};

use super::{
    NativeSceneEngine,
    cosmetics::{evaluate_cosmetic_weapon_skin, resolve_model_ref_parts},
    mount_select::{DEFUSER_ITEM_NAME, MountedItem, select_secondary_mounts},
    types::{ModelRef, QueuedCosmetic, hash_u64},
};

impl NativeSceneEngine {
    pub(super) fn queue_player_agent_draw(
        &mut self,
        rig: &AnimRig,
        pose: &EvaluatedPlayerPose,
        player: &RenderPlayerState,
        agent_ref: Option<ModelRef>,
        queued_draws: &mut Vec<QueuedCosmetic>,
        dynamic_casters: &mut Vec<ShadowCasterBounds>,
    ) -> Option<(ModelRef, Vec<Mat4>)> {
        let a_ref = agent_ref?;
        let agent = self.resolve_model_ref(&a_ref).expect("agent model exists");
        let (mw, palette) = rig.build_agent_skin_palette(
            pose,
            &agent.bone_parents,
            &agent.bone_bind,
            &agent.bone_names,
            &agent.twist_constraints,
            &agent.inverse_binds,
        );
        let capsules = agent.ao_capsules.clone();
        self.ao_proxies.push(&capsules, pose.player_world, &mw);

        // Update raytraced eyeballs on the GPU model if applicable.
        match &a_ref {
            ModelRef::DefaultCt => {
                if let Some(m) = self.default_ct_agent.as_mut() {
                    m.update_eye_transforms(&self.gpu.queue, &mw, pose.player_world);
                }
            }
            ModelRef::DefaultT => {
                if let Some(m) = self.default_t_agent.as_mut() {
                    m.update_eye_transforms(&self.gpu.queue, &mw, pose.player_world);
                }
            }
            ModelRef::CachedAgent(key) => {
                if let Some(m) = self.cosmetics_cache.get_agent_mut(*key) {
                    m.update_eye_transforms(&self.gpu.queue, &mw, pose.player_world);
                }
            }
            _ => {}
        }

        let base_slot = self.actor_bones_scratch.len() as u32;
        self.actor_bones_scratch.extend_from_slice(&palette);
        queued_draws.push(QueuedCosmetic {
            live_player_origin: player
                .alive
                .then(|| source_to_world(player.position).to_array()),
            model: a_ref.clone(),
            base_slot,
            bone_count: palette.len() as u32,
            entity_key: hash_u64(&("agent", &player.id)),
        });
        dynamic_casters.push(ShadowCasterBounds {
            center: rig.bone_index.get("pelvis").map_or_else(
                || source_to_world(player.position) + Vec3::Y * 36.0,
                |&index| {
                    (pose.player_world * pose.world_bones[index])
                        .w_axis
                        .truncate()
                },
            ),
            radius: 40.0,
        });
        Some((a_ref, mw))
    }

    /// Queues active held weapon (including Dual Berettas) and extracts MDAT muzzle transform.
    pub(super) fn queue_player_held_weapon(
        &mut self,
        viewport_id: &str,
        rig: &AnimRig,
        pose: &EvaluatedPlayerPose,
        player: &RenderPlayerState,
        queued_draws: &mut Vec<QueuedCosmetic>,
        player_muzzle_transforms: &mut HashMap<String, crate::fx_gpu::WeaponAttachmentTransforms>,
    ) {
        let charm_accel = self.sessions.get(viewport_id).map_or(Vec3::ZERO, |s| {
            s.charm_inertia.accumulated_impulse(&player.id)
        });
        if let Some(w_ref) = self.resolve_weapon_model(
            player.weapon.as_deref(),
            player.weapon_item_def,
            player.weapon_paint.as_ref(),
            &player.weapon_stickers,
            player.weapon_stattrak,
            player.weapon_nametag.as_deref(),
            player.weapon_charm.as_ref(),
            false,
            Some(&player.team),
        ) && let Some(wpn) = self.resolve_model_ref(&w_ref)
        {
            let weapon_world =
                rig.held_weapon_world_matrix(pose, wpn.rig.as_deref(), wpn.attach_inv_bind);
            let casing = pose.weapon_tracks.casing_event(&rig.kit);
            let left = casing.is_some_and(|event| event.attachment == "shell_eject2");

            let (wpn_world_bones, wpn_palette, muzzle_base) = if let Some(split) = &wpn.dual_grip {
                let (local_world, local_pal) = evaluate_cosmetic_weapon_skin(
                    rig,
                    wpn,
                    &pose.weapon_tracks,
                    Mat4::IDENTITY,
                    charm_accel,
                );
                let sides =
                    rig.dual_grip_side_matrices(pose, split, weapon_world, &wpn.inverse_binds);
                let pal: Vec<[[f32; 4]; 4]> = local_pal
                    .into_iter()
                    .enumerate()
                    .map(|(i, cols)| {
                        let side = split.bone_sides.get(i).copied().unwrap_or(0);
                        let prefix = sides[(side + 1).clamp(0, 2) as usize];
                        (prefix * Mat4::from_cols_array_2d(&cols)).to_cols_array_2d()
                    })
                    .collect();
                (local_world, pal, sides[if left { 0 } else { 2 }])
            } else {
                let (w_bones, pal) = evaluate_cosmetic_weapon_skin(
                    rig,
                    wpn,
                    &pose.weapon_tracks,
                    weapon_world,
                    charm_accel,
                );
                (w_bones, pal, weapon_world)
            };

            let eject = casing.and_then(|event| {
                let transform = wpn
                    .world_attachment_matrix(event.attachment, &wpn_world_bones, muzzle_base)
                    .or_else(|| {
                        wpn.world_attachment_matrix("weapon_eject", &wpn_world_bones, muzzle_base)
                    })?;
                Some(crate::fx_gpu::EjectionPort { event, transform })
            });
            let muzzle = if left {
                "muzzle_flash2"
            } else {
                "muzzle_flash"
            };
            if let Some(muzzle_m) =
                wpn.world_attachment_matrix(muzzle, &wpn_world_bones, muzzle_base)
            {
                player_muzzle_transforms.insert(
                    player.id.clone(),
                    crate::fx_gpu::WeaponAttachmentTransforms {
                        muzzle: muzzle_m,
                        eject,
                    },
                );
            } else {
                // Fallback muzzle slightly forward of hand_r if model lacks MDAT attachment.
                let fwd = source_angles_to_forward(player.yaw, player.pitch);
                let fallback_pos = source_to_world(player.position)
                    + Vec3::Y * (56.0 - 14.0 * player.duck)
                    + fwd * 26.0;
                player_muzzle_transforms.insert(
                    player.id.clone(),
                    crate::fx_gpu::WeaponAttachmentTransforms {
                        muzzle: Mat4::from_translation(fallback_pos),
                        eject,
                    },
                );
            }

            let base_slot = self.actor_bones_scratch.len() as u32;
            self.actor_bones_scratch.extend_from_slice(&wpn_palette);
            queued_draws.push(QueuedCosmetic {
                live_player_origin: None,
                model: w_ref,
                base_slot,
                bone_count: wpn_palette.len() as u32,
                entity_key: hash_u64(&("held", &player.id, player.weapon_item_def, &player.weapon)),
            });
        }
    }

    /// Queues holstered primary/pistol/knife/grenade/C4/defuse-kit mounts on a living player.
    pub(super) fn queue_player_secondary_weapons(
        &mut self,
        rig: &AnimRig,
        pose: &EvaluatedPlayerPose,
        player: &RenderPlayerState,
        agent: Option<&(ModelRef, Vec<Mat4>)>,
        queued_draws: &mut Vec<QueuedCosmetic>,
    ) {
        let active_item_def = player
            .weapon_item_def
            .and_then(|v| u16::try_from(v).ok())
            .or_else(|| player.weapon.as_deref().and_then(weapon_name_to_item_def));
        let inventory: Vec<(u32, bool)> = player
            .inventory
            .iter()
            .map(|inv| (inv.item_def, inv.active))
            .collect();
        let mounts = select_secondary_mounts(
            &inventory,
            active_item_def,
            player.has_c4,
            player.has_defuser,
            player.team.eq_ignore_ascii_case("CT"),
        );

        for (slot, item) in mounts {
            let model_ref = match item {
                MountedItem::Inventory(index) => {
                    let inv = &player.inventory[index];
                    self.resolve_weapon_model(
                        inv.name.as_deref(),
                        Some(inv.item_def),
                        inv.paint.as_ref(),
                        &inv.stickers,
                        inv.stattrak,
                        inv.nametag.as_deref(),
                        inv.charm.as_ref(),
                        false,
                        Some(&player.team),
                    )
                }
                MountedItem::Bomb => self.resolve_weapon_model(
                    Some("weapon_c4"),
                    Some(49),
                    None,
                    &[],
                    None,
                    None,
                    None,
                    false,
                    None,
                ),
                MountedItem::Defuser => self.resolve_weapon_model(
                    Some(DEFUSER_ITEM_NAME),
                    None,
                    None,
                    &[],
                    None,
                    None,
                    None,
                    false,
                    None,
                ),
            };
            let Some(model_ref) = model_ref else { continue };
            let Some(model) = self.resolve_model_ref(&model_ref) else {
                continue;
            };
            let item_def = match item {
                MountedItem::Inventory(index) => Some(player.inventory[index].item_def),
                _ => None,
            };
            let mount = agent.and_then(|(key, bones)| {
                let agent = self.resolve_model_ref(key)?;
                let name = slot.attachment(item_def);
                agent
                    .world_attachment_matrix(name, bones, pose.player_world)
                    .or_else(|| {
                        if name == "primary_smg" {
                            agent.world_attachment_matrix("primary", bones, pose.player_world)
                        } else {
                            None
                        }
                    })
            });
            let mount_mat =
                mount.unwrap_or_else(|| rig.fallback_mount(pose, slot)) * model.holster_inv_bind;
            let bone_count = model.bone_names.len().max(1);
            let base_slot = self.actor_bones_scratch.len() as u32;
            for _ in 0..bone_count {
                self.actor_bones_scratch.push(mount_mat.to_cols_array_2d());
            }
            queued_draws.push(QueuedCosmetic {
                live_player_origin: None,
                model: model_ref,
                base_slot,
                bone_count: bone_count as u32,
                entity_key: hash_u64(&("mount", &player.id, slot, item)),
            });
        }
    }

    /// Queues dropped ground weapons and planted/dropped 3D C4 bomb models.
    pub(super) fn queue_world_weapons(
        &mut self,
        snapshot: &SceneFrameSnapshot,
        queued_draws: &mut Vec<QueuedCosmetic>,
    ) {
        for (drop_idx, dropped) in snapshot.dropped_weapons.iter().enumerate() {
            if !snapshot.show_utilities && matches!(dropped.item_def, Some(43..=48)) {
                continue;
            }
            if let Some(w_ref) = self.resolve_weapon_model(
                dropped.weapon.as_deref(),
                dropped.item_def,
                dropped.paint.as_ref(),
                &dropped.stickers,
                dropped.stattrak,
                dropped.nametag.as_deref(),
                dropped.charm.as_ref(),
                false,
                None,
            ) && let Some(wpn) = self.resolve_model_ref(&w_ref)
            {
                let mat = dropped_weapon_world_matrix(dropped.position, dropped.angles);
                let bone_count = wpn.bone_names.len().max(1);
                let base_slot = self.actor_bones_scratch.len() as u32;
                for _ in 0..bone_count {
                    self.actor_bones_scratch.push(mat.to_cols_array_2d());
                }
                queued_draws.push(QueuedCosmetic {
                    live_player_origin: None,
                    model: w_ref,
                    base_slot,
                    bone_count: bone_count as u32,
                    entity_key: dropped.id.as_ref().map_or_else(
                        || hash_u64(&("drop", drop_idx, dropped.item_def, &dropped.weapon)),
                        |id| hash_u64(&("drop", id)),
                    ),
                });
            }
        }

        if snapshot.show_bomb
            && let Some(bomb) = &snapshot.bomb
            && bomb.phase != "carried"
            && let Some(c4_ref) = self.resolve_weapon_model(
                Some("weapon_c4"),
                Some(49),
                None,
                &[],
                None,
                None,
                None,
                false,
                None,
            )
            && let Some(c4_model) = self.resolve_model_ref(&c4_ref)
        {
            let mat = dropped_weapon_world_matrix(
                [bomb.position[0], bomb.position[1], bomb.position[2] + 2.0],
                [0.0, 0.0, 0.0],
            );
            let bone_count = c4_model.bone_names.len().max(1);
            let base_slot = self.actor_bones_scratch.len() as u32;
            for _ in 0..bone_count {
                self.actor_bones_scratch.push(mat.to_cols_array_2d());
            }
            queued_draws.push(QueuedCosmetic {
                live_player_origin: None,
                model: c4_ref,
                base_slot,
                bone_count: bone_count as u32,
                entity_key: hash_u64(&("world-c4", &bomb.phase)),
            });
        }

        // Queue flying grenades AND resting active canisters (smoke/decoy) using their real CS2
        // VPK world models (opaque PBR + CSM shadow + per-object motion vectors in `actor-motion-3p`).
        if snapshot.show_utilities {
            for (u_idx, util) in snapshot.utilities.iter().enumerate() {
                let kind_lower = util.kind.to_ascii_lowercase();
                let is_smoke = kind_lower.contains("smoke");
                let is_decoy = kind_lower.contains("decoy");
                let is_molotov = kind_lower.contains("molo");
                if !util.flying && (!(is_smoke || is_decoy) || util.alpha <= 0.02) {
                    continue;
                }
                let w_name = if is_smoke {
                    "weapon_smokegrenade"
                } else if kind_lower.contains("flash") {
                    "weapon_flashbang"
                } else if is_molotov {
                    "weapon_molotov"
                } else if kind_lower.contains("inc") {
                    "weapon_incgrenade"
                } else if is_decoy {
                    "weapon_decoy"
                } else {
                    "weapon_hegrenade"
                };
                let Some(model) = self.resolve_weapon_model(
                    Some(w_name),
                    None,
                    None,
                    &[],
                    None,
                    None,
                    None,
                    false,
                    util.team.as_deref(),
                ) else {
                    continue;
                };
                if let Some(g_model) = resolve_model_ref_parts(
                    self.default_ct_agent.as_ref(),
                    self.default_t_agent.as_ref(),
                    &self.default_weapons,
                    &self.cosmetics_cache,
                    &model,
                ) {
                    let uid = util.id.as_deref().map_or(u_idx as u64 + 1, hash_u64);
                    let angles = util.angles.unwrap_or_else(|| {
                        grenade_tumble_angles_deg(
                            util.velocity,
                            util.age_sec,
                            uid,
                            util.flying,
                            is_molotov,
                        )
                    });
                    let pos = if util.flying {
                        util.position
                    } else {
                        [util.position[0], util.position[1], util.position[2] + 1.6]
                    };
                    let mat = dropped_weapon_world_matrix(pos, angles);
                    let bone_count = g_model.bone_names.len().max(1);
                    let base_slot = self.actor_bones_scratch.len() as u32;
                    // The entity scale stays at one. The authored thrown pose
                    // enlarges the body and folds away the pin and spoon.
                    for index in 0..bone_count {
                        let bone = g_model
                            .thrown_palette
                            .get(index)
                            .map_or(mat, |pose| mat * *pose);
                        self.actor_bones_scratch.push(bone.to_cols_array_2d());
                    }
                    queued_draws.push(QueuedCosmetic {
                        live_player_origin: None,
                        model,
                        base_slot,
                        bone_count: bone_count as u32,
                        entity_key: hash_u64(&("world-grenade", uid)),
                    });
                }
            }
        }
    }
}

/// Visual fallback orientation `[pitch, yaw, roll]` in Source degrees for flying throws and
/// resting floor canisters when CS2 demos do not record `CBaseCSGrenadeProjectile::m_angRotation`.
pub(super) fn grenade_tumble_angles_deg(
    velocity: Option<[f32; 3]>,
    age_sec: f32,
    uid: u64,
    flying: bool,
    is_bottle: bool,
) -> [f32; 3] {
    let h1 = ((uid.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as f32) / (u32::MAX as f32);
    let h2 = ((uid.wrapping_mul(0xBF58_476D_1CE4_E5B9) >> 32) as f32) / (u32::MAX as f32);
    let h3 = ((uid.wrapping_mul(0x94D0_49BB_1331_11EB) >> 32) as f32) / (u32::MAX as f32);
    let seed_yaw = h1 * 360.0 - 180.0;
    if !flying {
        // Deployed smoke / active decoy canisters lie horizontally on their side on the floor.
        return [88.0 + (h2 - 0.5) * 6.0, seed_yaw, (h3 - 0.5) * 18.0];
    }
    let vel = velocity.unwrap_or([0.0; 3]);
    let horiz = vel[0].hypot(vel[1]);
    let speed = horiz.hypot(vel[2]);
    let heading_yaw = if horiz > 12.0 {
        vel[1].atan2(vel[0]).to_degrees()
    } else {
        seed_yaw
    };
    let t = age_sec.max(0.0);
    // Damped spin rate so fast throws tumble dynamically and slow rolling grenades settle down.
    let spin_scale = (speed / 240.0).clamp(0.18, 1.15);
    let pitch_rate = if is_bottle {
        310.0 + h2 * 160.0
    } else {
        410.0 + h2 * 220.0
    };
    let yaw_rate = (h1 - 0.5) * if is_bottle { 260.0 } else { 420.0 };
    let roll_rate = if is_bottle {
        170.0 + h3 * 130.0
    } else {
        290.0 + h3 * 200.0
    };
    let pitch_base = if speed > 12.0 {
        (-vel[2]).atan2(horiz.max(1.0)).to_degrees() * 0.35
    } else {
        76.0
    };
    [
        (pitch_base + t * pitch_rate * spin_scale).rem_euclid(360.0),
        (heading_yaw + t * yaw_rate * spin_scale).rem_euclid(360.0) - 180.0,
        (h3 * 120.0 + t * roll_rate * spin_scale).rem_euclid(360.0),
    ]
}

#[cfg(test)]
mod grenade_tumble_tests {
    use super::grenade_tumble_angles_deg;

    #[test]
    fn flying_grenades_tumble_and_resting_canisters_lie_horizontal() {
        let a0 = grenade_tumble_angles_deg(Some([320.0, 40.0, 80.0]), 0.10, 42, true, false);
        let a1 = grenade_tumble_angles_deg(Some([320.0, 40.0, 80.0]), 0.35, 42, true, false);
        assert!((a1[0] - a0[0]).abs() > 15.0 && (a1[2] - a0[2]).abs() > 15.0);
        let slow = grenade_tumble_angles_deg(Some([2.0, 1.0, 0.0]), 0.50, 42, true, false);
        assert!(
            slow[0].abs() > 1.0 || slow[2].abs() > 1.0,
            "must not snap upright"
        );
        let rest = grenade_tumble_angles_deg(None, 2.0, 42, false, false);
        assert!(
            (rest[0] - 88.0).abs() <= 4.0,
            "resting canister lies horizontally"
        );
    }
}
