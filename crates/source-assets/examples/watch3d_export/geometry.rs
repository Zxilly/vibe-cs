use super::{Result, bounds::Bounds, gltf::Writer, material};
use meshoptimizer_rs::{
    Workspace,
    codec::{IndexEncoding, VertexEncoding, encode_index_buffer, encode_vertex_buffer},
};
use rayon::prelude::*;
use serde_json::json;
use vibe_cs_source_assets::{NativeBatch, NativeMapScene, NativeMaterial};

pub(super) fn prepare(scene: &mut NativeMapScene) {
    // Invert the rigid transform removed by map_render/props.rs at extraction.
    for prop in &mut scene.dynamic_props {
        let [(sp, cp), (sy, cy), (sr, cr)] = prop.initial_angles.map(|a| a.to_radians().sin_cos());
        let axes = [
            [cp * cy, cp * sy, -sp],
            [sr * sp * cy - cr * sy, sr * sp * sy + cr * cy, sr * cp],
            [cr * sp * cy + sr * sy, cr * sp * sy - sr * cy, cr * cp],
        ];
        let rotate = |[x, y, z]: [f32; 3]| {
            std::array::from_fn::<_, 3, _>(|i| axes[0][i] * x + axes[1][i] * y + axes[2][i] * z)
        };
        for b in &mut prop.batches {
            for p in &mut b.positions {
                let r = rotate(*p);
                *p = std::array::from_fn(|i| r[i] + prop.pivot_origin[i]);
            }
            for n in &mut b.normals {
                *n = rotate(*n);
            }
        }
    }
    scene
        .batches
        .par_iter_mut()
        .chain(
            scene
                .dynamic_props
                .par_iter_mut()
                .flat_map_iter(|p| &mut p.batches),
        )
        .for_each(|b| {
            if b.normals.is_empty() {
                b.normals.resize(b.positions.len(), [0.; 3]);
                for &tri in b.indices.as_chunks::<3>().0 {
                    let [origin, c, d] = tri.map(|i| b.positions[i as usize]);
                    let face = std::array::from_fn::<_, 3, _>(|i| {
                        let j = (i + 1) % 3;
                        let k = (i + 2) % 3;
                        (c[j] - origin[j]) * (d[k] - origin[k])
                            - (c[k] - origin[k]) * (d[j] - origin[j])
                    });
                    for i in tri {
                        for (n, v) in b.normals[i as usize].iter_mut().zip(face) {
                            *n += v;
                        }
                    }
                }
            }
            for n in &mut b.normals {
                let len = n.iter().map(|v| v * v).sum::<f32>().sqrt();
                *n = if len > 0. {
                    n.map(|v| v / len)
                } else {
                    [0., 0., 1.]
                };
            }
        });
}

struct Stream {
    fields: Vec<(&'static str, usize)>,
    stride: usize,
    bytes: Vec<u8>,
}

impl Stream {
    fn new(
        fields: Vec<(&'static str, usize)>,
        bytes: &[u8],
        count: usize,
        work: &mut Workspace,
    ) -> Result<Self> {
        let stride = bytes.len() / count;
        let bytes = encode_vertex_buffer(bytes, count, stride, VertexEncoding::new(0, 2)?, work)?;
        Ok(Self {
            fields,
            stride,
            bytes,
        })
    }
}

struct Primitive {
    bounds: Bounds,
    vertices: usize,
    indices: usize,
    index_data: Vec<u8>,
    floats: Stream,
    normals: Stream,
    bytes: Stream,
}

fn pack(
    batch: &NativeBatch,
    m: &NativeMaterial,
    ids: &[usize],
    indices: &[u32],
) -> Result<Primitive> {
    let mut bounds = Bounds::default();
    let n = ids.len();
    let mut floats = Vec::with_capacity(n * 12);
    let mut bytes = Vec::with_capacity(n * 12);
    let mut normals = Vec::with_capacity(n * 4);
    let sample = material::uvs(batch, ids[0], m);
    let mut fields = vec![("POSITION", 3), ("TEXCOORD_0", 2), ("TEXCOORD_1", 2)];
    if sample.normal.is_some() {
        fields.push(("TEXCOORD_2", 2));
    }
    if sample.ao.is_some() {
        fields.push((
            if sample.normal.is_some() {
                "TEXCOORD_3"
            } else {
                "TEXCOORD_2"
            },
            2,
        ));
    }
    if sample.layers.is_some() {
        fields.push(("_LAYERS", 4));
    }
    for &i in ids {
        let uv = material::uvs(batch, i, m);
        bounds.extend(batch.positions[i]);
        floats.extend(batch.positions[i]);
        #[allow(
            clippy::cast_possible_truncation,
            reason = "unit normal packed as SNORM8"
        )]
        normals.extend(batch.normals[i].map(|v| (v * 127.).round() as i8));
        normals.push(0);
        // Retain four fractional bits per texel at 256px, including tiled UVs.
        let tiled = |v: f32| (v * 4096.).round() / 4096.;
        floats.extend(uv.base.map(tiled));
        floats.extend(batch.lightmap_uvs.get(i).copied().unwrap_or_default());
        if let Some(normal) = uv.normal {
            floats.extend(normal.map(tiled));
        }
        if let Some(ao) = uv.ao {
            floats.extend(ao.map(tiled));
        }
        if let Some(layers) = uv.layers {
            floats.extend(layers.map(tiled));
        }
        bytes.extend(material::tint(m, batch.tints[i]));
        bytes.extend(batch.vlight.get(i).copied().unwrap_or([0, 0, 0, 255]));
        bytes.extend(batch.paint.get(i).copied().unwrap_or_default());
    }
    let mut work = Workspace::default();
    Ok(Primitive {
        bounds,
        vertices: n,
        indices: indices.len(),
        index_data: encode_index_buffer(indices, IndexEncoding::DEFAULT, &mut work)?,
        floats: Stream::new(fields, bytemuck::cast_slice(&floats), n, &mut work)?,
        normals: Stream::new(
            vec![("NORMAL", 3)],
            bytemuck::cast_slice(&normals),
            n,
            &mut work,
        )?,
        bytes: Stream::new(
            vec![("COLOR_0", 4), ("_VLIGHT", 4), ("_PAINT", 4)],
            &bytes,
            n,
            &mut work,
        )?,
    })
}

// Remap only identical Source indices. Position welding destroys UV and shading seams.
fn primitives(batch: &NativeBatch, m: &NativeMaterial) -> Result<Vec<Primitive>> {
    let mut output = Vec::new();
    let mut remap = vec![u32::MAX; batch.positions.len()];
    let mut ids = Vec::new();
    let mut indices = Vec::new();
    for triangle in batch.indices.as_chunks::<3>().0 {
        if ids.len() + 3 > u16::MAX as usize || indices.len() >= 3_000_000 {
            output.push(pack(batch, m, &ids, &indices)?);
            for i in ids.drain(..) {
                remap[i] = u32::MAX;
            }
            indices.clear();
        }
        for &index in triangle {
            let i = index as usize;
            if remap[i] == u32::MAX {
                remap[i] = ids.len().try_into()?;
                ids.push(i);
            }
            indices.push(remap[i]);
        }
    }
    output.push(pack(batch, m, &ids, &indices)?);
    Ok(output)
}

pub(super) fn write(
    writer: &mut Writer,
    batches: &[&NativeBatch],
    materials: &[NativeMaterial],
) -> Result<()> {
    let packed = batches
        .par_iter()
        .map(|b| primitives(b, &materials[b.material]))
        .collect::<Result<Vec<_>>>()?;
    for (material, group) in packed.into_iter().enumerate() {
        for p in group {
            writer.bounds.extend(p.bounds.min);
            writer.bounds.extend(p.bounds.max);
            let mut attrs = json!({});
            for (stream, component, width) in [
                (p.floats, 5126, 4),
                (p.bytes, 5121, 1),
                (p.normals, 5120, 1),
            ] {
                let view = writer.compressed(&stream.bytes, p.vertices, stream.stride, false)?;
                let mut offset = 0;
                for (key, dim) in stream.fields {
                    attrs[key] = json!(writer.accessors.len());
                    let mut acc = json!({"bufferView":view,"componentType":component,"byteOffset":offset,
                        "count":p.vertices,"type":format!("VEC{dim}")});
                    if width == 1 {
                        acc["normalized"] = json!(true);
                    }
                    if key == "POSITION" {
                        acc["min"] = json!(p.bounds.min);
                        acc["max"] = json!(p.bounds.max);
                    }
                    writer.accessors.push(acc);
                    offset += dim * width;
                }
            }
            let view = writer.compressed(&p.index_data, p.indices, 2, true)?;
            let indices = writer.accessors.len();
            writer.accessors.push(
                json!({"bufferView":view,"componentType":5123,"count":p.indices,"type":"SCALAR"}),
            );
            writer
                .primitives
                .push(json!({"attributes":attrs,"indices":indices,"material":material}));
        }
    }
    Ok(())
}
