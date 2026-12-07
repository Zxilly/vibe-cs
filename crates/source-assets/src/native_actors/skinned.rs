//! In-memory CS2 skinned model assembly: joint remapping, welded smooth normals,
//! full Source 2 character/weapon PBR material parameters, paint/glove/sticker
//! baking, and direct conversion into [`NativeSkinnedModel`].

use std::collections::HashMap;

use super::{
    Source, model_invalid,
    skins::{
        PaintBake, SurfaceParams, character_surface,
        texture::linear_to_srgb,
        weapon_surface,
    },
    stickers::{self, Sticker},
    types::{
        NativeActorBone, NativeActorDraw, NativeActorMaterial, NativeBoneTransform,
        NativeEyeballParams, NativeIronsightOpacity, NativeModelAttachment, NativeModelRole,
        NativeSkinScattering, NativeSkinnedModel, NativeWeaponLabel,
    },
};
use crate::{
    AlphaMode, Encoding, Kv3Value, NativeAlphaMode, NativeMip, NativeTexture, Result,
    SourceAssetError, VtexMip, decode_vtex_mask_chain, decode_vtex_mip_chain,
    map_render::{
        model::{Mesh, Model},
        pose::{Bone, Motion, world},
    },
    material::{self, ResolvedMaterial},
    resource::Resource,
    vtex::{TextureUse, decode_model_rg, decode_vtex_linear_chain},
};

const IDENTITY_3X4: [[f32; 4]; 3] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
];

/// In-memory assembled model prior to final normal smoothing and index flattening.
#[derive(Debug)]
pub(super) struct Assembled {
    pub(super) role: NativeModelRole,
    pub(super) model_path: String,
    pub(super) rig: Option<String>,
    pub(super) attachments: Vec<NativeModelAttachment>,
    pub(super) bones: Vec<Bone>,
    /// Per bone, row major 3x4.
    pub(super) inverse_binds: Vec<[[f32; 4]; 3]>,
    pub(super) positions: Vec<[f32; 3]>,
    pub(super) normals: Vec<Option<[f32; 3]>>,
    pub(super) uvs: Vec<[f32; 2]>,
    pub(super) uvs2: Vec<[f32; 2]>,
    pub(super) has_uvs2: bool,
    pub(super) joints: Vec<[u8; 4]>,
    pub(super) weights: Vec<[u8; 4]>,
    pub(super) triangles: Vec<[u32; 3]>,
    pub(super) draws: Vec<NativeActorDraw>,
    pub(super) materials: Vec<NativeActorMaterial>,
    pub(super) textures: Vec<NativeTexture>,
    pub(super) attach_inv_bind: [[f32; 4]; 3],
}

impl Default for Assembled {
    fn default() -> Self {
        Self {
            role: NativeModelRole::ThirdPerson,
            model_path: String::new(),
            rig: None,
            attachments: Vec::new(),
            bones: Vec::new(),
            inverse_binds: Vec::new(),
            positions: Vec::new(),
            normals: Vec::new(),
            uvs: Vec::new(),
            uvs2: Vec::new(),
            has_uvs2: false,
            joints: Vec::new(),
            weights: Vec::new(),
            triangles: Vec::new(),
            draws: Vec::new(),
            materials: Vec::new(),
            textures: Vec::new(),
            attach_inv_bind: IDENTITY_3X4,
        }
    }
}

impl Assembled {
    /// Finalizes assembled geometry, computes welded smooth fallback normals
    /// across seams where authored normals are absent, and produces [`NativeSkinnedModel`].
    pub(super) fn into_model(self) -> NativeSkinnedModel {
        let vertices = self.positions.len();
        let fallback = (self.normals.len() != vertices || self.normals.iter().any(Option::is_none))
            .then(|| smooth_normals(&self.positions, &self.triangles));
        let normals = (0..vertices)
            .map(|vertex| {
                self.normals
                    .get(vertex)
                    .copied()
                    .flatten()
                    .unwrap_or_else(|| fallback.as_ref().expect("missing authored normal")[vertex])
            })
            .collect();
        let bones = self
            .bones
            .into_iter()
            .map(|bone| NativeActorBone {
                name: bone.name,
                parent: bone.parent,
                bind: NativeBoneTransform::from(bone.bind),
            })
            .collect();
        let mut indices = Vec::with_capacity(self.triangles.len() * 3);
        for [a, b, c] in self.triangles {
            indices.push(a);
            indices.push(b);
            indices.push(c);
        }
        let uvs2 = if self.has_uvs2 { self.uvs2 } else { Vec::new() };
        NativeSkinnedModel {
            role: self.role,
            model_path: self.model_path,
            rig: self.rig,
            attachments: self.attachments,
            bones,
            inverse_binds: self.inverse_binds,
            positions: self.positions,
            normals,
            uvs: self.uvs,
            uvs2,
            joints: self.joints,
            weights: self.weights,
            indices,
            draws: self.draws,
            materials: self.materials,
            textures: self.textures,
            attach_inv_bind: self.attach_inv_bind,
        }
    }
}

/// Normals smoothed over vertices that lie at the same position, whatever draw
/// or UV seam split them.
pub(super) fn smooth_normals(positions: &[[f32; 3]], triangles: &[[u32; 3]]) -> Vec<[f32; 3]> {
    let mut places = HashMap::new();
    let mut welded = Vec::new();
    let place = positions
        .iter()
        .map(|position| {
            *places.entry(position.map(f32::to_bits)).or_insert_with(|| {
                welded.push(*position);
                u32::try_from(welded.len() - 1).expect("fewer places than vertices")
            })
        })
        .collect::<Vec<_>>();
    let mut acc = vec![[0.0_f32; 3]; welded.len()];
    for &[a, b, c] in triangles {
        let (Some(&wa), Some(&wb), Some(&wc)) = (
            place.get(a as usize),
            place.get(b as usize),
            place.get(c as usize),
        ) else {
            continue;
        };
        let (pa, pb, pc) = (welded[wa as usize], welded[wb as usize], welded[wc as usize]);
        let ab = [pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]];
        let ac = [pc[0] - pa[0], pc[1] - pa[1], pc[2] - pa[2]];
        let n = [
            ab[1] * ac[2] - ab[2] * ac[1],
            ab[2] * ac[0] - ab[0] * ac[2],
            ab[0] * ac[1] - ab[1] * ac[0],
        ];
        for idx in [wa as usize, wb as usize, wc as usize] {
            acc[idx][0] += n[0];
            acc[idx][1] += n[1];
            acc[idx][2] += n[2];
        }
    }
    for n in &mut acc {
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if len > 1e-6 {
            n[0] /= len;
            n[1] /= len;
            n[2] /= len;
        } else {
            *n = [0.0, 0.0, 1.0];
        }
    }
    place.iter().map(|&at| acc[at as usize]).collect()
}

/// The levels of a bake as a [`VtexMip`] chain.
pub(super) fn baked_levels(bake: PaintBake) -> Vec<VtexMip> {
    bake.mips
        .into_iter()
        .zip(0..)
        .map(|(data, level)| {
            let edge = (bake.edge >> level).max(1);
            VtexMip {
                width: edge,
                height: edge,
                data,
            }
        })
        .collect()
}

fn native_texture(encoding: Encoding, mips: Vec<VtexMip>) -> NativeTexture {
    NativeTexture {
        encoding,
        mips: mips
            .into_iter()
            .map(|m| NativeMip {
                width: m.width,
                height: m.height,
                data: m.data,
            })
            .collect(),
    }
}

/// How a draw's material is drawn: its own colour texture at `edge` or a bake
/// in its place.
pub(super) trait Colour {
    fn bake(&self, material: &str) -> Result<Option<PaintBake>>;

    fn stickers(&self, _material: &str) -> &[Sticker] {
        &[]
    }
}

/// The chosen meshes of a model, each joint on its own model bone or, with
/// `rigid`, every vertex on bone 0.
pub(super) fn assemble(
    source: &Source,
    model: &Model,
    meshes: &[&Mesh],
    rigid: bool,
    edge: u32,
    colour: &impl Colour,
) -> Result<Assembled> {
    assemble_parts(source, model, &[(model, meshes, edge)], rigid, colour)
}

pub(super) fn assemble_parts(
    source: &Source,
    model: &Model,
    parts: &[(&Model, &[&Mesh], u32)],
    rigid: bool,
    colour: &impl Colour,
) -> Result<Assembled> {
    let bones = model.skeleton.clone();
    if bones.is_empty() {
        return Err(model_invalid("model without a skeleton"));
    }
    let bind = bones.iter().map(|bone| bone.bind).collect::<Vec<_>>();
    let bind_world = world(bones.iter().map(|bone| bone.parent), &bind);
    let mut inverse_binds = bind_world
        .iter()
        .map(|motion| motion.inverse().rows())
        .collect::<Vec<_>>();
    let mut assembled = Assembled {
        bones,
        ..Assembled::default()
    };
    let mut materials = HashMap::new();
    let mut textures = HashMap::new();
    for (part, mesh, edge) in parts
        .iter()
        .flat_map(|&(part, meshes, edge)| meshes.iter().map(move |&mesh| (part, mesh, edge)))
    {
        let joint_model = |bone: usize| {
            if std::ptr::eq(part, model) {
                return Ok(bone);
            }
            let name = &part.skeleton[bone].name;
            assembled
                .bones
                .iter()
                .position(|bone| bone.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| model_invalid(format!("attachment joint {name} missing from agent")))
        };
        let joint = |joint: u8| -> Result<u8> {
            let bone = mesh.bones.get(usize::from(joint)).ok_or_else(|| {
                model_invalid(format!("joint {joint} outside mesh {}", mesh.name))
            })?;
            u8::try_from(joint_model(bone.model)?)
                .map_err(|_| model_invalid("more bones than a byte names"))
        };
        if !rigid {
            for bone in &mesh.bones {
                let slot = inverse_binds
                    .get_mut(joint_model(bone.model)?)
                    .ok_or_else(|| model_invalid("joint outside the model's skeleton"))?;
                *slot = bone.inverse_bind;
            }
        }
        for draw in &mesh.draws {
            if draw.triangles.is_empty() || draw.positions.is_empty() {
                continue;
            }
            let base = u32::try_from(assembled.positions.len())
                .map_err(|_| model_invalid("vertex count"))?;
            assembled.positions.extend(&draw.positions);
            assembled
                .normals
                .extend((0..draw.positions.len()).map(|vertex| draw.normals.get(vertex).copied()));
            if draw.second_uvs.len() == draw.positions.len() {
                assembled.has_uvs2 = true;
                assembled.uvs2.extend(&draw.second_uvs);
            } else {
                assembled
                    .uvs2
                    .extend(std::iter::repeat_n([0.0, 0.0], draw.positions.len()));
            }
            let mut uv_transform = None;
            for vertex in 0..draw.positions.len() {
                let (joints, weights) = if rigid {
                    ([0; 4], [255, 0, 0, 0])
                } else {
                    let first = match draw.joints.get(vertex) {
                        Some(&joints) => joints,
                        None => [0; 4],
                    };
                    match draw.weights.get(vertex) {
                        Some(&weights) => {
                            let mut joints = [0; 4];
                            for ((slot, &own), &weight) in
                                joints.iter_mut().zip(&first).zip(&weights)
                            {
                                *slot = if weight == 0 { 0 } else { joint(own)? };
                            }
                            (joints, weights)
                        }
                        None if mesh.bones.is_empty() && draw.joints.is_empty() => {
                            ([0; 4], [255, 0, 0, 0])
                        }
                        None => ([joint(first[0])?; 4], [255, 0, 0, 0]),
                    }
                };
                assembled.joints.push(joints);
                assembled.weights.push(weights);
            }
            let decals = colour.stickers(&draw.material);
            let decorated;
            let undecorated;
            let variants: [(&[[u32; 3]], &[Sticker]); 2] =
                if decals.is_empty() || draw.second_uvs.is_empty() {
                    [(&draw.triangles, &[]), (&[], &[])]
                } else {
                    // UV0 can be reused by charts with no sticker coverage in UV2.
                    // Keep those faces on the undecorated material.
                    (decorated, undecorated) = draw
                        .triangles
                        .iter()
                        .copied()
                        .partition::<Vec<_>, _>(|triangle| {
                            stickers::overlaps_sticker(
                                stickers::sticker_uvs(&draw.second_uvs, *triangle),
                                decals,
                            )
                        });
                    [(&decorated, decals), (&undecorated, &[])]
                };
            let mut resolved = [None; 2];
            let mut shared_paint = None;
            // Materialize the unmarked textures before the sticker variant.
            // The draws below keep the model's original triangle order.
            for (variant, (triangles, decals)) in variants.into_iter().enumerate().rev() {
                if triangles.is_empty() {
                    continue;
                }
                let material_key = (
                    draw.material.as_str(),
                    edge,
                    !decals.is_empty(),
                    draw.tint.map(f32::to_bits),
                );
                let (material, uv) = if let Some(&cached) = materials.get(&material_key) {
                    cached
                } else {
                    let index = assembled.materials.len();
                    let paint = if let Some(paint) = shared_paint.take() {
                        paint
                    } else {
                        let paint = colour.bake(&draw.material)?;
                        if variant == 1 {
                            shared_paint = Some(paint.clone());
                        }
                        paint
                    };
                    let (mat, uv) = material_of(
                        source,
                        &draw.material,
                        draw.tint,
                        edge,
                        paint,
                        decals,
                        &mut textures,
                        &mut assembled.textures,
                    )?;
                    assembled.materials.push(mat);
                    materials.insert(material_key, (index, uv));
                    (index, uv)
                };
                resolved[variant] = Some((material, uv));
            }
            for ((triangles, _), material) in variants.into_iter().zip(resolved) {
                let Some((material, uv)) = material else {
                    continue;
                };
                uv_transform = Some(uv);
                let first_index = u32::try_from(assembled.triangles.len() * 3)
                    .map_err(|_| model_invalid("index count overflow"))?;
                assembled.triangles.extend(
                    triangles
                        .iter()
                        .map(|triangle| triangle.map(|index| index + base)),
                );
                let index_count = u32::try_from(triangles.len() * 3)
                    .map_err(|_| model_invalid("draw index count overflow"))?;
                match assembled.draws.last_mut() {
                    Some(last)
                        if last.material == material
                            && last.first_index + last.index_count == first_index =>
                    {
                        last.index_count += index_count;
                    }
                    _ => assembled.draws.push(NativeActorDraw {
                        first_index,
                        index_count,
                        material,
                    }),
                }
            }
            let (scale, offset) = uv_transform.expect("a nonempty draw has a material");
            for v in 0..draw.positions.len() {
                let raw_uv = draw.uvs.get(v).copied().unwrap_or([0.0, 0.0]);
                assembled.uvs.push([
                    raw_uv[0] * scale[0] + offset[0],
                    raw_uv[1] * scale[1] + offset[1],
                ]);
            }
        }
    }
    if assembled.triangles.is_empty() {
        return Err(model_invalid("nothing to draw"));
    }
    assembled.inverse_binds = inverse_binds;
    Ok(assembled)
}

/// The alpha test reference of materials that do not set one.
const HALF: f32 = 0.5;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum TextureRole {
    Colour,
    Normal,
    Occlusion,
}

impl TextureRole {
    fn read(self, bytes: &[u8], edge: u32) -> Result<NativeTexture> {
        let chain = match self {
            Self::Colour => decode_vtex_mip_chain(bytes, edge)?,
            Self::Normal => decode_model_rg(bytes, edge, TextureUse::NormalRoughness)?,
            Self::Occlusion => match decode_vtex_linear_chain(bytes, edge) {
                Err(SourceAssetError::UnsupportedCompiledTextureFormat(_)) => {
                    return Ok(native_texture(
                        Encoding::R8,
                        decode_vtex_mask_chain(bytes, edge)?,
                    ));
                }
                other => other?,
            },
        };
        Ok(native_texture(Encoding::of_vtex(chain.encoding), chain.mips))
    }
}

/// A draw's material and the texture it names, read once per name.
type UvTransform = ([f32; 2], [f32; 2]);

/// The linear multiplier of a model material's colour on an untinted instance:
/// `g_vColorTint`, unless `F_NOTINT` turns tinting off.
fn model_tint(params: &SurfaceParams, shader: &str) -> [f32; 3] {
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
fn weapon_roughness_metalness(params: &SurfaceParams) -> (Option<&str>, [f32; 2], f32) {
    (
        params.texture("g_tMetalness"),
        params.vector("g_vMetalnessRemapRange", [0.0, 0.0]),
        params.vector("g_flMetalnessTransitionBias", [2.0])[0],
    )
}

/// The scope surfaces use two scalar expressions over the same render
/// attribute. The bytecode operands are little-endian float literals.
fn ironsight_opacity(data: &Kv3Value) -> Result<Option<NativeIronsightOpacity>> {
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
            [0x06, 0x15, 0, 0] => {
                Ok(Some(NativeIronsightOpacity::IronsightPower { exponent: value }))
            }
            [0x15, 0] => Ok(Some(NativeIronsightOpacity::IronsightScale { scale: value })),
            _ => Err(model_invalid("unsupported ironsight opacity operation")),
        };
    }
    Ok(None)
}

#[allow(
    clippy::too_many_arguments,
    clippy::float_cmp,
    reason = "one material bake shares the caller's texture index and output"
)]
fn material_of(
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
    let params = SurfaceParams::read(&data)?;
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
    let cloth_sheen =
        (surface.shader == "csgo_character" && params.enabled("F_CLOTH_SHADING")).then(|| {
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
        eyeballs: None,
        distance_contrast,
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
        sticker_finish_mask: None,
    };

    let decals = if surface.shader == "csgo_weapon" && alpha_mode == NativeAlphaMode::Opaque {
        decals
    } else {
        &[]
    };
    let edge = if bake.is_none() && decals.is_empty() {
        edge.min(super::VIEWMODEL_EDGE)
    } else {
        edge
    };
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
        let sticker_finish_mask = (!decals.finishes.is_empty()).then(|| {
            let mask_index = textures.len();
            textures.extend(
                decals
                    .finishes
                    .into_iter()
                    .map(|levels| native_texture(Encoding::Rgba8, levels)),
            );
            mask_index
        });
        return Ok((
            NativeActorMaterial {
                albedo: Some(index),
                normal: Some(index + 1),
                roughness_metalness: Some(index + 2),
                ao: Some(index + 2),
                ao_channel: 2,
                metalness_range: [0.0, 1.0],
                metalness_transition_bias,
                sticker_finish_mask,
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
                baked_levels(super::skins::surface_mips(edge, normal)),
            ));
            index
        });
        let index = textures.len();
        textures.push(native_texture(Encoding::Rgba8, baked_levels(bake)));
        (Some(index), surface, normal)
    } else {
        (None, None, None)
    };

    let texture = |tex_name: Option<&str>,
                   role: TextureRole,
                   indices: &mut HashMap<_, _>,
                   textures: &mut Vec<NativeTexture>|
     -> Result<Option<usize>> {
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
    };

    let colour_index = if baked_colour.is_some() {
        baked_colour
    } else {
        texture(
            surface.color_texture.as_deref(),
            TextureRole::Colour,
            indices,
            textures,
        )?
    };
    let layer = surface.surface_layers.first();
    let eyeballs = if params.enabled("F_EYEBALLS") || surface.shader == "csgo_eyeball" {
        let albedo = texture(
            params.texture("g_tEyeAlbedo1"),
            TextureRole::Colour,
            indices,
            textures,
        )?;
        let mask = texture(
            params.texture("g_tEyeMask1"),
            TextureRole::Occlusion,
            indices,
            textures,
        )?;
        albedo.zip(mask).map(|(albedo, mask)| NativeEyeballParams {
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
        })
    } else {
        None
    };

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
        let normal = texture(normal_path, TextureRole::Normal, indices, textures)?;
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
            None => texture(normal_path, TextureRole::Normal, indices, textures)?,
        };
        let packed = if let Some(surface) = painted_surface {
            super::skins::surface_mips(edge, surface)
        } else {
            let colour = baked_colour.map(|index| textures[index].mips[0].data.as_slice());
            character_surface(source.package, &data, normal_path, ao_path, colour, edge)?
        };
        let index = textures.len();
        textures.push(native_texture(Encoding::Rgba8, baked_levels(packed)));
        (normal, false, Some(index), Some(index), 2, [0.0, 1.0], 2.0)
    } else if surface.shader == "csgo_simple_liquid" {
        // Glass keeps its own shader layout: colour A is metalness and the
        // same sample provides its normal (RG) and surface roughness (B).
        let normal = texture(
            params.texture("g_tNormalA"),
            TextureRole::Normal,
            indices,
            textures,
        )?;
        metal_from_albedo_alpha = true;
        (normal, normal.is_some(), None, None, 0, [0.0, 0.0], 2.0)
    } else {
        let normal = texture(normal_path, TextureRole::Normal, indices, textures)?;
        let occlusion = texture(ao_path, TextureRole::Occlusion, indices, textures)?;
        let ao_ch = layer.map_or(0, |l| match l.occlusion_channel {
            crate::map_scene::OcclusionChannel::R => 0,
            crate::map_scene::OcclusionChannel::B => 2,
            crate::map_scene::OcclusionChannel::A => 3,
        });
        let n_in_b = normal.is_some_and(|index| textures[index].encoding != Encoding::Bc5);
        (normal, n_in_b, None, occlusion, ao_ch, [0.0, 0.0], 2.0)
    };

    let mut anisotropic_gloss = None;
    let mut spherical_anisotropy = None;
    let mut skin_sss = None;
    if matches!(surface.shader.as_str(), "csgo_character" | "csgo_weapon") {
        if params.enabled("F_ANISOTROPIC_GLOSS") {
            anisotropic_gloss = texture(
                params.texture("g_tAnisoGloss"),
                // HemiOctAnisoRoughness is a compiler step on the native gloss image.
                TextureRole::Normal,
                indices,
                textures,
            )?;
            if anisotropic_gloss.is_some()
                && params.enabled("F_SPHERICAL_PROJECTED_ANISOTROPIC_TANGENTS")
            {
                let [x, y, z] = params.vector("g_vSphericalAnisotropyPole", [0.0, 0.0, 1.0]);
                spherical_anisotropy = Some([
                    x,
                    y,
                    z,
                    params.vector("g_vSphericalAnisotropyAngle", [0.0])[0],
                ]);
            }
        }
        if params.enabled("F_SUBSURFACE_SCATTERING")
            && let (Some(mask), Some(falloff)) = (
                params.texture("g_tSssMask"),
                params.texture("g_tDiffuseFalloff"),
            )
            && let (Some(mask), Some(diffuse_falloff)) = (
                texture(Some(mask), TextureRole::Occlusion, indices, textures)?,
                texture(Some(falloff), TextureRole::Colour, indices, textures)?,
            )
        {
            skin_sss = Some(NativeSkinScattering {
                mask,
                diffuse_falloff,
                curvature_scale: params.vector("g_flCurvatureScale", [1.0])[0],
                normal_softness: params.vector("g_vNormalSoftness", [0.0; 3]),
            });
        }
    }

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
            anisotropic_gloss,
            spherical_anisotropy,
            skin_sss,
            eyeballs,
            ..base_material
        },
        uv,
    ))
}

/// The inverse of a bone's bind world matrix in row-major 3x4 Source space.
pub(super) fn inverse_bind_world_rows(bones: &[Bone], bone: usize) -> [[f32; 4]; 3] {
    let bind = bones.iter().map(|bone| bone.bind).collect::<Vec<_>>();
    let placed: Motion = world(bones.iter().map(|bone| bone.parent), &bind)[bone];
    placed.inverse().rows()
}
