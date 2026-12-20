//! Per-viewport isolated rendering session holding transient GPU, VFX, animation, and post state.

use std::{collections::HashMap, sync::Arc};

use vibe_cs_source_assets::{NativeActorProbes, NativeUtilitySprites};

use crate::{
    actor_cosmetics_gpu::CharmInertiaTracker,
    animation_rig::{FlinchDirection, FlinchZone, PlayerAnimManager, WeaponActionKind},
    decals_gpu::WorldDecalSystem,
    fire_gpu::GroundFireSystem,
    fx_gpu::CombatFxSystem,
    gpu::GpuContext,
    pipelines::PipelineSet,
    post_gpu::PostProcessStack,
    ragdoll::ViewportCamera,
    scene::SceneFrameSnapshot,
    smoke_gpu::VolumetricSmokeSystem,
    viewmodel_gpu::{PovOverlayRenderer, ViewmodelMotionState, ViewmodelRenderer},
};

use super::{
    replay_playback::ReplayPlayback, round_decals::RoundDecalHistory,
    smoke_fields::SmokeFieldCache, surface::NativeViewportSurface, targets::OffscreenTargets,
    types::RenderQuality, viewmodel_state::ViewmodelActionState,
};

/// Independent per-viewport rendering session with isolated transient GPU/VFX/post/animation state.
pub struct ViewportSession {
    /// FSR 3 temporal jitter / history state.
    pub(crate) temporal: super::jitter::TemporalHistory,
    pub camera: ViewportCamera,
    pub snapshot: Arc<SceneFrameSnapshot>,
    pub(super) replay: Option<ReplayPlayback>,
    pub(super) surface_size: Option<(u32, u32)>,
    pub(crate) on_models_ready: Option<Box<dyn Fn() + Send>>,
    pub quality: RenderQuality,
    pub(super) targets: Option<OffscreenTargets>,
    /// #50: Flash onset afterimage; survives target reallocation between present and readback sizes.
    pub(super) flash_afterimage: super::post_passes::FlashAfterimage,
    pub(super) surface: Option<NativeViewportSurface>,
    pub last_aspect: f32,
    pub last_aperture: [f32; 4],
    pub elapsed_sec: f32,
    pub(super) framed_map: Option<String>,

    // Per-viewport isolated Wave 2 subsystems
    pub(super) post: PostProcessStack,
    pub(super) exposure_view: Option<super::metering::ExposureView>,
    pub(super) lut_generation: u64,
    pub(super) anim_manager: PlayerAnimManager,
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
    /// POV movement and turn inertia.
    pub(super) vm_motion: ViewmodelMotionState,
    /// Current first-person `muzzle_flash` attachment in world space (unscaled eye-space
    /// anchor for POV muzzle light shading on the viewmodel).
    pub(super) pov_muzzle_world: Option<glam::Mat4>,
    /// Current first-person `muzzle_flash` attachment projected into world-camera FOV for
    /// screen-aligned muzzle flash sprites and tracers.
    pub(super) pov_muzzle_fx_world: Option<crate::fx_gpu::ProjectedMuzzle>,
    /// Current first-person `weapon_eject` / `shell_eject` attachment in FOV-matched world space.
    pub(super) pov_eject_world: Option<crate::fx_gpu::EjectionPort>,
    /// Current held Molotov wick position in world space (light) and FOV-matched FX space (flame).
    pub(super) pov_molotov_wick_world: Option<glam::Vec3>,
    pub(super) pov_molotov_wick_fx_world: Option<glam::Vec3>,
    pub(super) vm_action: ViewmodelActionState,
    /// Last seen `(active item, active weapon entity, alive)` per third-person player for `Deploy`.
    pub(super) third_person_loadout: HashMap<String, (Option<u16>, Option<u64>, bool)>,
    pub(super) action_timers: HashMap<String, (f64, WeaponActionKind)>,
    /// Per-player Dual Berettas shot parity (`true` = next shot uses left pistol).
    pub(super) dual_shot_parity: HashMap<String, bool>,
    pub(super) flinch_timers: HashMap<String, (f64, FlinchZone, FlinchDirection)>,
    /// Tracks which event ticks have already been fed into decals/holes/combat_fx so static frames don't re-emit.
    pub(super) last_emitted_event_tick: f64,
    pub(super) round_decals: RoundDecalHistory,
    /// Previous-frame skinned bone palettes per 3P entity key for temporal motion vectors.
    pub(super) prev_actor_bones: HashMap<u64, Vec<[[f32; 4]; 4]>>,
    pub(super) smoke_fields: SmokeFieldCache,
    /// Cached water frame bind group `(map_generation, opaque_color_view, opaque_depth_view, bg)`.
    pub(super) water_frame_bg_cache:
        Option<(u64, wgpu::TextureView, wgpu::TextureView, wgpu::BindGroup)>,
    /// Cached post-smoke translucent frame bind group `(map_generation, opaque_color_view, opaque_depth_view, smoke_moments_view, bg)`.
    pub(super) smoke_frame_bg_cache: Option<(
        u64,
        wgpu::TextureView,
        wgpu::TextureView,
        wgpu::TextureView,
        wgpu::BindGroup,
    )>,
    /// Cached pre-recorded render bundles for static world opaque depth prepass & color pass.
    pub(super) world_bundles: super::batch_draw::WorldBundleCache,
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
        raw_actor_probes: Option<&Arc<NativeActorProbes>>,
        probes_map_gen: u64,
    ) -> Self {
        let samples = gpu.resolve_sample_count(RenderQuality::default().msaa_samples);
        // Compile per-viewport shader/pipeline subsystems concurrently across CPU cores.
        let (
            (mut post, mut smoke_system),
            ((fire_system, combat_fx), (mut decals, (viewmodel, mut pov_overlay))),
        ) = rayon::join(
            || {
                rayon::join(
                    || PostProcessStack::new_with_format(gpu, output_format),
                    || match sprites {
                        Some(s) => VolumetricSmokeSystem::new(gpu, s),
                        None => VolumetricSmokeSystem::new_procedural(gpu),
                    },
                )
            },
            || {
                rayon::join(
                    || {
                        rayon::join(
                            || match sprites {
                                Some(s) => GroundFireSystem::new(gpu, s, samples),
                                None => GroundFireSystem::new_procedural(gpu, samples),
                            },
                            || match sprites {
                                Some(s) => CombatFxSystem::new(gpu, s, samples),
                                None => CombatFxSystem::new_procedural(gpu, samples),
                            },
                        )
                    },
                    || {
                        rayon::join(
                            || match sprites {
                                Some(s) => WorldDecalSystem::new(gpu, s, samples),
                                None => WorldDecalSystem::new_procedural(gpu, samples),
                            },
                            || {
                                rayon::join(
                                    || ViewmodelRenderer::new(gpu, &pipelines.actor_pbr),
                                    || PovOverlayRenderer::new(gpu, output_format),
                                )
                            },
                        )
                    },
                )
            },
        );
        post.set_resolve_noise(gpu, smoke_system.blue_noise_view());
        smoke_system.set_actor_probes(raw_actor_probes);
        decals.set_actor_probes(raw_actor_probes);
        if let Some(s) = sprites {
            pov_overlay.set_scope_sprites(gpu, s);
        }

        Self {
            camera: ViewportCamera::default(),
            snapshot: Arc::new(SceneFrameSnapshot::default()),
            replay: None,
            surface_size: None,
            on_models_ready: None,
            quality: RenderQuality::default(),
            targets: None,
            flash_afterimage: super::post_passes::FlashAfterimage::default(),
            surface: None,
            last_aspect: 16.0 / 9.0,
            last_aperture: [0.0, 0.0, 1.0, 1.0],
            elapsed_sec: 0.0,
            framed_map: None,
            post,
            temporal: super::jitter::TemporalHistory::default(),
            exposure_view: None,
            lut_generation: 0,
            anim_manager: PlayerAnimManager::new(),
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
            pov_molotov_wick_world: None,
            pov_molotov_wick_fx_world: None,
            vm_action: ViewmodelActionState::default(),
            third_person_loadout: HashMap::new(),
            action_timers: HashMap::new(),
            dual_shot_parity: HashMap::new(),
            flinch_timers: HashMap::new(),
            last_emitted_event_tick: f64::NEG_INFINITY,
            round_decals: RoundDecalHistory::default(),
            prev_actor_bones: HashMap::new(),
            smoke_fields: SmokeFieldCache::default(),
            water_frame_bg_cache: None,
            smoke_frame_bg_cache: None,
            world_bundles: super::batch_draw::WorldBundleCache::default(),
        }
    }

    pub(super) fn ensure_vfx_resources(
        &mut self,
        gpu: &GpuContext,
        samples: u32,
        sprites: Option<&NativeUtilitySprites>,
        sprites_gen: u64,
        raw_actor_probes: Option<&Arc<NativeActorProbes>>,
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
            self.post
                .set_resolve_noise(gpu, self.smoke_system.blue_noise_view());
            if let Some(legs) = self
                .targets
                .as_mut()
                .and_then(|t| t.world_passes.legs.get_mut())
            {
                legs.set_blue_noise(gpu, self.smoke_system.blue_noise_view());
            }
            if let Some(s) = sprites {
                self.pov_overlay.set_scope_sprites(gpu, s);
            }
            self.vfx_sprites_gen = sprites_gen;
        }
        if sprites_changed || samples_changed {
            let (fire_system, (combat_fx, decals)) = rayon::join(
                || match sprites {
                    Some(s) => GroundFireSystem::new(gpu, s, samples),
                    None => GroundFireSystem::new_procedural(gpu, samples),
                },
                || {
                    rayon::join(
                        || match sprites {
                            Some(s) => CombatFxSystem::new(gpu, s, samples),
                            None => CombatFxSystem::new_procedural(gpu, samples),
                        },
                        || match sprites {
                            Some(s) => WorldDecalSystem::new(gpu, s, samples),
                            None => WorldDecalSystem::new_procedural(gpu, samples),
                        },
                    )
                },
            );
            self.fire_system = fire_system;
            self.combat_fx = combat_fx;
            self.decals = decals;
            self.round_decals.invalidate_drawn();
            self.vfx_sample_count = samples;
            gpu.persist_pipeline_cache();
        }
        if sprites_changed || samples_changed || probes_changed {
            self.smoke_system.set_actor_probes(raw_actor_probes);
            self.decals.set_actor_probes(raw_actor_probes);
            self.probes_map_gen = map_gen;
        }
    }

    pub(super) fn reset_transient_combat_state(&mut self) {
        if let Some(replay) = &mut self.replay {
            replay.invalidate();
        }
        self.camera.clear_deaths();
        Arc::make_mut(&mut self.snapshot).resolved_deaths =
            crate::scene::ResolvedDeathFrame::default();
        self.anim_manager.clear();
        self.reset_combat_render_state();
    }

    pub(super) fn reset_combat_render_state(&mut self) {
        // Timeline seek / round change / map switch: snap FSR 3 history (no stale ghost frames).
        self.exposure_view = None;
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
        self.last_emitted_event_tick = f64::NEG_INFINITY;
        self.round_decals.invalidate_drawn();
    }
}
