//! Viewmodel animation evaluation, color pass, and transform matrix builders.

use glam::{Mat4, Quat, Vec3};
use vibe_cs_source_assets::NativeAnimationKit;

use crate::{
    actor_cosmetics_gpu::{
        ActorPbrFrameUniforms, ActorPbrPipelines, CharmSwingSolver, GpuCosmeticModel,
    },
    animation_rig::{compose_skeleton, map_agent_bones},
    camera::{perspective_rh, source_horizontal_to_vertical_fov_deg},
    gpu::GpuContext,
};

use super::helpers::{
    blend_local, draw_model_color, find_secondary, inspection_timing, resolve_molotov_wick_eye,
    rifle_sight_shift, sample_track_frame, sample_viewmodel_skeleton,
};
use super::{
    CLASSIC_VIEWMODEL_PROFILE, GRENADE_READY_BLEND_SEC, ITEM_MOLOTOV, SOURCE_TO_EYE_MAT,
    VIEWMODEL_FAR, VIEWMODEL_NEAR, Vec4, ViewmodelBobAndSway, ViewmodelFrameInput,
    ViewmodelProfile, ViewmodelRenderer,
};

impl ViewmodelRenderer {
    /// Evaluates viewmodel animation, left-hand mirror, view punch, bob/sway and charm physics.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        gpu: &GpuContext,
        pipelines: &ActorPbrPipelines,
        kit: &NativeAnimationKit,
        arms: &GpuCosmeticModel,
        weapon: Option<&GpuCosmeticModel>,
        aspect: f32,
        input: &ViewmodelFrameInput<'_>,
    ) -> bool {
        self.visible = false;
        self.muzzle_attachment_eye = None;
        self.shell_eject_attachment_eye = None;
        self.molotov_wick_attachment_eye = None;
        if input.hide_viewmodel {
            self.pose_blend.reset();
            return false;
        }
        let Some(vm_skel) = kit.viewmodel_skeleton() else {
            return false;
        };

        self.left_handed = input.left_handed;
        let root_eye = build_viewmodel_root_matrix(
            input.left_handed,
            input.weapon_kick,
            input.profile,
            input.bob_sway,
        );

        // Resolve active viewmodel clip from `weapon.viewmodel_actions` (falling back to idle).
        let weapon_entry = input.weapon_item.and_then(|id| kit.weapon_by_item(id));
        let active_track = weapon_entry.and_then(|w| {
            w.viewmodel_actions
                .get(input.action_branch)
                .or_else(|| w.viewmodel_actions.get("idle"))
                .and_then(|name| kit.action_clip(name))
        });
        let idle_track = weapon_entry.and_then(|w| {
            w.viewmodel_actions
                .get("idle")
                .and_then(|name| kit.action_clip(name))
        });

        // A draw may still be moving when inspection begins. Evaluate both
        // clips from packet time, including the weapon's secondary skeleton.
        let inspecting = input.action_branch.starts_with("lookat");
        let charging = input.action_branch.starts_with("throwcharge_");
        let (action_age, outgoing) = if charging {
            // viewmodel_grenade transitions from the moving end of pullpin
            // into the ready pose over 0.2 seconds, even on a cold seek.
            let age = input.action_age_sec;
            let outgoing = weapon_entry
                .filter(|_| age < GRENADE_READY_BLEND_SEC)
                .and_then(|weapon| weapon.viewmodel_actions.get("pullpin"))
                .and_then(|name| kit.action_clip(name))
                .map(|from| {
                    let at = (from.duration - GRENADE_READY_BLEND_SEC + age).max(0.);
                    (from, at, age / GRENADE_READY_BLEND_SEC)
                });
            // Ready uses CNmAnimationPoseNode at frame zero for each strength.
            (0., outgoing)
        } else if inspecting {
            let draw = input.inspection_draw.and_then(|(branch, age)| {
                Some((
                    kit.action_clip(weapon_entry?.viewmodel_actions.get(branch)?)?,
                    age,
                ))
            });
            let (age, weight) = inspection_timing(input.weapon_item, draw, input.action_age_sec);
            let outgoing = weight.and_then(|weight| {
                if let Some((source, start_age)) = draw {
                    Some((source, start_age + input.action_age_sec, weight))
                } else {
                    let idle = idle_track?;
                    Some((idle, input.idle_age_sec.rem_euclid(idle.duration), weight))
                }
            });
            (age, outgoing)
        } else {
            (input.action_age_sec, None)
        };
        let sample_viewmodel = |age: f32| {
            let mut vm_local = sample_viewmodel_skeleton(
                vm_skel.bind.as_slice(),
                active_track,
                age,
                idle_track,
                input.idle_age_sec - (action_age - age),
            );
            if let Some((source, source_age, weight)) = outgoing {
                let from = sample_viewmodel_skeleton(
                    &vm_skel.bind,
                    Some(source),
                    source_age,
                    idle_track,
                    input.idle_age_sec,
                );
                blend_local(&mut vm_local, &from, weight);
            }

            // The weapon and its attachment must share the same ironsight shift.
            if input.ironsight > 0.01
                && let Some(shift) = input.weapon_item.and_then(rifle_sight_shift)
            {
                for (i, parent) in vm_skel.parents.iter().enumerate() {
                    if parent.is_none() {
                        for (dst, s) in vm_local[i].translation.iter_mut().zip(shift) {
                            *dst += s * input.ironsight;
                        }
                    }
                }
            }
            vm_local
        };
        let mut vm_local = sample_viewmodel(action_age);
        let (item, branch) = (input.weapon_item, input.action_branch);
        // Gunfire is already animated from the idle pose by the shot clip.
        // A branch fade here suppresses the first kick only on continuous playback.
        // The grenade graph cuts directly into Attack, Pullpin and Throw.
        let blend_sec = if branch.starts_with("shoot")
            || inspecting
            || charging
            || branch == "pullpin"
            || branch.starts_with("throw_")
        {
            0.
        } else {
            kit.transition_durations.viewmodel_branch
        };
        self.pose_blend
            .apply(item, branch, input.idle_age_sec, &mut vm_local, blend_sec);

        let vm_world = compose_skeleton(&vm_skel.parents, &vm_local);

        // Build arms skinning matrices in eye space.
        self.bone_scratch.clear();
        self.arms_base_slot = 0;
        let arms_world = map_agent_bones(
            &arms.bone_parents,
            &arms.bone_bind,
            &arms.twist_constraints,
            |i| {
                vm_skel
                    .bone(&arms.bone_names[i])
                    .and_then(|j| vm_world.get(j).copied())
            },
        );
        for (mw, inv) in arms_world.iter().zip(&arms.inverse_binds) {
            self.bone_scratch
                .push((root_eye * *mw * *inv).to_cols_array_2d());
        }

        // Build weapon skinning matrices in eye space (attached to `wpn` bone + secondary weapon rig + charm).
        self.weapon_base_slot = self.bone_scratch.len() as u32;
        if let Some(wpn) = weapon {
            let wpn_rig_pair = wpn
                .rig
                .as_deref()
                .and_then(|path| kit.skeleton_by_path(path));
            let mount_idx = wpn_rig_pair
                .and_then(|(rig_id, _)| vm_skel.secondary_mounts.get(&rig_id).copied())
                .or_else(|| vm_skel.bone("wpn"))
                .unwrap_or(0);
            let weapon_root = |skeleton: &[Mat4]| {
                let mount = skeleton.get(mount_idx).copied().unwrap_or(Mat4::IDENTITY);
                root_eye * mount * wpn.attach_inv_bind
            };
            let wpn_root_eye = weapon_root(&vm_world);

            let sample_weapon = |age: f32| {
                let mut wpn_local = wpn.bone_bind.clone();
                if let Some((rig_id, rig_skel)) = wpn_rig_pair {
                    let sec = active_track
                        .and_then(|t| find_secondary(t, rig_id))
                        .or_else(|| idle_track.and_then(|t| find_secondary(t, rig_id)));
                    if let Some(sec_track) = sec {
                        let phase = if sec_track.duration > 1e-4 {
                            (age / sec_track.duration).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let mut sampled = sample_track_frame(&sec_track.frames, phase);
                        if let Some((source, source_age, weight)) = outgoing
                            && let Some(from) = find_secondary(source, rig_id)
                        {
                            let prior =
                                sample_track_frame(&from.frames, source_age / from.duration);
                            blend_local(&mut sampled, &prior, weight);
                        }
                        for (i, b_name) in wpn.bone_names.iter().enumerate() {
                            if let Some(r_idx) = rig_skel.bone(b_name)
                                && let (Some(&sb), Some(&sp)) =
                                    (rig_skel.bind.get(r_idx), sampled.get(r_idx))
                            {
                                for axis in 0..3 {
                                    wpn_local[i].translation[axis] +=
                                        sp.translation[axis] - sb.translation[axis];
                                }
                                let q_dst = Quat::from_array(wpn.bone_bind[i].rotation).normalize();
                                let q_src_b = Quat::from_array(sb.rotation).normalize();
                                let q_src_p = Quat::from_array(sp.rotation).normalize();
                                wpn_local[i].rotation = ((q_dst * q_src_b.conjugate()) * q_src_p)
                                    .normalize()
                                    .to_array();
                            }
                        }
                    }
                }

                compose_skeleton(&wpn.bone_parents, &wpn_local)
            };
            let mut wpn_world = sample_weapon(action_age);

            // Apply `vibe_charm_swing` spring physics if present on this weapon.
            if let Some(charm) = &wpn.charm_swing {
                let inertia = CharmSwingSolver::accumulate_inertia(input.charm_impulses);
                let parent_m = charm
                    .parent_bone
                    .and_then(|p| wpn_world.get(p).copied())
                    .unwrap_or(Mat4::IDENTITY);
                let delta =
                    charm.evaluate_delta(input.camera_to_world * wpn_root_eye * parent_m, inertia);
                if let Some(slot) = wpn_world.get_mut(charm.bone_index) {
                    *slot = parent_m * delta * (parent_m.inverse() * *slot);
                }
            }

            // FPS-independent socket poses for the initial flash and the
            // delayed casing. Skinning and charm simulation stay on the visible pose.
            let socket_pose = |age| {
                let vm = compose_skeleton(&vm_skel.parents, &sample_viewmodel(age));
                (sample_weapon(age), weapon_root(&vm))
            };
            let muzzle = if input
                .casing
                .is_some_and(|event| event.attachment == "shell_eject2")
            {
                "muzzle_flash2"
            } else {
                "muzzle_flash"
            };
            self.muzzle_attachment_eye = if let Some(age) = input.muzzle_pose_age {
                let (bones, root) = socket_pose(age);
                wpn.world_attachment_matrix(muzzle, &bones, root)
            } else {
                wpn.world_attachment_matrix(muzzle, &wpn_world, wpn_root_eye)
            };
            let eject_port = |bones: &[Mat4], root| {
                wpn.world_attachment_matrix(input.casing?.attachment, bones, root)
                    .or_else(|| wpn.world_attachment_matrix("weapon_eject", bones, root))
            };
            self.shell_eject_attachment_eye = if let Some(age) = input.eject_pose_age {
                let (bones, root) = socket_pose(age);
                eject_port(&bones, root)
            } else {
                eject_port(&wpn_world, wpn_root_eye)
            };
            if input.weapon_item == Some(ITEM_MOLOTOV) {
                self.molotov_wick_attachment_eye =
                    Some(resolve_molotov_wick_eye(wpn, &wpn_world, wpn_root_eye));
            }

            for (mw, inv) in wpn_world.iter().zip(&wpn.inverse_binds) {
                self.bone_scratch
                    .push((wpn_root_eye * *mw * *inv).to_cols_array_2d());
            }
        }

        // Grow GPU bone storage buffers if needed and upload current + previous palettes.
        if self.bone_scratch.len() > self.skin_capacity {
            self.skin_capacity = self.bone_scratch.len().next_power_of_two();
            let byte_size = (self.skin_capacity * std::mem::size_of::<[[f32; 4]; 4]>()) as u64;
            self.skin_buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("viewmodel-skin-bones"),
                size: byte_size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.shadow_skin_bg = None;
            self.prev_skin_buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("viewmodel-prev-skin-bones"),
                size: byte_size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.rebuild_frame_bind_groups(&gpu.device, pipelines);
        }
        gpu.queue
            .write_buffer(&self.skin_buf, 0, bytemuck::cast_slice(&self.bone_scratch));

        // Compute viewmodel perspective projection.
        let h_fov = if (1.0..179.0).contains(&input.profile.fov) {
            input.profile.fov
        } else {
            CLASSIC_VIEWMODEL_PROFILE.fov
        };
        let v_fov_rad = source_horizontal_to_vertical_fov_deg(h_fov).to_radians();
        let proj = perspective_rh(v_fov_rad, aspect.max(0.05), VIEWMODEL_NEAR, VIEWMODEL_FAR);

        let reset_vm = self.motion_reset_pending
            || self.prev_bones.len() != self.bone_scratch.len()
            || self.prev_weapon_item != input.weapon_item
            || self.prev_left_handed != input.left_handed;
        self.motion_reset_pending = false;
        let prev_slice: &[[[f32; 4]; 4]] = if reset_vm {
            &self.bone_scratch
        } else {
            &self.prev_bones
        };
        gpu.queue
            .write_buffer(&self.prev_skin_buf, 0, bytemuck::cast_slice(prev_slice));
        self.cur_proj = proj;
        self.prev_proj_frame = if reset_vm { proj } else { self.prev_proj_next };
        self.prev_proj_next = proj;
        self.prev_bones.clone_from(&self.bone_scratch);
        self.prev_weapon_item = input.weapon_item;
        self.prev_left_handed = input.left_handed;

        let eye_world = input.camera_to_world.w_axis.truncate();
        let mut vm_to_world_rot = input.camera_to_world;
        vm_to_world_rot.w_axis = Vec4::W;
        let anchor_world = Vec3::new(
            input.player_source_pos[0],
            input.player_source_pos[2],
            -input.player_source_pos[1],
        );

        let frame_uniforms = ActorPbrFrameUniforms {
            view_proj: proj.to_cols_array_2d(),
            viewmodel_to_world: vm_to_world_rot.to_cols_array_2d(),
            eye_pos: eye_world
                .extend(if self.left_handed { -1.0 } else { 1.0 })
                .to_array(),
            sun_dir: [
                input.sun_dir_world.x,
                input.sun_dir_world.y,
                input.sun_dir_world.z,
                input.sun_min_roughness,
            ],
            sun_color: [input.sun_color.x, input.sun_color.y, input.sun_color.z, 0.0],
            sky_color: [
                input.sky_color.x,
                input.sky_color.y,
                input.sky_color.z,
                f32::from(u8::from(input.has_sky_cube)),
            ],
            ground_color: [
                input.ground_color.x,
                input.ground_color.y,
                input.ground_color.z,
            ],
            mip_bias: input.mip_bias,
            backdrop_intensity: [
                input.backdrop_intensity[0],
                input.backdrop_intensity[1],
                input.backdrop_intensity[2],
                input.backdrop_yaw_rad,
            ],
            viewmodel_anchor: [
                anchor_world.x,
                anchor_world.y,
                anchor_world.z,
                input.ironsight,
            ],
            clip_plane: [0.0, -1.0, 0.0, 1e9],
        };
        gpu.queue
            .write_buffer(&self.frame_buf, 0, bytemuck::bytes_of(&frame_uniforms));

        self.visible = true;
        true
    }

    /// Renders the viewmodel into the HDR target using the independent viewmodel depth prepass.
    #[allow(clippy::too_many_arguments)]
    pub fn render_color(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        hdr_color_view: &wgpu::TextureView,
        resolve_target: Option<&wgpu::TextureView>,
        depth_view: &wgpu::TextureView,
        pipelines: &ActorPbrPipelines,
        probes: &wgpu::BindGroup,
        shadow_bg: &wgpu::BindGroup,
        contact_ao_bg: &wgpu::BindGroup,
        arms: &GpuCosmeticModel,
        weapon: Option<&GpuCosmeticModel>,
        samples: u32,
        viewport: Option<(u32, u32, u32, u32)>,
    ) {
        if !self.visible {
            return;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("viewmodel-color-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: hdr_color_view,
                depth_slice: None,
                resolve_target,
                ops: wgpu::Operations {
                    load: if resolve_target.is_some() {
                        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: if resolve_target.is_some() {
                        wgpu::StoreOp::Discard
                    } else {
                        wgpu::StoreOp::Store
                    },
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if let Some((vx, vy, vw, vh)) = viewport {
            pass.set_viewport(vx as f32, vy as f32, vw as f32, vh as f32, 0.0, 1.0);
            pass.set_scissor_rect(vx, vy, vw, vh);
        }
        pass.set_bind_group(0, &self.frame_bg, &[]);
        pass.set_bind_group(1, probes, &[]);

        // Draw opaque passes first, then blended/additive glass scopes & lenses.
        for transparent_pass in [false, true] {
            let lighting_bg = if transparent_pass {
                shadow_bg
            } else {
                contact_ao_bg
            };
            pass.set_bind_group(3, lighting_bg, &[]);
            draw_model_color(
                &mut pass,
                pipelines,
                arms,
                self.arms_base_slot,
                samples,
                self.left_handed,
                transparent_pass,
            );
            if let Some(wpn) = weapon {
                draw_model_color(
                    &mut pass,
                    pipelines,
                    wpn,
                    self.weapon_base_slot,
                    samples,
                    self.left_handed,
                    transparent_pass,
                );
            }
        }
    }
}

/// Builds the eye-space viewmodel root matrix composing left-hand mirror, weapon kick,
/// profile offset, bob & sway, and Source-to-eye axis alignment.
#[must_use]
pub fn build_viewmodel_root_matrix(
    left_handed: bool,
    weapon_kick: Quat,
    profile: ViewmodelProfile,
    bob_sway: ViewmodelBobAndSway,
) -> Mat4 {
    let sign = if left_handed { -1.0 } else { 1.0 };
    let mirror = Mat4::from_scale(Vec3::new(sign, 1.0, 1.0));

    // The grip offset belongs to the camera. Only the bones rotate about it.
    // Reflect angular axes as well so left and right track the same aim.
    let punch_rot = Quat::from_xyzw(
        weapon_kick.x,
        sign * weapon_kick.y,
        sign * weapon_kick.z,
        weapon_kick.w,
    );
    let offset = Vec3::new(profile.offset_x, profile.offset_z, -profile.offset_y);
    let sway = Mat4::from_rotation_translation(punch_rot, offset) * bob_sway.to_matrix();
    mirror * sway * SOURCE_TO_EYE_MAT
}
