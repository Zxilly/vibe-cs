use std::io::Cursor;

use vibe_cs_source_assets::{
    Encoding, NativeActorBone, NativeActorDraw, NativeActorMaterial, NativeAlphaMode,
    NativeAnimationKit, NativeBoneTransform, NativeClassClip, NativeKitSkeleton, NativeMip,
    NativeModelRole, NativeMotion, NativePoseClass, NativeSkinnedModel, NativeTexture,
    NativeWeaponEntry,
};

use super::*;

fn sample_material(albedo: Option<usize>) -> NativeActorMaterial {
    NativeActorMaterial {
        albedo,
        normal: None,
        normal_roughness_in_blue: false,
        ao: None,
        ao_channel: 0,
        roughness_metalness: None,
        metalness_range: [0.0, 0.0],
        metalness_transition_bias: 2.0,
        metal_from_albedo_alpha: false,
        cloth_sheen: None,
        skin_sss: None,
        anisotropic_gloss: None,
        spherical_anisotropy: None,
        hair: false,
        hair_gloss: [0.0; 3],
        hair_mask: None,
        pearlescent_scale: 0.0,
        eyeballs: None,
        distance_contrast: None,
        self_illum: None,
        detail: None,
        alpha_mode: NativeAlphaMode::Opaque,
        alpha_cutout: false,
        alpha_cutoff: 0.5,
        additive: false,
        unlit: false,
        two_sided: false,
        metalness: 0.1,
        reflectance: 0.04,
        tint: [1.0, 1.0, 1.0, 1.0],
        linear_tint: [1.0, 1.0, 1.0],
        ironsight_opacity: None,
        label: None,
        sticker_finishes: Vec::new(),
    }
}

fn sample_model() -> NativeSkinnedModel {
    let tex = NativeTexture {
        encoding: Encoding::Rgba8,
        linear: false,
        mips: vec![NativeMip {
            width: 2,
            height: 2,
            data: vec![
                255, 0, 0, 255, 0, 255, 0, 255, //
                0, 0, 255, 255, 255, 255, 255, 255,
            ],
        }],
    };
    NativeSkinnedModel {
        ao_capsules: Vec::new(),
        twist_constraints: Vec::new(),
        role: NativeModelRole::ThirdPerson,
        model_path: "agents/models/ctm_sas/ctm_sas.vmdl".to_owned(),
        rig: None,
        attachments: Vec::new(),
        bones: vec![NativeActorBone {
            name: "root".to_owned(),
            parent: None,
            bind: NativeBoneTransform::IDENTITY,
        }],
        inverse_binds: vec![[
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ]],
        positions: vec![[-5.0, -4.0, 2.0], [6.0, 3.0, 2.0], [0.0, 0.0, 74.0]],
        sss_curvatures: vec![None; 3],
        normals: vec![[0.0, 0.0, 1.0]; 3],
        tangents: Vec::new(),
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]],
        uvs2: Vec::new(),
        joints: vec![[0, 0, 0, 0]; 3],
        weights: vec![[255, 0, 0, 0]; 3],
        indices: vec![0, 1, 2],
        draws: vec![NativeActorDraw {
            first_index: 0,
            index_count: 3,
            material: 0,
        }],
        materials: vec![sample_material(Some(0))],
        textures: vec![tex],
        thrown_bones: Vec::new(),
        attach_inv_bind: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ],
    }
}

fn sample_kit() -> NativeAnimationKit {
    let bind = vec![
        NativeBoneTransform::IDENTITY,
        NativeBoneTransform {
            rotation: [0.0, 0.0, 0.0, 1.0],
            translation: [12.0, -5.0, 53.0],
            scale: 1.0,
        },
    ];
    NativeAnimationKit {
        skeletons: vec![NativeKitSkeleton {
            path: "animation/skeletons/characters/worldmodel.vnmskel".to_owned(),
            names: vec!["root".to_owned(), "wpn".to_owned()],
            parents: vec![None, Some(0)],
            bind: bind.clone(),
            secondary_mounts: BTreeMap::new(),
        }],
        class_clips: vec![NativeClassClip {
            name: "idle_rifle".to_owned(),
            class: NativePoseClass::Rifle,
            motion: NativeMotion::Idle,
            direction: None,
            duration: 1.0,
            fps: 30.0,
            speed: None,
            frames: vec![bind],
            secondary: Vec::new(),
            events: Vec::new(),
        }],
        deltas: Vec::new(),
        action_clips: BTreeMap::new(),
        weapons: Vec::new(),
        transition_durations: Default::default(),
    }
}

#[test]
fn bakes_agent_grounds_feet_and_encodes_valid_glb_with_png() -> Result<()> {
    let model = sample_model();
    let kit = sample_kit();
    let baked = pose::bake_agent(&model, &kit);
    let (entry, glb_bytes) = glb::encode_model(&model, &baked, "/actors/ct.glb")?;

    // Feet grounded at z = 0, height = 72, hand shifted by -min_z (-2).
    assert_eq!(entry["path"], "/actors/ct.glb");
    assert_eq!(entry["min"], json!([-5.0, -4.0, 0.0]));
    assert_eq!(entry["max"], json!([6.0, 3.0, 72.0]));
    assert_eq!(entry["dimensions"], json!([11.0, 7.0, 72.0]));
    assert_eq!(entry["hand"], json!([12.0, -5.0, 51.0]));

    // Verify GLB header and chunk framing.
    let word = |at: usize| u32::from_le_bytes(glb_bytes[at..at + 4].try_into().unwrap()) as usize;
    assert_eq!(&glb_bytes[..4], b"glTF");
    assert_eq!(word(4), 2);
    assert_eq!(word(8), glb_bytes.len());
    assert_eq!(&glb_bytes[16..20], b"JSON");
    let json_end = 20 + word(12);
    let doc: Value = serde_json::from_slice(&glb_bytes[20..json_end])?;
    assert_eq!(&glb_bytes[json_end + 4..json_end + 8], b"BIN\0");
    assert_eq!(json_end + 8 + word(json_end), glb_bytes.len());

    // Verify embedded PNG decodes back to 2x2 RGBA.
    let image = &doc["images"][0];
    assert_eq!(image["mimeType"], "image/png");
    let view = &doc["bufferViews"][index(&image["bufferView"])?];
    let start = json_end + 8 + index(&view["byteOffset"])?;
    let len = index(&view["byteLength"])?;
    assert_eq!(start % 4, 0);
    let png_slice = &glb_bytes[start..start + len];
    assert_eq!(&png_slice[..8], b"\x89PNG\r\n\x1a\n");
    let decoder = png::Decoder::new(Cursor::new(png_slice));
    let reader = decoder.read_info()?;
    assert_eq!(reader.info().width, 2);
    assert_eq!(reader.info().height, 2);
    Ok(())
}

#[test]
fn canonical_weapon_id_deduplicates_and_filters() {
    assert_eq!(canonical_weapon_id("weapon_ak47").as_deref(), Some("ak47"));
    assert_eq!(
        canonical_weapon_id("weapon_m4a1_silencer").as_deref(),
        Some("m4a1_silencer")
    );
    assert_eq!(
        canonical_weapon_id("item_defuser").as_deref(),
        Some("defuser")
    );
    assert_eq!(canonical_weapon_id("weapon_ct"), None);
    assert_eq!(canonical_weapon_id("weapon_bad-name"), None);

    let entries = vec![
        NativeWeaponEntry {
            item: 60,
            name: "weapon_m4a1_silencer".to_owned(),
            pose_class: NativePoseClass::Rifle,
            delta: None,
            fire: None,
            reload: None,
            world_actions: BTreeMap::new(),
            viewmodel_actions: BTreeMap::new(),
            model: "weapons/models/m4a1_silencer/weapon_rif_m4a1_s.vmdl".to_owned(),
        },
        NativeWeaponEntry {
            item: 7,
            name: "weapon_ak47".to_owned(),
            pose_class: NativePoseClass::Rifle,
            delta: None,
            fire: None,
            reload: None,
            world_actions: BTreeMap::new(),
            viewmodel_actions: BTreeMap::new(),
            model: "weapons/models/ak47/weapon_rif_ak47.vmdl".to_owned(),
        },
    ];
    let targets = collect_weapon_targets(&entries);
    assert_eq!(targets.len(), 2);
    assert_eq!(targets[0].0, "ak47");
    assert_eq!(targets[1].0, "m4a1_silencer");
}
