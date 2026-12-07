//! Direct in-memory Source 2 map scene assembly for the native Rust `wgpu` renderer.

use std::{num::NonZeroUsize, sync::OnceLock};

use crate::{
    MapRender, MapRenderReport, MapSceneSources, Result, SkyPackage, SourceAssetError, VpkArchive,
    VtexMip, VtexMipChain, map_render,
    material::decode_compiled_texture,
    read_compiled_resource,
    vtex::{TextureUse, mask_chain, material_chain},
};

mod gather;
mod native;
mod shading;

pub use native::{
    DynamicPropKind, Encoding, NativeAlphaMode, NativeBackdrop, NativeBatch, NativeBlend,
    NativeDynamicProp, NativeHeightLayer, NativeLighting, NativeLightmap, NativeMapScene,
    NativeMaterial, NativeMip, NativeSky, NativeTexture, NativeTonemap, SkyCamera,
};
pub(crate) use native::{DynamicProp, DynamicPropIdentity, LightmapImage, SceneBackdrop, bounds};
pub(crate) use shading::{
    ACTOR_GRID_MAX_CELLS, ACTOR_GRID_MAX_EDGE, ActorLighting, Affine, Animation, Atmosphere, Blend,
    BlendMask, Bloom, Border, Channel, ColorCorrection, ColorMatrix, ColorOverlay, Detail,
    DetailMode, Exposure, ExposureMetering, Facing, FogLayer, Glass, HeightLayer, LayerParams,
    Lighting, Lightmap, LocalIbl, MapMaterialResponse, MaskParams, OcclusionChannel, OverlayParams,
    Parallax, ParallaxLayer, REFLECTION_EDGE, REFLECTION_MAX_PROBES, REFLECTION_MAX_SLICES,
    REFLECTION_MIPS, ReflectionProbe, Softness, SunShadow, SurfaceLayer, Tonemap, TwoTexture,
    Water, WaterParams, WaterSkyboxFade, lut_bytes, reflection_columns,
};

const MISSING_SHARE: u64 = 20;
const BUILD_THREADS: usize = 8;

#[derive(Debug, Default)]
pub struct MapSceneReport {
    pub world: MapRenderReport,
    pub dynamic_prop_models: MapRenderReport,
    pub sky: Option<MapRenderReport>,
    pub backdrop: bool,
    pub triangles: u64,
    pub unread_tint_masks: Vec<String>,
    pub unread_layer_textures: Vec<String>,
}

/// Assembles a map directly from its CS2 VPK archives into an in-memory [`NativeMapScene`]
/// with zero binary serialization or quantization.
pub fn load_native_map_scene(sources: &MapSceneSources) -> Result<NativeMapScene> {
    threads().install(|| {
        let opened = Opened::new(sources)?;
        let (packages, sky_packages) = opened.search_orders();
        let mut render =
            map_render::assemble_packages(&packages, &sky_packages, &sources.map_name)?;
        let mut dynamic = DynamicProps::extract(&render, &packages, &sources.map_name)?;
        let tex_order = opened.texture_order();
        let source = PackageTextures(&tex_order);
        let mut report = MapSceneReport::default();
        let textures = gather::gather(&mut render, &mut dynamic, &source, &mut report)?;
        require_drawable(&sources.map_name, &render)?;

        let mut sky_report = None;
        let sky = render.sky.take().and_then(|assembled| {
            require_drawable("3D skybox", &assembled.render).ok()?;
            sky_report = Some(assembled.render.report);
            Some(native::NativeSkyInput {
                reference: assembled.reference,
                camera: assembled.camera,
                batches: assembled.render.batches,
            })
        });

        let triangles: u64 = render
            .batches
            .iter()
            .map(|b| b.triangles.len() as u64)
            .sum::<u64>()
            + dynamic
                .props
                .iter()
                .flat_map(|p| p.geometry.iter())
                .map(|b| b.triangles.len() as u64)
                .sum::<u64>()
            + sky
                .as_ref()
                .map_or(0, |s| s.batches.iter().map(|b| b.triangles.len() as u64).sum());
        report.world = render.report;
        report.dynamic_prop_models = dynamic.report;
        report.sky = sky_report;
        report.backdrop = render.backdrop.is_some();
        report.triangles = triangles;

        let input = native::NativeInput {
            batches: render.batches,
            dynamic_props: dynamic.props,
            lighting: render.lighting,
            sky,
            backdrop: render.backdrop,
            report,
        };
        Ok(native::assemble_native_scene(input, textures))
    })
}

fn threads() -> &'static rayon::ThreadPool {
    static THREADS: OnceLock<rayon::ThreadPool> = OnceLock::new();
    THREADS.get_or_init(|| {
        let available = std::thread::available_parallelism().map_or(1, NonZeroUsize::get);
        rayon::ThreadPoolBuilder::new()
            .num_threads(available.min(BUILD_THREADS))
            .thread_name(|index| format!("map scene {index}"))
            .build()
            .expect("start the threads of map scene loads")
    })
}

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

    fn search_orders(&self) -> (Vec<&VpkArchive>, Vec<&VpkArchive>) {
        let packages = self.packages.iter().collect::<Vec<_>>();
        let sky = self.sky.iter().chain(&self.packages).collect();
        (packages, sky)
    }

    fn texture_order(&self) -> Vec<&VpkArchive> {
        self.packages.iter().chain(&self.sky).collect()
    }
}

trait TextureSource: Sync {
    fn color(&self, name: &str, max_edge: u32, atlas: bool) -> Result<VtexMipChain>;
    fn mask(&self, name: &str, max_edge: u32) -> Result<Vec<VtexMip>>;
    fn foliage_volume(&self, name: &str) -> Result<([u32; 3], Vec<u8>)> {
        Err(SourceAssetError::EntryNotFound(name.to_owned()))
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
