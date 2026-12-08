use glam::Vec3;

use super::{
    GroundFireSystem,
    math::{
        ease_out, fire_curve, fire_lifecycle_fade, flame_seed, hash01, mix_seed, project_to_ground,
        smoothstep,
    },
    coverage::{
        SMOKE_COVERED_CELL_DENSITY, fire_light_clusters, inferno_smoke_extinguished,
    },
    types::{
        ActiveFireField, FALLBACK_FLAME_COUNT, FIRE_RADIUS_END_CURVE, FireKind, GroundFireInput,
        INFERNO_MAX_SITES, MAX_ACTIVE_FIRE_FIELDS,
    },
};
use crate::{
    camera::source_to_world,
    decals_gpu::WorldCollisionBvh,
    fx_gpu::DynamicPointLight,
    smoke_gpu::VolumetricSmokeSystem,
};

impl GroundFireSystem {
    /// Rebuilds all active molotov/incendiary fire particles, projected ground inferno fields,
    /// rising perimeter blue-purple / cyan outline trails, wall-climbing flames, smoke attenuation,
    /// and dynamic flickering fire point lights.
    pub fn update(
        &mut self,
        fires: &[GroundFireInput],
        bvh: Option<&WorldCollisionBvh>,
        smoke: Option<&VolumetricSmokeSystem>,
        time_sec: f32,
    ) {
        self.particles.clear();
        self.point_lights.clear();
        self.active_fields.clear();
        self.heat_haze_columns.clear();
        self.extinguish_latch.begin_frame(fires);
        self.bloom_smoke_slots =
            smoke.map_or_else(Vec::new, VolumetricSmokeSystem::smoke_slots_for_fire_bloom);

        for fire in fires {
            let fade =
                fire_lifecycle_fade(fire.age_sec, fire.duration_sec) * fire.alpha.clamp(0.0, 1.0);
            if fade <= 0.01 || self.extinguish_latch.is_extinguished(fire.id) {
                continue;
            }

            let origin_world = project_to_ground(source_to_world(fire.origin_source), bvh);
            let is_ct = fire.kind == FireKind::Incendiary;
            let age = fire.age_sec.max(0.0);
            let life = fire.duration_sec.max(1.0);

            // 1) Resolve ground-projected flame site positions.
            let raw_sites = self.resolve_flame_sites(fire, origin_world, bvh);
            if raw_sites.is_empty() {
                continue;
            }

            // 2) Filter sites against volumetric smoke clouds (smoke extinguishes/dims fire).
            let mut active_weight = 0.0_f32;
            let mut surviving_sites: Vec<(Vec3, f32)> = Vec::with_capacity(raw_sites.len());
            let mut covered_cells = 0usize;

            for &site_pos in &raw_sites {
                let smoke_dens =
                    smoke.map_or(0.0, |s| s.density_at_world(site_pos + Vec3::Y * 14.0));
                if smoke_dens >= SMOKE_COVERED_CELL_DENSITY {
                    covered_cells += 1;
                }
                let smoke_atten = (1.0 - smoke_dens * 1.35).clamp(0.0, 1.0);
                let cell_strength = fade * smoke_atten;
                if cell_strength <= 0.03 {
                    continue;
                }
                surviving_sites.push((site_pos, cell_strength));
                active_weight += cell_strength;
            }
            // Official law: the whole inferno dies once more than 1/3 of its cells are smoked.
            if inferno_smoke_extinguished(covered_cells, raw_sites.len()) {
                self.extinguish_latch.latch(fire.id, fire.age_sec);
                continue;
            }
            if surviving_sites.is_empty() {
                continue;
            }

            // 3) Collect projected Ground Inferno Field (`inferno_pc_50_ps`) for up to 64 sites.
            if self.active_fields.len() < MAX_ACTIVE_FIRE_FIELDS && age < 20.0 {
                let mut field_sites = Vec::with_capacity(surviving_sites.len().min(INFERNO_MAX_SITES));
                let mut bmin = Vec3::splat(f32::INFINITY);
                let mut bmax = Vec3::splat(f32::NEG_INFINITY);
                for (i, &(pos, _)) in surviving_sites.iter().take(INFERNO_MAX_SITES).enumerate() {
                    // Slight stagger of site birth offsets (0.0..0.35s) matching CS2 fire spread.
                    let birth = (i as f32 * 0.04).min(age * 0.35);
                    field_sites.push([pos.x, pos.y, pos.z, birth]);
                    bmin = bmin.min(pos);
                    bmax = bmax.max(pos);
                }
                let pad = Vec3::new(100.0 + age, f32::midpoint(100.0, age), 100.0 + age);
                self.active_fields.push(ActiveFireField {
                    sites: field_sites,
                    fire_age: age,
                    strength: (active_weight / surviving_sites.len() as f32).clamp(0.25, 1.0),
                    is_incendiary: is_ct,
                    box_min: bmin - pad,
                    box_max: bmax + pad,
                });
            }

            // 4) Emit origin-anchored flames (Molotov warm/gas OR Incendiary ignition burst/spray/flames).
            let origin_atten = fade
                * (1.0
                    - smoke.map_or(0.0, |s| s.density_at_world(origin_world + Vec3::Y * 14.0))
                        * 1.4)
                    .clamp(0.0, 1.0);
            if origin_atten > 0.02 {
                if is_ct {
                    self.emit_incendiary_origin(fire, origin_world, age, life, origin_atten, bvh);
                } else {
                    self.emit_molotov_origin(fire, origin_world, age, life, origin_atten, bvh);
                }
            }

            // 5) Emit per-site core flame tongues & centers + BVH wall climbing flames.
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

            for (idx, &(site_pos, cell_strength)) in surviving_sites.iter().enumerate() {
                let seed = flame_seed(site_pos, fire.id, idx as u32);
                let emitter_age = if warmup > 0.0 {
                    age + (1.0 - (-5.0 * age).exp()) * warmup
                } else {
                    age
                };
                if is_ct {
                    self.emit_incendiary_center_site(
                        site_pos,
                        origin_world,
                        seed,
                        age,
                        life,
                        cell_strength,
                    );
                } else {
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
                        mix_seed(fire.id, idx as u32 ^ 0xC11B),
                    );
                }
            }

            // 6) Exposed 6-sector perimeter rising flame ribbons (Molotov blue-purple / Incendiary cyan!).
            self.emit_perimeter_outline_trails(&surviving_sites, is_ct, age, life, fire.id, bvh);

            // 6b) Rising black soot column + heat-haze column above the burning cells.
            self.emit_soot_column(&surviving_sites, age, fade, fire.id);

            // 7) Up to two dynamic flickering orange point lights (clustered for wide fires).
            if active_weight > 0.05 {
                let ignition_boost = 1.0 + 0.9 * (1.0 - smoothstep(0.0, 0.55, age));
                let color = if is_ct && age < 0.55 {
                    let blend = smoothstep(0.05, 0.55, age);
                    [
                        0.68 + 0.32 * blend,
                        0.82 - 0.32 * blend,
                        1.00 - 0.82 * blend,
                    ]
                } else if is_ct {
                    [1.0, 0.54, 0.22]
                } else {
                    [1.0, 0.40, 0.10]
                };
                for (ci, cluster) in fire_light_clusters(&surviving_sites).iter().enumerate() {
                    let phase = (fire.id as f32) + ci as f32 * 2.31;
                    let flicker = 0.88
                        + 0.12 * (time_sec * 11.3 + phase * 1.7).sin()
                        + 0.06 * (time_sec * 23.7 + phase * 0.9).cos();
                    let spread_r = (140.0 + (cluster.cells as f32 * 8.0).min(140.0)).min(280.0);
                    self.point_lights.push(DynamicPointLight {
                        center_world: cluster.centroid + Vec3::Y * 22.0,
                        color,
                        radius: spread_r,
                        intensity: 3.2
                            * flicker
                            * ignition_boost
                            * (cluster.weight / 4.0).clamp(0.35, 1.4),
                    });
                }
            }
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
                .map(|&p| project_to_ground(source_to_world(p), bvh))
                .collect();
        }

        if let Some(edge) = &self.edge_template
            && !edge.positions.is_empty()
        {
            let mut sites = Vec::new();
            let step = (edge.positions.len() / 12).max(1);
            let rot = hash01(fire.id as u32) * std::f32::consts::TAU;
            let (s, c) = rot.sin_cos();
            let scale = (fire.radius / 140.0).clamp(0.5, 1.5);
            for p in edge.positions.iter().step_by(step).take(14) {
                let rx = (p[0] * c - p[1] * s) * scale;
                let ry = (p[0] * s + p[1] * c) * scale;
                let world_p = origin_world + Vec3::new(rx, p[2] * scale, -ry);
                sites.push(project_to_ground(world_p, bvh));
            }
            if let Some(filler) = &self.filler_template {
                let fstep = (filler.positions.len() / 6).max(1);
                for p in filler.positions.iter().step_by(fstep).take(6) {
                    let rx = (p[0] * c - p[1] * s) * scale;
                    let ry = (p[0] * s + p[1] * c) * scale;
                    let world_p = origin_world + Vec3::new(rx, p[2] * scale, -ry);
                    sites.push(project_to_ground(world_p, bvh));
                }
            }
            if !sites.is_empty() {
                return sites;
            }
        }

        let mut sites = Vec::with_capacity(FALLBACK_FLAME_COUNT);
        let base_turn = hash01(fire.id as u32) * std::f32::consts::TAU;
        let max_r = fire.radius.clamp(60.0, 200.0) * 0.8;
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
