//! Parsed CS2 `.vpcf_c` KV3 particle graph profiles for utility and combat effects.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{Kv3Value, Resource, Result, SourceAssetError, VpkArchive, decode_kv3};

#[cfg(test)]
mod tests;

/// Canonical CS2 utility and combat `.vpcf_c` particle graphs extracted into [`ParticleProfiles`].
pub(crate) const PARTICLE_GRAPHS: &[(&str, &str)] = &[
    ("flash", "particles/explosions_fx/explosion_flashbang"),
    ("heFlare", "particles/explosions_fx/explosion_hegrenade"),
    (
        "heBriefFlare",
        "particles/explosions_fx/explosion_hegrenade_brief",
    ),
    (
        "heLens",
        "particles/explosions_fx/explosion_hegrenade_flash_ana",
    ),
    (
        "heCore",
        "particles/explosions_fx/explosion_hegrenade_smoke_core",
    ),
    (
        "heGround",
        "particles/explosions_fx/explosion_hegrenade_smoke_ground",
    ),
    (
        "fireball",
        "particles/inferno_fx/molotov_explosion_child_fireball2",
    ),
    (
        "incendiaryFlame",
        "particles/inferno_fx/incendiary_child_flame01a",
    ),
    (
        "incendiaryGas",
        "particles/inferno_fx/incendiary_child_flame03a",
    ),
    ("molotovWarm", "particles/inferno_fx/molotov_child_flame01a"),
    ("molotovGas", "particles/inferno_fx/molotov_child_flame03a"),
    (
        "muzzleRifle",
        "particles/unified_weapon_fx/uweapon_muzflsh_ak47_primaryflash",
    ),
    (
        "muzzleAlternate",
        "particles/unified_weapon_fx/uweapon_muzflsh_ak47_primaryflash_alt",
    ),
    (
        "muzzleSniper",
        "particles/unified_weapon_fx/uweapon_muzflsh_awp_primaryflash",
    ),
    (
        "muzzlePistol",
        "particles/unified_weapon_fx/uweapon_muzzleflash_pist_fire",
    ),
    (
        "muzzleLight",
        "particles/unified_weapon_fx/uweapon_muzflsh_fakelight",
    ),
    (
        "muzzleSmoke",
        "particles/unified_weapon_fx/uweapon_muzflsh_gen_smoke",
    ),
    (
        "muzzleCore",
        "particles/unified_weapon_fx/uweapon_muzflsh_ak47_compensator_flash",
    ),
    (
        "muzzleSpark",
        "particles/unified_weapon_fx/uweapon_muzflsh_gen_spark",
    ),
    (
        "tracerRifle",
        "particles/weapons/cs_weapon_fx/weapon_tracers_assrifle",
    ),
    (
        "tracerPistol",
        "particles/weapons/cs_weapon_fx/weapon_tracers_pistol",
    ),
    (
        "tracerSniper",
        "particles/weapons/cs_weapon_fx/weapon_tracers_rifle",
    ),
    (
        "impactConcrete",
        "particles/impact_fx/impact_concrete_child_smoke",
    ),
    (
        "molotovFpFire",
        "particles/weapons/cs_weapon_fx/weapon_molotov_fp_fire",
    ),
    (
        "molotovFpGlow",
        "particles/weapons/cs_weapon_fx/weapon_molotov_fp_glow",
    ),
    (
        "molotovThrown",
        "particles/weapons/cs_weapon_fx/weapon_molotov_thrown_child1",
    ),
    (
        "molotovThrownGlow",
        "particles/weapons/cs_weapon_fx/weapon_molotov_thrown_glow",
    ),
    (
        "molotovExplodeFlash",
        "particles/inferno_fx/molotov_explosion_child_flash",
    ),
    (
        "molotovBrokenGlass",
        "particles/impact_fx/molotov_broken_glass",
    ),
    (
        "incendiarySparks",
        "particles/inferno_fx/incendiary_groundfire_fillsparks",
    ),
    (
        "smokeInit",
        "particles/explosions_fx/explosion_smokegrenade_init",
    ),
    (
        "heLight",
        "particles/explosions_fx/explosion_hegrenade_light",
    ),
    ("c4Light", "particles/explosions_fx/explosion_c4_light"),
    (
        "molotovLight",
        "particles/inferno_fx/molotov_groundfire_lighting",
    ),
    (
        "incendiaryLight",
        "particles/inferno_fx/incendiary_groundfire_lighting",
    ),
    // Wave 4B: `explosion_hegrenade_brief` / groundfire / impact / blood child systems.
    (
        "heBriefDebris",
        "particles/explosions_fx/explosion_hegrenade_brief_debris",
    ),
    (
        "heBriefEmbers",
        "particles/explosions_fx/explosion_hegrenade_brief_embers",
    ),
    (
        "heBriefSmokeBlasts",
        "particles/explosions_fx/explosion_hegrenade_brief_smoke_blasts",
    ),
    (
        "heBriefSmokeGround",
        "particles/explosions_fx/explosion_hegrenade_brief_smoke_ground",
    ),
    (
        "molotovEmbers",
        "particles/inferno_fx/molotov_groundfire_child_embers",
    ),
    (
        "molotovBase",
        "particles/inferno_fx/molotov_groundfire_child_base",
    ),
    (
        "molotovEndSmoke",
        "particles/inferno_fx/molotov_groundfire_endcap_groundsmoke",
    ),
    (
        "incendiaryNapalm",
        "particles/inferno_fx/incendiary_groundfire_filler_napalm",
    ),
    (
        "impactGlassBits",
        "particles/impact_fx/impact_glass_child_bits",
    ),
    (
        "impactConcreteBase",
        "particles/impact_fx/impact_concrete_child_base",
    ),
    (
        "screenHitFront",
        "particles/blood_impact/blood_impact_localfrontenemy_splatter_lft",
    ),
    (
        "screenHitRear",
        "particles/blood_impact/blood_impact_localrearhit_splatter",
    ),
    ("bloodDrops", "particles/blood_impact/blood_impact_drops1"),
];

/// `[min, max]` scalar range extracted from a `.vpcf_c` operator.
pub type ParticleRange = [f32; 2];
/// 3-component vector or RGB color extracted from a `.vpcf_c` operator.
pub type ParticleVector = [f32; 3];
/// Hermite spline knots `[x, y, slope_in, slope_out]` sorted by strictly increasing `x`.
pub type ParticleCurve = Vec<[f32; 4]>;

/// Collection of authored CS2 `.vpcf_c` particle profiles keyed by effect id.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParticleProfiles(pub BTreeMap<String, ParticleProfile>);

/// Distance-based alpha attenuation parameters extracted from `heLens`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DistanceAlpha {
    pub input: ParticleRange,
    pub output: ParticleRange,
    pub curve: ParticleCurve,
}

/// Authored particle parameters sampled by the renderer's utility and combat effect layers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParticleProfile {
    pub life: Option<ParticleRange>,
    pub radius: Option<ParticleRange>,
    pub alpha: Option<ParticleRange>,
    pub color: Option<[ParticleVector; 2]>,
    pub color_fade: Option<ParticleVector>,
    pub color_fade_window: Option<ParticleRange>,
    pub radius_curve: Option<ParticleCurve>,
    /// Control point scaling and normalized-age opacity for screen-space hits.
    pub damage_radius: Option<ParticleCurve>,
    pub damage_lifetime: Option<ParticleCurve>,
    pub opacity_curve: Option<ParticleCurve>,
    /// Per-burst multiplier of the particle's normalized index (attribute 18).
    pub collection_scale: Option<ParticleRange>,
    pub frame_curve: Option<ParticleCurve>,
    /// Manual sprite frame (field 38) initialized from a normalized random
    /// value or burst coordinate, then advanced by a per-second ramp.
    pub frame_remap: Option<ParticleRange>,
    pub frame_random: Option<ParticleRange>,
    pub frame_ramp: Option<f32>,
    pub life_curve: Option<ParticleRange>,
    pub radius_scale: Option<f32>,
    /// `[start_scale, end_scale, bias]` from `C_OP_InterpolateRadius`.
    pub growth: Option<[f32; 3]>,
    pub gravity: Option<ParticleVector>,
    pub drag: Option<f32>,
    pub velocity: Option<[ParticleVector; 2]>,
    pub offset: Option<[ParticleVector; 2]>,
    pub local_offset: Option<[ParticleVector; 2]>,
    pub fade_out: Option<ParticleRange>,
    pub fade_out_absolute: bool,
    pub birth_times: Vec<f32>,
    pub speed: Option<ParticleRange>,
    pub trail_time: Option<ParticleRange>,
    pub max_trail_length: Option<f32>,
    pub overbright: Option<f32>,
    pub bloom_overbright: Option<f32>,
    pub render_tint: Option<ParticleVector>,
    /// Projected sprite diameter as a fraction of the viewport height.
    pub fade_size: Option<ParticleRange>,
    pub distance_alpha: Option<DistanceAlpha>,
    /// Particle light radius scale (`C_OP_RenderDeferredLight` / `C_OP_RenderOmni2Light`).
    pub light_radius_scale: Option<f32>,
    /// Particle light color (`m_vecColorScale` or `m_ColorScale`, 0..255 or 0..1).
    pub light_color: Option<ParticleVector>,
    /// Particle light brightness (`m_flBrightness` / `m_flAlphaScale`).
    pub light_intensity: Option<f32>,
    /// Particle budget / burst size (`m_nMaxParticles`).
    #[serde(default)]
    pub max_particles: Option<u32>,
}

impl ParticleProfiles {
    /// Looks up an authored particle profile by canonical id (e.g. `"heFlare"`, `"muzzleRifle"`).
    pub fn get(&self, id: &str) -> Option<&ParticleProfile> {
        self.0.get(id)
    }

    /// Number of loaded particle profiles.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether no particle profiles are present.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Iterates over `(id, profile)` pairs in deterministic key order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &ParticleProfile)> {
        self.0.iter().map(|(id, profile)| (id.as_str(), profile))
    }

    pub(crate) fn read(package: &VpkArchive) -> Result<Self> {
        let mut profiles = BTreeMap::new();
        for &(id, resource) in PARTICLE_GRAPHS {
            let bytes = package.read(&format!("{resource}.vpcf_c"))?;
            let graph =
                decode_kv3(Resource::parse(&bytes)?.required(*b"DATA")?.data).map_err(|error| {
                    SourceAssetError::InvalidResource {
                        offset: 0,
                        message: format!("{resource}: {error}"),
                    }
                })?;
            profiles.insert(id.to_owned(), ParticleProfile::from_kv3(id, &graph));
        }
        let profiles = Self(profiles);
        profiles.check()?;
        Ok(profiles)
    }

    pub(crate) fn check(&self) -> Result<()> {
        if !self.is_empty()
            && (self.0.len() != PARTICLE_GRAPHS.len()
                || PARTICLE_GRAPHS
                    .iter()
                    .any(|(id, _)| !self.0.contains_key(*id)))
        {
            return Err(SourceAssetError::InvalidResource {
                offset: 0,
                message: "unexpected authored particle profiles".to_owned(),
            });
        }
        Ok(())
    }
}

impl ParticleProfile {
    pub(crate) fn from_kv3(id: &str, graph: &Kv3Value) -> Self {
        let initializers = array(graph, "m_Initializers");
        let operators = array(graph, "m_Operators");
        let emitters = array(graph, "m_Emitters");
        let renderers = array(graph, "m_Renderers");
        let renderer = renderers.iter().find(|op| {
            matches!(class(op), "C_OP_RenderSprites" | "C_OP_RenderTrails")
                && !flag(op, "m_bOnlyRenderInEffectsBloomPass")
        });
        let light_renderer = renderers.iter().find(|op| {
            matches!(
                class(op),
                "C_OP_RenderDeferredLight" | "C_OP_RenderOmni2Light" | "C_OP_RenderStandardLight"
            ) && !flag(op, "m_bDisableOperator")
        });
        let field = |index| {
            initializers
                .iter()
                .filter(move |op| {
                    class(op) == "C_INIT_InitFloat"
                        && op
                            .get("m_nOutputField")
                            .and_then(|n| n.integer().ok())
                            .unwrap_or(3)
                            == index
                })
                .filter_map(|op| op.get("m_InputValue"))
        };
        let authored_range = |index| field(index).find_map(float_range);
        let damage_scale = |index| {
            field(index).find_map(|value| {
                (value.get("m_nType")?.string().ok()? == "PF_TYPE_CONTROL_POINT_COMPONENT")
                    .then(|| curve(value))
                    .flatten()
            })
        };
        let animated_curve = |index| {
            operators
                .iter()
                .filter(|op| {
                    class(op) == "C_OP_SetFloat" && number(op, "m_nOutputField") == Some(index)
                })
                .find_map(|op| op.get("m_InputValue").and_then(curve))
        };
        let growth = operator(operators, "C_OP_InterpolateRadius").map(|op| {
            [
                number(op, "m_flStartScale").unwrap_or(1.0),
                number(op, "m_flEndScale").unwrap_or(1.0),
                number(op, "m_flBias").unwrap_or(0.5),
            ]
        });
        let movement = operator(operators, "C_OP_BasicMovement");
        let fade_out = operator(operators, "C_OP_FadeOut");
        let random_color = operator(initializers, "C_INIT_RandomColor");
        let constant_color = graph.get("m_ConstantColor").and_then(vector);
        let colors = random_color.and_then(|op| {
            let min = op.get("m_ColorMin").and_then(vector).or(constant_color);
            let max = op
                .get("m_ColorMax")
                .and_then(vector)
                .or_else(|| op.get("m_TintMax").and_then(vector))
                .or(constant_color);
            Some([min.or(max)?, max.or(min)?])
        });
        let color_fade = operator(operators, "C_OP_ColorInterpolate");
        let velocity = |class_name| {
            operator(initializers, class_name).and_then(|op| {
                vectors(
                    op,
                    "m_LocalCoordinateSystemSpeedMin",
                    "m_LocalCoordinateSystemSpeedMax",
                )
            })
        };
        let sphere_velocity = velocity("C_INIT_CreateWithinSphereTransform");
        let random_velocity = velocity("C_INIT_VelocityRandom");
        let speed = operator(initializers, "C_INIT_MoveBetweenPoints")
            .and_then(|op| pair(op, "m_flSpeedMin", "m_flSpeedMax"));
        let ring = operator(initializers, "C_INIT_RingWave");
        let offset = operator(initializers, "C_INIT_RemapScalarToVector")
            .and_then(|op| vectors(op, "m_vecOutputMin", "m_vecOutputMax"));
        let birth_times = emitters
            .iter()
            .filter(|op| class(op) == "C_OP_InstantaneousEmitter")
            .map(|op| number(op, "m_flStartTime").unwrap_or(0.0))
            .collect();
        Self {
            life: authored_range(1),
            radius: authored_range(3)
                .or_else(|| {
                    operator(initializers, "C_INIT_CreationNoise")
                        .and_then(|op| pair(op, "m_flOutputMin", "m_flOutputMax"))
                })
                .or_else(|| number(graph, "m_flConstantRadius").map(|n| [n; 2])),
            alpha: authored_range(7),
            color: colors.or_else(|| constant_color.map(|rgb| [rgb; 2])),
            color_fade: color_fade.and_then(|op| op.get("m_ColorFade").and_then(vector)),
            color_fade_window: color_fade.map(|op| {
                [
                    number(op, "m_flFadeStartTime").unwrap_or(0.0),
                    number(op, "m_flFadeEndTime").unwrap_or(1.0),
                ]
            }),
            radius_curve: field(3).find_map(curve),
            damage_radius: damage_scale(3),
            damage_lifetime: damage_scale(1),
            opacity_curve: animated_curve(39.),
            collection_scale: initializers.iter().find_map(|op| {
                if class(op) != "C_INIT_InitFloatCollection"
                    || op.get("m_nOutputField")?.integer().ok()? != 18
                {
                    return None;
                }
                float_range(op.get("m_InputValue")?)
            }),
            frame_remap: field(38).find_map(|value| {
                if value.get("m_nMapType")?.string().ok()? != "PF_MAP_TYPE_REMAP" {
                    return None;
                }
                pair(value, "m_flOutput0", "m_flOutput1")
            }),
            frame_random: field(38).find_map(|value| {
                if value.get("m_nType")?.string().ok()? != "PF_TYPE_RANDOM_UNIFORM" {
                    return None;
                }
                float_range(value)
            }),
            frame_ramp: operators.iter().find_map(|op| {
                if class(op) != "C_OP_RampScalarLinearSimple"
                    || op.get("m_nField")?.integer().ok()? != 38
                {
                    return None;
                }
                number(op, "m_Rate")
            }),
            frame_curve: animated_curve(38.),
            life_curve: field(1).find_map(|value| {
                (value.get("m_nType")?.string().ok()? == "PF_TYPE_COLLECTION_AGE")
                    .then(|| pair(value, "m_flOutput0", "m_flOutput1"))
                    .flatten()
            }),
            radius_scale: renderer.and_then(|op| number(op, "m_flRadiusScale")),
            growth,
            gravity: movement.and_then(|op| op.get("m_Gravity").and_then(vector)),
            drag: movement.and_then(|op| number(op, "m_fDrag")),
            velocity: if id == "muzzleSmoke" {
                sphere_velocity.zip(random_velocity).map(|(a, b)| {
                    std::array::from_fn(|i| std::array::from_fn(|j| a[i][j] + b[i][j]))
                })
            } else {
                operator(initializers, "C_INIT_InitialVelocityNoise")
                    .filter(|_| id == "muzzleSpark")
                    .and_then(|op| vectors(op, "m_vecOutputMin", "m_vecOutputMax"))
                    .or(random_velocity)
                    .or(sphere_velocity)
            },
            offset,
            local_offset: operator(initializers, "C_INIT_PositionOffset")
                .filter(|op| flag(op, "m_bLocalCoords"))
                .and_then(|op| vectors(op, "m_OffsetMin", "m_OffsetMax")),
            fade_out: fade_out
                .and_then(|op| pair(op, "m_flFadeOutTimeMin", "m_flFadeOutTimeMax"))
                .or_else(|| {
                    operator(operators, "C_OP_FadeOutSimple")
                        .and_then(|op| number(op, "m_flFadeOutTime"))
                        .map(|n| [n; 2])
                }),
            fade_out_absolute: fade_out
                .and_then(|op| op.get("m_bProportional"))
                .and_then(|v| v.boolean().ok())
                == Some(false),
            birth_times,
            speed: speed.or_else(|| {
                ring.and_then(|op| pair(op, "m_flInitialSpeedMin", "m_flInitialSpeedMax"))
            }),
            trail_time: authored_range(10),
            max_trail_length: renderer.and_then(|op| number(op, "m_flMaxLength")),
            overbright: renderer.and_then(|op| number(op, "m_flOverbrightFactor")),
            bloom_overbright: renderers
                .iter()
                .find(|op| flag(op, "m_bOnlyRenderInEffectsBloomPass"))
                .and_then(|op| number(op, "m_flOverbrightFactor")),
            render_tint: renderer
                .and_then(|op| op.get("m_vecColorScale"))
                .and_then(vector),
            distance_alpha: (id == "heLens")
                .then(|| {
                    let distance = operator(
                        array(graph, "m_PreEmissionOperators"),
                        "C_OP_DistanceBetweenCPsToCP",
                    )?;
                    let point = number(distance, "m_nOutputCP")?;
                    Some(DistanceAlpha {
                        input: pair(distance, "m_flInputMin", "m_flInputMax")?,
                        output: pair(distance, "m_flOutputMin", "m_flOutputMax")?,
                        curve: field(7)
                            .find(|value| number(value, "m_nControlPoint") == Some(point))
                            .and_then(curve)?,
                    })
                })
                .flatten(),
            fade_size: renderer.and_then(|op| pair(op, "m_flStartFadeSize", "m_flEndFadeSize")),
            light_radius_scale: light_renderer.and_then(|op| {
                number(op, "m_flRadiusMultiplier")
                    .or_else(|| number(op, "m_flRadiusScale"))
                    .or_else(|| number(op, "m_flLightRange"))
            }),
            light_color: light_renderer.and_then(|op| {
                op.get("m_vecColorScale")
                    .and_then(vector)
                    .or_else(|| op.get("m_ColorScale").and_then(vector))
            }),
            light_intensity: light_renderer.and_then(|op| {
                number(op, "m_flIntensity")
                    .or_else(|| number(op, "m_flBrightness"))
                    .or_else(|| number(op, "m_flAlphaScale"))
            }),
            max_particles: graph
                .get("m_nMaxParticles")
                .and_then(|v| v.integer().ok())
                .and_then(|n| u32::try_from(n).ok()),
        }
    }
}

fn array<'a>(value: &'a Kv3Value, key: &str) -> &'a [Kv3Value] {
    value
        .get(key)
        .and_then(|v| v.array().ok())
        .unwrap_or_default()
}

fn class(operator: &Kv3Value) -> &str {
    operator
        .get("_class")
        .and_then(|v| v.string().ok())
        .unwrap_or_default()
}

fn flag(value: &Kv3Value, key: &str) -> bool {
    value
        .get(key)
        .and_then(|v| v.boolean().ok())
        .unwrap_or_default()
}

fn operator<'a>(operations: &'a [Kv3Value], name: &str) -> Option<&'a Kv3Value> {
    operations
        .iter()
        .find(|op| class(op) == name && !flag(op, "m_bDisableOperator"))
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "VPCF fields use finite single precision"
)]
fn scalar(value: &Kv3Value) -> Option<f32> {
    let scalar = match value.get("m_nType").and_then(|v| v.string().ok()) {
        Some("PF_TYPE_LITERAL") => value.get("m_flLiteralValue")?.float().ok()?,
        None => value.float().ok()?,
        _ => return None,
    } as f32;
    scalar.is_finite().then_some(scalar)
}

fn number(value: &Kv3Value, key: &str) -> Option<f32> {
    scalar(value.get(key)?)
}

fn pair(value: &Kv3Value, min: &str, max: &str) -> Option<ParticleRange> {
    Some([number(value, min)?, number(value, max)?])
}

fn float_range(value: &Kv3Value) -> Option<ParticleRange> {
    match value.get("m_nType").and_then(|v| v.string().ok()) {
        Some("PF_TYPE_RANDOM_UNIFORM" | "PF_TYPE_RANDOM_BIASED") => {
            pair(value, "m_flRandomMin", "m_flRandomMax")
        }
        _ => scalar(value).map(|n| [n; 2]),
    }
}

fn vector(value: &Kv3Value) -> Option<ParticleVector> {
    let value = value
        .get("m_LiteralColor")
        .filter(|_| {
            value.get("m_nType").and_then(|v| v.string().ok()) == Some("PVEC_TYPE_LITERAL_COLOR")
        })
        .or_else(|| {
            value.get("m_vLiteralValue").filter(|_| {
                value.get("m_nType").and_then(|v| v.string().ok()) == Some("PVEC_TYPE_LITERAL")
            })
        })
        .unwrap_or(value);
    let [x, y, z] = value.array().ok()?.first_chunk::<3>()?;
    Some([scalar(x)?, scalar(y)?, scalar(z)?])
}

fn vectors(value: &Kv3Value, min: &str, max: &str) -> Option<[ParticleVector; 2]> {
    let min = value.get(min).and_then(vector);
    let max = value.get(max).and_then(vector);
    min.or(max)?;
    Some([min.unwrap_or_default(), max.unwrap_or_default()])
}

fn curve(value: &Kv3Value) -> Option<ParticleCurve> {
    let knots = array(value.get("m_Curve")?, "m_spline")
        .iter()
        .map(|knot| {
            Some([
                number(knot, "x")?,
                number(knot, "y")?,
                number(knot, "m_flSlopeIncoming").unwrap_or(0.0),
                number(knot, "m_flSlopeOutgoing").unwrap_or(0.0),
            ])
        })
        .collect::<Option<Vec<_>>>()?;
    (knots.len() >= 2 && knots.len() <= 64 && knots.array_windows().all(|[a, b]| a[0] < b[0]))
        .then_some(knots)
}
