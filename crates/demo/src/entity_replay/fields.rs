use std::collections::BTreeMap;

use source2_demo::prelude::{Context, Entity, EntityField, FieldValue};
use vibe_cs_domain::{
    ReplayInputState, ReplayInventory, ReplayInventoryItem, ReplayMotion, ReplayPlayer, ReplaySide,
};

use super::{CELL_WIDTH, EntityReplayCapture, MAX_CELL_OFFSET, MAX_COORDINATE};

pub(super) fn snapshot_player(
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
        pose: None,
        view: None,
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
