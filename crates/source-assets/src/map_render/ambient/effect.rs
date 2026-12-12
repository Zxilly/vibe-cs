use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::{
    AssetSource, Point, glow::{Glow, GlowGraph}, optional_asset,
    vpcf::{
        Color, Range, VectorRange, array, color, control_index, control_scalar, field_number, flag,
        operation, particle_style, read_spawn, read_velocity, renderer_texture, scalar_range,
        string, value_range, vector, vector_range,
    },
};
use crate::{Kv3Value, Result};

const RAIN_SPLASH_SHEET: &str = "materials/particle/water_explosion_splash_01/water_explosion_splash_01_only_surface/water_explosion_splash_01_only_surface.vtex";

pub(super) fn load_effect(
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

#[derive(Debug, Default)]
pub(super) struct Effect {
    pub(super) bounds: Option<VectorRange>,
    pub(super) tint: Option<Point>,
    pub(super) velocity: Option<Point>,
    pub(super) texture: Option<String>,
    pub(super) material: Option<String>,
    pub(super) layers: Vec<ParticleLayer>,
    pub(super) glow: Option<GlowGraph>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ParticleSheet {
    animation_rate: f32,
    center_y: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ParticleStyle {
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
pub(super) enum Spawn {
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
pub(super) struct ParticleLayer {
    style: ParticleStyle,
    pub(super) texture: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) sheet: Option<ParticleSheet>,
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
    trail: Option<Trail>,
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
#[serde(rename_all = "camelCase")]
struct Trail {
    duration: Option<Range>,
    length_scale: f32,
    min_length: f32,
    max_length: f32,
    length_fade_in_time: f32,
    ignore_dt: bool,
    constrain_radius_to_length_ratio: f32,
    tail_alpha_scale: Option<f32>,
    clamp_v: bool,
    flip_uv_based_on_pitch_yaw: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    feathering_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    feathering_min_dist: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    feathering_max_dist: Option<f32>,
    textures: Vec<String>,
}

impl Trail {
    fn read(renderer: &Kv3Value, duration: Option<Range>) -> Self {
        // particles.dll C_OP_RenderTrails default constructor, RVA 0x2d1c11.
        Self {
            duration,
            length_scale: field_number(renderer, "m_flLengthScale").unwrap_or(1.0),
            min_length: field_number(renderer, "m_flMinLength").unwrap_or(0.0),
            max_length: field_number(renderer, "m_flMaxLength").unwrap_or(2000.0),
            length_fade_in_time: field_number(renderer, "m_flLengthFadeInTime").unwrap_or(0.0),
            ignore_dt: flag(renderer, "m_bIgnoreDT"),
            constrain_radius_to_length_ratio: field_number(renderer, "m_flConstrainRadiusToLengthRatio").unwrap_or(1.0),
            tail_alpha_scale: field_number(renderer, "m_flTailAlphaScale"),
            clamp_v: flag(renderer, "m_bClampV"),
            flip_uv_based_on_pitch_yaw: flag(renderer, "m_bFlipUVBasedOnPitchYaw"),
            feathering_mode: string(renderer, "m_nFeatheringMode").map(str::to_owned),
            feathering_min_dist: field_number(renderer, "m_flFeatheringMinDist"),
            feathering_max_dist: field_number(renderer, "m_flFeatheringMaxDist"),
            textures: array(renderer, "m_vecTexturesInput")
                .iter().filter_map(|entry| string(entry, "m_hTexture")).map(str::to_owned).collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct NoiseEmitter {
    output: Range,
    scale: f32,
    offset: f32,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct ControlScalar {
    pub(super) point: u8,
    pub(super) component: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) remap: Option<[Range; 2]>,
}

#[derive(Serialize)]
pub(super) struct ControlPoint {
    pub(super) value: Point,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) angles: Option<Point>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) parent: Option<u8>,
}

#[derive(Debug, Clone, Serialize)]
struct Visibility {
    distance: Range,
    alpha: Range,
    radius: Range,
}

#[derive(Serialize)]
pub(super) struct ParticlePlayback<'a> {
    pub(super) layers: &'a [ParticleLayer],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) glow: Option<Glow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) snapshot: Option<Vec<SnapshotPoint>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) masks: BTreeMap<&'a str, String>,
    #[serde(rename = "controlPoints", skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) control_points: BTreeMap<u8, ControlPoint>,
}

#[derive(Serialize)]
pub(super) struct SnapshotPoint {
    pub(super) position: Point,
    pub(super) color: Point,
    pub(super) radius: f32,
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
            glow: GlowGraph::read(data),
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
    pub(super) fn trail_textures(&self) -> impl Iterator<Item = &str> {
        self.trail.iter().flat_map(|trail| {
            self.texture.iter().chain(trail.textures.iter()).map(String::as_str)
        })
    }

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
            sheet: (texture == Some(RAIN_SPLASH_SHEET)
                && string(renderer, "_class") == Some("C_OP_RenderSprites")
                && string(renderer, "m_nAnimationType") == Some("ANIMATION_TYPE_FIT_LIFETIME"))
                .then(|| Some(ParticleSheet {
                    animation_rate: field_number(renderer, "m_flAnimationRate")?,
                    center_y: field_number(renderer, "m_flCenterYOffset")?,
                }))
                .flatten(),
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
            trail: trails.then(|| Trail::read(renderer, field(10))),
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
