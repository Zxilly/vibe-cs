use super::{Result, Value, array, index, json};

fn source([x, y, z]: [f32; 3]) -> [f32; 3] {
    [x, -z, y]
}

fn offset(object: &Value) -> Result<usize> {
    Ok(object
        .get("byteOffset")
        .map(index)
        .transpose()?
        .unwrap_or(0))
}

fn attribute<'a>(
    doc: &Value,
    bin: &'a [u8],
    id: &Value,
    width: usize,
) -> Result<impl ExactSizeIterator<Item = &'a [u8]>> {
    let accessor = &doc["accessors"][index(id)?];
    let view = &doc["bufferViews"][index(&accessor["bufferView"])?];
    let start = offset(view)?;
    let end = start.saturating_add(index(&view["byteLength"])?);
    let data = bin.get(start..end).ok_or("invalid geometry view")?;
    let data = data
        .get(offset(accessor)?..)
        .ok_or("invalid accessor offset")?;
    let stride = view
        .get("byteStride")
        .map(index)
        .transpose()?
        .unwrap_or(width);
    let count = index(&accessor["count"])?;
    if view["buffer"] != 0
        || accessor["componentType"] != 5126
        || accessor.get("sparse").is_some()
        || accessor["type"] != (if width == 12 { "VEC3" } else { "VEC2" })
        || !(width..=252).contains(&stride)
        || !stride.is_multiple_of(4)
        || count == 0
        || (count - 1).saturating_mul(stride).saturating_add(width) > data.len()
    {
        return Err("expected a dense float attribute within the buffer view".into());
    }
    Ok(data.chunks(stride).take(count))
}

pub(super) fn inspect(doc: &Value, bin: &[u8], path: &str) -> Result<Value> {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut hand = None;
    let scene = doc.get("scene").map(index).transpose()?.unwrap_or(0);
    for root in array(&doc["scenes"][scene]["nodes"])? {
        let node = &doc["nodes"][index(root)?];
        if ["children", "matrix", "scale", "rotation", "skin"]
            .iter()
            .any(|k| node.get(k).is_some())
        {
            return Err("expected a flat, baked scene".into());
        }
        if node["name"] == "hand" && node.get("mesh").is_none() {
            hand = Some(source(serde_json::from_value(node["translation"].clone())?));
            continue;
        }
        if node.get("translation").is_some() {
            return Err("bake mesh translations before packing".into());
        }
        let mesh = &doc["meshes"][index(&node["mesh"])?];
        for primitive in array(&mesh["primitives"])? {
            if primitive.get("targets").is_some() {
                return Err("expected static positions".into());
            }
            let material = &doc["materials"][index(&primitive["material"])?];
            let texture = index(&material["pbrMetallicRoughness"]["baseColorTexture"]["index"])?;
            let image = index(&doc["textures"][texture]["source"])?;
            if image >= array(&doc["images"])?.len() {
                return Err("missing base color image".into());
            }
            let attributes = &primitive["attributes"];
            let positions = attribute(doc, bin, &attributes["POSITION"], 12)?;
            for (key, width) in [("NORMAL", 12), ("TEXCOORD_0", 8)] {
                if attribute(doc, bin, &attributes[key], width)?.len() != positions.len() {
                    return Err(format!("invalid {key} count").into());
                }
            }
            for vertex in positions {
                let mut xyz = [0.0; 3];
                for (value, bytes) in xyz.iter_mut().zip(vertex.as_chunks::<4>().0) {
                    *value = f32::from_le_bytes(*bytes);
                }
                for (i, value) in source(xyz).into_iter().enumerate() {
                    if !value.is_finite() {
                        return Err("non-finite vertex".into());
                    }
                    min[i] = min[i].min(value);
                    max[i] = max[i].max(value);
                }
            }
        }
    }
    let dimensions: [f32; 3] = std::array::from_fn(|i| max[i] - min[i]);
    if !dimensions.iter().all(|v| v.is_finite()) || dimensions[2] <= 0.0 {
        return Err("empty scene or invalid height".into());
    }
    let hand = hand.ok_or("missing hand node")?;
    Ok(json!({"path":path, "min":min, "max":max, "dimensions":dimensions, "hand":hand}))
}
