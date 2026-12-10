//! Direct in-memory Source 2 map scene representation for the native Rust `wgpu` renderer.
//!
//! Eliminates browser-oriented quantization (`f32 -> u16`), JSON manifest serialization,
//! flat binary container copying, and CRC32 framing: geometry and compressed BC textures
//! flow directly from VPK parsing in `crates/source-assets` into `crates/renderer`.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use super::shading::{Blend, Channel, Lighting};
use crate::{AlphaMode, BatchLight, MapRenderBatch, VtexEncoding, VtexMip, VtexMipChain};

/// GPU texture block/pixel encoding preserved verbatim from Source 2 `.vtex_c` files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Encoding {
    Bc1,
    Bc3,
    Bc7,
    Rgba8,
    R8,
    Bc4,
    Bc5,
    Bc6h,
}

impl Encoding {
    #[must_use]
    pub const fn of_vtex(encoding: VtexEncoding) -> Self {
        match encoding {
            VtexEncoding::Bc1 => Self::Bc1,
            VtexEncoding::Bc3 => Self::Bc3,
            VtexEncoding::Bc5 => Self::Bc5,
            VtexEncoding::Bc7 => Self::Bc7,
            VtexEncoding::Rgba8 => Self::Rgba8,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAlphaMode {
    Opaque,
    Cutout,
    Blend,
    Additive,
    Multiply,
    Mod2x,
}

impl From<AlphaMode> for NativeAlphaMode {
    fn from(mode: AlphaMode) -> Self {
        match mode {
            AlphaMode::Opaque => Self::Opaque,
            AlphaMode::Cutout { .. } => Self::Cutout,
            AlphaMode::Blend => Self::Blend,
            AlphaMode::Additive => Self::Additive,
            AlphaMode::Multiply => Self::Multiply,
            AlphaMode::Mod2x => Self::Mod2x,
        }
    }
}

#[derive(Debug, Clone)]
pub struct NativeMip {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct NativeTexture {
    pub encoding: Encoding,
    pub mips: Vec<NativeMip>,
}

#[derive(Debug, Clone)]
pub struct NativeHeightLayer {
    pub texture: usize,
    pub height: usize,
    pub uv_set: u8,
    pub uv: [f32; 6],
    pub height_scale: f32,
    pub height_zero: f32,
    pub softness: f32,
    pub mask_with_height: f32,
}

#[derive(Debug, Clone)]
pub enum NativeBlend {
    Height {
        new_blending: bool,
        color_tint: [f32; 3],
        model_tint_amount: f32,
        layers: Vec<NativeHeightLayer>,
    },
    Mask {
        layer2: usize,
        layer1_uv: [f32; 6],
        layer2_uv: [f32; 6],
        tint1: [f32; 3],
        tint2: [f32; 3],
        mask_texture: Option<usize>,
        mask_channel: u8,
    },
    Decal {
        texture: usize,
        multiply: bool,
    },
}

#[derive(Debug, Clone)]
pub struct NativeMaterial {
    pub texture: Option<usize>,
    pub tint_mask: Option<usize>,
    pub normal0: Option<(usize, [f32; 6], u8)>,
    pub normal1: Option<usize>,
    /// Baked material ambient occlusion: `(tex_idx, uv_affine, uv_set, channel)` where channel is `0=R, 2=B, 3=A`.
    pub ao0: Option<(usize, [f32; 6], u8, u8)>,
    pub alpha: NativeAlphaMode,
    pub alpha_cutoff: f32,
    pub opacity: f32,
    pub two_sided: bool,
    pub uv_scale: [f32; 2],
    pub uv_offset: [f32; 2],
    pub unlit: bool,
    pub is_water: bool,
    pub metalness: f32,
    pub reflectance: f32,
    pub blend: Option<NativeBlend>,
}

#[derive(Debug, Clone)]
pub struct NativeBatch {
    pub material: usize,
    pub overlay: bool,
    pub order: i32,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub uvs2: Vec<[f32; 2]>,
    pub lightmap_uvs: Vec<[f32; 2]>,
    pub tints: Vec<[u8; 4]>,
    pub vlight: Vec<[u8; 4]>,
    pub paint: Vec<[u8; 4]>,
    pub colors: Vec<[u8; 4]>,
    pub indices: Vec<u32>,
    pub has_lightmap: bool,
    pub has_vertex_light: bool,
}

#[derive(Debug, Clone)]
pub struct NativeDynamicProp {
    pub entity_index: usize,
    pub kind: DynamicPropKind,
    pub name: Option<String>,
    pub pivot_origin: [f32; 3],
    pub initial_angles: [f32; 3],
    pub initially_visible: bool,
    pub batches: Vec<NativeBatch>,
}

#[derive(Debug, Clone)]
pub struct NativeLightmap {
    pub irradiance: usize,
    pub directional: Option<usize>,
    pub shadow: usize,
    pub shadow_mask: [f32; 4],
    pub uv_scale: [f32; 2],
}

#[derive(Debug, Clone, Copy)]
pub struct NativeTonemap {
    pub p: f32,
    pub q: f32,
    pub r: f32,
    pub s: f32,
    pub u: f32,
    pub scale: f32,
    pub white: f32,
    pub gain: f32,
}

#[derive(Debug, Clone)]
pub struct NativeLighting {
    pub sun_direction: [f32; 3],
    pub sun_color: [f32; 3],
    pub sky_color: [f32; 3],
    pub ground_color: [f32; 3],
    pub exposure: f32,
    pub tonemap: NativeTonemap,
    pub lightmap: Option<NativeLightmap>,
}

#[derive(Debug, Clone)]
pub struct NativeSky {
    pub reference: [f32; 3],
    pub camera: SkyCamera,
    pub batches: Vec<NativeBatch>,
}

#[derive(Debug, Clone)]
pub struct NativeBackdrop {
    pub size: u32,
    pub levels: Vec<Vec<u8>>,
    pub intensity: [f32; 3],
    pub shader: Option<[f32; 3]>,
    pub yaw: f32,
}

/// Complete in-memory Source 2 map scene ready for direct GPU upload by `vibe-cs-renderer`.
#[derive(Debug)]
pub struct NativeMapScene {
    pub textures: Vec<NativeTexture>,
    pub materials: Vec<NativeMaterial>,
    pub batches: Vec<NativeBatch>,
    pub dynamic_props: Vec<NativeDynamicProp>,
    pub lighting: NativeLighting,
    pub sky: Option<NativeSky>,
    pub backdrop: Option<NativeBackdrop>,
    pub report: super::MapSceneReport,
}

// ── Shared internal geometry/asset descriptors used by `map_render` & `gather` ──────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DynamicPropKind {
    Breakable,
    RotatingDoor,
}

#[derive(Debug)]
pub(crate) struct DynamicProp<G> {
    pub(crate) identity: DynamicPropIdentity,
    pub(crate) geometry: G,
}

#[derive(Debug)]
pub(crate) struct DynamicPropIdentity {
    pub(crate) entity_index: usize,
    #[allow(dead_code)]
    pub(crate) hammer_unique_id: Option<String>,
    pub(crate) kind: DynamicPropKind,
    #[allow(dead_code)]
    pub(crate) classname: String,
    pub(crate) name: Option<String>,
    #[allow(dead_code)]
    pub(crate) model: Option<String>,
    pub(crate) pivot_origin: [f32; 3],
    pub(crate) initial_angles: [f32; 3],
    pub(crate) initially_visible: bool,
    #[allow(dead_code)]
    pub(crate) health: Option<f64>,
    #[allow(dead_code)]
    pub(crate) spawnflags: Option<u32>,
    #[allow(dead_code)]
    pub(crate) distance: Option<f64>,
}

/// `sky position = (camera position - reference) / scale + origin`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SkyCamera {
    pub origin: [f32; 3],
    pub scale: f32,
}

#[derive(Debug, PartialEq)]
pub(crate) struct LightmapImage {
    pub(crate) encoding: Encoding,
    pub(crate) level: VtexMip,
}

#[derive(Debug, PartialEq)]
pub(crate) struct SceneBackdrop {
    pub(crate) size: u32,
    pub(crate) levels: Vec<Vec<u8>>,
    pub(crate) intensity: [f32; 3],
    pub(crate) shader: Option<[f32; 3]>,
    pub(crate) yaw: f32,
}

#[derive(Debug, Default)]
pub(super) struct Textures {
    pub(super) colors: BTreeMap<String, VtexMipChain>,
    pub(super) masks: BTreeMap<String, Vec<VtexMip>>,
    pub(super) volumes: BTreeMap<String, ([u32; 3], Vec<u8>)>,
}

pub(crate) fn bounds<const N: usize>(
    values: impl Iterator<Item = [f32; N]>,
) -> ([f32; N], [f32; N]) {
    values.fold(
        ([f32::INFINITY; N], [f32::NEG_INFINITY; N]),
        |(low, high), value| {
            (
                std::array::from_fn(|i| low[i].min(value[i])),
                std::array::from_fn(|i| high[i].max(value[i])),
            )
        },
    )
}

pub(super) struct NativeInput {
    pub(super) batches: Vec<MapRenderBatch>,
    pub(super) dynamic_props: Vec<DynamicProp<Vec<MapRenderBatch>>>,
    pub(super) lighting: Lighting<LightmapImage, Vec<u8>>,
    pub(super) sky: Option<NativeSkyInput>,
    pub(super) backdrop: Option<SceneBackdrop>,
    pub(super) report: super::MapSceneReport,
}

pub(super) struct NativeSkyInput {
    pub(super) reference: [f32; 3],
    pub(super) camera: SkyCamera,
    pub(super) batches: Vec<MapRenderBatch>,
}

struct SceneBuilder {
    source: Textures,
    textures: Vec<NativeTexture>,
    color_indices: HashMap<String, usize>,
    mask_indices: HashMap<String, usize>,
    materials: Vec<NativeMaterial>,
}

impl SceneBuilder {
    fn new(source: Textures) -> Self {
        Self {
            source,
            textures: Vec::new(),
            color_indices: HashMap::new(),
            mask_indices: HashMap::new(),
            materials: Vec::new(),
        }
    }

    fn take_color(&mut self, name: &str) -> Option<usize> {
        if let Some(&idx) = self.color_indices.get(name) {
            return Some(idx);
        }
        let chain = self.source.colors.remove(name)?;
        let idx = self.textures.len();
        self.textures.push(NativeTexture {
            encoding: Encoding::of_vtex(chain.encoding),
            mips: chain
                .mips
                .into_iter()
                .map(|m| NativeMip {
                    width: m.width,
                    height: m.height,
                    data: m.data,
                })
                .collect(),
        });
        self.color_indices.insert(name.to_owned(), idx);
        Some(idx)
    }

    fn take_mask(&mut self, name: &str) -> Option<usize> {
        if let Some(&idx) = self.mask_indices.get(name) {
            return Some(idx);
        }
        let mips = self.source.masks.remove(name)?;
        let idx = self.textures.len();
        self.textures.push(NativeTexture {
            encoding: Encoding::R8,
            mips: mips
                .into_iter()
                .map(|m| NativeMip {
                    width: m.width,
                    height: m.height,
                    data: m.data,
                })
                .collect(),
        });
        self.mask_indices.insert(name.to_owned(), idx);
        Some(idx)
    }

    fn take_color_or_mask(&mut self, name: &str) -> Option<usize> {
        self.take_color(name).or_else(|| self.take_mask(name))
    }

    fn push_lightmap_image(&mut self, img: LightmapImage) -> usize {
        let idx = self.textures.len();
        self.textures.push(NativeTexture {
            encoding: img.encoding,
            mips: vec![NativeMip {
                width: img.level.width,
                height: img.level.height,
                data: img.level.data,
            }],
        });
        idx
    }

    fn convert_batch(&mut self, batch: MapRenderBatch, lm_scale: [f32; 2]) -> NativeBatch {
        let surface = &batch.surface;
        let base_tex = surface
            .color_texture
            .as_deref()
            .and_then(|n| self.take_color(n));
        let tint_mask = surface.tint_mask.as_deref().and_then(|n| self.take_mask(n));

        let normal0 = surface.surface_layers.first().and_then(|layer| {
            let tex = layer.normal_roughness.as_deref()?;
            let idx = self.take_color(tex)?;
            Some((idx, layer.normal_uv, layer.normal_uv_set))
        });
        let normal1 = surface.surface_layers.get(1).and_then(|layer| {
            let tex = layer.normal_roughness.as_deref()?;
            self.take_color(tex)
        });
        let ao0 = surface.surface_layers.first().and_then(|layer| {
            let tex = layer.occlusion.as_deref()?;
            let idx = self.take_color_or_mask(tex)?;
            let channel = match layer.occlusion_channel {
                super::shading::OcclusionChannel::R => 0,
                super::shading::OcclusionChannel::B => 2,
                super::shading::OcclusionChannel::A => 3,
            };
            Some((idx, layer.occlusion_uv, layer.occlusion_uv_set, channel))
        });

        let blend = surface.blend.as_deref().and_then(|b| match b {
            Blend::Height {
                new_blending,
                color_tint,
                model_tint_amount,
                layers,
                ..
            } => {
                let mut out_layers = Vec::with_capacity(layers.len());
                for layer in layers {
                    let tex = self.take_color(&layer.texture)?;
                    let height = self.take_color_or_mask(&layer.height)?;
                    out_layers.push(NativeHeightLayer {
                        texture: tex,
                        height,
                        uv_set: layer.params.uv_set,
                        uv: layer.params.uv,
                        height_scale: layer.params.height_scale,
                        height_zero: layer.params.height_zero,
                        softness: layer.params.softness,
                        mask_with_height: layer.params.mask_with_height,
                    });
                }
                Some(NativeBlend::Height {
                    new_blending: *new_blending,
                    color_tint: *color_tint,
                    model_tint_amount: *model_tint_amount,
                    layers: out_layers,
                })
            }
            Blend::Mask {
                layer2,
                layer1_uv,
                layer2_uv,
                tint1,
                tint2,
                mask,
            } => {
                let l2 = self.take_color(layer2)?;
                let (mask_texture, mask_channel) = match mask {
                    Some(m) => (
                        self.take_color_or_mask(&m.texture),
                        match m.params.channel {
                            Channel::R => 0,
                            Channel::G => 1,
                            Channel::A => 3,
                        },
                    ),
                    None => (None, 0),
                };
                Some(NativeBlend::Mask {
                    layer2: l2,
                    layer1_uv: *layer1_uv,
                    layer2_uv: *layer2_uv,
                    tint1: *tint1,
                    tint2: *tint2,
                    mask_texture,
                    mask_channel,
                })
            }
            Blend::Decal { texture, multiply } => Some(NativeBlend::Decal {
                texture: self.take_color(texture)?,
                multiply: *multiply,
            }),
        });

        let alpha_cutoff = match surface.alpha {
            AlphaMode::Cutout { reference } => reference,
            _ => 0.5,
        };
        let mat_idx = self.materials.len();
        self.materials.push(NativeMaterial {
            texture: base_tex,
            tint_mask,
            normal0,
            normal1,
            ao0,
            alpha: surface.alpha.into(),
            alpha_cutoff,
            opacity: surface.opacity,
            two_sided: surface.two_sided,
            uv_scale: surface.uv_scale,
            uv_offset: surface.uv_offset,
            unlit: surface.unlit,
            is_water: surface.water.is_some(),
            metalness: batch.response.metalness,
            reflectance: batch.response.reflectance.unwrap_or(0.04),
            blend,
        });

        let (lightmap_uvs, vlight, has_lightmap, has_vertex_light) = match batch.light {
            BatchLight::Lightmap { coordinates, light } => {
                let uvs = coordinates
                    .into_iter()
                    .map(|[u, v]| {
                        [
                            (f32::from(u) / 65_535.0) * lm_scale[0],
                            (f32::from(v) / 65_535.0) * lm_scale[1],
                        ]
                    })
                    .collect();
                let has_vl = !light.is_empty();
                (uvs, light, true, has_vl)
            }
            BatchLight::Vertex(light) => (Vec::new(), light, false, true),
            BatchLight::None => (Vec::new(), Vec::new(), false, false),
        };

        let mut indices = Vec::with_capacity(batch.triangles.len() * 3);
        for [a, b, c] in batch.triangles {
            indices.push(a);
            indices.push(b);
            indices.push(c);
        }

        NativeBatch {
            material: mat_idx,
            overlay: batch.overlay,
            order: batch.overlay_order,
            positions: batch.positions,
            normals: batch.normals,
            uvs: batch.uvs,
            uvs2: batch.uvs2,
            lightmap_uvs,
            tints: batch.tints,
            vlight,
            paint: batch.paint,
            colors: batch.colors,
            indices,
            has_lightmap,
            has_vertex_light,
        }
    }
}

pub(super) fn assemble_native_scene(input: NativeInput, textures: Textures) -> NativeMapScene {
    let mut builder = SceneBuilder::new(textures);

    let (lm_scale, lightmap) = match input.lighting.lightmap {
        Some(lm) => {
            let irr = builder.push_lightmap_image(lm.irradiance);
            let dir = lm.directional.map(|img| builder.push_lightmap_image(img));
            let shadow = builder.push_lightmap_image(lm.shadow);
            (
                lm.uv_scale,
                Some(NativeLightmap {
                    irradiance: irr,
                    directional: dir,
                    shadow,
                    shadow_mask: lm.shadow_mask,
                    uv_scale: lm.uv_scale,
                }),
            )
        }
        None => ([1.0, 1.0], None),
    };

    let batches = input
        .batches
        .into_iter()
        .map(|b| builder.convert_batch(b, lm_scale))
        .collect();

    let dynamic_props = input
        .dynamic_props
        .into_iter()
        .map(|prop| {
            let prop_batches = prop
                .geometry
                .into_iter()
                .map(|b| builder.convert_batch(b, [1.0, 1.0]))
                .collect();
            NativeDynamicProp {
                entity_index: prop.identity.entity_index,
                kind: prop.identity.kind,
                name: prop.identity.name,
                pivot_origin: prop.identity.pivot_origin,
                initial_angles: prop.identity.initial_angles,
                initially_visible: prop.identity.initially_visible,
                batches: prop_batches,
            }
        })
        .collect();

    let sky = input.sky.map(|sky| NativeSky {
        reference: sky.reference,
        camera: sky.camera,
        batches: sky
            .batches
            .into_iter()
            .map(|b| builder.convert_batch(b, [1.0, 1.0]))
            .collect(),
    });

    let backdrop = input.backdrop.map(|bd| NativeBackdrop {
        size: bd.size,
        levels: bd.levels,
        intensity: bd.intensity,
        shader: bd.shader,
        yaw: bd.yaw,
    });

    #[allow(
        clippy::cast_possible_truncation,
        reason = "GPU uniforms store single-precision filmic curve coefficients"
    )]
    let tonemap = {
        let tm = input.lighting.tonemap;
        let shoulder = f64::from(tm.shoulder);
        let lin_str = f64::from(tm.linear_strength);
        let lin_ang = f64::from(tm.linear_angle);
        let toe_str = f64::from(tm.toe_strength);
        let toe_num = f64::from(tm.toe_num);
        let toe_den = f64::from(tm.toe_den);
        let white = f64::from(tm.white).max(0.01);
        let num_a = shoulder * (toe_den - toe_num);
        let num_b = lin_str * (lin_ang * toe_den - toe_num);
        let den_a = toe_den * shoulder;
        let den_b = toe_den * lin_str;
        let den_c = toe_den * toe_den * toe_str;
        let at_white =
            white * (num_a * white + num_b) / (white * (den_a * white + den_b) + den_c).max(1e-9);
        let gain = if at_white.is_finite() && at_white > 1e-6 {
            1.0 / at_white
        } else {
            1.0
        };
        NativeTonemap {
            p: num_a as f32,
            q: num_b as f32,
            r: den_a as f32,
            s: den_b as f32,
            u: den_c as f32,
            scale: tm.scale.max(0.05),
            white: white as f32,
            gain: gain as f32,
        }
    };

    let exposure = input.lighting.exposure.compensation.clamp(0.25, 4.0)
        * (input.lighting.tonemap.scale / 2.8).clamp(0.35, 3.0);

    NativeMapScene {
        textures: builder.textures,
        materials: builder.materials,
        batches,
        dynamic_props,
        lighting: NativeLighting {
            sun_direction: input.lighting.sun_direction,
            sun_color: input.lighting.sun_color,
            sky_color: [0.45, 0.58, 0.78],
            ground_color: [0.22, 0.20, 0.18],
            exposure,
            tonemap,
            lightmap,
        },
        sky,
        backdrop,
        report: input.report,
    }
}
