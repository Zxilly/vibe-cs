use bytemuck::Zeroable;
use glam::Vec3;

use super::{
    VolumetricSmokeSystem,
    lighting::{bake_smoke_light, bake_smoke_light_from_grid},
    procedural::{
        dist_point_segment, generate_procedural_smoke_voxels, smoke_lifecycle_opacity, smoothstep,
    },
    types::{
        CpuCloudSlot, HALF_FLOAT_ONE, MAX_SMOKE_CLOUDS, SMOKE_CELL_SIZE, SMOKE_GRID_EDGE,
        SMOKE_LIGHT_MAX_CACHED_FIELDS, SMOKE_SLOT_EDGE, SMOKE_SPAN, SmokeBloomSlot, SmokeCloudGpu,
        SmokeCloudInput, SmokeShadowSphere, SmokeVoxelRun, SmokeVoxelSnapshot,
    },
};
use crate::camera::source_to_world;

impl VolumetricSmokeSystem {
    /// Uploads active smoke cloud 32³ voxel grids (and per-cloud 6-face light probe fields when
    /// map probes are loaded) into the GPU 3D atlases and updates occupied AABBs.
    pub fn update_clouds(&mut self, queue: &wgpu::Queue, clouds: &[SmokeCloudInput]) {
        self.active_clouds.clear();
        self.gpu_clouds = [SmokeCloudGpu::zeroed(); MAX_SMOKE_CLOUDS];
        self.gpu_cloud_count = 0;

        for (slot, cloud) in clouds.iter().take(MAX_SMOKE_CLOUDS).enumerate() {
            let lifecycle = smoke_lifecycle_opacity(cloud.age_sec, cloud.duration_sec);
            let opacity = (cloud.opacity * lifecycle).clamp(0.0, 1.0);
            if opacity <= 0.002 {
                continue;
            }

            let origin_world = source_to_world(cloud.origin_source);
            let (aabb_min, aabb_max, density_grid, core_grid, field_mix) =
                if let Some((cc, ce)) = &cloud.curr_voxels {
                    let (prev_core, prev_exp, fmix) = if let Some((pc, pe)) = &cloud.prev_voxels {
                        (pc.as_slice(), pe.as_slice(), cloud.field_mix.clamp(0.0, 1.0))
                    } else {
                        (cc.as_slice(), ce.as_slice(), 1.0)
                    };
                    let (bmin, bmax, dg, cg) =
                        self.upload_slot(queue, slot, prev_core, prev_exp, cc.as_slice(), ce.as_slice());
                    (bmin, bmax, dg, cg, fmix)
                } else {
                    // Procedural 32^3 flood-fill ellipsoid when demo `smoke_field` cells are absent.
                    let (core, expanded) =
                        generate_procedural_smoke_voxels(cloud.id, cloud.radius, cloud.age_sec);
                    let (bmin, bmax, dg, cg) =
                        self.upload_slot(queue, slot, &core, &expanded, &core, &expanded);
                    (bmin, bmax, dg, cg, 1.0)
                };

            let has_light_probe = self.upload_light_slot(queue, slot, cloud.origin_source);
            let has_networked_field = cloud.curr_voxels.is_some();
            let world_min = origin_world + aabb_min;
            let world_max = origin_world + aabb_max;
            let dye = cloud.custom_dye.unwrap_or_else(|| cloud.team.dye_rgb());
            let dye_strength = 0.50 * smoothstep(0.0, 2.5, cloud.age_sec).max(0.25);

            self.gpu_clouds[slot] = SmokeCloudGpu {
                origin_slot: [origin_world.x, origin_world.y, origin_world.z, slot as f32],
                aabb_min: [world_min.x, world_min.y, world_min.z, field_mix],
                aabb_max: [world_max.x, world_max.y, world_max.z, opacity],
                state: [cloud.age_sec, cloud.radius.max(32.0), 1.0, cloud.age_sec],
                dye_color: [dye[0], dye[1], dye[2], dye_strength],
                light_flags: [
                    if has_light_probe { 1.0 } else { 0.0 },
                    if has_networked_field { 1.0 } else { 0.0 },
                    0.0,
                    0.0,
                ],
            };
            self.active_clouds.push(CpuCloudSlot {
                slot: slot as u32,
                origin_world,
                aabb_min: world_min,
                aabb_max: world_max,
                radius: cloud.radius.max(32.0),
                opacity,
                field_mix,
                age_sec: cloud.age_sec,
                density_grid,
                core_grid,
            });
            self.gpu_cloud_count = (slot + 1) as u32;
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
            let mut baked = vec![HALF_FLOAT_ONE; SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * SMOKE_GRID_EDGE * 4];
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

    fn upload_slot(
        &mut self,
        queue: &wgpu::Queue,
        slot: usize,
        prev_core: &[SmokeVoxelRun],
        prev_exp: &[SmokeVoxelRun],
        curr_core: &[SmokeVoxelRun],
        curr_exp: &[SmokeVoxelRun],
    ) -> (Vec3, Vec3, Vec<u8>, Vec<u8>) {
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

        let channels: [(usize, &[SmokeVoxelRun]); 4] = [
            (0, prev_exp),
            (1, curr_exp),
            (2, prev_core),
            (3, curr_core),
        ];

        for (ch, runs) in channels {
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

        if !any_vox {
            return (Vec3::ZERO, Vec3::ZERO, density_grid, core_grid);
        }

        let half = SMOKE_SPAN * 0.5;
        let lo = |c: usize| ((c as f32 - 0.5) * SMOKE_CELL_SIZE - half).max(-half);
        let hi = |c: usize| ((c as f32 + 1.5) * SMOKE_CELL_SIZE - half).min(half);
        // Convert Source Z-up cell bounds (x, y, z) to renderer Y-up (x, z, -y).
        let aabb_min = Vec3::new(lo(min_x), lo(min_z), -hi(max_y));
        let aabb_max = Vec3::new(hi(max_x), hi(max_z), -lo(min_y));
        (aabb_min, aabb_max, density_grid, core_grid)
    }

    /// Returns real per-cloud 32³ voxel occupancy snapshots for `shadows_gpu` (48×48×2ch smoke
    /// shadow atlas) and diagnostics.
    #[must_use]
    pub fn voxel_grid_snapshot(&self) -> Vec<SmokeVoxelSnapshot> {
        self.active_clouds
            .iter()
            .filter(|c| c.opacity > 0.01)
            .map(|c| SmokeVoxelSnapshot {
                slot: c.slot,
                origin_world: c.origin_world,
                aabb_min: c.aabb_min,
                aabb_max: c.aabb_max,
                radius: c.radius,
                opacity: c.opacity,
                field_mix: c.field_mix,
                age_sec: c.age_sec,
                density_grid: c.density_grid.clone(),
                core_grid: c.core_grid.clone(),
            })
            .collect()
    }

    /// Returns compact active smoke slot descriptors for `GroundFireSystem` smoke-occluded bloom
    /// transmission (`968dc392:fireBloomSmoke.ts`).
    #[must_use]
    pub fn smoke_slots_for_fire_bloom(&self) -> Vec<SmokeBloomSlot> {
        self.active_clouds
            .iter()
            .filter(|c| c.opacity > 0.01)
            .map(|c| SmokeBloomSlot {
                origin_world: c.origin_world,
                slot: c.slot,
                aabb_min: c.aabb_min,
                aabb_max: c.aabb_max,
                opacity: c.opacity,
                field_mix: c.field_mix,
            })
            .collect()
    }

    /// Returns world-space shadow spheres for active smokes so Wave 3 can feed them into `shadows_gpu`.
    #[must_use]
    pub fn active_shadow_spheres(&self) -> Vec<SmokeShadowSphere> {
        self.active_clouds
            .iter()
            .filter(|c| c.opacity > 0.02)
            .map(|c| {
                let center_world = (c.aabb_min + c.aabb_max) * 0.5;
                let half_ext = (c.aabb_max - c.aabb_min) * 0.5;
                let radius = half_ext.x.max(half_ext.y).max(half_ext.z).max(c.radius * 0.5);
                let growth = smoothstep(0.0, 1.2, c.age_sec);
                SmokeShadowSphere {
                    center_world,
                    radius,
                    density: (0.85 * growth * c.opacity).clamp(0.0, 1.0),
                    opacity: c.opacity,
                }
            })
            .collect()
    }

    /// Evaluates effective smoke density at a world-space point (accounting for HE blast holes and
    /// bullet tunnels). Used by `GroundFireSystem` to extinguish/dim fire inside smoke and by tests.
    #[must_use]
    pub fn density_at_world(&self, pos_world: Vec3) -> f32 {
        let mut total = 0.0_f32;
        for cloud in &self.active_clouds {
            if pos_world.x < cloud.aabb_min.x
                || pos_world.y < cloud.aabb_min.y
                || pos_world.z < cloud.aabb_min.z
                || pos_world.x > cloud.aabb_max.x
                || pos_world.y > cloud.aabb_max.y
                || pos_world.z > cloud.aabb_max.z
            {
                continue;
            }
            let rel = pos_world - cloud.origin_world;
            // Renderer Y-up -> Source Z-up.
            let sx = rel.x / SMOKE_CELL_SIZE + SMOKE_GRID_EDGE as f32 * 0.5;
            let sy = -rel.z / SMOKE_CELL_SIZE + SMOKE_GRID_EDGE as f32 * 0.5;
            let sz = rel.y / SMOKE_CELL_SIZE + SMOKE_GRID_EDGE as f32 * 0.5;
            if sx < 0.0
                || sy < 0.0
                || sz < 0.0
                || sx >= SMOKE_GRID_EDGE as f32
                || sy >= SMOKE_GRID_EDGE as f32
                || sz >= SMOKE_GRID_EDGE as f32
            {
                continue;
            }
            let idx = (sx as usize)
                + SMOKE_GRID_EDGE * ((sy as usize) + SMOKE_GRID_EDGE * (sz as usize));
            let base = f32::from(cloud.density_grid[idx]) / 255.0 * cloud.opacity;
            total = total.max(base);
        }
        if total <= 0.0 {
            return 0.0;
        }

        // Apply active HE blast holes and bullet ray tunnels.
        let mut keep = 1.0_f32;
        for hole in &self.blast_holes {
            let s = hole.carve_strength();
            if s <= 0.001 {
                continue;
            }
            keep *= super::he_cavity_keep((pos_world - hole.position_world).length(), s);
        }
        for tun in &self.bullet_tunnels {
            let s = tun.carve_strength();
            if s <= 0.001 {
                continue;
            }
            let dist = dist_point_segment(pos_world, tun.start_world, tun.end_world);
            let cavity = 1.0 - smoothstep(tun.radius * 0.35, tun.radius * 1.15, dist);
            keep *= 1.0 - cavity * s;
        }
        (total * keep).clamp(0.0, 1.0)
    }
}
