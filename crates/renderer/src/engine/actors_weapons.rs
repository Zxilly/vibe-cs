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
    cosmetics::evaluate_cosmetic_weapon_skin,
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
        let (mw, palette) = rig.build_agent_skin_palette(pose, &parents, &binds, &skel_map, &invs);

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
        ) && let Some(wpn) = self.resolve_model_ref(&w_ref)
        {
            let weapon_world =
                rig.held_weapon_world_matrix(pose, wpn.rig.as_deref(), wpn.attach_inv_bind);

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
                (local_world, pal, sides[2])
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

            let eject = wpn
                .world_attachment_matrix("weapon_eject", &wpn_world_bones, muzzle_base)
                .or_else(|| {
                    wpn.world_attachment_matrix("shell_eject", &wpn_world_bones, muzzle_base)
                });
            if let Some(muzzle_m) =
                wpn.world_attachment_matrix("muzzle_flash", &wpn_world_bones, muzzle_base)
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
        agent_model_world: Option<&[Mat4]>,
        agent_bone_names: Option<&[String]>,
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
                ),
            };
            let Some(model_ref) = model_ref else { continue };
            let Some(model) = self.resolve_model_ref(&model_ref) else {
                continue;
            };
            let mount_mat = rig.secondary_mount_world_matrix(
                pose,
                slot,
                agent_model_world,
                agent_bone_names,
                model.attach_inv_bind,
            );
            let bone_count = model.bone_names.len().max(1);
            let base_slot = self.actor_bones_scratch.len() as u32;
            for _ in 0..bone_count {
                self.actor_bones_scratch.push(mount_mat.to_cols_array_2d());
            }
            queued_draws.push(QueuedCosmetic {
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

        // Queue flying grenades using their real CS2 VPK world models (opaque PBR + CSM shadow +
        // per-object motion vectors in `actor-motion-3p`) instead of a procedural cylinder.
        if snapshot.show_utilities {
            for (u_idx, util) in snapshot.utilities.iter().enumerate() {
                if !util.flying {
                    continue;
                }
                let kind_lower = util.kind.to_ascii_lowercase();
                let (w_name, item_def) = if kind_lower.contains("smoke") {
                    ("weapon_smokegrenade", 45u32)
                } else if kind_lower.contains("flash") {
                    ("weapon_flashbang", 43u32)
                } else if kind_lower.contains("molo") {
                    ("weapon_molotov", 46u32)
                } else if kind_lower.contains("inc") {
                    ("weapon_incgrenade", 48u32)
                } else if kind_lower.contains("decoy") {
                    ("weapon_decoy", 47u32)
                } else {
                    ("weapon_hegrenade", 44u32)
                };
                if let Some(g_ref) = self.resolve_weapon_model(
                    Some(w_name),
                    Some(item_def),
                    None,
                    &[],
                    None,
                    None,
                    None,
                    false,
                ) && let Some(g_model) = self.resolve_model_ref(&g_ref)
                {
                    let angles = util.velocity.map_or([0.0, 0.0, 0.0], |v| {
                        let horiz = v[0].hypot(v[1]);
                        if horiz > 1.0 || v[2].abs() > 1.0 {
                            [
                                (-v[2]).atan2(horiz).to_degrees(),
                                v[1].atan2(v[0]).to_degrees(),
                                0.0,
                            ]
                        } else {
                            [0.0, 0.0, 0.0]
                        }
                    });
                    let mat =
                        dropped_weapon_world_matrix(util.position, angles, g_model.attach_inv_bind);
                    let bone_count = g_model.bone_names.len().max(1);
                    let base_slot = self.actor_bones_scratch.len() as u32;
                    for _ in 0..bone_count {
                        self.actor_bones_scratch.push(mat.to_cols_array_2d());
                    }
                    let uid = util.id.as_deref().map_or(u_idx as u64 + 1, hash_u64);
                    queued_draws.push(QueuedCosmetic {
                        model: g_ref,
                        base_slot,
                        bone_count: bone_count as u32,
                        entity_key: hash_u64(&("flying-grenade", uid)),
                    });
                }
            }
        }
    }
}
