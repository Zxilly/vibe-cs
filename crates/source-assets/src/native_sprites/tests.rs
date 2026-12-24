use crate::{Cs2AssetStore, Encoding};

use super::{MotionScale, MuzzleLayer, ParticleBias, particles, sheet::read_sequences};

#[test]
fn resolve_noise_is_optional_without_core() {
    assert!(super::read_blue_noise(None).unwrap().is_none());
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn installed_weapon_tracks_select_the_casing_and_trigger_time() {
    let root = std::env::var_os("VIBE_CS2_INSTALL").unwrap();
    let store = Cs2AssetStore::open(root).unwrap();
    let kit = store.load_native_animation_kit().unwrap();
    let casing = |name: &str| super::NativeCasingEvent::from_track(kit.action_clip(name).unwrap());
    for (item, profile, start) in [
        (1, "casingDeagle", 0.),
        (9, "casingAwp", 0.7),
        (11, "casingRifle", 0.04863),
        (25, "casingShotgun", 0.1),
        (27, "casingMag7", 1. / 3.),
        (29, "casingShotgun", 7. / 30.),
        (33, "casing9mm", 0.),
        (35, "casingNova", 1. / 3.),
        (38, "casingRifle", 2. / 30.),
        (40, "casingAwp", 0.8),
    ] {
        let weapon = kit.weapon_by_item(item).unwrap();
        for track in [
            weapon.fire.as_ref().unwrap(),
            &weapon.viewmodel_actions["shoot"],
        ] {
            let event = casing(track).unwrap_or_else(|| panic!("missing casing in {track}"));
            assert_eq!(event.profile, profile, "{track}");
            assert!((event.start_sec - start).abs() < 0.0001, "{track}");
            assert_eq!(event.attachment, "shell_eject");
        }
    }
    let elite = kit.weapon_by_item(2).unwrap();
    assert_eq!(
        casing(&elite.viewmodel_actions["shoot_left"])
            .unwrap()
            .attachment,
        "shell_eject2"
    );
}

fn sheet_bytes() -> Vec<u8> {
    // A sequence header, a frame header and its one image. Offsets are field-relative.
    [
        8,
        1,
        7,
        1,
        24,
        1,
        1.0_f32.to_bits(),
        0,
        0,
        0,
        1.0_f32.to_bits(),
        8,
        1,
    ]
    .into_iter()
    .chain([0.25_f32, 0.25, 0.5, 0.75, 0.0, 0.0, 1.0, 1.0].map(f32::to_bits))
    .flat_map(u32::to_le_bytes)
    .collect()
}

#[test]
fn reads_duration_and_trimmed_rectangles_relative_to_the_full_frame() {
    let sequences = read_sequences(&sheet_bytes(), 1).unwrap();
    assert_eq!(sequences[0].id, 7);
    assert!(sequences[0].clamp);
    let frame = &sequences[0].frames[0];
    assert_eq!(frame.duration, 1.0);
    assert_eq!(frame.cropped, [0.25, 0.25, 0.5, 0.75]);
    assert_eq!(frame.uncropped, [0.0, 0.0, 1.0, 1.0]);
}

#[test]
fn accepts_point_crop_empty_frame_and_rejects_inverted_rectangles() {
    let mut empty = sheet_bytes();
    let point = [0.5_f32, 0.5, 0.5, 0.5];
    for (i, val) in point.into_iter().enumerate() {
        let at = 52 + i * 4;
        empty[at..at + 4].copy_from_slice(&val.to_le_bytes());
    }
    assert!(read_sequences(&empty, 1).is_ok());

    let mut bad_uncropped = sheet_bytes();
    bad_uncropped[76..80].copy_from_slice(&0.4_f32.to_le_bytes());
    assert!(read_sequences(&bad_uncropped, 1).is_err());
}

#[test]
fn refuses_truncated_or_oversized_sheet_tables() {
    let valid = sheet_bytes();
    for n in 0..valid.len() {
        assert!(read_sequences(&valid[..n], 1).is_err());
    }
    for (at, value) in [
        (0, i32::MIN.cast_unsigned()),
        (4, 65),
        (20, 1025),
        (44, i32::MAX.cast_unsigned()),
        (48, 2),
    ] {
        let mut bad = valid.clone();
        bad[at..at + 4].copy_from_slice(&value.to_le_bytes());
        assert!(read_sequences(&bad, 1).is_err());
    }
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn loads_installed_native_utility_sprites() {
    let store = Cs2AssetStore::open(std::env::var_os("VIBE_CS2_INSTALL").unwrap()).unwrap();
    let sprites = store.load_native_utility_sprites().unwrap();

    assert_eq!(sprites.fire.width(), 2048);
    assert_eq!(sprites.fire.height(), 1024);
    assert_eq!(sprites.fire.texture.encoding, Encoding::Bc3);
    assert_eq!(
        sprites
            .fire
            .sequences
            .iter()
            .map(|s| s.frames.len())
            .collect::<Vec<_>>(),
        [32, 33, 33, 33]
    );
    assert_eq!(sprites.molotov_outline.width(), 2048);
    assert_eq!(sprites.molotov_outline.sequences.len(), 4);
    assert_eq!(sprites.incendiary_outline.width(), 1024);
    assert_eq!(sprites.incendiary_outline.texture.encoding, Encoding::Bc6h);
    assert_eq!(sprites.incendiary_outline.sequences.len(), 7);
    assert_eq!(
        (
            sprites.molotov_center.width(),
            sprites.molotov_center.height()
        ),
        (1024, 1024)
    );
    assert_eq!(sprites.incendiary_gas.width(), 2048);
    assert_eq!(sprites.incendiary_sparks.texture.encoding, Encoding::Bc4);
    assert!(sprites.incendiary_sparks.texture.linear);
    assert_eq!(sprites.incendiary_surface.texture.encoding, Encoding::Bc3);
    for (sheet, count, frames) in [
        (&sprites.incendiary_sparks, 4, 25),
        (&sprites.incendiary_surface, 3, 30),
    ] {
        assert!((0..count).all(|id| sheet.sequence(id).is_some_and(|s| s.frames.len() == frames)));
    }
    assert!((0..8).all(|id| sprites.incendiary_gas.sequence(id).is_some()));
    assert_eq!(
        (
            sprites.ct_ignition_burst.width(),
            sprites.ct_ignition_burst.height()
        ),
        (1024, 1024)
    );
    assert!((0..8).all(|id| sprites.ct_ignition_burst.sequence(id).is_some()));
    assert!((15..=39).all(|id| sprites.impact_flecks.sequence(id).is_some()));

    // These distances refer to the compiled base atlas, before choosing
    // a smaller mip for upload. Motion atlas tiles have a different layout.
    for (base, motion, distance, height) in [
        (&sprites.fire, &sprites.fire_motion, -16., 2048.),
        (&sprites.molotov_outline, &sprites.fire_motion, -16., 2048.),
        (
            &sprites.molotov_center,
            &sprites.molotov_center_motion,
            -64.,
            4096.,
        ),
        (
            &sprites.incendiary_outline,
            &sprites.incendiary_outline_motion,
            -48.,
            4096.,
        ),
        (
            &sprites.incendiary_gas,
            &sprites.incendiary_gas_motion,
            -22.,
            4096.,
        ),
        (
            &sprites.ct_ignition_burst,
            &sprites.ct_ignition_burst_motion,
            -32.,
            4096.,
        ),
        (
            &sprites.incendiary_sparks,
            &sprites.incendiary_sparks_motion,
            -140.,
            2048.,
        ),
    ] {
        assert_eq!(motion.sheet.texture.encoding, Encoding::Bc3);
        assert!(motion.sheet.texture.linear);
        assert_eq!(motion.uv_scale, [distance / 4096., distance / height]);
        for seq in &base.sequences {
            let flow = motion.sheet.sequence(seq.id).unwrap();
            assert_eq!(flow.frames.len(), seq.frames.len());
            assert_ne!(flow.frames[1].uncropped, seq.frames[1].uncropped);
        }
    }

    assert_eq!(sprites.he_flare.encoding, Encoding::Bc3);
    assert_eq!(
        (
            sprites.he_flare.mips[0].width,
            sprites.he_flare.mips[0].height
        ),
        (512, 512)
    );
    assert_eq!(sprites.he_lens.encoding, Encoding::Bc3);
    assert_eq!(
        (
            sprites.he_lens.mips[0].width,
            sprites.he_lens.mips[0].height
        ),
        (256, 256)
    );
    for (sheet, width, height, frames) in [
        (&sprites.he_fireball_smoke, 1024, 1024, 32),
        (&sprites.he_fireball_heat, 512, 256, 16),
        (&sprites.he_fireball_flame, 512, 256, 16),
    ] {
        assert_eq!(sheet.texture.encoding, Encoding::Rgba8);
        assert_eq!((sheet.width(), sheet.height()), (width, height));
        assert_eq!(sheet.sequences.len(), 5);
        assert!(sheet.sequences.iter().all(|s| s.frames.len() == frames));
    }

    assert_eq!(sprites.smoke_noise_3d.dims, [128, 128, 128]);
    assert_eq!(sprites.smoke_noise_3d.data.len(), 2 * 128 * 128 * 128);
    assert_eq!(sprites.fire_noise.encoding, Encoding::Bc1);
    assert!(sprites.fire_noise.linear);
    assert_eq!(sprites.fire_noise.mips.len(), 8);
    for (level, mip) in sprites.fire_noise.mips.iter().enumerate() {
        let edge = 512 >> level;
        assert_eq!((mip.width, mip.height), (edge, edge));
        assert_eq!(mip.data.len(), (edge * edge / 2) as usize);
    }
    if store.engine_package_path().unwrap().is_some() {
        let noise = sprites.blue_noise.as_ref().unwrap();
        assert_eq!((noise.width, noise.height), (256, 256));
        assert_eq!(noise.data.len(), 256 * 256 * 4);
        assert!(
            noise
                .data
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] != p[1] && p[1] != p[2])
        );
        assert!(sprites.flash_sprite.is_some());
        let ring = sprites.muzzle_ring.as_ref().unwrap();
        assert_eq!(ring.encoding, Encoding::Bc1);
        let mip = &ring.mips[0];
        assert_eq!((mip.width, mip.height, mip.data.len()), (256, 256, 32768));
        let glow = sprites.screen_glow.as_ref().unwrap();
        assert_eq!(
            (glow.width(), glow.height(), glow.total_frames()),
            (128, 128, 1)
        );
    } else {
        assert!(sprites.blue_noise.is_none());
        assert!(sprites.flash_sprite.is_none());
        assert!(sprites.muzzle_ring.is_none());
    }

    assert_eq!(sprites.concrete_decal.encoding, Encoding::Bc7);
    assert_eq!(sprites.concrete_decal.mips[0].data.len(), 64 * 64);
    let package = store.package().unwrap();
    for (texture, paths) in [
        (&sprites.blood_decal_albedo, super::BLOOD_DECAL_ALBEDO),
        (&sprites.blood_decal_normal, super::BLOOD_DECAL_NORMAL),
    ] {
        assert_eq!(texture.encoding, Encoding::Bc7);
        let mip = &texture.mips[0];
        assert_eq!(
            (mip.width, mip.height, mip.data.len()),
            (512, 512, 512 * 512)
        );
        for (index, path) in paths.into_iter().enumerate() {
            let native = crate::vtex::read_vtex_archive_level(&package, path, 256).unwrap();
            let offset = (index % 2) * 1024 + (index / 2) * 64 * 2048;
            for (row, bytes) in native.data.as_chunks::<1024>().0.iter().enumerate() {
                let start = offset + row * 2048;
                assert_eq!(&mip.data[start..start + 1024], bytes, "{path} row {row}");
            }
        }
    }

    assert_eq!(sprites.fire_edge.count(), 177);
    assert!(sprites.fire_edge.opacity.is_none());
    assert_eq!(sprites.fire_filler.count(), 285);
    assert_eq!(sprites.fire_filler.opacity.as_ref().unwrap().len(), 285);
    assert_eq!(sprites.fire_filler.scratch.as_ref().unwrap().len(), 285);

    assert_eq!(sprites.particles.len(), particles::PARTICLE_GRAPHS.len());
    assert!(
        sprites
            .particles
            .get("heLens")
            .unwrap()
            .distance_alpha
            .is_some()
    );

    // Wave 4B child systems: exact authored values consumed by renderer fallbacks.
    let profile = |id: &str| sprites.particles.get(id).unwrap();
    assert_eq!(sprites.casings.models.len(), 8);
    assert_eq!(sprites.casings.materials.len(), 7);
    let casing_mesh = |id| &sprites.casings.models[profile(id).casing_model.unwrap()];
    assert_eq!(
        profile("casingDeagle").casing_model,
        profile("casing45").casing_model
    );
    assert_eq!(
        casing_mesh("casing57").material,
        casing_mesh("casingRifle").material
    );
    for material in &sprites.casings.materials {
        assert_eq!(material.color.encoding, Encoding::Bc1);
        assert_eq!(material.normal_roughness.encoding, Encoding::Bc7);
        assert_eq!(material.occlusion.encoding, Encoding::R8);
        assert_eq!(material.normal_roughness.mips[0].width, 512);
        assert_eq!(material.occlusion.mips[0].data.len(), 256 * 256);
        assert_eq!(material.metalness, 1.);
    }
    for (id, speed, length, diameter) in [
        ("casingDeagle", [250., 280.], 1.22457, 0.48635),
        ("casing9mm", [150., 200.], 0.75409, 0.39370),
        ("casing57", [200., 250.], 1.16239, 0.34771),
        ("casing45", [200., 220.], 1.22457, 0.48635),
        ("casingRifle", [200., 250.], 1.67805, 0.40471),
    ] {
        let casing = profile(id);
        assert_eq!(casing.birth_times, [0.04]);
        assert_eq!(casing.casing_yaw_degrees, Some([0., 360.]));
        assert_eq!(casing.radius, Some([1.5; 2]));
        assert_eq!(
            casing.radius_scale.unwrap_or(1.),
            if id == "casing57" { 0.75 } else { 1. }
        );
        assert_eq!(casing.gravity, Some([0., 0., -600.]));
        assert_eq!(casing.drag, Some(0.05));
        assert_eq!(
            casing.velocity,
            Some([[speed[0], 15., 50.], [speed[1], -5., 75.]])
        );
        let model = casing_mesh(id);
        let [x, y, z] = std::array::from_fn(|axis| {
            let values = model.positions.iter().map(|p| p[axis]);
            values.clone().fold(f32::NEG_INFINITY, f32::max) - values.fold(f32::INFINITY, f32::min)
        });
        assert!(model.triangles.len() >= 500);
        assert_eq!(model.positions.len(), model.uvs.len());
        assert!((x - length).abs() < 1e-4);
        assert!((y - diameter).abs() < 1e-4 && (z - diameter).abs() < 1e-4);
    }
    assert_eq!(profile("casingDeagle").rotation_rate, Some([3500., 4500.]));
    // The projectile references the weapon graph. It has renderers and
    // initializers but does not actually spawn a particle or child system.
    let bytes = store
        .package()
        .unwrap()
        .read("particles/weapons/cs_weapon_fx/weapon_incend_thrown.vpcf_c")
        .unwrap();
    let resource = crate::Resource::parse(&bytes).unwrap();
    let graph = crate::decode_kv3(resource.required(*b"DATA").unwrap().data).unwrap();
    for name in ["m_Emitters", "m_Children"] {
        assert_eq!(graph.get(name).unwrap().array().unwrap(), []);
    }
    assert!(graph.get("m_nInitialParticles").is_none());

    assert_eq!(sprites.screen_blood.sequences.len(), 16);
    for (texture, encoding, edge, levels) in [
        (&sprites.blood_gaussian, Encoding::Bc1, 512, 1),
        (&sprites.blood_breakup_tile, Encoding::Bc3, 1024, 9),
    ] {
        assert_eq!(texture.encoding, encoding);
        assert_eq!(texture.mips.len(), levels);
        assert_eq!(
            (texture.mips[0].width, texture.mips[0].height),
            (edge, edge)
        );
    }
    assert_eq!(sprites.blood_trail_low.sequences.len(), 4);
    assert_eq!(sprites.blood_trail_med.sequences.len(), 4);
    assert_eq!(sprites.blood_trail_high.sequences.len(), 3);
    for (base, motion, texels, levels) in [
        (
            &sprites.blood_trail_low,
            &sprites.blood_trail_low_motion,
            -22.,
            [2, 3],
        ),
        (
            &sprites.blood_trail_med,
            &sprites.blood_trail_med_motion,
            -30.,
            [2, 3],
        ),
        (
            &sprites.blood_trail_high,
            &sprites.blood_trail_high_motion,
            -30.,
            [2, 3],
        ),
        (&sprites.blood_top, &sprites.blood_top_motion, 1., [2, 2]),
        (
            &sprites.muzzle_alternate,
            &sprites.blood_mist_motion,
            -6.,
            [3, 1],
        ),
    ] {
        assert_eq!(
            [base.texture.mips.len(), motion.sheet.texture.mips.len()],
            levels
        );
        let expected = [base.width(), base.height()]
            .map(|size| texels / f32::from(u16::try_from(size).unwrap()));
        assert_eq!(motion.uv_scale, expected);
        assert!(motion.sheet.texture.linear);
        assert!(!base.texture.linear);
        assert_eq!(motion.sheet.texture.encoding, Encoding::Bc3);
        assert_eq!(motion.sheet.total_frames(), base.total_frames());
    }
    assert_eq!(sprites.muzzle_beam.width(), 4096);
    assert_eq!(sprites.muzzle_beam.texture.mips.len(), 3);
    assert_eq!(
        profile("bloodForward").motion_scale,
        Some(MotionScale::Texels([-8.; 2]))
    );
    assert_eq!(
        profile("bloodSprayHigh").motion_scale,
        Some(MotionScale::Texels([-16.; 2]))
    );
    assert_eq!(
        profile("bloodMistLow").motion_scale,
        Some(MotionScale::Texture)
    );
    assert_eq!(
        profile("bloodTrailHigh").motion_scale,
        Some(MotionScale::Texture)
    );
    assert_eq!(profile("bloodAwayHigh").motion_scale, None);
    assert_eq!(profile("bloodAwayMed").motion_scale, None);
    // Captured 64x1 sRGB resources for forward spray, core, low trail and
    // the high trail ramp shared by the medium impact's outward spray.
    let atlas = &sprites.blood_gradients;
    assert_eq!(atlas.encoding, Encoding::Rgba8);
    assert!(!atlas.linear);
    let mip = &atlas.mips[0];
    assert_eq!((mip.width, mip.height), (64, 5));
    let (rows, rest) = mip.data.as_chunks::<256>();
    assert_eq!(rest, b"");
    for (i, crc) in [
        (0, 0x9cc8_39ba),
        (1, 0x6f7d_5c7e),
        (2, 0x4e05_5dd6),
        (4, 0xd246_bd92),
    ] {
        assert_eq!(crc32fast::hash(&rows[i]), crc, "blood row {i}");
    }
    assert_eq!(profile("bloodTrailLow").high_detail_burst, Some(2));
    assert_eq!(profile("bloodTrailMed").speed, Some([50., 50.]));
    assert_eq!(profile("bloodTrailHigh").gravity, Some([0., 0., -550.]));
    assert_eq!(profile("bloodAwayMed").radius, Some([4., 8.]));
    assert_eq!(profile("bloodAwayHigh").high_detail_burst, Some(2));
    assert_eq!(profile("bloodForward").radius, Some([5., 8.]));
    assert_eq!(sprites.blood_top.sequences.len(), 3);
    assert_eq!(sprites.blood_core.sequences.len(), 5);
    assert_eq!(profile("bloodMistLow").radius, Some([7., 8.]));
    assert_eq!(profile("bloodMistLow").high_detail_burst, Some(3));
    assert_eq!(profile("bloodMistHigh").radius, Some([10., 15.]));
    assert_eq!(profile("bloodMistHigh").high_detail_burst, Some(3));
    let high = profile("bloodSprayHigh");
    assert_eq!(high.max_particles, Some(1));
    assert_eq!(high.high_detail_burst, Some(1));
    assert_eq!(high.radius, Some([14., 20.]));
    assert_eq!(high.age_noise, Some([0., 0.1]));
    assert_eq!(high.gravity, Some([0., 0., -100.]));
    assert_eq!(high.growth, Some([0.25, 1., 0.75]));
    let mist = profile("bloodMist");
    assert_eq!(mist.radius, Some([9., 12.]));
    assert_eq!(mist.high_detail_burst, Some(4));
    assert_eq!(mist.growth, Some([0.25, 3., 0.75]));
    assert_eq!(mist.velocity, Some([[-75., 20., -50.], [-250., 50., 50.]]));
    assert!(mist.frame_curve.is_some());
    let spray = profile("bloodSpray");
    assert_eq!(spray.radius, Some([11., 16.]));
    assert_eq!(spray.high_detail_burst, Some(3));
    assert_eq!(spray.age_noise, Some([0.25, 0.5]));
    assert_eq!(spray.life, Some([0.5, 0.7]));
    assert_eq!(spray.gravity, Some([0., 0., -250.]));
    assert!(spray.frame_curve.is_some());
    for (id, glow_radius) in [
        ("screenHitFront", 1.5),
        ("screenHitRear", 2.0),
        ("screenHitDirectional", 2.0),
        ("screenHitSimple", 3.0),
    ] {
        let hit = profile(id);
        assert_eq!(hit.opacity_curve.is_some(), id != "screenHitSimple");
        assert_eq!(hit.screen_glow_radius, Some(glow_radius));
        assert!(hit.screen_glow_alpha.is_some());
        assert!(hit.screen_glow_fade.is_some());
        assert!(hit.radius_curve.is_some());
        assert!(hit.damage_lifetime.is_some());
        assert!(hit.damage_radius.is_some());
        assert_eq!(hit.screen_warp.is_some(), id != "screenHitSimple");
    }
    let warp = profile("screenHitFront").screen_warp.as_ref().unwrap();
    assert_eq!(warp.min, [0.8, 1., 1.]);
    assert_eq!(warp.max, [1.; 3]);
    assert_eq!(warp.damage_curve[0][..2], [15., 1.]);
    assert_eq!(warp.damage_curve[3][..2], [65., 0.]);
    let warp = profile("screenHitRear").screen_warp.as_ref().unwrap();
    assert_eq!(warp.min, [1.; 3]);
    assert_eq!(warp.max, [1., 1.1, 1.]);
    let directional = profile("screenHitDirectional");
    let warp = directional.screen_warp.as_ref().unwrap();
    assert_eq!(warp.min, [0.8; 3]);
    assert_eq!(warp.max, [0.9; 3]);
    assert_eq!(directional.radius, Some([30., 30.]));
    assert_eq!(directional.radius_curve.as_ref().unwrap()[0][1], 40.);
    assert_eq!(directional.damage_radius.as_ref().unwrap()[0][1], 1.);
    assert_eq!(profile("screenHitFront").life, Some([0.35, 0.75]));
    let alternate = profile("muzzleAlternate");
    assert!(
        alternate
            .radius_curve
            .as_ref()
            .is_some_and(|knots| knots.iter().any(|k| k[1] > 1.0))
    );
    assert!(alternate.frame_ramp.is_some());
    assert!(alternate.frame_random.is_some() || alternate.frame_remap.is_some());
    assert!(profile("muzzleRifle").collection_scale.is_some());
    assert_eq!(profile("muzzleRifle").bloom_lighten, Some(true));
    assert_eq!(alternate.bloom_lighten, Some(false));
    let flame = &sprites.muzzle_fire;
    assert_eq!((flame.width(), flame.height()), (4096, 2048));
    assert_eq!(flame.texture.encoding, Encoding::Bc3);
    assert_eq!(flame.sequences.len(), 4);
    let deagle = profile("muzzleDeaglePov");
    assert_eq!(deagle.muzzle_layer, Some(MuzzleLayer::Ring(1.)));
    assert_eq!(deagle.add_self, Some(1.));
    assert_eq!(
        profile("muzzleSniper").muzzle_layer,
        Some(MuzzleLayer::Ring(0.5))
    );
    assert_eq!(profile("muzzleSmg").muzzle_layer, None);
    assert_eq!(profile("muzzleSmg").add_self, Some(1.));
    assert_eq!(
        profile("muzzleSmgAlternate").muzzle_layer,
        Some(MuzzleLayer::BloomSteam(1.))
    );
    assert_eq!(profile("muzzleSmgAlternate").add_self, Some(1.));
    let pistol = profile("muzzlePistol");
    assert_eq!(pistol.frame_random, Some([0.25, 0.8]));
    assert_eq!(pistol.frame_random_varying, Some(true));
    assert_eq!(pistol.frame_remap, None);
    assert_eq!(pistol.frame_ramp, Some(10.));
    assert_eq!(pistol.min_sim_time, Some(0.01));
    assert_eq!(pistol.radius_scale, Some(0.5));
    assert_eq!(pistol.pov_radius_scale, Some(1.5));
    let pistol_alt = profile("muzzlePistolAlternate");
    assert_eq!(pistol_alt.life, Some([0.05, 0.075]));
    assert_eq!(pistol_alt.max_particles, Some(6));
    assert_eq!(pistol_alt.min_sim_time, Some(0.0075));
    assert_eq!(pistol_alt.offset, Some([[0.; 3], [13., 1., 1.]]));
    assert_eq!(pistol_alt.radius_scale, Some(1.));
    assert_eq!(pistol_alt.pov_radius_scale, Some(1.5));
    assert_eq!(pistol_alt.frame_remap, Some([0.35, 0.85]));
    assert_eq!(pistol_alt.frame_random, None);
    assert_eq!(pistol_alt.bloom_overbright, Some(4.));
    let pistol_beam = profile("muzzlePistolBeam");
    assert_eq!(pistol_beam.frame_random, Some([0.1, 0.85]));
    assert_eq!(pistol_beam.frame_random_varying, Some(false));
    assert_eq!(pistol_beam.frame_remap, None);
    assert_eq!(pistol_beam.birth_times, [0.0075]);
    assert_eq!(pistol_beam.trail_time, Some([0.1, 0.15]));
    assert_eq!(pistol_beam.velocity, Some([[-60., 0., 0.], [-90., 0., 0.]]));
    let trail = pistol_beam.trail.as_ref().unwrap();
    assert_eq!(trail.count, 1);
    assert!(trail.shared_time);
    assert_eq!(trail.time_ramp, 4.);
    assert_eq!(trail.radius_taper, 3.);
    assert_eq!(
        trail
            .bloom_layers
            .iter()
            .map(|l| (l.flame, l.lighten))
            .collect::<Vec<_>>(),
        [(false, true), (true, true), (false, false)]
    );
    let pistol_light = profile("muzzlePistolLight");
    assert_eq!(pistol_light.radius, Some([80.; 2]));
    assert_eq!(pistol_light.radius_scale, Some(1.75));
    assert_eq!(pistol_light.pov_radius_scale, Some(1. / 1.75));
    assert_eq!(pistol_light.light_radius_scale, Some(0.5));
    assert_eq!(pistol_light.light_intensity, Some(0.1));
    let steam = &sprites.muzzle_bloom_steam;
    assert_eq!((steam.width(), steam.height()), (1024, 512));
    assert_eq!(steam.texture.encoding, Encoding::Bc3);
    assert_eq!(steam.sequence(0).unwrap().frames.len(), 26);
    assert_eq!(deagle.initial_particles, Some(8));
    assert_eq!(deagle.position_lock_start, Some(0.25));
    assert_eq!(deagle.min_sim_time, Some(0.0075));
    assert_eq!(deagle.max_sim_time, Some(0.0167));
    assert_eq!(deagle.max_particles, Some(9));
    assert_eq!(deagle.life, Some([0.056, 0.075]));
    assert_eq!(deagle.roll_degrees, Some([-180., -120.]));
    assert_eq!(deagle.alpha_scale, Some(0.25));
    assert_eq!(deagle.bloom_alpha_scale, Some(0.25));
    assert_eq!(deagle.bloom_lighten, Some(false));
    assert_eq!(deagle.pov_alpha2_scale, None);
    assert_eq!(deagle.radius_scale, Some(0.75));
    assert_eq!(deagle.growth, Some([1., 1.5, 0.5]));
    assert_eq!(deagle.offset, Some([[15., 0., 0.], [40., 0., 0.]]));
    assert_eq!(deagle.velocity, Some([[60., 0., 0.]; 2]));
    assert_eq!(
        deagle.collection_curve.as_ref().unwrap().last().unwrap()[0],
        5.
    );
    assert_eq!(deagle.frame_ramp, Some(2.));
    let light = profile("muzzleDeagleLight");
    assert_eq!(light.life, Some([0.025; 2]));
    assert_eq!(light.radius, Some([200.; 2]));
    assert_eq!(light.light_intensity, Some(0.5));
    let deagle_beam = profile("muzzleDeagleBeam");
    assert_eq!(deagle_beam.position_lock_start, Some(0.25));
    assert_eq!(deagle_beam.birth_times, [0.0075]);
    assert_eq!(deagle_beam.life, Some([0.025, 0.055]));
    assert_eq!(
        deagle_beam.velocity,
        Some([[-105., 0., 0.], [-85., 0., 0.]])
    );
    assert_eq!(deagle_beam.trail.as_ref().unwrap().count, 3);
    let deagle_bloom = &deagle_beam.trail.as_ref().unwrap().bloom_layers;
    assert_eq!(deagle_bloom.len(), 1);
    assert!(deagle_bloom[0].lighten);
    assert_eq!(deagle_bloom[0].radius_scale, 2.);
    assert_eq!(deagle_bloom[0].head_color, [255.; 3]);
    assert_eq!(deagle_bloom[0].tint, [241., 194., 137.]);
    assert_eq!(deagle_beam.frame_remap, None);
    assert_eq!(deagle_beam.frame_random, Some([0.65, 0.85]));
    assert_eq!(deagle.frame_random, Some([0.4, 0.6]));
    let smoke = profile("muzzleDeagleSmokePov");
    assert_eq!(smoke.max_particles, Some(3));
    assert_eq!(smoke.life, Some([0.2; 2]));
    assert_eq!(smoke.velocity, Some([[-40., 0., 0.], [20., 0., 0.]]));
    assert_eq!(smoke.speed, Some([200., 1000.]));
    assert_eq!(smoke.local_offset, Some([[1., 0., 0.]; 2]));
    assert_eq!(smoke.radius_curve.as_ref().unwrap()[0][1], 4.1008);
    assert_eq!(smoke.alpha2_curve.as_ref().unwrap()[0][1], 0.1212);
    assert_eq!(smoke.frame_bias, Some(0.705));
    assert_eq!(smoke.life_bias, None);
    assert_eq!(smoke.growth, Some([0., 4., 0.85]));
    assert_eq!(smoke.fade_size, Some([0.3, 0.5]));
    let smg = profile("muzzleSmg");
    assert_eq!(smg.life_bias, Some(ParticleBias::Exponential(-0.052_632)));
    assert_eq!(smg.min_sim_time, Some(0.0045));
    assert_eq!(smg.max_particles, Some(6));
    assert_eq!(smg.radius_scale, Some(0.5));
    assert_eq!(smg.pov_radius_scale, Some(0.5));
    assert_eq!(smg.alpha_scale, Some(0.5));
    assert_eq!(smg.bloom_alpha_scale, None);
    assert_eq!(smg.bloom_lighten, Some(true));
    assert_eq!(smg.pov_alpha2_scale, Some(0.5));
    assert_eq!(smg.offset, Some([[3., 0., 0.], [10., 0., 0.]]));
    assert_eq!(smg.growth, Some([1., 2., 0.5]));
    assert_eq!(smg.frame_ramp, Some(10.));
    let alternate = profile("muzzleSmgAlternate");
    assert_eq!(
        alternate.life_bias,
        Some(ParticleBias::Exponential(-0.210_526))
    );
    assert_eq!(alternate.bloom_lighten, Some(false));
    assert_eq!(alternate.min_sim_time, Some(0.00425));
    assert_eq!(alternate.max_particles, Some(6));
    assert_eq!(alternate.pov_radius_scale, Some(0.5));
    assert_eq!(alternate.pov_alpha2_scale, Some(0.5));
    assert_eq!(alternate.render_tint, Some([205., 133., 63.]));
    assert_eq!(alternate.offset, Some([[0.; 3], [15., 1., 1.]]));
    assert_eq!(profile("muzzleSmgLight").life, Some([0.052; 2]));
    assert_eq!(profile("muzzleSmgSmoke").max_velocity, Some(200.));
    assert_eq!(profile("muzzleSmgSmoke").frame_bias, Some(0.705));
    let spark = profile("muzzleSpark");
    assert_eq!(spark.age_noise, Some([0., 0.8]));
    assert_eq!(spark.life, Some([0.05, 0.65]));
    assert_eq!(
        spark.velocity,
        Some([[200., -300., -300.], [401., 300., 300.]])
    );
    assert_eq!(spark.color_fade_window, Some([0.25, 1.]));
    let trails = spark.spark.as_ref().unwrap();
    assert_eq!(trails.burst, [4., 12.]);
    assert_eq!(trails.trail_end, Some(0.65));
    assert_eq!(trails.layers.len(), 2);
    assert_eq!(trails.layers[0].length_scale, 2.);
    assert_eq!(trails.layers[1].radius_scale, 5.);
    let smg_spark = profile("muzzleSmgSpark");
    assert_eq!(smg_spark.speed, Some([100.; 2]));
    assert_eq!(
        smg_spark.velocity,
        Some([[200., -300., -300.], [401., 200., 150.]])
    );
    assert_eq!(smg_spark.trail_time, Some([0.025; 2]));
    let trails = smg_spark.spark.as_ref().unwrap();
    assert_eq!(trails.burst, [2.; 2]);
    assert_eq!(trails.layers.len(), 1);
    assert_eq!(trails.layers[0].max_size, Some(0.01));
    assert_eq!(profile("muzzlePistolSpark").speed, Some([100., 150.]));
    assert_eq!(profile("muzzleShotgunSpark").speed, Some([0., 150.]));
    assert_eq!(profile("muzzleMachineGunSpark").spark, spark.spark);
    let sniper_spark = profile("muzzleSniperSpark");
    assert_eq!(sniper_spark.life, Some([0.15, 0.4]));
    assert_eq!(sniper_spark.trail_time, Some([0.1; 2]));
    assert_eq!(sniper_spark.max_trail_length, Some(10.));
    let trails = sniper_spark.spark.as_ref().unwrap();
    assert_eq!(trails.burst, [9., 12.]);
    assert_eq!(trails.layers.len(), 2);
    assert_eq!(trails.layers[0].length_scale, 1.);
    assert_eq!(trails.layers[1].length_scale, 3.);
    assert_eq!(trails.layers[0].fade_in, 0.);
    assert_eq!(trails.trail_end, None);
    let curve = trails.trail_curve.as_ref().unwrap();
    assert_eq!(curve.len(), 3);
    assert_eq!(curve[1], [0.582_801, 0.017_776, 0.138_072, 0.138_072]);
    assert_eq!(profile("tracerSmg").color, Some([[247., 210., 185.]; 2]));
    assert!(profile("tracerSmg").tracer.is_none());
    let spark = &sprites.impact_spark.texture;
    assert_eq!(spark.encoding, Encoding::Bc3);
    assert_eq!(spark.mips.len(), 3);
    for (i, mip) in spark.mips.iter().enumerate() {
        assert_eq!((mip.width, mip.height), (256 >> i, 128 >> i));
    }
    assert_eq!(crc32fast::hash(&spark.mips[0].data), 0xd3b3_fbd4);
    // RenderTrails binds the same two procedural RGBA8 sRGB ramps on
    // the additive and blend-add draws for every flying tracer.
    for (ramp, crc) in sprites
        .tracer_gradients
        .iter()
        .zip([0x1475_88f4, 0x0062_ec42])
    {
        assert!(!ramp.linear);
        assert_eq!(ramp.encoding, Encoding::Rgba8);
        assert_eq!(ramp.mips.len(), 1);
        let mip = &ramp.mips[0];
        assert_eq!((mip.width, mip.height), (64, 1));
        assert_eq!(crc32fast::hash(&mip.data), crc);
    }
    for texture in [
        &sprites.tracer_rope,
        &sprites.tracer_tintable,
        &sprites.tracer_machine_bloom,
    ] {
        let image = &texture.mips[0];
        assert_eq!((image.width, image.height), (128, 256));
    }
    for noise in [
        &sprites.tracer_noise,
        &sprites.tracer_simplex,
        &sprites.tracer_worley,
    ] {
        assert!(!noise.linear);
        assert_eq!(noise.encoding, Encoding::Bc1);
        assert_eq!(noise.mips.len(), 9);
        for (i, mip) in noise.mips.iter().enumerate() {
            let edge = 1024 >> i;
            assert_eq!((mip.width, mip.height), (edge, edge));
            assert_eq!(mip.data.len(), (edge * edge / 2) as usize);
        }
    }
    let smg = profile("tracerSmg");
    assert_eq!(smg.radius, Some([2.5; 2]));
    assert_eq!(smg.radius_scale, Some(0.75));
    assert_eq!(smg.overbright, Some(2.));
    let rope = smg.rope.as_deref().unwrap();
    assert_eq!(rope.nodes, 6);
    assert_eq!(rope.subdivisions, 2);
    assert_eq!(rope.distortion_bounds, [0., 4.]);
    assert_eq!(rope.scroll_rate, -18000.);
    assert_eq!(rope.texture_scale, [0.75, 4.]);
    assert_eq!(rope.noise_scale, [15., 5.]);
    assert_eq!(rope.noise_offset, [0.3, 15.]);
    assert_eq!(rope.noise_v.len(), 2);
    assert_eq!(rope.distortion.len(), 4);
    assert_eq!(rope.node_alpha, [0.25, 1.]);
    assert_eq!(rope.bloom_tint, [255., 227., 227.]);
    let aug = profile("tracerAug");
    assert_eq!(aug.radius_curve.as_ref().unwrap()[0][1], 2.);
    let aug = aug.rope.as_deref().unwrap();
    assert_eq!(aug.subdivisions, 2);
    assert_eq!(aug.distortion_bounds, [0., 5.]);
    assert_eq!((aug.nodes, aug.scroll_rate, aug.offset), (2, -20500., 500.));
    assert_eq!(aug.noise_scale, [30., 10.]);
    assert_eq!(aug.node_alpha, [1.; 2]);
    assert_eq!(aug.bloom_tint, [255.; 3]);
    let machine = profile("tracerMachineGun");
    assert_eq!(machine.radius_scale, Some(1.25));
    assert_eq!(machine.radius_curve.as_ref().unwrap()[0][1], 1.);
    let machine = machine.rope.as_deref().unwrap();
    assert_eq!(machine.subdivisions, 2);
    assert_eq!(machine.distortion_bounds, [0., 5.]);
    assert_eq!(
        (machine.nodes, machine.scroll_rate, machine.offset),
        (3, -15500., 200.)
    );
    assert_eq!(machine.life_distance, 300.);
    let pistol = profile("tracerPistol");
    assert_eq!(pistol.speed, Some([18_000.; 2]));
    assert_eq!(pistol.trail_time, Some([0.05; 2]));
    let pistol = pistol.tracer.as_deref().unwrap();
    assert_eq!(pistol.fade_in, [0.2, 0.35]);
    assert_eq!(pistol.time_scale, [0.5, 1.]);
    assert_eq!(pistol.distance, [100., 4800.]);
    assert_eq!(pistol.distance_scale, [1., 1.2]);
    assert_eq!(pistol.layers[0].texture_scale, [5., -1.5]);
    assert_eq!(pistol.layers[1].texture_offset, [0.4, 0.9]);
    assert_eq!(pistol.layers[1].size, [0.0005, 0.005]);
    let rifle = profile("tracerRifle").tracer.as_deref().unwrap();
    assert_eq!(rifle.layers.map(|pass| pass.length_fade_in), [0.08, 0.095]);
    assert_eq!(rifle.layers.map(|pass| pass.radius_scale), [0.5, 0.75]);
    assert_eq!(rifle.lifetime_distance, Some([0., 180.]));
    assert_eq!(
        profile("tracerRifle").trail_time_bias,
        Some(ParticleBias::Exponential(-0.57))
    );
    let sniper = profile("tracerSniper").tracer.as_deref().unwrap();
    assert_eq!(sniper.radius_scale, [0.5, 1.]);
    assert_eq!(sniper.layers[0].fade_size, Some([0.015, 0.025]));
    let ssg = profile("tracerSsg").tracer.as_deref().unwrap();
    assert_eq!(ssg.lifetime_distance, Some([150., 180.]));
    assert_eq!(ssg.radius_scale, [1.; 2]);
    let scar = profile("tracerScar").tracer.as_deref().unwrap();
    assert_eq!(scar.lifetime_distance, None);
    assert_eq!(scar.time_scale, [1.; 2]);
    assert_eq!(scar.distance, [0., 6400.]);
    let shotgun = profile("tracerShotgun");
    assert_eq!(shotgun.speed, Some([24000., 24500.]));
    assert_eq!(shotgun.trail_time, Some([0.03, 0.05]));
    let shotgun = shotgun.tracer.as_deref().unwrap();
    assert_eq!(shotgun.distance, [100., 1200.]);
    assert_eq!(shotgun.fade_in, [0.15, 0.25]);
    assert_eq!(sprites.muzzle_beam.sequences.len(), 4);
    let beam = profile("muzzleSmgBeam");
    assert_eq!(beam.life_bias, Some(ParticleBias::Exponential(-0.105_263)));
    assert_eq!(
        beam.radius_bias,
        Some(ParticleBias::Exponential(-0.157_895))
    );
    assert_eq!(beam.trail_time_bias, Some(ParticleBias::Standard(-0.025)));
    assert_eq!(beam.min_sim_time, Some(0.0075));
    assert_eq!(beam.birth_times, [0.0075]);
    assert_eq!(beam.frame_random, Some([0.1, 0.85]));
    assert_eq!(beam.trail_time, Some([0.2, 0.45]));
    assert_eq!(beam.pov_radius_scale, Some(0.75));
    let trail = beam.trail.as_ref().unwrap();
    assert_eq!(trail.count, 4);
    assert!(trail.shared_time);
    assert_eq!(trail.head_color, [65.; 3]);
    assert_eq!(trail.tail_color, [255., 165., 0.]);
    assert_eq!(trail.radius_taper, 3.);
    assert_eq!(trail.time_ramp, 4.);
    assert_eq!(trail.pov_time_scale, 0.3);
    let ring = trail.ring.unwrap();
    assert_eq!(ring.particles_per_orbit, 5.);
    assert_eq!(ring.initial_radius, 0.1);
    assert_eq!(ring.pitch_degrees, 90.);
    assert_eq!(beam.speed, Some([-45.; 2]));
    let layers = &trail.bloom_layers;
    assert_eq!(layers.len(), 3);
    for layer in layers.iter() {
        assert!(!layer.lighten);
        assert_eq!(layer.overbright, 4.);
    }
    assert_eq!(layers[0].head_color, [255.; 3]);
    assert_eq!(layers[0].radius_scale, 0.5);
    assert_eq!(layers[1].head_color, [226., 151., 94.]);
    assert_eq!(layers[1].tail_color, [228., 139., 39.]);
    assert_eq!(layers[1].taper, 0.5);
    assert_eq!(layers[2].head_color, trail.head_color);
    assert_eq!(layers[2].taper, 3.);
    let beam = profile("muzzleAugBeam");
    assert!(!beam.trail.as_ref().unwrap().shared_time);
    assert_eq!(
        beam.trail_time_bias,
        Some(ParticleBias::Exponential(-0.157_895))
    );
    assert_eq!(beam.trail.as_ref().unwrap().ring, None);
    assert_eq!(&beam.trail.as_ref().unwrap().bloom_layers, deagle_bloom);
    assert_eq!(beam.frame_random, deagle_beam.frame_random);
    assert_eq!(beam.trail.as_ref().unwrap().count, 3);
    assert_eq!(beam.velocity, Some([[-105., 0., 0.], [-85., 0., 0.]]));
    // explosion_hegrenade_brief_debris: InitFloat life/radius, RandomColor, VelocityRandom, BasicMovement.
    let debris = profile("heBriefDebris");
    assert_eq!(debris.max_particles, Some(9));
    assert_eq!(debris.life, Some([0.25, 0.5]));
    assert_eq!(debris.radius, Some([2.0, 3.0]));
    assert_eq!(debris.color, Some([[160.0; 3], [96.0; 3]]));
    assert_eq!(debris.gravity, Some([0.0, 0.0, -500.0]));
    assert_eq!(
        debris.velocity,
        Some([[-300.0, -300.0, 100.0], [300.0, 300.0, 600.0]])
    );
    // explosion_hegrenade_brief_smoke_ground: RingWave speed, InterpolateRadius, BasicMovement drag.
    let ground = profile("heBriefSmokeGround");
    assert_eq!(ground.max_particles, Some(4));
    assert_eq!(ground.life, Some([0.75, 3.0]));
    assert_eq!(ground.radius, Some([56.25, 112.5]));
    assert_eq!(ground.alpha, Some([0.811_765, 0.874_51]));
    assert_eq!(ground.color, Some([[223.0; 3], [223.0; 3]]));
    assert_eq!(ground.growth, Some([0.333, 1.0, 0.8125]));
    assert_eq!(ground.speed, Some([25.0, 200.0]));
    assert_eq!(ground.drag, Some(0.1));
    let embers = profile("heBriefEmbers");
    assert_eq!(
        (embers.max_particles, embers.gravity),
        (Some(16), Some([0.0, 0.0, -250.0]))
    );
    let blasts = profile("heBriefSmokeBlasts");
    assert_eq!(
        (blasts.max_particles, blasts.radius),
        (Some(1), Some([30.0, 60.0]))
    );
    let molotov_embers = profile("molotovEmbers");
    assert_eq!(molotov_embers.max_particles, Some(200));
    assert_eq!(molotov_embers.life, Some([1.5, 2.0]));
    assert_eq!(molotov_embers.gravity, Some([0.0, 0.0, 35.0]));
    assert_eq!(profile("molotovBase").radius, Some([25.0, 25.0]));
    assert_eq!(profile("molotovEndSmoke").max_particles, Some(65));
    assert_eq!(profile("incendiaryNapalm").max_particles, Some(900));
    assert_eq!(profile("impactGlassBits").gravity, Some([0.0, 0.0, -400.0]));
    assert_eq!(profile("impactConcreteBase").max_particles, Some(2));
    let helmet = profile("helmetSparks");
    assert_eq!(helmet.max_particles, Some(15));
    assert_eq!(helmet.life, Some([0.05, 0.3]));
    assert_eq!(helmet.max_trail_length, Some(25.));
    assert_eq!(
        helmet.velocity,
        Some([[-900., -900., 550.], [900., 900., 950.]])
    );
    let contact = profile("helmetContact");
    assert_eq!(contact.max_particles, Some(2));
    assert_eq!(contact.trail_time, Some([0.0142, 0.0205]));
    assert_eq!(contact.growth, Some([4., 0.5, 0.95]));
    assert_eq!(contact.max_trail_length, Some(64.));
    assert_eq!(profile("helmetTrails").trail_time, Some([0.01, 0.071]));
    assert_eq!(profile("helmetGlow").overbright, Some(8.));
    assert_eq!(profile("helmetHalo").life, Some([0.1, 0.1]));
}
