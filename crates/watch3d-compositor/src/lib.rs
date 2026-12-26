//! Compose one first-person or third-person appearance in the replay worker
//! from numeric economy data.
#[path = "../../source-assets/examples/support/actor_texture.rs"]
mod actor_texture;
mod surface;
#[cfg(target_arch = "wasm32")]
mod wasm;

use serde::Deserialize;
use serde_json::json;
use std::cell::RefCell;
use vibe_cs_source_assets::{
    CharmSpec, Cs2AssetStore, GloveSpec, NativeActorBone, NativeSkinnedModel, PaintSpec,
    StickerSlotSpec, WORLD_POSE_PATH, Watch3dWorldPose, WorldBakedGeometry,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const MAX_REQUEST: usize = 4096;
const MAX_OUTPUT: usize = 192 * 1024 * 1024;

thread_local! {
    static WORLD_POSE: RefCell<Option<Watch3dWorldPose>> = const { RefCell::new(None) };
}

fn load_world_pose(store: &Cs2AssetStore) -> Result<Watch3dWorldPose> {
    if let Some(pose) = WORLD_POSE.with_borrow(Clone::clone) {
        return Ok(pose);
    }
    let bytes = store.read_actor_entry(WORLD_POSE_PATH)?;
    let pose: Watch3dWorldPose = serde_json::from_slice(&bytes)?;
    WORLD_POSE.set(Some(pose.clone()));
    Ok(pose)
}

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
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Charm {
    id: u32,
    seed: u32,
    sticker_id: Option<u32>,
    anchor: Option<[f32; 3]>,
}

impl Charm {
    fn spec(self) -> Option<CharmSpec> {
        (self.id != 0).then_some(CharmSpec {
            id: self.id,
            seed: self.seed,
            sticker_id: self.sticker_id.filter(|&id| id != 0),
            anchor: self.anchor,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorldGlove {
    item: u16,
    paint: Paint,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    Weapon {
        item: u16,
        paint: Option<Paint>,
        stickers: Vec<Sticker>,
        charm: Option<Charm>,
    },
    Gloves {
        item: u16,
        agent: u16,
        paint: Paint,
    },
    WorldAgent {
        agent: u16,
        glove: Option<WorldGlove>,
    },
    WorldWeapon {
        item: u16,
        paint: Option<Paint>,
        stickers: Vec<Sticker>,
    },
}

impl Request {
    fn render(self, store: &Cs2AssetStore) -> Result<Appearance> {
        match self {
            Self::Weapon {
                item,
                paint,
                stickers,
                charm,
            } => {
                let charm = charm.and_then(Charm::spec);
                if paint.is_none() && stickers.is_empty() && charm.is_none() {
                    return Err("no weapon cosmetics".into());
                }
                let paint = paint.map(Paint::checked).transpose()?;
                let stickers = slots(stickers)?;
                let load = |attachment| {
                    prepare(
                        store.load_native_weapon(
                            item, paint, stickers, false, None, attachment, true, None,
                        )?,
                        true,
                    )
                };
                if charm.is_some()
                    && let Ok(equipped) = load(charm)
                {
                    return Ok(equipped);
                }
                load(None)
            }
            Self::Gloves { item, agent, paint } => {
                let glove = GloveSpec {
                    item_def: item,
                    paint: paint.checked()?,
                };
                prepare(
                    store.load_native_agent(agent, None, Some(glove), true)?,
                    false,
                )
            }
            Self::WorldAgent { agent, glove } => {
                let pose = load_world_pose(store)?;
                let glove = glove
                    .map(|g| {
                        Ok::<_, Box<dyn std::error::Error>>(GloveSpec {
                            item_def: g.item,
                            paint: g.paint.checked()?,
                        })
                    })
                    .transpose()?;
                let model = store.load_native_agent(agent, None, glove, false)?;
                let baked = pose.bake_agent(&model);
                prepare_world(model, baked, false)
            }
            Self::WorldWeapon {
                item,
                paint,
                stickers,
            } => {
                let pose = load_world_pose(store)?;
                let paint = paint.map(Paint::checked).transpose()?;
                let stickers = slots(stickers)?;
                let model = store
                    .load_native_weapon(item, paint, stickers, false, None, None, false, None)?;
                let baked = pose.bake_weapon(&model, item);
                prepare_world(model, baked, true)
            }
        }
    }
}

struct Appearance {
    model: NativeSkinnedModel,
    meta: Vec<u8>,
    pixels: Vec<Vec<u8>>,
    skinned: bool,
}

fn source_to_gltf([x, y, z]: [f32; 3]) -> [f32; 3] {
    [x, z, -y]
}

fn charm_mount(bones: &[NativeActorBone]) -> Result<Option<serde_json::Value>> {
    let Some((index, bone)) = bones
        .iter()
        .enumerate()
        .find(|(_, bone)| bone.name == "vibe_charm_swing")
    else {
        return Ok(None);
    };
    let parent = bone
        .parent
        .filter(|&i| i < index)
        .ok_or("missing charm mount")?;
    Ok(Some(
        json!({ "index": index, "parent": parent, "bind": bone.bind }),
    ))
}

fn cross([ax, ay, az]: [f32; 3], [bx, by, bz]: [f32; 3]) -> [f32; 3] {
    [ay * bz - az * by, az * bx - ax * bz, ax * by - ay * bx]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn fill_tangents(
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    uvs: &[[f32; 2]],
    indices: &[u32],
    tangents: &mut [[f32; 4]],
) {
    let Some(start) = tangents.iter().position(|t| t[3] == 0.0) else {
        return;
    };
    let mut frames = vec![([0.0; 3], [0.0; 3]); tangents.len() - start];
    for tri in indices.as_chunks::<3>().0 {
        let vertices = tri.map(|i| i as usize);
        if vertices.iter().all(|&i| i < start) {
            continue;
        }
        let [origin, first, second] = vertices;
        let du = uvs[first][0] - uvs[origin][0];
        let dv = uvs[first][1] - uvs[origin][1];
        let su = uvs[second][0] - uvs[origin][0];
        let sv = uvs[second][1] - uvs[origin][1];
        let det = du * sv - dv * su;
        if det.abs() < 1e-12 {
            continue;
        }
        for i in vertices {
            if tangents[i][3] != 0.0 {
                continue;
            }
            let (tangent, bitangent) = &mut frames[i - start];
            for axis in 0..3 {
                let a = positions[first][axis] - positions[origin][axis];
                let b = positions[second][axis] - positions[origin][axis];
                tangent[axis] += (sv * a - dv * b) / det;
                bitangent[axis] += (du * b - su * a) / det;
            }
        }
    }
    for (offset, (direction, bitangent)) in frames.into_iter().enumerate() {
        let i = start + offset;
        if tangents[i][3] != 0.0 {
            continue;
        }
        let normal = normals[i];
        let mut tangent = cross(cross(normal, direction), normal);
        if dot(tangent, tangent) < 1e-12 {
            let axis = if normal[2].abs() < 0.9 {
                [0., 0., 1.]
            } else {
                [0., 1., 0.]
            };
            tangent = cross(axis, normal);
        }
        let sign = if dot(cross(normal, tangent), bitangent) < 0. {
            -1.
        } else {
            1.
        };
        let length = dot(tangent, tangent).sqrt();
        let [x, y, z] = if length > 0.0 {
            tangent.map(|v| v / length)
        } else {
            [1., 0., 0.]
        };
        tangents[i] = [x, y, z, sign];
    }
}

fn prepare(mut model: NativeSkinnedModel, is_weapon: bool) -> Result<Appearance> {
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
    if tangents {
        fill_tangents(
            &model.positions,
            &model.normals,
            &model.uvs,
            &model.indices,
            &mut model.tangents,
        );
    }
    let mut pixels = Vec::new();
    let materials = surface::materials(&mut model, &mut pixels, is_weapon)?;
    let header = json!({
        "vertices": count, "indices": model.indices.len(), "tangents": tangents,
        "bones": model.bones.iter().map(|bone| &bone.name).collect::<Vec<_>>(),
        "charm": charm_mount(&model.bones)?,
        "draws": model.draws, "materials": materials
    });
    let mut meta = serde_json::to_vec(&header)?;
    meta.resize(meta.len().next_multiple_of(4), b' ');
    Ok(Appearance {
        model,
        meta,
        pixels,
        skinned: true,
    })
}

fn prepare_world(
    mut model: NativeSkinnedModel,
    baked: WorldBakedGeometry,
    is_weapon: bool,
) -> Result<Appearance> {
    let count = baked.positions.len();
    if count == 0 || baked.normals.len() != count || model.uvs.len() != count {
        return Err("inconsistent world vertex streams".into());
    }
    model.positions = baked.positions.into_iter().map(source_to_gltf).collect();
    model.normals = baked.normals.into_iter().map(source_to_gltf).collect();
    model.tangents.clear();
    let mut pixels = Vec::new();
    let materials = surface::materials(&mut model, &mut pixels, is_weapon)?;
    let header = json!({
        "vertices": count, "indices": model.indices.len(), "tangents": false,
        "world": {
            "min": baked.min,
            "max": baked.max,
            "dimensions": baked.dimensions,
            "hand": baked.hand,
        },
        "draws": model.draws, "materials": materials
    });
    let mut meta = serde_json::to_vec(&header)?;
    meta.resize(meta.len().next_multiple_of(4), b' ');
    Ok(Appearance {
        model,
        meta,
        pixels,
        skinned: false,
    })
}

/// Produce an `AppearanceMesh` or static `WorldMesh` buffer for a weapon,
/// pair of gloves, or third-person agent/weapon.
///
/// # Errors
/// Returns an error for invalid requests or unavailable item resources.
pub fn compose(store: &Cs2AssetStore, request: &[u8]) -> Result<Vec<u8>> {
    if request.len() > MAX_REQUEST {
        return Err("appearance request too large".into());
    }
    let Appearance {
        mut model,
        meta,
        pixels,
        skinned,
    } = serde_json::from_slice::<Request>(request)?.render(store)?;
    model.textures.clear();
    let length = u32::try_from(meta.len())?.to_le_bytes();
    let streams: [&[u8]; 9] = [
        &length,
        &meta,
        bytemuck::cast_slice(&model.positions),
        bytemuck::cast_slice(&model.normals),
        if skinned && model.tangents.len() == model.positions.len() {
            bytemuck::cast_slice(&model.tangents)
        } else {
            &[]
        },
        bytemuck::cast_slice(&model.uvs),
        if skinned {
            bytemuck::cast_slice(&model.joints)
        } else {
            &[]
        },
        if skinned {
            bytemuck::cast_slice(&model.weights)
        } else {
            &[]
        },
        bytemuck::cast_slice(&model.indices),
    ];
    let size =
        streams.iter().map(|s| s.len()).sum::<usize>() + pixels.iter().map(Vec::len).sum::<usize>();
    if size > MAX_OUTPUT {
        return Err("appearance exceeds worker buffer limit".into());
    }
    let mut out = Vec::new();
    out.try_reserve_exact(size)?;
    for stream in streams {
        out.extend_from_slice(stream);
    }
    for texture in pixels {
        out.extend_from_slice(&texture);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reconstructs_mirrored_and_degenerate_uvs_without_overwriting_the_weapon() {
        let mut tangents = [[0.; 4]; 6];
        tangents[0] = [0., 1., 0., -1.];
        let positions = [
            [0., 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [0., 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
        ];
        let normals = [[0., 0., 1.]; 6];
        let uvs = [[0., 0.], [1., 0.], [0., -1.], [0., 0.], [0., 0.], [0., 0.]];
        fill_tangents(
            &positions,
            &normals,
            &uvs,
            &[0, 1, 2, 3, 4, 5],
            &mut tangents,
        );
        assert_eq!(
            tangents[0].map(f32::to_bits),
            [0., 1., 0., -1.].map(f32::to_bits)
        );
        assert!(tangents[1][0] > 0.99 && tangents[1][3] < 0.);
        for [x, y, z, sign] in tangents {
            assert!((x * x + y * y + z * z - 1.).abs() < 1e-6);
            assert!(z.abs() < 1e-6 && sign.abs() > 0.99);
        }
    }

    #[test]
    fn display_case_is_independent_of_weapon_slots() {
        let request = serde_json::from_value::<Request>(json!({
            "kind":"weapon", "item":7, "stickers":[],
            "charm":{"id":37, "seed":0, "anchor":[6.5,0.75,1.125], "stickerId":1771}
        }))
        .unwrap();
        let Request::Weapon {
            charm: Some(charm), ..
        } = request
        else {
            panic!()
        };
        assert_eq!(
            charm.spec(),
            Some(CharmSpec {
                id: 37,
                seed: 0,
                sticker_id: Some(1771),
                anchor: Some([6.5, 0.75, 1.125]),
            })
        );
    }

    #[test]
    fn parses_world_agent_and_world_weapon_requests() {
        let agent = serde_json::from_value::<Request>(json!({
            "kind": "worldagent",
            "agent": 5105,
            "glove": { "item": 5030, "paint": { "kit": 10048, "seed": 123, "wear": 0.15 } }
        }))
        .unwrap();
        assert!(matches!(
            agent,
            Request::WorldAgent {
                agent: 5105,
                glove: Some(_)
            }
        ));
        let weapon = serde_json::from_value::<Request>(json!({
            "kind": "worldweapon",
            "item": 7,
            "paint": { "kit": 282, "seed": 583, "wear": 0.25 },
            "stickers": []
        }))
        .unwrap();
        assert!(matches!(weapon, Request::WorldWeapon { item: 7, .. }));
    }

    #[test]
    fn accessory_preserves_its_own_pivot_relative_to_the_receiver() {
        let joint = |name: &str, parent| NativeActorBone {
            name: name.to_owned(),
            parent,
            bind: vibe_cs_source_assets::NativeBoneTransform::default(),
        };
        let mut rig = [
            joint("weapon", None),
            joint("weapon_offset", Some(0)),
            joint("vibe_charm_swing", Some(1)),
        ];
        rig[2].bind.translation = [4., 0.75, -1.75];
        assert_eq!(
            charm_mount(&rig).unwrap(),
            Some(json!({
                "index": 2, "parent": 1, "bind": rig[2].bind
            }))
        );
        assert!(charm_mount(&rig[..2]).unwrap().is_none());
        assert!(charm_mount(&[joint("vibe_charm_swing", None)]).is_err());
    }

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
