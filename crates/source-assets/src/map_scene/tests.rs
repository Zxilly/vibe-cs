//! Synthetic scenes built in code: no game bytes are involved.
//!
//! `VIBE_WRITE_FIXTURE=1 cargo test -p vibe-cs-source-assets golden_fixture`
//! rewrites the shared fixture after a deliberate change of the format.
use std::{collections::BTreeMap, path::PathBuf};

use super::{
    backdrop::Backdrop,
    format::{Manifest, container, parse, view},
    geometry::{Batch, PositionGrid},
    material::{Alpha, Transmission},
    texture::{self, Mip},
    *,
};
use crate::{
    AlphaMode, BatchLight, MapRenderBatch, SurfaceMaterial, VtexEncoding, VtexMaskChain,
    VtexMaskEncoding, VtexMip,
    material::{FogMode, Transmissive},
    test_support::{TestEntry, TestLocation, bc4_block, bc6h_block, write_vpk},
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
        self.words(batch.positions, batch.vertex_count * 4)
            .as_chunks::<4>()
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

    pub(super) fn bytes(&self, offset: Option<usize>, batch: &Batch) -> Vec<[u8; 4]> {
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
pub(super) struct Textures {
    pub(super) colors: BTreeMap<&'static str, VtexMipChain>,
    pub(super) masks: BTreeMap<&'static str, VtexMaskChain>,
}

impl TextureSource for Textures {
    fn color(&mut self, name: &str, _: u32, _: bool) -> Result<VtexMipChain> {
        self.colors
            .get(name)
            .cloned()
            .ok_or_else(|| SourceAssetError::EntryNotFound(name.to_owned()))
    }

    fn mask(&mut self, name: &str, _: u32) -> Result<VtexMaskChain> {
        self.masks
            .get(name)
            .cloned()
            .ok_or_else(|| SourceAssetError::EntryNotFound(name.to_owned()))
    }

    fn colour_or_mask(&mut self, name: &str, edge: u32) -> Result<ColourOrMask> {
        match self.color(name, edge, false) {
            Err(_) if self.masks.contains_key(name) => {
                self.mask(name, edge).map(ColourOrMask::Mask)
            }
            colour => colour.map(ColourOrMask::Colour),
        }
    }
}

pub(super) fn surface() -> SurfaceMaterial {
    SurfaceMaterial {
        shader: "test".to_owned(),
        ..SurfaceMaterial::default()
    }
}

/// An untinted batch whose UVs are zero.
pub(super) fn batch(
    material: &str,
    surface: SurfaceMaterial,
    positions: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
) -> MapRenderBatch {
    // Assembly gives every vertex of a lit material its light and normal.
    let (light, normals) = if surface.unlit {
        (BatchLight::None, Vec::new())
    } else {
        (
            BatchLight::Vertex(vec![[128, 128, 128, 255]; positions.len()]),
            vec![[0.0, 0.0, 1.0]; positions.len()],
        )
    };
    MapRenderBatch {
        material: material.to_owned(),
        surface,
        overlay: false,
        overlay_order: 0,
        normals,
        uvs: vec![[0.0; 2]; positions.len()],
        tints: vec![[255; 4]; positions.len()],
        uvs2: Vec::new(),
        paint: Vec::new(),
        colors: Vec::new(),
        light,
        shadows: Vec::new(),
        back_light: Vec::new(),
        positions,
        triangles,
    }
}

/// A sheared orthographic barn light in shadow channel 1, straight down over
/// the origin, and an omni2 box light without baked shadows.
pub(super) fn fixture_lights() -> Vec<Light> {
    let unit = 1.0 / 256.0;
    let sun_like = Light {
        frustum: [
            [unit, 0.0, 0.0, 0.0],
            [0.0, unit, 0.0, 0.0],
            [0.0, 0.0, -unit, 0.5],
            [0.0, 0.0, 0.0, 1.0],
        ],
        bounds: [[0.0; 4]; 3],
        reach: [[-256.0, -256.0, -128.0], [256.0, 256.0, 128.0]],
        position: [0.0, 0.0, 1.0, 0.0],
        color: [2.0, 1.5, 1.0],
        distance_fade: [1.0, 0.0],
        skirt: [10.0, 10.0],
        angle_fade: [1.0, 0.0],
        forward: [0.0, 0.0, -1.0],
        segment: [0.0; 3],
        edge: [0.75, 0.75, 0.25],
        channel: Some(1),
    };
    let omni = Light {
        frustum: [
            [0.005, 0.0, 0.0, -0.64],
            [0.0, 0.005, 0.0, -0.32],
            [0.0, 0.0, 0.0025, 0.38],
            [0.0, 0.0, 0.0, 1.0],
        ],
        bounds: [
            [0.01, 0.0, 0.0, -1.28],
            [0.0, 0.01, 0.0, -0.64],
            [0.0, 0.0, 0.01, -0.48],
        ],
        reach: [[28.0, -36.0, -52.0], [228.0, 164.0, 148.0]],
        position: [128.0, 64.0, 48.0, 1.0],
        color: [500.0, 400.0, 300.0],
        distance_fade: [10.0, -0.05],
        skirt: [0.0; 2],
        angle_fade: [1.0, 0.0],
        forward: [1.0, 0.0, 0.0],
        segment: [0.0, 8.0, 0.0],
        edge: [1.0, 1.0, 0.0],
        channel: None,
    };
    vec![sun_like, omni]
}

pub(super) fn render(batches: Vec<MapRenderBatch>) -> MapRender {
    MapRender {
        batches,
        ..MapRender::default()
    }
}

pub(super) fn encoded(batches: Vec<MapRenderBatch>, textures: &mut Textures) -> MapScene {
    finish(render(batches), textures, "test", MAP_SCENE_MAX_BYTES).expect("scene")
}

pub(super) fn mip(width: u32, height: u32, data: Vec<u8>) -> VtexMip {
    VtexMip {
        width,
        height,
        data,
    }
}

/// A mask decoded to one byte per texel.
pub(super) fn r8(mips: Vec<VtexMip>) -> VtexMaskChain {
    VtexMaskChain {
        encoding: VtexMaskEncoding::R8,
        mips,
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

pub(super) fn fixture_textures() -> Textures {
    Textures {
        colors: [(
            "fixture/grate.vtex",
            VtexMipChain {
                encoding: VtexEncoding::Rgba8,
                mips: vec![checker(4), checker(2)],
                first_level: 0,
                reflectivity: [0.0; 3],
            },
        )]
        .into(),
        // Rows of two texels and a single texel: neither is a multiple of four.
        masks: [(
            "fixture/grate_mask.vtex",
            r8(vec![
                mip(2, 2, vec![255, 0, 128, 255]),
                mip(1, 1, vec![160]),
            ]),
        )]
        .into(),
    }
}

/// A floor, a tinted see-through panel standing on its far edge and a red decal
/// lying on the floor, in Source coordinates.
pub(super) fn fixture_batches() -> Vec<MapRenderBatch> {
    let grate = SurfaceMaterial {
        color_texture: Some("fixture/grate.vtex".to_owned()),
        tint_mask: Some("fixture/grate_mask.vtex".to_owned()),
        alpha: AlphaMode::Cutout { reference: 0.5 },
        two_sided: true,
        keep_back_normals: true,
        // Its own colour lets light through, darkened.
        transmissive: Some(Transmissive {
            texture: Some("fixture/grate.vtex".to_owned()),
            corrected: true,
            adjust: Some([0.5, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0]),
        }),
        uv: [2.0, 0.0, 0.25, 0.0, 1.0, 0.0],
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
    // The probes' light off its back.
    panel.back_light = vec![[40, 50, 60, 0]; 5];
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
pub(super) fn solid(width: u32, height: u32, texel: [u8; 4]) -> VtexMip {
    mip(width, height, texel.repeat((width * height) as usize))
}

const QUAD: [[u32; 3]; 2] = [[0, 1, 2], [0, 2, 3]];
const CORNER_UVS: [[f32; 2]; 4] = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];

/// A square of side 64 on the floor, its first corner at `x`, `y`.
pub(super) fn quad(material: &str, surface: SurfaceMaterial, x: f32, y: f32) -> MapRenderBatch {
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

pub(super) const IDENTITY: [f32; 6] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
const SAME_COLOR: [f32; 12] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];

pub(super) fn layer(texture: &str, uv_set: u8, uv: [f32; 6]) -> HeightLayer<String> {
    HeightLayer {
        texture: texture.to_owned(),
        height: "fixture/height.vtex".to_owned(),
        params: LayerParams {
            uv_set,
            uv,
            correct: None,
            tinted: SAME_COLOR,
            tint_mask: [1.0, 1.0],
            model_tint: true,
            vertex_color_mode: 0,
            height_scale: 1.0,
            height_zero: 0.5,
            height_lod_bias: 0,
            softness: 0.0625,
            mask_with_height: 0.0,
            underlying: 1.0,
            color_overlay: 0.0,
            color_replace: 1.0,
            normal_replace: 1.0,
            facing: None,
            effects: None,
        },
    }
}

fn height_blend() -> Blend<String> {
    let mut second = layer("fixture/rock.vtex", 2, [2.0, 0.0, 0.25, 0.0, 2.0, 0.5]);
    second.params.correct = Some([
        1.5, 0.0, 0.0, -0.25, 0.0, 1.5, 0.0, -0.25, 0.0, 0.0, 1.5, -0.25,
    ]);
    second.params.vertex_color_mode = 1;
    second.params.height_lod_bias = 2;
    second.params.effects = Some(SeamEffects {
        border: SeamBorder {
            spread: 0.25,
            softness: 0.125,
            offset: 0.0625,
            tint: [0.5, 0.25, 0.125],
            layer_amount: [1.0, 0.5],
            tint_mask: true,
            mode: BorderMode::Colorize,
        },
        bevel: SeamBevel {
            spread: 0.25,
            softness: 0.125,
            offset: 0.0,
            strength: -0.5,
            curve: 0.25,
            layer_amount: [1.0, 1.0],
        },
    });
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
        softness_at_range: 1.0,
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

pub(super) fn mask_blend() -> Blend<String> {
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

pub(super) fn water() -> Water<String> {
    Water {
        waves: "fixture/waves.vtex".to_owned(),
        debris: Some("fixture/debris.vtex".to_owned()),
        capture: None,
        params: WaterParams {
            depth: 24.0,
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
            specular_normal_multiple: 2.0,
            bloom_boost_strength: 100.0,
            bloom_boost_threshold: 0.75,
            reflection_type: 0,
            simple_sky_reflection: [0.25, 0.5, 0.75],
            environment_brightness: 1.0,
            glossiness: 0.75,
            reflection_distance: 0.5,
        },
    }
}

/// xorshift64, so that reruns use the same values.
pub(super) struct Random(pub(super) u64);

impl Random {
    pub(super) fn within(&mut self, low: f32, high: f32) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        #[allow(clippy::cast_precision_loss, reason = "24 bits")]
        let unit = (self.0 >> 40) as f32 / 16_777_216.0;
        low + (high - low) * unit
    }
}

/// Unshared triangles over `vertices`, so that the encoder keeps their order.
pub(super) fn soup(vertices: usize) -> Vec<[u32; 3]> {
    let vertices = u32::try_from(vertices).expect("test size");
    (0..vertices / 3)
        .map(|t| [t * 3, t * 3 + 1, t * 3 + 2])
        .collect()
}

/// [`fixture_textures`] with a solid colour texture of each further name.
pub(super) fn with_colors(names: &[&'static str]) -> Textures {
    let mut textures = fixture_textures();
    for &name in names {
        textures.colors.insert(
            name,
            VtexMipChain {
                encoding: VtexEncoding::Rgba8,
                mips: vec![solid(4, 4, [9, 9, 9, 255])],
                first_level: 0,
                reflectivity: [0.25, 0.5, 0.125],
            },
        );
    }
    textures
}

/// The floor scene with something of everything the format holds: baked
/// lighting, the three blend kinds, water, an animated scrolling flame, a 3D
/// skybox and a sky cube.
fn golden_scene() -> SceneInput {
    let mut batches = fixture_batches();
    batches[0].light = vertex_light(5);
    // Axes, the lower half of the octahedron and an oblique direction.
    batches[0].normals = vec![
        [-1.0, 0.0, 0.0],
        [-0.8, -0.6, 0.0],
        [-0.6, 0.0, -0.8],
        [-0.48, 0.6, -0.64],
        [0.0, 0.0, -1.0],
    ];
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
    // Its layers tinted apart, by the two channels of its tint mask.
    masked.surface.tint_mask = Some("fixture/layer_tints.vtex".to_owned());
    masked.surface.layer_tint_mask = true;
    masked.tints = vec![[200, 150, 100, 255]; 4];

    let mut decal = quad(
        "fixture/crate.vmat",
        SurfaceMaterial {
            blend: Some(Box::new(Blend::Decal {
                texture: "fixture/overlay.vtex".to_owned(),
                multiply: true,
            })),
            ..textured("fixture/ground.vtex")
        },
        0.0,
        64.0,
    );
    decal.uvs2 = CORNER_UVS.to_vec();
    decal.light = vertex_light(4);
    // Glowing where its mask is, and half faded out, squared.
    decal.surface.self_illum = Some(SelfIllum {
        mask: "fixture/overlay.vtex".to_owned(),
        scale: [4.0, 3.0, 2.0],
        albedo_factor: 0.5,
        scroll: [0.25, 0.0],
    });
    decal.surface.fade_exponent = 2.0;
    decal.tints = vec![[255, 255, 255, 128]; 4];

    let mut pool = quad(
        "fixture/water.vmat",
        SurfaceMaterial {
            alpha: AlphaMode::Blend,
            depth_write: false,
            // Reflects the environment map of a box turned a quarter about Z.
            water: Some(Box::new(Water {
                capture: Some(Capture {
                    cube: 0,
                    origin: [160.0, 96.0, 0.0],
                    rotation: [[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
                    mins: [-64.0, -64.0, -16.0],
                    maxs: [64.0, 64.0, 128.0],
                    normalization: [0.0, 0.0, 0.125, 0.5],
                }),
                params: WaterParams {
                    reflection_type: 1,
                    environment_brightness: 1.5,
                    ..water().params
                },
                ..water()
            })),
            ..surface()
        },
        128.0,
        64.0,
    );
    pool.paint = vec![[0; 4], [255, 0, 0, 0], [255, 0, 255, 0], [0, 0, 255, 0]];
    pool.light = vertex_light(4);

    let flame = quad(
        "fixture/flame.vmat",
        SurfaceMaterial {
            alpha: AlphaMode::Additive,
            // As fog_mode gives every additive effect sheet.
            fog: FogMode::Fade,
            unlit: true,
            color_boost: 2.5,
            depth_write: false,
            depth_test: false,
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
    // csgo_environment: one layer, a quarter turn, coloured by its paint.
    let mut single = layer("fixture/rock.vtex", 1, [0.0, -1.0, 0.5, 1.0, 0.0, 0.0]);
    single.params.tint_mask = [1.5, 0.75];
    let mut environment = quad(
        "fixture/environment.vmat",
        SurfaceMaterial {
            blend: Some(Box::new(Blend::Height {
                new_blending: false,
                color_tint: [0.75, 0.75, 1.0],
                model_tint_amount: 1.0,
                softness_at_range: 1.0,
                layers: vec![single],
                overlay: None,
            })),
            ..textured("fixture/rock.vtex")
        },
        256.0,
        64.0,
    );
    environment.tints = vec![[255, 128, 64, 255]; 4];
    environment.colors = vec![[255; 4], [128, 255, 128, 255], [255; 4], [255; 4]];
    environment.light = vertex_light(4);
    environment.shadows = vec![[0; 4], [255, 0, 0, 0], [0, 255, 0, 0], [0, 0, 128, 255]];

    // A layer projected along the world axes, drawn without its blend, seen
    // through as a pane is.
    let mut projected = quad(
        "fixture/projected.vmat",
        SurfaceMaterial {
            alpha: AlphaMode::Blend,
            fog: FogMode::Glass,
            depth_write: false,
            uv_set: 0,
            uv: [0.5, 0.0, 0.0, 0.0, 0.5, 0.0],
            // A static overlay's colour adjustment: brighter and warmer.
            texture_adjust: Some([
                1.25, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.75, 0.0625,
            ]),
            ..textured("fixture/rock.vtex")
        },
        320.0,
        64.0,
    );
    projected.light = vertex_light(4);
    batches.extend([blended, masked, decal, pool, flame, environment, projected]);

    let mut horizon = quad("fixture/floor.vmat", surface(), -512.0, 512.0);
    horizon.light = vertex_light(4);

    SceneInput {
        batches,
        lighting: Lighting {
            sun_direction: [-0.36, 0.48, 0.8],
            sun_color: [3.0, 2.25, 1.375],
            lightmap: Some(Lightmap {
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
                // The sun's shadows, then the barn light's.
                shadow: LightmapImage {
                    encoding: Encoding::Bc5,
                    level: mip(
                        8,
                        8,
                        [(0, 255), (255, 0), (0, 128), (128, 64)]
                            .into_iter()
                            .flat_map(|(sun, barn)| [bc4_block(sun), bc4_block(barn)].concat())
                            .collect(),
                    ),
                },
                sun_channel: Some(0),
                uv_scale: [1.25, 1.25],
            }),
            lights: fixture_lights(),
        },
        post: Post {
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
            // Stored the wrong way round, as on one shipped map.
            exposure: Some(Exposure {
                min: 1.0,
                max: 0.85,
                compensation: 2.0,
            }),
            bloom: Some(Bloom {
                strengths: [0.25, 0.125, 0.0],
                threshold: 1.0,
                threshold_width: 1.5,
                blur_tints: [[0.2; 3], [0.2; 3], [0.2, 0.15, 0.1], [0.2; 3], [0.25; 3]],
            }),
            vignette: Some(Vignette {
                center: [0.25, 0.0],
                radius: 0.5,
                feather: 1.0,
                exponent: 2.0,
                scale: 0.5,
                tint: [1.0, 0.5, 0.25],
            }),
            // Two a side: red, green and blue each pulled a little toward the middle.
            color_correction: Some(ColorLut {
                size: 2,
                texels: (0..8_u8)
                    .flat_map(|index| {
                        let [r, g, b] =
                            [1, 2, 4].map(|bit| if index & bit == 0 { 16 } else { 240 });
                        [r, g, b, 255]
                    })
                    .collect(),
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
            gradient: Some(GradientFog {
                start: 100.0,
                end: 2000.0,
                exponent: 1.0,
                height_start: 0.0,
                height_end: 0.0,
                height_exponent: 0.0,
                color: [0.25, 0.5, 0.75],
                opacity: 0.5,
            }),
            batches: vec![horizon],
        }),
        backdrop: Some(SceneBackdrop {
            cube: SceneCube {
                name: "sky/golden.vtex".to_owned(),
                encoding: Encoding::Bc6h,
                source_size: 32,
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
            },
            intensity: [1.0, 0.875, 0.75],
            yaw: 146.25,
        }),
        fog: SceneFog {
            gradient: Some(GradientFog {
                start: 64.0,
                end: 4096.0,
                exponent: 1.5,
                height_start: -128.0,
                height_end: 512.0,
                height_exponent: 2.0,
                color: [0.5, 0.625, 0.75],
                opacity: 0.75,
            }),
            // From a cube of its own, as an `env_cubemap_fog` naming a texture.
            cubemap: Some(SceneCubemapFog {
                shape: CubemapFogShape {
                    start: 256.0,
                    end: 8192.0,
                    exponent: 2.0,
                    height_start: 1024.0,
                    height_end: -256.0,
                    height_exponent: 1.0,
                    lod_bias: 0.5,
                    opacity: 0.875,
                    brightness: 1.5,
                    yaw: 90.0,
                },
                cube: SceneCube {
                    name: "sky/golden_fog.vtex".to_owned(),
                    encoding: Encoding::Bc1,
                    source_size: 4,
                    size: 4,
                    levels: vec![[0x1f_u8, 0x00, 0xe0, 0x07, 0, 0, 0, 0].repeat(6)],
                },
            }),
        },
        // One cube of an environment map array, its faces of one colour each.
        captures: vec![SceneCube {
            name: "fixture/env_cubemap_array.vtex#3".to_owned(),
            encoding: Encoding::Bc6h,
            source_size: 16,
            size: 4,
            levels: vec![
                [400_u16, 300, 400, 300, 400, 300]
                    .into_iter()
                    .flat_map(|value| bc6h_block([value, value, 460]))
                    .collect(),
            ],
        }],
    }
}

/// The textures the golden scene names.
fn golden_textures() -> texture::Textures {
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
                first_level: 0,
                reflectivity: [0.0; 3],
            },
        );
    }
    let mut masks = fixture
        .masks
        .into_iter()
        .map(|(name, mips)| (name.to_owned(), mips))
        .collect::<BTreeMap<_, _>>();
    // Masks as their blocks: one channel, and two.
    masks.insert(
        "fixture/blend_mask.vtex".to_owned(),
        VtexMaskChain {
            encoding: VtexMaskEncoding::Bc4,
            mips: vec![mip(4, 4, bc4_block(96).to_vec())],
        },
    );
    masks.insert(
        "fixture/layer_tints.vtex".to_owned(),
        VtexMaskChain {
            encoding: VtexMaskEncoding::Bc5,
            mips: vec![mip(4, 4, [bc4_block(255), bc4_block(64)].concat())],
        },
    );
    texture::Textures { colors, masks }
}

fn golden_bytes() -> Vec<u8> {
    encode(golden_scene(), golden_textures(), MAP_SCENE_MAX_BYTES)
        .expect("golden scene")
        .0
}

#[test]
fn reproduces_the_golden_fixture() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/map_scene.vmsc");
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
    // Ground, height, rock, overlay, layer tints, blend mask, waves, debris,
    // flame, then the two lightmap textures.
    assert_eq!(encodings.len(), 13);
    assert_eq!(encodings[6..8], [(Encoding::Bc5, 1), (Encoding::Bc4, 1)]);
    assert_eq!(encodings[11..], [(Encoding::Bc6h, 1), (Encoding::Bc5, 1)]);
    let [
        grate,
        plain,
        _,
        masked,
        decal,
        pool,
        flame,
        single,
        projected,
    ] = manifest.materials.as_slice()
    else {
        panic!("materials: {:?}", manifest.materials);
    };
    assert_eq!((masked.tint_mask, masked.tint_mask_layers), (Some(6), true));
    assert_eq!(decal.self_illum.as_ref().map(|illum| illum.mask), Some(5));
    assert!(!pool.depth_write && pool.depth_test);
    assert_eq!(
        (flame.color_boost, flame.depth_write, flame.depth_test),
        (2.5, false, false)
    );
    assert!(projected.color_adjust.is_some() && grate.depth_write);
    assert_eq!(
        (grate.texture, grate.tint_mask, grate.alpha),
        (Some(0), Some(1), Alpha::Cutout)
    );
    assert_eq!((plain.texture, plain.tint_mask), (None, None));
    assert!(flame.unlit && flame.animation.is_some());
    assert!(matches!(&single.blend, Some(Blend::Height { layers, .. }) if layers.len() == 1));
    assert!(projected.projected && projected.blend.is_none());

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
        (3, "101001"),
        (4, "110001"),
        (5, "001001"),
        (6, "000000"),
        // A single height layer: no paint, its colours as stored.
        (7, "100101"),
        (8, "000001"),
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
    // Faded by half, squared.
    assert_eq!(decoded.tints(&manifest.batches[5])[0], [255, 255, 255, 64]);
    // Lightmap coordinates are the file's own, two u16 per vertex.
    let floor = &manifest.batches[1];
    assert_eq!(
        decoded.words(floor.lightmap_uvs.expect("lightmapped"), 8),
        [0, 0, 52_428, 0, 52_428, 52_428, 0, 52_428]
    );
    let lightmap = manifest.lighting.lightmap.as_ref().expect("lightmap");
    assert_eq!(
        (lightmap.irradiance, lightmap.shadow, lightmap.sun_channel),
        (11, 12, Some(0))
    );
    assert_eq!(manifest.lighting.lights, fixture_lights());
    // Only the probe-lit environment batch carries shadows.
    let environment = &manifest.batches[8];
    assert_eq!(
        manifest
            .batches
            .iter()
            .map(|batch| batch.shadows.is_some())
            .collect::<Vec<_>>(),
        (0..10).map(|index| index == 8).collect::<Vec<_>>()
    );
    assert_eq!(
        decoded.bytes(environment.shadows, environment)[3],
        [0, 0, 128, 255]
    );
    // The colour correction table is a view of its own, not a texture.
    let lut = manifest.post.color_correction.expect("colour correction");
    assert_eq!(lut.size, 2);
    assert_eq!(decoded.view(lut.offset, 32)[28..], [240, 240, 240, 255]);
    assert!(manifest.post.bloom.is_some());
    assert_eq!(
        manifest.post.exposure.map(|exposure| exposure.max),
        Some(0.85)
    );
    assert_eq!(
        manifest.post.vignette.map(|vignette| vignette.scale),
        Some(0.5)
    );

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
    let cube = &manifest.cubes[backdrop.cube];
    let lengths = cube.mips.iter().map(|mip| mip.length).collect::<Vec<_>>();
    assert_eq!(
        (cube.source_size, cube.size, lengths),
        (32, 8, vec![384, 96])
    );
    let fog = manifest.fog.cubemap.as_ref().expect("cubemap fog");
    let cube = &manifest.cubes[fog.cube];
    assert_eq!((cube.encoding, cube.mips[0].length), (Encoding::Bc1, 48));
    assert!(manifest.fog.gradient.is_some() && sky.gradient.is_some());
}

#[test]
fn fails_an_artifact_over_the_limit() {
    let size = encoded(fixture_batches(), &mut fixture_textures())
        .bytes
        .len();
    let limited = |limit| {
        finish(
            render(fixture_batches()),
            &mut fixture_textures(),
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
        changed(4, 1),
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
        |m| m.materials[0].texture = Some(99),
        |m| m.materials[0].texture = Some(1),
        |m| m.materials[0].tint_mask = Some(0),
        |m| m.batches[0].vertex_count = 4,
        |m| m.batches[0].index_count = 8,
        |m| m.batches[0].positions = 2,
        |m| m.textures[0].mips[0].offset = 1 << 30,
        // A level must hold exactly the bytes of its size and encoding.
        |m| m.textures[0].mips[0].length += 4,
        |m| m.textures[0].mips[0].width *= 2,
        |m| m.textures[0].mips[0].height = 0,
        |m| m.position.step[1] = 0.0,
        |m| m.position.step[2] = -1.0,
        |m| m.sky.as_mut().expect("sky").position.step[0] = 0.0,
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
        // Neither the irradiance nor a two-channel shadow is a colour.
        |m| m.materials[0].texture = Some(11),
        |m| m.materials[0].texture = Some(12),
        // Shadows are BC4, BC5 or BC7, the sun's in a channel they hold.
        |m| m.textures[12].encoding = Encoding::R8,
        |m| lightmap(m).sun_channel = Some(2),
        // Lights.
        |m| m.lighting.lights[0].color[1] = -1.0,
        |m| m.lighting.lights[1].channel = Some(4),
        |m| m.lighting.lights[1].position[3] = -1.0,
        // Shadows only beside probe light.
        |m| m.batches[1].shadows = m.batches[8].shadows,
        |m| m.batches[7].shadows = m.batches[8].shadows,
        |m| m.lighting.lightmap = None,
        // Light off the back only on a batch lit by the probes whose material
        // lets it through or turns its back faces' normals; transmission in a
        // colour texture, adjusted only with one.
        |m| m.batches[1].back_light = m.batches[0].back_light,
        |m| m.batches[8].back_light = m.batches[0].back_light,
        |m| m.materials[0].transmissive = None,
        |m| grate_light(m).texture = Some(11),
        |m| grate_light(m).texture = None,
        // Post processing.
        |m| post_of(m).0.threshold_width = 0.0,
        |m| post_of(m).0.strengths = [Bloom::MIN_STRENGTH / 2.0, 0.0, 0.0],
        |m| post_of(m).1.size = 1,
        |m| post_of(m).1.size = 65,
        |m| post_of(m).1.size = 64,
        |m| post_of(m).1.offset = 1 << 30,
        |m| post_of(m).1.offset += 2,
        |m| exposure_of(m).min = 0.0,
        |m| exposure_of(m).compensation = -1.0,
        |m| vignette_of(m).radius = 0.0,
        |m| vignette_of(m).feather = 0.0,
        |m| vignette_of(m).exponent = 0.0,
        |m| vignette_of(m).scale = 1.0,
        // An unlit material takes no light.
        |m| m.materials[0].unlit = true,
        |m| m.batches[0].light = None,
        // A lightmapped batch needs the probe light to stand in for it.
        |m| m.batches[1].light = None,
        |m| m.batches[1].lightmap_uvs = Some(1 << 30),
        |m| m.batches[0].light = Some(1 << 30),
        |m| m.batches[7].light = m.batches[0].light,
        // Blends.
        |m| layers(m)[1].texture = 99,
        |m| layers(m)[0].height = 1,
        |m| layers(m).truncate(1),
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
        // Layer tints need a tint mask, self illumination a colour on a lit
        // surface.
        |m| m.materials[3].tint_mask = None,
        |m| m.materials[4].self_illum.as_mut().expect("glow").mask = 6,
        |m| m.materials[4].unlit = true,
        |m| m.materials[4].self_illum.as_mut().expect("glow").scale[1] = -1.0,
        |m| m.materials[3].self_illum = m.materials[4].self_illum.clone(),
        |m| m.materials[5].color_adjust = m.materials[8].color_adjust,
        |m| m.materials[0].depth_write = false,
        |m| m.materials[6].color_boost = -1.0,
        // Water and animation.
        |m| water_of(m).waves = 1,
        |m| water_of(m).debris = Some(99),
        |m| water_of(m).params.iterations = 0,
        |m| water_of(m).params.iterations = 5,
        |m| water_of(m).params.reflection_type = 3,
        // A flat reflection takes no environment map.
        |m| water_of(m).params.reflection_type = 0,
        |m| capture_of(m).cube = 3,
        |m| capture_of(m).mins[2] = capture_of(m).maxs[2],
        |m| capture_of(m).normalization[0] = f32::NAN,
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
        |m| m.cubes[1].size = 0,
        |m| m.cubes[1].size = 1024,
        |m| m.cubes[1].source_size = 4,
        |m| m.cubes[1].encoding = Encoding::Bc7,
        |m| m.cubes[1].mips.clear(),
        |m| m.cubes[1].mips[0].length -= 16,
        |m| m.cubes[1].mips[1].offset = 1 << 30,
        // Below a single texel there are no further levels.
        |m| {
            m.cubes[1].size = 1;
            m.cubes[1].mips[0].length = 96;
        },
        |m| m.cubes[2].mips[0].length = 96,
        |m| backdrop(m).cube = 3,
        // Fog.
        |m| gradient_of(m).end = gradient_of(m).start,
        |m| gradient_of(m).opacity = 1.5,
        |m| gradient_of(m).exponent = -1.0,
        |m| gradient_of(m).color[1] = f32::NAN,
        |m| {
            m.sky
                .as_mut()
                .expect("sky")
                .gradient
                .as_mut()
                .expect("gradient")
                .start = 1e9;
        },
        |m| cubemap_of(m).cube = 3,
        |m| cubemap_of(m).shape.brightness = -1.0,
        |m| cubemap_of(m).shape.opacity = -0.5,
        |m| cubemap_of(m).shape.lod_bias = f32::INFINITY,
    ];
    for (index, case) in cases.iter().enumerate() {
        assert!(resealed(*case).is_err(), "case {index}");
    }
}

#[test]
fn positions_take_four_words_a_vertex() {
    let bytes = golden_bytes();
    let decoded = Decoded::new(&bytes);
    let fourth = |batch: &Batch| {
        decoded
            .words(batch.positions, batch.vertex_count * 4)
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| word[3])
            .collect::<Vec<_>>()
    };
    // A lit batch's octahedral normals, an unlit one's zero.
    let first = &decoded.manifest.batches[0];
    let normals = fourth(first)
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .map(|byte| i8::from_le_bytes([byte]))
        .collect::<Vec<_>>();
    assert_eq!(normals, [-127, 0, -73, -54, -127, 73, -83, 92, 127, 127]);
    let unlit = decoded
        .manifest
        .batches
        .iter()
        .filter(|batch| decoded.manifest.materials[batch.material].unlit)
        .collect::<Vec<_>>();
    assert!(!unlit.is_empty());
    assert!(
        unlit
            .into_iter()
            .all(|batch| fourth(batch).iter().all(|&word| word == 0))
    );

    // The last whole words of the binary section that hold three words a
    // vertex, but not four.
    let vertices = first.vertex_count;
    let moved = |length: usize| {
        let mut decoded = Decoded::new(&bytes);
        let offset = (decoded.binary.len() - length) / 4 * 4;
        decoded.manifest.batches[0].positions = offset;
        let binary = std::mem::take(&mut decoded.binary);
        let bytes = container(&decoded.manifest, binary, MAP_SCENE_MAX_BYTES).expect("container");
        validate_map_scene(&bytes)
    };
    moved(vertices * 8).expect("four words a vertex fit");
    assert!(moved(vertices * 6).is_err());
}

#[test]
fn sizes_levels_as_the_browser_uploads_them() {
    for (encoding, size, bytes) in [
        (Encoding::R8, [3, 5], 15),
        (Encoding::Rgba8, [3, 5], 60),
        (Encoding::Bc1, [5, 3], 16),
        (Encoding::Bc4, [1, 1], 8),
        (Encoding::Bc3, [8, 4], 32),
        (Encoding::Bc7, [4, 9], 48),
        (Encoding::Bc6h, [2, 2], 16),
    ] {
        assert_eq!(
            encoding.level_bytes(size[0], size[1]),
            Some(bytes),
            "{encoding:?}"
        );
    }
    assert_eq!(Encoding::Rgba8.level_bytes(u32::MAX, u32::MAX), None);
}

/// The golden scene's bloom and colour correction table.
fn post_of(manifest: &mut Manifest) -> (&mut Bloom, &mut post::LutView) {
    let post = &mut manifest.post;
    (
        post.bloom.as_mut().expect("bloom"),
        post.color_correction.as_mut().expect("colour correction"),
    )
}

/// The transmissive colour of the golden scene's grate.
fn grate_light(manifest: &mut Manifest) -> &mut Transmission {
    manifest.materials[0]
        .transmissive
        .as_mut()
        .expect("the grate's")
}

fn exposure_of(manifest: &mut Manifest) -> &mut Exposure {
    manifest.post.exposure.as_mut().expect("exposure")
}

fn vignette_of(manifest: &mut Manifest) -> &mut Vignette {
    manifest.post.vignette.as_mut().expect("vignette")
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

fn capture_of(manifest: &mut Manifest) -> &mut Capture {
    water_of(manifest).capture.as_mut().expect("capture")
}

fn animation_of(manifest: &mut Manifest) -> &mut Animation {
    manifest.materials[6].animation.as_mut().expect("animation")
}

fn backdrop(manifest: &mut Manifest) -> &mut Backdrop {
    manifest.backdrop.as_mut().expect("backdrop")
}

fn gradient_of(manifest: &mut Manifest) -> &mut GradientFog {
    manifest.fog.gradient.as_mut().expect("gradient fog")
}

fn cubemap_of(manifest: &mut Manifest) -> &mut fog::CubemapFog {
    manifest.fog.cubemap.as_mut().expect("cubemap fog")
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

/// The store's package outlives every build: it must not keep the game's
/// files open once one is done.
#[test]
fn holds_the_files_of_the_stores_package_only_for_a_build() {
    let root = tempfile::tempdir().expect("temporary install");
    let content = root.path().join("game/csgo");
    std::fs::create_dir_all(content.join("maps")).expect("directories");
    write_vpk(
        &content.join("pak01_dir.vpk"),
        &[TestEntry::new(
            "a.txt",
            b"",
            b"a",
            TestLocation::External(0),
        )],
    );
    std::fs::write(
        content.join("maps/de_x.vpk"),
        crate::test_support::build_vpk(&[TestEntry::new("b.txt", b"", b"b", TestLocation::Inline)])
            .directory,
    )
    .expect("map");
    let store = crate::Cs2AssetStore::open(root.path()).expect("store");
    let sources = store.map_scene_sources("de_x").expect("sources");
    let opened = Opened::new(&store, &sources).expect("opened");
    assert!(matches!(opened.packages[1], Package::Store(_)));
    let shared = store.package().expect("shared package");

    let held = opened.hold_files();
    assert_eq!(
        opened.search_orders().0[1].read("a.txt").expect("read"),
        b"a"
    );
    assert_eq!(shared.open_files(), 1);
    drop(held);
    assert_eq!(shared.open_files(), 0);
}
