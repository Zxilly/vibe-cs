//! Viewmodel animation evaluation, self-shadow pass, color pass, and transform matrix builders.

use glam::{EulerRot, Mat3, Mat4, Quat, Vec3};
use vibe_cs_source_assets::NativeAnimationKit;

use crate::{
    actor_cosmetics_gpu::{
        ActorPbrFrameUniforms, ActorPbrPipelines, CharmSwingSolver, GpuCosmeticModel,
    },
    camera::{perspective_rh, source_horizontal_to_vertical_fov_deg},
    gpu::GpuContext,
};

use super::helpers::{
    compose_skeleton, draw_model_color, draw_model_depth, find_secondary, map_model_bones,
    ortho_rh, resolve_molotov_wick_eye, rifle_sight_shift, sample_track_frame,
    sample_viewmodel_skeleton, transform_aabb_min_max,
};
use super::{
    CLASSIC_VIEWMODEL_PROFILE, ITEM_MOLOTOV, SOURCE_TO_EYE_MAT, VIEWMODEL_FAR, VIEWMODEL_NEAR,
    VIEWMODEL_SHADOW_EDGE, Vec4, ViewmodelBobAndSway, ViewmodelFrameInput, ViewmodelProfile,
    ViewmodelRenderer,
};

impl ViewmodelRenderer {    /// Evaluates viewmodel `vnmgraph` animation, left-hand mirror, view-punch, bob/sway,
    /// charm spring physics, and texel-snapped 2048脳2048 sun self-shadow matrix.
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
            input.view_punch_deg,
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

        let mut vm_local = sample_viewmodel_skeleton(
            vm_skel.bind.as_slice(),
            active_track,
            input.action_age_sec,
            idle_track,
            input.idle_age_sec,
        );

        // Apply AUG/SG553 ironsight shift and short branch crossfade (eliminates 1-frame pops).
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
        let (item, branch) = (input.weapon_item, input.action_branch);
        let blend_sec = kit.transition_durations.viewmodel_branch;
        self.pose_blend
            .apply(item, branch, input.idle_age_sec, &mut vm_local, blend_sec);

        let vm_world = compose_skeleton(&vm_skel.parents, &vm_local);

        // Build arms skinning matrices in eye space.
        self.bone_scratch.clear();
        self.arms_base_slot = 0;
        let arms_world = map_model_bones(
            &arms.bone_names,
            &arms.bone_parents,
            &arms.bone_bind,
            &vm_skel.names,
            &vm_world,
        );
        for (mw, inv) in arms_world.iter().zip(&arms.inverse_binds) {
            self.bone_scratch
                .push((root_eye * *mw * *inv).to_cols_array_2d());
        }

        // Build weapon skinning matrices in eye space (attached to `wpn` bone + secondary weapon rig + charm).
        let mut combined_min = transform_aabb_min_max(root_eye, arms.local_bounds_min, arms.local_bounds_max);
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
            let mount_m = vm_world.get(mount_idx).copied().unwrap_or(Mat4::IDENTITY);
            let wpn_root_eye = root_eye * mount_m * wpn.attach_inv_bind;

            let mut wpn_local = wpn.bone_bind.clone();
            if let Some((rig_id, rig_skel)) = wpn_rig_pair {
                let sec = active_track
                    .and_then(|t| find_secondary(t, rig_id))
                    .or_else(|| idle_track.and_then(|t| find_secondary(t, rig_id)));
                if let Some(sec_track) = sec {
                    let phase = if sec_track.duration > 1e-4 {
                        (input.action_age_sec / sec_track.duration).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let sampled = sample_track_frame(&sec_track.frames, phase);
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
                            wpn_local[i].rotation =
                                ((q_dst * q_src_b.conjugate()) * q_src_p).normalize().to_array();
                        }
                    }
                }
            }

            let mut wpn_world = compose_skeleton(&wpn.bone_parents, &wpn_local);

            // Apply `vibe_charm_swing` spring physics if present on this weapon.
            if let Some(charm) = &wpn.charm_swing {
                let inertia = CharmSwingSolver::accumulate_inertia(input.charm_impulses);
                let parent_m = charm
                    .parent_bone
                    .and_then(|p| wpn_world.get(p).copied())
                    .unwrap_or(Mat4::IDENTITY);
                let delta = charm.evaluate_delta(input.camera_to_world * wpn_root_eye * parent_m, inertia);
                if let Some(slot) = wpn_world.get_mut(charm.bone_index) {
                    *slot = parent_m * delta * (parent_m.inverse() * *slot);
                }
            }

            self.muzzle_attachment_eye =
                wpn.world_attachment_matrix("muzzle_flash", &wpn_world, wpn_root_eye);
            self.shell_eject_attachment_eye = wpn
                .world_attachment_matrix("weapon_eject", &wpn_world, wpn_root_eye)
                .or_else(|| wpn.world_attachment_matrix("shell_eject", &wpn_world, wpn_root_eye));
            if input.weapon_item == Some(ITEM_MOLOTOV) {
                self.molotov_wick_attachment_eye =
                    Some(resolve_molotov_wick_eye(wpn, &wpn_world, wpn_root_eye));
            }

            for (mw, inv) in wpn_world.iter().zip(&wpn.inverse_binds) {
                self.bone_scratch
                    .push((wpn_root_eye * *mw * *inv).to_cols_array_2d());
            }

            let w_bounds =
                transform_aabb_min_max(wpn_root_eye, wpn.local_bounds_min, wpn.local_bounds_max);
            combined_min.0 = combined_min.0.min(w_bounds.0);
            combined_min.1 = combined_min.1.max(w_bounds.1);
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

        // Compute viewmodel perspective projection and texel-snapped 2048x2048 sun shadow projection.
        let h_fov = if (1.0..179.0).contains(&input.profile.fov) { input.profile.fov } else { CLASSIC_VIEWMODEL_PROFILE.fov };
        let v_fov_rad = source_horizontal_to_vertical_fov_deg(h_fov).to_radians();
        let proj = perspective_rh(v_fov_rad, aspect.max(0.05), VIEWMODEL_NEAR, VIEWMODEL_FAR);

        let reset_vm = self.motion_reset_pending
            || self.prev_bones.len() != self.bone_scratch.len()
            || self.prev_weapon_item != input.weapon_item
            || self.prev_left_handed != input.left_handed;
        self.motion_reset_pending = false;
        let prev_slice: &[[[f32; 4]; 4]] = if reset_vm { &self.bone_scratch } else { &self.prev_bones };
        gpu.queue
            .write_buffer(&self.prev_skin_buf, 0, bytemuck::cast_slice(prev_slice));
        self.cur_proj = proj;
        self.prev_proj_frame = if reset_vm { proj } else { self.prev_proj_next };
        self.prev_proj_next = proj;
        self.prev_bones.clone_from(&self.bone_scratch);
        self.prev_weapon_item = input.weapon_item;
        self.prev_left_handed = input.left_handed;

        let has_sun = input.sun_dir_world.length_squared() > 1e-6
            && input.sun_color.length_squared() > 1e-6;
        let (sun_vp, sun_bias) = if has_sun {
            compute_viewmodel_sun_shadow_matrix(
                input.sun_dir_world.normalize(),
                input.camera_to_world,
                combined_min.0,
                combined_min.1,
            )
        } else {
            (Mat4::IDENTITY, 0.001)
        };

        let eye_world = input.camera_to_world.w_axis.truncate();
        let mut vm_to_world_rot = input.camera_to_world;
        vm_to_world_rot.w_axis = Vec4::W;
        let anchor_world = Vec3::new(
            input.player_source_pos[0],
            input.player_source_pos[2],
            -input.player_source_pos[1],
        );

        self.frame_uniforms = ActorPbrFrameUniforms {
            view_proj: proj.to_cols_array_2d(),
            viewmodel_sun_matrix: sun_vp.to_cols_array_2d(),
            viewmodel_to_world: vm_to_world_rot.to_cols_array_2d(),
            eye_pos: [eye_world.x, eye_world.y, eye_world.z, 1.0],
            sun_dir: [input.sun_dir_world.x, input.sun_dir_world.y, input.sun_dir_world.z, f32::from(u8::from(has_sun))],
            sun_color: [input.sun_color.x, input.sun_color.y, input.sun_color.z, sun_bias],
            sky_color: [input.sky_color.x, input.sky_color.y, input.sky_color.z, f32::from(u8::from(input.has_sky_cube))],
            ground_color: [input.ground_color.x, input.ground_color.y, input.ground_color.z],
            mip_bias: input.mip_bias,
            backdrop_intensity: [
                input.backdrop_intensity[0],
                input.backdrop_intensity[1],
                input.backdrop_intensity[2],
                input.backdrop_yaw_rad,
            ],
            viewmodel_anchor: [anchor_world.x, anchor_world.y, anchor_world.z, input.ironsight],
            clip_plane: [0.0, -1.0, 0.0, 1e9],
        };
        self.shadow_uniforms = self.frame_uniforms;
        self.shadow_uniforms.view_proj = sun_vp.to_cols_array_2d();

        gpu.queue
            .write_buffer(&self.frame_buf, 0, bytemuck::bytes_of(&self.frame_uniforms));
        gpu.queue.write_buffer(
            &self.shadow_frame_buf,
            0,
            bytemuck::bytes_of(&self.shadow_uniforms),
        );

        self.visible = true;
        true
    }

    /// Renders arms + weapon into the independent 2048脳2048 viewmodel sun self-shadow depth map.
    pub fn render_self_shadow(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        pipelines: &ActorPbrPipelines,
        arms: &GpuCosmeticModel,
        weapon: Option<&GpuCosmeticModel>,
    ) {
        if !self.visible || self.frame_uniforms.sun_dir[3] < 0.5 {
            return;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("viewmodel-self-shadow-pass"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.shadow_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&pipelines.shadow_depth_double);
        pass.set_bind_group(0, &self.shadow_frame_bg, &[]);

        draw_model_depth(&mut pass, arms, self.arms_base_slot);
        if let Some(wpn) = weapon {
            draw_model_depth(&mut pass, wpn, self.weapon_base_slot);
        }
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
            let lighting_bg = if transparent_pass { shadow_bg } else { contact_ao_bg };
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

/// Builds the eye-space viewmodel root matrix composing left-hand mirror, view-punch kick,
/// profile offset, bob & sway, and Source-to-eye axis alignment.
#[must_use]
pub fn build_viewmodel_root_matrix(
    left_handed: bool,
    view_punch_deg: [f32; 3],
    profile: ViewmodelProfile,
    bob_sway: ViewmodelBobAndSway,
) -> Mat4 {
    let sign = if left_handed { -1.0 } else { 1.0 };
    let mirror = Mat4::from_scale(Vec3::new(sign, 1.0, 1.0));

    let punch_rot = Quat::from_euler(
        EulerRot::YXZ,
        sign * view_punch_deg[1].to_radians(),
        -view_punch_deg[0].to_radians(),
        -sign * view_punch_deg[2].to_radians(),
    );
    let punch_mat = Mat4::from_quat(punch_rot);
    let offset = punch_mat.transform_vector3(Vec3::new(
        profile.offset_x,
        profile.offset_z,
        -profile.offset_y,
    ));
    let sway = Mat4::from_rotation_translation(punch_rot, offset) * bob_sway.to_matrix();
    mirror * sway * SOURCE_TO_EYE_MAT
}

/// Computes the texel-snapped orthographic sun shadow view-projection matrix and depth bias
/// for the 2048脳2048 viewmodel self-shadow map.
#[must_use]
pub fn compute_viewmodel_sun_shadow_matrix(
    sun_dir_world: Vec3,
    camera_to_world: Mat4,
    bounds_min_eye: Vec3,
    bounds_max_eye: Vec3,
) -> (Mat4, f32) {
    let cam_rot = Mat3::from_mat4(camera_to_world);
    let sun_eye = (cam_rot.transpose() * sun_dir_world).normalize_or_zero();
    let up_ref = if sun_eye.y.abs() > 0.99 { Vec3::X } else { Vec3::Y };
    let right = up_ref.cross(sun_eye).normalize_or_zero();
    let up = sun_eye.cross(right).normalize_or_zero();
    let light_to_eye = Mat3::from_cols(right, up, sun_eye);
    let eye_to_light = light_to_eye.transpose();

    // Transform the 8 eye-space AABB corners into light space.
    let mut l_min = Vec3::splat(f32::INFINITY);
    let mut l_max = Vec3::splat(f32::NEG_INFINITY);
    for xi in 0..2 {
        for yi in 0..2 {
            for zi in 0..2 {
                let c = Vec3::new(
                    if xi == 0 { bounds_min_eye.x } else { bounds_max_eye.x },
                    if yi == 0 { bounds_min_eye.y } else { bounds_max_eye.y },
                    if zi == 0 { bounds_min_eye.z } else { bounds_max_eye.z },
                );
                let lc = eye_to_light * c;
                l_min = l_min.min(lc);
                l_max = l_max.max(lc);
            }
        }
    }

    let size = (l_max - l_min + Vec3::ONE).ceil().max(Vec3::ONE);
    let edge = VIEWMODEL_SHADOW_EDGE as f32;
    let texel_x = size.x / edge;
    let texel_y = size.y / edge;
    let cx = (f32::midpoint(l_min.x, l_max.x) / texel_x).round() * texel_x;
    let cy = (f32::midpoint(l_min.y, l_max.y) / texel_y).round() * texel_y;

    let cam_pos = light_to_eye * Vec3::new(cx, cy, l_max.z + 1.0);
    let view = Mat4::from_cols(
        Vec4::new(right.x, up.x, sun_eye.x, 0.0),
        Vec4::new(right.y, up.y, sun_eye.y, 0.0),
        Vec4::new(right.z, up.z, sun_eye.z, 0.0),
        Vec4::new(-right.dot(cam_pos), -up.dot(cam_pos), -sun_eye.dot(cam_pos), 1.0),
    );
    let near = 0.5f32;
    let far = (l_max.z - l_min.z + 2.0).max(near + 1.0);
    let proj = ortho_rh(-size.x * 0.5, size.x * 0.5, -size.y * 0.5, size.y * 0.5, near, far);
    let bias = texel_x.max(texel_y) / (far - near);
    (proj * view, bias)
}

