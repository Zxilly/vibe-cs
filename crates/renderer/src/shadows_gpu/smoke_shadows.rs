use glam::{Vec3, Vec4};

use crate::{
    camera::{CameraMatrices, source_to_world},
    smoke_gpu::{SMOKE_CELL_SIZE, SMOKE_GRID_EDGE, SmokeBlastHole, SmokeBulletTunnel},
};

use super::{
    MAX_SMOKE_SHADOW_CASTERS, SMOKE_SHADOW_CHANNELS, SMOKE_SHADOW_TILE_EDGE, SUN_DIR_LEN_SQ_EPS,
    ShadowSmokeVoxelCaster, ShadowSystem,
    frustum::extract_shadow_frustum_planes,
    smoke_cavities::{smoke_volume_intersects_cavities, smoothstep_f32},
    smoke_projection::{build_smoke_shadow_basis, project_smoke_voxels_into_scratch},
    uniforms::SmokeShadowTileSlot,
};

const SMOKE_RANK_CAP_FADE_MARGIN: f32 = 0.25;
const SMOKE_RANK_VISIBILITY_FADE: f32 = 4.0 * SMOKE_CELL_SIZE;
const SMOKE_RANK_DISTANCE_SCALE_SQ: f32 = (8.0 * SMOKE_CELL_SIZE) * (8.0 * SMOKE_CELL_SIZE);
const SMOKE_RANK_OFFSCREEN_BASE_WEIGHT: f32 = 0.25;
const SMOKE_RANK_IN_VIEW_BONUS_WEIGHT: f32 = 0.75;

impl ShadowSystem {
    /// Projects up to [`MAX_SMOKE_SHADOW_CASTERS`] (`16`) active 32鲁 volumetric smoke voxel fields
    /// along `sun_dir_world` into the `48 脳 48 脳 16` `Rg8Unorm` shadow atlas and updates `@group(3)`
    /// uniforms (`968dc392:smokeSunShadows.ts`).
    ///
    /// Active HE [`SmokeBlastHole`]s and [`SmokeBulletTunnel`]s are carved directly into the
    /// projected 32鲁 density grids so grenade blast holes and bullet tunnels punch light straight
    /// through the smoke shadow.
    pub fn update_smoke_voxel_casters(
        &mut self,
        queue: &wgpu::Queue,
        sun_dir_world: Vec3,
        camera: Option<&CameraMatrices>,
        casters: &[ShadowSmokeVoxelCaster<'_>],
        blast_holes: &[SmokeBlastHole],
        bullet_tunnels: &[SmokeBulletTunnel],
    ) -> usize {
        let sun_len_sq = sun_dir_world.length_squared();
        if !sun_len_sq.is_finite() || sun_len_sq < SUN_DIR_LEN_SQ_EPS || casters.is_empty() {
            self.active_smoke_voxel_count = 0;
            self.uniforms.smoke_shadow_u[3] = 0.0;
            queue.write_buffer(&self.sample_uniform_buf, 0, bytemuck::bytes_of(&self.uniforms));
            return 0;
        }

        let sun_w = sun_dir_world / sun_len_sq.sqrt();
        // Convert renderer Y-up sun direction to Source Z-up: `(x, -z, y)`.
        let sun_src = Vec3::new(sun_w.x, -sun_w.z, sun_w.y).normalize();
        if self.smoke_voxel_sun_src.distance_squared(sun_src) > 1e-8 {
            self.smoke_tiles = [None; MAX_SMOKE_SHADOW_CASTERS];
            let (u, v) = build_smoke_shadow_basis(sun_src);
            self.smoke_voxel_sun_src = sun_src;
            self.smoke_voxel_u = u;
            self.smoke_voxel_v = v;
        }
        let basis = [self.smoke_voxel_u, self.smoke_voxel_v, self.smoke_voxel_sun_src];

        // Collect valid casters with non-empty voxel runs and positive opacity.
        let mut eligible: Vec<usize> = casters
            .iter()
            .enumerate()
            .filter_map(|(idx, c)| {
                if c.opacity.is_finite() && c.opacity > 0.01 && !c.core_runs.is_empty() {
                    Some(idx)
                } else {
                    None
                }
            })
            .collect();

        if eligible.is_empty() {
            self.active_smoke_voxel_count = 0;
            self.uniforms.smoke_shadow_u[3] = 0.0;
            queue.write_buffer(&self.sample_uniform_buf, 0, bytemuck::bytes_of(&self.uniforms));
            return 0;
        }

        // Rank casters when over budget (> 16) matching `SMOKE_SUN_SHADOW_CONFIG.ranking`.
        let mut selected: Vec<(usize, f32)> = if eligible.len() > MAX_SMOKE_SHADOW_CASTERS {
            let frustum = camera.map(|cam| extract_shadow_frustum_planes(cam.view_proj));
            let eye = camera.map(|cam| cam.eye);
            let mut ranked: Vec<(usize, f32)> = eligible
                .drain(..)
                .map(|idx| {
                    let c = &casters[idx];
                    let score = smoke_caster_rank_score(c, frustum.as_ref(), eye);
                    (idx, score)
                })
                .collect();
            ranked.sort_by(|a, b| {
                b.1.total_cmp(&a.1)
                    .then_with(|| casters[b.0].id.cmp(&casters[a.0].id))
            });
            let cutoff = ranked[MAX_SMOKE_SHADOW_CASTERS].1;
            ranked
                .into_iter()
                .take(MAX_SMOKE_SHADOW_CASTERS)
                .map(|(idx, score)| {
                    let w = if cutoff > 0.0 {
                        smoothstep_f32(
                            cutoff,
                            cutoff * (1.0 + SMOKE_RANK_CAP_FADE_MARGIN),
                            score,
                        )
                    } else {
                        1.0
                    };
                    (idx, w)
                })
                .collect()
        } else {
            eligible.into_iter().map(|idx| (idx, 1.0)).collect()
        };

        // Evict dead tile slots so stable smoke IDs retain their atlas layer across frames.
        for slot in &mut self.smoke_tiles {
            if let Some(tile) = slot
                && !selected.iter().any(|&(idx, _)| casters[idx].id == tile.id)
            {
                *slot = None;
            }
        }

        let mut rects = [[0.0_f32; 4]; MAX_SMOKE_SHADOW_CASTERS];
        let mut depths = [[0.0_f32; 4]; MAX_SMOKE_SHADOW_CASTERS];
        let mut count = 0usize;

        for (idx, rank_weight) in selected.drain(..) {
            let caster = &casters[idx];
            let has_cavities = smoke_volume_intersects_cavities(
                caster.origin_source,
                blast_holes,
                bullet_tunnels,
            );

            let layer = if let Some(pos) = self
                .smoke_tiles
                .iter()
                .position(|t| t.is_some_and(|slot| slot.id == caster.id))
            {
                pos
            } else if let Some(free) = self.smoke_tiles.iter().position(Option::is_none) {
                free
            } else {
                continue;
            };

            let cache_hit = !has_cavities
                && self.smoke_tiles[layer].is_some_and(|slot| {
                    slot.id == caster.id && slot.revision == caster.revision && !slot.carved
                });

            let projection = if cache_hit {
                self.smoke_tiles[layer].expect("cache hit").projection
            } else {
                let Some(proj) = project_smoke_voxels_into_scratch(
                    caster.origin_source,
                    caster.core_runs,
                    caster.expanded_runs,
                    basis,
                    if has_cavities { blast_holes } else { &[] },
                    if has_cavities { bullet_tunnels } else { &[] },
                    &mut self.smoke_core_grid,
                    &mut self.smoke_expanded_grid,
                    &mut self.smoke_tile_scratch,
                ) else {
                    self.smoke_tiles[layer] = None;
                    continue;
                };
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.smoke_atlas_tex,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: 0,
                            y: 0,
                            z: layer as u32,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &self.smoke_tile_scratch,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(SMOKE_SHADOW_TILE_EDGE * SMOKE_SHADOW_CHANNELS as u32),
                        rows_per_image: Some(SMOKE_SHADOW_TILE_EDGE),
                    },
                    wgpu::Extent3d {
                        width: SMOKE_SHADOW_TILE_EDGE,
                        height: SMOKE_SHADOW_TILE_EDGE,
                        depth_or_array_layers: 1,
                    },
                );
                self.smoke_tiles[layer] = Some(SmokeShadowTileSlot {
                    id: caster.id,
                    revision: caster.revision,
                    carved: has_cavities,
                    projection: proj,
                });
                proj
            };

            let src = Vec3::from_array(caster.origin_source);
            let op = caster.opacity.clamp(0.0, 1.0);
            rects[count] = [
                self.smoke_voxel_u.dot(src) + projection.minimum[0],
                self.smoke_voxel_v.dot(src) + projection.minimum[1],
                projection.inverse_span[0],
                projection.inverse_span[1],
            ];
            depths[count] = [
                self.smoke_voxel_sun_src.dot(src) + projection.minimum[2],
                projection.inverse_span[2],
                op * op * rank_weight,
                layer as f32,
            ];
            count += 1;
        }

        self.active_smoke_voxel_count = count;
        self.uniforms.smoke_shadow_u = [
            self.smoke_voxel_u.x,
            self.smoke_voxel_u.y,
            self.smoke_voxel_u.z,
            count as f32,
        ];
        self.uniforms.smoke_shadow_v = [
            self.smoke_voxel_v.x,
            self.smoke_voxel_v.y,
            self.smoke_voxel_v.z,
            0.0,
        ];
        self.uniforms.smoke_shadow_sun = [
            self.smoke_voxel_sun_src.x,
            self.smoke_voxel_sun_src.y,
            self.smoke_voxel_sun_src.z,
            0.0,
        ];
        self.uniforms.smoke_shadow_rects = rects;
        self.uniforms.smoke_shadow_depths = depths;
        queue.write_buffer(&self.sample_uniform_buf, 0, bytemuck::bytes_of(&self.uniforms));
        count
    }
}

fn smoke_caster_rank_score(
    caster: &ShadowSmokeVoxelCaster<'_>,
    frustum: Option<&[Vec4; 6]>,
    eye: Option<Vec3>,
) -> f32 {
    let mass: f32 = caster
        .core_runs
        .iter()
        .map(|r| f32::from(r.length) * (f32::from(r.density) / 255.0))
        .sum();
    let op = caster.opacity.clamp(0.0, 1.0);
    let density = op * op * mass;
    let (Some(planes), Some(cam_eye)) = (frustum, eye) else {
        return density;
    };
    let center = source_to_world(caster.origin_source);
    let half = (SMOKE_GRID_EDGE as f32 * SMOKE_CELL_SIZE) * 0.5;
    let min_w = center - Vec3::splat(half);
    let max_w = center + Vec3::splat(half);
    let mut visibility = f32::INFINITY;
    for plane in planes {
        let sx = if plane.x < 0.0 { min_w.x } else { max_w.x };
        let sy = if plane.y < 0.0 { min_w.y } else { max_w.y };
        let sz = if plane.z < 0.0 { min_w.z } else { max_w.z };
        visibility = visibility.min(plane.x * sx + plane.y * sy + plane.z * sz + plane.w);
    }
    let in_view = smoothstep_f32(-SMOKE_RANK_VISIBILITY_FADE, SMOKE_RANK_VISIBILITY_FADE, visibility);
    let dist_sq = center.distance_squared(cam_eye);
    density * (SMOKE_RANK_OFFSCREEN_BASE_WEIGHT + SMOKE_RANK_IN_VIEW_BONUS_WEIGHT * in_view)
        / (1.0 + dist_sq / SMOKE_RANK_DISTANCE_SCALE_SQ)
}
