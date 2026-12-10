//! Consolidated static map geometry chunked safely below `wgpu`'s 256 MiB `max_buffer_size`.
//!
//! Batches keep batch-local indices; draws add `first_index` and `base_vertex` into their chunk.

use wgpu::util::DeviceExt;

/// Keep each mega-buffer chunk <= 128 MiB (half of WebGPU's 256 MiB default `max_buffer_size`)
/// so even 9M+ triangle maps (Inferno/Ancient) share ~4-6 buffers instead of 500+ tiny buffers.
const MAX_CHUNK_BYTES: usize = 128 * 1024 * 1024;

pub(super) struct MegaBuffers {
    chunks: Vec<(wgpu::Buffer, wgpu::Buffer)>,
    /// Per source batch: `(chunk_idx, first_index, base_vertex)`.
    offsets: Vec<(usize, u32, i32)>,
}

impl MegaBuffers {
    pub(super) fn build<'a, V: bytemuck::Pod + 'a>(
        device: &wgpu::Device,
        label: &str,
        batches: impl Iterator<Item = (&'a [V], &'a [u32])>,
    ) -> Self {
        let mut chunks: Vec<(wgpu::Buffer, wgpu::Buffer)> = Vec::new();
        let mut offsets: Vec<(usize, u32, i32)> = Vec::new();
        let mut verts: Vec<V> = Vec::new();
        let mut indices: Vec<u32> = Vec::new();

        let flush = |chunks: &mut Vec<(wgpu::Buffer, wgpu::Buffer)>,
                     verts: &mut Vec<V>,
                     indices: &mut Vec<u32>| {
            let pad = [0u8; 16];
            let vb_bytes: &[u8] = bytemuck::cast_slice(verts);
            let ib_bytes: &[u8] = bytemuck::cast_slice(indices);
            let id = chunks.len();
            let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(&format!("{label}-mega-vb-{id}")),
                contents: if vb_bytes.is_empty() { &pad } else { vb_bytes },
                usage: wgpu::BufferUsages::VERTEX,
            });
            let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(&format!("{label}-mega-ib-{id}")),
                contents: if ib_bytes.is_empty() { &pad } else { ib_bytes },
                usage: wgpu::BufferUsages::INDEX,
            });
            chunks.push((vb, ib));
            verts.clear();
            indices.clear();
        };

        for (v, idx) in batches {
            let cur_vb = std::mem::size_of_val(verts.as_slice());
            let cur_ib = std::mem::size_of_val(indices.as_slice());
            let next_vb = std::mem::size_of_val(v);
            let next_ib = std::mem::size_of_val(idx);
            if !verts.is_empty()
                && (cur_vb + next_vb > MAX_CHUNK_BYTES || cur_ib + next_ib > MAX_CHUNK_BYTES)
            {
                flush(&mut chunks, &mut verts, &mut indices);
            }
            let chunk_idx = chunks.len();
            offsets.push((chunk_idx, indices.len() as u32, verts.len() as i32));
            verts.extend_from_slice(v);
            indices.extend_from_slice(idx);
        }
        if !verts.is_empty() || !indices.is_empty() || chunks.is_empty() {
            flush(&mut chunks, &mut verts, &mut indices);
        }
        Self { chunks, offsets }
    }

    /// Shared chunk buffer handles plus `(first_index, base_vertex)` for one source batch.
    pub(super) fn slot(&self, batch_index: usize) -> (wgpu::Buffer, wgpu::Buffer, u32, i32) {
        let (chunk_idx, first_index, base_vertex) = self.offsets[batch_index];
        let (vb, ib) = &self.chunks[chunk_idx];
        (vb.clone(), ib.clone(), first_index, base_vertex)
    }
}
