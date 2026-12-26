//! Dependency closure and slim item schema builder for `Watch3D` browser-side
//! equipment composition (`sources/` R2 catalog).

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt::Write as _;

use crate::{
    Cs2AssetStore, Kv3Value, Resource, Result, SourceAssetError, VpkArchive,
    cosmetics::{ITEMS_GAME_PATH, ItemSchema, decode_catalog_text, item_schema, parse_key_values},
    decode_kv3,
    map_render::model::{Model, Skinning},
};

const NAMETAG: &str = "weapons/models/shared/nametag/nametag_module.vmdl";
const STATTRAK: &str = "weapons/models/shared/stattrak/stattrak_module.vmdl";
const STATTRAK_KNIFE: &str = "weapons/models/shared/stattrak/stattrak_module_knife.vmdl";
const FALLBACK_CT_MODEL: &str = "agents/models/ctm_sas/ctm_sas.vmdl";
const FALLBACK_T_MODEL: &str = "agents/models/tm_phoenix/tm_phoenix.vmdl";

/// Summary counts from walking CS2's POV cosmetic dependency graph.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Watch3dSourceStats {
    pub weapons: usize,
    pub agents: usize,
    pub gloves: usize,
    pub paint_kits: usize,
    pub stickers: usize,
    pub charms: usize,
    pub missing_entries: Vec<String>,
}

/// Complete set of VPK virtual paths needed by the `Watch3D` WASM compositor.
#[derive(Debug)]
pub struct Watch3dSourcePlan {
    /// Slimmed `scripts/items/items_game.txt` that parses to the identical `ItemSchema`.
    pub slim_items_game: Vec<u8>,
    /// Virtual path -> `Some(max_edge)` for `.vtex_c` textures, `None` for other resources.
    pub files: BTreeMap<String, Option<u32>>,
    pub stats: Watch3dSourceStats,
}

impl Cs2AssetStore {
    /// Walks all CS2 POV weapons, paint kits, first-person agent arms, gloves,
    /// stickers, and charms from `pak01_dir.vpk` and returns every required
    /// virtual path along with its target texture dimension cap.
    pub fn collect_watch3d_sources(
        &self,
        weapon_edge: u32,
        sticker_edge: u32,
    ) -> Result<Watch3dSourcePlan> {
        let package = self
            .package()
            .ok_or_else(|| SourceAssetError::EntryNotFound("pak01_dir.vpk".to_owned()))?;
        let orig_items_bytes = package.read(ITEMS_GAME_PATH)?;
        let orig_kv = parse_key_values(&decode_catalog_text(&orig_items_bytes)?)?;
        let schema = item_schema(&orig_kv)?;
        let slim_items_game = build_slim_items_game(&schema)?;

        let mut collector = Collector {
            package: &package,
            files: BTreeMap::new(),
            visited_docs: HashMap::new(),
            queue: VecDeque::new(),
            missing: BTreeSet::new(),
        };
        let mut stats = Watch3dSourceStats::default();

        // 1. Weapons (HD + legacy bodies + material group overrides)
        let mut weapon_models = BTreeSet::new();
        for item in schema.items.values() {
            if let Some(model) = item.model_player.as_deref()
                && model.starts_with("weapons/models/")
            {
                weapon_models.insert(model.to_owned());
            }
        }
        stats.weapons = weapon_models.len();
        for model_path in &weapon_models {
            collector.visit_weapon_model(model_path, weapon_edge)?;
        }

        // Standard weapon accessories (StatTrak / NameTag)
        for accessory in [NAMETAG, STATTRAK, STATTRAK_KNIFE] {
            collector.visit_shown_model(accessory, weapon_edge)?;
        }

        // 2. First-person agents and gloves
        let mut agent_models = BTreeSet::from([
            FALLBACK_CT_MODEL.to_owned(),
            FALLBACK_T_MODEL.to_owned(),
        ]);
        let mut glove_models = BTreeSet::new();
        for item in schema.items.values() {
            if let Some(model) = item.model_player.as_deref()
                && model.starts_with("agents/models/")
            {
                if model.starts_with("agents/models/shared/arms/") {
                    glove_models.insert(model.to_owned());
                } else {
                    agent_models.insert(model.to_owned());
                }
            }
        }
        stats.agents = agent_models.len();
        stats.gloves = glove_models.len();
        for model_path in &agent_models {
            collector.visit_agent_model(model_path, weapon_edge)?;
        }
        for model_path in &glove_models {
            collector.visit_glove_model(model_path, weapon_edge)?;
        }

        // 3. Paint kits (weapon and glove composite materials)
        for kit in schema.paint_kits.values() {
            if let Some(path) = kit.composite_material_path.as_deref() {
                if collector.enqueue_doc_if_present(path, weapon_edge)? {
                    stats.paint_kits += 1;
                }
            } else {
                let mut found = false;
                for candidate in [
                    format!("weapons/paints/legacy/{}.vcompmat", kit.name),
                    format!("gloves/paints/{}.vcompmat", kit.name),
                ] {
                    if collector.enqueue_doc_if_present(&candidate, weapon_edge)? {
                        found = true;
                    }
                }
                if found {
                    stats.paint_kits += 1;
                }
            }
        }

        // 4. Stickers
        for path in schema.stickers.values() {
            let candidate = format!("stickers/{path}.vmat");
            if collector.enqueue_doc_if_present(&candidate, sticker_edge)? {
                stats.stickers += 1;
            }
        }

        // 5. Charms (keychains)
        let mut charm_models = BTreeSet::new();
        for path in schema.charms.values() {
            charm_models.insert(path.clone());
        }
        for model_path in &charm_models {
            if collector.visit_shown_model(model_path, weapon_edge)? {
                stats.charms += 1;
            }
        }

        // Drain all queued `.vmat_c` and `.vcompmat_c` dependencies recursively.
        collector.drain_queue()?;
        stats.missing_entries = collector.missing.into_iter().collect();

        Ok(Watch3dSourcePlan {
            slim_items_game,
            files: collector.files,
            stats,
        })
    }
}

struct Collector<'a> {
    package: &'a VpkArchive,
    files: BTreeMap<String, Option<u32>>,
    visited_docs: HashMap<String, u32>,
    queue: VecDeque<(String, u32)>,
    missing: BTreeSet<String>,
}

impl Collector<'_> {
    fn record_binary(&mut self, compiled_path: String) {
        self.files.entry(compiled_path).or_insert(None);
    }

    fn record_texture(&mut self, compiled_path: String, max_edge: u32) {
        self.files
            .entry(compiled_path)
            .and_modify(|existing| {
                *existing = Some(existing.map_or(max_edge, |prev| prev.max(max_edge)));
            })
            .or_insert(Some(max_edge));
    }

    fn enqueue_doc_if_present(&mut self, path: &str, max_edge: u32) -> Result<bool> {
        let Some(compiled) = normalize_compiled(path) else {
            return Ok(false);
        };
        if self.package.entry(&compiled)?.is_none() {
            return Ok(false);
        }
        self.record_binary(compiled.clone());
        let needs_visit = self
            .visited_docs
            .get(&compiled)
            .is_none_or(|&prev| max_edge > prev);
        if needs_visit {
            self.visited_docs.insert(compiled.clone(), max_edge);
            self.queue.push_back((compiled, max_edge));
        }
        Ok(true)
    }

    fn enqueue_doc_or_missing(&mut self, path: &str, max_edge: u32) -> Result<()> {
        if !self.enqueue_doc_if_present(path, max_edge)?
            && let Some(compiled) = normalize_compiled(path)
        {
            self.missing.insert(compiled);
        }
        Ok(())
    }

    fn visit_weapon_model(&mut self, model_path: &str, edge: u32) -> Result<()> {
        let Some(compiled) = normalize_compiled(model_path) else {
            return Ok(());
        };
        if self.package.entry(&compiled)?.is_none() {
            self.missing.insert(compiled);
            return Ok(());
        }
        self.record_binary(compiled.clone());
        let bytes = self.package.read(&compiled)?;
        let model = Model::parse(&bytes, Skinning::Read).map_err(|error| {
            SourceAssetError::InvalidResource {
                offset: 0,
                message: format!("{compiled}: {error}"),
            }
        })?;
        let old = mesh_group_mask(&model, "body_legacy");
        let new = mesh_group_mask(&model, "body_hd");
        let bodies = old | new;
        let mut materials = BTreeSet::new();
        for mesh in &model.meshes {
            let include = if bodies == 0 {
                mesh.shown
            } else {
                mesh.groups.is_some_and(|groups| groups & bodies != 0)
            };
            if include {
                for draw in &mesh.draws {
                    materials.insert(draw.material.clone());
                }
            }
        }
        for (_, group_materials) in &model.material_groups {
            for material in group_materials {
                materials.insert(material.clone());
            }
        }
        for material in materials {
            self.enqueue_doc_or_missing(&material, edge)?;
        }
        Ok(())
    }

    fn visit_agent_model(&mut self, model_path: &str, edge: u32) -> Result<()> {
        let Some(compiled) = normalize_compiled(model_path) else {
            return Ok(());
        };
        if self.package.entry(&compiled)?.is_none() {
            return Ok(());
        }
        let bytes = self.package.read(&compiled)?;
        let model = Model::parse(&bytes, Skinning::Read).map_err(|error| {
            SourceAssetError::InvalidResource {
                offset: 0,
                message: format!("{compiled}: {error}"),
            }
        })?;
        let fp_mask = mesh_group_mask(&model, "firstperson_default")
            | mesh_group_mask(&model, "firstperson_hide_default_gloves");
        if fp_mask == 0 {
            return Ok(());
        }
        self.record_binary(compiled);
        let mut materials = BTreeSet::new();
        for mesh in &model.meshes {
            if mesh.groups.is_some_and(|groups| groups & fp_mask != 0) {
                for draw in &mesh.draws {
                    materials.insert(draw.material.clone());
                }
            }
        }
        for material in materials {
            self.enqueue_doc_or_missing(&material, edge)?;
        }
        Ok(())
    }

    fn visit_glove_model(&mut self, model_path: &str, edge: u32) -> Result<()> {
        let Some(compiled) = normalize_compiled(model_path) else {
            return Ok(());
        };
        if self.package.entry(&compiled)?.is_none() {
            return Ok(());
        }
        let bytes = self.package.read(&compiled)?;
        let model = Model::parse(&bytes, Skinning::Read).map_err(|error| {
            SourceAssetError::InvalidResource {
                offset: 0,
                message: format!("{compiled}: {error}"),
            }
        })?;
        let fp_mask = mesh_group_mask(&model, "firstperson_default");
        self.record_binary(compiled);
        let mut materials = BTreeSet::new();
        for mesh in &model.meshes {
            let include = if fp_mask != 0 {
                mesh.groups.is_some_and(|groups| groups & fp_mask != 0)
            } else {
                mesh.shown
            };
            if include {
                for draw in &mesh.draws {
                    materials.insert(draw.material.clone());
                }
            }
        }
        for material in materials {
            self.enqueue_doc_or_missing(&material, edge)?;
        }
        Ok(())
    }

    fn visit_shown_model(&mut self, model_path: &str, edge: u32) -> Result<bool> {
        let Some(compiled) = normalize_compiled(model_path) else {
            return Ok(false);
        };
        if self.package.entry(&compiled)?.is_none() {
            return Ok(false);
        }
        self.record_binary(compiled.clone());
        let bytes = self.package.read(&compiled)?;
        let model = Model::parse(&bytes, Skinning::Read).map_err(|error| {
            SourceAssetError::InvalidResource {
                offset: 0,
                message: format!("{compiled}: {error}"),
            }
        })?;
        let mut materials = BTreeSet::new();
        for mesh in model.meshes.iter().filter(|mesh| mesh.shown) {
            for draw in &mesh.draws {
                materials.insert(draw.material.clone());
            }
        }
        for material in materials {
            self.enqueue_doc_or_missing(&material, edge)?;
        }
        Ok(true)
    }

    fn drain_queue(&mut self) -> Result<()> {
        while let Some((doc_path, edge)) = self.queue.pop_front() {
            let bytes = self.package.read(&doc_path)?;
            let resource = Resource::parse(&bytes)?;
            let Some(data_block) = resource.unique(*b"DATA")? else {
                continue;
            };
            let Ok(kv3) = decode_kv3(data_block.data) else {
                continue;
            };
            let mut refs = Vec::new();
            collect_kv3_refs(&kv3, &mut refs);
            for reference in refs {
                let Some(compiled) = normalize_compiled(&reference) else {
                    continue;
                };
                if compiled.ends_with(".vtex_c") {
                    if self.package.entry(&compiled)?.is_some() {
                        self.record_texture(compiled, edge);
                    } else {
                        self.missing.insert(compiled);
                    }
                } else if compiled.ends_with(".vmat_c") || compiled.ends_with(".vcompmat_c") {
                    self.enqueue_doc_if_present(&compiled, edge)?;
                }
            }
        }
        Ok(())
    }
}

fn mesh_group_mask(model: &Model, name: &str) -> u64 {
    model
        .mesh_groups
        .iter()
        .take(64)
        .position(|group| {
            group
                .rsplit_once("#&")
                .map_or(group.as_str(), |(_, label)| label)
                == name
        })
        .map_or(0, |index| 1 << index)
}

fn has_ext(path: &str, exts: &[&str]) -> bool {
    std::path::Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| exts.iter().any(|candidate| ext.eq_ignore_ascii_case(candidate)))
}

fn normalize_compiled(raw: &str) -> Option<String> {
    let trimmed = raw.trim().replace('\\', "/");
    let trimmed = trimmed.trim_start_matches("./").trim_start_matches('/');
    if trimmed.is_empty() || trimmed.len() > 1000 || !trimmed.is_ascii() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.split('/').any(|part| part.is_empty() || part == "." || part == "..") {
        return None;
    }
    if has_ext(&lower, &["vmdl_c", "vmat_c", "vcompmat_c", "vtex_c"]) {
        Some(lower)
    } else if has_ext(&lower, &["vmdl", "vmat", "vcompmat", "vtex"]) {
        Some(format!("{lower}_c"))
    } else {
        None
    }
}

fn collect_kv3_refs(value: &Kv3Value, out: &mut Vec<String>) {
    match value {
        Kv3Value::String(text) => {
            if has_ext(
                text.trim(),
                &["vtex", "vtex_c", "vmat", "vmat_c", "vcompmat", "vcompmat_c"],
            ) {
                out.push(text.clone());
            }
        }
        Kv3Value::Array(items) => {
            for item in items {
                collect_kv3_refs(item, out);
            }
        }
        Kv3Value::Object(entries) => {
            for entry in entries.values() {
                collect_kv3_refs(entry, out);
            }
        }
        _ => {}
    }
}

fn kv_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

fn build_slim_items_game(schema: &ItemSchema) -> Result<Vec<u8>> {
    let mut out = String::with_capacity(512 * 1024);
    out.push_str("\"items_game\"\n{\n\"prefabs\"\n{\n}\n\"items\"\n{\n");
    for (id, item) in &schema.items {
        let _ = writeln!(out, "\"{id}\"\n{{");
        let _ = writeln!(out, "\"name\" \"{}\"", kv_escape(&item.name));
        if let Some(model) = &item.model_player {
            let _ = writeln!(out, "\"model_player\" \"{}\"", kv_escape(model));
        }
        if let Some(ext) = &item.animation_extension {
            let _ = writeln!(
                out,
                "\"visuals\"\n{{\n\"player_animation_extension\" \"{}\"\n}}",
                kv_escape(ext)
            );
        }
        out.push_str("}\n");
    }
    out.push_str("}\n\"paint_kits\"\n{\n");
    for (id, kit) in &schema.paint_kits {
        let _ = writeln!(out, "\"{id}\"\n{{");
        let _ = writeln!(out, "\"name\" \"{}\"", kv_escape(&kit.name));
        if kit.use_legacy_model {
            out.push_str("\"use_legacy_model\" \"1\"\n");
        }
        if let Some(path) = &kit.composite_material_path {
            let _ = writeln!(out, "\"composite_material_path\" \"{}\"", kv_escape(path));
        }
        let _ = writeln!(out, "\"wear_remap_min\" \"{}\"", kit.wear_remap_min);
        let _ = writeln!(out, "\"wear_remap_max\" \"{}\"", kit.wear_remap_max);
        out.push_str("}\n");
    }
    out.push_str("}\n\"sticker_kits\"\n{\n");
    for (id, material) in &schema.stickers {
        let _ = writeln!(
            out,
            "\"{id}\"\n{{\n\"sticker_material\" \"{}\"\n}}",
            kv_escape(material)
        );
    }
    out.push_str("}\n\"keychain_definitions\"\n{\n");
    for (id, model) in &schema.charms {
        let _ = writeln!(
            out,
            "\"{id}\"\n{{\n\"pedestal_display_model\" \"{}\"\n}}",
            kv_escape(model)
        );
    }
    out.push_str("}\n}\n");

    // Verify the slim schema parses back to the exact original ItemSchema.
    let reparsed = item_schema(&parse_key_values(&out)?)?;
    if reparsed != *schema {
        return Err(SourceAssetError::InvalidResource {
            offset: 0,
            message: "slim items_game round-trip mismatch".to_owned(),
        });
    }
    Ok(out.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cosmetics::{SchemaItem, SchemaPaintKit};

    #[test]
    fn slim_items_game_round_trips_identically() {
        let mut schema = ItemSchema::default();
        schema.items.insert(
            7,
            SchemaItem {
                name: "weapon_ak47".to_owned(),
                model_player: Some("weapons/models/ak47/weapon_rif_ak47.vmdl".to_owned()),
                animation_extension: Some("ak".to_owned()),
            },
        );
        schema.paint_kits.insert(
            0,
            SchemaPaintKit {
                name: "default".to_owned(),
                use_legacy_model: false,
                composite_material_path: None,
                wear_remap_min: 0.06,
                wear_remap_max: 0.8,
            },
        );
        schema.paint_kits.insert(
            282,
            SchemaPaintKit {
                name: "cu_ak47_cobra".to_owned(),
                use_legacy_model: true,
                composite_material_path: Some("weapons/paints/legacy/cu_ak47_cobra.vcompmat".to_owned()),
                wear_remap_min: 0.1,
                wear_remap_max: 0.7,
            },
        );
        schema
            .stickers
            .insert(60, "katowice2014/ibuypower_holo".to_owned());
        schema.charms.insert(
            37,
            "weapons/keychains/kc_missinglink/kc_missinglink.vmdl".to_owned(),
        );

        let bytes = build_slim_items_game(&schema).unwrap();
        let reparsed = item_schema(&parse_key_values(std::str::from_utf8(&bytes).unwrap()).unwrap()).unwrap();
        assert_eq!(reparsed, schema);
    }
}
