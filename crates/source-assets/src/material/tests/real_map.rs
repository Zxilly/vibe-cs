//! Coverage of the materials and colour textures an installed map draws.
//!
//! `VIBE_CS2_INSTALL=<install root> cargo test --release -p
//! vibe-cs-source-assets resolves_every_world_material -- --ignored --nocapture`
//!
//! `VIBE_CS2_MAPS=de_dust2,de_nuke` covers other maps than Mirage, and
//! `VIBE_TEXTURE_DUMP=<directory>` writes a few decoded textures as PNG.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    path::{Path, PathBuf},
};

use super::super::{Params, ResolvedMaterial, read_compiled_resource};
use crate::{
    AlphaMode, Cs2AssetStore, Kv3Value, Resource, SourceAssetError, SurfaceMaterial, VpkArchive,
    VtexEncoding, VtexMipChain, decode_kv3, decode_vtex_mip_chain,
};

/// The material as map assembly resolves it.
fn resolve_material(packages: &[&VpkArchive], name: &str) -> crate::Result<ResolvedMaterial> {
    let data = match read_compiled_resource(packages, name) {
        Ok(bytes) => Some(decode_kv3(
            Resource::parse(&bytes)?.required(*b"DATA")?.data,
        )?),
        Err(SourceAssetError::EntryNotFound(_)) => None,
        Err(error) => return Err(error),
    };
    super::super::resolve(name, data.as_ref())
}

const EDGES: [u32; 3] = [256, 512, 1024];

fn items<'a>(value: &'a Kv3Value, name: &str) -> &'a [Kv3Value] {
    value
        .get(name)
        .map_or(&[], |value| value.array().expect("array member"))
}

/// Every material named by a draw call of the map's world node models.
fn world_materials(map: &VpkArchive, name: &str) -> BTreeSet<String> {
    let prefix = format!("maps/{name}/worldnodes/");
    let mut materials = BTreeSet::new();
    let models = map
        .entries()
        .map(|entry| entry.path().to_owned())
        .filter(|path| path.starts_with(&prefix) && path.rsplit('.').next() == Some("vmdl_c"))
        .collect::<Vec<_>>();
    for path in models {
        let bytes = map.read(&path).expect("model entry");
        let resource = Resource::parse(&bytes).expect("model container");
        let control = resource.required(*b"CTRL").expect("model CTRL");
        let control = decode_kv3(control.data).expect("CTRL");
        for mesh in items(&control, "embedded_meshes") {
            // The older layout with binary buffers names its block differently.
            let block = mesh
                .get("m_nDataBlock")
                .or_else(|| mesh.get("data_block"))
                .expect("mesh data block")
                .index()
                .expect("block index");
            let mesh = decode_kv3(resource.block(block).expect("MDAT")).expect("MDAT");
            for object in items(&mesh, "m_sceneObjects") {
                for call in items(object, "m_drawCalls") {
                    let material = call.field("m_material").and_then(Kv3Value::string);
                    materials.insert(material.expect("draw call material").to_owned());
                }
            }
        }
    }
    materials
}

#[derive(Default)]
struct Counts(BTreeMap<String, usize>);

impl Counts {
    fn add(&mut self, key: impl Into<String>) {
        *self.0.entry(key.into()).or_default() += 1;
    }

    fn print(&self, title: &str) {
        println!("{title}:");
        for (key, count) in &self.0 {
            println!("  {count:6}  {key}");
        }
    }
}

fn alpha_name(alpha: AlphaMode) -> &'static str {
    match alpha {
        AlphaMode::Opaque => "opaque",
        AlphaMode::Cutout { .. } => "cutout",
        AlphaMode::Blend => "blend",
        AlphaMode::Additive => "additive",
        AlphaMode::Multiply => "multiply",
        AlphaMode::Mod2x => "mod2x",
    }
}

#[allow(
    clippy::cast_precision_loss,
    reason = "sizes are printed to one decimal"
)]
fn mib(bytes: usize) -> f64 {
    bytes as f64 / 1_048_576.0
}

fn write_png(path: &Path, chain: &VtexMipChain, level: usize) {
    let mip = &chain.mips[level];
    let mut encoder = png::Encoder::new(
        File::create(path).expect("dump file"),
        mip.width,
        mip.height,
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(&chain.rgba8(level).expect("RGBA")))
        .expect("dump PNG");
}

/// One surface per kind of risk: block formats, real alpha, a non-square
/// image and the overlay and blend modes.
fn dump_samples(
    directory: &Path,
    packages: &[&VpkArchive],
    surfaces: &BTreeMap<String, SurfaceMaterial>,
) {
    std::fs::create_dir_all(directory).expect("dump directory");
    let mut wanted = BTreeMap::new();
    for (material, surface) in surfaces {
        let Some(texture) = &surface.color_texture else {
            continue;
        };
        let Ok(bytes) = read_compiled_resource(packages, texture) else {
            continue;
        };
        let Ok(chain) = decode_vtex_mip_chain(&bytes, 512) else {
            continue;
        };
        let first = &chain.mips[0];
        if first.width < 64 || first.height < 64 {
            continue;
        }
        let cutout = matches!(surface.alpha, AlphaMode::Cutout { .. });
        let kinds = [
            (
                "bc1_brick",
                chain.encoding == VtexEncoding::Bc1 && material.contains("brick"),
            ),
            ("bc7_cutout_metal", cutout && material.contains("metal")),
            ("bc7_cutout_foliage", cutout && material.contains("foliage")),
            ("non_square", first.width != first.height),
            (
                "overlay_blend",
                surface.overlay && surface.alpha == AlphaMode::Blend,
            ),
            ("overlay_mod2x", surface.alpha == AlphaMode::Mod2x),
        ];
        for (kind, matches) in kinds {
            if matches && !wanted.contains_key(kind) {
                wanted.insert(kind, (material.clone(), surface.alpha, chain.clone()));
            }
        }
    }
    println!("dumped textures (largest mip <= 512 and the one below):");
    for (kind, (material, alpha, chain)) in wanted {
        let first = &chain.mips[0];
        println!(
            "  {kind}: {material} {:?} {}x{} {alpha:?}, {} levels",
            chain.encoding,
            first.width,
            first.height,
            chain.mips.len()
        );
        for level in 0..chain.mips.len().min(2) {
            write_png(
                &directory.join(format!("{kind}_mip{level}.png")),
                &chain,
                level,
            );
        }
    }
}

/// The colour that light from behind an `F_TRANSMISSIVE_BACKFACE_NDOTL`
/// surface takes: its base colour only under `F_USE_ALBEDO_FOR_TRANSMISSIVE`,
/// otherwise its own texture (VRF `surface_material.slang`
/// `ApplyTransmissiveColor`). Prints how it is read, its flags, and both
/// textures' linear averages.
fn report_transmissive(packages: &[&VpkArchive], surfaces: &BTreeMap<String, SurfaceMaterial>) {
    let average = |texture: Option<&str>| {
        texture.and_then(|name| {
            read_compiled_resource(packages, name)
                .and_then(|bytes| decode_vtex_mip_chain(&bytes, 64))
                .ok()
                .map(|chain| chain.reflectivity)
        })
    };
    println!(
        "F_TRANSMISSIVE_BACKFACE_NDOTL materials (as read, albedo flag, colour correction, base texture and average, transmissive texture and average):"
    );
    for (material, surface) in surfaces {
        let bytes = read_compiled_resource(packages, material).expect("material");
        let data = decode_kv3(
            Resource::parse(&bytes)
                .expect("material container")
                .required(*b"DATA")
                .expect("DATA")
                .data,
        )
        .expect("material DATA");
        let params = Params(&data);
        if !params.flag("F_TRANSMISSIVE_BACKFACE_NDOTL").expect("flag") {
            continue;
        }
        let texture = params
            .texture("g_tTransmissiveColor")
            .expect("texture parameter");
        println!(
            "  {material}: {:?} {} {} {:?} {:?} {texture:?} {:?}",
            surface.transmissive,
            params.flag("F_USE_ALBEDO_FOR_TRANSMISSIVE").expect("flag"),
            params
                .flag("g_bApplyColorCorrectionToTransmissiveColor")
                .expect("flag"),
            surface.color_texture,
            average(surface.color_texture.as_deref()),
            average(texture),
        );
    }
}

#[derive(Default)]
struct TextureTotals {
    textures: usize,
    encodings: Counts,
    sizes: Counts,
    passed_through: usize,
    rgba: usize,
    rgba_first_level: usize,
}

fn cover_map(root: &Path, name: &str) {
    let opened = Cs2AssetStore::open(root)
        .expect("installation")
        .map_scene_sources(name)
        .expect("map sources")
        .packages
        .iter()
        .map(|path| VpkArchive::open(path).expect("package"))
        .collect::<Vec<_>>();
    let packages = opened.iter().collect::<Vec<_>>();
    let materials = world_materials(packages[0], name);

    let mut outcomes = Counts::default();
    let mut shaders = Counts::default();
    let mut alphas = Counts::default();
    let mut traits = Counts::default();
    let mut failures = Vec::new();
    let mut surfaces = BTreeMap::new();
    for material in &materials {
        match resolve_material(&packages, material) {
            Ok(ResolvedMaterial::Skip(reason)) => {
                outcomes.add(format!("skipped {reason:?}"));
                println!("skipped {reason:?}: {material}");
            }
            Ok(ResolvedMaterial::Surface(surface)) => {
                outcomes.add("surface");
                shaders.add(surface.shader.clone());
                alphas.add(alpha_name(surface.alpha));
                for (name, holds) in [
                    ("two sided", surface.two_sided),
                    ("overlay", surface.overlay),
                    ("no colour texture", surface.color_texture.is_none()),
                    ("tinted", surface.tint.iter().any(|channel| *channel < 1.0)),
                    (
                        "transformed coordinates",
                        surface.uv.map(f32::to_bits)
                            != [1.0_f32, 0.0, 0.0, 0.0, 1.0, 0.0].map(f32::to_bits),
                    ),
                    ("partial opacity", surface.opacity < 1.0),
                ] {
                    if holds {
                        traits.add(name);
                    }
                }
                surfaces.insert(material.clone(), surface);
            }
            Err(error) => {
                outcomes.add("failed");
                failures.push(format!("{material}: {error}"));
            }
        }
    }

    println!("\n# {name}: {} world materials", materials.len());
    outcomes.print("outcomes");
    shaders.print("surface shaders");
    alphas.print("alpha modes");
    traits.print("surface traits");
    println!("material failures: {failures:#?}");
    report_transmissive(&packages, &surfaces);

    let textures = surfaces
        .values()
        .filter_map(|surface| surface.color_texture.clone())
        .collect::<BTreeSet<_>>();
    // Opaque-only formats must never reach a surface that reads alpha.
    let alpha_textures = surfaces
        .values()
        .filter(|surface| surface.alpha != AlphaMode::Opaque)
        .filter_map(|surface| surface.color_texture.clone())
        .collect::<BTreeSet<_>>();
    println!("unique colour textures: {}", textures.len());
    for max_edge in EDGES {
        let mut totals = TextureTotals::default();
        let mut failures = Vec::new();
        let mut alpha_without_channel = Vec::new();
        let mut varied_constants = Vec::new();
        for texture in &textures {
            let chain = read_compiled_resource(&packages, texture)
                .and_then(|bytes| decode_vtex_mip_chain(&bytes, max_edge));
            let chain = match chain {
                Ok(chain) => chain,
                Err(
                    error @ (SourceAssetError::Io { .. } | SourceAssetError::CrcMismatch { .. }),
                ) => {
                    panic!("{texture}: {error}")
                }
                Err(error) => {
                    failures.push(format!("{texture}: {error}"));
                    continue;
                }
            };
            totals.textures += 1;
            totals.encodings.add(format!("{:?}", chain.encoding));
            let first = &chain.mips[0];
            totals
                .sizes
                .add(format!("{:4}x{:<4}", first.width, first.height));
            totals.passed_through += chain.mips.iter().map(|mip| mip.data.len()).sum::<usize>();
            totals.rgba += chain
                .mips
                .iter()
                .map(|mip| mip.width as usize * mip.height as usize * 4)
                .sum::<usize>();
            totals.rgba_first_level += first.width as usize * first.height as usize * 4;
            if chain.encoding == VtexEncoding::Bc1 && alpha_textures.contains(texture) {
                alpha_without_channel.push(texture.clone());
            }
            // Compiled constants are 4x4; their padding must match their value.
            if first.width == 4 && first.height == 4 {
                let pixels = chain.rgba8(0).expect("constant pixels");
                if pixels
                    .as_chunks::<4>()
                    .0
                    .windows(2)
                    .any(|pair| pair[0] != pair[1])
                {
                    varied_constants.push(texture.clone());
                }
            }
        }
        println!("\n## largest stored mip <= {max_edge}");
        println!(
            "decoded {} of {}; with mip chain: {:.1} MiB as delivered, {:.1} MiB as RGBA8 \
             ({:.1} MiB RGBA8 first levels only)",
            totals.textures,
            textures.len(),
            mib(totals.passed_through),
            mib(totals.rgba),
            mib(totals.rgba_first_level),
        );
        totals.encodings.print("encodings");
        if max_edge == 512 {
            totals.sizes.print("first level sizes");
        }
        println!("texture failures: {failures:#?}");
        println!("BC1 textures on surfaces that read alpha: {alpha_without_channel:#?}");
        println!("4x4 textures with differing texels: {varied_constants:#?}");
    }

    if let Some(directory) = std::env::var_os("VIBE_TEXTURE_DUMP") {
        dump_samples(&PathBuf::from(directory).join(name), &packages, &surfaces);
    }
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn resolves_every_world_material() {
    let root = PathBuf::from(std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL"));
    let maps = std::env::var("VIBE_CS2_MAPS").unwrap_or_else(|_| "de_mirage".to_owned());
    for name in maps.split(',') {
        cover_map(&root, name);
    }
}
