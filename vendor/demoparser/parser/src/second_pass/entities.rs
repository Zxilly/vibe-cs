use crate::first_pass::parser_settings::ParserInputs;
use crate::first_pass::prop_controller::is_grenade_or_weapon;
use crate::first_pass::prop_controller::PropController;
use crate::first_pass::prop_controller::{
    ECON_ATTRIBUTE_SLOTS, ECON_GLOVE_ATTRIBUTE_COUNT, ECON_GLOVE_DEFINITION, ECON_WEAPON_ATTRIBUTE_COUNT, ECON_WEAPON_DEFINITION, GLOVE_PAINT_ID,
    WEAPON_SKIN_ID,
};
use crate::first_pass::read_bits::Bitreader;
use crate::first_pass::read_bits::DemoParserError;
use crate::first_pass::sendtables::find_field;
use crate::first_pass::sendtables::find_field_with_parent;
use crate::first_pass::sendtables::get_decoder_from_field;
use crate::first_pass::sendtables::get_propinfo;
use crate::first_pass::sendtables::Field;
use crate::first_pass::sendtables::FieldInfo;
use crate::first_pass::sendtables::Serializer;
use crate::second_pass::collect_data::PropType;
use crate::second_pass::game_events::GameEventInfo;
use crate::second_pass::other_netmessages::Class;
use crate::second_pass::parser_settings::SecondPassParser;
use crate::second_pass::path_ops::*;
use crate::second_pass::variants::Variant;
use ahash::AHashMap;
use ahash::AHashSet;
use csgoproto::CsvcMsgPacketEntities;
use prost::Message;

/// path[..last] equal, written out so it doesn't become a memcmp call (last <= 5).
#[inline(always)]
fn same_prefix(a: &FieldPath, b: &FieldPath, last: usize) -> bool {
    for k in 0..last {
        if a.path[k] != b.path[k] {
            return false;
        }
    }
    true
}

// ---------- needed-props mode ----------
/// Prop ids at or above this are fixed constants (weapons, purchases, skins, grenade ammo, ...)
/// that the second pass reads directly; fields with such ids are always decoded.
pub const CONST_PROP_ID_MIN: u32 = 500_000;
/// Normal field prop ids start here. Anything below is unassigned (the prop controller never
/// registered the field, e.g. for chickens or observer pawns), so nothing can look it up.
const NORMAL_PROP_ID_MIN: u32 = 1000;

/// Prop ids the second pass must decode for the requested output: the requested props,
/// prop-state filters, the special ids those props/events read, and only the constant-id
/// ranges (weapons, purchases, skins, gloves, ammo) a requested prop or event uses.
pub struct NeededSet {
    /// Bit per normal prop id (< CONST_PROP_ID_MIN): ids are dense small integers.
    bits: Vec<u64>,
    /// Explicit ids >= CONST_PROP_ID_MIN (sorted).
    large: Vec<u32>,
    /// Half-open [start, end) ranges of constant (flattened) prop ids.
    ranges: Vec<(u32, u32)>,
}

impl NeededSet {
    fn new(ids: AHashSet<u32>, ranges: Vec<(u32, u32)>) -> Self {
        let mut bits = vec![];
        let mut large = vec![];
        for id in ids {
            if id < CONST_PROP_ID_MIN {
                let w = (id >> 6) as usize;
                if bits.len() <= w {
                    bits.resize(w + 1, 0u64);
                }
                bits[w] |= 1 << (id & 63);
            } else {
                large.push(id);
            }
        }
        large.sort_unstable();
        large.dedup();
        NeededSet { bits, large, ranges }
    }
    #[inline(always)]
    fn contains(&self, id: u32) -> bool {
        if id < NORMAL_PROP_ID_MIN {
            return false;
        }
        if id < CONST_PROP_ID_MIN {
            return self.bits.get((id >> 6) as usize).map_or(false, |w| (w >> (id & 63)) & 1 == 1);
        }
        self.large.binary_search(&id).is_ok() || self.ranges.iter().any(|&(a, b)| id >= a && id < b)
    }
}

pub fn compute_needed(pc: &PropController, settings: &ParserInputs) -> NeededSet {
    use crate::first_pass::prop_controller::*;
    let sp = &pc.special_ids;
    let mut ids: AHashSet<u32> = AHashSet::default();
    let mut ranges: Vec<(u32, u32)> = vec![];
    let add = |ids: &mut AHashSet<u32>, v: &[Option<u32>]| ids.extend(v.iter().flatten());

    // Requested props (normal field ids) and prop-state filters.
    ids.extend(pc.prop_infos.iter().map(|p| p.id));
    ids.extend(pc.wanted_prop_state_infos.iter().map(|p| p.base.id));
    // Core bookkeeping, always: player identity/linking on controllers, team entities, round and
    // match counters on the rules entity, weapon/grenade owner handles. None of it is on pawns.
    add(&mut ids, &[sp.teamnum, sp.player_name, sp.steamid, sp.player_pawn, sp.team_team_num]);
    add(
        &mut ids,
        &[
            sp.total_rounds_played,
            sp.round_win_reason,
            sp.round_start_count,
            sp.round_end_count,
            sp.match_end_count,
        ],
    );
    add(&mut ids, &[sp.h_owner_entity, sp.grenade_owner_id]);

    let cells_player = [
        sp.cell_x_player,
        sp.cell_y_player,
        sp.cell_z_player,
        sp.cell_x_offset_player,
        sp.cell_y_offset_player,
        sp.cell_z_offset_player,
    ];
    let weapon = [sp.active_weapon, sp.item_def];
    let my_weapons = (MY_WEAPONS_OFFSET, MY_WEAPONS_OFFSET + FLATTENED_VEC_MAX_LEN);
    let ammo = [(GRENADE_AMMO_ID, GRENADE_AMMO_ID + 1), (FLASHBANG_AMMO_ID, FLASHBANG_AMMO_ID + 1)];
    let weapon_skin = (WEAPON_SKIN_ID, WEAPON_SKIN_ID + 1000);
    let glove = (GLOVE_PAINT_ID, GLOVE_PAINT_ID + 1000);
    let mut everything = false;

    if pc.needs_velocity || pc.event_with_velocity {
        add(&mut ids, &cells_player);
        // VelocitySample::push compares the pawn lifetime start so velocity never spans a respawn.
        add(&mut ids, &[sp.pawn_lifetime_start]);
    }
    for p in pc.prop_infos.iter() {
        match p.prop_type {
            PropType::Team => add(&mut ids, &[sp.player_team_pointer]),
            PropType::Weapon => add(&mut ids, &weapon),
            PropType::Button => add(&mut ids, &[sp.buttons]),
            PropType::Custom => match p.id {
                PLAYER_X_ID | PLAYER_Y_ID | PLAYER_Z_ID | VELOCITY_ID | VELOCITY_X_ID | VELOCITY_Y_ID | VELOCITY_Z_ID => add(&mut ids, &cells_player),
                PITCH_ID | YAW_ID => add(&mut ids, &[sp.eye_angles]),
                IS_ALIVE_ID => add(&mut ids, &[sp.life_state]),
                IS_AIRBORNE_ID => add(&mut ids, &[sp.is_airborn]),
                STAMINA_ID => add(&mut ids, &[sp.stamina]),
                AGENT_SKIN_ID => add(&mut ids, &[sp.agent_skin_idx]),
                WEAPON_NAME_ID => add(&mut ids, &weapon),
                WEAPON_ORIGINGAL_OWNER_ID => {
                    add(&mut ids, &weapon);
                    add(&mut ids, &[sp.orig_own_low, sp.orig_own_high, sp.weapon_prev_owner]);
                }
                WEAPON_SKIN_NAME | WEAPON_SKIN_ID | WEAPON_PAINT_SEED | WEAPON_FLOAT | WEAPON_STICKERS_ID => {
                    add(&mut ids, &weapon);
                    ranges.push(weapon_skin);
                    ids.extend([WEAPON_PAINT_SEED, WEAPON_FLOAT]);
                }
                INVENTORY_ID | INVENTORY_AS_IDS_ID | INVENTORY_AS_IDS_BITMASK => {
                    // Inventory is empty unless the player is alive (find_is_alive).
                    add(&mut ids, &weapon);
                    add(&mut ids, &[sp.life_state]);
                    ranges.push(my_weapons);
                    ranges.extend(ammo);
                }
                GLOVE_PAINT_ID | GLOVE_SKIN | GLOVE_PAINT_SEED | GLOVE_PAINT_FLOAT => {
                    ranges.push(glove);
                    ids.extend([GLOVE_PAINT_SEED, GLOVE_PAINT_FLOAT, GLOVE_SKIN]);
                }
                REPLAY_EQUIPMENT_ID => {
                    add(&mut ids, &weapon);
                    add(&mut ids, &[sp.custom_name]);
                    ranges.push(my_weapons);
                    ranges.push(weapon_skin);
                    ranges.push(glove);
                    ids.extend([ECON_GLOVE_ITEM, ECON_MESH_GROUP_MASK, ECON_WEAPON_ATTRIBUTE_COUNT, ECON_GLOVE_ATTRIBUTE_COUNT]);
                    ranges.push((ECON_WEAPON_DEFINITION, ECON_WEAPON_DEFINITION + ECON_ATTRIBUTE_SLOTS));
                    ranges.push((ECON_GLOVE_DEFINITION, ECON_GLOVE_DEFINITION + ECON_ATTRIBUTE_SLOTS));
                }
                REPLAY_PLANTING_ID => {
                    add(&mut ids, &weapon);
                    if let Some(&id) = pc.name_to_id.get("m_bStartedArming") {
                        ids.insert(id);
                    }
                }
                // Not entity fields, or resolved through their own (requested) field id.
                ENTITY_ID_ID | USERID_ID | USERCMD_INPUT_HISTORY_BASEID | USERCMD_SUBTICK_MOVES_BASEID => {}
                _ => match p.prop_name.as_str() {
                    "CCSPlayerPawn.m_bSpottedByMask" | "CCSPlayerController.m_iCompTeammateColor" => {}
                    // Unknown custom prop: don't guess its dependencies.
                    _ => everything = true,
                },
            },
            _ => {}
        }
    }
    if pc.wanted_player_props.iter().any(|n| n == "inventory") {
        add(&mut ids, &weapon);
        add(&mut ids, &[sp.life_state]);
        ranges.push(my_weapons);
        ranges.extend(ammo);
    }
    if settings.parse_projectiles || settings.parse_grenades {
        add(
            &mut ids,
            &[
                sp.m_vec_x_grenade,
                sp.m_vec_y_grenade,
                sp.m_vec_z_grenade,
                sp.m_cell_x_grenade,
                sp.m_cell_y_grenade,
                sp.m_cell_z_grenade,
                sp.is_incendiary_grenade,
            ],
        );
        ids.extend([
            SMOKE_VOXEL_JOURNAL,
            SMOKE_VOXEL_VALID_SIZE,
            SMOKE_DETONATION_POS,
            SMOKE_COLOR,
            SMOKE_EFFECT_TICK_BEGIN,
            INFERNO_FIRE_COUNT,
            INFERNO_TYPE,
        ]);
        ranges.push((INFERNO_FIRE_POSITIONS, INFERNO_FIRE_POSITIONS + INFERNO_MAX_FIRES));
        ranges.push((INFERNO_FIRE_BURNING, INFERNO_FIRE_BURNING + INFERNO_MAX_FIRES));
    }
    if settings.parse_weapons {
        add(&mut ids, &weapon);
        add(&mut ids, &[sp.orig_own_low, sp.orig_own_high, sp.weapon_prev_owner]);
    }
    let wants_event = |name: &str| settings.wanted_events.first().map_or(false, |e| e == "all") || settings.wanted_events.iter().any(|e| e == name);
    if wants_event("replay_flash") {
        for name in ["CCSPlayerPawn.m_flFlashDuration", "CCSPlayerPawn.m_flFlashMaxAlpha"] {
            if let Some(&id) = pc.name_to_id.get(name) {
                ids.insert(id);
            }
        }
    }
    if pc.capture_anim_graph {
        use crate::first_pass::prop_controller::{ANIM_GRAPH_ACTIVE_SLOT, ANIM_GRAPH_DYNAMIC, ANIM_GRAPH_MAX_SLOTS, ANIM_GRAPH_TOPOLOGY, ANIM_GRAPH_VELOCITY, ANIM_GRAPH_VERSION};
        ids.extend(ANIM_GRAPH_TOPOLOGY..ANIM_GRAPH_TOPOLOGY + ANIM_GRAPH_MAX_SLOTS);
        ids.extend([ANIM_GRAPH_DYNAMIC, ANIM_GRAPH_ACTIVE_SLOT, ANIM_GRAPH_VERSION]);
        ids.extend(ANIM_GRAPH_VELOCITY..ANIM_GRAPH_VELOCITY + 3);
        ids.extend(pc.special_ids.life_state);
    }
    if wants_event("replay_map_prop") {
        for (name, &id) in &pc.name_to_id {
            let class = name.split('.').next().unwrap_or("");
            if !crate::first_pass::sendtables::is_replay_map_prop(class) {
                continue;
            }
            let leaf = name.rsplit('.').next().unwrap_or(name);
            let is_body_prop = matches!(
                leaf,
                "m_vecOrigin" | "m_cellX" | "m_cellY" | "m_cellZ" | "m_vecX" | "m_vecY" | "m_vecZ" | "m_angRotation" | "m_hModel"
            ) && name.contains(".CBodyComponent");
            let is_prop_state = matches!(leaf, "m_iHealth" | "m_lifeState" | "m_nModelIndex" | "m_nameStringableIndex");
            if is_body_prop || is_prop_state {
                ids.insert(id);
            }
        }
    }
    if wants_event("item_purchase") || wants_event("item_sold") {
        add(
            &mut ids,
            &[
                sp.in_buy_zone,
                sp.custom_name,
                sp.sellback_entry_def_idx,
                sp.sellback_entry_n_cost,
                sp.sellback_entry_prev_armor,
                sp.sellback_entry_prev_helmet,
                sp.sellback_entry_h_item,
                sp.weapon_purchase_count,
            ],
        );
        add(&mut ids, &weapon);
        // The purchase event reports the bought weapon's skin, paint seed, float and stickers.
        ranges.push(weapon_skin);
        for base in [
            ITEM_PURCHASE_COUNT,
            ITEM_PURCHASE_DEF_IDX,
            ITEM_PURCHASE_COST,
            ITEM_PURCHASE_HANDLE,
            ITEM_PURCHASE_NEW_DEF_IDX,
        ] {
            ranges.push((base, base + FLATTENED_VEC_MAX_LEN));
        }
    }
    if everything {
        ids.extend(sp.all());
        ranges.push((CONST_PROP_ID_MIN, u32::MAX));
    }
    NeededSet::new(ids, ranges)
}

/// The econ attribute vector shrank (or was sized by the baseline): its elements at or past the
/// new count are no longer part of the item. Drop their definition/value props so a later regrowth
/// starts from absent (default) slots instead of a previous item's attributes.
fn drop_econ_attributes_past_count(entity: &mut Entity, count_id: u32, count: &Variant) {
    let Variant::U32(count) = *count else {
        return;
    };
    let (definition, raw) = if count_id == ECON_GLOVE_ATTRIBUTE_COUNT {
        (ECON_GLOVE_DEFINITION, GLOVE_PAINT_ID)
    } else {
        (ECON_WEAPON_DEFINITION, WEAPON_SKIN_ID)
    };
    for slot in count.min(ECON_ATTRIBUTE_SLOTS)..ECON_ATTRIBUTE_SLOTS {
        entity.props.remove(&(definition + slot));
        entity.props.remove(&(raw + slot));
    }
}

#[inline(always)]
fn prop_is_needed(needed: &NeededSet, id: u32) -> bool {
    needed.contains(id)
}

/// Lexicographically last path at which a needed field of a class can appear. Array/vector
/// element indices are i32::MAX ("any element").
#[derive(Debug, Clone, Copy)]
pub struct PathBound {
    path: [i32; 7],
    len: usize,
}

impl PathBound {
    /// Path sorts after the bound (paths within an update are ascending).
    #[inline(always)]
    fn is_past(&self, p: &FieldPath) -> bool {
        let n = p.last as usize + 1;
        for k in 0..n.min(self.len) {
            let a = p.path[k] as i32;
            let b = self.path[k];
            if a != b {
                return a > b;
            }
        }
        n > self.len
    }
}

fn compute_bound(ser: &Serializer, needed: &NeededSet) -> Option<PathBound> {
    fn walk(f: &Field, path: &mut Vec<i32>, needed: &NeededSet, best: &mut Option<Vec<i32>>) {
        match f {
            Field::Value(v) => {
                if prop_is_needed(needed, v.prop_id) && best.as_ref().map_or(true, |b| *path > *b) {
                    *best = Some(path.clone());
                }
            }
            Field::Array(a) => {
                path.push(i32::MAX);
                walk(&a.field_enum, path, needed, best);
                path.pop();
            }
            Field::Vector(v) => {
                // Element count of a vector of structs (econ attributes): the vector's own path.
                if v.prop_id != 0 && prop_is_needed(needed, v.prop_id) && best.as_ref().map_or(true, |b| *path > *b) {
                    *best = Some(path.clone());
                }
                path.push(i32::MAX);
                walk(&v.field_enum, path, needed, best);
                path.pop();
            }
            Field::Serializer(sf) => walk_ser(&sf.serializer, path, needed, best),
            Field::Pointer(pf) => walk_ser(&pf.serializer, path, needed, best),
            Field::None => {}
        }
    }
    fn walk_ser(ser: &Serializer, path: &mut Vec<i32>, needed: &NeededSet, best: &mut Option<Vec<i32>>) {
        for (i, f) in ser.fields.iter().enumerate() {
            path.push(i as i32);
            walk(f, path, needed, best);
            path.pop();
        }
    }
    let mut best = None;
    walk_ser(ser, &mut vec![], needed, &mut best);
    let best = best?;
    if best.len() > 7 {
        // Deeper than a field path can be: no bound, decode everything.
        return Some(PathBound { path: [i32::MAX; 7], len: 7 });
    }
    let mut path = [0i32; 7];
    path[..best.len()].copy_from_slice(&best);
    Some(PathBound { path, len: best.len() })
}

const NSERIALBITS: u32 = 17;
const STOP_READING_SYMBOL: u8 = 39;
const HUFFMAN_CODE_MAXLEN: u32 = 17;

#[derive(Debug, Clone)]
pub struct Entity {
    pub cls_id: u32,
    pub entity_id: i32,
    pub serial: u32,
    pub props: AHashMap<u32, Variant>,
    pub entity_type: EntityType,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerMetaData {
    pub player_entity_id: Option<i32>,
    pub steamid: Option<u64>,
    pub controller_entid: Option<i32>,
    pub name: Option<String>,
    pub team_num: Option<u32>,
}
#[derive(Debug, Clone, PartialEq)]
pub enum EntityType {
    PlayerController,
    Rules,
    Projectile,
    Team,
    Normal,
    C4,
    Inferno,
}
enum EntityCmd {
    Delete,
    CreateAndUpdate,
    Update,
}

impl<'a> SecondPassParser<'a> {
    pub fn parse_packet_ents(&mut self, bytes: &[u8], is_fullpacket: bool) -> Result<(), DemoParserError> {
        if !self.parse_entities {
            return Ok(());
        }
        let msg = match CsvcMsgPacketEntities::decode(bytes) {
            Err(_) => return Err(DemoParserError::MalformedMessage),
            Ok(msg) => msg,
        };

        let mut bitreader = Bitreader::new(msg.entity_data());
        // Per-entity bit lengths: lets the needed-props mode jump over the rest of an update.
        let use_needed = self.needed_mode && !msg.serialized_entities().is_empty();
        let mut offsets_reader = Bitreader::new(msg.serialized_entities());
        let mut entity_id: i32 = -1;
        let mut events_to_emit = vec![];
        let capture_map_props = self.wanted_events.iter().any(|name| name == "replay_map_prop");
        for _ in 0..msg.updated_entries() {
            let entity_delta = bitreader.read_u_bit_var()?;
            let entity_delta = i32::try_from(entity_delta).map_err(|_| DemoParserError::MalformedMessage)?;
            entity_id = entity_id
                .checked_add(1)
                .and_then(|id| id.checked_add(entity_delta))
                .filter(|id| *id >= 0 && *id <= 100_000)
                .ok_or(DemoParserError::MalformedMessage)?;
            // Read 2 bits to know which operation should be done to the entity.
            let command_bits = bitreader.read_nbits(2)?;
            let cmd = match command_bits {
                0b01 => EntityCmd::Delete,
                0b11 => EntityCmd::Delete,
                0b10 => EntityCmd::CreateAndUpdate,
                0b00 => EntityCmd::Update,
                _ => return Err(DemoParserError::ImpossibleCmd),
            };

            match cmd {
                EntityCmd::Delete => {
                    if capture_map_props && command_bits == 0b11 {
                        self.emit_replay_map_prop(entity_id, "deleted")?;
                    }
                    self.projectiles.remove(&entity_id);
                    self.projectile_serials.remove(&entity_id);
                    self.infernos.remove(&entity_id);
                    self.weapons.remove(&entity_id);
                    if let Some(entry) = self.entities.get_mut(entity_id as usize) {
                        *entry = None;
                    }
                }
                EntityCmd::CreateAndUpdate => {
                    let bits_this_entity = if use_needed { Some(offsets_reader.read_varint()?) } else { None };
                    self.create_new_entity(&mut bitreader, &entity_id, &mut events_to_emit)?;
                    if let Some(bits) = bits_this_entity {
                        // The offset covers the update after the create header.
                        let end = bitreader
                            .bit_pos()
                            .checked_add(bits as usize)
                            .filter(|&end| end <= bitreader.total_bits())
                            .ok_or(DemoParserError::MalformedMessage)?;
                        self.update_entity_needed(&mut bitreader, entity_id, end, &mut events_to_emit, is_fullpacket, true)?;
                    } else {
                        self.update_entity(&mut bitreader, entity_id, false, &mut events_to_emit, is_fullpacket)?;
                    }
                    if capture_map_props {
                        self.emit_replay_map_prop(entity_id, "created")?;
                    }
                }
                EntityCmd::Update => {
                    if msg.has_pvs_vis_bits_deprecated() != 0 {
                        // Most entities pass trough here. Seems like entities that are not updated.
                        if bitreader.read_nbits(2)? & 0x01 == 1 {
                            continue;
                        }
                    }
                    if use_needed {
                        let bits_this_entity = offsets_reader.read_varint()?;
                        let end = bitreader
                            .bit_pos()
                            .checked_add(bits_this_entity as usize)
                            .filter(|&end| end <= bitreader.total_bits())
                            .ok_or(DemoParserError::MalformedMessage)?;
                        self.update_entity_needed(&mut bitreader, entity_id, end, &mut events_to_emit, is_fullpacket, false)?;
                    } else {
                        self.update_entity(&mut bitreader, entity_id, false, &mut events_to_emit, is_fullpacket)?;
                    }
                    if capture_map_props {
                        self.emit_replay_map_prop(entity_id, "updated")?;
                    }
                }
            }
        }
        if !events_to_emit.is_empty() {
            self.emit_events(events_to_emit)?;
        }
        if !self.replay_flash_writes.is_empty() {
            self.emit_replay_flash_writes()?;
        }
        Ok(())
    }

    pub fn update_entity(
        &mut self,
        bitreader: &mut Bitreader,
        entity_id: i32,
        is_baseline: bool,
        events_to_emit: &mut Vec<GameEventInfo>,
        is_fullpacket: bool,
    ) -> Result<(), DemoParserError> {
        let n_updates = self.parse_paths(bitreader)?;
        let n_updated_values = self.decode_entity_update(bitreader, entity_id, n_updates, is_fullpacket, is_baseline, events_to_emit)?;
        if n_updated_values > 0 {
            self.gather_extra_info(&entity_id, is_baseline)?;
        }
        Ok(())
    }
    /// Needed-props update for an existing entity. Paths come first (ascending), then values in
    /// path order; `entity_end` (from the offsets) is where the update stops.
    /// - class without needed fields: jump to the end;
    /// - while parsing paths, if the first path past the class bound comes before any path at or
    ///   below it, nothing needed is in this update: jump to the end;
    /// - otherwise decode the needed values up to the bound exactly like the normal path
    ///   (events + insert), skip the others, and jump to the end.
    /// gather_extra_info (bookkeeping from the entity's core props) runs when a needed value was
    /// decoded, plus always on the create update: team entities only register in the
    /// non-baseline call, even when their team number came from the baseline.
    fn update_entity_needed(
        &mut self,
        bitreader: &mut Bitreader,
        entity_id: i32,
        entity_end: usize,
        events_to_emit: &mut Vec<GameEventInfo>,
        is_fullpacket: bool,
        is_create: bool,
    ) -> Result<(), DemoParserError> {
        let cls_id = match self.entities.get(entity_id as usize) {
            Some(Some(e)) => e.cls_id as usize,
            _ => return Err(DemoParserError::EntityNotFound),
        };
        let jump_to_end = |br: &mut Bitreader| -> Result<(), DemoParserError> {
            let pos = br.bit_pos();
            if pos > entity_end || entity_end > br.total_bits() {
                return Err(DemoParserError::MalformedMessage);
            }
            let skip_bits = u32::try_from(entity_end - pos).map_err(|_| DemoParserError::MalformedMessage)?;
            br.skip(skip_bits)?;
            Ok(())
        };
        // No needed field: never a controller/team entity (those always have needed fields),
        // so there is no bookkeeping to do either.
        let Some(bound) = self.class_bound(cls_id)? else {
            return jump_to_end(bitreader);
        };
        let (last_relevant, any_path) = self.parse_paths_bounded(bitreader, &bound)?;
        let mut n_decoded = 0;
        if let Some(last_relevant) = last_relevant {
            n_decoded = self.decode_needed_values(bitreader, entity_id, cls_id, last_relevant, false, events_to_emit, is_fullpacket)?;
        }
        jump_to_end(bitreader)?;
        if n_decoded > 0 || (is_create && any_path) {
            self.gather_extra_info(&entity_id, false)?;
        }
        Ok(())
    }

    /// Needed-props version of applying the instance baseline to a freshly created entity:
    /// decode only up to the class's last needed path (the baseline isn't streamed, so nothing
    /// has to be skipped after it). Same semantics as update_entity(is_baseline = true).
    fn apply_baseline_needed(&mut self, baseline: &[u8], entity_id: i32, cls_id: usize) -> Result<(), DemoParserError> {
        let Some(bound) = self.class_bound(cls_id)? else {
            return Ok(());
        };
        let mut br = Bitreader::new(baseline);
        let (last_relevant, _any_path) = self.parse_paths_bounded(&mut br, &bound)?;
        let mut n_decoded = 0;
        if let Some(last_relevant) = last_relevant {
            n_decoded = self.decode_needed_values(&mut br, entity_id, cls_id, last_relevant, true, &mut vec![], false)?;
        }
        if n_decoded > 0 {
            self.gather_extra_info(&entity_id, true)?;
        }
        Ok(())
    }

    /// Per-class bound for the needed-props mode (computed on first use).
    fn class_bound(&mut self, cls_id: usize) -> Result<Option<PathBound>, DemoParserError> {
        if self.class_bounds.len() <= cls_id {
            self.class_bounds.resize(cls_id + 1, None);
        }
        if let Some(b) = self.class_bounds[cls_id] {
            return Ok(b);
        }
        let b = match self.cls_by_id.get(cls_id) {
            Some(c) => compute_bound(&c.serializer, &self.needed_ids),
            None => return Err(DemoParserError::ClassNotFound),
        };
        self.class_bounds[cls_id] = Some(b);
        Ok(b)
    }

    /// Values for paths[..=last_relevant]: needed ones decoded exactly like decode_entity_update
    /// (events unless baseline, then insert), the rest skipped (sibling runs grouped).
    fn decode_needed_values(
        &mut self,
        bitreader: &mut Bitreader,
        entity_id: i32,
        cls_id: usize,
        last_relevant: usize,
        is_baseline: bool,
        events_to_emit: &mut Vec<GameEventInfo>,
        is_fullpacket: bool,
    ) -> Result<usize, DemoParserError> {
        let mut n_decoded = 0;
        let entity = match self.entities.get_mut(entity_id as usize) {
            Some(Some(entity)) => entity,
            _ => return Err(DemoParserError::EntityNotFound),
        };
        let class = match self.cls_by_id.get(cls_id) {
            Some(cls) => cls,
            None => return Err(DemoParserError::ClassNotFound),
        };
        let flash_duration = self.replay_flash_fields.filter(|_| !is_fullpacket && !is_baseline).map(|(id, _)| id);
        let mut wrote_flash = false;
        let paths = &self.paths[..=last_relevant];
        let mut i = 0;
        while i < paths.len() {
            let path = &paths[i];
            let (field, parent_is_container) = find_field_with_parent(path, &class.serializer)?;
            let decoder = get_decoder_from_field(field)?;
            // Decide from the field's base prop id first (what get_propinfo starts from): it only
            // remaps the flattened constant props, and their remapped ids stay inside the same
            // constant ranges (grenade/flashbang ammo are always needed together). So an unneeded
            // base id means unneeded, without the get_propinfo call.
            let base_id = match field {
                Field::Value(v) => Some(v.prop_id),
                Field::Vector(v) => match field.get_inner(0) {
                    Ok(Field::Value(inner)) => Some(inner.prop_id),
                    Ok(Field::Serializer(_)) if v.prop_id != 0 => Some(v.prop_id),
                    _ => None,
                },
                // No prop info (e.g. pointer presence): nothing to store.
                _ => None,
            };
            let (needed, field_info) = match base_id {
                Some(id) if prop_is_needed(&self.needed_ids, id) => {
                    let field_info = get_propinfo(field, path);
                    (field_info.map_or(false, |fi| prop_is_needed(&self.needed_ids, fi.prop_id)), field_info)
                }
                _ => (false, None),
            };
            if needed {
                let result = match field_info {
                    // AG2 pose-recipe topology is a CUtlBinaryBlock: raw bytes, not lossy UTF-8.
                    Some(fi) if crate::first_pass::prop_controller::is_anim_graph_topology(fi.prop_id) => {
                        Variant::Bytes(bitreader.read_binary_block(crate::first_pass::prop_controller::ANIM_GRAPH_MAX_TOPOLOGY_BYTES)?)
                    }
                    _ => bitreader.decode(&decoder, self.qf_mapper)?,
                };
                wrote_flash |= flash_duration.is_some_and(|id| field_info.is_some_and(|info| info.prop_id == id));
                if field_info.is_some_and(|info| info.prop_id == crate::first_pass::prop_controller::SMOKE_VOXEL_JOURNAL) {
                    if self.parse_projectiles {
                        apply_smoke_vector_update(entity, path, result)?;
                    }
                    n_decoded += 1;
                    i += 1;
                    continue;
                }
                if !is_baseline {
                    SecondPassParser::listen_for_events(
                        entity,
                        &result,
                        field,
                        field_info,
                        &self.prop_controller,
                        &self.prop_controller.special_ids,
                        is_fullpacket,
                        events_to_emit,
                    );
                }
                SecondPassParser::insert_field(entity, result, field_info);
                n_decoded += 1;
                i += 1;
                continue;
            }
            // Unneeded: skip this value, and with it the following siblings of the same
            // array/vector (same field). Flattened vector props have constant ids, so they are
            // always needed and never grouped here.
            let mut run = 1;
            if parent_is_container {
                let last = path.last as usize;
                while i + run < paths.len() {
                    let next = &paths[i + run];
                    if next.last as usize != last || !same_prefix(next, path, last) {
                        break;
                    }
                    run += 1;
                }
            }
            match Bitreader::fixed_bits(&decoder, self.qf_mapper) {
                Some(bits) => {
                    let total_bits = bits.checked_mul(run as u32).ok_or(DemoParserError::OutOfBitsError)?;
                    bitreader.skip(total_bits)?;
                }
                None => {
                    for _ in 0..run {
                        bitreader.skip_value(&decoder, self.qf_mapper)?;
                    }
                }
            }
            i += run;
        }
        if wrote_flash {
            self.replay_flash_writes.push(entity_id);
        }
        Ok(n_decoded)
    }
    /// `parse_paths` that stops early when the update can't contain a needed field: returns None
    /// if the first path past `bound` comes before any path at or below it. Otherwise parses all
    /// paths (values start after them) and returns the index of the last path at or below it.
    fn parse_paths_bounded(&mut self, bitreader: &mut Bitreader, bound: &PathBound) -> Result<(Option<usize>, bool), DemoParserError> {
        let mut fp = generate_fp();
        let mut idx = 0;
        let mut last_relevant: Option<usize> = None;
        let mut past = false;
        loop {
            let peeked_bits = bitreader.peek_padded_nbits(HUFFMAN_CODE_MAXLEN)?;
            let (symbol, code_len) = self
                .huffman_lookup_table
                .get(peeked_bits as usize)
                .copied()
                .ok_or(DemoParserError::MalformedMessage)?;
            if !(1..=HUFFMAN_CODE_MAXLEN).contains(&(code_len as u32)) {
                return Err(DemoParserError::MalformedMessage);
            }
            bitreader.consume_checked(code_len as u32)?;
            if symbol == STOP_READING_SYMBOL {
                break;
            }
            do_op(symbol, bitreader, &mut fp)?;
            if !past {
                if bound.is_past(&fp) {
                    if last_relevant.is_none() {
                        return Ok((None, true));
                    }
                    past = true;
                } else {
                    last_relevant = Some(idx);
                }
            }
            self.write_fp(&mut fp, idx)?;
            idx += 1;
        }
        Ok((last_relevant, idx > 0))
    }
    pub fn parse_paths(&mut self, bitreader: &mut Bitreader) -> Result<usize, DemoParserError> {
        /*
        Create a field path by decoding using a Huffman tree.
        The huffman tree can be found at the bottom of entities_utils.rs

        A field path is a "path trough a struct" where
        the struct can have normal fields but also pointers
        to other (nested) structs.

        Example:

        The array will be filled with these:

        Struct Field{
            wanted_information: Option<T>,
            Pointer: bool,
            fields: Option<Vec<Field>>
        },

        (struct is simplified for this example. In reality it also includes field name etc.)


        Path to each of the fields in the below fields list: [
            [0], [1, 0], [1, 1], [2]
        ]
        and they would map to:
        [0] => FloatDecoder,
        [1, 0] => IntegerDecoder,
        [1, 1] => StringDecoder,
        [2] => VectorDecoder,

        fields = [
            Field{
                wanted_information: FloatDecoder,
                pointer: false,
                fields: None,
            },
            Field{
                wanted_information: None,
                pointer: true,
                fields: Some(
                    [
                        Field{
                            wanted_information: IntegerDecoder,
                            pointer: false,
                            fields: Some(
                        },
                        Field{
                            wanted_information: StringDecoder,
                            pointer: flase,
                            fields: Some(
                        }
                    ]
                ),
            },
            Field{
                wanted_information: VectorDecoder,
                pointer: false,
                fields: None,
            },
        ]
        Not sure what the maximum depth of these structs are, but others seem to use
        7 as the max length of field path so maybe that?

        Personally I find this path idea horribly complicated. Why is this chosen over
        the way it was done in source 1 demos?
        */

        // Create an "empty" path ([-1, 0, 0, 0, 0, 0, 0])
        // For performance reasons have them always the same len
        let mut fp = generate_fp();
        let mut idx = 0;
        // Do huffman decoding with a lookup table instead of reading one bit at a time
        // and traversing a tree.
        // Here we peek ("HUFFMAN_CODE_MAXLEN" == 17) amount of bits and see from a table which
        // symbol it maps to and how many bits should be consumed from the stream.
        // The symbol is then mapped into an op for filling the field path.
        loop {
            // Huffman lookup permits zero-padded lookahead at the tail, but the selected
            // code length is still checked by consume_checked against real remaining bits.
            let peeked_bits = bitreader.peek_padded_nbits(HUFFMAN_CODE_MAXLEN)?;
            let (symbol, code_len) = self
                .huffman_lookup_table
                .get(peeked_bits as usize)
                .copied()
                .ok_or(DemoParserError::MalformedMessage)?;
            if !(1..=HUFFMAN_CODE_MAXLEN).contains(&(code_len as u32)) {
                return Err(DemoParserError::MalformedMessage);
            }
            bitreader.consume_checked(code_len as u32)?;
            if symbol == STOP_READING_SYMBOL {
                break;
            }
            do_op(symbol, bitreader, &mut fp)?;
            self.write_fp(&mut fp, idx)?;
            idx += 1;
        }
        Ok(idx)
    }

    pub fn decode_entity_update(
        &mut self,
        bitreader: &mut Bitreader,
        entity_id: i32,
        n_updates: usize,
        is_fullpacket: bool,
        is_baseline: bool,
        events_to_emit: &mut Vec<GameEventInfo>,
    ) -> Result<usize, DemoParserError> {
        let entity = match self.entities.get_mut(entity_id as usize) {
            Some(Some(entity)) => entity,
            _ => return Err(DemoParserError::EntityNotFound),
        };
        let class = match self.cls_by_id.get(entity.cls_id as usize) {
            Some(cls) => cls,
            None => return Err(DemoParserError::ClassNotFound),
        };

        let flash_duration = self.replay_flash_fields.filter(|_| !is_fullpacket && !is_baseline).map(|(id, _)| id);
        let mut wrote_flash = false;
        for path in self.paths.iter().take(n_updates) {
            let field = find_field(&path, &class.serializer)?;
            let field_info = get_propinfo(&field, path);
            let decoder = get_decoder_from_field(field)?;
            let result = match field_info {
                // AG2 pose-recipe topology is a CUtlBinaryBlock: raw bytes, not lossy UTF-8.
                Some(fi) if crate::first_pass::prop_controller::is_anim_graph_topology(fi.prop_id) => {
                    Variant::Bytes(bitreader.read_binary_block(crate::first_pass::prop_controller::ANIM_GRAPH_MAX_TOPOLOGY_BYTES)?)
                }
                _ => bitreader.decode(&decoder, self.qf_mapper)?,
            };
            wrote_flash |= flash_duration.is_some_and(|id| field_info.is_some_and(|info| info.prop_id == id));

            if field_info.is_some_and(|info| info.prop_id == crate::first_pass::prop_controller::SMOKE_VOXEL_JOURNAL) {
                if self.parse_projectiles {
                    apply_smoke_vector_update(entity, path, result)?;
                }
                continue;
            }

            // listen_to_props()
            if self.list_props {
                if let Field::Value(_v) = field {
                    if should_emit_prop_to_listen(&_v.full_name) {
                        self.uniq_prop_names.insert(convert_weapon_prefix_to_general(&_v.full_name));
                    }
                }
            }
            // Custom events
            if !is_baseline {
                SecondPassParser::listen_for_events(
                    entity,
                    &result,
                    field,
                    field_info,
                    &self.prop_controller,
                    &self.prop_controller.special_ids,
                    is_fullpacket,
                    events_to_emit,
                );
            }
            // Debug
            if self.is_debug_mode {
                SecondPassParser::debug_inspect(
                    &result,
                    field,
                    self.tick,
                    field_info,
                    path,
                    is_fullpacket,
                    is_baseline,
                    class,
                    &entity.cls_id,
                    &entity_id,
                );
            }
            SecondPassParser::insert_field(entity, result, field_info);
        }
        if wrote_flash {
            self.replay_flash_writes.push(entity_id);
        }
        Ok(n_updates)
    }

    pub fn debug_inspect(
        _result: &Variant,
        field: &Field,
        _tick: i32,
        field_info: Option<FieldInfo>,
        _path: &FieldPath,
        _is_fullpacket: bool,
        _is_baseline: bool,
        _cls: &Class,
        _cls_id: &u32,
        _entity_id: &i32,
    ) {
        if let Field::Value(_v) = field {
            println!("{:?} {:?} {:?} {:?} {:?}", _path, field_info, _v.full_name, _result, _cls.name);
        }
    }

    pub fn insert_field(entity: &mut Entity, result: Variant, field_info: Option<FieldInfo>) {
        let fi = match field_info {
            Some(fi) if fi.should_parse => fi,
            _ => return,
        };
        if fi.vec_size {
            // Element count of a collected vector: shrink (elements past the count are stale)
            // or make room. Elements arrive as separate updates below.
            let n = match result {
                Variant::U32(n) => n as usize,
                _ => return,
            };
            match entity.props.get_mut(&fi.prop_id) {
                Some(Variant::List(list)) => list.truncate(n),
                Some(Variant::Bytes(bytes)) => bytes.truncate(n),
                _ => {
                    entity.props.insert(
                        fi.prop_id,
                        if fi.vec_bytes {
                            Variant::Bytes(Vec::with_capacity(n.min(65537)))
                        } else {
                            Variant::List(Vec::with_capacity(n.min(65537)))
                        },
                    );
                }
            }
            return;
        }
        if let Some(idx) = fi.vec_index {
            let idx = idx as usize;
            // Arrays are fixed size (e.g. Vector[64]); vectors are bounded by their count.
            if idx > 65536 {
                return;
            }
            if fi.vec_bytes {
                let byte = match result {
                    Variant::U32(b) => b as u8,
                    Variant::I32(b) => b as u8,
                    _ => return,
                };
                let entry = entity.props.entry(fi.prop_id).or_insert_with(|| Variant::Bytes(vec![]));
                if !matches!(entry, Variant::Bytes(_)) {
                    *entry = Variant::Bytes(vec![]);
                }
                if let Variant::Bytes(bytes) = entry {
                    if bytes.len() <= idx {
                        bytes.resize(idx + 1, 0);
                    }
                    bytes[idx] = byte;
                }
                return;
            }
            let entry = entity.props.entry(fi.prop_id).or_insert_with(|| Variant::List(vec![]));
            if !matches!(entry, Variant::List(_)) {
                *entry = Variant::List(vec![]);
            }
            if let Variant::List(list) = entry {
                if list.len() <= idx {
                    let filler = zero_like(&result);
                    list.resize(idx + 1, filler);
                }
                list[idx] = result;
            }
            return;
        }
        if fi.prop_id == ECON_WEAPON_ATTRIBUTE_COUNT || fi.prop_id == ECON_GLOVE_ATTRIBUTE_COUNT {
            drop_econ_attributes_past_count(entity, fi.prop_id, &result);
        }
        entity.props.insert(fi.prop_id, result);
    }

    #[inline]
    fn write_fp(&mut self, fp_src: &mut FieldPath, idx: usize) -> Result<(), DemoParserError> {
        match self.paths.get_mut(idx) {
            Some(entry) => *entry = *fp_src,
            // need to extend vec (rare)
            None => {
                // If we have over 100k fields for an entity then something definitely went wrong. Do this to avoid infinite loop/oom
                if idx > 100_000 {
                    return Err(DemoParserError::VectorResizeFailure);
                }
                self.paths.resize(idx + 1, generate_fp());
                match self.paths.get_mut(idx) {
                    Some(entry) => *entry = *fp_src,
                    None => return Err(DemoParserError::VectorResizeFailure),
                }
            }
        }
        Ok(())
    }
    fn create_new_entity(&mut self, bitreader: &mut Bitreader, entity_id: &i32, _events_to_emit: &mut Vec<GameEventInfo>) -> Result<(), DemoParserError> {
        // Class id width is dynamic: ceil(log2(num_classes + 1)). Hardcoded 8 bits
        // capped at 256 classes and broke on patches with more (14154+), causing
        // bitstream desync and cascading EntityNotFound errors. cls_by_id.len()
        // already equals num_classes + 1 (see first_pass::parser::parse_class_info).
        let cls_bits = (self.cls_by_id.len() as f32).log2().ceil() as u32;
        let cls_id: u32 = bitreader.read_nbits(cls_bits)?;
        // Entity slots are reused; projectile trajectories retain the wire serial.
        let serial = bitreader.read_nbits(NSERIALBITS)?;
        let _unknown = bitreader.read_varint();
        let entity_type = self.check_entity_type(&cls_id)?;
        // A reused slot must not keep reporting a previous inferno's flames.
        self.infernos.remove(entity_id);
        if self.parse_weapons && self.is_weapon_class(&cls_id) {
            self.weapons.insert(*entity_id);
        }
        match entity_type {
            EntityType::Projectile => {
                self.projectiles.insert(*entity_id);
                self.projectile_serials.insert(*entity_id, serial);
            }
            EntityType::Inferno => {
                self.infernos.insert(*entity_id, serial);
            }
            EntityType::Rules => self.rules_entity_id = Some(*entity_id),
            EntityType::C4 => self.c4_entity_id = Some(*entity_id),
            _ => {}
        };
        let entity = Entity {
            entity_id: *entity_id,
            cls_id,
            serial,
            props: AHashMap::with_capacity(0),
            entity_type,
        };
        if self.entities.len() as i32 <= *entity_id {
            // if corrupt, this can cause oom allocations
            if *entity_id > 100000 {
                return Err(DemoParserError::EntityNotFound);
            }
            self.entities.resize(*entity_id as usize + 1, None);
        }
        match self.entities.get_mut(*entity_id as usize) {
            Some(entry) => *entry = Some(entity),
            None => return Err(DemoParserError::VectorResizeFailure),
        };
        // Insert baselines without cloning baseline bytes per created entity.
        let baselines = std::mem::take(&mut self.baselines);
        let seed = std::sync::Arc::clone(&self.baseline_seed);
        let result = match baselines.get(&cls_id).or_else(|| seed.get(&cls_id)) {
            Some(baseline_bytes) if self.needed_mode => self.apply_baseline_needed(baseline_bytes, *entity_id, cls_id as usize),
            Some(baseline_bytes) => {
                let mut br = Bitreader::new(baseline_bytes);
                self.update_entity(&mut br, *entity_id, true, &mut vec![], false)
            }
            None => Ok(()),
        };
        self.baselines = baselines;
        result
    }

    /// Weapon entities: guns, knives, the c4 and grenades held as items. Projectiles in
    /// flight, the planted bomb and fire (CInferno) are not weapons.
    pub fn is_weapon_class(&self, cls_id: &u32) -> bool {
        let class = match self.cls_by_id.get(*cls_id as usize) {
            Some(cls) => cls,
            None => return false,
        };
        let name = class.name.as_str();
        is_grenade_or_weapon(name) && !name.contains("Projectile") && !name.contains("Planted") && !name.contains("Infer")
    }
    pub fn check_entity_type(&self, cls_id: &u32) -> Result<EntityType, DemoParserError> {
        let class = match self.cls_by_id.get(*cls_id as usize) {
            Some(cls) => cls,
            None => {
                return Err(DemoParserError::ClassNotFound);
            }
        };
        match class.name.as_str() {
            "CCSPlayerController" => return Ok(EntityType::PlayerController),
            "CCSGameRulesProxy" => return Ok(EntityType::Rules),
            "CCSTeam" => return Ok(EntityType::Team),
            "CC4" => return Ok(EntityType::C4),
            // In vector_props_as_lists mode CInferno is reported like an upstream projectile;
            // otherwise its flattened flame arrays are emitted one row per burning flame.
            "CInferno" => {
                return Ok(if self.prop_controller.vector_props_as_lists {
                    EntityType::Projectile
                } else {
                    EntityType::Inferno
                });
            }
            _ => {}
        }
        let is_projectile_prop =
            (class.name.contains("Projectile") || class.name.contains("Grenade") || class.name.contains("Flash")) && !class.name.contains("Player");
        if is_projectile_prop {
            return Ok(EntityType::Projectile);
        }
        return Ok(EntityType::Normal);
    }
}

/// Vector length and element paths share one send-table field. Retain their
/// distinct meanings so sparse packet updates do not overwrite the journal.
fn apply_smoke_vector_update(entity: &mut Entity, path: &FieldPath, value: Variant) -> Result<(), DemoParserError> {
    use crate::first_pass::prop_controller::SMOKE_VOXEL_JOURNAL;
    let bytes = entity.props.entry(SMOKE_VOXEL_JOURNAL).or_insert_with(|| Variant::U32Vec(Vec::new()));
    let (Variant::U32Vec(bytes), Variant::U32(value)) = (bytes, value) else {
        return Err(DemoParserError::MalformedMessage);
    };
    match path.last {
        0 if value <= u16::MAX as u32 + 1 => bytes.resize(value as usize, 0),
        1 if value <= u8::MAX.into() => {
            let index = usize::try_from(path.path[1]).map_err(|_| DemoParserError::MalformedMessage)?;
            let byte = bytes.get_mut(index).ok_or(DemoParserError::MalformedMessage)?;
            *byte = value;
        }
        _ => return Err(DemoParserError::MalformedMessage),
    }
    Ok(())
}

/// Filler for list slots that have not been updated yet (same kind as the element).
fn zero_like(v: &Variant) -> Variant {
    match v {
        Variant::Bool(_) => Variant::Bool(false),
        Variant::U32(_) => Variant::U32(0),
        Variant::I32(_) => Variant::I32(0),
        Variant::F32(_) => Variant::F32(0.0),
        Variant::U64(_) => Variant::U64(0),
        Variant::String(_) => Variant::String(String::new()),
        Variant::VecXY(_) => Variant::VecXY([0.0; 2]),
        Variant::VecXYZ(_) => Variant::VecXYZ([0.0; 3]),
        _ => Variant::U32(0),
    }
}
fn should_emit_prop_to_listen(prop_name: &str) -> bool {
    match prop_name.split(".").next() {
        Some("CCSGameRulesProxy") => return true,
        Some("CCSTeam") => return true,
        Some("CCSPlayerPawn") => return true,
        Some("CCSPlayerController") => return true,
        _ => {}
    };
    if is_weapon_prop(prop_name) || is_grenade_prop(prop_name) {
        return true;
    }
    false
}
fn convert_weapon_prefix_to_general(full_name: &str) -> String {
    let split_at_dot: Vec<&str> = full_name.split(".").collect();
    let grenade_or_weapon = is_grenade_or_weapon(full_name);
    // Strip first part of name from grenades and weapons.
    // if weapon prop: CAK47.m_iClip1 => m_iClip1
    // if grenade: CSmokeGrenadeProjectile.CBodyComponentBaseAnimGraph.m_cellX => CBodyComponentBaseAnimGraph.m_cellX
    if is_grenade_prop(full_name) {
        return "Grenade.".to_owned() + &split_at_dot[1..].join(".");
    }
    match grenade_or_weapon {
        true => "Weapon.".to_owned() + &split_at_dot[1..].join("."),
        false => full_name.to_string(),
    }
}
fn is_weapon_prop(full_name: &str) -> bool {
    let split_at_dot: Vec<&str> = full_name.split(".").collect();
    let is_weapon_prop =
        (split_at_dot[0].contains("Weapon") || split_at_dot[0].contains("AK")) && !split_at_dot[0].contains("Player") || split_at_dot[0].contains("CDEagle");
    is_weapon_prop
}
fn is_grenade_prop(full_name: &str) -> bool {
    if full_name.contains("CCSPlayer") {
        return false;
    }
    let parts = vec!["Molo", "Inc", "Infer", "Projectile", "Grenade", "Flash"];
    for part in parts {
        if full_name.contains(part) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod econ_attribute_count_tests {
    use super::*;
    use crate::second_pass::decoder::Decoder;

    fn info(prop_id: u32) -> Option<FieldInfo> {
        Some(FieldInfo {
            decoder: Decoder::UnsignedDecoder,
            should_parse: true,
            prop_id,
            vec_index: None,
            vec_size: false,
            vec_bytes: false,
        })
    }

    fn entity() -> Entity {
        Entity {
            cls_id: 0,
            entity_id: 1,
            serial: 0,
            props: AHashMap::default(),
            entity_type: EntityType::Normal,
        }
    }

    fn fill(entity: &mut Entity, count_id: u32, definition: u32, raw: u32, count: u32) {
        SecondPassParser::insert_field(entity, Variant::U32(count), info(count_id));
        for slot in 0..count {
            SecondPassParser::insert_field(entity, Variant::U32(300 + slot), info(definition + slot));
            SecondPassParser::insert_field(entity, Variant::U32(slot), info(raw + slot));
        }
    }

    /// The class baseline (or the previous item) holds 22 attributes; the live item networks a
    /// count of 16 and only its changed elements. Slots 16..22 must not survive as attributes.
    #[test]
    fn shrinking_attribute_count_drops_the_stale_tail() {
        let mut ak = entity();
        fill(&mut ak, ECON_WEAPON_ATTRIBUTE_COUNT, ECON_WEAPON_DEFINITION, WEAPON_SKIN_ID, 22);
        SecondPassParser::insert_field(&mut ak, Variant::U32(16), info(ECON_WEAPON_ATTRIBUTE_COUNT));
        assert!(matches!(ak.props.get(&ECON_WEAPON_ATTRIBUTE_COUNT), Some(Variant::U32(16))));
        for slot in 0..16 {
            assert!(ak.props.contains_key(&(ECON_WEAPON_DEFINITION + slot)));
            assert!(ak.props.contains_key(&(WEAPON_SKIN_ID + slot)));
        }
        for slot in 16..22 {
            assert!(!ak.props.contains_key(&(ECON_WEAPON_DEFINITION + slot)));
            assert!(!ak.props.contains_key(&(WEAPON_SKIN_ID + slot)));
        }
        // Growing again starts from absent slots, not from the dropped tail.
        SecondPassParser::insert_field(&mut ak, Variant::U32(18), info(ECON_WEAPON_ATTRIBUTE_COUNT));
        assert!(!ak.props.contains_key(&(ECON_WEAPON_DEFINITION + 17)));
    }

    #[test]
    fn glove_count_only_bounds_glove_slots() {
        let mut pawn = entity();
        fill(&mut pawn, ECON_GLOVE_ATTRIBUTE_COUNT, ECON_GLOVE_DEFINITION, GLOVE_PAINT_ID, 4);
        fill(&mut pawn, ECON_WEAPON_ATTRIBUTE_COUNT, ECON_WEAPON_DEFINITION, WEAPON_SKIN_ID, 4);
        SecondPassParser::insert_field(&mut pawn, Variant::U32(0), info(ECON_GLOVE_ATTRIBUTE_COUNT));
        for slot in 0..4 {
            assert!(!pawn.props.contains_key(&(ECON_GLOVE_DEFINITION + slot)));
            assert!(!pawn.props.contains_key(&(GLOVE_PAINT_ID + slot)));
            assert!(pawn.props.contains_key(&(ECON_WEAPON_DEFINITION + slot)));
            assert!(pawn.props.contains_key(&(WEAPON_SKIN_ID + slot)));
        }
    }
}
