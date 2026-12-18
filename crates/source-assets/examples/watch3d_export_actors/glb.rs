//! Encodes baked Source 2 actor/weapon geometry and decoded albedo PNGs into glTF 2.0 `.glb`.

use std::collections::HashMap;

use serde_json::{Value, json};
use vibe_cs_source_assets::{
    Encoding, NativeActorMaterial, NativeAlphaMode, NativeSkinnedModel, NativeTexture,
};

use super::{Result, geometry, pose::BakedGeometry};

fn source_to_gltf([x, y, z]: [f32; 3]) -> [f32; 3] {
    [x, z, -y]
}

fn pad(bytes: &mut Vec<u8>, fill: u8) {
    bytes.resize(bytes.len().next_multiple_of(4), fill);
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped normalized RGBA byte"
)]
fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Decodes mip 0 of a `NativeTexture` to tightly packed RGBA8 bytes (`width * height * 4`).
pub(super) fn decode_texture_rgba(texture: &NativeTexture) -> Result<(u32, u32, Vec<u8>)> {
    let mip = texture.mips.first().ok_or("texture has no mips")?;
    let width = mip.width as usize;
    let height = mip.height as usize;
    if width == 0 || height == 0 {
        return Err("empty texture dimensions".into());
    }
    let rgba = match texture.encoding {
        Encoding::Rgba8 => {
            if mip.data.len() < width * height * 4 {
                return Err("truncated Rgba8 texture".into());
            }
            mip.data[..width * height * 4].to_vec()
        }
        Encoding::R8 => {
            if mip.data.len() < width * height {
                return Err("truncated R8 texture".into());
            }
            mip.data[..width * height]
                .iter()
                .flat_map(|&v| [v, v, v, 255])
                .collect()
        }
        Encoding::Bc1 | Encoding::Bc3 | Encoding::Bc4 | Encoding::Bc5 | Encoding::Bc7 => {
            let mut bgra = vec![0_u32; width * height];
            let decoder = match texture.encoding {
                Encoding::Bc1 => texture2ddecoder::decode_bc1,
                Encoding::Bc3 => texture2ddecoder::decode_bc3,
                Encoding::Bc4 => texture2ddecoder::decode_bc4,
                Encoding::Bc5 => texture2ddecoder::decode_bc5,
                Encoding::Bc7 => texture2ddecoder::decode_bc7,
                _ => unreachable!(),
            };
            decoder(&mip.data, width, height, &mut bgra)?;
            let mut out = Vec::with_capacity(width * height * 4);
            for pixel in bgra {
                let [b, g, r, a] = pixel.to_le_bytes();
                out.extend_from_slice(&[r, g, b, a]);
            }
            out
        }
        Encoding::Bc6h => return Err("unsupported HDR BC6H albedo texture".into()),
    };
    Ok((mip.width, mip.height, rgba))
}

/// Encodes RGBA8 pixels into PNG bytes, stripping alpha for opaque materials.
pub(super) fn encode_png(width: u32, height: u32, rgba: &[u8], opaque: bool) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::High);
    if opaque {
        encoder.set_color(png::ColorType::Rgb);
        let mut rgb = Vec::with_capacity((width as usize) * (height as usize) * 3);
        for &[r, g, b, _] in rgba.as_chunks::<4>().0 {
            rgb.extend_from_slice(&[r, g, b]);
        }
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&rgb)?;
        writer.finish()?;
    } else {
        encoder.set_color(png::ColorType::Rgba);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(rgba)?;
        writer.finish()?;
    }
    Ok(out)
}

fn solid_png(tint: [f32; 4], opaque: bool) -> Result<Vec<u8>> {
    let pixel = tint.map(to_u8);
    encode_png(1, 1, &pixel, opaque)
}

fn material_json(mat: &NativeActorMaterial, texture_index: usize) -> Value {
    let mut pbr = json!({
        "baseColorTexture": { "index": texture_index },
        "metallicFactor": mat.metalness.clamp(0.0, 1.0),
        "roughnessFactor": 0.65,
    });
    let tint = mat.tint;
    if tint.iter().any(|&v| (v - 1.0).abs() > 1e-3) {
        pbr["baseColorFactor"] = json!(tint.map(|v| v.clamp(0.0, 1.0)));
    }
    let mut out = json!({
        "pbrMetallicRoughness": pbr,
        "doubleSided": mat.two_sided,
    });
    match mat.alpha_mode {
        NativeAlphaMode::Cutout => {
            out["alphaMode"] = json!("MASK");
            out["alphaCutoff"] = json!(mat.alpha_cutoff.clamp(0.0, 1.0));
        }
        NativeAlphaMode::Blend
        | NativeAlphaMode::Additive
        | NativeAlphaMode::Multiply
        | NativeAlphaMode::Mod2x => {
            out["alphaMode"] = json!("BLEND");
        }
        NativeAlphaMode::Opaque => {}
    }
    out
}

/// Encodes a baked `NativeSkinnedModel` into a self-contained glTF 2.0 `.glb` binary
/// and returns `(manifest_entry, glb_bytes)`.
pub(super) fn encode_model(
    model: &NativeSkinnedModel,
    baked: &BakedGeometry,
    manifest_path: &str,
) -> Result<(Value, Vec<u8>)> {
    if model.draws.is_empty() || baked.positions.is_empty() {
        return Err("model has no drawable geometry".into());
    }

    let mut bin = Vec::new();
    let mut views = Vec::new();
    let mut accessors = Vec::new();
    let mut primitives = Vec::new();
    let mut materials = Vec::new();
    let mut textures = Vec::new();
    let mut images = Vec::new();

    // Map source material index -> glTF material index (deduplicated per model).
    let mut mat_map: HashMap<usize, usize> = HashMap::new();
    // Map (source texture index, opaque) -> glTF image/texture index (deduplicated per model).
    let mut tex_map: HashMap<(usize, bool), usize> = HashMap::new();

    // 1. Build primitives per draw call with compact local vertex ranges.
    for draw in &model.draws {
        let first = draw.first_index as usize;
        let count = draw.index_count as usize;
        if count < 3 || first + count > model.indices.len() {
            continue;
        }
        let Some(src_mat) = model.materials.get(draw.material) else {
            continue;
        };
        // Skip invisible/blend-only helper overlays with zero alpha.
        if src_mat.tint[3] <= 0.01 {
            continue;
        }

        let draw_indices = &model.indices[first..first + count];
        let mut remap: HashMap<u32, u32> = HashMap::new();
        let mut local_pos = Vec::new();
        let mut local_norm = Vec::new();
        let mut local_uv = Vec::new();
        let mut local_idx = Vec::with_capacity(count);
        let mut pos_min = [f32::INFINITY; 3];
        let mut pos_max = [f32::NEG_INFINITY; 3];

        for &[a, b, c] in draw_indices.as_chunks::<3>().0 {
            if a == b || b == c || c == a {
                continue;
            }
            if [a, b, c]
                .iter()
                .any(|&idx| (idx as usize) >= baked.positions.len())
            {
                continue;
            }
            for src_idx in [a, b, c] {
                let next_id = u32::try_from(remap.len())?;
                let local_id = *remap.entry(src_idx).or_insert_with(|| {
                    let idx = src_idx as usize;
                    let pos = source_to_gltf(baked.positions[idx]);
                    let norm = source_to_gltf(baked.normals[idx]);
                    let uv = model.uvs.get(idx).copied().unwrap_or([0.0, 0.0]);
                    for axis in 0..3 {
                        pos_min[axis] = pos_min[axis].min(pos[axis]);
                        pos_max[axis] = pos_max[axis].max(pos[axis]);
                    }
                    local_pos.extend_from_slice(&pos);
                    local_norm.extend_from_slice(&norm);
                    local_uv.extend_from_slice(&uv);
                    next_id
                });
                local_idx.push(local_id);
            }
        }

        if local_idx.is_empty() {
            continue;
        }

        let gltf_mat = if let Some(&id) = mat_map.get(&draw.material) {
            id
        } else {
            let opaque = src_mat.alpha_mode == NativeAlphaMode::Opaque;
            let tex_id = if let Some(src_tex) = src_mat.albedo {
                if let Some(&existing) = tex_map.get(&(src_tex, opaque)) {
                    existing
                } else {
                    let png_bytes = match model.textures.get(src_tex) {
                        Some(tex) => {
                            let (tex_w, tex_h, rgba) = decode_texture_rgba(tex)?;
                            encode_png(tex_w, tex_h, &rgba, opaque)?
                        }
                        None => solid_png(src_mat.tint, opaque)?,
                    };
                    let id =
                        push_image(&mut bin, &mut views, &mut images, &mut textures, &png_bytes);
                    tex_map.insert((src_tex, opaque), id);
                    id
                }
            } else {
                let png_bytes = solid_png(src_mat.tint, opaque)?;
                push_image(&mut bin, &mut views, &mut images, &mut textures, &png_bytes)
            };
            let id = materials.len();
            materials.push(material_json(src_mat, tex_id));
            mat_map.insert(draw.material, id);
            id
        };

        let vcount = remap.len();
        let pos_acc = push_f32_attr(
            &mut bin,
            &mut views,
            &mut accessors,
            &local_pos,
            vcount,
            "VEC3",
            Some((pos_min, pos_max)),
        );
        let norm_acc = push_f32_attr(
            &mut bin,
            &mut views,
            &mut accessors,
            &local_norm,
            vcount,
            "VEC3",
            None,
        );
        let uv_acc = push_f32_attr(
            &mut bin,
            &mut views,
            &mut accessors,
            &local_uv,
            vcount,
            "VEC2",
            None,
        );
        let idx_acc = push_indices(&mut bin, &mut views, &mut accessors, &local_idx);

        primitives.push(json!({
            "attributes": {
                "POSITION": pos_acc,
                "NORMAL": norm_acc,
                "TEXCOORD_0": uv_acc,
            },
            "indices": idx_acc,
            "material": gltf_mat,
        }));
    }

    if primitives.is_empty() {
        return Err("no valid primitives produced".into());
    }

    pad(&mut bin, 0);
    let hand_gltf = source_to_gltf(baked.hand);
    let doc = json!({
        "asset": { "version": "2.0", "generator": "vibe-cs-source-assets" },
        "scene": 0,
        "scenes": [{ "nodes": [0, 1] }],
        "nodes": [
            { "mesh": 0 },
            { "name": "hand", "translation": hand_gltf }
        ],
        "meshes": [{ "primitives": primitives }],
        "materials": materials,
        "textures": textures,
        "images": images,
        "buffers": [{ "byteLength": bin.len() }],
        "bufferViews": views,
        "accessors": accessors,
    });

    // Validate generated glTF structure & extract canonical Source-space bounds.
    let entry = geometry::inspect(&doc, &bin, manifest_path)?;

    let mut json_bytes = serde_json::to_vec(&doc)?;
    pad(&mut json_bytes, b' ');
    let total_len = 28 + json_bytes.len() + bin.len();
    let mut glb = Vec::with_capacity(total_len);
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2_u32.to_le_bytes());
    glb.extend_from_slice(&u32::try_from(total_len)?.to_le_bytes());
    for (tag, chunk) in [(b"JSON", json_bytes), (b"BIN\0", bin)] {
        glb.extend_from_slice(&u32::try_from(chunk.len())?.to_le_bytes());
        glb.extend_from_slice(tag);
        glb.extend_from_slice(&chunk);
    }

    Ok((entry, glb))
}

fn push_image(
    bin: &mut Vec<u8>,
    views: &mut Vec<Value>,
    images: &mut Vec<Value>,
    textures: &mut Vec<Value>,
    png_bytes: &[u8],
) -> usize {
    pad(bin, 0);
    let view_idx = views.len();
    views.push(json!({
        "buffer": 0,
        "byteOffset": bin.len(),
        "byteLength": png_bytes.len(),
    }));
    bin.extend_from_slice(png_bytes);
    let img_idx = images.len();
    images.push(json!({
        "bufferView": view_idx,
        "mimeType": "image/png",
    }));
    let tex_idx = textures.len();
    textures.push(json!({ "source": img_idx }));
    tex_idx
}

fn push_f32_attr(
    bin: &mut Vec<u8>,
    views: &mut Vec<Value>,
    accessors: &mut Vec<Value>,
    values: &[f32],
    count: usize,
    kind: &str,
    bounds: Option<([f32; 3], [f32; 3])>,
) -> usize {
    pad(bin, 0);
    let byte_offset = bin.len();
    bin.extend(values.iter().flat_map(|v| v.to_le_bytes()));
    let byte_length = bin.len() - byte_offset;
    let view_idx = views.len();
    views.push(json!({
        "buffer": 0,
        "byteOffset": byte_offset,
        "byteLength": byte_length,
        "target": 34962,
    }));
    let acc_idx = accessors.len();
    let mut acc = json!({
        "bufferView": view_idx,
        "componentType": 5126,
        "count": count,
        "type": kind,
    });
    if let Some((min, max)) = bounds {
        acc["min"] = json!(min);
        acc["max"] = json!(max);
    }
    accessors.push(acc);
    acc_idx
}

fn push_indices(
    bin: &mut Vec<u8>,
    views: &mut Vec<Value>,
    accessors: &mut Vec<Value>,
    indices: &[u32],
) -> usize {
    pad(bin, 0);
    let byte_offset = bin.len();
    let use_u16 = indices.iter().all(|&i| i < u32::from(u16::MAX));
    let component_type = if use_u16 {
        for &i in indices {
            let v = u16::try_from(i).expect("checked < u16::MAX");
            bin.extend_from_slice(&v.to_le_bytes());
        }
        5123_u32
    } else {
        for &i in indices {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        5125_u32
    };
    let byte_length = bin.len() - byte_offset;
    let view_idx = views.len();
    views.push(json!({
        "buffer": 0,
        "byteOffset": byte_offset,
        "byteLength": byte_length,
        "target": 34963,
    }));
    let acc_idx = accessors.len();
    accessors.push(json!({
        "bufferView": view_idx,
        "componentType": component_type,
        "count": indices.len(),
        "type": "SCALAR",
    }));
    acc_idx
}
