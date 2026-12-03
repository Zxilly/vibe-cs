//! Additional HUD, weapon, and world-effect images from the installed game.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{FORMAT, SpriteSheet, append_sprite, check_texture, read_sheet_with_images};
use crate::{
    Result, VpkArchive, VtexMip,
    container::{Encoding, Texture},
    decode_vtex_to_browser_image,
    vtex::{read_vtex_archive_level, read_vtex_archive_rgba_level},
};

struct Asset {
    id: &'static str,
    path: &'static str,
}

const fn asset(id: &'static str, path: &'static str) -> Asset {
    Asset { id, path }
}

const SCOPE_CIRCLE: Asset = asset(
    "scopeCircle",
    "panorama/images/hud/scope/scope_circle_png.vtex_c",
);

const TEXTURES: &[(Asset, Encoding)] = &[
    (SCOPE_CIRCLE, Encoding::Rgba8),
    (
        asset(
            "scopeLens",
            "panorama/images/hud/scope/scope_lens_tga.vtex_c",
        ),
        Encoding::Rgba8,
    ),
    (
        asset(
            "scopeLineBlur",
            "panorama/images/hud/scope/scope_line_blur_tga.vtex_c",
        ),
        Encoding::Rgba8,
    ),
    (
        asset("tracer", "materials/effects/spark.vtex_c"),
        Encoding::Rgba8,
    ),
    (
        asset(
            "molotovScorch",
            "materials/decaltests/molotovscorch_tga_1dd246a4.vtex_c",
        ),
        Encoding::Bc7,
    ),
    (
        asset(
            "heScorch",
            "materials/decals/scorch1_color_tga_46cbff9b.vtex_c",
        ),
        Encoding::Bc7,
    ),
    (
        asset(
            "bloodDecal",
            "materials/decals/blood/blood_decals_10_color.0_tga_f846d93.vtex_c",
        ),
        Encoding::Bc7,
    ),
    (
        asset(
            "concreteDecal",
            "materials/decals/concrete/shot1_color_tga_84e76f0f.vtex_c",
        ),
        Encoding::Bc7,
    ),
    (
        asset(
            "woodDecal",
            "materials/decals/wood/shot1_color_tga_cca04ada.vtex_c",
        ),
        Encoding::Bc7,
    ),
    (
        asset(
            "metalDecal",
            "materials/decals/metal/bullethole_metal_1_color_psd_dd6383dc.vtex_c",
        ),
        Encoding::Bc7,
    ),
    (
        asset("c4Led", "materials/effects/yellowflare.vtex_c"),
        Encoding::Rgba8,
    ),
    (
        asset("c4Cookie", "materials/effects/c4_bomb_led_cookie.vtex_c"),
        Encoding::Rgba8,
    ),
];

// The first-person roots for AK, sniper, and pistol reference the corresponding
// world particle. Their primary flash renderers share the same packed atlas.
// The compiled SHEET supplies UVs and timing, including for irregular packing.
const SHEETS: &[(Asset, u32, u32)] = &[
    (
        asset(
            "muzzleFire",
            "materials/particle/fire_gas/fire_gas_batch_b_top.vtex_c",
        ),
        2048,
        1,
    ),
    (
        asset("muzzleFlame", "materials/particle/flames/flame_omni.vtex_c"),
        1024,
        1,
    ),
    (
        asset(
            "muzzleAlternate",
            "materials/particle/simulated/steam/wispy_steam_burst_b.vtex_c",
        ),
        1024,
        1,
    ),
    (
        asset(
            "muzzleSmoke",
            "materials/particle/smoke/smokeburst/smokeloop_i_0_sc_hardedge.vtex_c",
        ),
        1024,
        2,
    ),
    (
        asset("impactSpark", "materials/particle/sparks/sparks.vtex_c"),
        256,
        1,
    ),
    (
        asset(
            "impactDust",
            "materials/particle/smoke/smokeburst/smokeloop_i_0_sc.vtex_c",
        ),
        1024,
        2,
    ),
    (
        asset(
            "bloodSpray",
            "materials/particle/fluids/blood/blood_spray_multi.vtex_c",
        ),
        2048,
        2,
    ),
    (
        asset("headshot", "materials/particle/headshot/headshot.vtex_c"),
        1024,
        4,
    ),
];

#[derive(Serialize, Deserialize)]
pub(super) struct NativeSprites {
    textures: BTreeMap<String, Texture>,
    sheets: BTreeMap<String, SpriteSheet>,
}

impl NativeSprites {
    pub(super) fn read(package: &VpkArchive, pixels: &mut Vec<u8>) -> Result<Self> {
        let mut textures = BTreeMap::new();
        let mut sheets = BTreeMap::new();
        for (asset, encoding) in TEXTURES {
            let level = if asset.id == SCOPE_CIRCLE.id {
                read_png(package, asset.path)?
            } else {
                let level = match encoding {
                    Encoding::Bc7 => read_vtex_archive_level(package, asset.path, u32::MAX)?,
                    _ => read_vtex_archive_rgba_level(package, asset.path, u32::MAX)?,
                };
                if *encoding == Encoding::Bc7 && level.format != 20 {
                    return Err(FORMAT.invalid(format_args!("expected BC7 in {}", asset.path)));
                }
                VtexMip {
                    width: level.width,
                    height: level.height,
                    data: level.data,
                }
            };
            textures.insert(
                asset.id.to_owned(),
                append_sprite(pixels, *encoding, [level]),
            );
        }
        for (asset, max_edge, images) in SHEETS {
            let sheet = read_sheet_with_images(package, asset.path, *max_edge, *images, pixels)
                .map_err(|error| FORMAT.invalid(format_args!("{}: {error}", asset.path)))?;
            sheets.insert(asset.id.to_owned(), sheet);
        }
        Ok(Self { textures, sheets })
    }

    pub(super) fn check(&self, pixels: &[u8], mut end: usize) -> Result<usize> {
        if self.textures.len() != TEXTURES.len() || self.sheets.len() != SHEETS.len() {
            return Err(FORMAT.invalid("wrong number of native assets"));
        }
        for (asset, encoding) in TEXTURES {
            let texture = self
                .textures
                .get(asset.id)
                .ok_or_else(|| FORMAT.invalid(asset.id))?;
            if texture.mips.len() != 1 {
                return Err(FORMAT.invalid("expected a single native texture level"));
            }
            end = check_texture(texture, pixels, end, 1024, *encoding)?;
        }
        for (asset, max_edge, _) in SHEETS {
            let sheet = self
                .sheets
                .get(asset.id)
                .ok_or_else(|| FORMAT.invalid(asset.id))?;
            if sheet.texture.mips.len() != 1 {
                return Err(FORMAT.invalid("expected a single native atlas level"));
            }
            end = sheet.check(pixels, end, *max_edge, Encoding::Bc3)?;
        }
        Ok(end)
    }

    #[cfg(test)]
    pub(super) fn fixture(pixels: &mut Vec<u8>) -> Self {
        let level = |encoding: Encoding| VtexMip {
            width: 4,
            height: 4,
            data: vec![0; encoding.level_bytes(4, 4)],
        };
        let textures = TEXTURES
            .iter()
            .map(|(asset, encoding)| {
                (
                    asset.id.to_owned(),
                    append_sprite(pixels, *encoding, [level(*encoding)]),
                )
            })
            .collect();
        let sheets = SHEETS
            .iter()
            .map(|(asset, _, _)| {
                (
                    asset.id.to_owned(),
                    SpriteSheet {
                        texture: append_sprite(pixels, Encoding::Bc3, [level(Encoding::Bc3)]),
                        sequences: super::read_sequences(&super::tests::sheet(), 1).unwrap(),
                    },
                )
            })
            .collect();
        Self { textures, sheets }
    }

    #[cfg(test)]
    pub(super) fn first_offset(&self) -> usize {
        self.textures[TEXTURES[0].0.id].mips[0].offset
    }

    #[cfg(test)]
    pub(super) fn print_report(&self) {
        let print = |asset: &Asset, texture: &Texture, frames: &[usize]| {
            let level = &texture.mips[0];
            println!(
                "{}: {} | {}x{} | {:?} | {} bytes | frames {frames:?}",
                asset.id, asset.path, level.width, level.height, texture.encoding, level.length
            );
        };
        for (asset, _) in TEXTURES {
            print(asset, &self.textures[asset.id], &[1]);
        }
        for (asset, _, _) in SHEETS {
            let sheet = &self.sheets[asset.id];
            let frames = sheet
                .sequences
                .iter()
                .map(|sequence| sequence.frames.len())
                .collect::<Vec<_>>();
            print(asset, &sheet.texture, &frames);
        }
    }
}

fn read_png(package: &VpkArchive, path: &str) -> Result<VtexMip> {
    let image = decode_vtex_to_browser_image(&package.read(path)?)?;
    let mut decoder = png::Decoder::new(std::io::Cursor::new(image.bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|error| FORMAT.invalid(error))?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| FORMAT.invalid("scope PNG size"))?;
    let mut data = vec![0; size];
    let frame = reader
        .next_frame(&mut data)
        .map_err(|error| FORMAT.invalid(error))?;
    let data = match frame.color_type {
        png::ColorType::Rgba => data,
        png::ColorType::Rgb => data
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|[r, g, b]| [*r, *g, *b, 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => data
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|[v, a]| [*v, *v, *v, *a])
            .collect(),
        png::ColorType::Grayscale => data.into_iter().flat_map(|v| [v, v, v, 255]).collect(),
        png::ColorType::Indexed => return Err(FORMAT.invalid("unexpanded scope PNG palette")),
    };
    Ok(VtexMip {
        width: frame.width,
        height: frame.height,
        data,
    })
}
