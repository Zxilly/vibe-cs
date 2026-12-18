//! Material bind-group creation and runtime updates (StatTrak, IBL rebind, eye rigs, attachments).

use glam::{Mat4, Quat, Vec3};
use vibe_cs_source_assets::{NativeModelAttachment, NativeWeaponLabel};

use super::{ActorPbrPipelines, FLAG_HAS_EYEBALLS, GpuCosmeticModel};
#[derive(Debug, Clone)]
pub(super) struct ActorMaterialTextureViews {
    pub(super) albedo: wgpu::TextureView,
    pub(super) normal: wgpu::TextureView,
    pub(super) ao: wgpu::TextureView,
    pub(super) rm: wgpu::TextureView,
    pub(super) aniso: wgpu::TextureView,
    pub(super) skin_mask: wgpu::TextureView,
    pub(super) skin_falloff: wgpu::TextureView,
    pub(super) eye_albedo: wgpu::TextureView,
    pub(super) eye_mask: wgpu::TextureView,
    pub(super) sticker_data: wgpu::TextureView,
    pub(super) sticker_color: wgpu::TextureView,
    pub(super) self_illum_mask: wgpu::TextureView,
    pub(super) detail: wgpu::TextureView,
}

pub(super) fn create_actor_material_bind_group(
    device: &wgpu::Device,
    pipelines: &ActorPbrPipelines,
    mat_buf: &wgpu::Buffer,
    views: &ActorMaterialTextureViews,
) -> wgpu::BindGroup {
    let ibl = pipelines.active_ibl();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("actor-pbr-mat-bg"),
        layout: &pipelines.material_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: mat_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&views.albedo),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&views.normal),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&views.ao),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(&views.rm),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(&views.aniso),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(&views.skin_mask),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(&views.skin_falloff),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: wgpu::BindingResource::TextureView(&views.eye_albedo),
            },
            wgpu::BindGroupEntry {
                binding: 9,
                resource: wgpu::BindingResource::TextureView(&views.eye_mask),
            },
            wgpu::BindGroupEntry {
                binding: 10,
                resource: wgpu::BindingResource::TextureView(&views.sticker_data),
            },
            wgpu::BindGroupEntry {
                binding: 11,
                resource: wgpu::BindingResource::TextureView(&views.sticker_color),
            },
            wgpu::BindGroupEntry {
                binding: 12,
                resource: ibl.uniform_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 13,
                resource: wgpu::BindingResource::TextureView(&ibl.brdf_lut_view),
            },
            wgpu::BindGroupEntry {
                binding: 14,
                resource: wgpu::BindingResource::TextureView(&ibl.ibl_atlas_view),
            },
            wgpu::BindGroupEntry {
                binding: 15,
                resource: wgpu::BindingResource::TextureView(&ibl.ibl_grid_view),
            },
            wgpu::BindGroupEntry {
                binding: 16,
                resource: ibl.probe_indices_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 17,
                resource: ibl.probes_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 18,
                resource: wgpu::BindingResource::TextureView(&views.self_illum_mask),
            },
            wgpu::BindGroupEntry {
                binding: 19,
                resource: wgpu::BindingResource::TextureView(&views.detail),
            },
            wgpu::BindGroupEntry {
                binding: 20,
                resource: wgpu::BindingResource::Sampler(&pipelines.eye_mirror_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 21,
                resource: wgpu::BindingResource::Sampler(&pipelines.sss_mask_sampler),
            },
        ],
    })
}

fn attachment_local(att: &NativeModelAttachment) -> Mat4 {
    Mat4::from_rotation_translation(
        Quat::from_array(att.local_rotation).normalize(),
        Vec3::from_array(att.local_position),
    )
}

/// The secondary item's origin is the authored holster center, which can
/// belong to a different bone than the hand grip used by an active weapon.
pub(super) fn holster_inverse_bind(
    attachment: &NativeModelAttachment,
    inverse_binds: &[Mat4],
) -> Option<Mat4> {
    Some(attachment_local(attachment).inverse() * *inverse_binds.get(attachment.bone_index)?)
}

impl GpuCosmeticModel {
    /// Queries the world-space transform of a named MDAT attachment (`muzzle_flash`, `weapon_eject`,
    /// `camera_buymenu`, `vibe_charm_swing`, etc.) given the model's posed bone world matrices.
    #[must_use]
    pub fn world_attachment_matrix(
        &self,
        name: &str,
        model_world_bones: &[Mat4],
        root_world: Mat4,
    ) -> Option<Mat4> {
        let att = self.attachments.get(&name.to_ascii_lowercase())?;
        let bone_mat = model_world_bones
            .get(att.bone_index)
            .copied()
            .unwrap_or(Mat4::IDENTITY);
        Some(root_world * bone_mat * attachment_local(att))
    }

    /// Updates the StatTrak LED counter across all StatTrak material draws of this weapon.
    pub fn update_stattrak(&mut self, queue: &wgpu::Queue, count: u32) {
        let clamped = count.min(999_999);
        for draw in &mut self.draws {
            if matches!(
                draw.label,
                Some(NativeWeaponLabel::StatTrak | NativeWeaponLabel::StatTrakKnife)
            ) && draw.base_uniforms.flags[3] != clamped
            {
                draw.base_uniforms.flags[3] = clamped;
                queue.write_buffer(
                    &draw.material_buf,
                    0,
                    bytemuck::bytes_of(&draw.base_uniforms),
                );
            }
        }
    }

    /// Rebinds all material bind groups in this model to the active BRDF LUT and local parallax
    /// IBL stored on `pipelines` (call once after loading or unloading a map).
    pub fn rebind_ibl(&mut self, device: &wgpu::Device, pipelines: &ActorPbrPipelines) {
        for draw in &mut self.draws {
            draw.material_bg = create_actor_material_bind_group(
                device,
                pipelines,
                &draw.material_buf,
                &draw.material_views,
            );
        }
    }

    /// Updates world-space raytraced eyeball matrices for character models with `eyeballs`.
    pub fn update_eye_transforms(
        &mut self,
        queue: &wgpu::Queue,
        model_world_bones: &[Mat4],
        root_world: Mat4,
    ) {
        let Some(rig) = self.eye_rig else {
            return;
        };
        let left_m = root_world
            * model_world_bones
                .get(rig.left_bone)
                .copied()
                .unwrap_or(Mat4::IDENTITY);
        let right_m = root_world
            * model_world_bones
                .get(rig.right_bone)
                .copied()
                .unwrap_or(Mat4::IDENTITY);
        let target = rig
            .target_bone
            .and_then(|tb| model_world_bones.get(tb).copied())
            .map_or(Vec3::ZERO, |tm| (root_world * tm).w_axis.truncate());

        for draw in &mut self.draws {
            if (draw.base_uniforms.flags[0] & FLAG_HAS_EYEBALLS) != 0 {
                draw.base_uniforms.eye_left_world = left_m.to_cols_array_2d();
                draw.base_uniforms.eye_right_world = right_m.to_cols_array_2d();
                draw.base_uniforms.eye_target_world = [target.x, target.y, target.z, 1.0];
                queue.write_buffer(
                    &draw.material_buf,
                    0,
                    bytemuck::bytes_of(&draw.base_uniforms),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holstered_weapon_aligns_its_authored_center_to_the_player_socket() {
        let bone =
            Mat4::from_rotation_translation(Quat::from_rotation_y(1.1), Vec3::new(1.0, 4.0, 8.0));
        let center = NativeModelAttachment {
            name: "weapon_holster_center".into(),
            bone_index: 1,
            local_position: [3.0, -5.0, 2.0],
            local_rotation: Quat::from_rotation_x(-0.8).to_array(),
        };
        let inverse = holster_inverse_bind(&center, &[Mat4::IDENTITY, bone.inverse()]).unwrap();
        let socket =
            Mat4::from_rotation_translation(Quat::from_rotation_z(0.45), Vec3::new(25.0, 2.0, 5.0));
        let mounted = socket * inverse * bone * attachment_local(&center);
        assert!(mounted.abs_diff_eq(socket, 1e-4));
        assert!(holster_inverse_bind(&center, &[Mat4::IDENTITY]).is_none());
    }
}
