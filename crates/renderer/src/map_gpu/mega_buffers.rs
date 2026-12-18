//! Consolidated static map geometry chunked safely below `wgpu`'s 256 MiB `max_buffer_size`.
//!
//! Batches keep batch-local indices; draws add `first_index` and `base_vertex` into their chunk.
//! Vertices and indices are packed in parallel directly into `mapped_at_creation` GPU buffers
//! so large maps (Inferno/Ancient, ~9M triangles) avoid intermediate 350+ MiB heap copies.

use glam::Vec3;
use rayon::prelude::*;
use vibe_cs_source_assets::NativeBatch;

use crate::pipelines::MapVertex;

use super::vertices::pack_batch_vertices;

/// Keep each mega-buffer chunk <= 128 MiB (half of WebGPU's 256 MiB default `max_buffer_size`)
/// so even 9M+ triangle maps (Inferno/Ancient) share ~4-6 buffers instead of 500+ tiny buffers.
const MAX_CHUNK_BYTES: usize = 128 * 1024 * 1024;
const MIN_BUFFER_BYTES: u64 = 16;

pub(super) struct MegaBuffers {
    chunks: Vec<(wgpu::Buffer, wgpu::Buffer)>,
    /// Per source batch: `(chunk_idx, first_index, base_vertex)`.
    offsets: Vec<(usize, u32, i32)>,
}

struct ChunkPlan {
    batch_indices: Vec<usize>,
    total_verts: usize,
    total_indices: usize,
}

impl MegaBuffers {
    /// Partitions `batches` into <=128 MiB chunks, allocates mapped GPU vertex/index buffers,
    /// and packs all vertices and indices directly into mapped GPU memory in parallel.
    pub(super) fn build_from_native_batches(
        device: &wgpu::Device,
        label: &str,
        batches: &[NativeBatch],
    ) -> (Self, Vec<(Vec3, Vec3)>) {
        let vert_stride = std::mem::size_of::<MapVertex>();
        let idx_stride = std::mem::size_of::<u32>();

        let mut plans: Vec<ChunkPlan> = Vec::new();
        let mut offsets: Vec<(usize, u32, i32)> = Vec::with_capacity(batches.len());
        let mut cur_batches: Vec<usize> = Vec::new();
        let mut cur_verts = 0usize;
        let mut cur_indices = 0usize;

        for (batch_idx, batch) in batches.iter().enumerate() {
            let vc = batch.positions.len();
            let ic = batch.indices.len();
            let cur_vb = cur_verts * vert_stride;
            let cur_ib = cur_indices * idx_stride;
            let next_vb = vc * vert_stride;
            let next_ib = ic * idx_stride;
            if cur_verts > 0
                && (cur_vb + next_vb > MAX_CHUNK_BYTES || cur_ib + next_ib > MAX_CHUNK_BYTES)
            {
                plans.push(ChunkPlan {
                    batch_indices: std::mem::take(&mut cur_batches),
                    total_verts: cur_verts,
                    total_indices: cur_indices,
                });
                cur_verts = 0;
                cur_indices = 0;
            }
            let chunk_idx = plans.len();
            offsets.push((chunk_idx, cur_indices as u32, cur_verts as i32));
            cur_batches.push(batch_idx);
            cur_verts += vc;
            cur_indices += ic;
        }
        if !cur_batches.is_empty() || plans.is_empty() {
            plans.push(ChunkPlan {
                batch_indices: cur_batches,
                total_verts: cur_verts,
                total_indices: cur_indices,
            });
        }

        let mut bounds =
            vec![(Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)); batches.len()];
        let mut chunks: Vec<(wgpu::Buffer, wgpu::Buffer)> = Vec::with_capacity(plans.len());

        for (id, plan) in plans.into_iter().enumerate() {
            let vb_bytes = (plan.total_verts * vert_stride) as u64;
            let ib_bytes = (plan.total_indices * idx_stride) as u64;
            let vb_alloc = vb_bytes.max(MIN_BUFFER_BYTES).div_ceil(4) * 4;
            let ib_alloc = ib_bytes.max(MIN_BUFFER_BYTES).div_ceil(4) * 4;

            let vb = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(&format!("{label}-mega-vb-{id}")),
                size: vb_alloc,
                usage: wgpu::BufferUsages::VERTEX,
                mapped_at_creation: true,
            });
            let ib = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(&format!("{label}-mega-ib-{id}")),
                size: ib_alloc,
                usage: wgpu::BufferUsages::INDEX,
                mapped_at_creation: true,
            });

            if plan.total_verts > 0 || plan.total_indices > 0 {
                let mut vb_view = vb.slice(..).get_mapped_range_mut().expect("mapped mega vb");
                let mut ib_view = ib.slice(..).get_mapped_range_mut().expect("mapped mega ib");

                let mut v_cursor = 0usize;
                let mut i_cursor = 0usize;
                for batch_chunk in plan.batch_indices.chunks(32) {
                    let packed: Vec<(usize, Vec<MapVertex>, Vec3, Vec3)> = batch_chunk
                        .par_iter()
                        .map(|&batch_idx| {
                            let (verts, bmin, bmax) = pack_batch_vertices(&batches[batch_idx]);
                            (batch_idx, verts, bmin, bmax)
                        })
                        .collect();
                    for (batch_idx, verts, bmin, bmax) in packed {
                        bounds[batch_idx] = (bmin, bmax);
                        let v_bytes = verts.len() * vert_stride;
                        if v_bytes > 0 {
                            vb_view
                                .slice(v_cursor..v_cursor + v_bytes)
                                .copy_from_slice(bytemuck::cast_slice(&verts));
                            v_cursor += v_bytes;
                        }
                        let indices = &batches[batch_idx].indices;
                        let i_bytes = indices.len() * idx_stride;
                        if i_bytes > 0 {
                            ib_view
                                .slice(i_cursor..i_cursor + i_bytes)
                                .copy_from_slice(bytemuck::cast_slice(indices));
                            i_cursor += i_bytes;
                        }
                    }
                }
            }

            vb.unmap();
            ib.unmap();
            chunks.push((vb, ib));
        }

        (Self { chunks, offsets }, bounds)
    }

    /// Shared chunk buffer handles plus `(first_index, base_vertex)` for one source batch.
    pub(super) fn slot(&self, batch_index: usize) -> (wgpu::Buffer, wgpu::Buffer, u32, i32) {
        let (chunk_idx, first_index, base_vertex) = self.offsets[batch_index];
        let (vb, ib) = &self.chunks[chunk_idx];
        (vb.clone(), ib.clone(), first_index, base_vertex)
    }
}
