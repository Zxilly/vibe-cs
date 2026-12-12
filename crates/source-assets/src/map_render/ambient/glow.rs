use std::collections::BTreeMap;

use serde::Serialize;

use super::{
    Entity,
    effect::ControlPoint,
    vpcf::{
        array, color, control_index, field_number, flag, operation, renderer_texture, string,
        value_range,
    },
};
use crate::Kv3Value;

// particles.dll default spritecard texture reference at RVA 0x352601.
const BASE_SPRITE: &str = "materials/particle/base_sprite.vtex";

#[derive(Debug)]
pub(super) struct GlowGraph {
    radius: [f32; 2],
    alpha: f32,
    rotation_curve: Option<RotationCurve>,
    renderers: Vec<GlowRendererInput>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Glow {
    pub(super) texture_override: Option<String>,
    radius: [f32; 2],
    alpha: f32,
    color: [f32; 3],
    rotation_curve: Option<RotationCurve>,
    pub(super) renderers: Vec<GlowRenderer>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RotationCurve {
    control_point: u8,
    domain: [f32; 2],
    knots: Vec<RotationKnot>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RotationKnot {
    x: f32,
    y: f32,
    slope_incoming: f32,
    slope_outgoing: f32,
    incoming_tangent: String,
    outgoing_tangent: String,
}

#[derive(Debug)]
struct GlowRendererInput {
    texture: String,
    effects_bloom: bool,
    radius: GlowScalar,
    alpha: GlowScalar,
    self_illum: GlowScalar,
    overbright: GlowScalar,
    feathering_max_distance: GlowScalar,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GlowRenderer {
    pub(super) texture: String,
    effects_bloom: bool,
    radius_scale: f32,
    alpha_scale: f32,
    self_illum: f32,
    overbright: f32,
    feathering_max_distance: f32,
}

#[derive(Debug)]
struct GlowScalar {
    component: usize,
    map: GlowMap,
}

#[derive(Debug)]
enum GlowMap {
    Multiply(f32),
    Remap { input: [f32; 2], output: [f32; 2] },
}

impl GlowScalar {
    fn read(data: &Kv3Value) -> Option<Self> {
        if string(data, "m_nType")? != "PF_TYPE_CONTROL_POINT_COMPONENT"
            || control_index(data, "m_nControlPoint")? != 17
        {
            return None;
        }
        let component = usize::from(control_index(data, "m_nVectorComponent")?);
        if component >= 3 {
            return None;
        }
        let map = match string(data, "m_nMapType")? {
            "PF_MAP_TYPE_MULT" => GlowMap::Multiply(field_number(data, "m_flMultFactor")?),
            "PF_MAP_TYPE_REMAP" => GlowMap::Remap {
                input: [
                    field_number(data, "m_flInput0")?,
                    field_number(data, "m_flInput1")?,
                ],
                output: [
                    field_number(data, "m_flOutput0")?,
                    field_number(data, "m_flOutput1")?,
                ],
            },
            _ => return None,
        };
        Some(Self { component, map })
    }

    fn evaluate(&self, cp17: [f32; 3]) -> f32 {
        let value = cp17[self.component];
        match self.map {
            GlowMap::Multiply(factor) => value * factor,
            GlowMap::Remap {
                input: [min, max],
                output: [lo, hi],
            } => {
                let t = ((value - min) / (max - min)).clamp(0.0, 1.0);
                lo + t * (hi - lo)
            }
        }
    }
}

impl GlowGraph {
    pub(super) fn read(data: &Kv3Value) -> Option<Self> {
        let operators = array(data, "m_Operators");
        let tint = operation(operators, "C_OP_RemapCPtoVector")?;
        if control_index(tint, "m_nCPInput")? != 16
            || tint.get("m_nFieldOutput")?.integer().ok()? != 6
        {
            return None;
        }
        let initializers = array(data, "m_Initializers");
        let field = |index| {
            initializers.iter().rev().find_map(|init| {
                (string(init, "_class") == Some("C_INIT_InitFloat")
                    && init
                        .get("m_nOutputField")
                        .and_then(|value| value.integer().ok())
                        .unwrap_or(3)
                        == index)
                    .then(|| init.get("m_InputValue").and_then(value_range))
                    .flatten()
            })
        };
        let mut renderers = Vec::new();
        for renderer in array(data, "m_Renderers") {
            if string(renderer, "_class") != Some("C_OP_RenderSprites")
                || flag(renderer, "m_bDisableOperator")
                || string(renderer, "m_nOutputBlendMode") != Some("PARTICLE_OUTPUT_BLEND_MODE_ADD")
            {
                continue;
            }
            let scalar = |key| renderer.get(key).and_then(GlowScalar::read);
            renderers.push(GlowRendererInput {
                texture: renderer_texture(renderer).unwrap_or(BASE_SPRITE).to_owned(),
                effects_bloom: flag(renderer, "m_bOnlyRenderInEffectsBloomPass"),
                radius: scalar("m_flRadiusScale")?,
                alpha: scalar("m_flAlphaScale")?,
                self_illum: scalar("m_flSelfIllumAmount")?,
                overbright: scalar("m_flOverbrightFactor")?,
                feathering_max_distance: scalar("m_flFeatheringMaxDist")?,
            });
        }
        if renderers.is_empty() {
            return None;
        }
        Some(Self {
            radius: field(3)?,
            alpha: field(7).map(|range| range[0]).or_else(|| {
                data.get("m_ConstantColor")
                    .and_then(color)
                    .map(|value| value[3])
            })?,
            rotation_curve: RotationCurve::read(operators),
            renderers,
        })
    }
}

impl RotationCurve {
    fn read(operators: &[Kv3Value]) -> Option<Self> {
        let dot = operation(operators, "C_OP_RemapDotProductToScalar")?;
        let control_point = u8::try_from(dot.get("m_nInputCP2")?.integer().ok()?).ok()?;
        let curve = operation(operators, "C_OP_SetFloat")?
            .get("m_InputValue")?
            .get("m_Curve")?;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "VPCF curve coordinates are f32"
        )]
        let domain_endpoint =
            |key| Some(curve.get(key)?.array().ok()?.first()?.float().ok()? as f32);
        let knots = array(curve, "m_spline")
            .iter()
            .zip(array(curve, "m_tangents"))
            .map(|(knot, tangent)| {
                Some(RotationKnot {
                    x: field_number(knot, "x")?,
                    y: field_number(knot, "y")?,
                    slope_incoming: field_number(knot, "m_flSlopeIncoming")?,
                    slope_outgoing: field_number(knot, "m_flSlopeOutgoing")?,
                    incoming_tangent: string(tangent, "m_nIncomingTangent")?.to_owned(),
                    outgoing_tangent: string(tangent, "m_nOutgoingTangent")?.to_owned(),
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            control_point,
            domain: [
                domain_endpoint("m_vDomainMins")?,
                domain_endpoint("m_vDomainMaxs")?,
            ],
            knots,
        })
    }
}

pub(super) fn read(
    entity: &Entity,
    graph: Option<&GlowGraph>,
    points: &mut BTreeMap<u8, ControlPoint>,
) -> Option<Glow> {
    if entity.class() != "env_particle_glow" {
        return None;
    }

    // client.dll C_EnvParticleGlow, RVA 0xa538c0.
    let rgb = entity.vector("colortint").unwrap_or([255.0; 3]);
    let scales = ["alphascale", "scale", "selfillumscale"].map(|key| entity.scalar(key, 1.0));
    for (index, value) in [(16, rgb), (17, scales)] {
        points.insert(
            index,
            ControlPoint {
                value,
                angles: None,
                parent: None,
            },
        );
    }

    let texture_override = entity.path("effect_textureoverride");
    let texture_override = (!texture_override.is_empty()).then_some(texture_override);
    let graph = graph?;
    let renderers = graph
        .renderers
        .iter()
        .map(|renderer| GlowRenderer {
            texture: texture_override
                .clone()
                .unwrap_or_else(|| renderer.texture.clone()),
            effects_bloom: renderer.effects_bloom,
            radius_scale: renderer.radius.evaluate(scales),
            alpha_scale: renderer.alpha.evaluate(scales),
            self_illum: renderer.self_illum.evaluate(scales),
            overbright: renderer.overbright.evaluate(scales),
            feathering_max_distance: renderer.feathering_max_distance.evaluate(scales),
        })
        .collect();
    Some(Glow {
        texture_override,
        radius: graph.radius,
        alpha: graph.alpha,
        color: rgb.map(|channel| (channel / 255.0).clamp(0.0, 1.0)),
        rotation_curve: graph.rotation_curve.clone(),
        renderers,
    })
}

#[cfg(test)]
#[test]
fn ambient_cp17_overbright_remap_clamps_to_authored_endpoints() {
    let scalar = GlowScalar {
        component: 2,
        map: GlowMap::Remap {
            input: [0.0, 8.0],
            output: [1.0, 9.0],
        },
    };
    for (self_illum, expected) in [
        (-1.0, 1.0_f32),
        (0.0, 1.0),
        (4.0, 5.0),
        (8.0, 9.0),
        (9.0, 9.0),
    ] {
        assert_eq!(
            scalar.evaluate([0.0, 0.0, self_illum]).to_bits(),
            expected.to_bits()
        );
    }
}
