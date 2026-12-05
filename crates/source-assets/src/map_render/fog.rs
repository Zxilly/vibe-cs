//! The fog of the map's view: the `env_gradient_fog` and the `env_cubemap_fog`
//! that are on when it starts, and the 3D skybox's own gradient fog.
//!
//! Follows `ValveResourceFormat` `EnvGradientFog.cs`, `EnvCubemapFog.cs`,
//! `SceneGradientFog.cs` and `SceneCubemapFog.cs`, revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
//!
//! Not drawn: volumetric fog and `env_fog_controller`'s linear fog, which none
//! of the six surveyed maps places; a gradient fog's `gradientfogtexture`; a cubemap fog's
//! cube turned other than about the vertical axis.
use super::{
    AssetSource, MapRender,
    backdrop::{brightness, cube, sky_material, yaw},
    entities::Entity,
};
use crate::{
    Result,
    map_scene::{CubemapFogShape, GradientFog, SceneCubemapFog},
    material::srgb_to_linear,
};

/// The fog of a map, with `sky` the entities of its 3D skybox. A cubemap fog
/// whose cube cannot be read is recorded; only a package fault fails.
pub(super) fn add_fog(
    render: &mut MapRender,
    source: &mut impl AssetSource,
    sky: &[Entity],
    map: &[Entity],
) -> Result<()> {
    let mut problems: Vec<String> = Vec::new();
    render.fog.gradient = gradient(map).and_then(|fog| fog.map_err(|e| problems.push(e)).ok());
    render.sky_gradient = gradient(sky).and_then(|fog| fog.map_err(|e| problems.push(e)).ok());
    // The last one that is on: each replaces the one before.
    if let Some((shape, colour)) = map
        .iter()
        .rev()
        .find_map(|entity| cubemap(entity, map, sky))
    {
        let read = match colour {
            Colour::Texture(name) => cube(source, name).map(|cube| (cube, 1.0)),
            Colour::Material { name, brightness } => sky_material(source, &name)
                .map(|(cube, exposure)| (cube, exposure.exp2() * brightness)),
        };
        match read {
            Ok((cube, scale)) => {
                #[allow(clippy::cast_possible_truncation, reason = "a brightness")]
                let brightness = scale as f32;
                match check(
                    shape.start,
                    shape.end,
                    [shape.exponent, shape.height_exponent],
                    shape.opacity,
                ) {
                    Ok(()) if brightness.is_finite() => {
                        render.fog.cubemap = Some(SceneCubemapFog {
                            shape: CubemapFogShape {
                                brightness,
                                ..shape
                            },
                            cube,
                        });
                    }
                    Ok(()) => problems.push("cubemap fog brightness is not finite".to_owned()),
                    Err(problem) => problems.push(format!("cubemap fog {problem}")),
                }
            }
            Err(error) if error.is_package_fault() => return Err(error),
            Err(error) => problems.push(format!("cubemap fog: {error}")),
        }
    }
    if !problems.is_empty() {
        render.report.fog_fallback = Some(problems.join("; "));
    }
    Ok(())
}

/// The last `env_gradient_fog` that is on, as each replaces the one before.
fn gradient(entities: &[Entity]) -> Option<std::result::Result<GradientFog, String>> {
    let entity = entities
        .iter()
        .rfind(|entity| entity.class() == "env_gradient_fog" && !entity.flag("startdisabled"))?;
    let value = |key| narrow(entity.number(key).unwrap_or(0.0));
    let (height_start, height_end, height_exponent) =
        if height_fog(entity, "fogverticalexponent", "heightfog") {
            (
                value("fogstartheight"),
                value("fogendheight"),
                value("fogverticalexponent"),
            )
        } else {
            // The height term stays one.
            (0.0, 0.0, 0.0)
        };
    let strength = value("fogstrength");
    let color = entity
        .vector::<3>("fogcolor")
        .unwrap_or([255.0; 3])
        .map(|byte| srgb_to_linear((byte / 255.0).clamp(0.0, 1.0)) * strength.max(0.0));
    let fog = GradientFog {
        start: value("fogstart"),
        end: value("fogend"),
        exponent: value("fogfalloffexponent"),
        height_start,
        height_end,
        height_exponent,
        color,
        opacity: value("fogmaxopacity"),
    };
    Some(
        check(
            fog.start,
            fog.end,
            [fog.exponent, fog.height_exponent],
            fog.opacity,
        )
        .map(|()| fog)
        .map_err(|problem| format!("gradient fog {problem}")),
    )
}

/// What colours a cubemap fog.
enum Colour {
    /// A cube texture, at its own brightness.
    Texture(String),
    /// A sky material's cube, at its exposure times `brightness`.
    Material { name: String, brightness: f64 },
}

/// The fog an `env_cubemap_fog` that is on describes, its brightness one;
/// `None` for one that is off, or that colours itself from no cube.
fn cubemap(entity: &Entity, map: &[Entity], sky: &[Entity]) -> Option<(CubemapFogShape, Colour)> {
    if entity.class() != "env_cubemap_fog" || entity.flag("startdisabled") {
        return None;
    }
    let mut turn = yaw(entity);
    #[allow(clippy::cast_possible_truncation, reason = "one of three choices")]
    let source = entity
        .number("cubemapfogsource")
        .map_or(0, |value| value as i64);
    let colour = match source {
        0 => Colour::Texture(nonempty(entity.path("cubemapfogtexture"))?),
        1 => {
            // The first `env_sky` of the name, on or not: the map's spawn first.
            let target = fixup(entity.text("cubemapfogskyentity"));
            let found = map.iter().chain(sky).find(|other| {
                other.class() == "env_sky"
                    && fixup(other.text("targetname")).eq_ignore_ascii_case(&target)
            })?;
            turn = yaw(found);
            Colour::Material {
                name: nonempty(found.path("skyname"))?,
                brightness: brightness(found),
            }
        }
        2 => Colour::Material {
            name: nonempty(entity.path("cubemapfogskymaterial"))?,
            brightness: 1.0,
        },
        _ => return None,
    };
    let value = |key| narrow(entity.number(key).unwrap_or(0.0));
    let (height_start, height_end, height_exponent) =
        if height_fog(entity, "cubemapfogheightexponent", "cubemapheightfog") {
            let start = value("cubemapfogheightstart");
            let end = if entity.has("cubemapfogheightend") {
                value("cubemapfogheightend")
            } else {
                start + value("cubemapfogheightwidth")
            };
            (start, end, value("cubemapfogheightexponent"))
        } else {
            (0.0, 0.0, 0.0)
        };
    #[allow(clippy::float_cmp, reason = "as the game compares them")]
    let level = height_start == height_end;
    let shape = CubemapFogShape {
        start: value("cubemapfogstartdistance"),
        end: value("cubemapfogenddistance"),
        exponent: value("cubemapfogfalloffexponent"),
        height_start,
        height_end,
        // Equal heights leave the height term at one, whatever its exponent.
        height_exponent: if level { 0.0 } else { height_exponent },
        lod_bias: value("cubemapfoglodbiase"),
        opacity: entity.number("cubemapfogmaxopacity").map_or(1.0, narrow),
        brightness: 1.0,
        yaw: turn,
    };
    Some((shape, colour))
}

/// Whether a fog has a height term: it does once it has the exponent, and CS2
/// says so outright.
fn height_fog(entity: &Entity, exponent: &str, switch: &str) -> bool {
    if entity.has(switch) {
        entity.flag(switch)
    } else {
        entity.has(exponent)
    }
}

/// What makes a fog unusable, which the game would draw dividing by zero or
/// past full opacity.
fn check(
    start: f32,
    end: f32,
    exponents: [f32; 2],
    opacity: f32,
) -> std::result::Result<(), &'static str> {
    if start >= end {
        Err("ends where it starts")
    } else if exponents.iter().any(|&exponent| exponent < 0.0) {
        Err("has a negative exponent")
    } else if !(0.0..=1.0).contains(&opacity) {
        Err("opacity is not between zero and one")
    } else {
        Ok(())
    }
}

/// A target name as the game spawns it: the map and its 3D skybox replace
/// their name markers with nothing.
fn fixup(name: &str) -> String {
    let mut name = name.to_owned();
    for marker in ["[PR#]", "&0000"] {
        if let Some(at) = name.to_ascii_lowercase().find(&marker.to_ascii_lowercase()) {
            name.replace_range(at..at + marker.len(), "");
        }
    }
    name
}

fn nonempty(name: String) -> Option<String> {
    (!name.is_empty()).then_some(name)
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "entity numbers fit single precision"
)]
fn narrow(value: f64) -> f32 {
    value as f32
}

#[cfg(test)]
mod tests;
