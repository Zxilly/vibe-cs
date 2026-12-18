use glam::Vec3;
use vibe_cs_source_assets::{
    NativeAtmosphere, NativeBatch, NativeBatchSection, NativeBrdfLut, NativeExposure,
    NativeFogLayer, NativeIblLookupGrid, NativeIblMip, NativeLightCookie, NativeLighting,
    NativeLocalIbl, NativeLocalLight, NativeLocalLightKind, NativeLocalLightShape,
    NativeReflectionProbe, NativeTonemap, NativeVisibility, NativeVisibilityRun, NativeWetWeather,
};

use super::MapVisibilityCuller;

pub(super) fn synthetic_lighting() -> NativeLighting {
    NativeLighting {
        sun_direction: [0.4, 0.3, 0.86],
        sun_color: [2.2, 2.0, 1.7],
        sun_shadow: None,
        sky_color: [0.4, 0.6, 0.9],
        ground_color: [0.2, 0.18, 0.16],
        exposure: 1.0,
        exposure_params: NativeExposure {
            enabled: true,
            min: 0.25,
            max: 4.0,
            speed_up: 3.0,
            speed_down: 1.5,
            bias_scale: 1.0,
            compensation: 1.0,
            metering: None,
        },
        tonemap: NativeTonemap {
            shoulder: 1.0,
            linear_strength: 0.30,
            linear_angle: 0.22 / 0.30,
            toe_strength: 0.06,
            toe_num: 0.0,
            toe_den: 1.0,
            scale: 2.8,
            white: 11.2,
            gain: 1.08,
        },
        bloom: None,
        color_correction: None,
        local_ibl: Some(NativeLocalIbl {
            slices: 1,
            columns: 1,
            tile_edge: 8,
            mips: vec![
                NativeIblMip {
                    width: 8,
                    height: 8,
                    tile_edge: 8,
                    data: vec![0u8; 8 * 8 * 4],
                },
                NativeIblMip {
                    width: 4,
                    height: 4,
                    tile_edge: 4,
                    data: vec![0u8; 4 * 4 * 4],
                },
            ],
            probes: vec![NativeReflectionProbe {
                slice: 0,
                origin: [0.0, 0.0, 64.0],
                rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                mins: [-256.0, -256.0, -128.0],
                maxs: [256.0, 256.0, 128.0],
                projection_mins: [-256.0, -256.0, -128.0],
                projection_maxs: [256.0, 256.0, 128.0],
                edge_fade: [16.0, 16.0, 16.0],
                priority: 0,
                normalization: Some([0.0, 0.0, 0.1, 0.5]),
            }],
            lookup_grid: NativeIblLookupGrid {
                origin: [-512.0, -512.0, -256.0],
                cell_size: 256.0,
                dimensions: [4, 4, 2],
                cells: vec![[0, 1]; 4 * 4 * 2],
                probe_indices: vec![0],
            },
            environment_brdf: Some(NativeBrdfLut {
                edge: 4,
                data: vec![0u8; 4 * 4 * 4],
            }),
        }),
        environment_brdf: None,
        baked_local_lights: vec![
            NativeLocalLight {
                kind: NativeLocalLightKind::Barn,
                position: [0.0, 0.0, 128.0],
                direction: [0.0, 0.0, -1.0],
                right: [1.0, 0.0, 0.0],
                up: [0.0, 1.0, 0.0],
                color: [1.5, 1.2, 0.9],
                lumens: Some(1200.0),
                range: 512.0,
                falloff: [0.0, 0.0, 1.0],
                shape_size: NativeLocalLightShape {
                    width: 64.0,
                    height: 64.0,
                    inverse_near: 0.02,
                    shear: [0.0, 0.0],
                    soft_x: 0.2,
                    soft_y: 0.2,
                    skirt: 0.25,
                    skirt_near: 0.1,
                    roundness: 0.5,
                    inner_angle: 30.0,
                    outer_angle: 60.0,
                    angle_segment_half_length: 0.0,
                },
                baked_shadow_index: None,
                min_roughness: 0.08,
                distance_fade: Some([2000.0, 3000.0]),
                priority: Some(1),
                dynamic_shadows: false,
                shadow_map_size: None,
                render_diffuse: true,
                render_specular: true,
                illumination: Some([
                    [1.0 / 512.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0 / 512.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0 / 512.0, 0.0],
                ]),
                cookie: Some("test-cookie".to_owned()),
                cookie_texture: Some(NativeLightCookie {
                    width: 4,
                    height: 4,
                    rgba8: vec![255u8; 4 * 4 * 4],
                }),
            },
            NativeLocalLight {
                kind: NativeLocalLightKind::Omni,
                position: [128.0, 0.0, 64.0],
                direction: [0.0, 0.0, -1.0],
                right: [1.0, 0.0, 0.0],
                up: [0.0, 1.0, 0.0],
                color: [0.6, 0.9, 1.4],
                lumens: Some(800.0),
                range: 256.0,
                falloff: [1.0, 0.0, 0.01],
                shape_size: NativeLocalLightShape {
                    width: 8.0,
                    height: 8.0,
                    inverse_near: 0.0,
                    shear: [0.0, 0.0],
                    soft_x: 0.0,
                    soft_y: 0.0,
                    skirt: 0.2,
                    skirt_near: 0.0,
                    roundness: 0.0,
                    inner_angle: 180.0,
                    outer_angle: 180.0,
                    angle_segment_half_length: 0.0,
                },
                baked_shadow_index: Some(1),
                min_roughness: 0.05,
                distance_fade: None,
                priority: None,
                dynamic_shadows: false,
                shadow_map_size: None,
                render_diffuse: true,
                render_specular: true,
                illumination: None,
                cookie: None,
                cookie_texture: None,
            },
        ],
        fog: NativeAtmosphere {
            gradient: Some(NativeFogLayer {
                enabled: true,
                start: 200.0,
                end: 4000.0,
                max_opacity: 0.65,
                color: [0.45, 0.55, 0.7],
                height: Some([-100.0, 800.0, 1.5]),
                exponent: 1.2,
                lod: 0.0,
            }),
            cubemap: None,
            fog_backdrop: None,
        },
        wet_weather: Some(NativeWetWeather {
            coverage: 0.6,
            drying: 0.1,
            rain: 0.5,
            ripples: 0.8,
            direction: 45.0,
        }),
        lightmap: None,
        has_light_probes: false,
        actor_probes: None,
        post_volumes: Vec::new(),
    }
}

#[test]
fn visibility_culler_executes_vxvs_pvs_frustum_and_distance_fade() {
    // Synthetic single-leaf VXVS octree covering [-512, 512]^3 with cluster 1 visible to cluster 1 (not cluster 2).
    let vis = NativeVisibility {
        min: [-512.0, -512.0, -512.0],
        max: [512.0, 512.0, 512.0],
        grid_size: 256.0,
        cluster_count: 3,
        row_bytes: 1,
        row_count: 3,
        sky_cluster: 0,
        sun_cluster: 0,
        // Single leaf node (bit 0 = 1, region start = 0), 1 region
        nodes: vec![[1, 1]],
        // Region 0: cluster 1, mask index 0
        regions: vec![[1, 0]],
        // Mask 0: all 64 fine sub-cells active
        masks: vec![u64::MAX],
        // Row 0 = 0b001, Row 1 = 0b010 (cluster 1 sees only cluster 1), Row 2 = 0b100
        rows: vec![0b001, 0b010, 0b100],
        enclosed_lists: Vec::new(),
        enclosed_clusters: Vec::new(),
        // Membership arena: [cluster 1, cluster 2]
        memberships: vec![1, 2],
    };

    let batch = NativeBatch {
        material: 0,
        overlay: false,
        order: 0,
        distance_fade: Some([0.0, 0.0, 0.0, 100.0, 300.0]),
        positions: vec![
            [-10.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [0.0, 10.0, 0.0],
            [-10.0, 0.0, 20.0],
            [10.0, 0.0, 20.0],
            [0.0, 10.0, 20.0],
        ],
        normals: vec![[0.0, 0.0, 1.0]; 6],
        tangents: Vec::new(),
        uvs: vec![[0.0, 0.0]; 6],
        uvs2: Vec::new(),
        lightmap_uvs: Vec::new(),
        tints: Vec::new(),
        vlight: Vec::new(),
        paint: Vec::new(),
        colors: Vec::new(),
        indices: vec![0, 1, 2, 3, 4, 5],
        sections: vec![NativeBatchSection {
            index_count: 6,
            min: [-20.0, -20.0, -20.0],
            max: [20.0, 20.0, 40.0],
        }],
        visibility_runs: vec![
            // Triangles 0..3 belong to cluster 1 (visible)
            NativeVisibilityRun {
                end_index: 3,
                membership_offset: 0,
                membership_count: 1,
            },
            // Triangles 3..6 belong to cluster 2 (occluded by PVS!)
            NativeVisibilityRun {
                end_index: 6,
                membership_offset: 1,
                membership_count: 1,
            },
        ],
        has_lightmap: false,
        has_vertex_light: false,
    };

    let mut culler = MapVisibilityCuller::new(Some(vis), &[batch]);
    let eye = Vec3::new(0.0, 0.0, 200.0); // distance 200 -> 50% distance fade!
    let proj = crate::camera::perspective_rh(60.0_f32.to_radians(), 16.0 / 9.0, 1.0, 5000.0);
    let view = crate::camera::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
    let res = culler.cull(proj * view, eye, None);
    assert_eq!(res.len(), 1);
    assert!(res[0].visible);
    assert!(res[0].used_pvs);
    assert!(
        (res[0].fade_opacity - 0.5).abs() < 1e-3,
        "fade={}",
        res[0].fade_opacity
    );
    // Only run 0 (0..3) survives PVS; run 1 (3..6) is culled!
    assert_eq!(res[0].index_ranges, vec![0..3]);

    // Looking away -> frustum culled!
    let view_away = crate::camera::look_at_rh(eye, Vec3::new(0.0, 0.0, 500.0), Vec3::Y);
    let res_away = culler.cull(proj * view_away, eye, None);
    assert!(!res_away[0].visible);
}

#[test]
fn height_blend_correct_rows_default_to_identity_and_pack_layer_major() {
    use bytemuck::Zeroable;
    let mut u = super::MapMaterialUniforms::zeroed();
    let warm = [
        1.2, 0.0, 0.0, 0.01, 0.0, 1.1, 0.0, 0.02, 0.0, 0.0, 0.9, 0.03,
    ];
    super::set_correct_rows(&mut u, 0, None);
    super::set_correct_rows(&mut u, 1, Some(&warm));
    super::set_correct_rows(&mut u, 2, None);
    assert_eq!(u.correct_rows[0], [1.0, 0.0, 0.0, 0.0]);
    assert_eq!(u.correct_rows[2], [0.0, 0.0, 1.0, 0.0]);
    assert_eq!(u.correct_rows[3], [1.2, 0.0, 0.0, 0.01]);
    assert_eq!(u.correct_rows[5], [0.0, 0.0, 0.9, 0.03]);
    assert_eq!(u.correct_rows[6], [1.0, 0.0, 0.0, 0.0]);
    // 144 bytes of correct rows appended after the 16-byte-aligned prefix.
    assert_eq!(std::mem::size_of::<super::MapMaterialUniforms>() % 16, 0);
}

#[test]
fn visibility_culler_skips_3d_sky_only_when_camera_clusters_lack_sky_pvs() {
    let vis = |sky_cluster: usize, rows: Vec<u8>| NativeVisibility {
        min: [-512.0, -512.0, -512.0],
        max: [512.0, 512.0, 512.0],
        grid_size: 256.0,
        cluster_count: 3,
        row_bytes: 1,
        row_count: 3,
        sky_cluster,
        sun_cluster: 0,
        nodes: vec![[1, 1]],
        regions: vec![[1, 0]],
        masks: vec![u64::MAX],
        rows,
        enclosed_lists: Vec::new(),
        enclosed_clusters: Vec::new(),
        memberships: Vec::new(),
    };
    let eye = Vec3::new(0.0, 0.0, 200.0);
    let sky_visible = |v: Option<NativeVisibility>| {
        let mut culler = MapVisibilityCuller::new(v, &[]);
        let _ = culler.cull(glam::Mat4::IDENTITY, eye, None);
        culler.sky_visible()
    };
    // Camera sits in cluster 1: row 1 lacks sky cluster 2 and row 2 lacks cluster 1 -> skipped.
    assert!(!sky_visible(Some(vis(2, vec![0b001, 0b010, 0b100]))));
    // Camera row references the sky cluster -> 3D skybox drawn.
    assert!(sky_visible(Some(vis(2, vec![0b001, 0b110, 0b100]))));
    // Sky cluster row references the camera cluster -> drawn.
    assert!(sky_visible(Some(vis(2, vec![0b001, 0b010, 0b110]))));
    // Sky cluster 0 and absent PVS data fall back to visible.
    assert!(sky_visible(Some(vis(0, vec![0b001, 0b010, 0b100]))));
    assert!(sky_visible(None));
}

#[test]
fn fog_height_band_is_full_at_ground_and_zero_above_end_altitude() {
    use vibe_cs_source_assets::{NativeAtmosphere, NativeFogLayer};

    let fog = NativeAtmosphere {
        gradient: Some(NativeFogLayer {
            enabled: true,
            start: 500.0,
            end: 15_000.0,
            max_opacity: 1.0,
            color: [0.2, 0.4, 0.65],
            height: Some([0.0, 10_000.0, 1.0]),
            exponent: 1.0,
            lod: 0.0,
        }),
        cubemap: Some(NativeFogLayer {
            enabled: true,
            start: 800.0,
            end: 280_000.0,
            max_opacity: 1.0,
            color: [1.0, 1.0, 1.0],
            height: Some([-2_000.0, 35_000.0, 1.0]),
            exponent: 1.0,
            lod: 0.2,
        }),
        fog_backdrop: None,
    };
    let ibl = super::ibl::IblMeta {
        origin: [0.0; 3],
        cell_size: 64.0,
        dims: [1; 3],
        columns: 1,
        has_ibl: false,
        max_mip: 0.0,
        probe_count: 0,
    };
    let u = super::local_lights::build_lighting_uniforms(
        &ibl, false, 0, &fog, None, false, 1.0, 0.0, None,
    );
    let eval = |band: [f32; 4], alt: f32| -> f32 {
        (band[0] + band[1] * alt)
            .max(0.0)
            .powf(band[2])
            .clamp(0.0, 1.0)
    };
    // At ground (altitude = 0): full fog height weight (1.0).
    assert!((eval(u.grad_fog_height, 0.0) - 1.0).abs() < 1e-5);
    // Mid-height (altitude = 5000): half fog height weight (0.5).
    assert!((eval(u.grad_fog_height, 5_000.0) - 0.5).abs() < 1e-5);
    // Above end (altitude = 12000): zero fog height weight (0.0) so upper sky & 3D skybox stay clear.
    assert!((eval(u.grad_fog_height, 12_000.0)).abs() < 1e-5);
    // Cubemap fog follows the same ground=1 -> high=0 attenuation.
    assert!((eval(u.cube_fog_height, -2_000.0) - 1.0).abs() < 1e-5);
    assert!((eval(u.cube_fog_height, 40_000.0)).abs() < 1e-5);
}
