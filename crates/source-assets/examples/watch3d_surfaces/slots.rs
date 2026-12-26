use super::Result;
use meshoptimizer_rs::{Workspace, codec::decode_vertex_buffer};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
};
use vibe_cs_source_assets::{NativeBlend, NativeMapScene, NativeMaterial};

fn size(v: &Value) -> Result<usize> {
    Ok(usize::try_from(v.as_u64().ok_or("missing glTF index")?)?)
}

fn matches(material: &NativeMaterial, gltf: &Value) -> bool {
    if gltf["name"] != material.shader {
        return false;
    }
    if let Some(NativeBlend::Height { layers, .. }) = &material.blend {
        let Some(tones) = gltf["extras"]["tones"].as_array() else {
            return false;
        };
        return tones.len() == layers.len()
            && tones.iter().zip(layers).all(|(t, l)| {
                t.as_array().is_some_and(|row| {
                    row.iter()
                        .zip(l.tinted)
                        .all(|(a, b)| a.as_f64().is_some_and(|x| (x - f64::from(b)).abs() < 1e-5))
                })
            });
    }
    true
}

// Package updates can reorder, add or split batches. Match across revisions
// by sampling world positions, never by trusting a native material index.
pub(super) fn resolve(scene: &NativeMapScene, dir: &Path) -> Result<Vec<Option<usize>>> {
    let gltf: Value = serde_json::from_slice(&fs::read(dir.join("scene.gltf"))?)?;
    let materials = gltf["materials"]
        .as_array()
        .ok_or("missing glTF materials")?;
    let mut counts = vec![0; materials.len()];
    let mut positions = HashMap::<[u32; 3], Vec<usize>>::new();
    let mut current = None;
    let mut bytes = Vec::new();
    let mut workspace = Workspace::default();
    for primitive in gltf["meshes"][0]["primitives"]
        .as_array()
        .ok_or("missing map primitives")?
    {
        let slot = size(&primitive["material"])?;
        if counts[slot] >= 32 {
            continue;
        }
        let pos = &gltf["accessors"][size(&primitive["attributes"]["POSITION"])?];
        let ext = &gltf["bufferViews"][size(&pos["bufferView"])?]["extensions"]["EXT_meshopt_compression"];
        let buffer = size(&ext["buffer"])?;
        if current != Some(buffer) {
            bytes = fs::read(
                dir.join(
                    gltf["buffers"][buffer]["uri"]
                        .as_str()
                        .ok_or("missing glTF buffer")?,
                ),
            )?;
            current = Some(buffer);
        }
        let offset = size(&ext["byteOffset"])?;
        let stride = size(&ext["byteStride"])?;
        let count = size(&ext["count"])?;
        let data = decode_vertex_buffer(
            count,
            stride,
            &bytes[offset..offset + size(&ext["byteLength"])?],
            &mut workspace,
        )?;
        for vertex in data.chunks_exact(stride).step_by(count.div_ceil(32)) {
            let key = std::array::from_fn(|i| {
                u32::from_le_bytes(vertex[4 * i..][..4].try_into().unwrap())
            });
            let ids = positions.entry(key).or_default();
            if !ids.contains(&slot) {
                ids.push(slot);
                counts[slot] += 1;
            }
        }
    }
    let mut votes = vec![HashMap::new(); materials.len()];
    // UV and normal seams duplicate vertices. Give each distinct sample
    // only one vote per native material, including across split batches.
    let mut seen = HashSet::new();
    for batch in &scene.batches {
        let mat = &scene.materials[batch.material];
        for p in &batch.positions {
            let Some(ids) = positions.get(&p.map(f32::to_bits)) else {
                continue;
            };
            for &id in ids {
                if seen.insert((id, batch.material, p.map(f32::to_bits)))
                    && matches(mat, &materials[id])
                {
                    *votes[id].entry(batch.material).or_insert(0) += 1;
                }
            }
        }
    }
    Ok(votes
        .into_iter()
        .zip(counts)
        .map(|(histogram, n)| best(&histogram, n))
        .collect())
}

fn best(votes: &HashMap<usize, usize>, samples: usize) -> Option<usize> {
    let (&id, &count) = votes.iter().max_by_key(|(_, n)| **n)?;
    // Prefer leaving a surface unmodified over assigning a neighbouring finish.
    (count >= samples.div_ceil(2) && count * 2 > votes.values().sum()).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ambiguous_matches_are_not_bound_by_index() {
        assert_eq!(best(&HashMap::from([(7, 24), (2, 2)]), 32), Some(7));
        assert_eq!(best(&HashMap::from([(2, 16), (3, 16)]), 32), None);
        assert_eq!(best(&HashMap::from([(7, 3)]), 32), None);
    }
}
