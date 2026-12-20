use super::{bake::sticker_projection, *};

#[test]
#[ignore = "requires VIBE_CS2_INSTALL"]
fn recorded_mp7_gold_sticker_tints_the_red_logo_before_fitting_metallic_albedo() {
    let store = crate::Cs2AssetStore::open(std::env::var_os("VIBE_CS2_INSTALL").unwrap()).unwrap();
    // London 2018 souvenir MP7. The fourth sticker is the FaZe logo.
    let slots = std::array::from_fn(|slot| {
        [2966, 3115, 3054, 2962].get(slot).map(|&id| {
            StickerSlotSpec::from_raw_bits(
                id,
                u32::try_from(slot).unwrap(),
                [0, 0],
                1.0_f32.to_bits(),
                0,
                0,
            )
        })
    });
    super::super::with_source(&store, |source| {
        let path = "weapons/models/mp7/weapon_smg_mp7.vmdl";
        let model = super::super::read_model(source, path)?;
        let meshes = super::super::weapon_body(&model, Some(true));
        let stickers = Sticker::read(source, &source.read(path)?, &meshes, slots, 256)?;
        assert_eq!(stickers.len(), 4);
        let logo = &stickers[3];
        // The VMAT keeps only 10% of the original colour before the gold
        // tint. Red source ink must acquire a substantial green component.
        let mut red_texels = 0;
        for y in 0..128_u16 {
            for x in 0..128_u16 {
                let [u, v] = [x, y].map(|axis| (f32::from(axis) + 0.5) / 128.0);
                let [r, g, _, alpha] = logo.colour.sample_srgb(u, v, [true; 2]);
                if alpha > 0.2 && r > 0.3 && g < 0.05 {
                    let [gold_r, gold_g, gold_b] = logo.sample([u, v]).colour;
                    assert!(gold_r > gold_g && gold_g > gold_b && gold_g > 0.25 * gold_r);
                    red_texels += 1;
                }
            }
        }
        assert!(red_texels > 50, "expected red ink on the source logo");
        Ok(())
    })
    .unwrap();
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL"]
fn real_fire_serpent_projects_five_recorded_stickers() {
    let install = std::env::var_os("VIBE_CS2_INSTALL").expect("set VIBE_CS2_INSTALL");
    let store = crate::Cs2AssetStore::open(install).expect("CS2 install");
    let slots = [
        StickerSlotSpec::from_raw_bits(
            7294,
            0,
            [3_188_486_988, 1_037_723_512],
            0,
            3_242_196_992,
            0,
        ),
        StickerSlotSpec::from_raw_bits(
            8261,
            3,
            [1_047_686_024, 1_015_807_328],
            0,
            3_225_419_776,
            0,
        ),
        StickerSlotSpec::from_raw_bits(
            9654,
            2,
            [1_042_716_654, 1_014_425_120],
            0,
            0,
            1_060_991_140,
        ),
        StickerSlotSpec::from_raw_bits(9658, 3, [1_043_149_394, 1_010_747_424], 0, 0, 0),
        StickerSlotSpec::from_raw_bits(
            7595,
            3,
            [1_039_489_928, 1_021_232_256],
            0,
            1_106_247_680,
            1_054_615_798,
        ),
    ]
    .map(Some);
    super::super::with_source(&store, |source| {
        let path = "weapons/models/ak47/weapon_rif_ak47.vmdl";
        let model = super::super::read_model(source, path)?;
        let meshes = super::super::weapon_body(&model, Some(true));
        let stickers = Sticker::read(source, &source.read(path)?, &meshes, slots, 256)?;
        assert_eq!(stickers.len(), slots.len());
        let material = "materials/models/weapons/v_models/rif_ak47/ak47.vmat";
        for (slot, sticker) in stickers.iter().enumerate() {
            assert!(
                sticker.spectrum.is_none() && sticker.glitter_normal.is_none(),
                "paper sticker slot {slot}"
            );
            let raster = sticker_projection(std::slice::from_ref(sticker), material, 256);
            let texels = raster
                .into_iter()
                .flatten()
                .filter_map(|point| sticker.uv_at(point))
                .filter(|&uv| sticker.sample(uv).alpha > 0.0)
                .count();
            assert!(texels > 0, "sticker slot {slot} has no visible texels");
        }
        Ok(())
    })
    .expect("real Fire Serpent sticker projection");

    let anchor = [1_092_993_635, 1_054_731_433, 1_081_021_402].map(f32::from_bits);
    let model = store
        .load_native_weapon(
            7,
            Some(crate::PaintSpec {
                kit: 180,
                seed: 572,
                wear: 0.117_184_475,
            }),
            slots,
            false,
            Some(crate::NametagText::new("FalleN")),
            Some(crate::CharmSpec {
                id: 10,
                sticker_id: None,
                seed: 0,
                anchor: Some(anchor),
            }),
            true,
            None,
        )
        .expect("FalleN's Fire Serpent");
    assert!(
        model
            .materials
            .iter()
            .all(|m| m.sticker_finishes.is_empty())
    );
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL"]
fn real_ak47_emits_holo_glitter_and_foil_mask() {
    let install = std::env::var_os("VIBE_CS2_INSTALL").expect("set VIBE_CS2_INSTALL");
    let store = crate::Cs2AssetStore::open(install).expect("CS2 install");
    let schema = store.item_schema().unwrap();
    let mut slots = [None; 5];
    for (slot, name) in [
        "alyx/big_hugs_holo",
        "antwerp2022/astr_glitter",
        "alyx/health_foil",
    ]
    .into_iter()
    .enumerate()
    {
        let id = schema
            .stickers
            .iter()
            .find_map(|(&id, path)| (path == name).then_some(id))
            .unwrap_or_else(|| panic!("missing installed sticker {name}"));
        slots[slot] = Some(StickerSlotSpec::from_raw_bits(
            id,
            u32::try_from(slot).unwrap(),
            [0, 0],
            0,
            0,
            0,
        ));
    }
    let model = store
        .load_native_weapon(
            7,
            Some(crate::PaintSpec {
                kit: 180,
                seed: 572,
                wear: 0.1172,
            }),
            slots,
            false,
            None,
            None,
            true,
            None,
        )
        .unwrap();
    let masked: Vec<(usize, &[crate::NativeStickerFinish])> = model
        .materials
        .iter()
        .enumerate()
        .filter(|(_, m)| !m.sticker_finishes.is_empty())
        .map(|(idx, m)| (idx, m.sticker_finishes.as_slice()))
        .collect();
    let &[(mat_idx, finishes)] = masked.as_slice() else {
        panic!("expected one decorated material with sticker finishes");
    };
    assert!(model.draws.iter().any(|draw| draw.material == mat_idx));
    assert_eq!(finishes.len(), 2);
    assert!(matches!(
        finishes[0].kind,
        crate::NativeStickerFinishKind::Holo { .. }
    ));
    assert!(matches!(
        finishes[1].kind,
        crate::NativeStickerFinishKind::Glitter { .. }
    ));
    for finish in finishes {
        let level = &model.textures[finish.projection_texture].mips[0].data;
        let pixels = level.as_chunks::<4>().0;
        let covered = pixels.iter().filter(|pixel| pixel[0] != 0).count();
        assert!(covered > 0 && covered < pixels.len());
        assert!(pixels.iter().any(|pixel| pixel[1] != 0 && pixel[2] != 0));
    }
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL"]
fn real_ak47_projects_native_sticker_finishes_and_scratches() {
    let install = std::env::var_os("VIBE_CS2_INSTALL").expect("set VIBE_CS2_INSTALL");
    let store = crate::Cs2AssetStore::open(install).expect("CS2 install");
    let args = crate::PaintSpec {
        kit: 180,
        seed: 572,
        wear: 0.1172,
    };
    let plain = store
        .load_native_weapon(7, Some(args), [None; 5], false, None, None, true, None)
        .unwrap();
    let mut slots = [None; 5];
    slots[0] = Some(StickerSlotSpec::from_raw_bits(5342, 0, [0, 0], 0, 0, 0));
    let marked = store
        .load_native_weapon(7, Some(args), slots, false, None, None, true, None)
        .unwrap();
    let plain_body = &plain.materials[0];
    let marked_body = &marked.materials[marked.draws[0].material];
    assert_eq!(plain_body.pearlescent_scale, 0.0);
    assert_eq!(marked_body.pearlescent_scale, 0.0);
    let base_textures = [
        plain_body.albedo,
        plain_body.normal,
        plain_body.roughness_metalness,
    ];
    let sticker_textures = [
        marked_body.albedo,
        marked_body.normal,
        marked_body.roughness_metalness,
    ];
    for (base, marked_texture) in base_textures.into_iter().zip(sticker_textures) {
        let base = base.unwrap();
        let marked_texture = marked_texture.unwrap();
        let mip = &marked.textures[marked_texture].mips[0];
        assert_eq!(mip.width, super::super::WEAPON_FINISH_EDGE);
        assert_eq!(plain.textures[base].mips[0].width, mip.width);
        assert_ne!(
            plain.textures[base].mips[0].data,
            marked.textures[marked_texture].mips[0].data,
        );
    }
    // The paper sticker remains visible when the shader skips pearlescence.
    // Its opaque pixels remove the coverage under them, leaving the original
    // coverage intact everywhere else.
    let base = &plain.textures[plain_body.roughness_metalness.unwrap()].mips[0].data;
    let decorated = &marked.textures[marked_body.roughness_metalness.unwrap()].mips[0].data;
    let old_colour = &plain.textures[plain_body.albedo.unwrap()].mips[0].data;
    let new_colour = &marked.textures[marked_body.albedo.unwrap()].mips[0].data;
    let mut sticker_visible = false;
    let mut paint_visible = false;
    for (i, (old, new)) in base
        .as_chunks::<4>()
        .0
        .iter()
        .zip(decorated.as_chunks::<4>().0)
        .enumerate()
    {
        assert!(new[3] <= old[3]);
        let rgb = i * 4..i * 4 + 3;
        sticker_visible |=
            old[3] == 255 && new[3] == 0 && old_colour[rgb.clone()] != new_colour[rgb];
        paint_visible |= old[3] == 255 && new[3] == 255;
    }
    assert!(sticker_visible && paint_visible);
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL"]
fn recorded_ak_uses_all_schema_anchors_and_the_case_uses_its_own_sticker() {
    let store = crate::Cs2AssetStore::open(std::env::var_os("VIBE_CS2_INSTALL").unwrap()).unwrap();
    // Inferno tick 78742, four identical decals, no custom anchor overrides.
    // The former [3, 2, 0, 1] values were stale entries past the live count.
    let slots = [
        Some(StickerSlotSpec::from_raw_bits(60, 0, [0, 0], 0, 0, 0)),
        Some(StickerSlotSpec::from_raw_bits(60, 1, [0, 0], 0, 0, 0)),
        Some(StickerSlotSpec::from_raw_bits(60, 2, [0, 0], 0, 0, 0)),
        Some(StickerSlotSpec::from_raw_bits(60, 3, [0, 0], 0, 0, 0)),
        None,
    ];
    super::super::with_source(&store, |source| {
        let path = "weapons/models/ak47/weapon_rif_ak47.vmdl";
        let model = super::super::read_model(source, path)?;
        let meshes = super::super::weapon_body(&model, Some(true));
        let stickers = Sticker::read(source, &source.read(path)?, &meshes, slots, 256)?;
        assert_eq!(stickers.len(), 4);
        for (i, a) in stickers.iter().enumerate() {
            for b in &stickers[..i] {
                assert!((a.offset[0] - b.offset[0]).hypot(a.offset[1] - b.offset[1]) > 0.02);
            }
        }
        let model = super::super::read_model(source, &source.schema()?.charms[&37])?;
        let meshes = model.meshes.iter().filter(|m| m.shown).collect::<Vec<_>>();
        let case =
            super::super::loader::assemble_accessory(source, &model, &meshes, 256, Some(1771))?;
        let decorated = case
            .materials
            .iter()
            .filter(|m| !m.sticker_finishes.is_empty())
            .count();
        assert_eq!(decorated, 1, "one holographic sticker inside the case");
        Ok(())
    })
    .unwrap();
}
