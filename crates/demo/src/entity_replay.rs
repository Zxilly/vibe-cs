use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use source2_demo::prelude::{Context, Entity, EntityField, FieldValue};
use vibe_cs_domain::{
    ReplayFrame, ReplayInputState, ReplayInventory, ReplayInventoryItem, ReplayMotion,
    ReplayPlayer, ReplaySide, RoundSummary, TimelineEvent,
};

const CELL_WIDTH: f64 = 512.0;
// The packed skeleton origin uses even cell indices in current CS2 demos:
// e.g. 30 * 512 - 16384 + 856.03125 = -167.96875 in Mirage.
const MAX_CELL_OFFSET: f64 = 1024.0;
const MAX_COORDINATE: f64 = 16_384.0;
const REPLAY_DETAIL_KEY: &str = "_entity_replay";
const REPLAY_UNAVAILABLE_DETAIL_KEY: &str = "_entity_replay_unavailable";
const MAX_DECODED_FRAMES: usize = vibe_cs_domain::REPLAY_MAX_FRAMES;
const MAX_DECODED_PLAYERS_PER_FRAME: usize = 64;

/// Bounds entity-state sampling independently from the game-event limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntityReplayLimits {
    /// Minimum number of demo ticks between retained entity frames.
    pub sample_every_ticks: u32,
    /// Maximum retained entity frames for one analysis.
    pub maximum_frames: usize,
    /// Maximum fully linked players accepted in one frame.
    pub maximum_players_per_frame: usize,
}

impl Default for EntityReplayLimits {
    fn default() -> Self {
        Self {
            sample_every_ticks: 16,
            maximum_frames: vibe_cs_domain::REPLAY_MAX_FRAMES,
            maximum_players_per_frame: 24,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct EntityReplayCapture {
    limits: EntityReplayLimits,
    last_sample_tick: Option<u32>,
    frames: Vec<ReplayFrame>,
    unavailable_reason: Option<String>,
    saw_steam_controller: bool,
    saw_exact_pawn_link: bool,
    saw_position: bool,
}

impl EntityReplayCapture {
    pub(crate) fn new(limits: EntityReplayLimits) -> Self {
        let unavailable_reason = (limits.sample_every_ticks == 0
            || limits.maximum_frames == 0
            || limits.maximum_players_per_frame == 0)
            .then(|| "entity replay sampling is disabled by its configured limits".to_owned());
        Self {
            limits,
            unavailable_reason,
            ..Self::default()
        }
    }

    pub(crate) fn capture_tick(&mut self, context: &Context) {
        if self.unavailable_reason.is_some() {
            return;
        }
        let tick = context.tick();
        if self
            .last_sample_tick
            .is_some_and(|previous| tick.saturating_sub(previous) < self.limits.sample_every_ticks)
        {
            return;
        }
        self.last_sample_tick = Some(tick);
        if self.frames.len() >= self.limits.maximum_frames {
            self.frames.clear();
            self.unavailable_reason = Some(format!(
                "entity replay exceeded the configured {} frame limit",
                self.limits.maximum_frames
            ));
            return;
        }

        let mut players = BTreeMap::new();
        for controller in context
            .entities()
            .iter()
            .filter(|entity| entity.class().name() == "CCSPlayerController")
        {
            let Some(player) = snapshot_player(context, controller, self) else {
                continue;
            };
            if players.insert(player.id.clone(), player).is_some() {
                self.frames.clear();
                self.unavailable_reason =
                    Some("multiple controllers resolved to the same Steam identity".to_owned());
                return;
            }
            if players.len() > self.limits.maximum_players_per_frame {
                self.frames.clear();
                self.unavailable_reason = Some(format!(
                    "entity replay exceeded the configured {} players-per-frame limit",
                    self.limits.maximum_players_per_frame
                ));
                return;
            }
        }
        if !players.is_empty() {
            self.frames.push(ReplayFrame {
                weapon_fires: Vec::new(),
                tick: u64::from(tick),
                players: players.into_values().collect(),
                projectiles: Vec::new(),
                bomb: None,
            });
        }
    }

    pub(crate) fn into_parts(self) -> (Vec<ReplayFrame>, Option<String>) {
        if let Some(reason) = self.unavailable_reason {
            return (Vec::new(), Some(reason));
        }
        if !self.frames.is_empty() {
            return (self.frames, None);
        }
        let reason = if !self.saw_steam_controller {
            "no CCSPlayerController with a non-zero Steam identity was decoded"
        } else if !self.saw_exact_pawn_link {
            "no controller resolved to an exact-serial CCSPlayerPawn handle"
        } else if !self.saw_position {
            "linked pawns did not expose a complete finite world position"
        } else {
            "linked pawns did not expose complete yaw, health, armor, life-state, and weapon state"
        };
        (Vec::new(), Some(reason.to_owned()))
    }
}

fn snapshot_player(
    context: &Context,
    controller: &Entity,
    capture: &mut EntityReplayCapture,
) -> Option<ReplayPlayer> {
    let controller_fields = controller.fields();
    let steam_id = unsigned(field(&controller_fields, &["m_steamID"], &[".m_steamID"])?)?;
    if steam_id == 0 {
        return None;
    }
    capture.saw_steam_controller = true;

    let pawn_handle = unsigned(field(
        &controller_fields,
        &["m_hPlayerPawn"],
        &[".m_hPlayerPawn"],
    )?)
    .and_then(|value| u32::try_from(value).ok())?;
    let pawn = exact_handle(context, pawn_handle)?;
    if pawn.class().name() != "CCSPlayerPawn" {
        return None;
    }
    capture.saw_exact_pawn_link = true;

    let pawn_fields = pawn.fields();
    if let Some(backlink) = field(&pawn_fields, &["m_hController"], &[".m_hController"])
        .and_then(unsigned)
        .and_then(|value| u32::try_from(value).ok())
        && backlink != controller.handle()
    {
        return None;
    }

    let position = pawn_position(&pawn_fields)?;
    capture.saw_position = true;
    let angles = vector3(field(
        &pawn_fields,
        &["m_angEyeAngles"],
        &[".m_angEyeAngles"],
    )?)?;
    let yaw = f64::from(angles[1]);
    let pitch = f64::from(angles[0]);
    if !yaw.is_finite() || !pitch.is_finite() {
        return None;
    }
    let health = bounded_u32(field(&pawn_fields, &["m_iHealth"], &[".m_iHealth"])?, 200)?;
    let armor = bounded_u32(
        field(
            &pawn_fields,
            &["m_ArmorValue", "m_iArmor"],
            &[".m_ArmorValue", ".m_iArmor"],
        )?,
        200,
    )?;
    let life_state = unsigned(field(&pawn_fields, &["m_lifeState"], &[".m_lifeState"])?)?;
    let alive = life_state == 0 && health > 0;
    if let Some(controller_alive) = field(
        &controller_fields,
        &["m_bPawnIsAlive"],
        &[".m_bPawnIsAlive"],
    )
    .and_then(boolean)
        && controller_alive != alive
    {
        return None;
    }

    let weapon_handle = field(
        &pawn_fields,
        &[
            "CCSPlayer_WeaponServices.m_hActiveWeapon",
            "m_hActiveWeapon",
        ],
        &[".m_hActiveWeapon"],
    )
    .and_then(unsigned)
    .and_then(|value| u32::try_from(value).ok());
    let weapon_entity = weapon_handle.and_then(|handle| exact_handle(context, handle));
    let weapon = weapon_entity.map(|entity| entity.class().name().to_owned());
    let weapon_fields = weapon_entity.map(Entity::fields);
    if alive && weapon.is_none() {
        return None;
    }

    let controller_team = field(&controller_fields, &["m_iTeamNum"], &[".m_iTeamNum"])
        .and_then(unsigned)
        .and_then(team_side);
    let pawn_team = field(&pawn_fields, &["m_iTeamNum"], &[".m_iTeamNum"])
        .and_then(unsigned)
        .and_then(team_side);
    let side = match (controller_team, pawn_team) {
        (Some(controller), Some(pawn)) if controller != pawn => return None,
        (Some(side), _) | (_, Some(side)) => side,
        (None, None) => return None,
    };
    let id = steam_id.to_string();
    let name = field(
        &controller_fields,
        &["m_iszPlayerName"],
        &[".m_iszPlayerName"],
    )
    .and_then(string)
    .map(str::trim)
    .filter(|value| !value.is_empty())
    .unwrap_or(&id)
    .to_owned();

    let character = field(
        &controller_fields,
        &["m_nPawnCharacterDefIndex"],
        &[".m_nPawnCharacterDefIndex"],
    )
    .and_then(unsigned)
    .filter(|character| !matches!(character, 0 | 65_535))
    .and_then(|character| u16::try_from(character).ok());
    #[allow(
        clippy::cast_possible_truncation,
        reason = "the duck amount is a networked f32 bounded to 0..=1"
    )]
    let duck = field(
        &pawn_fields,
        &["m_pMovementServices.m_flDuckAmount"],
        &[".m_flDuckAmount"],
    )
    .and_then(float)
    .filter(|duck| (0.0..=1.0).contains(duck))
    .map_or(0.0, |duck| duck as f32);
    let weapon_item = weapon_fields
        .as_deref()
        .and_then(|fields| field(fields, &[], &[".m_iItemDefinitionIndex"]))
        .and_then(unsigned)
        .and_then(|item| u16::try_from(item).ok());
    let equipment = ReplayInventory {
        weapons: weapon_fields
            .as_deref()
            .and_then(|fields| {
                equipment_item(fields, "m_AttributeManager.m_Item", weapon_item?, true)
            })
            .into_iter()
            .collect(),
        glove: field(&pawn_fields, &["m_EconGloves.m_iItemDefinitionIndex"], &[])
            .and_then(unsigned)
            .and_then(|item| u16::try_from(item).ok())
            .and_then(|item| equipment_item(&pawn_fields, "m_EconGloves", item, false)),
        mesh_group_mask: field(&pawn_fields, &[], &[".m_MeshGroupMask"])
            .and_then(unsigned)
            .map(|mask| format!("{mask:x}")),
    };
    let weapon_paint = equipment
        .weapons
        .first()
        .and_then(ReplayInventoryItem::paint);
    let flags = field(&pawn_fields, &["m_fFlags"], &[".m_fFlags"]).and_then(unsigned);
    let motion = ReplayMotion {
        reloading: weapon_fields
            .as_deref()
            .and_then(|fields| field(fields, &["m_bInReload"], &[]))
            .and_then(boolean),
        airborne: flags.map(|flags| flags & 1 == 0),
        planting: weapon_fields
            .as_deref()
            .and_then(|fields| field(fields, &["m_bStartedArming"], &[]))
            .and_then(boolean)
            .unwrap_or(false),
        defusing: field(&pawn_fields, &["m_bIsDefusing"], &[])
            .and_then(boolean)
            .unwrap_or(false),
        active_weapon_entity: weapon_entity.and(weapon_handle),
        pawn_entity: Some(pawn_handle),
        ..ReplayMotion::default()
    };

    Some(ReplayPlayer {
        id,
        name,
        team: side.as_str().to_owned(),
        position,
        yaw,
        pitch,
        health,
        armor,
        alive,
        weapon: weapon.unwrap_or_default(),
        input: pawn_input(&pawn_fields, weapon_fields.as_deref()),
        side: Some(side),
        character,
        duck,
        weapon_item,
        weapon_paint,
        motion: Some(motion),
        inventory: Some(equipment.into()),
    })
}

fn equipment_item(
    fields: &[EntityField<'_>],
    prefix: &str,
    item: u16,
    active: bool,
) -> Option<ReplayInventoryItem> {
    if item == 0 || item == u16::MAX {
        return None;
    }
    let attribute_prefix = format!("{prefix}.m_NetworkedDynamicAttributes.m_Attributes.");
    let mut slots = BTreeMap::<u32, (Option<u32>, Option<u32>)>::new();
    for entry in fields {
        let Some((slot, name)) = entry
            .name
            .strip_prefix(&attribute_prefix)
            .and_then(|suffix| suffix.split_once('.'))
        else {
            continue;
        };
        let Ok(slot) = slot.parse::<u32>() else {
            continue;
        };
        if slot >= 64 {
            continue;
        }
        let Some(value) = entry.value else {
            continue;
        };
        let pair = slots.entry(slot).or_default();
        match (name, value) {
            ("m_iAttributeDefinitionIndex", value) => {
                pair.0 = unsigned(value).and_then(|value| u32::try_from(value).ok());
            }
            ("m_iRawValue32", FieldValue::Float(value)) => pair.1 = Some(value.to_bits()),
            ("m_iRawValue32", value) => {
                pair.1 = unsigned(value).and_then(|value| u32::try_from(value).ok());
            }
            _ => {}
        }
    }
    let attributes = slots
        .into_values()
        .filter_map(|(id, raw)| Some([id?, raw?]))
        .collect();
    let name = field(fields, &[&format!("{prefix}.m_szCustomName")], &[])
        .and_then(string)
        .filter(|name| !name.is_empty() && name.len() <= 128)
        .map(str::to_owned);
    Some(ReplayInventoryItem {
        item,
        active,
        attributes,
        name,
    })
}

fn pawn_input(
    pawn_fields: &[EntityField<'_>],
    weapon_fields: Option<&[EntityField<'_>]>,
) -> Option<ReplayInputState> {
    let mask = field(
        pawn_fields,
        &[
            "CCSPlayerPawn.CCSPlayer_MovementServices.m_nButtonDownMaskPrev",
            "CCSPlayer_MovementServices.m_nButtonDownMaskPrev",
            "m_nButtonDownMaskPrev",
        ],
        &[".m_nButtonDownMaskPrev"],
    )
    .and_then(unsigned)?;
    let mut input = crate::replay_snapshots::input_from_mask(mask);
    let crouch = field(
        pawn_fields,
        &[
            "CCSPlayerPawn.CCSPlayer_MovementServices.m_bDesiresDuck",
            "CCSPlayer_MovementServices.m_bDesiresDuck",
            "m_bDesiresDuck",
            "m_bDucking",
        ],
        &[".m_bDesiresDuck", ".m_bDucking"],
    )
    .and_then(boolean)
    .unwrap_or(input.crouch);
    let walk = field(pawn_fields, &["m_bIsWalking"], &[".m_bIsWalking"])
        .and_then(boolean)
        .unwrap_or(input.walk);
    let reload = weapon_fields
        .and_then(|fields| field(fields, &["m_bInReload"], &[".m_bInReload"]))
        .and_then(boolean)
        .unwrap_or(input.reload);
    input.crouch = crouch;
    input.walk = walk;
    input.reload = reload;
    Some(input)
}

pub(crate) fn exact_handle(context: &Context, handle: u32) -> Option<&Entity> {
    if handle == 0 || handle == u32::MAX {
        return None;
    }
    let entity = context.entities().get_by_handle(handle as usize).ok()?;
    (entity.handle() == handle).then_some(entity)
}

pub(crate) fn pawn_position(fields: &[EntityField<'_>]) -> Option<[f64; 3]> {
    if let Some(position) = field(
        fields,
        &["m_vecAbsOrigin", "m_vecOrigin"],
        &[".m_vecAbsOrigin", ".m_vecOrigin"],
    )
    .and_then(vector3)
    {
        let position = position.map(f64::from);
        if position.iter().all(|value| value.is_finite()) {
            return Some(position);
        }
    }

    let cells = [
        body_axis(fields, "m_cellX").and_then(unsigned)?,
        body_axis(fields, "m_cellY").and_then(unsigned)?,
        body_axis(fields, "m_cellZ").and_then(unsigned)?,
    ];
    let offsets = [
        body_axis(fields, "m_vecX").and_then(float)?,
        body_axis(fields, "m_vecY").and_then(float)?,
        body_axis(fields, "m_vecZ").and_then(float)?,
    ];
    reconstruct_cell_position(cells, offsets)
}

pub(crate) fn reconstruct_cell_position(cells: [u64; 3], offsets: [f64; 3]) -> Option<[f64; 3]> {
    let mut position = [0.0; 3];
    for index in 0..3 {
        if cells[index] > 63
            || !offsets[index].is_finite()
            || !(0.0..=MAX_CELL_OFFSET).contains(&offsets[index])
        {
            return None;
        }
        let cell = u32::try_from(cells[index]).expect("validated cell fits in u32");
        position[index] = f64::from(cell) * CELL_WIDTH - MAX_COORDINATE + offsets[index];
        if !(-MAX_COORDINATE..=MAX_COORDINATE).contains(&position[index]) {
            return None;
        }
    }
    Some(position)
}

fn body_axis<'a>(fields: &'a [EntityField<'a>], leaf: &str) -> Option<&'a FieldValue> {
    let exact = [
        format!("CBodyComponentBaseAnimGraph.{leaf}"),
        format!("CBodyComponent.{leaf}"),
        leaf.to_owned(),
    ];
    let exact = exact.iter().map(String::as_str).collect::<Vec<_>>();
    if let Some(value) = field(fields, &exact, &[]) {
        return Some(value);
    }
    unique_field(fields, |name| {
        name.ends_with(&format!(".{leaf}")) && name.contains("BodyComponent")
    })
}

fn field<'a>(
    fields: &'a [EntityField<'a>],
    exact: &[&str],
    suffixes: &[&str],
) -> Option<&'a FieldValue> {
    for name in exact {
        if let Some(value) = unique_field(fields, |candidate| candidate == *name) {
            return Some(value);
        }
    }
    unique_field(fields, |name| {
        suffixes.iter().any(|suffix| name.ends_with(suffix))
    })
}

fn unique_field<'a>(
    fields: &'a [EntityField<'a>],
    predicate: impl Fn(&str) -> bool,
) -> Option<&'a FieldValue> {
    let mut matches = fields
        .iter()
        .filter(|entry| predicate(&entry.name))
        .filter_map(|entry| entry.value);
    let value = matches.next()?;
    matches.next().is_none().then_some(value)
}

pub(crate) fn unsigned(value: &FieldValue) -> Option<u64> {
    match value {
        FieldValue::Unsigned8(value) => Some(u64::from(*value)),
        FieldValue::Unsigned16(value) => Some(u64::from(*value)),
        FieldValue::Unsigned32(value) => Some(u64::from(*value)),
        FieldValue::Unsigned64(value) => Some(*value),
        FieldValue::Signed8(value) => u64::try_from(*value).ok(),
        FieldValue::Signed16(value) => u64::try_from(*value).ok(),
        FieldValue::Signed32(value) => u64::try_from(*value).ok(),
        FieldValue::Signed64(value) => u64::try_from(*value).ok(),
        _ => None,
    }
}

fn bounded_u32(value: &FieldValue, maximum: u32) -> Option<u32> {
    let value = u32::try_from(unsigned(value)?).ok()?;
    (value <= maximum).then_some(value)
}

fn boolean(value: &FieldValue) -> Option<bool> {
    match value {
        FieldValue::Boolean(value) => Some(*value),
        _ => match unsigned(value)? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        },
    }
}

fn float(value: &FieldValue) -> Option<f64> {
    match value {
        FieldValue::Float(value) => Some(f64::from(*value)),
        _ => None,
    }
}

pub(crate) fn vector3(value: &FieldValue) -> Option<[f32; 3]> {
    match value {
        FieldValue::Vector3D(value) => Some(*value),
        _ => None,
    }
}

fn string(value: &FieldValue) -> Option<&str> {
    match value {
        FieldValue::String(value) => Some(value),
        _ => None,
    }
}

fn team_side(value: u64) -> Option<ReplaySide> {
    i64::try_from(value)
        .ok()
        .and_then(ReplaySide::from_team_num)
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplayEnvelope {
    frames: Vec<ReplayFrame>,
}

pub(crate) fn attach_entity_replay(
    rounds: &mut [RoundSummary],
    frames: &[ReplayFrame],
    unavailable_reason: Option<&str>,
) {
    let mut attached = false;
    for round in rounds.iter_mut() {
        let round_frames = frames
            .iter()
            .filter(|frame| frame.tick >= round.start_tick && frame.tick <= round.end_tick)
            .cloned()
            .collect::<Vec<_>>();
        if round_frames.is_empty() {
            continue;
        }
        let Some(detail) = round
            .events
            .first_mut()
            .and_then(|event| event.detail.as_object_mut())
        else {
            continue;
        };
        detail.insert(
            REPLAY_DETAIL_KEY.to_owned(),
            serde_json::to_value(ReplayEnvelope {
                frames: round_frames,
            })
            .expect("ReplayFrame serialization cannot fail"),
        );
        attached = true;
    }
    if attached {
        return;
    }
    let reason = unavailable_reason.unwrap_or("no entity snapshots fell within decoded rounds");
    if let Some(detail) = rounds
        .first_mut()
        .and_then(|round| round.events.first_mut())
        .and_then(|event| event.detail.as_object_mut())
    {
        detail.insert(
            REPLAY_UNAVAILABLE_DETAIL_KEY.to_owned(),
            Value::String(reason.to_owned()),
        );
    }
}

pub(crate) fn embedded_entity_replay(events: &[TimelineEvent]) -> Result<Vec<ReplayFrame>, String> {
    let mut frames = Vec::new();
    for value in events
        .iter()
        .filter_map(|event| event.detail.get(REPLAY_DETAIL_KEY))
    {
        let envelope: ReplayEnvelope = serde_json::from_value(value.clone())
            .map_err(|error| format!("invalid embedded entity replay: {error}"))?;
        frames.extend(envelope.frames);
        if frames.len() > MAX_DECODED_FRAMES {
            return Err(format!(
                "embedded entity replay exceeds {MAX_DECODED_FRAMES} frames"
            ));
        }
    }
    frames.sort_by_key(|frame| frame.tick);
    if frames.windows(2).any(|pair| pair[0].tick == pair[1].tick) {
        return Err("embedded entity replay contains duplicate frame ticks".to_owned());
    }
    for frame in &frames {
        let mut identities = BTreeSet::new();
        if frame.players.is_empty()
            || frame.players.len() > MAX_DECODED_PLAYERS_PER_FRAME
            || frame.players.iter().any(|player| {
                player.id.is_empty()
                    || player.name.is_empty()
                    || !matches!(player.team.as_str(), "T" | "CT")
                    || player.health > 200
                    || player.armor > 200
                    || (player.alive && player.weapon.is_empty())
                    || !player.yaw.is_finite()
                    || player.position.iter().any(|value| !value.is_finite())
                    || !identities.insert(player.id.as_str())
            })
        {
            return Err("embedded entity replay contains invalid player state".to_owned());
        }
    }
    Ok(frames)
}

pub(crate) fn entity_replay_unavailable_reason(events: &[TimelineEvent]) -> Option<String> {
    events.iter().find_map(|event| {
        event
            .detail
            .get(REPLAY_UNAVAILABLE_DETAIL_KEY)
            .and_then(Value::as_str)
            .map(str::to_owned)
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use vibe_cs_domain::{EventKind, TimelineEvent};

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
                if self.classes.is_none() && context.classes().get_by_name("CCSPlayerPawn").is_ok()
                {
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

        let directory =
            std::path::PathBuf::from(std::env::var_os("VIBE_CS_REAL_DEMO_DIR").unwrap());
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
}
