use std::collections::HashMap;

use glam::{EulerRot, Mat4, Vec3};
use vibe_cs_source_assets::{DynamicPropKind, NativeMapScene};
use wgpu::util::DeviceExt;

use crate::{
    camera::source_to_world,
    gpu::GpuContext,
    map_lighting_gpu::GpuMapMaterialExtended,
    pipelines::PipelineSet,
    scene::RenderPropState,
};

use super::{GpuBatch, GpuDynamicProp, GpuMapScene, vertices::pack_batch_vertices};

pub(super) fn upload_dynamic_props(
    gpu: &GpuContext,
    pipelines: &PipelineSet,
    scene: &NativeMapScene,
    tex_cache: &mut HashMap<(usize, bool), wgpu::TextureView>,
    vol_cache: &mut HashMap<usize, wgpu::TextureView>,
) -> Vec<GpuDynamicProp> {
    let device = &gpu.device;
        // Dynamic props (doors / breakables).
        let mut dynamic_props = Vec::with_capacity(scene.dynamic_props.len());
        for prop in &scene.dynamic_props {
            let pivot_world = source_to_world(prop.pivot_origin);
            let model_mat = prop_model_matrix(pivot_world, prop.initial_angles);
            let mut prop_batches = Vec::with_capacity(prop.batches.len());
            for (batch_index, batch) in prop.batches.iter().enumerate() {
                let (verts, _, _) = pack_batch_vertices(batch);
                if verts.is_empty() || batch.indices.is_empty() {
                    continue;
                }
                if let Some(mat) = scene.materials.get(batch.material) {
                    let material = GpuMapMaterialExtended::upload(
                        gpu,
                        &pipelines.map_full,
                        scene,
                        batch,
                        mat,
                        model_mat,
                        false,
                        true,
                        tex_cache,
                        vol_cache,
                    );
                    let vertex_buffer =
                        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("prop-batch-vb"),
                            contents: bytemuck::cast_slice(&verts),
                            usage: wgpu::BufferUsages::VERTEX,
                        });
                    let index_buffer =
                        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("prop-batch-ib"),
                            contents: bytemuck::cast_slice(&batch.indices),
                            usage: wgpu::BufferUsages::INDEX,
                        });
                    prop_batches.push(GpuBatch {
                        batch_index,
                        order: batch.order,
                        overlay: batch.overlay,
                        vertex_buffer,
                        index_buffer,
                        index_count: batch.indices.len() as u32,
                        material,
                    });
                }
            }
            dynamic_props.push(GpuDynamicProp {
                entity_index: prop.entity_index,
                kind: prop.kind,
                name: prop.name.clone(),
                pivot_source: prop.pivot_origin,
                pivot_world,
                initially_visible: prop.initially_visible,
                initial_angles: prop.initial_angles,
                visible: prop.initially_visible,
                current_angles: prop.initial_angles,
                batches: prop_batches,
            });
        }
    dynamic_props
}

impl GpuMapScene {
    /// Matches replay dynamic prop tracks to map dynamic props and applies visibility & transforms.
    pub fn apply_dynamic_props(&mut self, queue: &wgpu::Queue, tracks: &[RenderPropState]) {
        const MATCH_TOLERANCE: f32 = 8.0;
        if self.dynamic_props.is_empty() {
            return;
        }

        let prop_matches_kind = |prop: &GpuDynamicProp, kind: &str| -> bool {
            if kind.is_empty() {
                return true;
            }
            match prop.kind {
                DynamicPropKind::Breakable => kind.eq_ignore_ascii_case("breakable"),
                DynamicPropKind::RotatingDoor => {
                    kind.eq_ignore_ascii_case("rotating_door")
                        || kind.eq_ignore_ascii_case("rotatingdoor")
                }
            }
        };

        let mut candidates: Vec<(u8, f32, usize, usize, usize, usize)> = Vec::new();
        for (prop_idx, prop) in self.dynamic_props.iter().enumerate() {
            for (track_idx, track) in tracks.iter().enumerate() {
                if !prop_matches_kind(prop, &track.kind) {
                    continue;
                }
                if let Some(origin) = track.spawn_origin {
                    let dx = prop.pivot_source[0] - origin[0];
                    let dy = prop.pivot_source[1] - origin[1];
                    let dz = prop.pivot_source[2] - origin[2];
                    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
                    let named = prop.name.is_some() && prop.name == track.name;
                    if dist <= MATCH_TOLERANCE {
                        let prio = u8::from(!named);
                        candidates.push((
                            prio,
                            dist,
                            prop.entity_index,
                            track.entity_index,
                            prop_idx,
                            track_idx,
                        ));
                    } else if named {
                        let unique_prop = self
                            .dynamic_props
                            .iter()
                            .filter(|other| other.kind == prop.kind && other.name == prop.name)
                            .count()
                            == 1;
                        let unique_track = tracks
                            .iter()
                            .filter(|other| other.kind == track.kind && other.name == track.name)
                            .count()
                            == 1;
                        if unique_prop && unique_track {
                            candidates.push((
                                2,
                                dist,
                                prop.entity_index,
                                track.entity_index,
                                prop_idx,
                                track_idx,
                            ));
                        }
                    }
                } else if prop.entity_index == track.entity_index {
                    candidates.push((
                        3,
                        0.0,
                        prop.entity_index,
                        track.entity_index,
                        prop_idx,
                        track_idx,
                    ));
                }
            }
        }

        candidates.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.total_cmp(&b.1))
                .then_with(|| a.2.cmp(&b.2))
                .then_with(|| a.3.cmp(&b.3))
        });

        let mut matched_track: Vec<Option<usize>> = vec![None; self.dynamic_props.len()];
        let mut used_track = vec![false; tracks.len()];
        for (_, _, _, _, prop_idx, track_idx) in candidates {
            if matched_track[prop_idx].is_some() || used_track[track_idx] {
                continue;
            }
            matched_track[prop_idx] = Some(track_idx);
            used_track[track_idx] = true;
        }

        for (prop_idx, prop) in self.dynamic_props.iter_mut().enumerate() {
            let (next_visible, next_angles) = if let Some(track_idx) = matched_track[prop_idx] {
                let track = &tracks[track_idx];
                let visible = match prop.kind {
                    DynamicPropKind::Breakable => track.visible,
                    DynamicPropKind::RotatingDoor => prop.initially_visible,
                };
                let angles = match prop.kind {
                    DynamicPropKind::RotatingDoor => track.angles,
                    DynamicPropKind::Breakable => prop.initial_angles,
                };
                (visible, angles)
            } else {
                (prop.initially_visible, prop.initial_angles)
            };

            prop.visible = next_visible;
            if prop.current_angles != next_angles {
                prop.current_angles = next_angles;
                let mat = prop_model_matrix(prop.pivot_world, next_angles).to_cols_array_2d();
                for batch in &mut prop.batches {
                    batch.material.uniforms.model = mat;
                    queue.write_buffer(
                        &batch.material.uniform_buf,
                        0,
                        bytemuck::bytes_of(&batch.material.uniforms),
                    );
                }
            }
        }
    }
}

pub(crate) fn prop_model_matrix(pivot_world: Vec3, source_angles_deg: [f32; 3]) -> Mat4 {
    let pitch = source_angles_deg[0].to_radians();
    let yaw = source_angles_deg[1].to_radians();
    let roll = source_angles_deg[2].to_radians();
    // Source Rz(yaw) * Ry(pitch) * Rx(roll) mapped into Y-up (x, z, -y) is Ry(yaw) * Rz(-pitch) * Rx(roll).
    let rot = Mat4::from_euler(EulerRot::YZX, yaw, -pitch, roll);
    Mat4::from_translation(pivot_world) * rot
}
