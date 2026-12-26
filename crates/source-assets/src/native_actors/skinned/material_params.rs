//! Source 2 actor/weapon shader parameter extractors and texture cache decoding.

use std::collections::HashMap;

use super::mesh::native_texture;
use crate::{
    Encoding, Kv3Value, NativeTexture, Result, SourceAssetError, decode_vtex_mask_chain, material,
    native_actors::{
        Source, model_invalid,
        skins::SurfaceParams,
        types::{NativeEyeballParams, NativeIronsightOpacity, NativeSkinScattering},
    },
    vtex::{TextureUse, decode_model_rg, decode_vtex_colour_bounded, decode_vtex_linear_chain},
};

/// The alpha test reference of materials that do not set one.
pub(super) const HALF: f32 = 0.5;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum TextureRole {
    Colour,
    Normal,
    Occlusion,
}

impl TextureRole {
    pub(super) fn read(self, bytes: &[u8], edge: u32) -> Result<NativeTexture> {
        let chain = match self {
            Self::Colour => decode_vtex_colour_bounded(bytes, edge)?,
            Self::Normal => decode_model_rg(bytes, edge, TextureUse::NormalRoughness)?,
            Self::Occlusion => match decode_vtex_linear_chain(bytes, edge) {
                Err(SourceAssetError::UnsupportedCompiledTextureFormat(_)) => {
                    // Single-channel masks (BC4/ATI1N, I8) are sampled on `.g` by `actor_pbr.wgsl`
                    // for eye and skin SSS masks and on arbitrary channels for occlusion; expand
                    // to grayscale RGBA8 so `.r == .g == .b` instead of WGSL R8Unorm `(r,0,0,1)`.
                    let mips = decode_vtex_mask_chain(bytes, edge)?
                        .into_iter()
                        .map(|mip| crate::VtexMip {
                            width: mip.width,
                            height: mip.height,
                            data: mip.data.into_iter().flat_map(|v| [v, v, v, 255]).collect(),
                        })
                        .collect();
                    return Ok(native_texture(Encoding::Rgba8, mips));
                }
                other => other?,
            },
        };
        Ok(native_texture(
            Encoding::of_vtex(chain.encoding),
            chain.mips,
        ))
    }
}

/// A draw's material and the texture it names, read once per name.
pub(super) type UvTransform = ([f32; 2], [f32; 2]);

pub(super) fn load_texture(
    source: &Source,
    tex_name: Option<&str>,
    role: TextureRole,
    edge: u32,
    indices: &mut HashMap<(String, TextureRole, u32), usize>,
    textures: &mut Vec<NativeTexture>,
) -> Result<Option<usize>> {
    tex_name
        .map(|tex_name| {
            let entry = indices.entry((tex_name.to_owned(), role, edge));
            Ok(match entry {
                std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let index = textures.len();
                    textures.push(role.read(&source.read(tex_name)?, edge)?);
                    entry.insert(index);
                    index
                }
            })
        })
        .transpose()
}

/// The linear multiplier of a model material's colour on an untinted instance:
/// `g_vColorTint`, unless `F_NOTINT` turns tinting off.
pub(super) fn model_tint(params: &SurfaceParams, shader: &str) -> [f32; 3] {
    if params.enabled("F_NOTINT") {
        return [1.0; 3];
    }
    let names: &[&str] = match shader {
        "csgo_black_unlit" => return [0.0; 3],
        "csgo_glass" => &[],
        "csgo_lightmappedgeneric" => &["g_vColorTint", "g_vLayer1Tint"],
        _ => &["g_vColorTint"],
    };
    let mut tint = [1.0_f32; 3];
    for name in names {
        let value = params.vector(name, [1.0; 3]);
        for (channel, encoded) in tint.iter_mut().zip(value) {
            *channel *= material::srgb_to_linear(encoded.max(0.0));
        }
    }
    tint
}

/// `csgo_weapon.frag.slang` samples its roughness from the red channel of the
/// metalness texture, and remaps its green channel to the authored range.
pub(super) fn weapon_roughness_metalness(params: &SurfaceParams) -> (Option<&str>, [f32; 2], f32) {
    (
        params.texture("g_tMetalness"),
        params.vector("g_vMetalnessRemapRange", [0.0, 0.0]),
        params.vector("g_flMetalnessTransitionBias", [2.0])[0],
    )
}

/// The scope surfaces use two scalar expressions over the same render
/// attribute. The bytecode operands are little-endian float literals.
pub(super) fn ironsight_opacity(data: &Kv3Value) -> Result<Option<NativeIronsightOpacity>> {
    let Some(attributes) = data.get("m_renderAttributesUsed") else {
        return Ok(None);
    };
    if !attributes.array()?.iter().any(|attribute| {
        attribute
            .string()
            .is_ok_and(|name| name == "$ent_ironsight")
    }) {
        return Ok(None);
    }
    let Some(params) = data.get("m_dynamicParams") else {
        return Ok(None);
    };
    for param in params.array()? {
        if param.field("m_name")?.string()? != "g_flOpacityScale" {
            continue;
        }
        // PUSH(1), RENDER_ATTRIBUTE($ent_ironsight), SUB, PUSH(x), operation, END.
        // The attribute token is Source 2's hash of "$ent_ironsight".
        let [
            0x07,
            0,
            0,
            0x80,
            0x3f,
            0x19,
            0xce,
            0xd8,
            0x59,
            0xe2,
            0x14,
            0x07,
            a,
            b,
            c,
            d,
            tail @ ..,
        ] = param.field("m_value")?.blob()?
        else {
            return Err(model_invalid("unsupported ironsight opacity expression"));
        };
        let value = f32::from_le_bytes([*a, *b, *c, *d]);
        return match tail {
            [0x06, 0x15, 0, 0] => Ok(Some(NativeIronsightOpacity::IronsightPower {
                exponent: value,
            })),
            [0x15, 0] => Ok(Some(NativeIronsightOpacity::IronsightScale {
                scale: value,
            })),
            _ => Err(model_invalid("unsupported ironsight opacity operation")),
        };
    }
    Ok(None)
}

pub(super) fn resolve_eyeballs(
    source: &Source,
    shader: &str,
    params: &SurfaceParams,
    edge: u32,
    indices: &mut HashMap<(String, TextureRole, u32), usize>,
    textures: &mut Vec<NativeTexture>,
) -> Result<Option<NativeEyeballParams>> {
    if !params.enabled("F_EYEBALLS") && shader != "csgo_eyeball" {
        return Ok(None);
    }
    let albedo = load_texture(
        source,
        params.texture("g_tEyeAlbedo1"),
        TextureRole::Colour,
        edge,
        indices,
        textures,
    )?;
    let mask = load_texture(
        source,
        params.texture("g_tEyeMask1"),
        TextureRole::Occlusion,
        edge,
        indices,
        textures,
    )?;
    Ok(albedo.zip(mask).map(|(albedo, mask)| NativeEyeballParams {
        albedo,
        mask,
        radius: params.vector("g_flEyeBallRadius1", [0.6])[0],
        iris_size: params.vector("g_flEyeIrisSize1", [1.0])[0],
        pupil_size: params.vector("g_flEyePupilSize1", [0.15])[0],
        hue_shift: params.vector("g_flEyeHueShift1", [0.0])[0],
        saturation: params.vector("g_flEyeSaturation1", [1.0])[0],
        walleye: [
            params.vector("g_flEyeBallWalleyeL1", [0.0])[0],
            -params.vector("g_flEyeBallWalleyeR1", [0.0])[0],
        ],
        point_at_target: params.vector("g_bPointAtEyeTarget1", [1.0])[0] != 0.0,
    }))
}

pub(super) struct CharacterExtras {
    pub(super) anisotropic_gloss: Option<usize>,
    pub(super) spherical_anisotropy: Option<crate::native_actors::NativeSphericalAnisotropy>,
    pub(super) skin_sss: Option<NativeSkinScattering>,
    pub(super) hair: bool,
    pub(super) hair_gloss: [f32; 3],
    pub(super) hair_mask: Option<usize>,
    pub(super) pearlescent_scale: f32,
}

pub(super) fn resolve_character_extras(
    source: &Source,
    shader: &str,
    params: &SurfaceParams,
    edge: u32,
    indices: &mut HashMap<(String, TextureRole, u32), usize>,
    textures: &mut Vec<NativeTexture>,
) -> Result<CharacterExtras> {
    let mut anisotropic_gloss = None;
    let mut spherical_anisotropy = None;
    let mut skin_sss = None;
    if matches!(shader, "csgo_character" | "csgo_weapon") {
        if params.enabled("F_ANISOTROPIC_GLOSS") {
            anisotropic_gloss = load_texture(
                source,
                params.texture("g_tAnisoGloss"),
                // HemiOctAnisoRoughness is a compiler step on the native gloss image.
                TextureRole::Normal,
                edge,
                indices,
                textures,
            )?;
            if anisotropic_gloss.is_some()
                && params.enabled("F_SPHERICAL_PROJECTED_ANISOTROPIC_TANGENTS")
            {
                let pole = params.vector("g_vSphericalAnisotropyPole", [0.0, 0.0, 1.0]);
                spherical_anisotropy = Some(crate::native_actors::NativeSphericalAnisotropy {
                    pole,
                    angle: params.vector("g_vSphericalAnisotropyAngle", [0.0])[0],
                });
            }
        }
        if params.enabled("F_SUBSURFACE_SCATTERING")
            && let (Some(mask), Some(falloff)) = (
                params.texture("g_tSssMask"),
                params.texture("g_tDiffuseFalloff"),
            )
            && let (Some(mask), Some(diffuse_falloff)) = (
                load_texture(
                    source,
                    Some(mask),
                    TextureRole::Occlusion,
                    edge,
                    indices,
                    textures,
                )?,
                load_texture(
                    source,
                    Some(falloff),
                    TextureRole::Colour,
                    edge,
                    indices,
                    textures,
                )?,
            )
        {
            skin_sss = Some(NativeSkinScattering {
                mask,
                diffuse_falloff,
                curvature_scale: params.vector("g_flCurvatureScale", [1.0])[0],
                normal_softness: params.vector("g_vNormalSoftness", [1.0, 0.3, 0.0]),
            });
        }
    }
    let hair = shader == "csgo_character" && params.enabled("F_ANISOTROPIC_HAIR");
    // S_ANISOTROPIC_HAIR transmission mask g_tSssMask.x (w10d1b_char_hair_vrf.vfx:468-471).
    let hair_mask = if hair {
        load_texture(
            source,
            params.texture("g_tSssMask"),
            TextureRole::Occlusion,
            edge,
            indices,
            textures,
        )?
    } else {
        None
    };
    Ok(CharacterExtras {
        anisotropic_gloss,
        spherical_anisotropy,
        skin_sss,
        hair,
        // Defaults from the csgo_character Vulkan feature variable descriptions.
        hair_gloss: [
            params.vector("g_flHairGlossShift", [0.3])[0],
            params.vector("g_flHairGlossRoughnessScale", [1.25])[0],
            params.vector("g_flHairTransmission", [0.3])[0],
        ],
        hair_mask,
        pearlescent_scale: if shader == "csgo_weapon" {
            params.vector("g_flPearlescentScale", [0.0])[0]
        } else {
            0.0
        },
    })
}
