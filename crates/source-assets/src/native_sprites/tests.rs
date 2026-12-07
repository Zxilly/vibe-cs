use crate::{Cs2AssetStore, Encoding};

use super::{PROCEDURAL_BLUE_NOISE_EDGE, particles, sheet::read_sequences};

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
        (sprites.he_flare.mips[0].width, sprites.he_flare.mips[0].height),
        (512, 512)
    );
    assert_eq!(sprites.he_lens.encoding, Encoding::Bc3);
    assert_eq!(
        (sprites.he_lens.mips[0].width, sprites.he_lens.mips[0].height),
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
        assert_eq!(sprites.blue_noise.dims, [256, 256]);
        assert_eq!(sprites.blue_noise.data.len(), 256 * 256);
        assert!(sprites.flash_sprite.is_some());
    } else {
        assert_eq!(
            sprites.blue_noise.dims,
            [PROCEDURAL_BLUE_NOISE_EDGE, PROCEDURAL_BLUE_NOISE_EDGE]
        );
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
}
