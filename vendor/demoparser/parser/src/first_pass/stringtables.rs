use crate::parse_demo::AnimGraphData;
use super::read_bits::{Bitreader, DemoParserError};
use crate::first_pass::parser_settings::FirstPassParser;
use crate::second_pass::parser_settings::SecondPassParser;
use ahash::AHashMap;
use csgoproto::CDemoStringTables;
use csgoproto::CMsgPlayerInfo;
use csgoproto::CsvcMsgCreateStringTable;
use csgoproto::CsvcMsgUpdateStringTable;
use prost::Message;
use snap::raw::{decompress_len, Decoder};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

#[derive(Debug)]
pub(crate) struct StringTableBudget {
    limit: usize,
    claimed: AtomicUsize,
}

impl StringTableBudget {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            limit,
            claimed: AtomicUsize::new(0),
        }
    }

    pub(crate) fn claim(&self, bytes: usize) -> Result<(), DemoParserError> {
        let result = self.claimed.try_update(Ordering::Relaxed, Ordering::Relaxed, |claimed| {
            claimed.checked_add(bytes).filter(|total| *total <= self.limit)
        });
        match result {
            Ok(_) => Ok(()),
            Err(claimed) => Err(DemoParserError::ResourceLimitExceeded {
                resource: "aggregate string-table bytes",
                limit: self.limit,
                actual: claimed.saturating_add(bytes),
            }),
        }
    }
}

pub(crate) fn bounded_string_table_bytes(input: &[u8], per_blob_limit: usize, budget: &StringTableBudget) -> Result<Vec<u8>, DemoParserError> {
    if input.len() > per_blob_limit {
        return Err(DemoParserError::ResourceLimitExceeded {
            resource: "decompressed string-table bytes",
            limit: per_blob_limit,
            actual: input.len(),
        });
    }
    budget.claim(input.len())?;
    Ok(input.to_vec())
}

fn bounded_string_table_decompress(input: &[u8], per_blob_limit: usize, budget: &StringTableBudget) -> Result<Vec<u8>, DemoParserError> {
    let needed = decompress_len(input).map_err(|_| DemoParserError::MalformedMessage)?;
    if needed > per_blob_limit {
        return Err(DemoParserError::ResourceLimitExceeded {
            resource: "decompressed string-table bytes",
            limit: per_blob_limit,
            actual: needed,
        });
    }
    budget.claim(needed)?;
    let mut output = vec![0; needed];
    let written = Decoder::new().decompress(input, &mut output).map_err(|_| DemoParserError::MalformedMessage)?;
    output.truncate(written);
    Ok(output)
}

/// One string table as created by svc_CreateStringTable. Its position in the parser's table list
/// is its table id (ids are assigned in creation order, reset by svc_ClearAllStringTables).
#[derive(Clone, Debug)]
pub struct StringTable {
    name: String,
    user_data_size_bits: i32,
    user_data_fixed: bool,
    flags: i32,
    var_bit_counts: bool,
    /// Entry keys by entry index. Only filled for the tables we read (see `is_tracked`), so that
    /// later updates that change an entry's value without repeating its key can be resolved.
    keys: Vec<String>,
}

pub(crate) fn entity_name<'a>(tables: &'a [StringTable], value: &crate::second_pass::variants::Variant) -> Option<&'a str> {
    use crate::second_pass::variants::Variant;
    let index = match value {
        Variant::I32(index) => usize::try_from(*index).ok()?,
        Variant::U32(index) => *index as usize,
        _ => return None,
    };
    tables
        .iter()
        .rev()
        .filter(|table| table.name == "EntityNames")
        .find_map(|table| table.keys.get(index))
        .filter(|key| !key.is_empty() && key.len() <= 512)
        .map(String::as_str)
}

#[derive(Clone, Debug)]
pub struct UserInfo {
    pub steamid: u64,
    pub name: String,
    pub userid: i32,
    pub is_hltv: bool,
}

/// Entries can address any index, but a real table is far below this; guards the resize.
const MAX_STRING_TABLE_ENTRIES: usize = 1 << 16;

/// The tables whose contents we use.
// Animation-graph tables, tracked only for `replay_anim_graph`.
const ANIM_TASK_TYPES: &str = "AnimTaskTypes";
const ANIM_ASSET_DATA: &str = "AnimAssetData";
const WORLDMODEL_GRAPH: &str = "animation/graphs/worldmodel/worldmodel.vnmgraph";

fn is_tracked(name: &str, anim: bool) -> bool {
    name == "instancebaseline" || name == "userinfo" || name == "EntityNames" || (anim && (name == ANIM_TASK_TYPES || name == ANIM_ASSET_DATA))
}

impl StringTable {
    fn from_create(table: &CsvcMsgCreateStringTable) -> Self {
        StringTable {
            name: table.name().to_string(),
            user_data_size_bits: table.user_data_size_bits(),
            user_data_fixed: table.user_data_fixed_size(),
            flags: table.flags(),
            var_bit_counts: table.using_varint_bitcounts(),
            keys: vec![],
        }
    }

    /// Decode `n_entries` entries of a create/update message, updating the stored keys and calling
    /// `on_value(key, value)` for every entry that carries a value.
    fn decode_entries(
        &mut self,
        bytes: &[u8],
        n_entries: i32,
        per_blob_limit: usize,
        budget: &StringTableBudget,
        mut on_value: impl FnMut(&str, &[u8]) -> Result<(), DemoParserError>,
    ) -> Result<(), DemoParserError> {
        let mut bitreader = Bitreader::new(bytes);
        let mut idx: i64 = -1;
        // Recently decoded keys, for the LZ-style key prefix references.
        let mut history: Vec<String> = vec![];

        for _ in 0..n_entries {
            // Either the next index, or an absolute one.
            idx = match bitreader.read_boolean()? {
                true => idx + 1,
                false => bitreader.read_varint()? as i64 + 1,
            };
            if idx < 0 || idx as usize >= MAX_STRING_TABLE_ENTRIES {
                return Err(DemoParserError::MalformedMessage);
            }
            let idx = idx as usize;
            if idx >= self.keys.len() {
                self.keys.resize(idx + 1, String::new());
            }
            // Key, absent when an update only changes the value of an existing entry.
            if bitreader.read_boolean()? {
                let key = match bitreader.read_boolean()? {
                    false => bitreader.read_string()?,
                    true => {
                        // Copy `length` bytes of the key `position` entries back in history.
                        let position = bitreader.read_nbits(5)? as usize;
                        let length = bitreader.read_nbits(5)? as usize;
                        let suffix = bitreader.read_string()?;
                        match history.get(position) {
                            Some(s) => s.get(..length.min(s.len())).unwrap_or("").to_string() + &suffix,
                            None => suffix,
                        }
                    }
                };
                if history.len() >= 32 {
                    history.remove(0);
                }
                history.push(key.clone());
                self.keys[idx] = key;
            }
            // Value. The flag is present for every entry, keyed or not.
            if bitreader.read_boolean()? {
                let value = self.read_value(&mut bitreader, per_blob_limit, budget)?;
                on_value(&self.keys[idx], &value)?;
            }
        }
        Ok(())
    }

    fn read_value(&self, bitreader: &mut Bitreader, per_blob_limit: usize, budget: &StringTableBudget) -> Result<Vec<u8>, DemoParserError> {
        if self.user_data_fixed {
            let bits = self.user_data_size_bits.max(0) as u32;
            let n_bytes = bits.div_ceil(8) as usize;
            if n_bytes > per_blob_limit {
                return Err(DemoParserError::ResourceLimitExceeded {
                    resource: "decompressed string-table bytes",
                    limit: per_blob_limit,
                    actual: n_bytes,
                });
            }
            let mut value = Vec::with_capacity(n_bytes);
            for i in 0..bits.div_ceil(8) {
                value.push(bitreader.read_nbits((bits - i * 8).min(8))? as u8);
            }
            return Ok(value);
        }
        let is_compressed = (self.flags & 0x1) != 0 && bitreader.read_boolean()?;
        let n_bytes = match self.var_bit_counts {
            true => bitreader.read_u_bit_var()?,
            false => bitreader.read_nbits(17)?,
        };
        let value = bitreader.read_n_bytes(n_bytes as usize)?;
        if is_compressed {
            return bounded_string_table_decompress(&value, per_blob_limit, budget);
        }
        Ok(value)
    }
}

/// Apply one decoded entry of a tracked table to the parser state.
fn apply_entry(
    table: &str,
    key: &str,
    value: &[u8],
    baselines: &mut AHashMap<u32, Vec<u8>>,
    players: &mut BTreeMap<i32, UserInfo>,
    mut player_userids: Option<&mut BTreeMap<u64, Option<i32>>>,
    per_blob_limit: usize,
    budget: &StringTableBudget,
    mut anim: Option<&mut AnimGraphData>,
) -> Result<(), DemoParserError> {
    if table == "instancebaseline" {
        if let Ok(cls_id) = key.parse::<u32>() {
            let retained = bounded_string_table_bytes(value, per_blob_limit, budget)?;
            baselines.insert(cls_id, retained);
        }
    } else if table == "userinfo" {
        if let Ok(player) = parse_userinfo(value) {
            if player.steamid != 0 {
                if let Some(evidence) = player_userids.as_deref_mut() {
                    observe_player_userid(evidence, &player);
                }
                players.insert(player.userid, player);
            }
        }
    } else if table == ANIM_ASSET_DATA && key == WORLDMODEL_GRAPH {
        if let Some(anim) = anim.as_deref_mut() {
            anim.worldmodel = bounded_string_table_bytes(value, per_blob_limit, budget)?;
        }
    }
    Ok(())
}

/// svc_CreateStringTable: register the table under the next id and read its initial entries.
/// A table created again under the same name (the second pass replays the signon packets on
/// top of the first pass's tables) replaces the existing one, keeping its id.
fn create_string_table(
    bytes: &[u8],
    tables: &mut Vec<StringTable>,
    baselines: &mut AHashMap<u32, Vec<u8>>,
    players: &mut BTreeMap<i32, UserInfo>,
    mut player_userids: Option<&mut BTreeMap<u64, Option<i32>>>,
    per_blob_limit: usize,
    budget: &StringTableBudget,
    mut anim: Option<&mut AnimGraphData>,
) -> Result<(), DemoParserError> {
    let msg = CsvcMsgCreateStringTable::decode(bytes).map_err(|_| DemoParserError::MalformedMessage)?;
    let mut table = StringTable::from_create(&msg);
    if is_tracked(&table.name, anim.is_some()) {
        let data = match msg.data_compressed() {
            true => bounded_string_table_decompress(msg.string_data(), per_blob_limit, budget)?,
            false => bounded_string_table_bytes(msg.string_data(), per_blob_limit, budget)?,
        };
        let name = table.name.clone();
        table.decode_entries(&data, msg.num_entries(), per_blob_limit, budget, |k, v| {
            apply_entry(&name, k, v, baselines, players, player_userids.as_deref_mut(), per_blob_limit, budget, anim.as_deref_mut())
        })?;
        if name == ANIM_TASK_TYPES {
            if let Some(anim) = anim {
                anim.task_types = table.keys.clone();
            }
        }
    }
    match tables.iter().position(|t| t.name == table.name) {
        Some(i) => tables[i] = table,
        None => tables.push(table),
    }
    Ok(())
}

/// svc_UpdateStringTable: apply changed entries to the table with that id.
fn update_string_table(
    bytes: &[u8],
    tables: &mut [StringTable],
    baselines: &mut AHashMap<u32, Vec<u8>>,
    players: &mut BTreeMap<i32, UserInfo>,
    mut player_userids: Option<&mut BTreeMap<u64, Option<i32>>>,
    per_blob_limit: usize,
    budget: &StringTableBudget,
    mut anim: Option<&mut AnimGraphData>,
) -> Result<(), DemoParserError> {
    let msg = CsvcMsgUpdateStringTable::decode(bytes).map_err(|_| DemoParserError::MalformedMessage)?;
    let Some(table) = tables.get_mut(msg.table_id() as usize) else {
        return Ok(());
    };
    if !is_tracked(&table.name, anim.is_some()) {
        return Ok(());
    }
    let data = bounded_string_table_bytes(msg.string_data(), per_blob_limit, budget)?;
    let name = table.name.clone();
    table.decode_entries(&data, msg.num_changed_entries(), per_blob_limit, budget, |k, v| {
        apply_entry(&name, k, v, baselines, players, player_userids.as_deref_mut(), per_blob_limit, budget, anim.as_deref_mut())
    })?;
    if name == ANIM_TASK_TYPES {
        if let Some(anim) = anim {
            anim.task_types = table.keys.clone();
        }
    }
    Ok(())
}

/// A FullPacket carries a snapshot of the tables: take the tracked ones' entries from it, so
/// later updates resolve entry indices against the same state the server has.
pub(crate) fn apply_full_packet_string_tables(
    snapshot: &CDemoStringTables,
    tables: &mut [StringTable],
    baselines: &mut AHashMap<u32, Vec<u8>>,
    players: &mut BTreeMap<i32, UserInfo>,
    mut player_userids: Option<&mut BTreeMap<u64, Option<i32>>>,
    per_blob_limit: usize,
    budget: &StringTableBudget,
    mut anim: Option<&mut AnimGraphData>,
) -> Result<(), DemoParserError> {
    for snap in &snapshot.tables {
        let name = snap.table_name();
        if !is_tracked(name, anim.is_some()) {
            continue;
        }
        for item in &snap.items {
            if name == "userinfo" {
                let retained = bounded_string_table_bytes(item.data(), per_blob_limit, budget)?;
                apply_entry(name, item.str(), &retained, baselines, players, player_userids.as_deref_mut(), per_blob_limit, budget, anim.as_deref_mut())?;
            } else {
                apply_entry(name, item.str(), item.data(), baselines, players, player_userids.as_deref_mut(), per_blob_limit, budget, anim.as_deref_mut())?;
            }
        }
        if let Some(table) = tables.iter_mut().find(|t| t.name == name) {
            table.keys = snap.items.iter().map(|item| item.str().to_string()).collect();
        }
        if name == ANIM_TASK_TYPES {
            if let Some(anim) = anim.as_deref_mut() {
                anim.task_types = snap.items.iter().map(|item| item.str().to_string()).collect();
            }
        }
    }
    Ok(())
}

impl<'a> FirstPassParser<'a> {
    pub fn parse_create_stringtable(&mut self, bytes: &[u8]) -> Result<(), DemoParserError> {
        create_string_table(
            bytes,
            &mut self.string_tables,
            &mut self.baselines,
            &mut self.stringtable_players,
            Some(&mut self.player_userids),
            self.max_decompressed_frame_bytes,
            &self.string_table_budget,
            self.anim_graph.as_mut(),
        )
    }
    pub fn update_string_table(&mut self, bytes: &[u8]) -> Result<(), DemoParserError> {
        update_string_table(
            bytes,
            &mut self.string_tables,
            &mut self.baselines,
            &mut self.stringtable_players,
            Some(&mut self.player_userids),
            self.max_decompressed_frame_bytes,
            &self.string_table_budget,
            self.anim_graph.as_mut(),
        )
    }
}

impl<'a> SecondPassParser<'a> {
    pub fn parse_create_stringtable(&mut self, bytes: &[u8]) -> Result<(), DemoParserError> {
        create_string_table(
            bytes,
            Arc::make_mut(&mut self.string_tables),
            &mut self.baselines,
            Arc::make_mut(&mut self.stringtable_players),
            None,
            self.max_decompressed_frame_bytes,
            &self.string_table_budget,
            None,
        )
    }
    pub fn update_string_table(&mut self, bytes: &[u8]) -> Result<(), DemoParserError> {
        update_string_table(
            bytes,
            Arc::make_mut(&mut self.string_tables).as_mut_slice(),
            &mut self.baselines,
            Arc::make_mut(&mut self.stringtable_players),
            None,
            self.max_decompressed_frame_bytes,
            &self.string_table_budget,
            None,
        )
    }
}

pub fn parse_userinfo(bytes: &[u8]) -> Result<UserInfo, DemoParserError> {
    let player = CMsgPlayerInfo::decode(bytes).map_err(|_| DemoParserError::MalformedMessage)?;
    Ok(UserInfo {
        is_hltv: player.ishltv(),
        steamid: player.xuid(),
        name: player.name().to_string(),
        userid: player.userid() & 0xff,
    })
}

pub(crate) fn observe_player_userid(evidence: &mut BTreeMap<u64, Option<i32>>, player: &UserInfo) {
    if player.steamid == 0 {
        return;
    }
    let user_id = player.userid & 0xff;
    evidence
        .entry(player.steamid)
        .and_modify(|known| {
            if *known != Some(user_id) {
                *known = None;
            }
        })
        .or_insert(Some(user_id));
}

#[cfg(test)]
mod resource_limit_tests {
    use super::*;

    #[test]
    fn player_userid_evidence_preserves_low_byte_and_rejects_conflicts() {
        let mut evidence = BTreeMap::new();
        let encoded = CMsgPlayerInfo {
            xuid: Some(76_561_198_000_000_001),
            name: Some("one".to_owned()),
            userid: Some(0x12_0007),
            ..CMsgPlayerInfo::default()
        }
        .encode_to_vec();
        let player = parse_userinfo(&encoded).expect("valid CMsgPlayerInfo");

        observe_player_userid(&mut evidence, &player);
        assert_eq!(evidence[&76_561_198_000_000_001], Some(7));

        observe_player_userid(
            &mut evidence,
            &UserInfo {
                steamid: 76_561_198_000_000_001,
                name: "one".to_owned(),
                userid: 8,
                is_hltv: false,
            },
        );
        assert_eq!(evidence[&76_561_198_000_000_001], None);
    }

    #[test]
    fn oversized_snappy_claim_is_rejected_before_output_allocation() {
        let budget = StringTableBudget::new(1_024);
        let error = bounded_string_table_decompress(&[0x81, 0x01], 64, &budget).expect_err("129-byte declared output exceeds limit");

        assert_eq!(
            error,
            DemoParserError::ResourceLimitExceeded {
                resource: "decompressed string-table bytes",
                limit: 64,
                actual: 129,
            }
        );
    }

    #[test]
    fn aggregate_budget_applies_across_individually_valid_blobs() {
        let budget = StringTableBudget::new(3);
        assert!(bounded_string_table_bytes(&[1, 2], 2, &budget).is_ok());
        assert!(matches!(
            bounded_string_table_bytes(&[3, 4], 2, &budget),
            Err(DemoParserError::ResourceLimitExceeded {
                resource: "aggregate string-table bytes",
                limit: 3,
                actual: 4,
            })
        ));
    }

    #[test]
    fn retained_fullpacket_clone_claims_budget_before_allocation() {
        let budget = StringTableBudget::new(3);
        let error = bounded_string_table_bytes(&[1, 2, 3, 4], 8, &budget).expect_err("fullpacket baseline must share the aggregate budget");

        assert_eq!(
            error,
            DemoParserError::ResourceLimitExceeded {
                resource: "aggregate string-table bytes",
                limit: 3,
                actual: 4,
            }
        );
    }
}
