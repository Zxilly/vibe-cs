//! Stage 5b: dispatching new combat events into `CombatFxSystem`, smoke holes, and world decals.

use std::collections::HashMap;

use glam::{Mat4, Quat, Vec3};

use crate::{
    camera::{source_angles_to_forward, source_to_world},
    decals_gpu::{ShotHit, SurfaceMaterialKind, WorldCollisionBvh},
    fx_gpu::{
        BombEvent, BombEventKind, BreakableEvent, CombatFrameInput, EjectionPort, FireEvent,
        GrenadeDetonateEvent, GrenadeKind, HurtEvent, ImpactEvent,
    },
    scene::{
        RenderCombatEvent, RenderPlayerState, SceneFrameSnapshot, active_pov_player,
        follow_camera_target, weapon_name_to_item_def,
    },
    smoke_gpu::SmokeBulletTunnel,
};

use super::{
    decals_stage::{build_kill_dedup_set, event_birth_sec, resolve_blood_impact_and_dir},
    session::ViewportSession,
    types::hash_u32,
};

// ARPL stores the definition on the shot. The player's equipment may already
// have changed by the time a replay frame is presented.
fn fire_item(
    event_item: Option<u32>,
    event_name: Option<&str>,
    held_item: Option<u32>,
    held_name: Option<&str>,
) -> Option<u32> {
    let named_item = |name: &str| weapon_name_to_item_def(name).map(u32::from);
    event_item
        .or_else(|| event_name.and_then(named_item))
        .or(held_item)
        .or_else(|| held_name.and_then(named_item))
}

/// A delayed shot must not animate the replacement weapon, even when the
/// player switches back to the same item definition before the bolt opens.
pub(super) fn holds_fired_weapon(
    player: &RenderPlayerState,
    shot_tick: f64,
    shot_item: Option<u32>,
) -> bool {
    player.alive
        && player.weapon_switch_tick.is_none_or(|at| at <= shot_tick)
        && shot_item
            .zip(player.weapon_item_def)
            .is_none_or(|(shot, held)| shot == held)
}

#[test]
fn delayed_ejection_stays_with_the_original_weapon() {
    let mut player = RenderPlayerState {
        alive: true,
        weapon_item_def: Some(9),
        weapon_switch_tick: Some(100.),
        ..Default::default()
    };
    assert!(holds_fired_weapon(&player, 100., Some(9)));
    assert!(!holds_fired_weapon(&player, 100., Some(1)));
    player.weapon_switch_tick = Some(101.);
    assert!(!holds_fired_weapon(&player, 100., Some(9)));
    player.alive = false;
    assert!(!holds_fired_weapon(&player, 102., Some(9)));
}

// A lethal hit emits both Hurt and Kill. Prefer its recorded ragdoll impact,
// but retain the hurt packet's damage, armor and trace direction.
fn world_hit(
    event: &RenderCombatEvent,
    events: &[RenderCombatEvent],
    pov: Option<&str>,
    tick: f64,
    tick_rate: f64,
) -> Option<HurtEvent> {
    let (at, victim, attacker) = match event {
        RenderCombatEvent::Hurt {
            tick,
            victim_id,
            attacker_id,
            ..
        }
        | RenderCombatEvent::Kill {
            tick,
            victim_id,
            attacker_id,
            ..
        } => (*tick, victim_id, attacker_id),
        _ => return None,
    };
    let age_sec = ((tick - at) / tick_rate) as f32;
    // High-impact mist can last 1.25 s with at least 10% starting age.
    if !(0.0..1.125).contains(&age_sec) || pov == Some(victim.as_str()) {
        return None;
    }
    let same =
        |t: f64, v: &str, a: &Option<String>| (t - at).abs() < 0.5 && v == victim && a == attacker;
    let hit = match event {
        RenderCombatEvent::Hurt { .. } => {
            if events.iter().any(|e| {
                matches!(e, RenderCombatEvent::Kill {
                tick, victim_id, attacker_id, ..
            } if same(*tick, victim_id, attacker_id))
            }) {
                return None;
            }
            Some(event)
        }
        _ => events.iter().find(|e| {
            matches!(e, RenderCombatEvent::Hurt {
            tick, victim_id, attacker_id, ..
        } if same(*tick, victim_id, attacker_id))
        }),
    };
    let (damage, headshot, armor, group, trace) = match hit {
        Some(RenderCombatEvent::Hurt {
            damage,
            headshot,
            armor_damage,
            hitgroup,
            hit_pose,
            ..
        }) => {
            if *damage <= 0.0 || *hitgroup == 0 {
                return None;
            }
            (
                *damage,
                *headshot,
                *armor_damage,
                *hitgroup,
                hit_pose.and_then(|p| p.blood_trace),
            )
        }
        _ => {
            let RenderCombatEvent::Kill {
                headshot, hitgroup, ..
            } = event
            else {
                return None;
            };
            (100.0, *headshot, 0.0, hitgroup.unwrap_or(0), None)
        }
    };
    let (victim_pos_world, shot_dir_world) =
        resolve_blood_impact_and_dir(event, hit.map(std::slice::from_ref).unwrap_or_default())?;
    Some(HurtEvent {
        victim_pos_world,
        shot_dir_world,
        probe_tint: Vec3::ONE,
        shot_distance: trace
            .map(|[from, to]| Vec3::from_array(from).distance(Vec3::from_array(to))),
        age_sec,
        damage,
        helmet_dink: headshot && armor > 0.0,
        seed: hash_u32(&(at.to_bits(), victim, attacker, group)),
    })
}

// A trace ending on the hurt pawn still cuts smoke. Its endpoint must not
// also spawn the fallback concrete dust and sparks inside the victim.
pub(super) fn hits_body(
    events: &[RenderCombatEvent],
    tick: f64,
    start: [f32; 3],
    end: [f32; 3],
) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            RenderCombatEvent::Hurt {
                tick: at,
                hit_pose: Some(pose),
                hitgroup,
                damage,
                ..
            } if *at == tick && *hitgroup != 0 && *damage > 0.
                && pose.blood_trace == Some([start, end])
        )
    })
}

// The finite player trace anchors the hurt effect. Smoke channels, tracers,
// wall chips and impact dust use the world receiver behind the player.
pub(super) fn receiver_behind_hit(
    world: &WorldCollisionBvh,
    start: Vec3,
    end: Vec3,
) -> Option<ShotHit> {
    let dir = (end - start).try_normalize()?;
    world.cast_shot(end, dir, 8192. - end.distance(start))
}

pub(super) struct FirePath {
    pub(super) start: Vec3,
    pub(super) end: Vec3,
    pub(super) solid: bool,
}

/// The shot's eye ray and weapon range determine the same receiver for
/// persistent bullet marks, the tracer and the transient smoke channel.
pub(super) fn fire_path(
    bvh: Option<&WorldCollisionBvh>,
    item: Option<u32>,
    ray: &crate::RenderFireRay,
) -> FirePath {
    let start = source_to_world(ray.origin);
    let direction = source_angles_to_forward(ray.yaw, ray.pitch);
    let range = weapon_ray_range(item);
    let hit = bvh.and_then(|world| world.cast_shot(start, direction, range));
    FirePath {
        start,
        end: hit.map_or_else(|| start + direction * range, |hit| hit.point),
        solid: hit.is_some_and(|hit| !hit.sky),
    }
}

/// A finite server trace owns the effects when its impact packet is present.
pub(super) fn unconfirmed_ray(
    bvh: Option<&WorldCollisionBvh>,
    events: &[RenderCombatEvent],
    tick: f64,
    item: Option<u32>,
    ray: &crate::RenderFireRay,
) -> Option<FirePath> {
    if events.iter().any(|ev| {
        matches!(ev, RenderCombatEvent::Impact { tick: at, start, .. }
            if at.to_bits() == tick.to_bits()
                && start.map(f32::to_bits) == ray.origin.map(f32::to_bits))
    }) {
        return None;
    }
    Some(fire_path(bvh, item, ray))
}

// scripts/weapons.vdata m_flRange limits the eye ray when a shot passes
// through an opening or goes into the sky. It also sets the channel speed.
fn weapon_ray_range(item: Option<u32>) -> f32 {
    match item {
        Some(31) => 120.,
        Some(27 | 29) => 1400.,
        Some(25 | 35) => 3000.,
        Some(17 | 23 | 26 | 33 | 34) => 3600.,
        Some(19 | 24) => 3700.,
        Some(1 | 2 | 3 | 4 | 30 | 32 | 36 | 61 | 63 | 64) => 4096.,
        _ => 8192.,
    }
}

// Keep the world muzzle independent of the observer's viewmodel projection.
// The receiver distance, as well as its direction, determines the cut.
fn smoke_segment(
    eye: Vec3,
    aim: Vec3,
    muzzle: Option<Vec3>,
    item: Option<u32>,
) -> Option<(Vec3, Vec3)> {
    let ray = (aim - eye).clamp_length_max(weapon_ray_range(item));
    let start = muzzle.unwrap_or_else(|| eye + ray.clamp_length_max(22.));
    let receiver = eye + ray;
    ((receiver - start).dot(ray) > 0.).then_some((start, receiver))
}

#[cfg(test)]
#[test]
fn inferred_marks_require_a_solid_in_range_and_yield_to_the_recorded_impact() {
    let wall = WorldCollisionBvh::from_triangles(vec![crate::decals_gpu::CollisionTriangle::new(
        Vec3::new(300., -50., -50.),
        Vec3::new(300., 50., -50.),
        Vec3::new(300., 0., 50.),
        true,
        SurfaceMaterialKind::Concrete,
    )]);
    let ray = crate::RenderFireRay {
        origin: [0.; 3],
        yaw: 0.,
        pitch: 0.,
        shot_index: 1,
    };
    let path = fire_path(Some(&wall), Some(33), &ray);
    assert!(path.solid);
    assert!(path.end.abs_diff_eq(Vec3::X * 300., 1e-3));
    let short = fire_path(Some(&wall), Some(31), &ray);
    assert!(!short.solid);
    assert_eq!(short.end, Vec3::X * 120.);
    assert!(!fire_path(None, Some(33), &ray).solid);
    let recorded = RenderCombatEvent::Impact {
        tick: 10.,
        start: ray.origin,
        end: [100., 0., 0.],
    };
    assert!(unconfirmed_ray(Some(&wall), &[recorded], 10., Some(33), &ray).is_none());
}

#[cfg(test)]
#[test]
fn smoke_channel_retains_wall_distance_and_bounds_open_sky_by_weapon_range() {
    let aim = Vec3::X * 150.0;
    let muzzle = Vec3::new(24.0, -3.0, 5.0);
    let (a, b) = smoke_segment(Vec3::ZERO, aim, Some(muzzle), Some(33)).unwrap();
    assert_eq!(a, muzzle);
    assert_eq!(b, aim);
    let (fallback, _) = smoke_segment(Vec3::ZERO, aim, None, None).unwrap();
    assert_eq!(fallback, Vec3::X * 22.0);
    assert!(smoke_segment(Vec3::ZERO, Vec3::X, Some(muzzle), None).is_none());
    assert!(smoke_segment(Vec3::ZERO, Vec3::ZERO, None, None).is_none());
    for (item, range) in [(33, 3600.), (4, 4096.), (7, 8192.)] {
        let (_, sky) =
            smoke_segment(Vec3::ZERO, Vec3::X * 8192., Some(muzzle), Some(item)).unwrap();
        assert_eq!(sky, Vec3::X * range);
    }
}

/// The socket is projected from the present eye, but the casing has already
/// been in free flight for part of this frame. Sample the same observer grid
/// used for weapon motion, including on a seek straight into a burst.
fn pov_eject_port(
    session: &ViewportSession,
    frame: &CombatFrameInput,
    shot: Option<crate::ReplayShot>,
    player: &RenderPlayerState,
    at: f64,
    newly_emitted: bool,
) -> Option<EjectionPort> {
    let mut port = session.pov_eject_world?;
    if let (Some(replay), Some(clock)) = (&session.replay, shot)
        && frame.capture_frame_sec > 0.
        && let Some((_, elapsed)) = session.combat_fx.eject_timing(
            port.event,
            at,
            frame.tick,
            frame.tick_rate,
            newly_emitted,
            frame.capture_frame_sec,
        )
    {
        let current = EjectionView::sample(player);
        let release = frame.tick - f64::from(elapsed) * frame.tick_rate;
        let mut samples = ReleaseInterval {
            release,
            before: None,
            after: (frame.tick, current),
        };
        // Warm-up can run at server rate, even for a high-FPS shot.
        let step = f64::from(frame.capture_frame_sec).max(1. / frame.tick_rate);
        replay.store.visit_pov_history(
            clock,
            &player.id,
            frame.tick,
            f64::from(elapsed) + step,
            |tick, pawn| samples.push(tick, EjectionView::sample(pawn)),
        );
        if let Some(view) = samples.view() {
            port.transform = view.project_port(current, port.transform);
        }
    }
    Some(port)
}

#[derive(Clone, Copy)]
struct EjectionView {
    eye: Vec3,
    rotation: Quat,
}

impl EjectionView {
    fn sample(player: &RenderPlayerState) -> Self {
        let (yaw, pitch, roll) = crate::viewmodel_gpu::solve_pov_camera_angles(
            player.yaw,
            player.pitch,
            player.aim_punch,
            player.view_punch,
        );
        Self {
            eye: follow_camera_target(player),
            rotation: Quat::from_euler(
                glam::EulerRot::YZX,
                yaw.to_radians(),
                -pitch.to_radians(),
                roll.to_radians(),
            ),
        }
    }

    // The local slide pose already corresponds to the emission time. Rotate
    // both the port offset and its kick axes about the eye, not the map origin.
    fn project_port(self, current: Self, mut port: Mat4) -> Mat4 {
        port.w_axis -= current.eye.extend(0.);
        Mat4::from_rotation_translation(self.rotation * current.rotation.conjugate(), self.eye)
            * port
    }
}

struct ReleaseInterval {
    release: f64,
    before: Option<(f64, EjectionView)>,
    after: (f64, EjectionView),
}

impl ReleaseInterval {
    fn push(&mut self, tick: f64, view: EjectionView) {
        if tick <= self.release {
            self.before = Some((tick, view));
        } else if tick < self.after.0 {
            self.after = (tick, view);
        }
    }

    fn view(&self) -> Option<EjectionView> {
        let (start, a) = self.before?;
        let (end, b) = self.after;
        if a.eye.distance(b.eye) > super::viewmodel_state::ViewmodelActionState::TELEPORT_DISTANCE {
            return None;
        }
        let t = ((self.release - start) / (end - start)) as f32;
        Some(EjectionView {
            eye: a.eye.lerp(b.eye, t),
            rotation: a.rotation.slerp(b.rotation, t),
        })
    }
}

#[cfg(test)]
#[test]
fn casing_release_samples_eye_motion_once_at_any_capture_rate_or_seek() {
    let start = 116_743.0125;
    let rate = 64.;
    let release = start + 0.04 * rate;
    let sample = |t: f64| {
        let dt = ((t - start) / rate) as f32;
        let mut view = EjectionView::sample(&RenderPlayerState {
            yaw: 160. + dt * 500.,
            pitch: -25.,
            view_punch: [0., 0., 2.],
            ..Default::default()
        });
        view.eye = Vec3::new(12., 65., -7.) + Vec3::new(120., -76., 31.) * dt;
        view
    };
    let expected = sample(release);
    let project = |v: EjectionView| {
        Mat4::from_rotation_translation(v.rotation, v.eye)
            * Mat4::from_translation(Vec3::new(12., -5., -14.))
    };
    for fps in [30., 60., 120., 144., 240.] {
        let step = rate / fps;
        let first = (0.04_f64 * fps).ceil() as usize;
        for current in [first, first + 5] {
            let now = start + current as f64 * step;
            let mut samples = ReleaseInterval {
                release,
                before: None,
                after: (now, sample(now)),
            };
            assert!(samples.view().is_none());
            for i in 0..current {
                let t = start + i as f64 * step;
                samples.push(t, sample(t));
            }
            let view = samples.view().unwrap();
            assert!(view.eye.abs_diff_eq(expected.eye, 1e-5));
            let port = view.project_port(sample(now), project(sample(now)));
            assert!(port.abs_diff_eq(project(expected), 5e-5));
            assert!(
                port.x_axis
                    .truncate()
                    .abs_diff_eq(source_angles_to_forward(-180., -25.), 1e-5)
            );
            samples.after.1.eye.x += 500.;
            assert!(samples.view().is_none());
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_combat_events(
    session: &mut ViewportSession,
    bvh: Option<&WorldCollisionBvh>,
    snapshot: &SceneFrameSnapshot,
    player_muzzle_transforms: &HashMap<String, crate::fx_gpu::WeaponAttachmentTransforms>,
    combat_input: &mut CombatFrameInput,
    has_round_decal_stream: bool,
    tick: f64,
    tick_rate: f64,
    decal_time_sec: f32,
) {
    let kill_dedup = build_kill_dedup_set(&snapshot.events, tick);
    let mut max_ev_tick = session.last_emitted_event_tick;
    let pov_shooter = active_pov_player(session.camera.mode, snapshot).map(|p| p.id.clone());
    let pov_emitter = session.pov_muzzle_world.map(|m| m.w_axis.truncate());
    let frame_sec = combat_input.capture_frame_sec;
    let smoke_shot = |id: Option<&str>, item, from, to, age_sec: f64| {
        let muzzle = id.and_then(|player| {
            if Some(player) == pov_shooter.as_deref() {
                pov_emitter
            } else {
                player_muzzle_transforms
                    .get(player)
                    .map(|a| a.muzzle.w_axis.truncate())
            }
        });
        // The volume clock m9.w starts on the first presented frame
        // containing the shot. Counting the subframe before that dispatch
        // exposes long channels one frame early at capture rates like 30 Hz.
        let age = crate::fx_gpu::weapon_frame_start(age_sec as f32, frame_sec);
        smoke_segment(from, to, muzzle, item).map(|(a, b)| (a, b, age))
    };
    for (e_idx, ev) in snapshot.events.iter().enumerate() {
        let seed = hash_u32(&(tick.to_bits(), e_idx as u32));
        if let Some(hit) = world_hit(
            ev,
            &snapshot.events,
            pov_shooter.as_deref(),
            tick,
            tick_rate,
        ) {
            combat_input.hurt_events.push(hit);
        }
        match ev {
            RenderCombatEvent::Fire {
                tick: ev_tick,
                player_id,
                weapon,
                weapon_item_def,
                silenced,
                ray,
            } if *ev_tick <= tick => {
                max_ev_tick = max_ev_tick.max(*ev_tick);
                let ev_age_sec = ((tick - *ev_tick) / tick_rate).max(0.0);
                let newly_emitted = *ev_tick > session.last_emitted_event_tick;
                let player = snapshot.players.iter().find(|p| p.id == *player_id);
                let item = fire_item(
                    *weapon_item_def,
                    weapon.as_deref(),
                    player.and_then(|p| p.weapon_item_def),
                    player.and_then(|p| p.weapon.as_deref()),
                );
                if newly_emitted
                    && let Some(ray) = ray
                    && let Some(path) = unconfirmed_ray(bvh, &snapshot.events, *ev_tick, item, ray)
                {
                    if !has_round_decal_stream
                        && path.solid
                        && let Some(world) = bvh
                    {
                        session
                            .decals
                            .add_bullet_impact(world, path.start, path.end, None, seed);
                    }
                    if ev_age_sec < SmokeBulletTunnel::MAX_AGE_SEC
                        && let Some((from, to, age)) = smoke_shot(
                            Some(player_id.as_str()),
                            item,
                            path.start,
                            path.end,
                            ev_age_sec,
                        )
                    {
                        session.smoke_system.add_bullet_tunnel(from, to, age);
                    }
                }
                if ev_age_sec <= 1.
                    && let Some(p) = player
                {
                    let is_pov_shooter = pov_shooter.as_deref() == Some(player_id.as_str());
                    let attachments = player_muzzle_transforms.get(player_id).copied();
                    let eject = if !holds_fired_weapon(p, *ev_tick, item) {
                        None
                    } else if is_pov_shooter {
                        pov_eject_port(
                            session,
                            combat_input,
                            snapshot.shot,
                            p,
                            *ev_tick,
                            newly_emitted,
                        )
                    } else {
                        attachments.and_then(|a| a.eject)
                    };
                    let socket = if is_pov_shooter {
                        session.pov_muzzle_world
                    } else {
                        attachments.map(|a| a.muzzle)
                    };
                    let (fwd, right, up) = if let Some(m) = socket {
                        (
                            m.x_axis.truncate().normalize_or_zero(),
                            -m.y_axis.truncate().normalize_or_zero(),
                            m.z_axis.truncate().normalize_or_zero(),
                        )
                    } else {
                        let fwd = source_angles_to_forward(p.yaw, p.pitch);
                        let right = fwd.cross(Vec3::Y).normalize_or_zero();
                        (fwd, right, right.cross(fwd).normalize_or_zero())
                    };
                    // A generic eye offset cannot stand in for an unloaded first-person model.
                    let pov = if is_pov_shooter {
                        let Some(muzzle) = session.pov_muzzle_fx_world else {
                            continue;
                        };
                        Some(muzzle)
                    } else {
                        None
                    };
                    let muzzle_pos_world = socket.map_or_else(
                        || {
                            source_to_world(p.position)
                                + Vec3::Y * (56.0 - 14.0 * p.duck)
                                + fwd * 26.0
                        },
                        |m| m.w_axis.truncate(),
                    );
                    combat_input.fire_events.push(FireEvent {
                        pov,
                        weapon_item_def: item,
                        muzzle_pos_world,
                        muzzle_forward: fwd,
                        muzzle_right: right,
                        muzzle_up: up,
                        suppressed: *silenced,
                        age_sec: ev_age_sec as f32,
                        newly_emitted,
                        seed: hash_u32(&(ev_tick.to_bits(), player_id)),
                        eject,
                    });
                }
            }
            RenderCombatEvent::Impact {
                tick: ev_tick,
                start,
                end,
            } if *ev_tick > session.last_emitted_event_tick && *ev_tick <= tick => {
                max_ev_tick = max_ev_tick.max(*ev_tick);
                let s_w = source_to_world(*start);
                let e_w = source_to_world(*end);
                let ev_age_sec = ((tick - *ev_tick) / tick_rate).max(0.0);
                let (shooter, item) = snapshot
                    .events
                    .iter()
                    .find_map(|event| match event {
                        RenderCombatEvent::Fire {
                            tick,
                            player_id,
                            weapon,
                            weapon_item_def,
                            ray: Some(ray),
                            ..
                        } if tick == ev_tick && ray.origin == *start => Some((
                            Some(player_id.as_str()),
                            fire_item(*weapon_item_def, weapon.as_deref(), None, None),
                        )),
                        _ => None,
                    })
                    .or_else(|| {
                        snapshot
                            .tracers
                            .iter()
                            .find(|tr| tr.start == *start && tr.end == *end)
                            .map(|tr| (tr.player_id.as_deref(), tr.weapon_item_def))
                    })
                    .unwrap_or_default();
                let receiver = if hits_body(&snapshot.events, *ev_tick, *start, *end) {
                    bvh.and_then(|b| receiver_behind_hit(b, s_w, e_w))
                } else {
                    Some(ShotHit {
                        point: e_w,
                        sky: false,
                    })
                };
                if ev_age_sec < SmokeBulletTunnel::MAX_AGE_SEC {
                    // A hit against the sky still carves a channel, but
                    // there is no wall on which to draw a chip or decal.
                    let aim = receiver.map(|hit| hit.point).unwrap_or_else(|| {
                        s_w + (e_w - s_w).normalize_or_zero() * weapon_ray_range(item)
                    });
                    if let Some((from, to, age)) = smoke_shot(shooter, item, s_w, aim, ev_age_sec) {
                        session.smoke_system.add_bullet_tunnel(from, to, age);
                    }
                }
                let Some(ShotHit {
                    point: e_w,
                    sky: false,
                }) = receiver
                else {
                    continue;
                };
                let (hit_pos, hit_n, hit_mat) = bvh
                    .and_then(|b| b.bullet_surface(s_w, e_w))
                    .map_or((e_w, Vec3::Y, SurfaceMaterialKind::Concrete), |h| {
                        (h.point, h.normal, h.material)
                    });
                if !has_round_decal_stream && let Some(b) = bvh {
                    let decal_seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                    session
                        .decals
                        .add_bullet_impact(b, s_w, e_w, None, decal_seed);
                }
                if ev_age_sec <= 0.35 {
                    combat_input.impact_events.push(ImpactEvent {
                        start_world: s_w,
                        end_world: hit_pos,
                        normal_world: hit_n,
                        material: hit_mat,
                        seed,
                    });
                }
            }
            RenderCombatEvent::Hurt {
                tick: ev_tick,
                victim_id,
                attacker_id,
                damage,
                headshot,
                hitgroup,
                hit_pose,
                ..
            } if *ev_tick <= tick => {
                max_ev_tick = max_ev_tick.max(*ev_tick);
                let age_sec = ((tick - *ev_tick) / tick_rate) as f32;
                // Resample this layer on every presentation, including paused redraws
                // and seeks. Turning after a hit must not move it to another edge.
                if pov_shooter.as_deref() == Some(victim_id)
                    && let Some(style) = hit_pose.and_then(|pose| pose.screen_hit)
                {
                    combat_input.screen_hits.push(crate::fx_gpu::ScreenHit {
                        // Sample the glow at the center of the exposed frame.
                        // Instantaneous replay previews have no exposure interval.
                        age_sec: age_sec + 0.5 * combat_input.capture_frame_sec,
                        damage: damage.clamp(15., 65.),
                        style,
                        seed: hash_u32(&(ev_tick.to_bits(), victim_id, attacker_id, hitgroup)),
                    });
                }
                if has_round_decal_stream
                    || *ev_tick <= session.last_emitted_event_tick
                    || age_sec > 0.25
                {
                    continue;
                }
                if let Some((v_pos, shot_dir)) = resolve_blood_impact_and_dir(ev, &snapshot.events)
                {
                    // P0-3: never stamp duplicate blood for a Hurt matching a Kill at the same tick.
                    let dedup_key = (
                        ev_tick.round() as i64,
                        victim_id.clone(),
                        attacker_id.clone().unwrap_or_default(),
                    );
                    if !kill_dedup.contains(&dedup_key)
                        && let Some(b) = bvh
                    {
                        let birth_sec = event_birth_sec(*ev_tick, tick, tick_rate, decal_time_sec);
                        let decal_seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                        session.decals.add_blood_splatter_at_time(
                            b, v_pos, shot_dir, *damage, *headshot, false, birth_sec, decal_seed,
                        );
                    }
                }
            }
            RenderCombatEvent::Kill {
                tick: ev_tick,
                headshot,
                ..
            } if *ev_tick > session.last_emitted_event_tick && *ev_tick <= tick => {
                max_ev_tick = max_ev_tick.max(*ev_tick);
                if !has_round_decal_stream
                    && let Some(b) = bvh
                    && let Some((v_pos, shot_dir)) =
                        resolve_blood_impact_and_dir(ev, &snapshot.events)
                {
                    let birth_sec = event_birth_sec(*ev_tick, tick, tick_rate, decal_time_sec);
                    let decal_seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                    session.decals.add_blood_splatter_at_time(
                        b, v_pos, shot_dir, 100.0, *headshot, true, birth_sec, decal_seed,
                    );
                }
            }
            RenderCombatEvent::GrenadeDetonate {
                tick: ev_tick,
                grenade,
                position,
                team,
                ..
            } if *ev_tick > session.last_emitted_event_tick && *ev_tick <= tick => {
                max_ev_tick = max_ev_tick.max(*ev_tick);
                let pos_w = source_to_world(*position);
                let kind = GrenadeKind::from_name(grenade);
                let decal_seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                if kind == GrenadeKind::HeGrenade {
                    session
                        .smoke_system
                        .add_he_blast_hole(pos_w, ((tick - *ev_tick) / tick_rate) as f32);
                    if !has_round_decal_stream && let Some(b) = bvh {
                        session.decals.add_he_scorch(b, pos_w, 64.0, decal_seed);
                    }
                } else if !has_round_decal_stream
                    && matches!(kind, GrenadeKind::Molotov | GrenadeKind::Incendiary)
                    && let Some(b) = bvh
                {
                    let birth_sec = event_birth_sec(*ev_tick, tick, tick_rate, decal_time_sec);
                    session.decals.add_molotov_burn_cell(
                        b,
                        pos_w,
                        birth_sec,
                        Some(birth_sec + 7.0),
                        decal_seed,
                    );
                }
                let ev_age_sec = ((tick - *ev_tick) / tick_rate).max(0.0);
                if ev_age_sec <= 1.5 {
                    combat_input.grenade_detonates.push(GrenadeDetonateEvent {
                        age_sec: ev_age_sec as f32,
                        kind,
                        position_world: pos_w,
                        team_ct: team
                            .as_deref()
                            .is_some_and(|t| t.eq_ignore_ascii_case("ct")),
                        // The event's index in the rolling snapshot changes after a seek.
                        seed: hash_u32(&(ev_tick.to_bits(), position.map(f32::to_bits), grenade)),
                    });
                }
            }
            RenderCombatEvent::Breakable {
                tick: ev_tick,
                entity_index,
                position,
                half_extents,
            } if *ev_tick > session.last_emitted_event_tick && *ev_tick <= tick => {
                max_ev_tick = max_ev_tick.max(*ev_tick);
                let he = half_extents.map_or(Vec3::splat(20.0), |h| {
                    Vec3::new(h[0].abs(), h[2].abs(), h[1].abs())
                });
                combat_input.breakables.push(BreakableEvent {
                    prop_id: *entity_index,
                    position_world: source_to_world(*position),
                    half_extents: he,
                    material: SurfaceMaterialKind::Glass,
                    seed,
                });
            }
            RenderCombatEvent::Bomb {
                tick: ev_tick,
                event,
                position,
            } if *ev_tick > session.last_emitted_event_tick && *ev_tick <= tick => {
                max_ev_tick = max_ev_tick.max(*ev_tick);
                let bkind = match event.as_str() {
                    "exploded" => BombEventKind::Exploded,
                    "defused" => BombEventKind::Defused,
                    _ => BombEventKind::Planted,
                };
                let pos_w = source_to_world(*position);
                if !has_round_decal_stream
                    && bkind == BombEventKind::Exploded
                    && let Some(b) = bvh
                {
                    let decal_seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                    session.decals.add_he_scorch(b, pos_w, 96.0, decal_seed);
                }
                combat_input.bomb_events.push(BombEvent {
                    kind: bkind,
                    position_world: pos_w,
                    seed,
                });
            }
            _ => {}
        }
    }
    if max_ev_tick > session.last_emitted_event_tick {
        session.last_emitted_event_tick = max_ev_tick;
    }
}

#[cfg(test)]
#[test]
fn lethal_hits_sample_one_helmet_effect_even_on_paused_redraw_and_seek() {
    use serde_json::json;
    let mut hurt: RenderCombatEvent = serde_json::from_value(json!({
        "kind":"hurt", "tick":100, "victimId":"v", "attackerId":"a",
        "damage":110, "armorDamage":15, "hitgroup":1, "headshot":true,
        "hitPose":{"victimPosition":[120,0,0], "victimDuck":0, "victimYaw":0,
            "attackerPosition":[0,0,0], "attackerDuck":0, "attackerEyeZ":64}
    }))
    .unwrap();
    let RenderCombatEvent::Hurt {
        hit_pose: Some(pose),
        ..
    } = &mut hurt
    else {
        unreachable!()
    };
    pose.blood_trace = Some([[0., 0., 64.], [115., 0., 64.]]);
    let kill: RenderCombatEvent = serde_json::from_value(json!({
        "kind":"kill", "tick":100, "victimId":"v", "attackerId":"a",
        "headshot":true, "hitgroup":1, "impactPosition":[115,1,64]
    }))
    .unwrap();
    let events = [hurt, kill];
    let start = [0., 0., 64.];
    let end = [115., 0., 64.];
    assert!(hits_body(&events, 100., start, end));
    assert!(!hits_body(&events, 101., start, end));
    assert!(!hits_body(&events, 100., [0., 1., 64.], end));
    assert!(!hits_body(&events, 100., start, [245., 0., 64.]));
    let sample = |tick, pov| {
        events
            .iter()
            .filter_map(|event| world_hit(event, &events, pov, tick, 64.))
            .collect::<Vec<_>>()
    };
    assert!(sample(99.999, Some("a")).is_empty());
    assert!(sample(100., Some("v")).is_empty());
    let at_hit = sample(100.5, Some("a"));
    assert_eq!(at_hit.len(), 1);
    let hit = &at_hit[0];
    assert_eq!(hit.victim_pos_world, source_to_world([115., 1., 64.]));
    assert!(hit.shot_dir_world.abs_diff_eq(Vec3::X, 1e-6));
    assert_eq!(hit.shot_distance, Some(115.));
    assert!(hit.helmet_dink);
    assert_eq!(hit.age_sec, 0.5 / 64.);
    let paused = sample(100.5, Some("a"));
    assert!(paused[0].helmet_dink);
    assert_eq!(hit.seed, paused[0].seed);
    let seek = world_hit(&events[0], &events[..1], None, 124., 64.).unwrap();
    assert!(seek.helmet_dink);
    assert_eq!(seek.victim_pos_world, source_to_world([115., 0., 64.]));
    assert_eq!(seek.age_sec, 0.375);
    assert!(sample(172., Some("a")).is_empty());
    let mut unarmored = events[0].clone();
    if let RenderCombatEvent::Hurt { armor_damage, .. } = &mut unarmored {
        *armor_damage = 0.;
    }
    assert!(
        !world_hit(&unarmored, &[], None, 101., 64.)
            .unwrap()
            .helmet_dink
    );
}

#[cfg(test)]
#[test]
fn firing_item_precedes_current_equipment_and_understands_display_names() {
    assert_eq!(fire_item(Some(1), None, Some(42), Some("Knife")), Some(1));
    assert_eq!(fire_item(None, Some("weapon_mp7"), Some(1), None), Some(33));
    assert_eq!(fire_item(None, None, Some(7), None), Some(7));
    for (name, item) in [
        ("Desert Eagle", 1),
        ("AK-47", 7),
        ("MP5-SD", 23),
        ("MP7", 33),
        ("M4A1-S", 60),
        ("USP-S", 61),
    ] {
        assert_eq!(fire_item(None, None, None, Some(name)), Some(item));
    }
}
