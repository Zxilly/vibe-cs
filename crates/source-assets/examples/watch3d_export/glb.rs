use std::collections::HashMap;

use serde_json::{Value, json};

use super::bounds::{Bounds, Point};

#[derive(Default)]
pub(super) struct Writer {
    pub(super) triangles: usize,
    vertices: HashMap<([u32; 3], [u8; 12]), u16>,
    positions: Vec<u8>,
    colors: Vec<u8>,
    indices: Vec<u8>,
    bounds: Bounds,
    total: Bounds,
    views: Vec<Value>,
    accessors: Vec<Value>,
    primitives: Vec<Value>,
    bin: Vec<u8>,
}

impl Writer {
    pub(super) fn triangle(&mut self, vertices: [(Point, [u8; 12]); 3]) {
        // Distinct Source indices can coincide after discarding UV seams.
        let [a, b, c] = vertices.map(|(point, _)| point.map(f32::to_bits));
        if a == b || b == c || c == a {
            return;
        }
        self.triangles += 1;
        // glTF reserves 0xffff for primitive restart. Don't split a triangle.
        if self.vertices.len() + 3 > usize::from(u16::MAX) {
            self.flush();
        }
        for ((position, color), key) in vertices.into_iter().zip([a, b, c]) {
            let next = u16::try_from(self.vertices.len()).unwrap();
            let index = self.vertices.entry((key, color)).or_insert_with(|| {
                self.positions
                    .extend(position.into_iter().flat_map(f32::to_le_bytes));
                self.bounds.extend(position);
                self.colors.extend(color);
                next
            });
            self.indices.extend(index.to_le_bytes());
        }
    }

    fn flush(&mut self) {
        if self.indices.is_empty() {
            return;
        }
        let first = self.accessors.len();
        let view = self.views.len();
        let count = self.vertices.len();
        self.primitives.push(json!({
            "attributes":{"POSITION": first, "COLOR_0": first+1, "_VLIGHT":first+2, "_SURFACE":first+3}, "indices": first+4, "material": 0
        }));
        self.accessors.push(
            json!({"bufferView":view, "componentType":5126, "count":count, "type":"VEC3",
                   "min":self.bounds.min, "max":self.bounds.max}),
        );
        for offset in [0, 4, 8] {
            self.accessors.push(
                json!({"bufferView":view+1, "byteOffset":offset, "componentType":5121,
                "count":count,"normalized":true,"type":"VEC4"}),
            );
        }
        self.accessors.push(json!({"bufferView":view+2, "componentType":5123, "count":self.indices.len()/2,"type":"SCALAR"}));
        for (data, target) in [
            (&mut self.positions, 34962),
            (&mut self.colors, 34962),
            (&mut self.indices, 34963),
        ] {
            self.views.push(json!({"buffer":0, "byteOffset":self.bin.len(),"byteLength":data.len(),"target":target}));
            self.bin.append(data);
            self.bin.resize(self.bin.len().next_multiple_of(4), 0);
        }
        self.views[view + 1]["byteStride"] = json!(12);
        self.total.extend(self.bounds.min);
        self.total.extend(self.bounds.max);
        self.vertices.clear();
        self.bounds = Bounds::default();
    }

    pub(super) fn finish(
        mut self,
        id: &str,
    ) -> Result<(Vec<u8>, Bounds), Box<dyn std::error::Error>> {
        self.flush();
        if self.primitives.is_empty() {
            return Err("no drawable triangles".into());
        }
        let document = json!({
            "asset":{"version":"2.0","generator":"vibe-cs-source-assets"},
            "scene":0, "scenes":[{"nodes":[0]}], "nodes":[{"name":id,"mesh":0}],
            "meshes":[{"primitives":self.primitives}],
            "materials":[{"doubleSided":true,
                          "pbrMetallicRoughness":{"metallicFactor":0}}],
            "buffers":[{"byteLength":self.bin.len()}], "bufferViews":self.views,"accessors":self.accessors
        });
        let mut text = serde_json::to_vec(&document)?;
        text.resize(text.len().next_multiple_of(4), b' ');
        let size = 28 + text.len() + self.bin.len();
        if size > 20 * 1024 * 1024 {
            return Err(format!("{id}: {size} bytes exceeds 20 MiB").into());
        }
        let mut glb = Vec::with_capacity(size);
        glb.extend(b"glTF");
        glb.extend(2_u32.to_le_bytes());
        glb.extend(u32::try_from(size)?.to_le_bytes());
        for (kind, data) in [(b"JSON", text), (b"BIN\0", self.bin)] {
            glb.extend(u32::try_from(data.len())?.to_le_bytes());
            glb.extend(kind);
            glb.extend(data);
        }
        Ok((glb, self.total))
    }
}
