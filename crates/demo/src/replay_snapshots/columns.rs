use ahash::AHashMap;
use demoparser::second_pass::variants::{PropColumn, VarVec};
use vibe_cs_domain::{
    ReplayInputState, ReplayInventory, ReplayInventoryItem, ReplayMotion, ReplayPaint,
};

use crate::{DemoError, DemoResult};

const MOVETYPE_LADDER: i64 = 9;
const DEFUSE_KIT_ITEM: u16 = 55;

/// Named columns for player snapshots.
#[derive(Clone, Copy)]
pub(super) struct PlayerSnapshotColumns<'a> {
    pub x: Option<&'a PropColumn>,
    pub y: Option<&'a PropColumn>,
    pub z: Option<&'a PropColumn>,
    pub yaw: Option<&'a PropColumn>,
    pub pitch: Option<&'a PropColumn>,
    pub health: Option<&'a PropColumn>,
    pub armor: Option<&'a PropColumn>,
    pub life_state: Option<&'a PropColumn>,
    pub team_num: Option<&'a PropColumn>,
    pub balance: Option<&'a PropColumn>,
    pub current_equip_value: Option<&'a PropColumn>,
    pub round_start_equip_value: Option<&'a PropColumn>,
    pub has_helmet: Option<&'a PropColumn>,
    pub has_defuser: Option<&'a PropColumn>,
    pub active_weapon_name: Option<&'a PropColumn>,
    pub buttons: Option<&'a PropColumn>,
    pub character_def: Option<&'a PropColumn>,
    pub duck_amount: Option<&'a PropColumn>,
    pub item_def_idx: Option<&'a PropColumn>,
    pub weapon_skin_id: Option<&'a PropColumn>,
    pub weapon_paint_seed: Option<&'a PropColumn>,
    pub weapon_float: Option<&'a PropColumn>,
}

impl<'a> PlayerSnapshotColumns<'a> {
    pub(super) fn resolve(
        property_ids: &AHashMap<&str, u32>,
        columns: &'a AHashMap<u32, PropColumn>,
    ) -> Self {
        let get = |name: &str| property_ids.get(name).and_then(|id| columns.get(id));
        Self {
            x: get("X"),
            y: get("Y"),
            z: get("Z"),
            yaw: get("yaw"),
            pitch: get("pitch"),
            health: get("health"),
            armor: get("armor"),
            life_state: get("life_state"),
            team_num: get("team_num"),
            balance: get("balance"),
            current_equip_value: get("current_equip_value"),
            round_start_equip_value: get("round_start_equip_value"),
            has_helmet: get("has_helmet"),
            has_defuser: get("has_defuser"),
            active_weapon_name: get("active_weapon_name"),
            buttons: get("buttons"),
            character_def: get("CCSPlayerController.m_nPawnCharacterDefIndex"),
            duck_amount: get("duck_amount"),
            item_def_idx: get("item_def_idx"),
            weapon_skin_id: get("weapon_skin_id"),
            weapon_paint_seed: get("weapon_paint_seed"),
            weapon_float: get("weapon_float"),
        }
    }
}

/// Named optional motion columns (replaces 24-slot positional array destructuring).
#[derive(Clone, Copy)]
pub(super) struct MotionColumns<'a> {
    pub airborne: Option<&'a PropColumn>,
    pub defusing: Option<&'a PropColumn>,
    pub planting: Option<&'a PropColumn>,
    pub reloading: Option<&'a PropColumn>,
    pub scope: Option<&'a PropColumn>,
    pub zoom: Option<&'a PropColumn>,
    pub camera_fov: Option<&'a PropColumn>,
    pub base_fov: Option<&'a PropColumn>,
    pub move_type: Option<&'a PropColumn>,
    pub silencer: Option<&'a PropColumn>,
    pub bolt: Option<&'a PropColumn>,
    pub pin: Option<&'a PropColumn>,
    pub strength: Option<&'a PropColumn>,
    pub ammo: Option<&'a PropColumn>,
    pub weapon_handle: Option<&'a PropColumn>,
    pub predictable: Option<&'a PropColumn>,
    pub unpredictable: Option<&'a PropColumn>,
    pub legacy: Option<&'a PropColumn>,
    pub camera_punch: Option<&'a PropColumn>,
    pub duck_view: Option<&'a PropColumn>,
    pub view_offset: Option<&'a PropColumn>,
    pub handedness: Option<&'a PropColumn>,
    pub viewmodel_fov: Option<&'a PropColumn>,
    pub pawn_handle: Option<&'a PropColumn>,
}

impl<'a> MotionColumns<'a> {
    pub(super) fn resolve(
        property_ids: &AHashMap<&str, u32>,
        columns: &'a AHashMap<u32, PropColumn>,
    ) -> Self {
        let get = |name: &str| property_ids.get(name).and_then(|id| columns.get(id));
        Self {
            airborne: get("is_airborne"),
            defusing: get("is_defusing"),
            planting: get("replay_planting"),
            reloading: get("is_in_reload"),
            scope: get("is_scoped"),
            zoom: get("zoom_lvl"),
            camera_fov: get("CCSPlayerPawn.CCSPlayer_CameraServices.m_iFOV"),
            base_fov: get("fov"),
            move_type: get("move_type"),
            silencer: get("is_silencer_on"),
            bolt: get("needs_bolt_action"),
            pin: get("m_bPinPulled"),
            strength: get("m_flThrowStrength"),
            ammo: get("active_weapon_ammo"),
            weapon_handle: get("active_weapon"),
            predictable: get("CCSPlayerPawn.CCSPlayer_AimPunchServices.m_predictableBaseAngle"),
            unpredictable: get("CCSPlayerPawn.CCSPlayer_AimPunchServices.m_unpredictableBaseAngle"),
            legacy: get("aim_punch_angle"),
            camera_punch: get("CCSPlayerPawn.CCSPlayer_CameraServices.m_vecCsViewPunchAngle"),
            duck_view: get("CCSPlayerPawn.CCSPlayer_MovementServices.m_flDuckViewOffset"),
            view_offset: get("CCSPlayerPawn.m_vecViewOffset"),
            handedness: get("CCSPlayerPawn.m_bLeftHanded"),
            viewmodel_fov: get("CCSPlayerPawn.m_flViewmodelFOV"),
            pawn_handle: get("CCSPlayerController.m_hPlayerPawn"),
        }
    }
}

pub(super) fn read_motion(columns: &MotionColumns<'_>, index: usize) -> ReplayMotion {
    let MotionColumns {
        airborne,
        defusing,
        planting,
        reloading,
        scope,
        zoom,
        camera_fov,
        base_fov,
        move_type,
        silencer,
        bolt,
        pin,
        strength,
        ammo,
        weapon_handle,
        predictable,
        unpredictable,
        legacy,
        camera_punch,
        duck_view,
        view_offset,
        handedness,
        viewmodel_fov,
        pawn_handle,
    } = *columns;

    let fov = |column| {
        unsigned_at(column, index)
            .and_then(|fov| u8::try_from(fov).ok())
            .filter(|fov| (1..=180).contains(fov))
    };
    let scoped = bool_at(scope, index).unwrap_or(false);
    // m_iFOV is the camera target. m_iDesiredFOV is the controller's base.
    let fov_override = fov(camera_fov)
        .or_else(|| fov(base_fov))
        .filter(|&fov| fov != 90 || scoped);
    let handle = |column| {
        unsigned_at(column, index)
            .and_then(|value| u32::try_from(value).ok())
            .filter(|&value| vibe_cs_domain::valid_replay_weapon_entity(value))
    };
    let aim = match (
        vector_at(predictable, index),
        vector_at(unpredictable, index),
    ) {
        (None, None) => vector_at(legacy, index).unwrap_or_default(),
        (predictable, unpredictable) => {
            let a = predictable.unwrap_or_default();
            let b = unpredictable.unwrap_or_default();
            std::array::from_fn(|axis| a[axis] + b[axis])
        }
    };
    let eye_offset_z = vector_at(view_offset, index)
        .map(|offset| offset[2])
        .filter(|z| (1.0..=128.0).contains(z))
        .or_else(|| {
            float_at(duck_view, index)
                // The movement field is a delta relative to the 64-unit standing eye height.
                .filter(|z| (-18.0..=0.0).contains(z))
                .map(|z| 64.0 + z)
        });

    ReplayMotion {
        reloading: bool_at(reloading, index).ok(),
        airborne: bool_at(airborne, index).ok(),
        defusing: bool_at(defusing, index).unwrap_or(false),
        planting: bool_at(planting, index).unwrap_or(false),
        scoped,
        zoom_level: unsigned_at(zoom, index)
            .filter(|&zoom| zoom <= 2)
            .and_then(|zoom| u8::try_from(zoom).ok())
            .unwrap_or_default(),
        fov_override,
        on_ladder: integer_at(move_type, index) == Some(MOVETYPE_LADDER),
        silencer_on: bool_at(silencer, index).ok(),
        needs_bolt_action: bool_at(bolt, index).unwrap_or(false),
        pin_pulled: bool_at(pin, index).unwrap_or(false),
        throw_strength: float_at(strength, index).filter(|value| (0.0..=1.0).contains(value)),
        active_weapon_ammo: unsigned_at(ammo, index).and_then(|value| u16::try_from(value).ok()),
        active_weapon_entity: handle(weapon_handle),
        pawn_entity: handle(pawn_handle),
        aim_punch_pitch: aim[0].clamp(-256.0, 255.992_19),
        aim_punch_yaw: aim[1].clamp(-256.0, 255.992_19),
        view_punch: vector_at(camera_punch, index),
        eye_offset_z,
        left_handed: bool_at(handedness, index).ok(),
        viewmodel_fov: float_at(viewmodel_fov, index).filter(|value| (1.0..=180.0).contains(value)),
        ..ReplayMotion::default()
    }
}

pub(super) fn read_equipment(
    words: Option<&[u32]>,
    has_defuser: Option<bool>,
) -> Option<ReplayInventory> {
    let mut equipment = words.and_then(decode_equipment);
    // Item services tracks the kit separately from the weapon handles in these rows.
    match has_defuser {
        Some(true) => {
            let equipment = equipment.get_or_insert_with(|| ReplayInventory {
                weapons: Vec::new(),
                glove: None,
                mesh_group_mask: None,
            });
            if !equipment
                .weapons
                .iter()
                .any(|item| item.item == DEFUSE_KIT_ITEM)
            {
                equipment.weapons.push(ReplayInventoryItem {
                    item: DEFUSE_KIT_ITEM,
                    active: false,
                    attributes: Vec::new(),
                    name: None,
                });
            }
        }
        Some(false) => {
            if let Some(equipment) = &mut equipment {
                equipment
                    .weapons
                    .retain(|item| item.item != DEFUSE_KIT_ITEM);
            }
        }
        None => {}
    }
    equipment
}

pub(super) fn decode_equipment(words: &[u32]) -> Option<ReplayInventory> {
    let (header, mut words) = words.split_first_chunk::<3>()?;
    let mesh_group_mask = (header[0] == 1)
        .then(|| format!("{:x}", (u64::from(header[2]) << 32) | u64::from(header[1])));
    let mut equipment = ReplayInventory {
        weapons: Vec::new(),
        glove: None,
        mesh_group_mask,
    };
    while !words.is_empty() {
        let (&[item, flags, attribute_count, name_len], rest) = words.split_first_chunk::<4>()?;
        let (raw_attrs, rest) = rest.split_at_checked(attribute_count as usize * 2)?;
        let (raw_name, rest) = rest.split_at_checked(name_len as usize)?;
        words = rest;
        let attributes = raw_attrs.as_chunks::<2>().0.to_vec();
        let name = (!raw_name.is_empty()).then(|| {
            String::from_utf8_lossy(
                &raw_name
                    .iter()
                    .map(|word| word.to_le_bytes()[0])
                    .collect::<Vec<_>>(),
            )
            .into_owned()
        });
        let appearance = ReplayInventoryItem {
            item: u16::try_from(item).ok()?,
            active: flags == 1,
            attributes,
            name,
        };
        if flags == 2 {
            equipment.glove = Some(appearance);
        } else {
            equipment.weapons.push(appearance);
        }
    }
    Some(equipment)
}

pub(super) fn float_at(column: Option<&PropColumn>, index: usize) -> Option<f32> {
    match column.and_then(|column| column.data.as_ref()) {
        Some(VarVec::F32(values)) => values.get(index).copied().flatten(),
        _ => None,
    }
}

fn vector_at(column: Option<&PropColumn>, index: usize) -> Option<[f32; 3]> {
    let Some(VarVec::XYZVec(values)) = column?.data.as_ref() else {
        return None;
    };
    values.get(index).copied().flatten().filter(|values| {
        values
            .iter()
            .all(|value| (-256.0..=255.992_19).contains(value))
    })
}

pub(super) fn duck_at(column: Option<&PropColumn>, index: usize) -> Option<f32> {
    float_at(column, index).filter(|duck| (0.0..=1.0).contains(duck))
}

/// A paint needs a non-zero kit and a finite wear; the seed attribute is
/// already floored to an integer by the parser (0 when absent).
pub(super) fn paint_at(
    kit: Option<&PropColumn>,
    seed: Option<&PropColumn>,
    wear: Option<&PropColumn>,
    index: usize,
) -> Option<ReplayPaint> {
    let kit = unsigned_at(kit, index)
        .filter(|kit| *kit != 0)
        .and_then(|kit| u32::try_from(kit).ok())?;
    let wear = float_at(wear, index).filter(|wear| (0.0..=1.0).contains(wear))?;
    let seed = unsigned_at(seed, index).and_then(|seed| u32::try_from(seed).ok())?;
    Some(ReplayPaint { kit, seed, wear })
}

pub(crate) fn input_from_mask(mask: u64) -> ReplayInputState {
    let bit = |index: u32| mask & (1_u64 << index) != 0_u64;
    ReplayInputState {
        forward: bit(3),
        left: bit(9),
        backward: bit(4),
        right: bit(10),
        jump: bit(1),
        crouch: bit(2),
        // CS2 `BUTTONMAP["WALK"] == 1 << 16` (`IN_WALK`).
        walk: bit(16),
        reload: bit(13),
        fire: bit(0),
        secondary_fire: bit(11),
    }
}

pub(crate) fn unsigned_at(column: Option<&PropColumn>, index: usize) -> Option<u64> {
    match column.and_then(|column| column.data.as_ref()) {
        Some(VarVec::U64(values)) => values.get(index).copied().flatten(),
        Some(VarVec::U32(values)) => values.get(index).copied().flatten().map(u64::from),
        Some(VarVec::I32(values)) => values
            .get(index)
            .copied()
            .flatten()
            .and_then(|value| u64::try_from(value).ok()),
        _ => None,
    }
}

pub(crate) fn integer_at(column: Option<&PropColumn>, index: usize) -> Option<i64> {
    match column.and_then(|column| column.data.as_ref()) {
        Some(VarVec::I32(values)) => values.get(index).copied().flatten().map(i64::from),
        _ => unsigned_at(column, index).and_then(|value| i64::try_from(value).ok()),
    }
}

pub(crate) fn finite_at(column: Option<&PropColumn>, index: usize) -> DemoResult<f64> {
    let value = match column.and_then(|column| column.data.as_ref()) {
        Some(VarVec::F32(values)) => values.get(index).copied().flatten().map(f64::from),
        Some(VarVec::I32(values)) => values.get(index).copied().flatten().map(f64::from),
        Some(VarVec::U32(values)) => values.get(index).copied().flatten().map(f64::from),
        _ => None,
    };
    value
        .filter(|value| value.is_finite())
        .ok_or_else(|| DemoError::Parse("required replay numeric field is absent".to_owned()))
}

pub(crate) fn string_at(column: Option<&PropColumn>, index: usize) -> Option<&str> {
    match column.and_then(|column| column.data.as_ref()) {
        Some(VarVec::String(values)) => values.get(index)?.as_deref(),
        Some(VarVec::StrDict(dict)) => (index < dict.codes.len())
            .then(|| dict.get(index))
            .flatten(),
        _ => None,
    }
}

pub(super) fn bool_at(column: Option<&PropColumn>, index: usize) -> DemoResult<bool> {
    optional_bool_at(column, index)
        .ok_or_else(|| DemoError::Parse("required replay boolean is absent".to_owned()))
}

pub(super) fn optional_bool_at(column: Option<&PropColumn>, index: usize) -> Option<bool> {
    let Some(VarVec::Bool(values)) = column?.data.as_ref() else {
        return None;
    };
    values.get(index).copied().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use demoparser::first_pass::parser_settings::rm_user_friendly_names;

    #[test]
    fn item_services_defuser_resolves_into_replay_inventory() {
        let properties = rm_user_friendly_names(&vec!["has_defuser".to_owned()]).unwrap();
        assert_eq!(
            properties,
            ["CCSPlayerPawn.CCSPlayer_ItemServices.m_bHasDefuser"]
        );
        let ids = AHashMap::from_iter([("has_defuser", 1)]);
        let columns = AHashMap::from_iter([(
            1,
            PropColumn {
                data: Some(VarVec::Bool(vec![
                    Some(true),
                    Some(false),
                    None,
                    Some(true),
                ])),
                num_nones: 1,
            },
        )]);
        let cols = PlayerSnapshotColumns::resolve(&ids, &columns);
        let rifle = [0, 0, 0, 16, 1, 0, 0];
        let recorded_kit = [0, 0, 0, DEFUSE_KIT_ITEM.into(), 0, 0, 0];
        let inventory =
            |words, index| read_equipment(words, optional_bool_at(cols.has_defuser, index));

        let equipped = inventory(Some(&rifle[..]), 0).unwrap();
        assert_eq!(equipped.weapons[0].item, 16);
        assert!(equipped.weapons[0].active);
        assert_eq!(equipped.weapons[1].item, DEFUSE_KIT_ITEM);
        assert!(!equipped.weapons[1].active);
        assert_eq!(inventory(Some(&recorded_kit), 1).unwrap().weapons, []);
        assert_eq!(inventory(Some(&recorded_kit), 2).unwrap().weapons.len(), 1);
        assert_eq!(inventory(Some(&recorded_kit), 3).unwrap().weapons.len(), 1);
        assert_eq!(inventory(None, 0).unwrap().weapons[0].item, DEFUSE_KIT_ITEM);
        assert!(inventory(None, 2).is_none());
    }
}
