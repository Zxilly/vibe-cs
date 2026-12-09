//! Unit tests for `engine` viewmodel action scheduling and round-decal cache ingestion.

#[path = "tests_render_passes.rs"]
mod render_passes;

mod viewmodel_action_tests {
    use super::super::viewmodel_state::{
        ViewmodelActionInput, ViewmodelActionState, ViewmodelClock,
    };

    fn dur(branch: &str) -> Option<f32> {
        match branch {
            "draw" => Some(1.0),
            "shoot" | "shoot_left" | "shoot_right" | "shoot_leftlast" | "shoot_rightlast" => {
                Some(0.3)
            }
            "reload" | "reload_silent" => Some(2.0),
            "reload_empty" => Some(2.5),
            "reload_start" | "reload_end" | "pullpin" => Some(0.4),
            "reload_loop" | "light_miss" | "heavy_miss" => Some(0.5),
            "idle" | "idle_slide_back" => Some(4.0),
            "throwcharge_low" | "throwcharge_mid" | "throwcharge_high" | "throw_overhand"
            | "throw_underhand" => Some(0.6),
            _ => None,
        }
    }

    fn at(item: u16, now: f64) -> ViewmodelActionInput {
        ViewmodelActionInput {
            item: Some(item),
            alive: true,
            tick: now * 64.0,
            tick_rate: 64.0,
            now_sec: now,
            ..Default::default()
        }
    }

    #[test]
    fn cold_start_enters_idle_and_weapon_switch_plays_draw() {
        let mut st = ViewmodelActionState::default();
        assert_eq!(st.advance(&at(7, 10.0), dur), ("idle", 0.0));
        // Real in-play weapon switch triggers `draw` -> `idle`.
        assert_eq!(st.advance(&at(1, 12.0), dur), ("draw", 0.0));
        let (b, age) = st.advance(&at(1, 12.5), dur);
        assert_eq!(b, "draw");
        assert!((age - 0.5).abs() < 1e-4);
        assert_eq!(st.advance(&at(1, 13.2), dur).0, "idle");
    }

    #[test]
    fn fire_and_reload_edges_start_clips() {
        let mut st = ViewmodelActionState::default();
        st.advance(&at(7, 0.0), dur);
        let fire = |now| ViewmodelActionInput {
            firing: true,
            ..at(7, now)
        };
        let reload = |now| ViewmodelActionInput {
            reloading: true,
            ..at(7, now)
        };
        assert_eq!(st.advance(&fire(2.0), dur), ("shoot", 0.0));
        let (b, age) = st.advance(&fire(2.1), dur);
        assert_eq!(b, "shoot");
        assert!((age - 0.1).abs() < 1e-4);
        assert_eq!(st.advance(&reload(3.0), dur), ("reload", 0.0));
        assert_eq!(st.advance(&reload(4.0), dur).0, "reload");
        assert_eq!(st.advance(&at(7, 5.5), dur).0, "idle");
        let empty = ViewmodelActionInput {
            reloading: true,
            ammo: Some(0),
            ..at(7, 6.0)
        };
        assert_eq!(st.advance(&empty, dur), ("reload_empty", 0.0));
    }

    #[test]
    fn respawn_draws_while_seek_round_change_and_teleport_enter_live_state() {
        let mut st = ViewmodelActionState::default();
        st.advance(&at(7, 0.0), dur);
        assert_eq!(st.advance(&at(7, 5.0), dur).0, "idle");
        st.advance(
            &ViewmodelActionInput {
                alive: false,
                ..at(7, 6.0)
            },
            dur,
        );
        assert_eq!(st.advance(&at(7, 7.0), dur), ("draw", 0.0));
        let r = |round, x, now| ViewmodelActionInput {
            round: Some(round),
            position: [x, 0.0, 0.0],
            ..at(7, now)
        };
        st.advance(&r(3, 0.0, 9.0), dur);
        assert_eq!(st.advance(&r(4, 0.0, 10.0), dur), ("idle", 0.0));
        assert_eq!(st.advance(&r(4, 2000.0, 12.0), dur), ("idle", 0.0));
        let a1 = st.advance(&r(4, 2000.0, 12.4), dur);
        assert_eq!(
            a1,
            st.advance(&r(4, 2000.0, 12.4), dur),
            "pause keeps the age frozen"
        );
        // Backward seek into a recent shot poses directly at that shot's age (no fake `draw`).
        let seek_shot = ViewmodelActionInput {
            last_fire_tick: Some(8.0 * 64.0 - 4.0),
            ..r(4, 2000.0, 8.0)
        };
        let (b, age) = st.advance(&seek_shot, dur);
        assert_eq!(b, "shoot");
        assert!((age - 4.0 / 64.0).abs() < 1e-4);
    }

    #[test]
    fn full_auto_spray_retriggers_per_fire_tick_and_dualies_alternate() {
        let mut st = ViewmodelActionState::default();
        st.advance(&at(16, 1.0), dur);
        let shot1 = ViewmodelActionInput {
            firing: true,
            last_fire_tick: Some(64.0 * 2.0),
            ..at(16, 2.0)
        };
        assert_eq!(st.advance(&shot1, dur), ("shoot", 0.0));
        // 0.09s later (still inside 0.3s shoot clip!), next full-auto bullet must restart shoot.
        let shot2 = ViewmodelActionInput {
            firing: true,
            last_fire_tick: Some(64.0 * 2.09),
            ..at(16, 2.10)
        };
        let (b2, age2) = st.advance(&shot2, dur);
        assert_eq!(b2, "shoot");
        assert!((age2 - 0.01).abs() < 1e-3);

        // Dual Berettas alternate shoot_left / shoot_right on consecutive shots.
        let mut dual = ViewmodelActionState::default();
        dual.advance(&at(2, 1.0), dur);
        assert_eq!(
            dual.advance(
                &ViewmodelActionInput {
                    last_fire_tick: Some(128.0),
                    ..at(2, 2.0)
                },
                dur
            ),
            ("shoot_left", 0.0)
        );
        assert_eq!(
            dual.advance(
                &ViewmodelActionInput {
                    last_fire_tick: Some(136.0),
                    ..at(2, 2.125)
                },
                dur
            ),
            ("shoot_right", 0.0)
        );
    }

    #[test]
    fn staged_shotgun_reload_and_grenade_charge_work() {
        let mut sg = ViewmodelActionState::default();
        sg.advance(&at(35, 1.0), dur);
        let rel = |now, ammo| ViewmodelActionInput {
            reloading: true,
            ammo: Some(ammo),
            ..at(35, now)
        };
        assert_eq!(sg.advance(&rel(2.0, 2), dur), ("reload_start", 0.0));
        assert_eq!(sg.advance(&rel(2.5, 2), dur).0, "reload_loop");
        assert_eq!(sg.advance(&rel(2.7, 3), dur), ("reload_loop", 0.0));
        assert_eq!(sg.advance(&at(35, 2.9), dur), ("reload_end", 0.0));
    }

    #[test]
    fn knife_grenade_and_bolt_branches() {
        let mut st = ViewmodelActionState::default();
        st.advance(&at(500, 0.0), dur);
        let swing = ViewmodelActionInput {
            firing: true,
            ..at(500, 2.0)
        };
        assert_eq!(st.advance(&swing, dur), ("light_miss", 0.0));

        let mut st = ViewmodelActionState::default();
        st.advance(&at(44, 0.0), dur);
        let pin = |now| ViewmodelActionInput {
            pin_pulled: true,
            ..at(44, now)
        };
        assert_eq!(st.advance(&pin(2.0), dur), ("pullpin", 0.0));
        assert_eq!(st.advance(&pin(3.0), dur).0, "throwcharge_high");
        assert_eq!(st.advance(&at(44, 3.5), dur), ("throw_overhand", 0.0));

        let mut st = ViewmodelActionState::default();
        st.advance(&at(9, 0.0), dur);
        let fire = |now| ViewmodelActionInput {
            firing: true,
            ..at(9, now)
        };
        assert_eq!(st.advance(&fire(2.0), dur), ("shoot", 0.0));
        st.advance(&at(9, 2.1), dur);
        let (b, age) = st.advance(&fire(2.2), dur);
        assert_eq!(b, "shoot");
        assert!(
            (age - 0.2).abs() < 1e-4,
            "bolt cycle must not restart mid-clip"
        );
    }

    #[test]
    fn clock_uses_ticks_once_live_and_freezes_on_pause() {
        let mut c = ViewmodelClock::default();
        assert!((c.now_sec(640.0, 64.0, 1.0) - 1.0).abs() < 1e-9);
        assert!(
            (c.now_sec(640.0, 64.0, 2.0) - 2.0).abs() < 1e-9,
            "static tick falls back to wall clock"
        );
        assert!(
            (c.now_sec(704.0, 64.0, 2.5) - 2.5).abs() < 1e-9,
            "continuous hand-off"
        );
        assert!(
            (c.now_sec(768.0, 64.0, 9.0) - 3.5).abs() < 1e-9,
            "(tick - start_tick) / tick_rate"
        );
        assert!(
            (c.now_sec(768.0, 64.0, 20.0) - 3.5).abs() < 1e-9,
            "paused demo freezes"
        );
        assert!((c.now_sec(f64::NAN, 64.0, 7.0) - 7.0).abs() < 1e-9);
    }
}

mod round_decal_ingest_tests {
    use crate::scene::{RenderCombatEvent, SceneFrameSnapshot};

    use super::super::types::ingest_round_decal_events;

    fn decal_events() -> Vec<RenderCombatEvent> {
        serde_json::from_str(
            r#"[{"kind":"grenadeDetonate","tick":1100.0,"grenade":"hegrenade","position":[300.0,150.0,16.0]},
                {"kind":"grenadeDetonate","tick":1200.0,"grenade":"hegrenade","position":[10.0,20.0,16.0]}]"#,
        )
        .expect("decal events json")
    }

    /// Mirrors the render-time resolution in `render_frame_packet_for`.
    fn resolves_to_cached(latest: &SceneFrameSnapshot, cached_revision: Option<u64>) -> bool {
        latest.round_decal_events.is_empty()
            && latest.round_decal_revision.is_some()
            && latest.round_decal_revision == cached_revision
    }

    #[test]
    fn back_to_back_set_frames_before_one_render_never_drop_round_decals() {
        let events = decal_events();
        let mut cached = Vec::new();
        let mut cached_rev = None;
        let full = SceneFrameSnapshot {
            round_decal_events: events.clone(),
            round_decal_revision: Some(7),
            ..Default::default()
        };
        let elided = SceneFrameSnapshot {
            round_decal_events: Vec::new(),
            round_decal_revision: Some(7),
            ..Default::default()
        };
        // setFrame #1 carries the full list, setFrame #2 elides it; both land before one render,
        // so the render only ever sees `elided` as the latest snapshot.
        ingest_round_decal_events(&mut cached, &mut cached_rev, &full);
        ingest_round_decal_events(&mut cached, &mut cached_rev, &elided);
        assert!(resolves_to_cached(&elided, cached_rev));
        assert_eq!(cached.len(), events.len());

        // Many more elided frames keep the cache intact.
        for _ in 0..5 {
            ingest_round_decal_events(&mut cached, &mut cached_rev, &elided);
        }
        assert_eq!(cached.len(), events.len());
        assert_eq!(cached_rev, Some(7));

        // A new revision with a new list replaces the cache.
        let next = SceneFrameSnapshot {
            round_decal_events: events[..1].to_vec(),
            round_decal_revision: Some(8),
            ..Default::default()
        };
        ingest_round_decal_events(&mut cached, &mut cached_rev, &next);
        assert_eq!(cached.len(), 1);
        assert_eq!(cached_rev, Some(8));

        // An elided frame for a revision the host never received must not reuse a stale list.
        let unknown = SceneFrameSnapshot {
            round_decal_events: Vec::new(),
            round_decal_revision: Some(9),
            ..Default::default()
        };
        ingest_round_decal_events(&mut cached, &mut cached_rev, &unknown);
        assert!(!resolves_to_cached(&unknown, cached_rev));
    }
}

mod sticker_pack_tests {
    use vibe_cs_source_assets::StickerSlotSpec;

    use crate::scene::RenderStickerState;

    use super::super::types::pack_stickers;

    #[test]
    fn pack_stickers_preserves_named_fields_and_cache_key_roundtrip() {
        let packed = pack_stickers(&[
            RenderStickerState {
                slot: 0,
                sticker_id: 1194,
                schema_slot: None,
                wear: 0.125,
                scale: 1.0,
                rotation: 15.0,
                offset_x: 0.0,
                offset_y: 0.0,
            },
            RenderStickerState {
                slot: 4,
                sticker_id: 260,
                schema_slot: Some(3),
                wear: 0.25,
                scale: 0.85,
                rotation: -30.0,
                offset_x: 0.1463,
                offset_y: -0.0558,
            },
        ]);
        let slot0 = packed[0].expect("slot 0");
        assert_eq!(
            slot0,
            StickerSlotSpec {
                id: 1194,
                schema_slot: 0,
                offset_x: 0.0,
                offset_y: 0.0,
                scale: 1.0,
                rotation: 15.0,
                wear: 0.125,
            }
        );
        assert_eq!(slot0.to_key().to_spec(), slot0);
        assert_eq!(packed[1], None);
        let slot4 = packed[4].expect("slot 4");
        assert_eq!(
            slot4,
            StickerSlotSpec {
                id: 260,
                schema_slot: 3,
                offset_x: 0.1463,
                offset_y: -0.0558,
                scale: 0.85,
                rotation: -30.0,
                wear: 0.25,
            }
        );
        assert_eq!(slot4.to_key().to_spec(), slot4);
    }
}
