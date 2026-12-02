use super::*;
use std::path::{Path, PathBuf};

fn fixture_manifest() -> Manifest {
    Manifest {
        volumes: vec![ProbeVolume {
            origin: [16., -32., 8.],
            rows: [[0., 1., 0.], [-1., 0., 0.], [0., 0., 1.]],
            scales: [2., 1., 0.5],
            mins: [-4.; 3],
            maxs: [4.; 3],
            dimensions: [2; 3],
            irradiance: 0,
            sun_dimensions: [2; 3],
            sun: 192,
        }],
    }
}

#[test]
fn reproduces_light_probe_golden_fixture() {
    let mut binary = Vec::new();
    for cell in 1_u32..=8 {
        for face in 1..=6 {
            let value = cell * face;
            let word = (16 << 27) | (value << 18) | ((2 * value) << 9) | (4 * value);
            binary.extend(word.to_le_bytes());
        }
    }
    binary.extend([0, 32, 64, 96, 128, 160, 192, 255]);
    let bytes = FORMAT
        .seal(&fixture_manifest(), binary, FORMAT.limit)
        .unwrap();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/map_light_probes.vlpv");
    if std::env::var_os("VIBE_WRITE_FIXTURE").is_some() {
        std::fs::write(&path, &bytes).unwrap();
    }
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    validate_map_light_probes(&bytes).unwrap();
}

#[test]
fn rejects_invalid_box_size_or_noncontiguous_probe_views() {
    for change in [
        (|v: &mut ProbeVolume| v.dimensions = [0, 1, 1]) as fn(&mut ProbeVolume),
        |v| v.dimensions = [65_536, 1, 1],
        |v| v.dimensions = [65_535; 3],
        |v| v.scales[0] = 0.,
        |v| v.maxs[2] = v.mins[2],
        |v| v.sun_dimensions = [3, 1, 1],
        |v| v.irradiance = 4,
        |v| v.sun = 196,
    ] {
        let mut manifest = fixture_manifest();
        change(&mut manifest.volumes[0]);
        let bytes = FORMAT.seal(&manifest, vec![0; 200], FORMAT.limit).unwrap();
        assert!(validate_map_light_probes(&bytes).is_err());
    }
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL and VIBE_SCENE_OUT"]
fn exports_the_light_probes_of_installed_maps() {
    let store = crate::Cs2AssetStore::open(std::env::var_os("VIBE_CS2_INSTALL").unwrap()).unwrap();
    let out = PathBuf::from(std::env::var_os("VIBE_SCENE_OUT").unwrap());
    std::fs::create_dir_all(&out).unwrap();
    for map in std::env::var("VIBE_CS2_MAPS")
        .unwrap_or_else(|_| "de_mirage".into())
        .split(',')
    {
        let sources = store.map_scene_sources(map).unwrap();
        let start = std::time::Instant::now();
        let bytes = build_map_light_probes(&sources).unwrap();
        validate_map_light_probes(&bytes).unwrap();
        let (manifest, _) = FORMAT.open::<Manifest>(&bytes).unwrap();
        println!(
            "{map}: {} light volumes, {} bytes, {:?}",
            manifest.volumes.len(),
            bytes.len(),
            start.elapsed()
        );
        std::fs::write(out.join(format!("{map}.vlpv")), bytes).unwrap();
    }
}
