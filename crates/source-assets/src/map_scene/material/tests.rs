//! Scene materials and textures built in code: no game bytes are involved.

use super::*;
use crate::{
    ColorAdjust, SkipReason, SkippedMaterial, SourceAssetError, VpkArchive, VtexMaskChain,
    VtexMipChain,
    map_scene::{
        ColourOrMask, MAP_SCENE_MAX_BYTES, PackageTextures, TextureSource, finish,
        require_drawable,
        tests::{
            Decoded, IDENTITY, Textures, batch, encoded, fixture_batches, fixture_textures, layer,
            mask_blend, mip, quad, r8, render, soup, surface, water, with_colors,
        },
    },
    material::Transmissive,
    test_support::{TestEntry, TestLocation, bc4_block, light_texture, write_vpk},
};

#[test]
fn bakes_material_and_instance_tint_into_one_srgb_colour() {
    let tinted = SurfaceMaterial {
        tint: [0.5, 1.0, 0.0],
        model_tint_amount: 0.5,
        ..surface()
    };
    let triangle = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let mut one = batch("a", tinted, triangle.clone(), vec![[0, 1, 2]]);
    one.tints = vec![[255, 128, 0, 200]; 3];
    let scene = encoded(vec![one], &mut Textures::default());
    let decoded = Decoded::new(&scene.bytes);
    // 0.5 linear, then 1.0 * (0.5 + 0.5 * linear(128/255)), then nothing.
    assert_eq!(
        decoded.tints(&decoded.manifest.batches[0])[0],
        [188, 205, 0, 200]
    );

    // A neutral material hands every instance byte through unchanged.
    let corners = (0..=u8::MAX)
        .flat_map(|byte| [[f32::from(byte), 0.0, 0.0]; 3])
        .collect::<Vec<_>>();
    let mut all = batch("a", surface(), corners, soup(768));
    all.tints = (0..=u8::MAX).flat_map(|byte| [[byte; 4]; 3]).collect();
    let expected = all.tints.clone();
    let scene = encoded(vec![all], &mut Textures::default());
    let decoded = Decoded::new(&scene.bytes);
    assert_eq!(decoded.tints(&decoded.manifest.batches[0]), expected);
}

#[test]
fn leaves_out_tints_and_masks_of_untinted_surfaces() {
    let mut batches = fixture_batches();
    batches.truncate(1);
    batches[0].tints = vec![[255; 4]; 5];
    let scene = encoded(batches, &mut fixture_textures());
    let decoded = Decoded::new(&scene.bytes);
    assert_eq!(decoded.manifest.batches[0].tints, None);
    assert_eq!(decoded.manifest.materials[0].tint_mask, None);
    assert_eq!(decoded.manifest.textures.len(), 1);
}

#[test]
fn shares_one_copy_of_a_texture_and_of_an_equal_material() {
    let textured = SurfaceMaterial {
        color_texture: Some("fixture/grate.vtex".to_owned()),
        ..surface()
    };
    let two_sided = SurfaceMaterial {
        two_sided: true,
        ..textured.clone()
    };
    let batches = [
        ("a", textured.clone()),
        ("b", two_sided),
        ("c", textured.clone()),
    ]
    .map(|(name, surface)| batch(name, surface, vec![[0.0; 3]; 3], vec![[0, 1, 2]]));
    let scene = encoded(batches.into(), &mut fixture_textures());
    let decoded = Decoded::new(&scene.bytes);
    assert_eq!(decoded.manifest.textures.len(), 1);
    assert_eq!(decoded.manifest.materials.len(), 2);
    let materials = decoded
        .manifest
        .batches
        .iter()
        .map(|batch| batch.material)
        .collect::<Vec<_>>();
    assert_eq!(materials, [0, 1, 0]);
}

/// `count` triangles of one material that has the colour texture `texture`.
fn sheet(material: &str, texture: Option<&str>, count: usize) -> MapRenderBatch {
    let surface = SurfaceMaterial {
        color_texture: texture.map(str::to_owned),
        ..surface()
    };
    batch(material, surface, vec![[0.0; 3]; 3], vec![[0, 1, 2]; count])
}

#[test]
fn counts_an_unreadable_colour_texture_as_a_missing_surface() {
    let with_broken = |drawn| {
        finish(
            render(vec![
                sheet("good", None, drawn),
                sheet("materials/broken.vmat", Some("gone.vtex"), 1),
            ]),
            &mut Textures::default(),
            "test",
            MAP_SCENE_MAX_BYTES,
        )
    };
    let scene = with_broken(19).expect("one triangle in twenty may be missing");
    assert_eq!(
        scene.report.world.skipped_materials["materials/broken.vmat"],
        SkippedMaterial {
            reason: SkipReason::Texture,
            triangles: 1
        }
    );
    assert_eq!((scene.report.batches, scene.report.triangles), (1, 19));
    assert_eq!(scene.report.textures, 0);
    let error = with_broken(18).expect_err("more than that is not the map");
    assert!(
        matches!(&error, SourceAssetError::InvalidResource { message, .. }
            if message.contains("1 of 19") && message.contains("broken.vmat")),
        "{error}"
    );
}

#[test]
fn counts_every_cause_of_a_hole_but_no_intended_omission() {
    let with = |reason, triangles| {
        let mut world = render(vec![sheet("good", None, 19)]);
        world
            .report
            .skipped_materials
            .insert("x".to_owned(), SkippedMaterial { reason, triangles });
        require_drawable("test", &world)
    };
    for reason in [
        SkipReason::NotInstalled,
        SkipReason::Unreadable,
        SkipReason::Unsupported,
        SkipReason::Texture,
    ] {
        assert!(with(reason, 1).is_ok(), "{reason:?}");
        assert!(with(reason, 2).is_err(), "{reason:?}");
    }
    for reason in [
        SkipReason::Tool,
        SkipReason::Sky,
        SkipReason::DepthFeather,
        SkipReason::Animated,
    ] {
        assert!(with(reason, 1000).is_ok(), "{reason:?}");
    }
    assert!(require_drawable("test", &render(Vec::new())).is_err());
}

#[test]
fn keeps_a_surface_whose_tint_mask_cannot_be_read() {
    let mut textures = fixture_textures();
    textures.masks.clear();
    let scene = encoded(fixture_batches(), &mut textures);
    assert_eq!(
        scene.report.unread_tint_masks,
        ["fixture/grate_mask.vtex".to_owned()]
    );
    let decoded = Decoded::new(&scene.bytes);
    assert_eq!(decoded.manifest.materials[0].tint_mask, None);
    assert_eq!(scene.report.triangles, 6);
}

#[test]
fn does_not_conclude_anything_from_a_disk_failure() {
    struct Failing;
    impl TextureSource for Failing {
        fn color(&mut self, name: &str, _: u32, _: bool) -> Result<VtexMipChain> {
            Err(SourceAssetError::io(
                name,
                std::io::ErrorKind::TimedOut.into(),
            ))
        }
        fn mask(&mut self, name: &str, edge: u32) -> Result<VtexMaskChain> {
            self.color(name, edge, false).map(|chain| r8(chain.mips))
        }
        fn colour_or_mask(&mut self, name: &str, edge: u32) -> Result<ColourOrMask> {
            self.color(name, edge, false).map(ColourOrMask::Colour)
        }
    }
    assert!(matches!(
        finish(
            render(fixture_batches()),
            &mut Failing,
            "test",
            MAP_SCENE_MAX_BYTES
        ),
        Err(SourceAssetError::Io { .. })
    ));
}

/// A cached hole would outlive the repair: the key does not cover the numbered
/// archives.
#[test]
fn does_not_conclude_anything_from_a_damaged_archive() {
    let directory = tempfile::tempdir().expect("temp directory");
    let path = directory.path().join("pak01_dir.vpk");
    write_vpk(
        &path,
        &[TestEntry::new(
            "materials/a.vtex_c",
            b"",
            b"texture bytes",
            TestLocation::External(0),
        )],
    );
    let archive = VpkArchive::open(&path).expect("open");
    // Enough is drawn that skipping the one surface would be accepted.
    let build = || {
        finish(
            render(vec![
                sheet("good", None, 19),
                sheet("a", Some("materials/a.vtex"), 1),
            ]),
            &mut PackageTextures(&[&archive]),
            "test",
            MAP_SCENE_MAX_BYTES,
        )
    };
    let chunk = directory.path().join("pak01_000.vpk");
    std::fs::write(&chunk, b"texture bytez").expect("alter");
    assert!(matches!(build(), Err(SourceAssetError::CrcMismatch { .. })));
    std::fs::write(&chunk, b"texture").expect("truncate");
    assert!(matches!(
        build(),
        Err(SourceAssetError::EntryOutOfBounds { .. })
    ));
}

/// A single-channel blend mask is read once, only as far as its kept levels:
/// trying it as colour first does not read it whole.
#[test]
fn reads_a_single_channel_mask_once_and_in_part() {
    // 512x512 BC4 over two levels, smallest first; the larger is not kept.
    let small = bc4_block(9).repeat(64 * 64);
    let large = bc4_block(0).repeat(128 * 128);
    let mut resource = light_texture(27, [512, 512, 1], 0, &[small.as_slice(), &large].concat());
    resource[28 + 27] = 2;
    let directory = tempfile::tempdir().expect("temp directory");
    let path = directory.path().join("pak01_dir.vpk");
    write_vpk(
        &path,
        &[TestEntry::new(
            "materials/mask.vtex_c",
            b"",
            &resource,
            TestLocation::External(0),
        )],
    );
    // The last byte of the larger level rots: a whole read would fail.
    let chunk = directory.path().join("pak01_000.vpk");
    let mut damaged = std::fs::read(&chunk).expect("chunk");
    *damaged.last_mut().expect("payload") ^= 1;
    std::fs::write(&chunk, damaged).expect("damage");
    let archive = VpkArchive::open(&path).expect("open");
    let mut textures = PackageTextures(&[&archive]);

    let Ok(ColourOrMask::Mask(chain)) = textures.colour_or_mask("materials/mask.vtex", 256) else {
        panic!("a mask");
    };
    assert_eq!((chain.mips[0].width, &chain.mips[0].data), (256, &small));
    assert!(matches!(
        textures.mask("materials/mask.vtex", 512),
        Err(SourceAssetError::CrcMismatch { .. })
    ));
}

/// A one triangle batch of a height blend whose first layer uses the second
/// coordinate set.
fn height_batch() -> MapRenderBatch {
    let blend = Blend::Height {
        new_blending: false,
        color_tint: [1.0; 3],
        model_tint_amount: 1.0,
        softness_at_range: 1.0,
        layers: vec![
            layer("fixture/ground.vtex", 2, [0.0, -2.0, 0.25, 4.0, 0.0, 0.5]),
            layer("fixture/rock.vtex", 1, IDENTITY),
        ],
        overlay: None,
    };
    let adjust = ColorAdjust {
        contrast: 1.5,
        saturation: 1.0,
        brightness: 1.0,
        tint: [1.0; 3],
        correct_untinted: true,
        tint_texture: true,
    };
    let surface = SurfaceMaterial {
        color_texture: Some("fixture/ground.vtex".to_owned()),
        tint: [0.5, 1.0, 1.0],
        blend: Some(Box::new(blend)),
        color_adjust: vec![adjust; 2],
        ..surface()
    };
    let mut one = batch("blend", surface, vec![[0.0; 3]; 3], vec![[0, 1, 2]]);
    one.uvs = vec![[0.0; 2]; 3];
    one.uvs2 = vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
    one.paint = vec![[255, 0, 0, 255]; 3];
    one.colors = vec![[200, 200, 200, 255]; 3];
    one.tints = vec![[188, 188, 188, 255]; 3];
    one
}

#[test]
fn makes_colour_matrices_from_the_layer_textures() {
    let mut textures = with_colors(&[
        "fixture/ground.vtex",
        "fixture/rock.vtex",
        "fixture/height.vtex",
    ]);
    // Shipped two levels below the full texture.
    if let Some(height) = textures.colors.get_mut("fixture/height.vtex") {
        height.first_level = 2;
    }
    let scene = encoded(vec![height_batch()], &mut textures);
    assert_eq!(scene.report.unread_layer_textures, [] as [String; 0]);
    let decoded = Decoded::new(&scene.bytes);
    let material = &decoded.manifest.materials[0];
    let Some(Blend::Height { layers, .. }) = &material.blend else {
        panic!("{material:?}");
    };
    // Contrast pivots on the average colour of the layer's own texture.
    let expected = [
        1.5, 0.0, 0.0, -0.125, 0.0, 1.5, 0.0, -0.25, 0.0, 0.0, 1.5, -0.0625,
    ];
    let correct = layers[0].params.correct.expect("a correction");
    for (actual, expected) in correct.into_iter().zip(expected) {
        assert!((actual - expected).abs() < 1e-6, "{correct:?}");
    }
    assert_eq!(layers[0].params.tinted, correct);
    assert_eq!(
        layers
            .iter()
            .map(|layer| layer.params.height_lod_bias)
            .collect::<Vec<_>>(),
        [2, 2]
    );
    // The instance colour stays raw.
    assert_eq!(
        decoded.tints(&decoded.manifest.batches[0])[0],
        [188, 188, 188, 255]
    );
}

#[test]
fn a_blend_lacking_a_further_texture_shows_its_first_layer() {
    let mut textures = with_colors(&["fixture/ground.vtex", "fixture/rock.vtex"]);
    let scene = encoded(vec![height_batch()], &mut textures);
    assert_eq!(scene.report.unread_layer_textures, ["fixture/height.vtex"]);
    let decoded = Decoded::new(&scene.bytes);
    let material = &decoded.manifest.materials[0];
    assert!(material.blend.is_none());
    // The whole transform of the first layer, its quarter turn included.
    assert_eq!(
        (material.uv, material.projected),
        ([0.0, -2.0, 0.25, 4.0, 0.0, 0.5], false)
    );
    let batch = &decoded.manifest.batches[0];
    // The first layer's own coordinate set becomes the base one, and the
    // instance colour is resolved with the material's tint.
    assert_eq!(decoded.uvs(batch)[1], [1.0, 0.0]);
    assert!(batch.uvs2.is_none() && batch.paint.is_none() && batch.colors.is_none());
    let [r, g, b, _] = decoded.tints(batch)[0];
    assert!(r < g && g == b, "{r} {g} {b}");
}

#[test]
fn water_needs_its_waves_but_not_its_debris() {
    let water_batch = || {
        let surface = SurfaceMaterial {
            alpha: AlphaMode::Blend,
            water: Some(Box::new(water())),
            ..surface()
        };
        batch("water", surface, vec![[0.0; 3]; 3], vec![[0, 1, 2]])
    };
    let mut textures = with_colors(&["fixture/waves.vtex"]);
    let scene = encoded(vec![water_batch()], &mut textures);
    assert_eq!(scene.report.unread_layer_textures, ["fixture/debris.vtex"]);
    let decoded = Decoded::new(&scene.bytes);
    let material = &decoded.manifest.materials[0];
    let water = material.water.as_ref().expect("water");
    assert_eq!(
        (material.texture, water.waves, water.debris),
        (None, 0, None)
    );

    let mut batches = fixture_batches();
    batches.extend([water_batch()]);
    // Six other triangles are too few to let one go missing.
    let error = finish(
        render(batches),
        &mut fixture_textures(),
        "test",
        MAP_SCENE_MAX_BYTES,
    )
    .unwrap_err();
    assert!(error.to_string().contains("water (Texture)"), "{error}");
}

#[test]
fn reads_a_single_channel_blend_mask_and_admits_sheets_only_for_atlases() {
    /// Serves a sheet to whoever asks for one, and the mask only as a mask.
    struct Sheets {
        inner: Textures,
        asked: Vec<(String, u32, bool)>,
    }
    impl TextureSource for Sheets {
        fn color(&mut self, name: &str, edge: u32, atlas: bool) -> Result<VtexMipChain> {
            self.asked.push((name.to_owned(), edge, atlas));
            self.inner.color(name, edge, atlas)
        }
        fn mask(&mut self, name: &str, edge: u32) -> Result<VtexMaskChain> {
            self.asked.push((name.to_owned(), edge, false));
            self.inner.mask(name, edge)
        }
        fn colour_or_mask(&mut self, name: &str, edge: u32) -> Result<ColourOrMask> {
            self.asked.push((name.to_owned(), edge, false));
            self.inner.colour_or_mask(name, edge)
        }
    }
    let mut inner = with_colors(&["fixture/ground.vtex", "fixture/rock.vtex", "flame"]);
    inner
        .masks
        .insert("fixture/blend_mask.vtex", r8(vec![mip(4, 4, vec![7; 16])]));
    let mut source = Sheets {
        inner,
        asked: Vec::new(),
    };
    let blended = SurfaceMaterial {
        color_texture: Some("fixture/ground.vtex".to_owned()),
        blend: Some(Box::new(mask_blend())),
        ..surface()
    };
    let animated = SurfaceMaterial {
        color_texture: Some("flame".to_owned()),
        animation: Some(Animation {
            grid: [2, 2],
            frames: 4,
            frame_seconds: 1.0,
            offset_seconds: 0.0,
        }),
        ..surface()
    };
    let triangle =
        |material: &str, surface| batch(material, surface, vec![[0.0; 3]; 3], vec![[0, 1, 2]]);
    let scene = finish(
        render(vec![
            triangle("blend", blended),
            triangle("flame", animated),
        ]),
        &mut source,
        "test",
        MAP_SCENE_MAX_BYTES,
    )
    .expect("scene");
    assert_eq!(scene.report.unread_layer_textures, [] as [String; 0]);
    let decoded = Decoded::new(&scene.bytes);
    let Some(Blend::Mask {
        mask: Some(mask), ..
    }) = &decoded.manifest.materials[0].blend
    else {
        panic!("{:?}", decoded.manifest.materials[0]);
    };
    assert_eq!(
        decoded.manifest.textures[mask.texture].encoding,
        Encoding::R8
    );
    for expected in [
        ("flame", 512, true),
        ("fixture/ground.vtex", 512, false),
        ("fixture/rock.vtex", 512, false),
        ("fixture/blend_mask.vtex", 256, false),
    ] {
        let found = source
            .asked
            .iter()
            .any(|(name, edge, atlas)| (name.as_str(), *edge, *atlas) == expected);
        assert!(found, "{expected:?} {:?}", source.asked);
    }
}

#[test]
fn a_projected_first_layer_stays_projected_without_its_blend() {
    let mut projected = height_batch();
    let Some(Blend::Height { layers, .. }) = projected.surface.blend.as_deref_mut() else {
        panic!("a height blend");
    };
    layers[0].params.uv_set = 0;
    layers[0].params.uv = [0.5, 0.0, 0.0, 0.0, 0.25, 0.0];
    let mut textures = with_colors(&["fixture/ground.vtex", "fixture/rock.vtex"]);
    let scene = encoded(vec![projected], &mut textures);
    let decoded = Decoded::new(&scene.bytes);
    let material = &decoded.manifest.materials[0];
    assert_eq!(
        (material.blend.is_none(), material.projected, material.uv),
        (true, true, [0.5, 0.0, 0.0, 0.0, 0.25, 0.0])
    );
}

/// `csgo_environment`: a height blend of one layer needs no paint, and its
/// vertex colours stay as stored with the instance tint.
#[test]
fn a_single_height_layer_keeps_its_colours_and_needs_no_paint() {
    let mut single = height_batch();
    let Some(Blend::Height { layers, .. }) = single.surface.blend.as_deref_mut() else {
        panic!("a height blend");
    };
    layers.truncate(1);
    single.surface.color_adjust.truncate(1);
    single.paint.clear();
    let mut textures = with_colors(&["fixture/ground.vtex", "fixture/height.vtex"]);
    let scene = encoded(vec![single], &mut textures);
    let decoded = Decoded::new(&scene.bytes);
    let Some(Blend::Height { layers, .. }) = &decoded.manifest.materials[0].blend else {
        panic!("{:?}", decoded.manifest.materials[0]);
    };
    assert_eq!(layers.len(), 1);
    let batch = &decoded.manifest.batches[0];
    assert!(batch.paint.is_none() && batch.colors.is_some());
    assert_eq!(decoded.tints(batch)[0], [188, 188, 188, 255]);
}

#[test]
fn a_projected_material_has_nothing_else_to_lay_out() {
    let mut batches = fixture_batches();
    batches.truncate(1);
    let scene = encoded(batches, &mut fixture_textures());
    let mut decoded = Decoded::new(&scene.bytes);
    let material = &mut decoded.manifest.materials[0];
    material.projected = true;
    // Its transmissive colour is laid out on the mesh's coordinates.
    assert!(check(material, &decoded.manifest.textures).is_err());
    material.transmissive = None;
    assert!(check(material, &decoded.manifest.textures).is_ok());
    material.blend = Some(Blend::Decal {
        texture: 0,
        multiply: false,
    });
    assert!(check(material, &decoded.manifest.textures).is_err());
}

#[test]
fn keeps_back_face_normals_only_on_two_sided_lit_materials() {
    let scene = encoded(fixture_batches(), &mut fixture_textures());
    let mut decoded = Decoded::new(&scene.bytes);
    let textures = &decoded.manifest.textures;
    let grate = decoded
        .manifest
        .materials
        .iter_mut()
        .find(|material| material.keep_back_normals)
        .expect("the fixture's grate");
    assert!(check(grate, textures).is_ok());
    grate.unlit = true;
    assert!(check(grate, textures).is_err());
    grate.unlit = false;
    grate.two_sided = false;
    assert!(check(grate, textures).is_err());
}

#[test]
fn emits_light_only_from_a_readable_mask_that_is_not_black() {
    let glowing = |mask: &str| {
        quad(
            "glow",
            SurfaceMaterial {
                color_texture: Some("fixture/ground.vtex".to_owned()),
                self_illum: Some(SelfIllum {
                    mask: mask.to_owned(),
                    scale: [2.0; 3],
                    albedo_factor: 1.0,
                    scroll: [0.0; 2],
                }),
                ..surface()
            },
            0.0,
            0.0,
        )
    };
    let mut textures = with_colors(&["fixture/ground.vtex", "glow.vtex", "black.vtex"]);
    if let Some(black) = textures.colors.get_mut("black.vtex") {
        black.reflectivity = [0.0; 3];
    }
    let scene = encoded(
        vec![
            glowing("glow.vtex"),
            glowing("black.vtex"),
            glowing("lost.vtex"),
        ],
        &mut textures,
    );
    assert_eq!(scene.report.unread_layer_textures, ["lost.vtex"]);
    let decoded = Decoded::new(&scene.bytes);
    let [glow, plain] = decoded.manifest.materials.as_slice() else {
        panic!("{:?}", decoded.manifest.materials);
    };
    let illum = glow.self_illum.as_ref().expect("self illumination");
    assert_eq!(
        decoded.manifest.textures[illum.mask].encoding,
        Encoding::Rgba8
    );
    assert_eq!(plain.self_illum, None);
    assert_eq!(
        decoded
            .manifest
            .batches
            .iter()
            .map(|batch| batch.material)
            .collect::<Vec<_>>(),
        [0, 1, 1]
    );
}

#[test]
fn adjusts_an_overlay_around_its_texture_average() {
    let adjust = ColorAdjust {
        contrast: 1.5,
        saturation: 1.0,
        brightness: 1.0,
        tint: [1.0, 0.5, 0.5],
        correct_untinted: false,
        tint_texture: true,
    };
    let overlay = quad(
        "overlay",
        SurfaceMaterial {
            color_texture: Some("fixture/ground.vtex".to_owned()),
            color_adjust: vec![adjust],
            ..surface()
        },
        0.0,
        0.0,
    );
    let mut textures = with_colors(&["fixture/ground.vtex"]);
    let scene = encoded(vec![overlay], &mut textures);
    let decoded = Decoded::new(&scene.bytes);
    assert_eq!(
        decoded.manifest.materials[0].color_adjust,
        Some(adjust.matrices([0.25, 0.5, 0.125]).1)
    );
}

#[test]
fn writes_a_premixed_fog_on_a_mod2x_sheet_alone() {
    let sheet = quad(
        "sheet",
        SurfaceMaterial {
            color_texture: Some("fixture/ground.vtex".to_owned()),
            unlit: true,
            alpha: AlphaMode::Mod2x,
            fog: FogMode::Premixed,
            ..surface()
        },
        0.0,
        0.0,
    );
    let mut textures = with_colors(&["fixture/ground.vtex"]);
    let scene = encoded(vec![sheet], &mut textures);
    let mut decoded = Decoded::new(&scene.bytes);
    let textures = &decoded.manifest.textures;
    let material = &mut decoded.manifest.materials[0];
    assert_eq!(
        serde_json::to_value(&*material).expect("json")["fog"],
        "premixed"
    );
    assert!(check(material, textures).is_ok());
    material.opacity = 0.5;
    assert!(check(material, textures).is_err());
    material.opacity = 1.0;
    material.alpha = Alpha::Multiply;
    assert!(check(material, textures).is_err());
}

#[test]
fn lets_light_through_in_a_readable_texture_adjusted_around_its_own_average() {
    let adjust = ColorAdjust {
        contrast: 1.0,
        saturation: 1.5,
        brightness: 0.5,
        tint: [1.0; 3],
        correct_untinted: false,
        tint_texture: true,
    };
    let leaves = |texture: Option<&str>, corrected: bool| {
        let mut leaves = quad(
            "leaves",
            SurfaceMaterial {
                color_texture: Some("fixture/ground.vtex".to_owned()),
                color_adjust: vec![adjust],
                transmissive: Some(Transmissive {
                    texture: texture.map(str::to_owned),
                    corrected,
                    adjust: None,
                }),
                ..surface()
            },
            0.0,
            0.0,
        );
        leaves.back_light = vec![[10, 20, 30, 0]; 4];
        leaves
    };
    let mut textures = with_colors(&["fixture/ground.vtex", "behind.vtex"]);
    if let Some(behind) = textures.colors.get_mut("behind.vtex") {
        behind.reflectivity = [0.5, 0.25, 0.0];
    }
    let scene = encoded(
        vec![
            leaves(Some("behind.vtex"), true),
            leaves(Some("behind.vtex"), false),
            leaves(None, false),
            leaves(Some("lost.vtex"), true),
        ],
        &mut textures,
    );
    assert_eq!(scene.report.unread_layer_textures, ["lost.vtex"]);
    let decoded = Decoded::new(&scene.bytes);
    let behind = |index: usize| decoded.manifest.materials[index].transmissive.as_ref();
    let corrected = behind(0).expect("corrected");
    assert_eq!(
        decoded.manifest.textures[corrected.texture.expect("texture")].encoding,
        Encoding::Rgba8
    );
    assert_eq!(
        corrected.color_adjust,
        Some(adjust.matrices([0.5, 0.25, 0.0]).1)
    );
    assert_eq!(behind(1).expect("plain").color_adjust, None);
    let albedo = behind(2).expect("albedo");
    assert_eq!((albedo.texture, albedo.color_adjust), (None, None));
    // Without its texture the surface lets nothing through, and keeps no
    // light from behind.
    assert_eq!(behind(3), None);
    let streams = decoded
        .manifest
        .batches
        .iter()
        .map(|batch| batch.back_light.is_some())
        .collect::<Vec<_>>();
    assert_eq!(streams, [true, true, true, false]);
}

#[test]
fn clamps_foliage_colour_and_keeps_every_light_off_the_back() {
    let adjust = ColorAdjust {
        contrast: 1.0,
        saturation: 1.5,
        brightness: 1.0,
        tint: [1.0; 3],
        correct_untinted: false,
        tint_texture: true,
    };
    let sheet = |shader: &str, transmissive: Option<&str>| {
        let mut sheet = quad(
            "sheet",
            SurfaceMaterial {
                shader: shader.to_owned(),
                color_texture: Some("fixture/ground.vtex".to_owned()),
                color_adjust: vec![adjust],
                two_sided: true,
                transmissive: transmissive.map(|texture| Transmissive {
                    texture: Some(texture.to_owned()),
                    corrected: false,
                    adjust: None,
                }),
                ..surface()
            },
            0.0,
            0.0,
        );
        // Dark behind: still written, as its presence turns the back faces.
        sheet.back_light = vec![[0; 4]; 4];
        sheet
    };
    let mut textures = with_colors(&["fixture/ground.vtex"]);
    let scene = encoded(
        vec![
            sheet("csgo_foliage", None),
            sheet("csgo_static_overlay", None),
            sheet("csgo_foliage", Some("lost.vtex")),
        ],
        &mut textures,
    );
    let mut decoded = Decoded::new(&scene.bytes);
    let materials = &decoded.manifest.materials;
    assert_eq!(
        materials
            .iter()
            .map(|material| material.color_adjust_clamped)
            .collect::<Vec<_>>(),
        [true, false]
    );
    // Without its transmissive texture the two-sided sheet lets nothing
    // through, but its back faces keep the light off its back.
    assert_eq!(decoded.manifest.batches[2].material, 0);
    assert!(
        decoded
            .manifest
            .batches
            .iter()
            .all(|batch| batch.back_light.is_some())
    );
    let textures = &decoded.manifest.textures;
    let material = &mut decoded.manifest.materials[0];
    assert!(check(material, textures).is_ok());
    material.color_adjust = None;
    assert!(check(material, textures).is_err());
}

#[test]
fn checks_the_slots_and_states_of_the_new_members() {
    let mut textures = with_colors(&[
        "fixture/ground.vtex",
        "fixture/rock.vtex",
        "fixture/blend_mask.vtex",
    ]);
    let mut masked = quad(
        "layers",
        SurfaceMaterial {
            color_texture: Some("fixture/ground.vtex".to_owned()),
            tint_mask: Some("fixture/grate_mask.vtex".to_owned()),
            layer_tint_mask: true,
            blend: Some(Box::new(mask_blend())),
            ..surface()
        },
        0.0,
        0.0,
    );
    masked.tints = vec![[128; 4]; 4];
    let scene = encoded(vec![masked], &mut textures);
    let mut decoded = Decoded::new(&scene.bytes);
    let textures = &decoded.manifest.textures;
    let material = &mut decoded.manifest.materials[0];
    // The grate mask has one channel only, whose green reads zero: it still
    // tints layer 1 alone rather than the blend as a whole.
    assert!(material.tint_mask_layers && material.tint_mask.is_some());
    assert!(check(material, textures).is_ok());
    let mask = material.tint_mask.take();
    assert!(check(material, textures).is_err());
    material.tint_mask = mask;
    let blend = material.blend.take();
    assert!(check(material, textures).is_err());
    material.blend = blend;
    material.tint_mask_layers = false;
    assert!(check(material, textures).is_ok());
    material.color_adjust = Some([0.0; 12]);
    assert!(check(material, textures).is_err());
    material.color_adjust = None;
    material.depth_write = false;
    assert!(check(material, textures).is_err());
    material.depth_write = true;
    material.self_illum = Some(SelfIllum {
        mask: material.texture.expect("a colour"),
        scale: [1.0; 3],
        albedo_factor: 0.0,
        scroll: [0.0; 2],
    });
    // Not on a layer blend.
    assert!(check(material, textures).is_err());
    material.blend = None;
    assert!(check(material, textures).is_ok());
    material.unlit = true;
    assert!(check(material, textures).is_err());
}

#[test]
fn fog_suits_the_alpha_mode() {
    let mut batches = fixture_batches();
    batches.truncate(1);
    let scene = encoded(batches, &mut fixture_textures());
    let mut decoded = Decoded::new(&scene.bytes);
    let textures = &decoded.manifest.textures;
    let material = &mut decoded.manifest.materials[0];
    material.alpha = Alpha::Blend;
    for (fog, valid) in [
        (FogMode::Tint, true),
        (FogMode::Fade, true),
        (FogMode::Glass, true),
        (FogMode::Mod2x, false),
        (FogMode::Premixed, false),
    ] {
        material.fog = fog;
        assert_eq!(check(material, textures).is_ok(), valid, "{fog:?}");
    }
    material.alpha = Alpha::Opaque;
    material.fog = FogMode::Fade;
    assert!(check(material, textures).is_err());
}
