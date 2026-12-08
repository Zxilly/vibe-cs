use super::*;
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
fn loads_every_enabled_volume_with_world_bounds() {
    let mut source = Source::default();
    source.data.insert("graded.vpost".to_owned(), graded_vpost());
    source.data.insert("bare.vpost".to_owned(), object([]));
    let entities = [
        entity(
            "post_processing_volume",
            &[
                ("master", Kv3Value::Bool(true)),
                ("postprocessing", text("bare.vpost")),
            ],
        ),
        entity(
            "post_processing_volume",
            &[
                ("origin", numbers([100.0, 0.0, 0.0])),
                ("mins", numbers([-10.0, -10.0, -10.0])),
                ("maxs", numbers([10.0, 10.0, 10.0])),
                ("priority", number(2.0)),
                ("fadedistance", number(20.0)),
                ("postprocessing", text("graded.vpost")),
            ],
        ),
        entity(
            "post_processing_volume",
            &[
                ("StartDisabled", Kv3Value::Bool(true)),
                ("postprocessing", text("graded.vpost")),
            ],
        ),
        entity(
            "post_processing_volume",
            &[
                ("priority", number(5.0)),
                ("postprocessing", text("graded.vpost")),
            ],
        ),
        entity(
            "post_processing_volume",
            &[("postprocessing", text("absent.vpost"))],
        ),
    ];
    let volumes = super::super::post_volumes::post_volumes(&mut source, &entities);
    assert_eq!(volumes.len(), 2);
    assert!(volumes[0].master && volumes[0].bounds.is_none());
    let local = volumes[1];
    assert_eq!(
        (local.master, local.priority, local.fade_distance),
        (false, 2, 20.0)
    );
    assert_eq!(local.bounds, Some([[90.0, -10.0, -10.0], [110.0, 10.0, 10.0]]));
    assert_eq!(local, volume(&entities[1], &graded_vpost()));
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
    assert_eq!(blend_post_volumes(&[], [0.0; 3]), NativePostEffects::default());
}
