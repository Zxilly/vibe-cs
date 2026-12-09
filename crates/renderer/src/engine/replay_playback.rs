use std::{sync::Arc, time::Instant};

use crate::{
    replay_store::{
        NativeReplayStore, ReplayDecalCursor, ReplayPlaybackControl, ReplayViewControl,
    },
    scene::SceneFrameSnapshot,
};

use super::{
    NativeSceneEngine, ViewportSession,
    round_decals::RoundDecalHistory,
    smoke_fields::SmokeFieldCache,
    viewmodel_state::{ViewmodelActionState, ViewmodelClock},
};

/// The store is immutable. Each viewport owns its seek anchor and decal delivery state.
pub(crate) struct ReplayPlayback {
    store: Arc<NativeReplayStore>,
    control: ReplayPlaybackControl,
    cursor: ReplayDecalCursor,
    tick: f64,
    updated: Instant,
    redraw: bool,
}

impl ReplayPlayback {
    pub(crate) fn new(store: Arc<NativeReplayStore>, now: Instant) -> Self {
        let tick = store.tick_bounds().0;
        Self {
            store,
            control: ReplayPlaybackControl {
                tick,
                playing: false,
                rate: 1.0,
                seek_revision: 0,
                view: ReplayViewControl {
                    show_players: true,
                    show_utilities: true,
                    show_bomb: true,
                    ..ReplayViewControl::default()
                },
            },
            cursor: ReplayDecalCursor::default(),
            tick,
            updated: now,
            redraw: true,
        }
    }

    pub(crate) fn advancing(&self) -> bool {
        let (start, end) = self.store.tick_bounds();
        self.control.playing
            && ((self.control.rate > 0.0 && self.tick < end)
                || (self.control.rate < 0.0 && self.tick > start))
    }

    pub(crate) fn set_control(&mut self, control: ReplayPlaybackControl, now: Instant) -> bool {
        self.advance(now);
        let seek = control.seek_revision != self.control.seek_revision
            || (control.tick - self.tick).abs() > self.store.tick_rate() * 0.25;
        if seek || !control.playing || !self.control.playing {
            let (start, end) = self.store.tick_bounds();
            self.tick = control.tick.clamp(start, end);
        }
        self.control = control;
        self.redraw = true;
        seek
    }

    fn advance(&mut self, now: Instant) {
        let dt = now.saturating_duration_since(self.updated).as_secs_f64();
        if self.advancing() {
            let (start, end) = self.store.tick_bounds();
            self.tick =
                (self.tick + dt * self.control.rate * self.store.tick_rate()).clamp(start, end);
        }
        self.updated = now;
    }

    pub(crate) fn snapshot(
        &mut self,
        now: Instant,
        live_present: bool,
    ) -> Option<SceneFrameSnapshot> {
        if !(self.redraw || live_present && self.advancing()) {
            return None;
        }
        if live_present {
            self.advance(now);
        }
        self.redraw = false;
        Some(
            self.store
                .evaluate_snapshot(self.tick, &self.control.view, &mut self.cursor),
        )
    }

    pub(super) fn invalidate(&mut self) {
        self.cursor.reset();
        self.redraw = true;
    }
}

impl ViewportSession {
    fn reset_replay_snapshot(&mut self) {
        self.reset_transient_combat_state();
        let collision = self.round_decals.collision.take();
        self.round_decals = RoundDecalHistory::default();
        self.round_decals.collision = collision;
        self.snapshot = Arc::default();
        self.last_round = None;
        self.last_processed_tick = None;
        self.vm_clock = ViewmodelClock::default();
        self.vm_action = ViewmodelActionState::default();
        self.smoke_fields = SmokeFieldCache::default();
    }
}

impl NativeSceneEngine {
    pub(crate) fn load_replay_for(&mut self, id: &str, store: Arc<NativeReplayStore>) {
        if let Some(session) = self.sessions.get_mut(id) {
            let now = Instant::now();
            session.replay = Some(ReplayPlayback::new(store, now));
            session.reset_replay_snapshot();
            // Ingesting the initial roster starts the existing asynchronous cosmetic preloader.
            self.refresh_replay_snapshot(id, now, false);
            self.redraw_replay_for(id);
        }
    }

    pub(crate) fn unload_replay_for(&mut self, id: &str) {
        if let Some(session) = self.sessions.get_mut(id)
            && session.replay.take().is_some()
        {
            session.reset_replay_snapshot();
        }
    }

    pub(crate) fn set_replay_control_for(&mut self, id: &str, control: ReplayPlaybackControl) {
        if let Some(session) = self.sessions.get_mut(id)
            && let Some(replay) = &mut session.replay
            && replay.set_control(control, Instant::now())
        {
            session.reset_replay_snapshot();
        }
    }

    pub(crate) fn set_surface_size_for(&mut self, id: &str, size: Option<(u32, u32)>) {
        if let Some(session) = self.sessions.get_mut(id)
            && session.surface.is_some()
            && session.surface_size != size
        {
            session.surface_size = size;
            self.redraw_replay_for(id);
        }
    }

    pub(crate) fn redraw_replay_for(&mut self, id: &str) {
        if let Some(replay) = self
            .sessions
            .get_mut(id)
            .and_then(|session| session.replay.as_mut())
        {
            replay.redraw = true;
        }
    }

    pub(crate) fn replay_present_targets(
        &self,
        timed_frame: bool,
    ) -> impl Iterator<Item = (&str, (u32, u32))> {
        self.sessions.iter().filter_map(move |(id, session)| {
            let replay = session.replay.as_ref()?;
            let size = session.surface_size?;
            (replay.redraw || timed_frame && replay.advancing()).then_some((id.as_str(), size))
        })
    }

    pub(super) fn refresh_replay_snapshot(&mut self, id: &str, now: Instant, live_present: bool) {
        let replay = self
            .sessions
            .get_mut(id)
            .and_then(|session| session.replay.as_mut());
        if let Some(snap) = replay.and_then(|replay| replay.snapshot(now, live_present)) {
            self.ingest_snapshot(id, snap);
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::{thread, time::Duration};

    use crate::{
        NativeViewportHost,
        replay_store::playback_fixture,
        win32_surface::{ChildSurfaceBounds, create_child_hwnd, destroy_child_hwnd},
    };

    use super::*;

    #[test]
    fn worker_advances_an_attached_replay_without_snapshot_or_present_commands() {
        struct TestWindow(isize);
        impl Drop for TestWindow {
            fn drop(&mut self) {
                destroy_child_hwnd(self.0);
            }
        }
        let bounds = ChildSurfaceBounds {
            x: 0,
            y: 0,
            width: 96,
            height: 54,
            visible: false,
        };
        let window =
            TestWindow(create_child_hwnd(0, bounds, &[]).expect("create hidden test surface"));
        let host = NativeViewportHost::new(None).expect("start render worker");
        let id = "autonomous-replay".to_owned();
        host.create_viewport(id.clone());
        host.attach_surface(id.clone(), window.0, 96, 54).unwrap();
        host.load_replay(id.clone(), Arc::new(playback_fixture()))
            .unwrap();

        let mut control = ReplayPlaybackControl {
            tick: 108.0,
            playing: true,
            rate: 0.25,
            seek_revision: 1,
            view: ReplayViewControl::default(),
        };
        host.set_replay_control(id.clone(), control.clone())
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            thread::sleep(Duration::from_millis(16));
            let tick = host
                .replay_tick(id.clone())
                .expect("read worker replay tick");
            if tick > control.tick + 0.25 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "replay did not advance autonomously"
            );
        }

        control.playing = false;
        control.tick = 120.5;
        control.seek_revision += 1;
        host.set_replay_control(id.clone(), control.clone())
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while host.replay_tick(id.clone()) != Some(control.tick) {
            assert!(
                Instant::now() < deadline,
                "worker did not render a paused seek"
            );
            thread::sleep(Duration::from_millis(16));
        }
        thread::sleep(Duration::from_millis(32));
        assert_eq!(host.replay_tick(id.clone()), Some(control.tick));
        host.detach_surface(id);
    }
}
