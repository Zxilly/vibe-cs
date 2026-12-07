use crate::{Result, map_scene::Affine};

use super::super::Params;

/// The affine that applies `first`, then `second`.
#[allow(clippy::many_single_char_names, reason = "matrix terms")]
pub(in crate::material) fn compose(first: Affine, second: Affine) -> Affine {
    let [a, b, tx, c, d, ty] = first;
    let [e, f, ux, g, h, uy] = second;
    [
        e * a + f * c,
        e * b + f * d,
        e * tx + f * ty + ux,
        g * a + h * c,
        g * b + h * d,
        g * tx + h * ty + uy,
    ]
}

/// Which of the two coordinate transforms of the shaders a parameter set feeds.
#[derive(Clone, Copy)]
pub(in crate::material) enum Pivot {
    /// Scale about the origin, rotate about the centre (`TexCoordXform`).
    Primary,
    /// Scale and rotate about the centre (`SecondaryTexCoordXform`). The v
    /// row of the game's generic shaders adds the turned centre x where a true
    /// rotation about the centre would subtract it.
    Secondary,
}

/// A named VTEX coordinate parameter group (e.g. `Layer1NormalTexCoord`).
pub(in crate::material) fn named_transform(
    params: &Params<'_>,
    group: &str,
    pivot: Pivot,
) -> Result<Affine> {
    transform(
        params,
        &TransformNames {
            rotation: &format!("g_fl{group}Rotation"),
            scale: &format!("g_v{group}Scale"),
            center: &format!("g_v{group}Center"),
            offset: &format!("g_v{group}Offset"),
        },
        pivot,
    )
}

pub(in crate::material) fn two_texture(
    params: &Params<'_>,
) -> Result<Option<crate::map_scene::TwoTexture<String>>> {
    let Some(texture) = params.texture_path("g_tColor2")? else {
        return Ok(None);
    };
    let dynamic = |name| {
        params
            .find("m_dynamicParams", name, "m_value")?
            .map(|value| value.blob())
            .transpose()
    };
    let invalid = |name| {
        crate::SourceAssetError::InvalidKv3(format!("unsupported two-texture {name} expression"))
    };
    let vector = |name| -> Result<Option<([f32; 2], &[u8])>> {
        dynamic(name)?
            .map(|value| vector_constant(value).ok_or_else(|| invalid(name)))
            .transpose()
    };
    let mut primary_uv = named_transform(params, "TexCoord", Pivot::Primary)?;
    if let Some(expression) = vector("g_vTexCoordScale")? {
        let (scale, [0]) = expression else {
            return Err(invalid("UV scale"));
        };
        let authored = params.pair("g_vTexCoordScale", 1.0)?;
        if authored.contains(&0.0) {
            return Err(invalid("UV scale"));
        }
        for (u, v) in [(0, 1), (3, 4)] {
            primary_uv[u] *= scale[0] / authored[0];
            primary_uv[v] *= scale[1] / authored[1];
        }
    }
    let offset_rate = if let Some(expression) = vector("g_vTexCoordOffset")? {
        let (rate, [0x06, 0x1b, 0, 0x15, 0x06, 0x03, 0, 0]) = expression else {
            return Err(invalid("UV offset"));
        };
        let [u, v] = params.pair("g_vTexCoordOffset", 0.0)?;
        primary_uv[2] -= u;
        primary_uv[5] -= v;
        Some(rate)
    } else {
        None
    };
    Ok(Some(crate::map_scene::TwoTexture {
        texture,
        primary_uv,
        secondary_uv: named_transform(params, "Tex2Coord", Pivot::Secondary)?,
        offset_rate,
    }))
}

/// `VfxEval`'s float literals followed by a float2 constructor.
fn vector_constant(code: &[u8]) -> Option<([f32; 2], &[u8])> {
    fn literal(code: &[u8]) -> Option<(f32, &[u8])> {
        let [0x07, a, b, c, d, rest @ ..] = code else {
            return None;
        };
        let number = f32::from_le_bytes([*a, *b, *c, *d]);
        if !number.is_finite() {
            return None;
        }
        Some(match rest {
            [0x18, next @ ..] => (-number, next),
            _ => (number, rest),
        })
    }

    let (x, rest) = literal(code)?;
    let (y, rest) = literal(rest)?;
    let [0x06, 0x1a, 0, rest @ ..] = rest else {
        return None;
    };
    Some(([x, y], rest))
}

/// The parameter names of one texture coordinate transform.
pub(super) struct TransformNames<'a> {
    pub(super) rotation: &'a str,
    pub(super) scale: &'a str,
    pub(super) center: &'a str,
    pub(super) offset: &'a str,
}

pub(super) fn transform(
    params: &Params<'_>,
    names: &TransformNames<'_>,
    pivot: Pivot,
) -> Result<Affine> {
    let [sx, sy] = params.pair(names.scale, 1.0)?;
    let [cx, cy] = params.pair(names.center, 0.5)?;
    let [ox, oy] = params.pair(names.offset, 0.0)?;
    let degrees = params.float(names.rotation)?.unwrap_or(0.0);
    // Exact quarter turns keep the coordinates exactly repeatable.
    let turns = degrees / 90.0;
    let (sin, cos) = if turns.fract() == 0.0 {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a whole number from 0 to 3"
        )]
        let quarter = turns.rem_euclid(4.0) as usize;
        [(0.0, 1.0), (1.0, 0.0), (0.0, -1.0), (-1.0, 0.0)][quarter % 4]
    } else {
        degrees.to_radians().sin_cos()
    };
    let (tx, ty) = match pivot {
        Pivot::Primary => (
            cx + ox + sin * cy - cos * cx,
            cy + oy - (sin * cx + cos * cy),
        ),
        Pivot::Secondary => (
            cx + ox + sin * sy * cy - cos * sx * cx,
            cy + oy + sin * sx * cx - cos * sy * cy,
        ),
    };
    Ok([cos * sx, -sin * sy, tx, sin * sx, cos * sy, ty])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Kv3Value;

    fn near<const N: usize>(actual: [f32; N], expected: [f32; N]) {
        for (a, e) in actual.iter().zip(expected) {
            assert!((a - e).abs() < 1e-5, "{actual:?} {expected:?}");
        }
    }

    #[test]
    fn decodes_negative_unlit_texture_scroll() {
        let code = [
            0x07, 0, 0, 0, 0, 0x07, 0xcd, 0xcc, 0xac, 0x3f, 0x18, 0x06, 0x1a, 0, 0x06, 0x1b, 0,
        ];
        let (rate, next) = vector_constant(&code).unwrap();
        near(rate, [0.0, -1.35]);
        assert_eq!(next, &[0x06, 0x1b, 0]);
    }

    /// The expected rows are the reference's formulas at a quarter turn.
    #[test]
    fn both_transforms_turn_and_scale_as_the_reference_writes_them() {
        let object = |members: Vec<(&str, Kv3Value)>| {
            Kv3Value::Object(
                members
                    .into_iter()
                    .map(|(name, value)| (name.to_owned(), value))
                    .collect(),
            )
        };
        let entry = |name: &str, key: &str, value| {
            object(vec![
                ("m_name", Kv3Value::String(name.to_owned())),
                (key, value),
            ])
        };
        let vector = |values: [f64; 4]| Kv3Value::Array(values.map(Kv3Value::Float).to_vec());
        let data = object(vec![
            (
                "m_floatParams",
                Kv3Value::Array(vec![entry("turn", "m_flValue", Kv3Value::Float(90.0))]),
            ),
            (
                "m_vectorParams",
                Kv3Value::Array(vec![entry(
                    "scale",
                    "m_value",
                    vector([2.0, 3.0, 0.0, 0.0]),
                )]),
            ),
        ]);
        let names = TransformNames {
            rotation: "turn",
            scale: "scale",
            center: "center",
            offset: "offset",
        };
        let built = |pivot| transform(&Params(&data), &names, pivot).expect("transform");
        assert_eq!(built(Pivot::Primary), [0.0, -3.0, 1.0, 2.0, 0.0, 0.0]);
        assert_eq!(built(Pivot::Secondary), [0.0, -3.0, 2.0, 2.0, 0.0, 1.5]);
    }

    #[test]
    fn affines_compose_in_application_order() {
        // Scale by two, then turn a quarter and shift.
        let composed = compose(
            [2.0, 0.0, 0.0, 0.0, 2.0, 0.0],
            [0.0, -1.0, 0.5, 1.0, 0.0, 0.0],
        );
        assert_eq!(composed, [0.0, -2.0, 0.5, 2.0, 0.0, 0.0]);
    }
}
