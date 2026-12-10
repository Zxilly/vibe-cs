//! Installed-CS2 survey of the actor/weapon surface-feature VMAT parameters
//! (`F_SELF_ILLUM`, `F_CLEARCOAT`, `F_DETAIL_TEXTURE`) read by `surface_features`.

use std::{collections::BTreeMap, fmt::Write as _};

use crate::{Kv3Value, resource::Resource, vpk::VpkArchive};

const KEYS: [&str; 3] = ["SelfIllum", "ClearCoat", "Detail"];

fn show(value: &Kv3Value) -> String {
    match value {
        Kv3Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(show).collect();
            format!("[{}]", parts.join(","))
        }
        Kv3Value::Integer(v) => v.to_string(),
        Kv3Value::Unsigned(v) => v.to_string(),
        Kv3Value::Float(v) => format!("{v}"),
        Kv3Value::String(v) => v.clone(),
        Kv3Value::Bool(v) => v.to_string(),
        other => format!("{other:?}"),
    }
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn survey_surface_feature_params() {
    let root = std::path::PathBuf::from(std::env::var_os("VIBE_CS2_INSTALL").unwrap());
    let vpk = VpkArchive::open(root.join("game/csgo/pak01_dir.vpk")).unwrap();
    let mut report = String::new();
    // (shader, param) -> (count, sample values)
    let mut summary: BTreeMap<(String, String), (usize, BTreeMap<String, usize>)> = BTreeMap::new();
    let paths: Vec<String> = vpk
        .entries()
        .map(|e| e.path().to_owned())
        .filter(|p| {
            p.ends_with(".vmat_c") && (p.starts_with("characters/") || p.starts_with("weapons/"))
        })
        .collect();
    for path in &paths {
        let Ok(bytes) = vpk.read(path) else { continue };
        let Ok(resource) = Resource::parse(&bytes) else {
            continue;
        };
        let Ok(block) = resource.required(*b"DATA") else {
            continue;
        };
        let Ok(data) = crate::decode_kv3(block.data) else {
            continue;
        };
        let shader = data
            .field("m_shaderName")
            .and_then(Kv3Value::string)
            .unwrap_or("?")
            .to_owned();
        let mut hits = Vec::new();
        for (list, field) in [
            ("m_intParams", "m_nValue"),
            ("m_floatParams", "m_flValue"),
            ("m_vectorParams", "m_value"),
            ("m_textureParams", "m_pValue"),
        ] {
            let Ok(Kv3Value::Array(items)) = data.field(list) else {
                continue;
            };
            for item in items {
                let Ok(name) = item.field("m_name").and_then(Kv3Value::string) else {
                    continue;
                };
                let folded = name.to_lowercase().replace('_', "");
                if !KEYS.iter().any(|k| folded.contains(&k.to_lowercase())) {
                    continue;
                }
                let value = item.field(field).map(show).unwrap_or_default();
                hits.push(format!("{name}={value}"));
                let entry = summary
                    .entry((shader.clone(), name.to_owned()))
                    .or_default();
                entry.0 += 1;
                let sample = if list == "m_textureParams" {
                    "<tex>".to_owned()
                } else {
                    value
                };
                *entry.1.entry(sample).or_default() += 1;
            }
        }
        if !hits.is_empty() {
            let _ = writeln!(report, "{path} [{shader}] {}", hits.join(" "));
        }
    }
    let mut out = String::new();
    for ((shader, name), (count, samples)) in &summary {
        let mut top: Vec<_> = samples.iter().collect();
        top.sort_by(|a, b| b.1.cmp(a.1));
        let top: Vec<String> = top
            .iter()
            .take(6)
            .map(|(v, n)| format!("{v}x{n}"))
            .collect();
        let _ = writeln!(out, "{shader} {name} n={count} {}", top.join(" "));
    }
    let dir = root_target();
    std::fs::write(dir.join("vmat_survey_summary.txt"), out).unwrap();
    std::fs::write(dir.join("vmat_survey_materials.txt"), report).unwrap();
}

fn root_target() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target")
}
