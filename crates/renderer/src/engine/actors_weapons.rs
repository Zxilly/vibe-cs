//! Stage 3b: queueing third-person agent skinning, held/secondary weapons, dropped weapons, and C4.

use std::collections::HashMap;

use glam::{Mat4, Vec3};

use crate::{
    animation_rig::{AnimRig, EvaluatedPlayerPose, SecondaryMountSlot, dropped_weapon_world_matrix},
    camera::{source_angles_to_forward, source_to_world},
    scene::{RenderPlayerState, SceneFrameSnapshot, weapon_name_to_item_def},
    shadows_gpu::ShadowCasterBounds,
};

use super::{
    NativeSceneEngine,
    cosmetics::evaluate_cosmetic_weapon_skin,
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
    ) -> (Option<Vec<Mat4>>, Option<Vec<String>>) {
        let Some(a_ref) = agent_ref else {
            return (None, None);
        };
        let (parents, binds, invs, bone_names) = {
            let m = self.resolve_model_ref(&a_ref).expect("agent model exists");
            (
                m.bone_parents.clone(),
                m.bone_bind.clone(),
                m.inverse_binds.clone(),
                m.bone_names.clone(),
            )
        };
        let skel_map: Vec<Option<usize>> = bone_names
            .iter()
            .map(|n| rig.bone_index.get(&n.to_ascii_lowercase()).copied())
            .collect();
        let (mw, palette) =
            rig.build_agent_skin_palette(pose, &parents, &binds, &skel_map, &invs);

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
            model: a_ref,
            base_slot,
            bone_count: palette.len() as u32,
            entity_key: hash_u64(&("agent", &player.id)),
        });
        dynamic_casters.push(ShadowCasterBounds {
            center: source_to_world(player.position) + Vec3::Y * 36.0,
            radius: 40.0,
        });
        (Some(mw), Some(bone_names))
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
        let charm_accel = self
            .sessions
            .get(viewport_id)
            .map_or(Vec3::ZERO, |s| s.charm_inertia.accumulated_impulse(&player.id));
        if let Some(w_ref) = self.resolve_weapon_model(
            player.weapon.as_deref(),
            player.weapon_item_def,
            player.weapon_paint.as_ref(),
            &player.weapon_stickers,
            player.weapon_stattrak,
            player.weapon_nametag.as_deref(),
            player.weapon_charm.as_ref(),
            false,
        ) && let Some(wpn) = self.resolve_model_ref(&w_ref)
        {
            let hand_r_m = rig
                .weapon_hand_r
                .and_then(|idx| pose.world_bones.get(idx).copied())
                .unwrap_or(Mat4::IDENTITY);
            let weapon_world = pose.player_world * hand_r_m * wpn.attach_inv_bind;

            let (wpn_world_bones, wpn_palette) = if let Some(split) = &wpn.dual_grip
                && let Some(hand_l_m) = rig
                    .weapon_hand_l
                    .and_then(|idx| pose.world_bones.get(idx).copied())
            {
                let left_m = pose.player_world * hand_l_m * wpn.attach_inv_bind;
                let pal: Vec<[[f32; 4]; 4]> = split
                    .bone_sides
                    .iter()
                    .map(|&side| {
                        if side < 0 {
                            left_m.to_cols_array_2d()
                        } else {
                            weapon_world.to_cols_array_2d()
                        }
                    })
                    .collect();
                (vec![Mat4::IDENTITY; wpn.bone_names.len().max(1)], pal)
            } else {
                evaluate_cosmetic_weapon_skin(
                    rig,
                    wpn,
                    &pose.weapon_tracks,
                    weapon_world,
                    charm_accel,
                )
            };

            let eject = wpn
                .world_attachment_matrix("weapon_eject", &wpn_world_bones, weapon_world)
                .or_else(|| wpn.world_attachment_matrix("shell_eject", &wpn_world_bones, weapon_world));
            if let Some(muzzle_m) =
                wpn.world_attachment_matrix("muzzle_flash", &wpn_world_bones, weapon_world)
            {
                player_muzzle_transforms.insert(
                    player.id.clone(),
                    crate::fx_gpu::WeaponAttachmentTransforms { muzzle: muzzle_m, eject },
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
                model: w_ref,
                base_slot,
                bone_count: wpn_palette.len() as u32,
                entity_key: hash_u64(&("held", &player.id, player.weapon_item_def, &player.weapon)),
            });
        }
    }

    /// Queues holstered primary/pistol/grenade/C4 mounts on a living player.
    pub(super) fn queue_player_secondary_weapons(
        &mut self,
        rig: &AnimRig,
        pose: &EvaluatedPlayerPose,
        player: &RenderPlayerState,
        agent_model_world: Option<&[Mat4]>,
        agent_bone_names: Option<&[String]>,
        queued_draws: &mut Vec<QueuedCosmetic>,
    ) {
        let active_item_def = player
            .weapon_item_def
            .and_then(|v| u16::try_from(v).ok())
            .or_else(|| player.weapon.as_deref().and_then(weapon_name_to_item_def));
        let mut mounted_primary = false;
        let mut mounted_pistol = false;
        let mut mounted_c4 = false;
        let mut grenade_slot_idx = 0usize;

        for inv in &player.inventory {
            if inv.active || Some(inv.item_def as u16) == active_item_def {
                continue;
            }
            let slot = match inv.item_def {
                7 | 8 | 9 | 10 | 11 | 13 | 14 | 16 | 17 | 19 | 23..=29 | 33..=35 | 38..=40 | 60
                    if !mounted_primary =>
                {
                    mounted_primary = true;
                    Some(SecondaryMountSlot::Primary)
                }
                1..=4 | 30 | 32 | 36 | 61 | 63 | 64 if !mounted_pistol => {
                    mounted_pistol = true;
                    Some(SecondaryMountSlot::Pistol)
                }
                49 if !mounted_c4 => {
                    mounted_c4 = true;
                    Some(SecondaryMountSlot::Bomb)
                }
                43..=48 if grenade_slot_idx < 3 => {
                    let s = [
                        SecondaryMountSlot::GrenadeLeft,
                        SecondaryMountSlot::GrenadeCenter,
                        SecondaryMountSlot::GrenadeRight,
                    ][grenade_slot_idx];
                    grenade_slot_idx += 1;
                    Some(s)
                }
                _ => None,
            };
            if let Some(mount_slot) = slot
                && let Some(sec_ref) = self.resolve_weapon_model(
                    inv.name.as_deref(),
                    Some(inv.item_def),
                    inv.paint.as_ref(),
                    &inv.stickers,
                    inv.stattrak,
                    inv.nametag.as_deref(),
                    inv.charm.as_ref(),
                    false,
                )
                && let Some(sec_wpn) = self.resolve_model_ref(&sec_ref)
            {
                let mount_mat = rig.secondary_mount_world_matrix(
                    pose,
                    mount_slot,
                    agent_model_world,
                    agent_bone_names,
                    sec_wpn.attach_inv_bind,
                );
                let bone_count = sec_wpn.bone_names.len().max(1);
                let base_slot = self.actor_bones_scratch.len() as u32;
                for _ in 0..bone_count {
                    self.actor_bones_scratch.push(mount_mat.to_cols_array_2d());
                }
                queued_draws.push(QueuedCosmetic {
                    model: sec_ref,
                    base_slot,
                    bone_count: bone_count as u32,
                    entity_key: hash_u64(&("sec", &player.id, inv.item_def, grenade_slot_idx)),
                });
            }
        }

        // Mount C4 on back if `player.has_c4` and not currently held or already mounted from inventory.
        if player.has_c4
            && !mounted_c4
            && active_item_def != Some(49)
            && let Some(c4_ref) = self.resolve_weapon_model(
                Some("weapon_c4"),
                Some(49),
                None,
                &[],
                None,
                None,
                None,
                false,
            )
            && let Some(c4_model) = self.resolve_model_ref(&c4_ref)
        {
            let mount_mat = rig.secondary_mount_world_matrix(
                pose,
                SecondaryMountSlot::Bomb,
                agent_model_world,
                agent_bone_names,
                c4_model.attach_inv_bind,
            );
            let bone_count = c4_model.bone_names.len().max(1);
            let base_slot = self.actor_bones_scratch.len() as u32;
            for _ in 0..bone_count {
                self.actor_bones_scratch.push(mount_mat.to_cols_array_2d());
            }
            queued_draws.push(QueuedCosmetic {
                model: c4_ref,
                base_slot,
                bone_count: bone_count as u32,
                entity_key: hash_u64(&("c4-back", &player.id)),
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
            if let Some(w_ref) = self.resolve_weapon_model(
                dropped.weapon.as_deref(),
                dropped.item_def,
                dropped.paint.as_ref(),
                &[],
                None,
                None,
                None,
                false,
            ) && let Some(wpn) = self.resolve_model_ref(&w_ref)
            {
                let mat = dropped_weapon_world_matrix(
                    dropped.position,
                    dropped.angles,
                    wpn.attach_inv_bind,
                );
                let bone_count = wpn.bone_names.len().max(1);
                let base_slot = self.actor_bones_scratch.len() as u32;
                for _ in 0..bone_count {
                    self.actor_bones_scratch.push(mat.to_cols_array_2d());
                }
                queued_draws.push(QueuedCosmetic {
                    model: w_ref,
                    base_slot,
                    bone_count: bone_count as u32,
                    entity_key: hash_u64(&("drop", drop_idx, dropped.item_def, &dropped.weapon)),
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
            )
            && let Some(c4_model) = self.resolve_model_ref(&c4_ref)
        {
            let mat = dropped_weapon_world_matrix(
                [bomb.position[0], bomb.position[1], bomb.position[2] + 2.0],
                [0.0, 0.0, 0.0],
                c4_model.attach_inv_bind,
            );
            let bone_count = c4_model.bone_names.len().max(1);
            let base_slot = self.actor_bones_scratch.len() as u32;
            for _ in 0..bone_count {
                self.actor_bones_scratch.push(mat.to_cols_array_2d());
            }
            queued_draws.push(QueuedCosmetic {
                model: c4_ref,
                base_slot,
                bone_count: bone_count as u32,
                entity_key: hash_u64(&("world-c4", &bomb.phase)),
            });
        }
    }
}
