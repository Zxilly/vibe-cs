use crate::{Cs2AssetStore, Encoding};

use super::{particles, sheet::read_sequences};

#[test]
fn resolve_noise_is_optional_without_core() {
    assert!(super::read_blue_noise(None).unwrap().is_none());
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
    assert!((0..8).all(|id| sprites.incendiary_gas.sequence(id).is_some()));
    assert_eq!(
        (
            sprites.ct_ignition_burst.width(),
            sprites.ct_ignition_burst.height()
        ),
        (1024, 1024)
    );
    assert!((0..8).all(|id| sprites.ct_ignition_burst.sequence(id).is_some()));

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
    } else {
        assert!(sprites.blue_noise.is_none());
    }

    assert_eq!(sprites.blood_decal_albedo.encoding, Encoding::Bc7);
    assert_eq!(
        (
            sprites.blood_decal_albedo.mips[0].width,
            sprites.blood_decal_albedo.mips[0].height
        ),
        (512, 512)
    );
    assert_eq!(sprites.blood_decal_normal.encoding, Encoding::Bc7);
    assert_eq!(
        (
            sprites.blood_decal_normal.mips[0].width,
            sprites.blood_decal_normal.mips[0].height
        ),
        (512, 512)
    );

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
    assert_eq!(sprites.screen_blood.sequences.len(), 16);
    for id in ["screenHitFront", "screenHitRear"] {
        let hit = profile(id);
        assert!(hit.opacity_curve.is_some());
        assert!(hit.radius_curve.is_some());
        assert!(hit.damage_lifetime.is_some());
        assert!(hit.damage_radius.is_some());
    }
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
    assert_eq!(
        profile("bloodDrops").color,
        Some([[147.0, 2.0, 2.0], [97.0, 1.0, 1.0]])
    );
}
