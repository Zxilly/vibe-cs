//! A map's render geometry, materials, textures, baked lighting and skies as
//! the one `VMSC` artifact the 3D preview loads. docs/map-scene/README.md
//! describes the container and each section.
//!
//! A surface whose material or base texture is missing or cannot be read is
//! left out and counted, as are tool, sky and depth feathered surfaces and
//! sprite sheets stepped in a way that is not read. Too large a share of the
//! first kind fails the map: it would not be the map anymore. A blend that
//! lacks one of its further textures shows its first layer. A 3D skybox or 2D
//! sky that cannot be had is left out and noted; the map is drawn without it.
//!
//! Texture coordinates are only meaningful up to whole repeats: pieces far from
//! the origin are moved back to keep their precision.
use crate::{
    Cs2AssetStore, MapRender, MapRenderReport, MapSceneSources, Result, SkyPackage,
    SourceAssetError, VpkArchive, VtexMaskChain, VtexMipChain, cs2::Package,
    decode_vtex_atlas_chain, decode_vtex_mask_chain, decode_vtex_mip_chain, map_render,
    material::decode_compiled_texture, vpk::HeldFiles,
};

mod backdrop;
mod blend;
mod encode;
mod fog;
mod format;
mod gather;
mod geometry;
mod lighting;
mod material;
mod post;
#[cfg(test)]
mod real_install;
mod rebase;
mod sky;
#[cfg(test)]
mod tests;
mod texture;
mod water;

pub(crate) use backdrop::{MAX_CAPTURE_EDGE, MAX_CUBE_EDGE, SceneBackdrop, SceneCube};
pub(crate) use blend::{
    Affine, Blend, BlendMask, Border, BorderMode, Channel, ColorMatrix, ColorOverlay, Facing,
    HeightLayer, LayerParams, MaskParams, OverlayParams, SeamBevel, SeamBorder, SeamEffects,
    Softness,
};
use encode::{SceneInput, encode};
pub(crate) use fog::{CubemapFogShape, GradientFog, SceneCubemapFog, SceneFog};
pub use format::validate_map_scene;
pub(crate) use geometry::UNPAINTED;
pub(crate) use lighting::{Light, Lighting, Lightmap, LightmapImage, MAX_LIGHTS, whole_light};
pub(crate) use material::{Animation, SelfIllum};
pub(crate) use post::{Bloom, ColorLut, Exposure, Post, Tonemap, Vignette};
use sky::SceneSky;
pub(crate) use sky::SkyCamera;
pub(crate) use texture::Encoding;
pub(crate) use water::{Capture, Water, WaterParams};

/// Part of the cache key of an artifact. Raise it whenever the same packages
/// would now give different bytes.
pub const MAP_SCENE_REVISION: u32 = 15;
/// No artifact is larger; the cache and every consumer use this bound.
pub const MAP_SCENE_MAX_BYTES: usize = 384 * 1024 * 1024;
// Competitive maps lose at most a few hundred triangles to unusable materials.
// Without their addon package Eldorado lost 26% and Debris 57%, its ground
// among them. Beyond one triangle in this many the picture is not the map.
const MISSING_SHARE: u64 = 20;

#[derive(Debug)]
pub struct MapScene {
    /// The `VMSC` artifact.
    pub bytes: Vec<u8>,
    pub report: MapSceneReport,
}

#[derive(Debug, Default)]
pub struct MapSceneReport {
    /// What of the world was assembled and what was left out.
    pub world: MapRenderReport,
    /// The same for the 3D skybox, when the scene has one.
    pub sky: Option<MapRenderReport>,
    /// Whether the scene has a 2D sky.
    pub backdrop: bool,
    pub batches: usize,
    pub materials: usize,
    pub textures: usize,
    pub texture_bytes: usize,
    pub vertices: u64,
    pub triangles: u64,
    /// Tint masks that could not be read; their surfaces are tinted all over.
    pub unread_tint_masks: Vec<String>,
    /// Further textures of blend, water and self illuminated materials that
    /// could not be read; the blends show their first layer, the water goes
    /// without debris, the surfaces emit nothing.
    pub unread_layer_textures: Vec<String>,
    /// Furthest a quantised position lies from its source on any axis, in
    /// Source units.
    pub max_position_error: f32,
    /// The same for the 3D skybox, in its own units.
    pub max_sky_position_error: f32,
    /// The same for texture coordinates, in texels of the colour texture's
    /// largest shipped level.
    pub max_uv_error_texels: f32,
}

/// Build the scene of a map from its
/// [`sources`](crate::Cs2AssetStore::map_scene_sources) in `store`: each
/// resource comes from the first package that holds it. Nothing is written or
/// cached.
///
/// # Errors
/// Fails when the world cannot be read, when more than one triangle in twenty
/// has a material or colour texture that cannot be used, when a package cannot
/// be read from disk or an archive of it is damaged, and with
/// [`SourceAssetError::LimitExceeded`] when the artifact would exceed
/// [`MAP_SCENE_MAX_BYTES`].
pub fn build_map_scene(store: &Cs2AssetStore, sources: &MapSceneSources) -> Result<MapScene> {
    build(store, sources, MAP_SCENE_MAX_BYTES)
}

/// [`build_map_scene`] for an artifact of at most `limit` bytes.
fn build(store: &Cs2AssetStore, sources: &MapSceneSources, limit: usize) -> Result<MapScene> {
    let opened = Opened::new(store, sources)?;
    let _held = opened.hold_files();
    let (packages, sky_packages) = opened.search_orders();
    let render = map_render::assemble_packages(&packages, &sky_packages, &sources.map_name)?;
    finish(
        render,
        &mut PackageTextures(&opened.texture_order()),
        &sources.map_name,
        limit,
    )
}

/// The archives of a map's sources.
struct Opened<'a> {
    packages: Vec<Package<'a>>,
    sky: Option<VpkArchive>,
}

impl<'a> Opened<'a> {
    fn new(store: &'a Cs2AssetStore, sources: &MapSceneSources) -> Result<Self> {
        let packages = sources
            .packages
            .iter()
            .map(|path| store.open_package(path))
            .collect::<Result<Vec<_>>>()?;
        let sky = match &sources.sky {
            None => None,
            Some(SkyPackage::Loose(path)) => Some(VpkArchive::open(path)?),
            Some(SkyPackage::Nested { package, entry }) => match packages.get(*package) {
                Some(outer) => outer.open_nested(entry)?,
                None => None,
            },
        };
        Ok(Self { packages, sky })
    }

    /// The packages the map is read from, and those its skies are read from,
    /// the 3D skybox's own one first.
    fn search_orders(&self) -> (Vec<&VpkArchive>, Vec<&VpkArchive>) {
        let packages = self
            .packages
            .iter()
            .map(|package| &**package)
            .collect::<Vec<_>>();
        let sky = self.sky.iter().chain(packages.iter().copied()).collect();
        (packages, sky)
    }

    /// Keep every archive's files open for the build. The store's own package
    /// lets them go again once the build is done.
    fn hold_files(&self) -> Vec<HeldFiles<'_>> {
        self.texture_order()
            .into_iter()
            .map(VpkArchive::hold_files)
            .collect()
    }

    /// Where textures are read from: the map's packages as for the map itself,
    /// then the 3D skybox's for what only it holds.
    fn texture_order(&self) -> Vec<&VpkArchive> {
        self.packages
            .iter()
            .map(|package| &**package)
            .chain(&self.sky)
            .collect()
    }
}

/// The installed textures a scene asks for, by source name.
trait TextureSource {
    /// `atlas` admits a texture that carries a sprite sheet.
    fn color(&mut self, name: &str, max_edge: u32, atlas: bool) -> Result<VtexMipChain>;
    fn mask(&mut self, name: &str, max_edge: u32) -> Result<VtexMaskChain>;
    /// A colour texture, or a mask where its format is one, read once.
    fn colour_or_mask(&mut self, name: &str, max_edge: u32) -> Result<ColourOrMask>;
}

enum ColourOrMask {
    Colour(VtexMipChain),
    Mask(VtexMaskChain),
}

struct PackageTextures<'a>(&'a [&'a VpkArchive]);

impl TextureSource for PackageTextures<'_> {
    fn color(&mut self, name: &str, max_edge: u32, atlas: bool) -> Result<VtexMipChain> {
        decode_compiled_texture(self.0, name, |texture| {
            if atlas {
                decode_vtex_atlas_chain(texture, max_edge)
            } else {
                decode_vtex_mip_chain(texture, max_edge)
            }
        })
    }

    fn mask(&mut self, name: &str, max_edge: u32) -> Result<VtexMaskChain> {
        decode_compiled_texture(self.0, name, |texture| {
            decode_vtex_mask_chain(texture, max_edge)
        })
    }

    fn colour_or_mask(&mut self, name: &str, max_edge: u32) -> Result<ColourOrMask> {
        decode_compiled_texture(self.0, name, |texture| {
            match decode_vtex_mip_chain(&mut *texture, max_edge) {
                Err(SourceAssetError::UnsupportedCompiledTextureFormat(_)) => {
                    decode_vtex_mask_chain(texture, max_edge).map(ColourOrMask::Mask)
                }
                colour => colour.map(ColourOrMask::Colour),
            }
        })
    }
}

/// Gather the textures of an assembled map and its 3D skybox, drop what cannot
/// be drawn, and encode the rest.
fn finish(
    mut render: MapRender,
    source: &mut impl TextureSource,
    map_name: &str,
    limit: usize,
) -> Result<MapScene> {
    let mut report = MapSceneReport::default();
    let textures = gather::gather(&mut render, source, &mut report)?;
    require_drawable(map_name, &render)?;
    let mut sky = None;
    if let Some(assembled) = render.sky.take() {
        // A skybox with holes in it would be worse than the 2D sky alone.
        match require_drawable("3D skybox", &assembled.render) {
            Ok(()) => {
                let world = assembled.render;
                report.sky = Some(world.report);
                sky = Some(SceneSky {
                    reference: assembled.reference,
                    camera: assembled.camera,
                    sun_direction: world.lighting.sun_direction,
                    sun_color: world.lighting.sun_color,
                    gradient: render.sky_gradient.or(render.fog.gradient),
                    batches: world.batches,
                });
            }
            Err(error) => render.report.sky_fallback = Some(error.to_string()),
        }
    }
    let scene = SceneInput {
        batches: render.batches,
        lighting: render.lighting,
        post: render.post,
        sky,
        backdrop: render.backdrop,
        fog: render.fog,
        captures: render.captures,
    };
    report.backdrop = scene.backdrop.is_some();
    let (bytes, stats) = encode(scene, textures, limit)?;
    Ok(MapScene {
        bytes,
        report: MapSceneReport {
            world: render.report,
            batches: stats.batches,
            materials: stats.materials,
            textures: stats.textures,
            texture_bytes: stats.texture_bytes,
            vertices: stats.vertices,
            triangles: stats.triangles,
            max_position_error: stats.max_position_error,
            max_sky_position_error: stats.max_sky_position_error,
            max_uv_error_texels: stats.max_uv_error_texels,
            ..report
        },
    })
}

/// Surfaces that belong in the picture but are missing from it may be at most
/// one triangle in twenty.
fn require_drawable(map_name: &str, render: &MapRender) -> Result<()> {
    let missing = || {
        render
            .report
            .skipped_materials
            .iter()
            .filter(|(_, skip)| skip.reason.is_missing())
    };
    let triangles = missing().fold(0_u64, |sum, (_, skip)| sum.saturating_add(skip.triangles));
    let drawn = render
        .batches
        .iter()
        .map(|batch| batch.triangles.len() as u64)
        .sum::<u64>();
    let total = triangles.saturating_add(drawn);
    let message = if triangles > total / MISSING_SHARE {
        let largest = missing()
            .max_by_key(|(_, skip)| skip.triangles)
            .map(|(name, skip)| format!("{name} ({:?})", skip.reason))
            .unwrap_or_default();
        format!(
            "{map_name}: {triangles} of {total} triangles have materials that cannot be drawn, \
             most of them {largest}"
        )
    } else if drawn == 0 {
        format!("{map_name} has no render geometry")
    } else {
        return Ok(());
    };
    Err(SourceAssetError::InvalidResource { offset: 0, message })
}
