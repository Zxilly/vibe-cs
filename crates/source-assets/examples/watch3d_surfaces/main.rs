//! `cargo run --release -p vibe-cs-source-assets --example watch3d_surfaces -- GAME_DIR MAP_DIR OUT_DIR [MAP...]`
//!
//! Fit small material response functions to an installed map for the existing
//! compact glTF. No images, vertices or other source assets enter the output.
#[path = "../support/actor_texture.rs"]
mod actor_texture;
mod fit;
mod slots;

use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    env, fs,
    path::{Path, PathBuf},
};
use vibe_cs_source_assets::{
    Cs2AssetStore, NativeBlend, NativeMapScene, NativeMaterial, NativeSoftness,
    load_native_map_scene_with_store,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn profile(m: &NativeMaterial, scene: &NativeMapScene) -> Result<Value> {
    let mut fields = json!({
        "ao":m.ambient_occlusion_scale,
        "slope": if let Some((i,..)) = m.normal0 {fit::slope(&scene.textures[i])?} else {1.},
    });
    if let Some(NativeBlend::Height {
        layers,
        new_blending,
        model_tint_amount,
        ..
    }) = &m.blend
    {
        fields["signed"] = json!(new_blending);
        fields["amount"] = json!(model_tint_amount);
        let overlay = m
            .blend_color_overlay
            .map(|o| fit::overlay(&scene.textures[o.texture], o.darkness, o.brightness))
            .transpose()?;
        let mut bands = Vec::new();
        for (i, l) in layers.iter().enumerate() {
            let normal = m
                .surface_layers
                .get(i)
                .filter(|s| {
                    i == 0
                        && s.normal_uv_set == l.uv_set
                        && s.normal_uv
                            .iter()
                            .zip(l.uv)
                            .all(|(a, b)| (a - b).abs() < f32::EPSILON)
                })
                .and_then(|s| s.normal_roughness)
                .map(|n| &scene.textures[n]);
            let [height, mask] = fit::response(
                &scene.textures[l.texture],
                normal,
                &scene.textures[l.height],
                Some(l.tint_mask),
                0,
            )?;
            let levels = l.occlusion.map_or([0., 0.5, 1.], |s| s.levels);
            let multiplier = if let (Some(o), Some(mean)) = (m.blend_color_overlay, overlay) {
                let strength = f64::from(o.layer_strength[i]);
                let [r, g, b] = mean.map(|v| 1. + (v - 1.) * strength);
                [r, g, b, f64::from(o.mask_strength[i])]
            } else {
                [1., 1., 1., 0.]
            };
            bands.push(json!({
                "height":height, "mask":mask, "correct": l.correct,
                "overlay":multiplier,
                "range":[l.height_scale, l.height_zero, l.softness, l.mask_with_height],
                "color":[f32::from(l.model_tint), l.color_overlay, l.color_replace, l.underlying],
                "levels":[levels[0], -(1.0-levels[1]).max(0.0001).log2(), levels[2], f32::from(m.surface_layers.get(i).is_some_and(|s|s.occlusion==Some(l.texture) && s.occlusion_channel.as_u8()==3))],
            }));
        }
        fields["layers"] = Value::Array(bands);
    } else if let (Some(tex), Some(mask)) = (m.texture, m.tint_mask) {
        fields["tint"] =
            json!(fit::response(&scene.textures[tex], None, &scene.textures[mask], None, 0)?[0]);
    }
    if let (
        Some(tex),
        Some(mask),
        Some(NativeBlend::Mask {
            layer2,
            layer1_uv,
            layer2_uv,
            ..
        }),
    ) = (m.texture, m.blend_mask, &m.blend)
    {
        let same = |uv: &[f32; 6]| {
            uv.iter()
                .zip(mask.uv)
                .all(|(a, b)| (a - b).abs() < f32::EPSILON)
        };
        let upper = !same(layer1_uv) && same(layer2_uv);
        let texture = if upper { *layer2 } else { tex };
        let transfer = if upper || same(layer1_uv) {
            fit::response(
                &scene.textures[texture],
                None,
                &scene.textures[mask.texture],
                None,
                mask.channel,
            )?
        } else {
            // A differently tiled mask has no pixel correspondence with either
            // exported layer. Only its mean and the authored softness apply.
            fit::mean_mask(&scene.textures[mask.texture], mask.channel)?
        };
        let softness = match mask.softness {
            NativeSoftness::Constant { value } => value.max(0.02),
            NativeSoftness::PaintAlpha => -1.,
            NativeSoftness::MaskRed => 0.,
        };
        fields["blend"] = json!({"threshold":transfer[0],"red":transfer[1],"upper":upper,"softness":softness,"border":mask.border});
    }
    Ok(fields)
}

fn generate(store: &Cs2AssetStore, maps: &Path, out: &Path, entry: &Value) -> Result<()> {
    let id = entry["id"].as_str().ok_or("missing map id")?;
    let revision = entry["sceneRevision"]
        .as_str()
        .ok_or("missing scene revision")?;
    let mut source = store.map_scene_sources(id)?;
    source.sky = None;
    let scene = load_native_map_scene_with_store(store, &source)?;
    let matched = slots::resolve(&scene, &maps.join(id))?;
    let mut cache = HashMap::new();
    let mut values = Vec::with_capacity(matched.len());
    for index in &matched {
        let Some(i) = index else {
            values.push(Value::Null);
            continue;
        };
        if let std::collections::hash_map::Entry::Vacant(slot) = cache.entry(i) {
            slot.insert(profile(&scene.materials[*i], &scene)?);
        }
        values.push(cache[i].clone());
    }
    let count = matched.iter().flatten().count();
    if count == 0 {
        return Err(format!("{id}: no matching materials").into());
    }
    let mut compressed = GzEncoder::new(Vec::new(), Compression::best());
    serde_json::to_writer(
        &mut compressed,
        &json!({"revision":revision,"materials":values}),
    )?;
    let bytes = compressed.finish()?;
    fs::create_dir_all(out.join(id))?;
    fs::write(
        out.join(id).join(format!("surfaces-{revision}.glbuf")),
        &bytes,
    )?;
    println!(
        "{id}: {count}/{} matched, {} profiles, {} bytes",
        matched.len(),
        cache.len(),
        bytes.len()
    );
    Ok(())
}

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let store = Cs2AssetStore::open(args.next().ok_or("missing CS2 directory")?)?;
    let maps = PathBuf::from(args.next().ok_or("missing map directory")?);
    let out = PathBuf::from(args.next().ok_or("missing output directory")?);
    let only: Vec<_> = args.collect();
    let manifest: Value = serde_json::from_slice(&fs::read(maps.join("manifest.json"))?)?;
    for entry in manifest["maps"].as_array().ok_or("missing map list")? {
        if only.is_empty() || only.iter().any(|name| entry["id"] == *name) {
            generate(&store, &maps, &out, entry)?;
        }
    }
    Ok(())
}
