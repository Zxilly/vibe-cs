//! Flying RenderTrails and scrolling RenderRopes. Weapon selection and
//! remote cadence follow m_szTracerParticle and m_nTracerFrequency in weapons.vdata.

use glam::Vec3;
use vibe_cs_source_assets::{ParticleProfile, TracerLayer};

mod rope;

use super::{
    CombatFxSystem,
    geometry::{biased_range, hash01, range_sample, sprite_color},
    muzzle_bloom,
    sprite_sheet::append_tapered_ribbon_quad,
    types::{DrawBatch, MAX_SPRITE_QUADS, SheetId, TracerInput},
};

impl TracerInput {
    pub(crate) const MAX_AGE_SEC: f32 = 0.11;

    fn reached_body(&self, speed: f32) -> bool {
        self.body_distance
            .is_some_and(|distance| self.age_sec * speed >= distance)
    }

    fn seed(&self) -> u32 {
        self.end_world.x.to_bits()
            ^ self.end_world.z.to_bits().rotate_left(13)
            ^ self.shot_index.unwrap_or_default()
    }

    fn exposure_start(&self, exposure_sec: f32) -> f32 {
        if exposure_sec > 0. {
            (self.age_sec / exposure_sec).floor() * exposure_sec
        } else {
            self.age_sec
        }
    }
}
const TRACER_DEFAULT_SPEED: f32 = 18_000.0;
const TRACER_MIN_LEN: f32 = 0.01;
const AUTO_TRACER_CADENCE: u32 = 3;

const ITEM_AK47: u32 = 7;
const ITEM_AUG: u32 = 8;
const ITEM_AWP: u32 = 9;
const ITEM_FAMAS: u32 = 10;
const ITEM_G3SG1: u32 = 11;
const ITEM_GALIL: u32 = 13;
const ITEM_M4A4: u32 = 16;
const ITEM_MP5SD: u32 = 23;
const ITEM_TASER: u32 = 31;
const ITEM_SCAR20: u32 = 38;
const ITEM_SG553: u32 = 39;
const ITEM_SSG08: u32 = 40;
const ITEM_M4A1S: u32 = 60;

pub(super) fn is_pistol_item(item: u32) -> bool {
    matches!(item, 1 | 2 | 3 | 4 | 30 | 32 | 36 | 61 | 63 | 64)
}

pub(super) fn is_smg_item(item: u32) -> bool {
    matches!(item, 17 | 19 | ITEM_MP5SD | 24 | 26 | 33 | 34)
}

pub(super) fn is_sniper_item(item: u32) -> bool {
    matches!(item, ITEM_AWP | ITEM_SSG08 | ITEM_SCAR20 | ITEM_G3SG1)
}

pub(super) fn is_suppressed_shot(item: Option<u32>, silenced: bool) -> bool {
    // M4A1-S and USP-S use [3, 0] and [1, 0] respectively. Both can be
    // unscrewed, so only the MP5-SD is permanently suppressed.
    silenced || item == Some(ITEM_MP5SD)
}

// The scoped assault rifles and machine guns scroll an image along fixed
// particles. AWP, SCAR and SSG use different distance and view remaps.
fn tracer_profile(item: u32) -> (&'static str, Option<SheetId>) {
    match item {
        ITEM_AUG | ITEM_SG553 => ("tracerAug", Some(SheetId::TracerAug)),
        14 | 28 => ("tracerMachineGun", Some(SheetId::TracerMachineGun)),
        id if is_smg_item(id) => ("tracerSmg", Some(SheetId::TracerRope)),
        id if is_pistol_item(id) => ("tracerPistol", None),
        ITEM_AWP => ("tracerSniper", None),
        ITEM_SCAR20 => ("tracerScar", None),
        ITEM_G3SG1 | ITEM_SSG08 => ("tracerSsg", None),
        25 | 27 | 29 | 35 => ("tracerShotgun", None),
        _ => ("tracerRifle", None),
    }
}

fn has_three_shot_cadence(item: u32) -> bool {
    is_smg_item(item)
        || matches!(
            item,
            ITEM_AK47 | ITEM_M4A4 | ITEM_M4A1S | ITEM_FAMAS | ITEM_GALIL | ITEM_AUG | ITEM_SG553
        )
}

#[test]
fn weapon_graph_and_remote_frequency_match_weapons_vdata() {
    for (items, profile, sheet, frequency) in [
        (&[8, 39][..], "tracerAug", Some(SheetId::TracerAug), 3),
        (
            &[14, 28],
            "tracerMachineGun",
            Some(SheetId::TracerMachineGun),
            1,
        ),
        (
            &[17, 19, 24, 26, 33, 34],
            "tracerSmg",
            Some(SheetId::TracerRope),
            3,
        ),
        (&[7, 10, 13, 16, 60], "tracerRifle", None, 3),
        (
            &[1, 2, 3, 4, 30, 32, 36, 61, 63, 64],
            "tracerPistol",
            None,
            1,
        ),
        (&[9], "tracerSniper", None, 1),
        (&[11, 40], "tracerSsg", None, 1),
        (&[38], "tracerScar", None, 1),
        (&[25, 27, 29, 35], "tracerShotgun", None, 1),
    ] {
        for &item in items {
            assert_eq!(tracer_profile(item), (profile, sheet));
            for i in 0..6u32 {
                assert_eq!(
                    combat_shot_has_tracer(Some(item), false, Some(i), false),
                    i.is_multiple_of(frequency)
                );
                assert!(combat_shot_has_tracer(Some(item), false, Some(i), true));
            }
        }
    }
    for pov in [true, false] {
        assert!(!combat_shot_has_tracer(Some(31), false, Some(0), pov));
        assert!(!combat_shot_has_tracer(Some(23), false, Some(0), pov));
    }
}

/// In-eye playback shows each unsuppressed round. Other observers see
/// automatic rifles and SMGs at the weapon's one-in-three cadence.
#[must_use]
pub fn combat_shot_has_tracer(
    weapon_item_def: Option<u32>,
    suppressed: bool,
    shot_index: Option<u32>,
    pov: bool,
) -> bool {
    // weapon_tracers_taser dispatches two wires and an impact glow only.
    if weapon_item_def == Some(ITEM_TASER) || is_suppressed_shot(weapon_item_def, suppressed) {
        return false;
    }
    pov || !weapon_item_def.is_some_and(has_three_shot_cadence)
        || shot_index.unwrap_or(0).is_multiple_of(AUTO_TRACER_CADENCE)
}

/// Sweep a bullet through its capture interval, or evaluate an instantaneous
/// preview when `exposure_sec` is zero. Short flights can fit in one frame.
#[must_use]
pub fn evaluate_tracer_segment(
    shot: &TracerInput,
    exposure_sec: f32,
    profile: Option<&ParticleProfile>,
    overlay: bool,
) -> Option<(Vec3, Vec3, f32)> {
    let age_sec = shot.age_sec;
    // Both passes must sample the same flight and trail length for a shot.
    let seed = shot.seed();
    let speed = range_sample(
        profile.and_then(|p| p.speed),
        [TRACER_DEFAULT_SPEED; 2],
        seed ^ 2,
    );
    let begin = shot.exposure_start(exposure_sec);
    // A hit within the firing tick keeps the full streak through the
    // exposure containing the contact. At high fps that can be the
    // second exposure. Later contacts cut flight at their sampled time.
    let body_time = shot.body_distance.map(|d| d / speed);
    let opening_contact =
        exposure_sec > 0. && body_time.is_some_and(|t| t < shot.simulation_step_sec && begin < t);
    if !(0.0..TracerInput::MAX_AGE_SEC).contains(&age_sec)
        || (!opening_contact && shot.reached_body(speed))
    {
        return None;
    }
    let start = shot.start_world;
    let ray = shot.end_world - start;
    let length = ray.length();
    if length <= TRACER_MIN_LEN {
        return None;
    }
    let graph = profile.and_then(|p| p.tracer.as_deref());
    // C_INIT_MoveBetweenPoints uses a constant speed. The first exposure
    // starts at dispatch, even when the firing tick is between output frames.
    let lifetime_scale = graph
        .and_then(|g| g.lifetime_distance)
        .map_or(1., |range| fraction(length, range));
    let lifetime = length / speed * lifetime_scale;
    if begin >= lifetime {
        return None;
    }
    let end_time = (begin + exposure_sec).min(lifetime);
    let head = speed * end_time;
    let trail_time = biased_range(
        profile.and_then(|p| p.trail_time).unwrap_or([0.05; 2]),
        profile.and_then(|p| p.trail_time_bias),
        seed ^ 3,
    );
    let max_length = profile.and_then(|p| p.max_trail_length).unwrap_or(900.);
    let mut reach = speed * trail_time;
    if let Some(graph) = graph {
        // CP3 scales the initial trail time. DistanceToTransform then
        // scales that value by travel from CP0, independently of the eye.
        let layer = graph.layers[usize::from(overlay)];
        let [near, far] = graph.distance_scale;
        let distance_scale = near + (far - near) * fraction(head, graph.distance);
        let ramp = ((begin + exposure_sec) / layer.length_fade_in).min(1.);
        // FadeAndKillForTracers shortens the final step by the fraction
        // the bullet actually flew. A contact resolved separately from
        // dispatch limits its duration, not the projected wall position.
        let stop = body_time
            .filter(|_| !opening_contact)
            .map_or(lifetime, |t| lifetime.min(t));
        let lived = if exposure_sec > 0. {
            ((stop - begin) / exposure_sec).min(1.)
        } else {
            1.
        };
        reach *= graph.time_scale[usize::from(shot.pov)] * distance_scale * ramp * lived;
    }
    let tail = (head - reach.min(max_length)).max(0.);
    // Keep the brightest sample crossed during the exposure, including
    // flights shorter than one output frame.
    let fade_in = graph.map_or([0.2, 0.35], |g| g.fade_in);
    let fade_out = graph.map_or(0.95, |g| g.fade_out_start);
    let fade =
        fraction(end_time / lifetime, fade_in).min(1. - fraction(begin / lifetime, [fade_out, 1.]));
    (fade > 0. && head > tail).then(|| {
        let dir = ray / length;
        (start + dir * tail, start + dir * head.min(length), fade)
    })
}

fn fraction(value: f32, [lo, hi]: [f32; 2]) -> f32 {
    ((value - lo) / (hi - lo)).clamp(0., 1.)
}

fn tracer_alpha(value: f32) -> f32 {
    (255. * value).floor() / 255.
}

#[test]
fn trail_color_decodes_the_packed_srgb_vertex() {
    let rgb = sprite_color(Vec3::new(253., 236., 185.));
    assert!(rgb.abs_diff_eq(Vec3::new(0.982_250_5, 0.838_799_06, 0.485_15), 1e-6));
    assert!((tracer_alpha(0.795) - 202. / 255.).abs() < 1e-6);
}

#[test]
fn short_flights_cross_the_eye_once_within_the_first_capture_exposure() {
    let frame = 1. / 30.;
    let end = Vec3::X * 456.;
    let sample = |age_sec, exposure| {
        evaluate_tracer_segment(
            &TracerInput {
                start_world: Vec3::ZERO,
                end_world: end,
                body_distance: None,
                pov: false,
                age_sec,
                simulation_step_sec: 1. / 64.,
                weapon_item_def: Some(4),
                suppressed: false,
                shot_index: None,
            },
            exposure,
            None,
            false,
        )
    };
    // Two Glock shots reached this viewport near opposite ends of the
    // sampling interval. Both passed the camera before hitting a wall.
    for age in [0.0099, 0.0328] {
        let (tail, head, alpha) = sample(age, frame).unwrap();
        assert_eq!(tail, Vec3::ZERO);
        assert!(head.abs_diff_eq(end, 0.001));
        assert_eq!(alpha, 1.);
        assert!(sample(age + frame, frame).is_none());
    }
    let (_, head, _) = sample(0.01, 0.).unwrap();
    assert!(head.abs_diff_eq(Vec3::X * 180., 0.001));
    assert!(sample(0.026, 0.).is_none());
}

// RenderTrails places an unatlased image around a wrapped centre. An atlas
// instead applies the offset at the tile origin before mapping into the sheet.
fn trail_uv(layer: &TracerLayer, overlay: bool, frame: [f32; 4]) -> [f32; 4] {
    let [su, sv] = layer.texture_scale;
    let [du, dv] = layer.texture_offset;
    if overlay {
        let [u0, v0, u1, v1] = frame;
        let u = u0 + (u1 - u0) * du;
        let v = v0 + (v1 - v0) * dv;
        return [u, v, u + (u1 - u0) / su, v + (v1 - v0) / sv];
    }
    let u = (du + 0.5).rem_euclid(1.);
    let v = (dv + 0.5).rem_euclid(1.);
    [u - 0.5 / su, v - 0.5 / sv, u + 0.5 / su, v + 0.5 / sv]
}

fn trail_size(layer: &TracerLayer, radius: f32, distance: f32) -> (f32, f32) {
    let [min, max] = layer.size;
    let fade = layer
        .fade_size
        .map_or(1., |bounds| 1. - fraction(radius / distance, bounds));
    (radius.clamp(min * distance, max * distance), fade)
}

#[test]
fn tracer_uvs_wrap_the_loose_image_and_stay_in_the_selected_tile() {
    let layer = TracerLayer {
        radius_scale: 0.5,
        length_fade_in: 0.05,
        size: [0.0005, 0.005],
        fade_size: None,
        texture_scale: [5., -1.5],
        texture_offset: [0.025, 1.1],
    };
    let tile = [0.25, 0.125, 0.75, 0.625];
    let uv = trail_uv(&layer, false, tile);
    for (actual, expected) in uv
        .into_iter()
        .zip([0.425, 0.6 + 1. / 3., 0.625, 0.6 - 1. / 3.])
    {
        assert!((actual - expected).abs() < 1e-6);
    }
    let overlay = TracerLayer {
        texture_scale: [5., -1.3],
        texture_offset: [0.4, 0.9],
        ..layer
    };
    let uv = trail_uv(&overlay, true, tile);
    for (actual, expected) in uv.into_iter().zip([0.45, 0.575, 0.55, 0.575 - 0.5 / 1.3]) {
        assert!((actual - expected).abs() < 1e-6);
    }
    // Both the near and the far end may clamp in a single exposure.
    assert!((trail_size(&layer, 0.5, 20.).0 - 0.1).abs() < 1e-6);
    assert_eq!(trail_size(&layer, 0.5, 400.), (0.5, 1.));
    assert_eq!(trail_size(&layer, 0.5, 2000.), (1., 1.));
    let sniper = TracerLayer {
        fade_size: Some([0.015, 0.025]),
        ..layer
    };
    assert!((trail_size(&sniper, 1., 50.).1 - 0.5).abs() < 1e-6);
}

impl CombatFxSystem {
    pub(super) fn append_tracer_quads(&mut self, eye_pos: Vec3) {
        // Both layers contribute radiance at the same depth in the moment
        // resolve. Apply the atlas opacity to the background first so that
        // it cannot also darken the additive spark on the same particle.
        for (sheet, bloom) in [
            (SheetId::ImpactSpark, None),
            (SheetId::TracerTrail, None),
            (SheetId::TracerRope, Some(SheetId::TracerRope)),
            (SheetId::TracerAug, Some(SheetId::TracerAug)),
            (SheetId::TracerMachineGun, Some(SheetId::TracerMachineBloom)),
        ] {
            let index_start = self.cpu_sprite_indices.len() as u32;
            self.append_tracer_layer(eye_pos, sheet);
            let index_count = self.cpu_sprite_indices.len() as u32 - index_start;
            if index_count > 0 {
                if let Some(bloom) = bloom {
                    muzzle_bloom::record(
                        &mut self.muzzle_bloom[0],
                        bloom,
                        index_start..index_start + index_count,
                        false,
                    );
                }
                self.draw_batches.push(DrawBatch {
                    sheet_idx: sheet as usize,
                    additive: sheet != SheetId::ImpactSpark,
                    pov_overlay: false,
                    index_start,
                    index_count,
                });
            }
        }
    }

    fn append_tracer_layer(&mut self, eye_pos: Vec3, sheet: SheetId) {
        let overlay = sheet == SheetId::ImpactSpark;
        let rope_sheet =
            (!matches!(sheet, SheetId::TracerTrail | SheetId::ImpactSpark)).then_some(sheet);
        let frame = self.sheets[sheet as usize].frame_at_seq(4, 0.).uncropped;
        for tr in &self.tracers {
            if self.cpu_sprite_indices.len() / 6 >= MAX_SPRITE_QUADS {
                break;
            }
            if !combat_shot_has_tracer(tr.weapon_item_def, tr.suppressed, tr.shot_index, tr.pov) {
                continue;
            }
            let (profile_key, expected_rope) =
                tracer_profile(tr.weapon_item_def.unwrap_or(ITEM_AK47));
            if expected_rope != rope_sheet {
                continue;
            }
            let profile = self.profiles.get(profile_key);
            if rope_sheet.is_some()
                && let Some(profile) = profile
            {
                rope::append(
                    tr,
                    profile,
                    self.capture_frame_sec,
                    eye_pos,
                    &mut self.cpu_sprite_verts,
                    &mut self.cpu_sprite_indices,
                );
                continue;
            }
            let Some((tail, head, fade)) =
                evaluate_tracer_segment(tr, self.capture_frame_sec, profile, overlay)
            else {
                continue;
            };
            // Sample the graph once per bullet. The end point remains stable
            // when the camera or the animated muzzle moves.
            let seed = tr.seed();
            // Both trail passes use gamma-corrected particle colours at
            // unit gain. Only the separate ropes specify overbright.
            let tint =
                profile
                    .and_then(|p| p.color)
                    .map_or(Vec3::new(1., 0.8, 0.35), |[lo, hi]| {
                        let color = Vec3::from_array(lo).lerp(Vec3::from_array(hi), hash01(seed));
                        sprite_color(color.round())
                    });
            let alpha = range_sample(profile.and_then(|p| p.alpha), [0.55, 0.8], seed ^ 1);
            let mode = if rope_sheet.is_some() {
                0.
            } else if overlay {
                5.
            } else {
                4.
            };
            let color = tint.extend(tracer_alpha(alpha * fade));
            let (head_w, tail_w, uv, colors) =
                if let Some(graph) = profile.and_then(|p| p.tracer.as_deref()) {
                    let layer = &graph.layers[usize::from(overlay)];
                    let radius = profile.and_then(|p| p.radius).map_or(1., |r| r[0])
                        * graph.radius_scale[usize::from(tr.pov)]
                        * layer.radius_scale;
                    // Each endpoint uses its own distance, including a head behind
                    // the eye when the shot crosses the near plane in this exposure.
                    let (head_w, head_fade) = trail_size(layer, radius, eye_pos.distance(head));
                    let (tail_w, tail_fade) = trail_size(layer, radius, eye_pos.distance(tail));
                    (
                        head_w.max(f32::EPSILON),
                        tail_w,
                        trail_uv(layer, overlay, frame),
                        [tail_fade, head_fade].map(|factor| (color * factor).to_array()),
                    )
                } else {
                    // A procedural sheet spans its whole image.
                    (1.35, 1.35, [0., 1., 1., 0.], [color.to_array(); 2])
                };
            append_tapered_ribbon_quad(
                &mut self.cpu_sprite_verts,
                &mut self.cpu_sprite_indices,
                tail,
                head,
                eye_pos,
                head_w,
                tail_w / head_w,
                uv,
                colors,
                [0., mode, 0., 0.],
            );
        }
    }
}

#[test]
fn body_contact_uses_subframe_time_before_wall_or_muzzle_adjustments() {
    let mut shot = TracerInput {
        start_world: Vec3::X * 25.,
        end_world: Vec3::X * 2200.,
        body_distance: Some(1655.),
        pov: false,
        age_sec: 0.09349,
        simulation_step_sec: 1. / 64.,
        weapon_item_def: Some(1),
        suppressed: false,
        shot_index: Some(0),
    };
    assert!(shot.reached_body(18_000.));
    shot.body_distance = Some(1625.);
    shot.age_sec = 0.07891;
    assert!(!shot.reached_body(18_000.));
    // Use the close shot's backstop. The distant wall's trail has not
    // even reached its fade-in window after one 60 Hz exposure.
    shot.end_world = Vec3::X * 346.71;
    shot.body_distance = Some(227.);
    shot.age_sec = 0.00155;
    assert!(!shot.reached_body(18_000.));
    shot.age_sec = 0.0328;
    assert!(shot.reached_body(18_000.));
    assert!(evaluate_tracer_segment(&shot, 0., None, false).is_none());
    assert!(evaluate_tracer_segment(&shot, 1. / 30., None, false).is_some());
    // A 64 Hz firing tick still contains this hit at 60 fps. At 128 Hz
    // the same hit is resolved on a later tick and has already expired.
    shot.age_sec = 0.015;
    assert!(evaluate_tracer_segment(&shot, 1. / 60., None, false).is_some());
    assert!(evaluate_tracer_segment(&shot, 1. / 30., None, false).is_some());
    shot.simulation_step_sec = 1. / 128.;
    assert!(evaluate_tracer_segment(&shot, 1. / 60., None, false).is_none());
    shot.simulation_step_sec = 1. / 64.;
    shot.age_sec += 1. / 30.;
    assert!(evaluate_tracer_segment(&shot, 1. / 30., None, false).is_none());
    shot.body_distance = None;
    assert!(!shot.reached_body(18_000.));
}

#[cfg(test)]
fn pistol_trail_profile() -> ParticleProfile {
    let layer = TracerLayer {
        radius_scale: 0.5,
        length_fade_in: 0.05,
        size: [0.0005, 0.005],
        fade_size: None,
        texture_scale: [5., -1.5],
        texture_offset: [0.025, 1.1],
    };
    let mut profile: ParticleProfile = serde_json::from_value(serde_json::json!({
        "birth_times": [0.], "fade_out_absolute": false, "trail_time": [0.05, 0.05],
    }))
    .unwrap();
    profile.tracer = Some(Box::new(vibe_cs_source_assets::ParticleTracer {
        fade_in: [0.2, 0.35],
        fade_out_start: 0.95,
        time_scale: [0.5, 1.],
        radius_scale: [1.; 2],
        distance: [100., 4800.],
        distance_scale: [1.; 2],
        lifetime_distance: None,
        layers: [layer; 2],
    }));
    profile
}

#[test]
fn near_contacts_keep_the_eye_crossing_streak_for_two_120hz_samples() {
    let profile = pistol_trail_profile();
    let exposure = 1. / 120.;
    // The two consecutive Glock hits straddle contact on opposite sides
    // of the second presentation. Each trail sweeps the eye (~208 units).
    for (body, wall, age_sec) in [(228.411, 317., 0.012_858), (228.417, 332., 0.009_733)] {
        let sample = |age_sec| {
            let shot = TracerInput {
                start_world: Vec3::ZERO,
                end_world: Vec3::X * wall,
                body_distance: Some(body),
                pov: false,
                age_sec,
                simulation_step_sec: 1. / 64.,
                weapon_item_def: Some(4),
                suppressed: false,
                shot_index: Some(0),
            };
            evaluate_tracer_segment(&shot, exposure, Some(&profile), false)
        };
        let (_, first, _) = sample(age_sec - exposure).unwrap();
        assert!((first.x - 150.).abs() < 0.001);
        let (tail, head, _) = sample(age_sec).unwrap();
        assert!((tail.x - 150.).abs() < 0.001 && (head.x - 300.).abs() < 0.001);
        assert!(sample(age_sec + exposure).is_none());
    }
}

#[test]
fn last_flight_step_uses_the_fraction_before_impact() {
    let profile = pistol_trail_profile();
    let mut shot = TracerInput {
        start_world: Vec3::ZERO,
        end_world: Vec3::X * 300.,
        body_distance: Some(240.),
        pov: false,
        age_sec: 0.028,
        simulation_step_sec: 1. / 64.,
        weapon_item_def: Some(4),
        suppressed: false,
        shot_index: Some(0),
    };
    let ends = |tr: &TracerInput| {
        let (tail, head, _) = evaluate_tracer_segment(tr, 1. / 30., Some(&profile), false).unwrap();
        (tail.x, head.x)
    };
    // The pawn is reached inside one simulation tick. The opening
    // trail uses the 300 units to the wall, with a 2/3 length ramp.
    let (tail, head) = ends(&shot);
    assert!((tail - 150.).abs() < 0.001 && (head - 300.).abs() < 0.001);
    // A longer shot still in flight uses the 360 units to the pawn.
    shot.end_world = Vec3::X * 450.;
    shot.body_distance = Some(360.);
    shot.age_sec = 0.01;
    let (tail, head) = ends(&shot);
    assert!((tail - 270.).abs() < 0.001 && (head - 450.).abs() < 0.001);
    shot.age_sec = 0.025;
    assert!(evaluate_tracer_segment(&shot, 1. / 30., Some(&profile), false).is_none());
    // Half of a later step remains when this shot reaches its target.
    shot.age_sec = 0.075;
    shot.body_distance = Some(1500.);
    shot.end_world = Vec3::X * 2000.;
    let (tail, head) = ends(&shot);
    assert!((tail - 1575.).abs() < 0.001 && (head - 1800.).abs() < 0.001);
    shot.body_distance = None;
    shot.end_world = Vec3::X * 1500.;
    let (tail, head) = ends(&shot);
    assert!((tail - 1275.).abs() < 0.001 && (head - 1500.).abs() < 0.001);
}
