use std::{sync::Arc, time::Instant};

use crate::{
    replay_store::{
        NativeReplayStore, ReplayDecalCursor, ReplayPlaybackControl, ReplayViewControl,
    },
    scene::{SceneFrameSnapshot, active_pov_player},
};

use super::{
    NativeSceneEngine, ViewportSession,
    post_passes::{flash_prime_capture_tick, flash_prime_onset},
    round_decals::RoundDecalHistory,
    smoke_fields::SmokeFieldCache,
    viewmodel_state::ViewmodelActionState,
};

/// The store is immutable. Each viewport owns its seek anchor and decal delivery state.
pub(crate) struct ReplayPlayback {
    pub(super) store: Arc<NativeReplayStore>,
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

    /// Samples `tick` with decal delivery restarted, leaving the playback clock untouched.
    pub(super) fn restart_at(&mut self, tick: f64) -> SceneFrameSnapshot {
        self.cursor.reset();
        self.store
            .evaluate_snapshot(tick, &self.control.view, &mut self.cursor)
    }

    /// Samples the playback clock, continuing decal delivery from the last sample.
    pub(super) fn sample_current(&mut self) -> SceneFrameSnapshot {
        self.store
            .evaluate_snapshot(self.tick, &self.control.view, &mut self.cursor)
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

    pub(crate) fn set_cosmetic_wake(&mut self, notify: impl Fn() + Send + 'static) {
        self.cosmetics_managed = true;
        self.async_cosmetics.set_wake(notify);
    }

    /// Upload a bounded batch after the loader wakes us. Paused swapchains
    /// redraw at the existing tick. Canvas users request their own readback.
    pub(crate) fn upload_ready_models(&mut self) {
        if !self.cosmetics_ready {
            return;
        }
        let uploaded =
            self.drain_ready_cosmetics(crate::actor_cosmetics_gpu::MAX_COSMETIC_UPLOADS_PER_FRAME);
        self.cosmetics_ready = self.async_cosmetics.has_ready_models();
        if uploaded == 0 {
            return;
        }
        for session in self.sessions.values_mut() {
            // A paused afterimage may predate these models; the redraw re-primes it.
            if session
                .replay
                .as_ref()
                .is_some_and(|replay| !replay.advancing())
            {
                session.flash_afterimage.forget();
            }
            if let Some(replay) = session.replay.as_mut()
                && session.surface_size.is_some()
            {
                if !replay.advancing() {
                    replay.redraw = true;
                }
            } else if let Some(refresh) = &session.on_models_ready {
                refresh();
            }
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

    /// #50: A frame inside a flash shows the scene drawn at the flash onset. When this viewport
    /// never drew the onset (seek, scrub, POV switch, first paused readback) the replay restarts at
    /// the onset tick and then plays forward to the requested tick, so decals, animation and combat
    /// history match sequential playback. Returns whether the onset snapshot is ingested and needs
    /// one hidden frame before [`Self::resume_after_flash_prime`].
    pub(super) fn prime_flash_afterimage(&mut self, id: &str) -> bool {
        let Some(session) = self.sessions.get_mut(id) else {
            return false;
        };
        if session.replay.is_none() {
            return false;
        }
        let pov = active_pov_player(session.camera.mode, &session.snapshot);
        let onset = pov.and_then(|p| p.flash_onset_tick);
        let view_id = pov.map(|p| p.id.clone());
        let held = onset.is_some_and(|at| session.flash_afterimage.holds(at, view_id.as_deref()))
            && session.exposure_view.is_some();
        let remaining = pov.map_or(0.0, |p| p.flash_remaining);
        let Some(onset) = flash_prime_onset(onset, remaining, session.snapshot.tick, held) else {
            return false;
        };
        let Some(capture_tick) = flash_prime_capture_tick(
            onset,
            session.snapshot.tick,
            session.exposure_view.map(|view| view.tick),
            session.snapshot.tick_rate,
            session.snapshot.shot,
        ) else {
            return false;
        };
        session.reset_replay_snapshot();
        session.flash_afterimage.request(onset, view_id);
        let snap = session
            .replay
            .as_mut()
            .expect("replay loaded")
            .restart_at(capture_tick);
        self.ingest_snapshot(id, snap);
        true
    }

    /// Returns to the requested tick after the hidden onset frame. TAA history from that frame is
    /// dropped, and exposure history carries forward from the onset frame so fast post-flash turns
    /// on seek do not trigger a camera-cut exposure reset that diverges from sequential playback.
    pub(super) fn resume_after_flash_prime(&mut self, id: &str) {
        let session = self.sessions.get_mut(id).expect("session exists");
        session.temporal.clear();
        let snap = session
            .replay
            .as_mut()
            .expect("replay loaded")
            .sample_current();
        if let (Some(expo_view), Some(pov)) = (
            session.exposure_view.as_mut(),
            active_pov_player(session.camera.mode, &snap),
        ) {
            let rate = snap.tick_rate.max(1.0);
            let elapsed = (snap.tick - expo_view.tick) / rate;
            if (0.0..=2.0).contains(&elapsed) {
                // Keep `elapsed` inside ExposureView's continuous adaptation window and align
                // orientation/position so a fast turn away from the flash does not look like a cut.
                let (yaw_s, yaw_c) = pov.yaw.to_radians().sin_cos();
                let (pitch_s, pitch_c) = pov.pitch.to_radians().sin_cos();
                expo_view.key.eye = crate::camera::source_to_world([
                    pov.position[0],
                    pov.position[1],
                    pov.position[2]
                        + crate::viewmodel_gpu::solve_pov_eye_height(pov.duck, pov.eye_offset_z),
                ]);
                expo_view.key.forward =
                    glam::Vec3::new(yaw_c * pitch_c, -pitch_s, -yaw_s * pitch_c)
                        .normalize_or_zero();
                if elapsed > 0.25 {
                    expo_view.tick = snap.tick - 0.25 * rate;
                }
            }
        }
        self.ingest_snapshot(id, snap);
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
        host.create_viewport(id.clone(), None, None);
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
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            thread::sleep(Duration::from_millis(16));
            // A slow software adapter can still be compiling the first frame
            // when the bounded worker query times out.
            if host
                .replay_tick(id.clone())
                .is_some_and(|tick| tick > control.tick + 0.25)
            {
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
        let deadline = Instant::now() + Duration::from_secs(60);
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
