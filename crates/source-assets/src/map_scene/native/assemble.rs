use std::collections::HashMap;

use super::super::BRDF_EDGE;
use super::builder::SceneBuilder;
use super::convert::{
    convert_ambient, convert_atmosphere, convert_backdrop, convert_bloom, convert_exposure,
    convert_sun_shadow,
};
use super::lighting_convert::{convert_local_ibl, convert_local_light};
use super::lighting_types::{
    NativeBrdfLut, NativeColorLut, NativeLighting, NativeLightmap, NativeTonemap, NativeWetWeather,
};
use super::material_effects_types::{
    NativeDynamicProp, NativeVisibility, NativeVisibilityRun,
};
use super::scene_types::{NativeInput, NativeMapScene, NativeSky, Textures};
use crate::{
    map_light_probes::{NativeActorLightingGrid, NativeActorProbes},
    map_render::{DrawMembership, visibility},
};
// ── Visibility cluster membership packing ───────────────────────────────────────────────

#[derive(Default)]
pub(super) struct Memberships {
    arena: Vec<u16>,
    offsets: HashMap<Vec<u16>, u32>,
}

impl Memberships {
    fn slice(&mut self, clusters: &[u16]) -> [u32; 2] {
        if clusters.is_empty() {
            return [0, 0];
        }
        let Ok(length) = u32::try_from(clusters.len()) else {
            return [0, 0];
        };
        if let Some(&offset) = self.offsets.get(clusters) {
            return [offset, length];
        }
        let Ok(offset) = u32::try_from(self.arena.len()) else {
            return [0, 0];
        };
        self.offsets.insert(clusters.to_vec(), offset);
        self.arena.extend_from_slice(clusters);
        [offset, length]
    }

    pub(super) fn runs(&mut self, draws: &[DrawMembership], triangles: &[[u32; 3]]) -> Vec<NativeVisibilityRun> {
        if draws.is_empty() || triangles.is_empty() {
            return Vec::new();
        }
        let mut ranges = Vec::<NativeVisibilityRun>::new();
        let mut last = usize::MAX;
        let mut membership = [0_u32, 0_u32];
        for (triangle_idx, &[vertex, _, _]) in triangles.iter().enumerate() {
            let previous_draw = last;
            if last == usize::MAX
                || vertex < draws[last].first_vertex
                || draws
                    .get(last + 1)
                    .is_some_and(|next| vertex >= next.first_vertex)
            {
                let draw = draws.partition_point(|draw| draw.first_vertex <= vertex);
                last = draw.checked_sub(1).unwrap_or(usize::MAX);
            }
            if last == usize::MAX || vertex >= draws[last].end_vertex {
                membership = [0, 0];
            } else if membership[1] == 0 || previous_draw != last {
                membership = self.slice(&draws[last].clusters);
            }
            let Ok(end_index) = u32::try_from((triangle_idx + 1) * 3) else {
                break;
            };
            let [membership_offset, membership_count] = membership;
            if let Some(previous) = ranges.last_mut().filter(|prev| {
                prev.membership_offset == membership_offset
                    && prev.membership_count == membership_count
            }) {
                previous.end_index = end_index;
            } else {
                ranges.push(NativeVisibilityRun {
                    end_index,
                    membership_offset,
                    membership_count,
                });
            }
        }
        if ranges.len() == 1 && ranges[0].membership_count == 0 {
            ranges.clear();
        }
        ranges
    }
}

fn convert_visibility(source: visibility::Visibility, memberships: Memberships) -> NativeVisibility {
    let row_count = source.rows.len() / source.row_bytes;
    NativeVisibility {
        min: source.min,
        max: source.max,
        grid_size: source.grid_size,
        cluster_count: source.cluster_count,
        row_bytes: source.row_bytes,
        row_count,
        sky_cluster: source.sky_cluster,
        sun_cluster: source.sun_cluster,
        nodes: source.nodes,
        regions: source.regions,
        masks: source.masks,
        rows: source.rows,
        enclosed_lists: source.enclosed_lists,
        enclosed_clusters: source.enclosed_clusters,
        memberships: memberships.arena,
    }
}

// ── Scene assembly ──────────────────────────────────────────────────────────────────────

pub(in super::super) fn assemble_native_scene(mut input: NativeInput, textures: Textures) -> NativeMapScene {
    let mut builder = SceneBuilder::new(textures);

    let (lm_scale, lightmap) = match input.lighting.lightmap {
        Some(lm) => {
            let irr = builder.push_lightmap_image(lm.irradiance);
            let dir = lm.directional.map(|img| builder.push_lightmap_image(img));
            let shadow = builder.push_lightmap_image(lm.shadow);
            (
                lm.uv_scale,
                Some(NativeLightmap {
                    irradiance: irr,
                    directional: dir,
                    shadow,
                    shadow_mask: lm.shadow_mask,
                    uv_scale: lm.uv_scale,
                }),
            )
        }
        None => ([1.0, 1.0], None),
    };

    let batches = input
        .batches
        .into_iter()
        .map(|b| {
            let draws = input
                .visibility
                .as_mut()
                .map_or_else(Vec::new, |v| v.take_draws(&b));
            builder.convert_batch(b, lm_scale, true, &draws)
        })
        .collect();

    let visibility = input.visibility.map(|v| {
        let memberships = std::mem::take(&mut builder.memberships);
        convert_visibility(v.volume, memberships)
    });

    let dynamic_props = input
        .dynamic_props
        .into_iter()
        .map(|prop| {
            let prop_batches = prop
                .geometry
                .into_iter()
                .map(|b| builder.convert_batch(b, [1.0, 1.0], false, &[]))
                .collect();
            NativeDynamicProp {
                entity_index: prop.identity.entity_index,
                hammer_unique_id: prop.identity.hammer_unique_id,
                kind: prop.identity.kind,
                classname: prop.identity.classname,
                name: prop.identity.name,
                model: prop.identity.model,
                pivot_origin: prop.identity.pivot_origin,
                initial_angles: prop.identity.initial_angles,
                initially_visible: prop.identity.initially_visible,
                health: prop.identity.health,
                spawnflags: prop.identity.spawnflags,
                distance: prop.identity.distance,
                angular_velocity: prop.identity.angular_velocity,
                batches: prop_batches,
            }
        })
        .collect();

    let sky = input.sky.map(|sky| {
        let sky_fog_backdrop = sky.fog_backdrop.map(convert_backdrop);
        let sky_fog = convert_atmosphere(&sky.fog, sky_fog_backdrop.clone());
        let sky_batches = sky
            .batches
            .into_iter()
            .map(|b| builder.convert_batch(b, [1.0, 1.0], false, &[]))
            .collect();
        let effects = builder.convert_sky_effects(sky.effects);
        NativeSky {
            reference: sky.reference,
            camera: sky.camera,
            sun_direction: sky.sun_direction,
            sun_color: sky.sun_color,
            fog: sky_fog,
            fog_backdrop: sky_fog_backdrop,
            batches: sky_batches,
            effects,
            ambient: convert_ambient(sky.ambient),
        }
    });

    let backdrop = input.backdrop.map(convert_backdrop);
    let fog_backdrop = input.fog_backdrop.map(convert_backdrop);
    let environment_brdf = input.environment_brdf.map(|data| NativeBrdfLut {
        #[allow(clippy::cast_possible_truncation, reason = "BRDF_EDGE is 64")]
        edge: BRDF_EDGE as u32,
        data,
    });

    let tonemap = build_native_tonemap(input.lighting.tonemap);

    let exposure = input.lighting.exposure.compensation.clamp(0.25, 4.0)
        * (input.lighting.tonemap.scale / 2.8).clamp(0.35, 3.0);

    let local_ibl = input
        .lighting
        .local_ibl
        .map(|ibl| convert_local_ibl(ibl, environment_brdf.clone()));

    let actor_probes = if !input.probe_volumes.is_empty() || input.actor_lighting.is_some() {
        Some(NativeActorProbes {
            volumes: input.probe_volumes,
            grid: input.actor_lighting.map(|grid| NativeActorLightingGrid {
                origin: grid.origin,
                step: grid.step,
                dimensions: grid.dimensions,
                data: grid.data,
            }),
        })
    } else {
        None
    };

    NativeMapScene {
        textures: builder.textures,
        foliage_volumes: builder.foliage_volumes,
        materials: builder.materials,
        batches,
        visibility,
        dynamic_props,
        lighting: NativeLighting {
            sun_direction: input.lighting.sun_direction,
            sun_color: input.lighting.sun_color,
            sun_shadow: input.lighting.sun_shadow.map(convert_sun_shadow),
            sky_color: [0.45, 0.58, 0.78],
            ground_color: [0.22, 0.20, 0.18],
            exposure,
            exposure_params: convert_exposure(input.lighting.exposure),
            tonemap,
            bloom: input.lighting.bloom.map(convert_bloom),
            color_correction: input.lighting.color_correction.map(|lut| NativeColorLut {
                size: lut.size,
                data: lut.data,
            }),
            local_ibl,
            environment_brdf,
            baked_local_lights: input
                .baked_local_lights
                .into_iter()
                .map(convert_local_light)
                .collect(),
            fog: convert_atmosphere(&input.lighting.fog, fog_backdrop),
            wet_weather: input.lighting.wet_weather.map(|w| NativeWetWeather {
                coverage: w.coverage,
                drying: w.drying,
                rain: w.rain,
                ripples: w.ripples,
                direction: w.direction,
            }),
            lightmap,
            has_light_probes: input.has_light_probes,
            actor_probes,
            post_volumes: input.lighting.post_volumes,
        },
        sky,
        backdrop,
        ambient: convert_ambient(input.ambient),
        report: input.report,
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "GPU uniforms store single-precision filmic curve coefficients"
)]
fn build_native_tonemap(tm: super::super::shading::Tonemap) -> NativeTonemap {
    let shoulder = f64::from(tm.shoulder);
    let lin_str = f64::from(tm.linear_strength);
    let lin_ang = f64::from(tm.linear_angle);
    let toe_str = f64::from(tm.toe_strength);
    let toe_num = f64::from(tm.toe_num);
    let toe_den = f64::from(tm.toe_den);
    let white = f64::from(tm.white).max(0.01);
    let num_a = shoulder * (toe_den - toe_num);
    let num_b = lin_str * (lin_ang * toe_den - toe_num);
    let den_a = toe_den * shoulder;
    let den_b = toe_den * lin_str;
    let den_c = toe_den * toe_den * toe_str;
    let at_white =
        white * (num_a * white + num_b) / (white * (den_a * white + den_b) + den_c).max(1e-9);
    let gain = if at_white.is_finite() && at_white.abs() > 1e-6 {
        1.0 / at_white
    } else {
        1.0
    };
    NativeTonemap {
        p: num_a as f32,
        q: num_b as f32,
        r: den_a as f32,
        s: den_b as f32,
        u: den_c as f32,
        scale: tm.scale.max(0.05),
        white: white as f32,
        gain: gain as f32,
    }
}

#[cfg(test)]
mod tests {
    use super::build_native_tonemap;
    use super::super::super::shading::Tonemap;

    #[test]
    fn negative_at_white_tonemap_preserves_signed_gain_like_mirage() {
        // de_mirage VPOST curve has shoulder=0, linear_strength=0.001, linear_angle=0.001,
        // toe_strength=1, toe_num=1, toe_den=1 -> num_b=-0.000999, at_white=-0.002818.
        let tm = build_native_tonemap(Tonemap {
            shoulder: 0.0,
            linear_strength: 0.001,
            linear_angle: 0.001,
            toe_strength: 1.0,
            toe_num: 1.0,
            toe_den: 1.0,
            scale: 2.24,
            white: 2.828_427,
        });
        assert!(tm.gain < -300.0, "expected negative gain ~-354.9, got {}", tm.gain);
        let w = tm.white;
        let eval_white = (w * (tm.p * w + tm.q) / (w * (tm.r * w + tm.s) + tm.u)) * tm.gain;
        assert!((eval_white - 1.0).abs() < 1e-3, "white point must map to 1.0, got {eval_white}");
    }
}
