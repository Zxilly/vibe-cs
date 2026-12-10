use super::{
    super::post_volumes::{Bounds, hull_bounds, post_volumes, world_bounds},
    *,
};
use crate::map_scene::{NativePostEffects, NativePostVolume, blend_post_volumes};

fn graded_vpost() -> Kv3Value {
    object([
        ("m_bHasVignetteParams", Kv3Value::Bool(true)),
        (
            "m_vignetteParams",
            object([
                ("m_flVignetteStrength", number(0.5)),
                ("m_flRadius", number(1.25)),
                ("m_flFeather", number(0.4)),
            ]),
        ),
        ("m_bHasLocalContrastParams", Kv3Value::Bool(true)),
        (
            "m_localConstrastParams",
            object([("m_flLocalContrastStrength", number(0.75))]),
        ),
        ("m_flGrainStrength", number(0.125)),
        ("m_flChromaticAberrationStrength", number(0.25)),
        ("m_nColorCorrectionVolumeDim", Kv3Value::Integer(32)),
    ])
}

#[test]
fn reads_vpost_screen_effects_and_lut_presence() {
    let parsed = effects(&graded_vpost());
    assert_eq!(parsed.vignette_strength, 0.5);
    assert!((parsed.vignette_start - 0.75).abs() < 1e-6);
    assert_eq!(parsed.vignette_end, 1.25);
    assert_eq!(parsed.local_contrast, 0.75);
    assert_eq!(parsed.grain_strength, 0.125);
    assert_eq!(parsed.chromatic_aberration, 0.25);
    assert_eq!(parsed.color_correction_weight, 1.0);

    // A VPOST without the optional blocks leaves every effect inactive.
    let bare = object([("m_bHasVignetteParams", Kv3Value::Bool(false))]);
    assert_eq!(effects(&bare), NativePostEffects::default());
}

#[test]
fn keeps_the_master_and_drops_brush_volumes_without_a_hull() {
    let mut source = Source::default();
    source
        .data
        .insert("graded.vpost".to_owned(), graded_vpost());
    source.data.insert("bare.vpost".to_owned(), object([]));
    let entities = [
        entity(
            "post_processing_volume",
            &[
                ("master", Kv3Value::Bool(true)),
                ("postprocessing", text("bare.vpost")),
            ],
        ),
        // Its brush model is not installed, so it has no box and would
        // otherwise override the master map-wide.
        entity(
            "post_processing_volume",
            &[
                ("model", text("maps/x/entities/missing.vmdl")),
                ("priority", number(2.0)),
                ("fadedistance", number(20.0)),
                ("postprocessing", text("graded.vpost")),
            ],
        ),
        entity(
            "post_processing_volume",
            &[
                ("master", Kv3Value::Bool(true)),
                ("startdisabled", Kv3Value::Bool(true)),
                ("postprocessing", text("graded.vpost")),
            ],
        ),
        entity(
            "post_processing_volume",
            &[("postprocessing", text("absent.vpost"))],
        ),
    ];
    let volumes = post_volumes(&mut source, &entities);
    assert_eq!(volumes.len(), 1);
    assert!(volumes[0].master && volumes[0].bounds.is_none());
    let boxed = [[-1.0; 3], [1.0; 3]];
    let local = volume(&entities[1], &graded_vpost(), Some(boxed));
    assert_eq!(
        (
            local.master,
            local.priority,
            local.fade_distance,
            local.bounds
        ),
        (false, 2, 20.0, Some(boxed))
    );
}

fn physics(hulls: &[([f32; 3], [f32; 3])]) -> Kv3Value {
    let hulls = hulls
        .iter()
        .map(|&(low, high)| {
            object([(
                "m_Hull",
                object([(
                    "m_Bounds",
                    object([
                        ("m_vMinBounds", numbers(low)),
                        ("m_vMaxBounds", numbers(high)),
                    ]),
                )]),
            )])
        })
        .collect();
    object([(
        "m_parts",
        Kv3Value::Array(vec![object([(
            "m_rnShape",
            object([("m_hulls", Kv3Value::Array(hulls))]),
        )])]),
    )])
}

fn near(actual: Bounds, expected: Bounds) {
    for (got, want) in actual.as_flattened().iter().zip(expected.as_flattened()) {
        assert!((got - want).abs() < 1e-4, "{actual:?} != {expected:?}");
    }
}

#[test]
fn brush_bounds_are_the_physics_hulls_carried_into_the_world() {
    // ar_pool_day's underwater brush hull, and a second hull beside it.
    let hulls = physics(&[
        ([-128.0, -192.0, -28.0], [128.0, 192.0, 34.0]),
        ([100.0, 0.0, 0.0], [200.0, 10.0, 10.0]),
    ]);
    assert_eq!(
        hull_bounds(&hulls),
        Some([[-128.0, -192.0, -28.0], [200.0, 192.0, 34.0]])
    );
    assert_eq!(hull_bounds(&object([])), None);
    assert_eq!(hull_bounds(&physics(&[])), None);
    assert_eq!(hull_bounds(&physics(&[([1.0; 3], [0.0; 3])])), None);

    let unit = [[-1.0, -2.0, -3.0], [1.0, 2.0, 3.0]];
    near(
        world_bounds(unit, [10.0, 0.0, 0.0], [0.0; 3], [1.0; 3]),
        [[9.0, -2.0, -3.0], [11.0, 2.0, 3.0]],
    );
    // Yaw 90 turns model +X to world +Y and model +Y to world -X; scales
    // apply along the model axes before the turn.
    near(
        world_bounds(
            [[0.0, -1.0, -1.0], [4.0, 1.0, 1.0]],
            [0.0; 3],
            [0.0, 90.0, 0.0],
            [2.0, 1.0, 1.0],
        ),
        [[-1.0, 0.0, -1.0], [1.0, 8.0, 1.0]],
    );
    // Pitch 90 points model +X straight down.
    near(
        world_bounds(
            [[0.0; 3], [5.0, 0.0, 0.0]],
            [0.0; 3],
            [90.0, 0.0, 0.0],
            [1.0; 3],
        ),
        [[0.0, 0.0, -5.0], [0.0, 0.0, 0.0]],
    );
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn resolves_the_brush_volumes_of_an_installed_map() {
    use super::super::super::Packages;
    use crate::{Cs2AssetStore, VpkArchive};
    let root =
        std::path::PathBuf::from(std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL"));
    let store = Cs2AssetStore::open(root).expect("installation");
    let opened = store
        .map_scene_sources("ar_pool_day")
        .expect("sources")
        .packages
        .iter()
        .map(|path| VpkArchive::open(path).expect("package"))
        .collect::<Vec<_>>();
    let packages = opened.iter().collect::<Vec<_>>();
    let mut source = Packages(&packages);
    let world = source
        .data("maps/ar_pool_day/world.vwrld")
        .expect("world")
        .expect("installed");
    let mut report = MapRenderReport::default();
    let entities = entities::read(&mut source, &world, &mut report).expect("entities");
    let volumes = post_volumes(&mut source, &entities);
    let local = volumes
        .iter()
        .filter(|volume| !volume.master)
        .collect::<Vec<_>>();
    // One master and three brush volumes, every one of them with a box.
    assert_eq!((volumes.len(), local.len()), (4, 3));
    assert!(local.iter().all(|volume| volume.bounds.is_some()));
    // The underwater brush at (-128, 544, -85), angles (0, 90, 5): its hull is
    // 256 x 384 x 61 units, so yaw 90 swaps the horizontal extents.
    let [low, high] = local
        .iter()
        .filter_map(|volume| volume.bounds)
        .find(|[low, high]| low[2] < -85.0 && high[2] > -85.0)
        .expect("underwater volume");
    println!("underwater volume {low:?} {high:?}");
    assert!((high[1] - low[1] - 256.0).abs() < 8.0);
    assert!((high[0] - low[0] - 384.0).abs() < 16.0);
    assert!(low[0] < -128.0 && high[0] > -128.0 && low[1] < 544.0 && high[1] > 544.0);
}

#[test]
fn blends_local_volumes_over_the_master_by_camera_position() {
    let master = NativePostVolume {
        master: true,
        priority: 0,
        bounds: None,
        fade_distance: 0.0,
        effects: NativePostEffects {
            vignette_strength: 0.2,
            color_correction_weight: 1.0,
            ..NativePostEffects::default()
        },
    };
    let local = NativePostVolume {
        master: false,
        priority: 1,
        bounds: Some([[-10.0; 3], [10.0; 3]]),
        fade_distance: 20.0,
        effects: NativePostEffects {
            vignette_strength: 0.6,
            local_contrast: 1.0,
            ..NativePostEffects::default()
        },
    };
    let volumes = [local, master];
    let inside = blend_post_volumes(&volumes, [0.0, 0.0, 0.0]);
    assert_eq!(inside, local.effects);
    let far = blend_post_volumes(&volumes, [100.0, 0.0, 0.0]);
    assert_eq!(far, master.effects);
    // Halfway through the fade band the two volumes mix evenly.
    let edge = blend_post_volumes(&volumes, [20.0, 0.0, 0.0]);
    assert!((local.weight([20.0, 0.0, 0.0]) - 0.5).abs() < 1e-6);
    assert!((edge.vignette_strength - 0.4).abs() < 1e-6);
    assert!((edge.local_contrast - 0.5).abs() < 1e-6);
    assert!((edge.color_correction_weight - 0.5).abs() < 1e-6);
    assert_eq!(
        blend_post_volumes(&[], [0.0; 3]),
        NativePostEffects::default()
    );
}
