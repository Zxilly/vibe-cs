//! Unit tests for `engine` viewmodel action scheduling and round-decal cache ingestion.

#[path = "tests_perf.rs"]
mod perf;
#[path = "tests_render_passes.rs"]
mod render_passes;

mod viewmodel_action_tests {
    use super::super::viewmodel_state::{
        ViewmodelActionInput, ViewmodelActionState, inspect_take, viewmodel_time,
    };

    fn dur(branch: &str) -> Option<f32> {
        match branch {
            "draw" => Some(1.0),
            "draw2" => Some(0.875),
            "lookat01" => Some(4.1),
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
    fn packet_intro_progress_selects_the_authored_butterfly_inspection() {
        let intro = |branch: &str| match branch {
            "lookat01" => Some(31.0 / 30.0),
            "lookat02" => Some(43.0 / 30.0),
            "lookat03" => Some(53.0 / 30.0),
            _ => None,
        };
        for (step, take) in [(991, "lookat01"), (714, "lookat02"), (580, "lookat03")] {
            assert_eq!(inspect_take(step, 64.0, intro), Some(take));
        }
        assert_eq!(inspect_take(1024, 64.0, intro), None);
        assert_eq!(inspect_take(991, 64.0, |_| None), None);
    }

    #[test]
    fn inspection_keeps_the_source_draw_on_its_own_frame_clock() {
        let input = ViewmodelActionInput {
            weapon_switch_tick: Some(121_719.0),
            inspect: Some((121_737.0, "lookat01")),
            shot: Some(crate::ReplayShot {
                start_tick: 121_435,
                fps: 30,
                pov: None,
            }),
            ..at(507, 121_435.0 / 64.0 + 145.0 / 30.0)
        };
        let (branch, draw) = ViewmodelActionState::inspection_draw(&input, dur).unwrap();
        assert_eq!(branch, "draw");
        let (_, inspect) = ViewmodelActionState::default().advance(&input, dur);
        assert_eq!(draw, 8.0 / 30.0);
        assert!((inspect - 4.0 / 30.0).abs() < 1e-5);
        for frame in 142..=245 {
            let later = ViewmodelActionInput {
                tick: 121_435.0 + f64::from(frame) * 64.0 / 30.0,
                ..input
            };
            assert_eq!(
                ViewmodelActionState::inspection_draw(&later, dur),
                Some((branch, draw))
            );
        }
        assert_eq!(
            ViewmodelActionState::inspection_draw(&input, |_| Some(0.25)),
            None
        );
    }

    #[test]
    fn deployment_take_survives_a_seek_and_an_interrupted_draw() {
        let mut state = ViewmodelActionState::default();
        let draw = |age: f64| ViewmodelActionInput {
            weapon_switch_tick: Some(121_788.0),
            weapon_draw_alt: true,
            ..at(515, (121_788.0 + age) / 64.0)
        };
        for age in [0.0, 8.0, 52.0, 10.0] {
            let frame = state.advance(&draw(age), dur);
            assert_eq!(frame, ("draw2", age as f32 / 64.0));
            assert_eq!(
                ViewmodelActionState::default().advance(&draw(age), dur),
                frame
            );
        }
        assert_eq!(state.advance(&draw(56.0), dur), ("idle", 0.0));
        let inspecting = ViewmodelActionInput {
            inspect: Some((121_800.0, "lookat01")),
            ..draw(16.0)
        };
        assert_eq!(
            ViewmodelActionState::inspection_draw(&inspecting, dur),
            Some(("draw2", 12.0 / 64.0))
        );
        let one_take = |branch: &str| dur(branch).filter(|_| branch != "draw2");
        assert_eq!(
            ViewmodelActionState::inspection_draw(&inspecting, one_take),
            Some(("draw", 12.0 / 64.0))
        );
        assert_eq!(state.advance(&draw(8.0), one_take), ("draw", 0.125));
    }

    #[test]
    fn inspection_resumes_after_a_cut_and_yields_to_attacks_and_switches() {
        let mut live = ViewmodelActionState::default();
        let inspect = |tick: f64| ViewmodelActionInput {
            weapon_switch_tick: Some(121_427.0),
            inspect: Some((121_476.0, "lookat01")),
            shot: Some(crate::ReplayShot {
                start_tick: 121_567,
                fps: 30,
                pov: None,
            }),
            ..at(515, tick / 64.0)
        };
        for tick in [121_567.0, 121_600.0, 121_580.0] {
            let input = inspect(tick);
            let frame = live.advance(&input, dur);
            assert_eq!(frame, ViewmodelActionState::default().advance(&input, dur));
            assert_eq!(frame, ("lookat01", ((tick - 121_476. + 1.) / 64.) as f32));
        }
        let attack = ViewmodelActionInput {
            last_fire_tick: Some(121_590.0),
            ..inspect(121_590.0)
        };
        assert_eq!(live.advance(&attack, dur).0, "light_miss");
        let switched = ViewmodelActionInput {
            weapon_switch_tick: Some(121_624.0),
            item: Some(1),
            ..inspect(121_624.0)
        };
        assert_eq!(live.advance(&switched, dur).0, "draw");
    }

    #[test]
    fn cut_mid_draw_includes_the_previous_server_clock_advance() {
        let mut state = ViewmodelActionState::default();
        let input = ViewmodelActionInput {
            weapon_switch_tick: Some(176_221.0),
            shot: Some(crate::ReplayShot {
                start_tick: 176_240,
                fps: 60,
                pov: None,
            }),
            ..at(7, 176_240.0 / 64.)
        };
        assert_eq!(state.advance(&input, dur), ("draw", 20. / 64.));
    }

    #[test]
    fn draw_clip_resumes_at_packet_age_on_a_cut_and_ignores_the_previous_weapon() {
        let mut live = ViewmodelActionState::default();
        live.advance(&at(43, 176_220.0 / 64.0), dur);
        for n in [0, 1, 2, 19, 7, 19] {
            let t = 176_221.0 / 64.0 + f64::from(n) / 60.0;
            let input = ViewmodelActionInput {
                weapon_switch_tick: Some(176_221.0),
                shot: Some(crate::ReplayShot {
                    start_tick: 176_221,
                    fps: 60,
                    pov: None,
                }),
                last_fire_tick: Some(176_220.0),
                ..at(7, t)
            };
            let (branch, age) = live.advance(&input, dur);
            let mut cold = ViewmodelActionState::default();
            assert_eq!(branch, "draw");
            assert!((age - (n + 1) as f32 / 60.0).abs() < 1e-5);
            assert!((age - cold.advance(&input, dur).1).abs() < 1e-5);
        }
    }

    #[test]
    fn shot_clip_advances_before_the_first_capture_frame_and_matches_a_seek() {
        let mut live = ViewmodelActionState::default();
        let sample = |n: u32| {
            let t = 78662. / 64. + f64::from(n) / 60.;
            ViewmodelActionInput {
                shot: Some(crate::ReplayShot {
                    start_tick: 78662,
                    fps: 60,
                    pov: None,
                }),
                last_fire_tick: Some(if n >= 150 { 78822. } else { 78816. }),
                ..at(7, t)
            }
        };
        for n in [145, 146, 147, 148, 149, 150, 150, 151, 152, 149, 150] {
            let input = sample(n);
            let mut cold = ViewmodelActionState::default();
            let (branch, age) = live.advance(&input, dur);
            let (seek_branch, seek_age) = cold.advance(&input, dur);
            assert_eq!(branch, seek_branch);
            assert!(branch.starts_with("shoot"));
            let frame = if n >= 150 { n - 150 } else { n - 145 };
            assert!((age - (frame + 1) as f32 / 60.).abs() < 1e-5, "frame {n}");
            assert!((age - seek_age).abs() < 1e-5);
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
    fn idle_phase_after_a_draw_or_shot_matches_between_playback_and_seek() {
        let shot = Some(crate::ReplayShot {
            start_tick: 176_240,
            fps: 60,
            pov: None,
        });
        for fire_tick in [None, Some(176_300.0)] {
            let mut live = ViewmodelActionState::default();
            let mut idle_frames = 0;
            for n in 0..240u32 {
                let now = 176_240.0 / 64.0 + f64::from(n) / 60.0;
                let input = ViewmodelActionInput {
                    weapon_switch_tick: Some(176_221.0),
                    last_fire_tick: fire_tick.filter(|&t| t <= now * 64.0),
                    shot,
                    ..at(7, now)
                };
                let played = live.advance(&input, dur);
                let seeked = ViewmodelActionState::default().advance(&input, dur);
                assert_eq!(played.0, seeked.0, "frame {n}");
                assert!(
                    (played.1 - seeked.1).abs() < 1e-4,
                    "frame {n}: {played:?} vs {seeked:?}"
                );
                idle_frames += usize::from(played.0 == "idle");
            }
            assert!(idle_frames > 60, "{idle_frames}");
        }
    }

    #[test]
    fn idle_starts_when_the_finished_clip_ended_not_when_the_frame_noticed() {
        let mut st = ViewmodelActionState::default();
        st.advance(&at(7, 10.0), dur);
        assert_eq!(st.advance(&at(1, 12.0), dur), ("draw", 0.0));
        let (branch, age) = st.advance(&at(1, 13.25), dur);
        assert_eq!(branch, "idle");
        assert!((age - 0.25).abs() < 1e-4, "{age}");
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
    fn grenade_pin_packets_advance_on_the_first_captured_frame_and_survive_seeks() {
        let mut state = ViewmodelActionState::default();
        let clips = |name: &str| {
            if name == "pullpin" {
                Some(29. / 30.)
            } else {
                dur(name)
            }
        };
        // Incendiary then a quick flash. The release packet is six ticks
        // before grenade_thrown in both cases.
        for (frame, pin, edge, expected, frames) in [
            (43, true, 121_526, "pullpin", 1),
            (50, true, 121_526, "pullpin", 8),
            (59, true, 121_526, "pullpin", 17),
            (60, false, 121_561, "throw_overhand", 1),
            (61, false, 121_561, "throw_overhand", 2),
            (94, true, 121_635, "pullpin", 1),
            (96, true, 121_635, "pullpin", 3),
            (97, false, 121_640, "throw_overhand", 1),
            (102, false, 121_640, "throw_overhand", 6),
            (50, true, 121_526, "pullpin", 8),
        ] {
            let input = ViewmodelActionInput {
                pin_pulled: pin,
                pin_transition_tick: Some(f64::from(edge)),
                throw_strength: Some(1.),
                weapon_switch_tick: Some(if frame < 65 { 121_446. } else { 121_571. }),
                shot: Some(crate::ReplayShot {
                    start_tick: 121_435,
                    fps: 30,
                    pov: None,
                }),
                ..at(
                    if frame < 65 { 48 } else { 43 },
                    121_435. / 64. + f64::from(frame) / 30.,
                )
            };
            let pose = state.advance(&input, clips);
            assert_eq!(pose.0, expected);
            assert!((pose.1 - frames as f32 / 30.).abs() < 1e-5);
            assert_eq!(state.advance(&input, clips), pose);
            assert_eq!(ViewmodelActionState::default().advance(&input, clips), pose);
        }
    }

    #[test]
    fn grenade_ready_starts_during_the_final_pullpin_interval() {
        let mut state = ViewmodelActionState::default();
        let action = |age, pulled, strength| ViewmodelActionInput {
            pin_pulled: pulled,
            pin_transition_tick: Some(64.),
            throw_strength: Some(strength),
            ..at(43, 1. + age)
        };
        assert_eq!(state.advance(&action(0.1, true, 1.), dur).0, "pullpin");
        let (name, age) = state.advance(&action(0.25, true, 0.5), dur);
        assert_eq!(name, "throwcharge_mid");
        assert!((age - 0.05).abs() < 1e-5);
        assert_eq!(
            state.advance(&action(0.1, false, 0.33), dur).0,
            "throw_underhand"
        );
        assert_eq!(
            state.advance(&action(0.1, false, 0.34), dur).0,
            "throw_overhand"
        );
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
    fn first_paused_frame_and_later_seeks_use_the_same_clock() {
        assert!((viewmodel_time(640., 64., 1.) - 10.).abs() < 1e-9);
        assert!((viewmodel_time(640., 64., 8.) - 10.).abs() < 1e-9);
        assert!((viewmodel_time(768., 64., 9.) - 12.).abs() < 1e-9);
        assert!((viewmodel_time(640., 64., 10.) - 10.).abs() < 1e-9);
        assert!((viewmodel_time(f64::NAN, 64., 7.) - 7.).abs() < 1e-9);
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
