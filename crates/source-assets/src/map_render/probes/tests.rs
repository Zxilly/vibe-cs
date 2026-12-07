//! Synthetic probe atlases built in code: no game bytes are involved.
use super::{
    super::lighting::tests::{Source, entity, numbers, text},
    *,
};
use crate::{
    Kv3Value, SurfaceMaterial, map_scene::MapMaterialResponse, material::AlphaMode,
    test_support::light_texture,
};

mod lightmap;
mod sampling;

const VOLUME: u16 = 1 << 5;
const IRRADIANCE: &str = "atlas.vtex";
const SHADOWS: &str = "atlas_dlshd.vtex";

/// A BC6H block of one colour: mode 3, both endpoints equal, every index zero.
fn bc6h_block(rgb: [u16; 3]) -> [u8; 16] {
    let mut bits = 0x03_u128;
    for (i, value) in (0_u32..).zip(rgb.into_iter().chain(rgb)) {
        bits |= u128::from(value) << (5 + 10 * i);
    }
    bits.to_le_bytes()
}

/// What that block reads as.
fn colour(rgb: [u16; 3]) -> [f32; 3] {
    decode_bc6h_block(&bc6h_block(rgb))[0]
}

/// A BC7 block of one value in every channel but `channel`, which holds
/// `value`: mode 6, both endpoints equal, every index zero. Odd values only, as
/// the shared low bit is one.
fn bc7_block(channel: usize, value: u8) -> [u8; 16] {
    let mut bits = 1_u128 << 6;
    for i in 0..4_u32 {
        let stored = if i as usize == channel { value } else { 1 };
        for end in 0..2 {
            bits |= u128::from(stored >> 1) << (7 + 14 * i + 7 * end);
        }
    }
    bits |= 0b11 << 63;
    bits.to_le_bytes()
}

/// The six faces of an ambient cube, +X +Y +Z -X -Y -Z, told apart by colour.
const FACES: [[u16; 3]; 6] = [
    [495, 0, 0],
    [0, 495, 0],
    [0, 0, 495],
    [400, 400, 0],
    [0, 400, 400],
    [400, 0, 400],
];

/// An atlas `blocks` blocks wide with one slice for each face. `texel` colours
/// the block at `(x, face)`.
fn atlas(blocks: u16, texel: impl Fn(u16, usize) -> [u16; 3]) -> Vec<u8> {
    let data: Vec<u8> = (0..6)
        .flat_map(|face| {
            (0..blocks)
                .flat_map(|x| bc6h_block(texel(x, face)))
                .collect::<Vec<_>>()
        })
        .collect();
    light_texture(19, [blocks * 4, 4, 6], VOLUME, &data)
}

fn source(irradiance: Vec<u8>) -> Source {
    let mut source = Source::default();
    source.files.insert(IRRADIANCE.to_owned(), irradiance);
    source
}

/// The key values of a volume.
type Keys = Vec<(&'static str, Kv3Value)>;

/// A volume of `size` probes at `offset` whose box spans -8 to 8 around
/// `origin`. Its keys are spelled as the shipped files spell them.
fn volume(origin: [f32; 3], offset: [i64; 3], size: [i64; 3]) -> Keys {
    let mut values = vec![
        ("origin", numbers(origin)),
        ("angles", numbers([0.0; 3])),
        ("scales", numbers([1.0; 3])),
        ("box_mins", numbers([-8.0; 3])),
        ("box_maxs", numbers([8.0; 3])),
        ("indoor_outdoor_level", text("0")),
        ("lightprobetexture", text(IRRADIANCE)),
        ("lightprobetexture_dlshd", text(SHADOWS)),
    ];
    for (key, value) in [
        "light_probe_atlas_x",
        "light_probe_atlas_Y",
        "light_probe_atlas_Z",
    ]
    .into_iter()
    .zip(offset)
    {
        values.push((key, Kv3Value::Integer(value)));
    }
    for (key, value) in [
        "light_probe_size_x",
        "light_probe_size_y",
        "light_probe_size_z",
    ]
    .into_iter()
    .zip(size)
    {
        values.push((key, Kv3Value::Integer(value)));
    }
    values
}

/// Replace one key of a volume.
fn with(mut volume: Keys, key: &str, value: Kv3Value) -> Keys {
    let slot = volume
        .iter_mut()
        .find(|(name, _)| *name == key)
        .expect("a key of the volume");
    slot.1 = value;
    volume
}

fn entities(volumes: &[Keys]) -> Vec<Entity> {
    volumes
        .iter()
        .map(|values| entity("env_combined_light_probe_volume", values))
        .collect()
}

fn load(source: &mut Source, volumes: &[Keys], channel: Option<usize>) -> Probes {
    let mut report = LightingReport::default();
    let probes = Probes::load(source, &entities(volumes), channel, &mut report).expect("probes");
    assert_eq!(report.unread_probe_volumes, 0, "{report:?}");
    assert_eq!(report.probe_volumes, volumes.len());
    probes
}

fn assert_close(actual: [f32; 3], expected: [f32; 3]) {
    for (actual, expected) in actual.into_iter().zip(expected) {
        assert!((actual - expected).abs() < 1e-4, "{actual} != {expected}");
    }
}

fn mixed(parts: &[([u16; 3], f32)]) -> [f32; 3] {
    parts.iter().fold([0.0; 3], |sum, &(rgb, share)| {
        let colour = colour(rgb);
        std::array::from_fn(|i| sum[i] + share * colour[i])
    })
}

fn surface() -> SurfaceMaterial {
    SurfaceMaterial {
        wetness: None,
        shader: "test".to_owned(),
        color_texture: None,
        tint: [1.0; 3],
        model_tint_amount: 0.0,
        tint_mask: None,
        alpha: AlphaMode::Opaque,
        opacity: 1.0,
        two_sided: false,
        dont_flip_backface_normals: false,
        no_shadow_cast: false,
        alpha_edge_strength: None,
        uv_model_scale_axes: [None; 2],
        two_texture: None,
        overlay: false,
        second_uv_set: false,
        surface_layers: Vec::new(),
        uv_scale: [1.0; 2],
        uv_offset: [0.0; 2],
        unlit: false,
        scroll: [0.0; 2],
        animation: None,
        blend: None,
        color_adjust: Vec::new(),
        water: None,
        lift: 0.0,
    }
}
