use super::super::{
    BRDF_EDGE,
    shading::{
        ActorLighting, Animation, Atmosphere, Bloom, Lighting, LocalIbl, OcclusionChannel,
        REFLECTION_EDGE,
    },
};
use super::convert::{convert_layer_border, convert_layer_occlusion};
use super::lighting_convert::{build_ibl_lookup_grid, decode_rgb32_cookie};
use super::*;
use crate::{
    AlphaMode, BatchLight, MapRenderBatch, VtexEncoding, VtexMip, VtexMipChain,
    map_light_probes::NativeProbeVolume,
    map_render::{
        ambient::{MapAmbientBundle, MapWind},
        sky::effects::{
            SkyEffectAddress, SkyEffectBlend, SkyEffectFade, SkyEffectLayer, SkyEffectMask,
            SkyEffectsBundle,
        },
    },
    material::{FoliageWind, LayerBorder, LayerOcclusion},
};

#[test]
fn layer_border_and_occlusion_convert_cleanly() {
    let border: LayerBorder = serde_json::from_value(serde_json::json!({
        "spread": 0.15,
        "softness": 0.2,
        "offset": -0.05,
        "layerAmount": [0.8, 0.2],
        "tintMask": true,
        "roughness": 0.4,
        "color": { "tint": [0.5, 0.4, 0.3], "mode": 2 }
    }))
    .unwrap();
    let converted = convert_layer_border(&border);
    assert_eq!(converted.spread, 0.15);
    assert_eq!(converted.softness, 0.2);
    assert_eq!(converted.offset, -0.05);
    assert_eq!(converted.layer_amount, [0.8, 0.2]);
    assert!(converted.tint_mask);
    assert_eq!(converted.roughness, Some(0.4));
    assert_eq!(
        converted.color,
        Some(NativeBorderColor {
            tint: [0.5, 0.4, 0.3],
            mode: 2
        })
    );

    let occlusion: LayerOcclusion = serde_json::from_value(serde_json::json!({
        "levels": [0.1, 0.5, 0.9],
        "combine": 0.25,
        "replace": 0.75,
        "surface": {
            "composition": [0.1, 0.9, 0.2, 0.8],
            "bevel": {
                "spread": 0.12,
                "softness": 0.08,
                "offset": 0.02,
                "strength": 0.6,
                "curve": 1.5,
                "layerAmount": [1.0, 0.5]
            }
        }
    }))
    .unwrap();
    let occ = convert_layer_occlusion(&occlusion);
    assert_eq!(occ.levels, [0.1, 0.5, 0.9]);
    assert_eq!(occ.combine, 0.25);
    assert_eq!(occ.replace, 0.75);
    let surf = occ.surface.expect("surface");
    assert_eq!(surf.composition, [0.1, 0.9, 0.2, 0.8]);
    let bevel = surf.bevel.expect("bevel");
    assert_eq!(bevel.strength, 0.6);
    assert_eq!(bevel.curve, 1.5);
    assert_eq!(bevel.layer_amount, [1.0, 0.5]);
}

#[test]
fn ibl_lookup_grid_indexes_overlapping_probes() {
    let probe = |slice, origin: [f32; 3]| NativeReflectionProbe {
        slice,
        origin,
        rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        mins: [-64.0; 3],
        maxs: [64.0; 3],
        projection_mins: [-64.0; 3],
        projection_maxs: [64.0; 3],
        edge_fade: [16.0; 3],
        priority: 0,
        normalization: Some([0.0, 0.0, 0.0, 1.0]),
    };
    let grid = build_ibl_lookup_grid(&[probe(0, [0.0, 0.0, 0.0]), probe(1, [64.0, 0.0, 0.0])]);
    assert!(grid.dimensions.iter().all(|&d| d >= 1));
    assert!(grid.cells.iter().any(|&[_, count]| count == 2));
}

#[test]
fn decodes_inline_rgb32_cookie_texels() {
    let mut hex = String::with_capacity(32 * 32 * 6);
    for _ in 0..(32 * 32) {
        hex.push_str("12ab34");
    }
    let cookie = decode_rgb32_cookie(&hex).expect("valid cookie");
    assert_eq!((cookie.width, cookie.height), (32, 32));
    assert_eq!(cookie.rgba8.len(), 32 * 32 * 4);
    assert_eq!(&cookie.rgba8[..4], &[0x12, 0xab, 0x34, 0xff]);
}

#[test]
fn assemble_native_scene_preserves_full_lighting_sky_props_visibility_and_ambient() {
    use crate::SurfaceMaterial;
    use crate::map_render::sky::effects::SkyEffectParams;
    use crate::map_scene::shading::{MapMaterialResponse, ReflectionProbe};

    let mut textures = Textures::default();
    let rgba_chain = || VtexMipChain {
        encoding: VtexEncoding::Rgba8,
        linear: false,
        reflectivity: [0.5; 3],
        mips: vec![VtexMip {
            width: 2,
            height: 2,
            data: vec![255; 16],
        }],
    };
    textures.colors.insert("base.vtex".into(), rgba_chain());
    textures.colors.insert("n0.vtex".into(), rgba_chain());
    textures.colors.insert("n1.vtex".into(), rgba_chain());
    textures.colors.insert("n2.vtex".into(), rgba_chain());
    textures
        .colors
        .insert("sky_cloud.vtex".into(), rgba_chain());
    textures
        .volumes
        .insert("foliage_noise.vtex".into(), ([2, 2, 2], vec![128; 32]));

    let identity = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let surface = SurfaceMaterial {
        shader: "csgo_foliage".into(),
        color_texture: Some("base.vtex".into()),
        tint: [1.0; 3],
        model_tint_amount: 1.0,
        tint_mask: None,
        surface_layers: vec![
            super::super::SurfaceLayer {
                normal_roughness: Some("n0.vtex".into()),
                normal_uv: identity,
                normal_uv_set: 1,
                occlusion: None,
                occlusion_channel: OcclusionChannel::R,
                occlusion_uv: identity,
                occlusion_uv_set: 1,
            },
            super::super::SurfaceLayer {
                normal_roughness: Some("n1.vtex".into()),
                normal_uv: [2.0, 0.0, 0.0, 0.0, 2.0, 0.0],
                normal_uv_set: 2,
                occlusion: None,
                occlusion_channel: OcclusionChannel::B,
                occlusion_uv: identity,
                occlusion_uv_set: 1,
            },
            super::super::SurfaceLayer {
                normal_roughness: Some("n2.vtex".into()),
                normal_uv: identity,
                normal_uv_set: 1,
                occlusion: None,
                occlusion_channel: OcclusionChannel::A,
                occlusion_uv: identity,
                occlusion_uv_set: 1,
            },
        ],
        alpha: AlphaMode::Opaque,
        opacity: 1.0,
        two_sided: true,
        dont_flip_backface_normals: true,
        no_shadow_cast: true,
        alpha_edge_strength: Some(0.35),
        uv_model_scale_axes: [None; 2],
        two_texture: None,
        overlay: false,
        second_uv_set: false,
        uv_scale: [1.0; 2],
        uv_offset: [0.0; 2],
        unlit: false,
        scroll: [0.25, -0.5],
        animation: Some(Animation {
            grid: [4, 4],
            frames: 16,
            frame_seconds: 0.05,
            offset_seconds: 0.1,
        }),
        blend: None,
        color_adjust: Vec::new(),
        water: None,
        wetness: None,
        lift: 0.0,
    };
    let mut response = MapMaterialResponse {
        metalness: 0.75,
        reflectance: Some(0.08),
        metalness_texture: true,
        ..MapMaterialResponse::default()
    };
    response.effects.foliage = Some(crate::material::FoliageParams {
        surface: None,
        noise_map: Some("foliage_noise.vtex".into()),
        wind: Some(FoliageWind::Sway {
            sway: [0.2, 1.0, 0.5, 1.0],
            flutter: [0.1, 2.0, 1.0, 1.0],
        }),
    });
    let batch = MapRenderBatch {
        distance_fade: Some([0.0, 0.0, 0.0, 500.0, 1000.0]),
        material: "materials/test.vmat".into(),
        surface,
        response,
        overlay: false,
        overlay_order: 0,
        positions: vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0]],
        normals: Vec::new(),
        tangents: Vec::new(),
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
        tints: vec![[255; 4]; 3],
        uvs2: Vec::new(),
        paint: Vec::new(),
        colors: Vec::new(),
        light: BatchLight::None,
        triangles: vec![[0, 1, 2]],
    };
    let lighting = Lighting {
        bloom: Some(Bloom {
            add_strength: 0.5,
            screen_strength: 0.25,
            blur_strength: 0.1,
            threshold: 1.0,
            threshold_width: 0.5,
            skybox_strength: Some(0.2),
            start_value: Some(0.8),
            blend_mode: Some(1),
            weights: [0.2; 5],
            tints: [[1.0; 3]; 5],
        }),
        color_correction: Some(super::super::ColorCorrection {
            size: 2,
            data: vec![0; 2 * 2 * 2 * 4],
        }),
        local_ibl: Some(LocalIbl {
            slices: 1,
            mips: vec![vec![0; REFLECTION_EDGE * REFLECTION_EDGE * 4]],
            probes: vec![ReflectionProbe {
                normalization: Some([0.0, 0.0, 0.0, 1.0]),
                slice: 0,
                origin: [0.0; 3],
                rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                mins: [-128.0; 3],
                maxs: [128.0; 3],
                projection_mins: [-128.0; 3],
                projection_maxs: [128.0; 3],
                edge_fade: [16.0; 3],
                priority: 1,
            }],
        }),
        wet_weather: Some(crate::material::WetWeather {
            coverage: 0.8,
            drying: 0.1,
            rain: 0.6,
            ripples: 0.9,
            direction: 45.0,
        }),
        ..Lighting::default()
    };

    let scene = assemble_native_scene(
        NativeInput {
            shot_geometry: std::sync::Arc::default(),
            batches: vec![batch],
            visibility: None,
            dynamic_props: vec![DynamicProp {
                identity: DynamicPropIdentity {
                    entity_index: 7,
                    hammer_unique_id: Some("42".into()),
                    kind: DynamicPropKind::RotatingDoor,
                    classname: "func_door_rotating".into(),
                    name: Some("squeaky".into()),
                    model: Some("models/door.vmdl".into()),
                    pivot_origin: [1.0, 2.0, 3.0],
                    initial_angles: [0.0, 90.0, 0.0],
                    initially_visible: true,
                    health: Some(100.0),
                    spawnflags: Some(4),
                    distance: Some(90.0),
                    angular_velocity: None,
                },
                geometry: Vec::new(),
            }],
            lighting,
            actor_lighting: Some(ActorLighting {
                origin: [0.0; 3],
                step: 96.0,
                dimensions: [1, 1, 1],
                data: vec![[128, 128, 128, 255]],
            }),
            probe_volumes: vec![NativeProbeVolume {
                origin: [0.0; 3],
                rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                scales: [1.0; 3],
                mins: [-64.0; 3],
                maxs: [64.0; 3],
                dimensions: [1, 1, 1],
                irradiance_rgb9e5: vec![0; 6],
                sun_dimensions: [1, 1, 1],
                sun: vec![255],
                edge_fade_dists: [0.0; 3],
                priority: 0,
            }],
            has_light_probes: true,
            baked_local_lights: Vec::new(),
            ambient: MapAmbientBundle {
                emitters: Vec::new(),
                spritecards: std::collections::BTreeMap::new(),
                ropes: Vec::new(),
                gradient_fog: None,
                wind: Some(MapWind {
                    direction: [1.0, 0.0, 0.0],
                    min_speed: 10.0,
                    max_speed: 30.0,
                    gust_interval: [2.0, 5.0],
                    gust_speed: [5.0, 15.0],
                    gust_duration: 1.5,
                }),
            },
            sky: Some(NativeSkyInput {
                reference: [0.0; 3],
                camera: SkyCamera {
                    origin: [0.0; 3],
                    scale: 16.0,
                    angles: [0.0; 3],
                },
                sun_direction: [0.0, 0.0, 1.0],
                sun_color: [2.0, 1.8, 1.5],
                fog: Atmosphere::default(),
                fog_backdrop: None,
                batches: Vec::new(),
                effects: SkyEffectsBundle {
                    layers: vec![SkyEffectLayer {
                        material: "materials/effects/clouds.vmat".into(),
                        positions: vec![[0.0; 3]; 3],
                        normals: vec![[0.0, 0.0, 1.0]; 3],
                        uvs: vec![[0.0; 2]; 3],
                        tints: vec![[255; 4]; 3],
                        triangles: vec![[0, 1, 2]],
                        render_order: 1,
                        params: SkyEffectParams {
                            color_texture: "sky_cloud.vtex".into(),
                            masks: std::array::from_fn(|_| SkyEffectMask {
                                texture: None,
                                pan_speed: [0.0; 2],
                                scale: [1.0; 2],
                            }),
                            tint_mask: None,
                            address: [SkyEffectAddress::Repeat; 2],
                            color_scroll: [0.0; 2],
                            color_boost: 1.5,
                            color_tint: [1.0; 3],
                            opacity_scale: 1.0,
                            fresnel: SkyEffectFade {
                                min: 0.0,
                                max: 1.0,
                                falloff: 1.0,
                            },
                            fresnel_exponent: 1.0,
                            fade: SkyEffectFade {
                                min: 0.0,
                                max: 1.0,
                                falloff: 1.0,
                            },
                            fade_distance: 1.0,
                            fog_enabled: true,
                            blend: SkyEffectBlend::Translucent,
                            two_sided: true,
                            flip_backface_normals: false,
                            depth_test: true,
                            depth_feather: None,
                        },
                    }],
                },
                ambient: MapAmbientBundle::default(),
            }),
            backdrop: None,
            fog_backdrop: None,
            environment_brdf: Some(vec![0; BRDF_EDGE * BRDF_EDGE * 4]),
            report: super::super::MapSceneReport::default(),
        },
        textures,
    );

    assert_eq!(scene.materials.len(), 1);
    let mat = &scene.materials[0];
    assert_eq!(mat.surface_layers.len(), 3);
    assert!(mat.normal0.is_some() && mat.normal1.is_some() && mat.normal2.is_some());
    assert_eq!(mat.metalness_texture, mat.texture);
    assert!(mat.dont_flip_backface_normals);
    assert_eq!(mat.scroll, [0.25, -0.5]);
    assert!(mat.animation.is_some());
    let foliage = mat.foliage.as_ref().expect("foliage");
    assert_eq!(foliage.noise_volume, Some(0));
    assert_eq!(scene.foliage_volumes.len(), 1);
    assert_eq!(
        scene.batches[0].distance_fade,
        Some([0.0, 0.0, 0.0, 500.0, 1000.0])
    );

    let lighting = &scene.lighting;
    assert!(lighting.bloom.is_some());
    assert!(lighting.color_correction.is_some());
    assert!(lighting.wet_weather.is_some());
    assert!(lighting.environment_brdf.is_some());
    let ibl = lighting.local_ibl.as_ref().expect("local_ibl");
    assert!(ibl.environment_brdf.is_some());
    assert_eq!(ibl.probes.len(), 1);
    let probes = lighting.actor_probes.as_ref().expect("actor_probes");
    assert_eq!(probes.volumes.len(), 1);
    assert!(probes.grid.is_some());

    let prop = &scene.dynamic_props[0];
    assert_eq!(prop.hammer_unique_id.as_deref(), Some("42"));
    assert_eq!(prop.classname, "func_door_rotating");
    assert_eq!(prop.model.as_deref(), Some("models/door.vmdl"));

    let sky = scene.sky.as_ref().expect("sky");
    assert_eq!(sky.sun_color, [2.0, 1.8, 1.5]);
    assert_eq!(sky.effects.layers.len(), 1);
    assert!(sky.effects.layers[0].params.color_texture.is_some());

    assert!(scene.ambient.wind.is_some());
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn loads_real_cs2_maps_with_full_lighting_ibl_probes_visibility_and_materials() {
    let root = std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL");
    let store = crate::Cs2AssetStore::open(root).unwrap();

    let mirage_sources = store.map_scene_sources("de_mirage").unwrap();
    let mirage = crate::load_native_map_scene(&mirage_sources).unwrap();
    assert!(mirage.lighting.lightmap.is_some());
    assert!(mirage.lighting.bloom.is_some());
    assert!(mirage.lighting.environment_brdf.is_some());
    let ibl = mirage
        .lighting
        .local_ibl
        .as_ref()
        .expect("mirage local_ibl");
    assert_ne!(ibl.probes.len(), 0);
    assert_ne!(ibl.mips.len(), 0);
    assert!(ibl.environment_brdf.is_some());
    let probes = mirage
        .lighting
        .actor_probes
        .as_ref()
        .expect("mirage actor_probes");
    assert_ne!(probes.volumes.len(), 0);
    assert!(probes.grid.is_some());
    let vis = mirage.visibility.as_ref().expect("mirage visibility");
    assert!(vis.cluster_count > 0 && !vis.nodes.is_empty());
    assert!(mirage.batches.iter().any(|b| !b.visibility_runs.is_empty()));
    assert!(mirage.batches.iter().any(|b| !b.sections.is_empty()));
    let sky = mirage.sky.as_ref().expect("mirage 3D sky");
    assert_ne!(sky.effects.layers.len(), 0);
    assert_ne!(mirage.dynamic_props.len(), 0);
    assert!(mirage.dynamic_props.iter().all(|p| !p.classname.is_empty()));
    assert!(
        mirage
            .materials
            .iter()
            .any(|m| !m.surface_layers.is_empty())
    );
    assert!(mirage.materials.iter().any(|m| !m.details.is_empty()));
    assert!(mirage.materials.iter().any(|m| m.self_illum.is_some()));
    assert!(mirage.materials.iter().any(|m| m.transmissive.is_some()));

    let anubis_sources = store.map_scene_sources("de_anubis").unwrap();
    let anubis = crate::load_native_map_scene(&anubis_sources).unwrap();
    assert!(anubis.materials.iter().any(|m| m.water.is_some()));
    assert!(
        anubis
            .materials
            .iter()
            .any(|m| m.water.as_ref().is_some_and(|w| w.foam_caustics.is_some()))
    );
    assert!(anubis.materials.iter().any(|m| m.foliage.is_some()));
    assert_ne!(anubis.foliage_volumes.len(), 0);
    assert!(
        !mirage.lighting.baked_local_lights.is_empty()
            || !anubis.lighting.baked_local_lights.is_empty()
    );
}
