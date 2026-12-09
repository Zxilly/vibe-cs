use crate::{
    ragdoll::ViewportCamera,
    scene::{RenderCombatEvent, SceneFrameSnapshot, apply_camera_for_snapshot},
};

use super::types::ingest_round_decal_events;

#[derive(Default)]
pub(super) struct RoundDecalHistory {
    events: Vec<RenderCombatEvent>,
    revision: Option<u64>,
    active: bool,
    needs_rebuild: bool,
    applied_round_decal_count: usize,
    last_round_decal_revision: Option<u64>,
}

pub(super) enum DecalUpdate<'a> {
    Rebuild(&'a [RenderCombatEvent]),
    Append(&'a [RenderCombatEvent]),
}

impl RoundDecalHistory {
    /// Apply deltas in command order even when the render worker coalesces presents.
    pub(super) fn ingest(
        &mut self,
        snap: &mut SceneFrameSnapshot,
        camera: &mut ViewportCamera,
        timeline_reset: bool,
    ) -> bool {
        if timeline_reset {
            *self = Self::default();
        }
        let append = snap.round_decal_append.take();
        let had_append = append.is_some();
        let base = snap.round_decal_base_count.take();
        if let Some(events) = append.filter(|_| {
            self.active && base == Some(self.events.len()) && snap.round_decal_events.is_empty()
        }) {
            self.revision = snap.round_decal_revision;
            // The death resolver reads the event history on ingress. Give it the new events only.
            snap.round_decal_events = events;
            apply_camera_for_snapshot(camera, snap);
            self.events.append(&mut snap.round_decal_events);
            false
        } else {
            apply_camera_for_snapshot(camera, snap);
            let has_full = !snap.round_decal_events.is_empty()
                || (!had_append && base.is_none() && snap.round_decal_revision.is_some());
            let replaced = has_full
                && (!self.active
                    || self.revision != snap.round_decal_revision
                    || snap.round_decal_revision.is_none());
            if replaced {
                self.events.clear();
                self.revision = snap.round_decal_revision;
                ingest_round_decal_events(&mut self.events, &mut self.revision, snap);
                self.active = true;
                self.invalidate_drawn();
            }
            snap.round_decal_events = Vec::new();
            replaced
        }
    }

    pub(super) fn active(&self) -> bool {
        self.active
    }

    pub(super) fn invalidate_drawn(&mut self) {
        self.needs_rebuild = self.active;
        self.applied_round_decal_count = 0;
        self.last_round_decal_revision = None;
    }

    pub(super) fn apply(&mut self, replay: impl FnOnce(DecalUpdate<'_>)) {
        if self.needs_rebuild {
            replay(DecalUpdate::Rebuild(&self.events));
        } else if self.applied_round_decal_count < self.events.len() {
            replay(DecalUpdate::Append(
                &self.events[self.applied_round_decal_count..],
            ));
        } else if self.last_round_decal_revision == self.revision {
            return;
        }
        self.needs_rebuild = false;
        self.applied_round_decal_count = self.events.len();
        self.last_round_decal_revision = self.revision;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn impact(tick: u64) -> RenderCombatEvent {
        RenderCombatEvent::Impact {
            tick: tick as f64,
            start: [0.0; 3],
            end: [1.0; 3],
        }
    }

    #[test]
    fn one_hundred_appends_never_rebuild_even_when_presents_coalesce() {
        let mut history = RoundDecalHistory::default();
        let mut camera = ViewportCamera::default();
        history.ingest(
            &mut SceneFrameSnapshot {
                round_decal_revision: Some(0),
                ..Default::default()
            },
            &mut camera,
            false,
        );
        history.apply(|update| assert!(matches!(update, DecalUpdate::Rebuild([]))));

        let mut applied = 0;
        for i in 1..=100 {
            history.ingest(
                &mut SceneFrameSnapshot {
                    tick: i as f64,
                    round_decal_revision: Some(i),
                    round_decal_append: Some(vec![impact(i)]),
                    round_decal_base_count: Some(i as usize - 1),
                    ..Default::default()
                },
                &mut camera,
                false,
            );
            if i % 5 == 0 {
                history.apply(|update| match update {
                    DecalUpdate::Append(events) => {
                        assert_eq!(events.len(), 5);
                        applied += events.len();
                    }
                    DecalUpdate::Rebuild(_) => panic!("append triggered a round rebuild"),
                });
            }
        }
        assert_eq!(applied, 100);
        assert_eq!(history.last_round_decal_revision, Some(100));
        history.apply(|_| panic!("already applied"));
    }

    #[test]
    fn mismatched_append_preserves_history_and_full_seek_replaces_it() {
        let mut history = RoundDecalHistory::default();
        let mut camera = ViewportCamera::default();
        history.ingest(
            &mut SceneFrameSnapshot {
                round_decal_events: vec![impact(1)],
                round_decal_revision: Some(1),
                ..Default::default()
            },
            &mut camera,
            false,
        );
        history.apply(|update| assert!(matches!(update, DecalUpdate::Rebuild([_]))));
        history.ingest(
            &mut SceneFrameSnapshot {
                round_decal_append: Some(vec![impact(2)]),
                round_decal_base_count: Some(5),
                round_decal_revision: Some(2),
                ..Default::default()
            },
            &mut camera,
            false,
        );
        history.apply(|_| panic!("mismatched append changed the history"));
        history.ingest(
            &mut SceneFrameSnapshot {
                round_decal_revision: Some(3),
                ..Default::default()
            },
            &mut camera,
            true,
        );
        history.apply(|update| assert!(matches!(update, DecalUpdate::Rebuild([]))));
    }
}
