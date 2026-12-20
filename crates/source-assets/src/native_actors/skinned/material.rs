//! Material resolution and texture baking for assembled CS2 actor and weapon meshes.

use std::collections::HashMap;

use super::{
    material_params::{
        HALF, TextureRole, UvTransform, ironsight_opacity, load_texture, model_tint,
        resolve_character_extras, resolve_eyeballs, weapon_roughness_metalness,
    },
    mesh::{baked_levels, native_texture},
    surface_features,
};
use crate::{
    AlphaMode, Encoding, NativeAlphaMode, NativeTexture, Result, decode_vtex_mip_chain,
    material::{self, ResolvedMaterial},
    native_actors::{
        Source, VIEWMODEL_EDGE, model_invalid,
        skins::{
            PaintBake, SurfaceParams, character_surface, surface_mips, texture::linear_to_srgb,
            weapon_surface,
        },
        stickers::{self, Sticker},
        types::{NativeActorMaterial, NativeIronsightOpacity, NativeWeaponLabel},
    },
    resource::Resource,
};

#[allow(
    clippy::too_many_arguments,
    clippy::float_cmp,
    reason = "one material bake shares the caller's texture index and output"
)]
pub(super) fn material_of(
    source: &Source,
    name: &str,
    instance_tint: [f32; 4],
    edge: u32,
    mut bake: Option<PaintBake>,
    decals: &[Sticker],
    indices: &mut HashMap<(String, TextureRole, u32), usize>,
    textures: &mut Vec<NativeTexture>,
) -> Result<(NativeActorMaterial, UvTransform)> {
    let data = crate::decode_kv3(
        Resource::parse(&source.read(name)?)?
            .required(*b"DATA")?
            .data,
    )?;
    let surface = match material::resolve(name, Some(&data))? {
        ResolvedMaterial::Surface(surface) => surface,
        ResolvedMaterial::Skip(reason) => {
            return Err(model_invalid(format!("{name} cannot be drawn: {reason:?}")));
        }
    };
    let alpha_mode = NativeAlphaMode::from(surface.alpha);
    let (alpha_cutout, alpha_cutoff) = match surface.alpha {
        AlphaMode::Cutout { reference } => (true, reference.clamp(0.0, 1.0)),
        _ => (false, HALF),
    };
    let is_blend = matches!(
        surface.alpha,
        AlphaMode::Blend | AlphaMode::Additive | AlphaMode::Multiply | AlphaMode::Mod2x
    );
    let uv = (surface.uv_scale, surface.uv_offset);
    let params = match bake.as_mut().and_then(|bake| bake.target.take()) {
        Some(target) => target,
        None => SurfaceParams::read(&data)?,
    };
    let base_tint = model_tint(&params, &surface.shader);
    let linear_tint = std::array::from_fn(|axis| {
        let linear = material::srgb_to_linear(instance_tint[axis]);
        base_tint[axis] * (1.0 + (linear - 1.0) * surface.model_tint_amount)
    });
    let tint = [
        linear_to_srgb(linear_tint[0]),
        linear_to_srgb(linear_tint[1]),
        linear_to_srgb(linear_tint[2]),
        instance_tint[3],
    ];
    let cloth_sheen = (surface.shader == "csgo_character" && params.enabled("F_CLOTH_SHADING"))
        .then(|| {
            let [r, g, b] = params
                .vector("g_flSheenTintColor", [1.0; 3])
                .map(material::srgb_to_linear);
            [r, g, b, params.vector("g_flSheenScale", [0.667])[0]]
        });
    let ironsight_opacity = if is_blend {
        ironsight_opacity(&data)?.or_else(|| {
            let value = surface.opacity * instance_tint[3];
            (value != 1.0).then_some(NativeIronsightOpacity::Constant { value })
        })
    } else {
        None
    };
    let distance_contrast =
        if surface.shader == "csgo_character" && params.enabled("F_DISTANCE_CONTRAST_ADJUSTMENT") {
            let average_albedo = match &surface.color_texture {
                Some(path) => decode_vtex_mip_chain(&source.read(path)?, 4)?.reflectivity,
                None => [1.0; 3],
            };
            let exposure = params.vector("g_fDistanceContrastExposure", [0.6])[0];
            Some([
                average_albedo[0],
                average_albedo[1],
                average_albedo[2],
                exposure,
            ])
        } else {
            None
        };
    let metalness = params.vector("g_flMetalness", [0.0])[0].clamp(0.0, 1.0);
    let reflectance = params.vector("g_flReflectance", [0.04])[0].clamp(0.01, 0.25);
    let label = match name {
        "weapons/models/shared/stattrak/materials/stattrak_module_display.vmat" => {
            Some(NativeWeaponLabel::StatTrak)
        }
        "weapons/models/shared/stattrak/materials/stattrak_module_display_knife.vmat" => {
            Some(NativeWeaponLabel::StatTrakKnife)
        }
        "weapons/models/shared/nametag/materials/nametag_default.vmat" => {
            Some(NativeWeaponLabel::NameTag)
        }
        _ => None,
    };

    let (self_illum, detail) = surface_features::resolve(source, &params, edge, indices, textures)?;
    let base_material = NativeActorMaterial {
        albedo: None,
        normal: None,
        normal_roughness_in_blue: false,
        ao: None,
        ao_channel: 0,
        roughness_metalness: None,
        metalness_range: [0.0, 0.0],
        metalness_transition_bias: 2.0,
        metal_from_albedo_alpha: false,
        cloth_sheen,
        skin_sss: None,
        anisotropic_gloss: None,
        spherical_anisotropy: None,
        hair: false,
        hair_gloss: [0.0; 3],
        hair_mask: None,
        pearlescent_scale: 0.0,
        eyeballs: None,
        distance_contrast,
        self_illum,
        detail,
        alpha_mode,
        alpha_cutout,
        alpha_cutoff,
        additive: surface.alpha == AlphaMode::Additive,
        unlit: params.enabled("F_UNLIT") || surface.shader == "csgo_unlitgeneric",
        two_sided: surface.two_sided,
        metalness,
        reflectance,
        tint,
        linear_tint,
        ironsight_opacity,
        label,
        sticker_finishes: Vec::new(),
    };

    // Accessories can share TEXCOORD2 with their housing or metal clip.
    // Only the authored sticker receptor should receive colour and finish.
    let decals = if surface.shader == "csgo_weapon"
        && alpha_mode == NativeAlphaMode::Opaque
        && params.enabled("F_STICKERS")
    {
        decals
    } else {
        &[]
    };
    let edge = if bake.is_none() && decals.is_empty() {
        edge.min(VIEWMODEL_EDGE)
    } else {
        edge
    };
    let bake_pearlescent = bake.as_ref().map_or(0.0, |paint| paint.pearlescent_scale);
    let paint_edge = bake.as_ref().map_or(edge, |paint| paint.edge);
    if !decals.is_empty() {
        let layer = surface.surface_layers.first();
        let (packed, mut metalness_range, metalness_transition_bias) =
            weapon_roughness_metalness(&params);
        let paint = bake.as_mut().and_then(|paint| paint.surface.take());
        if paint.is_some() {
            metalness_range = [0.0, 1.0];
        }
        let packed = weapon_surface(
            source.package,
            packed,
            layer.and_then(|layer| layer.occlusion.as_deref()),
            paint,
            paint_edge,
        )?;
        let decals = stickers::bake(
            source,
            name,
            surface.color_texture.as_deref(),
            layer.and_then(|layer| layer.normal_roughness.as_deref()),
            params
                .enabled("F_OPAQUE_REFRACT")
                .then(|| {
                    params.texture("g_tOpaqueRefractMask").map(|mask| {
                        (
                            mask,
                            params.vector("g_flRefractOpacity", [0.9])[0].clamp(0.0, 1.0),
                        )
                    })
                })
                .flatten(),
            bake,
            packed,
            metalness_range,
            decals,
            edge,
        )?;
        let index = textures.len();
        textures.extend(
            [decals.colour, decals.normal, decals.surface]
                .map(|bake| native_texture(Encoding::Rgba8, baked_levels(bake))),
        );
        let mut sticker_finishes = Vec::with_capacity(decals.finishes.len());
        for finish in decals.finishes {
            let projection_texture = textures.len();
            textures.push(native_texture(Encoding::Rgba8, finish.projection_mips));
            let kind = match finish.kind {
                stickers::BakedFinishKind::Holo {
                    spectrum_mip,
                    levels,
                    boost_factor,
                    clamp_spectrum,
                } => {
                    let spectrum_texture = textures.len();
                    textures.push(native_texture(Encoding::Rgba8, vec![spectrum_mip]));
                    crate::native_actors::NativeStickerFinishKind::Holo {
                        spectrum_texture,
                        levels,
                        boost_factor,
                        clamp_spectrum,
                    }
                }
                stickers::BakedFinishKind::Glitter {
                    flake_normal_mip,
                    color_mip,
                    albedo_levels,
                    glitter_scale,
                    automatic_pbr,
                } => {
                    let flake_normal_texture = textures.len();
                    textures.push(native_texture(Encoding::Rgba8, vec![flake_normal_mip]));
                    let color_texture = textures.len();
                    textures.push(native_texture(Encoding::Rgba8, vec![color_mip]));
                    crate::native_actors::NativeStickerFinishKind::Glitter {
                        flake_normal_texture,
                        color_texture,
                        albedo_levels,
                        glitter_scale,
                        automatic_pbr,
                    }
                }
            };
            sticker_finishes.push(crate::native_actors::NativeStickerFinish {
                projection_texture,
                sfx_boost: finish.sfx_boost,
                kind,
            });
        }
        let extras =
            resolve_character_extras(source, &surface.shader, &params, edge, indices, textures)?;
        let pearlescent_scale = if bake_pearlescent == 0.0 {
            extras.pearlescent_scale
        } else {
            bake_pearlescent
        };
        return Ok((
            NativeActorMaterial {
                albedo: Some(index),
                normal: Some(index + 1),
                roughness_metalness: Some(index + 2),
                ao: Some(index + 2),
                ao_channel: 2,
                metalness_range: [0.0, 1.0],
                metalness_transition_bias,
                anisotropic_gloss: extras.anisotropic_gloss,
                spherical_anisotropy: extras.spherical_anisotropy,
                skin_sss: extras.skin_sss,
                pearlescent_scale,
                sticker_finishes,
                ..base_material
            },
            uv,
        ));
    }

    let (baked_colour, painted_surface, painted_normal) = if let Some(mut bake) = bake {
        let surface = bake.surface.take();
        let normal = bake.normal.take().map(|normal| {
            let index = textures.len();
            textures.push(native_texture(
                Encoding::Rgba8,
                baked_levels(surface_mips(edge, normal)),
            ));
            index
        });
        let index = textures.len();
        textures.push(native_texture(Encoding::Rgba8, baked_levels(bake)));
        (Some(index), surface, normal)
    } else {
        (None, None, None)
    };

    let colour_index = if baked_colour.is_some() {
        baked_colour
    } else {
        load_texture(
            source,
            surface.color_texture.as_deref(),
            TextureRole::Colour,
            edge,
            indices,
            textures,
        )?
    };
    let layer = surface.surface_layers.first();
    let eyeballs = resolve_eyeballs(source, &surface.shader, &params, edge, indices, textures)?;

    let normal_path = layer.and_then(|layer| layer.normal_roughness.as_deref());
    let ao_path = layer.and_then(|layer| layer.occlusion.as_deref());
    let mut metal_from_albedo_alpha = baked_colour.is_some();

    let (
        normal,
        normal_roughness_in_blue,
        roughness_metalness,
        ao,
        ao_channel,
        metalness_range,
        metalness_transition_bias,
    ) = if surface.shader == "csgo_weapon" {
        let (packed, metalness_range, metalness_transition_bias) =
            weapon_roughness_metalness(&params);
        let normal = load_texture(
            source,
            normal_path,
            TextureRole::Normal,
            edge,
            indices,
            textures,
        )?;
        let painted = painted_surface.is_some();
        let packed = weapon_surface(source.package, packed, ao_path, painted_surface, paint_edge)?
            .map(|bake| {
                let index = textures.len();
                textures.push(native_texture(Encoding::Rgba8, baked_levels(bake)));
                index
            });
        metal_from_albedo_alpha = false;
        (
            normal,
            false,
            packed,
            packed,
            2,
            if painted { [0.0, 1.0] } else { metalness_range },
            metalness_transition_bias,
        )
    } else if surface.shader == "csgo_character" {
        let normal = match painted_normal {
            Some(index) => Some(index),
            None => load_texture(
                source,
                normal_path,
                TextureRole::Normal,
                edge,
                indices,
                textures,
            )?,
        };
        let ao_ch = layer.map_or(0, |l| match l.occlusion_channel {
            crate::map_scene::OcclusionChannel::R => 0,
            crate::map_scene::OcclusionChannel::B => 2,
            crate::map_scene::OcclusionChannel::A => 3,
        });
        let (packed, rim_mask) = if let Some(surface) = painted_surface {
            (surface_mips(edge, surface), None)
        } else {
            let colour = baked_colour.map(|index| textures[index].mips[0].data.as_slice());
            let built = character_surface(
                source.package,
                &data,
                normal_path,
                ao_path,
                ao_ch,
                colour,
                edge,
            )?;
            (built.packed, built.rim_mask)
        };
        let index = textures.len();
        textures.push(native_texture(Encoding::Rgba8, baked_levels(packed)));
        let ao_or_rim = if let Some(rim_mask) = rim_mask {
            let rim_index = textures.len();
            textures.push(native_texture(Encoding::Rgba8, baked_levels(rim_mask)));
            rim_index
        } else {
            index
        };
        // `csgo_character` never uses weapon `metalness_transition_bias`, so carry
        // `g_flAmbientOcclusionMasking` in `[0.0, 0.999]` on that channel.
        let ao_masking = params.vector("g_flAmbientOcclusionMasking", [0.0])[0].clamp(0.0, 0.999);
        (
            normal,
            false,
            Some(index),
            Some(ao_or_rim),
            2,
            [0.0, 1.0],
            ao_masking,
        )
    } else if surface.shader == "csgo_simple_liquid" {
        // Glass keeps its own shader layout: colour A is metalness and the
        // same sample provides its normal (RG) and surface roughness (B).
        let normal = load_texture(
            source,
            params.texture("g_tNormalA"),
            TextureRole::Normal,
            edge,
            indices,
            textures,
        )?;
        metal_from_albedo_alpha = true;
        (normal, normal.is_some(), None, None, 0, [0.0, 0.0], 2.0)
    } else {
        let normal = load_texture(
            source,
            normal_path,
            TextureRole::Normal,
            edge,
            indices,
            textures,
        )?;
        let occlusion = load_texture(
            source,
            ao_path,
            TextureRole::Occlusion,
            edge,
            indices,
            textures,
        )?;
        let ao_ch = layer.map_or(0, |l| match l.occlusion_channel {
            crate::map_scene::OcclusionChannel::R => 0,
            crate::map_scene::OcclusionChannel::B => 2,
            crate::map_scene::OcclusionChannel::A => 3,
        });
        let n_in_b = normal.is_some_and(|index| textures[index].encoding != Encoding::Bc5);
        (normal, n_in_b, None, occlusion, ao_ch, [0.0, 0.0], 2.0)
    };

    let extras =
        resolve_character_extras(source, &surface.shader, &params, edge, indices, textures)?;

    Ok((
        NativeActorMaterial {
            albedo: colour_index,
            normal,
            normal_roughness_in_blue,
            ao,
            ao_channel,
            roughness_metalness,
            metalness_range,
            metalness_transition_bias,
            metal_from_albedo_alpha,
            anisotropic_gloss: extras.anisotropic_gloss,
            spherical_anisotropy: extras.spherical_anisotropy,
            hair: extras.hair,
            hair_gloss: extras.hair_gloss,
            hair_mask: extras.hair_mask,
            pearlescent_scale: if bake_pearlescent == 0.0 {
                extras.pearlescent_scale
            } else {
                bake_pearlescent
            },
            skin_sss: extras.skin_sss,
            eyeballs,
            ..base_material
        },
        uv,
    ))
}
