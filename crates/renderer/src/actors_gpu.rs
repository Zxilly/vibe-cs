//! GPU upload, skeletal pose solver, and per-frame bone palette builder for real CS2 agents & weapons.

use std::{collections::HashMap, time::Instant};

use glam::{Mat4, Quat, Vec3, Vec4};
use vibe_cs_source_assets::{
    NativeActorPack, NativeBoneTransform, NativePoseClip, NativeSkinnedModel,
};
use wgpu::util::DeviceExt;

use crate::{
    camera::{CameraMode, source_to_world},
    gpu::GpuContext,
    map_gpu::{upload_fallback_textures, upload_native_texture_2d},
    pipelines::{ActorMaterialUniforms, ActorVertex, PipelineSet},
    scene::{RenderPlayerState, SceneFrameSnapshot},
};

/// Right-handed rotation mapping Source 2 Z-up `(x, y, z)` to renderer Y-up `(x, z, -y)`.
const SOURCE_TO_WORLD_MAT: Mat4 = Mat4::from_cols(
    Vec4::new(1.0, 0.0, 0.0, 0.0),
    Vec4::new(0.0, 0.0, -1.0, 0.0),
    Vec4::new(0.0, 1.0, 0.0, 0.0),
    Vec4::new(0.0, 0.0, 0.0, 1.0),
);

#[derive(Debug)]
pub struct GpuActorDraw {
    pub first_index: u32,
    pub index_count: u32,
    pub material_bg: wgpu::BindGroup,
    pub two_sided: bool,
}

#[derive(Debug)]
pub struct GpuSkinnedModel {
    pub vertex_buffer: wgpu::Buffer,
    pub index_buffer: wgpu::Buffer,
    pub draws: Vec<GpuActorDraw>,
    pub bone_count: usize,
    pub bone_parents: Vec<Option<usize>>,
    pub bone_bind: Vec<NativeBoneTransform>,
    /// Maps each model bone index to the corresponding index in the shared animation skeleton (if present).
    pub skel_map: Vec<Option<usize>>,
    pub inverse_binds: Vec<Mat4>,
    pub weapon_hand_r: Option<usize>,
    pub attach_inv_bind: Mat4,
}

#[derive(Debug)]
pub struct GpuActorPack {
    pub skeleton_names: Vec<String>,
    pub skeleton_parents: Vec<Option<usize>>,
    pub skeleton_bind: Vec<NativeBoneTransform>,
    pub spine_chain: Vec<(usize, f32)>,
    pub skel_weapon_hand_r: Option<usize>,
    pub clips: HashMap<String, NativePoseClip>,
    pub ct_agent: GpuSkinnedModel,
    pub t_agent: GpuSkinnedModel,
    pub weapons: HashMap<String, GpuSkinnedModel>,
    pub upload_ms: f64,
}

#[derive(Debug, Clone, Copy)]
pub enum ActorModelRef<'a> {
    CtAgent,
    TAgent,
    Weapon(&'a str),
}

#[derive(Debug, Clone)]
pub struct QueuedActorDraw {
    pub kind: QueuedModelKey,
    pub base_slot: u32,
}

#[derive(Debug, Clone)]
pub enum QueuedModelKey {
    CtAgent,
    TAgent,
    Weapon(String),
}

impl GpuActorPack {
    pub fn upload(gpu: &GpuContext, pipelines: &PipelineSet, pack: &NativeActorPack) -> Self {
        let start = Instant::now();
        let device = &gpu.device;
        let queue = &gpu.queue;
        let fallbacks = upload_fallback_textures(device, queue);

        let skel_index: HashMap<String, usize> = pack
            .skeleton_names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.to_ascii_lowercase(), i))
            .collect();

        let spine_weights = [
            ("spine_0", 0.30_f32),
            ("spine_1", 0.22),
            ("spine_2", 0.18),
            ("spine_3", 0.12),
        ];
        let spine_chain: Vec<(usize, f32)> = spine_weights
            .iter()
            .filter_map(|(name, w)| skel_index.get(*name).map(|&idx| (idx, *w)))
            .collect();
        let skel_weapon_hand_r = skel_index
            .get("weapon_hand_r")
            .or_else(|| skel_index.get("wpnhand_r"))
            .copied();

        let ct_agent = upload_model(
            device,
            queue,
            pipelines,
            &pack.ct_agent,
            &skel_index,
            &fallbacks,
            gpu.has_bc_compression,
        );
        let t_agent = upload_model(
            device,
            queue,
            pipelines,
            &pack.t_agent,
            &skel_index,
            &fallbacks,
            gpu.has_bc_compression,
        );

        let mut weapons = HashMap::with_capacity(pack.weapons.len());
        for (name, model) in &pack.weapons {
            weapons.insert(
                name.clone(),
                upload_model(
                    device,
                    queue,
                    pipelines,
                    model,
                    &skel_index,
                    &fallbacks,
                    gpu.has_bc_compression,
                ),
            );
        }

        let upload_ms = start.elapsed().as_secs_f64() * 1000.0;
        tracing::info!(
            weapons = weapons.len(),
            clips = pack.clips.len(),
            upload_ms = format!("{upload_ms:.1}"),
            "uploaded native CS2 skinned agents & weapons to GPU"
        );

        Self {
            skeleton_names: pack.skeleton_names.clone(),
            skeleton_parents: pack.skeleton_parents.clone(),
            skeleton_bind: pack.skeleton_bind.clone(),
            spine_chain,
            skel_weapon_hand_r,
            clips: pack.clips.clone(),
            ct_agent,
            t_agent,
            weapons,
            upload_ms,
        }
    }

    pub fn model_for(&self, key: &QueuedModelKey) -> Option<&GpuSkinnedModel> {
        match key {
            QueuedModelKey::CtAgent => Some(&self.ct_agent),
            QueuedModelKey::TAgent => Some(&self.t_agent),
            QueuedModelKey::Weapon(name) => self.weapons.get(name),
        }
    }

    /// Evaluates poses for all visible players and C4, filling `bone_matrices` and returning the
    /// queued GPU draws for the current frame.
    pub fn build_frame_draws(
        &self,
        snap: &SceneFrameSnapshot,
        camera_mode: CameraMode,
        elapsed_sec: f32,
        bone_matrices: &mut Vec<[[f32; 4]; 4]>,
    ) -> Vec<QueuedActorDraw> {
        bone_matrices.clear();
        let mut draws = Vec::with_capacity(snap.players.len() * 2 + 1);

        let is_pov_player = |id: &str| {
            camera_mode == CameraMode::Camera
                && snap.camera_pose.is_none()
                && snap.selected_player_id.as_deref() == Some(id)
        };

        if snap.show_players {
            for player in &snap.players {
                if !player.alive || is_pov_player(&player.id) {
                    continue;
                }
                let is_ct = player.team.eq_ignore_ascii_case("ct");
                let agent_key = if is_ct {
                    QueuedModelKey::CtAgent
                } else {
                    QueuedModelKey::TAgent
                };
                let agent = if is_ct { &self.ct_agent } else { &self.t_agent };

                let weapon_key = resolve_weapon_key(player.weapon.as_deref(), is_ct, &self.weapons);
                let stance = weapon_stance(weapon_key.as_deref());

                // Compute posed skeleton in Source space (Z-up, +X forward).
                let skel_world = self.evaluate_player_skeleton(player, stance, elapsed_sec);

                // Player world matrix in renderer Y-up space.
                let foot = source_to_world(player.position);
                let player_world = Mat4::from_translation(foot)
                    * Mat4::from_rotation_y(player.yaw.to_radians())
                    * SOURCE_TO_WORLD_MAT;

                // Evaluate per-bone model world matrices in Source space, then multiply by inv_bind.
                let mut model_world = vec![Mat4::IDENTITY; agent.bone_count];
                for i in 0..agent.bone_count {
                    if let Some(skel_idx) = agent.skel_map[i]
                        && let Some(&sw) = skel_world.get(skel_idx)
                    {
                        model_world[i] = sw;
                    } else {
                        let local = motion_to_mat4(agent.bone_bind[i]);
                        model_world[i] = agent.bone_parents[i]
                            .and_then(|p| model_world.get(p).copied())
                            .map_or(local, |parent_m| parent_m * local);
                    }
                }

                let base_slot = bone_matrices.len() as u32;
                for (mw, inv) in model_world.iter().zip(&agent.inverse_binds) {
                    let skin = player_world * *mw * *inv;
                    bone_matrices.push(skin.to_cols_array_2d());
                }
                draws.push(QueuedActorDraw {
                    kind: agent_key,
                    base_slot,
                });

                // Attach held 3D CS2 weapon to `weapon_hand_r`!
                if let Some(w_key) = weapon_key
                    && let Some(weapon_model) = self.weapons.get(&w_key)
                {
                    let hand_world = agent
                        .weapon_hand_r
                        .and_then(|idx| model_world.get(idx).copied())
                        .or_else(|| {
                            self.skel_weapon_hand_r
                                .and_then(|idx| skel_world.get(idx).copied())
                        });
                    if let Some(hand_m) = hand_world {
                        let w_mat = player_world * hand_m * weapon_model.attach_inv_bind;
                        let w_slot = bone_matrices.len() as u32;
                        for _ in 0..weapon_model.bone_count.max(1) {
                            bone_matrices.push(w_mat.to_cols_array_2d());
                        }
                        draws.push(QueuedActorDraw {
                            kind: QueuedModelKey::Weapon(w_key),
                            base_slot: w_slot,
                        });
                    }
                }
            }
        }

        // Real 3D C4 bomb on the ground when dropped/planted/defused.
        if snap.show_bomb
            && let Some(bomb) = &snap.bomb
            && bomb.phase != "carried"
            && let Some(c4_model) = self.weapons.get("weapon_c4")
        {
            let pos = source_to_world(bomb.position);
            let mat = Mat4::from_translation(pos + Vec3::Y * 2.5)
                * SOURCE_TO_WORLD_MAT
                * c4_model.attach_inv_bind;
            let slot = bone_matrices.len() as u32;
            for _ in 0..c4_model.bone_count.max(1) {
                bone_matrices.push(mat.to_cols_array_2d());
            }
            draws.push(QueuedActorDraw {
                kind: QueuedModelKey::Weapon("weapon_c4".to_owned()),
                base_slot: slot,
            });
        }

        draws
    }

    fn evaluate_player_skeleton(
        &self,
        player: &RenderPlayerState,
        stance: &'static str,
        elapsed_sec: f32,
    ) -> Vec<Mat4> {
        let n = self.skeleton_bind.len();
        let stand_name = format!("idle_{stance}");
        let crouch_name = format!("idle_crouch_{stance}");

        let stand_frame = self
            .clips
            .get(&stand_name)
            .or_else(|| self.clips.get("idle_rifle"))
            .map(|c| sample_clip(c, elapsed_sec));
        let crouch_frame = self
            .clips
            .get(&crouch_name)
            .or_else(|| self.clips.get("idle_crouch_rifle"))
            .map(|c| sample_clip(c, elapsed_sec));

        let duck = player.duck.clamp(0.0, 1.0);
        let mut local = Vec::with_capacity(n);
        for i in 0..n {
            let bind = self.skeleton_bind[i];
            let s = stand_frame
                .as_ref()
                .and_then(|f| f.get(i).copied())
                .unwrap_or(bind);
            let pose = if duck > 0.01 {
                let c = crouch_frame
                    .as_ref()
                    .and_then(|f| f.get(i).copied())
                    .unwrap_or(s);
                blend_motion(s, c, duck)
            } else {
                s
            };
            local.push(pose);
        }

        // Compose world bone transforms in Source space.
        let mut world = compose_skeleton(&self.skeleton_parents, &local);

        // Apply aim pitch smoothly across spine chain + detached weapon hand bone.
        let pitch_rad = player.pitch.clamp(-70.0, 70.0).to_radians();
        if pitch_rad.abs() > 0.005
            && let Some(&(spine0_idx, _)) = self.spine_chain.first()
        {
            for &(bone_idx, weight) in &self.spine_chain {
                if let Some(parent_idx) = self.skeleton_parents[bone_idx] {
                    let parent_rot = extract_quat(world[parent_idx]);
                    let world_pitch = Quat::from_rotation_y(pitch_rad * weight);
                    let cur_world = extract_quat(world[bone_idx]);
                    let new_local = (parent_rot.conjugate() * world_pitch * cur_world).normalize();
                    local[bone_idx].rotation = new_local.to_array();
                }
            }
            let spine_pivot = world[spine0_idx].w_axis.truncate();
            world = compose_skeleton(&self.skeleton_parents, &local);

            // Rotate detached `weapon_hand_r` around `spine_0` pivot by 82% of aim pitch.
            if let Some(hand_idx) = self.skel_weapon_hand_r {
                let grip_rot = Mat4::from_translation(spine_pivot)
                    * Mat4::from_rotation_y(pitch_rad * 0.82)
                    * Mat4::from_translation(-spine_pivot);
                world[hand_idx] = grip_rot * world[hand_idx];
            }
        }

        world
    }
}

fn weapon_stance(weapon_key: Option<&str>) -> &'static str {
    let Some(w) = weapon_key else {
        return "rifle";
    };
    if w.contains("knife")
        || w.contains("grenade")
        || w.contains("flashbang")
        || w.contains("molotov")
        || w.contains("decoy")
    {
        "knife"
    } else if w.contains("usp")
        || w.contains("hkp2000")
        || w.contains("glock")
        || w.contains("deagle")
        || w.contains("p250")
        || w.contains("fiveseven")
        || w.contains("tec9")
        || w.contains("cz75")
        || w.contains("elite")
        || w.contains("revolver")
        || w.contains("taser")
        || w.contains("c4")
    {
        "pistol"
    } else {
        "rifle"
    }
}

fn resolve_weapon_key(
    raw: Option<&str>,
    is_ct: bool,
    weapons: &HashMap<String, GpuSkinnedModel>,
) -> Option<String> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    let normalized = lower
        .strip_prefix("weapon_")
        .unwrap_or(&lower)
        .replace(['-', ' '], "");

    let candidate = match normalized.as_str() {
        "ak47" => "weapon_ak47",
        "m4a4" | "m4a1" => "weapon_m4a1",
        "m4a1s" | "m4a1silencer" | "m4a1_silencer" => "weapon_m4a1_silencer",
        "awp" => "weapon_awp",
        "usps" | "usp" | "uspsilencer" | "usp_silencer" => "weapon_usp_silencer",
        "p2000" | "hkp2000" => "weapon_hkp2000",
        "glock" | "glock18" => "weapon_glock",
        "deagle" | "deserteagle" => "weapon_deagle",
        "p250" => "weapon_p250",
        "fiveseven" => "weapon_fiveseven",
        "tec9" => "weapon_tec9",
        "cz75a" | "cz75auto" => "weapon_cz75a",
        "elite" | "dualberettas" => "weapon_elite",
        "mp9" => "weapon_mp9",
        "mac10" => "weapon_mac10",
        "mp7" => "weapon_mp7",
        "mp5sd" => "weapon_mp5sd",
        "ump45" => "weapon_ump45",
        "p90" => "weapon_p90",
        "galil" | "galilar" => "weapon_galilar",
        "famas" => "weapon_famas",
        "sg556" | "sg553" => "weapon_sg556",
        "aug" => "weapon_aug",
        "ssg08" | "scout" => "weapon_ssg08",
        "xm1014" => "weapon_xm1014",
        "mag7" => "weapon_mag7",
        "nova" => "weapon_nova",
        "taser" | "zeus" => "weapon_taser",
        "c4" | "c4explosive" => "weapon_c4",
        "smoke" | "smokegrenade" => "weapon_smokegrenade",
        "flash" | "flashbang" => "weapon_flashbang",
        "he" | "hegrenade" => "weapon_hegrenade",
        "molotov" => "weapon_molotov",
        "incendiary" | "incgrenade" => "weapon_incgrenade",
        "decoy" => "weapon_decoy",
        s if s.contains("knife") || s.contains("bayonet") || s.contains("karambit") => {
            if is_ct {
                "weapon_knife"
            } else {
                "weapon_knife_t"
            }
        }
        _ => "",
    };

    if !candidate.is_empty() && weapons.contains_key(candidate) {
        return Some(candidate.to_owned());
    }
    let with_prefix = if lower.starts_with("weapon_") {
        lower
    } else {
        format!("weapon_{lower}")
    };
    if weapons.contains_key(&with_prefix) {
        return Some(with_prefix);
    }
    // Sensible side-appropriate fallback when a demo reports a rare weapon/knife skin name.
    let fallback = if is_ct {
        "weapon_m4a1_silencer"
    } else {
        "weapon_ak47"
    };
    weapons.contains_key(fallback).then(|| fallback.to_owned())
}

fn sample_clip(clip: &NativePoseClip, elapsed_sec: f32) -> &[NativeBoneTransform] {
    let count = clip.frames.len();
    if count <= 1 {
        return &clip.frames[0];
    }
    let phase = (elapsed_sec % clip.duration.max(0.05)) / clip.duration.max(0.05);
    let idx = ((phase * (count - 1) as f32).floor() as usize).min(count - 1);
    &clip.frames[idx]
}

fn blend_motion(a: NativeBoneTransform, b: NativeBoneTransform, t: f32) -> NativeBoneTransform {
    let qa = Quat::from_array(a.rotation).normalize();
    let mut qb = Quat::from_array(b.rotation).normalize();
    if qa.dot(qb) < 0.0 {
        qb = -qb;
    }
    let q = qa.slerp(qb, t);
    let ta = Vec3::from_array(a.translation);
    let tb = Vec3::from_array(b.translation);
    NativeBoneTransform {
        rotation: q.to_array(),
        translation: ta.lerp(tb, t).to_array(),
        scale: a.scale + (b.scale - a.scale) * t,
    }
}

fn motion_to_mat4(m: NativeBoneTransform) -> Mat4 {
    let q = Quat::from_array(m.rotation).normalize();
    let s = if m.scale.is_finite() && m.scale > 0.001 {
        m.scale
    } else {
        1.0
    };
    Mat4::from_scale_rotation_translation(Vec3::splat(s), q, Vec3::from_array(m.translation))
}

fn rows3x4_to_mat4(rows: [[f32; 4]; 3]) -> Mat4 {
    Mat4::from_cols(
        Vec4::new(rows[0][0], rows[1][0], rows[2][0], 0.0),
        Vec4::new(rows[0][1], rows[1][1], rows[2][1], 0.0),
        Vec4::new(rows[0][2], rows[1][2], rows[2][2], 0.0),
        Vec4::new(rows[0][3], rows[1][3], rows[2][3], 1.0),
    )
}

fn compose_skeleton(parents: &[Option<usize>], local: &[NativeBoneTransform]) -> Vec<Mat4> {
    let mut out = vec![Mat4::IDENTITY; local.len()];
    for i in 0..local.len() {
        let m = motion_to_mat4(local[i]);
        out[i] = parents[i].map_or(m, |p| out[p] * m);
    }
    out
}

fn extract_quat(m: Mat4) -> Quat {
    let (_, q, _) = m.to_scale_rotation_translation();
    q.normalize()
}

fn upload_model(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pipelines: &PipelineSet,
    model: &NativeSkinnedModel,
    skel_index: &HashMap<String, usize>,
    fallbacks: &crate::map_gpu::FallbackViews,
    has_bc: bool,
) -> GpuSkinnedModel {
    let mut tex_cache: HashMap<(usize, bool), wgpu::TextureView> = HashMap::new();
    let mut get_tex = |idx: usize, srgb: bool| -> Option<wgpu::TextureView> {
        if let Some(v) = tex_cache.get(&(idx, srgb)) {
            return Some(v.clone());
        }
        let desc = model.textures.get(idx)?;
        let view = upload_native_texture_2d(device, queue, desc, srgb, has_bc)?;
        tex_cache.insert((idx, srgb), view.clone());
        Some(view)
    };

    let mut mat_bgs = Vec::with_capacity(model.materials.len());
    let mut mat_two_sided = Vec::with_capacity(model.materials.len());
    for mat in &model.materials {
        let albedo_view = mat
            .albedo
            .and_then(|i| get_tex(i, true))
            .unwrap_or_else(|| fallbacks.white_view.clone());
        let (normal_view, has_normal) = mat.normal.and_then(|i| get_tex(i, false)).map_or_else(
            || (fallbacks.flat_normal_view.clone(), false),
            |v| (v, true),
        );
        let (ao_view, has_ao) = mat
            .ao
            .and_then(|i| get_tex(i, false))
            .map_or_else(|| (fallbacks.white_view.clone(), false), |v| (v, true));

        let mut flags = 0u32;
        if has_normal {
            flags |= 1;
        }
        if has_ao {
            flags |= 2;
        }
        if mat.alpha_cutout {
            flags |= 4;
        }
        let u = ActorMaterialUniforms {
            params: [
                flags as f32,
                mat.alpha_cutoff,
                mat.metalness,
                mat.reflectance,
            ],
            tint: [
                srgb_to_linear_scalar(mat.tint[0]),
                srgb_to_linear_scalar(mat.tint[1]),
                srgb_to_linear_scalar(mat.tint[2]),
                f32::from(mat.ao_channel),
            ],
        };
        let u_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("actor-mat-uniform"),
            contents: bytemuck::bytes_of(&u),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("actor-mat-bg"),
            layout: &pipelines.actor_mat_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: u_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&albedo_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&normal_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&ao_view),
                },
            ],
        });
        mat_bgs.push(bg);
        mat_two_sided.push(mat.two_sided);
    }

    let verts: Vec<ActorVertex> = (0..model.positions.len())
        .map(|i| ActorVertex {
            pos: model.positions[i],
            normal: model.normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]),
            uv: model.uvs.get(i).copied().unwrap_or([0.0, 0.0]),
            joints: model.joints.get(i).copied().unwrap_or([0; 4]),
            weights: model.weights.get(i).copied().unwrap_or([255, 0, 0, 0]),
        })
        .collect();

    let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("actor-vb"),
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("actor-ib"),
        contents: bytemuck::cast_slice(&model.indices),
        usage: wgpu::BufferUsages::INDEX,
    });

    let draws: Vec<GpuActorDraw> = model
        .draws
        .iter()
        .filter_map(|d| {
            let bg = mat_bgs.get(d.material)?.clone();
            let two_sided = *mat_two_sided.get(d.material)?;
            Some(GpuActorDraw {
                first_index: d.first_index,
                index_count: d.index_count,
                material_bg: bg,
                two_sided,
            })
        })
        .collect();

    let bone_parents: Vec<Option<usize>> = model.bones.iter().map(|b| b.parent).collect();
    let bone_bind: Vec<NativeBoneTransform> = model.bones.iter().map(|b| b.bind).collect();
    let skel_map: Vec<Option<usize>> = model
        .bones
        .iter()
        .map(|b| skel_index.get(&b.name.to_ascii_lowercase()).copied())
        .collect();
    let inverse_binds: Vec<Mat4> = model
        .inverse_binds
        .iter()
        .map(|rows| rows3x4_to_mat4(*rows))
        .collect();
    let weapon_hand_r = model.bones.iter().position(|b| {
        b.name.eq_ignore_ascii_case("weapon_hand_r") || b.name.eq_ignore_ascii_case("wpnhand_r")
    });
    let attach_inv_bind = rows3x4_to_mat4(model.attach_inv_bind);

    GpuSkinnedModel {
        vertex_buffer,
        index_buffer,
        draws,
        bone_count: model.bones.len().max(1),
        bone_parents,
        bone_bind,
        skel_map,
        inverse_binds,
        weapon_hand_r,
        attach_inv_bind,
    }
}

fn srgb_to_linear_scalar(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).max(0.0).powf(2.4)
    }
}
