//! 3D skyboxes built in code: no game bytes are involved.

use super::*;
use crate::{
    MapRender, SurfaceMaterial,
    map_render::SkyRender,
    map_scene::{
        CubemapFogShape, Encoding, GradientFog, Lighting, MAP_SCENE_MAX_BYTES, SceneBackdrop,
        SceneCube, SceneCubemapFog, SceneFog, finish,
        tests::{Decoded, quad, render, surface, with_colors},
        validate_map_scene,
    },
};

fn panel(texture: &str) -> SurfaceMaterial {
    SurfaceMaterial {
        color_texture: Some(texture.to_owned()),
        ..surface()
    }
}

/// A map with a 3D skybox of these batches, and a 2D sky of one block a face.
fn with_skies(map: Vec<MapRenderBatch>, sky: Vec<MapRenderBatch>) -> MapRender {
    MapRender {
        sky: Some(Box::new(SkyRender {
            reference: [1.0, 2.0, 3.0],
            camera: SkyCamera {
                origin: [4.0, 5.0, 6.0],
                scale: 16.0,
            },
            render: MapRender {
                lighting: Lighting {
                    sun_color: [2.0; 3],
                    ..Lighting::default()
                },
                ..render(sky)
            },
        })),
        backdrop: Some(SceneBackdrop {
            cube: cube("sky/cube.vtex"),
            intensity: [1.0; 3],
            yaw: 90.0,
        }),
        ..render(map)
    }
}

#[test]
fn ships_the_skybox_on_its_own_grid_with_shared_textures() {
    let near = quad("a", panel("panel"), 0.0, 0.0);
    let far = quad("a", panel("panel"), 5000.0, 0.0);
    let mut textures = with_colors(&["panel"]);
    let scene = finish(
        with_skies(vec![near], vec![far]),
        &mut textures,
        "test",
        MAP_SCENE_MAX_BYTES,
    )
    .expect("scene");
    assert!(scene.report.sky.is_some() && scene.report.backdrop);
    assert_eq!((scene.report.batches, scene.report.textures), (2, 1));
    let decoded = Decoded::new(&scene.bytes);
    let manifest = &decoded.manifest;
    let sky = manifest.sky.as_ref().expect("a sky");
    assert_eq!(sky.reference, [1.0, 2.0, 3.0]);
    assert_eq!(sky.sun_color, [2.0; 3]);
    assert_eq!(manifest.position.origin[0].to_bits(), 0.0_f32.to_bits());
    assert_eq!(sky.position.origin[0].to_bits(), 5000.0_f32.to_bits());
    assert_eq!(sky.batches[0].material, manifest.batches[0].material);
    let backdrop = manifest.backdrop.as_ref().expect("a backdrop");
    assert_eq!(
        (manifest.cubes.len(), manifest.cubes[backdrop.cube].size),
        (1, 4)
    );
    // No fog anywhere.
    assert!(
        sky.gradient.is_none() && manifest.fog.gradient.is_none() && manifest.fog.cubemap.is_none()
    );
}

/// A BC6H cube of one level, 4 texels a face.
fn cube(name: &str) -> SceneCube {
    SceneCube {
        name: name.to_owned(),
        encoding: Encoding::Bc6h,
        source_size: 16,
        size: 4,
        levels: vec![vec![7; 96]],
    }
}

fn gradient(start: f32) -> GradientFog {
    GradientFog {
        start,
        end: 4000.0,
        exponent: 1.5,
        height_start: -200.0,
        height_end: 600.0,
        height_exponent: 1.5,
        color: [0.5, 0.6, 0.7],
        opacity: 0.4,
    }
}

fn cubemap_fog(texture: &str) -> SceneCubemapFog {
    SceneCubemapFog {
        shape: CubemapFogShape {
            start: 200.0,
            end: 6000.0,
            exponent: 1.5,
            height_start: 0.0,
            height_end: 0.0,
            height_exponent: 0.0,
            lod_bias: 0.5,
            opacity: 1.0,
            brightness: 2.0,
            yaw: 70.0,
        },
        cube: SceneCube {
            encoding: Encoding::Bc1,
            levels: vec![vec![3; 48]],
            ..cube(texture)
        },
    }
}

#[test]
fn ships_the_fog_with_the_skyboxs_own_gradient_and_one_cube_per_texture() {
    let build = |fog: SceneFog, sky_gradient: Option<GradientFog>| {
        let near = quad("a", panel("panel"), 0.0, 0.0);
        let far = quad("a", panel("panel"), 5000.0, 0.0);
        let render = MapRender {
            fog,
            sky_gradient,
            ..with_skies(vec![near], vec![far])
        };
        let scene = finish(
            render,
            &mut with_colors(&["panel"]),
            "test",
            MAP_SCENE_MAX_BYTES,
        )
        .expect("scene");
        validate_map_scene(&scene.bytes).expect("valid");
        Decoded::new(&scene.bytes).manifest
    };

    // The cubemap fog takes the backdrop's cube; the skybox, the map's gradient.
    let shared = build(
        SceneFog {
            gradient: Some(gradient(1.0)),
            cubemap: Some(cubemap_fog("sky/cube.vtex")),
        },
        None,
    );
    let fog = shared.fog.cubemap.as_ref().expect("a cubemap fog");
    assert_eq!((shared.cubes.len(), fog.cube), (1, 0));
    assert_eq!(fog.shape.brightness, 2.0);
    assert_eq!(shared.fog.gradient, Some(gradient(1.0)));
    assert_eq!(
        shared.sky.as_ref().expect("a sky").gradient,
        Some(gradient(1.0))
    );

    // A cube of its own, in BC1; the skybox's own gradient.
    let own = build(
        SceneFog {
            gradient: Some(gradient(1.0)),
            cubemap: Some(cubemap_fog("sky/fog.vtex")),
        },
        Some(gradient(50.0)),
    );
    let fog = own.fog.cubemap.as_ref().expect("a cubemap fog");
    assert_eq!(own.cubes.len(), 2);
    assert_eq!(
        (
            own.cubes[fog.cube].encoding,
            own.cubes[fog.cube].mips[0].length
        ),
        (Encoding::Bc1, 48)
    );
    assert_eq!(
        own.sky.as_ref().expect("a sky").gradient,
        Some(gradient(50.0))
    );
}

#[test]
fn leaves_out_a_skybox_that_would_have_holes() {
    let near = quad("a", panel("panel"), 0.0, 0.0);
    // Its only texture is not installed.
    let far = quad("b", panel("gone"), 0.0, 0.0);
    let mut textures = with_colors(&["panel"]);
    let scene = finish(
        with_skies(vec![near], vec![far]),
        &mut textures,
        "test",
        MAP_SCENE_MAX_BYTES,
    )
    .expect("the map is whole");
    assert!(scene.report.sky.is_none() && scene.report.backdrop);
    let reason = scene
        .report
        .world
        .sky_fallback
        .as_deref()
        .expect("a reason");
    assert!(reason.contains("3D skybox"), "{reason}");
    assert!(Decoded::new(&scene.bytes).manifest.sky.is_none());
    validate_map_scene(&scene.bytes).expect("valid");
}
