//! Ambient placements from compiled VENTS. Coordinates and angles use Source
//! axes. VPCFs contribute literal spawn bounds, motion and resource names.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{AssetSource, entities::Entity, lighting::basis};
use crate::{
    Kv3Value, Result, VtexEncoding, decode_vtex_mask_chain, decode_vtex_mip_chain,
    vtex::{decode_vtex_linear_chain, read_vtex_level},
};
#[cfg(test)]
use {super::items, crate::SourceAssetError};

type Point = [f32; 3];

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct MapAmbientBundle {
    pub emitters: Vec<MapParticleEmitter>,
    pub ropes: Vec<MapRopeSegment>,
    pub wind: Option<MapWind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MapParticleKind {
    Rain,
    Waterfall,
    Steam,
    DustMotes,
    DustFog,
    PaperDevil,
    Other,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct MapParticleEmitter {
    pub position: Point,
    pub angles: Point,
    pub effect_name: String,
    pub kind: MapParticleKind,
    /// Unscaled bounds in emitter-local Source axes.
    pub bounds: Option<[Point; 2]>,
    pub scale: Point,
    /// sRGB, in 0..=1.
    pub tint: Point,
    pub start_active: bool,
    pub velocity: Option<Point>,
    pub texture: Option<String>,
    pub snapshot: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct MapRopeSegment {
    pub start: Point,
    pub end: Point,
    /// Authored separation multiplier. Zero denotes a taut span.
    pub slack: f32,
    /// Base diameter in Source units.
    pub width: f32,
    /// Per-endpoint horizontal and vertical radius multipliers.
    pub radius_scales: [[f32; 2]; 2],
    /// sRGB, in 0..=1.
    pub color: Point,
    pub node_colors: [Point; 2],
    pub material: Option<String>,
    pub subdivisions: u8,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct MapWind {
    pub direction: Point,
    pub min_speed: f32,
    pub max_speed: f32,
    pub gust_interval: [f32; 2],
    pub gust_speed: [f32; 2],
    pub gust_duration: f32,
}

/// Read the main lump. Call `read_lump` with the sky world's own package and
/// lump path for a separately placed 3D sky.
#[cfg(test)]
fn read(source: &mut impl AssetSource, map: &str) -> Result<MapAmbientBundle> {
    read_lump(source, &format!("maps/{map}/entities/default_ents.vents"))
}

#[cfg(test)]
fn read_lump(source: &mut impl AssetSource, lump: &str) -> Result<MapAmbientBundle> {
    let entities = lump_entities(source, lump)?;
    read_entities(source, &entities)
}

pub(super) fn read_entities(
    source: &mut impl AssetSource,
    entities: &[Entity],
) -> Result<MapAmbientBundle> {
    let mut effects = BTreeMap::new();
    let mut visiting = BTreeSet::new();
    for entity in entities {
        if !matches!(
            entity.class(),
            "info_particle_system" | "path_particle_rope_clientside"
        ) {
            continue;
        }
        load_effect(
            source,
            &entity.path("effect_name"),
            &mut effects,
            &mut visiting,
        )?;
    }
    let mut materials = BTreeSet::new();
    let mut checked_materials = BTreeSet::new();
    for entity in entities
        .iter()
        .filter(|entity| entity.class() == "path_particle_rope_clientside")
    {
        let path = entity.path("ropematerial");
        if !path.is_empty()
            && checked_materials.insert(path.clone())
            && optional_asset(source.compiled(path.trim_end_matches("_c")))?.is_some()
        {
            materials.insert(path);
        }
    }
    let named = named_entities(entities);
    let mut bundle = MapAmbientBundle::default();
    let mut sprites = BTreeMap::new();
    for entity in entities {
        if entity.class() != "info_particle_system" {
            place_other_entity(entity, &named, &effects, &materials, &mut bundle);
            continue;
        }
        let Some(mut emitter) = emitter(entity, &effects) else {
            continue;
        };
        let effect = &effects[&emitter.effect_name];
        let control_points = control_points(entity, &named);
        if let Some(control) = control_points.get(&0)
            && let Some(angles) = control.angles
        {
            emitter.angles = angles;
            emitter.position = control.value;
        }
        if effect.layers.is_empty() {
            bundle.emitters.push(emitter);
            continue;
        }
        let snapshot = emitter
            .snapshot
            .as_deref()
            .map(|path| read_snapshot(source, path))
            .transpose()?
            .flatten();
        let mut masks = BTreeMap::new();
        if emitter.start_active {
            for path in effect
                .layers
                .iter()
                .filter_map(|layer| layer.texture.as_deref())
            {
                if !sprites.contains_key(path) {
                    let compiled = optional_asset(source.compiled(path.trim_end_matches("_c")))?;
                    sprites.insert(path, compiled.as_deref().and_then(sprite_mask));
                }
                if let Some(mask) = sprites[path].clone() {
                    masks.insert(path, mask);
                }
            }
        }
        let playback = ParticlePlayback {
            layers: &effect.layers,
            snapshot,
            masks,
            control_points,
        };
        // VMSC v12/v13 transport this string verbatim. Keep the resource path
        // before the fragment and leave the emitter schema and identity intact.
        let texture = emitter.texture.get_or_insert_with(String::new);
        texture.push_str("#vpcf1=");
        texture.push_str(
            &serde_json::to_string(&playback).map_err(|error| super::invalid(error.to_string()))?,
        );
        bundle.emitters.push(emitter);
    }
    let mut cable_materials = BTreeMap::new();
    for rope in &mut bundle.ropes {
        let Some(path) = &mut rope.material else {
            continue;
        };
        if !cable_materials.contains_key(path) {
            cable_materials.insert(path.clone(), cable_material(source, path)?);
        }
        if let Some(channels) = cable_materials[path] {
            // Like the VPCF fragment above, keep the authored path before the
            // data fragment so this fits the existing VMSC material string.
            path.push_str("#cables=");
            let values = channels.map(|channel| channel.to_string());
            path.push_str(&values.join(","));
        }
    }
    Ok(bundle)
}

fn cable_material(source: &mut impl AssetSource, path: &str) -> Result<Option<[f32; 9]>> {
    let Some(material) = optional_asset(source.data(path.trim_end_matches("_c")))? else {
        return Ok(None);
    };
    if !matches!(
        string(&material, "m_shaderName"),
        Some("cables.vfx" | "cables")
    ) {
        return Ok(None);
    }
    let param = |array_name, name| {
        array(&material, array_name)
            .iter()
            .find(|value| string(value, "m_name") == Some(name))
    };
    let mut load = |key| {
        param("m_textureParams", key)
            .and_then(|value| string(value, "m_pValue"))
            .map(|path| optional_asset(source.compiled(path.trim_end_matches("_c"))))
            .transpose()
            .map(Option::flatten)
    };
    let channels = |chain: crate::VtexMipChain| {
        let data = &chain.mips[0].data;
        [data[0], data[1], data[2], data[3]].map(|byte| f32::from(byte) / 255.0)
    };
    // Subpixel cables use the final VTEX mip. The compiled placeholder
    // material already has constant color, neutral normal and unit AO.
    let color = cable_bc7_mip(load("g_tColor")?)?.unwrap_or([1.0, 1.0, 1.0, 0.0]);
    let normal =
        cable_bc7_mip(load("g_tNormal")?)?.unwrap_or([128.0 / 255.0, 128.0 / 255.0, 0.5, 1.0]);
    let ao = load("g_tAmbientOcclusion")?.map_or(1.0, |bytes| {
        if let Ok(mips) = decode_vtex_mask_chain(&bytes, 1) {
            return f32::from(mips[0].data[0]) / 255.0;
        }
        decode_vtex_linear_chain(&bytes, 1).map_or(1.0, |chain| channels(chain)[0])
    });
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the render material stores f32 parameters"
    )]
    let reflectance = param("m_floatParams", "g_flReflectance")
        .and_then(|value| value.get("m_flValue")?.float().ok())
        .unwrap_or(0.04) as f32;
    Ok(Some([
        color[0],
        color[1],
        color[2],
        color[3],
        normal[0],
        normal[1],
        normal[2],
        reflectance,
        ao,
    ]))
}

fn cable_bc7_mip(bytes: Option<Vec<u8>>) -> Result<Option<[f32; 4]>> {
    let Some(bytes) = bytes else { return Ok(None) };
    let level = read_vtex_level(&bytes, 1)?;
    if level.format != 20 || level.width > 4 || level.height > 4 {
        return Ok(None);
    }
    // Both color and HemiOctAnisoRoughness carry raw BC7 blocks.
    let mut texels = [0_u32; 16];
    texture2ddecoder::decode_bc7(
        &level.data,
        level.width as usize,
        level.height as usize,
        &mut texels,
    )
    .map_err(|error| crate::SourceAssetError::TextureDecompression(error.into()))?;
    let mut sum = [0_u16; 4];
    let count =
        u8::try_from(level.width * level.height).expect("one BC7 block has at most 16 texels");
    for texel in &texels[..usize::from(count)] {
        let [b, g, r, a] = texel.to_le_bytes();
        for (sum, byte) in sum.iter_mut().zip([r, g, b, a]) {
            *sum += u16::from(byte);
        }
    }
    Ok(Some(sum.map(|value| {
        f32::from(value) / (255.0 * f32::from(count))
    })))
}

fn load_effect(
    source: &mut impl AssetSource,
    name: &str,
    effects: &mut BTreeMap<String, Effect>,
    visiting: &mut BTreeSet<String>,
) -> Result<()> {
    if name.is_empty() || effects.contains_key(name) || !visiting.insert(name.to_owned()) {
        return Ok(());
    }
    let mut effect = Effect::default();
    if let Some(data) = optional_asset(source.data(name.trim_end_matches("_c")))? {
        effect = Effect::read(name, &data);
        for child in array(&data, "m_Children") {
            if ["m_bDisableChild", "m_bEndCap"]
                .into_iter()
                .any(|key| flag(child, key))
            {
                continue;
            }
            let Some(path) = string(child, "m_ChildRef") else {
                continue;
            };
            let path = path.replace('\\', "/");
            load_effect(source, &path, effects, visiting)?;
            if let Some(child_effect) = effects.get(&path) {
                effect.layers.extend(child_effect.layers.iter().cloned());
            }
        }
    }
    visiting.remove(name);
    effects.insert(name.to_owned(), effect);
    Ok(())
}

fn optional_asset<T>(value: Result<Option<T>>) -> Result<Option<T>> {
    match value {
        Err(error) if !error.is_package_fault() => Ok(None),
        value => value,
    }
}

#[cfg(test)]
fn lump_entities(source: &mut impl AssetSource, lump: &str) -> Result<Vec<Entity>> {
    let data = source
        .data(lump)?
        .ok_or_else(|| SourceAssetError::EntryNotFound(format!("{lump}_c")))?;
    Ok(items(&data, "m_entityKeyValues")?
        .iter()
        .filter_map(|record| record.get("keyValues3Data")?.get("values")?.object().ok())
        .map(Entity::new)
        .collect())
}

type Range = [f32; 2];
type VectorRange = [Point; 2];
type Color = [f32; 4];

#[derive(Debug, Default)]
struct Effect {
    bounds: Option<VectorRange>,
    tint: Option<Point>,
    velocity: Option<Point>,
    texture: Option<String>,
    material: Option<String>,
    layers: Vec<ParticleLayer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ParticleStyle {
    Rain,
    Ripple,
    Foam,
    Spray,
    Steam,
    Smoke,
    Dust,
    Sand,
    Leaf,
    Spark,
    Insect,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "shape", rename_all = "snake_case")]
enum Spawn {
    Box {
        bounds: VectorRange,
    },
    Sphere {
        radius: Range,
        bias: Point,
        hemisphere: Point,
    },
    Ring {
        radius: Range,
    },
    Snapshot,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ParticleLayer {
    style: ParticleStyle,
    texture: Option<String>,
    spawn: Option<Spawn>,
    offset: Option<VectorRange>,
    local_offset: bool,
    radius: Option<Range>,
    radius_scale: Option<Range>,
    color: Option<[Color; 2]>,
    alpha: Option<Range>,
    life: Option<Range>,
    rate: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    noise: Option<NoiseEmitter>,
    initial: Option<f32>,
    max_particles: Option<f32>,
    velocity: Option<VectorRange>,
    gravity: Option<Point>,
    drag: Option<f32>,
    draw_distance: Option<f32>,
    visibility: Option<Visibility>,
    trail: Option<Range>,
    #[serde(skip_serializing_if = "Option::is_none")]
    spawn_control_point: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    visibility_control_point: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    radius_control: Option<ControlScalar>,
    #[serde(skip_serializing_if = "Option::is_none")]
    alpha_control: Option<ControlScalar>,
    #[serde(skip_serializing_if = "Option::is_none")]
    color_control: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    color_scale: Option<Point>,
    #[serde(skip_serializing_if = "is_false")]
    additive: bool,
    #[serde(skip_serializing_if = "is_false")]
    secondary: bool,
}

#[derive(Debug, Clone, Serialize)]
struct NoiseEmitter {
    output: Range,
    scale: f32,
    offset: f32,
}

#[derive(Debug, Clone, Serialize)]
struct ControlScalar {
    point: u8,
    component: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    remap: Option<[Range; 2]>,
}

#[derive(Serialize)]
struct ControlPoint {
    value: Point,
    #[serde(skip_serializing_if = "Option::is_none")]
    angles: Option<Point>,
    #[serde(skip_serializing_if = "Option::is_none")]
    parent: Option<u8>,
}

#[derive(Debug, Clone, Serialize)]
struct Visibility {
    distance: Range,
    alpha: Range,
    radius: Range,
}

#[derive(Serialize)]
struct ParticlePlayback<'a> {
    layers: &'a [ParticleLayer],
    #[serde(skip_serializing_if = "Option::is_none")]
    snapshot: Option<Vec<SnapshotPoint>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    masks: BTreeMap<&'a str, String>,
    #[serde(rename = "controlPoints", skip_serializing_if = "BTreeMap::is_empty")]
    control_points: BTreeMap<u8, ControlPoint>,
}

#[derive(Serialize)]
struct SnapshotPoint {
    position: Point,
    color: Point,
    radius: f32,
}

impl Effect {
    fn read(name: &str, data: &Kv3Value) -> Self {
        let initializers = array(data, "m_Initializers");
        let renderers = array(data, "m_Renderers");
        let spawn = read_spawn(initializers).or_else(|| {
            vector_range(data, "m_vecBoxMin", "m_vecBoxMax", None)
                .map(|bounds| Spawn::Box { bounds })
        });
        let tint = data
            .get("m_ConstantColor")
            .and_then(color)
            .map(|[r, g, b, _]| [r, g, b]);
        let velocity = read_velocity(initializers);
        let texture = renderers
            .iter()
            .find_map(renderer_texture)
            .map(str::to_owned);
        // Bloom-only, refraction and effects-water passes need their own scene
        // buffers. Keep the existing color representation for water systems
        // that have no renderer in the regular scene pass.
        let color_only = renderers
            .iter()
            .any(|renderer| is_billboard(renderer) && is_color_pass(renderer));
        let layers = renderers
            .iter()
            .filter(|renderer| is_billboard(renderer))
            .filter(|renderer| !color_only || is_color_pass(renderer))
            .take(if color_only { usize::MAX } else { 1 })
            .enumerate()
            .map(|(index, renderer)| {
                let mut layer = ParticleLayer::read(name, data, renderer, spawn.clone(), velocity);
                layer.secondary = index > 0;
                layer
            })
            .collect();
        Self {
            bounds: spawn
                .as_ref()
                .and_then(|spawn| match spawn {
                    Spawn::Box { bounds } => Some(*bounds),
                    Spawn::Sphere { radius, bias, .. } => Some([
                        bias.map(|axis| -axis * radius[1]),
                        bias.map(|axis| axis * radius[1]),
                    ]),
                    Spawn::Ring { radius } => {
                        Some([[-radius[1], -radius[1], 0.0], [radius[1], radius[1], 0.0]])
                    }
                    Spawn::Snapshot => None,
                })
                .or_else(|| vector_range(data, "m_BoundingBoxMin", "m_BoundingBoxMax", None)),
            tint,
            velocity: velocity
                .map(|[min, max]| std::array::from_fn(|axis| f32::midpoint(min[axis], max[axis]))),
            texture,
            material: renderers
                .iter()
                .filter(|renderer| string(renderer, "_class") == Some("C_OP_RenderCables"))
                .find_map(|renderer| string(renderer, "m_hMaterial"))
                .map(str::to_owned),
            layers,
        }
    }
}

fn is_billboard(renderer: &Kv3Value) -> bool {
    matches!(
        string(renderer, "_class"),
        Some("C_OP_RenderSprites" | "C_OP_RenderTrails")
    ) && !flag(renderer, "m_bDisableOperator")
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "Serde's skip predicate takes a reference"
)]
fn is_false(value: &bool) -> bool {
    !value
}

fn is_color_pass(renderer: &Kv3Value) -> bool {
    ![
        "m_bOnlyRenderInEffectsBloomPass",
        "m_bOnlyRenderInEffectsWaterPass",
        "m_bRefract",
    ]
    .into_iter()
    .any(|key| flag(renderer, key))
}

impl ParticleLayer {
    fn read(
        name: &str,
        data: &Kv3Value,
        renderer: &Kv3Value,
        spawn: Option<Spawn>,
        velocity: Option<VectorRange>,
    ) -> Self {
        let initializers = array(data, "m_Initializers");
        let operators = array(data, "m_Operators");
        let field = |index| {
            initializers.iter().rev().find_map(|init| {
                (string(init, "_class") == Some("C_INIT_InitFloat")
                    && init
                        .get("m_nOutputField")
                        .and_then(|field| field.integer().ok())
                        .unwrap_or(3)
                        == index)
                    .then(|| init.get("m_InputValue").and_then(value_range))
                    .flatten()
            })
        };
        let root_range = |keys: &[&str]| {
            keys.iter()
                .find_map(|key| data.get(key).and_then(value_range))
        };
        let constant_color = data.get("m_ConstantColor").and_then(color);
        let random_color = operation(initializers, "C_INIT_RandomColor").and_then(|op| {
            let min = op.get("m_ColorMin").and_then(color).or(constant_color);
            let max = op.get("m_ColorMax").and_then(color);
            Some([min.or(max)?, max.or(min)?])
        });
        let color = random_color.or_else(|| constant_color.map(|value| [value; 2]));
        let alpha = field(7).or_else(|| color.map(|range| range.map(|color| color[3])));
        let alpha_control = renderer.get("m_flAlphaScale").and_then(control_scalar);
        let alpha_scale = if alpha_control.is_none() {
            field_number(renderer, "m_flAlphaScale")
        } else {
            Some(1.0)
        };
        let movement = operation(operators, "C_OP_BasicMovement");
        let growth = operation(operators, "C_OP_InterpolateRadius");
        let radius_control = renderer.get("m_flRadiusScale").and_then(control_scalar);
        let radius_scale = if radius_control.is_none() {
            field_number(renderer, "m_flRadiusScale")
        } else {
            Some(1.0)
        };
        let offset = operation(initializers, "C_INIT_PositionOffset");
        let counts = |class, key| {
            let mut values = array(data, "m_Emitters").iter().filter(|op| string(op, "_class") == Some(class))
                .filter_map(|op| op.get(key).and_then(value_range))
                // A negative portion of a noise input produces no particles.
                .map(|[min, max]| if min < 0.0 && max > 0.0 { max * (0.5 * max / (max - min)) } else { f32::midpoint(min, max) });
            values.next().map(|first| first + values.sum::<f32>())
        };
        let rate = counts("C_OP_ContinuousEmitter", "m_flEmitRate")
            .or_else(|| field_number(data, "m_flEmitRate"));
        let noise = operation(array(data, "m_Emitters"), "C_OP_NoiseEmitter").and_then(|op| {
            Some(NoiseEmitter {
                output: scalar_range(op, "m_flOutputMin", "m_flOutputMax")?,
                scale: field_number(op, "m_flNoiseScale").unwrap_or(0.1),
                offset: field_number(op, "m_flTimeOffset").unwrap_or(0.0),
            })
        });
        let initial = field_number(data, "m_nInitialParticles")
            .or_else(|| counts("C_OP_InstantaneousEmitter", "m_nParticlesToEmit"))
            .or_else(|| counts("C_OP_MaintainEmitter", "m_nParticlesToMaintain"));
        let texture = renderer_texture(renderer);
        let trails = string(renderer, "_class") == Some("C_OP_RenderTrails");
        let visibility_input = renderer.get("VisibilityInputs");
        let visibility = visibility_input.and_then(|input| {
            let get = |key| field_number(input, key);
            let distance = [get("m_flDistanceInputMin")?, get("m_flDistanceInputMax")?];
            (distance[0] < distance[1]).then(|| Visibility {
                distance,
                alpha: ["m_flAlphaScaleMin", "m_flAlphaScaleMax"]
                    .map(|key| get(key).unwrap_or(1.0)),
                radius: ["m_flRadiusScaleMin", "m_flRadiusScaleMax"]
                    .map(|key| get(key).unwrap_or(1.0)),
            })
        });
        let color_input = renderer.get("m_vecColorScale");
        let position_initializer = initializers.iter().find(|op| {
            matches!(
                string(op, "_class"),
                Some(
                    "C_INIT_CreateWithinBox"
                        | "C_INIT_CreateWithinSphere"
                        | "C_INIT_CreateWithinSphereTransform"
                        | "C_INIT_RingWave"
                )
            )
        });
        Self {
            style: particle_style(name, texture.unwrap_or_default()),
            texture: texture.map(str::to_owned),
            spawn,
            offset: offset
                .and_then(|op| vector_range(op, "m_OffsetMin", "m_OffsetMax", Some([0.0; 3]))),
            local_offset: offset.is_some_and(|op| flag(op, "m_bLocalCoords")),
            radius: field(3)
                .or_else(|| root_range(&["m_flInitialRadius", "m_flConstantRadius"]))
                .or_else(|| scalar_range(data, "radius_min", "radius_max")),
            radius_scale: (growth.is_some() || radius_scale.is_some()).then(|| {
                ["m_flStartScale", "m_flEndScale"].map(|key| {
                    radius_scale.unwrap_or(1.0)
                        * growth.and_then(|op| field_number(op, key)).unwrap_or(1.0)
                })
            }),
            color,
            alpha: (alpha.is_some() || alpha_scale.is_some()).then(|| {
                alpha
                    .unwrap_or([1.0; 2])
                    .map(|a| (a * alpha_scale.unwrap_or(1.0)).clamp(0.0, 1.0))
            }),
            life: field(1).or_else(|| root_range(&["m_flLifetime", "m_flConstantLifespan"])),
            rate,
            noise,
            initial,
            max_particles: field_number(data, "m_nMaxParticles"),
            velocity,
            gravity: movement
                .and_then(|op| op.get("m_Gravity").and_then(vector))
                .or_else(|| data.get("m_Gravity").and_then(vector))
                .or_else(|| movement.map(|_| [0.0; 3])),
            drag: movement.and_then(|op| field_number(op, "m_fDrag")),
            draw_distance: field_number(data, "m_flMaxDrawDistance"),
            visibility,
            trail: trails.then(|| {
                let [min, max] = field(10).unwrap_or([0.045, 0.09]);
                let scale = field_number(renderer, "m_flLengthScale").unwrap_or(1.0);
                [
                    f32::midpoint(min, max) * scale,
                    field_number(renderer, "m_flMaxLength").unwrap_or(256.0),
                ]
            }),
            spawn_control_point: position_initializer.and_then(|op| {
                control_index(op, "m_nControlPointNumber").or_else(|| control_index(op, "m_nCP"))
            }),
            visibility_control_point: visibility_input.and_then(|op| control_index(op, "m_nCPin")),
            radius_control,
            alpha_control,
            color_control: color_input.and_then(|value| {
                (string(value, "m_nType") == Some("PVEC_TYPE_CP_VALUE"))
                    .then(|| control_index(value, "m_nControlPoint").unwrap_or(0))
            }),
            color_scale: color_input
                .and_then(|value| {
                    (string(value, "m_nType") == Some("PVEC_TYPE_LITERAL_COLOR"))
                        .then(|| value.get("m_LiteralColor").and_then(self::color))
                        .flatten()
                        .map(|[r, g, b, _]| [r, g, b])
                })
                .filter(|_| is_color_pass(renderer)),
            additive: string(renderer, "m_nOutputBlendMode")
                == Some("PARTICLE_OUTPUT_BLEND_MODE_ADD"),
            secondary: false,
        }
    }
}

fn read_spawn(initializers: &[Kv3Value]) -> Option<Spawn> {
    if operation(initializers, "C_INIT_InitFromCPSnapshot").is_some() {
        return Some(Spawn::Snapshot);
    }
    initializers
        .iter()
        .find_map(|op| match string(op, "_class")? {
            "C_INIT_CreateWithinBox" => vector_range(op, "m_vecMin", "m_vecMax", Some([0.0; 3]))
                .or_else(|| vector_range(op, "m_vecBoxMin", "m_vecBoxMax", Some([0.0; 3])))
                .map(|bounds| Spawn::Box { bounds }),
            "C_INIT_CreateWithinSphereTransform" | "C_INIT_CreateWithinSphere" => {
                Some(Spawn::Sphere {
                    radius: scalar_range(op, "m_fRadiusMin", "m_fRadiusMax")
                        .or_else(|| scalar_range(op, "m_flRadiusMin", "m_flRadiusMax"))
                        .unwrap_or([0.0; 2]),
                    bias: op
                        .get("m_vecDistanceBias")
                        .and_then(vector)
                        .unwrap_or([1.0; 3])
                        .map(f32::abs),
                    hemisphere: op
                        .get("m_vecDistanceBiasAbs")
                        .and_then(vector)
                        .unwrap_or_default(),
                })
            }
            "C_INIT_RingWave" => Some(Spawn::Ring {
                radius: op.get("m_flInitialRadius").and_then(value_range)?,
            }),
            _ => None,
        })
}

fn read_velocity(initializers: &[Kv3Value]) -> Option<VectorRange> {
    let mut velocity: VectorRange = [[0.0; 3]; 2];
    let mut authored = false;
    for op in initializers {
        let range = match string(op, "_class") {
            Some(
                "C_INIT_VelocityRandom"
                | "C_INIT_CreateWithinSphereTransform"
                | "C_INIT_CreateWithinSphere"
                | "C_INIT_CreateWithinBox",
            ) => vector_range(
                op,
                "m_LocalCoordinateSystemSpeedMin",
                "m_LocalCoordinateSystemSpeedMax",
                Some([0.0; 3]),
            ),
            Some("C_INIT_InitialVelocityNoise") => {
                vector_range(op, "m_vecOutputMin", "m_vecOutputMax", Some([0.0; 3]))
            }
            Some("C_INIT_ScaleVelocity") => {
                if let Some(scale) = op.get("m_vecScale").and_then(|value| {
                    vector_range(value, "m_vRandomMin", "m_vRandomMax", None)
                        .or_else(|| vector(value).map(|value| [value; 2]))
                }) {
                    for axis in 0..3 {
                        let [a, b] = velocity.map(|v| v[axis]);
                        let [x, y] = scale.map(|v| v[axis]);
                        let values = [a * x, a * y, b * x, b * y];
                        velocity[0][axis] = values.into_iter().fold(f32::INFINITY, f32::min);
                        velocity[1][axis] = values.into_iter().fold(f32::NEG_INFINITY, f32::max);
                    }
                }
                None
            }
            _ => None,
        };
        if let Some(range) = range {
            authored = true;
            for (target, source) in velocity.iter_mut().zip(range) {
                for (to, from) in target.iter_mut().zip(source) {
                    *to += from;
                }
            }
        }
    }
    authored.then_some(velocity)
}

fn renderer_texture(renderer: &Kv3Value) -> Option<&str> {
    array(renderer, "m_vecTexturesInput")
        .iter()
        .find_map(|entry| string(entry, "m_hTexture"))
        .or_else(|| string(renderer, "m_hTexture"))
}

fn particle_style(path: &str, texture: &str) -> ParticleStyle {
    let name = path.rsplit('/').next().unwrap_or(path);
    if path.starts_with("particles/rain_fx/") || name.split(['_', '.']).any(|token| token == "rain")
    {
        return if name.contains("ground") {
            ParticleStyle::Ripple
        } else {
            ParticleStyle::Rain
        };
    }
    if name.contains("ripples") {
        return ParticleStyle::Ripple;
    }
    if name.starts_with("waterfall") {
        return if name.contains("foam_flat") {
            ParticleStyle::Foam
        } else {
            ParticleStyle::Spray
        };
    }
    if name.starts_with("water_drip") {
        return if name.contains("splash") {
            ParticleStyle::Spray
        } else {
            ParticleStyle::Rain
        };
    }
    if ["steam_child_droplets", "water_spray"]
        .iter()
        .any(|key| name.contains(key))
    {
        return ParticleStyle::Spray;
    }
    if name.contains("steam") || name.contains("mist") {
        return ParticleStyle::Steam;
    }
    if [
        "paper",
        "leaves",
        "leaf",
        "petal",
        "cofetti",
        "confetti",
        "tv_monitor_impact",
        "chicken_impact",
    ]
    .iter()
    .any(|key| name.contains(key))
    {
        return ParticleStyle::Leaf;
    }
    if ["spark", "ember", "tv_impact_burst"]
        .iter()
        .any(|key| name.contains(key))
    {
        return ParticleStyle::Spark;
    }
    if ["insect", "moth", "firefly", "flies"]
        .iter()
        .any(|key| name.contains(key))
    {
        return ParticleStyle::Insect;
    }
    if ["fog", "sand", "haze"].iter().any(|key| name.contains(key)) {
        return ParticleStyle::Sand;
    }
    if name.contains("smoke") || name.starts_with("explosion_child_clumps") {
        return ParticleStyle::Smoke;
    }
    if !name.contains("dust") && texture.contains("smoke") {
        return ParticleStyle::Smoke;
    }
    ParticleStyle::Dust
}

fn array<'a>(data: &'a Kv3Value, key: &str) -> &'a [Kv3Value] {
    data.get(key)
        .and_then(|value| value.array().ok())
        .unwrap_or_default()
}

fn string<'a>(data: &'a Kv3Value, key: &str) -> Option<&'a str> {
    data.get(key)?
        .string()
        .ok()
        .filter(|value| !value.is_empty())
}

fn flag(data: &Kv3Value, key: &str) -> bool {
    data.get(key)
        .and_then(|value| value.boolean().ok())
        .unwrap_or_default()
}

fn operation<'a>(entries: &'a [Kv3Value], class: &str) -> Option<&'a Kv3Value> {
    entries
        .iter()
        .find(|entry| string(entry, "_class") == Some(class) && !flag(entry, "m_bDisableOperator"))
}

fn control_index(value: &Kv3Value, key: &str) -> Option<u8> {
    u8::try_from(value.get(key)?.integer().ok()?)
        .ok()
        .filter(|index| *index < 64)
}

fn control_scalar(value: &Kv3Value) -> Option<ControlScalar> {
    if string(value, "m_nType") != Some("PF_TYPE_CONTROL_POINT_COMPONENT") {
        return None;
    }
    let point = control_index(value, "m_nControlPoint").unwrap_or(0);
    let component = control_index(value, "m_nVectorComponent").unwrap_or(0);
    let remap = match string(value, "m_nMapType") {
        None | Some("PF_MAP_TYPE_DIRECT") => None,
        Some("PF_MAP_TYPE_REMAP") => Some([
            [
                field_number(value, "m_flInput0").unwrap_or(0.0),
                field_number(value, "m_flInput1").unwrap_or(1.0),
            ],
            [
                field_number(value, "m_flOutput0").unwrap_or(0.0),
                field_number(value, "m_flOutput1").unwrap_or(1.0),
            ],
        ]),
        _ => return None,
    };
    (component < 3).then_some(ControlScalar {
        point,
        component,
        remap,
    })
}

fn field_number(data: &Kv3Value, key: &str) -> Option<f32> {
    scalar(data.get(key)?)
}

fn ordered(a: f32, b: f32) -> Range {
    [a.min(b), a.max(b)]
}

fn scalar_range(data: &Kv3Value, min: &str, max: &str) -> Option<Range> {
    let min = field_number(data, min);
    let max = field_number(data, max);
    Some(ordered(min.unwrap_or(0.0), max.or(min)?))
}

fn value_range(value: &Kv3Value) -> Option<Range> {
    match string(value, "m_nType") {
        Some("PF_TYPE_RANDOM_UNIFORM" | "PF_TYPE_RANDOM_BIASED") => {
            scalar_range(value, "m_flRandomMin", "m_flRandomMax")
        }
        Some("PF_TYPE_PARTICLE_FLOAT") => {
            let points = array(value.get("m_Curve")?, "m_spline");
            Some(ordered(
                field_number(points.first()?, "y")?,
                field_number(points.last()?, "y")?,
            ))
        }
        Some("PF_TYPE_PARTICLE_DETAIL_LEVEL") => {
            // Sample the high detail output. The Web renderer budgets the
            // number of visible instances separately.
            field_number(value, "m_flOutput0").map(|value| [value; 2])
        }
        None | Some("PF_TYPE_LITERAL") => scalar(value).map(|value| [value; 2]),
        _ => None,
    }
}

fn vector_range(
    data: &Kv3Value,
    min: &str,
    max: &str,
    default: Option<Point>,
) -> Option<VectorRange> {
    let min = data.get(min).and_then(vector);
    let max = data.get(max).and_then(vector);
    min.or(max)?;
    let a = min.or(default).or(max)?;
    let b = max.or(default).or(min)?;
    Some([
        std::array::from_fn(|axis| a[axis].min(b[axis])),
        std::array::from_fn(|axis| a[axis].max(b[axis])),
    ])
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "particle coordinates use finite single precision"
)]
fn scalar(value: &Kv3Value) -> Option<f32> {
    let number = value
        .get("m_flLiteralValue")
        .unwrap_or(value)
        .float()
        .ok()? as f32;
    number.is_finite().then_some(number)
}

fn vector(value: &Kv3Value) -> Option<Point> {
    if let Ok(values) = value.array() {
        let [x, y, z] = values.first_chunk::<3>()?;
        return Some([scalar(x)?, scalar(y)?, scalar(z)?]);
    }
    if let Some(literal) = value.get("m_vLiteralValue") {
        return vector(literal);
    }
    Some([
        scalar(value.get("m_FloatComponentX")?)?,
        scalar(value.get("m_FloatComponentY")?)?,
        scalar(value.get("m_FloatComponentZ")?)?,
    ])
}

fn unit_color(value: f32) -> f32 {
    value.clamp(0.0, 255.0) / 255.0
}

fn color(value: &Kv3Value) -> Option<Color> {
    let values = value.array().ok()?;
    let [r, g, b] = values.first_chunk::<3>()?;
    Some([
        unit_color(scalar(r)?),
        unit_color(scalar(g)?),
        unit_color(scalar(b)?),
        unit_color(values.get(3).and_then(scalar).unwrap_or(255.0)),
    ])
}

/// Reduce standalone `VTex` sprites to a small coverage mask. Sprite sheets need
/// sequence selection and use the procedural coverage in the Web renderer.
fn sprite_mask(bytes: &[u8]) -> Option<String> {
    const EDGE: usize = 16;
    let chain = decode_vtex_mip_chain(bytes, 64).ok()?;
    let mip = chain
        .mips
        .iter()
        .min_by_key(|mip| mip.width.max(mip.height).abs_diff(16))?;
    let (width, height) = (mip.width as usize, mip.height as usize);
    let alpha = if chain.encoding == VtexEncoding::Rgba8 {
        mip.data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| pixel[3])
            .collect::<Vec<_>>()
    } else {
        let decode = match chain.encoding {
            VtexEncoding::Bc3 => texture2ddecoder::decode_bc3,
            VtexEncoding::Bc7 => texture2ddecoder::decode_bc7,
            _ => return None,
        };
        let mut rgba = vec![0; width * height];
        decode(&mip.data, width, height, &mut rgba).ok()?;
        rgba.into_iter()
            .map(|pixel| pixel.to_le_bytes()[3])
            .collect()
    };
    if alpha.iter().all(|&value| value == 255) || alpha.iter().all(|&value| value == 0) {
        return None;
    }
    let mut mask = String::with_capacity(EDGE * EDGE);
    for y in 0..EDGE {
        for x in 0..EDGE {
            let offset = (y * height / EDGE) * width + x * width / EDGE;
            mask.push(char::from(
                b"0123456789abcdef"[usize::from(alpha[offset] >> 4)],
            ));
        }
    }
    Some(mask)
}

fn read_snapshot(source: &mut impl AssetSource, path: &str) -> Result<Option<Vec<SnapshotPoint>>> {
    let bytes = optional_asset(source.compiled(path.trim_end_matches("_c")))?;
    Ok(bytes.as_deref().and_then(snapshot_points))
}

fn snapshot_points(bytes: &[u8]) -> Option<Vec<SnapshotPoint>> {
    fn triplets(stream: &[u8]) -> impl Iterator<Item = Point> + '_ {
        stream.as_chunks::<12>().0.iter().map(|bytes| {
            bytes
                .as_chunks::<4>()
                .0
                .first_chunk::<3>()
                .unwrap()
                .map(f32::from_le_bytes)
        })
    }
    let resource = crate::Resource::parse(bytes).ok()?;
    let data = crate::kv3::decode_kv3(resource.required(*b"DATA").ok()?.data).ok()?;
    let count = usize::try_from(data.get("num_particles")?.integer().ok()?).ok()?;
    let points = unpack_snapshot(resource.required(*b"SNAP").ok()?.data)?;
    let stream = |name, kind| {
        let attribute = array(&data, "attributes").iter().find(|entry| {
            string(entry, "name") == Some(name) && string(entry, "type") == Some(kind)
        })?;
        let index = |key| usize::try_from(attribute.get(key)?.integer().ok()?).ok();
        let offset = index("data_offset")?;
        points.get(offset..offset.checked_add(index("data_size")?)?)
    };
    let positions = stream("position", "float3")?;
    let colors = stream("color", "float3")?;
    let radii = stream("radius", "float")?;
    if positions.len() != count.checked_mul(12)?
        || colors.len() != positions.len()
        || radii.len() != count.checked_mul(4)?
    {
        return None;
    }
    let mut result = Vec::with_capacity(count);
    for (i, (position, color)) in triplets(positions).zip(triplets(colors)).enumerate() {
        let radius = f32::from_le_bytes(radii[i * 4..][..4].try_into().ok()?);
        if position
            .into_iter()
            .chain(color)
            .chain([radius])
            .all(f32::is_finite)
        {
            result.push(SnapshotPoint {
                position,
                color,
                radius,
            });
        }
    }
    (!result.is_empty()).then_some(result)
}

// Valve block compression used by SNAP. Format reference is
// ValveResourceFormat's Compression/BlockCompress.cs (see crate license).
fn unpack_snapshot(bytes: &[u8]) -> Option<Vec<u8>> {
    let (header, mut input) = bytes.split_first_chunk()?;
    let header = u32::from_le_bytes(*header);
    let size = usize::try_from(header & 0x7fff_ffff).ok()?;
    if size > 1024 * 1024 {
        return None;
    }
    if header & 0x8000_0000 != 0 {
        return Some(input.get(..size)?.to_vec());
    }
    let mut output = Vec::with_capacity(size);
    while output.len() < size {
        let (mask, rest) = input.split_first_chunk()?;
        input = rest;
        let bits = u16::from_le_bytes(*mask);
        for token in 0..16 {
            if output.len() == size {
                break;
            }
            if bits & (1 << token) == 0 {
                let (literal, rest) = input.split_first()?;
                output.push(*literal);
                input = rest;
            } else {
                let (reference, rest) = input.split_first_chunk()?;
                input = rest;
                let reference = usize::from(u16::from_le_bytes(*reference));
                let distance = (reference >> 4) + 1;
                let length = (reference & 15) + 3;
                let start = output.len().checked_sub(distance)?;
                if length > size - output.len() {
                    return None;
                }
                for index in start..start + length {
                    output.push(output[index]);
                }
            }
        }
    }
    Some(output)
}

type NamedEntities<'a> = BTreeMap<String, Option<&'a Entity>>;

fn named_entities(entities: &[Entity]) -> NamedEntities<'_> {
    let mut named = BTreeMap::new();
    for entity in entities {
        let name = entity.text("targetname");
        if !name.is_empty() {
            // Hammer can assign one name to many compiled placements. A link
            // with multiple candidates must never invent a cable endpoint.
            named
                .entry(name.to_ascii_lowercase())
                .and_modify(|value| *value = None)
                .or_insert(Some(entity));
        }
    }
    named
}

fn control_points(entity: &Entity, named: &NamedEntities<'_>) -> BTreeMap<u8, ControlPoint> {
    let mut points = BTreeMap::new();
    for index in 0..64 {
        let key = format!("cpoint{index}");
        let name = entity.text(&key);
        let target = if name.eq_ignore_ascii_case("!self") {
            Some(entity)
        } else {
            named.get(&name.to_ascii_lowercase()).copied().flatten()
        };
        if let Some(target) = target
            && let Some(value) = target.vector("origin")
        {
            points.insert(
                index,
                ControlPoint {
                    value,
                    angles: Some(target.vector("angles").unwrap_or_default()),
                    parent: entity
                        .control_point_index(&format!("{key}_parent"))
                        .filter(|parent| *parent != index),
                },
            );
        }
    }
    for (index, value) in [
        (
            entity.control_point_index("data_cp"),
            entity.vector("data_cp_value").unwrap_or_default(),
        ),
        (
            entity.control_point_index("tint_cp"),
            entity.vector("tint_cp_color").unwrap_or([255.0; 3]),
        ),
    ] {
        if let Some(index) = index {
            points
                .entry(index)
                .and_modify(|point| point.value = value)
                .or_insert(ControlPoint {
                    value,
                    angles: None,
                    parent: None,
                });
        }
    }
    for (index, value) in (0..64)
        .filter_map(|index| {
            entity
                .vector(&format!("cpoint{index}_value"))
                .map(|value| (index, value))
        })
        .take(4)
    {
        points
            .entry(index)
            .and_modify(|point| point.value = value)
            .or_insert(ControlPoint {
                value,
                angles: None,
                parent: None,
            });
    }
    points
}

fn place_other_entity(
    entity: &Entity,
    named: &NamedEntities<'_>,
    effects: &BTreeMap<String, Effect>,
    materials: &BTreeSet<String>,
    bundle: &mut MapAmbientBundle,
) {
    match entity.class() {
        "env_wind" if bundle.wind.is_none() => bundle.wind = Some(wind(entity)),
        "path_particle_rope_clientside" if active(entity) => {
            ropes(entity, named, effects, materials, &mut bundle.ropes);
        }
        _ => {}
    }
}

#[cfg(test)]
fn extract(
    entities: &[Entity],
    effects: &BTreeMap<String, Effect>,
    materials: &BTreeSet<String>,
) -> MapAmbientBundle {
    let mut bundle = MapAmbientBundle::default();
    let named = named_entities(entities);
    for entity in entities {
        if entity.class() == "info_particle_system" {
            bundle.emitters.extend(emitter(entity, effects));
        } else {
            place_other_entity(entity, &named, effects, materials, &mut bundle);
        }
    }
    bundle
}

fn kind(effect: &str) -> MapParticleKind {
    let name = effect.rsplit('/').next().unwrap_or(effect);
    if effect.starts_with("particles/rain_fx/") {
        MapParticleKind::Rain
    } else if name.starts_with("waterfall_") {
        MapParticleKind::Waterfall
    } else if name.contains("steam") {
        MapParticleKind::Steam
    } else if name.starts_with("env_dust_emote") {
        MapParticleKind::DustMotes
    } else if name.starts_with("dust_fog_volume") {
        MapParticleKind::DustFog
    } else if name.starts_with("dust_devil_paper") {
        MapParticleKind::PaperDevil
    } else {
        MapParticleKind::Other
    }
}

fn emitter(entity: &Entity, effects: &BTreeMap<String, Effect>) -> Option<MapParticleEmitter> {
    let position = entity.vector("origin")?;
    let name = entity.path("effect_name");
    let effect = effects.get(&name)?;
    let base_tint = if effect.layers.is_empty() {
        effect.tint.unwrap_or([1.0; 3])
    } else {
        [1.0; 3]
    };
    let snapshot = entity.path("snapshot_file");
    Some(MapParticleEmitter {
        position,
        angles: entity.vector("angles").unwrap_or_default(),
        effect_name: name.clone(),
        kind: kind(&name),
        bounds: effect.bounds,
        scale: entity.vector("scales").unwrap_or([1.0; 3]),
        tint: base_tint,
        start_active: entity.flag("start_active"),
        velocity: effect.velocity,
        texture: effect
            .texture
            .clone()
            .or_else(|| effect.layers.iter().find_map(|layer| layer.texture.clone())),
        snapshot: (!snapshot.is_empty()).then_some(snapshot),
    })
}

fn active(entity: &Entity) -> bool {
    !entity.has("start_active") || entity.flag("start_active")
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Entity::number already checks the finite f32 range"
)]
fn number(entity: &Entity, key: &str, default: f32) -> f32 {
    entity.number(key).map_or(default, |value| value as f32)
}

fn wind(entity: &Entity) -> MapWind {
    let range = |min, max, default_min, default_max| {
        let min = number(entity, min, default_min).max(0.0);
        [min, number(entity, max, default_max).max(min)]
    };
    let [min_speed, max_speed] = range("minwind", "maxwind", 0.0, 0.0);
    MapWind {
        direction: basis(entity.vector("angles").unwrap_or_default())[0],
        min_speed,
        max_speed,
        gust_interval: range("mingustdelay", "maxgustdelay", 10.0, 20.0),
        gust_speed: range("mingust", "maxgust", min_speed, max_speed),
        gust_duration: number(entity, "gustduration", 5.0).max(0.0),
    }
}

fn packed_numbers(text: &str) -> Option<Vec<f32>> {
    text.split(|c: char| c.is_ascii_whitespace() || matches!(c, '[' | ']' | ','))
        .filter(|token| !token.is_empty())
        .map(|token| token.parse::<f32>().ok().filter(|value| value.is_finite()))
        .collect()
}

fn rope_nodes(entity: &Entity) -> Option<Vec<Point>> {
    let origin: Point = entity.vector("origin")?;
    let axes = basis(entity.vector("angles").unwrap_or_default());
    let scales = entity.vector("scales").unwrap_or([1.0; 3]);
    // Hammer packs local position, incoming tangent and outgoing tangent in
    // each nine-number record. The exported curve uses the placed positions.
    let packed = packed_numbers(entity.text("pathnodes"))?;
    let (nodes, remainder) = packed.as_chunks::<9>();
    if !remainder.is_empty() {
        return None;
    }
    nodes
        .iter()
        .map(|node| {
            let point = std::array::from_fn(|axis| {
                origin[axis]
                    + (0..3)
                        .map(|i| axes[i][axis] * scales[i] * node[i])
                        .sum::<f32>()
            });
            point.iter().all(|value| value.is_finite()).then_some(point)
        })
        .collect()
}

fn named_path(entity: &Entity, named: &NamedEntities<'_>) -> Vec<Point> {
    let mut nodes = Vec::new();
    let mut visited = BTreeSet::new();
    let mut current = entity;
    while let Some(point) = current.vector("origin") {
        nodes.push(point);
        if !std::ptr::eq(current, entity) && current.class() == "path_particle_rope_clientside" {
            // That rope owns its outgoing span.
            break;
        }
        let mut target = current.text("nextkey");
        if target.is_empty() {
            target = current.text("target");
        }
        let target = target.to_ascii_lowercase();
        if target.eq_ignore_ascii_case(entity.text("targetname")) {
            if entity.flag("closed_loop") && nodes.len() > 1 {
                nodes.push(nodes[0]);
            }
            break;
        }
        if !visited.insert(target.clone()) {
            break;
        }
        let Some(Some(next)) = named.get(&target) else {
            break;
        };
        current = next;
    }
    nodes
}

fn ropes(
    entity: &Entity,
    named: &NamedEntities<'_>,
    effects: &BTreeMap<String, Effect>,
    materials: &BTreeSet<String>,
    out: &mut Vec<MapRopeSegment>,
) {
    let mut nodes = rope_nodes(entity).unwrap_or_default();
    if nodes.len() < 2 {
        nodes = named_path(entity, named);
    }
    let closes = nodes.len() >= 2 && entity.flag("closed_loop");
    if closes && nodes.first() != nodes.last() {
        nodes.push(nodes[0]);
    }
    if nodes.len() < 2 {
        return;
    }
    let width = 2.0 * number(entity, "radius", number(entity, "width", 1.0) * 0.5);
    if !width.is_finite() || width <= 0.0 {
        return;
    }
    let radius = packed_numbers(entity.text("pathnoderadiusscales")).unwrap_or_default();
    let height = packed_numbers(entity.text("pathnoderadiusheightscales")).unwrap_or_default();
    let node_colors = packed_numbers(entity.text("pathnodecolors")).unwrap_or_default();
    let (node_colors, _) = node_colors.as_chunks::<3>();
    let color = entity
        .vector("color_tint")
        .unwrap_or([255.0; 3])
        .map(unit_color);
    let material = entity.path("ropematerial");
    let material = if materials.contains(&material) {
        Some(material)
    } else {
        effects
            .get(&entity.path("effect_name"))
            .and_then(|effect| effect.material.clone())
    };
    let slack = number(entity, "slack", 0.0).max(0.0);
    let spacing = number(entity, "particle_spacing", 24.0).max(1.0);
    for (index, &[start, end]) in nodes.array_windows::<2>().enumerate() {
        let length = (0..3)
            .map(|axis| (end[axis] - start[axis]).powi(2))
            .sum::<f32>()
            .sqrt();
        if !length.is_finite() || length < 0.001 {
            continue;
        }
        let end_index = if closes && index + 1 == nodes.len() - 1 {
            0
        } else {
            index + 1
        };
        let scale = |node: usize| {
            let radius = radius.get(node).copied().unwrap_or(1.0).max(0.0);
            [radius, height.get(node).copied().unwrap_or(radius).max(0.0)]
        };
        let node_color = |node: usize| {
            node_colors
                .get(node)
                .copied()
                .unwrap_or([1.0; 3])
                .map(|value: f32| value.clamp(0.0, 1.0))
        };
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped segment count"
        )]
        let subdivisions = (length / spacing).ceil().clamp(6.0, 64.0) as u8;
        out.push(MapRopeSegment {
            start,
            end,
            slack,
            width,
            radius_scales: [scale(index), scale(end_index)],
            color,
            node_colors: [node_color(index), node_color(end_index)],
            material: material.clone(),
            subdivisions,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Cs2AssetStore, SkyPackage, VpkArchive,
        map_render::{Packages, sky},
    };

    fn entity(class: &str, fields: &[(&str, &str)]) -> Entity {
        let properties = [("classname", class)]
            .into_iter()
            .chain(fields.iter().copied())
            .map(|(key, value)| (key.to_owned(), Kv3Value::String(value.to_owned())))
            .collect();
        Entity::new(&properties)
    }

    #[test]
    fn places_packed_rope_nodes_and_loop_with_authored_style() {
        let rope = entity(
            "path_particle_rope_clientside",
            &[
                ("origin", "10 20 30"),
                ("angles", "0 90 0"),
                ("scales", "2 1 1"),
                (
                    "pathNodes",
                    "[[0,0,0,0,0,0,0,0,0,],[40,0,0,0,0,0,0,0,0,],[40,30,0,0,0,0,0,0,0,],]",
                ),
                ("radius", "0.5"),
                ("particle_spacing", "10"),
                ("Slack", "0.75"),
                ("closed_loop", "1"),
                ("color_tint", "255 0 0"),
                ("RopeMaterial", "materials\\cable\\rope2.vmat"),
                ("pathNodeRadiusScales", "[1, 2, 3]"),
                ("pathNodeRadiusHeightScales", "[1, 4, 5]"),
                ("pathNodeColors", "[[1,1,1], [0.5,1,0.75], [0.25,1,1]]"),
            ],
        );
        let bundle = extract(
            &[rope],
            &BTreeMap::new(),
            &BTreeSet::from(["materials/cable/rope2.vmat".into()]),
        );
        let [first, second, third] = bundle.ropes.as_slice() else {
            panic!("expected three spans")
        };
        assert_eq!(first.start, [10.0, 20.0, 30.0]);
        assert!((first.end[0] - 10.0).abs() < 0.001 && (first.end[1] - 100.0).abs() < 0.001);
        assert_eq!(first.end, second.start);
        assert_eq!(third.end, first.start);
        assert_eq!(first.subdivisions, 8);
        assert_eq!(first.color, [1.0, 0.0, 0.0]);
        assert_eq!(first.node_colors, [[1.0; 3], [0.5, 1.0, 0.75]]);
        assert_eq!(third.node_colors[1], [1.0; 3]);
        assert_eq!(first.radius_scales, [[1.0, 1.0], [2.0, 4.0]]);
        assert_eq!(third.radius_scales[1], [1.0, 1.0]);
        assert_eq!(first.width, 1.0);
        assert_eq!(first.slack, 0.75);
        assert_eq!(
            first.material.as_deref(),
            Some("materials/cable/rope2.vmat")
        );
    }

    #[test]
    fn follows_named_endpoints_without_guessing_for_duplicate_names_or_cycles() {
        let entities = [
            entity(
                "path_particle_rope_clientside",
                &[("origin", "0 0 0"), ("nextkey", "A")],
            ),
            entity(
                "path_node_particle_rope",
                &[("origin", "10 0 0"), ("targetname", "a"), ("target", "b")],
            ),
            entity(
                "path_node_particle_rope",
                &[("origin", "20 0 0"), ("targetname", "b"), ("nextkey", "a")],
            ),
            entity(
                "path_particle_rope_clientside",
                &[("origin", "0 0 0"), ("target", "duplicate")],
            ),
            entity(
                "path_node_particle_rope",
                &[("origin", "10 10 0"), ("targetname", "duplicate")],
            ),
            entity(
                "path_node_particle_rope",
                &[("origin", "10 20 0"), ("targetname", "Duplicate")],
            ),
            entity(
                "path_particle_rope_clientside",
                &[("origin", "0 0 0"), ("pathNodes", "[[1,2,3]]")],
            ),
        ];
        let bundle = extract(&entities, &BTreeMap::new(), &BTreeSet::new());
        assert_eq!(bundle.ropes.len(), 2);
        assert_eq!(bundle.ropes[0].end, [10.0, 0.0, 0.0]);
        assert_eq!(bundle.ropes[1].end, [20.0, 0.0, 0.0]);
    }

    #[test]
    fn retains_spawn_state_transform_and_authored_wind() {
        let effect = "particles/maps/de_dust/dust_devil_paper.vpcf";
        let data = BTreeMap::from([(
            effect.to_owned(),
            Effect {
                bounds: Some([[-3.0; 3], [3.0; 3]]),
                ..Default::default()
            },
        )]);
        let entities = [
            entity(
                "info_particle_system",
                &[
                    ("effect_name", effect),
                    ("origin", "1 2 3"),
                    ("angles", "4 5 6"),
                    ("start_active", "0"),
                    ("scales", "2 3 4"),
                    ("tint_cp_color", "255 0 255"),
                ],
            ),
            entity(
                "env_wind",
                &[
                    ("angles", "0 90 0"),
                    ("minwind", "15"),
                    ("maxwind", "20"),
                    ("mingustdelay", "5"),
                    ("maxgustdelay", "12"),
                ],
            ),
        ];
        let bundle = extract(&entities, &data, &BTreeSet::new());
        let emitter = &bundle.emitters[0];
        assert_eq!(emitter.kind, MapParticleKind::PaperDevil);
        assert_eq!(emitter.position, [1.0, 2.0, 3.0]);
        assert_eq!(emitter.angles, [4.0, 5.0, 6.0]);
        assert_eq!(emitter.scale, [2.0, 3.0, 4.0]);
        assert_eq!(emitter.bounds, Some([[-3.0; 3], [3.0; 3]]));
        assert_eq!(emitter.tint, [1.0; 3]);
        assert!(!emitter.start_active);
        let wind = bundle.wind.unwrap();
        assert!(wind.direction[0].abs() < 0.001 && wind.direction[1] > 0.999);
        assert_eq!([wind.min_speed, wind.max_speed], [15.0, 20.0]);
        assert_eq!(wind.gust_interval, [5.0, 12.0]);
    }

    #[test]
    fn resolves_named_and_literal_particle_control_points() {
        let entities = [
            entity(
                "info_particle_system",
                &[
                    ("origin", "1 2 3"),
                    ("cpoint0", "!self"),
                    ("cpoint2", "Anchor"),
                    ("cpoint2_parent", "0"),
                    ("data_cp", "4"),
                    ("data_cp_value", "2 3 4"),
                    ("tint_cp", "5"),
                    ("tint_cp_color", "255 64 128"),
                    ("cpoint63_value", "7 8 9"),
                ],
            ),
            entity(
                "info_particle_target",
                &[
                    ("targetname", "anchor"),
                    ("origin", "12 30 20"),
                    ("angles", "0 90 0"),
                ],
            ),
        ];
        let points = control_points(&entities[0], &named_entities(&entities));
        assert_eq!(points[&0].value, [1.0, 2.0, 3.0]);
        assert_eq!(points[&2].value, [12.0, 30.0, 20.0]);
        assert_eq!(points[&2].angles, Some([0.0, 90.0, 0.0]));
        assert_eq!(points[&2].parent, Some(0));
        assert_eq!(points[&4].value, [2.0, 3.0, 4.0]);
        assert_eq!(points[&5].value, [255.0, 64.0, 128.0]);
        assert_eq!(points[&63].value, [7.0, 8.0, 9.0]);
    }

    #[test]
    fn ambient_literal_ranges_and_snapshot_block() {
        let fields = |pairs: &[(&str, f64)]| {
            Kv3Value::Object(
                pairs
                    .iter()
                    .map(|(key, value)| (key.to_string(), Kv3Value::Float(*value)))
                    .collect(),
            )
        };
        let value = fields(&[("radius_min", 2.0), ("radius_max", 6.0)]);
        assert_eq!(
            scalar_range(&value, "radius_min", "radius_max"),
            Some([2.0, 6.0])
        );
        assert_eq!(
            particle_style("particles/jungle_moths.vpcf", ""),
            ParticleStyle::Insect
        );
        assert_eq!(
            particle_style("particles/chimney_smoke.vpcf", ""),
            ParticleStyle::Smoke
        );
        assert_eq!(
            particle_style("particles/embers.vpcf", ""),
            ParticleStyle::Spark
        );
        assert_eq!(
            particle_style("particles/falling_leaves.vpcf", ""),
            ParticleStyle::Leaf
        );
        let compressed = [8, 0, 0, 0, 0b100, 0, b'a', b'b', 0x13, 0];
        assert_eq!(
            unpack_snapshot(&compressed).as_deref(),
            Some(b"abababab".as_slice())
        );
        assert!(unpack_snapshot(&compressed[..9]).is_none());
    }

    #[test]
    fn ambient_real_install() {
        let Some(installation) = std::env::var_os("VIBE_CS2_INSTALL") else {
            eprintln!("skipping installed VPK check: set VIBE_CS2_INSTALL");
            return;
        };
        let store = Cs2AssetStore::open(installation).unwrap();
        let mut unique = BTreeSet::new();
        let mut definitions = BTreeSet::new();
        let mut total = 0;
        let mut active_total = 0;
        for (map, rope_entities, rope_spans, emitters) in [
            ("de_mirage", 84, 84, 2),
            ("de_dust2", 117, 117, 0),
            ("de_nuke", 69, 66, 2),
            ("de_train", 16, 46, 97),
            ("de_overpass", 11, 34, 34),
            ("de_anubis", 10, 7, 2),
            ("de_ancient", 0, 0, 3),
            ("de_inferno", 28, 32, 2),
        ] {
            let paths = store.map_scene_sources(map).unwrap();
            let archives = paths
                .packages
                .iter()
                .map(|path| VpkArchive::open(path).unwrap())
                .collect::<Vec<_>>();
            let packages = archives.iter().collect::<Vec<_>>();
            let mut source = Packages(&packages);
            let ambient = read(&mut source, map).unwrap();
            let entities = lump_entities(
                &mut source,
                &format!("maps/{map}/entities/default_ents.vents"),
            )
            .unwrap();
            let rope_count = entities
                .iter()
                .filter(|ent| ent.class() == "path_particle_rope_clientside")
                .count();
            eprintln!(
                "{map}: {rope_count} rope entities, {} spans, {} emitters ({} active), wind={}",
                ambient.ropes.len(),
                ambient.emitters.len(),
                ambient
                    .emitters
                    .iter()
                    .filter(|emitter| emitter.start_active)
                    .count(),
                ambient.wind.is_some()
            );
            assert_eq!(rope_count, rope_entities, "{map} rope entities");
            assert_eq!(ambient.ropes.len(), rope_spans, "{map} rope spans");
            assert_eq!(ambient.emitters.len(), emitters, "{map} emitters");
            let cable_materials: BTreeSet<_> = ambient
                .ropes
                .iter()
                .filter_map(|rope| rope.material.as_deref())
                .collect();
            if map == "de_mirage" {
                assert!(cable_materials.iter().any(|path| {
                    path.starts_with("materials/cable/csgo_placeholder_cable.vmat#cables=")
                }));
            }
            if !cable_materials.is_empty() {
                eprintln!("{map} cable materials: {cable_materials:?}");
            }
            total += ambient.emitters.len();
            let mut decoded = BTreeMap::new();
            for emitter in &ambient.emitters {
                load_effect(
                    &mut source,
                    &emitter.effect_name,
                    &mut decoded,
                    &mut BTreeSet::new(),
                )
                .unwrap();
            }
            for name in decoded.into_keys() {
                if definitions.insert(name.clone()) {
                    let data = source.data(&name).unwrap().unwrap();
                    assert_eq!(
                        string(&data, "_class"),
                        Some("CParticleSystemDefinition"),
                        "{name}"
                    );
                }
            }
            let playbacks = ambient
                .emitters
                .iter()
                .map(|emitter| {
                    unique.insert(emitter.effect_name.clone());
                    active_total += usize::from(emitter.start_active);
                    let (_, json) = emitter
                        .texture
                        .as_deref()
                        .unwrap()
                        .split_once("#vpcf1=")
                        .unwrap_or_else(|| {
                            panic!("{map}: missing VPCF layers for {}", emitter.effect_name);
                        });
                    let playback: serde_json::Value = serde_json::from_str(json).unwrap();
                    let layers = playback["layers"].as_array().unwrap();
                    assert!(!layers.is_empty(), "{map}: {}", emitter.effect_name);
                    for layer in layers {
                        assert!(
                            layer["radius"].is_array(),
                            "{map}: missing radius for {}",
                            emitter.effect_name
                        );
                    }
                    assert!(
                        layers.iter().any(|layer| layer["life"].is_array()),
                        "{map}: missing literal lifetime for {}",
                        emitter.effect_name
                    );
                    playback
                })
                .collect::<Vec<_>>();
            assert_eq!(ambient.wind.is_some(), map != "de_ancient", "{map} wind");
            let effects = |kind| {
                ambient
                    .emitters
                    .iter()
                    .filter(move |emitter| emitter.kind == kind)
            };
            match map {
                "de_mirage" => {
                    assert_eq!(
                        effects(MapParticleKind::DustFog).next().unwrap().bounds,
                        Some([[-64.0, -64.0, -16.0], [64.0, 64.0, 16.0]])
                    );
                    assert_eq!(effects(MapParticleKind::PaperDevil).count(), 1);
                    assert!(playbacks.iter().any(|p| {
                        p["layers"].as_array().unwrap().iter().any(|layer| {
                            layer["style"] == "sand"
                                && layer["radius"] == serde_json::json!([70.0, 80.0])
                        })
                    }));
                }
                "de_train" => {
                    let rain = effects(MapParticleKind::Rain)
                        .filter(|emitter| emitter.effect_name.ends_with("/rain_volume.vpcf"))
                        .collect::<Vec<_>>();
                    assert_eq!(rain.len(), 15);
                    assert!(playbacks.iter().any(|p| {
                        let layer = &p["layers"][0];
                        layer["style"] == "rain"
                            && layer["rate"] == 4000.0
                            && layer["velocity"]
                                == serde_json::json!([[0.0, 0.0, -420.0], [50.0, 50.0, -200.0]])
                    }));
                    assert!(
                        playbacks
                            .iter()
                            .any(|p| p["layers"][0]["style"] == "ripple")
                    );
                    assert!(playbacks.iter().any(|p| p["layers"][0]["style"] == "spark"));
                    assert!(rain.iter().all(|emitter| emitter.bounds
                        == Some([[-70.0; 3], [70.0; 3]])
                        && emitter.texture.as_deref().unwrap().starts_with(
                            "materials/particle/glow_square_01_edgeblur.vtex#vpcf1="
                        )));
                }
                "de_overpass" => {
                    assert_eq!(effects(MapParticleKind::DustMotes).count(), 8);
                    let counts: Vec<_> = playbacks
                        .iter()
                        .filter_map(|p| p["snapshot"].as_array().map(Vec::len))
                        .collect();
                    assert_eq!(counts, [11, 11, 10, 7]);
                    assert!(playbacks.iter().any(|p| {
                        p["masks"]["materials/particle/water_drop.vtex"]
                            .as_str()
                            .is_some_and(|mask| {
                                mask.len() == 256
                                    && mask.contains('0')
                                    && mask.bytes().any(|value| value != b'0')
                            })
                    }));
                    assert_eq!(
                        effects(MapParticleKind::Steam)
                            .filter(|emitter| emitter
                                .effect_name
                                .ends_with("/bunker_steam_vertical_path.vpcf")
                                && emitter.snapshot.is_some())
                            .count(),
                        4
                    );
                }
                "de_anubis" => {
                    assert_eq!(effects(MapParticleKind::Waterfall).count(), 2);
                    for playback in &playbacks {
                        let styles = playback["layers"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|layer| layer["style"].as_str().unwrap())
                            .collect::<Vec<_>>();
                        assert_eq!(styles, ["ripple", "foam", "spray", "spray", "spray"]);
                    }
                }
                "de_inferno" => {
                    assert!(playbacks.iter().all(|p| p["layers"][0]["style"] == "steam"));
                }
                "de_ancient" => assert_eq!(
                    effects(MapParticleKind::Waterfall)
                        .filter(|emitter| !emitter.start_active)
                        .count(),
                    3
                ),
                "de_nuke" => {
                    let name = sky::reference(&entities).unwrap().map_name.unwrap();
                    let sky_archive = match paths.sky.unwrap() {
                        SkyPackage::Loose(path) => VpkArchive::open(path).unwrap(),
                        SkyPackage::Nested { package, entry } => {
                            archives[package].open_nested(&entry).unwrap().unwrap()
                        }
                    };
                    let sky_packages = [&sky_archive]
                        .into_iter()
                        .chain(packages.iter().copied())
                        .collect::<Vec<_>>();
                    let mut source = Packages(&sky_packages);
                    let sky = read(&mut source, &name).unwrap();
                    let sky_entities = lump_entities(
                        &mut source,
                        &format!("maps/{name}/entities/default_ents.vents"),
                    )
                    .unwrap();
                    let sky_rope_count = sky_entities
                        .iter()
                        .filter(|entity| entity.class() == "path_particle_rope_clientside")
                        .count();
                    eprintln!(
                        "{map} sky: {sky_rope_count} rope entities, {} spans, {} emitters",
                        sky.ropes.len(),
                        sky.emitters.len()
                    );
                    assert_eq!(sky_rope_count, 14);
                    assert_eq!(sky.ropes.len(), 76);
                }
                _ => {}
            }
        }
        assert_eq!(total, 142);
        assert_eq!(unique.len(), 29);
        assert_eq!(definitions.len(), 53);
        assert_eq!(active_total, 126);
    }
}
