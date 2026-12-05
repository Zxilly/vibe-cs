//! A map's render geometry, materials, textures, baked lighting and skies as
//! the one `VMSC` artifact the 3D preview loads. [`format`] describes the
//! container.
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
use std::{num::NonZeroUsize, sync::OnceLock};

use crate::{
    MapRender, MapRenderReport, MapSceneSources, Resource, Result, SkyPackage, SourceAssetError,
    VpkArchive, VtexMip, VtexMipChain, map_render,
    material::decode_compiled_texture,
    read_compiled_resource,
    vtex::{TextureUse, mask_chain, material_chain},
};

mod check;
mod cluster;
mod encode;
mod format;
mod gather;
#[cfg(test)]
mod real_install;
mod rebase;
mod shading;
#[cfg(test)]
mod tests;

pub(crate) use encode::{LightmapImage, SceneBackdrop, bounds};
use encode::{SceneInput, SceneSky, encode};
pub use format::validate_map_scene;
pub(crate) use format::{DynamicProp, DynamicPropIdentity, DynamicPropKind};
pub(crate) use format::{Encoding, SkyCamera};
pub(crate) use shading::lut_bytes;
pub(crate) use shading::{
    ACTOR_GRID_MAX_CELLS, ACTOR_GRID_MAX_EDGE, ActorLighting, Affine, Animation, Atmosphere, Blend,
    BlendMask, Bloom, Border, Channel, ColorCorrection, ColorMatrix, ColorOverlay, Detail,
    DetailMode, Exposure, ExposureMetering, Facing, FogLayer, Glass, HeightLayer, LayerParams,
    Lighting, Lightmap, LocalIbl, MapMaterialResponse, MaskParams, OcclusionChannel, OverlayParams,
    Parallax, ParallaxLayer, REFLECTION_EDGE, REFLECTION_MAX_PROBES, REFLECTION_MAX_SLICES,
    REFLECTION_MIPS, ReflectionProbe, Softness, SunShadow, SurfaceLayer, Tonemap, TwoTexture,
    Water, WaterParams, WaterSkyboxFade, reflection_columns,
};

/// Part of the cache key of an artifact. Raise it whenever the same packages
/// would now give different bytes.
pub const MAP_SCENE_REVISION: u32 = 23;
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
    /// Geometry and material diagnostics for addressable map entities.
    pub dynamic_prop_models: MapRenderReport,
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
    /// Further textures of blend and water materials that could not be read;
    /// the blends show their first layer, the water goes without debris.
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
/// [`sources`](crate::Cs2AssetStore::map_scene_sources): each resource comes
/// from the first package that holds it. Nothing is written or cached.
///
/// # Errors
/// Fails when the world cannot be read, when more than one triangle in twenty
/// has a material or colour texture that cannot be used, when a package cannot
/// be read from disk or an archive of it is damaged, and with
/// [`SourceAssetError::LimitExceeded`] when the artifact would exceed
/// [`MAP_SCENE_MAX_BYTES`].
pub fn build_map_scene(sources: &MapSceneSources) -> Result<MapScene> {
    build(sources, MAP_SCENE_MAX_BYTES)
}

/// [`build_map_scene`] for an artifact of at most `limit` bytes.
fn build(sources: &MapSceneSources, limit: usize) -> Result<MapScene> {
    threads().install(|| {
        let opened = Opened::new(sources)?;
        let (packages, sky_packages) = opened.search_orders();
        let render = map_render::assemble_packages(&packages, &sky_packages, &sources.map_name)?;
        let dynamic = DynamicProps::extract(&render, &packages, &sources.map_name)?;
        finish(
            render,
            dynamic,
            &PackageTextures(&opened.texture_order()),
            &sources.map_name,
            limit,
        )
    })
}

/// Most threads that builds read and bake on. Each one holds a texture or a
/// probe cache at a time, so this bounds what they take on any machine; the
/// disk limits reading well before.
const BUILD_THREADS: usize = 8;

/// The threads of every build, so that builds at once share them too.
fn threads() -> &'static rayon::ThreadPool {
    static THREADS: OnceLock<rayon::ThreadPool> = OnceLock::new();
    THREADS.get_or_init(|| {
        let available = std::thread::available_parallelism().map_or(1, NonZeroUsize::get);
        rayon::ThreadPoolBuilder::new()
            .num_threads(available.min(BUILD_THREADS))
            .thread_name(|index| format!("map scene {index}"))
            .build()
            .expect("start the threads of map scene builds")
    })
}

/// The archives of a map's sources.
struct Opened {
    packages: Vec<VpkArchive>,
    sky: Option<VpkArchive>,
}

impl Opened {
    fn new(sources: &MapSceneSources) -> Result<Self> {
        let packages = sources
            .packages
            .iter()
            .map(VpkArchive::open)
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
        let packages = self.packages.iter().collect::<Vec<_>>();
        let sky = self.sky.iter().chain(&self.packages).collect();
        (packages, sky)
    }

    /// Where textures are read from: the map's packages as for the map itself,
    /// then the 3D skybox's for what only it holds.
    fn texture_order(&self) -> Vec<&VpkArchive> {
        self.packages.iter().chain(&self.sky).collect()
    }
}

/// The installed textures a scene asks for, by source name. Several are asked
/// for at once.
trait TextureSource: Sync {
    /// `atlas` admits a texture that carries a sprite sheet.
    fn color(&self, name: &str, max_edge: u32, atlas: bool) -> Result<VtexMipChain>;
    fn mask(&self, name: &str, max_edge: u32) -> Result<Vec<VtexMip>>;
    fn foliage_volume(&self, name: &str) -> Result<([u32; 3], Vec<u8>)> {
        Err(SourceAssetError::EntryNotFound(name.to_owned()))
    }
    fn environment_brdf(&self) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }
    fn normal_roughness(&self, name: &str, max_edge: u32) -> Result<VtexMipChain> {
        self.color(name, max_edge, false)
    }
    fn colour_or_mask(&self, name: &str, max_edge: u32) -> Result<gather::LayerRead> {
        match self.color(name, max_edge, false) {
            Err(SourceAssetError::UnsupportedCompiledTextureFormat(_)) => {
                self.mask(name, max_edge).map(gather::LayerRead::Mask)
            }
            result => result.map(gather::LayerRead::Colour),
        }
    }
}

struct PackageTextures<'a>(&'a [&'a VpkArchive]);

impl TextureSource for PackageTextures<'_> {
    fn foliage_volume(&self, name: &str) -> Result<([u32; 3], Vec<u8>)> {
        crate::vtex::read_color_volume(&read_compiled_resource(self.0, name)?, 256)
    }

    // Textures are read only up to the largest level kept: shipped ones often
    // store levels above the preview's edge.
    fn color(&self, name: &str, max_edge: u32, atlas: bool) -> Result<VtexMipChain> {
        let usage = if atlas {
            TextureUse::Atlas
        } else {
            TextureUse::Colour
        };
        decode_compiled_texture(self.0, name, |head, length, read| {
            material_chain(head, length, read, max_edge, usage, false)
        })
    }

    fn colour_or_mask(&self, name: &str, max_edge: u32) -> Result<gather::LayerRead> {
        decode_compiled_texture(self.0, name, |head, length, read| {
            let linear = TextureUse::LinearData;
            match material_chain(head, length, &mut *read, max_edge, linear, false) {
                Err(SourceAssetError::UnsupportedCompiledTextureFormat(_)) => {
                    mask_chain(head, length, read, max_edge).map(gather::LayerRead::Mask)
                }
                result => result.map(gather::LayerRead::Colour),
            }
        })
    }

    fn normal_roughness(&self, name: &str, max_edge: u32) -> Result<VtexMipChain> {
        decode_compiled_texture(self.0, name, |head, length, read| {
            material_chain(
                head,
                length,
                read,
                max_edge,
                TextureUse::NormalRoughness,
                false,
            )
        })
    }

    fn environment_brdf(&self) -> Result<Option<Vec<u8>>> {
        const SLICE: usize = format::BRDF_EDGE * format::BRDF_EDGE * 8;
        let bytes = match read_compiled_resource(self.0, "textures/dev/brdf_lut.vtex") {
            Ok(bytes) => bytes,
            Err(SourceAssetError::EntryNotFound(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        let resource = Resource::parse(&bytes)?;
        let header = resource.required(*b"DATA")?.data;
        let levels = &bytes[resource.declared_size()..];
        // Valve's reserved texture is three 64x64 RGBA16F layers, one mip.
        // The middle layer is the GGX split-sum; only its first two channels
        // are sampled. Its payload is stored verbatim in the shipped VPK.
        if header.get(20..28) != Some(&[64, 0, 64, 0, 3, 0, 10, 1]) || levels.len() != 3 * SLICE {
            return Err(format::invalid("unexpected Source 2 BRDF lookup texture"));
        }
        Ok(Some(
            levels[SLICE..2 * SLICE]
                .as_chunks::<8>()
                .0
                .iter()
                .flat_map(|rgba| rgba[..4].iter().copied())
                .collect(),
        ))
    }

    fn mask(&self, name: &str, max_edge: u32) -> Result<Vec<VtexMip>> {
        decode_compiled_texture(self.0, name, |head, length, read| {
            mask_chain(head, length, read, max_edge)
        })
    }
}

#[derive(Default)]
struct DynamicProps {
    props: Vec<DynamicProp<Vec<crate::MapRenderBatch>>>,
    report: MapRenderReport,
}

impl DynamicProps {
    fn extract(render: &MapRender, packages: &[&VpkArchive], map_name: &str) -> Result<Self> {
        let mut report = MapRenderReport::default();
        let props = render.dynamic_props(packages, map_name, &mut report)?;
        Ok(Self { props, report })
    }
}

/// Gather the textures of an assembled map and its 3D skybox, drop what cannot
/// be drawn, and encode the rest.
fn finish(
    mut render: MapRender,
    mut dynamic: DynamicProps,
    source: &impl TextureSource,
    map_name: &str,
    limit: usize,
) -> Result<MapScene> {
    let mut report = MapSceneReport::default();
    let textures = gather::gather(&mut render, &mut dynamic, source, &mut report)?;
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
                    fog: (world.lighting.fog.gradient.is_some()
                        || world.lighting.fog.cubemap.is_some())
                    .then_some(world.lighting.fog),
                    fog_backdrop: world.fog_backdrop,
                    batches: world.batches,
                    effects: assembled.effects,
                    ambient: world.ambient,
                });
            }
            Err(error) => render.report.sky_fallback = Some(error.to_string()),
        }
    }
    let scene = SceneInput {
        batches: render.batches,
        dynamic_props: dynamic.props,
        lighting: render.lighting,
        actor_lighting: render.actor_lighting,
        has_light_probes: render.has_light_probes,
        sky,
        backdrop: render.backdrop,
        fog_backdrop: render.fog_backdrop,
        environment_brdf: source.environment_brdf()?,
        baked_local_lights: render.baked_local_lights,
        ambient: render.ambient,
    };
    report.backdrop = scene.backdrop.is_some();
    let (bytes, stats) = encode(scene, textures, limit, render.visibility)?;
    Ok(MapScene {
        bytes,
        report: MapSceneReport {
            world: render.report,
            dynamic_prop_models: dynamic.report,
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
