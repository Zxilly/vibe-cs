//! Additional HUD, weapon, and world-effect images from the installed game.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{FORMAT, SpriteSheet, append_sprite, check_texture, read_sheet_with_images};
use crate::{
    Kv3Value, Result, VpkArchive, VtexMip,
    container::{Encoding, Texture},
    decode_vtex_to_browser_image,
    kv3::decode_kv3,
    resource::Resource,
    vtex::{read_vtex_archive_level, read_vtex_archive_rgba_level},
};

struct Asset {
    id: &'static str,
    path: &'static str,
}

const fn asset(id: &'static str, path: &'static str) -> Asset {
    Asset { id, path }
}

const SCOPE_CIRCLE: Asset = asset(
    "scopeCircle",
    "panorama/images/hud/scope/scope_circle_png.vtex_c",
);

const BLOOD_DECAL: Asset = asset(
    "bloodDecal",
    "materials/decals/blood/blood_decals_10_color.0_tga_f846d93.vtex_c",
);
const BLOOD_NORMAL: &str =
    "materials/decals/blood/blood_decals_10_normal_blr.0_tga_ca3f9afa.vtex_c";
const BLOOD_TILE: u32 = 512;

const TEXTURES: &[(Asset, Encoding)] = &[
    (SCOPE_CIRCLE, Encoding::Rgba8),
    (
        asset(
            "scopeLens",
            "panorama/images/hud/scope/scope_lens_tga.vtex_c",
        ),
        Encoding::Rgba8,
    ),
    (
        asset(
            "scopeLineBlur",
            "panorama/images/hud/scope/scope_line_blur_tga.vtex_c",
        ),
        Encoding::Rgba8,
    ),
    (
        asset("tracer", "materials/effects/spark.vtex_c"),
        Encoding::Rgba8,
    ),
    (
        asset(
            "molotovScorch",
            "materials/decaltests/molotovscorch_tga_1dd246a4.vtex_c",
        ),
        Encoding::Bc7,
    ),
    (
        asset(
            "heScorch",
            "materials/decals/scorch1_color_tga_46cbff9b.vtex_c",
        ),
        Encoding::Bc7,
    ),
    (BLOOD_DECAL, Encoding::Bc7),
    (
        asset(
            "concreteDecal",
            "materials/decals/concrete/shot1_color_tga_84e76f0f.vtex_c",
        ),
        Encoding::Bc7,
    ),
    (
        asset(
            "woodDecal",
            "materials/decals/wood/shot1_color_tga_cca04ada.vtex_c",
        ),
        Encoding::Bc7,
    ),
    (
        asset(
            "metalDecal",
            "materials/decals/metal/bullethole_metal_1_color_psd_dd6383dc.vtex_c",
        ),
        Encoding::Bc7,
    ),
    (
        asset("c4Led", "materials/effects/yellowflare.vtex_c"),
        Encoding::Rgba8,
    ),
    (
        asset("c4Cookie", "materials/effects/c4_bomb_led_cookie.vtex_c"),
        Encoding::Rgba8,
    ),
];

// The first-person roots for AK, sniper, and pistol reference the corresponding
// world particle. Their primary flash renderers share the same packed atlas.
// The compiled SHEET supplies UVs and timing, including for irregular packing.
const SHEETS: &[(Asset, u32, u32)] = &[
    (
        asset(
            "muzzleFire",
            "materials/particle/fire_gas/fire_gas_batch_b_top.vtex_c",
        ),
        2048,
        1,
    ),
    (
        asset("muzzleFlame", "materials/particle/flames/flame_omni.vtex_c"),
        1024,
        1,
    ),
    (
        asset(
            "muzzleAlternate",
            "materials/particle/simulated/steam/wispy_steam_burst_b.vtex_c",
        ),
        1024,
        1,
    ),
    (
        asset(
            "muzzleSmoke",
            "materials/particle/smoke/smokeburst/smokeloop_i_0_sc_hardedge.vtex_c",
        ),
        1024,
        2,
    ),
    (
        asset("impactSpark", "materials/particle/sparks/sparks.vtex_c"),
        256,
        1,
    ),
    (
        asset(
            "impactDust",
            "materials/particle/smoke/smokeburst/smokeloop_i_0_sc.vtex_c",
        ),
        1024,
        2,
    ),
    (
        asset(
            "bloodSpray",
            "materials/particle/fluids/blood/blood_spray_multi.vtex_c",
        ),
        2048,
        2,
    ),
    (
        asset("headshot", "materials/particle/headshot/headshot.vtex_c"),
        1024,
        4,
    ),
];

// Select the graphs already represented by the replay's utility and combat
// layers. Each profile keeps only the particle fields those layers sample.
const PARTICLE_GRAPHS: &[(&str, &str)] = &[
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
];

type Range = [f32; 2];
type Vector = [f32; 3];
type Curve = Vec<[f32; 4]>;

#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct ParticleProfiles(BTreeMap<String, ParticleProfile>);

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ParticleProfile {
    life: Option<Range>,
    radius: Option<Range>,
    alpha: Option<Range>,
    color: Option<[Vector; 2]>,
    color_fade: Option<Vector>,
    color_fade_window: Option<Range>,
    radius_curve: Option<Curve>,
    frame_curve: Option<Curve>,
    life_curve: Option<Range>,
    radius_scale: Option<f32>,
    growth: Option<[f32; 3]>,
    gravity: Option<Vector>,
    drag: Option<f32>,
    velocity: Option<[Vector; 2]>,
    offset: Option<[Vector; 2]>,
    fade_out: Option<Range>,
    fade_out_absolute: bool,
    birth_times: Vec<f32>,
    speed: Option<Range>,
    trail_time: Option<Range>,
    max_trail_length: Option<f32>,
    overbright: Option<f32>,
    bloom_overbright: Option<f32>,
    render_tint: Option<Vector>,
    distance_alpha: Option<DistanceAlpha>,
}

#[derive(Serialize, Deserialize)]
struct DistanceAlpha {
    input: Range,
    output: Range,
    curve: Curve,
}

impl ParticleProfiles {
    pub(super) fn read(package: &VpkArchive) -> Result<Self> {
        let mut profiles = BTreeMap::new();
        for &(id, resource) in PARTICLE_GRAPHS {
            let bytes = package.read(&format!("{resource}.vpcf_c"))?;
            let graph = decode_kv3(Resource::parse(&bytes)?.required(*b"DATA")?.data)
                .map_err(|error| FORMAT.invalid(format_args!("{resource}: {error}")))?;
            profiles.insert(id.to_owned(), ParticleProfile::read(id, &graph));
        }
        let profiles = Self(profiles);
        profiles.check()?;
        Ok(profiles)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn check(&self) -> Result<()> {
        if !self.is_empty()
            && (self.0.len() != PARTICLE_GRAPHS.len()
                || PARTICLE_GRAPHS
                    .iter()
                    .any(|(id, _)| !self.0.contains_key(*id)))
        {
            return Err(FORMAT.invalid("unexpected authored particle profiles"));
        }
        Ok(())
    }
}

impl ParticleProfile {
    fn read(id: &str, graph: &Kv3Value) -> Self {
        let initializers = array(graph, "m_Initializers");
        let operators = array(graph, "m_Operators");
        let emitters = array(graph, "m_Emitters");
        let renderers = array(graph, "m_Renderers");
        let renderer = renderers.iter().find(|op| {
            matches!(class(op), "C_OP_RenderSprites" | "C_OP_RenderTrails")
                && !flag(op, "m_bOnlyRenderInEffectsBloomPass")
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
        let velocity = |class| {
            operator(initializers, class).and_then(|op| {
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
            frame_curve: operators
                .iter()
                .filter(|op| {
                    class(op) == "C_OP_SetFloat" && number(op, "m_nOutputField") == Some(38.0)
                })
                .find_map(|op| op.get("m_InputValue").and_then(curve)),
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

fn pair(value: &Kv3Value, min: &str, max: &str) -> Option<Range> {
    Some([number(value, min)?, number(value, max)?])
}

fn float_range(value: &Kv3Value) -> Option<Range> {
    match value.get("m_nType").and_then(|v| v.string().ok()) {
        Some("PF_TYPE_RANDOM_UNIFORM" | "PF_TYPE_RANDOM_BIASED") => {
            pair(value, "m_flRandomMin", "m_flRandomMax")
        }
        _ => scalar(value).map(|n| [n; 2]),
    }
}

fn vector(value: &Kv3Value) -> Option<Vector> {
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

fn vectors(value: &Kv3Value, min: &str, max: &str) -> Option<[Vector; 2]> {
    let min = value.get(min).and_then(vector);
    let max = value.get(max).and_then(vector);
    min.or(max)?;
    Some([min.unwrap_or_default(), max.unwrap_or_default()])
}

fn curve(value: &Kv3Value) -> Option<Curve> {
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

#[derive(Serialize, Deserialize)]
pub(super) struct NativeSprites {
    textures: BTreeMap<String, Texture>,
    sheets: BTreeMap<String, SpriteSheet>,
}

impl NativeSprites {
    pub(super) fn read(package: &VpkArchive, pixels: &mut Vec<u8>) -> Result<Self> {
        let mut textures = BTreeMap::new();
        let mut sheets = BTreeMap::new();
        for (asset, encoding) in TEXTURES {
            let level = if asset.id == SCOPE_CIRCLE.id {
                read_png(package, asset.path)?
            } else if asset.id == BLOOD_DECAL.id {
                read_blood_atlas(package)?
            } else {
                let level = match encoding {
                    Encoding::Bc7 => read_vtex_archive_level(package, asset.path, u32::MAX)?,
                    _ => read_vtex_archive_rgba_level(package, asset.path, u32::MAX)?,
                };
                if *encoding == Encoding::Bc7 && level.format != 20 {
                    return Err(FORMAT.invalid(format_args!("expected BC7 in {}", asset.path)));
                }
                VtexMip {
                    width: level.width,
                    height: level.height,
                    data: level.data,
                }
            };
            textures.insert(
                asset.id.to_owned(),
                append_sprite(pixels, *encoding, [level]),
            );
        }
        for (asset, max_edge, images) in SHEETS {
            let sheet = read_sheet_with_images(package, asset.path, *max_edge, *images, pixels)
                .map_err(|error| FORMAT.invalid(format_args!("{}: {error}", asset.path)))?;
            sheets.insert(asset.id.to_owned(), sheet);
        }
        Ok(Self { textures, sheets })
    }

    pub(super) fn check(&self, pixels: &[u8], mut end: usize) -> Result<usize> {
        if self.textures.len() != TEXTURES.len() || self.sheets.len() != SHEETS.len() {
            return Err(FORMAT.invalid("wrong number of native assets"));
        }
        for (asset, encoding) in TEXTURES {
            let texture = self
                .textures
                .get(asset.id)
                .ok_or_else(|| FORMAT.invalid(asset.id))?;
            if texture.mips.len() != 1 {
                return Err(FORMAT.invalid("expected a single native texture level"));
            }
            let mip = &texture.mips[0];
            if asset.id == BLOOD_DECAL.id
                && mip.width >= BLOOD_TILE
                && (mip.width, mip.height) != (BLOOD_TILE * 2, BLOOD_TILE)
            {
                return Err(FORMAT.invalid("expected paired blood color and normal tiles"));
            }
            end = check_texture(texture, pixels, end, 1024, *encoding)?;
        }
        for (asset, max_edge, _) in SHEETS {
            let sheet = self
                .sheets
                .get(asset.id)
                .ok_or_else(|| FORMAT.invalid(asset.id))?;
            if sheet.texture.mips.len() != 1 {
                return Err(FORMAT.invalid("expected a single native atlas level"));
            }
            end = sheet.check(pixels, end, *max_edge, Encoding::Bc3)?;
        }
        Ok(end)
    }

    #[cfg(test)]
    pub(super) fn fixture(pixels: &mut Vec<u8>) -> Self {
        let level = |encoding: Encoding| VtexMip {
            width: 4,
            height: 4,
            data: vec![0; encoding.level_bytes(4, 4)],
        };
        let textures = TEXTURES
            .iter()
            .map(|(asset, encoding)| {
                (
                    asset.id.to_owned(),
                    append_sprite(pixels, *encoding, [level(*encoding)]),
                )
            })
            .collect();
        let sheets = SHEETS
            .iter()
            .map(|(asset, _, _)| {
                (
                    asset.id.to_owned(),
                    SpriteSheet {
                        texture: append_sprite(pixels, Encoding::Bc3, [level(Encoding::Bc3)]),
                        sequences: super::read_sequences(&super::tests::sheet(), 1).unwrap(),
                    },
                )
            })
            .collect();
        Self { textures, sheets }
    }

    #[cfg(test)]
    pub(super) fn first_offset(&self) -> usize {
        self.textures[TEXTURES[0].0.id].mips[0].offset
    }

    #[cfg(test)]
    pub(super) fn print_report(&self) {
        let print = |asset: &Asset, texture: &Texture, frames: &[usize]| {
            let level = &texture.mips[0];
            println!(
                "{}: {} | {}x{} | {:?} | {} bytes | frames {frames:?}",
                asset.id, asset.path, level.width, level.height, texture.encoding, level.length
            );
        };
        for (asset, _) in TEXTURES {
            print(asset, &self.textures[asset.id], &[1]);
        }
        for (asset, _, _) in SHEETS {
            let sheet = &self.sheets[asset.id];
            let frames = sheet
                .sequences
                .iter()
                .map(|sequence| sequence.frames.len())
                .collect::<Vec<_>>();
            print(asset, &sheet.texture, &frames);
        }
    }
}

fn read_blood_atlas(package: &VpkArchive) -> Result<VtexMip> {
    let level = |path| {
        let mip = read_vtex_archive_level(package, path, BLOOD_TILE)?;
        if (mip.format, mip.width, mip.height) != (20, BLOOD_TILE, BLOOD_TILE) {
            return Err(FORMAT.invalid(format_args!("expected a 512-square BC7 mip in {path}")));
        }
        Ok(mip.data)
    };
    let color = level(BLOOD_DECAL.path)?;
    let normal = level(BLOOD_NORMAL)?;
    // Join block rows without decoding or recompressing either authored mip.
    // VSPR v7 still carries a single bloodDecal BC7 texture.
    let row_len = (BLOOD_TILE / 4 * 16) as usize;
    let mut data = Vec::with_capacity(color.len() + normal.len());
    for (left, right) in color
        .chunks_exact(row_len)
        .zip(normal.chunks_exact(row_len))
    {
        data.extend_from_slice(left);
        data.extend_from_slice(right);
    }
    Ok(VtexMip {
        width: BLOOD_TILE * 2,
        height: BLOOD_TILE,
        data,
    })
}

fn read_png(package: &VpkArchive, path: &str) -> Result<VtexMip> {
    let image = decode_vtex_to_browser_image(&package.read(path)?)?;
    let mut decoder = png::Decoder::new(std::io::Cursor::new(image.bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|error| FORMAT.invalid(error))?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| FORMAT.invalid("scope PNG size"))?;
    let mut data = vec![0; size];
    let frame = reader
        .next_frame(&mut data)
        .map_err(|error| FORMAT.invalid(error))?;
    let data = match frame.color_type {
        png::ColorType::Rgba => data,
        png::ColorType::Rgb => data
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|[r, g, b]| [*r, *g, *b, 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => data
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|[v, a]| [*v, *v, *v, *a])
            .collect(),
        png::ColorType::Grayscale => data.into_iter().flat_map(|v| [v, v, v, 255]).collect(),
        png::ColorType::Indexed => return Err(FORMAT.invalid("unexpanded scope PNG palette")),
    };
    Ok(VtexMip {
        width: frame.width,
        height: frame.height,
        data,
    })
}
