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

mod actor_prep_scratch;
mod actors_ragdoll;
mod actors_stage;
mod actors_weapons;
mod combat_events;
mod cosmetics;
mod decals_stage;
mod karis_resolve;
mod lifecycle;
mod mount_select;
mod post_readback;
mod render_pass;
mod session;
mod shadows_viewmodel_stage;
mod surface;
mod targets;
#[cfg(test)]
mod tests;
mod types;
mod upscale;
pub(crate) mod jitter;
mod uniforms_stage;
mod vfx_stage;
mod viewmodel_state;

use std::{collections::HashMap, sync::Arc, time::Instant};

use vibe_cs_source_assets::{Cs2AssetStore, NativeUtilitySprites};

use crate::{
    actor_cosmetics_gpu::{ActorCosmeticsCache, GpuCosmeticModel},
    animation_rig::AnimRig,
    gpu::GpuContext,
    map_gpu::GpuMapScene,
    map_lighting_gpu::{BatchVisibilityResult, GpuMapLighting},
    pipelines::PipelineSet,
    scene::{cutaway_clip_plane, is_pov_mode},
    shadows_gpu::{ShadowActorRenderList, ShadowCosmeticDraw, ShadowSystem},
};

use self::{cosmetics::resolve_model_ref_parts, targets::create_offscreen_targets};
pub use self::{
    session::ViewportSession,
    upscale::{FsrMode, UpscalerMethod},
    types::{
        DEFAULT_VIEWPORT_ID, FrameTiming, QualityLevel, RenderQuality, ShadowMode, camera_matrices,
    },
};
#[allow(unused_imports)]
pub(crate) use self::types::ApertureRect;
pub(crate) use self::types::compute_aperture_rect;

/// Core stateful native `wgpu` 3D renderer serving multiple independent [`ViewportSession`]s.
pub struct NativeSceneEngine {
    pub gpu: GpuContext,
    pub pipelines: PipelineSet,
    /// Timing breakdown of the most recent rendered frame.
    pub last_frame_timing: FrameTiming,
    pub map: Option<GpuMapScene>,
    pub map_name: Option<String>,
    pub(super) map_generation: u64,

    // On-demand CS2 VPK store & cached utility sprites
    pub(super) asset_store: Option<Arc<Cs2AssetStore>>,
    pub(super) utility_sprites: Option<Arc<NativeUtilitySprites>>,
    pub(super) utility_sprites_gen: u64,

    // Unified Animgraph2 + Cosmetics PBR actor state
    /// Shared immutable animation rig. `Arc` so per-frame actor evaluation can hold it while
    /// mutating `self` without deep-cloning the whole kit (clips, skeleton, weapon tables) every frame.
    pub(super) anim_rig: Option<Arc<AnimRig>>,
    pub(super) default_ct_agent: Option<GpuCosmeticModel>,
    pub(super) default_t_agent: Option<GpuCosmeticModel>,
    pub(super) default_weapons: HashMap<String, GpuCosmeticModel>,
    pub(super) cosmetics_cache: ActorCosmeticsCache,
    pub(super) fallback_actor_lighting: GpuMapLighting,
    pub(super) actor_frame_uniform_buf: wgpu::Buffer,
    pub(super) actor_bones_buf: wgpu::Buffer,
    pub(super) prev_actor_bones_buf: wgpu::Buffer,
    pub(super) actor_bones_cap: usize,
    pub(super) actor_bones_scratch: Vec<[[f32; 4]; 4]>,
    pub(super) prev_actor_bones_scratch: Vec<[[f32; 4]; 4]>,
    pub(super) actor_prep: actor_prep_scratch::ActorPrepScratch,
    pub(super) actor_motion: crate::post_gpu::ActorMotionPass,
    pub(super) actor_frame_bg: wgpu::BindGroup,
    pub(super) actor_shadow_skin_bg: wgpu::BindGroup,
    pub(super) dummy_depth_view: wgpu::TextureView,
    pub(super) fallback_cube_view: wgpu::TextureView,
    pub(super) actor_samp_repeat: wgpu::Sampler,
    pub(super) actor_samp_clamp: wgpu::Sampler,
    pub(super) actor_samp_shadow: wgpu::Sampler,

    // Dynamic shadow system (dual-cascade CSM + 2x2 local atlas + smoke shadows + 4 combat lights)
    pub(super) shadows: ShadowSystem,

    // Lightweight overlay primitives (selection rings, camera diagnostics, tracer beams)
    pub(super) prim_uniform_buf: wgpu::Buffer,
    pub(super) prim_bg: wgpu::BindGroup,

    pub(super) sessions: HashMap<String, ViewportSession>,
    pub(super) output_format: wgpu::TextureFormat,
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
    /// Renders a single offscreen frame for `viewport_id` through the full Source 2 Vulkan pipeline
    /// and returns `[width_u32_le, height_u32_le, ...tightly_packed_rgba8]`.
    pub fn render_frame_packet_for(
        &mut self,
        viewport_id: &str,
        css_width: u32,
        css_height: u32,
        dt_sec: f32,
    ) -> Vec<u8> {
        let (encoder, output_w, output_h, t_frame_start, t_encode_start, stage_marks) =
            self.encode_full_frame_for(viewport_id, css_width, css_height, dt_sec);
        self.finish_frame_readback(
            encoder,
            viewport_id,
            output_w,
            output_h,
            t_frame_start,
            t_encode_start,
            &stage_marks,
        )
    }

    pub(super) fn encode_full_frame_for(
        &mut self,
        viewport_id: &str,
        css_width: u32,
        css_height: u32,
        dt_sec: f32,
    ) -> (wgpu::CommandEncoder, u32, u32, Instant, Instant, [Instant; 8]) {
        let t_frame_start = Instant::now();
        let mut stage_marks = [t_frame_start; 8];
        let _ = self.ensure_viewport(viewport_id);

        // ── 1. Step camera, compute render/output dimensions, aperture & mode ──
        let (output_w, output_h) = upscale::clamp_viewport_dims(css_width, css_height, 2);

        let (
            render_w,
            render_h,
            samples,
            aperture,
            cam,
            cam_unjit,
            clip_plane,
            quality,
            elapsed_sec,
            is_pov,
            camera_mode,
        ) = {
            let session = self.sessions.get_mut(viewport_id).expect("session exists");
            session.elapsed_sec += dt_sec;
            let _ = session.camera.step_damping(dt_sec);

            let (render_w, render_h) = session.quality.render_dims(output_w, output_h);
            let samples = self.gpu.resolve_sample_count(session.quality.effective_msaa_samples());

            let aperture = compute_aperture_rect(
                session.camera.mode,
                render_w,
                render_h,
                session.snapshot.camera_aspect_ratio,
            );
            session.last_aspect = aperture.scene_aspect;
            session.last_aperture = aperture.uv;

            let mut cam = session.camera.matrices(aperture.scene_aspect);
            let cam_unjit = cam;
            if session.quality.temporal_upscaler_active() {
                let key = jitter::HistoryKey {
                    eye: cam.eye,
                    forward: cam.forward,
                    dims: [render_w, render_h, output_w, output_h],
                    map_generation: self.map_generation,
                    view_tag: session.camera.mode as u64,
                };
                let vp_px = [aperture.vp_w, aperture.vp_h];
                let ratio = session.quality.upscale_ratio();
                let frame = session.temporal.begin_frame(&mut cam, key, vp_px, ratio);
                if frame.reset_history {
                    session.viewmodel.reset_motion_history();
                }
            } else {
                session.temporal.clear();
            }
            let clip_plane = cutaway_clip_plane(&session.snapshot, session.camera.mode);
            let is_pov = is_pov_mode(session.camera.mode, &session.snapshot);
            (
                render_w,
                render_h,
                samples,
                aperture,
                cam,
                cam_unjit,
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
        self.sync_viewport_resources(viewport_id, render_w, render_h, output_w, output_h, samples);

        // Clone snapshot out (lightweight per-frame struct) so we can freely borrow engine & session.
        let snapshot = self
            .sessions
            .get(viewport_id)
            .expect("session exists")
            .snapshot
            .clone();

        stage_marks[1] = Instant::now();

        // ── 2. Update Map Dynamic Props, Local Lights & VXVS PVS + Frustum Visibility ──
        if let Some(map) = &mut self.map {
            map.apply_dynamic_props(&self.gpu.queue, &snapshot.dynamic_props, elapsed_sec);
            map.lighting
                .update_local_lights(&self.gpu.queue, cam.eye, cam_unjit.view_proj);
            let culled = map
                .visibility
                .cull(cam_unjit.view_proj, cam.eye, Some(clip_plane));
            for batch in &mut map.world_batches {
                if let Some(res) = culled.get(batch.batch_index) {
                    batch
                        .material
                        .update_fade_opacity(&self.gpu.queue, res.fade_opacity);
                }
            }
        }

        stage_marks[2] = Instant::now();

        // ── 3. Timeline Sync, Animgraph2, Ragdolls, Cosmetics, and MDAT Extraction ──
        let mut actors = self.prepare_actors_stage(viewport_id, &snapshot, camera_mode);

        stage_marks[3] = Instant::now();
        // ── 4. Step Volumetric Smoke, Ground Fire, Combat FX & World Decals ──
        let vfx = self.prepare_vfx_stage(
            viewport_id,
            &snapshot,
            &actors.player_muzzle_transforms,
            &mut actors.emitted_mag_drops,
            actors.is_new_events_window,
            actors.round_changed,
            actors.seeked_back,
            elapsed_sec,
            dt_sec,
        );

        stage_marks[4] = Instant::now();
        // ── 5. Prepare Dynamic Shadows (Dual-Cascade CSM + 2x2 Local Atlas + Smoke + 4 Point Lights) ──
        let lighting = self.extract_map_lighting();
        // Shadows/CSM fit use the unjittered camera so FSR 3 jitter never shimmers shadow texels.
        self.prepare_shadows_stage(
            &cam_unjit,
            &lighting,
            quality,
            clip_plane,
            &actors.dynamic_casters,
            &vfx,
        );

        stage_marks[5] = Instant::now();
        // ── 6. Prepare POV First-Person Viewmodel (1024px FP arms + 2048px FP weapon) ──
        let vm = self.prepare_viewmodel_stage(
            viewport_id,
            &snapshot,
            camera_mode,
            is_pov,
            &cam,
            aperture,
            &lighting,
            elapsed_sec,
            dt_sec,
        );

        stage_marks[6] = Instant::now();

        // ── 7. Upload Frame Uniforms (Map Full, Water, Skybox, Actors, Primitives, Ropes, Sky FX) ──
        let draw_prep = self.prepare_frame_uniforms_and_vfx(
            viewport_id,
            &snapshot,
            camera_mode,
            &cam,
            aperture,
            &lighting,
            quality,
            clip_plane,
            render_w,
            render_h,
            samples,
            elapsed_sec,
        );

        // ── 8. Encode Full Native Vulkan Frame into Single CommandEncoder ──
        let t_encode_start = Instant::now();
        stage_marks[7] = t_encode_start;
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("vibe-cs-full-frame-encoder"),
            });

        {
            // Resolve borrowed cosmetic draw list once for shadow & color passes (disjoint from self.shadows).
            let shadow_cosmetic_draws: Vec<ShadowCosmeticDraw<'_>> = actors
                .queued_draws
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

            // Pass 0a: Dual-Cascade Sun CSM + 2x2 Local Shadow Atlas (borrows `self.shadows` mutably).
            let actor_shadow_list = (!shadow_cosmetic_draws.is_empty()).then_some(
                ShadowActorRenderList {
                    draws: &shadow_cosmetic_draws,
                    skin_bg: &self.actor_shadow_skin_bg,
                },
            );
            self.shadows
                .render_map_shadows(&mut encoder, self.map.as_ref(), actor_shadow_list);

            let world_vis_ranges: &[BatchVisibilityResult] = self
                .map
                .as_ref()
                .map_or(&[], |m| m.visibility.last_results());
            self.encode_shadow_and_opaque_passes(
                &mut encoder,
                viewport_id,
                aperture,
                render_w,
                render_h,
                samples,
                is_pov,
                vm.pov_arms_ref.as_ref(),
                vm.pov_wpn_ref.as_ref(),
                world_vis_ranges,
                &shadow_cosmetic_draws,
                &draw_prep,
            );
            self.encode_transparent_and_fire_bloom(
                &mut encoder,
                viewport_id,
                aperture,
                render_w,
                render_h,
                samples,
                quality,
                world_vis_ranges,
                &shadow_cosmetic_draws,
                &draw_prep,
            );
        }

        let encoder = self.encode_smoke_post_and_overlay(
            encoder,
            viewport_id,
            &cam,
            aperture,
            clip_plane,
            &lighting,
            quality,
            render_w,
            render_h,
            output_w,
            output_h,
            samples,
            elapsed_sec,
            dt_sec,
            is_pov,
            &actors.queued_draws,
            vm.pov_arms_ref.as_ref(),
            vm.pov_wpn_ref.as_ref(),
            &vm.pov_overlay_state,
        );
        self.actor_prep.recycle(actors);
        (encoder, output_w, output_h, t_frame_start, t_encode_start, stage_marks)
    }

    fn sync_viewport_resources(
        &mut self,
        viewport_id: &str,
        render_w: u32,
        render_h: u32,
        output_w: u32,
        output_h: u32,
        samples: u32,
    ) {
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

    /// Convenience wrapper rendering the default viewport session.
    pub fn render_frame_packet(&mut self, css_width: u32, css_height: u32, dt_sec: f32) -> Vec<u8> {
        self.render_frame_packet_for(DEFAULT_VIEWPORT_ID, css_width, css_height, dt_sec)
    }
}
