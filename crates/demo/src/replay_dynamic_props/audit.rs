use std::collections::{BTreeMap, BTreeSet};

use source2_demo::prelude::*;
use source2_demo::proto::{CDemoSendTables, CSvcMsgFlattenedSerializer};

fn relevant(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [
        "break",
        "door",
        "glass",
        "shatter",
        "funcbrush",
        "dynamicprop",
        "physicsprop",
    ]
    .iter()
    .any(|word| name.contains(word))
}

#[derive(Default)]
struct Audit {
    serializers: Vec<String>,
    classes: Vec<String>,
    updates: BTreeMap<(String, String), usize>,
    observations: BTreeMap<(String, u32), String>,
    logged: BTreeMap<String, usize>,
    game_events: BTreeMap<String, usize>,
    svc_messages: BTreeSet<String>,
    user_messages: BTreeSet<String>,
    round: Option<u64>,
}

impl Observer for Audit {
    fn interests(&self) -> Interests {
        Interests::DEMO_MESSAGE
            | Interests::ENTITY_STATE
            | Interests::ENTITY_EVENTS
            | Interests::TICK_END
            | Interests::BASE_GAME_EVENT
            | Interests::SVC_MESSAGE
            | Interests::BASE_USER_MESSAGE
            | Interests::CS2_USER_MESSAGE
            | Interests::STRING_TABLE_STATE
    }

    fn on_demo_command(
        &mut self,
        _: &Context,
        command: EDemoCommands,
        message: &[u8],
    ) -> ObserverResult {
        if command == EDemoCommands::DemSendTables {
            let message = CDemoSendTables::decode(message)?;
            let data = message.data();
            let prefix = data.iter().position(|byte| byte & 128 == 0).unwrap() + 1;
            let flattened = CSvcMsgFlattenedSerializer::decode(&data[prefix..])?;
            for field in &flattened.fields {
                let symbol = |index: i32| &flattened.symbols[usize::try_from(index).unwrap()];
                let name = symbol(field.var_name_sym());
                if [
                    "m_angRotation",
                    "m_eDoorState",
                    "m_bLocked",
                    "m_nameStringableIndex",
                    "m_iHealth",
                    "m_lifeState",
                    "m_flRotation",
                ]
                .contains(&name.as_str())
                {
                    println!(
                        "serializer field {name} encoder={:?} bits={:?}",
                        field.var_encoder_sym.map(symbol),
                        field.bit_count
                    );
                }
            }
            self.serializers = flattened
                .serializers
                .iter()
                .filter_map(|serializer| {
                    let name = &flattened.symbols
                        [usize::try_from(serializer.serializer_name_sym?).ok()?];
                    relevant(name).then(|| name.clone())
                })
                .collect();
        }
        Ok(())
    }

    fn on_tick_end(&mut self, context: &Context) -> ObserverResult {
        if self.classes.is_empty() {
            self.classes = context
                .classes()
                .iter()
                .map(|class| class.name().to_owned())
                .collect();
        }
        Ok(())
    }

    fn on_svc_message(&mut self, _: &Context, ty: SvcMessages, _: &[u8]) -> ObserverResult {
        self.svc_messages.insert(format!("{ty:?}"));
        Ok(())
    }

    fn on_game_event(&mut self, context: &Context, event: &GameEvent) -> ObserverResult {
        *self.game_events.entry(event.name().to_owned()).or_default() += 1;
        if relevant(event.name())
            || ["round_start", "cs_pre_restart", "entity_killed"].contains(&event.name())
        {
            println!(
                "event {} {} {:?}",
                context.tick(),
                event.name(),
                event.iter().collect::<Vec<_>>()
            );
        }
        Ok(())
    }

    fn on_base_user_message(
        &mut self,
        _: &Context,
        ty: EBaseUserMessages,
        _: &[u8],
    ) -> ObserverResult {
        self.user_messages.insert(format!("{ty:?}"));
        Ok(())
    }

    fn on_cs2_user_message(
        &mut self,
        _: &Context,
        ty: ECstrike15UserMessages,
        _: &[u8],
    ) -> ObserverResult {
        self.user_messages.insert(format!("{ty:?}"));
        Ok(())
    }

    fn on_entity(
        &mut self,
        context: &Context,
        event: EntityEvents,
        entity: &Entity,
    ) -> ObserverResult {
        let class = entity.class().name();
        if class == "CCSGameRulesProxy" {
            let round = entity
                .get_property("m_pGameRules.m_iRoundStartRoundNumber")
                .ok()
                .and_then(crate::entity_replay::unsigned);
            if self.round != round {
                println!("rules {} round={round:?}", context.tick());
                self.round = round;
            }
        }
        if relevant(class) {
            *self
                .updates
                .entry((class.to_owned(), format!("{event:?}")))
                .or_default() += 1;
            let fields = entity
                .fields()
                .into_iter()
                .filter(|field| {
                    [
                        "Origin",
                        "cell",
                        "m_vecX",
                        "m_vecY",
                        "m_vecZ",
                        "Health",
                        "lifeState",
                        "Rotation",
                        "Model",
                        "nameStringable",
                        "DoorState",
                        "Locked",
                        "parent",
                        "Solid",
                        "Effects",
                    ]
                    .iter()
                    .any(|word| field.name.contains(word))
                })
                .map(|field| (field.name, field.value))
                .collect::<Vec<_>>();
            let observation = format!("{fields:?}");
            let key = (class.to_owned(), entity.handle());
            let previous = self.observations.insert(key, observation.clone());
            if event != EntityEvents::Updated || previous.as_deref() != Some(&observation) {
                let logged = self.logged.entry(class.to_owned()).or_default();
                if *logged < 4
                    || class == "CBreakable"
                    || observation.contains("11762971398363849642")
                {
                    println!(
                        "entity {} {class} {event:?} index={} handle={} {observation}",
                        context.tick(),
                        entity.index(),
                        entity.handle()
                    );
                    *logged += 1;
                }
            }
        }
        Ok(())
    }
}

#[test]
#[ignore = "requires a local CS2 demo"]
fn real_dynamic_prop_audit() {
    let bytes = std::fs::read(std::env::var_os("VIBE_DYNAMIC_PROP_DEMO").unwrap()).unwrap();
    let mut parser = Parser::new(&bytes).unwrap();
    let audit = parser.add_observer(Audit::default());
    parser.run_to_end().unwrap();
    let audit = audit.borrow();
    println!(
        "serializers={:?}\nclasses={:?}\nupdates={:?}\ngame events={:?}\nsvc={:?}",
        audit.serializers, audit.classes, audit.updates, audit.game_events, audit.svc_messages
    );
    println!(
        "user messages={:?}; string tables={:?}",
        audit.user_messages,
        parser
            .context()
            .string_tables()
            .iter()
            .map(source2_demo::StringTable::name)
            .collect::<Vec<_>>()
    );
}

#[test]
#[ignore = "requires VIBE_DYNAMIC_PROP_DEMO pointing to the Cologne final Mirage demo"]
#[expect(
    clippy::float_cmp,
    reason = "the fixture identifies props by their exact packet coordinates"
)]
fn mirage_dynamic_prop_replay_preserves_native_break_and_reset_ticks() {
    use crate::{ParseCancellation, replay_snapshots::read_player_snapshots};
    use vibe_cs_domain::{ReplayDynamicPropKind, valid_replay_dynamic_props};

    let bytes = std::fs::read(std::env::var_os("VIBE_DYNAMIC_PROP_DEMO").unwrap()).unwrap();
    let snapshots = read_player_snapshots(
        &bytes,
        &[1500, 1710, 4361, 39002, 41011],
        &[],
        &ParseCancellation::default(),
        1_000,
        64.0,
    )
    .unwrap();
    let props = snapshots.dynamic_props;
    assert!(valid_replay_dynamic_props(&props, 1500, 41011), "{props:?}");
    assert_eq!(props.len(), 4);
    for (origin, broken, reset, yaw) in [
        ([-1919.0, -269.84375, -72.0], 1710, 4361, -11.5),
        ([-1336.0, -974.0, -132.0], 1590, 4361, -90.0),
        ([-1172.0, -432.0, -24.0], 6135, 9781, -180.0),
        ([-863.03125, -2508.1875, -88.5], 39002, 41011, -170.5),
    ] {
        let prop = props
            .iter()
            .find(|prop| prop.spawn_origin == origin)
            .unwrap_or_else(|| panic!("spawn {origin:?} missing: {props:?}"));
        assert_eq!(prop.kind, ReplayDynamicPropKind::Breakable);
        assert!(
            (prop.spawn_angles[1] - yaw).abs() < 0.001,
            "{:?}",
            prop.spawn_angles
        );
        assert!(
            prop.states
                .iter()
                .any(|state| state.tick == broken && !state.intact),
            "{prop:?}"
        );
        assert!(
            prop.states
                .iter()
                .any(|state| state.tick == reset && state.intact),
            "{prop:?}"
        );
        println!(
            "origin={:?} yaw={} break={broken} reset={reset}",
            prop.spawn_origin, prop.spawn_angles[1]
        );
    }
}

#[test]
#[ignore = "requires VIBE_DYNAMIC_PROP_DEMO pointing to the Cologne final Mirage demo"]
#[expect(
    clippy::float_cmp,
    reason = "the fixture identifies props by their exact packet coordinates"
)]
fn mirage_round_one_snapshot_props_preserve_exact_shatter_ticks() {
    const ROUND: [u64; 2] = [1, 4041];
    let bytes = std::fs::read(std::env::var_os("VIBE_DYNAMIC_PROP_DEMO").unwrap()).unwrap();
    let snapshots = crate::replay_snapshots::read_player_snapshots(
        &bytes,
        &ROUND,
        &[],
        &crate::ParseCancellation::default(),
        100,
        64.0,
    )
    .unwrap();
    let props = &snapshots.dynamic_props;
    assert!(vibe_cs_domain::valid_replay_dynamic_props(
        props, ROUND[0], ROUND[1]
    ));
    assert_eq!(
        props
            .iter()
            .flat_map(|prop| &prop.states)
            .filter(|state| !state.intact)
            .count(),
        2
    );
    for (origin, shatter_tick) in [
        ([-1336.0, -974.0, -132.0], 1590),
        ([-1919.0, -269.84375, -72.0], 1710),
    ] {
        let prop = props
            .iter()
            .find(|prop| prop.spawn_origin == origin)
            .unwrap();
        assert_eq!(prop.kind, vibe_cs_domain::ReplayDynamicPropKind::Breakable);
        assert_eq!(
            prop.states
                .iter()
                .map(|state| (state.tick, state.intact))
                .collect::<Vec<_>>(),
            [
                (u32::try_from(ROUND[0]).unwrap(), true),
                (shatter_tick, false)
            ],
            "{prop:?}"
        );
    }
}
