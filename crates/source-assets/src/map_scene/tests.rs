//! Synthetic scenes built in code: no game bytes are involved.
//!
//! `VIBE_WRITE_FIXTURE=1 cargo test -p vibe-cs-source-assets golden_fixture`
//! rewrites the shared fixture after a deliberate change of the format.
use std::{collections::BTreeMap, path::PathBuf};

use super::{
    encode::split,
    format::{Alpha, Batch, Encoding, Manifest, container, parse, view},
    *,
};
use crate::{
    AlphaMode, MapRenderBatch, SurfaceMaterial, VtexEncoding, VtexMip,
    test_support::{TestEntry, TestLocation, write_vpk},
};

/// The manifest and binary section of an artifact, decoded the way a consumer
/// reads it.
pub(super) struct Decoded {
    pub(super) manifest: Manifest,
    binary: Vec<u8>,
}

impl Decoded {
    pub(super) fn new(bytes: &[u8]) -> Self {
        let (manifest, binary) = parse(bytes).expect("valid artifact");
        Self {
            manifest,
            binary: binary.to_vec(),
        }
    }

    pub(super) fn view(&self, offset: usize, length: usize) -> &[u8] {
        view(&self.binary, offset, length).expect("view")
    }

    fn words(&self, offset: usize, count: usize) -> Vec<u16> {
        self.view(offset, count * 2)
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&word| u16::from_le_bytes(word))
            .collect()
    }

    pub(super) fn positions(&self, batch: &Batch) -> Vec<[f32; 3]> {
        let grid = self.manifest.position;
        self.words(batch.positions, batch.vertex_count * 3)
            .as_chunks::<3>()
            .0
            .iter()
            .map(|q| std::array::from_fn(|i| grid.origin[i] + f32::from(q[i]) * grid.step[i]))
            .collect()
    }

    pub(super) fn uvs(&self, batch: &Batch) -> Vec<[f32; 2]> {
        self.words(batch.uvs, batch.vertex_count * 2)
            .as_chunks::<2>()
            .0
            .iter()
            .map(|q| {
                std::array::from_fn(|i| batch.uv_origin[i] + f32::from(q[i]) * batch.uv_step[i])
            })
            .collect()
    }

    pub(super) fn tints(&self, batch: &Batch) -> Vec<[u8; 4]> {
        batch.tints.map_or_else(
            || vec![[255; 4]; batch.vertex_count],
            |offset| {
                self.view(offset, batch.vertex_count * 4)
                    .as_chunks::<4>()
                    .0
                    .to_vec()
            },
        )
    }

    pub(super) fn indices(&self, batch: &Batch) -> Vec<u16> {
        self.words(batch.indices, batch.index_count)
    }
}

#[derive(Default)]
struct Textures {
    colors: BTreeMap<&'static str, VtexMipChain>,
    masks: BTreeMap<&'static str, Vec<VtexMip>>,
}

impl TextureSource for Textures {
    fn color(&mut self, name: &str) -> Result<VtexMipChain> {
        self.colors
            .get(name)
            .cloned()
            .ok_or_else(|| SourceAssetError::EntryNotFound(name.to_owned()))
    }

    fn mask(&mut self, name: &str) -> Result<Vec<VtexMip>> {
        self.masks
            .get(name)
            .cloned()
            .ok_or_else(|| SourceAssetError::EntryNotFound(name.to_owned()))
    }
}

fn surface() -> SurfaceMaterial {
    SurfaceMaterial {
        shader: "test".to_owned(),
        color_texture: None,
        tint: [1.0; 3],
        model_tint_amount: 1.0,
        tint_mask: None,
        alpha: AlphaMode::Opaque,
        opacity: 1.0,
        two_sided: false,
        overlay: false,
        second_uv_set: false,
        uv_scale: [1.0; 2],
        uv_offset: [0.0; 2],
    }
}

/// An untinted batch whose UVs are zero.
fn batch(
    material: &str,
    surface: SurfaceMaterial,
    positions: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
) -> MapRenderBatch {
    MapRenderBatch {
        material: material.to_owned(),
        surface,
        overlay: false,
        overlay_order: 0,
        uvs: vec![[0.0; 2]; positions.len()],
        tints: vec![[255; 4]; positions.len()],
        positions,
        triangles,
    }
}

fn render(batches: Vec<MapRenderBatch>) -> MapRender {
    MapRender {
        batches,
        ..MapRender::default()
    }
}

fn encoded(batches: Vec<MapRenderBatch>, textures: &mut Textures) -> MapScene {
    finish(render(batches), textures, "test", MAP_SCENE_MAX_BYTES).expect("scene")
}

fn mip(width: u32, height: u32, data: Vec<u8>) -> VtexMip {
    VtexMip {
        width,
        height,
        data,
    }
}

/// A checker of opaque and see-through squares.
fn checker(edge: u32) -> VtexMip {
    let data = (0..edge * edge)
        .flat_map(|texel| {
            if (texel % edge + texel / edge).is_multiple_of(2) {
                [180, 180, 190, 255]
            } else {
                [180, 180, 190, 0]
            }
        })
        .collect();
    mip(edge, edge, data)
}

fn fixture_textures() -> Textures {
    Textures {
        colors: [(
            "fixture/grate.vtex",
            VtexMipChain {
                encoding: VtexEncoding::Rgba8,
                mips: vec![checker(4), checker(2)],
            },
        )]
        .into(),
        // Rows of two texels and a single texel: neither is a multiple of four.
        masks: [(
            "fixture/grate_mask.vtex",
            vec![mip(2, 2, vec![255, 0, 128, 255]), mip(1, 1, vec![160])],
        )]
        .into(),
    }
}

/// A floor, a tinted see-through panel standing on its far edge and a red decal
/// lying on the floor, in Source coordinates.
fn fixture_batches() -> Vec<MapRenderBatch> {
    let grate = SurfaceMaterial {
        color_texture: Some("fixture/grate.vtex".to_owned()),
        tint_mask: Some("fixture/grate_mask.vtex".to_owned()),
        alpha: AlphaMode::Cutout { reference: 0.5 },
        two_sided: true,
        uv_scale: [2.0, 1.0],
        uv_offset: [0.25, 0.0],
        ..surface()
    };
    // Five corners and three triangles: neither the positions nor the indices
    // end on a multiple of four bytes.
    let mut panel = batch(
        "fixture/grate.vmat",
        grate,
        vec![
            [256.0, 128.0, 0.0],
            [256.0, -128.0, 0.0],
            [256.0, -128.0, 96.0],
            [256.0, 0.0, 128.0],
            [256.0, 128.0, 96.0],
        ],
        vec![[0, 1, 2], [0, 2, 3], [0, 3, 4]],
    );
    panel.uvs = vec![
        [-0.5, 1.0],
        [1.5, 1.0],
        [1.5, 0.25],
        [0.5, 0.0],
        [-0.5, 0.25],
    ];
    panel.tints = vec![
        [200, 120, 40, 255],
        [200, 120, 40, 255],
        [40, 120, 200, 255],
        [255, 255, 255, 255],
        [40, 120, 200, 255],
    ];
    let floor = batch(
        "fixture/floor.vmat",
        surface(),
        vec![
            [-256.0, -256.0, 0.0],
            [256.0, -256.0, 0.0],
            [256.0, 256.0, 0.0],
            [-256.0, 256.0, 0.0],
        ],
        vec![[0, 1, 2], [0, 2, 3]],
    );
    let mut decal = batch(
        "fixture/decal.vmat",
        surface(),
        vec![[-64.0, -64.0, 0.0], [64.0, -64.0, 0.0], [0.0, 64.0, 0.0]],
        vec![[0, 1, 2]],
    );
    decal.overlay = true;
    decal.overlay_order = 2;
    decal.tints = vec![[220, 30, 30, 255]; 3];
    vec![panel, floor, decal]
}

#[test]
fn reproduces_the_golden_fixture() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/map_scene.vmsc");
    let scene = encoded(fixture_batches(), &mut fixture_textures());
    if std::env::var_os("VIBE_WRITE_FIXTURE").is_some() {
        std::fs::write(&path, &scene.bytes).expect("write fixture");
    }
    assert_eq!(scene.bytes, std::fs::read(&path).expect("fixture"));

    let decoded = Decoded::new(&scene.bytes);
    let manifest = &decoded.manifest;
    let encodings = manifest
        .textures
        .iter()
        .map(|texture| (texture.encoding, texture.mips.len()))
        .collect::<Vec<_>>();
    assert_eq!(encodings, [(Encoding::Rgba8, 2), (Encoding::R8, 2)]);
    let [grate, plain] = manifest.materials.as_slice() else {
        panic!("two materials: {:?}", manifest.materials);
    };
    assert_eq!(
        (grate.texture, grate.tint_mask, grate.alpha),
        (Some(0), Some(1), Alpha::Cutout)
    );
    assert_eq!((plain.texture, plain.tint_mask), (None, None));
    let batches = manifest
        .batches
        .iter()
        .map(|batch| {
            (
                batch.material,
                batch.overlay,
                batch.order,
                batch.tints.is_some(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        batches,
        [
            (0, false, 0, true),
            (1, false, 0, false),
            (1, true, 2, true),
        ]
    );
    assert_eq!(
        decoded.indices(&manifest.batches[0]),
        [0, 1, 2, 0, 2, 3, 0, 3, 4]
    );
    assert_eq!(decoded.tints(&manifest.batches[0])[0], [200, 120, 40, 255]);
}

/// xorshift64, so that reruns use the same values.
struct Random(u64);

impl Random {
    fn within(&mut self, low: f32, high: f32) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        #[allow(clippy::cast_precision_loss, reason = "24 bits")]
        let unit = (self.0 >> 40) as f32 / 16_777_216.0;
        low + (high - low) * unit
    }
}

/// Unshared triangles over `vertices`, so that the encoder keeps their order.
fn soup(vertices: usize) -> Vec<[u32; 3]> {
    let vertices = u32::try_from(vertices).expect("test size");
    (0..vertices / 3)
        .map(|t| [t * 3, t * 3 + 1, t * 3 + 2])
        .collect()
}

#[test]
fn quantisation_stays_within_half_a_step() {
    let mut random = Random(0x2545_f491_4f6c_dd1d);
    let positions = (0..3000)
        .map(|_| {
            [
                random.within(-9000.0, 12000.0),
                random.within(-4096.0, 4096.0),
                random.within(-600.0, 1100.0),
            ]
        })
        .collect::<Vec<_>>();
    let mut noisy = batch("a", surface(), positions, soup(3000));
    noisy.uvs = (0..1000)
        .flat_map(|_| {
            let u = random.within(-3.0, 220.0);
            [0.0, 0.5, 1.0].map(|v| [u + random.within(0.0, 4.0), v])
        })
        .collect();
    let (positions, uvs) = (noisy.positions.clone(), noisy.uvs.clone());
    let scene = encoded(vec![noisy], &mut Textures::default());
    let decoded = Decoded::new(&scene.bytes);
    let [written] = decoded.manifest.batches.as_slice() else {
        panic!("one batch");
    };
    let step = decoded.manifest.position.step;
    // Half a step, plus what single precision loses at these magnitudes.
    for (source, read) in positions.iter().zip(decoded.positions(written)) {
        for i in 0..3 {
            assert!((source[i] - read[i]).abs() <= step[i] / 2.0 + 0.002);
        }
    }
    // Each triangle is a piece of its own, and those far out move by whole
    // repeats.
    for (source, read) in uvs.iter().zip(decoded.uvs(written)) {
        for i in 0..2 {
            let moved = source[i] - read[i];
            assert!((moved - moved.round()).abs() <= written.uv_step[i] / 2.0 + 3e-5);
        }
    }
    assert!(step[0] <= 21000.0 / 65535.0 + 1e-6);
    assert!(scene.report.max_position_error <= step[0] / 2.0 + 0.002);
}

#[test]
fn coplanar_vertices_of_different_batches_stay_coplanar() {
    const PLANE: f32 = 37.317;
    let shared = [12.345, -67.89, PLANE];
    let floor = batch(
        "floor",
        surface(),
        vec![
            shared,
            [4000.7, -3.2, PLANE],
            [0.1, 900.9, PLANE],
            [0.0, 0.0, -1000.3],
        ],
        vec![[0, 1, 2], [0, 1, 3]],
    );
    let decal = batch(
        "decal",
        SurfaceMaterial {
            two_sided: true,
            ..surface()
        },
        vec![
            shared,
            [-55.5, 66.6, PLANE],
            [3.0, 4.0, PLANE],
            [9.9, 9.9, 911.1],
        ],
        vec![[0, 1, 2], [0, 2, 3]],
    );
    let scene = encoded(vec![floor, decal], &mut Textures::default());
    let decoded = Decoded::new(&scene.bytes);
    let [first, second] = decoded.manifest.batches.as_slice() else {
        panic!("two batches");
    };
    assert_ne!(first.material, second.material);
    let (first, second) = (decoded.positions(first), decoded.positions(second));
    let height = first[0][2].to_bits();
    for point in first[..3].iter().chain(&second[..3]) {
        assert_eq!(point[2].to_bits(), height);
    }
    assert_eq!(first[0].map(f32::to_bits), second[0].map(f32::to_bits));
}

#[test]
fn splits_batches_so_that_indices_fit_sixteen_bits() {
    // A fan around one vertex that every chunk therefore copies.
    let spokes = 70_000_u32;
    let triangles = (0..spokes / 2)
        .map(|t| [0, 1 + t * 2, 2 + t * 2])
        .collect::<Vec<_>>();
    #[allow(clippy::cast_precision_loss, reason = "small test coordinates")]
    let positions = (0..=spokes)
        .map(|v| [v as f32, (v % 7) as f32, 0.0])
        .collect::<Vec<_>>();
    let source = positions.clone();
    let scene = encoded(
        vec![batch("a", surface(), positions, triangles.clone())],
        &mut Textures::default(),
    );
    let decoded = Decoded::new(&scene.bytes);
    let batches = &decoded.manifest.batches;
    assert_eq!(
        batches
            .iter()
            .map(|batch| batch.vertex_count)
            .collect::<Vec<_>>(),
        [65_535, 4_467]
    );
    let step = decoded.manifest.position.step;
    let mut expected = triangles.iter();
    for written in batches {
        let points = decoded.positions(written);
        for corners in decoded.indices(written).as_chunks::<3>().0 {
            let triangle = expected.next().expect("no extra triangle");
            for (&local, &vertex) in corners.iter().zip(triangle) {
                let (read, want) = (points[usize::from(local)], source[vertex as usize]);
                for i in 0..3 {
                    assert!((read[i] - want[i]).abs() <= step[i] / 2.0 + 0.01);
                }
            }
        }
    }
    assert_eq!(expected.next(), None);
    assert_eq!(scene.report.triangles, triangles.len() as u64);
    assert_eq!(scene.report.vertices, u64::from(spokes) + 2);
}

#[test]
fn fills_a_chunk_exactly_before_starting_the_next() {
    let chunks = |vertices: usize| {
        let mut sizes = Vec::new();
        split(vertices, &soup(vertices), |chunk| {
            sizes.push(chunk.vertices.len());
            Ok(())
        })
        .expect("split");
        sizes
    };
    assert_eq!(chunks(65_535), [65_535]);
    assert_eq!(chunks(65_538), [65_535, 3]);
}

#[test]
fn moves_far_pieces_back_by_whole_repeats_and_sets_wide_ones_apart() {
    // Three separate triangles: one near the origin, one that repeats its
    // texture a thousand times and one far out.
    let positions = (0..9_u8)
        .map(|v| [f32::from(v), f32::from(v % 3), 0.0])
        .collect::<Vec<_>>();
    let uvs = vec![
        [0.25, -0.5],
        [1.25, -0.5],
        [0.25, 0.5],
        [0.0, 0.0],
        [1000.0, 0.0],
        [0.0, 1.0],
        [20_000.25, -9000.75],
        [20_001.25, -9000.75],
        [20_000.25, -8999.75],
    ];
    let mut pieces = batch("a", surface(), positions.clone(), soup(9));
    pieces.uvs.clone_from(&uvs);
    let scene = encoded(vec![pieces], &mut Textures::default());
    let decoded = Decoded::new(&scene.bytes);
    let [ordinary, wide] = decoded.manifest.batches.as_slice() else {
        panic!("ordinary and wide pieces apart");
    };
    let expected = [
        uvs[0],
        uvs[1],
        uvs[2],
        // Moved by (-20000, 9001): whole repeats, the same for all corners.
        [0.25, 0.25],
        [1.25, 0.25],
        [0.25, 1.25],
    ];
    assert!(ordinary.uv_step[0] < 1.0e-4 && ordinary.uv_step[1] < 1.0e-4);
    for (read, want) in decoded.uvs(ordinary).iter().zip(expected) {
        for i in 0..2 {
            assert!((read[i] - want[i]).abs() < 1.0e-4, "{read:?} {want:?}");
        }
    }
    assert_eq!((wide.vertex_count, wide.index_count), (3, 3));
    assert!((decoded.uvs(wide)[1][0] - 1000.0).abs() < 0.02);

    let mut junk = batch("a", surface(), positions[..3].to_vec(), soup(3));
    junk.uvs = vec![
        [f32::NAN, 0.5],
        [2.0f32.powi(127), 1.0],
        [0.75, f32::INFINITY],
    ];
    let scene = encoded(vec![junk], &mut Textures::default());
    let decoded = Decoded::new(&scene.bytes);
    let read = decoded.uvs(&decoded.manifest.batches[0]);
    for (read, want) in read.iter().zip([[0.0, 0.5], [0.0, 1.0], [0.75, 0.0]]) {
        for i in 0..2 {
            assert!((read[i] - want[i]).abs() < 1.0e-4, "{read:?} {want:?}");
        }
    }

    // A fractional scale makes a whole shift visible, so nothing moves.
    let scaled = SurfaceMaterial {
        uv_scale: [0.5, 0.5],
        ..surface()
    };
    let mut far = batch("a", scaled, positions[6..].to_vec(), soup(3));
    far.uvs = uvs[6..].to_vec();
    let scene = encoded(vec![far], &mut Textures::default());
    let decoded = Decoded::new(&scene.bytes);
    let read = decoded.uvs(&decoded.manifest.batches[0]);
    assert!((read[0][0] - 20_000.25).abs() < 0.01 && (read[0][1] + 9000.75).abs() < 0.01);
}

#[test]
fn fails_an_artifact_over_the_limit() {
    let size = encoded(fixture_batches(), &mut fixture_textures())
        .bytes
        .len();
    let limited = |limit| {
        finish(
            render(fixture_batches()),
            &mut fixture_textures(),
            "test",
            limit,
        )
    };
    assert_eq!(limited(size).expect("fits").bytes.len(), size);
    for limit in [size - 1, 100] {
        assert!(matches!(
            limited(limit),
            Err(SourceAssetError::LimitExceeded {
                kind: "map scene bytes",
                ..
            })
        ));
    }
}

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
        SkipReason::Water,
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
        fn color(&mut self, name: &str) -> Result<VtexMipChain> {
            Err(SourceAssetError::io(
                name,
                std::io::ErrorKind::TimedOut.into(),
            ))
        }
        fn mask(&mut self, name: &str) -> Result<Vec<VtexMip>> {
            self.color(name).map(|chain| chain.mips)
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

#[test]
fn rejects_damaged_artifacts() {
    let bytes = encoded(fixture_batches(), &mut fixture_textures()).bytes;
    validate_map_scene(&bytes).expect("intact");
    let changed = |at: usize, value: u8| {
        let mut bytes = bytes.clone();
        bytes[at] = value;
        bytes
    };
    for damaged in [
        changed(0, b'X'),
        changed(4, 2),
        changed(bytes.len() - 1, bytes[bytes.len() - 1] ^ 1),
        bytes[..bytes.len() - 4].to_vec(),
        bytes[..12].to_vec(),
    ] {
        assert!(validate_map_scene(&damaged).is_err());
    }

    // A sound checksum does not vouch for the references.
    let resealed = |change: fn(&mut Manifest)| {
        let mut decoded = Decoded::new(&bytes);
        change(&mut decoded.manifest);
        let binary = std::mem::take(&mut decoded.binary);
        let bytes = container(&decoded.manifest, binary, MAP_SCENE_MAX_BYTES).expect("container");
        validate_map_scene(&bytes)
    };
    resealed(|_| ()).expect("unchanged");
    for change in [
        (|m| m.batches[0].material = 9) as fn(&mut Manifest),
        |m| m.materials[0].texture = Some(9),
        |m| m.materials[0].texture = Some(1),
        |m| m.materials[0].tint_mask = Some(0),
        |m| m.batches[0].vertex_count = 4,
        |m| m.batches[0].index_count = 8,
        |m| m.batches[0].positions = 2,
        |m| m.textures[0].mips[0].length = 1 << 30,
    ] {
        assert!(resealed(change).is_err());
    }
}

#[test]
fn searches_the_map_its_addon_and_the_shared_packages_in_order() {
    // An empty version 2 directory.
    let mut vpk = Vec::new();
    for word in [crate::VPK_SIGNATURE, crate::VPK_VERSION_2, 1, 0, 0, 0, 0] {
        vpk.extend_from_slice(&word.to_le_bytes());
    }
    vpk.push(0);
    let root = tempfile::tempdir().expect("temporary install");
    let put = |path: &str| {
        let path = root.path().join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("directories");
        std::fs::write(path, &vpk).expect("package");
    };
    put("game/csgo/pak01_dir.vpk");
    put("game/csgo/maps/de_x.vpk");
    let paths = || {
        let store = crate::Cs2AssetStore::open(root.path()).expect("store");
        let game = std::fs::canonicalize(root.path().join("game")).expect("game");
        store
            .map_scene_package_paths("DE_X")
            .expect("paths")
            .iter()
            .map(|path| {
                path.strip_prefix(&game)
                    .expect("inside the game folder")
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(paths(), ["csgo/maps/de_x.vpk", "csgo/pak01_dir.vpk"]);
    put("game/core/pak01_dir.vpk");
    put("game/csgo_community_addons/de_x/de_x_dir.vpk");
    put("game/csgo_community_addons/de_other/de_other_dir.vpk");
    assert_eq!(
        paths(),
        [
            "csgo/maps/de_x.vpk",
            "csgo_community_addons/de_x/de_x_dir.vpk",
            "csgo/pak01_dir.vpk",
            "core/pak01_dir.vpk",
        ]
    );
    let store = crate::Cs2AssetStore::open(root.path()).expect("store");
    assert!(store.map_scene_package_paths("de_absent").is_err());
    assert!(store.map_scene_package_paths("../de_x").is_err());
}
