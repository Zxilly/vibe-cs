use serde_json::json;
use source2_demo::prelude::{EntityField, FieldValue};
use vibe_cs_domain::{EventKind, ReplayPlayer, TimelineEvent};

use super::*;

#[test]
fn default_replay_sampling_stays_below_the_frame_budget_for_long_matches() {
    let limits = EntityReplayLimits::default();
    let maximum_frames = u32::try_from(limits.maximum_frames).expect("frame limit fits u32");

    assert_eq!(limits.sample_every_ticks, 16);
    assert!(175_000_u32.div_ceil(limits.sample_every_ticks) < maximum_frames);
}

fn round() -> RoundSummary {
    RoundSummary {
        number: 1,
        start_tick: 100,
        end_tick: 200,
        winner: "T".to_owned(),
        reason: String::new(),
        team_a_score: 1,
        team_b_score: 0,
        events: vec![TimelineEvent {
            id: "round-start".to_owned(),
            tick: 100,
            seconds: 1.0,
            kind: EventKind::RoundStart,
            actor: None,
            target: None,
            weapon: None,
            headshot: false,
            penetrated: false,
            position: None,
            detail: json!({}),
        }],
    }
}

fn frame(tick: u64) -> ReplayFrame {
    ReplayFrame {
        weapon_fires: Vec::new(),
        tick,
        players: vec![ReplayPlayer {
            pitch: 0.0,
            id: "76561198000000001".to_owned(),
            name: "Player".to_owned(),
            team: "T".to_owned(),
            position: [1.0, 2.0, 3.0],
            yaw: 90.0,
            health: 100,
            armor: 50,
            alive: true,
            weapon: "CWeaponAK47".to_owned(),
            input: None,
            side: Some(vibe_cs_domain::ReplaySide::T),
            character: Some(5036),
            duck: 0.0,
            weapon_item: Some(7),
            weapon_paint: None,
            pose: None,
            view: None,
            motion: None,
            inventory: None,
        }],
        projectiles: Vec::new(),
        bomb: None,
    }
}

#[test]
fn cell_coordinates_require_a_complete_bounded_tuple() {
    assert_eq!(
        reconstruct_cell_position([32, 31, 32], [10.0, 500.0, 64.0]),
        Some([10.0, -12.0, 64.0])
    );
    assert_eq!(
        reconstruct_cell_position(
            [30, 26, 30],
            [48.338_073_730_468_75, 493.810_302_734_375, 856.03125]
        ),
        Some([-975.661_926_269_531_3, -2_578.189_697_265_625, -167.96875])
    );
    assert_eq!(
        reconstruct_cell_position([32, 31, 32], [10.0, 1025.0, 64.0]),
        None
    );
    assert_eq!(
        reconstruct_cell_position([64, 31, 32], [10.0, 500.0, 64.0]),
        None
    );
    assert_eq!(
        reconstruct_cell_position([32, 31, 32], [f64::NAN, 500.0, 64.0]),
        None
    );
}

#[test]
fn pawn_field_fixture_reconstructs_standard_body_component_position() {
    let cell_x = FieldValue::Unsigned16(32);
    let cell_y = FieldValue::Unsigned16(31);
    let cell_z = FieldValue::Unsigned16(32);
    let offset_x = FieldValue::Float(10.0);
    let offset_y = FieldValue::Float(500.0);
    let offset_z = FieldValue::Float(64.0);
    let fixture = [
        ("CBodyComponentBaseAnimGraph.m_cellX", &cell_x),
        ("CBodyComponentBaseAnimGraph.m_cellY", &cell_y),
        ("CBodyComponentBaseAnimGraph.m_cellZ", &cell_z),
        ("CBodyComponentBaseAnimGraph.m_vecX", &offset_x),
        ("CBodyComponentBaseAnimGraph.m_vecY", &offset_y),
        ("CBodyComponentBaseAnimGraph.m_vecZ", &offset_z),
    ]
    .into_iter()
    .map(|(name, value)| EntityField {
        path: Vec::new(),
        name: name.to_owned(),
        field_type: String::new(),
        decoded_type: Some(value.type_name()),
        value: Some(value),
    })
    .collect::<Vec<_>>();

    assert_eq!(pawn_position(&fixture), Some([10.0, -12.0, 64.0]));
    assert_eq!(pawn_position(&fixture[..5]), None);
}

#[test]
#[ignore = "requires VIBE_CS_REAL_DEMO_DIR with the Cologne final Mirage demo"]
fn mirage_ragdoll_network_audit() {
    use source2_demo::prelude::*;
    use source2_demo::proto::{CDemoSendTables, CSvcMsgFlattenedSerializer};

    #[derive(Default)]
    struct Audit {
        classes: Option<Vec<String>>,
        serializers: Vec<String>,
        pawn_fields: Option<Vec<(String, String)>>,
        entity_updates: BTreeMap<String, usize>,
    }

    impl Observer for Audit {
        fn interests(&self) -> Interests {
            Interests::DEMO_MESSAGE
                | Interests::ENTITY_STATE
                | Interests::ENTITY_EVENTS
                | Interests::TICK_END
        }

        fn on_demo_command(
            &mut self,
            _context: &Context,
            command: EDemoCommands,
            message: &[u8],
        ) -> ObserverResult {
            if command == EDemoCommands::DemSendTables {
                let message = CDemoSendTables::decode(message)?;
                let mut data = message.data();
                let length = source2_demo::proto::Message::encoded_len(&message);
                let prefix = data.iter().position(|byte| byte & 128 == 0).unwrap() + 1;
                assert!(prefix < length);
                data = &data[prefix..];
                let flattened = CSvcMsgFlattenedSerializer::decode(data)?;
                self.serializers = flattened
                    .serializers
                    .iter()
                    .filter_map(|serializer| {
                        let name = &flattened.symbols
                            [usize::try_from(serializer.serializer_name_sym?).ok()?];
                        name.to_ascii_lowercase()
                            .contains("ragdoll")
                            .then(|| name.clone())
                    })
                    .collect();
            }
            Ok(())
        }

        fn on_entity(
            &mut self,
            context: &Context,
            event: EntityEvents,
            entity: &Entity,
        ) -> ObserverResult {
            let class = entity.class().name();
            if class.to_ascii_lowercase().contains("ragdoll") {
                *self.entity_updates.entry(class.to_owned()).or_default() += 1;
                if (47400..=47800).contains(&context.tick()) {
                    let fields: Vec<_> = entity
                        .fields()
                        .into_iter()
                        .map(|field| (field.name, field.field_type, field.value))
                        .collect();
                    println!(
                        "tick={} {class} {:?} handle={} {fields:?}",
                        context.tick(),
                        event,
                        entity.handle()
                    );
                }
            }
            if class == "CCSPlayerPawn" && self.pawn_fields.is_none() {
                self.pawn_fields = Some(
                    entity
                        .fields()
                        .into_iter()
                        .filter(|field| {
                            let name = field.name.to_ascii_lowercase();
                            ["ragdoll", "death", "velocity", "rotation"]
                                .iter()
                                .any(|key| name.contains(key))
                        })
                        .map(|field| (field.name, field.field_type))
                        .collect(),
                );
            }
            Ok(())
        }

        fn on_tick_end(&mut self, context: &Context) -> ObserverResult {
            if self.classes.is_none() && context.classes().get_by_name("CCSPlayerPawn").is_ok() {
                self.classes = Some(
                    context
                        .classes()
                        .iter()
                        .filter(|class| class.name().to_ascii_lowercase().contains("ragdoll"))
                        .map(|class| class.name().to_owned())
                        .collect(),
                );
            }
            Ok(())
        }
    }

    let directory = std::path::PathBuf::from(std::env::var_os("VIBE_CS_REAL_DEMO_DIR").unwrap());
    let bytes = std::fs::read(directory.join("furia-vs-falcons-m1-mirage.dem")).unwrap();
    let mut parser = Parser::new(&bytes).unwrap();
    let audit = parser.add_observer(Audit::default());
    parser.run_to_end().unwrap();
    let audit = audit.borrow();
    println!(
        "ragdoll sendtable classes={:?}, packet updates={:?}",
        audit.classes, audit.entity_updates
    );
    println!("ragdoll serializers={:?}", audit.serializers);
    println!("pawn fields={:?}", audit.pawn_fields);
    assert!(
        audit
            .classes
            .as_ref()
            .is_some_and(|classes| !classes.iter().any(|name| name == "CCSRagdoll"))
    );
    assert!(!audit.serializers.iter().any(|name| name == "CCSRagdoll"));
    assert!(audit.pawn_fields.is_some());
    assert!(audit.entity_updates.is_empty());
}

#[test]
#[ignore = "requires VIBE_CS_REAL_DEMO_DIR with the Cologne final Mirage demo"]
fn cooperative_mirage_embeds_recorded_crouch_and_active_weapon_paint() {
    use source2_demo::prelude::*;
    struct Capture(EntityReplayCapture);
    impl Observer for Capture {
        fn interests(&self) -> Interests {
            Interests::ENTITY_STATE | Interests::TICK_END
        }

        fn on_tick_end(&mut self, context: &Context) -> ObserverResult {
            self.0.capture_tick(context);
            Ok(())
        }
    }

    let directory = std::path::PathBuf::from(
        std::env::var_os("VIBE_CS_REAL_DEMO_DIR").expect("VIBE_CS_REAL_DEMO_DIR"),
    );
    let bytes = std::fs::read(directory.join("furia-vs-falcons-m1-mirage.dem"))
        .expect("read Cologne Mirage demo");
    let mut parser = Parser::new(&bytes).expect("read Mirage demo");
    let observer = parser.add_observer(Capture(EntityReplayCapture::new(
        EntityReplayLimits::default(),
    )));
    parser.run_to_tick(8_000).expect("parse bounded section");
    let (frames, unavailable) = std::mem::take(&mut observer.borrow_mut().0).into_parts();
    assert!(unavailable.is_none(), "{unavailable:?}");

    let mut round = round();
    round.start_tick = 0;
    round.end_tick = 8_000;
    attach_entity_replay(
        std::slice::from_mut(&mut round),
        &frames,
        unavailable.as_deref(),
    );
    let frames = embedded_entity_replay(&round.events).expect("decode persisted frames");
    let mut live = 0;
    let mut crouched = 0;
    let mut painted = 0;
    let mut kits = BTreeSet::new();
    for player in frames
        .iter()
        .flat_map(|frame| &frame.players)
        .filter(|entry| entry.alive)
    {
        live += 1;
        crouched += usize::from(player.duck > 0.0);
        if let Some(paint) = player.weapon_paint {
            assert!(paint.kit > 0);
            let active = player
                .inventory
                .as_ref()
                .and_then(|inventory| inventory.weapons.iter().find(|item| item.active))
                .expect("painted snapshot has its active weapon");
            assert_eq!(player.weapon_item, Some(active.item));
            assert_eq!(active.paint(), Some(paint));
            painted += 1;
            kits.insert(paint.kit);
        }
    }
    println!(
        "{} frames, {live} living snapshots, {crouched} crouched, {painted} painted active weapons over {} kits",
        frames.len(),
        kits.len()
    );
    assert!(crouched > 0, "the embedded replay lost the duck amount");
    assert!(painted > 0, "the embedded replay lost active weapon paint");
}

#[test]
fn embedded_replay_accepts_only_the_current_exact_shape() {
    let mut rounds = vec![round()];
    attach_entity_replay(&mut rounds, &[frame(120)], None);
    let detail = &rounds[0].events[0].detail;
    let current = detail
        .get("_entity_replay")
        .expect("current embedded replay detail");
    assert!(current.get("version").is_none());
    let mut invalid = current.clone();
    invalid["unexpected"] = serde_json::json!(true);
    assert!(serde_json::from_value::<ReplayEnvelope>(invalid).is_err());
}

#[test]
fn embedded_frames_round_trip_only_inside_round_bounds() {
    let mut rounds = vec![round()];
    attach_entity_replay(&mut rounds, &[frame(99), frame(120), frame(201)], None);
    let frames = embedded_entity_replay(&rounds[0].events).unwrap();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].tick, 120);
    assert_eq!(frames[0].players[0].weapon, "CWeaponAK47");
}

#[test]
fn unavailable_reason_is_persisted_without_frames() {
    let mut rounds = vec![round()];
    attach_entity_replay(&mut rounds, &[], Some("pawn position unavailable"));
    assert_eq!(
        entity_replay_unavailable_reason(&rounds[0].events).as_deref(),
        Some("pawn position unavailable")
    );
}
