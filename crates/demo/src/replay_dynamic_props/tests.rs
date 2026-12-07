use super::*;
use demoparser::second_pass::game_events::EventField;

fn event(
    name: &str,
    tick: i32,
    fields: impl IntoIterator<Item = (&'static str, Variant)>,
) -> GameEvent {
    GameEvent {
        name: name.to_owned(),
        tick,
        fields: fields
            .into_iter()
            .map(|(name, value)| EventField {
                name: name.to_owned(),
                data: Some(value),
            })
            .collect(),
    }
}

fn packet(
    tick: i32,
    operation: &str,
    [slot, serial]: [u32; 2],
    class: &str,
    yaw: f32,
) -> GameEvent {
    event(
        "replay_map_prop",
        tick,
        [
            ("class", Variant::String(class.to_owned())),
            ("operation", Variant::String(operation.to_owned())),
            ("entity_id", Variant::U32(slot)),
            ("serial", Variant::U32(serial)),
            ("m_vecOrigin", Variant::VecXYZ([10.0, 20.0, -30.0])),
            ("m_angRotation", Variant::VecXYZ([0.0, yaw, 0.0])),
        ],
    )
}

fn state_ticks(prop: &ReplayDynamicProp) -> Vec<(u32, bool)> {
    prop.states
        .iter()
        .map(|state| (state.tick, state.intact))
        .collect()
}

#[test]
fn breakable_rejoins_a_new_slot_and_serial_and_seeds_a_selected_range() {
    let class = "CBreakable";
    let packets = [
        packet(1, "created", [19, 2], class, 30.0),
        packet(10, "deleted", [19, 2], class, 30.0),
        packet(20, "created", [21, 7], class, 30.0),
        packet(20, "deleted", [19, 2], class, 30.0),
        packet(21, "updated", [21, 7], class, 30.0),
    ];
    let props = collect(&packets, [12, 30]).unwrap();
    assert_eq!(props.len(), 1);
    assert_eq!(props[0].id, (2 << 14) | 0x13);
    assert_eq!(state_ticks(&props[0]), [(12, false), (20, true)]);
}

#[test]
fn generic_dynamic_prop_deletion_requires_a_kill_on_the_same_slot_and_tick() {
    let class = "CDynamicProp";
    let mut packets = vec![
        packet(1, "created", [19, 2], class, 30.0),
        packet(10, "deleted", [19, 2], class, 30.0),
    ];
    packets.push(event(
        "entity_killed",
        10,
        [("entindex_killed", Variant::U32(20))],
    ));
    assert_eq!(
        collect(&packets, [1, 12]).unwrap(),
        [] as [ReplayDynamicProp; 0]
    );
    packets.push(event(
        "entity_killed",
        10,
        [("entindex_killed", Variant::U32(19))],
    ));
    let props = collect(&packets, [1, 12]).unwrap();
    assert_eq!(
        props[0]
            .states
            .last()
            .map(|state| (state.tick, state.intact)),
        Some((10, false))
    );
}

#[test]
fn dynamic_prop_health_transition_records_the_break_and_reset_without_deletion() {
    let health = |tick, op, value| {
        let mut event = packet(tick, op, [8, 1], "CDynamicProp", 30.0);
        event.fields.push(EventField {
            name: "m_iHealth".to_owned(),
            data: Some(Variant::I32(value)),
        });
        event
    };
    let packets = [
        health(5, "created", 20),
        health(10, "updated", 10),
        health(12, "updated", 0),
        event("round_start", 18, []),
        health(18, "updated", 20),
    ];
    let props = collect(&packets, [11, 18]).unwrap();
    assert_eq!(props.len(), 1);
    assert_eq!(
        state_ticks(&props[0]),
        [(11, true), (12, false), (18, true)]
    );
}

#[test]
fn linked_brush_uses_its_own_packet_removal_and_round_reset() {
    let glass = |tick, op| packet(tick, op, [8, 1], "CBreakable", 30.0);
    let tint = |tick, op, serial| {
        let mut event = packet(tick, op, [9, serial], "CFuncBrush", 30.0);
        let origin = event
            .fields
            .iter_mut()
            .find(|field| field.name == "m_vecOrigin")
            .unwrap();
        origin.data = Some(Variant::VecXYZ([11.0, 20.0, -30.0]));
        event.fields.push(EventField {
            name: "name".to_owned(),
            data: Some(Variant::String("[PR#]21604_Window_additive".to_owned())),
        });
        event
    };
    let packets = [
        glass(5, "created"),
        tint(5, "created", 2),
        event("round_start", 8, []),
        glass(12, "deleted"),
        tint(13, "deleted", 2),
        event("round_start", 20, []),
        tint(20, "created", 3),
        tint(20, "deleted", 2),
        glass(20, "created"),
    ];
    let props = collect(&packets, [8, 19]).unwrap();
    assert_eq!(props.len(), 2);
    assert_eq!(state_ticks(&props[0]), [(8, true), (12, false)]);
    assert_eq!(state_ticks(&props[1]), [(8, true), (13, false)]);
    let props = collect(&packets, [15, 20]).unwrap();
    assert_eq!(state_ticks(&props[0]), [(15, false), (20, true)]);
    assert_eq!(state_ticks(&props[1]), [(15, false), (20, true)]);
    let props = collect(&packets, [20, 22]).unwrap();
    assert_eq!(state_ticks(&props[0]), [(20, true)]);
    assert_eq!(state_ticks(&props[1]), [(20, true)]);
}

#[test]
fn door_swing_keeps_continuous_packet_angles_and_steps_a_round_reset() {
    let class = "CPropDoorRotating";
    let packets = [
        packet(1, "created", [21, 7], class, 170.0),
        packet(10, "updated", [21, 7], class, 179.0),
        packet(12, "updated", [21, 7], class, -179.0),
        event("round_start", 13, []),
        packet(14, "updated", [21, 7], class, 170.0),
    ];
    let props = collect(&packets, [11, 14]).unwrap();
    assert!(vibe_cs_domain::valid_replay_dynamic_props(&props, 11, 14));
    let states = &props[0].states;
    assert_eq!(
        states
            .iter()
            .map(|state| (state.tick, state.angles[1], state.interpolate))
            .collect::<Vec<_>>(),
        [(11, -180.0, false), (12, -179.0, true), (14, 170.0, false),]
    );
}

#[test]
fn door_swing_keeps_a_stationary_anchor_and_clips_both_edges_across_yaw_wrap() {
    let door = |tick, op, yaw| packet(tick, op, [21, 7], "CPropDoorRotating", yaw);
    let packets = [
        door(1, "created", 174.0),
        door(10, "updated", 174.0),
        door(12, "updated", 178.0),
        door(14, "updated", -178.0),
        door(16, "updated", -174.0),
        door(18, "updated", 174.0),
        event("round_start", 20, []),
        door(20, "updated", 170.0),
    ];
    let poses = |start, end| {
        let props = collect(&packets, [start, end]).unwrap();
        assert!(vibe_cs_domain::valid_replay_dynamic_props(
            &props, start, end
        ));
        props[0]
            .states
            .iter()
            .map(|state| (state.tick, state.angles[1], state.interpolate))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        poses(11, 15),
        [
            (11, 176.0, false),
            (12, 178.0, true),
            (14, -178.0, true),
            (15, -176.0, true)
        ]
    );
    assert_eq!(poses(13, 13), [(13, -180.0, false)]);
    assert_eq!(poses(17, 17), [(17, -180.0, false)]);
    assert_eq!(poses(19, 21), [(19, 174.0, false), (20, 170.0, false)]);
}
