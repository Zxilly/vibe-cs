use super::{Result, bounds::Bounds};
use serde_json::{Value, json};
use std::{fs, path::Path};

const LIMIT: usize = 24 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Writer {
    pub bounds: Bounds,
    pub materials: Vec<Value>,
    pub primitives: Vec<Value>,
    pub accessors: Vec<Value>,
    images: Vec<Value>,
    textures: Vec<Value>,
    views: Vec<Value>,
    chunks: Vec<Vec<u8>>,
    detail: Vec<u8>,
    decoded: usize,
}

impl Writer {
    fn append(&mut self, data: &[u8]) -> Result<Value> {
        if data.len() > LIMIT {
            return Err("single glTF view exceeds 24 MiB".into());
        }
        if self
            .chunks
            .last()
            .is_none_or(|c| c.len() + data.len() > LIMIT)
        {
            self.chunks.push(Vec::new());
        }
        let index = self.chunks.len() - 1;
        let chunk = &mut self.chunks[index];
        let view = json!({"buffer":index,"byteOffset":chunk.len(),"byteLength":data.len()});
        chunk.extend(data);
        chunk.resize(chunk.len().next_multiple_of(4), 0);
        Ok(view)
    }

    pub(super) fn raw(&mut self, data: &[u8]) -> Result<usize> {
        // The environment and detail images share a separately fetchable buffer.
        if self.detail.len() + data.len() > LIMIT {
            return Err("detail buffer exceeds 24 MiB".into());
        }
        let view = json!({"byteOffset":self.detail.len(),"byteLength":data.len()});
        self.detail.extend(data);
        self.detail.resize(self.detail.len().next_multiple_of(4), 0);
        self.views.push(view);
        Ok(self.views.len() - 1)
    }

    pub(super) fn image(
        &mut self,
        data: &[u8],
        webp: bool,
        clamp: bool,
        detail: bool,
    ) -> Result<usize> {
        let view = if detail {
            self.raw(data)?
        } else {
            let view = self.append(data)?;
            self.views.push(view);
            self.views.len() - 1
        };
        let index = self.images.len();
        let mime = if webp { "image/webp" } else { "image/png" };
        self.images.push(json!({"bufferView":view,"mimeType":mime}));
        let mut texture = json!({"sampler":usize::from(clamp)});
        if webp {
            texture["extensions"] = json!({"EXT_texture_webp":{"source":index}});
        } else {
            texture["source"] = json!(index);
        }
        self.textures.push(texture);
        Ok(index)
    }

    pub(super) fn compressed(
        &mut self,
        data: &[u8],
        count: usize,
        stride: usize,
        indices: bool,
    ) -> Result<usize> {
        let mut ext = self.append(data)?;
        ext["mode"] = json!(if indices { "TRIANGLES" } else { "ATTRIBUTES" });
        ext["count"] = json!(count);
        ext["byteStride"] = json!(stride);
        let mut view = json!({"byteLength":count*stride,"byteOffset":self.decoded,
            "target":if indices {34963}else{34962},"extensions":{"EXT_meshopt_compression":ext}});
        if !indices {
            view["byteStride"] = json!(stride);
        }
        self.decoded += (count * stride).next_multiple_of(4);
        self.views.push(view);
        Ok(self.views.len() - 1)
    }

    pub(super) fn finish(
        mut self,
        path: &Path,
        id: &str,
        extras: &Value,
    ) -> Result<(usize, String)> {
        if self.primitives.is_empty() || self.images.is_empty() {
            return Err("empty scene".into());
        }
        let mut buffers = Vec::new();
        let mut size = 0;
        for (i, chunk) in self.chunks.iter().enumerate() {
            let uri = if i == 0 {
                "scene.glbuf".to_owned()
            } else {
                format!("scene_{i}.glbuf")
            };
            buffers.push(json!({"uri":uri,"byteLength":chunk.len()}));
            size += chunk.len();
        }
        let detail = buffers.len();
        if !self.detail.is_empty() {
            buffers.push(json!({"uri":"detail.glbuf","byteLength":self.detail.len()}));
            size += self.detail.len();
            self.chunks.push(self.detail);
        }
        // Required meshopt: the uncompressed address space has no backing file.
        for view in &mut self.views {
            if view.get("extensions").is_some() {
                view["buffer"] = json!(buffers.len());
            } else if view.get("buffer").is_none() {
                view["buffer"] = json!(detail);
            }
        }
        buffers.push(json!({"byteLength":self.decoded,"extensions":{"EXT_meshopt_compression":{"fallback":true}}}));
        let extensions = [
            "EXT_texture_webp",
            "EXT_meshopt_compression",
            "KHR_mesh_quantization",
        ];
        let document = json!({
            "asset":{"version":"2.0","generator":"vibe-cs-source-assets"},
            "extensionsUsed":extensions,"extensionsRequired":extensions,
            "scene":0,"scenes":[{"nodes":[0],"extras":extras}],"nodes":[{"name":id,"mesh":0}],
            "meshes":[{"primitives":self.primitives}],"materials":self.materials,
            "samplers":[{"wrapS":10497,"wrapT":10497},{"wrapS":33071,"wrapT":33071,"minFilter":9729}],
            "textures":self.textures,"images":self.images,"buffers":buffers,
            "bufferViews":self.views,"accessors":self.accessors
        });
        let text = serde_json::to_vec(&document)?;
        if text.len() > LIMIT {
            return Err("scene.gltf exceeds 24 MiB".into());
        }
        fs::create_dir_all(path)?;
        for (meta, chunk) in buffers.iter().zip(self.chunks) {
            fs::write(path.join(meta["uri"].as_str().unwrap()), chunk)?;
        }
        fs::write(path.join("scene.gltf"), &text)?;
        Ok((size + text.len(), format!("{:08x}", crc32fast::hash(&text))))
    }
}
