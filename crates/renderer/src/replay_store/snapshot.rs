use std::collections::HashMap;

use crate::{
    CameraMode, RenderBombState, RenderPlayerState, RenderUtilityState, SceneFrameSnapshot,
    scene::RenderFlashMode,
};

use super::{
    NativeReplayStore, ReplayDecalCursor, ReplayViewControl, camera, event_tick,
    frames::{Projectile, ReplayFrames},
    interpolation::Bracket,
    lerp_vec,
    supplements::{ReplayBombPhase, ReplayBombTransition, Rounds},
    tick_window,
};

impl NativeReplayStore {
    /// Evaluate a continuous demo tick using only the surrounding recorded samples.
    ///
    /// Keep one decal cursor per viewport and submit snapshots in order. If a snapshot
    /// is skipped or the receiving viewport discards its decal state, reset its cursor.
    pub fn evaluate_snapshot(
        &self,
        tick: f64,
        control: &ReplayViewControl,
        decal_cursor: &mut ReplayDecalCursor,
    ) -> SceneFrameSnapshot {
        let tick = match tick {
            f64::INFINITY => self.tick_bounds().1,
            f64::NEG_INFINITY => self.tick_bounds().0,
            tick if tick.is_nan() => self.tick_bounds().0,
            tick => tick,
        };
        let round = self.rounds.index(tick);
        let tick_rate = self.tick_rate();
        let event_start = tick - tick_rate * 0.25;
        let in_camera_mode = control.mode == Some(CameraMode::Camera);
        let mut snapshot = SceneFrameSnapshot {
            tick,
            tick_rate,
            mode: control.mode,
            selected_player_id: control.selected_player_id.clone(),
            show_players: control.show_players,
            show_utilities: control.show_utilities,
            show_bomb: control.show_bomb,
            cutaway: !in_camera_mode && control.cutaway,
            camera_aspect_ratio: control
                .camera_aspect_ratio
                .filter(|ratio| ratio.is_finite() && *ratio > 0.0)
                .or(self.camera_aspect_ratio),
            camera_pose: camera::sample(&self.camera_samples, tick),
            camera_path: if in_camera_mode {
                Vec::new()
            } else {
                self.camera_path.clone()
            },
            flash_mode: Some(RenderFlashMode::Observer),
            round_number: round.and_then(|index| self.rounds.number(index)),
            dropped_weapons: round
                .and_then(|index| self.dropped_weapon_schedules.get(index))
                .map_or_else(Vec::new, |schedule| schedule.weapons_at(tick)),
            dynamic_props: self
                .props
                .iter()
                .map(|prop| prop.at(tick, &self.replay.strings))
                .collect(),
            ..Default::default()
        };

        let fires =
            &self.combat.fires[tick_window(&self.combat.fires, event_start, tick, |fire| {
                f64::from(fire.tick)
            })];
        let mut firing_players = 0u64;
        for fire in fires {
            firing_players |= 1u64 << fire.actor;
            snapshot.events.push(fire.event(&self.replay));
        }
        if let Some(bracket) = Bracket::new(&self.replay, &self.rounds, tick) {
            self.sample_frame(&bracket, &mut snapshot, round, firing_players);
        }

        let he_window = tick_rate * 0.45;
        let he_events = &self.combat.he;
        for he in
            &he_events[tick_window(he_events, tick - he_window, tick, |he| f64::from(he.tick))]
        {
            let dt = tick - f64::from(he.tick);
            let progress = dt / he_window;
            snapshot.utilities.push(RenderUtilityState {
                kind: "hegrenade".to_owned(),
                position: he.position,
                radius: (35.0 + progress * 140.0) as f32,
                alpha: (1.0 - progress) as f32,
                age_sec: (dt / tick_rate) as f32,
                smoke_field_mix: 1.0,
                ..Default::default()
            });
            if f64::from(he.tick) >= event_start {
                snapshot.events.push(he.event());
            }
        }
        let traces = &self.combat.traces;
        let tracer_window = tick_window(traces, tick - tick_rate * 0.12, tick, |trace| {
            f64::from(trace.tick)
        });
        snapshot.tracers = traces[tracer_window]
            .iter()
            .map(|trace| trace.tracer(&self.replay, &self.combat.fires, tick))
            .collect();
        let impacts = tick_window(traces, event_start, tick, |trace| f64::from(trace.tick));
        snapshot
            .events
            .extend(traces[impacts].iter().map(super::combat::Trace::impact));
        for (events, start) in [
            (&self.combat.hurts, Some(event_start)),
            (
                &self.combat.deaths,
                round.map(|index| self.rounds.start(index)),
            ),
            (&self.breakable_transitions, Some(event_start)),
        ] {
            if let Some(start) = start {
                snapshot
                    .events
                    .extend_from_slice(&events[tick_window(events, start, tick, event_tick)]);
            }
        }
        let bombs = &self.bomb_transitions;
        snapshot.events.extend(
            bombs[tick_window(bombs, event_start, tick, |bomb| bomb.tick)]
                .iter()
                .map(ReplayBombTransition::render_event),
        );
        self.decals
            .apply(&self.combat, bombs, decal_cursor, &mut snapshot, round);
        snapshot
    }

    fn sample_frame(
        &self,
        bracket: &Bracket<'_>,
        snapshot: &mut SceneFrameSnapshot,
        round: Option<usize>,
        firing_players: u64,
    ) {
        let tick = snapshot.tick;
        let tick_rate = snapshot.tick_rate;
        let replay = &self.replay;
        let carrier = bracket
            .a
            .bomb
            .as_ref()
            .and_then(|bomb| bomb.carrier)
            .map(|id| replay.text(id));
        let mut teams = HashMap::with_capacity(bracket.a.players.len());
        for player in &bracket.a.players {
            let id = replay.player_id(player.actor);
            let look = replay.look(player);
            teams.insert(id, look.side);
            let weapon = replay.text(player.weapon);
            let mut state = RenderPlayerState {
                id: id.to_owned(),
                alive: player.alive,
                health: i32::from(player.health),
                weapon: (!weapon.is_empty()).then(|| weapon.to_owned()),
                has_c4: carrier == Some(id),
                firing: firing_players & (1u64 << player.actor) != 0,
                secondary_fire: player.secondary_fire,
                ..Default::default()
            };
            look.apply(&mut state);
            player.motion.apply(&mut state, tick, tick_rate);
            bracket.player(player, tick, &mut state);
            snapshot.players.push(state);
        }

        let following: HashMap<_, _> = bracket
            .b
            .projectiles
            .iter()
            .map(|projectile| (projectile.id, projectile))
            .collect();
        for projectile in bracket.a.projectiles.iter().filter(|effect| effect.active) {
            let team = projectile
                .owner
                .and_then(|owner| teams.get(replay.text(owner)).copied())
                .map(str::to_owned);
            snapshot.utilities.push(sample_utility(
                replay,
                projectile,
                following.get(&projectile.id).copied(),
                bracket,
                team,
                tick,
            ));
        }

        if let Some(bomb) = &bracket.a.bomb {
            let start = round.map_or(f64::NEG_INFINITY, |round| self.rounds.start(round));
            let after = self.bomb_plants.partition_point(|&plant| plant <= tick);
            let plant = after
                .checked_sub(1)
                .map(|index| self.bomb_plants[index])
                .filter(|&plant| plant >= start);
            let position = bracket
                .b
                .bomb
                .as_ref()
                .filter(|next| next.state == bomb.state)
                .map_or(bomb.position, |next| {
                    lerp_vec(bomb.position, next.position, bracket.alpha)
                });
            snapshot.bomb = Some(RenderBombState {
                position,
                phase: replay.text(bomb.state).to_owned(),
                planted_at_tick: plant,
                explode_at_tick: plant.map(|plant| plant + 40.0 * tick_rate),
                holder_id: carrier.map(str::to_owned),
            });
        }
    }
}

fn sample_utility(
    replay: &ReplayFrames,
    projectile: &Projectile,
    following: Option<&Projectile>,
    bracket: &Bracket<'_>,
    team: Option<String>,
    tick: f64,
) -> RenderUtilityState {
    let tick_rate = replay.fidelity.tick_rate;
    let remaining = (f64::from(projectile.end) - tick).max(0.0) / tick_rate;
    let age = (tick - f64::from(projectile.start)).max(0.0) / tick_rate;
    let duration = f64::from(projectile.end - projectile.start) / tick_rate;
    let mut state = RenderUtilityState {
        id: Some(replay.text(projectile.id).to_owned()),
        team,
        kind: replay.text(projectile.kind).to_lowercase(),
        position: projectile.position,
        age_sec: age as f32,
        duration_sec: (duration > 0.0).then_some(duration as f32),
        flying: projectile.flying,
        alpha: if projectile.flying {
            1.0
        } else {
            (remaining / 1.2).clamp(0.15, 1.0) as f32
        },
        smoke_field_mix: 1.0,
        ..Default::default()
    };
    if !projectile.flames.is_empty() {
        let kind = if state.kind.contains("incendiary") {
            "incendiary"
        } else {
            "molotov"
        };
        kind.clone_into(&mut state.kind);
        state.flying = false;
        state.radius = projectile.radius.unwrap_or(120.0);
        state.fire_cells = projectile.flames.to_vec();
        return state;
    }
    state.radius = projectile
        .radius
        .unwrap_or(if state.kind == "smoke" { 144.0 } else { 72.0 });
    if projectile.flying
        && let Some(next) = following
    {
        let (pos, vel) = bracket.projectile_ballistic(projectile, next);
        state.position = pos;
        state.velocity = vel;
    }
    if let Some(field) = projectile
        .smoke
        .as_deref()
        .filter(|field| !field.is_empty())
    {
        let index = field
            .partition_point(|frame| f64::from(frame.tick) <= tick)
            .saturating_sub(1);
        let frame = &field[index];
        let since_frame = tick - f64::from(frame.tick);
        state.smoke_field = Some(frame.cells.to_vec());
        state.prev_smoke_field = index.checked_sub(1).map(|i| field[i].cells.to_vec());
        // Keyframe 0 blooms from an empty field (no previous frame). Keep its mix strictly positive so
        // the exact keyframe tick (and ticks before it) stay an empty bloom start instead of being read
        // by `smoke_gpu::resolve_field_mix` as a static single-snapshot field (`mix == 0` => full).
        let min_mix = if index == 0 { f64::from(f32::EPSILON) } else { 0.0 };
        state.smoke_field_mix = (since_frame * 10.0 / tick_rate).clamp(min_mix, 1.0) as f32;
        state.smoke_clock_sec =
            Some(((f64::from(frame.server_tick) + since_frame) / tick_rate) as f32);
    } else if state.kind.contains("smoke") {
        // An explicit empty field clears any previously ingested grid for this utility.
        state.smoke_field = Some(Vec::new());
    }
    state.smoke_color = projectile
        .smoke_color
        .map(|color| color.map(|v| (f32::from(v) / 255.0).powf(2.2)));
    state
}

pub(super) fn bomb_transitions(
    replay: &ReplayFrames,
    rounds: &Rounds,
) -> Vec<ReplayBombTransition> {
    let mut previous_round = None;
    let mut previous_phase = None;
    let mut transitions = Vec::new();
    for frame in &replay.frames {
        let tick = f64::from(frame.tick);
        let round = rounds.index(tick);
        if round != previous_round {
            previous_phase = None;
        }
        previous_round = round;
        let phase = frame
            .bomb
            .as_ref()
            .and_then(|bomb| ReplayBombPhase::from_state(replay.text(bomb.state)));
        if let Some((event, bomb)) = phase
            .zip(frame.bomb.as_ref())
            .filter(|(event, _)| previous_phase != Some(*event))
        {
            transitions.push(ReplayBombTransition {
                tick,
                event,
                position: bomb.position,
            });
        }
        previous_phase = phase;
    }
    transitions
}
