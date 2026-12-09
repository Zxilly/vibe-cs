//! Per-viewport isolated rendering session holding transient GPU, VFX, animation, and post state.

use std::{collections::HashMap, sync::Arc};

use vibe_cs_source_assets::{NativeActorProbes, NativeUtilitySprites};

use crate::{
    actor_cosmetics_gpu::CharmInertiaTracker,
    animation_rig::{FlinchDirection, FlinchZone, PlayerAnimManager, WeaponActionKind},
    camera::CameraRig,
    decals_gpu::WorldDecalSystem,
    fire_gpu::GroundFireSystem,
    fx_gpu::CombatFxSystem,
    gpu::GpuContext,
    pipelines::PipelineSet,
    post_gpu::PostProcessStack,
    ragdoll::RagdollManager,
    scene::{RenderCombatEvent, SceneFrameSnapshot},
    smoke_gpu::{SmokeVoxelRun, VolumetricSmokeSystem},
    viewmodel_gpu::{PovOverlayRenderer, ViewmodelMotionState, ViewmodelRenderer},
};

use super::{
    surface::NativeViewportSurface,
    targets::OffscreenTargets,
    types::RenderQuality,
    viewmodel_state::{ViewmodelActionState, ViewmodelClock},
};

pub(super) type CachedSmokeFieldPair = (Option<Vec<u8>>, Option<Vec<u8>>);
pub(super) type DecodedVoxelRuns = (Vec<SmokeVoxelRun>, Vec<SmokeVoxelRun>);

pub(super) struct CachedDecodedSmokeRuns {
    pub(super) curr_hash: u64,
    pub(super) curr: Option<DecodedVoxelRuns>,
    pub(super) prev_hash: u64,
    pub(super) prev: Option<DecodedVoxelRuns>,
}

/// Independent per-viewport rendering session with isolated transient GPU/VFX/post/animation state.
pub struct ViewportSession {
    /// FSR 3 temporal jitter / history state.
    pub(crate) temporal: super::jitter::TemporalHistory,
    pub camera: CameraRig,
    pub snapshot: Arc<SceneFrameSnapshot>,
    pub quality: RenderQuality,
    pub(super) targets: Option<OffscreenTargets>,
    pub(super) surface: Option<NativeViewportSurface>,
    pub last_aspect: f32,
    pub last_aperture: [f32; 4],
    pub elapsed_sec: f32,
    /// Breakables that already burst into shards this round (replay events or hides).
    pub shattered_props: std::collections::HashSet<usize>,
    pub(super) framed_map: Option<String>,

    // Per-viewport isolated Wave 2 subsystems
    pub(super) post: PostProcessStack,
    pub(super) lut_generation: u64,
    pub(super) anim_manager: PlayerAnimManager,
    pub(super) ragdoll_manager: RagdollManager,
    pub(super) charm_inertia: CharmInertiaTracker,
    pub(super) smoke_system: VolumetricSmokeSystem,
    pub(super) fire_system: GroundFireSystem,
    pub(super) combat_fx: CombatFxSystem,
    pub(super) decals: WorldDecalSystem,
    pub(super) viewmodel: ViewmodelRenderer,
    pub(super) pov_overlay: PovOverlayRenderer,
    pub(super) vfx_sample_count: u32,
    pub(super) vfx_sprites_gen: u64,
    pub(super) viewmodel_map_gen: u64,
    pub(super) probes_map_gen: u64,

    // Per-viewport timeline & action tracking for deterministic scrubbing
    pub(super) last_round: Option<u32>,
    pub(super) last_processed_tick: Option<f64>,
    /// CS2 `cl_bob*` phase and exponential look-lag facing of the POV viewmodel.
    pub(super) vm_motion: ViewmodelMotionState,
    /// Previous frame's first-person `muzzle_flash` attachment in world space (unscaled eye-space
    /// anchor for POV muzzle light shading on the viewmodel).
    pub(super) pov_muzzle_world: Option<glam::Vec3>,
    /// Previous frame's first-person `muzzle_flash` attachment projected into world-camera FOV for
    /// screen-aligned muzzle flash sprites and tracers.
    pub(super) pov_muzzle_fx_world: Option<glam::Vec3>,
    /// Previous frame's first-person `weapon_eject` / `shell_eject` attachment in FOV-matched world space.
    pub(super) pov_eject_world: Option<glam::Mat4>,
    pub(super) vm_action: ViewmodelActionState,
    pub(super) vm_clock: ViewmodelClock,
    /// Last seen `(active item, active weapon entity, alive)` per third-person player for `Deploy`.
    pub(super) third_person_loadout: HashMap<String, (Option<u16>, Option<u64>, bool)>,
    pub(super) action_timers: HashMap<String, (f64, WeaponActionKind)>,
    /// Per-player Dual Berettas shot parity (`true` = next shot uses left pistol).
    pub(super) dual_shot_parity: HashMap<String, bool>,
    pub(super) flinch_timers: HashMap<String, (f64, FlinchZone, FlinchDirection)>,
    pub(super) death_ticks: HashMap<String, f64>,
    /// Tracks which event ticks have already been fed into decals/holes/combat_fx so static frames don't re-emit.
    pub(super) last_emitted_event_tick: f64,
    /// Tracks the last replayed `round_decal_revision` for deterministic round decal rebuilds on seek.
    pub(super) last_round_decal_revision: Option<u64>,
    /// Last full round-decal event list received from the frontend, keyed by revision.
    /// The frontend only re-sends the (potentially large) list when the revision changes.
    /// Previous-frame skinned bone palettes per 3P entity key for temporal motion vectors.
    pub(super) prev_actor_bones: HashMap<u64, Vec<[[f32; 4]; 4]>>,
    pub(super) cached_round_decal_events: Vec<RenderCombatEvent>,
    pub(super) cached_round_decal_revision: Option<u64>,
    /// Cached per-utility smoke voxel fields so unchanged keyframes can be elided from IPC JSON.
    pub(super) cached_smoke_fields: HashMap<String, CachedSmokeFieldPair>,
    /// Cached decoded RLE runs keyed by utility ID & payload hash so unchanged smoke frames skip decode.
    pub(super) cached_smoke_runs: HashMap<String, CachedDecodedSmokeRuns>,
    /// Cached water frame bind group `(map_generation, opaque_color_view, opaque_depth_view, bg)`.
    pub(super) water_frame_bg_cache:
        Option<(u64, wgpu::TextureView, wgpu::TextureView, wgpu::BindGroup)>,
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
    pub(super) fn new(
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
            snapshot: Arc::new(SceneFrameSnapshot::default()),
            quality: RenderQuality::default(),
            targets: None,
            surface: None,
            last_aspect: 16.0 / 9.0,
            last_aperture: [0.0, 0.0, 1.0, 1.0],
            elapsed_sec: 0.0,
            shattered_props: std::collections::HashSet::new(),
            framed_map: None,
            post,
            temporal: super::jitter::TemporalHistory::default(),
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
            vm_motion: ViewmodelMotionState::default(),
            pov_muzzle_world: None,
            pov_muzzle_fx_world: None,
            pov_eject_world: None,
            vm_action: ViewmodelActionState::default(),
            vm_clock: ViewmodelClock::default(),
            third_person_loadout: HashMap::new(),
            action_timers: HashMap::new(),
            dual_shot_parity: HashMap::new(),
            flinch_timers: HashMap::new(),
            death_ticks: HashMap::new(),
            last_emitted_event_tick: f64::NEG_INFINITY,
            last_round_decal_revision: None,
            prev_actor_bones: HashMap::new(),
            cached_round_decal_events: Vec::new(),
            cached_round_decal_revision: None,
            cached_smoke_fields: HashMap::new(),
            cached_smoke_runs: HashMap::new(),
            water_frame_bg_cache: None,
        }
    }

    pub(super) fn ensure_vfx_resources(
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

    pub(super) fn reset_transient_combat_state(&mut self) {
        // Timeline seek / round change / map switch: snap FSR 3 history (no stale ghost frames).
        self.temporal.request_reset();
        self.post.request_fsr3_reset();
        self.decals.reset_round();
        self.smoke_system.clear_holes();
        self.combat_fx.reset();
        self.charm_inertia.clear();
        self.action_timers.clear();
        self.third_person_loadout.clear();
        self.dual_shot_parity.clear();
        self.flinch_timers.clear();
        self.death_ticks.clear();
        self.last_emitted_event_tick = f64::NEG_INFINITY;
        self.last_round_decal_revision = None;
        // Keep `cached_smoke_fields` & `cached_smoke_runs` intact across backward seeks so
        // frontend IPC elision for active smoke clouds continues to hydrate cleanly; dead IDs
        // are pruned automatically in `set_snapshot_for`.
    }
}
