use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
};

use bytemuck::Zeroable;
use glam::Vec3;

use super::{
    VolumetricSmokeSystem,
    lighting::{bake_smoke_light, bake_smoke_light_from_grid},
    procedural::{generate_procedural_smoke_voxels, smoke_lifecycle_opacity, smoothstep},
    types::{
        CachedSlotVoxels, CpuCloudSlot, HALF_FLOAT_ONE, MAX_SMOKE_CLOUDS, SMOKE_CELL_SIZE,
        SMOKE_GRID_EDGE, SMOKE_LIGHT_MAX_CACHED_FIELDS, SMOKE_SLOT_EDGE, SMOKE_SPAN, SmokeCloudGpu,
        SmokeCloudInput, SmokeVoxelRun,
    },
};
use crate::camera::source_to_world;

/// Contract with `smoke_ray.wgsl` (`mix(texel.r, texel.g, field_mix)` / `mix(texel.b, texel.a, field_mix)`):
/// R(0)=prev_expanded, G(1)=curr_expanded, B(2)=prev_core, A(3)=curr_core.
#[repr(usize)]
#[derive(Clone, Copy)]
enum SmokeAtlasChannel {
    PrevExpanded = 0,
    CurrExpanded = 1,
    PrevCore = 2,
    CurrCore = 3,
}

fn hash_voxel_key<T: Hash>(value: &T) -> u64 {
    let mut h = DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

/// Resolves the `smoke_ray.wgsl` `field_mix` for a networked voxel field.
///
/// Keyframe 0 blooms from an empty field (`previous == None`, `0 < mix < 1`), matching CS2
/// `smokeField.ts`. A field with no previous frame *and* `mix == 0` is a single static snapshot (or a
/// keyframe-only frame); blending `mix(empty, current, 0)` would erase it, so it renders the current
/// voxels in full instead.
pub(crate) fn resolve_field_mix(has_previous: bool, field_mix: f32) -> f32 {
    let mix = field_mix.clamp(0.0, 1.0);
    if !has_previous && mix <= 0.0 {
        1.0
    } else {
        mix
    }
}

pub(crate) type SmokeVoxelRuns = (Vec<SmokeVoxelRun>, Vec<SmokeVoxelRun>);

pub(crate) struct SmokeVoxelFields<'a> {
    pub(crate) current: &'a SmokeVoxelRuns,
    pub(crate) previous: Option<&'a SmokeVoxelRuns>,
    pub(crate) voxel_key: u64,
}

impl VolumetricSmokeSystem {
    /// Uploads active smoke cloud 32³ voxel grids (and per-cloud 6-face light probe fields when
    /// map probes are loaded) into the GPU 3D atlases and updates occupied AABBs.
    ///
    /// Stable slot assignment + per-slot voxel content hashing guarantees unchanged clouds perform
    /// zero staging-buffer writes, zero `queue.write_texture` uploads, and zero heap allocations.
    pub fn update_clouds(&mut self, queue: &wgpu::Queue, clouds: &[SmokeCloudInput]) {
        self.update_clouds_from(
            queue,
            clouds.iter().map(|cloud| {
                let fields = cloud.curr_voxels.as_ref().map(|current| {
                    let previous = cloud.prev_voxels.as_ref();
                    let voxel_key = hash_voxel_key(&(current, previous));
                    SmokeVoxelFields {
                        current,
                        previous,
                        voxel_key,
                    }
                });
                (cloud, fields)
            }),
        );
    }

    pub(crate) fn update_clouds_from<'a>(
        &mut self,
        queue: &wgpu::Queue,
        clouds: impl IntoIterator<Item = (&'a SmokeCloudInput, Option<SmokeVoxelFields<'a>>)>,
    ) {
        self.active_clouds.clear();
        self.gpu_clouds = [SmokeCloudGpu::zeroed(); MAX_SMOKE_CLOUDS];
        self.gpu_cloud_count = 0;

        // Collect visible clouds and compute effective opacity first.
        let mut visible = Vec::new();
        for (cloud, fields) in clouds {
            if visible.len() >= MAX_SMOKE_CLOUDS {
                break;
            }
            // The first recorded field already spans the propagation volume.
            // The shader reveals it radially, independently of the end-of-life fade.
            let lifecycle = if fields.is_some() {
                1.0
            } else {
                smoke_lifecycle_opacity(cloud.age_sec, cloud.duration_sec)
            };
            let opacity = (cloud.opacity * lifecycle).clamp(0.0, 1.0);
            if opacity > 0.002 {
                visible.push((cloud, fields, opacity));
            }
        }

        // Preserve stable GPU atlas slots for persistent cloud IDs so unchanged clouds hit cache.
        let mut slot_taken = [false; MAX_SMOKE_CLOUDS];
        let mut assigned_slots = [None; MAX_SMOKE_CLOUDS];
        for (vi, (cloud, _, _)) in visible.iter().enumerate() {
            let cid = cloud.id;
            if let Some(existing) = self
                .slot_voxels
                .iter()
                .position(|s| s.as_ref().is_some_and(|c| c.cloud_id == cid))
                && !slot_taken[existing]
            {
                slot_taken[existing] = true;
                assigned_slots[vi] = Some(existing);
            }
        }
        for slot_opt in &mut assigned_slots[..visible.len()] {
            if slot_opt.is_none()
                && let Some(free) = slot_taken.iter().position(|&used| !used)
            {
                slot_taken[free] = true;
                *slot_opt = Some(free);
            }
        }

        // Evict stale slots that are no longer active.
        for (slot, used) in slot_taken.iter().enumerate() {
            if !used {
                self.slot_voxels[slot] = None;
            }
        }

        for (out_idx, ((cloud, fields, opacity), slot_opt)) in
            visible.iter().zip(assigned_slots.iter()).enumerate()
        {
            let Some(slot) = *slot_opt else {
                continue;
            };
            let origin_world = source_to_world(cloud.origin_source);
            let field_mix = fields.as_ref().map_or(1.0, |fields| {
                resolve_field_mix(fields.previous.is_some(), cloud.field_mix)
            });

            let voxel_key = if let Some(fields) = fields {
                fields.voxel_key
            } else {
                let bloom_q =
                    (smoothstep(0.0, 1.15, cloud.age_sec).max(0.18) * 100.0).round() as u32;
                let rad_q = cloud.radius.clamp(48.0, 220.0).round() as u32;
                hash_voxel_key(&(3u8, cloud.id, rad_q, bloom_q))
            };

            let cache_hit = self.slot_voxels[slot]
                .as_ref()
                .is_some_and(|c| c.cloud_id == cloud.id && c.voxel_key == voxel_key);
            if !cache_hit {
                let uploaded = if let Some(fields) = fields {
                    let (cc, ce) = fields.current;
                    // Keyframe 0 has `prev_voxels == None`: blend smoothly from empty (`&[]`)
                    // matching CS2 `smokeField.ts` (`previous = index === 0 ? EMPTY : ...`).
                    let (prev_core, prev_exp): (&[SmokeVoxelRun], &[SmokeVoxelRun]) =
                        if let Some((pc, pe)) = fields.previous {
                            (pc.as_slice(), pe.as_slice())
                        } else {
                            (&[], &[])
                        };
                    self.upload_slot(
                        queue,
                        slot,
                        cloud.id,
                        voxel_key,
                        prev_core,
                        prev_exp,
                        cc.as_slice(),
                        ce.as_slice(),
                    )
                } else {
                    let (core, expanded) =
                        generate_procedural_smoke_voxels(cloud.id, cloud.radius, cloud.age_sec);
                    self.upload_slot(
                        queue, slot, cloud.id, voxel_key, &core, &expanded, &core, &expanded,
                    )
                };
                self.slot_voxels[slot] = Some(uploaded);
            }

            let cached = self.slot_voxels[slot]
                .as_ref()
                .expect("slot voxels populated");
            let aabb_min = cached.aabb_min;
            let aabb_max = cached.aabb_max;

            let has_light_probe = self.upload_light_slot(queue, slot, cloud.origin_source);
            let has_networked_field = fields.is_some();
            let world_min = origin_world + aabb_min;
            let world_max = origin_world + aabb_max;
            let dye = cloud.custom_dye.unwrap_or_else(|| cloud.team.dye_rgb());
            let dissolve = smoke_dissolve(cloud.age_sec, *opacity, has_networked_field);
            // Reorder the reversed-edge smoothstep shared by the view ray and CPU queries.
            let reveal = [
                smoothstep(0.2, 1.0, dissolve),
                smoothstep(0.0, 0.8, dissolve),
            ];

            self.gpu_clouds[out_idx] = SmokeCloudGpu {
                origin_slot: [origin_world.x, origin_world.y, origin_world.z, slot as f32],
                aabb_min: [world_min.x, world_min.y, world_min.z, field_mix],
                aabb_max: [world_max.x, world_max.y, world_max.z, *opacity],
                state: [cloud.age_sec, reveal[0], reveal[1], cloud.clock_sec],
                dye_color: [dye[0], dye[1], dye[2], 0.4],
                light_flags: [
                    if has_light_probe { 1.0 } else { 0.0 },
                    if has_networked_field { 1.0 } else { 0.0 },
                    dissolve,
                    // vfx:855 m5.z tint fade (tint mix = 0.5 * (1 - z)), prior CT/T dye law.
                    dye_fade(cloud.age_sec),
                ],
            };
            self.active_clouds.push(CpuCloudSlot {
                reveal,
                slot: slot as u32,
                origin_world,
                aabb_min: world_min,
                aabb_max: world_max,
                radius: cloud.radius.max(32.0),
                opacity: *opacity,
                field_mix,
                age_sec: cloud.age_sec,
            });
            self.gpu_cloud_count = (out_idx + 1) as u32;
        }
        if self.has_active_smoke() {
            self.upload_scene(queue);
        }
    }

    fn upload_light_slot(
        &mut self,
        queue: &wgpu::Queue,
        slot: usize,
        origin_source: [f32; 3],
    ) -> bool {
        let Some(probes) = &self.actor_probes else {
            return false;
        };
        if probes.volumes.is_empty() && probes.grid.is_none() {
            return false;
        }

        let key = [
            origin_source[0].round() as i32,
            origin_source[1].round() as i32,
            origin_source[2].round() as i32,
        ];
        if self.uploaded_light_keys[slot] == Some(key) {
            return true;
        }

        let field = if let Some(cached) = self.light_field_cache.get(&key) {
            cached.clone()
        } else {
            let mut baked =
                vec![HALF_FLOAT_ONE; SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * 4];
            if !probes.volumes.is_empty() {
                bake_smoke_light(&probes.volumes, origin_source, &mut baked);
            } else if let Some(grid) = &probes.grid {
                bake_smoke_light_from_grid(grid, origin_source, &mut baked);
            }
            if self.light_field_cache.len() >= SMOKE_LIGHT_MAX_CACHED_FIELDS
                && let Some(oldest) = self.light_field_order.pop_front()
            {
                self.light_field_cache.remove(&oldest);
            }
            self.light_field_cache.insert(key, baked.clone());
            self.light_field_order.push_back(key);
            baked
        };

        // Pack 32³ RGBA16F field into padded 34³ slot with clamped edge borders so trilinear
        // filtering near the boundary never bleeds zeros.
        for pz in 0..SMOKE_SLOT_EDGE {
            let sz = pz.saturating_sub(1).min(SMOKE_GRID_EDGE - 1);
            for py in 0..SMOKE_SLOT_EDGE {
                let sy = py.saturating_sub(1).min(SMOKE_GRID_EDGE - 1);
                for px in 0..SMOKE_SLOT_EDGE {
                    let sx = px.saturating_sub(1).min(SMOKE_GRID_EDGE - 1);
                    let src_idx = (sx + SMOKE_GRID_EDGE * (sy + SMOKE_GRID_EDGE * sz)) * 4;
                    let dst_idx = ((pz * SMOKE_SLOT_EDGE + py) * SMOKE_SLOT_EDGE + px) * 4;
                    self.light_slot_staging[dst_idx..dst_idx + 4]
                        .copy_from_slice(&field[src_idx..src_idx + 4]);
                }
            }
        }

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.light_atlas_tex,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: (slot * SMOKE_SLOT_EDGE) as u32,
                },
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&self.light_slot_staging),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some((SMOKE_SLOT_EDGE * 8) as u32),
                rows_per_image: Some(SMOKE_SLOT_EDGE as u32),
            },
            wgpu::Extent3d {
                width: SMOKE_SLOT_EDGE as u32,
                height: SMOKE_SLOT_EDGE as u32,
                depth_or_array_layers: SMOKE_SLOT_EDGE as u32,
            },
        );
        self.uploaded_light_keys[slot] = Some(key);
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn upload_slot(
        &mut self,
        queue: &wgpu::Queue,
        slot: usize,
        cloud_id: u64,
        voxel_key: u64,
        prev_core: &[SmokeVoxelRun],
        prev_exp: &[SmokeVoxelRun],
        curr_core: &[SmokeVoxelRun],
        curr_exp: &[SmokeVoxelRun],
    ) -> CachedSlotVoxels {
        self.slot_staging.fill(0);
        let mut density_grid = vec![0u8; SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE];
        let mut core_grid = vec![0u8; SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE];

        let mut min_x = SMOKE_GRID_EDGE;
        let mut min_y = SMOKE_GRID_EDGE;
        let mut min_z = SMOKE_GRID_EDGE;
        let mut max_x = 0usize;
        let mut max_y = 0usize;
        let mut max_z = 0usize;
        let mut any_vox = false;

        let channels: [(SmokeAtlasChannel, &[SmokeVoxelRun]); 4] = [
            (SmokeAtlasChannel::PrevExpanded, prev_exp),
            (SmokeAtlasChannel::CurrExpanded, curr_exp),
            (SmokeAtlasChannel::PrevCore, prev_core),
            (SmokeAtlasChannel::CurrCore, curr_core),
        ];

        for (channel, runs) in channels {
            let ch = channel as usize;
            for run in runs {
                let start = usize::from(run.start);
                let end = (start + usize::from(run.length))
                    .min(SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE);
                for idx in start..end {
                    let x = idx % SMOKE_GRID_EDGE;
                    let y = (idx / SMOKE_GRID_EDGE) % SMOKE_GRID_EDGE;
                    let z = idx / (SMOKE_GRID_EDGE * SMOKE_GRID_EDGE);
                    let px = x + 1;
                    let py = y + 1;
                    let pz = z + 1;
                    let dst = ((pz * SMOKE_SLOT_EDGE + py) * SMOKE_SLOT_EDGE + px) * 4 + ch;
                    self.slot_staging[dst] = run.density;
                    if ch == 1 {
                        density_grid[idx] = density_grid[idx].max(run.density);
                    } else if ch == 3 {
                        core_grid[idx] = core_grid[idx].max(run.density);
                    }
                    if ch <= 1 && run.density > 0 {
                        any_vox = true;
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                        min_z = min_z.min(z);
                        max_z = max_z.max(z);
                    }
                }
            }
        }

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.atlas_tex,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: (slot * SMOKE_SLOT_EDGE) as u32,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &self.slot_staging,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some((SMOKE_SLOT_EDGE * 4) as u32),
                rows_per_image: Some(SMOKE_SLOT_EDGE as u32),
            },
            wgpu::Extent3d {
                width: SMOKE_SLOT_EDGE as u32,
                height: SMOKE_SLOT_EDGE as u32,
                depth_or_array_layers: SMOKE_SLOT_EDGE as u32,
            },
        );
        self.atlas_upload_count = self.atlas_upload_count.wrapping_add(1);

        let (aabb_min, aabb_max) = if any_vox {
            let half = SMOKE_SPAN * 0.5;
            // SmokeVolume bounds enclose both field snapshots, extending two
            // cells from the first and last occupied indices. Moving these
            // planes changes the start and jitter of every ray in the volume.
            let lo = |c: usize| ((c as f32 - 2.0) * SMOKE_CELL_SIZE - half).max(-half);
            let hi = |c: usize| ((c as f32 + 2.0) * SMOKE_CELL_SIZE - half).min(half);
            // Convert Source Z-up cell bounds (x, y, z) to renderer Y-up (x, z, -y).
            (
                Vec3::new(lo(min_x), lo(min_z), -hi(max_y)),
                Vec3::new(hi(max_x), hi(max_z), -lo(min_y)),
            )
        } else {
            (Vec3::ZERO, Vec3::ZERO)
        };

        CachedSlotVoxels {
            cloud_id,
            voxel_key,
            aabb_min,
            aabb_max,
            density_grid,
            core_grid,
        }
    }
}

pub(super) fn smoke_dissolve(age_sec: f32, opacity: f32, networked: bool) -> f32 {
    let fade = smoothstep(0.25, 1.0, opacity);
    if networked {
        // SmokeConstantBuffer m5.w drives the radial mask. The faster ramp
        // in m5.y is a separate value and isn't read by the view ray.
        fade.min(smoothstep(0.1, 2.0, age_sec))
    } else {
        // Procedural fields already grow when the voxel runs are generated.
        fade
    }
}

/// Smoothstep(4, 18, age) CT/T dye fade packed as the official `m5.z` tint-fade input.
fn dye_fade(age_sec: f32) -> f32 {
    let t = ((age_sec - 4.0) / 14.0).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
