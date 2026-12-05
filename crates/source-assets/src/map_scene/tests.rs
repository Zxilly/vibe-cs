//! Synthetic scenes built in code: no game bytes are involved.
//!
//! `VIBE_WRITE_FIXTURE=1 cargo test -p vibe-cs-source-assets golden_fixture`
//! rewrites the shared fixture after a deliberate change of the format.
use std::{collections::BTreeMap, path::PathBuf};

use super::{
    encode::{LightmapImage, SceneBackdrop, SceneSky, split},
    format::{
        self, Alpha, Batch, Encoding, Manifest, Mip, PositionGrid, SkyCamera, container, parse,
        view,
    },
    shading::{
        BlendMask, Border, Channel, ColorOverlay, Facing, HeightLayer, LayerParams, Lighting,
        Lightmap, MaskParams, OverlayParams, Softness, Tonemap, WaterParams,
    },
    *,
};
use crate::{
    AlphaMode, BatchLight, ColorAdjust, MapRenderBatch, SkipReason, SkippedMaterial,
    SurfaceMaterial, VtexEncoding, VtexMip,
    map_render::{SkyRender, ambient::MapAmbientBundle, sky::effects::SkyEffectsBundle},
    test_support::{TestEntry, TestLocation, write_vpk},
};

/// The manifest and binary section of an artifact, decoded the way a consumer
/// reads it.
pub(super) struct Decoded {
    pub(super) manifest: Manifest,
    binary: Vec<u8>,
}

impl Decoded {
    pub(super) fn new(bytes: &[u8]) -> Self {
        let (manifest, binary) = parse(bytes).expect("valid artifact");
        Self {
            manifest,
            binary: binary.to_vec(),
        }
    }

    pub(super) fn view(&self, offset: usize, length: usize) -> &[u8] {
        view(&self.binary, offset, length).expect("view")
    }

    pub(super) fn words(&self, offset: usize, count: usize) -> Vec<u16> {
        self.view(offset, count * 2)
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&word| u16::from_le_bytes(word))
            .collect()
    }

    pub(super) fn positions(&self, batch: &Batch) -> Vec<[f32; 3]> {
        self.positions_on(self.manifest.position, batch)
    }

    fn positions_on(&self, grid: PositionGrid, batch: &Batch) -> Vec<[f32; 3]> {
        self.words(batch.positions, batch.vertex_count * 3)
            .as_chunks::<3>()
            .0
            .iter()
            .map(|q| std::array::from_fn(|i| grid.origin[i] + f32::from(q[i]) * grid.step[i]))
            .collect()
    }

    pub(super) fn uvs(&self, batch: &Batch) -> Vec<[f32; 2]> {
        self.words(batch.uvs, batch.vertex_count * 2)
            .as_chunks::<2>()
            .0
            .iter()
            .map(|q| {
                std::array::from_fn(|i| batch.uv_origin[i] + f32::from(q[i]) * batch.uv_step[i])
            })
            .collect()
    }

    pub(super) fn uvs2(&self, batch: &Batch) -> Vec<[f32; 2]> {
        let uvs2 = batch.uvs2.as_ref().expect("a second set");
        self.words(uvs2.offset, batch.vertex_count * 2)
            .as_chunks::<2>()
            .0
            .iter()
            .map(|q| std::array::from_fn(|i| uvs2.origin[i] + f32::from(q[i]) * uvs2.step[i]))
            .collect()
    }

    fn bytes(&self, offset: Option<usize>, batch: &Batch) -> Vec<[u8; 4]> {
        self.view(offset.expect("a stream"), batch.vertex_count * 4)
            .as_chunks::<4>()
            .0
            .to_vec()
    }

    pub(super) fn tints(&self, batch: &Batch) -> Vec<[u8; 4]> {
        batch.tints.map_or_else(
            || vec![[255; 4]; batch.vertex_count],
            |offset| {
                self.view(offset, batch.vertex_count * 4)
                    .as_chunks::<4>()
                    .0
                    .to_vec()
            },
        )
    }

    pub(super) fn indices(&self, batch: &Batch) -> Vec<u16> {
        self.words(batch.indices, batch.index_count)
    }
}

#[derive(Default)]
struct Textures {
    colors: BTreeMap<&'static str, VtexMipChain>,
    masks: BTreeMap<&'static str, Vec<VtexMip>>,
}

impl TextureSource for Textures {
    fn color(&self, name: &str, _: u32, _: bool) -> Result<VtexMipChain> {
        self.colors
            .get(name)
            .cloned()
            .ok_or_else(|| SourceAssetError::EntryNotFound(name.to_owned()))
    }

    fn mask(&self, name: &str, _: u32) -> Result<Vec<VtexMip>> {
        self.masks
            .get(name)
            .cloned()
            .ok_or_else(|| SourceAssetError::EntryNotFound(name.to_owned()))
    }
}

fn surface() -> SurfaceMaterial {
    SurfaceMaterial {
        wetness: None,
        shader: "test".to_owned(),
        color_texture: None,
        tint: [1.0; 3],
        model_tint_amount: 1.0,
        tint_mask: None,
        alpha: AlphaMode::Opaque,
        opacity: 1.0,
        two_sided: false,
        dont_flip_backface_normals: false,
        no_shadow_cast: false,
        alpha_edge_strength: None,
        uv_model_scale_axes: [None; 2],
        two_texture: None,
        overlay: false,
        second_uv_set: false,
        surface_layers: Vec::new(),
        uv_scale: [1.0; 2],
        uv_offset: [0.0; 2],
        unlit: false,
        scroll: [0.0; 2],
        animation: None,
        blend: None,
        color_adjust: Vec::new(),
        water: None,
        lift: 0.0,
    }
}

/// An untinted batch whose UVs are zero.
fn batch(
    material: &str,
    surface: SurfaceMaterial,
    positions: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
) -> MapRenderBatch {
    // Assembly gives every vertex of a lit material its light.
    let light = if surface.unlit {
        BatchLight::None
    } else {
        BatchLight::Vertex(vec![[128, 128, 128, 255]; positions.len()])
    };
    MapRenderBatch {
        distance_fade: None,
        material: material.to_owned(),
        surface,
        response: MapMaterialResponse::default(),
        overlay: false,
        overlay_order: 0,
        uvs: vec![[0.0; 2]; positions.len()],
        tints: vec![[255; 4]; positions.len()],
        uvs2: Vec::new(),
        paint: Vec::new(),
        colors: Vec::new(),
        light,
        positions,
        normals: Vec::new(),
        triangles,
    }
}

fn render(batches: Vec<MapRenderBatch>) -> MapRender {
    MapRender {
        batches,
        ..MapRender::default()
    }
}

fn encoded(batches: Vec<MapRenderBatch>, textures: &Textures) -> MapScene {
    finish(
        render(batches),
        DynamicProps::default(),
        textures,
        "test",
        MAP_SCENE_MAX_BYTES,
    )
    .expect("scene")
}

fn mip(width: u32, height: u32, data: Vec<u8>) -> VtexMip {
    VtexMip {
        width,
        height,
        data,
    }
}

/// A checker of opaque and see-through squares.
fn checker(edge: u32) -> VtexMip {
    let data = (0..edge * edge)
        .flat_map(|texel| {
            if (texel % edge + texel / edge).is_multiple_of(2) {
                [180, 180, 190, 255]
            } else {
                [180, 180, 190, 0]
            }
        })
        .collect();
    mip(edge, edge, data)
}

fn fixture_textures() -> Textures {
    Textures {
        colors: [(
            "fixture/grate.vtex",
            VtexMipChain {
                encoding: VtexEncoding::Rgba8,
                mips: vec![checker(4), checker(2)],
                reflectivity: [0.0; 3],
            },
        )]
        .into(),
        // Rows of two texels and a single texel: neither is a multiple of four.
        masks: [(
            "fixture/grate_mask.vtex",
            vec![mip(2, 2, vec![255, 0, 128, 255]), mip(1, 1, vec![160])],
        )]
        .into(),
    }
}

/// A floor, a tinted see-through panel standing on its far edge and a red decal
/// lying on the floor, in Source coordinates.
fn fixture_batches() -> Vec<MapRenderBatch> {
    let grate = SurfaceMaterial {
        color_texture: Some("fixture/grate.vtex".to_owned()),
        tint_mask: Some("fixture/grate_mask.vtex".to_owned()),
        alpha: AlphaMode::Cutout { reference: 0.5 },
        two_sided: true,
        uv_scale: [2.0, 1.0],
        uv_offset: [0.25, 0.0],
        ..surface()
    };
    // Five corners and three triangles: neither the positions nor the indices
    // end on a multiple of four bytes.
    let mut panel = batch(
        "fixture/grate.vmat",
        grate,
        vec![
            [256.0, 128.0, 0.0],
            [256.0, -128.0, 0.0],
            [256.0, -128.0, 96.0],
            [256.0, 0.0, 128.0],
            [256.0, 128.0, 96.0],
        ],
        vec![[0, 1, 2], [0, 2, 3], [0, 3, 4]],
    );
    panel.uvs = vec![
        [-0.5, 1.0],
        [1.5, 1.0],
        [1.5, 0.25],
        [0.5, 0.0],
        [-0.5, 0.25],
    ];
    panel.tints = vec![
        [200, 120, 40, 255],
        [200, 120, 40, 255],
        [40, 120, 200, 255],
        [255, 255, 255, 255],
        [40, 120, 200, 255],
    ];
    let floor = batch(
        "fixture/floor.vmat",
        surface(),
        vec![
            [-256.0, -256.0, 0.0],
            [256.0, -256.0, 0.0],
            [256.0, 256.0, 0.0],
            [-256.0, 256.0, 0.0],
        ],
        vec![[0, 1, 2], [0, 2, 3]],
    );
    let mut decal = batch(
        "fixture/decal.vmat",
        surface(),
        vec![[-64.0, -64.0, 0.0], [64.0, -64.0, 0.0], [0.0, 64.0, 0.0]],
        vec![[0, 1, 2]],
    );
    decal.overlay = true;
    decal.overlay_order = 2;
    decal.tints = vec![[220, 30, 30, 255]; 3];
    vec![panel, floor, decal]
}

/// A level of `width` by `height` texels of one RGBA value.
fn solid(width: u32, height: u32, texel: [u8; 4]) -> VtexMip {
    mip(width, height, texel.repeat((width * height) as usize))
}

/// A BC6H block of one colour: mode 11, both endpoints equal, every index zero.
/// An endpoint of 495 decodes to 1.0.
fn bc6h_block(rgb: [u16; 3]) -> [u8; 16] {
    let mut bits = 0x03_u128;
    for (i, value) in (0_u32..).zip(rgb.into_iter().chain(rgb)) {
        bits |= u128::from(value) << (5 + 10 * i);
    }
    bits.to_le_bytes()
}

/// A BC4 block of one value.
fn bc4_block(value: u8) -> [u8; 8] {
    [value, value, 0, 0, 0, 0, 0, 0]
}

const QUAD: [[u32; 3]; 2] = [[0, 1, 2], [0, 2, 3]];
const CORNER_UVS: [[f32; 2]; 4] = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];

/// A square of side 64 on the floor, its first corner at `x`, `y`.
fn quad(material: &str, surface: SurfaceMaterial, x: f32, y: f32) -> MapRenderBatch {
    let mut quad = batch(
        material,
        surface,
        vec![
            [x, y, 0.0],
            [x + 64.0, y, 0.0],
            [x + 64.0, y + 64.0, 0.0],
            [x, y + 64.0, 0.0],
        ],
        QUAD.to_vec(),
    );
    quad.uvs = CORNER_UVS.to_vec();
    quad
}

/// Lightmap coordinates with the probe light beside them.
fn lightmapped(coordinates: Vec<[u16; 2]>) -> BatchLight {
    let BatchLight::Vertex(light) = vertex_light(coordinates.len()) else {
        unreachable!("vertex light")
    };
    BatchLight::Lightmap { coordinates, light }
}

/// Vertex light from dark and shadowed to bright and sunlit.
fn vertex_light(count: usize) -> BatchLight {
    BatchLight::Vertex(
        (0..count)
            .map(|vertex| {
                let step = u8::try_from(vertex % 5).expect("below five");
                [80 + step * 20, 90 + step * 20, 110 + step * 20, step * 60]
            })
            .collect(),
    )
}

const IDENTITY: [f32; 6] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
const SAME_COLOR: [f32; 12] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];

fn layer(texture: &str, uv_set: u8, uv: [f32; 6]) -> HeightLayer<String> {
    HeightLayer {
        texture: texture.to_owned(),
        height: "fixture/height.vtex".to_owned(),
        params: LayerParams {
            distance_softness: None,
            border_roughness: None,
            occlusion: None,
            uv_set,
            uv,
            correct: None,
            tinted: SAME_COLOR,
            tint_mask: [1.0, 1.0],
            model_tint: true,
            vertex_color_mode: 0,
            height_scale: 1.0,
            height_zero: 0.5,
            softness: 0.0625,
            mask_with_height: 0.0,
            underlying: 1.0,
            color_overlay: 0.0,
            color_replace: 1.0,
            facing: None,
        },
    }
}

fn height_blend() -> Blend<String> {
    let mut second = layer("fixture/rock.vtex", 2, [2.0, 0.0, 0.25, 0.0, 2.0, 0.5]);
    second.params.correct = Some([
        1.5, 0.0, 0.0, -0.25, 0.0, 1.5, 0.0, -0.25, 0.0, 0.0, 1.5, -0.25,
    ]);
    second.params.vertex_color_mode = 1;
    // Biplanar, and only on what faces up.
    let mut third = layer("fixture/grate.vtex", 0, [1.25, 0.0, 0.0, 0.0, 1.25, 0.0]);
    third.params.vertex_color_mode = 2;
    third.params.facing = Some(Facing {
        direction: [0.0, 0.0, 1.0],
        spread: 0.5,
        softness: 0.25,
    });
    Blend::Height {
        new_blending: true,
        color_tint: [1.0, 0.5, 0.25],
        model_tint_amount: 0.75,
        layers: vec![layer("fixture/ground.vtex", 1, IDENTITY), second, third],
        overlay: Some(ColorOverlay {
            texture: "fixture/overlay.vtex".to_owned(),
            params: OverlayParams {
                uv_set: 2,
                uv: IDENTITY,
                layer_strength: [1.0, 0.5, 0.0],
                mask_strength: [0.0, 1.0, -1.0],
                darkness: 0.5,
                brightness: 0.25,
            },
        }),
    }
}

fn mask_blend() -> Blend<String> {
    Blend::Mask {
        layer2: "fixture/rock.vtex".to_owned(),
        layer1_uv: IDENTITY,
        layer2_uv: [0.0, -1.0, 0.5, 1.0, 0.0, 0.0],
        tint1: [1.0; 3],
        tint2: [0.5, 0.75, 1.0],
        mask: Some(BlendMask {
            texture: "fixture/blend_mask.vtex".to_owned(),
            params: MaskParams {
                channel: Channel::R,
                uv: [2.0, 0.0, 0.0, 0.0, 2.0, 0.0],
                softness: Softness::PaintAlpha,
                border: Some(Border {
                    offset: 0.125,
                    softness: 0.25,
                    strength: 0.5,
                    tint: [0.25, 0.5, 0.25],
                }),
            },
        }),
    }
}

fn water() -> Water<String> {
    Water {
        shader: crate::material::WaterShader::Fancy(
            crate::material::fancy_params(&crate::material::Params(&crate::Kv3Value::Null))
                .unwrap(),
        ),
        waves: "fixture/waves.vtex".to_owned(),
        debris: Some("fixture/debris.vtex".to_owned()),
        params: WaterParams {
            depth: 24.0,
            plane_offset: 0.0,
            glossiness: 0.75,
            max_depth: 1.0,
            fog_color: [0.5, 0.5, 0.25],
            fog_strength: 4.0,
            decay_color: [0.5, 0.875, 0.9375],
            decay_strength: 2.0,
            fog_shadow_strength: 0.5,
            darkening: 0.75,
            wave_scale: [24.0, 16.0],
            direction: 1.5,
            speed: 0.5,
            iterations: 3,
            frequency_weights: [0.125, 0.25, 0.25],
            phase_offset: 0.5,
            sharpness: 0.5,
            normal_strength: 1.0,
            roughness: [0.25, 0.75],
            debris_range: [0.0, 0.75],
            debris_scale: 256.0,
            debris_sharpness: 10.0,
            debris_reflectance: 0.125,
            debris_tint: [1.0, 0.75, 0.5],
            reflectance: 0.125,
            fresnel_exponent: 5.0,
            specular_power: 300.0,
            skybox_fade: None,
        },
    }
}

/// The floor scene with something of everything the format holds: baked
/// lighting, the three blend kinds, water, an animated scrolling flame, a 3D
/// skybox and a sky cube.
fn golden_scene() -> SceneInput {
    let mut batches = fixture_batches();
    batches[0].light = vertex_light(5);
    batches[1].light = lightmapped(vec![[0, 0], [52_428, 0], [52_428, 52_428], [0, 52_428]]);
    batches[2].light = vertex_light(3);

    let textured = |texture: &str| SurfaceMaterial {
        color_texture: Some(texture.to_owned()),
        ..surface()
    };
    let mut blended = quad(
        "fixture/blend.vmat",
        SurfaceMaterial {
            blend: Some(Box::new(height_blend())),
            ..textured("fixture/ground.vtex")
        },
        -256.0,
        64.0,
    );
    blended.uvs2 = CORNER_UVS.to_vec();
    blended.tints = vec![[220, 200, 180, 255]; 4];
    blended.paint = vec![
        [0, 0, 0, 255],
        [255, 0, 0, 255],
        [255, 255, 0, 64],
        [0, 255, 0, 255],
    ];
    blended.colors = vec![[255; 4], [255; 4], [200, 120, 80, 255], [255; 4]];
    blended.light = lightmapped(vec![[0, 0], [26_214, 0], [26_214, 26_214], [0, 26_214]]);

    let mut masked = quad(
        "fixture/layers.vmat",
        SurfaceMaterial {
            blend: Some(Box::new(mask_blend())),
            ..textured("fixture/ground.vtex")
        },
        -128.0,
        64.0,
    );
    masked.paint = vec![
        [0, 0, 0, 32],
        [255, 0, 0, 32],
        [255, 0, 0, 255],
        [0, 0, 0, 255],
    ];
    masked.light = vertex_light(4);

    let mut decal = quad(
        "fixture/crate.vmat",
        SurfaceMaterial {
            blend: Some(Box::new(Blend::Decal {
                texture: "fixture/overlay.vtex".to_owned(),
                multiply: true,
            })),
            surface_layers: vec![SurfaceLayer {
                normal_roughness: Some("fixture/panel_normal.vtex".to_owned()),
                normal_uv: [2.0, 0.0, 0.125, 0.0, 1.0, 0.0],
                normal_uv_set: 1,
                occlusion: Some("fixture/grate_mask.vtex".to_owned()),
                occlusion_channel: OcclusionChannel::R,
                occlusion_uv: IDENTITY,
                occlusion_uv_set: 2,
            }],
            ..textured("fixture/ground.vtex")
        },
        0.0,
        64.0,
    );
    decal.uvs2 = CORNER_UVS.to_vec();
    decal.light = vertex_light(4);
    decal.response.detail.push(super::Detail {
        layer: 0,
        color: None,
        normal: Some("fixture/panel_normal.vtex".to_owned()),
        mask: None,
        mode: super::DetailMode::Environment,
        uv: [4.0, 0.0, 0.0, 0.0, 4.0, 0.0],
        uv_set: 2,
        mask_uv_set: 1,
        strength: 0.5,
        blend_factor: 1.0,
        blend_to_full: 0.0,
        gamma22: false,
        tint: [1.0; 3],
    });

    let mut pool = quad(
        "fixture/water.vmat",
        SurfaceMaterial {
            alpha: AlphaMode::Blend,
            water: Some(Box::new(water())),
            ..surface()
        },
        128.0,
        64.0,
    );
    pool.paint = vec![[0; 4], [255, 0, 0, 0], [255, 0, 255, 0], [0, 0, 255, 0]];
    pool.light = vertex_light(4);
    pool.response.water_refraction_limit = Some(0.1);

    let flame = quad(
        "fixture/flame.vmat",
        SurfaceMaterial {
            alpha: AlphaMode::Additive,
            unlit: true,
            scroll: [0.5, 0.0],
            animation: Some(Animation {
                grid: [2, 2],
                frames: 3,
                frame_seconds: 0.05,
                offset_seconds: 0.0,
            }),
            ..textured("fixture/flame.vtex")
        },
        192.0,
        -192.0,
    );
    batches.extend([blended, masked, decal, pool, flame]);

    let mut horizon = quad("fixture/floor.vmat", surface(), -512.0, 512.0);
    horizon.light = vertex_light(4);
    let mut door = quad("fixture/floor.vmat", surface(), -8.0, 16.0);
    door.light = vertex_light(4);

    SceneInput {
        dynamic_props: vec![DynamicProp {
            identity: DynamicPropIdentity {
                entity_index: 11,
                hammer_unique_id: Some("scene:11".to_owned()),
                kind: DynamicPropKind::RotatingDoor,
                classname: "prop_door_rotating".to_owned(),
                name: Some("test_door".to_owned()),
                model: Some("fixture/door.vmdl".to_owned()),
                pivot_origin: [1024.0, -128.0, 32.0],
                initial_angles: [0.0, 90.0, 0.0],
                initially_visible: true,
                health: Some(50.0),
                spawnflags: Some(8192),
                distance: Some(89.0),
            },
            geometry: vec![door],
        }],
        batches,
        has_light_probes: true,
        environment_brdf: Some([0, 0, 0, 60].repeat(super::format::BRDF_EDGE.pow(2))),
        actor_lighting: Some(super::ActorLighting {
            origin: [0.0; 3],
            step: 96.0,
            dimensions: [2, 1, 1],
            data: vec![[128, 128, 128, 64], [255, 192, 64, 255]],
        }),
        lighting: Lighting {
            wet_weather: None,
            local_ibl: None,
            fog: Atmosphere::default(),
            sun_direction: [-0.36, 0.48, 0.8],
            sun_color: [3.0, 2.25, 1.375],
            sun_shadow: None,
            exposure: super::Exposure {
                enabled: true,
                min: 0.5,
                max: 1.8,
                speed_up: 1.25,
                speed_down: 2.0,
                bias_scale: 2.0,
                compensation: 0.5,
                metering: None,
            },
            color_correction: Some(super::ColorCorrection {
                size: 2,
                data: (0..32).collect(),
            }),
            bloom: Some(super::Bloom {
                add_strength: 0.25,
                screen_strength: 0.5,
                blur_strength: 0.125,
                threshold: 1.0,
                threshold_width: 1.5,
                skybox_strength: None,
                start_value: None,
                blend_mode: None,
                weights: [0.1, 0.2, 0.3, 0.15, 0.25],
                tints: [
                    [1.0, 0.75, 0.5],
                    [0.5, 0.75, 1.0],
                    [1.0; 3],
                    [1.0; 3],
                    [1.0; 3],
                ],
            }),
            tonemap: Tonemap {
                scale: 2.25,
                shoulder: 0.15,
                linear_strength: 0.5,
                linear_angle: 0.1,
                toe_strength: 0.2,
                toe_num: 0.02,
                toe_den: 0.3,
                white: 4.0,
            },
            lightmap: Some(Lightmap {
                directional: None,
                irradiance: LightmapImage {
                    encoding: Encoding::Bc6h,
                    level: mip(
                        8,
                        8,
                        [400, 430, 460, 495]
                            .into_iter()
                            .flat_map(|value| bc6h_block([value, value, value - 20]))
                            .collect(),
                    ),
                },
                shadow: LightmapImage {
                    encoding: Encoding::Bc4,
                    level: mip(
                        8,
                        8,
                        [0, 255, 0, 128].into_iter().flat_map(bc4_block).collect(),
                    ),
                },
                shadow_mask: [1.0, 0.0, 0.0, 0.0],
                uv_scale: [1.25, 1.25],
            }),
        },
        sky: Some(SceneSky {
            reference: [0.0, 0.0, 4.0],
            camera: SkyCamera {
                origin: [8.0, -8.0, 2.0],
                scale: 16.0,
            },
            sun_direction: [0.0, 0.6, 0.8],
            sun_color: [2.0, 2.0, 1.5],
            fog: None,
            fog_backdrop: None,
            batches: vec![horizon],
            effects: SkyEffectsBundle::default(),
            ambient: MapAmbientBundle::default(),
        }),
        backdrop: Some(SceneBackdrop {
            shader: None,
            size: 8,
            // Faces of one colour each, +X -X +Y -Y +Z -Z.
            levels: [8_u32, 4]
                .map(|edge| {
                    [300_u16, 340, 380, 420, 460, 260]
                        .into_iter()
                        .flat_map(|value| {
                            let blocks = (edge / 4).pow(2) as usize;
                            bc6h_block([value, value, 495]).repeat(blocks)
                        })
                        .collect()
                })
                .into(),
            intensity: [1.0, 0.875, 0.75],
            yaw: 146.25,
        }),
        ..SceneInput::default()
    }
}

/// The textures the golden scene names.
fn golden_textures() -> encode::Textures {
    let fixture = fixture_textures();
    let mut colors = fixture
        .colors
        .into_iter()
        .map(|(name, chain)| (name.to_owned(), chain))
        .collect::<BTreeMap<_, _>>();
    for (name, texel) in [
        ("ground", [178, 160, 124, 255]),
        ("rock", [110, 104, 96, 255]),
        // Height in red, tint mask in green.
        ("height", [128, 255, 0, 0]),
        ("overlay", [188, 188, 188, 255]),
        ("waves", [128, 128, 160, 255]),
        ("debris", [90, 110, 60, 128]),
        ("flame", [255, 180, 80, 200]),
    ] {
        colors.insert(
            format!("fixture/{name}.vtex"),
            VtexMipChain {
                encoding: VtexEncoding::Rgba8,
                mips: vec![solid(4, 4, texel)],
                reflectivity: [0.0; 3],
            },
        );
    }
    colors.insert(
        "fixture/panel_normal.vtex".to_owned(),
        VtexMipChain {
            encoding: VtexEncoding::Rgba8,
            mips: vec![mip(
                4,
                4,
                (0..16)
                    .flat_map(|i| [96 + (i % 4) * 20, 128, 24 + i * 12, 255])
                    .collect(),
            )],
            reflectivity: [0.0; 3],
        },
    );
    let mut masks = fixture
        .masks
        .into_iter()
        .map(|(name, mips)| (name.to_owned(), mips))
        .collect::<BTreeMap<_, _>>();
    masks.insert(
        "fixture/blend_mask.vtex".to_owned(),
        vec![mip(4, 4, (0..16).map(|texel| texel * 16).collect())],
    );
    encode::Textures {
        colors,
        masks,
        ..Default::default()
    }
}

fn golden_bytes() -> Vec<u8> {
    encode(golden_scene(), golden_textures(), MAP_SCENE_MAX_BYTES, None)
        .expect("golden scene")
        .0
}

#[test]
fn reproduces_the_golden_fixture() {
    let path = std::env::var_os("VIBE_MAP_SCENE_FIXTURE").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/map_scene.vmsc"),
        PathBuf::from,
    );
    let bytes = golden_bytes();
    if std::env::var_os("VIBE_WRITE_FIXTURE").is_some() {
        std::fs::write(&path, &bytes).expect("write fixture");
    }
    assert_eq!(bytes, std::fs::read(&path).expect("fixture"));

    let decoded = Decoded::new(&bytes);
    let manifest = &decoded.manifest;
    let encodings = manifest
        .textures
        .iter()
        .map(|texture| (texture.encoding, texture.mips.len()))
        .collect::<Vec<_>>();
    assert_eq!(encodings[..2], [(Encoding::Rgba8, 2), (Encoding::R8, 2)]);
    // Ground, height, rock, overlay, blend mask, panel normal/roughness, waves, debris, flame, then
    // the two lightmap textures.
    assert_eq!(encodings.len(), 13);
    assert_eq!(encodings[6], (Encoding::R8, 1));
    assert_eq!(encodings[11..], [(Encoding::Bc6h, 1), (Encoding::Bc4, 1)]);
    let [grate, plain, .., flame] = manifest.materials.as_slice() else {
        panic!("materials: {:?}", manifest.materials);
    };
    assert_eq!(
        (grate.texture, grate.tint_mask, grate.alpha),
        (Some(0), Some(1), Alpha::Cutout)
    );
    assert_eq!((plain.texture, plain.tint_mask), (None, None));
    assert!(flame.unlit && flame.animation.is_some());
    assert_eq!(manifest.materials.len(), 7);

    // Material, then which of tints, uvs2, paint, colours, lightmap
    // coordinates and vertex light are present.
    let batches = manifest
        .batches
        .iter()
        .map(|batch| {
            let streams = [
                batch.tints.is_some(),
                batch.uvs2.is_some(),
                batch.paint.is_some(),
                batch.colors.is_some(),
                batch.lightmap_uvs.is_some(),
                batch.light.is_some(),
            ]
            .map(|present| if present { '1' } else { '0' });
            (batch.material, String::from_iter(streams))
        })
        .collect::<Vec<_>>();
    let expected = [
        (0, "100001"),
        (1, "000011"),
        (1, "100001"),
        (2, "111111"),
        (3, "001001"),
        (4, "010001"),
        (5, "001001"),
        (6, "000000"),
    ]
    .map(|(material, streams)| (material, streams.to_owned()));
    assert_eq!(batches, expected);
    assert_eq!(
        (manifest.batches[2].overlay, manifest.batches[2].order),
        (true, 2)
    );
    assert_eq!(
        decoded.indices(&manifest.batches[0]),
        [0, 1, 2, 0, 2, 3, 0, 3, 4]
    );
    assert_eq!(decoded.tints(&manifest.batches[0])[0], [200, 120, 40, 255]);
    let blended = &manifest.batches[3];
    assert_eq!(decoded.tints(blended)[0], [220, 200, 180, 255]);
    assert_eq!(decoded.bytes(blended.paint, blended)[2], [255, 255, 0, 64]);
    assert_eq!(
        decoded.bytes(blended.colors, blended)[2],
        [200, 120, 80, 255]
    );
    assert_eq!(decoded.uvs2(blended)[1], [1.0, 1.0]);
    // Lightmap coordinates are the file's own, two u16 per vertex.
    let floor = &manifest.batches[1];
    assert_eq!(
        decoded.words(floor.lightmap_uvs.expect("lightmapped"), 8),
        [0, 0, 52_428, 0, 52_428, 52_428, 0, 52_428]
    );
    let lightmap = manifest.lighting.lightmap.as_ref().expect("lightmap");
    assert_eq!((lightmap.irradiance, lightmap.shadow), (11, 12));

    // The sky has a grid of its own and shares the materials.
    let sky = manifest.sky.as_ref().expect("sky");
    assert_eq!(sky.position.origin, [-512.0, 512.0, 0.0]);
    let [horizon] = sky.batches.as_slice() else {
        panic!("one sky batch");
    };
    assert_eq!(horizon.material, 1);
    assert!(horizon.light.is_some() && horizon.lightmap_uvs.is_none());
    assert_eq!(
        decoded.positions_on(sky.position, horizon)[2],
        [-448.0, 576.0, 0.0]
    );
    let backdrop = manifest.backdrop.as_ref().expect("backdrop");
    let lengths = backdrop
        .mips
        .iter()
        .map(|mip| mip.length)
        .collect::<Vec<_>>();
    assert_eq!((backdrop.size, lengths), (8, vec![384, 96]));
}

/// xorshift64, so that reruns use the same values.
struct Random(u64);

impl Random {
    fn within(&mut self, low: f32, high: f32) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        #[allow(clippy::cast_precision_loss, reason = "24 bits")]
        let unit = (self.0 >> 40) as f32 / 16_777_216.0;
        low + (high - low) * unit
    }
}

/// Unshared triangles over `vertices`, so that the encoder keeps their order.
fn soup(vertices: usize) -> Vec<[u32; 3]> {
    let vertices = u32::try_from(vertices).expect("test size");
    (0..vertices / 3)
        .map(|t| [t * 3, t * 3 + 1, t * 3 + 2])
        .collect()
}

#[test]
fn quantisation_stays_within_half_a_step() {
    let mut random = Random(0x2545_f491_4f6c_dd1d);
    let positions = (0..3000)
        .map(|_| {
            [
                random.within(-9000.0, 12000.0),
                random.within(-4096.0, 4096.0),
                random.within(-600.0, 1100.0),
            ]
        })
        .collect::<Vec<_>>();
    let mut noisy = batch("a", surface(), positions, soup(3000));
    noisy.uvs = (0..1000)
        .flat_map(|_| {
            let u = random.within(-3.0, 220.0);
            [0.0, 0.5, 1.0].map(|v| [u + random.within(0.0, 4.0), v])
        })
        .collect();
    let (positions, uvs) = (noisy.positions.clone(), noisy.uvs.clone());
    let scene = encoded(vec![noisy], &Textures::default());
    let decoded = Decoded::new(&scene.bytes);
    let [written] = decoded.manifest.batches.as_slice() else {
        panic!("one batch");
    };
    let step = decoded.manifest.position.step;
    // Half a step, plus what single precision loses at these magnitudes.
    for (source, read) in positions.iter().zip(decoded.positions(written)) {
        for i in 0..3 {
            assert!((source[i] - read[i]).abs() <= step[i] / 2.0 + 0.002);
        }
    }
    // Each triangle is a piece of its own, and those far out move by whole
    // repeats.
    for (source, read) in uvs.iter().zip(decoded.uvs(written)) {
        for i in 0..2 {
            let moved = source[i] - read[i];
            assert!((moved - moved.round()).abs() <= written.uv_step[i] / 2.0 + 3e-5);
        }
    }
    assert!(step[0] <= 21000.0 / 65535.0 + 1e-6);
    assert!(scene.report.max_position_error <= step[0] / 2.0 + 0.002);
}

#[test]
fn coplanar_vertices_of_different_batches_stay_coplanar() {
    const PLANE: f32 = 37.317;
    let shared = [12.345, -67.89, PLANE];
    let floor = batch(
        "floor",
        surface(),
        vec![
            shared,
            [4000.7, -3.2, PLANE],
            [0.1, 900.9, PLANE],
            [0.0, 0.0, -1000.3],
        ],
        vec![[0, 1, 2], [0, 1, 3]],
    );
    let decal = batch(
        "decal",
        SurfaceMaterial {
            two_sided: true,
            ..surface()
        },
        vec![
            shared,
            [-55.5, 66.6, PLANE],
            [3.0, 4.0, PLANE],
            [9.9, 9.9, 911.1],
        ],
        vec![[0, 1, 2], [0, 2, 3]],
    );
    let scene = encoded(vec![floor, decal], &Textures::default());
    let decoded = Decoded::new(&scene.bytes);
    let [first, second] = decoded.manifest.batches.as_slice() else {
        panic!("two batches");
    };
    assert_ne!(first.material, second.material);
    let (first, second) = (decoded.positions(first), decoded.positions(second));
    let height = first[0][2].to_bits();
    for point in first[..3].iter().chain(&second[..3]) {
        assert_eq!(point[2].to_bits(), height);
    }
    assert_eq!(first[0].map(f32::to_bits), second[0].map(f32::to_bits));
}

#[test]
fn preserves_the_authored_direction_and_marks_missing_normals() {
    let mut mesh = batch(
        "foliage",
        surface(),
        vec![[0.0, 0.0, 0.0], [16.0, 0.0, 0.0], [0.0, 16.0, 0.0]],
        vec![[0, 1, 2]],
    );
    mesh.normals = vec![[0.0, 0.0, -1.0], [0.0; 3], [1.0, 0.0, 1.0]];
    let scene = encoded(vec![mesh], &Textures::default());
    validate_map_scene(&scene.bytes).unwrap();
    let decoded = Decoded::new(&scene.bytes);
    let offset = decoded.manifest.batches[0].normals.unwrap();
    assert_eq!(decoded.view(offset, 6), &[254, 254, 255, 255, 191, 127]);
}

#[test]
fn spatial_sections_keep_the_original_index_stream_and_vertex_attributes() {
    let positions = vec![
        [0.0, 0.0, 0.0],
        [16.0, 0.0, 0.0],
        [0.0, 16.0, 0.0],
        [4096.0, 0.0, 0.0],
        [4112.0, 0.0, 0.0],
        [4096.0, 16.0, 0.0],
    ];
    let triangles = std::iter::repeat_n([0, 1, 2], 3072)
        .chain(std::iter::repeat_n([3, 4, 5], 3072))
        .collect::<Vec<_>>();
    let make = |overlay| {
        let mut draw = batch("world", surface(), positions.clone(), triangles.clone());
        draw.overlay = overlay;
        draw.uvs = vec![
            [0.0, 0.0],
            [1.0, 0.0],
            [0.0, 1.0],
            [1.0, 2.0],
            [2.0, 2.0],
            [1.0, 3.0],
        ];
        draw
    };
    let scene = encoded(vec![make(false), make(true)], &Textures::default());
    let mut decoded = Decoded::new(&scene.bytes);
    let [world, overlay] = decoded.manifest.batches.as_slice() else {
        panic!("two original draws");
    };
    assert!(overlay.sections.is_empty());
    let [left, right] = world.sections.as_slice() else {
        panic!("two culling sections in the world draw");
    };
    assert_eq!(left.index_count, 3072 * 3);
    assert_eq!(right.index_count, 3072 * 3);
    assert!(left.max[0] < right.min[0]);
    assert_eq!(decoded.indices(world), decoded.indices(overlay));
    assert_eq!(
        decoded.words(world.positions, 18),
        decoded.words(overlay.positions, 18)
    );
    assert_eq!(decoded.words(world.uvs, 12), decoded.words(overlay.uvs, 12));
    assert_eq!(
        world.uv_origin.map(f32::to_bits),
        overlay.uv_origin.map(f32::to_bits)
    );
    assert_eq!(
        world.uv_step.map(f32::to_bits),
        overlay.uv_step.map(f32::to_bits)
    );

    let rejected = |decoded: &Decoded| {
        let bad = container(
            &decoded.manifest,
            decoded.binary.clone(),
            MAP_SCENE_MAX_BYTES,
        )
        .expect("container");
        assert!(validate_map_scene(&bad).is_err());
    };
    decoded.manifest.batches[0].sections[0].index_count -= 3;
    rejected(&decoded);
    decoded.manifest.batches[0].sections[0].index_count += 3;
    decoded.manifest.batches[0].sections[0].max[0] = 0;
    rejected(&decoded);
}

#[test]
fn splits_batches_so_that_indices_fit_sixteen_bits() {
    // A fan around one vertex that every chunk therefore copies.
    let spokes = 70_000_u32;
    let triangles = (0..spokes / 2)
        .map(|t| [0, 1 + t * 2, 2 + t * 2])
        .collect::<Vec<_>>();
    #[allow(clippy::cast_precision_loss, reason = "small test coordinates")]
    let positions = (0..=spokes)
        .map(|v| [v as f32, (v % 7) as f32, 0.0])
        .collect::<Vec<_>>();
    let source = positions.clone();
    let scene = encoded(
        vec![batch("a", surface(), positions, triangles.clone())],
        &Textures::default(),
    );
    let decoded = Decoded::new(&scene.bytes);
    let batches = &decoded.manifest.batches;
    assert_eq!(
        batches
            .iter()
            .map(|batch| batch.vertex_count)
            .collect::<Vec<_>>(),
        [65_535, 4_467]
    );
    let step = decoded.manifest.position.step;
    let mut expected = triangles.iter();
    for written in batches {
        let points = decoded.positions(written);
        for corners in decoded.indices(written).as_chunks::<3>().0 {
            let triangle = expected.next().expect("no extra triangle");
            for (&local, &vertex) in corners.iter().zip(triangle) {
                let (read, want) = (points[usize::from(local)], source[vertex as usize]);
                for i in 0..3 {
                    assert!((read[i] - want[i]).abs() <= step[i] / 2.0 + 0.01);
                }
            }
        }
    }
    assert_eq!(expected.next(), None);
    assert_eq!(scene.report.triangles, triangles.len() as u64);
    assert_eq!(scene.report.vertices, u64::from(spokes) + 2);
}

#[test]
fn fills_a_chunk_exactly_before_starting_the_next() {
    let chunks = |vertices: usize| {
        let mut sizes = Vec::new();
        split(vertices, &soup(vertices), |chunk| {
            sizes.push(chunk.vertices.len());
            Ok(())
        })
        .expect("split");
        sizes
    };
    assert_eq!(chunks(65_535), [65_535]);
    assert_eq!(chunks(65_538), [65_535, 3]);
}

#[test]
fn moves_far_pieces_back_by_whole_repeats_and_sets_wide_ones_apart() {
    // Three separate triangles: one near the origin, one that repeats its
    // texture a thousand times and one far out.
    let positions = (0..9_u8)
        .map(|v| [f32::from(v), f32::from(v % 3), 0.0])
        .collect::<Vec<_>>();
    let uvs = vec![
        [0.25, -0.5],
        [1.25, -0.5],
        [0.25, 0.5],
        [0.0, 0.0],
        [1000.0, 0.0],
        [0.0, 1.0],
        [20_000.25, -9000.75],
        [20_001.25, -9000.75],
        [20_000.25, -8999.75],
    ];
    let mut pieces = batch("a", surface(), positions.clone(), soup(9));
    pieces.uvs.clone_from(&uvs);
    let scene = encoded(vec![pieces], &Textures::default());
    let decoded = Decoded::new(&scene.bytes);
    let [ordinary, wide] = decoded.manifest.batches.as_slice() else {
        panic!("ordinary and wide pieces apart");
    };
    let expected = [
        uvs[0],
        uvs[1],
        uvs[2],
        // Moved by (-20000, 9001): whole repeats, the same for all corners.
        [0.25, 0.25],
        [1.25, 0.25],
        [0.25, 1.25],
    ];
    assert!(ordinary.uv_step[0] < 1.0e-4 && ordinary.uv_step[1] < 1.0e-4);
    for (read, want) in decoded.uvs(ordinary).iter().zip(expected) {
        for i in 0..2 {
            assert!((read[i] - want[i]).abs() < 1.0e-4, "{read:?} {want:?}");
        }
    }
    assert_eq!((wide.vertex_count, wide.index_count), (3, 3));
    assert!((decoded.uvs(wide)[1][0] - 1000.0).abs() < 0.02);

    let mut junk = batch("a", surface(), positions[..3].to_vec(), soup(3));
    junk.uvs = vec![
        [f32::NAN, 0.5],
        [2.0f32.powi(127), 1.0],
        [0.75, f32::INFINITY],
    ];
    let scene = encoded(vec![junk], &Textures::default());
    let decoded = Decoded::new(&scene.bytes);
    let read = decoded.uvs(&decoded.manifest.batches[0]);
    for (read, want) in read.iter().zip([[0.0, 0.5], [0.0, 1.0], [0.75, 0.0]]) {
        for i in 0..2 {
            assert!((read[i] - want[i]).abs() < 1.0e-4, "{read:?} {want:?}");
        }
    }

    // Half scale makes only every second whole shift invisible, and a scale
    // with no such multiple makes every shift visible, so nothing moves.
    for (scale, expected) in [
        (0.5, [0.25, 1.25]),
        (std::f32::consts::FRAC_1_SQRT_2, [20_000.25, -9000.75]),
    ] {
        let scaled = SurfaceMaterial {
            uv_scale: [scale; 2],
            ..surface()
        };
        let mut far = batch("a", scaled, positions[6..].to_vec(), soup(3));
        far.uvs = uvs[6..].to_vec();
        let scene = encoded(vec![far], &Textures::default());
        let decoded = Decoded::new(&scene.bytes);
        let read = decoded.uvs(&decoded.manifest.batches[0]);
        for i in 0..2 {
            assert!((read[0][i] - expected[i]).abs() < 0.01, "{scale} {read:?}");
        }
    }
}

#[test]
fn fails_an_artifact_over_the_limit() {
    let size = encoded(fixture_batches(), &fixture_textures()).bytes.len();
    let limited = |limit| {
        finish(
            render(fixture_batches()),
            DynamicProps::default(),
            &fixture_textures(),
            "test",
            limit,
        )
    };
    assert_eq!(limited(size).expect("fits").bytes.len(), size);
    for limit in [size - 1, 100] {
        assert!(matches!(
            limited(limit),
            Err(SourceAssetError::LimitExceeded {
                kind: "map scene bytes",
                ..
            })
        ));
    }
}

#[test]
fn bakes_material_and_instance_tint_into_one_srgb_colour() {
    let tinted = SurfaceMaterial {
        tint: [0.5, 1.0, 0.0],
        model_tint_amount: 0.5,
        ..surface()
    };
    let triangle = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let mut one = batch("a", tinted, triangle.clone(), vec![[0, 1, 2]]);
    one.tints = vec![[255, 128, 0, 200]; 3];
    let scene = encoded(vec![one], &Textures::default());
    let decoded = Decoded::new(&scene.bytes);
    // 0.5 linear, then 1.0 * (0.5 + 0.5 * linear(128/255)), then nothing.
    assert_eq!(
        decoded.tints(&decoded.manifest.batches[0])[0],
        [188, 205, 0, 200]
    );

    // A neutral material hands every instance byte through unchanged.
    let corners = (0..=u8::MAX)
        .flat_map(|byte| [[f32::from(byte), 0.0, 0.0]; 3])
        .collect::<Vec<_>>();
    let mut all = batch("a", surface(), corners, soup(768));
    all.tints = (0..=u8::MAX).flat_map(|byte| [[byte; 4]; 3]).collect();
    let expected = all.tints.clone();
    let scene = encoded(vec![all], &Textures::default());
    let decoded = Decoded::new(&scene.bytes);
    assert_eq!(decoded.tints(&decoded.manifest.batches[0]), expected);
}

#[test]
fn leaves_out_tints_and_masks_of_untinted_surfaces() {
    let mut batches = fixture_batches();
    batches.truncate(1);
    batches[0].tints = vec![[255; 4]; 5];
    let scene = encoded(batches, &fixture_textures());
    let decoded = Decoded::new(&scene.bytes);
    assert_eq!(decoded.manifest.batches[0].tints, None);
    assert_eq!(decoded.manifest.materials[0].tint_mask, None);
    assert_eq!(decoded.manifest.textures.len(), 1);
}

#[test]
fn shares_one_copy_of_a_texture_and_of_an_equal_material() {
    let textured = SurfaceMaterial {
        color_texture: Some("fixture/grate.vtex".to_owned()),
        ..surface()
    };
    let two_sided = SurfaceMaterial {
        two_sided: true,
        ..textured.clone()
    };
    let batches = [
        ("a", textured.clone()),
        ("b", two_sided),
        ("c", textured.clone()),
    ]
    .map(|(name, surface)| batch(name, surface, vec![[0.0; 3]; 3], vec![[0, 1, 2]]));
    let scene = encoded(batches.into(), &fixture_textures());
    let decoded = Decoded::new(&scene.bytes);
    assert_eq!(decoded.manifest.textures.len(), 1);
    assert_eq!(decoded.manifest.materials.len(), 2);
    let materials = decoded
        .manifest
        .batches
        .iter()
        .map(|batch| batch.material)
        .collect::<Vec<_>>();
    assert_eq!(materials, [0, 1, 0]);
}

/// `count` triangles of one material that has the colour texture `texture`.
fn sheet(material: &str, texture: Option<&str>, count: usize) -> MapRenderBatch {
    let surface = SurfaceMaterial {
        color_texture: texture.map(str::to_owned),
        ..surface()
    };
    batch(material, surface, vec![[0.0; 3]; 3], vec![[0, 1, 2]; count])
}

#[test]
fn counts_an_unreadable_colour_texture_as_a_missing_surface() {
    let with_broken = |drawn| {
        finish(
            render(vec![
                sheet("good", None, drawn),
                sheet("materials/broken.vmat", Some("gone.vtex"), 1),
            ]),
            DynamicProps::default(),
            &Textures::default(),
            "test",
            MAP_SCENE_MAX_BYTES,
        )
    };
    let scene = with_broken(19).expect("one triangle in twenty may be missing");
    assert_eq!(
        scene.report.world.skipped_materials["materials/broken.vmat"],
        SkippedMaterial {
            reason: SkipReason::Texture,
            triangles: 1
        }
    );
    assert_eq!((scene.report.batches, scene.report.triangles), (1, 19));
    assert_eq!(scene.report.textures, 0);
    let error = with_broken(18).expect_err("more than that is not the map");
    assert!(
        matches!(&error, SourceAssetError::InvalidResource { message, .. }
            if message.contains("1 of 19") && message.contains("broken.vmat")),
        "{error}"
    );
}

#[test]
fn counts_every_cause_of_a_hole_but_no_intended_omission() {
    let with = |reason, triangles| {
        let mut world = render(vec![sheet("good", None, 19)]);
        world
            .report
            .skipped_materials
            .insert("x".to_owned(), SkippedMaterial { reason, triangles });
        require_drawable("test", &world)
    };
    for reason in [
        SkipReason::NotInstalled,
        SkipReason::Unreadable,
        SkipReason::Unsupported,
        SkipReason::Texture,
    ] {
        assert!(with(reason, 1).is_ok(), "{reason:?}");
        assert!(with(reason, 2).is_err(), "{reason:?}");
    }
    for reason in [
        SkipReason::Tool,
        SkipReason::Sky,
        SkipReason::DepthFeather,
        SkipReason::Animated,
    ] {
        assert!(with(reason, 1000).is_ok(), "{reason:?}");
    }
    assert!(require_drawable("test", &render(Vec::new())).is_err());
}

#[test]
fn keeps_a_surface_whose_tint_mask_cannot_be_read() {
    let mut textures = fixture_textures();
    textures.masks.clear();
    let scene = encoded(fixture_batches(), &textures);
    assert_eq!(
        scene.report.unread_tint_masks,
        ["fixture/grate_mask.vtex".to_owned()]
    );
    let decoded = Decoded::new(&scene.bytes);
    assert_eq!(decoded.manifest.materials[0].tint_mask, None);
    assert_eq!(scene.report.triangles, 6);
}

#[test]
fn does_not_conclude_anything_from_a_disk_failure() {
    struct Failing;
    impl TextureSource for Failing {
        fn color(&self, name: &str, _: u32, _: bool) -> Result<VtexMipChain> {
            Err(SourceAssetError::io(
                name,
                std::io::ErrorKind::TimedOut.into(),
            ))
        }
        fn mask(&self, name: &str, edge: u32) -> Result<Vec<VtexMip>> {
            self.color(name, edge, false).map(|chain| chain.mips)
        }
    }
    assert!(matches!(
        finish(
            render(fixture_batches()),
            DynamicProps::default(),
            &Failing,
            "test",
            MAP_SCENE_MAX_BYTES
        ),
        Err(SourceAssetError::Io { .. })
    ));
}

/// Textures are read at once, but the failure reported is the first in their
/// order, whichever thread met it first.
#[test]
fn reports_the_first_package_fault_in_texture_order() {
    struct Failing;
    impl TextureSource for Failing {
        fn color(&self, name: &str, _: u32, _: bool) -> Result<VtexMipChain> {
            let index = name[1..].parse::<usize>().expect("numbered");
            Err(match index {
                // Not a fault of the package: the build goes on past them.
                ..40 => SourceAssetError::EntryNotFound(name.to_owned()),
                _ if index % 3 == 0 => SourceAssetError::CrcMismatch {
                    path: name.to_owned(),
                    expected: 0,
                    actual: 1,
                },
                _ => SourceAssetError::io(name, std::io::ErrorKind::TimedOut.into()),
            })
        }
        fn mask(&self, name: &str, edge: u32) -> Result<Vec<VtexMip>> {
            self.color(name, edge, false).map(|chain| chain.mips)
        }
    }
    let batches = || {
        (0..300)
            .map(|index| {
                let texture = format!("t{index:03}");
                sheet(&format!("m{index:03}"), Some(&texture), 1)
            })
            .collect()
    };
    for _ in 0..20 {
        match finish(
            render(batches()),
            DynamicProps::default(),
            &Failing,
            "test",
            MAP_SCENE_MAX_BYTES,
        ) {
            Err(SourceAssetError::Io { path, .. }) => assert_eq!(path, PathBuf::from("t040")),
            Err(error) => panic!("not the first fault: {error}"),
            Ok(_) => panic!("built over package faults"),
        }
    }
}

/// A cached hole would outlive the repair: the key does not cover the numbered
/// archives.
#[test]
fn does_not_conclude_anything_from_a_damaged_archive() {
    let directory = tempfile::tempdir().expect("temp directory");
    let path = directory.path().join("pak01_dir.vpk");
    write_vpk(
        &path,
        &[TestEntry::new(
            "materials/a.vtex_c",
            b"",
            b"texture bytes",
            TestLocation::External(0),
        )],
    );
    let archive = VpkArchive::open(&path).expect("open");
    // Enough is drawn that skipping the one surface would be accepted.
    let build = || {
        finish(
            render(vec![
                sheet("good", None, 19),
                sheet("a", Some("materials/a.vtex"), 1),
            ]),
            DynamicProps::default(),
            &PackageTextures(&[&archive]),
            "test",
            MAP_SCENE_MAX_BYTES,
        )
    };
    let chunk = directory.path().join("pak01_000.vpk");
    std::fs::write(&chunk, b"texture bytez").expect("alter");
    assert!(matches!(build(), Err(SourceAssetError::CrcMismatch { .. })));
    std::fs::write(&chunk, b"texture").expect("truncate");
    assert!(matches!(
        build(),
        Err(SourceAssetError::EntryOutOfBounds { .. })
    ));
}

#[test]
fn rejects_damaged_artifacts() {
    let bytes = golden_bytes();
    validate_map_scene(&bytes).expect("intact");
    let changed = |at: usize, value: u8| {
        let mut bytes = bytes.clone();
        bytes[at] = value;
        bytes
    };
    for damaged in [
        changed(0, b'X'),
        // There is no reader for the previous version.
        changed(4, 12),
        changed(bytes.len() - 1, bytes[bytes.len() - 1] ^ 1),
        bytes[..bytes.len() - 4].to_vec(),
        bytes[..12].to_vec(),
    ] {
        assert!(validate_map_scene(&damaged).is_err());
    }

    // A sound checksum does not vouch for the references.
    let resealed = |change: fn(&mut Manifest)| {
        let mut decoded = Decoded::new(&bytes);
        change(&mut decoded.manifest);
        let binary = std::mem::take(&mut decoded.binary);
        let bytes = container(&decoded.manifest, binary, MAP_SCENE_MAX_BYTES).expect("container");
        validate_map_scene(&bytes)
    };
    resealed(|_| ()).expect("unchanged");
    let cases: &[fn(&mut Manifest)] = &[
        |m| m.batches[0].material = 9,
        |m| m.dynamic_props[0].identity.classname.clear(),
        |m| m.dynamic_props[0].geometry.position.step[0] = 0.0,
        |m| m.dynamic_props[0].geometry.batches[0].material = 99,
        |m| m.dynamic_props[0].geometry.batches[0].uvs = 1 << 30,
        |m| m.materials[0].texture = Some(99),
        |m| m.materials[0].texture = Some(1),
        |m| m.materials[0].tint_mask = Some(0),
        |m| m.batches[0].vertex_count = 4,
        |m| m.batches[0].index_count = 8,
        |m| m.batches[0].positions = 2,
        |m| m.textures[0].mips[0].length = 1 << 30,
        // Optional streams.
        |m| m.batches[3].uvs2.as_mut().expect("uvs2").offset = 1 << 30,
        |m| m.batches[3].paint = Some(2),
        |m| m.batches[3].colors = Some(1 << 30),
        // Lighting.
        |m| lightmap(m).irradiance = 0,
        |m| lightmap(m).shadow = 11,
        |m| lightmap(m).shadow = 99,
        |m| {
            let level = &m.textures[11].mips[0];
            let again = Mip {
                width: level.width,
                height: level.height,
                offset: level.offset,
                length: level.length,
            };
            m.textures[11].mips.push(again);
        },
        |m| m.materials[0].texture = Some(11),
        // A BC7 shadow would pass as a colour, but it does not wrap like one.
        |m| {
            m.textures[12].encoding = Encoding::Bc7;
            m.materials[0].texture = Some(12);
        },
        |m| m.lighting.lightmap = None,
        // An unlit material takes no light.
        |m| m.materials[0].unlit = true,
        |m| m.batches[0].light = None,
        // A lightmapped batch needs the probe light to stand in for it.
        |m| m.batches[1].light = None,
        |m| m.batches[1].lightmap_uvs = Some(1 << 30),
        |m| m.batches[0].light = Some(1 << 30),
        |m| m.batches[7].light = m.batches[0].light,
        // Per-layer normals cannot alias single-channel AO or a lightmap.
        |m| m.materials[4].surface_layers[0].normal_roughness = Some(1),
        |m| m.materials[4].surface_layers[0].normal_roughness = Some(11),
        |m| m.materials[4].surface_layers[0].normal_uv_set = 3,
        |m| m.materials[4].surface_layers[0].occlusion_channel = OcclusionChannel::A,
        |m| {
            let layer = &mut m.materials[4].surface_layers[0];
            layer.occlusion = None;
            layer.normal_roughness = None;
        },
        // Blends.
        |m| layers(m)[1].texture = 99,
        |m| layers(m)[0].height = 1,
        |m| layers(m).clear(),
        |m| layers(m)[0].params.uv_set = 3,
        |m| layers(m)[0].params.vertex_color_mode = 3,
        |m| m.materials[2].texture = Some(4),
        |m| m.materials[2].tint_mask = Some(1),
        |m| {
            if let Some(Blend::Mask { layer2, .. }) = &mut m.materials[3].blend {
                *layer2 = 1;
            }
        },
        |m| {
            if let Some(Blend::Mask {
                mask: Some(mask), ..
            }) = &mut m.materials[3].blend
            {
                mask.texture = 11;
            }
        },
        |m| {
            if let Some(Blend::Decal { texture, .. }) = &mut m.materials[4].blend {
                *texture = 99;
            }
        },
        // Water and animation.
        |m| water_of(m).waves = 1,
        |m| water_of(m).debris = Some(99),
        |m| water_of(m).params.iterations = 0,
        |m| water_of(m).params.iterations = 5,
        |m| m.materials[5].blend = m.materials[4].blend.clone(),
        |m| animation_of(m).frames = 0,
        |m| animation_of(m).frames = 5,
        |m| animation_of(m).grid = [0, 2],
        |m| animation_of(m).frame_seconds = 0.0,
        // Sky and backdrop.
        |m| m.sky.as_mut().expect("sky").camera.scale = 0.0,
        |m| m.sky.as_mut().expect("sky").batches[0].material = 99,
        |m| {
            let lightmapped = m.batches[1].lightmap_uvs;
            let batch = &mut m.sky.as_mut().expect("sky").batches[0];
            (batch.light, batch.lightmap_uvs) = (None, lightmapped);
        },
        |m| backdrop(m).size = 0,
        |m| backdrop(m).size = 1024,
        |m| backdrop(m).mips.clear(),
        |m| backdrop(m).mips[0].length -= 16,
        |m| backdrop(m).mips[1].offset = 1 << 30,
        // Below a single texel there are no further levels.
        |m| {
            backdrop(m).size = 1;
            backdrop(m).mips[0].length = 96;
        },
    ];
    for (index, case) in cases.iter().enumerate() {
        assert!(resealed(*case).is_err(), "case {index}");
    }
}

#[test]
fn vmsc13_validates_optional_visibility_nodes_memberships_and_main_draw_ranges() {
    let mut decoded = Decoded::new(&golden_bytes());
    let mut append = |bytes: &[u8]| {
        let offset = decoded.binary.len();
        decoded.binary.extend(bytes);
        decoded
            .binary
            .resize(decoded.binary.len().next_multiple_of(4), 0);
        offset
    };
    let nodes = append(&[1, 0, 0, 0, 1, 0, 0, 0]);
    let regions = append(&[1, 0, 0, 0, 0, 0, 0, 0]);
    let masks = append(&[255; 8]);
    let rows = append(&[7, 3, 5, 7, 7]);
    let memberships = append(&1_u16.to_le_bytes());
    let runs = append(
        &[
            u32::try_from(decoded.manifest.batches[0].index_count).unwrap(),
            0,
            1,
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>(),
    );
    decoded.manifest.visibility = Some(format::Visibility {
        min: [0.0; 3],
        max: [4.0; 3],
        grid_size: 1.0,
        cluster_count: 3,
        row_bytes: 1,
        row_count: 5,
        sky_cluster: 3,
        sun_cluster: 4,
        nodes,
        node_count: 1,
        regions,
        region_count: 1,
        masks,
        mask_count: 1,
        rows,
        memberships,
        membership_count: 1,
    });
    decoded.manifest.batches[0].visibility_runs = Some([runs, 1]);
    let validates = |decoded: &Decoded| {
        validate_map_scene(
            &container(
                &decoded.manifest,
                decoded.binary.clone(),
                MAP_SCENE_MAX_BYTES,
            )
            .unwrap(),
        )
        .is_ok()
    };
    assert!(validates(&decoded));
    for (offset, damaged) in [
        (nodes, 0),
        (regions + 5, 1),
        (memberships, 3),
        (runs + 4, 1),
    ] {
        let original = std::mem::replace(&mut decoded.binary[offset], damaged);
        assert!(
            !validates(&decoded),
            "accepted corrupted visibility byte at {offset}"
        );
        decoded.binary[offset] = original;
    }
    decoded.manifest.sky.as_mut().unwrap().batches[0].visibility_runs = Some([runs, 1]);
    assert!(!validates(&decoded));
}

fn lightmap(manifest: &mut Manifest) -> &mut Lightmap<usize> {
    manifest.lighting.lightmap.as_mut().expect("lightmap")
}

/// The layers of the golden scene's height blend.
fn layers(manifest: &mut Manifest) -> &mut Vec<HeightLayer<usize>> {
    match &mut manifest.materials[2].blend {
        Some(Blend::Height { layers, .. }) => layers,
        other => panic!("a height blend: {other:?}"),
    }
}

fn water_of(manifest: &mut Manifest) -> &mut Water<usize> {
    manifest.materials[5].water.as_mut().expect("water")
}

fn animation_of(manifest: &mut Manifest) -> &mut Animation {
    manifest.materials[6].animation.as_mut().expect("animation")
}

fn backdrop(manifest: &mut Manifest) -> &mut format::Backdrop {
    manifest.backdrop.as_mut().expect("backdrop")
}

/// Every transform of `matrices` must see `source` and `read` a whole number of
/// repeats apart.
fn assert_same_texels(source: &[[f32; 2]], read: &[[f32; 2]], matrices: &[[f32; 4]]) {
    for (source, read) in source.iter().zip(read) {
        let moved = [source[0] - read[0], source[1] - read[1]];
        for [a, b, c, d] in matrices {
            for shift in [a * moved[0] + b * moved[1], c * moved[0] + d * moved[1]] {
                assert!(
                    (shift - shift.round()).abs() < 2.0e-3,
                    "{source:?} {read:?} {shift}"
                );
            }
        }
    }
}

#[test]
fn moves_pieces_only_by_shifts_that_every_blend_transform_hides() {
    let far = [[4001.25, -803.5], [4002.25, -803.5], [4001.25, -802.5]];
    let written = |layer2_uv| {
        let blended = SurfaceMaterial {
            color_texture: Some("fixture/grate.vtex".to_owned()),
            blend: Some(Box::new(Blend::Mask {
                layer2: "fixture/grate.vtex".to_owned(),
                layer1_uv: IDENTITY,
                layer2_uv,
                tint1: [1.0; 3],
                tint2: [1.0; 3],
                mask: None,
            })),
            ..surface()
        };
        let mut one = batch("a", blended, vec![[0.0; 3]; 3], vec![[0, 1, 2]]);
        one.uvs = far.to_vec();
        let scene = encoded(vec![one], &fixture_textures());
        let decoded = Decoded::new(&scene.bytes);
        decoded.uvs(&decoded.manifest.batches[0])
    };
    // A quarter turn with a scale of 1.25: shifts of four repeats are hidden.
    let turned = written([0.0, -1.25, 0.0, 1.25, 0.0, 0.0]);
    assert!(
        turned
            .iter()
            .all(|uv| uv[0].abs() < 8.0 && uv[1].abs() < 8.0)
    );
    assert_same_texels(
        &far,
        &turned,
        &[[1.0, 0.0, 0.0, 1.0], [0.0, -1.25, 1.25, 0.0]],
    );
    // No whole shift hides a turn of 33 degrees.
    let (sin, cos) = 33.0_f32.to_radians().sin_cos();
    let skewed = written([cos, -sin, 0.0, sin, cos, 0.0]);
    for (read, source) in skewed.iter().zip(far) {
        assert!((read[0] - source[0]).abs() < 0.01 && (read[1] - source[1]).abs() < 0.01);
    }
}

#[test]
fn pieces_that_cannot_move_do_not_coarsen_each_other() {
    let (sin, cos) = 33.0_f32.to_radians().sin_cos();
    let blended = SurfaceMaterial {
        color_texture: Some("fixture/grate.vtex".to_owned()),
        blend: Some(Box::new(Blend::Mask {
            layer2: "fixture/grate.vtex".to_owned(),
            layer1_uv: IDENTITY,
            layer2_uv: [cos, -sin, 0.0, sin, cos, 0.0],
            tint1: [1.0; 3],
            tint2: [1.0; 3],
            mask: None,
        })),
        ..surface()
    };
    // Two small pieces thousands of repeats from each other.
    let piece = |u: f32| [[u + 0.25, 0.5], [u + 1.25, 0.5], [u + 0.25, 1.5]];
    let mut one = batch("a", blended, vec![[0.0; 3]; 6], vec![[0, 1, 2], [3, 4, 5]]);
    one.uvs = [piece(500.0), piece(9000.0)].concat();
    let source = one.uvs.clone();
    let scene = encoded(vec![one], &fixture_textures());
    let decoded = Decoded::new(&scene.bytes);
    assert_eq!(decoded.manifest.batches.len(), 2);
    let read = decoded
        .manifest
        .batches
        .iter()
        .flat_map(|batch| decoded.uvs(batch))
        .collect::<Vec<_>>();
    for (read, source) in read.iter().zip(source) {
        assert!(
            (read[0] - source[0]).abs() < 0.001 && (read[1] - source[1]).abs() < 0.001,
            "{read:?} {source:?}"
        );
    }
}

#[test]
fn moves_each_coordinate_set_on_its_own_and_never_an_atlas() {
    let near = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
    let far = near.map(|[u, v]| [u + 300.25, v - 70.0]);
    let decal = SurfaceMaterial {
        color_texture: Some("fixture/grate.vtex".to_owned()),
        blend: Some(Box::new(Blend::Decal {
            texture: "fixture/grate.vtex".to_owned(),
            multiply: false,
        })),
        ..surface()
    };
    let mut one = batch("a", decal, vec![[0.0; 3]; 3], vec![[0, 1, 2]]);
    one.uvs = near.to_vec();
    one.uvs2 = far.to_vec();
    let animated = SurfaceMaterial {
        animation: Some(Animation {
            grid: [2, 2],
            frames: 4,
            frame_seconds: 1.0,
            offset_seconds: 0.0,
        }),
        ..surface()
    };
    let mut atlas = batch("b", animated, vec![[0.0; 3]; 3], vec![[0, 1, 2]]);
    atlas.uvs = far.to_vec();
    let scene = encoded(vec![one, atlas], &fixture_textures());
    let decoded = Decoded::new(&scene.bytes);
    let [one, atlas] = decoded.manifest.batches.as_slice() else {
        panic!("two batches");
    };
    for (read, want) in [
        (decoded.uvs(one), near),
        (decoded.uvs2(one), near.map(|[u, v]| [u + 0.25, v])),
        (decoded.uvs(atlas), far),
    ] {
        for (read, want) in read.iter().zip(want) {
            assert!(
                (read[0] - want[0]).abs() < 0.01 && (read[1] - want[1]).abs() < 0.01,
                "{read:?} {want:?}"
            );
        }
    }
}

#[test]
fn leaves_out_weights_and_paint_of_chunks_that_have_none() {
    // Two chunks; only the last triangle is painted.
    let vertices = 65_538;
    let mut painted = batch("a", surface(), vec![[0.0; 3]; vertices], soup(vertices));
    painted.paint = vec![[0, 0, 0, 255]; vertices];
    painted.colors = vec![[255; 4]; vertices];
    painted.paint[vertices - 1] = [9, 8, 7, 6];
    painted.colors[vertices - 2] = [1, 2, 3, 4];
    let scene = encoded(vec![painted], &Textures::default());
    let decoded = Decoded::new(&scene.bytes);
    let [plain, last] = decoded.manifest.batches.as_slice() else {
        panic!("two chunks");
    };
    assert_eq!((plain.paint, plain.colors), (None, None));
    assert_eq!(decoded.bytes(last.paint, last)[2], [9, 8, 7, 6]);
    assert_eq!(decoded.bytes(last.colors, last)[1], [1, 2, 3, 4]);
}

#[test]
fn searches_the_map_its_addon_and_the_shared_packages_in_order() {
    // An empty version 2 directory.
    let mut vpk = Vec::new();
    for word in [crate::VPK_SIGNATURE, crate::VPK_VERSION_2, 1, 0, 0, 0, 0] {
        vpk.extend_from_slice(&word.to_le_bytes());
    }
    vpk.push(0);
    let root = tempfile::tempdir().expect("temporary install");
    let put = |path: &str| {
        let path = root.path().join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("directories");
        std::fs::write(path, &vpk).expect("package");
    };
    put("game/csgo/pak01_dir.vpk");
    put("game/csgo/maps/de_x.vpk");
    let paths = || {
        let store = crate::Cs2AssetStore::open(root.path()).expect("store");
        let game = std::fs::canonicalize(root.path().join("game")).expect("game");
        store
            .map_scene_sources("DE_X")
            .expect("sources")
            .packages
            .iter()
            .map(|path| {
                path.strip_prefix(&game)
                    .expect("inside the game folder")
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(paths(), ["csgo/maps/de_x.vpk", "csgo/pak01_dir.vpk"]);
    put("game/core/pak01_dir.vpk");
    put("game/csgo_community_addons/de_x/de_x_dir.vpk");
    put("game/csgo_community_addons/de_other/de_other_dir.vpk");
    assert_eq!(
        paths(),
        [
            "csgo/maps/de_x.vpk",
            "csgo_community_addons/de_x/de_x_dir.vpk",
            "csgo/pak01_dir.vpk",
            "core/pak01_dir.vpk",
        ]
    );
    let store = crate::Cs2AssetStore::open(root.path()).expect("store");
    assert!(store.map_scene_sources("de_absent").is_err());
    assert!(store.map_scene_sources("../de_x").is_err());
}

/// [`fixture_textures`] with a solid colour texture of each further name.
fn with_colors(names: &[&'static str]) -> Textures {
    let mut textures = fixture_textures();
    for &name in names {
        textures.colors.insert(
            name,
            VtexMipChain {
                encoding: VtexEncoding::Rgba8,
                mips: vec![solid(4, 4, [9, 9, 9, 255])],
                reflectivity: [0.25, 0.5, 0.125],
            },
        );
    }
    textures
}

/// A one triangle batch of a height blend whose first layer uses the second
/// coordinate set.
fn height_batch() -> MapRenderBatch {
    let blend = Blend::Height {
        new_blending: false,
        color_tint: [1.0; 3],
        model_tint_amount: 1.0,
        layers: vec![
            layer("fixture/ground.vtex", 2, [2.0, 0.0, 0.25, 0.0, 4.0, 0.5]),
            layer("fixture/rock.vtex", 1, IDENTITY),
        ],
        overlay: None,
    };
    let adjust = ColorAdjust {
        contrast: 1.5,
        saturation: 1.0,
        brightness: 1.0,
        tint: [1.0; 3],
        correct_untinted: true,
    };
    let surface = SurfaceMaterial {
        color_texture: Some("fixture/ground.vtex".to_owned()),
        tint: [0.5, 1.0, 1.0],
        blend: Some(Box::new(blend)),
        color_adjust: vec![adjust; 2],
        ..surface()
    };
    let mut one = batch("blend", surface, vec![[0.0; 3]; 3], vec![[0, 1, 2]]);
    one.uvs = vec![[0.0; 2]; 3];
    one.uvs2 = vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
    one.paint = vec![[255, 0, 0, 255]; 3];
    one.colors = vec![[200, 200, 200, 255]; 3];
    one.tints = vec![[188, 188, 188, 255]; 3];
    one
}

#[test]
fn makes_colour_matrices_from_the_layer_textures() {
    let textures = with_colors(&[
        "fixture/ground.vtex",
        "fixture/rock.vtex",
        "fixture/height.vtex",
    ]);
    let scene = encoded(vec![height_batch()], &textures);
    assert_eq!(scene.report.unread_layer_textures, [] as [String; 0]);
    let decoded = Decoded::new(&scene.bytes);
    let material = &decoded.manifest.materials[0];
    let Some(Blend::Height { layers, .. }) = &material.blend else {
        panic!("{material:?}");
    };
    // Contrast pivots on the average colour of the layer's own texture.
    let expected = [
        1.5, 0.0, 0.0, -0.125, 0.0, 1.5, 0.0, -0.25, 0.0, 0.0, 1.5, -0.0625,
    ];
    let correct = layers[0].params.correct.expect("a correction");
    for (actual, expected) in correct.into_iter().zip(expected) {
        assert!((actual - expected).abs() < 1e-6, "{correct:?}");
    }
    assert_eq!(layers[0].params.tinted, correct);
    // The instance colour stays raw.
    assert_eq!(
        decoded.tints(&decoded.manifest.batches[0])[0],
        [188, 188, 188, 255]
    );
}

#[test]
fn a_blend_lacking_a_further_texture_shows_its_first_layer() {
    let textures = with_colors(&["fixture/ground.vtex", "fixture/rock.vtex"]);
    let scene = encoded(vec![height_batch()], &textures);
    assert_eq!(scene.report.unread_layer_textures, ["fixture/height.vtex"]);
    let decoded = Decoded::new(&scene.bytes);
    let material = &decoded.manifest.materials[0];
    assert!(material.blend.is_none());
    assert_eq!(
        (material.uv_scale, material.uv_offset),
        ([2.0, 4.0], [0.25, 0.5])
    );
    let batch = &decoded.manifest.batches[0];
    // The first layer's own coordinate set becomes the base one, and the
    // instance colour is resolved with the material's tint.
    assert_eq!(decoded.uvs(batch)[1], [1.0, 0.0]);
    assert!(batch.uvs2.is_none() && batch.paint.is_none() && batch.colors.is_none());
    let [r, g, b, _] = decoded.tints(batch)[0];
    assert!(r < g && g == b, "{r} {g} {b}");
}

#[test]
fn water_needs_its_waves_but_not_its_debris() {
    let water_batch = || {
        let surface = SurfaceMaterial {
            alpha: AlphaMode::Blend,
            water: Some(Box::new(water())),
            ..surface()
        };
        batch("water", surface, vec![[0.0; 3]; 3], vec![[0, 1, 2]])
    };
    let textures = with_colors(&["fixture/waves.vtex"]);
    let scene = encoded(vec![water_batch()], &textures);
    assert_eq!(scene.report.unread_layer_textures, ["fixture/debris.vtex"]);
    let decoded = Decoded::new(&scene.bytes);
    let material = &decoded.manifest.materials[0];
    let water = material.water.as_ref().expect("water");
    assert_eq!(
        (material.texture, water.waves, water.debris),
        (None, 0, None)
    );

    let mut batches = fixture_batches();
    batches.extend([water_batch()]);
    // Six other triangles are too few to let one go missing.
    let error = finish(
        render(batches),
        DynamicProps::default(),
        &fixture_textures(),
        "test",
        MAP_SCENE_MAX_BYTES,
    )
    .unwrap_err();
    assert!(error.to_string().contains("water (Texture)"), "{error}");
}

#[test]
fn reads_a_single_channel_blend_mask_and_admits_sheets_only_for_atlases() {
    /// Serves a sheet to whoever asks for one, and the mask only as a mask.
    struct Sheets {
        inner: Textures,
        asked: std::sync::Mutex<Vec<(String, u32, bool)>>,
    }
    impl TextureSource for Sheets {
        fn color(&self, name: &str, edge: u32, atlas: bool) -> Result<VtexMipChain> {
            self.asked
                .lock()
                .unwrap()
                .push((name.to_owned(), edge, atlas));
            if name.ends_with("blend_mask.vtex") {
                return Err(SourceAssetError::UnsupportedCompiledTextureFormat(27));
            }
            self.inner.color(name, edge, atlas)
        }
        fn mask(&self, name: &str, edge: u32) -> Result<Vec<VtexMip>> {
            self.asked
                .lock()
                .unwrap()
                .push((name.to_owned(), edge, false));
            self.inner.mask(name, edge)
        }
    }
    let mut inner = with_colors(&["fixture/ground.vtex", "fixture/rock.vtex", "flame"]);
    inner
        .masks
        .insert("fixture/blend_mask.vtex", vec![mip(4, 4, vec![7; 16])]);
    let source = Sheets {
        inner,
        asked: std::sync::Mutex::default(),
    };
    let blended = SurfaceMaterial {
        color_texture: Some("fixture/ground.vtex".to_owned()),
        blend: Some(Box::new(mask_blend())),
        ..surface()
    };
    let animated = SurfaceMaterial {
        color_texture: Some("flame".to_owned()),
        animation: Some(Animation {
            grid: [2, 2],
            frames: 4,
            frame_seconds: 1.0,
            offset_seconds: 0.0,
        }),
        ..surface()
    };
    let triangle =
        |material: &str, surface| batch(material, surface, vec![[0.0; 3]; 3], vec![[0, 1, 2]]);
    let scene = finish(
        render(vec![
            triangle("blend", blended),
            triangle("flame", animated),
        ]),
        DynamicProps::default(),
        &source,
        "test",
        MAP_SCENE_MAX_BYTES,
    )
    .expect("scene");
    assert_eq!(scene.report.unread_layer_textures, [] as [String; 0]);
    let decoded = Decoded::new(&scene.bytes);
    let Some(Blend::Mask {
        mask: Some(mask), ..
    }) = &decoded.manifest.materials[0].blend
    else {
        panic!("{:?}", decoded.manifest.materials[0]);
    };
    assert_eq!(
        decoded.manifest.textures[mask.texture].encoding,
        Encoding::R8
    );
    for expected in [
        ("flame", 1024, true),
        ("fixture/ground.vtex", 1024, false),
        ("fixture/rock.vtex", 1024, false),
        ("fixture/blend_mask.vtex", 256, false),
    ] {
        let asked = source.asked.lock().unwrap();
        let found = asked
            .iter()
            .any(|(name, edge, atlas)| (name.as_str(), *edge, *atlas) == expected);
        assert!(found, "{expected:?} {asked:?}");
    }
}

fn panel(texture: &str) -> SurfaceMaterial {
    SurfaceMaterial {
        color_texture: Some(texture.to_owned()),
        ..surface()
    }
}

/// A map with a 3D skybox of these batches, and a 2D sky of one block a face.
fn with_skies(map: Vec<MapRenderBatch>, sky: Vec<MapRenderBatch>) -> MapRender {
    MapRender {
        sky: Some(Box::new(SkyRender {
            reference: [1.0, 2.0, 3.0],
            camera: SkyCamera {
                origin: [4.0, 5.0, 6.0],
                scale: 16.0,
            },
            effects: SkyEffectsBundle::default(),
            render: MapRender {
                lighting: Lighting {
                    sun_color: [2.0; 3],
                    ..Lighting::default()
                },
                ..render(sky)
            },
        })),
        backdrop: Some(SceneBackdrop {
            shader: None,
            size: 4,
            levels: vec![vec![7; 96]],
            intensity: [1.0; 3],
            yaw: 90.0,
        }),
        ..render(map)
    }
}

#[test]
fn ships_the_skybox_on_its_own_grid_with_shared_textures() {
    let near = quad("a", panel("panel"), 0.0, 0.0);
    let far = quad("a", panel("panel"), 5000.0, 0.0);
    let textures = with_colors(&["panel"]);
    let scene = finish(
        with_skies(vec![near], vec![far]),
        DynamicProps::default(),
        &textures,
        "test",
        MAP_SCENE_MAX_BYTES,
    )
    .expect("scene");
    assert!(scene.report.sky.is_some() && scene.report.backdrop);
    assert_eq!((scene.report.batches, scene.report.textures), (2, 1));
    let decoded = Decoded::new(&scene.bytes);
    let manifest = &decoded.manifest;
    let sky = manifest.sky.as_ref().expect("a sky");
    assert_eq!(sky.reference, [1.0, 2.0, 3.0]);
    assert_eq!(sky.sun_color, [2.0; 3]);
    assert_eq!(manifest.position.origin[0].to_bits(), 0.0_f32.to_bits());
    assert_eq!(sky.position.origin[0].to_bits(), 5000.0_f32.to_bits());
    assert_eq!(sky.batches[0].material, manifest.batches[0].material);
    assert_eq!(manifest.backdrop.as_ref().expect("a backdrop").size, 4);
}

#[test]
fn leaves_out_a_skybox_that_would_have_holes() {
    let near = quad("a", panel("panel"), 0.0, 0.0);
    // Its only texture is not installed.
    let far = quad("b", panel("gone"), 0.0, 0.0);
    let textures = with_colors(&["panel"]);
    let scene = finish(
        with_skies(vec![near], vec![far]),
        DynamicProps::default(),
        &textures,
        "test",
        MAP_SCENE_MAX_BYTES,
    )
    .expect("the map is whole");
    assert!(scene.report.sky.is_none() && scene.report.backdrop);
    let reason = scene
        .report
        .world
        .sky_fallback
        .as_deref()
        .expect("a reason");
    assert!(reason.contains("3D skybox"), "{reason}");
    assert!(Decoded::new(&scene.bytes).manifest.sky.is_none());
    validate_map_scene(&scene.bytes).expect("valid");
}
