//! Cosmetic agent/weapon model resolution, secondary weapon skinning, and actor bone upload.

use std::collections::HashMap;

use glam::{Mat4, Quat, Vec3};

use crate::{
    actor_cosmetics_gpu::{
        ActorCosmeticsCache, AgentCacheKey, GpuCosmeticModel, WeaponCacheKey,
    },
    animation_rig::{ActiveWeaponTracks, AnimRig},
    scene::{
        RenderCharmState, RenderPaintState, RenderPlayerState, RenderStickerState,
        weapon_name_to_item_def,
    },
};

use super::{
    NativeSceneEngine,
    targets::build_actor_frame_bg,
    types::{DEFAULT_CT_AGENT_DEF, DEFAULT_T_AGENT_DEF, ModelRef, pack_stickers},
};

impl NativeSceneEngine {
    /// Uploads up to `max_uploads` background-decoded cosmetic models into the GPU cache.
    pub(super) fn drain_ready_cosmetics(&mut self, max_uploads: usize) -> usize {
        self.async_cosmetics.drain_ready(
            &mut self.cosmetics_cache,
            &self.gpu,
            &self.pipelines.actor_pbr,
            max_uploads,
        )
    }

    pub(super) fn rebind_all_actor_ibl(&mut self) {
        if let Some(m) = self.default_ct_agent.as_mut() {
            m.rebind_ibl(&self.gpu.device, &self.pipelines.actor_pbr);
        }
        if let Some(m) = self.default_t_agent.as_mut() {
            m.rebind_ibl(&self.gpu.device, &self.pipelines.actor_pbr);
        }
        for wpn in self.default_weapons.values_mut() {
            wpn.rebind_ibl(&self.gpu.device, &self.pipelines.actor_pbr);
        }
        self.cosmetics_cache
            .rebind_all_ibl(&self.gpu.device, &self.pipelines.actor_pbr);
    }

    pub(super) fn resolve_model_ref(&self, r: &ModelRef) -> Option<&GpuCosmeticModel> {
        resolve_model_ref_parts(
            self.default_ct_agent.as_ref(),
            self.default_t_agent.as_ref(),
            &self.default_weapons,
            &self.cosmetics_cache,
            r,
        )
    }

    fn lookup_default_weapon(&self, raw: &str) -> Option<&GpuCosmeticModel> {
        let lower = raw.to_ascii_lowercase();
        if let Some(m) = self.default_weapons.get(&lower) {
            return Some(m);
        }
        let prefixed = if lower.starts_with("weapon_") {
            lower
        } else {
            format!("weapon_{lower}")
        };
        self.default_weapons.get(&prefixed)
    }

    /// Resolves (lazily loading from VPK if custom cosmetics are present) the agent model for `player`.
    pub(super) fn resolve_player_agent(
        &mut self,
        player: &RenderPlayerState,
        first_person: bool,
    ) -> Option<ModelRef> {
        let is_ct = player.team.eq_ignore_ascii_case("ct");
        let has_custom = first_person
            || player.character_def.is_some()
            || player.mesh_group_mask.is_some()
            || player.glove.is_some();

        if has_custom && let Some(store) = self.asset_store.clone() {
            let char_def = player
                .character_def
                .and_then(|v| u16::try_from(v).ok())
                .filter(|&v| v > 0 && v < 65535)
                .unwrap_or(if is_ct {
                    DEFAULT_CT_AGENT_DEF
                } else {
                    DEFAULT_T_AGENT_DEF
                });
            let glove = player.glove.as_ref().and_then(|g| {
                u16::try_from(g.item_def).ok().map(|item_def| {
                    vibe_cs_source_assets::GloveSpec {
                        item_def,
                        paint: g.resolved_paint(),
                    }
                })
            });
            let key = AgentCacheKey::new(char_def, player.mesh_group_mask, glove, first_person);
            if self.cosmetics_cache.get_agent(key).is_some() {
                return Some(ModelRef::CachedAgent(key));
            }
            if self.sync_cosmetic_loads {
                if self
                    .cosmetics_cache
                    .get_or_load_agent(&self.gpu, &self.pipelines.actor_pbr, &store, key)
                    .is_ok()
                {
                    return Some(ModelRef::CachedAgent(key));
                }
            } else {
                self.async_cosmetics.enqueue_agent(store, key);
            }
        }

        if first_person {
            return None;
        }
        if is_ct {
            self.default_ct_agent.as_ref().map(|_| ModelRef::DefaultCt)
        } else {
            self.default_t_agent.as_ref().map(|_| ModelRef::DefaultT)
        }
    }

    /// Resolves (lazily loading from VPK when painted/stickered/FP) the weapon model.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn resolve_weapon_model(
        &mut self,
        weapon_name: Option<&str>,
        item_def: Option<u32>,
        paint: Option<&RenderPaintState>,
        stickers: &[RenderStickerState],
        stattrak: Option<u32>,
        nametag: Option<&str>,
        charm: Option<&RenderCharmState>,
        first_person: bool,
    ) -> Option<ModelRef> {
        let resolved_item = item_def
            .and_then(|v| u16::try_from(v).ok())
            .filter(|&v| v > 0)
            .or_else(|| weapon_name.and_then(weapon_name_to_item_def));

        let has_cosmetics = first_person
            || paint.is_some()
            || !stickers.is_empty()
            || stattrak.is_some()
            || nametag.is_some()
            || charm.is_some();

        if has_cosmetics
            && let Some(item) = resolved_item
            && let Some(store) = self.asset_store.clone()
        {
            let paint_arg = paint.map(|p| vibe_cs_source_assets::PaintSpec {
                kit: p.kit,
                seed: p.seed,
                wear: p.wear,
            });
            let sticker_arr = pack_stickers(stickers);
            let charm_arg = charm.map(|c| vibe_cs_source_assets::CharmSpec {
                id: c.id,
                seed: c.seed,
                anchor: c.anchor,
            });
            let key = WeaponCacheKey::new(
                item,
                paint_arg,
                sticker_arr,
                stattrak.is_some(),
                nametag,
                charm_arg,
                first_person,
            );
            if let Some(model) = self.cosmetics_cache.get_weapon_mut(key) {
                if let Some(kills) = stattrak {
                    model.update_stattrak(&self.gpu.queue, kills);
                }
                return Some(ModelRef::CachedWeapon(key));
            }
            if self.sync_cosmetic_loads {
                if let Ok(model) = self.cosmetics_cache.get_or_load_weapon(
                    &self.gpu,
                    &self.pipelines.actor_pbr,
                    &store,
                    key,
                ) {
                    if let Some(kills) = stattrak {
                        model.update_stattrak(&self.gpu.queue, kills);
                    }
                    return Some(ModelRef::CachedWeapon(key));
                }
            } else {
                self.async_cosmetics.enqueue_weapon(store, key);
            }
        }

        if let Some(name) = weapon_name
            && self.lookup_default_weapon(name).is_some()
        {
            return Some(ModelRef::DefaultWeapon(name.to_ascii_lowercase()));
        }
        None
    }

    /// Uploads `actor_bones_scratch` and `prev_actor_bones_scratch` to GPU storage buffers.
    pub(super) fn upload_actor_bones(&mut self) {
        if self.actor_bones_scratch.is_empty() {
            return;
        }
        if self.actor_bones_scratch.len() > self.actor_bones_cap {
            let new_cap = self.actor_bones_scratch.len().next_power_of_two();
            let byte_size = (new_cap * std::mem::size_of::<[[f32; 4]; 4]>()) as u64;
            self.actor_bones_buf = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("actor-skin-bones"),
                size: byte_size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.prev_actor_bones_buf = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("actor-prev-skin-bones"),
                size: byte_size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let sky_view = self
                .map
                .as_ref()
                .map_or(&self.fallback_cube_view, |m| &m.sky_cube_view);
            self.actor_frame_bg = build_actor_frame_bg(
                &self.gpu.device,
                &self.pipelines.actor_pbr.frame_bgl,
                &self.actor_frame_uniform_buf,
                sky_view,
                &self.dummy_depth_view,
                &self.actor_samp_repeat,
                &self.actor_samp_clamp,
                &self.actor_samp_shadow,
                &self.actor_bones_buf,
            );
            self.actor_shadow_skin_bg =
                self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("actor-shadow-skin-bg"),
                    layout: self.shadows.actor_skin_bgl(),
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.actor_bones_buf.as_entire_binding(),
                    }],
                });
            self.actor_bones_cap = new_cap;
        }
        self.gpu.queue.write_buffer(
            &self.actor_bones_buf,
            0,
            bytemuck::cast_slice(&self.actor_bones_scratch),
        );
        if self.prev_actor_bones_scratch.len() == self.actor_bones_scratch.len() {
            self.gpu.queue.write_buffer(
                &self.prev_actor_bones_buf,
                0,
                bytemuck::cast_slice(&self.prev_actor_bones_scratch),
            );
        }
    }
}

pub(super) fn resolve_model_ref_parts<'a>(
    default_ct: Option<&'a GpuCosmeticModel>,
    default_t: Option<&'a GpuCosmeticModel>,
    default_weapons: &'a HashMap<String, GpuCosmeticModel>,
    cosmetics_cache: &'a ActorCosmeticsCache,
    r: &ModelRef,
) -> Option<&'a GpuCosmeticModel> {
    match r {
        ModelRef::DefaultCt => default_ct,
        ModelRef::DefaultT => default_t,
        ModelRef::DefaultWeapon(name) => {
            let lower = name.to_ascii_lowercase();
            if let Some(m) = default_weapons.get(&lower) {
                return Some(m);
            }
            let prefixed = if lower.starts_with("weapon_") {
                lower
            } else {
                format!("weapon_{lower}")
            };
            default_weapons.get(&prefixed)
        }
        ModelRef::CachedAgent(key) => cosmetics_cache.peek_agent(*key),
        ModelRef::CachedWeapon(key) => cosmetics_cache.peek_weapon(*key),
    }
}

pub(super) fn evaluate_cosmetic_weapon_skin(
    rig: &AnimRig,
    wpn: &GpuCosmeticModel,
    tracks: &ActiveWeaponTracks,
    weapon_world: Mat4,
    charm_accel: Vec3,
) -> (Vec<Mat4>, Vec<[[f32; 4]; 4]>) {
    let bone_count = wpn.bone_names.len().max(1);
    let mut local = wpn.bone_bind.clone();
    if local.is_empty() {
        return (
            vec![Mat4::IDENTITY],
            vec![weapon_world.to_cols_array_2d()],
        );
    }

    if let Some((rig_id, rig_skel)) = wpn
        .rig
        .as_deref()
        .and_then(|path| rig.kit.skeleton_by_path(path))
    {
        let find_sec = |clip_name: Option<&str>| -> Option<&vibe_cs_source_assets::NativePoseTrack> {
            fn walk(
                track: &vibe_cs_source_assets::NativePoseTrack,
                target_rig: usize,
            ) -> Option<&vibe_cs_source_assets::NativePoseTrack> {
                if track.skeleton_id == target_rig {
                    return Some(track);
                }
                track.secondary.iter().find_map(|c| walk(c, target_rig))
            }
            rig.kit.action_clips.get(clip_name?).and_then(|root| walk(root, rig_id))
        };
        let sec1 = find_sec(tracks.first_clip.as_deref()).filter(|t| !t.frames.is_empty());
        let sec2 = find_sec(tracks.second_clip.as_deref()).filter(|t| !t.frames.is_empty());

        let sample_pair = |frames: &[Vec<vibe_cs_source_assets::NativeBoneTransform>],
                           phase: f32,
                           bone_idx: usize|
         -> Option<vibe_cs_source_assets::NativeBoneTransform> {
            let max_f = frames.len() - 1;
            let f = phase.clamp(0.0, 1.0) * max_f as f32;
            let low = (f.floor() as usize).min(max_f);
            let high = (low + 1).min(max_f);
            let frac = if high == low { 0.0 } else { (f - low as f32).clamp(0.0, 1.0) };
            let a = *frames[low].get(bone_idx)?;
            if high == low {
                return Some(a);
            }
            let b = *frames[high].get(bone_idx)?;
            let qa = Quat::from_array(a.rotation).normalize();
            let mut qb = Quat::from_array(b.rotation).normalize();
            if qa.dot(qb) < 0.0 {
                qb = -qb;
            }
            Some(vibe_cs_source_assets::NativeBoneTransform {
                rotation: qa.slerp(qb, frac).to_array(),
                translation: [
                    a.translation[0] + (b.translation[0] - a.translation[0]) * frac,
                    a.translation[1] + (b.translation[1] - a.translation[1]) * frac,
                    a.translation[2] + (b.translation[2] - a.translation[2]) * frac,
                ],
                scale: a.scale + (b.scale - a.scale) * frac,
            })
        };

        if sec1.is_some() || sec2.is_some() {
            let w1 = if sec1.is_some() { tracks.first_weight.clamp(0.0, 1.0) } else { 0.0 };
            let w2 = if sec2.is_some() { tracks.second_weight.clamp(0.0, 1.0) } else { 0.0 };
            let total_w = (w1 + w2).clamp(0.0, 1.0);
            if total_w > 1e-4 {
                for (i, bname) in wpn.bone_names.iter().enumerate() {
                    if let Some(r_idx) = rig_skel.bone(bname)
                        && let Some(&sb) = rig_skel.bind.get(r_idx)
                    {
                        let mut t = [0.0f32; 3];
                        let mut q = [0.0f32; 4];
                        let mut s = 0.0f32;
                        let mut accum = |tr: vibe_cs_source_assets::NativeBoneTransform, w: f32| {
                            if w <= 1e-6 {
                                return;
                            }
                            t[0] += tr.translation[0] * w;
                            t[1] += tr.translation[1] * w;
                            t[2] += tr.translation[2] * w;
                            let dot = q[0] * tr.rotation[0]
                                + q[1] * tr.rotation[1]
                                + q[2] * tr.rotation[2]
                                + q[3] * tr.rotation[3];
                            let sw = if dot < 0.0 { -w } else { w };
                            q[0] += tr.rotation[0] * sw;
                            q[1] += tr.rotation[1] * sw;
                            q[2] += tr.rotation[2] * sw;
                            q[3] += tr.rotation[3] * sw;
                            s += tr.scale * w;
                        };
                        if let Some(t1) = sec1
                            && let Some(p1) = sample_pair(&t1.frames, tracks.first_phase, r_idx)
                        {
                            accum(p1, w1);
                        }
                        if let Some(t2) = sec2
                            && let Some(p2) = sample_pair(&t2.frames, tracks.second_phase, r_idx)
                        {
                            accum(p2, w2);
                        }
                        if total_w < 0.999 {
                            accum(sb, 1.0 - total_w);
                        }
                        let inv_w = 1.0 / (total_w.max(1.0));
                        let raw_q = Quat::from_array(q);
                        let sp_rot = if raw_q.length_squared() > 1e-8 {
                            raw_q.normalize()
                        } else {
                            Quat::IDENTITY
                        };
                        for (axis, &val) in t.iter().enumerate() {
                            local[i].translation[axis] += val * inv_w - sb.translation[axis];
                        }
                        let q_dst = Quat::from_array(wpn.bone_bind[i].rotation).normalize();
                        let q_sb = Quat::from_array(sb.rotation).normalize();
                        local[i].rotation = ((q_dst * q_sb.conjugate()) * sp_rot).normalize().to_array();
                        let s_bind = sb.scale.max(1e-4);
                        local[i].scale = wpn.bone_bind[i].scale * (s * inv_w).max(1e-3) / s_bind;
                    }
                }
            }
        }
    }

    let mut world = vec![Mat4::IDENTITY; bone_count];
    for i in 0..bone_count {
        let m = local[i];
        let q = Quat::from_array(m.rotation).normalize();
        let s = if m.scale.is_finite() && m.scale > 0.001 {
            m.scale
        } else {
            1.0
        };
        let lm = Mat4::from_scale_rotation_translation(
            Vec3::splat(s),
            q,
            Vec3::from_array(m.translation),
        );
        world[i] = wpn
            .bone_parents
            .get(i)
            .copied()
            .flatten()
            .and_then(|p| world.get(p).copied())
            .map_or(lm, |pm| pm * lm);
    }

    if let Some(charm) = &wpn.charm_swing {
        let parent_m = charm
            .parent_bone
            .and_then(|p| world.get(p).copied())
            .unwrap_or(Mat4::IDENTITY);
        let delta = charm.evaluate_delta(weapon_world * parent_m, charm_accel);
        if let Some(slot) = world.get_mut(charm.bone_index) {
            *slot = parent_m * delta * (parent_m.inverse() * *slot);
        }
    }

    let palette = (0..bone_count)
        .map(|i| {
            let inv = wpn.inverse_binds.get(i).copied().unwrap_or(Mat4::IDENTITY);
            (weapon_world * world[i] * inv).to_cols_array_2d()
        })
        .collect();
    (world, palette)
}
