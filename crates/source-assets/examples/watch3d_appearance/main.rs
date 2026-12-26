//! One local POV appearance per invocation. Read the installation in place,
//! composite the requested item, and pipe draw buffers to the local viewer.
//! The request contains numeric economy data only, never a package path.
#[path = "../support/actor_texture.rs"]
mod actor_texture;
mod surface;

use serde::Deserialize;
use serde_json::json;
use std::io::{self, Read, Write};
use vibe_cs_source_assets::{
    Cs2AssetStore, GloveSpec, NativeSkinnedModel, PaintSpec, StickerSlotSpec,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Paint {
    kit: u32,
    seed: u32,
    wear: f32,
}

impl Paint {
    fn checked(self) -> Result<PaintSpec> {
        if self.kit == 0 || self.seed > 10_000 || !(0.0..=1.0).contains(&self.wear) {
            return Err("invalid paint".into());
        }
        Ok(PaintSpec {
            kit: self.kit,
            seed: self.seed,
            wear: self.wear,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Sticker {
    slot: usize,
    schema_slot: u32,
    id: u32,
    offset_x: f32,
    offset_y: f32,
    scale: f32,
    rotation: f32,
    wear: f32,
}

fn slots(stickers: Vec<Sticker>) -> Result<[Option<StickerSlotSpec>; 5]> {
    let mut slots = [None; 5];
    for s in stickers {
        let dest = slots.get_mut(s.slot).ok_or("invalid sticker slot")?;
        if dest.is_some()
            || s.id == 0
            || ![s.offset_x, s.offset_y, s.scale, s.rotation, s.wear]
                .iter()
                .all(|x| x.is_finite())
        {
            return Err("invalid sticker".into());
        }
        *dest = Some(StickerSlotSpec {
            id: s.id,
            schema_slot: s.schema_slot,
            offset_x: s.offset_x,
            offset_y: s.offset_y,
            scale: s.scale,
            rotation: s.rotation,
            wear: s.wear,
        });
    }
    Ok(slots)
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    Weapon {
        item: u16,
        paint: Option<Paint>,
        stickers: Vec<Sticker>,
    },
    Gloves {
        item: u16,
        agent: u16,
        paint: Paint,
    },
}

impl Request {
    fn render(self, store: &Cs2AssetStore) -> Result<NativeSkinnedModel> {
        match self {
            Self::Weapon {
                item,
                paint,
                stickers,
            } => {
                if paint.is_none() && stickers.is_empty() {
                    return Err("no weapon cosmetics".into());
                }
                Ok(store.load_native_weapon(
                    item,
                    paint.map(Paint::checked).transpose()?,
                    slots(stickers)?,
                    false,
                    None,
                    None,
                    true,
                    None,
                )?)
            }
            Self::Gloves { item, agent, paint } => {
                let glove = GloveSpec {
                    item_def: item,
                    paint: paint.checked()?,
                };
                Ok(store.load_native_agent(agent, None, Some(glove), true)?)
            }
        }
    }
}

// Legacy skins can switch the entire body, including its UVs. Gloves also
// change the topology. Stream the matching vertex layout in Source bind
// space; the browser supplies the skeleton and animation from its GLB.
fn present(model: &NativeSkinnedModel, mut out: impl Write) -> Result<()> {
    let count = model.positions.len();
    let tangents = model.tangents.len() == count;
    if count == 0
        || [
            model.normals.len(),
            model.uvs.len(),
            model.joints.len(),
            model.weights.len(),
        ]
        .iter()
        .any(|&n| n != count)
    {
        return Err("inconsistent vertex streams".into());
    }
    let mut pixels = Vec::new();
    let materials = model
        .materials
        .iter()
        .map(|m| surface::material(m, model, &mut pixels))
        .collect::<Result<Vec<_>>>()?;
    let header = json!({
        "vertices": count, "indices": model.indices.len(), "tangents": tangents,
        "bones": model.bones.iter().map(|bone| &bone.name).collect::<Vec<_>>(),
        "draws": model.draws, "materials": materials
    });
    let mut meta = serde_json::to_vec(&header)?;
    meta.resize(meta.len().next_multiple_of(4), b' ');
    out.write_all(&u32::try_from(meta.len())?.to_le_bytes())?;
    out.write_all(&meta)?;
    for stream in [
        bytemuck::cast_slice(&model.positions),
        bytemuck::cast_slice(&model.normals),
        if tangents {
            bytemuck::cast_slice(&model.tangents)
        } else {
            &[]
        },
        bytemuck::cast_slice(&model.uvs),
        bytemuck::cast_slice(&model.joints),
        bytemuck::cast_slice(&model.weights),
        bytemuck::cast_slice(&model.indices),
    ] {
        out.write_all(stream)?;
    }
    for texture in pixels {
        out.write_all(&texture)?;
    }
    out.flush()?;
    Ok(())
}

fn main() -> Result<()> {
    let root = std::env::args_os()
        .nth(1)
        .ok_or("missing local CS2 installation")?;
    let request: Request = serde_json::from_reader(io::stdin().lock().take(4097))?;
    let model = request.render(&Cs2AssetStore::open(root)?)?;
    present(&model, io::stdout().lock())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_projection_anchor_and_draw_order() {
        let sticker = json!({"id":60, "slot":3,"schemaSlot":6,"offsetX":0.15,"offsetY":0.2,"wear":0.1,"rotation":-90,"scale":1});
        let resolved = slots(serde_json::from_value(json!([sticker])).unwrap()).unwrap();
        assert_eq!(resolved[3].unwrap().schema_slot, 6);
        assert!(resolved[0].is_none());
        let mut bad = sticker.clone();
        bad["slot"] = json!(5);
        for s in [json!([sticker, sticker]), json!([bad])] {
            assert!(slots(serde_json::from_value(s).unwrap()).is_err());
        }
    }
    #[test]
    fn rejects_file_paths_and_out_of_range_wear() {
        assert!(
            serde_json::from_value::<Request>(
                json!({"kind":"weapon","item":7,"stickers":[],"path":"arbitrary"})
            )
            .is_err()
        );
        assert!(
            Paint {
                kit: 2,
                seed: 3,
                wear: 1.1
            }
            .checked()
            .is_err()
        );
    }
}
