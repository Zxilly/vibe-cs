use glam::{Mat4, Vec3};
use vibe_cs_source_assets::{
    NativeActorMaterial, NativeAlphaMode, NativeBoneTransform, NativeBrdfLut,
    NativeIronsightOpacity, NativeLocalIbl, NativeModelAttachment, NativeModelRole,
    NativeSkinnedModel, NativeWeaponLabel,
};

use crate::gpu::GpuContext;

use super::*;
use vibe_cs_source_assets::{NativeActorBone, NativeActorDraw};

#[test]
fn compiles_actor_and_viewmodel_pipelines_on_vulkan() {
    let gpu = GpuContext::new(None).expect("headless GPU context");
    let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let src = format!(
        "{}\n{}",
        include_str!("../shaders/actor_pbr.wgsl"),
        crate::shadows_gpu::SHADOW_SAMPLE_WGSL
    );
    let module = gpu
        .device
        .create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("actor-pbr-check"),
            source: wgpu::ShaderSource::Wgsl(src.into()),
        });
    let info = crate::gpu::pollster_block_on(module.get_compilation_info());
    for msg in &info.messages {
        eprintln!(
            "[WGSL {:?}] {:?}: {}",
            msg.message_type, msg.location, msg.message
        );
    }
    let err = crate::gpu::pollster_block_on(scope.pop());
    assert!(err.is_none(), "actor_pbr.wgsl validation error: {err:?}");
    let pipelines = ActorPbrPipelines::new(&gpu, &shadow_bgl);
    // Verify the color variants compiled cleanly.
    let v = pipelines.variant(gpu.sample_count);
    let _ = (
        &v.opaque_front,
        &v.opaque_double,
        &v.opaque_left_hand,
        &v.blend_front,
        &v.blend_double,
        &v.blend_left_hand,
        &v.additive_front,
        &v.additive_double,
        &v.additive_left_hand,
    );
}

#[test]
fn uploads_cosmetic_model_queries_mdat_attachments_and_lru_evicts() {
    let gpu = GpuContext::new(None).expect("headless GPU context");
    let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
    let pipelines = ActorPbrPipelines::new(&gpu, &shadow_bgl);
    let identity_3x4 = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];
    let synthetic = NativeSkinnedModel {
        ao_capsules: Vec::new(),
        role: NativeModelRole::FirstPerson,
        model_path: "weapons/models/ak47/weapon_rif_ak47.vmdl".to_owned(),
        rig: None,
        attachments: vec![NativeModelAttachment {
            name: "muzzle_flash".to_owned(),
            bone_index: 0,
            local_position: [28.0, 0.0, 4.0],
            local_rotation: [0.0, 0.0, 0.0, 1.0],
        }],
        bones: vec![NativeActorBone {
            name: "weapon_hand_r".to_owned(),
            parent: None,
            bind: NativeBoneTransform::IDENTITY,
        }],
        inverse_binds: vec![identity_3x4],
        positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        normals: vec![[0.0, 0.0, 1.0]; 3],
        tangents: Vec::new(),
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
        uvs2: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
        sss_curvatures: vec![None; 3],
        joints: vec![[0; 4]; 3],
        weights: vec![[255, 0, 0, 0]; 3],
        indices: vec![0, 1, 2],
        draws: vec![NativeActorDraw {
            first_index: 0,
            index_count: 3,
            material: 0,
        }],
        materials: vec![NativeActorMaterial {
            albedo: None,
            normal: None,
            normal_roughness_in_blue: false,
            ao: None,
            ao_channel: 0,
            roughness_metalness: None,
            metalness_range: [0.0, 1.0],
            metalness_transition_bias: 1.0,
            metal_from_albedo_alpha: false,
            cloth_sheen: Some([0.8, 0.8, 0.8, 0.5]),
            skin_sss: None,
            anisotropic_gloss: None,
            spherical_anisotropy: None,
            hair: false,
            hair_gloss: [0.0; 3],
            hair_mask: None,
            pearlescent_scale: 0.0,
            eyeballs: None,
            distance_contrast: Some([0.4, 0.4, 0.4, 1.0]),
            self_illum: None,
            detail: None,
            alpha_mode: NativeAlphaMode::Opaque,
            alpha_cutout: false,
            alpha_cutoff: 0.5,
            additive: false,
            unlit: false,
            two_sided: false,
            metalness: 0.2,
            reflectance: 0.04,
            tint: [1.0, 1.0, 1.0, 1.0],
            linear_tint: [1.0, 1.0, 1.0],
            ironsight_opacity: Some(NativeIronsightOpacity::IronsightPower { exponent: 2.0 }),
            label: Some(NativeWeaponLabel::StatTrak),
            sticker_finishes: Vec::new(),
        }],
        textures: Vec::new(),
        attach_inv_bind: identity_3x4,
    };

    let uploaded = GpuCosmeticModel::upload(&gpu, &pipelines, &synthetic, true);
    let root = Mat4::from_translation(Vec3::new(10.0, 20.0, 30.0));
    let muzzle = uploaded
        .world_attachment_matrix("muzzle_flash", &[Mat4::IDENTITY], root)
        .expect("muzzle_flash attachment");
    assert!((muzzle.w_axis.truncate() - Vec3::new(38.0, 20.0, 34.0)).length() < 1e-4);

    // Verify LRU cache eviction at capacity boundary (minimum capacity 8).
    let mut cache = ActorCosmeticsCache::new(8);
    for i in 0..10u16 {
        let key = WeaponCacheKey::new(i, None, [None; 5], false, None, None, true);
        cache.insert_weapon(
            key,
            GpuCosmeticModel::upload(&gpu, &pipelines, &synthetic, true),
        );
    }
    assert_eq!(cache.len(), 8);
    let evicted = WeaponCacheKey::new(0, None, [None; 5], false, None, None, true);
    assert!(cache.get_weapon(evicted).is_none());
    let retained = WeaponCacheKey::new(9, None, [None; 5], false, None, None, true);
    assert!(cache.get_weapon(retained).is_some());

    // Charm seeds must distinguish cache keys even when anchor is absent.
    let charm_a = WeaponCacheKey::new(
        7,
        None,
        [None; 5],
        false,
        None,
        Some(vibe_cs_source_assets::CharmSpec {
            id: 24,
            sticker_id: None,
            seed: 101,
            anchor: None,
        }),
        true,
    );
    let charm_b = WeaponCacheKey::new(
        7,
        None,
        [None; 5],
        false,
        None,
        Some(vibe_cs_source_assets::CharmSpec {
            id: 24,
            sticker_id: None,
            seed: 202,
            anchor: None,
        }),
        true,
    );
    assert_ne!(charm_a, charm_b);
    let mut holder = charm_a;
    holder.charm.as_mut().unwrap().sticker_id = Some(1771);
    assert_ne!(charm_a, holder);
}

#[test]
fn actor_uniform_layouts_and_sticker_finish_gpu_packing_match_wgsl_contract() {
    use std::mem::{offset_of, size_of};
    use vibe_cs_source_assets::{NativeModelRole, NativeStickerFinish, NativeStickerFinishKind};

    assert_eq!(size_of::<ActorPbrFrameUniforms>(), 256);
    assert_eq!(
        offset_of!(ActorPbrFrameUniforms, mip_bias),
        offset_of!(ActorPbrFrameUniforms, ground_color) + 12
    );
    assert_eq!(size_of::<ActorPbrMaterialUniforms>() % 16, 0);
    assert_eq!(offset_of!(ActorPbrMaterialUniforms, flags), 0);
    assert_eq!(offset_of!(ActorPbrMaterialUniforms, surface_params), 16);
    assert_eq!(offset_of!(ActorPbrMaterialUniforms, material_extras), 352);
    assert_eq!(offset_of!(ActorPbrMaterialUniforms, sticker_levels), 368);
    assert_eq!(offset_of!(ActorPbrMaterialUniforms, sticker_meta), 496);
    assert_eq!(offset_of!(ActorPbrMaterialUniforms, sticker_extra), 624);

    let holo = NativeStickerFinish {
        projection_texture: 10,
        sfx_boost: 2.5,
        kind: NativeStickerFinishKind::Holo {
            spectrum_texture: 11,
            levels: [0.1, 1.2, 0.9],
            boost_factor: 63.0,
            clamp_spectrum: true,
        },
    };
    let holo_row = super::textures::pack_sticker_finish_gpu(
        &holo,
        NativeModelRole::FirstPerson,
        [256, 64],
        [256, 64],
        0,
    );
    assert_eq!(holo_row.levels, [0.1, 1.2, 0.9, 2.5]);
    assert!((holo_row.meta[2] - (1.0 / 63.0)).abs() < 1e-6);
    assert_eq!(holo_row.meta[3], 1.0);
    assert_eq!(holo_row.extra, [0.0, 0.0, 256.0, 64.0]);

    let glitter = NativeStickerFinish {
        projection_texture: 12,
        sfx_boost: 1.8,
        kind: NativeStickerFinishKind::Glitter {
            flake_normal_texture: 13,
            color_texture: 14,
            albedo_levels: [0.05, 1.1, 0.95],
            glitter_scale: 8.0,
            automatic_pbr: true,
        },
    };
    let tp_row = super::textures::pack_sticker_finish_gpu(
        &glitter,
        NativeModelRole::ThirdPerson,
        [128, 128],
        [512, 512],
        3,
    );
    assert_eq!(tp_row.levels, [0.05, 1.1, 0.95, 1.8]);
    assert_eq!(tp_row.meta, [128.0, 128.0, 4.0, 1.0]);
    assert_eq!(tp_row.extra, [1.0, 3.0, 512.0, 512.0]);
}

#[test]
fn charm_spring_response_decays_and_clamps_to_history_window() {
    assert_eq!(charm_spring_response(0.0), 0.0);
    assert!(charm_spring_response(0.08).abs() > 0.3);
    assert!(charm_spring_response(1.2).abs() < 0.01);
    assert_eq!(charm_spring_response(1.5), 0.0);
}

#[test]
fn charm_inertia_tracker_reconstructs_turn_accel_recoil_and_rejects_teleports() {
    let mut tracker = CharmInertiaTracker::new();
    let tick_rate = 64.0;

    // 1. Record smooth motion with yaw turn + acceleration, then a weapon shot.
    tracker.record_sample(
        "p1",
        CharmMotionSample {
            tick: 64.0,
            alive: true,
            position: [0.0, 0.0, 0.0],
            yaw: 0.0,
            pitch: 0.0,
            weapon_item: Some(7),
        },
        tick_rate,
    );
    tracker.record_sample(
        "p1",
        CharmMotionSample {
            tick: 68.0,
            alive: true,
            position: [12.5, 0.0, 0.0], // 200 u/s
            yaw: 20.0,
            pitch: -4.0,
            weapon_item: Some(7),
        },
        tick_rate,
    );
    tracker.record_fire(
        "p1",
        CharmFireSample {
            tick: 68.0,
            weapon_item: Some(7),
            yaw: 20.0,
        },
        tick_rate,
    );
    tracker.record_sample(
        "p1",
        CharmMotionSample {
            tick: 72.0,
            alive: true,
            position: [12.5, 0.0, 0.0], // sudden stop -> -200 u/s accel
            yaw: 30.0,
            pitch: 0.0,
            weapon_item: Some(7),
        },
        tick_rate,
    );
    // Advance slightly so spring response at age > 0 is non-zero.
    tracker.record_sample(
        "p1",
        CharmMotionSample {
            tick: 76.0,
            alive: true,
            position: [12.5, 0.0, 0.0],
            yaw: 30.0,
            pitch: 0.0,
            weapon_item: Some(7),
        },
        tick_rate,
    );

    let impulses = tracker.impulses_for_player("p1");
    assert!(
        impulses.len() >= 3,
        "expected motion + recoil impulse samples"
    );
    let acc = tracker.accumulated_impulse("p1");
    assert!(
        acc.length() > 0.1,
        "charm inertia must be non-zero after turn/stop/recoil: {acc:?}"
    );

    // 2. Teleport (> 900 u/s) must be rejected from translational accel contribution.
    let mut out = Vec::new();
    let teleport_history = [
        CharmMotionSample {
            tick: 100.0,
            alive: true,
            position: [0.0, 0.0, 0.0],
            yaw: 0.0,
            pitch: 0.0,
            weapon_item: Some(7),
        },
        CharmMotionSample {
            tick: 104.0,
            alive: true,
            position: [0.0, 0.0, 0.0],
            yaw: 0.0,
            pitch: 0.0,
            weapon_item: Some(7),
        },
        CharmMotionSample {
            tick: 108.0,
            alive: true,
            position: [500.0, 0.0, 0.0], // 8000 u/s teleport!
            yaw: 0.0,
            pitch: 0.0,
            weapon_item: Some(7),
        },
    ];
    compute_charm_impulses(&teleport_history, &[], 112.0, tick_rate, &mut out);
    assert!(
        CharmSwingSolver::accumulate_inertia(&out).length() < 1e-5,
        "teleport jump must not inject acceleration impulse"
    );

    // 3. Backward seek resets history cleanly.
    tracker.sync_timeline(32.0, Some(1));
    assert!(tracker.impulses_for_player("p1").is_empty());
    assert_eq!(tracker.accumulated_impulse("p1"), Vec3::ZERO);
}

#[test]
fn binds_map_brdf_lut_and_local_ibl_probes_into_actor_pipelines() {
    use vibe_cs_source_assets::{NativeIblLookupGrid, NativeIblMip, NativeReflectionProbe};

    let gpu = GpuContext::new(None).expect("headless GPU context");
    let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
    let mut pipelines = ActorPbrPipelines::new(&gpu, &shadow_bgl);
    assert!(!pipelines.active_ibl().has_local_ibl);
    assert!(!pipelines.active_ibl().has_brdf_lut);

    let brdf = NativeBrdfLut {
        edge: 4,
        data: [0x00, 0x00, 0x00, 0x3C].repeat(16),
    };
    let ibl = NativeLocalIbl {
        slices: 1,
        columns: 1,
        tile_edge: 4,
        mips: vec![NativeIblMip {
            width: 4,
            height: 4,
            tile_edge: 4,
            data: vec![0u8; 4 * 4 * 4],
        }],
        lookup_grid: NativeIblLookupGrid {
            origin: [-256.0, -256.0, -64.0],
            cell_size: 512.0,
            dimensions: [1, 1, 1],
            cells: vec![[0, 1]],
            probe_indices: vec![0],
        },
        probes: vec![NativeReflectionProbe {
            slice: 0,
            origin: [0.0, 0.0, 64.0],
            rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            mins: [-256.0, -256.0, -128.0],
            maxs: [256.0, 256.0, 256.0],
            projection_mins: [-256.0, -256.0, -128.0],
            projection_maxs: [256.0, 256.0, 256.0],
            edge_fade: [32.0, 32.0, 32.0],
            priority: 0,
            normalization: None,
        }],
        environment_brdf: Some(brdf.clone()),
    };

    pipelines.set_map_ibl(&gpu, Some(&ibl), Some(&brdf), 5.0);
    assert!(pipelines.active_ibl().has_local_ibl);
    assert!(pipelines.active_ibl().has_brdf_lut);
    assert_eq!(pipelines.active_ibl().probe_count, 1);

    pipelines.clear_map_ibl(&gpu);
    assert!(!pipelines.active_ibl().has_local_ibl);
    assert!(!pipelines.active_ibl().has_brdf_lut);
}

#[test]
fn stattrak_digit_extraction_uses_exact_integer_place_values() {
    let src = include_str!("../shaders/actor_pbr.wgsl");
    let start = src
        .find("FLAG_IS_STATTRAK) != 0u)")
        .expect("StatTrak branch in fs_main");
    let end = start
        + src[start..]
            .find("let base_tex")
            .expect("albedo sample after StatTrak");
    let branch = &src[start..end];
    // GPU `pow(10.0, k)` = exp2(k * log2(10)) can overshoot 10^k, so floor(300 / 100.00001) = 2.
    assert!(
        !branch.contains("pow(10.0"),
        "StatTrak place value must not use float pow"
    );
    assert!(
        branch.contains("(mat.flags.w / denom) % 10u"),
        "integer digit extraction"
    );
    assert!(
        branch.contains("100000u, place == 5u"),
        "6-digit counter place table"
    );

    // CPU mirror of the shader: atlas slot 0..=5 reads the counter most-significant digit first.
    let digit = |count: u32, slot: u32| (count / 10u32.pow(5 - slot)) % 10;
    let read = |count: u32| (0..6).map(|s| digit(count, s)).collect::<Vec<_>>();
    assert_eq!(read(300), [0, 0, 0, 3, 0, 0]);
    assert_eq!(read(1000), [0, 0, 1, 0, 0, 0]);
    assert_eq!(read(999_999), [9, 9, 9, 9, 9, 9]);
    assert_eq!(read(100_000), [1, 0, 0, 0, 0, 0]);
}

#[test]
fn actor_pbr_uses_unified_vrf_csgo_character_and_weapon_brdf() {
    let src = include_str!("../shaders/actor_pbr.wgsl");
    // csgo_weapon.frag.slang:89-91 (F0 0.02, metalness transition bias) and csgo_character.frag.slang:37-40,122-127.
    assert!(src.contains("dielectric = vec3<f32>(0.02);"));
    assert!(
        src.contains("albedo * pow(max(1.0 - metalness, 0.0), max(mat.surface_params.w, 0.01))")
    );
    assert!(src.contains("min(sqrt(max(albedo, vec3<f32>(0.0))) * 0.667, vec3<f32>(1.0))"));
    assert!(src.contains(
        "dielectric = mix(vec3<f32>(select(0.04, hair_dielectric, is_hair)), sheen, cloth);"
    ));
    // envmap.slang:83-99 normalisation replaces the 0.12..2.5 / viewmodel 3.0 luminance clamps.
    assert!(src.contains(
        "fn env_map_normalization(roughness: f32, baked_luma: f32, irradiance: vec3<f32>) -> f32"
    ));
    assert!(
        src.contains(
            "radiance = radiance * env_map_normalization(roughness, captured, probe.rgb);"
        )
    );
    assert!(!src.contains("0.12, 2.5"));
    assert!(!src.contains("let max_gain = mix(1.0, 3.0"));
    // Env specular AO is plain `_13436` (w9c1_csgo_character_vrf.vfx:2347 / weapon :2256).
    // The third-person probe rim (`_10306`) may replace it through a max before the same `* _13436`.
    assert!(src.contains("env_spec = indirect_fresnel * radiance;"));
    assert!(src.contains("indirect = indirect + env_spec * indirect_ao;"));
    assert!(!src.contains("compute_specular_ao"));
    // pbr.slang:461-479 + :297: one direct split, no (1 - F) on diffuse, no AO on sun specular.
    let direct = "direct = base_diffuse * diffuse_sun * sun_energy * sun_horizon;";
    assert_eq!(src.matches(direct).count(), 1);
    assert!(src.contains("direct_spec = spec_lobe * sun_energy * sun_horizon;"));
    assert!(!src.contains("(vec3<f32>(1.0) - fresnel) * diffuse_sun"));
    assert!(!src.contains("fresnel * ndf_vis * ndotl * ao"));
    // pbr.slang:379-387 skin falloff remap; official csgo_character g_bClothShading lobe with NoL
    // (w9c1_csgo_character_vrf.vfx:1751-1754, see tests_shader_contract.rs).
    assert!(src.contains("falloff * 0.5 - vec3<f32>(0.25)"));
    assert!(!src.contains("fine_delta"));
    assert!(src.contains("return d / ((ndotl + v) - ndotl * v) * 0.124999918 * ndotl;"));
    // No uncited 400..1400u distance-contrast gain.
    assert!(!src.contains("smoothstep(400.0, 1400.0"));
    // Character SH-normalized local IBL uses the exact scenesystem.dll r_directional_lightmaps=1 cap
    // (`intercept = 32.0`, capping smooth lenses at 1.0 for r >= 0.1) and holo stickers use `shade_n`.
    assert!(src.contains("let norm_cap = max(roughness * -310.0 + 32.0, 1.0);"));
    assert!(src.contains("base_spec_uv.x + dot(view_dir, shade_n) + dot(view_dir, sun_dir)"));
}

#[test]
fn charm_swing_solver_pivots_at_ring_anchor_with_offset_parent_bone() {
    // Parent bone offset `[3.0, -0.2, 3.0]` matching AK-47 `weapon`/`weapon_offset`,
    // charm bone offset `[3.5, 0.9, -1.8]` in parent-local space -> model-space ring `[6.5, 0.7, 1.2]`.
    let parent_t = Vec3::new(3.0, -0.2, 3.0);
    let charm_local_t = Vec3::new(3.5, 0.9, -1.8);
    let ring_model = parent_t + charm_local_t;
    let identity_3x4 = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];
    let model = NativeSkinnedModel {
        ao_capsules: Vec::new(),
        model_path: String::new(),
        role: NativeModelRole::FirstPerson,
        rig: None,
        positions: vec![
            ring_model.to_array(),
            (ring_model + Vec3::new(0.0, 0.0, -1.5)).to_array(),
        ],
        normals: vec![[0.0, 1.0, 0.0]; 2],
        tangents: vec![],
        uvs: vec![[0.0, 0.0]; 2],
        uvs2: vec![],
        sss_curvatures: vec![],
        joints: vec![[1, 0, 0, 0]; 2],
        weights: vec![[255, 0, 0, 0]; 2],
        indices: vec![],
        draws: vec![],
        materials: vec![],
        textures: vec![],
        bones: vec![
            NativeActorBone {
                name: "weapon_offset".to_owned(),
                parent: None,
                bind: NativeBoneTransform {
                    translation: parent_t.to_array(),
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: 1.0,
                },
            },
            NativeActorBone {
                name: "vibe_charm_swing".to_owned(),
                parent: Some(0),
                bind: NativeBoneTransform {
                    translation: charm_local_t.to_array(),
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: 1.0,
                },
            },
        ],
        inverse_binds: vec![identity_3x4; 2],
        attachments: vec![],
        attach_inv_bind: identity_3x4,
    };
    let parent_bind = Mat4::from_translation(parent_t);
    let charm_bind = Mat4::from_translation(ring_model);
    let inv_binds = [parent_bind.inverse(), charm_bind.inverse()];
    let solver = CharmSwingSolver::from_model(&model, 1, &inv_binds).expect("charm solver");

    // Apply a non-trivial swing under lateral inertia via the exact caller transform:
    // `*slot = parent_m * delta * (parent_m.inverse() * *slot)`.
    let delta = solver.evaluate_delta(parent_bind, Vec3::new(0.6, 0.0, 0.0));
    let swung_charm = parent_bind * delta * (parent_bind.inverse() * charm_bind);
    let swung_ring = (swung_charm * inv_binds[1]).transform_point3(ring_model);
    assert!(
        swung_ring.distance(ring_model) < 1e-4,
        "charm ring must stay pinned at mount anchor ({ring_model:?}), got {swung_ring:?}"
    );
    let tip_model = ring_model + Vec3::new(0.0, 0.0, -1.5);
    let swung_tip = (swung_charm * inv_binds[1]).transform_point3(tip_model);
    assert!(
        swung_tip.distance(tip_model) > 0.1,
        "charm body should actually swing under lateral inertia"
    );
}
