//! GPU-uploaded CS2 cosmetic agent, glove, and weapon models with full PBR materials.

use std::collections::HashMap;

use glam::{Mat4, Vec3};
use vibe_cs_source_assets::{
    NativeActorMaterial, NativeAlphaMode, NativeBoneTransform, NativeIronsightOpacity,
    NativeModelAttachment, NativeModelRole, NativeSkinnedModel, NativeWeaponLabel,
};
use wgpu::util::DeviceExt;

use crate::{
    animation_rig::DualGripSplit,
    gpu::GpuContext,
    map_gpu::{upload_fallback_textures, upload_native_texture_2d},
};

use super::geometry::{
    compute_welded_smooth_normals, detect_eye_rig, resolve_vertex_tangents, rows3x4_to_mat4,
};
use super::model_runtime::{ActorMaterialTextureViews, create_actor_material_bind_group};
use super::surface_features::apply_surface_features;
use super::textures::{create_fallback_2d_array, upload_sticker_arrays};
use super::{
    ActorPbrMaterialUniforms, ActorPbrPipelines, ActorVertexFull, CharmSwingSolver,
    FLAG_EYE_POINT_AT_TARGET, FLAG_HAS_ANISO, FLAG_HAS_AO, FLAG_HAS_CLOTH_SHEEN,
    FLAG_HAS_DISTANCE_CONTRAST, FLAG_HAS_EYEBALLS, FLAG_HAS_NORMAL, FLAG_HAS_RIM_MASK, FLAG_HAS_RM,
    FLAG_HAS_SKIN_SSS, FLAG_HAS_SPHERICAL_ANISO, FLAG_HAS_STICKERS, FLAG_IS_ADDITIVE,
    FLAG_IS_BLEND, FLAG_IS_CUTOUT, FLAG_IS_HAIR, FLAG_IS_STATTRAK, FLAG_IS_UNLIT, FLAG_IS_WEAPON,
    FLAG_METAL_FROM_ALPHA, FLAG_NORMAL_ROUGHNESS_BLUE, FLAG_PACKED_SURFACE, FLAG_TWO_SIDED,
};
/// One draw call within a [`GpuCosmeticModel`].
#[derive(Debug)]
pub struct GpuCosmeticDraw {
    pub first_index: u32,
    pub index_count: u32,
    pub material_bg: wgpu::BindGroup,
    pub material_buf: wgpu::Buffer,
    pub(super) material_views: ActorMaterialTextureViews,
    pub base_uniforms: ActorPbrMaterialUniforms,
    pub alpha_mode: NativeAlphaMode,
    pub additive: bool,
    pub two_sided: bool,
    pub ironsight_opacity: Option<NativeIronsightOpacity>,
    pub label: Option<NativeWeaponLabel>,
}

/// Eye rig bone indices for dynamic raytraced eye transforms.
#[derive(Debug, Clone, Copy)]
pub struct EyeRigIndices {
    pub left_bone: usize,
    pub right_bone: usize,
    pub target_bone: Option<usize>,
    pub left_bind: Mat4,
    pub right_bind: Mat4,
}

/// GPU-uploaded CS2 skinned agent, glove, or weapon model with full PBR materials & MDAT attachments.
pub struct GpuCosmeticModel {
    pub role: NativeModelRole,
    pub model_path: String,
    pub rig: Option<String>,
    pub vertex_buffer: wgpu::Buffer,
    pub index_buffer: wgpu::Buffer,
    pub draws: Vec<GpuCosmeticDraw>,
    pub bone_names: Vec<String>,
    pub(crate) ao_capsules: Vec<vibe_cs_source_assets::NativeAoCapsule>,
    pub(crate) twist_constraints: Vec<vibe_cs_source_assets::NativeTwistConstraint>,
    pub bone_parents: Vec<Option<usize>>,
    pub bone_bind: Vec<NativeBoneTransform>,
    pub inverse_binds: Vec<Mat4>,
    pub attach_inv_bind: Mat4,
    pub(crate) thrown_palette: Vec<Mat4>,
    pub holster_inv_bind: Mat4,
    pub attachments: HashMap<String, NativeModelAttachment>,
    pub dual_grip: Option<DualGripSplit>,
    pub eye_rig: Option<EyeRigIndices>,
    pub charm_swing: Option<CharmSwingSolver>,
    pub local_bounds_min: Vec3,
    pub local_bounds_max: Vec3,
}

impl std::fmt::Debug for GpuCosmeticModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuCosmeticModel")
            .field("model_path", &self.model_path)
            .field("role", &self.role)
            .field("draws", &self.draws.len())
            .field("bones", &self.bone_names.len())
            .field("attachments", &self.attachments.len())
            .finish_non_exhaustive()
    }
}

impl GpuCosmeticModel {
    /// Uploads a [`NativeSkinnedModel`] with full Source 2 PBR materials, welded smooth normals,
    /// explicit tangents, UV2, holo/glitter sticker arrays, and MDAT attachments.
    pub fn upload(
        gpu: &GpuContext,
        pipelines: &ActorPbrPipelines,
        model: &NativeSkinnedModel,
        is_weapon: bool,
    ) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let fallbacks = upload_fallback_textures(device, queue);
        let fallback_arr = create_fallback_2d_array(device, queue);

        let bone_names: Vec<String> = model.bones.iter().map(|b| b.name.clone()).collect();
        let bone_parents: Vec<Option<usize>> = model.bones.iter().map(|b| b.parent).collect();
        let bone_bind: Vec<NativeBoneTransform> = model.bones.iter().map(|b| b.bind).collect();
        let inverse_binds: Vec<Mat4> = model
            .inverse_binds
            .iter()
            .map(|rows| rows3x4_to_mat4(*rows))
            .collect();
        let attach_inv_bind = rows3x4_to_mat4(model.attach_inv_bind);
        let thrown_palette = model
            .thrown_bones
            .iter()
            .zip(&inverse_binds)
            .map(|(bone, inverse)| rows3x4_to_mat4(*bone) * *inverse)
            .collect();

        let holster_inv_bind = model
            .attachments
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case("weapon_holster_center"))
            .and_then(|a| super::model_runtime::holster_inverse_bind(a, &inverse_binds))
            .unwrap_or(attach_inv_bind);
        let eye_rig = detect_eye_rig(&bone_names, &inverse_binds, &model.materials);

        let mut tex_cache: HashMap<(usize, bool), wgpu::TextureView> = HashMap::new();
        let mut get_tex = |idx: usize, srgb: bool| -> Option<wgpu::TextureView> {
            if let Some(v) = tex_cache.get(&(idx, srgb)) {
                return Some(v.clone());
            }
            let desc = model.textures.get(idx)?;
            let view = upload_native_texture_2d(device, queue, desc, srgb, gpu.has_bc_compression)?;
            tex_cache.insert((idx, srgb), view.clone());
            Some(view)
        };

        let mut mat_entries: Vec<(
            wgpu::BindGroup,
            wgpu::Buffer,
            ActorMaterialTextureViews,
            ActorPbrMaterialUniforms,
            &NativeActorMaterial,
        )> = Vec::with_capacity(model.materials.len());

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
            let (rm_view, has_rm) = mat
                .roughness_metalness
                .and_then(|i| get_tex(i, false))
                .map_or_else(|| (fallbacks.white_view.clone(), false), |v| (v, true));
            let (aniso_view, has_aniso) = mat
                .anisotropic_gloss
                .and_then(|i| get_tex(i, false))
                .map_or_else(|| (fallbacks.white_view.clone(), false), |v| (v, true));
            let (skin_mask_view, skin_falloff_view, has_skin) = if let Some(sss) = mat.skin_sss {
                let m = get_tex(sss.mask, false).unwrap_or_else(|| fallbacks.black_view.clone());
                let f = get_tex(sss.diffuse_falloff, true)
                    .unwrap_or_else(|| fallbacks.white_view.clone());
                (m, f, true)
            } else {
                (
                    mat.hair_mask
                        .and_then(|i| get_tex(i, false))
                        .unwrap_or_else(|| fallbacks.black_view.clone()),
                    fallbacks.white_view.clone(),
                    false,
                )
            };
            let (eye_albedo_view, eye_mask_view, has_eyes) = if let (Some(eyes), Some(_)) =
                (mat.eyeballs, eye_rig)
            {
                let a = get_tex(eyes.albedo, true).unwrap_or_else(|| fallbacks.white_view.clone());
                let m = get_tex(eyes.mask, false).unwrap_or_else(|| fallbacks.black_view.clone());
                (a, m, true)
            } else {
                (
                    fallbacks.white_view.clone(),
                    fallbacks.black_view.clone(),
                    false,
                )
            };

            let sticker_upload = upload_sticker_arrays(device, queue, model, &mat.sticker_finishes);

            let mut uniforms = ActorPbrMaterialUniforms::default();
            let mut flags = 0u32;
            // `g_tSelfIllumMask` is `SrgbRead(true)` (w9a_csgo_complex_vrf.vfx:426); no mask = unmasked.
            let self_illum_mask_view = mat
                .self_illum
                .and_then(|si| si.mask)
                .and_then(|i| get_tex(i, true))
                .unwrap_or_else(|| fallbacks.white_view.clone());
            // `g_tDetail` stays encoded (srgb = false), matching the world Mod2X detail path.
            let detail_tex = mat
                .detail
                .and_then(|d| d.texture)
                .and_then(|i| get_tex(i, false));
            apply_surface_features(
                &mut uniforms,
                &mut flags,
                mat.self_illum.as_ref(),
                mat.detail.as_ref(),
                detail_tex.is_some(),
            );
            let detail_view = detail_tex.unwrap_or_else(|| fallbacks.white_view.clone());
            if has_normal {
                flags |= FLAG_HAS_NORMAL;
                if mat.normal_roughness_in_blue {
                    flags |= FLAG_NORMAL_ROUGHNESS_BLUE;
                }
            }
            if has_ao {
                flags |= FLAG_HAS_AO;
            }
            if has_rm {
                flags |= FLAG_HAS_RM;
                if mat.ao.is_some() && mat.ao_channel == 2 {
                    flags |= FLAG_PACKED_SURFACE;
                    if !is_weapon && mat.ao != mat.roughness_metalness {
                        flags |= FLAG_HAS_RIM_MASK;
                    }
                    if !is_weapon && (0.0..1.0).contains(&mat.metalness_transition_bias) {
                        uniforms.detail_u[3] = mat.metalness_transition_bias;
                    }
                }
            }
            if mat.metal_from_albedo_alpha {
                flags |= FLAG_METAL_FROM_ALPHA;
            }
            if let Some(sheen) = mat.cloth_sheen {
                flags |= FLAG_HAS_CLOTH_SHEEN;
                uniforms.cloth_sheen = sheen;
            }
            if has_skin && let Some(sss) = mat.skin_sss {
                flags |= FLAG_HAS_SKIN_SSS;
                uniforms.skin_params = [
                    sss.normal_softness[0],
                    sss.normal_softness[1],
                    sss.normal_softness[2],
                    sss.curvature_scale,
                ];
            }
            if has_aniso {
                flags |= FLAG_HAS_ANISO;
                if let Some(sph) = mat.spherical_anisotropy {
                    flags |= FLAG_HAS_SPHERICAL_ANISO;
                    uniforms.spherical_aniso = [sph.pole[0], sph.pole[1], sph.pole[2], sph.angle];
                }
            }
            if has_eyes && let (Some(eyes), Some(rig)) = (mat.eyeballs, eye_rig) {
                flags |= FLAG_HAS_EYEBALLS;
                if eyes.point_at_target && rig.target_bone.is_some() {
                    flags |= FLAG_EYE_POINT_AT_TARGET;
                }
                uniforms.eye_shape = [eyes.radius, eyes.iris_size, eyes.pupil_size, eyes.hue_shift];
                uniforms.eye_extra = [eyes.saturation, eyes.walleye[0], eyes.walleye[1], 0.0];
                let lp = rig.left_bind.w_axis.truncate();
                let rp = rig.right_bind.w_axis.truncate();
                uniforms.eye_left_bind = [lp.x, lp.y, lp.z, 0.0];
                uniforms.eye_right_bind = [rp.x, rp.y, rp.z, 0.0];
                uniforms.eye_left_world = rig.left_bind.to_cols_array_2d();
                uniforms.eye_right_world = rig.right_bind.to_cols_array_2d();
            }
            if mat.hair {
                flags |= FLAG_IS_HAIR;
                let [shift, rough_scale, transmission] = mat.hair_gloss;
                uniforms.material_extras = [0.0, shift, rough_scale, transmission];
            }
            uniforms.material_extras[0] = mat.pearlescent_scale;
            if let Some(dc) = mat.distance_contrast {
                flags |= FLAG_HAS_DISTANCE_CONTRAST;
                uniforms.distance_contrast = dc;
            }
            if mat.alpha_cutout || mat.alpha_mode == NativeAlphaMode::Cutout {
                flags |= FLAG_IS_CUTOUT;
            }
            if mat.alpha_mode == NativeAlphaMode::Blend {
                flags |= FLAG_IS_BLEND;
            }
            if mat.additive {
                flags |= FLAG_IS_ADDITIVE;
            }
            if mat.unlit {
                flags |= FLAG_IS_UNLIT;
            }
            if mat.two_sided {
                flags |= FLAG_TWO_SIDED;
            }
            if is_weapon && !mat.normal_roughness_in_blue {
                flags |= FLAG_IS_WEAPON;
            }
            if matches!(
                mat.label,
                Some(NativeWeaponLabel::StatTrak | NativeWeaponLabel::StatTrakKnife)
            ) {
                flags |= FLAG_IS_STATTRAK;
            }

            let (sticker_data_view, sticker_color_view, sticker_count) =
                if let Some(st) = sticker_upload {
                    flags |= FLAG_HAS_STICKERS;
                    uniforms.sticker_proj_size =
                        [st.proj_size[0] as f32, st.proj_size[1] as f32, 0.0, 0.0];
                    uniforms.sticker_levels = st.levels;
                    uniforms.sticker_meta = st.meta;
                    uniforms.sticker_extra = st.extra;
                    (st.data_view, st.color_view, st.count)
                } else {
                    (fallback_arr.clone(), fallback_arr.clone(), 0)
                };

            let (is_mode, is_param, base_alpha) = match mat.ironsight_opacity {
                Some(NativeIronsightOpacity::Constant { value }) => (0.0, value, value),
                Some(NativeIronsightOpacity::IronsightPower { exponent }) => (1.0, exponent, 1.0),
                Some(NativeIronsightOpacity::IronsightScale { scale }) => (2.0, scale, scale),
                None => (0.0, mat.tint[3], mat.tint[3]),
            };

            uniforms.flags = [flags, u32::from(mat.ao_channel), sticker_count, 0];
            uniforms.surface_params = [
                mat.alpha_cutoff,
                mat.metalness,
                mat.reflectance,
                mat.metalness_transition_bias,
            ];
            uniforms.metal_and_opacity = [
                mat.metalness_range[0],
                mat.metalness_range[1],
                is_mode,
                is_param,
            ];
            uniforms.linear_tint = [
                mat.linear_tint[0],
                mat.linear_tint[1],
                mat.linear_tint[2],
                base_alpha,
            ];

            let mat_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("actor-pbr-mat-uniform"),
                contents: bytemuck::bytes_of(&uniforms),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
            let views = ActorMaterialTextureViews {
                albedo: albedo_view,
                normal: normal_view,
                ao: ao_view,
                rm: rm_view,
                aniso: aniso_view,
                skin_mask: skin_mask_view,
                skin_falloff: skin_falloff_view,
                eye_albedo: eye_albedo_view,
                eye_mask: eye_mask_view,
                sticker_data: sticker_data_view,
                sticker_color: sticker_color_view,
                self_illum_mask: self_illum_mask_view,
                detail: detail_view,
            };
            let bg = create_actor_material_bind_group(device, pipelines, &mat_buf, &views);
            mat_entries.push((bg, mat_buf, views, uniforms, mat));
        }

        let smooth_normals = compute_welded_smooth_normals(&model.positions, &model.indices);
        let tangents = resolve_vertex_tangents(
            &model.positions,
            &model.normals,
            &model.uvs,
            &model.indices,
            &model.tangents,
        );

        let mut bmin = Vec3::splat(f32::INFINITY);
        let mut bmax = Vec3::splat(f32::NEG_INFINITY);
        let verts: Vec<ActorVertexFull> = (0..model.positions.len())
            .map(|i| {
                let p = model.positions[i];
                let pv = Vec3::from_array(p);
                bmin = bmin.min(pv);
                bmax = bmax.max(pv);
                ActorVertexFull {
                    pos: p,
                    normal: model.normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]),
                    smooth_normal: smooth_normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]),
                    tangent: tangents.get(i).copied().unwrap_or([0.0, 0.0, 0.0, 1.0]),
                    uv: model.uvs.get(i).copied().unwrap_or([0.0, 0.0]),
                    uv2: model.uvs2.get(i).copied().unwrap_or([0.0, 0.0]),
                    sss_curvature: model
                        .sss_curvatures
                        .get(i)
                        .copied()
                        .flatten()
                        .map_or([0.0, 0.0], |value| [value, 1.0]),
                    joints: model.joints.get(i).copied().unwrap_or([0; 4]),
                    weights: model.weights.get(i).copied().unwrap_or([255, 0, 0, 0]),
                }
            })
            .collect();
        if !bmin.is_finite() {
            bmin = Vec3::splat(-1.0);
            bmax = Vec3::splat(1.0);
        }

        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("actor-pbr-vb"),
            contents: bytemuck::cast_slice(&verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("actor-pbr-ib"),
            contents: bytemuck::cast_slice(&model.indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        let draws: Vec<GpuCosmeticDraw> = model
            .draws
            .iter()
            .filter_map(|d| {
                let (bg, buf, views, uniforms, mat) = mat_entries.get(d.material)?;
                Some(GpuCosmeticDraw {
                    first_index: d.first_index,
                    index_count: d.index_count,
                    material_bg: bg.clone(),
                    material_buf: buf.clone(),
                    material_views: views.clone(),
                    base_uniforms: *uniforms,
                    alpha_mode: mat.alpha_mode,
                    additive: mat.additive,
                    two_sided: mat.two_sided,
                    ironsight_opacity: mat.ironsight_opacity,
                    label: mat.label,
                })
            })
            .collect();

        let attachments: HashMap<String, NativeModelAttachment> = model
            .attachments
            .iter()
            .map(|a| (a.name.to_ascii_lowercase(), a.clone()))
            .collect();

        let dual_grip = if model.role == NativeModelRole::ThirdPerson {
            DualGripSplit::detect(model)
        } else {
            None
        };

        let charm_swing = attachments
            .get("vibe_charm_swing")
            .and_then(|att| CharmSwingSolver::from_model(model, att.bone_index, &inverse_binds));

        Self {
            role: model.role,
            model_path: model.model_path.clone(),
            rig: model.rig.clone(),
            vertex_buffer,
            index_buffer,
            draws,
            bone_names,
            ao_capsules: model.ao_capsules.clone(),
            twist_constraints: model.twist_constraints.clone(),
            bone_parents,
            bone_bind,
            inverse_binds,
            attach_inv_bind,
            thrown_palette,
            holster_inv_bind,
            attachments,
            dual_grip,
            eye_rig,
            charm_swing,
            local_bounds_min: bmin,
            local_bounds_max: bmax,
        }
    }
}
