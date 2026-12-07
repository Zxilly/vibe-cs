//! Unified native Vulkan/DX12 `wgpu` rendering engine wiring ALL Source 2 subsystems end-to-end:
//! - Full Source 2 map lighting, extended materials, VXVS PVS + frustum culling, 3D skybox effects,
//!   and catenary ambient ropes (`map_lighting_gpu`, `map_gpu`)
//! - Dual-cascade sun CSM + 2x2 512px local shadow atlas + smoke sun shadows + 4-slot dynamic
//!   combat point lights (`shadows_gpu`)
//! - Animgraph2 skeletal locomotion, Verlet ragdolls, 6-direction actor light probes, custom
//!   agents/gloves/skins/stickers/StatTrak/NameTag/Charm PBR, and first-person POV viewmodel +
//!   optics/flash overlay (`animation_rig`, `ragdoll`, `actor_probes_gpu`, `actor_cosmetics_gpu`,
//!   `viewmodel_gpu`)
//! - Volumetric 32^3 raymarched smoke (with HE blast holes & bullet tunnels), CT/T molotov ground
//!   fire, combat FX (muzzle flash, casings/mags, blood, impacts, spinning grenades, C4 LED,
//!   breakable debris), and persistent POM world decals (`smoke_gpu`, `fire_gpu`, `fx_gpu`,
//!   `decals_gpu`)
//! - Multi-pass SAO + auto-exposure + 4-mip Jimenez bloom + CS2 filmic tonemap + 3D LUT + Spatial
//!   FSR 1 EASU/RCAS post-processing stack (`post_gpu`).
//!
//! Serves multiple independent [`ViewportSession`]s keyed by `viewport_id` sharing one GPU
//! [`GpuMapScene`] and cosmetic model cache with strict per-viewport isolation.

use std::{
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    path::Path,
    sync::Arc,
    time::Instant,
};

use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use vibe_cs_source_assets::{
    Cs2AssetStore, NativeActorPack, NativeActorProbes, NativeExposure, NativeMapScene,
    NativeTonemap, NativeUtilitySprites,
};
use wgpu::util::DeviceExt;

use crate::{
    actor_cosmetics_gpu::{
        ActorCosmeticsCache, ActorPbrFrameUniforms, AgentCacheKey, CharmFireSample,
        CharmInertiaTracker, CharmMotionSample, GpuCosmeticModel, WeaponCacheKey,
    },
    actor_probes_gpu::ActorProbesGpu,
    animation_rig::{
        is_bolt_action_weapon, is_grenade_weapon, is_knife_weapon, third_person_action_window_sec,
        third_person_fire_action,
        ActiveWeaponTracks, AnimRig, FlinchSample, FlinchZone, PlayerAnimInput, PlayerAnimManager,
        SecondaryMountSlot, WeaponActionKind, WeaponActionSample, dropped_weapon_world_matrix,
    },
    camera::{
        CameraMatrices, CameraMode, CameraRig, look_at_rh, source_angles_to_forward,
        source_dir_to_world, source_to_world,
    },
    decals_gpu::{DecalRenderParams, SurfaceMaterialKind, WorldCollisionBvh, WorldDecalSystem},
    fire_gpu::{FireKind, GroundFireInput, GroundFireSystem},
    fx_gpu::{
        BombEvent, BombEventKind, BreakableEvent, CombatFrameInput, CombatFxSystem, FireEvent,
        FlyingGrenadeState, FxRenderParams, GrenadeDetonateEvent, GrenadeKind, HurtEvent,
        ImpactEvent, KillEvent, MagDropEvent, PlantedC4State,
    },
    gpu::{GpuContext, GpuError},
    map_gpu::{
        DrawBucket, GpuBatch, GpuMapScene, is_opaque_or_cutout_bucket, upload_fallback_textures,
    },
    map_lighting_gpu::{
        BatchVisibilityResult, ExtendedDrawBucket, FullFrameUniforms, MapFullSampledPipelines,
        sample_map_wind,
    },
    pipelines::{
        DEPTH_FORMAT, HDR_FORMAT, OPAQUE_DEPTH_COPY_FORMAT, PipelineSet, PrimitiveFrameUniforms,
        SkyUniforms,
    },
    post_gpu::{
        DEFAULT_FULL_SCREEN_GAMMA, PostProcessInputs, PostProcessOptions, PostProcessStack,
    },
    ragdoll::{
        RagdollContact, RagdollHitZone, RagdollManager, RagdollSurfaceQuery,
        death_grip_release_tick, ragdoll_impact,
    },
    scene::{
        RenderCombatEvent, RenderFlashMode, RenderPlayerState, RenderStickerState,
        SceneFrameSnapshot, active_pov_player, apply_camera_for_snapshot, build_dynamic_primitives,
        cutaway_clip_plane, is_pov_mode, pick_player, reset_camera_for_snapshot,
        weapon_name_to_item_def,
    },
    shadows_gpu::{
        DynamicPointLight as ShadowPointLight, ShadowActorRenderList, ShadowCasterBounds,
        ShadowCosmeticDraw, ShadowFrameInput, ShadowQuality, ShadowSmokeSphere,
        ShadowSmokeVoxelCaster, ShadowSystem,
    },
    smoke_gpu::{
        SmokeCloudInput, SmokeRenderParams, SmokeTeam, SmokeVoxelRun, VolumetricSmokeSystem,
        decode_smoke_field_cells,
    },
    viewmodel_gpu::{
        CLASSIC_VIEWMODEL_PROFILE, ITEM_AUG, ITEM_SG553, PovFlashMode, PovOverlayRenderer,
        PovOverlayState, ViewmodelFrameInput, ViewmodelProfile, ViewmodelRenderer,
        should_hide_viewmodel_for_zoom, solve_pov_eye_height, solve_viewmodel_bob_and_sway,
    },
};

pub const DEFAULT_VIEWPORT_ID: &str = "default";
const DEFAULT_CT_AGENT_DEF: u16 = 5037;
const DEFAULT_T_AGENT_DEF: u16 = 5036;
const COSMETICS_CACHE_CAPACITY: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QualityLevel {
    Off,
    Medium,
    High,
}

impl QualityLevel {
    #[must_use]
    pub const fn ao_strength(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Medium => 0.35,
            Self::High => 0.55,
        }
    }

    #[must_use]
    pub const fn pom_strength(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Medium => 0.65,
            Self::High => 1.0,
        }
    }

    #[must_use]
    pub const fn pom_shader_level(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Medium => 1.0,
            Self::High => 2.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShadowMode {
    Sun,
    All,
}

const fn default_resolution_scale() -> f32 {
    1.0
}
const fn default_exposure_bias() -> f32 {
    1.0
}
const fn default_msaa_samples() -> u32 {
    4
}
const fn default_ao_level() -> QualityLevel {
    QualityLevel::Medium
}
const fn default_shadow_mode() -> ShadowMode {
    ShadowMode::All
}
const fn default_pom_level() -> QualityLevel {
    QualityLevel::High
}
const fn default_bloom_enabled() -> bool {
    true
}
const fn default_fsr_sharpness() -> f32 {
    0.2
}

/// Render quality settings synchronized with the frontend 7-control quality popover.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderQuality {
    #[serde(default = "default_resolution_scale")]
    pub resolution_scale: f32,
    #[serde(default = "default_exposure_bias")]
    pub exposure_bias: f32,
    #[serde(default = "default_msaa_samples")]
    pub msaa_samples: u32,
    #[serde(default = "default_ao_level")]
    pub ao_level: QualityLevel,
    #[serde(default = "default_shadow_mode")]
    pub shadow_mode: ShadowMode,
    #[serde(default = "default_pom_level")]
    pub pom_level: QualityLevel,
    #[serde(default = "default_bloom_enabled")]
    pub bloom_enabled: bool,
    #[serde(default = "default_fsr_sharpness")]
    pub fsr_sharpness: f32,
}

impl Default for RenderQuality {
    fn default() -> Self {
        Self {
            resolution_scale: default_resolution_scale(),
            exposure_bias: default_exposure_bias(),
            msaa_samples: default_msaa_samples(),
            ao_level: default_ao_level(),
            shadow_mode: default_shadow_mode(),
            pom_level: default_pom_level(),
            bloom_enabled: default_bloom_enabled(),
            fsr_sharpness: default_fsr_sharpness(),
        }
    }
}

struct OffscreenTargets {
    render_width: u32,
    render_height: u32,
    output_width: u32,
    output_height: u32,
    sample_count: u32,
    padded_bpr: u32,
    msaa_hdr_view: Option<wgpu::TextureView>,
    resolve_hdr_tex: wgpu::Texture,
    resolve_hdr_view: wgpu::TextureView,
    opaque_color_tex: wgpu::Texture,
    opaque_color_view: wgpu::TextureView,
    opaque_depth_view: wgpu::TextureView,
    depth_tex: wgpu::Texture,
    depth_view: wgpu::TextureView,
    resolved_depth_tex: wgpu::Texture,
    resolved_depth_view: wgpu::TextureView,
    vm_depth_view: wgpu::TextureView,
    fire_bloom_width: u32,
    fire_bloom_height: u32,
    fire_bloom_view: wgpu::TextureView,
    depth_copy_bg: wgpu::BindGroup,
    output_tex: wgpu::Texture,
    output_view: wgpu::TextureView,
    staging_buf: wgpu::Buffer,
}

#[derive(Debug, Clone)]
enum ModelRef {
    DefaultCt,
    DefaultT,
    DefaultWeapon(String),
    CachedAgent(AgentCacheKey),
    CachedWeapon(WeaponCacheKey),
}

struct QueuedCosmetic {
    model: ModelRef,
    base_slot: u32,
}

struct BvhRagdollSurface<'a> {
    bvh: &'a WorldCollisionBvh,
}

impl RagdollSurfaceQuery for BvhRagdollSurface<'_> {
    fn sample_ground(&self, x: f32, y: f32, z: f32, _tick: Option<f64>) -> Option<f32> {
        let world = source_to_world([x, y, z]);
        self.bvh.ground_below(world, 20.0, 256.0).map(|h| h.point.y)
    }

    fn resolve_collision(
        &self,
        point: [f32; 3],
        radius: f32,
        _tick: Option<f64>,
    ) -> Option<RagdollContact> {
        let origin = source_to_world(point);
        let dirs = [
            Vec3::NEG_Y,
            Vec3::X,
            Vec3::NEG_X,
            Vec3::Z,
            Vec3::NEG_Z,
            Vec3::Y,
        ];
        let mut deepest: Option<(f32, Vec3)> = None;
        for dir in dirs {
            if let Some(hit) = self.bvh.raycast(origin, dir, radius) {
                let depth = radius - hit.t;
                if depth > 0.0 && deepest.is_none_or(|(best_d, _)| depth > best_d) {
                    deepest = Some((depth, hit.normal));
                }
            }
        }
        deepest.map(|(depth, n)| RagdollContact {
            // Convert renderer Y-up normal back to Source Z-up (x, -z, y).
            normal: [n.x, -n.z, n.y],
            depth,
        })
    }
}

/// Independent per-viewport rendering session with isolated transient GPU/VFX/post/animation state.
pub struct ViewportSession {
    pub camera: CameraRig,
    pub snapshot: SceneFrameSnapshot,
    pub quality: RenderQuality,
    targets: Option<OffscreenTargets>,
    pub last_aspect: f32,
    pub last_aperture: [f32; 4],
    pub elapsed_sec: f32,
    framed_map: Option<String>,

    // Per-viewport isolated Wave 2 subsystems
    post: PostProcessStack,
    lut_generation: u64,
    anim_manager: PlayerAnimManager,
    ragdoll_manager: RagdollManager,
    charm_inertia: CharmInertiaTracker,
    smoke_system: VolumetricSmokeSystem,
    fire_system: GroundFireSystem,
    combat_fx: CombatFxSystem,
    decals: WorldDecalSystem,
    viewmodel: ViewmodelRenderer,
    pov_overlay: PovOverlayRenderer,
    vfx_sample_count: u32,
    vfx_sprites_gen: u64,
    viewmodel_map_gen: u64,
    probes_map_gen: u64,

    // Per-viewport timeline & action tracking for deterministic scrubbing
    last_round: Option<u32>,
    last_processed_tick: Option<f64>,
    last_pov_angles: Option<(f32, f32)>,
    vm_action: ViewmodelActionState,
    vm_clock: ViewmodelClock,
    /// Last seen `(active item, alive)` per third-person player, used to emit `Deploy`.
    third_person_loadout: HashMap<String, (Option<u16>, bool)>,
    action_timers: HashMap<String, (f64, WeaponActionKind)>,
    flinch_timers: HashMap<String, (f64, FlinchZone)>,
    death_ticks: HashMap<String, f64>,
    /// Tracks which event ticks have already been fed into decals/holes/combat_fx so static frames don't re-emit.
    last_emitted_event_tick: f64,
    /// Tracks the last replayed `round_decal_revision` for deterministic round decal rebuilds on seek.
    last_round_decal_revision: Option<u64>,
    /// Last full round-decal event list received from the frontend, keyed by revision.
    /// The frontend only re-sends the (potentially large) list when the revision changes.
    cached_round_decal_events: Vec<RenderCombatEvent>,
    cached_round_decal_revision: Option<u64>,
}

impl std::fmt::Debug for ViewportSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewportSession")
            .field("mode", &self.camera.mode)
            .field("quality", &self.quality)
            .field("last_aspect", &self.last_aspect)
            .field("framed_map", &self.framed_map)
            .finish_non_exhaustive()
    }
}

impl ViewportSession {
    fn new(
        gpu: &GpuContext,
        pipelines: &PipelineSet,
        output_format: wgpu::TextureFormat,
        sprites: Option<&NativeUtilitySprites>,
        sprites_gen: u64,
        raw_actor_probes: Option<&NativeActorProbes>,
        probes_map_gen: u64,
    ) -> Self {
        let samples = gpu.resolve_sample_count(RenderQuality::default().msaa_samples);
        let post = PostProcessStack::new_with_format(gpu, output_format);
        let mut smoke_system = match sprites {
            Some(s) => VolumetricSmokeSystem::new(gpu, s),
            None => VolumetricSmokeSystem::new_procedural(gpu),
        };
        smoke_system.set_actor_probes(raw_actor_probes);
        let fire_system = match sprites {
            Some(s) => GroundFireSystem::new(gpu, s, samples),
            None => GroundFireSystem::new_procedural(gpu, samples),
        };
        let combat_fx = match sprites {
            Some(s) => CombatFxSystem::new(gpu, s, samples),
            None => CombatFxSystem::new_procedural(gpu, samples),
        };
        let mut decals = match sprites {
            Some(s) => WorldDecalSystem::new(gpu, s, samples),
            None => WorldDecalSystem::new_procedural(gpu, samples),
        };
        decals.set_actor_probes(raw_actor_probes);
        let viewmodel = ViewmodelRenderer::new(gpu, &pipelines.actor_pbr);
        let mut pov_overlay = PovOverlayRenderer::new(gpu, output_format);
        if let Some(s) = sprites {
            pov_overlay.set_scope_sprites(gpu, s);
        }

        Self {
            camera: CameraRig::default(),
            snapshot: SceneFrameSnapshot::default(),
            quality: RenderQuality::default(),
            targets: None,
            last_aspect: 16.0 / 9.0,
            last_aperture: [0.0, 0.0, 1.0, 1.0],
            elapsed_sec: 0.0,
            framed_map: None,
            post,
            lut_generation: 0,
            anim_manager: PlayerAnimManager::new(),
            ragdoll_manager: RagdollManager::new(),
            charm_inertia: CharmInertiaTracker::new(),
            smoke_system,
            fire_system,
            combat_fx,
            decals,
            viewmodel,
            pov_overlay,
            vfx_sample_count: samples,
            vfx_sprites_gen: sprites_gen,
            viewmodel_map_gen: 0,
            probes_map_gen,
            last_round: None,
            last_processed_tick: None,
            last_pov_angles: None,
            vm_action: ViewmodelActionState::default(),
            vm_clock: ViewmodelClock::default(),
            third_person_loadout: HashMap::new(),
            action_timers: HashMap::new(),
            flinch_timers: HashMap::new(),
            death_ticks: HashMap::new(),
            last_emitted_event_tick: f64::NEG_INFINITY,
            last_round_decal_revision: None,
            cached_round_decal_events: Vec::new(),
            cached_round_decal_revision: None,
        }
    }

    fn ensure_vfx_resources(
        &mut self,
        gpu: &GpuContext,
        samples: u32,
        sprites: Option<&NativeUtilitySprites>,
        sprites_gen: u64,
        raw_actor_probes: Option<&NativeActorProbes>,
        map_gen: u64,
    ) {
        let sprites_changed = self.vfx_sprites_gen != sprites_gen;
        let samples_changed = self.vfx_sample_count != samples;
        let probes_changed = self.probes_map_gen != map_gen;
        if sprites_changed {
            self.smoke_system = match sprites {
                Some(s) => VolumetricSmokeSystem::new(gpu, s),
                None => VolumetricSmokeSystem::new_procedural(gpu),
            };
            if let Some(s) = sprites {
                self.pov_overlay.set_scope_sprites(gpu, s);
            }
            self.vfx_sprites_gen = sprites_gen;
        }
        if sprites_changed || samples_changed {
            self.fire_system = match sprites {
                Some(s) => GroundFireSystem::new(gpu, s, samples),
                None => GroundFireSystem::new_procedural(gpu, samples),
            };
            self.combat_fx = match sprites {
                Some(s) => CombatFxSystem::new(gpu, s, samples),
                None => CombatFxSystem::new_procedural(gpu, samples),
            };
            self.decals = match sprites {
                Some(s) => WorldDecalSystem::new(gpu, s, samples),
                None => WorldDecalSystem::new_procedural(gpu, samples),
            };
            self.last_round_decal_revision = None;
            self.vfx_sample_count = samples;
        }
        if sprites_changed || samples_changed || probes_changed {
            self.smoke_system.set_actor_probes(raw_actor_probes);
            self.decals.set_actor_probes(raw_actor_probes);
            self.probes_map_gen = map_gen;
        }
    }

    fn reset_transient_combat_state(&mut self) {
        self.decals.reset_round();
        self.smoke_system.clear_holes();
        self.combat_fx.reset();
        self.charm_inertia.clear();
        self.action_timers.clear();
        self.third_person_loadout.clear();
        self.flinch_timers.clear();
        self.death_ticks.clear();
        self.last_emitted_event_tick = f64::NEG_INFINITY;
        self.last_round_decal_revision = None;
    }
}

/// Wall-clock breakdown of one `render_frame_packet_for` call (diagnostics / benchmarks).
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameTiming {
    /// CPU scene prep before command encoding (camera, culling, animation, uniform uploads).
    pub cpu_prep_ms: f64,
    /// CPU command encoding of every pass plus `queue.submit`.
    pub cpu_encode_ms: f64,
    /// Blocking wait for the GPU to finish the frame and map the readback buffer.
    pub gpu_wait_ms: f64,
    /// Row-stride copy of the mapped readback buffer into the output packet.
    pub readback_copy_ms: f64,
    /// CPU prep split by stage: [camera, map vis/props/lights, actors/anim, smoke/fire/fx/decals, shadows prep, viewmodel prep, uniform uploads].
    pub prep_stage_ms: [f64; 7],
}

/// Core stateful native `wgpu` 3D renderer serving multiple independent [`ViewportSession`]s.
pub struct NativeSceneEngine {
    pub gpu: GpuContext,
    pub pipelines: PipelineSet,
    /// Timing breakdown of the most recent rendered frame.
    pub last_frame_timing: FrameTiming,
    pub map: Option<GpuMapScene>,
    pub map_name: Option<String>,
    map_generation: u64,

    // On-demand CS2 VPK store & cached utility sprites
    asset_store: Option<Arc<Cs2AssetStore>>,
    utility_sprites: Option<Arc<NativeUtilitySprites>>,
    utility_sprites_gen: u64,

    // Unified Animgraph2 + Cosmetics PBR actor state
    /// Shared immutable animation rig. `Arc` so per-frame actor evaluation can hold it while
    /// mutating `self` without deep-cloning the whole kit (clips, skeleton, weapon tables) every frame.
    anim_rig: Option<Arc<AnimRig>>,
    default_ct_agent: Option<GpuCosmeticModel>,
    default_t_agent: Option<GpuCosmeticModel>,
    default_weapons: HashMap<String, GpuCosmeticModel>,
    cosmetics_cache: ActorCosmeticsCache,
    fallback_actor_probes: ActorProbesGpu,
    actor_frame_uniform_buf: wgpu::Buffer,
    actor_bones_buf: wgpu::Buffer,
    actor_bones_cap: usize,
    actor_bones_scratch: Vec<[[f32; 4]; 4]>,
    actor_frame_bg: wgpu::BindGroup,
    actor_shadow_skin_bg: wgpu::BindGroup,
    dummy_depth_view: wgpu::TextureView,
    fallback_cube_view: wgpu::TextureView,
    actor_samp_repeat: wgpu::Sampler,
    actor_samp_clamp: wgpu::Sampler,
    actor_samp_shadow: wgpu::Sampler,

    // Dynamic shadow system (dual-cascade CSM + 2x2 local atlas + smoke shadows + 4 combat lights)
    shadows: ShadowSystem,

    // Lightweight overlay primitives (selection rings, camera diagnostics, tracer beams)
    prim_uniform_buf: wgpu::Buffer,
    prim_bg: wgpu::BindGroup,

    sessions: HashMap<String, ViewportSession>,
    output_format: wgpu::TextureFormat,
}

impl std::fmt::Debug for NativeSceneEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeSceneEngine")
            .field("adapter", &self.gpu.adapter_name)
            .field("backend", &self.gpu.backend)
            .field("map_name", &self.map_name)
            .field("has_actors", &self.has_actor_models())
            .field("has_sprites", &self.utility_sprites.is_some())
            .field("session_count", &self.sessions.len())
            .finish_non_exhaustive()
    }
}

impl NativeSceneEngine {
    /// Creates an offscreen native Vulkan/DX12/Metal engine backed by the disk pipeline cache.
    /// Uses `Rgba8Unorm` because `PostProcessStack` (`fs_composite`) encodes display sRGB directly.
    pub fn new_headless(cache_dir: Option<&Path>) -> Result<Self, GpuError> {
        let gpu = GpuContext::new(cache_dir)?;
        Ok(Self::from_gpu(gpu, wgpu::TextureFormat::Rgba8Unorm))
    }

    /// Creates an engine using an initialized [`GpuContext`] and target RGBA8 format.
    pub fn from_gpu(gpu: GpuContext, output_format: wgpu::TextureFormat) -> Self {
        let pipelines = PipelineSet::new(&gpu);
        let shadows = ShadowSystem::new(
            &gpu,
            &pipelines.map_full.material_bgl,
            &pipelines.actor_pbr.material_bgl,
        );
        let fallback_actor_probes = ActorProbesGpu::empty(&gpu, &pipelines.actor_pbr.probes_bgl);

        let fallbacks = upload_fallback_textures(&gpu.device, &gpu.queue);
        let dummy_depth_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("actor-dummy-depth"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let dummy_depth_view = dummy_depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let actor_samp_repeat = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("actor-samp-repeat"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        let actor_samp_clamp = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("actor-samp-clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let actor_samp_shadow = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("actor-samp-shadow"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });

        let actor_frame_uniform_buf =
            gpu.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("actor-pbr-frame-uniforms"),
                    contents: bytemuck::bytes_of(&ActorPbrFrameUniforms::default()),
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                });

        let initial_bone_cap = 2048usize;
        let actor_bones_buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("actor-skin-bones"),
            size: (initial_bone_cap * std::mem::size_of::<[[f32; 4]; 4]>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let actor_frame_bg = build_actor_frame_bg(
            &gpu.device,
            &pipelines.actor_pbr.frame_bgl,
            &actor_frame_uniform_buf,
            &fallbacks.cube_view,
            &dummy_depth_view,
            &actor_samp_repeat,
            &actor_samp_clamp,
            &actor_samp_shadow,
            &actor_bones_buf,
        );
        let actor_shadow_skin_bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("actor-shadow-skin-bg"),
            layout: shadows.actor_skin_bgl(),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: actor_bones_buf.as_entire_binding(),
            }],
        });

        let prim_uniform_buf = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("prim-uniforms"),
            contents: bytemuck::bytes_of(&PrimitiveFrameUniforms {
                view_proj: Mat4::IDENTITY.to_cols_array_2d(),
                eye_pos: [0.0; 4],
                sun_dir: [0.0, 1.0, 0.0, 0.0],
                sun_color: [1.0; 4],
                sky_color: [0.5, 0.65, 0.9, 1.0],
                ground_color: [0.22, 0.2, 0.18, 1.0],
                clip_plane: [0.0, -1.0, 0.0, 1e9],
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let prim_bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("prim-bg"),
            layout: &pipelines.prim_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: prim_uniform_buf.as_entire_binding(),
            }],
        });

        Self {
            gpu,
            pipelines,
            last_frame_timing: FrameTiming::default(),
            map: None,
            map_name: None,
            map_generation: 0,
            asset_store: None,
            utility_sprites: None,
            utility_sprites_gen: 0,
            anim_rig: None,
            default_ct_agent: None,
            default_t_agent: None,
            default_weapons: HashMap::new(),
            cosmetics_cache: ActorCosmeticsCache::new(COSMETICS_CACHE_CAPACITY),
            fallback_actor_probes,
            actor_frame_uniform_buf,
            actor_bones_buf,
            actor_bones_cap: initial_bone_cap,
            actor_bones_scratch: Vec::with_capacity(initial_bone_cap),
            actor_frame_bg,
            actor_shadow_skin_bg,
            dummy_depth_view,
            fallback_cube_view: fallbacks.cube_view,
            actor_samp_repeat,
            actor_samp_clamp,
            actor_samp_shadow,
            shadows,
            prim_uniform_buf,
            prim_bg,
            sessions: HashMap::new(),
            output_format,
        }
    }

    #[must_use]
    pub fn has_actor_models(&self) -> bool {
        self.anim_rig.is_some()
            && self.default_ct_agent.is_some()
            && self.default_t_agent.is_some()
    }

    /// Projects a Source Z-up position onto the loaded map's BVH floor surface below it.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn ground_below_source(&self, pos: [f32; 3]) -> [f32; 3] {
        let Some(map) = &self.map else {
            return pos;
        };
        let world = source_to_world(pos);
        if let Some(hit) = map.collision_bvh.ground_below(world, 32.0, 128.0) {
            [pos[0], pos[1], hit.point.y]
        } else {
            pos
        }
    }

    /// Attaches a shared read-only [`Cs2AssetStore`] so the engine can lazily load custom agents,
    /// gloves, skinned weapons, 5-slot stickers, StatTrak/NameTag/Charm sub-meshes, and 1024px/2048px
    /// first-person viewmodels directly from local VPK archives on cache miss.
    pub fn set_asset_store(&mut self, store: Arc<Cs2AssetStore>) {
        self.asset_store = Some(store);
    }

    /// Loads CS2 compiled utility sprite sheets, noise volumes, particle profiles, and HUD scope
    /// textures into the engine, upgrading all active and future viewport sessions.
    pub fn load_utility_sprites(&mut self, sprites: Arc<NativeUtilitySprites>) {
        self.utility_sprites = Some(sprites);
        self.utility_sprites_gen = self.utility_sprites_gen.wrapping_add(1).max(1);
    }

    /// Uploads an in-memory CS2 [`NativeActorPack`] (CT/T default agents + 3D weapons + Animgraph2 kit).
    pub fn load_actor_pack(&mut self, pack: &NativeActorPack) -> f64 {
        let start = Instant::now();
        self.anim_rig = AnimRig::from_kit(pack.kit.clone()).map(Arc::new);
        self.default_ct_agent = Some(GpuCosmeticModel::upload(
            &self.gpu,
            &self.pipelines.actor_pbr,
            &pack.ct_agent,
            false,
        ));
        self.default_t_agent = Some(GpuCosmeticModel::upload(
            &self.gpu,
            &self.pipelines.actor_pbr,
            &pack.t_agent,
            false,
        ));
        self.default_weapons.clear();
        for (name, wpn) in &pack.weapons {
            let uploaded =
                GpuCosmeticModel::upload(&self.gpu, &self.pipelines.actor_pbr, wpn, true);
            self.default_weapons
                .insert(name.to_ascii_lowercase(), uploaded);
        }
        let upload_ms = start.elapsed().as_secs_f64() * 1000.0;
        tracing::info!(
            weapons = self.default_weapons.len(),
            has_anim_rig = self.anim_rig.is_some(),
            upload_ms = format!("{upload_ms:.1}"),
            "uploaded CS2 PBR actor pack & Animgraph2 rig"
        );
        upload_ms
    }

    fn rebind_all_actor_ibl(&mut self) {
        if let Some(m) = self.default_ct_agent.as_mut() {
            m.rebind_ibl(&self.gpu.device, &self.pipelines.actor_pbr);
        }
        if let Some(m) = self.default_t_agent.as_mut() {
            m.rebind_ibl(&self.gpu.device, &self.pipelines.actor_pbr);
        }
        for wpn in self.default_weapons.values_mut() {
            wpn.rebind_ibl(&self.gpu.device, &self.pipelines.actor_pbr);
        }
        self.cosmetics_cache
            .rebind_all_ibl(&self.gpu.device, &self.pipelines.actor_pbr);
    }

    /// Uploads an in-memory [`NativeMapScene`] directly onto the GPU and frames active viewports.
    pub fn load_map_scene(&mut self, map_name: String, scene: &NativeMapScene) -> f64 {
        self.map_generation = self.map_generation.wrapping_add(1).max(1);
        let gpu_map = GpuMapScene::upload(&self.gpu, &self.pipelines, scene, self.map_generation);
        let upload_ms = gpu_map.upload_ms;
        let bounds = (gpu_map.world_min, gpu_map.world_max);

        // Activate map split-sum BRDF LUT + local parallax IBL probes on all actor PBR materials (P1-7).
        self.pipelines.actor_pbr.set_map_ibl(
            &self.gpu,
            scene.lighting.local_ibl.as_ref(),
            scene.lighting.environment_brdf.as_ref(),
            gpu_map.sky_max_lod,
        );
        self.rebind_all_actor_ibl();

        // Rebind actor frame bind group with the new map's sky cubemap.
        self.actor_frame_bg = build_actor_frame_bg(
            &self.gpu.device,
            &self.pipelines.actor_pbr.frame_bgl,
            &self.actor_frame_uniform_buf,
            &gpu_map.sky_cube_view,
            &self.dummy_depth_view,
            &self.actor_samp_repeat,
            &self.actor_samp_clamp,
            &self.actor_samp_shadow,
            &self.actor_bones_buf,
        );
        self.shadows.invalidate_static_cache();

        for session in self.sessions.values_mut() {
            session.post.invalidate_exposure_history();
            session.reset_transient_combat_state();
            session
                .decals
                .set_actor_probes(gpu_map.raw_actor_probes.as_ref());
            session
                .smoke_system
                .set_actor_probes(gpu_map.raw_actor_probes.as_ref());
            session.probes_map_gen = self.map_generation;
            if session.framed_map.as_deref() != Some(map_name.as_str()) {
                session.camera.frame_bounds(bounds.0, bounds.1);
                session.framed_map = Some(map_name.clone());
            }
        }
        self.map = Some(gpu_map);
        self.map_name = Some(map_name);
        upload_ms
    }

    pub fn unload_map(&mut self) {
        self.map = None;
        self.map_name = None;
        self.shadows.invalidate_static_cache();
        self.pipelines.actor_pbr.clear_map_ibl(&self.gpu);
        self.rebind_all_actor_ibl();
        self.actor_frame_bg = build_actor_frame_bg(
            &self.gpu.device,
            &self.pipelines.actor_pbr.frame_bgl,
            &self.actor_frame_uniform_buf,
            &self.fallback_cube_view,
            &self.dummy_depth_view,
            &self.actor_samp_repeat,
            &self.actor_samp_clamp,
            &self.actor_samp_shadow,
            &self.actor_bones_buf,
        );
        for session in self.sessions.values_mut() {
            session.framed_map = None;
            session.post.invalidate_exposure_history();
            session.reset_transient_combat_state();
            session.decals.set_actor_probes(None);
            session.smoke_system.set_actor_probes(None);
            session.probes_map_gen = 0;
        }
    }

    /// Ensures a viewport session exists for `viewport_id`, framing the currently loaded map if any.
    pub fn ensure_viewport(&mut self, viewport_id: &str) -> &mut ViewportSession {
        if !self.sessions.contains_key(viewport_id) {
            let raw_probes = self.map.as_ref().and_then(|m| m.raw_actor_probes.as_ref());
            let probes_gen = if self.map.is_some() {
                self.map_generation
            } else {
                0
            };
            let mut session = ViewportSession::new(
                &self.gpu,
                &self.pipelines,
                self.output_format,
                self.utility_sprites.as_deref(),
                self.utility_sprites_gen,
                raw_probes,
                probes_gen,
            );
            if let Some(map) = &self.map {
                session.camera.frame_bounds(map.world_min, map.world_max);
                session.framed_map.clone_from(&self.map_name);
            }
            self.sessions.insert(viewport_id.to_owned(), session);
        }
        self.sessions.get_mut(viewport_id).expect("session inserted")
    }

    pub fn create_viewport(&mut self, viewport_id: &str) {
        let _ = self.ensure_viewport(viewport_id);
    }

    pub fn destroy_viewport(&mut self, viewport_id: &str) {
        self.sessions.remove(viewport_id);
    }

    #[must_use]
    pub fn session(&self, viewport_id: &str) -> Option<&ViewportSession> {
        self.sessions.get(viewport_id)
    }

    /// Diagnostics: GPU-adapted auto-exposure of an existing viewport (`None` if absent).
    #[must_use]
    pub fn read_adapted_exposure(&self, viewport_id: &str) -> Option<f32> {
        self.sessions.get(viewport_id).map(|s| s.post.read_adapted_exposure(&self.gpu))
    }

    pub fn session_mut(&mut self, viewport_id: &str) -> &mut ViewportSession {
        self.ensure_viewport(viewport_id)
    }

    #[must_use]
    pub fn viewport_count(&self) -> usize {
        self.sessions.len()
    }

    pub fn set_snapshot_for(&mut self, viewport_id: &str, snap: SceneFrameSnapshot) {
        let session = self.ensure_viewport(viewport_id);
        apply_camera_for_snapshot(&mut session.camera, &snap);
        ingest_round_decal_events(
            &mut session.cached_round_decal_events,
            &mut session.cached_round_decal_revision,
            &snap,
        );
        session.snapshot = snap;
    }

    pub fn set_snapshot(&mut self, snap: SceneFrameSnapshot) {
        self.set_snapshot_for(DEFAULT_VIEWPORT_ID, snap);
    }

    pub fn set_quality_for(&mut self, viewport_id: &str, quality: RenderQuality) {
        let session = self.ensure_viewport(viewport_id);
        session.quality = quality;
    }

    pub fn reset_camera_for(&mut self, viewport_id: &str) {
        let bounds = self.map.as_ref().map(|m| (m.world_min, m.world_max));
        let session = self.ensure_viewport(viewport_id);
        reset_camera_for_snapshot(&mut session.camera, &session.snapshot, bounds);
    }

    pub fn pick_player_for(&self, viewport_id: &str, u: f32, v: f32) -> Option<String> {
        let session = self.sessions.get(viewport_id)?;
        let [ax0, ay0, ax1, ay1] = session.last_aperture;
        if u < ax0 || u > ax1 || v < ay0 || v > ay1 {
            return None;
        }
        let local_u = (u - ax0) / (ax1 - ax0).max(1e-4);
        let local_v = (v - ay0) / (ay1 - ay0).max(1e-4);
        let (origin, dir) = session
            .camera
            .ray_from_uv(local_u, local_v, session.last_aspect);
        pick_player(&session.snapshot, origin, dir)
    }

    fn resolve_model_ref(&self, r: &ModelRef) -> Option<&GpuCosmeticModel> {
        resolve_model_ref_parts(
            self.default_ct_agent.as_ref(),
            self.default_t_agent.as_ref(),
            &self.default_weapons,
            &self.cosmetics_cache,
            r,
        )
    }

    fn lookup_default_weapon(&self, raw: &str) -> Option<&GpuCosmeticModel> {
        let lower = raw.to_ascii_lowercase();
        if let Some(m) = self.default_weapons.get(&lower) {
            return Some(m);
        }
        let prefixed = if lower.starts_with("weapon_") {
            lower
        } else {
            format!("weapon_{lower}")
        };
        self.default_weapons.get(&prefixed)
    }

    /// Resolves (lazily loading from VPK if custom cosmetics are present) the agent model for `player`.
    fn resolve_player_agent(
        &mut self,
        player: &RenderPlayerState,
        first_person: bool,
    ) -> Option<ModelRef> {
        let is_ct = player.team.eq_ignore_ascii_case("ct");
        let has_custom = first_person
            || player.character_def.is_some()
            || player.mesh_group_mask.is_some()
            || player.glove.is_some();

        if has_custom && let Some(store) = self.asset_store.clone() {
            let char_def = player
                .character_def
                .and_then(|v| u16::try_from(v).ok())
                .filter(|&v| v > 0 && v < 65535)
                .unwrap_or(if is_ct {
                    DEFAULT_CT_AGENT_DEF
                } else {
                    DEFAULT_T_AGENT_DEF
                });
            let glove = player.glove.as_ref().and_then(|g| {
                u16::try_from(g.item_def).ok().map(|item| {
                    let (paint_kit, seed, wear) = g.resolved_paint();
                    (item, paint_kit, seed, wear)
                })
            });
            let key = AgentCacheKey::new(char_def, player.mesh_group_mask, glove, first_person);
            if self
                .cosmetics_cache
                .get_or_load_agent(&self.gpu, &self.pipelines.actor_pbr, &store, key)
                .is_ok()
            {
                return Some(ModelRef::CachedAgent(key));
            }
        }

        if first_person {
            return None;
        }
        if is_ct {
            self.default_ct_agent.as_ref().map(|_| ModelRef::DefaultCt)
        } else {
            self.default_t_agent.as_ref().map(|_| ModelRef::DefaultT)
        }
    }

    /// Resolves (lazily loading from VPK when painted/stickered/FP) the weapon model.
    #[allow(clippy::too_many_arguments)]
    fn resolve_weapon_model(
        &mut self,
        weapon_name: Option<&str>,
        item_def: Option<u32>,
        paint: Option<&crate::scene::RenderPaintState>,
        stickers: &[RenderStickerState],
        stattrak: Option<u32>,
        nametag: Option<&str>,
        charm: Option<&crate::scene::RenderCharmState>,
        first_person: bool,
    ) -> Option<ModelRef> {
        let resolved_item = item_def
            .and_then(|v| u16::try_from(v).ok())
            .filter(|&v| v > 0)
            .or_else(|| weapon_name.and_then(weapon_name_to_item_def));

        let has_cosmetics = first_person
            || paint.is_some()
            || !stickers.is_empty()
            || stattrak.is_some()
            || nametag.is_some()
            || charm.is_some();

        if has_cosmetics
            && let Some(item) = resolved_item
            && let Some(store) = self.asset_store.clone()
        {
            let paint_arg = paint.map(|p| (p.kit, p.seed, p.wear));
            let sticker_arr = pack_stickers(stickers);
            let charm_arg = charm.map(|c| (c.id, c.anchor));
            let key = WeaponCacheKey::new(
                item,
                paint_arg,
                sticker_arr,
                stattrak.is_some(),
                nametag.is_some(),
                charm_arg,
                first_person,
            );
            if let Ok(model) = self.cosmetics_cache.get_or_load_weapon(
                &self.gpu,
                &self.pipelines.actor_pbr,
                &store,
                key,
            ) {
                if let Some(kills) = stattrak {
                    model.update_stattrak(&self.gpu.queue, kills);
                }
                return Some(ModelRef::CachedWeapon(key));
            }
        }

        if let Some(name) = weapon_name
            && self.lookup_default_weapon(name).is_some()
        {
            return Some(ModelRef::DefaultWeapon(name.to_ascii_lowercase()));
        }
        None
    }

    /// Renders a single offscreen frame for `viewport_id` through the full Source 2 Vulkan pipeline
    /// and returns `[width_u32_le, height_u32_le, ...tightly_packed_rgba8]`.
    pub fn render_frame_packet_for(
        &mut self,
        viewport_id: &str,
        css_width: u32,
        css_height: u32,
        dt_sec: f32,
    ) -> Vec<u8> {
        let t_frame_start = std::time::Instant::now();
        let mut stage_marks = [t_frame_start; 8];
        let _ = self.ensure_viewport(viewport_id);

        // ── 1. Step camera, compute render/output dimensions, aperture & mode ──
        let output_w = css_width.clamp(2, 2560);
        let output_h = css_height.clamp(2, 1440);

        let (
            render_w,
            render_h,
            samples,
            aperture,
            cam,
            clip_plane,
            quality,
            elapsed_sec,
            is_pov,
            camera_mode,
        ) = {
            let session = self.sessions.get_mut(viewport_id).expect("session exists");
            session.elapsed_sec += dt_sec;
            let _ = session.camera.step_damping(dt_sec);

            let scale = session.quality.resolution_scale.clamp(0.5, 1.5);
            let render_w = ((output_w as f32 * scale).round() as u32).clamp(2, 2560);
            let render_h = ((output_h as f32 * scale).round() as u32).clamp(2, 1440);
            let samples = self.gpu.resolve_sample_count(session.quality.msaa_samples);

            let aperture = compute_aperture_rect(
                session.camera.mode,
                render_w,
                render_h,
                session.snapshot.camera_aspect_ratio,
            );
            session.last_aspect = aperture.scene_aspect;
            session.last_aperture = aperture.uv;

            let cam = session.camera.matrices(aperture.scene_aspect);
            let clip_plane = cutaway_clip_plane(&session.snapshot, session.camera.mode);
            let is_pov = is_pov_mode(session.camera.mode, &session.snapshot);
            (
                render_w,
                render_h,
                samples,
                aperture,
                cam,
                clip_plane,
                session.quality,
                session.elapsed_sec,
                is_pov,
                session.camera.mode,
            )
        };

        // Ensure pipeline variants for `samples` and `1` (for viewmodel / depth resolve) are ready.
        self.pipelines.ensure_variant(&self.gpu, samples);
        self.pipelines.ensure_variant(&self.gpu, 1);

        // Sync per-viewport offscreen targets, VFX sprite resources, 3D LUT, and viewmodel sky cube.
        {
            let map_gen = self.map_generation;
            let lut_ref = self
                .map
                .as_ref()
                .and_then(|m| m.color_correction.as_ref());
            let sky_cube_ref = self.map.as_ref().map(|m| &m.sky_cube_view);
            let raw_probes_ref = self.map.as_ref().and_then(|m| m.raw_actor_probes.as_ref());
            let probes_gen = if self.map.is_some() { map_gen } else { 0 };
            let sprites_ref = self.utility_sprites.as_deref();
            let sprites_gen = self.utility_sprites_gen;

            let session = self.sessions.get_mut(viewport_id).expect("session exists");
            session.ensure_vfx_resources(
                &self.gpu,
                samples,
                sprites_ref,
                sprites_gen,
                raw_probes_ref,
                probes_gen,
            );
            if session.lut_generation != map_gen {
                session.post.upload_lut(&self.gpu, lut_ref);
                session.lut_generation = map_gen;
            }
            if session.viewmodel_map_gen != map_gen {
                session.viewmodel.set_sky_cube(
                    &self.gpu.device,
                    &self.pipelines.actor_pbr,
                    sky_cube_ref,
                );
                session.viewmodel_map_gen = map_gen;
            }

            let needs_alloc = session.targets.as_ref().is_none_or(|t| {
                t.render_width != render_w
                    || t.render_height != render_h
                    || t.output_width != output_w
                    || t.output_height != output_h
                    || t.sample_count != samples
            });
            if needs_alloc {
                session.targets = Some(create_offscreen_targets(
                    &self.gpu.device,
                    &self.pipelines,
                    self.output_format,
                    render_w,
                    render_h,
                    output_w,
                    output_h,
                    samples,
                ));
            }
        }

        // Clone snapshot out (lightweight per-frame struct) so we can freely borrow engine & session.
        let snapshot = self
            .sessions
            .get(viewport_id)
            .expect("session exists")
            .snapshot
            .clone();

        stage_marks[1] = std::time::Instant::now();

        // ── 2. Update Map Dynamic Props, Local Lights & VXVS PVS + Frustum Visibility ──
        let mut world_vis_ranges: Vec<BatchVisibilityResult> = Vec::new();
        if let Some(map) = &mut self.map {
            map.apply_dynamic_props(&self.gpu.queue, &snapshot.dynamic_props);
            map.lighting
                .update_local_lights(&self.gpu.queue, cam.eye, cam.view_proj);
            let culled = map
                .visibility
                .cull(cam.view_proj, cam.eye, Some(clip_plane));
            world_vis_ranges = culled.to_vec();
            for batch in &mut map.world_batches {
                if let Some(res) = world_vis_ranges.get(batch.batch_index) {
                    batch
                        .material
                        .update_fade_opacity(&self.gpu.queue, res.fade_opacity);
                }
            }
        }

        stage_marks[2] = std::time::Instant::now();

        // ── 3. Timeline Sync, Animgraph2, Ragdolls, Cosmetics, and MDAT Extraction ──
        let tick = snapshot.tick;
        let tick_rate = snapshot.tick_rate.max(1.0);
        let round_num = snapshot.round_number;
        let pov_player_id = active_pov_player(camera_mode, &snapshot).map(|p| p.id.clone());

        let mut queued_draws: Vec<QueuedCosmetic> = Vec::new();
        let mut dynamic_casters: Vec<ShadowCasterBounds> = Vec::new();
        let mut player_muzzle_transforms: HashMap<String, Mat4> = HashMap::new();
        let mut emitted_mag_drops: Vec<MagDropEvent> = Vec::new();
        self.actor_bones_scratch.clear();

        // Sync timeline and detect round change or backward seek for deterministic resets.
        let (is_new_events_window, round_changed, seeked_back) = {
            let session = self.sessions.get_mut(viewport_id).expect("session exists");
            let round_changed = round_num.is_some()
                && session.last_round.is_some()
                && round_num != session.last_round;
            let seeked_back = session
                .last_processed_tick
                .is_some_and(|prev| tick < prev - 1e-3);
            if round_changed || seeked_back {
                session.reset_transient_combat_state();
            }
            session.last_round = round_num;
            session.last_processed_tick = Some(tick);
            session.anim_manager.sync_timeline(tick, round_num);
            session.ragdoll_manager.sync_timeline(tick, round_num);
            session.charm_inertia.sync_timeline(tick, round_num);

            // Feed per-player motion history into charm swing inertia tracker (P1-3).
            for player in &snapshot.players {
                let weapon_item = player.weapon_item_def.or_else(|| {
                    player
                        .weapon
                        .as_deref()
                        .and_then(weapon_name_to_item_def)
                        .map(u32::from)
                });
                session.charm_inertia.record_sample(
                    &player.id,
                    CharmMotionSample {
                        tick,
                        alive: player.alive,
                        position: player.position,
                        yaw: player.yaw,
                        pitch: player.pitch,
                        weapon_item,
                    },
                    tick_rate,
                );
            }

            // Track recent weapon fire / hurt / kill event timers for Animgraph2 layering & charm recoil.
            for ev in &snapshot.events {
                match ev {
                    RenderCombatEvent::Fire {
                        tick: ev_tick,
                        player_id,
                        weapon,
                        weapon_item_def,
                        ..
                    } if *ev_tick <= tick => {
                        let ev_item = (*weapon_item_def)
                            .and_then(|v| u16::try_from(v).ok())
                            .or_else(|| weapon.as_deref().and_then(weapon_name_to_item_def));
                        // Events are replayed every frame: only a newer trigger may replace the
                        // current timer, otherwise an old shot would clobber a later deploy/reload.
                        if session
                            .action_timers
                            .get(player_id)
                            .is_none_or(|(t, _)| *t <= *ev_tick)
                        {
                            session
                                .action_timers
                                .insert(player_id.clone(), (*ev_tick, third_person_fire_action(ev_item)));
                        }
                        if let Some(shooter) = snapshot.players.iter().find(|p| p.id == *player_id) {
                            let w_item = (*weapon_item_def).or_else(|| {
                                weapon
                                    .as_deref()
                                    .or(shooter.weapon.as_deref())
                                    .and_then(weapon_name_to_item_def)
                                    .map(u32::from)
                            });
                            session.charm_inertia.record_fire(
                                player_id,
                                CharmFireSample {
                                    tick: *ev_tick,
                                    weapon_item: w_item,
                                    yaw: shooter.yaw,
                                },
                                tick_rate,
                            );
                        }
                    }
                    RenderCombatEvent::Hurt {
                        tick: ev_tick,
                        victim_id,
                        hitgroup,
                        headshot,
                        ..
                    } if *ev_tick <= tick => {
                        let zone = if *headshot || *hitgroup == 1 {
                            FlinchZone::Head
                        } else if *hitgroup == 3 {
                            FlinchZone::Stomach
                        } else {
                            FlinchZone::Chest
                        };
                        session.flinch_timers.insert(victim_id.clone(), (*ev_tick, zone));
                    }
                    RenderCombatEvent::Kill {
                        tick: ev_tick,
                        victim_id,
                        ..
                    } if *ev_tick <= tick => {
                        session.death_ticks.entry(victim_id.clone()).or_insert(*ev_tick);
                    }
                    _ => {}
                }
            }
            (
                tick > session.last_emitted_event_tick,
                round_changed,
                seeked_back,
            )
        };

        // Pre-index Kill events for ragdoll launch impulses.
        let mut kill_events_by_victim: HashMap<&str, &RenderCombatEvent> = HashMap::new();
        for ev in &snapshot.events {
            if let RenderCombatEvent::Kill { victim_id, .. } = ev {
                kill_events_by_victim.insert(victim_id.as_str(), ev);
            }
        }

        // Evaluate all players (living + ragdoll corpses) when AnimRig is loaded.
        if snapshot.show_players && self.anim_rig.is_some() {
            let rig_clone = Arc::clone(self.anim_rig.as_ref().expect("rig present"));
            let world_skel = rig_clone.world_skeleton();

            for player in &snapshot.players {
                let is_local_pov = pov_player_id.as_deref() == Some(player.id.as_str());

                // Resolve agent model first (lazy VPK load on cache miss).
                let agent_ref = if is_local_pov {
                    None
                } else {
                    self.resolve_player_agent(player, false)
                };

                // Manage ragdoll corpse baking / removal (P1-4 death impulse parity & P1-5 death-grip tick).
                let (corpse_clone, death_age_sec, death_tick_opt) = {
                    let bvh_surface = self
                        .map
                        .as_ref()
                        .map(|m| BvhRagdollSurface { bvh: &m.collision_bvh });
                    let session = self.sessions.get_mut(viewport_id).expect("session exists");
                    if player.alive {
                        session.ragdoll_manager.remove_player(&player.id);
                        session.death_ticks.remove(&player.id);
                        (None, 0.0_f32, None)
                    } else {
                        let death_tick = *session.death_ticks.entry(player.id.clone()).or_insert(tick);
                        let death_age = ((tick - death_tick) / tick_rate).max(0.0) as f32;
                        let corpse = if let Some(rag_rig) = &rig_clone.ragdoll_rig {
                            let yaw_fallback = |yaw_deg: f32| -> [f32; 3] {
                                let rad = yaw_deg.to_radians();
                                [-60.0 * rad.cos(), -60.0 * rad.sin(), 0.0]
                            };
                            let (impulse, native_impact, hit_zone, death_yaw, vel) =
                                if let Some(RenderCombatEvent::Kill {
                                    attacker_id,
                                    headshot,
                                    hitgroup,
                                    victim_position,
                                    attacker_position,
                                    ragdoll_velocity,
                                    ragdoll_force,
                                    force_is_direction,
                                    death_yaw,
                                    ..
                                }) = kill_events_by_victim.get(player.id.as_str())
                                {
                                    let is_head = *headshot || *hitgroup == Some(1);
                                    let zone = if is_head {
                                        RagdollHitZone::Head
                                    } else if *hitgroup == Some(3) {
                                        RagdollHitZone::Stomach
                                    } else {
                                        RagdollHitZone::Chest
                                    };
                                    let strength = if is_head { 115.0 } else { 82.0 };
                                    let resolved_yaw = death_yaw.unwrap_or(player.yaw);
                                    let (imp, is_native) = if let Some(force) = ragdoll_force {
                                        if *force_is_direction {
                                            let flen =
                                                (force[0] * force[0] + force[1] * force[1] + force[2] * force[2])
                                                    .sqrt();
                                            let dir = if flen > 1e-6 {
                                                [force[0] / flen, force[1] / flen, force[2] / flen]
                                            } else {
                                                *force
                                            };
                                            (ragdoll_impact(dir, true, strength), false)
                                        } else {
                                            (ragdoll_impact(*force, false, strength), true)
                                        }
                                    } else {
                                        let vp = victim_position.unwrap_or(player.position);
                                        let ap_opt = attacker_position.or_else(|| {
                                            attacker_id.as_deref().and_then(|aid| {
                                                snapshot
                                                    .players
                                                    .iter()
                                                    .find(|p| p.id == aid)
                                                    .map(|p| p.position)
                                            })
                                        });
                                        if let Some(ap) = ap_opt {
                                            let dx = vp[0] - ap[0];
                                            let dy = vp[1] - ap[1];
                                            let xy_len = dx.hypot(dy);
                                            if xy_len > 1e-4 {
                                                (
                                                    [
                                                        (dx / xy_len) * strength,
                                                        (dy / xy_len) * strength,
                                                        if is_head { 12.0 } else { 0.0 },
                                                    ],
                                                    false,
                                                )
                                            } else {
                                                (yaw_fallback(resolved_yaw), false)
                                            }
                                        } else {
                                            (yaw_fallback(resolved_yaw), false)
                                        }
                                    };
                                    (
                                        imp,
                                        is_native,
                                        zone,
                                        resolved_yaw,
                                        ragdoll_velocity.unwrap_or(player.velocity),
                                    )
                                } else {
                                    (
                                        yaw_fallback(player.yaw),
                                        false,
                                        RagdollHitZone::Chest,
                                        player.yaw,
                                        player.velocity,
                                    )
                                };
                            let ground_z = bvh_surface
                                .as_ref()
                                .and_then(|s| {
                                    s.sample_ground(
                                        player.position[0],
                                        player.position[1],
                                        player.position[2],
                                        Some(death_tick),
                                    )
                                })
                                .unwrap_or(player.position[2]);
                            let surface_dyn: Option<&dyn RagdollSurfaceQuery> =
                                bvh_surface.as_ref().map(|s| s as &dyn RagdollSurfaceQuery);
                            Some(
                                session
                                    .ragdoll_manager
                                    .ensure_corpse(
                                        &player.id,
                                        rag_rig,
                                        world_skel,
                                        &world_skel.bind,
                                        player.position,
                                        death_yaw,
                                        death_tick,
                                        tick_rate,
                                        vel,
                                        impulse,
                                        native_impact,
                                        hit_zone,
                                        None,
                                        ground_z,
                                        surface_dyn,
                                    )
                                    .clone(),
                            )
                        } else {
                            None
                        };
                        (corpse, death_age, Some(death_tick))
                    }
                };

                // Resolve active weapon action & flinch for Animgraph2.
                let (weapon_action, flinch) = {
                    let session = self.sessions.get_mut(viewport_id).expect("session exists");
                    // Upper-body draw: weapon switch or respawn (seen on a previous frame) plays `draw`.
                    let item_now = player
                        .weapon_item_def
                        .and_then(|v| u16::try_from(v).ok())
                        .or_else(|| player.weapon.as_deref().and_then(weapon_name_to_item_def));
                    if let Some((prev_item, prev_alive)) = session
                        .third_person_loadout
                        .insert(player.id.clone(), (item_now, player.alive))
                    {
                        let respawned = player.alive && !prev_alive;
                        let switched = player.alive && item_now.is_some() && prev_item != item_now;
                        if respawned || switched {
                            session
                                .action_timers
                                .insert(player.id.clone(), (tick, WeaponActionKind::Deploy));
                        }
                    }
                    let w_act = if player.reloading {
                        // Reload edge: restart the clock unless a reload timer is already running
                        // (an older fire/deploy timer must not become the reload start tick).
                        let start_t = if let Some((t, WeaponActionKind::Reload)) = session.action_timers.get(&player.id) {
                            *t
                        } else {
                            session
                                .action_timers
                                .insert(player.id.clone(), (tick, WeaponActionKind::Reload));
                            tick
                        };
                        Some(WeaponActionSample {
                            kind: WeaponActionKind::Reload,
                            age: ((tick - start_t) / tick_rate).max(0.0) as f32,
                            remaining: f32::INFINITY,
                            hold: false,
                        })
                    } else {
                        if matches!(session.action_timers.get(&player.id), Some((_, WeaponActionKind::Reload))) {
                            // Reload finished/cancelled: the next reload edge must start a fresh clock.
                            session.action_timers.remove(&player.id);
                        }
                        let timed = session.action_timers.get(&player.id).and_then(|(ev_tick, kind)| {
                            let age = ((tick - *ev_tick) / tick_rate).max(0.0) as f32;
                            (age < third_person_action_window_sec(kind)).then(|| WeaponActionSample {
                                kind: kind.clone(),
                                age,
                                remaining: f32::INFINITY,
                                hold: false,
                            })
                        });
                        timed.or_else(|| {
                            player.firing.then_some(WeaponActionSample {
                                kind: WeaponActionKind::Fire,
                                age: 0.02,
                                remaining: f32::INFINITY,
                                hold: false,
                            })
                        })
                    };
                    let fl = session.flinch_timers.get(&player.id).and_then(|(ev_t, zone)| {
                        let age = ((tick - *ev_t) / tick_rate).max(0.0) as f32;
                        (age < 0.45).then_some(FlinchSample { zone: *zone, age })
                    });
                    (w_act, fl)
                };

                let vel_opt = (player.velocity[0].abs()
                    + player.velocity[1].abs()
                    + player.velocity[2].abs()
                    > 0.01)
                    .then_some(player.velocity);

                let pose = {
                    let session = self.sessions.get_mut(viewport_id).expect("session exists");
                    session.anim_manager.update_player(
                        &rig_clone,
                        &PlayerAnimInput {
                            player_id: &player.id,
                            tick,
                            tick_rate,
                            round_id: round_num,
                            alive: player.alive,
                            position: player.position,
                            velocity: vel_opt,
                            yaw: player.yaw,
                            pitch: player.pitch,
                            duck: player.duck,
                            on_ground: player.on_ground,
                            on_ladder: player.on_ladder,
                            planting: player.planting,
                            defusing: player.defusing,
                            flashed: player.flash_alpha > 0.25 || player.flash_remaining > 0.25,
                            weapon_item: player.weapon_item_def.and_then(|v| u16::try_from(v).ok()),
                            weapon_name: player.weapon.as_deref(),
                            weapon_action,
                            flinch,
                            corpse: corpse_clone.as_ref(),
                            death_age_sec,
                        },
                    )
                };

                // Forward `WPN_DROP_MAG` clip events into `CombatFxSystem`.
                for ev in &pose.emitted_events {
                    if ev.event.name.eq_ignore_ascii_case("wpn_drop_mag") {
                        let hand_pos = rig_clone
                            .weapon_hand_l
                            .and_then(|i| pose.world_bones.get(i))
                            .map_or(source_to_world(player.position) + Vec3::Y * 44.0, |m| {
                                (pose.player_world * *m).w_axis.truncate()
                            });
                        emitted_mag_drops.push(MagDropEvent {
                            position_world: hand_pos,
                            velocity_world: Vec3::new(0.0, -25.0, 0.0),
                            weapon: player.weapon.clone().unwrap_or_default(),
                            seed: hash_u32(&(&player.id, tick.to_bits())),
                        });
                    }
                }

                if is_local_pov {
                    continue;
                }

                // Queue third-person agent skinning & eyeball update.
                let mut agent_model_world: Option<Vec<Mat4>> = None;
                let mut agent_bone_names: Option<Vec<String>> = None;
                if let Some(a_ref) = agent_ref {
                    let (parents, binds, invs, bone_names) = {
                        let m = self.resolve_model_ref(&a_ref).expect("agent model exists");
                        (
                            m.bone_parents.clone(),
                            m.bone_bind.clone(),
                            m.inverse_binds.clone(),
                            m.bone_names.clone(),
                        )
                    };
                    let skel_map: Vec<Option<usize>> = bone_names
                        .iter()
                        .map(|n| rig_clone.bone_index.get(&n.to_ascii_lowercase()).copied())
                        .collect();
                    let (mw, palette) = rig_clone.build_agent_skin_palette(
                        &pose, &parents, &binds, &skel_map, &invs,
                    );

                    // Update raytraced eyeballs on the GPU model if applicable.
                    match &a_ref {
                        ModelRef::DefaultCt => {
                            if let Some(m) = self.default_ct_agent.as_mut() {
                                m.update_eye_transforms(&self.gpu.queue, &mw, pose.player_world);
                            }
                        }
                        ModelRef::DefaultT => {
                            if let Some(m) = self.default_t_agent.as_mut() {
                                m.update_eye_transforms(&self.gpu.queue, &mw, pose.player_world);
                            }
                        }
                        ModelRef::CachedAgent(key) => {
                            if let Some(m) = self.cosmetics_cache.get_agent_mut(*key) {
                                m.update_eye_transforms(&self.gpu.queue, &mw, pose.player_world);
                            }
                        }
                        _ => {}
                    }

                    let base_slot = self.actor_bones_scratch.len() as u32;
                    self.actor_bones_scratch.extend_from_slice(&palette);
                    queued_draws.push(QueuedCosmetic {
                        model: a_ref,
                        base_slot,
                    });
                    dynamic_casters.push(ShadowCasterBounds {
                        center: source_to_world(player.position) + Vec3::Y * 36.0,
                        radius: 40.0,
                    });
                    agent_model_world = Some(mw);
                    agent_bone_names = Some(bone_names);
                }

                // 40 ms death-grip retention (P1-5): keep dead player's active weapon mounted in hand
                // while `tick < death_grip_release_tick(death_tick, tick_rate)` before handing off to dropped weapon.
                let retain_death_grip = !player.alive
                    && death_tick_opt
                        .is_some_and(|dt| tick < death_grip_release_tick(dt, tick_rate));
                if !player.alive && !retain_death_grip {
                    continue;
                }

                // Queue active held weapon + Dual Berettas + secondary weapon rig + MDAT muzzle extraction.
                let charm_accel = self
                    .sessions
                    .get(viewport_id)
                    .map_or(Vec3::ZERO, |s| s.charm_inertia.accumulated_impulse(&player.id));
                if let Some(w_ref) = self.resolve_weapon_model(
                    player.weapon.as_deref(),
                    player.weapon_item_def,
                    player.weapon_paint.as_ref(),
                    &player.weapon_stickers,
                    player.weapon_stattrak,
                    player.weapon_nametag.as_deref(),
                    player.weapon_charm.as_ref(),
                    false,
                ) && let Some(wpn) = self.resolve_model_ref(&w_ref)
                {
                    let hand_r_m = rig_clone
                        .weapon_hand_r
                        .and_then(|idx| pose.world_bones.get(idx).copied())
                        .unwrap_or(Mat4::IDENTITY);
                    let weapon_world = pose.player_world * hand_r_m * wpn.attach_inv_bind;

                    let (wpn_world_bones, wpn_palette) =
                        if let Some(split) = &wpn.dual_grip
                            && let Some(hand_l_m) = rig_clone
                                .weapon_hand_l
                                .and_then(|idx| pose.world_bones.get(idx).copied())
                        {
                            let left_m = pose.player_world * hand_l_m * wpn.attach_inv_bind;
                            let pal: Vec<[[f32; 4]; 4]> = split
                                .bone_sides
                                .iter()
                                .map(|&side| {
                                    if side < 0 {
                                        left_m.to_cols_array_2d()
                                    } else {
                                        weapon_world.to_cols_array_2d()
                                    }
                                })
                                .collect();
                            (vec![Mat4::IDENTITY; wpn.bone_names.len().max(1)], pal)
                        } else {
                            evaluate_cosmetic_weapon_skin(
                                &rig_clone,
                                wpn,
                                &pose.weapon_tracks,
                                weapon_world,
                                charm_accel,
                            )
                        };

                    if let Some(muzzle_m) =
                        wpn.world_attachment_matrix("muzzle_flash", &wpn_world_bones, weapon_world)
                    {
                        player_muzzle_transforms.insert(player.id.clone(), muzzle_m);
                    } else {
                        // Fallback muzzle slightly forward of hand_r if model lacks MDAT attachment.
                        let fwd = source_angles_to_forward(player.yaw, player.pitch);
                        let fallback_pos = source_to_world(player.position)
                            + Vec3::Y * (56.0 - 14.0 * player.duck)
                            + fwd * 26.0;
                        player_muzzle_transforms
                            .insert(player.id.clone(), Mat4::from_translation(fallback_pos));
                    }

                    let base_slot = self.actor_bones_scratch.len() as u32;
                    self.actor_bones_scratch.extend_from_slice(&wpn_palette);
                    queued_draws.push(QueuedCosmetic {
                        model: w_ref,
                        base_slot,
                    });
                }

                if !player.alive {
                    continue;
                }

                // Queue secondary holstered / back / C4 weapon mounts.
                let active_item_def = player
                    .weapon_item_def
                    .and_then(|v| u16::try_from(v).ok())
                    .or_else(|| player.weapon.as_deref().and_then(weapon_name_to_item_def));
                let mut mounted_primary = false;
                let mut mounted_pistol = false;
                let mut mounted_c4 = false;
                let mut grenade_slot_idx = 0usize;

                for inv in &player.inventory {
                    if inv.active || Some(inv.item_def as u16) == active_item_def {
                        continue;
                    }
                    let slot = match inv.item_def {
                        7 | 8 | 9 | 10 | 11 | 13 | 14 | 16 | 17 | 19 | 23..=29 | 33..=35 | 38..=40
                        | 60 if !mounted_primary => {
                            mounted_primary = true;
                            Some(SecondaryMountSlot::Primary)
                        }
                        1..=4 | 30 | 32 | 36 | 61 | 63 | 64 if !mounted_pistol => {
                            mounted_pistol = true;
                            Some(SecondaryMountSlot::Pistol)
                        }
                        49 if !mounted_c4 => {
                            mounted_c4 = true;
                            Some(SecondaryMountSlot::Bomb)
                        }
                        43..=48 if grenade_slot_idx < 3 => {
                            let s = [
                                SecondaryMountSlot::GrenadeLeft,
                                SecondaryMountSlot::GrenadeCenter,
                                SecondaryMountSlot::GrenadeRight,
                            ][grenade_slot_idx];
                            grenade_slot_idx += 1;
                            Some(s)
                        }
                        _ => None,
                    };
                    if let Some(mount_slot) = slot
                        && let Some(sec_ref) = self.resolve_weapon_model(
                            inv.name.as_deref(),
                            Some(inv.item_def),
                            inv.paint.as_ref(),
                            &inv.stickers,
                            inv.stattrak,
                            inv.nametag.as_deref(),
                            inv.charm.as_ref(),
                            false,
                        )
                        && let Some(sec_wpn) = self.resolve_model_ref(&sec_ref)
                    {
                        let mount_mat = rig_clone.secondary_mount_world_matrix(
                            &pose,
                            mount_slot,
                            agent_model_world.as_deref(),
                            agent_bone_names.as_deref(),
                            sec_wpn.attach_inv_bind,
                        );
                        let bone_count = sec_wpn.bone_names.len().max(1);
                        let base_slot = self.actor_bones_scratch.len() as u32;
                        for _ in 0..bone_count {
                            self.actor_bones_scratch.push(mount_mat.to_cols_array_2d());
                        }
                        queued_draws.push(QueuedCosmetic {
                            model: sec_ref,
                            base_slot,
                        });
                    }
                }

                // Mount C4 on back if `player.has_c4` and not currently held or already mounted from inventory.
                if player.has_c4
                    && !mounted_c4
                    && active_item_def != Some(49)
                    && let Some(c4_ref) = self.resolve_weapon_model(
                        Some("weapon_c4"),
                        Some(49),
                        None,
                        &[],
                        None,
                        None,
                        None,
                        false,
                    )
                    && let Some(c4_model) = self.resolve_model_ref(&c4_ref)
                {
                    let mount_mat = rig_clone.secondary_mount_world_matrix(
                        &pose,
                        SecondaryMountSlot::Bomb,
                        agent_model_world.as_deref(),
                        agent_bone_names.as_deref(),
                        c4_model.attach_inv_bind,
                    );
                    let bone_count = c4_model.bone_names.len().max(1);
                    let base_slot = self.actor_bones_scratch.len() as u32;
                    for _ in 0..bone_count {
                        self.actor_bones_scratch.push(mount_mat.to_cols_array_2d());
                    }
                    queued_draws.push(QueuedCosmetic {
                        model: c4_ref,
                        base_slot,
                    });
                }
            }
        }

        // Queue dropped ground weapons.
        for dropped in &snapshot.dropped_weapons {
            if let Some(w_ref) = self.resolve_weapon_model(
                dropped.weapon.as_deref(),
                dropped.item_def,
                dropped.paint.as_ref(),
                &[],
                None,
                None,
                None,
                false,
            ) && let Some(wpn) = self.resolve_model_ref(&w_ref)
            {
                let mat = dropped_weapon_world_matrix(
                    dropped.position,
                    dropped.angles,
                    wpn.attach_inv_bind,
                );
                let bone_count = wpn.bone_names.len().max(1);
                let base_slot = self.actor_bones_scratch.len() as u32;
                for _ in 0..bone_count {
                    self.actor_bones_scratch.push(mat.to_cols_array_2d());
                }
                queued_draws.push(QueuedCosmetic {
                    model: w_ref,
                    base_slot,
                });
            }
        }

        // Queue planted / dropped 3D C4 bomb model.
        if snapshot.show_bomb
            && let Some(bomb) = &snapshot.bomb
            && bomb.phase != "carried"
            && let Some(c4_ref) = self.resolve_weapon_model(
                Some("weapon_c4"),
                Some(49),
                None,
                &[],
                None,
                None,
                None,
                false,
            )
            && let Some(c4_model) = self.resolve_model_ref(&c4_ref)
        {
            let mat = dropped_weapon_world_matrix(
                [bomb.position[0], bomb.position[1], bomb.position[2] + 2.0],
                [0.0, 0.0, 0.0],
                c4_model.attach_inv_bind,
            );
            let bone_count = c4_model.bone_names.len().max(1);
            let base_slot = self.actor_bones_scratch.len() as u32;
            for _ in 0..bone_count {
                self.actor_bones_scratch.push(mat.to_cols_array_2d());
            }
            queued_draws.push(QueuedCosmetic {
                model: c4_ref,
                base_slot,
            });
        }

        // Upload actor bone palette storage buffer (growing & rebinding if needed).
        if !self.actor_bones_scratch.is_empty() {
            if self.actor_bones_scratch.len() > self.actor_bones_cap {
                let new_cap = self.actor_bones_scratch.len().next_power_of_two();
                self.actor_bones_buf = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("actor-skin-bones"),
                    size: (new_cap * std::mem::size_of::<[[f32; 4]; 4]>()) as u64,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let sky_view = self
                    .map
                    .as_ref()
                    .map_or(&self.fallback_cube_view, |m| &m.sky_cube_view);
                self.actor_frame_bg = build_actor_frame_bg(
                    &self.gpu.device,
                    &self.pipelines.actor_pbr.frame_bgl,
                    &self.actor_frame_uniform_buf,
                    sky_view,
                    &self.dummy_depth_view,
                    &self.actor_samp_repeat,
                    &self.actor_samp_clamp,
                    &self.actor_samp_shadow,
                    &self.actor_bones_buf,
                );
                self.actor_shadow_skin_bg =
                    self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("actor-shadow-skin-bg"),
                        layout: self.shadows.actor_skin_bgl(),
                        entries: &[wgpu::BindGroupEntry {
                            binding: 0,
                            resource: self.actor_bones_buf.as_entire_binding(),
                        }],
                    });
                self.actor_bones_cap = new_cap;
            }
            self.gpu.queue.write_buffer(
                &self.actor_bones_buf,
                0,
                bytemuck::cast_slice(&self.actor_bones_scratch),
            );
        }

        stage_marks[3] = std::time::Instant::now();

        // ── 4. Step Volumetric Smoke, Ground Fire, Combat FX & World Decals ──
        let decal_time_sec = if tick > 0.0 {
            (tick / tick_rate) as f32
        } else {
            elapsed_sec
        };
        let (smoke_shadow_spheres, smoke_voxel_data, combined_point_lights) = {
            let bvh = self.map.as_ref().map(|m| &m.collision_bvh);
            let session = self.sessions.get_mut(viewport_id).expect("session exists");

            session.decals.set_decal_time(decal_time_sec);
            session.smoke_system.step_holes(dt_sec);

            let mut smoke_inputs: Vec<SmokeCloudInput> = Vec::new();
            let mut fire_inputs: Vec<GroundFireInput> = Vec::new();
            let mut flying_grenades: Vec<FlyingGrenadeState> = Vec::new();
            let mut combat_input = CombatFrameInput {
                round_index: round_num.unwrap_or(0),
                tick,
                tick_rate,
                mag_drops: emitted_mag_drops,
                ..CombatFrameInput::default()
            };

            if snapshot.show_utilities {
                for (u_idx, util) in snapshot.utilities.iter().enumerate() {
                    let uid = util
                        .id
                        .as_deref()
                        .map_or(u_idx as u64 + 1, hash_u64);
                    let kind_lower = util.kind.to_ascii_lowercase();
                    if util.flying {
                        let vel_world = util
                            .velocity
                            .map_or(Vec3::ZERO, |v| Vec3::new(v[0], v[2], -v[1]));
                        flying_grenades.push(FlyingGrenadeState {
                            id: uid,
                            kind: GrenadeKind::from_name(&kind_lower),
                            position_world: source_to_world(util.position),
                            velocity_world: vel_world,
                            team_ct: util
                                .team
                                .as_deref()
                                .is_some_and(|t| t.eq_ignore_ascii_case("ct")),
                            age_sec: util.age_sec,
                        });
                        continue;
                    }
                    if kind_lower.contains("smoke") {
                        let team = match util.team.as_deref() {
                            Some(t) if t.eq_ignore_ascii_case("ct") => SmokeTeam::Ct,
                            Some(t) if t.eq_ignore_ascii_case("t") => SmokeTeam::T,
                            _ => SmokeTeam::Neutral,
                        };
                        let curr_voxels = util
                            .smoke_field
                            .as_deref()
                            .filter(|b| !b.is_empty())
                            .map(decode_smoke_field_cells);
                        let prev_voxels = util
                            .prev_smoke_field
                            .as_deref()
                            .filter(|b| !b.is_empty())
                            .map(decode_smoke_field_cells);
                        let age = if util.age_sec > 0.0 { util.age_sec } else { 3.5 };
                        smoke_inputs.push(SmokeCloudInput {
                            id: uid,
                            origin_source: util.position,
                            radius: util.radius.max(120.0),
                            age_sec: age,
                            duration_sec: util.duration_sec.unwrap_or(18.0),
                            opacity: util.alpha.clamp(0.0, 1.0),
                            team,
                            custom_dye: util.smoke_color,
                            prev_voxels,
                            curr_voxels,
                            field_mix: util.smoke_field_mix.clamp(0.0, 1.0),
                        });
                    } else if kind_lower.contains("molotov") || kind_lower.contains("inc") {
                        let age = if util.age_sec > 0.0 { util.age_sec } else { 1.5 };
                        let dur = util.duration_sec.unwrap_or(7.0);
                        fire_inputs.push(GroundFireInput {
                            id: uid,
                            kind: FireKind::from_name(&kind_lower),
                            origin_source: util.position,
                            flames_source: util.fire_cells.clone(),
                            radius: util.radius.max(95.0),
                            age_sec: age,
                            duration_sec: dur,
                            alpha: util.alpha.clamp(0.0, 1.0),
                        });
                        if let Some(b) = bvh {
                            let burn_birth = (decal_time_sec - age).max(0.0);
                            let burn_ext = Some(burn_birth + dur);
                            if util.fire_cells.is_empty() {
                                session.decals.add_molotov_burn_cell(
                                    b,
                                    source_to_world(util.position),
                                    burn_birth,
                                    burn_ext,
                                    hash_u32(&(uid, 0u32)),
                                );
                            } else {
                                for (ci, &cell) in util.fire_cells.iter().enumerate() {
                                    session.decals.add_molotov_burn_cell(
                                        b,
                                        source_to_world(cell),
                                        burn_birth,
                                        burn_ext,
                                        hash_u32(&(uid, ci as u32)),
                                    );
                                }
                            }
                        }
                    }
                }
            }

            // Planted C4 LED / detonation state.
            if snapshot.show_bomb
                && let Some(bomb) = &snapshot.bomb
                && (bomb.phase == "planted" || bomb.phase == "exploded" || bomb.phase == "defused")
            {
                let planted_age = bomb
                    .planted_at_tick
                    .map_or(elapsed_sec.rem_euclid(40.0), |pt| {
                        ((tick - pt) / tick_rate).max(0.0) as f32
                    });
                let timer_sec = match (bomb.planted_at_tick, bomb.explode_at_tick) {
                    (Some(pt), Some(et)) if et > pt => ((et - pt) / tick_rate) as f32,
                    _ => 40.0,
                };
                combat_input.planted_c4 = Some(PlantedC4State {
                    position_world: source_to_world(bomb.position),
                    planted_age_sec: planted_age,
                    timer_sec,
                    detonated_age_sec: (bomb.phase == "exploded").then_some(0.15),
                    defused: bomb.phase == "defused",
                });
            }

            // P0-12 + P1-11: Deterministic round decal rebuild on round change, backward seek,
            // or advancing `round_decal_revision`.
            let has_round_decal_stream =
                !snapshot.round_decal_events.is_empty() || snapshot.round_decal_revision.is_some();
            if !snapshot.round_decal_events.is_empty()
                && (snapshot.round_decal_revision != session.cached_round_decal_revision
                    || session.cached_round_decal_events.is_empty())
            {
                session
                    .cached_round_decal_events
                    .clone_from(&snapshot.round_decal_events);
                session.cached_round_decal_revision = snapshot.round_decal_revision;
            }
            if has_round_decal_stream {
                let use_cached_events = snapshot.round_decal_events.is_empty()
                    && snapshot.round_decal_revision.is_some()
                    && snapshot.round_decal_revision == session.cached_round_decal_revision;
                let needs_rebuild = round_changed
                    || seeked_back
                    || snapshot.round_decal_revision != session.last_round_decal_revision;
                if needs_rebuild {
                    if let Some(b) = bvh {
                        session.decals.begin_round_rebuild();
                        let round_events = if use_cached_events {
                            &session.cached_round_decal_events
                        } else {
                            &snapshot.round_decal_events
                        };
                        replay_decal_events(
                            &mut session.decals,
                            b,
                            round_events,
                            &snapshot,
                            tick,
                            tick_rate,
                            decal_time_sec,
                        );
                        session.decals.end_round_rebuild();
                    }
                    session.last_round_decal_revision = snapshot.round_decal_revision;
                }
            }

            // Emit new combat events (shots, impacts, hurts, kills, grenades, breakables, bomb).
            if is_new_events_window {
                let kill_dedup = build_kill_dedup_set(&snapshot.events, tick);
                let mut max_ev_tick = session.last_emitted_event_tick;
                for (e_idx, ev) in snapshot.events.iter().enumerate() {
                    let seed = hash_u32(&(tick.to_bits(), e_idx as u32));
                    match ev {
                        RenderCombatEvent::Fire {
                            tick: ev_tick,
                            player_id,
                            weapon,
                            silenced,
                            ..
                        } if *ev_tick > session.last_emitted_event_tick && *ev_tick <= tick => {
                            max_ev_tick = max_ev_tick.max(*ev_tick);
                            let ev_age_sec = ((tick - *ev_tick) / tick_rate).max(0.0);
                            if ev_age_sec <= 0.35
                                && let Some(p) = snapshot.players.iter().find(|p| p.id == *player_id)
                            {
                                let m = player_muzzle_transforms.get(player_id).copied().unwrap_or_else(|| {
                                    let fwd = source_angles_to_forward(p.yaw, p.pitch);
                                    Mat4::from_translation(
                                        source_to_world(p.position)
                                            + Vec3::Y * (56.0 - 14.0 * p.duck)
                                            + fwd * 26.0,
                                    )
                                });
                                let fwd = source_angles_to_forward(p.yaw, p.pitch);
                                let right = fwd.cross(Vec3::Y).normalize_or_zero();
                                let up = right.cross(fwd).normalize_or_zero();
                                let wname = weapon
                                    .as_deref()
                                    .or(p.weapon.as_deref())
                                    .unwrap_or("weapon_ak47");
                                let lower = wname.to_ascii_lowercase();
                                let is_suppressed = *silenced || lower.contains("silencer") || lower.contains("mp5sd");
                                let is_sniper = lower.contains("awp") || lower.contains("ssg08") || lower.contains("scar20") || lower.contains("g3sg1");
                                let is_bolt = lower.contains("awp") || lower.contains("ssg08");
                                let is_pistol = lower.contains("glock") || lower.contains("usp") || lower.contains("hkp2000") || lower.contains("deagle") || lower.contains("p250") || lower.contains("fiveseven") || lower.contains("tec9") || lower.contains("elite") || lower.contains("cz75a");
                                combat_input.fire_events.push(FireEvent {
                                    weapon: wname.to_owned(),
                                    muzzle_pos_world: m.w_axis.truncate(),
                                    muzzle_forward: fwd,
                                    muzzle_right: right,
                                    muzzle_up: up,
                                    suppressed: is_suppressed,
                                    is_sniper,
                                    is_pistol,
                                    is_bolt_action: is_bolt,
                                    seed,
                                });
                            }
                        }
                        RenderCombatEvent::Impact {
                            tick: ev_tick,
                            start,
                            end,
                        } if *ev_tick > session.last_emitted_event_tick && *ev_tick <= tick => {
                            max_ev_tick = max_ev_tick.max(*ev_tick);
                            let s_w = source_to_world(*start);
                            let e_w = source_to_world(*end);
                            session.smoke_system.add_bullet_tunnel(s_w, e_w, 12.0, 0.42);
                            let (hit_pos, hit_n, hit_mat) = bvh
                                .and_then(|b| b.segment_cast(s_w, e_w + (e_w - s_w).normalize_or_zero() * 8.0))
                                .map_or((e_w, Vec3::Y, SurfaceMaterialKind::Concrete), |h| {
                                    (h.point, h.normal, h.material)
                                });
                            if !has_round_decal_stream && let Some(b) = bvh {
                                let decal_seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                                session.decals.add_bullet_impact(b, s_w, e_w, None, decal_seed);
                            }
                            let ev_age_sec = ((tick - *ev_tick) / tick_rate).max(0.0);
                            if ev_age_sec <= 0.35 {
                                combat_input.impact_events.push(ImpactEvent {
                                    start_world: s_w,
                                    end_world: hit_pos,
                                    normal_world: hit_n,
                                    material: hit_mat,
                                    seed,
                                });
                            }
                        }
                        RenderCombatEvent::Hurt {
                            tick: ev_tick,
                            victim_id,
                            attacker_id,
                            damage,
                            hitgroup,
                            headshot,
                            armor_damage,
                        } if *ev_tick > session.last_emitted_event_tick && *ev_tick <= tick => {
                            max_ev_tick = max_ev_tick.max(*ev_tick);
                            if let Some((v_pos, shot_dir)) = resolve_blood_impact_and_dir(
                                &snapshot,
                                &snapshot.events,
                                *ev_tick,
                                tick,
                                victim_id,
                                attacker_id.as_deref(),
                                None,
                                None,
                                Some(*hitgroup),
                                *headshot,
                            ) {
                                // P0-3: never stamp duplicate blood for a Hurt matching a Kill at the same tick.
                                let dedup_key = (
                                    ev_tick.round() as i64,
                                    victim_id.clone(),
                                    attacker_id.clone().unwrap_or_default(),
                                );
                                if !has_round_decal_stream
                                    && !kill_dedup.contains(&dedup_key)
                                    && let Some(b) = bvh
                                {
                                    let birth_sec = event_birth_sec(*ev_tick, tick, tick_rate, decal_time_sec);
                                    let decal_seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                                    session.decals.add_blood_splatter_at_time(
                                        b,
                                        v_pos,
                                        shot_dir,
                                        *damage,
                                        *headshot,
                                        false,
                                        birth_sec,
                                        decal_seed,
                                    );
                                }
                                let ev_age_sec = ((tick - *ev_tick) / tick_rate).max(0.0);
                                if ev_age_sec <= 0.35 {
                                    combat_input.hurt_events.push(HurtEvent {
                                        victim_pos_world: v_pos,
                                        shot_dir_world: shot_dir,
                                        damage: *damage,
                                        headshot: *headshot,
                                        helmet_dink: *headshot && *armor_damage > 0.0,
                                        seed,
                                    });
                                }
                            }
                        }
                        RenderCombatEvent::Kill {
                            tick: ev_tick,
                            victim_id,
                            attacker_id,
                            headshot,
                            hitgroup,
                            victim_position,
                            attacker_position,
                            ..
                        } if *ev_tick > session.last_emitted_event_tick && *ev_tick <= tick => {
                            max_ev_tick = max_ev_tick.max(*ev_tick);
                            if let Some((v_pos, shot_dir)) = resolve_blood_impact_and_dir(
                                &snapshot,
                                &snapshot.events,
                                *ev_tick,
                                tick,
                                victim_id,
                                attacker_id.as_deref(),
                                *victim_position,
                                *attacker_position,
                                *hitgroup,
                                *headshot,
                            ) {
                                if !has_round_decal_stream && let Some(b) = bvh {
                                    let birth_sec = event_birth_sec(*ev_tick, tick, tick_rate, decal_time_sec);
                                    let decal_seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                                    session.decals.add_blood_splatter_at_time(
                                        b,
                                        v_pos,
                                        shot_dir,
                                        100.0,
                                        *headshot,
                                        true,
                                        birth_sec,
                                        decal_seed,
                                    );
                                }
                                let ev_age_sec = ((tick - *ev_tick) / tick_rate).max(0.0);
                                if ev_age_sec <= 0.35 {
                                    combat_input.kill_events.push(KillEvent {
                                        victim_pos_world: v_pos,
                                        shot_dir_world: shot_dir,
                                        headshot: *headshot,
                                        seed,
                                    });
                                }
                            }
                        }
                        RenderCombatEvent::GrenadeDetonate {
                            tick: ev_tick,
                            grenade,
                            position,
                            team,
                        } if *ev_tick > session.last_emitted_event_tick && *ev_tick <= tick => {
                            max_ev_tick = max_ev_tick.max(*ev_tick);
                            let pos_w = source_to_world(*position);
                            let kind = GrenadeKind::from_name(grenade);
                            let decal_seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                            if kind == GrenadeKind::HeGrenade {
                                session
                                    .smoke_system
                                    .add_he_blast_hole_with_bvh(pos_w, 128.0, 0.85, bvh);
                                if !has_round_decal_stream && let Some(b) = bvh {
                                    session.decals.add_he_scorch(b, pos_w, 64.0, decal_seed);
                                }
                            } else if !has_round_decal_stream
                                && matches!(kind, GrenadeKind::Molotov | GrenadeKind::Incendiary)
                                && let Some(b) = bvh
                            {
                                let birth_sec = event_birth_sec(*ev_tick, tick, tick_rate, decal_time_sec);
                                session.decals.add_molotov_burn_cell(
                                    b,
                                    pos_w,
                                    birth_sec,
                                    Some(birth_sec + 7.0),
                                    decal_seed,
                                );
                            }
                            let ev_age_sec = ((tick - *ev_tick) / tick_rate).max(0.0);
                            if ev_age_sec <= 1.5 {
                                combat_input.grenade_detonates.push(GrenadeDetonateEvent {
                                    kind,
                                    position_world: pos_w,
                                    team_ct: team
                                        .as_deref()
                                        .is_some_and(|t| t.eq_ignore_ascii_case("ct")),
                                    seed,
                                });
                            }
                        }
                        RenderCombatEvent::Breakable {
                            tick: ev_tick,
                            entity_index,
                            position,
                            half_extents,
                        } if *ev_tick > session.last_emitted_event_tick && *ev_tick <= tick => {
                            max_ev_tick = max_ev_tick.max(*ev_tick);
                            let he = half_extents.map_or(Vec3::splat(20.0), |h| {
                                Vec3::new(h[0].abs(), h[2].abs(), h[1].abs())
                            });
                            combat_input.breakables.push(BreakableEvent {
                                prop_id: *entity_index,
                                position_world: source_to_world(*position),
                                half_extents: he,
                                material: SurfaceMaterialKind::Glass,
                                seed,
                            });
                        }
                        RenderCombatEvent::Bomb {
                            tick: ev_tick,
                            event,
                            position,
                        } if *ev_tick > session.last_emitted_event_tick && *ev_tick <= tick => {
                            max_ev_tick = max_ev_tick.max(*ev_tick);
                            let bkind = match event.as_str() {
                                "exploded" => BombEventKind::Exploded,
                                "defused" => BombEventKind::Defused,
                                _ => BombEventKind::Planted,
                            };
                            let pos_w = source_to_world(*position);
                            if !has_round_decal_stream
                                && bkind == BombEventKind::Exploded
                                && let Some(b) = bvh
                            {
                                let decal_seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                                session.decals.add_he_scorch(b, pos_w, 96.0, decal_seed);
                            }
                            combat_input.bomb_events.push(BombEvent {
                                kind: bkind,
                                position_world: pos_w,
                                seed,
                            });
                        }
                        _ => {}
                    }
                }
                if max_ev_tick > session.last_emitted_event_tick {
                    session.last_emitted_event_tick = max_ev_tick;
                }
            }

            combat_input.flying_grenades = flying_grenades;

            // Update volumetric smoke clouds, ground fire (attenuated by smoke), and combat FX.
            session
                .smoke_system
                .update_clouds(&self.gpu.queue, &smoke_inputs);
            let bloom_smoke_slots = session.smoke_system.smoke_slots_for_fire_bloom();
            session
                .fire_system
                .update(&fire_inputs, bvh, Some(&session.smoke_system), elapsed_sec);
            session.fire_system.set_bloom_smoke_slots(&bloom_smoke_slots);
            session.combat_fx.step(&combat_input, bvh);

            // Extract real 32³ smoke voxel snapshots & cavities for 16-caster smoke sun shadows (P1-2).
            let voxel_snapshots = session.smoke_system.voxel_grid_snapshot();
            let owned_voxel_casters: Vec<OwnedSmokeVoxelCaster> = voxel_snapshots
                .iter()
                .filter_map(|snap| {
                    let (id, origin_source) = smoke_inputs
                        .get(snap.slot as usize)
                        .map_or_else(
                            || {
                                (
                                    u64::from(snap.slot) + 1,
                                    [snap.origin_world.x, -snap.origin_world.z, snap.origin_world.y],
                                )
                            },
                            |inp| (inp.id, inp.origin_source),
                        );
                    let expanded_runs = encode_dense_voxels_to_runs(&snap.density_grid);
                    let mut core_runs = encode_dense_voxels_to_runs(&snap.core_grid);
                    if core_runs.is_empty() {
                        core_runs.clone_from(&expanded_runs);
                    }
                    if core_runs.is_empty() {
                        return None;
                    }
                    let revision = hash_u64(&(id, &snap.core_grid, &snap.density_grid));
                    Some(OwnedSmokeVoxelCaster {
                        id,
                        origin_source,
                        opacity: snap.opacity,
                        core_runs,
                        expanded_runs,
                        revision,
                    })
                })
                .collect();
            let blast_holes = session.smoke_system.blast_holes().to_vec();
            let bullet_tunnels = session.smoke_system.bullet_tunnels().to_vec();

            let smoke_spheres: Vec<ShadowSmokeSphere> = session
                .smoke_system
                .active_shadow_spheres()
                .into_iter()
                .map(|s| ShadowSmokeSphere {
                    center: s.center_world,
                    radius: s.radius,
                    opacity: s.opacity,
                })
                .collect();

            let mut pts: Vec<ShadowPointLight> = Vec::new();
            for l in session.fire_system.dynamic_point_lights() {
                pts.push(ShadowPointLight {
                    position: l.center_world,
                    radius: l.radius,
                    color: Vec3::from_array(l.color),
                    intensity: l.intensity,
                });
            }
            for l in session.combat_fx.dynamic_point_lights() {
                pts.push(ShadowPointLight {
                    position: l.center_world,
                    radius: l.radius,
                    color: Vec3::from_array(l.color),
                    intensity: l.intensity,
                });
            }
            (
                smoke_spheres,
                (owned_voxel_casters, blast_holes, bullet_tunnels),
                pts,
            )
        };

        stage_marks[4] = std::time::Instant::now();

        // ── 5. Prepare Dynamic Shadows (Dual-Cascade CSM + 2x2 Local Atlas + Smoke + 4 Point Lights) ──
        let (sun_dir, sun_color, sky_color, ground_color, tonemap, exposure_params, bloom, has_sky_cube, backdrop_intensity, backdrop_yaw_rad) =
            if let Some(map) = &self.map {
                (
                    map.sun_dir,
                    map.sun_color,
                    map.sky_color,
                    map.ground_color,
                    map.tonemap,
                    map.exposure_params,
                    map.bloom,
                    map.has_sky_cube,
                    map.backdrop_intensity,
                    map.backdrop_yaw_rad,
                )
            } else {
                (
                    Vec3::new(0.4, 0.8, 0.4).normalize(),
                    Vec3::new(1.0, 0.96, 0.88),
                    Vec3::new(0.35, 0.45, 0.65),
                    Vec3::new(0.14, 0.14, 0.16),
                    NativeTonemap {
                        p: 1.0,
                        q: 0.22,
                        r: 1.0,
                        s: 0.30,
                        u: 0.06,
                        scale: 2.8,
                        white: 11.2,
                        gain: 1.08,
                    },
                    NativeExposure {
                        enabled: false,
                        min: 0.25,
                        max: 4.0,
                        speed_up: 3.0,
                        speed_down: 1.5,
                        bias_scale: 1.0,
                        compensation: 1.0,
                        metering: None,
                    },
                    None,
                    false,
                    [1.0; 3],
                    0.0,
                )
            };

        {
            let (owned_voxel_casters, blast_holes, bullet_tunnels) = &smoke_voxel_data;
            let voxel_casters: Vec<ShadowSmokeVoxelCaster<'_>> = owned_voxel_casters
                .iter()
                .map(|c| ShadowSmokeVoxelCaster {
                    id: c.id,
                    origin_source: c.origin_source,
                    opacity: c.opacity,
                    core_runs: &c.core_runs,
                    expanded_runs: &c.expanded_runs,
                    revision: c.revision,
                })
                .collect();
            let active_voxel_shadows = self.shadows.update_smoke_voxel_casters(
                &self.gpu.queue,
                sun_dir,
                Some(&cam),
                &voxel_casters,
                blast_holes,
                bullet_tunnels,
            );

            let (sun_shadow, local_lights, map_gen) = self.map.as_ref().map_or(
                (None, &[][..], 0u64),
                |m| (m.sun_shadow, m.baked_local_lights.as_slice(), m.generation),
            );
            let mut shadow_in = ShadowFrameInput::from_engine_mode(
                quality.shadow_mode,
                &cam,
                sun_dir,
                sun_shadow,
            );
            shadow_in.quality = ShadowQuality::from(quality.shadow_mode);
            shadow_in.enable_local_shadows = quality.shadow_mode == ShadowMode::All;
            shadow_in.clip_plane = clip_plane;
            shadow_in.map_generation = map_gen;
            shadow_in.local_lights = local_lights;
            shadow_in.dynamic_casters = &dynamic_casters;
            shadow_in.point_lights = &combined_point_lights;
            // Zero double occlusion: only pass analytic sphere fallback if voxel smoke shadow atlas is inactive.
            shadow_in.smoke_spheres = if active_voxel_shadows > 0 {
                &[]
            } else {
                &smoke_shadow_spheres
            };
            let _ = self.shadows.prepare_frame(&self.gpu.queue, &shadow_in);
        }

        stage_marks[5] = std::time::Instant::now();

        // ── 6. Prepare POV First-Person Viewmodel (1024px FP arms + 2048px FP weapon) ──
        let mut pov_arms_ref: Option<ModelRef> = None;
        let mut pov_wpn_ref: Option<ModelRef> = None;
        let mut pov_overlay_state = PovOverlayState::default();

        if is_pov && let Some(pov_p) = active_pov_player(camera_mode, &snapshot) {
            let item_def = pov_p
                .weapon_item_def
                .and_then(|v| u16::try_from(v).ok())
                .or_else(|| pov_p.weapon.as_deref().and_then(weapon_name_to_item_def));
            let hide_vm = should_hide_viewmodel_for_zoom(item_def, pov_p.zoom_level);
            let is_rifle_sight = matches!(item_def, Some(ITEM_AUG | ITEM_SG553));
            let ironsight = if is_rifle_sight && pov_p.zoom_level > 0 {
                1.0
            } else {
                0.0
            };

            let horiz_speed = pov_p.velocity[0].hypot(pov_p.velocity[1]);
            let move_norm = (horiz_speed / 250.0).clamp(0.0, 1.0);
            let flash_mode = match snapshot.flash_mode.unwrap_or_default() {
                RenderFlashMode::Observer => PovFlashMode::Observer,
                RenderFlashMode::InEye => PovFlashMode::InEye,
            };
            let flash_remaining = if pov_p.flash_remaining > 0.0 {
                pov_p.flash_remaining
            } else if pov_p.flash_alpha > 0.01 && pov_p.flash_duration > 0.0 {
                let norm = if pov_p.flash_alpha > 1.0 {
                    pov_p.flash_alpha / 255.0
                } else {
                    pov_p.flash_alpha
                };
                pov_p.flash_duration * norm
            } else {
                0.0
            };
            let flash_max_alpha = if pov_p.flash_max_alpha > 0.0 {
                pov_p.flash_max_alpha
            } else if pov_p.flash_alpha > 1.0 {
                pov_p.flash_alpha
            } else {
                pov_p.flash_alpha * 255.0
            };
            pov_overlay_state = PovOverlayState {
                weapon_item: item_def,
                zoom_level: pov_p.zoom_level,
                scope_alpha: if pov_p.zoom_level > 0 { 1.0 } else { 0.0 },
                movement: move_norm,
                flash_remaining,
                flash_max_alpha,
                flash_duration: (pov_p.flash_duration > 0.0).then_some(pov_p.flash_duration),
                flash_onset_tick: pov_p.flash_onset_tick,
                flash_capture_onset_tick: pov_p.flash_capture_onset_tick,
                flash_view_id: Some(pov_p.id.clone()),
                flash_mode,
                ..PovOverlayState::default()
            };

            if !hide_vm && self.anim_rig.is_some() {
                pov_arms_ref = self.resolve_player_agent(pov_p, true);
                pov_wpn_ref = self.resolve_weapon_model(
                    pov_p.weapon.as_deref(),
                    pov_p.weapon_item_def,
                    pov_p.weapon_paint.as_ref(),
                    &pov_p.weapon_stickers,
                    pov_p.weapon_stattrak,
                    pov_p.weapon_nametag.as_deref(),
                    pov_p.weapon_charm.as_ref(),
                    true,
                );

                if let Some(a_ref) = &pov_arms_ref {
                    let arms_model = resolve_model_ref_parts(
                        self.default_ct_agent.as_ref(),
                        self.default_t_agent.as_ref(),
                        &self.default_weapons,
                        &self.cosmetics_cache,
                        a_ref,
                    );
                    let wpn_model = pov_wpn_ref.as_ref().and_then(|r| {
                        resolve_model_ref_parts(
                            self.default_ct_agent.as_ref(),
                            self.default_t_agent.as_ref(),
                            &self.default_weapons,
                            &self.cosmetics_cache,
                            r,
                        )
                    });
                    if let (Some(arms_m), Some(rig)) = (arms_model, self.anim_rig.as_ref()) {
                        let session = self.sessions.get_mut(viewport_id).expect("session exists");
                        let (yaw_vel, pitch_vel) = if let Some((py, pp)) = session.last_pov_angles {
                            let safe_dt = dt_sec.max(0.004);
                            let mut dy = (pov_p.yaw - py + 540.0).rem_euclid(360.0) - 180.0;
                            if dy < -180.0 {
                                dy += 360.0;
                            }
                            (dy / safe_dt, (pov_p.pitch - pp) / safe_dt)
                        } else {
                            (0.0, 0.0)
                        };
                        session.last_pov_angles = Some((pov_p.yaw, pov_p.pitch));

                        let bob_sway = solve_viewmodel_bob_and_sway(
                            horiz_speed,
                            pov_p.velocity[2],
                            !pov_p.on_ground,
                            pov_p.duck,
                            yaw_vel,
                            pitch_vel,
                            elapsed_sec,
                        );
                        let profile = ViewmodelProfile {
                            fov: pov_p
                                .viewmodel_fov
                                .unwrap_or(CLASSIC_VIEWMODEL_PROFILE.fov),
                            ..CLASSIC_VIEWMODEL_PROFILE
                        };
                        let clip_duration = |branch: &str| -> Option<f32> {
                            item_def
                                .and_then(|id| rig.kit.weapon_by_item(id))
                                .and_then(|w| w.viewmodel_actions.get(branch))
                                .and_then(|name| rig.kit.action_clip(name))
                                .map(|t| t.duration)
                        };
                        // Demo-tick clock: (tick - start_tick) / tick_rate, frozen while paused and
                        // rewound on backward seeks; wall clock only while the tick is static/unavailable.
                        let vm_now_sec = session.vm_clock.now_sec(tick, tick_rate, elapsed_sec);
                        let (action_branch, action_age_sec) = session.vm_action.advance(
                            &ViewmodelActionInput {
                                item: item_def,
                                alive: pov_p.alive,
                                firing: pov_p.firing,
                                reloading: pov_p.reloading,
                                pin_pulled: pov_p.pin_pulled,
                                ammo: pov_p.active_weapon_ammo,
                                round: round_num,
                                position: pov_p.position,
                                now_sec: vm_now_sec,
                            },
                            clip_duration,
                        );
                        let camera_to_world = cam.view.inverse();
                        let charm_impulses = session.charm_inertia.impulses_for_player(&pov_p.id);
                        let vm_in = ViewmodelFrameInput {
                            weapon_item: item_def,
                            action_branch,
                            action_age_sec,
                            idle_age_sec: vm_now_sec as f32,
                            camera_to_world,
                            player_source_pos: pov_p.position,
                            view_punch_deg: pov_p.view_punch,
                            bob_sway,
                            profile,
                            left_handed: pov_p.left_handed,
                            ironsight,
                            hide_viewmodel: false,
                            sun_dir_world: sun_dir,
                            sun_color,
                            sky_color,
                            ground_color,
                            has_sky_cube,
                            backdrop_intensity,
                            backdrop_yaw_rad,
                            charm_impulses,
                        };
                        let _ = session.viewmodel.prepare(
                            &self.gpu,
                            &self.pipelines.actor_pbr,
                            &rig.kit,
                            arms_m,
                            wpn_model,
                            aperture.scene_aspect,
                            &vm_in,
                        );
                    }
                }
            }
        }

        stage_marks[6] = std::time::Instant::now();

        // ── 7. Upload Frame Uniforms (Map Full, Water, Skybox, Actors, Primitives, Ropes, Sky FX) ──
        let shadow_mode_all = if quality.shadow_mode == ShadowMode::All {
            1.0
        } else {
            0.0
        };
        let pom_level = quality.pom_level.pom_shader_level();
        let a2c_flag = if samples > 1 { 1.0 } else { 0.0 };

        if let Some(map) = &mut self.map {
            // Foliage wind parity with the pre-rewrite web renderer (`mapSceneObjects.ts`):
            // authored env_wind speed is divided by `foliageWindSpeedDivisor = 100`
            // (default strength 0.5 when no env_wind), and the direction is fed in
            // Source Z-up space because `eval_foliage_wind_offset` works on Source positions.
            let wind_speed = map.wind.as_ref().map_or(DEFAULT_FOLIAGE_WIND_STRENGTH, |w| {
                sample_map_wind(Some(w), elapsed_sec) / FOLIAGE_WIND_SPEED_DIVISOR
            });
            let wind_dir_src: [f32; 3] = map
                .wind
                .as_ref()
                .map_or(DEFAULT_FOLIAGE_WIND_DIRECTION, |w| w.direction);
            let make_full_frame = |has_opaque: f32| FullFrameUniforms {
                view_proj: cam.view_proj.to_cols_array_2d(),
                view: cam.view.to_cols_array_2d(),
                proj: cam.proj.to_cols_array_2d(),
                eye_pos: [cam.eye.x, cam.eye.y, cam.eye.z, elapsed_sec],
                sun_dir: [
                    map.sun_dir.x,
                    map.sun_dir.y,
                    map.sun_dir.z,
                    if map.has_lightmap { 1.0 } else { 0.0 },
                ],
                sun_color: [
                    map.sun_color.x,
                    map.sun_color.y,
                    map.sun_color.z,
                    if map.has_dir_lightmap { 1.0 } else { 0.0 },
                ],
                sky_color: [
                    map.sky_color.x,
                    map.sky_color.y,
                    map.sky_color.z,
                    if map.has_lm_shadows { 1.0 } else { 0.0 },
                ],
                ground_color: [
                    map.ground_color.x,
                    map.ground_color.y,
                    map.ground_color.z,
                    if map.has_sky_cube { 1.0 } else { 0.0 },
                ],
                clip_plane,
                render_params: [pom_level, shadow_mode_all, 0.0, map.sky_max_lod],
                shadow_mask: map.shadow_mask,
                backdrop_intensity: [
                    map.backdrop_intensity[0],
                    map.backdrop_intensity[1],
                    map.backdrop_intensity[2],
                    map.backdrop_yaw_rad,
                ],
                opaque_info: [render_w as f32, render_h as f32, 4.0, 24_000.0],
                opaque_flags: [
                    has_opaque,
                    wind_speed,
                    wind_dir_src[0],
                    wind_dir_src[1],
                ],
                wind_dir_extra: [wind_dir_src[2], a2c_flag, 0.0, 0.0],
            };
            let main_u = make_full_frame(0.0);
            self.gpu
                .queue
                .write_buffer(&map.frame_uniform_buf, 0, bytemuck::bytes_of(&main_u));
            if map.has_water {
                let water_u = make_full_frame(1.0);
                self.gpu.queue.write_buffer(
                    &map.water_frame_uniform_buf,
                    0,
                    bytemuck::bytes_of(&water_u),
                );
            }

            let sky_u = SkyUniforms {
                inv_view_proj: cam.view_proj.inverse().to_cols_array_2d(),
                eye_pos: [cam.eye.x, cam.eye.y, cam.eye.z, 1.0],
                intensity: [
                    map.backdrop_intensity[0],
                    map.backdrop_intensity[1],
                    map.backdrop_intensity[2],
                    map.backdrop_yaw_rad,
                ],
                sky_fallback: [map.sky_color.x, map.sky_color.y, map.sky_color.z, 1.0],
                ground_fallback: [
                    map.ground_color.x,
                    map.ground_color.y,
                    map.ground_color.z,
                    1.0,
                ],
                params: [
                    if map.has_sky_cube { 1.0 } else { 0.0 },
                    map.backdrop_horizon,
                    map.backdrop_gain,
                    map.backdrop_shader_rot_rad,
                ],
            };
            self.gpu
                .queue
                .write_buffer(&map.sky_uniform_buf, 0, bytemuck::bytes_of(&sky_u));

            if let Some((sky_ref, sky_cam)) = map.sky_ref_world {
                let scale = sky_cam.scale.max(1.0);
                let sky_origin = source_to_world(sky_cam.origin);
                let sky_eye = (cam.eye - sky_ref) / scale + sky_origin;
                let sky_view = look_at_rh(sky_eye, sky_eye + cam.forward * 100.0, cam.up);
                let sky_vp = cam.proj * sky_view;
                let sky_frame_u = FullFrameUniforms {
                    view_proj: sky_vp.to_cols_array_2d(),
                    view: sky_view.to_cols_array_2d(),
                    proj: cam.proj.to_cols_array_2d(),
                    eye_pos: [sky_eye.x, sky_eye.y, sky_eye.z, elapsed_sec],
                    sun_dir: [map.sun_dir.x, map.sun_dir.y, map.sun_dir.z, 0.0],
                    sun_color: [map.sun_color.x, map.sun_color.y, map.sun_color.z, 0.0],
                    sky_color: [map.sky_color.x, map.sky_color.y, map.sky_color.z, 0.0],
                    ground_color: [
                        map.ground_color.x,
                        map.ground_color.y,
                        map.ground_color.z,
                        if map.has_sky_cube { 1.0 } else { 0.0 },
                    ],
                    clip_plane: [0.0, -1.0, 0.0, 1e9],
                    render_params: [0.0, shadow_mode_all, 1.0, map.sky_max_lod],
                    shadow_mask: [1.0, 0.0, 0.0, 0.0],
                    backdrop_intensity: [
                        map.backdrop_intensity[0],
                        map.backdrop_intensity[1],
                        map.backdrop_intensity[2],
                        map.backdrop_yaw_rad,
                    ],
                    opaque_info: [render_w as f32, render_h as f32, 4.0, 24_000.0],
                    opaque_flags: [0.0, wind_speed, wind_dir_src[0], wind_dir_src[1]],
                    wind_dir_extra: [wind_dir_src[2], a2c_flag, 0.0, 0.0],
                };
                self.gpu.queue.write_buffer(
                    &map.sky_frame_uniform_buf,
                    0,
                    bytemuck::bytes_of(&sky_frame_u),
                );
                if !map.sky_effects.layers.is_empty() {
                    map.sky_effects.update_camera(
                        &self.gpu.queue,
                        sky_vp,
                        cam.proj.inverse(),
                        sky_eye,
                        elapsed_sec,
                        aperture.vp_w as f32,
                        aperture.vp_h as f32,
                    );
                }
            }

            if let Some(ropes) = &map.ambient_ropes {
                ropes.update(
                    &self.gpu.queue,
                    cam.view_proj,
                    cam.view,
                    cam.proj,
                    cam.eye,
                    elapsed_sec,
                    aperture.vp_w as f32,
                    aperture.vp_h as f32,
                    map.sun_dir,
                    map.sun_color,
                    (map.sky_color + map.ground_color) * 0.5,
                );
            }
            if let Some(particles) = &map.ambient_particles {
                particles.update_camera_and_time(&self.gpu.queue, cam.view, cam.proj, elapsed_sec);
            }
        }

        let actor_frame_u = ActorPbrFrameUniforms {
            view_proj: cam.view_proj.to_cols_array_2d(),
            viewmodel_sun_matrix: Mat4::IDENTITY.to_cols_array_2d(),
            viewmodel_to_world: Mat4::IDENTITY.to_cols_array_2d(),
            eye_pos: [cam.eye.x, cam.eye.y, cam.eye.z, 0.0],
            sun_dir: [sun_dir.x, sun_dir.y, sun_dir.z, 0.0],
            sun_color: [sun_color.x, sun_color.y, sun_color.z, 0.001],
            sky_color: [
                sky_color.x,
                sky_color.y,
                sky_color.z,
                if has_sky_cube { 1.0 } else { 0.0 },
            ],
            ground_color: [ground_color.x, ground_color.y, ground_color.z, 0.0],
            backdrop_intensity: [
                backdrop_intensity[0],
                backdrop_intensity[1],
                backdrop_intensity[2],
                backdrop_yaw_rad,
            ],
            viewmodel_anchor: [cam.eye.x, cam.eye.y, cam.eye.z, 0.0],
            clip_plane,
        };
        self.gpu.queue.write_buffer(
            &self.actor_frame_uniform_buf,
            0,
            bytemuck::bytes_of(&actor_frame_u),
        );

        let prim_u = PrimitiveFrameUniforms {
            view_proj: cam.view_proj.to_cols_array_2d(),
            eye_pos: [cam.eye.x, cam.eye.y, cam.eye.z, 1.0],
            sun_dir: [sun_dir.x, sun_dir.y, sun_dir.z, 0.0],
            sun_color: [sun_color.x, sun_color.y, sun_color.z, 0.0],
            sky_color: [sky_color.x, sky_color.y, sky_color.z, 0.0],
            ground_color: [ground_color.x, ground_color.y, ground_color.z, 0.0],
            clip_plane,
        };
        self.gpu
            .queue
            .write_buffer(&self.prim_uniform_buf, 0, bytemuck::bytes_of(&prim_u));

        // Build overlay primitives (selection rings, camera diagnostic path/frustum, tracers).
        let has_actor_models = self.has_actor_models() && self.map.is_some();
        let (opaque_prims, alpha_prims) =
            build_dynamic_primitives(&snapshot, camera_mode, has_actor_models);
        let opaque_vb = (!opaque_prims.is_empty()).then(|| {
            self.gpu
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("prim-opaque-vb"),
                    contents: bytemuck::cast_slice(&opaque_prims),
                    usage: wgpu::BufferUsages::VERTEX,
                })
        });
        let alpha_vb = (!alpha_prims.is_empty()).then(|| {
            self.gpu
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("prim-alpha-vb"),
                    contents: bytemuck::cast_slice(&alpha_prims),
                    usage: wgpu::BufferUsages::VERTEX,
                })
        });

        // Prepare decals, ground fire, and combat FX GPU buffers.
        let cam_right = cam.forward.cross(cam.up).normalize_or_zero();
        let cam_up = cam_right.cross(cam.forward).normalize_or_zero();
        let fx_params = FxRenderParams {
            view_proj: cam.view_proj,
            eye_pos: cam.eye,
            camera_right: cam_right,
            camera_up: cam_up,
            sun_dir,
            sun_color,
            sky_color,
            ground_color,
            clip_plane,
            z_near: 4.0,
            z_far: 24_000.0,
            viewport_width: render_w,
            viewport_height: render_h,
            time_sec: elapsed_sec,
            soft_depth_enabled: true,
        };
        let decal_params = DecalRenderParams {
            view_proj: cam.view_proj,
            eye_pos: cam.eye,
            sun_dir,
            sun_color,
            sky_color,
            ground_color,
            clip_plane,
            pom_strength: quality.pom_level.pom_strength(),
            time_sec: elapsed_sec,
        };
        {
            let session = self.sessions.get_mut(viewport_id).expect("session exists");
            let resolved_depth_view = &session
                .targets
                .as_ref()
                .expect("targets initialized")
                .resolved_depth_view;
            let smoke_noise_3d_view = session.smoke_system.noise_3d_view();
            let smoke_atlas_3d_view = session.smoke_system.atlas_view();
            let inv_view_proj = cam.view_proj.inverse();
            let viewport_rect = [
                aperture.vp_x as f32,
                aperture.vp_y as f32,
                aperture.vp_w as f32,
                aperture.vp_h as f32,
            ];
            session.decals.prepare(&self.gpu.queue, &decal_params);
            session.fire_system.prepare_with_smoke(
                &self.gpu.device,
                &self.gpu.queue,
                &fx_params,
                inv_view_proj,
                viewport_rect,
                Some(resolved_depth_view),
                Some(smoke_noise_3d_view),
                Some(smoke_atlas_3d_view),
            );
            session.combat_fx.prepare(
                &self.gpu.device,
                &self.gpu.queue,
                &fx_params,
                Some(resolved_depth_view),
            );
        }

        // Create water frame bind group if this map has water.
        let water_frame_bg = self.map.as_ref().and_then(|map| {
            if !map.has_water {
                return None;
            }
            let targets = self
                .sessions
                .get(viewport_id)
                .and_then(|s| s.targets.as_ref())?;
            Some(map.create_water_frame_bg(
                &self.gpu.device,
                &self.pipelines.map_full.frame_bgl,
                &targets.opaque_color_view,
                &targets.opaque_depth_view,
            ))
        });

        // ── 8. Encode Full Native Vulkan Frame into Single CommandEncoder ──
        let t_encode_start = std::time::Instant::now();
        stage_marks[7] = t_encode_start;
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("vibe-cs-full-frame-encoder"),
            });

        // Resolve borrowed cosmetic draw list once for shadow & color passes (disjoint from self.shadows).
        let shadow_cosmetic_draws: Vec<ShadowCosmeticDraw<'_>> = queued_draws
            .iter()
            .filter_map(|q| {
                resolve_model_ref_parts(
                    self.default_ct_agent.as_ref(),
                    self.default_t_agent.as_ref(),
                    &self.default_weapons,
                    &self.cosmetics_cache,
                    &q.model,
                )
                .map(|model| ShadowCosmeticDraw {
                    model,
                    base_slot: q.base_slot,
                })
            })
            .collect();

        // Pass 0: Dual-Cascade Sun CSM + 2x2 Local Shadow Atlas + Viewmodel Self-Shadow!
        {
            let actor_shadow_list = (!shadow_cosmetic_draws.is_empty()).then_some(
                ShadowActorRenderList {
                    draws: &shadow_cosmetic_draws,
                    skin_bg: &self.actor_shadow_skin_bg,
                },
            );
            self.shadows
                .render_map_shadows(&mut encoder, self.map.as_ref(), actor_shadow_list);

            if is_pov
                && let Some(a_ref) = &pov_arms_ref
                && let Some(arms_m) = self.resolve_model_ref(a_ref)
            {
                let wpn_m = pov_wpn_ref.as_ref().and_then(|r| self.resolve_model_ref(r));
                let session = self.sessions.get(viewport_id).expect("session exists");
                session
                    .viewmodel
                    .render_self_shadow(&mut encoder, &self.pipelines.actor_pbr, arms_m, wpn_m);
            }
        }

        let map_variant = self.pipelines.map_full.variant(samples);
        let prim_variant = self.pipelines.variant(samples);
        let probes = self
            .map
            .as_ref()
            .map_or(&self.fallback_actor_probes, |m| &m.actor_probes);
        let shadow_bg = self.shadows.bind_group();
        let has_water = self.map.as_ref().is_some_and(|m| m.has_water);

        {
            let session = self.sessions.get(viewport_id).expect("session exists");
            let targets = session
                .targets
                .as_ref()
                .expect("offscreen targets initialized");
            let hdr_view = targets
                .msaa_hdr_view
                .as_ref()
                .unwrap_or(&targets.resolve_hdr_view);
            let resolve_target = targets
                .msaa_hdr_view
                .as_ref()
                .map(|_| &targets.resolve_hdr_view);

            // Pass 1: HDR 2D Sky Backdrop + 3D Skybox + 3D Skybox Effects.
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("hdr-sky-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: hdr_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 0.08,
                                g: 0.10,
                                b: 0.13,
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &targets.depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                pass.set_viewport(
                    aperture.vp_x as f32,
                    aperture.vp_y as f32,
                    aperture.vp_w as f32,
                    aperture.vp_h as f32,
                    0.0,
                    1.0,
                );
                pass.set_scissor_rect(aperture.vp_x, aperture.vp_y, aperture.vp_w, aperture.vp_h);

                if let Some(map) = &self.map {
                    pass.set_pipeline(&prim_variant.sky);
                    pass.set_bind_group(0, &map.sky_bg, &[]);
                    pass.draw(0..3, 0..1);

                    if !map.sky_batches.is_empty() {
                        draw_extended_batch_list(
                            &mut pass,
                            map_variant,
                            &map.sky_frame_bg,
                            &map.lighting.sky_lighting_bg,
                            shadow_bg,
                            &map.sky_batches,
                            None,
                            BatchFilter::All,
                        );
                    }

                    for layer in &map.sky_effects.layers {
                        let pipe = if layer.additive {
                            &map_variant.sky_effect_additive
                        } else {
                            &map_variant.sky_effect_translucent
                        };
                        pass.set_pipeline(pipe);
                        pass.set_bind_group(1, &layer.bind_group, &[]);
                        pass.set_vertex_buffer(0, layer.vertex_buf.slice(..));
                        pass.set_index_buffer(layer.index_buf.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(0..layer.index_count, 0, 0..1);
                    }
                }
            }

            // Pass 2: Opaque/Cutout Main World + Dynamic Props + Ropes + Decals + Opaque Actors.
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("hdr-opaque-world-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: hdr_view,
                        depth_slice: None,
                        resolve_target: if has_water { resolve_target } else { None },
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &targets.depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                pass.set_viewport(
                    aperture.vp_x as f32,
                    aperture.vp_y as f32,
                    aperture.vp_w as f32,
                    aperture.vp_h as f32,
                    0.0,
                    1.0,
                );
                pass.set_scissor_rect(aperture.vp_x, aperture.vp_y, aperture.vp_w, aperture.vp_h);

                if let Some(map) = &self.map {
                    draw_extended_batch_list(
                        &mut pass,
                        map_variant,
                        &map.frame_bg,
                        &map.lighting.lighting_bg,
                        shadow_bg,
                        &map.world_batches,
                        Some(&world_vis_ranges),
                        BatchFilter::OpaqueAndCutout,
                    );
                    for prop in &map.dynamic_props {
                        if prop.visible {
                            draw_extended_batch_list(
                                &mut pass,
                                map_variant,
                                &map.frame_bg,
                                &map.lighting.lighting_bg,
                                shadow_bg,
                                &prop.batches,
                                None,
                                BatchFilter::OpaqueAndCutout,
                            );
                        }
                    }
                    if let Some(ropes) = &map.ambient_ropes {
                        pass.set_pipeline(&map_variant.ambient_ropes);
                        pass.set_bind_group(2, &ropes.bind_group, &[]);
                        pass.set_vertex_buffer(0, ropes.vertex_buf.slice(..));
                        pass.set_index_buffer(ropes.index_buf.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(0..ropes.index_count, 0, 0..1);
                    }
                }

                // Persistent round-scoped POM decals (bullet holes, blood, scorches).
                session.decals.render(&mut pass);

                // Opaque & cutout skinned operators, weapons, holsters, dropped weapons, C4.
                if !shadow_cosmetic_draws.is_empty() {
                    draw_cosmetic_actors(
                        &mut pass,
                        &self.pipelines.actor_pbr,
                        &self.actor_frame_bg,
                        &probes.bind_group,
                        shadow_bg,
                        &shadow_cosmetic_draws,
                        samples,
                        false,
                    );
                }

                if let Some(vb) = &opaque_vb {
                    pass.set_pipeline(&prim_variant.prim_opaque);
                    pass.set_bind_group(0, &self.prim_bg, &[]);
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.draw(0..opaque_prims.len() as u32, 0..1);
                }
            }

            // Pass 2b: Resolve single-sample depth (for smoke/fire/FX soft depth) + opaque water copies.
            if samples == 1 {
                encoder.copy_texture_to_texture(
                    targets.depth_tex.as_image_copy(),
                    targets.resolved_depth_tex.as_image_copy(),
                    wgpu::Extent3d {
                        width: render_w,
                        height: render_h,
                        depth_or_array_layers: 1,
                    },
                );
            } else {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("depth-resolve-msaa-pass"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &targets.resolved_depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                pass.set_pipeline(&self.pipelines.depth_resolve_msaa);
                pass.set_bind_group(0, &targets.depth_copy_bg, &[]);
                pass.draw(0..3, 0..1);
            }

            if has_water {
                encoder.copy_texture_to_texture(
                    targets.resolve_hdr_tex.as_image_copy(),
                    targets.opaque_color_tex.as_image_copy(),
                    wgpu::Extent3d {
                        width: render_w,
                        height: render_h,
                        depth_or_array_layers: 1,
                    },
                );
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("water-opaque-depth-copy-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &targets.opaque_depth_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    ..Default::default()
                });
                pass.set_pipeline(if samples > 1 {
                    &self.pipelines.depth_copy_msaa
                } else {
                    &self.pipelines.depth_copy_single
                });
                pass.set_bind_group(0, &targets.depth_copy_bg, &[]);
                pass.draw(0..3, 0..1);
            }

            // Pass 3: Water + Transparent/Glass World + Transparent Actor Lenses + Ground Fire + Combat FX + Primitives.
            {
                let world_store = if resolve_target.is_some() {
                    wgpu::StoreOp::Discard
                } else {
                    wgpu::StoreOp::Store
                };
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("hdr-transparent-vfx-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: hdr_view,
                        depth_slice: None,
                        resolve_target,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: world_store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &targets.depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                pass.set_viewport(
                    aperture.vp_x as f32,
                    aperture.vp_y as f32,
                    aperture.vp_w as f32,
                    aperture.vp_h as f32,
                    0.0,
                    1.0,
                );
                pass.set_scissor_rect(aperture.vp_x, aperture.vp_y, aperture.vp_w, aperture.vp_h);

                if let Some(map) = &self.map {
                    if let Some(wbg) = &water_frame_bg {
                        draw_extended_batch_list(
                            &mut pass,
                            map_variant,
                            wbg,
                            &map.lighting.lighting_bg,
                            shadow_bg,
                            &map.world_batches,
                            Some(&world_vis_ranges),
                            BatchFilter::WaterOnly,
                        );
                    }
                    draw_extended_batch_list(
                        &mut pass,
                        map_variant,
                        &map.frame_bg,
                        &map.lighting.lighting_bg,
                        shadow_bg,
                        &map.world_batches,
                        Some(&world_vis_ranges),
                        BatchFilter::TransparentNonWater,
                    );
                    for prop in &map.dynamic_props {
                        if prop.visible {
                            draw_extended_batch_list(
                                &mut pass,
                                map_variant,
                                &map.frame_bg,
                                &map.lighting.lighting_bg,
                                shadow_bg,
                                &prop.batches,
                                None,
                                BatchFilter::TransparentNonWater,
                            );
                        }
                    }
                    if let Some(particles) = &map.ambient_particles {
                        particles.render(&mut pass, &self.pipelines.map_full, samples);
                    }
                }

                // Blended / additive actor sub-meshes (glass scopes & lenses).
                if !shadow_cosmetic_draws.is_empty() {
                    draw_cosmetic_actors(
                        &mut pass,
                        &self.pipelines.actor_pbr,
                        &self.actor_frame_bg,
                        &probes.bind_group,
                        shadow_bg,
                        &shadow_cosmetic_draws,
                        samples,
                        true,
                    );
                }

                // Ground Fire (CT Incendiary + T Molotov) & Combat FX (muzzle flash, casings, blood, grenades, C4 LED).
                session.fire_system.render(&mut pass);
                session.combat_fx.render(&mut pass);

                if let Some(vb) = &alpha_vb {
                    pass.set_pipeline(&prim_variant.prim_alpha);
                    pass.set_bind_group(0, &self.prim_bg, &[]);
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.draw(0..alpha_prims.len() as u32, 0..1);
                }
            }

            // Pass 3b: Isolated smoke-occluded fire bloom pass (`P1-13`) into quarter-res HDR target.
            let has_fire_bloom = quality.bloom_enabled && !session.fire_system.particles().is_empty();
            if has_fire_bloom {
                let fb_w = targets.fire_bloom_width;
                let fb_h = targets.fire_bloom_height;
                let scale_x = fb_w as f32 / render_w as f32;
                let scale_y = fb_h as f32 / render_h as f32;
                let bvp_x = (aperture.vp_x as f32 * scale_x).floor() as u32;
                let bvp_y = (aperture.vp_y as f32 * scale_y).floor() as u32;
                let bvp_w = ((aperture.vp_w as f32 * scale_x).round() as u32)
                    .clamp(1, fb_w.saturating_sub(bvp_x).max(1));
                let bvp_h = ((aperture.vp_h as f32 * scale_y).round() as u32)
                    .clamp(1, fb_h.saturating_sub(bvp_y).max(1));
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("hdr-fire-bloom-isolated-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &targets.fire_bloom_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    ..Default::default()
                });
                pass.set_viewport(
                    bvp_x as f32,
                    bvp_y as f32,
                    bvp_w as f32,
                    bvp_h as f32,
                    0.0,
                    1.0,
                );
                pass.set_scissor_rect(bvp_x, bvp_y, bvp_w, bvp_h);
                session.fire_system.render_bloom_isolated(&mut pass);
            }
        }

        // Pass 4: Volumetric 32^3 Smoke Raymarch & Bilateral Depth-Aware Resolve onto `resolve_hdr_view`.
        {
            let smoke_params = SmokeRenderParams {
                inv_view_proj: cam.view_proj.inverse(),
                eye_pos: cam.eye,
                sun_dir,
                sun_color,
                sky_color,
                ground_color,
                z_near: 4.0,
                z_far: 24_000.0,
                time_sec: elapsed_sec,
                full_width: render_w,
                full_height: render_h,
            };
            let session = self.sessions.get_mut(viewport_id).expect("session exists");
            let targets = session.targets.as_ref().expect("targets initialized");
            session.smoke_system.render(
                &self.gpu.device,
                &self.gpu.queue,
                &mut encoder,
                &smoke_params,
                &targets.resolved_depth_view,
                &targets.resolve_hdr_view,
            );
        }

        // Pass 4b: POV First-Person Viewmodel Color Pass (independent depth clear on 1x `resolve_hdr_view`
        // so world depth stays intact for SAO and the gun renders cleanly over world smoke & walls!).
        if is_pov
            && let Some(a_ref) = &pov_arms_ref
            && let Some(arms_m) = self.resolve_model_ref(a_ref)
        {
            let wpn_m = pov_wpn_ref.as_ref().and_then(|r| self.resolve_model_ref(r));
            let session = self.sessions.get(viewport_id).expect("session exists");
            let targets = session.targets.as_ref().expect("targets initialized");
            session.viewmodel.render_color(
                &mut encoder,
                &targets.resolve_hdr_view,
                None,
                &targets.vm_depth_view,
                &self.pipelines.actor_pbr,
                probes,
                shadow_bg,
                arms_m,
                wpn_m,
                1,
                Some((aperture.vp_x, aperture.vp_y, aperture.vp_w, aperture.vp_h)),
            );
        }

        // Pass 5: Full Multi-Pass Post-Processing Stack (SAO + Auto-Exposure + Jimenez Bloom + FSR1 + 3D LUT + Tonemap + Letterbox).
        {
            let session = self.sessions.get_mut(viewport_id).expect("session exists");
            let has_fire_bloom =
                quality.bloom_enabled && !session.fire_system.particles().is_empty();
            let targets = session.targets.as_ref().expect("targets initialized");
            let post_inputs = PostProcessInputs {
                hdr_view: &targets.resolve_hdr_view,
                depth_view: &targets.depth_view,
                depth_multisampled: samples > 1,
                render_width: render_w,
                render_height: render_h,
                output_width: output_w,
                output_height: output_h,
                z_near: 4.0,
                z_far: 24_000.0,
                proj_matrix: cam.proj,
                tonemap,
                exposure: exposure_params,
                bloom,
                quality,
                aperture: aperture.uv,
                letterbox_enabled: aperture.letterboxed,
                dt_seconds: dt_sec,
                reset_history: false,
                fade_color: [0.0; 4],
                fade_mode: 0.0,
                color_correction_default_weight: 0.0,
            };
            let post_options = PostProcessOptions {
                full_screen_gamma: DEFAULT_FULL_SCREEN_GAMMA,
                fire_bloom_view: has_fire_bloom.then_some(&targets.fire_bloom_view),
            };
            session.post.execute_with_options(
                &mut encoder,
                &self.gpu.queue,
                &post_inputs,
                &post_options,
                &targets.output_view,
            );

            // Pass 6: POV Optics (Sniper Scope, AUG/SG553 Red-Dot) & CS2 Flashbang + Afterimage Overlay.
            if is_pov {
                session.pov_overlay.render(
                    &mut encoder,
                    &self.gpu.device,
                    &self.gpu.queue,
                    &targets.output_tex,
                    &targets.output_view,
                    output_w,
                    output_h,
                    self.output_format,
                    &pov_overlay_state,
                );
            }
        }

        // Copy final RGBA8 frame into CPU readback staging buffer.
        let session = self.sessions.get(viewport_id).expect("session exists");
        let targets = session.targets.as_ref().expect("targets initialized");
        encoder.copy_texture_to_buffer(
            targets.output_tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &targets.staging_buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(targets.padded_bpr),
                    rows_per_image: Some(output_h),
                },
            },
            wgpu::Extent3d {
                width: output_w,
                height: output_h,
                depth_or_array_layers: 1,
            },
        );
        self.gpu.queue.submit(Some(encoder.finish()));
        let t_submitted = std::time::Instant::now();

        let slice = targets.staging_buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = self.gpu.device.poll(wgpu::PollType::wait_indefinitely());
        let _ = rx.recv();
        let t_gpu_done = std::time::Instant::now();

        let unpadded_bpr = (output_w * 4) as usize;
        let padded_bpr = targets.padded_bpr as usize;
        let mut packet = Vec::with_capacity(8 + unpadded_bpr * output_h as usize);
        packet.extend_from_slice(&output_w.to_le_bytes());
        packet.extend_from_slice(&output_h.to_le_bytes());

        let mapped = slice.get_mapped_range().expect("mapped staging buffer");
        if padded_bpr == unpadded_bpr {
            packet.extend_from_slice(&mapped[..unpadded_bpr * output_h as usize]);
        } else {
            for row in 0..output_h as usize {
                let start = row * padded_bpr;
                packet.extend_from_slice(&mapped[start..start + unpadded_bpr]);
            }
        }
        drop(mapped);
        targets.staging_buf.unmap();
        let t_end = std::time::Instant::now();
        let ms = |a: std::time::Instant, b: std::time::Instant| b.duration_since(a).as_secs_f64() * 1000.0;
        self.last_frame_timing = FrameTiming {
            cpu_prep_ms: ms(t_frame_start, t_encode_start),
            cpu_encode_ms: ms(t_encode_start, t_submitted),
            gpu_wait_ms: ms(t_submitted, t_gpu_done),
            readback_copy_ms: ms(t_gpu_done, t_end),
            prep_stage_ms: std::array::from_fn(|i| ms(stage_marks[i], stage_marks[i + 1])),
        };
        packet
    }

    /// Convenience wrapper rendering the default viewport session.
    pub fn render_frame_packet(&mut self, css_width: u32, css_height: u32, dt_sec: f32) -> Vec<u8> {
        self.render_frame_packet_for(DEFAULT_VIEWPORT_ID, css_width, css_height, dt_sec)
    }

    /// Renders a headless frame for the default viewport and writes it to a PNG file on disk.
    pub fn render_headless_png(
        &mut self,
        width: u32,
        height: u32,
        path: &Path,
    ) -> std::io::Result<()> {
        let packet = self.render_frame_packet(width, height, 0.016);
        let actual_w = u32::from_le_bytes([packet[0], packet[1], packet[2], packet[3]]);
        let actual_h = u32::from_le_bytes([packet[4], packet[5], packet[6], packet[7]]);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = std::fs::File::create(path)?;
        let mut encoder = png::Encoder::new(file, actual_w, actual_h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(std::io::Error::other)?;
        writer
            .write_image_data(&packet[8..])
            .map_err(std::io::Error::other)
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        self.output_format
    }
}

#[allow(clippy::too_many_arguments)]
fn build_actor_frame_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    frame_buf: &wgpu::Buffer,
    sky_cube: &wgpu::TextureView,
    dummy_depth: &wgpu::TextureView,
    samp_repeat: &wgpu::Sampler,
    samp_clamp: &wgpu::Sampler,
    samp_shadow: &wgpu::Sampler,
    bones_buf: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("actor-pbr-frame-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: frame_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(sky_cube),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(dummy_depth),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(samp_repeat),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::Sampler(samp_clamp),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::Sampler(samp_shadow),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: bones_buf.as_entire_binding(),
            },
        ],
    })
}

#[allow(clippy::too_many_arguments)]
fn create_offscreen_targets(
    device: &wgpu::Device,
    pipelines: &PipelineSet,
    output_format: wgpu::TextureFormat,
    render_width: u32,
    render_height: u32,
    output_width: u32,
    output_height: u32,
    sample_count: u32,
) -> OffscreenTargets {
    let rw = render_width.max(2);
    let rh = render_height.max(2);
    let ow = output_width.max(2);
    let oh = output_height.max(2);
    let render_size = wgpu::Extent3d {
        width: rw,
        height: rh,
        depth_or_array_layers: 1,
    };
    let output_size = wgpu::Extent3d {
        width: ow,
        height: oh,
        depth_or_array_layers: 1,
    };

    let msaa_hdr_view = (sample_count > 1).then(|| {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hdr-msaa"),
            size: render_size,
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        tex.create_view(&wgpu::TextureViewDescriptor::default())
    });

    let resolve_hdr_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("hdr-resolve"),
        size: render_size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let resolve_hdr_view = resolve_hdr_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let opaque_color_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("water-opaque-color"),
        size: render_size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let opaque_color_view = opaque_color_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let opaque_depth_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("water-opaque-depth"),
        size: render_size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: OPAQUE_DEPTH_COPY_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let opaque_depth_view = opaque_depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("scene-depth"),
        size: render_size,
        mip_level_count: 1,
        sample_count,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let resolved_depth_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("scene-depth-resolved"),
        size: render_size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let resolved_depth_view =
        resolved_depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let vm_depth_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("viewmodel-depth"),
        size: render_size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let vm_depth_view = vm_depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let (fire_bloom_width, fire_bloom_height) = PostProcessStack::fire_bloom_target_size(rw, rh);
    let fire_bloom_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("fire-bloom-isolated-hdr"),
        size: wgpu::Extent3d {
            width: fire_bloom_width,
            height: fire_bloom_height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let fire_bloom_view = fire_bloom_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let depth_copy_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("depth-copy-bg"),
        layout: if sample_count > 1 {
            &pipelines.depth_copy_msaa_bgl
        } else {
            &pipelines.depth_copy_single_bgl
        },
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&depth_view),
        }],
    });

    let output_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("offscreen-output"),
        size: output_size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: output_format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let output_view = output_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let unpadded_bpr = ow * 4;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded_bpr = unpadded_bpr.div_ceil(align) * align;
    let staging_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("offscreen-readback"),
        size: u64::from(padded_bpr) * u64::from(oh),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    OffscreenTargets {
        render_width: rw,
        render_height: rh,
        output_width: ow,
        output_height: oh,
        sample_count,
        padded_bpr,
        msaa_hdr_view,
        resolve_hdr_tex,
        resolve_hdr_view,
        opaque_color_tex,
        opaque_color_view,
        opaque_depth_view,
        depth_tex,
        depth_view,
        resolved_depth_tex,
        resolved_depth_view,
        vm_depth_view,
        fire_bloom_width,
        fire_bloom_height,
        fire_bloom_view,
        depth_copy_bg,
        output_tex,
        output_view,
        staging_buf,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BatchFilter {
    All,
    OpaqueAndCutout,
    WaterOnly,
    TransparentNonWater,
}

#[allow(clippy::too_many_arguments)]
fn draw_extended_batch_list<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    pipelines: &'a MapFullSampledPipelines,
    frame_bg: &'a wgpu::BindGroup,
    lighting_bg: &'a wgpu::BindGroup,
    shadow_bg: &'a wgpu::BindGroup,
    batches: &'a [GpuBatch],
    visibility: Option<&'a [BatchVisibilityResult]>,
    filter: BatchFilter,
) {
    let mut current_bucket: Option<ExtendedDrawBucket> = None;
    for batch in batches {
        let bucket = batch.material.bucket;
        let include = match filter {
            BatchFilter::All => true,
            BatchFilter::OpaqueAndCutout => is_opaque_or_cutout_bucket(bucket),
            BatchFilter::WaterOnly => bucket == ExtendedDrawBucket::Water,
            BatchFilter::TransparentNonWater => {
                !is_opaque_or_cutout_bucket(bucket) && bucket != ExtendedDrawBucket::Water
            }
        };
        if !include {
            continue;
        }
        let vis_entry = visibility.and_then(|v| v.get(batch.batch_index));
        if let Some(vis) = vis_entry
            && (!vis.visible || vis.index_ranges.is_empty())
        {
            continue;
        }

        if current_bucket != Some(bucket) {
            let pipeline = match bucket {
                ExtendedDrawBucket::Standard(DrawBucket::OpaqueFront) => &pipelines.opaque_front,
                ExtendedDrawBucket::Standard(DrawBucket::OpaqueDouble) => &pipelines.opaque_double,
                ExtendedDrawBucket::Standard(DrawBucket::CutoutFront) => &pipelines.cutout_front,
                ExtendedDrawBucket::Standard(DrawBucket::CutoutDouble) => &pipelines.cutout_double,
                ExtendedDrawBucket::CutoutA2CFront => &pipelines.cutout_a2c_front,
                ExtendedDrawBucket::CutoutA2CDouble => &pipelines.cutout_a2c_double,
                ExtendedDrawBucket::Water => &pipelines.water,
                ExtendedDrawBucket::Glass => &pipelines.glass,
                ExtendedDrawBucket::Standard(DrawBucket::Blend) => &pipelines.blend,
                ExtendedDrawBucket::Standard(DrawBucket::Additive) => &pipelines.additive,
                ExtendedDrawBucket::Standard(DrawBucket::Multiply) => &pipelines.multiply,
                ExtendedDrawBucket::Standard(DrawBucket::Mod2x) => &pipelines.mod2x,
            };
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, frame_bg, &[]);
            pass.set_bind_group(2, lighting_bg, &[]);
            pass.set_bind_group(3, shadow_bg, &[]);
            current_bucket = Some(bucket);
        }

        pass.set_bind_group(1, &batch.material.bind_group, &[]);
        pass.set_vertex_buffer(0, batch.vertex_buffer.slice(..));
        pass.set_index_buffer(batch.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        if let Some(vis) = vis_entry {
            for range in &vis.index_ranges {
                if range.end <= batch.index_count && range.start < range.end {
                    pass.draw_indexed(range.clone(), 0, 0..1);
                }
            }
        } else {
            pass.draw_indexed(0..batch.index_count, 0, 0..1);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_cosmetic_actors<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    pipelines: &'a crate::actor_cosmetics_gpu::ActorPbrPipelines,
    frame_bg: &'a wgpu::BindGroup,
    probes_bg: &'a wgpu::BindGroup,
    shadow_bg: &'a wgpu::BindGroup,
    draws: &'a [ShadowCosmeticDraw<'a>],
    samples: u32,
    transparent_pass: bool,
) {
    pass.set_bind_group(0, frame_bg, &[]);
    pass.set_bind_group(1, probes_bg, &[]);
    pass.set_bind_group(3, shadow_bg, &[]);
    for queued in draws {
        let model = queued.model;
        pass.set_vertex_buffer(0, model.vertex_buffer.slice(..));
        pass.set_index_buffer(model.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        for draw in &model.draws {
            let is_trans =
                draw.additive || draw.alpha_mode == vibe_cs_source_assets::NativeAlphaMode::Blend;
            if is_trans != transparent_pass {
                continue;
            }
            pass.set_pipeline(pipelines.select_pipeline(samples, draw, false));
            pass.set_bind_group(2, &draw.material_bg, &[]);
            pass.draw_indexed(
                draw.first_index..draw.first_index + draw.index_count,
                0,
                queued.base_slot..queued.base_slot + 1,
            );
        }
    }
}

fn evaluate_cosmetic_weapon_skin(
    rig: &AnimRig,
    wpn: &GpuCosmeticModel,
    tracks: &ActiveWeaponTracks,
    weapon_world: Mat4,
    charm_accel: Vec3,
) -> (Vec<Mat4>, Vec<[[f32; 4]; 4]>) {
    let bone_count = wpn.bone_names.len().max(1);
    let mut local = wpn.bone_bind.clone();
    if local.is_empty() {
        return (
            vec![Mat4::IDENTITY],
            vec![weapon_world.to_cols_array_2d()],
        );
    }

    if let Some((rig_id, rig_skel)) = wpn
        .rig
        .as_deref()
        .and_then(|path| rig.kit.skeleton_by_path(path))
    {
        let sec = tracks
            .first_clip
            .as_deref()
            .and_then(|name| rig.kit.action_clips.get(name))
            .and_then(|root| root.secondary.iter().find(|s| s.skeleton_id == rig_id));
        if let Some(sec_track) = sec
            && !sec_track.frames.is_empty()
        {
            let max_f = sec_track.frames.len() - 1;
            let idx = ((tracks.first_phase.clamp(0.0, 1.0) * max_f as f32).round() as usize)
                .min(max_f);
            let sampled = &sec_track.frames[idx];
            for (i, bname) in wpn.bone_names.iter().enumerate() {
                if let Some(r_idx) = rig_skel.bone(bname)
                    && let (Some(&sb), Some(&sp)) = (rig_skel.bind.get(r_idx), sampled.get(r_idx))
                {
                    for axis in 0..3 {
                        local[i].translation[axis] += sp.translation[axis] - sb.translation[axis];
                    }
                    let q_dst = Quat::from_array(wpn.bone_bind[i].rotation).normalize();
                    let q_sb = Quat::from_array(sb.rotation).normalize();
                    let q_sp = Quat::from_array(sp.rotation).normalize();
                    local[i].rotation = ((q_dst * q_sb.conjugate()) * q_sp).normalize().to_array();
                }
            }
        }
    }

    let mut world = vec![Mat4::IDENTITY; bone_count];
    for i in 0..bone_count {
        let m = local[i];
        let q = Quat::from_array(m.rotation).normalize();
        let s = if m.scale.is_finite() && m.scale > 0.001 {
            m.scale
        } else {
            1.0
        };
        let lm = Mat4::from_scale_rotation_translation(
            Vec3::splat(s),
            q,
            Vec3::from_array(m.translation),
        );
        world[i] = wpn
            .bone_parents
            .get(i)
            .copied()
            .flatten()
            .and_then(|p| world.get(p).copied())
            .map_or(lm, |pm| pm * lm);
    }

    if let Some(charm) = &wpn.charm_swing {
        let parent_m = charm
            .parent_bone
            .and_then(|p| world.get(p).copied())
            .unwrap_or(Mat4::IDENTITY);
        let delta = charm.evaluate_delta(weapon_world * parent_m, charm_accel);
        if let Some(slot) = world.get_mut(charm.bone_index) {
            *slot = parent_m * delta * (parent_m.inverse() * *slot);
        }
    }

    let palette = (0..bone_count)
        .map(|i| {
            let inv = wpn.inverse_binds.get(i).copied().unwrap_or(Mat4::IDENTITY);
            (weapon_world * world[i] * inv).to_cols_array_2d()
        })
        .collect();
    (world, palette)
}

struct OwnedSmokeVoxelCaster {
    id: u64,
    origin_source: [f32; 3],
    opacity: f32,
    core_runs: Vec<SmokeVoxelRun>,
    expanded_runs: Vec<SmokeVoxelRun>,
    revision: u64,
}

fn encode_dense_voxels_to_runs(grid: &[u8]) -> Vec<SmokeVoxelRun> {
    let mut runs = Vec::new();
    let len = grid.len().min(u16::MAX as usize);
    let mut i = 0usize;
    while i < len {
        let d = grid[i];
        if d == 0 {
            i += 1;
            continue;
        }
        let start = i;
        while i < len && grid[i] == d && (i - start) < u16::MAX as usize {
            i += 1;
        }
        runs.push(SmokeVoxelRun {
            start: start as u16,
            length: (i - start) as u16,
            density: d,
        });
    }
    runs
}

/// Exact CS2 blood impact height in Source units matching `968dc392:worldDecals.ts::hitgroupHeight`.
fn blood_hitgroup_height(hitgroup: Option<u32>, headshot: bool, duck: f32) -> f32 {
    let d = duck.clamp(0.0, 1.0);
    if headshot || hitgroup == Some(1) {
        64.0 - 18.0 * d
    } else if hitgroup == Some(3) {
        41.0 - 13.0 * d
    } else if matches!(hitgroup, Some(6 | 7)) {
        22.0 - 5.0 * d
    } else if hitgroup == Some(8) {
        58.0 - 16.0 * d
    } else {
        50.0 - 15.0 * d
    }
}

fn event_birth_sec(ev_tick: f64, current_tick: f64, tick_rate: f64, decal_time_sec: f32) -> f32 {
    if current_tick > 0.0 && ev_tick >= 0.0 {
        (ev_tick / tick_rate.max(1.0)) as f32
    } else {
        decal_time_sec
    }
}

fn build_kill_dedup_set(
    events: &[RenderCombatEvent],
    max_tick: f64,
) -> HashSet<(i64, String, String)> {
    let mut kills = HashSet::new();
    for ev in events {
        if let RenderCombatEvent::Kill {
            tick: ev_tick,
            victim_id,
            attacker_id,
            ..
        } = ev
            && *ev_tick <= max_tick
        {
            kills.insert((
                ev_tick.round() as i64,
                victim_id.clone(),
                attacker_id.clone().unwrap_or_default(),
            ));
        }
    }
    kills
}

/// Resolves world-space `(impact_pos, shot_dir)` for a blood event using `hitgroupHeight`,
/// victim duck / attacker eye offset, and matching replay bullet traces within ±1 tick
/// (eye within 24u, segment impact within 22u, `968dc392:worldDecals.ts::bloodImpact`).
#[allow(clippy::too_many_arguments)]
fn resolve_blood_impact_and_dir(
    snapshot: &SceneFrameSnapshot,
    events: &[RenderCombatEvent],
    ev_tick: f64,
    current_tick: f64,
    victim_id: &str,
    attacker_id: Option<&str>,
    victim_position: Option<[f32; 3]>,
    attacker_position: Option<[f32; 3]>,
    hitgroup: Option<u32>,
    headshot: bool,
) -> Option<(Vec3, Vec3)> {
    const EYE_MATCH_RADIUS_SQ: f32 = 24.0 * 24.0;
    const IMPACT_MATCH_RADIUS_SQ: f32 = 22.0 * 22.0;
    const TRACE_OVERSHOOT: f32 = 24.0;

    let victim_player = snapshot.players.iter().find(|p| p.id == victim_id);
    let victim_feet = victim_position.or_else(|| victim_player.map(|p| p.position))?;
    let victim_duck = victim_player.map_or(0.0, |p| p.duck);
    let impact_src = Vec3::new(
        victim_feet[0],
        victim_feet[1],
        victim_feet[2] + blood_hitgroup_height(hitgroup, headshot, victim_duck),
    );

    let attacker_player = attacker_id.and_then(|aid| snapshot.players.iter().find(|p| p.id == aid));
    let attacker_feet = attacker_position.or_else(|| attacker_player.map(|p| p.position));

    let mut final_impact_src = impact_src;
    let mut dir_src = Vec3::ZERO;

    if let Some(af) = attacker_feet
        && attacker_id != Some(victim_id)
    {
        let attacker_duck = attacker_player.map_or(0.0, |p| p.duck);
        let attacker_eye_off = attacker_player.and_then(|p| p.eye_offset_z);
        let eye_src = Vec3::new(
            af[0],
            af[1],
            af[2] + solve_pov_eye_height(attacker_duck, attacker_eye_off),
        );

        let mut best: Option<(f32, Vec3, Vec3)> = None;
        let mut consider_trace = |start: [f32; 3], end: [f32; 3]| {
            let origin = Vec3::from_array(start);
            let eye_dist_sq = origin.distance_squared(eye_src);
            if eye_dist_sq > EYE_MATCH_RADIUS_SQ {
                return;
            }
            let delta = Vec3::from_array(end) - origin;
            let len = delta.length();
            if len < 1e-4 {
                return;
            }
            let dir = delta / len;
            let along = (impact_src - origin).dot(dir);
            if along < 0.0 || along > len + TRACE_OVERSHOOT {
                return;
            }
            let closest = origin + dir * along.min(len);
            let miss_sq = closest.distance_squared(impact_src);
            if miss_sq > IMPACT_MATCH_RADIUS_SQ {
                return;
            }
            let score = eye_dist_sq + miss_sq;
            if best.is_none_or(|(best_score, _, _)| score < best_score) {
                best = Some((score, closest, dir));
            }
        };

        for ev in events {
            if let RenderCombatEvent::Impact {
                tick: imp_tick,
                start,
                end,
            } = ev
                && (*imp_tick - ev_tick).abs() <= 1.0
            {
                consider_trace(*start, *end);
            }
        }
        if (ev_tick - current_tick).abs() <= 1.0 {
            for tr in &snapshot.tracers {
                consider_trace(tr.start, tr.end);
            }
        }

        if let Some((_, matched_pos, matched_dir)) = best {
            final_impact_src = matched_pos;
            dir_src = matched_dir;
        } else {
            dir_src = (impact_src - eye_src).normalize_or_zero();
        }
    }

    let pos_world = source_to_world(final_impact_src.to_array());
    let dir_world = if dir_src.length_squared() > 1e-4 {
        source_dir_to_world(dir_src.to_array())
    } else {
        Vec3::ZERO
    };
    Some((pos_world, dir_world))
}

/// Deterministically replays a round's decal history up to `current_tick` (P0-12, P1-11, P0-3, P1-21).
fn replay_decal_events(
    decals: &mut WorldDecalSystem,
    bvh: &WorldCollisionBvh,
    events: &[RenderCombatEvent],
    snapshot: &SceneFrameSnapshot,
    current_tick: f64,
    tick_rate: f64,
    decal_time_sec: f32,
) {
    let kill_dedup = build_kill_dedup_set(events, current_tick);
    // Deduplicate multiple Hurt events for the same `(tick, victim, attacker)` preferring headshot then higher damage.
    let mut best_hurt_idx: HashMap<(i64, String, String), (usize, bool, f32)> = HashMap::new();
    for (idx, ev) in events.iter().enumerate() {
        if let RenderCombatEvent::Hurt {
            tick: ev_tick,
            victim_id,
            attacker_id,
            damage,
            headshot,
            ..
        } = ev
            && *ev_tick <= current_tick
            && *damage > 0.0
        {
            let key = (
                ev_tick.round() as i64,
                victim_id.clone(),
                attacker_id.clone().unwrap_or_default(),
            );
            if kill_dedup.contains(&key) {
                continue;
            }
            let replace = match best_hurt_idx.get(&key) {
                None => true,
                Some(&(_, prev_hs, prev_dmg)) => {
                    if *headshot == prev_hs {
                        *damage > prev_dmg
                    } else {
                        *headshot
                    }
                }
            };
            if replace {
                best_hurt_idx.insert(key, (idx, *headshot, *damage));
            }
        }
    }

    for (e_idx, ev) in events.iter().enumerate() {
        match ev {
            RenderCombatEvent::Impact {
                tick: ev_tick,
                start,
                end,
            } if *ev_tick <= current_tick => {
                let s_w = source_to_world(*start);
                let e_w = source_to_world(*end);
                let seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                decals.add_bullet_impact(bvh, s_w, e_w, None, seed);
            }
            RenderCombatEvent::Hurt {
                tick: ev_tick,
                victim_id,
                attacker_id,
                damage,
                hitgroup,
                headshot,
                ..
            } if *ev_tick <= current_tick => {
                let key = (
                    ev_tick.round() as i64,
                    victim_id.clone(),
                    attacker_id.clone().unwrap_or_default(),
                );
                if best_hurt_idx.get(&key).is_none_or(|&(idx, _, _)| idx != e_idx) {
                    continue;
                }
                if let Some((v_pos, shot_dir)) = resolve_blood_impact_and_dir(
                    snapshot,
                    events,
                    *ev_tick,
                    current_tick,
                    victim_id,
                    attacker_id.as_deref(),
                    None,
                    None,
                    Some(*hitgroup),
                    *headshot,
                ) {
                    let birth_sec = event_birth_sec(*ev_tick, current_tick, tick_rate, decal_time_sec);
                    let seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                    decals.add_blood_splatter_at_time(
                        bvh,
                        v_pos,
                        shot_dir,
                        *damage,
                        *headshot,
                        false,
                        birth_sec,
                        seed,
                    );
                }
            }
            RenderCombatEvent::Kill {
                tick: ev_tick,
                victim_id,
                attacker_id,
                headshot,
                hitgroup,
                victim_position,
                attacker_position,
                ..
            } if *ev_tick <= current_tick => {
                if let Some((v_pos, shot_dir)) = resolve_blood_impact_and_dir(
                    snapshot,
                    events,
                    *ev_tick,
                    current_tick,
                    victim_id,
                    attacker_id.as_deref(),
                    *victim_position,
                    *attacker_position,
                    *hitgroup,
                    *headshot,
                ) {
                    let birth_sec = event_birth_sec(*ev_tick, current_tick, tick_rate, decal_time_sec);
                    let seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                    decals.add_blood_splatter_at_time(
                        bvh,
                        v_pos,
                        shot_dir,
                        100.0,
                        *headshot,
                        true,
                        birth_sec,
                        seed,
                    );
                }
            }
            RenderCombatEvent::GrenadeDetonate {
                tick: ev_tick,
                grenade,
                position,
                ..
            } if *ev_tick <= current_tick => {
                let pos_w = source_to_world(*position);
                let kind = GrenadeKind::from_name(grenade);
                let seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                if kind == GrenadeKind::HeGrenade {
                    decals.add_he_scorch(bvh, pos_w, 64.0, seed);
                } else if matches!(kind, GrenadeKind::Molotov | GrenadeKind::Incendiary) {
                    let birth_sec = event_birth_sec(*ev_tick, current_tick, tick_rate, decal_time_sec);
                    decals.add_molotov_burn_cell(
                        bvh,
                        pos_w,
                        birth_sec,
                        Some(birth_sec + 7.0),
                        seed,
                    );
                }
            }
            RenderCombatEvent::Bomb {
                tick: ev_tick,
                event,
                position,
            } if *ev_tick <= current_tick && event == "exploded" => {
                let pos_w = source_to_world(*position);
                let seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                decals.add_he_scorch(bvh, pos_w, 96.0, seed);
            }
            _ => {}
        }
    }
}

fn pack_stickers(stickers: &[RenderStickerState]) -> [Option<[u32; 7]>; 5] {
    let mut out = [None; 5];
    for s in stickers {
        let idx = usize::from(s.slot);
        if idx < 5 && s.sticker_id > 0 {
            out[idx] = Some([
                s.sticker_id,
                s.wear.to_bits(),
                s.scale.to_bits(),
                s.rotation.to_bits(),
                s.offset_x.to_bits(),
                s.offset_y.to_bits(),
                0,
            ]);
        }
    }
    out
}

fn resolve_model_ref_parts<'a>(
    default_ct: Option<&'a GpuCosmeticModel>,
    default_t: Option<&'a GpuCosmeticModel>,
    default_weapons: &'a HashMap<String, GpuCosmeticModel>,
    cosmetics_cache: &'a ActorCosmeticsCache,
    r: &ModelRef,
) -> Option<&'a GpuCosmeticModel> {
    match r {
        ModelRef::DefaultCt => default_ct,
        ModelRef::DefaultT => default_t,
        ModelRef::DefaultWeapon(name) => {
            let lower = name.to_ascii_lowercase();
            if let Some(m) = default_weapons.get(&lower) {
                return Some(m);
            }
            let prefixed = if lower.starts_with("weapon_") {
                lower
            } else {
                format!("weapon_{lower}")
            };
            default_weapons.get(&prefixed)
        }
        ModelRef::CachedAgent(key) => cosmetics_cache.peek_agent(*key),
        ModelRef::CachedWeapon(key) => cosmetics_cache.peek_weapon(*key),
    }
}

fn hash_u64<T: Hash + ?Sized>(value: &T) -> u64 {
    let mut h = DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

fn hash_u32<T: Hash>(value: &T) -> u32 {
    let h = hash_u64(value);
    (h ^ (h >> 32)) as u32
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ApertureRect {
    pub vp_x: u32,
    pub vp_y: u32,
    pub vp_w: u32,
    pub vp_h: u32,
    pub uv: [f32; 4],
    pub scene_aspect: f32,
    pub letterboxed: bool,
}

/// Computes the exact letterboxed sub-viewport rectangle inside `(render_w, render_h)` so the
/// 3D scene projects at `camera_aspect_ratio` without cropping or stretching.
pub(crate) fn compute_aperture_rect(
    mode: CameraMode,
    render_w: u32,
    render_h: u32,
    camera_aspect: Option<f32>,
) -> ApertureRect {
    let full_aspect = render_w as f32 / render_h as f32;
    if !matches!(mode, CameraMode::Camera | CameraMode::Pov) {
        return ApertureRect {
            vp_x: 0,
            vp_y: 0,
            vp_w: render_w,
            vp_h: render_h,
            uv: [0.0, 0.0, 1.0, 1.0],
            scene_aspect: full_aspect,
            letterboxed: false,
        };
    }
    let Some(target) = camera_aspect.filter(|a| a.is_finite() && *a > 0.1) else {
        return ApertureRect {
            vp_x: 0,
            vp_y: 0,
            vp_w: render_w,
            vp_h: render_h,
            uv: [0.0, 0.0, 1.0, 1.0],
            scene_aspect: full_aspect,
            letterboxed: false,
        };
    };
    if (full_aspect - target).abs() < 0.005 {
        return ApertureRect {
            vp_x: 0,
            vp_y: 0,
            vp_w: render_w,
            vp_h: render_h,
            uv: [0.0, 0.0, 1.0, 1.0],
            scene_aspect: target,
            letterboxed: false,
        };
    }
    let (vp_x, vp_y, vp_w, vp_h) = if full_aspect > target {
        let vp_h = render_h;
        let vp_w = ((render_h as f32 * target).round() as u32).clamp(2, render_w);
        let vp_x = (render_w - vp_w) / 2;
        (vp_x, 0, vp_w, vp_h)
    } else {
        let vp_w = render_w;
        let vp_h = ((render_w as f32 / target).round() as u32).clamp(2, render_h);
        let vp_y = (render_h - vp_h) / 2;
        (0, vp_y, vp_w, vp_h)
    };
    let w_f = render_w as f32;
    let h_f = render_h as f32;
    ApertureRect {
        vp_x,
        vp_y,
        vp_w,
        vp_h,
        uv: [
            vp_x as f32 / w_f,
            vp_y as f32 / h_f,
            (vp_x + vp_w) as f32 / w_f,
            (vp_y + vp_h) as f32 / h_f,
        ],
        scene_aspect: vp_w as f32 / vp_h as f32,
        letterboxed: true,
    }
}

pub fn camera_matrices(rig: &CameraRig, aspect: f32) -> CameraMatrices {
    rig.matrices(aspect)
}

/// Default foliage wind strength when a map has no authored `env_wind` (web parity).
const DEFAULT_FOLIAGE_WIND_STRENGTH: f32 = 0.5;
/// `env_wind` speed -> foliage shader strength divisor (web `foliageWindSpeedDivisor`).
const FOLIAGE_WIND_SPEED_DIVISOR: f32 = 100.0;
/// Default Source-space foliage wind direction (web `defaultFoliageWindDirection`).
const DEFAULT_FOLIAGE_WIND_DIRECTION: [f32; 3] = [0.0, -1.0, 0.0];

/// Demo-tick clock for the first-person viewmodel. Once the snapshot tick advances, time is
/// `tick / tick_rate` plus a constant offset fixed at the hand-off from the wall clock, so ages
/// are exactly `(tick - start_tick) / tick_rate`: frozen while paused, rewound by backward seeks.
/// The wall clock (`elapsed_sec`) is used only while the tick is static or unavailable.
#[derive(Debug, Clone, Copy, Default)]
struct ViewmodelClock {
    last_tick: Option<f64>,
    tick_live: bool,
    offset_sec: f64,
}

impl ViewmodelClock {
    fn now_sec(&mut self, tick: f64, tick_rate: f64, elapsed_sec: f32) -> f64 {
        let wall = f64::from(elapsed_sec);
        if !(tick.is_finite() && tick >= 0.0 && tick_rate.is_finite() && tick_rate > 0.0) {
            *self = Self::default();
            return wall;
        }
        let tick_sec = tick / tick_rate;
        if !self.tick_live {
            if self.last_tick.is_some_and(|t| (t - tick).abs() > 1e-6) {
                self.tick_live = true;
                self.offset_sec = wall - tick_sec;
            } else {
                self.last_tick = Some(tick);
                return wall;
            }
        }
        self.last_tick = Some(tick);
        tick_sec + self.offset_sec
    }
}

/// Weapon family deciding which viewmodel branch a fire edge plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewmodelWeaponFamily {
    Gun,
    BoltAction,
    Knife,
    Grenade,
}

impl ViewmodelWeaponFamily {
    const fn of(item: Option<u16>) -> Self {
        if is_knife_weapon(item) {
            Self::Knife
        } else if is_grenade_weapon(item) {
            Self::Grenade
        } else if is_bolt_action_weapon(item) {
            Self::BoltAction
        } else {
            Self::Gun
        }
    }
}

/// Per-frame POV inputs for [`ViewmodelActionState::advance`].
#[derive(Debug, Clone, Copy, Default)]
struct ViewmodelActionInput {
    item: Option<u16>,
    alive: bool,
    firing: bool,
    reloading: bool,
    pin_pulled: bool,
    ammo: Option<u32>,
    round: Option<u32>,
    position: [f32; 3],
    now_sec: f64,
}

/// Per-viewport first-person viewmodel action state machine (port of the web
/// `viewmodelMotionAt` / `prepareViewmodelActions` scheduling). Plays `draw` on weapon switch,
/// respawn, round change, teleport and backward seek; `reload`/`reload_empty` on reload edges;
/// `shoot`/`shoot_empty` (guns, bolt-action without mid-cycle retrigger), `light_miss` (knives),
/// `pullpin` -> `throw_overhand` (grenades) on fire/pin edges; then loops `idle`.
#[derive(Debug, Clone, Copy, Default)]
struct ViewmodelActionState {
    initialized: bool,
    item: Option<u16>,
    branch: &'static str,
    start_sec: f64,
    last_sec: f64,
    was_firing: bool,
    was_reloading: bool,
    was_pin_pulled: bool,
    was_alive: bool,
    round: Option<u32>,
    position: [f32; 3],
}

impl ViewmodelActionState {
    /// Fallback one-shot length when the weapon has no clip for the branch.
    const FALLBACK_ACTION_SEC: f32 = 0.6;
    /// Backward time steps larger than this are treated as a seek.
    const SEEK_BACK_TOLERANCE_SEC: f64 = 0.05;
    /// Per-frame displacement (Source units) treated as a teleport/respawn.
    const TELEPORT_DISTANCE: f32 = 256.0;

    /// First candidate branch the weapon actually has a clip for, else the last candidate.
    fn pick(clip_duration: &impl Fn(&str) -> Option<f32>, candidates: &[&'static str]) -> &'static str {
        candidates
            .iter()
            .copied()
            .find(|b| clip_duration(b).is_some())
            .unwrap_or(candidates[candidates.len() - 1])
    }

    fn start(&mut self, branch: &'static str, now: f64) {
        self.branch = branch;
        self.start_sec = now;
    }

    fn advance(
        &mut self,
        input: &ViewmodelActionInput,
        clip_duration: impl Fn(&str) -> Option<f32>,
    ) -> (&'static str, f32) {
        let now = input.now_sec;
        let d = [
            input.position[0] - self.position[0],
            input.position[1] - self.position[1],
            input.position[2] - self.position[2],
        ];
        let teleported = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() > Self::TELEPORT_DISTANCE;
        let redeploy = !self.initialized
            || self.item != input.item
            || now + Self::SEEK_BACK_TOLERANCE_SEC < self.last_sec
            || (input.alive && !self.was_alive)
            || (input.round.is_some() && self.round.is_some() && input.round != self.round)
            || teleported;
        if redeploy {
            *self = Self {
                initialized: true,
                item: input.item,
                branch: "draw",
                start_sec: now,
                last_sec: now,
                was_firing: input.firing,
                was_reloading: input.reloading,
                was_pin_pulled: input.pin_pulled,
                was_alive: input.alive,
                round: input.round,
                position: input.position,
            };
        } else {
            self.trigger(input, &clip_duration);
        }
        self.was_firing = input.firing;
        self.was_reloading = input.reloading;
        self.was_pin_pulled = input.pin_pulled;
        self.was_alive = input.alive;
        self.round = input.round;
        self.position = input.position;
        self.last_sec = now;

        let age = (now - self.start_sec).max(0.0) as f32;
        if self.branch != "idle" {
            let dur = clip_duration(self.branch).unwrap_or(Self::FALLBACK_ACTION_SEC);
            if age >= dur {
                if self.branch == "pullpin" && input.pin_pulled {
                    // Hold the cocked grenade on the last pullpin frame until release.
                    return ("pullpin", dur);
                }
                self.branch = "idle";
            }
        }
        if self.branch == "idle" {
            let idle_dur = f64::from(clip_duration("idle").unwrap_or(0.0));
            let idle_age = if idle_dur > 1e-3 { now.rem_euclid(idle_dur) } else { now.max(0.0) };
            return ("idle", idle_age as f32);
        }
        (self.branch, age)
    }

    /// Starts one-shot branches on reload / fire / pin edges.
    fn trigger(&mut self, input: &ViewmodelActionInput, clip_duration: &impl Fn(&str) -> Option<f32>) {
        let now = input.now_sec;
        let age = (now - self.start_sec) as f32;
        let finished =
            self.branch == "idle" || age >= clip_duration(self.branch).unwrap_or(Self::FALLBACK_ACTION_SEC);
        let fire_edge = input.firing && !self.was_firing;
        if input.reloading && !self.was_reloading {
            let branch = if input.ammo == Some(0) {
                Self::pick(clip_duration, &["reload_empty", "reload"])
            } else {
                "reload"
            };
            self.start(branch, now);
            return;
        }
        let reload_busy = self.branch.starts_with("reload") && !finished;
        match ViewmodelWeaponFamily::of(input.item) {
            ViewmodelWeaponFamily::Grenade => {
                let throwing = self.branch.starts_with("throw") && !finished;
                if input.pin_pulled && !self.was_pin_pulled {
                    self.start("pullpin", now);
                } else if !throwing && ((!input.pin_pulled && self.was_pin_pulled) || fire_edge) {
                    self.start(Self::pick(clip_duration, &["throw_overhand", "throw"]), now);
                }
            }
            ViewmodelWeaponFamily::Knife => {
                if fire_edge || (input.firing && finished) {
                    self.start(Self::pick(clip_duration, &["light_miss", "light_hit", "shoot"]), now);
                }
            }
            family @ (ViewmodelWeaponFamily::Gun | ViewmodelWeaponFamily::BoltAction) => {
                let shooting = self.branch.starts_with("shoot");
                // Bolt-action shoot clips include the bolt cycle: never restart them mid-cycle.
                let bolt_blocked = family == ViewmodelWeaponFamily::BoltAction && shooting && !finished;
                if input.firing && !reload_busy && !bolt_blocked && (fire_edge || (shooting && finished)) {
                    let branch = if input.ammo == Some(0) {
                        Self::pick(clip_duration, &["shoot_empty", "shoot"])
                    } else {
                        "shoot"
                    };
                    self.start(branch, now);
                }
            }
        }
    }
}

#[cfg(test)]
mod viewmodel_action_tests {
    use super::{ViewmodelActionInput, ViewmodelActionState, ViewmodelClock};

    fn dur(branch: &str) -> Option<f32> {
        match branch {
            "draw" => Some(1.0),
            "shoot" => Some(0.3),
            "reload" => Some(2.0),
            "reload_empty" => Some(2.5),
            "idle" => Some(4.0),
            "light_miss" => Some(0.5),
            "pullpin" => Some(0.4),
            "throw_overhand" => Some(0.6),
            _ => None,
        }
    }

    fn at(item: u16, now: f64) -> ViewmodelActionInput {
        ViewmodelActionInput { item: Some(item), alive: true, now_sec: now, ..Default::default() }
    }

    #[test]
    fn draw_advances_then_returns_to_idle() {
        let mut st = ViewmodelActionState::default();
        assert_eq!(st.advance(&at(7, 10.0), dur), ("draw", 0.0));
        let (b, age) = st.advance(&at(7, 10.5), dur);
        assert_eq!(b, "draw");
        assert!((age - 0.5).abs() < 1e-4);
        assert_eq!(st.advance(&at(7, 11.2), dur).0, "idle");
        assert_eq!(st.advance(&at(1, 12.0), dur), ("draw", 0.0));
    }

    #[test]
    fn fire_and_reload_edges_start_clips() {
        let mut st = ViewmodelActionState::default();
        st.advance(&at(7, 0.0), dur);
        let fire = |now| ViewmodelActionInput { firing: true, ..at(7, now) };
        let reload = |now| ViewmodelActionInput { reloading: true, ..at(7, now) };
        assert_eq!(st.advance(&fire(2.0), dur), ("shoot", 0.0));
        let (b, age) = st.advance(&fire(2.1), dur);
        assert_eq!(b, "shoot");
        assert!((age - 0.1).abs() < 1e-4);
        assert_eq!(st.advance(&reload(3.0), dur), ("reload", 0.0));
        assert_eq!(st.advance(&reload(4.0), dur).0, "reload");
        assert_eq!(st.advance(&at(7, 5.5), dur).0, "idle");
        let empty = ViewmodelActionInput { reloading: true, ammo: Some(0), ..at(7, 6.0) };
        assert_eq!(st.advance(&empty, dur), ("reload_empty", 0.0));
    }

    #[test]
    fn respawn_round_change_teleport_and_backward_seek_redraw() {
        let mut st = ViewmodelActionState::default();
        st.advance(&at(7, 0.0), dur);
        assert_eq!(st.advance(&at(7, 5.0), dur).0, "idle");
        st.advance(&ViewmodelActionInput { alive: false, ..at(7, 6.0) }, dur);
        assert_eq!(st.advance(&at(7, 7.0), dur), ("draw", 0.0));
        let r = |round, x, now| ViewmodelActionInput { round: Some(round), position: [x, 0.0, 0.0], ..at(7, now) };
        st.advance(&r(3, 0.0, 9.0), dur);
        assert_eq!(st.advance(&r(4, 0.0, 10.0), dur), ("draw", 0.0));
        assert_eq!(st.advance(&r(4, 2000.0, 12.0), dur), ("draw", 0.0));
        let a1 = st.advance(&r(4, 2000.0, 12.4), dur);
        assert_eq!(a1, st.advance(&r(4, 2000.0, 12.4), dur), "pause keeps the age frozen");
        assert_eq!(st.advance(&r(4, 2000.0, 8.0), dur), ("draw", 0.0), "backward seek re-deploys");
    }

    #[test]
    fn knife_grenade_and_bolt_branches() {
        let mut st = ViewmodelActionState::default();
        st.advance(&at(500, 0.0), dur);
        let swing = ViewmodelActionInput { firing: true, ..at(500, 2.0) };
        assert_eq!(st.advance(&swing, dur), ("light_miss", 0.0));

        let mut st = ViewmodelActionState::default();
        st.advance(&at(44, 0.0), dur);
        let pin = |now| ViewmodelActionInput { pin_pulled: true, ..at(44, now) };
        assert_eq!(st.advance(&pin(2.0), dur), ("pullpin", 0.0));
        assert_eq!(st.advance(&pin(3.0), dur), ("pullpin", 0.4));
        assert_eq!(st.advance(&at(44, 3.5), dur), ("throw_overhand", 0.0));

        let mut st = ViewmodelActionState::default();
        st.advance(&at(9, 0.0), dur);
        let fire = |now| ViewmodelActionInput { firing: true, ..at(9, now) };
        assert_eq!(st.advance(&fire(2.0), dur), ("shoot", 0.0));
        st.advance(&at(9, 2.1), dur);
        let (b, age) = st.advance(&fire(2.2), dur);
        assert_eq!(b, "shoot");
        assert!((age - 0.2).abs() < 1e-4, "bolt cycle must not restart mid-clip");
    }

    #[test]
    fn clock_uses_ticks_once_live_and_freezes_on_pause() {
        let mut c = ViewmodelClock::default();
        assert!((c.now_sec(640.0, 64.0, 1.0) - 1.0).abs() < 1e-9);
        assert!((c.now_sec(640.0, 64.0, 2.0) - 2.0).abs() < 1e-9, "static tick falls back to wall clock");
        assert!((c.now_sec(704.0, 64.0, 2.5) - 2.5).abs() < 1e-9, "continuous hand-off");
        assert!((c.now_sec(768.0, 64.0, 9.0) - 3.5).abs() < 1e-9, "(tick - start_tick) / tick_rate");
        assert!((c.now_sec(768.0, 64.0, 20.0) - 3.5).abs() < 1e-9, "paused demo freezes");
        assert!((c.now_sec(f64::NAN, 64.0, 7.0) - 7.0).abs() < 1e-9);
    }
}

/// Caches a snapshot's round decal list at ingestion time (`scene3d_set_frame`) rather than at
/// render time. A frontend may then elide an unchanged list (empty events + same revision), and
/// back-to-back `set_frame` calls that coalesce before a single render can never drop the only
/// full copy of the list (the race that forced reverting 88f94d38).
fn ingest_round_decal_events(
    cached_events: &mut Vec<RenderCombatEvent>,
    cached_revision: &mut Option<u64>,
    snap: &SceneFrameSnapshot,
) {
    if !snap.round_decal_events.is_empty()
        && (snap.round_decal_revision != *cached_revision || cached_events.is_empty())
    {
        cached_events.clone_from(&snap.round_decal_events);
        *cached_revision = snap.round_decal_revision;
    }
}

#[cfg(test)]
mod round_decal_ingest_tests {
    use super::*;

    fn decal_events() -> Vec<RenderCombatEvent> {
        serde_json::from_str(
            r#"[{"kind":"grenadeDetonate","tick":1100.0,"grenade":"hegrenade","position":[300.0,150.0,16.0]},
                {"kind":"grenadeDetonate","tick":1200.0,"grenade":"hegrenade","position":[10.0,20.0,16.0]}]"#,
        )
        .expect("decal events json")
    }

    /// Mirrors the render-time resolution in `render_frame_packet_for`.
    fn resolves_to_cached(latest: &SceneFrameSnapshot, cached_revision: Option<u64>) -> bool {
        latest.round_decal_events.is_empty()
            && latest.round_decal_revision.is_some()
            && latest.round_decal_revision == cached_revision
    }

    #[test]
    fn back_to_back_set_frames_before_one_render_never_drop_round_decals() {
        let events = decal_events();
        let mut cached = Vec::new();
        let mut cached_rev = None;
        let full = SceneFrameSnapshot {
            round_decal_events: events.clone(),
            round_decal_revision: Some(7),
            ..Default::default()
        };
        let elided = SceneFrameSnapshot {
            round_decal_events: Vec::new(),
            round_decal_revision: Some(7),
            ..Default::default()
        };
        // setFrame #1 carries the full list, setFrame #2 elides it; both land before one render,
        // so the render only ever sees `elided` as the latest snapshot.
        ingest_round_decal_events(&mut cached, &mut cached_rev, &full);
        ingest_round_decal_events(&mut cached, &mut cached_rev, &elided);
        assert!(resolves_to_cached(&elided, cached_rev));
        assert_eq!(cached.len(), events.len());

        // Many more elided frames keep the cache intact.
        for _ in 0..5 {
            ingest_round_decal_events(&mut cached, &mut cached_rev, &elided);
        }
        assert_eq!(cached.len(), events.len());
        assert_eq!(cached_rev, Some(7));

        // A new revision with a new list replaces the cache.
        let next = SceneFrameSnapshot {
            round_decal_events: events[..1].to_vec(),
            round_decal_revision: Some(8),
            ..Default::default()
        };
        ingest_round_decal_events(&mut cached, &mut cached_rev, &next);
        assert_eq!(cached.len(), 1);
        assert_eq!(cached_rev, Some(8));

        // An elided frame for a revision the host never received must not reuse a stale list.
        let unknown = SceneFrameSnapshot {
            round_decal_events: Vec::new(),
            round_decal_revision: Some(9),
            ..Default::default()
        };
        ingest_round_decal_events(&mut cached, &mut cached_rev, &unknown);
        assert!(!resolves_to_cached(&unknown, cached_rev));
    }
}
