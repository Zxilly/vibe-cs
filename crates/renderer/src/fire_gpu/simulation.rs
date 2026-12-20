use std::collections::BTreeMap;

use glam::Vec3;

use super::{
    GroundFireSystem,
    math::{
        ease_out, fire_curve, fire_lifecycle_fade, flame_seed, hash01, mix_seed, project_to_ground,
        smoothstep,
    },
    types::{
        ActiveFireField, FALLBACK_FLAME_COUNT, FIRE_RADIUS_END_CURVE, FireKind, FireSite,
        GroundFireInput, INFERNO_MAX_SITES, MAX_ACTIVE_FIRE_FIELDS,
    },
};
use crate::{camera::source_to_world, decals_gpu::WorldCollisionBvh};

impl GroundFireSystem {
    /// Rebuilds all active molotov/incendiary fire particles, projected ground inferno fields,
    /// rising perimeter blackbody-red / cyan outline trails, and wall-climbing flames.
    pub fn update(
        &mut self,
        fires: &[GroundFireInput],
        bvh: Option<&WorldCollisionBvh>,
        time_sec: f32,
    ) {
        self.particles.clear();
        self.point_lights.clear();
        self.active_fields.clear();
        self.heat_haze.clear_instances();
        for fire in fires {
            let fade =
                fire_lifecycle_fade(fire.age_sec, fire.duration_sec) * fire.alpha.clamp(0.0, 1.0);
            let impact = fire.kind == FireKind::Incendiary
                && (0.0..1.5).contains(&fire.age_sec)
                && fire.age_sec < fire.duration_sec
                && fire.alpha > 0.0;
            if !impact && fade <= 0.01 {
                continue;
            }

            let origin_world = project_to_ground(source_to_world(fire.origin_source), bvh);
            if impact {
                self.emit_incendiary_impact(fire, origin_world, bvh);
                if fade <= 0.01 {
                    continue;
                }
            }
            let is_ct = fire.kind == FireKind::Incendiary;
            let age = fire.age_sec.max(0.0);
            let life = fire.duration_sec.max(1.0);

            // 1) Resolve ground-projected flame site positions (recorded demo flames always win).
            let raw_sites = self.resolve_flame_sites(fire, origin_world, bvh);
            if raw_sites.is_empty() {
                continue;
            }
            let sites: Vec<FireSite> = raw_sites
                .into_iter()
                .enumerate()
                .map(|(index, pos)| {
                    let birth = fire
                        .flames_source
                        .get(index)
                        .map_or(0.0, |cell| cell.birth_sec);
                    let strength =
                        fire_lifecycle_fade(age - birth, life - birth) * fire.alpha.clamp(0.0, 1.0);
                    FireSite {
                        pos,
                        birth,
                        strength,
                    }
                })
                .collect();

            // 2) Collect projected Ground Inferno Field (`inferno_pc_50_ps`) for up to 64 sites.
            if self.active_fields.len() < MAX_ACTIVE_FIRE_FIELDS && age < 20.0 {
                let mut field_sites = Vec::with_capacity(sites.len().min(INFERNO_MAX_SITES));
                let mut bmin = Vec3::splat(f32::INFINITY);
                let mut bmax = Vec3::splat(f32::NEG_INFINITY);
                for &FireSite { pos, birth, .. } in sites.iter().take(INFERNO_MAX_SITES) {
                    field_sites.push([pos.x, pos.y, pos.z, birth]);
                    bmin = bmin.min(pos);
                    bmax = bmax.max(pos);
                }
                let pad = Vec3::new(100.0 + age, f32::midpoint(100.0, age), 100.0 + age);
                self.active_fields.push(ActiveFireField {
                    sites: field_sites,
                    fire_age: age,
                    strength: fade,
                    is_incendiary: is_ct,
                    box_min: bmin - pad,
                    box_max: bmax + pad,
                });
            }

            // 3) Emit origin-anchored flames (Molotov warm/gas OR Incendiary ignition burst/spray/flames).
            if is_ct {
                self.emit_incendiary_origin(fire, origin_world, age, life, fade, bvh);
                self.emit_incendiary_fill(fire, &sites, origin_world, bvh);
            } else {
                self.emit_molotov_origin(fire, origin_world, age, life, fade, bvh);
            }

            // 4) Emit per-site core flame tongues & centers + BVH wall climbing flames.
            let kindle = 0.35 + 0.65 * ease_out(age / 0.4);
            let end_cap = if is_ct {
                0.0
            } else {
                smoothstep(5.0, 6.0, age)
            };
            let sprite_radius =
                kindle * fire_curve(FIRE_RADIUS_END_CURVE, age) * (1.0 - 0.5 * end_cap);
            let warmup = if is_ct {
                0.0
            } else {
                0.24 * (1.0 - smoothstep(2.8, 4.4, age))
            };

            for &FireSite {
                pos: site_pos,
                birth,
                strength: cell_strength,
            } in &sites
            {
                let age = age - birth;
                let seed = flame_seed(site_pos, fire.id, 0);
                let emitter_age = if warmup > 0.0 {
                    age + (1.0 - (-5.0 * age).exp()) * warmup
                } else {
                    age
                };
                if !is_ct {
                    self.emit_molotov_main_site(
                        site_pos,
                        seed,
                        emitter_age,
                        sprite_radius,
                        cell_strength,
                    );
                    self.emit_molotov_center_site(
                        site_pos,
                        origin_world,
                        seed,
                        emitter_age,
                        cell_strength,
                    );
                }

                if let Some(bvh) = bvh {
                    self.emit_wall_climb_flames(
                        site_pos,
                        bvh,
                        is_ct,
                        age,
                        time_sec,
                        cell_strength,
                        mix_seed(fire.id, seed.to_bits() ^ 0xC11B),
                    );
                }
            }

            // Only exposed sectors emit perimeter trails.
            self.emit_perimeter_outline_trails(&sites, is_ct, age, life, fire.id, bvh);

            // 6) Premultiplied dark soot billows rising off the burning sites (`KIND_SOOT`).
            self.emit_soot_plumes(&sites, is_ct, age, fire.id);
        }
    }

    pub(super) fn resolve_flame_sites(
        &self,
        fire: &GroundFireInput,
        origin_world: Vec3,
        bvh: Option<&WorldCollisionBvh>,
    ) -> Vec<Vec3> {
        if !fire.flames_source.is_empty() {
            return fire
                .flames_source
                .iter()
                .map(|cell| project_to_ground(source_to_world(cell.position), bvh))
                .collect();
        }

        // Bin SNAP `fire_edge` (`rimSectors = 7`) and `fire_filler` (`fillGridRadius = 2`)
        // templates matching `08e0becc:groundFireLayout.ts`.
        if let Some(edge) = &self.edge_template
            && !edge.positions.is_empty()
        {
            let mut min_x = f32::INFINITY;
            let mut min_y = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            let mut max_y = f32::NEG_INFINITY;
            for p in &edge.positions {
                min_x = min_x.min(p[0]);
                min_y = min_y.min(p[1]);
                max_x = max_x.max(p[0]);
                max_y = max_y.max(p[1]);
            }
            let cx = f32::midpoint(min_x, max_x);
            let cy = f32::midpoint(min_y, max_y);
            let extent = (max_x - min_x).max(max_y - min_y).max(1.0) * 0.5;
            let footprint_r = self
                .filler_template
                .as_ref()
                .and_then(|f| f.radii.first().copied())
                .filter(|r| r.is_finite() && *r > 1.0)
                .unwrap_or(fire.radius.clamp(60.0, 200.0));
            let rot = hash01(fire.id as u32) * std::f32::consts::TAU;
            let (s, c) = rot.sin_cos();

            let mut sites = Vec::new();
            // Site order feeds both birth times and particle seeds on every frame.
            let mut edge_bins = BTreeMap::new();
            for p in &edge.positions {
                let nx = (p[0] - cx) / extent;
                let ny = (p[1] - cy) / extent;
                let ang = ny.atan2(nx);
                let len = nx.hypot(ny);
                let sector = (((ang + std::f32::consts::PI) / std::f32::consts::TAU * 7.0).floor()
                    as i32)
                    .rem_euclid(7);
                let score = -len;
                let reach = footprint_r * 0.5;
                let scale = reach / len.max(1.0);
                let cand = [scale * nx, scale * ny, p[2]];
                if edge_bins.get(&sector).is_none_or(|(best, _)| score < *best) {
                    edge_bins.insert(sector, (score, cand));
                }
            }
            for (_, p) in edge_bins.into_values() {
                let rx = p[0] * c - p[1] * s;
                let ry = p[0] * s + p[1] * c;
                sites.push(project_to_ground(
                    origin_world + Vec3::new(rx, p[2], -ry),
                    bvh,
                ));
            }
            if let Some(filler) = &self.filler_template {
                let mut fill_bins = BTreeMap::new();
                for (i, p) in filler.positions.iter().enumerate() {
                    let nx = (p[0] - cx) / extent;
                    let ny = (p[1] - cy) / extent;
                    let gx = (2.0 * nx).round().clamp(-2.0, 2.0) as i32;
                    let gy = (2.0 * ny).round().clamp(-2.0, 2.0) as i32;
                    let key = gx + 5 * gy;
                    let score = (2.0 * nx - gx as f32).powi(2) + (2.0 * ny - gy as f32).powi(2);
                    let reach = filler.radii.get(i).copied().unwrap_or(footprint_r);
                    let len = nx.hypot(ny).max(1.0);
                    let scale = reach / len;
                    let cand = [scale * nx, scale * ny, p[2]];
                    if fill_bins.get(&key).is_none_or(|(best, _)| score < *best) {
                        fill_bins.insert(key, (score, cand));
                    }
                }
                for (_, p) in fill_bins.into_values() {
                    let rx = p[0] * c - p[1] * s;
                    let ry = p[0] * s + p[1] * c;
                    sites.push(project_to_ground(
                        origin_world + Vec3::new(rx, p[2], -ry),
                        bvh,
                    ));
                }
            }
            if !sites.is_empty() {
                return sites;
            }
        }

        // `08e0becc:groundFireSprites.ts` fallback: 11 golden-angle flames (`fallbackRadius = 150`, `spreadRatio = 0.8`).
        let mut sites = Vec::with_capacity(FALLBACK_FLAME_COUNT);
        let base_turn = hash01(fire.id as u32) * std::f32::consts::TAU;
        let max_r = 150.0 * 0.8;
        let spread = smoothstep(0.0, 0.65, fire.age_sec).max(0.25);
        for i in 0..FALLBACK_FLAME_COUNT {
            let frac = i as f32 / FALLBACK_FLAME_COUNT as f32;
            let r = max_r * frac.sqrt() * spread;
            let ang = base_turn + i as f32 * 2.399_963_2;
            let p = origin_world + Vec3::new(ang.cos() * r, 0.0, ang.sin() * r);
            sites.push(project_to_ground(p, bvh));
        }
        sites
    }
}
