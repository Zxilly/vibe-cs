use std::collections::HashMap;

use bytemuck::Zeroable;
use glam::Mat4;
use vibe_cs_source_assets::{
    NativeAlphaMode, NativeBatch, NativeFoliageVolume, NativeMapScene, NativeMaterial,
};
use wgpu::util::DeviceExt;

use crate::{
    gpu::GpuContext,
    map_gpu::{DrawBucket, upload_fallback_textures, upload_native_texture_2d},
};

use super::{
    MapFullPipelines, MapMaterialUniforms,
    material_features::{apply_blend_modes, apply_surface_and_water_features, resolve_draw_bucket},
};

pub(super) struct MaterialUploadState {
    pub(super) u: MapMaterialUniforms,
    pub(super) flags0: u32,
    pub(super) flags1: u32,
    pub(super) blend_kind: u32,
    pub(super) detail_mode: u32,
    pub(super) tex_base: wgpu::TextureView,
    pub(super) tex_layer1: wgpu::TextureView,
    pub(super) tex_layer2: wgpu::TextureView,
    pub(super) tex_height0: wgpu::TextureView,
    pub(super) tex_height1: wgpu::TextureView,
    pub(super) tex_height2: wgpu::TextureView,
    pub(super) tex_normal0: wgpu::TextureView,
    pub(super) tex_normal1: wgpu::TextureView,
    pub(super) tex_normal2: wgpu::TextureView,
    pub(super) tex_ao0: wgpu::TextureView,
    pub(super) tex_ao1: wgpu::TextureView,
    pub(super) tex_ao2: wgpu::TextureView,
    pub(super) tex_aux: wgpu::TextureView,
    pub(super) tex_foliage_vol: wgpu::TextureView,
    /// `blend_color_overlay` texture (binding 15), separate from layer-1 AO / self-illum (`tex_ao1`).
    pub(super) tex_overlay: wgpu::TextureView,
    /// Dedicated micro-detail normal map (binding 16) so base normals never clobber detail normals.
    pub(super) tex_detail_normal: wgpu::TextureView,
    pub(super) tex_detail_color: wgpu::TextureView,
    /// Dedicated metalness texture (binding 18) so layer-0 AO (`tex_ao0`) never clobbers it.
    pub(super) tex_metalness: wgpu::TextureView,
    /// Dedicated self-illum mask (binding 19) so layer-1 AO (`tex_ao1`) never collides with it.
    pub(super) tex_self_illum: wgpu::TextureView,
    /// Dedicated wetness-wave normal map (binding 20) so detail/tint mask (`tex_aux`) never collides.
    pub(super) tex_wet_waves: wgpu::TextureView,
}

// 鈹€鈹€ Extended Source 2 Material Uploader (`GpuMapMaterialExtended`) 鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€

/// Draw routing category for [`GpuMapMaterialExtended`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtendedDrawBucket {
    Standard(DrawBucket),
    CutoutA2CFront,
    CutoutA2CDouble,
    Water,
    Glass,
}

/// Complete GPU material uniforms + `@group(1)` bind group supporting all Wave 1 Source 2 features.
pub struct GpuMapMaterialExtended {
    pub bucket: ExtendedDrawBucket,
    pub no_shadow_cast: bool,
    pub uniform_buf: wgpu::Buffer,
    pub bind_group: wgpu::BindGroup,
    pub depth_bind_group: wgpu::BindGroup,
    pub uniforms: MapMaterialUniforms,
}

impl std::fmt::Debug for GpuMapMaterialExtended {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuMapMaterialExtended")
            .field("bucket", &self.bucket)
            .field("flags", &self.uniforms.flags)
            .finish_non_exhaustive()
    }
}

impl GpuMapMaterialExtended {
    /// Only the model and flags, cutout alpha and foliage wind are needed by
    /// map prepasses and casters. Keep the same buffer for prop and fade updates.
    pub(crate) fn create_depth_bind_group(
        device: &wgpu::Device,
        pipelines: &MapFullPipelines,
        uniforms: &wgpu::Buffer,
        base: &wgpu::TextureView,
        foliage: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("map-depth-mat-bg"),
            layout: &pipelines.depth_material_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(base),
                },
                wgpu::BindGroupEntry {
                    binding: 14,
                    resource: wgpu::BindingResource::TextureView(foliage),
                },
            ],
        })
    }

    /// Builds and uploads a complete Source 2 material into `@group(1)` for `map_full.wgsl`.
    #[allow(clippy::too_many_arguments)]
    pub fn upload(
        gpu: &GpuContext,
        pipelines: &MapFullPipelines,
        scene: &NativeMapScene,
        batch: &NativeBatch,
        mat: &NativeMaterial,
        model: Mat4,
        is_sky: bool,
        is_dynamic_prop: bool,
        tex_cache: &mut HashMap<(usize, bool), wgpu::TextureView>,
        vol_cache: &mut HashMap<usize, wgpu::TextureView>,
    ) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let fallbacks = upload_fallback_textures(device, queue);
        let fallback_vol = create_fallback_volume_3d(device, queue);

        let mut get_tex = |idx: usize, srgb: bool| -> Option<wgpu::TextureView> {
            if let Some(v) = tex_cache.get(&(idx, srgb)) {
                return Some(v.clone());
            }
            let desc = scene.textures.get(idx)?;
            let v = upload_native_texture_2d(device, queue, desc, srgb, gpu.has_bc_compression)?;
            tex_cache.insert((idx, srgb), v.clone());
            Some(v)
        };

        let mut get_vol = |idx: usize| -> Option<wgpu::TextureView> {
            if let Some(v) = vol_cache.get(&idx) {
                return Some(v.clone());
            }
            let vol = scene.foliage_volumes.get(idx)?;
            let v = upload_foliage_volume_3d(device, queue, vol)?;
            vol_cache.insert(idx, v.clone());
            Some(v)
        };

        let is_mod2x = mat.alpha == NativeAlphaMode::Mod2x;
        let is_multiply = mat.alpha == NativeAlphaMode::Multiply;

        let tex_base = mat
            .texture
            .and_then(|i| get_tex(i, !(is_mod2x || is_multiply)))
            .unwrap_or_else(|| fallbacks.white_view.clone());
        let tex_layer1 = fallbacks.white_view.clone();
        let tex_layer2 = fallbacks.white_view.clone();
        let tex_height0 = fallbacks.white_view.clone();
        let tex_height1 = fallbacks.white_view.clone();
        let tex_height2 = fallbacks.white_view.clone();
        let tex_normal0 = fallbacks.flat_normal_view.clone();
        let tex_normal1 = fallbacks.flat_normal_view.clone();
        let tex_normal2 = fallbacks.flat_normal_view.clone();
        let tex_ao0 = fallbacks.white_view.clone();
        let tex_ao1 = fallbacks.white_view.clone();
        let tex_ao2 = fallbacks.white_view.clone();
        let mut tex_aux = fallbacks.white_view.clone();
        let tex_foliage_vol = fallback_vol;
        let tex_overlay = fallbacks.white_view.clone();
        let tex_detail_normal = fallbacks.flat_normal_view.clone();
        let tex_detail_color = fallbacks.white_view.clone();
        let mut tex_metalness = fallbacks.white_view.clone();
        // A missing / failed self-illum mask must not emit: black keeps `F_SELF_ILLUM` dark instead of
        // turning the whole surface into a full-strength emitter.
        let tex_self_illum = fallbacks.black_view.clone();
        let tex_wet_waves = fallbacks.flat_normal_view.clone();

        let mut flags0: u32 = 0;
        let mut flags1: u32 = 0;
        let blend_kind: u32 = 0;
        let detail_mode: u32 = 0;

        if mat.unlit {
            flags0 |= 1;
        }
        if batch.has_lightmap && !is_sky {
            flags0 |= 2;
        }
        if batch.has_vertex_light {
            flags0 |= 32;
        }
        if mat.is_water || mat.water.is_some() {
            flags0 |= 64;
        }
        if mat.glass.is_some() {
            flags0 |= 256;
        }
        if mat.alpha == NativeAlphaMode::Cutout {
            flags0 |= 512;
        }
        if is_mod2x {
            flags0 |= 1024;
        }
        if is_multiply {
            flags0 |= 2048;
        }
        if is_sky {
            flags0 |= 4096;
        }
        if is_dynamic_prop {
            flags0 |= 8192;
        }
        if mat.dont_flip_backface_normals {
            flags0 |= 536_870_912;
        }
        if mat.alpha == NativeAlphaMode::Additive {
            flags1 |= 524_288;
        }
        if super::material_features::has_pixel_probes(
            mat,
            batch.has_lightmap,
            batch.has_vertex_light,
        ) {
            flags1 |= super::material_features::FLAG1_PIXEL_PROBES;
        }

        if matches!(
            mat.shader.as_str(),
            "csgo_lightmappedgeneric" | "csgo_vertexlitgeneric"
        ) {
            flags1 |= 1 << 26;
            if mat.specular[0] {
                flags1 |= 1 << 27;
            }
            if mat.specular[1] {
                flags1 |= 1 << 28;
            }
        }

        let mut u = MapMaterialUniforms::zeroed();
        u.generic_ao_scale = [mat.ambient_occlusion_scale, 0.0, 0.0, 0.0];
        u.model = model.to_cols_array_2d();
        u.alpha_params = [
            mat.alpha_cutoff,
            if matches!(
                mat.alpha,
                NativeAlphaMode::Blend | NativeAlphaMode::Additive
            ) {
                mat.opacity
            } else {
                1.0
            },
            1.0, // fade_opacity
            if batch.overlay { 1.0 } else { 0.0 },
        ];
        u.pbr_params = [mat.metalness, mat.reflectance, mat.model_tint_amount, 0.0];
        u.uv_xform = [
            if mat.uv_scale[0] == 0.0 {
                1.0
            } else {
                mat.uv_scale[0]
            },
            if mat.uv_scale[1] == 0.0 {
                1.0
            } else {
                mat.uv_scale[1]
            },
            mat.uv_offset[0],
            mat.uv_offset[1],
        ];
        u.scroll_anim = [mat.scroll[0], mat.scroll[1], 1.0, 1.0];
        u.color_tint = [mat.tint[0], mat.tint[1], mat.tint[2], 0.0];
        u.tint1 = [1.0; 4];
        u.tint2 = [1.0; 4];

        // Identity 3x4 color matrices by default
        let id_r0 = [1.0, 0.0, 0.0, 0.0];
        let id_r1 = [0.0, 1.0, 0.0, 0.0];
        let id_r2 = [0.0, 0.0, 1.0, 0.0];
        u.tinted_m0_r0 = id_r0;
        u.tinted_m0_r1 = id_r1;
        u.tinted_m0_r2 = id_r2;
        u.tinted_m1_r0 = id_r0;
        u.tinted_m1_r1 = id_r1;
        u.tinted_m1_r2 = id_r2;
        u.tinted_m2_r0 = id_r0;
        u.tinted_m2_r1 = id_r1;
        u.tinted_m2_r2 = id_r2;
        u.correct_rows = [
            id_r0, id_r1, id_r2, id_r0, id_r1, id_r2, id_r0, id_r1, id_r2,
        ];
        u.env_ao_levels = [[0.0, 1.0, 1.0, 0.0]; 3];
        u.env_ao_blend = [0.0, 1.0, 0.0, 1.0];
        if !mat.environment_ao.is_empty() {
            flags1 |= 16_777_216;
            for (i, occ) in mat.environment_ao.iter().take(3).enumerate() {
                u.env_ao_levels[i] = [occ.levels[0], occ.levels[1], occ.levels[2], 1.0];
                if i == 1 {
                    u.env_ao_blend[0] = occ.combine;
                    u.env_ao_blend[1] = occ.replace;
                } else if i == 2 {
                    u.env_ao_blend[2] = occ.combine;
                    u.env_ao_blend[3] = occ.replace;
                }
            }
        }
        u.hmeta0 = [1.0, 0.0, 0.0, 0.0];
        u.hmeta1 = [1.0, 0.0, 0.0, 0.0];
        u.hmeta2 = [1.0, 0.0, 0.0, 0.0];
        u.l0_u = [1.0, 0.0, 0.0, 1.0];
        u.l0_v = [0.0, 1.0, 0.0, 0.0];
        u.l1_u = [1.0, 0.0, 0.0, 1.0];
        u.l1_v = [0.0, 1.0, 0.0, 0.0];
        u.l2_u = [1.0, 0.0, 0.0, 1.0];
        u.l2_v = [0.0, 1.0, 0.0, 0.0];
        u.n0_u = [1.0, 0.0, 0.0, 1.0];
        u.n0_v = [0.0, 1.0, 0.0, 0.0];
        u.n1_u = [1.0, 0.0, 0.0, 1.0];
        u.n1_v = [0.0, 1.0, 0.0, 0.0];
        u.n2_u = [1.0, 0.0, 0.0, 1.0];
        u.n2_v = [0.0, 1.0, 0.0, 0.0];

        // Animation
        if let Some(anim) = mat.animation {
            flags0 |= 268_435_456;
            u.scroll_anim[2] = anim.grid[0].max(1) as f32;
            u.scroll_anim[3] = anim.grid[1].max(1) as f32;
            u.anim_extra = [
                anim.frames.max(1) as f32,
                anim.frame_seconds.max(1e-4),
                anim.offset_seconds,
                mat.alpha_edge_strength.unwrap_or(-1.0),
            ];
        } else {
            u.anim_extra[3] = mat.alpha_edge_strength.unwrap_or(-1.0);
        }

        // Per-mip alpha cutoffs
        let cutoffs = if !mat.alpha_cutoffs.is_empty() {
            &mat.alpha_cutoffs
        } else if let Some(fol) = &mat.foliage {
            &fol.alpha_cutoffs
        } else {
            &[] as &[f32]
        };
        if cutoffs.len() > 1 {
            flags1 |= 262_144;
            let count = cutoffs.len().min(7);
            let mut packed = [mat.alpha_cutoff; 7];
            for (i, &c) in cutoffs.iter().take(count).enumerate() {
                packed[i] = c;
            }
            u.alpha_cutoffs0 = [packed[0], packed[1], packed[2], packed[3]];
            u.alpha_cutoffs1 = [packed[4], packed[5], packed[6], count as f32];
        }

        // Tint mask
        if let Some(tm) = mat.tint_mask
            && let Some(v) = get_tex(tm, false)
        {
            tex_aux = v;
            flags0 |= 524_288;
        }

        // Metalness texture (dedicated binding 18 so layer-0 AO never overwrites it)
        if let Some(mt) = mat.metalness_texture
            && let Some(v) = get_tex(mt, false)
        {
            tex_metalness = v;
            flags0 |= 1_048_576;
        }
        let mut state = MaterialUploadState {
            u,
            flags0,
            flags1,
            blend_kind,
            detail_mode,
            tex_base,
            tex_layer1,
            tex_layer2,
            tex_height0,
            tex_height1,
            tex_height2,
            tex_normal0,
            tex_normal1,
            tex_normal2,
            tex_ao0,
            tex_ao1,
            tex_ao2,
            tex_aux,
            tex_foliage_vol,
            tex_overlay,
            tex_detail_normal,
            tex_detail_color,
            tex_metalness,
            tex_self_illum,
            tex_wet_waves,
        };

        apply_blend_modes(mat, &mut state, &mut get_tex);

        // `n*_v.w = 1.0` when normal carries roughness in `.b` (non-BC5), `0.0` for 2-ch BC5.
        let has_rough = |idx: usize| -> f32 {
            f32::from(u8::from(scene.textures.get(idx).is_some_and(|t| {
                t.encoding != vibe_cs_source_assets::Encoding::Bc5
            })))
        };
        if let Some((ni, uv, set)) = mat.normal0
            && let Some(v) = get_tex(ni, false)
        {
            state.tex_normal0 = v;
            state.u.n0_u = [uv[0], uv[1], uv[2], f32::from(set)];
            state.u.n0_v = [uv[3], uv[4], uv[5], has_rough(ni)];
            state.flags0 |= 4;
        }
        if let Some(ni) = mat.normal1
            && let Some(v) = get_tex(ni, false)
        {
            state.tex_normal1 = v;
            if let Some((uv, set)) = mat.normal1_uv {
                state.u.n1_u = [uv[0], uv[1], uv[2], f32::from(set)];
                state.u.n1_v = [uv[3], uv[4], uv[5], has_rough(ni)];
            } else {
                state.u.n1_v[3] = has_rough(ni);
            }
            state.flags0 |= 8;
        }
        if let Some((ni, uv, set)) = mat.normal2
            && let Some(v) = get_tex(ni, false)
        {
            state.tex_normal2 = v;
            state.u.n2_u = [uv[0], uv[1], uv[2], f32::from(set)];
            state.u.n2_v = [uv[3], uv[4], uv[5], has_rough(ni)];
            state.flags0 |= 16;
        }

        if let Some((ai, uv, set, ch)) = mat.ao0
            && let Some(v) = get_tex(ai, false)
        {
            state.tex_ao0 = v;
            state.u.ao0_u = [uv[0], uv[1], uv[2], f32::from(set)];
            state.u.ao0_v = [uv[3], uv[4], uv[5], f32::from(ch)];
            state.flags0 |= 65_536;
        }
        if let Some((ai, uv, set, ch)) = mat.ao1
            && let Some(v) = get_tex(ai, false)
        {
            state.tex_ao1 = v;
            state.u.ao1_u = [uv[0], uv[1], uv[2], f32::from(set)];
            state.u.ao1_v = [uv[3], uv[4], uv[5], f32::from(ch)];
            state.flags0 |= 131_072;
        }
        if let Some((ai, uv, set, ch)) = mat.ao2
            && let Some(v) = get_tex(ai, false)
        {
            state.tex_ao2 = v;
            state.u.ao2_u = [uv[0], uv[1], uv[2], f32::from(set)];
            state.u.ao2_v = [uv[3], uv[4], uv[5], f32::from(ch)];
            state.flags0 |= 262_144;
        }

        apply_surface_and_water_features(mat, &mut state, &mut get_tex, &mut get_vol);

        state.u.flags = [
            state.flags0,
            state.flags1,
            state.blend_kind,
            state.detail_mode,
        ];
        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("map-mat-ext-ubo"),
            contents: bytemuck::bytes_of(&state.u),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("map-mat-ext-bg"),
            layout: &pipelines.material_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&state.tex_base),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&state.tex_layer1),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&state.tex_layer2),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&state.tex_height0),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&state.tex_height1),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&state.tex_height2),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(&state.tex_normal0),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(&state.tex_normal1),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::TextureView(&state.tex_normal2),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: wgpu::BindingResource::TextureView(&state.tex_ao0),
                },
                wgpu::BindGroupEntry {
                    binding: 11,
                    resource: wgpu::BindingResource::TextureView(&state.tex_ao1),
                },
                wgpu::BindGroupEntry {
                    binding: 12,
                    resource: wgpu::BindingResource::TextureView(&state.tex_ao2),
                },
                wgpu::BindGroupEntry {
                    binding: 13,
                    resource: wgpu::BindingResource::TextureView(&state.tex_aux),
                },
                wgpu::BindGroupEntry {
                    binding: 14,
                    resource: wgpu::BindingResource::TextureView(&state.tex_foliage_vol),
                },
                wgpu::BindGroupEntry {
                    binding: 15,
                    resource: wgpu::BindingResource::TextureView(&state.tex_overlay),
                },
                wgpu::BindGroupEntry {
                    binding: 16,
                    resource: wgpu::BindingResource::TextureView(&state.tex_detail_normal),
                },
                wgpu::BindGroupEntry {
                    binding: 17,
                    resource: wgpu::BindingResource::TextureView(&state.tex_detail_color),
                },
                wgpu::BindGroupEntry {
                    binding: 18,
                    resource: wgpu::BindingResource::TextureView(&state.tex_metalness),
                },
                wgpu::BindGroupEntry {
                    binding: 19,
                    resource: wgpu::BindingResource::TextureView(&state.tex_self_illum),
                },
                wgpu::BindGroupEntry {
                    binding: 20,
                    resource: wgpu::BindingResource::TextureView(&state.tex_wet_waves),
                },
            ],
        });
        let depth_bind_group = Self::create_depth_bind_group(
            device,
            pipelines,
            &uniform_buf,
            &state.tex_base,
            &state.tex_foliage_vol,
        );
        let bucket = resolve_draw_bucket(mat);
        Self {
            bucket,
            no_shadow_cast: mat.no_shadow_cast,
            uniform_buf,
            bind_group,
            depth_bind_group,
            uniforms: state.u,
        }
    }

    /// Updates dynamic distance-fade opacity (from [`MapVisibilityCuller`]) via a 4-byte partial write.
    pub fn update_fade_opacity(&mut self, queue: &wgpu::Queue, fade_opacity: f32) {
        if (self.uniforms.alpha_params[2] - fade_opacity).abs() > 1e-4 {
            self.uniforms.alpha_params[2] = fade_opacity;
            let offset = (std::mem::offset_of!(MapMaterialUniforms, alpha_params) + 8) as u64;
            queue.write_buffer(&self.uniform_buf, offset, bytemuck::bytes_of(&fade_opacity));
        }
    }
}

fn upload_foliage_volume_3d(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    vol: &NativeFoliageVolume,
) -> Option<wgpu::TextureView> {
    let [w, h, d] = vol.dimensions;
    let expected = (w * h * d * 4) as usize;
    if w == 0 || h == 0 || d == 0 || vol.data.len() < expected {
        return None;
    }
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("foliage-wind-volume-3d"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: d,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D3),
    });
    queue.write_texture(
        tex.as_image_copy(),
        &vol.data[..expected],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w * 4),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: d,
        },
    );
    Some(tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D3),
        ..Default::default()
    }))
}

fn create_fallback_volume_3d(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("foliage-fallback-vol-3d"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D3),
    });
    queue.write_texture(
        tex.as_image_copy(),
        &[128u8, 128, 128, 255],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D3),
        ..Default::default()
    })
}
