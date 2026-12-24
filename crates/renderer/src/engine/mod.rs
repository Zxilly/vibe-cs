//! Unified native Vulkan/DX12 `wgpu` rendering engine wiring Source 2 map lighting, shadows,
//! Animgraph2/cosmetics PBR actors, volumetric smoke/fire/FX/decals, and CS2 post-processing.
//! Serves multiple independent [`ViewportSession`]s over one shared GPU scene and cosmetic cache.

mod actor_prep_scratch;
mod actors_ragdoll;
mod actors_stage;
mod actors_weapons;
mod batch_draw;
mod combat_events;
mod cosmetics;
mod decals_stage;
mod depth_prepass;
mod depth_pyramid;
mod headless;
pub(crate) mod jitter;
mod karis_resolve;
mod lifecycle;
mod metering;
mod mount_select;
mod pass_trace;
mod post_passes;
mod post_readback;
mod primitive_uniforms;
mod render_pass;
pub(crate) mod replay_playback;
mod round_decals;
mod session;
mod shadows_viewmodel_stage;
mod smoke_fields;
mod snapshot_ingest;
mod surface;
mod targets;
#[cfg(test)]
mod tests;
mod types;
mod uniforms_stage;
mod upscale;
mod vfx_stage;
mod viewmodel_pass;
mod viewmodel_state;
mod viewport_resources;
mod world_passes;

use std::{collections::HashMap, sync::Arc, time::Instant};

use vibe_cs_source_assets::{Cs2AssetStore, NativeUtilitySprites};

use crate::{
    actor_cosmetics_gpu::{
        ActorCosmeticsCache, AsyncCosmeticsLoader, GpuCosmeticModel, MAX_COSMETIC_UPLOADS_PER_FRAME,
    },
    animation_rig::AnimRig,
    gpu::GpuContext,
    map_gpu::GpuMapScene,
    map_lighting_gpu::{BatchVisibilityResult, GpuMapLighting},
    pipelines::PipelineSet,
    ragdoll::RagdollPhysicsSpec,
    scene::{cutaway_clip_plane, is_pov_mode},
    shadows_gpu::{ShadowActorRenderList, ShadowCosmeticDraw, ShadowSystem},
};

use self::cosmetics::resolve_model_ref_parts;
pub(crate) use self::types::compute_aperture_rect;
pub use self::{
    session::ViewportSession,
    types::{
        DEFAULT_VIEWPORT_ID, FrameTiming, QualityLevel, RenderQuality, ShadowMode, camera_matrices,
    },
    upscale::{FsrMode, UpscalerMethod},
    world_passes::{CharacterDecalDraw, ParticleCasters, WaterSmoke, WorldFrameInputs},
};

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
    pub(super) ao_proxies: crate::post_gpu::AoProxies,
    pub(super) ct_ragdoll_physics: Option<RagdollPhysicsSpec>,
    pub(super) t_ragdoll_physics: Option<RagdollPhysicsSpec>,
    pub(super) default_ct_agent: Option<GpuCosmeticModel>,
    pub(super) default_t_agent: Option<GpuCosmeticModel>,
    pub(super) default_weapons: HashMap<String, GpuCosmeticModel>,
    pub(super) cosmetics_cache: ActorCosmeticsCache,
    pub(super) async_cosmetics: AsyncCosmeticsLoader,
    pub(crate) cosmetics_ready: bool,
    pub(super) cosmetics_managed: bool,
    pub(super) sync_cosmetic_loads: bool,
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
    pub(super) fallback_cube_view: wgpu::TextureView,
    pub(super) actor_samp_repeat: wgpu::Sampler,
    pub(super) actor_samp_clamp: wgpu::Sampler,

    // Dynamic shadow system (dual-cascade CSM + 2x2 local atlas + smoke shadows + 4 combat lights)
    pub(super) shadows: ShadowSystem,

    // Lightweight overlay primitives (selection rings, camera diagnostics, tracer beams)
    prim_uniforms: primitive_uniforms::PrimitiveUniformBuffer,
    pub(super) prim_opaque_vb: Option<wgpu::Buffer>,
    pub(super) prim_opaque_cap: usize,
    pub(super) prim_alpha_vb: Option<wgpu::Buffer>,
    pub(super) prim_alpha_cap: usize,

    pub(super) sessions: HashMap<String, ViewportSession>,
    pub(super) output_format: wgpu::TextureFormat,
    pass_trace: pass_trace::PassTrace,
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
    ) -> (
        wgpu::CommandEncoder,
        u32,
        u32,
        Instant,
        Instant,
        [Instant; 8],
    ) {
        self.encode_frame(viewport_id, css_width, css_height, dt_sec, false)
    }

    pub(super) fn encode_frame(
        &mut self,
        viewport_id: &str,
        css_width: u32,
        css_height: u32,
        dt_sec: f32,
        live_present: bool,
    ) -> (
        wgpu::CommandEncoder,
        u32,
        u32,
        Instant,
        Instant,
        [Instant; 8],
    ) {
        self.encode_world_frame(
            viewport_id,
            css_width,
            css_height,
            dt_sec,
            live_present,
            &WorldFrameInputs::default(),
        )
    }

    fn encode_world_frame(
        &mut self,
        viewport_id: &str,
        css_width: u32,
        css_height: u32,
        dt_sec: f32,
        live_present: bool,
        world: &WorldFrameInputs<'_>,
    ) -> (
        wgpu::CommandEncoder,
        u32,
        u32,
        Instant,
        Instant,
        [Instant; 8],
    ) {
        let t_frame_start = Instant::now();
        let _ = self.ensure_viewport(viewport_id);
        self.refresh_replay_snapshot(viewport_id, t_frame_start, live_present);
        if self.prime_flash_afterimage(viewport_id) {
            // #50: The flash onset is drawn once, never shown, and only fills the afterimage.
            // Keep this hidden priming frame out of the optional capture trace.
            self.pass_trace.skip_next_frame();
            let (encoder, ..) = self.encode_world_frame_body(
                viewport_id,
                css_width,
                css_height,
                0.0,
                &WorldFrameInputs::default(),
                Instant::now(),
            );
            self.gpu.queue.submit([encoder.finish()]);
            self.resume_after_flash_prime(viewport_id);
        }
        self.encode_world_frame_body(
            viewport_id,
            css_width,
            css_height,
            dt_sec,
            world,
            t_frame_start,
        )
    }

    /// Draws the snapshot already ingested for `viewport_id`; never samples the replay.
    fn encode_world_frame_body(
        &mut self,
        viewport_id: &str,
        css_width: u32,
        css_height: u32,
        dt_sec: f32,
        world: &WorldFrameInputs<'_>,
        t_frame_start: Instant,
    ) -> (
        wgpu::CommandEncoder,
        u32,
        u32,
        Instant,
        Instant,
        [Instant; 8],
    ) {
        let mut stage_marks = [t_frame_start; 8];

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
            if dt_sec > 0.0 {
                session.camera.step_damping(dt_sec);
            }

            let (render_w, render_h) = session.quality.render_dims(output_w, output_h);
            let samples = self
                .gpu
                .resolve_sample_count(session.quality.effective_msaa_samples());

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

        // The host drains on worker notification. A headless engine without
        // a command pump processes completed loads at its next explicit frame.
        if !self.cosmetics_managed {
            self.drain_ready_cosmetics(MAX_COSMETIC_UPLOADS_PER_FRAME);
        }

        // Sync per-viewport offscreen targets, VFX sprite resources, 3D LUT, and viewmodel sky cube.
        self.sync_viewport_resources(viewport_id, render_w, render_h, output_w, output_h, samples);

        // O(1) Arc handle clone (zero per-frame heap copies of players/events/smoke fields).
        let snapshot = Arc::clone(
            &self
                .sessions
                .get(viewport_id)
                .expect("session exists")
                .snapshot,
        );
        // Replay-authored world animation must be a function of the Demo clock rather than the
        // number of render calls since the viewport was created. The latter is intentionally kept
        // for temporal post/VFX state, while sky, ambient emitters, foliage wind and untracked
        // rotating map props need a stable same-tick phase for capture and seek reproducibility.
        let world_time_sec = if snapshot.tick.is_finite()
            && snapshot.tick_rate.is_finite()
            && snapshot.tick_rate > 0.0
        {
            (snapshot.tick / snapshot.tick_rate) as f32
        } else {
            elapsed_sec
        };

        self.pass_trace.begin_frame(pass_trace::FrameInput {
            viewport_id,
            map: self.map_name.as_deref(),
            tick: snapshot.tick,
            tick_rate: snapshot.tick_rate,
            render_size: [render_w, render_h],
            output_size: [output_w, output_h],
            samples,
            camera_mode: format!("{camera_mode:?}"),
            cam: &cam,
        });
        self.pass_trace.mark("frame.begin");

        stage_marks[1] = Instant::now();

        // ── 2. Update Map Dynamic Props, Local Lights & VXVS PVS + Frustum Visibility ──
        if let Some(map) = &mut self.map {
            map.apply_dynamic_props(&self.gpu.queue, &snapshot.dynamic_props, world_time_sec);
            let cull_key = (
                [
                    cam.eye.x.to_bits(),
                    cam.eye.y.to_bits(),
                    cam.eye.z.to_bits(),
                ],
                cam_unjit
                    .view_proj
                    .to_cols_array_2d()
                    .map(|c| c.map(f32::to_bits)),
                clip_plane.map(f32::to_bits),
            );
            if map.last_cull_key != Some(cull_key) {
                map.lighting
                    .update_local_lights(&self.gpu.queue, cam.eye, cam_unjit.view_proj);
                let culled = map
                    .visibility
                    .cull(cam_unjit.view_proj, cam.eye, Some(clip_plane));
                for batch in &mut map.world_batches {
                    if map
                        .batch_has_distance_fade
                        .get(batch.batch_index)
                        .copied()
                        .unwrap_or(false)
                        && let Some(res) = culled.get(batch.batch_index)
                    {
                        batch
                            .material
                            .update_fade_opacity(&self.gpu.queue, res.fade_opacity);
                    }
                }
                map.water_in_view =
                    map.has_water && map.water_intersects_frustum(cam_unjit.view_proj);
                map.last_cull_key = Some(cull_key);
                map.cull_epoch = map.cull_epoch.wrapping_add(1);
            }
        }

        stage_marks[2] = Instant::now();

        // ── 3. Timeline Sync, Animgraph2, Ragdolls, Cosmetics, and MDAT Extraction ──
        let mut actors = self.prepare_actors_stage(viewport_id, &snapshot, camera_mode);

        stage_marks[3] = Instant::now();
        // ── 4. Prepare POV First-Person Viewmodel (1024px FP arms + 2048px FP weapon) ──
        // Resolve this frame's attachments before sampling flashes and tracers.
        let lighting = self.extract_map_lighting();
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

        stage_marks[4] = Instant::now();
        // ── 5. Step Volumetric Smoke, Ground Fire, Combat FX & World Decals ──
        let point_lights = self.prepare_vfx_stage(
            viewport_id,
            &snapshot,
            snapshot.tick,
            &actors.player_muzzle_transforms,
            &mut actors.emitted_mag_drops,
            world_time_sec,
        );

        stage_marks[5] = Instant::now();
        // Stage 6: dynamic shadows (CSM + local atlas + smoke + point lights).
        self.prepare_shadows_stage(
            viewport_id,
            &cam_unjit,
            &lighting,
            quality,
            clip_plane,
            &actors.dynamic_casters,
            &point_lights,
        );

        stage_marks[6] = Instant::now();

        // ── 7. Upload Frame Uniforms (Map Full, Water, Skybox, Actors, Primitives, Ropes, Sky FX) ──
        let legs = crate::viewmodel_gpu::FirstPersonLegsParams::new(
            cam.forward.y,
            world.legs_fade,
            world.disable_legs_distortion,
        );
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
            world_time_sec,
            legs,
        );
        self.prepare_fire_heat_haze(viewport_id);
        let run_depth_prepass = self.prepare_frame_sao(
            viewport_id,
            cam.proj,
            cam.view_proj,
            clip_plane,
            aperture,
            quality,
        );
        let t_encode_start = Instant::now();
        stage_marks[7] = t_encode_start;
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("vibe-cs-full-frame-encoder"),
            });

        {
            let resolve = |model: &types::ModelRef| {
                resolve_model_ref_parts(
                    self.default_ct_agent.as_ref(),
                    self.default_t_agent.as_ref(),
                    &self.default_weapons,
                    &self.cosmetics_cache,
                    model,
                )
            };
            let resolve_draw = |q: &types::QueuedCosmetic| {
                resolve(&q.model).map(|model| ShadowCosmeticDraw {
                    live_player_origin: q.live_player_origin,
                    model,
                    base_slot: q.base_slot,
                })
            };
            // The three world ranges cast into the same maps. Only the first two
            // ranges participate in world rendering and first-person legs.
            let mut shadow_cosmetic_draws = Vec::with_capacity(
                actors.queued_draws.len()
                    + actors.local_pov_legs.len()
                    + actors.local_pov_weapons.len()
                    + 2,
            );
            shadow_cosmetic_draws.extend(actors.queued_draws.iter().filter_map(resolve_draw));
            let world_end = shadow_cosmetic_draws.len();
            shadow_cosmetic_draws.extend(actors.local_pov_legs.iter().filter_map(resolve_draw));
            let legs_end = shadow_cosmetic_draws.len();
            shadow_cosmetic_draws.extend(actors.local_pov_weapons.iter().filter_map(resolve_draw));
            let actors_end = shadow_cosmetic_draws.len();

            let session = self.sessions.get_mut(viewport_id).expect("session exists");
            let viewmodel = &mut session.viewmodel;
            if viewmodel.visible {
                for (model_ref, base_slot) in [
                    (vm.pov_arms_ref.as_ref(), viewmodel.arms_base_slot),
                    (vm.pov_wpn_ref.as_ref(), viewmodel.weapon_base_slot),
                ] {
                    if let Some(model) = model_ref.and_then(resolve) {
                        shadow_cosmetic_draws.push(ShadowCosmeticDraw {
                            live_player_origin: None,
                            model,
                            base_slot,
                        });
                    }
                }
            }

            // Keep eye-space draws out of the world cascades and the local atlas.
            self.pass_trace.mark("shadow-map");
            let (world_draws, viewmodel_draws) = shadow_cosmetic_draws.split_at(actors_end);
            let actor_shadow_list = (!world_draws.is_empty()).then_some(ShadowActorRenderList {
                draws: world_draws,
                skin_bg: &self.actor_shadow_skin_bg,
            });
            let viewmodel_shadow_list =
                (!viewmodel_draws.is_empty()).then(|| ShadowActorRenderList {
                    draws: viewmodel_draws,
                    skin_bg: viewmodel
                        .shadow_skin_bind_group(&self.gpu.device, self.shadows.actor_skin_bgl()),
                });
            self.shadows.render_map_shadows(
                &mut encoder,
                self.map.as_ref(),
                actor_shadow_list,
                viewmodel_shadow_list,
                &session.smoke_system,
            );

            let world_vis_ranges: &[BatchVisibilityResult] = self
                .map
                .as_ref()
                .map_or(&[], |m| m.visibility.last_results());
            self.encode_world_passes(
                &mut encoder,
                viewport_id,
                aperture,
                &cam,
                world,
                &shadow_cosmetic_draws[world_end..legs_end],
                run_depth_prepass,
                world_vis_ranges,
                &shadow_cosmetic_draws[..world_end],
                &draw_prep,
            );
            self.pass_trace.mark("world");
            self.encode_water_and_pre_smoke_vfx(
                &mut encoder,
                viewport_id,
                aperture,
                samples,
                run_depth_prepass,
                world_vis_ranges,
                &shadow_cosmetic_draws[..world_end],
                &draw_prep,
            );
            self.pass_trace.mark("transparent-vfx");
        }

        self.pass_trace.mark("smoke-post-overlay");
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
        self.pass_trace.mark("frame.encoded");
        self.pass_trace.finish_frame();
        self.actor_prep = actors;
        (
            encoder,
            output_w,
            output_h,
            t_frame_start,
            t_encode_start,
            stage_marks,
        )
    }

    /// Convenience wrapper rendering the default viewport session.
    pub fn render_frame_packet(&mut self, css_width: u32, css_height: u32, dt_sec: f32) -> Vec<u8> {
        self.render_frame_packet_for(DEFAULT_VIEWPORT_ID, css_width, css_height, dt_sec)
    }
}
