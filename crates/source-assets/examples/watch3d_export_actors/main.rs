//! Pack supplied static glTF scenes: `watch3d_export_actors <input-dir> [output-dir]`.
//! Inputs: ct.gltf, t.gltf and weapons/<id>.gltf, one external buffer and PNGs each.
//! Bake transforms in Source units (+X forward, glTF +Y up). Put an empty root node
//! named `hand` at the attachment point. Only supplied models enter the manifest.

use std::{collections::BTreeMap, error::Error, fs, io::Cursor, path::Path};

use serde_json::{Value, json};

mod geometry;
#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const LIMIT: usize = 25 * 1024 * 1024;
const ITEMS: &[&str] = &[
    "awp",
    "ak47",
    "m4a1",
    "m4a1_silencer",
    "usp_silencer",
    "glock",
    "deagle",
    "famas",
    "galilar",
    "mp9",
    "mac10",
    "knife",
    "c4",
    "smokegrenade",
    "flashbang",
    "hegrenade",
    "molotov",
    "incgrenade",
];

fn index(value: &Value) -> Result<usize> {
    Ok(usize::try_from(
        value.as_u64().ok_or("invalid index or length")?,
    )?)
}

fn array(value: &Value) -> Result<&[Value]> {
    Ok(value.as_array().ok_or("missing array")?)
}

fn read_resource(dir: &Path, object: &mut Value) -> Result<Vec<u8>> {
    let uri = object
        .as_object_mut()
        .and_then(|obj| obj.remove("uri"))
        .ok_or("missing URI")?;
    let path = dir
        .join(uri.as_str().ok_or("expected external URI")?)
        .canonicalize()?;
    if !path.starts_with(dir) || fs::metadata(&path)?.len() > LIMIT as u64 {
        return Err("resource outside asset folder or oversized".into());
    }
    Ok(fs::read(path)?)
}

fn pad(bytes: &mut Vec<u8>, fill: u8) {
    bytes.resize(bytes.len().next_multiple_of(4), fill);
}

fn pack(file: &Path, path: &str) -> Result<(Value, Vec<u8>)> {
    let dir = file
        .parent()
        .ok_or("missing asset folder")?
        .canonicalize()?;
    let mut doc: Value = serde_json::from_slice(&fs::read(file)?)?;
    if doc["asset"]["version"] != "2.0" || array(&doc["buffers"])?.len() != 1 {
        return Err("expected glTF 2.0 with one buffer".into());
    }
    let mut bin = read_resource(&dir, &mut doc["buffers"][0])?;
    if bin.len() != index(&doc["buffers"][0]["byteLength"])? {
        return Err("incorrect buffer length".into());
    }
    let entry = geometry::inspect(&doc, &bin, path)?;
    for i in 0..array(&doc["images"])?.len() {
        let bytes = read_resource(&dir, &mut doc["images"][i])?;
        let mut decoder = png::Decoder::new(Cursor::new(&bytes)).read_info()?;
        let size = decoder
            .output_buffer_size()
            .filter(|n| *n <= 64 * 1024 * 1024)
            .ok_or("oversized PNG")?;
        decoder.next_frame(&mut vec![0; size])?;
        pad(&mut bin, 0);
        if bin.len() + bytes.len() >= LIMIT {
            return Err("asset exceeds budget".into());
        }
        let views = doc["bufferViews"]
            .as_array_mut()
            .ok_or("missing bufferViews")?;
        let view = views.len();
        views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len()}));
        doc["images"][i]["bufferView"] = json!(view);
        doc["images"][i]["mimeType"] = json!("image/png");
        bin.extend(bytes);
    }
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    let mut json = serde_json::to_vec(&doc)?;
    pad(&mut json, b' ');
    pad(&mut bin, 0);
    let length = 28 + json.len() + bin.len();
    let mut glb = Vec::with_capacity(length);
    glb.extend(b"glTF");
    glb.extend(2u32.to_le_bytes());
    glb.extend(u32::try_from(length)?.to_le_bytes());
    for (tag, chunk) in [(b"JSON", json), (b"BIN\0", bin)] {
        glb.extend(u32::try_from(chunk.len())?.to_le_bytes());
        glb.extend(tag);
        glb.extend(chunk);
    }
    Ok((entry, glb))
}

fn export(input: &Path, output: &Path) -> Result<()> {
    let mut manifest = BTreeMap::new();
    let mut files = Vec::new();
    let mut total = 0;
    for key in ["ct", "t"].into_iter().chain(ITEMS.iter().copied()) {
        let folder = if matches!(key, "ct" | "t") {
            ""
        } else {
            "weapons/"
        };
        let file = input.join(format!("{folder}{key}.gltf"));
        if !file.try_exists()? {
            continue;
        }
        let name = format!("{folder}{key}.glb");
        let (entry, glb) = pack(&file, &format!("/actors/{name}"))
            .map_err(|err| format!("{}: {err}", file.display()))?;
        total += glb.len();
        if total >= LIMIT {
            return Err("actor pack exceeds 25 MiB".into());
        }
        manifest.insert(key, entry);
        files.push((name, glb));
    }
    if files.is_empty() {
        return Err("no input glTF files found".into());
    }
    fs::create_dir_all(output.join("weapons"))?;
    for (name, bytes) in files {
        fs::write(output.join(name), bytes)?;
    }
    fs::write(
        output.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    println!("Packed {} models ({total} bytes)", manifest.len());
    Ok(())
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let input = args
        .next()
        .ok_or("usage: watch3d_export_actors <input-dir> [output-dir]")?;
    let output = args.next().map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/watch3d/public/actors"),
        Into::into,
    );
    export(Path::new(&input), &output)
}
