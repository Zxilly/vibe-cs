use serde::{Deserialize, Serialize};

use super::{Builder, append_shapes, invalid};
use crate::{Kv3Value, Result, decode_physics_kv3};

/// Indexed static PHYS geometry in Source coordinates. Sky faces terminate
/// firing rays and smoke channels without receiving bullet chips or decals.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct NativeShotGeometry {
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub vertices: Vec<[f32; 3]>,
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub triangles: Vec<[u32; 3]>,
    pub first_sky_triangle: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Receiver {
    Ignore,
    Solid,
    Sky,
}

fn receiver(attribute: &Kv3Value) -> Result<Receiver> {
    let tags = attribute.field("m_InteractAsStrings")?.array()?;
    let mut kind = if tags.is_empty() {
        Receiver::Solid
    } else {
        Receiver::Ignore
    };
    for tag in tags {
        match tag.string()? {
            "passbullets" => return Ok(Receiver::Ignore),
            "sky" => kind = Receiver::Sky,
            "solid" | "window" | "CONTENTS_SOLID" | "CONTENTS_SOLID_NO_BLOCK_LOS"
                if kind != Receiver::Sky =>
            {
                kind = Receiver::Solid;
            }
            _ => {}
        }
    }
    Ok(kind)
}

pub(crate) fn extract_shot_geometry(resource: &[u8]) -> Result<NativeShotGeometry> {
    extract(&decode_physics_kv3(resource)?)
}

pub(super) fn extract(root: &Kv3Value) -> Result<NativeShotGeometry> {
    let kinds = root
        .field("m_collisionAttributes")?
        .array()?
        .iter()
        .map(receiver)
        .collect::<Result<Vec<_>>>()?;
    let mask = |kind| kinds.iter().map(|k| *k == kind).collect::<Vec<_>>();
    let mut builder = Builder::shots();
    append_shapes(root, &mask(Receiver::Solid), &mut builder)?;
    let first_sky_triangle = builder.geometry.triangles.len();
    if first_sky_triangle == 0 {
        return Err(invalid("world physics contains no shot receivers"));
    }
    if kinds.contains(&Receiver::Sky) {
        append_shapes(root, &mask(Receiver::Sky), &mut builder)?;
    }
    Ok(NativeShotGeometry {
        vertices: builder.geometry.vertices,
        triangles: builder.geometry.triangles,
        first_sky_triangle,
    })
}
