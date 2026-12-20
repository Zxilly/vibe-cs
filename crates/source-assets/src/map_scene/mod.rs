//! Direct in-memory Source 2 map scene assembly for the native Rust `wgpu` renderer.

use std::{num::NonZeroUsize, path::PathBuf, sync::OnceLock};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{
    Cs2AssetStore, MapRender, MapRenderReport, MapSceneSources, Resource, Result, SkyPackage,
    SourceAssetError, VpkArchive, VtexMip, VtexMipChain, map_render,
    material::decode_compiled_texture,
    read_compiled_resource,
    vtex::{TextureUse, mask_chain, material_chain},
};

mod cluster;
mod gather;
mod native;
mod shading;

pub(crate) use native::{DynamicProp, DynamicPropIdentity, LightmapImage, SceneBackdrop, bounds};
pub use native::{
    DynamicPropKind, Encoding, NativeAlphaMode, NativeAmbient, NativeAnimation, NativeAtmosphere,
    NativeBackdrop, NativeBatch, NativeBatchSection, NativeBlend, NativeBlendMask, NativeBloom,
    NativeBorder, NativeBorderColor, NativeBrdfLut, NativeCableMaterial, NativeColorLut,
    NativeColorOverlay, NativeDetail, NativeDetailMode, NativeDynamicProp, NativeExposure,
    NativeExposureMetering, NativeFacing, NativeFancyWater, NativeFlowWater, NativeFogLayer,
    NativeFoliage, NativeFoliageNoise, NativeFoliageSurface, NativeFoliageVolume,
    NativeFoliageWind, NativeGlass, NativeHeightLayer, NativeIblLookupGrid, NativeIblMip,
    NativeLayerBevel, NativeLayerBorder, NativeLayerOcclusion, NativeLayerSurface,
    NativeLightCookie, NativeLighting, NativeLightmap, NativeLocalIbl, NativeLocalLight,
    NativeLocalLightKind, NativeLocalLightShape, NativeMapScene, NativeMaterial, NativeMip,
    NativeOcclusionChannel, NativeParallax, NativeParallaxLayer, NativeParticleEmitter,
    NativeParticleKind, NativePostEffects, NativePostVolume, NativeReflectionProbe,
    NativeRopeSegment, NativeSelfIllum, NativeSky, NativeSkyEffectAddress, NativeSkyEffectBlend,
    NativeSkyEffectFade, NativeSkyEffectFeather, NativeSkyEffectLayer, NativeSkyEffectMask,
    NativeSkyEffectParams, NativeSkyEffects, NativeSoftness, NativeSunShadow, NativeSurfaceLayer,
    NativeTexture, NativeTonemap, NativeTransmissive, NativeTwoTexture, NativeVisibility,
    NativeVisibilityRun, NativeWater, NativeWaterFoamCaustics, NativeWaterShader,
    NativeWaterSkyboxFade, NativeWaterSsr, NativeWetHeight, NativeWetWeather, NativeWetness,
    NativeWind, SkyCamera, blend_post_volumes,
};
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
const BUILD_THREADS: usize = 16;
pub(crate) const BRDF_EDGE: usize = 64;

#[derive(Debug, Default, Serialize, Deserialize)]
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
    load_native_map_scene_inner(sources, None)
}

/// Assembles a map while reusing the already-open `pak01_dir.vpk` index from [`Cs2AssetStore`]
/// so the 250k-entry base package directory is never re-parsed on every map load.
pub fn load_native_map_scene_with_store(
    store: &Cs2AssetStore,
    sources: &MapSceneSources,
) -> Result<NativeMapScene> {
    let base = store
        .package()
        .map(|archive| (store.content_root().join("pak01_dir.vpk"), archive));
    load_native_map_scene_inner(sources, base.as_ref())
}

fn load_native_map_scene_inner(
    sources: &MapSceneSources,
    base_package: Option<&(PathBuf, VpkArchive)>,
) -> Result<NativeMapScene> {
    threads().install(|| {
        let opened = Opened::new(sources, base_package)?;
        let (packages, sky_packages) = opened.search_orders();
        let physics = read_compiled_resource(
            &packages,
            &format!("maps/{}/world_physics.vmdl", sources.map_name),
        )?;
        let shot_geometry = crate::map_geometry::extract_shot_geometry(&physics)?;
        drop(physics);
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
            let world = assembled.render;
            sky_report = Some(world.report);
            Some(native::NativeSkyInput {
                reference: assembled.reference,
                camera: assembled.camera,
                sun_direction: world.lighting.sun_direction,
                sun_color: world.lighting.sun_color,
                fog: world.lighting.fog,
                fog_backdrop: world.fog_backdrop,
                batches: world.batches,
                effects: assembled.effects,
                ambient: world.ambient,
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
            + sky.as_ref().map_or(0, |s| {
                s.batches.iter().map(|b| b.triangles.len() as u64).sum()
            });
        report.world = render.report;
        report.dynamic_prop_models = dynamic.report;
        report.sky = sky_report;
        report.backdrop = render.backdrop.is_some();
        report.triangles = triangles;

        let environment_brdf = source.environment_brdf()?;
        let input = native::NativeInput {
            shot_geometry: shot_geometry.into(),
            batches: render.batches,
            visibility: render.visibility,
            dynamic_props: dynamic.props,
            lighting: render.lighting,
            actor_lighting: render.actor_lighting,
            probe_volumes: render.probe_volumes,
            has_light_probes: render.has_light_probes,
            baked_local_lights: render.baked_local_lights,
            ambient: render.ambient,
            sky,
            backdrop: render.backdrop,
            fog_backdrop: render.fog_backdrop,
            environment_brdf,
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
    fn new(
        sources: &MapSceneSources,
        base_package: Option<&(PathBuf, VpkArchive)>,
    ) -> Result<Self> {
        let packages = sources
            .packages
            .par_iter()
            .map(|path| {
                if let Some((base_path, base_archive)) = base_package
                    && (base_path == path
                        || same_file::is_same_file(base_path, path).unwrap_or(false))
                {
                    return Ok(base_archive.clone());
                }
                VpkArchive::open(path)
            })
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

    fn environment_brdf(&self) -> Result<Option<Vec<u8>>> {
        const SLICE: usize = BRDF_EDGE * BRDF_EDGE * 8;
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
            return Err(SourceAssetError::InvalidResource {
                offset: 0,
                message: "unexpected Source 2 BRDF lookup texture".to_owned(),
            });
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
                true,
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
