use super::{
    Point,
    effect::{ControlScalar, ParticleStyle, Spawn},
};
use crate::Kv3Value;

pub(super) type Range = [f32; 2];
pub(super) type VectorRange = [Point; 2];
pub(super) type Color = [f32; 4];

pub(super) fn read_spawn(initializers: &[Kv3Value]) -> Option<Spawn> {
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

pub(super) fn read_velocity(initializers: &[Kv3Value]) -> Option<VectorRange> {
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

pub(super) fn renderer_texture(renderer: &Kv3Value) -> Option<&str> {
    array(renderer, "m_vecTexturesInput")
        .iter()
        .find_map(|entry| string(entry, "m_hTexture"))
        .or_else(|| string(renderer, "m_hTexture"))
}

pub(super) fn particle_style(path: &str, texture: &str) -> ParticleStyle {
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

pub(super) fn array<'a>(data: &'a Kv3Value, key: &str) -> &'a [Kv3Value] {
    data.get(key)
        .and_then(|value| value.array().ok())
        .unwrap_or_default()
}

pub(super) fn string<'a>(data: &'a Kv3Value, key: &str) -> Option<&'a str> {
    data.get(key)?
        .string()
        .ok()
        .filter(|value| !value.is_empty())
}

pub(super) fn flag(data: &Kv3Value, key: &str) -> bool {
    data.get(key)
        .and_then(|value| value.boolean().ok())
        .unwrap_or_default()
}

pub(super) fn operation<'a>(entries: &'a [Kv3Value], class: &str) -> Option<&'a Kv3Value> {
    entries
        .iter()
        .find(|entry| string(entry, "_class") == Some(class) && !flag(entry, "m_bDisableOperator"))
}

pub(super) fn control_index(value: &Kv3Value, key: &str) -> Option<u8> {
    u8::try_from(value.get(key)?.integer().ok()?)
        .ok()
        .filter(|index| *index < 64)
}

pub(super) fn control_scalar(value: &Kv3Value) -> Option<ControlScalar> {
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

pub(super) fn field_number(data: &Kv3Value, key: &str) -> Option<f32> {
    scalar(data.get(key)?)
}

fn ordered(a: f32, b: f32) -> Range {
    [a.min(b), a.max(b)]
}

pub(super) fn scalar_range(data: &Kv3Value, min: &str, max: &str) -> Option<Range> {
    let min = field_number(data, min);
    let max = field_number(data, max);
    Some(ordered(min.unwrap_or(0.0), max.or(min)?))
}

pub(super) fn value_range(value: &Kv3Value) -> Option<Range> {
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

pub(super) fn vector_range(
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

pub(super) fn vector(value: &Kv3Value) -> Option<Point> {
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

pub(super) fn unit_color(value: f32) -> f32 {
    value.clamp(0.0, 255.0) / 255.0
}

pub(super) fn color(value: &Kv3Value) -> Option<Color> {
    let values = value.array().ok()?;
    let [r, g, b] = values.first_chunk::<3>()?;
    Some([
        unit_color(scalar(r)?),
        unit_color(scalar(g)?),
        unit_color(scalar(b)?),
        unit_color(values.get(3).and_then(scalar).unwrap_or(255.0)),
    ])
}
