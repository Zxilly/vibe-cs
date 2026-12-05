//! The lights the game shades at run time rather than baking: `light_barn`,
//! `light_omni2` and `light_rect` with stationary or dynamic direct light. Each
//! becomes the constants `lighting_barn.slang` shades a barn light face with.
//! An omni2 or rect light is its single box face, the one the game draws for a
//! light whose `castshadows` is not 1, bounded by its precomputed box. One
//! with `castshadows` 1 the game splits into perspective faces, each bounded
//! by its own precomputed box or by none; here it is the single box without
//! any bound, which lights all the game does and more where those boxes cut
//! it. Not applied: cookies, which give way to the soft edge, dynamic shadow
//! maps, area luminaires, specular, transmission through glass and fog.
//!
//! Follows `ValveResourceFormat` `SceneLight.cs`, `ColorSpace.cs` and
//! `lighting_barn.slang`, revision 3c6de04c077234a69cd5ed9067ded5c099c33b43
//! (MIT). See ../../../licenses/ValveResourceFormat-MIT.txt.
use super::super::{entities::Entity, transform::basis};
use crate::{
    map_scene::{Light, MAX_LIGHTS, whole_light},
    material::srgb_to_linear,
};

/// The lights of `entities` that are drawn, brightest first, and how many past
/// [`MAX_LIGHTS`] or not finite were left out.
pub(in super::super) fn read(entities: &[Entity]) -> (Vec<Light>, usize) {
    let mut left_out = 0;
    let mut lights = entities
        .iter()
        .filter(|entity| drawn(entity))
        .filter_map(|entity| {
            let light = light(entity).filter(whole_light);
            left_out += usize::from(light.is_none());
            light
        })
        .collect::<Vec<_>>();
    lights.sort_by(|a, b| brightest(b).total_cmp(&brightest(a)));
    left_out += lights.len().saturating_sub(MAX_LIGHTS);
    lights.truncate(MAX_LIGHTS);
    (lights, left_out)
}

fn brightest(light: &Light) -> f32 {
    light.color.into_iter().fold(0.0, f32::max)
}

/// A light2 that lights at run time: `directlight` 2 (dynamic, its default) or
/// 3 (stationary), switched on, with diffuse light and some range.
fn drawn(entity: &Entity) -> bool {
    let on = |key: &str| !entity.has(key) || entity.flag(key);
    matches!(entity.class(), "light_barn" | "light_omni2" | "light_rect")
        && matches!(entity.number("directlight").unwrap_or(2.0), 2.0 | 3.0)
        && on("enabled")
        && on("renderdiffuse")
        && entity.number("range").unwrap_or(512.0) > 1e-4
}

/// What every light2 class reads alike.
struct Common {
    origin: [f64; 3],
    forward: [f64; 3],
    /// The light's +Y, which `SceneLight.cs` calls right.
    side: [f64; 3],
    up: [f64; 3],
    /// Linear colour times the brightness.
    color: [f64; 3],
    range: f64,
    skirt: f64,
    channel: Option<u8>,
    /// An omni2 or rect light the game splits into faces (`ComputeOmni2Faces`).
    faces: bool,
    bounds: [[f32; 4]; 3],
    /// Corners of the light's box, when it has one.
    box_corners: Option<Vec<[f64; 3]>>,
}

fn common(entity: &Entity) -> Option<Common> {
    let number = |key: &str, default: f64| entity.number(key).unwrap_or(default);
    let origin = entity.vector::<3>("origin")?.map(f64::from);
    let [forward, side, up] =
        basis(entity.vector("angles").unwrap_or([0.0; 3])).map(|axis| axis.map(f64::from));
    // Only the exposure value is read; the tools convert the other units.
    let brightness = number("brightness", 0.0).exp2() * number("brightnessscale", 1.0);
    let srgb = if number("colormode", 0.0) == 0.0 {
        entity
            .vector::<3>("color")
            .unwrap_or([255.0; 3])
            .map(|byte| f64::from(byte.clamp(0.0, 255.0)) / 255.0)
    } else {
        temperature(number("colortemperature", 6600.0))
    };
    #[allow(clippy::cast_possible_truncation, reason = "a unit colour channel")]
    let color = srgb.map(|value| f64::from(srgb_to_linear(value as f32)) * brightness);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked to be one of four channels"
    )]
    let channel = entity
        .number("bakedshadowindex")
        .or_else(|| entity.number("bakelightindex"))
        .filter(|channel| (0.0..4.0).contains(channel))
        .map(|channel| channel as u8);
    // `ShouldEnableOBB`.
    let boxed = entity.flag("precomputedfieldsvalid")
        && (channel.is_some() || number("castshadows", 1.0) > 0.0);
    let (bounds, box_corners) = if boxed {
        let center = entity.vector::<3>("precomputedobborigin")?.map(f64::from);
        let extent = entity.vector::<3>("precomputedobbextent")?.map(f64::from);
        let axes = basis(entity.vector("precomputedobbangles")?).map(|axis| axis.map(f64::from));
        // `ComputeObbMatrices`: shrunk a little, so a surface on its face is in.
        let bounds = std::array::from_fn(|i| {
            let scale = 0.999 / extent[i];
            row(
                axes[i].map(|value| value * scale),
                -dot(center, axes[i]) * scale,
            )
        });
        let corners = (0..8)
            .map(|corner| {
                std::array::from_fn(|k| {
                    center[k]
                        + (0..3)
                            .map(|i| {
                                let sign = if corner >> i & 1 == 1 { 1.0 } else { -1.0 };
                                sign * extent[i] * axes[i][k]
                            })
                            .sum::<f64>()
                })
            })
            .collect();
        (bounds, Some(corners))
    } else {
        ([[0.0; 4]; 3], None)
    };
    Some(Common {
        origin,
        forward,
        side,
        up,
        color,
        range: number("range", 512.0),
        skirt: number("skirt", 0.1),
        channel,
        faces: entity.class() != "light_barn" && matches!(number("castshadows", 1.0), 1.0),
        bounds,
        box_corners,
    })
}

/// The constants of one light, `None` when its keys cannot be read.
fn light(entity: &Entity) -> Option<Light> {
    let common = common(entity)?;
    let number = |key: &str, default: f64| entity.number(key).unwrap_or(default);
    match entity.class() {
        "light_barn" => Some(barn(entity, &common)),
        "light_rect" => Some(omni(&common, 0.0, 90.0, 0.0)),
        _ => {
            #[allow(clippy::cast_possible_truncation, reason = "a shape number")]
            let shape = number("shape", 0.0) as i64;
            let size = entity.vector::<3>("size_params").unwrap_or([0.0; 3]);
            // A luminaire as long as this along the light's side stretches the
            // angle fade into a segment; a line or a capsule also lifts the box.
            let (segment, height) = match shape {
                1 | 2 => (f64::from(size[1]), f64::from(size[1])),
                0 => (number("luminaire_size", 0.0), 0.0),
                _ => (0.0, 0.0),
            };
            let mut light = omni(
                &common,
                number("inner_angle", 0.0),
                number("outer_angle", 180.0),
                height,
            );
            light.segment = f32s(common.side.map(|value| value * segment));
            Some(light)
        }
    }
}

/// `ComputeOmni2Faces` with a single box: the light shines from its origin,
/// falling off from 100 units over the square of the distance. Split into
/// faces, it is left unbounded.
fn omni(common: &Common, inner: f64, outer: f64, height: f64) -> Light {
    let &Common {
        origin,
        forward,
        side,
        up,
        range,
        ..
    } = common;
    let angle = outer.clamp(1.0, 180.0).to_radians();
    let half = std::f64::consts::FRAC_PI_2;
    let reach = if angle < half {
        (range - height).max(0.0) * angle.sin() + height
    } else {
        range
    };
    // Reaches behind the light when the cone opens past a hemisphere.
    let back = if angle > half {
        -angle.cos() * range
    } else {
        0.0
    };
    let along = |axis: [f64; 3], scale: f64, offset: f64| -> [f64; 4] {
        let mut row = view(axis, origin);
        row[3] += offset;
        row.map(|value| value * scale)
    };
    let depth = range + back;
    let frustum = [
        along(side, 1.0 / reach, 0.0),
        along(up, 1.0 / reach, 0.0),
        along(forward, 1.0 / depth, back),
        [0.0, 0.0, 0.0, 1.0],
    ]
    .map(f32s);
    let corners = box_corners(origin, [forward, side, up], [-back, range], reach, reach);
    let (bounds, within) = if common.faces {
        ([[0.0; 4]; 3], None)
    } else {
        (common.bounds, common.box_corners.as_deref())
    };
    #[allow(clippy::cast_possible_truncation, reason = "constants of a light")]
    let (distance_fade, angle_fade) = (
        distance_fade(range as f32, common.skirt as f32),
        angle_fade(outer as f32, inner as f32),
    );
    Light {
        frustum,
        bounds,
        reach: reach_of(&corners, within),
        position: f32s([origin[0], origin[1], origin[2], 1.0]),
        color: f32s(common.color.map(|value| value * 10_000.0)),
        distance_fade,
        skirt: [0.0; 2],
        angle_fade,
        forward: f32s(forward),
        segment: [0.0; 3],
        edge: [1.0, 1.0, 0.0],
        channel: common.channel,
    }
}

/// `ComputeBarnLightFace`: a perspective frustum when `size_params.z` is
/// positive, an orthographic one otherwise.
fn barn(entity: &Entity, common: &Common) -> Light {
    let number = |key: &str, default: f64| entity.number(key).unwrap_or(default);
    let &Common {
        origin,
        forward,
        side,
        up,
        range,
        skirt,
        ..
    } = common;
    let size = entity
        .vector::<3>("size_params")
        .unwrap_or([0.0; 3])
        .map(f64::from);
    let shear = entity
        .vector::<2>("shear")
        .unwrap_or([0.0; 2])
        .map(f64::from);
    let skirt_near = number("skirt_near", 0.05);
    let shape = number("shape", 0.0);
    let roundness = if shape > 0.0 {
        shape.min(1.0) * 0.875 + 0.125
    } else {
        0.0
    };
    let edge = f32s([
        1.0 - number("soft_x", 0.25),
        1.0 - number("soft_y", 0.25),
        roundness,
    ]);
    let (frustum, position, near_fade, far_fade, corners) = if size[2] > 0.0 {
        let near = 1.0 / size[2];
        let far = near + range;
        let center = shear.map(|value| value / range * near);
        let eye: [f64; 3] = std::array::from_fn(|i| {
            origin[i] - near * forward[i] - center[0] * side[i] - center[1] * up[i]
        });
        // An off-center left-handed perspective: depth from 0 at the near
        // plane to 1 at the far one, `w` the distance along the light.
        let [x, y, z] = [side, up, forward].map(|axis| view(axis, eye));
        let lateral = |axis: [f64; 4], center: f64, half: f64| -> [f64; 4] {
            std::array::from_fn(|i| (axis[i] * near - z[i] * center) / half)
        };
        let depth: [f64; 4] = std::array::from_fn(|i| {
            let constant = if i == 3 {
                near * far / (near - far)
            } else {
                0.0
            };
            z[i] * far / (far - near) + constant
        });
        let frustum = [
            lateral(x, center[0], size[0]),
            lateral(y, center[1], size[1]),
            depth,
            z,
        ];
        let corners = [near, far]
            .into_iter()
            .flat_map(|distance| {
                let scale = distance / near;
                corners_at(eye, [forward, side, up], distance, move |sx, sy| {
                    [
                        (center[0] + sx * size[0]) * scale,
                        (center[1] + sy * size[1]) * scale,
                    ]
                })
            })
            .collect::<Vec<_>>();
        let w = center[0] * center[0] + center[1] * center[1] + near * near;
        let near_fade = if skirt_near > 0.0 {
            (near + skirt_near * range) / (far * skirt_near)
        } else {
            0.0
        };
        let far_fade = if skirt > 0.0 {
            (near + (1.0 - skirt) * range) / (near * skirt)
        } else {
            0.0
        };
        // As bright 100 units in front of the luminaire as the brightness says.
        let intensity = (w.sqrt() + 100.0).powi(2) / w;
        let position = [eye[0], eye[1], eye[2], w];
        (frustum, (position, intensity), near_fade, far_fade, corners)
    } else {
        // Sheared along the light, then boxed: a directional light.
        let [x, y, z] = [side, up, forward].map(|axis| view(axis, origin));
        let sheared = |axis: [f64; 4], shear: f64, half: f64| -> [f64; 4] {
            std::array::from_fn(|i| (axis[i] - z[i] * shear / range) / half)
        };
        let frustum = [
            sheared(x, shear[0], size[0]),
            sheared(y, shear[1], size[1]),
            z.map(|value| value / range),
            [0.0, 0.0, 0.0, 1.0],
        ];
        let corners = [0.0, range]
            .into_iter()
            .flat_map(|distance| {
                let offset = shear.map(|value| value * distance / range);
                corners_at(origin, [forward, side, up], distance, move |sx, sy| {
                    [offset[0] + sx * size[0], offset[1] + sy * size[1]]
                })
            })
            .collect::<Vec<_>>();
        let toward: [f64; 3] =
            std::array::from_fn(|i| -(range * forward[i] + shear[0] * side[i] + shear[1] * up[i]));
        let length = dot(toward, toward).sqrt();
        let position = [
            toward[0] / length,
            toward[1] / length,
            toward[2] / length,
            0.0,
        ];
        let near_fade = if skirt_near > 0.0 {
            1.0 / skirt_near
        } else {
            0.0
        };
        let far_fade = if skirt > 0.0 { 1.0 / skirt } else { 0.0 };
        (frustum, (position, 1.0), near_fade, far_fade, corners)
    };
    let frustum = frustum.map(f32s);
    let (position, intensity) = position;
    Light {
        frustum,
        bounds: common.bounds,
        reach: reach_of(&corners, common.box_corners.as_deref()),
        position: f32s(position),
        color: f32s(common.color.map(|value| value * intensity)),
        distance_fade: [1.0, 0.0],
        skirt: f32s([near_fade, far_fade]),
        angle_fade: [1.0, 0.0],
        forward: f32s(forward),
        segment: [0.0; 3],
        edge,
        channel: common.channel,
    }
}

/// A row of the light's view: the distance along `axis` from `eye`.
fn view(axis: [f64; 3], eye: [f64; 3]) -> [f64; 4] {
    [axis[0], axis[1], axis[2], -dot(axis, eye)]
}

/// The four corners of a frustum's slice `distance` along the light from
/// `eye`, `place` giving each its offsets along the side and up axes.
fn corners_at(
    eye: [f64; 3],
    [forward, side, up]: [[f64; 3]; 3],
    distance: f64,
    place: impl Fn(f64, f64) -> [f64; 2],
) -> impl Iterator<Item = [f64; 3]> {
    [[-1.0, -1.0], [-1.0, 1.0], [1.0, -1.0], [1.0, 1.0]]
        .into_iter()
        .map(move |[sx, sy]| {
            let [a, b] = place(sx, sy);
            std::array::from_fn(|i| eye[i] + forward[i] * distance + side[i] * a + up[i] * b)
        })
}

/// The corners of a box along `axes` (forward, side, up) from `origin`:
/// `depth` along the first, `±width` and `±height` along the others.
fn box_corners(
    origin: [f64; 3],
    [forward, side, up]: [[f64; 3]; 3],
    depth: [f64; 2],
    width: f64,
    height: f64,
) -> Vec<[f64; 3]> {
    (0..8)
        .map(|corner| {
            let d = depth[corner & 1];
            let a = if corner >> 1 & 1 == 1 { width } else { -width };
            let b = if corner >> 2 & 1 == 1 {
                height
            } else {
                -height
            };
            std::array::from_fn(|i| origin[i] + forward[i] * d + side[i] * a + up[i] * b)
        })
        .collect()
}

/// The bounds of the frustum's corners, within the box's when there is one.
fn reach_of(corners: &[[f64; 3]], within: Option<&[[f64; 3]]>) -> [[f32; 3]; 2] {
    let bounds = |points: &[[f64; 3]]| {
        points.iter().fold(
            ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]),
            |(low, high), point| {
                (
                    std::array::from_fn(|i| low[i].min(point[i])),
                    std::array::from_fn(|i| high[i].max(point[i])),
                )
            },
        )
    };
    let (mut low, mut high) = bounds(corners);
    if let Some(within) = within {
        let (box_low, box_high) = bounds(within);
        for i in 0..3 {
            low[i] = low[i].max(box_low[i]);
            high[i] = high[i].min(box_high[i]).max(low[i]);
        }
    }
    [f32s(low), f32s(high)]
}

/// `ComputeDistanceFade`: full to `(1 - skirt) * range`, none from `range`.
fn distance_fade(range: f32, skirt: f32) -> [f32; 2] {
    let start = (1.0 - skirt) * range;
    let end = range.max(start.next_up());
    let length = end - start;
    [end / length, -1.0 / length]
}

/// `ComputeAngleFade`: full inside the inner cone, none outside the outer one.
fn angle_fade(outer: f32, inner: f32) -> [f32; 2] {
    if outer >= 180.0 {
        return [1.0, 0.0];
    }
    if outer <= 0.0 {
        return [0.0, 0.0];
    }
    let cos_outer = outer.to_radians().cos().min(1.0 - 1e-7);
    let cos_inner = if inner > 0.0 {
        // Not `clamp`, which panics on an outer cone under a thousandth.
        inner.min(outer - 0.001).max(0.0).to_radians().cos()
    } else {
        1.0
    };
    let mut denominator = cos_outer - cos_inner;
    if denominator >= 0.0 {
        denominator = -1e-7;
    }
    [cos_outer / denominator, 1.0 / denominator]
}

/// `ColorSpace.ColorTemperatureToSrgb`: sRGB, each channel within one.
fn temperature(kelvin: f64) -> [f64; 3] {
    let t = kelvin / 100.0;
    let red = if t > 66.0 {
        329.698_73 * (t - 60.0).powf(-0.133_204_76)
    } else {
        255.0
    };
    let green = if t > 66.0 {
        288.122_16 * (t - 60.0).powf(-0.075_514_846)
    } else {
        99.4708 * t.ln() - 161.119_57
    };
    let blue = if t < 66.0 {
        138.517_73 * (t - 10.0).ln() - 305.0448
    } else {
        255.0
    };
    // A logarithm below its domain is NaN, which counts as zero.
    [red, green, blue].map(|value| {
        if value.is_nan() {
            0.0
        } else {
            value.clamp(0.0, 255.0) / 255.0
        }
    })
}

fn row(axis: [f64; 3], constant: f64) -> [f32; 4] {
    f32s([axis[0], axis[1], axis[2], constant])
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "a light's constants, which the checks require to be finite"
)]
fn f32s<const N: usize>(values: [f64; N]) -> [f32; N] {
    values.map(|value| value as f32)
}
