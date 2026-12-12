//! Stage 8b: transparent/VFX passes, volumetric smoke, POV viewmodel, post stack, readback, and PNG export.

use std::time::Instant;

use crate::{
    camera::CameraMatrices,
    map_lighting_gpu::BatchVisibilityResult,
    post_gpu::{DEFAULT_FULL_SCREEN_GAMMA, DynamicMotionPass, PostProcessInputs, PostProcessOptions},
    shadows_gpu::ShadowCosmeticDraw,
    smoke_gpu::SmokeRenderParams,
    viewmodel_gpu::PovOverlayState,
};

use super::{
    NativeSceneEngine,
    cosmetics::resolve_model_ref_parts,
    render_pass::{BatchFilter, draw_cosmetic_actors, draw_extended_batch_list},
    shadows_viewmodel_stage::MapLightingSummary,
    types::{ApertureRect, FrameTiming, ModelRef, QueuedCosmetic, RenderQuality},
    uniforms_stage::FrameDrawPrep,
};

impl NativeSceneEngine {
    pub(super) fn prepare_fire_heat_haze(&mut self, viewport_id: &str) {
        let session = self.sessions.get_mut(viewport_id).expect("session exists");
        if session.fire_system.has_heat_haze() {
            let targets = session.targets.as_ref().expect("targets initialized");
            // Pass 3 attaches this depth read-only. Haze samples it at the native sample count.
            session.fire_system.prepare_heat_haze(
                &self.gpu.device,
                &self.gpu.queue,
                &targets.opaque_color_view,
                &targets.depth_view,
            );
        }
    }

    /// Encodes Pass 3 (water, transparent world, transparent actor lenses, ground fire, combat FX, alpha prims)
    /// and Pass 3b (isolated quarter-res smoke-occluded fire bloom target).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_transparent_and_fire_bloom<'a>(
        &'a self,
        encoder: &mut wgpu::CommandEncoder,
        viewport_id: &str,
        aperture: ApertureRect,
        render_w: u32,
        render_h: u32,
        samples: u32,
        quality: RenderQuality,
        world_vis_ranges: &'a [BatchVisibilityResult],
        shadow_cosmetic_draws: &'a [ShadowCosmeticDraw<'a>],
        draw_prep: &'a FrameDrawPrep,
    ) {
        let map_variant = self.pipelines.map_full.variant(samples);
        let prim_variant = self.pipelines.variant(samples);
        let probes = self
            .map
            .as_ref()
            .map_or(&self.fallback_actor_lighting.lighting_bg, |m| &m.lighting.lighting_bg);
        let shadow_bg = self.shadows.bind_group();

        let session = self.sessions.get(viewport_id).expect("session exists");
        let targets = session
            .targets
            .as_ref()
            .expect("offscreen targets initialized");
        let hdr_view = targets
            .msaa_hdr_view
            .as_ref()
            .unwrap_or(&targets.resolve_hdr_view);

        // Pass 3: Water + Transparent/Glass World + Transparent Actor Lenses + Ground Fire + Combat FX + Primitives.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("hdr-transparent-vfx-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: hdr_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                // Haze samples the read-only depth attachment at any sample count.
                // Fire sprites and combat FX also sample it directly at 1x.
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.depth_view,
                    depth_ops: None,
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
                if draw_prep.has_water_bg
                    && let Some((_, _, _, wbg)) = &session.water_frame_bg_cache
                {
                    draw_extended_batch_list(
                        &mut pass,
                        map_variant,
                        wbg,
                        &map.lighting.lighting_bg,
                        shadow_bg,
                        &map.world_batches,
                        Some(world_vis_ranges),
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
                    Some(world_vis_ranges),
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
                    particles.render(
                        &mut pass, &self.pipelines.map_full, samples, &self.gpu.device,
                        &targets.depth_view,
                    );
                }
            }

            // Blended / additive actor sub-meshes (glass scopes & lenses).
            if !shadow_cosmetic_draws.is_empty() {
                draw_cosmetic_actors(
                    &mut pass,
                    &self.pipelines.actor_pbr,
                    &self.actor_frame_bg,
                    probes,
                    shadow_bg,
                    shadow_cosmetic_draws,
                    samples,
                    true,
                );
            }

            // Ground Fire (CT Incendiary + T Molotov) & Combat FX (muzzle flash, casings, blood, grenades, C4 LED).
            session.fire_system.render_heat_haze(&mut pass);
            session.fire_system.render(&mut pass);
            session.combat_fx.render_translucent(&mut pass);

            if draw_prep.alpha_vert_count > 0
                && let Some(vb) = &self.prim_alpha_vb
            {
                pass.set_pipeline(&prim_variant.prim_alpha);
                pass.set_bind_group(0, &self.prim_uniforms.bind_group, &[]);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.draw(0..draw_prep.alpha_vert_count, 0..1);
            }
        }

        targets.resolve_msaa_hdr(encoder);

        // Pass 3b: Isolated effects bloom and the temporal fire reactive mask.
        let has_fire_reactive = (quality.bloom_enabled || quality.temporal_upscaler_active())
            && !session.fire_system.particles().is_empty();
        let ambient_bloom = self.map.as_ref().and_then(|map| map.ambient_particles.as_ref())
            .filter(|particles| quality.bloom_enabled && particles.has_effects_bloom());
        if has_fire_reactive || ambient_bloom.is_some() {
            let (fb_w, fb_h) = (targets.fire_bloom_width, targets.fire_bloom_height);
            let (scale_x, scale_y) = (fb_w as f32 / render_w as f32, fb_h as f32 / render_h as f32);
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
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            pass.set_viewport(bvp_x as f32, bvp_y as f32, bvp_w as f32, bvp_h as f32, 0.0, 1.0);
            pass.set_scissor_rect(bvp_x, bvp_y, bvp_w, bvp_h);
            session.fire_system.render_bloom_isolated(&mut pass);
            if let Some(particles) = ambient_bloom {
                let x = aperture.vp_w as f32 / bvp_w as f32;
                let y = aperture.vp_h as f32 / bvp_h as f32;
                particles.render_effects_bloom(
                    &self.gpu.device,
                    &mut pass,
                    &self.pipelines.map_full,
                    samples,
                    &targets.depth_view,
                    [x, y, aperture.vp_x as f32 - bvp_x as f32 * x,
                        aperture.vp_y as f32 - bvp_y as f32 * y],
                );
            }
        }
    }

    /// Encodes Pass 4 (volumetric smoke), Pass 4b (POV viewmodel color), Pass 5 (post stack),
    /// and Pass 6 (POV optics/flash overlay) into `encoder`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_smoke_post_and_overlay(
        &mut self,
        mut encoder: wgpu::CommandEncoder,
        viewport_id: &str,
        cam: &CameraMatrices,
        aperture: ApertureRect,
        clip_plane: [f32; 4],
        lighting: &MapLightingSummary,
        quality: RenderQuality,
        render_w: u32,
        render_h: u32,
        output_w: u32,
        output_h: u32,
        samples: u32,
        elapsed_sec: f32,
        dt_sec: f32,
        is_pov: bool,
        queued_draws: &[QueuedCosmetic],
        pov_arms_ref: Option<&ModelRef>,
        pov_wpn_ref: Option<&ModelRef>,
        pov_overlay_state: &PovOverlayState,
    ) -> wgpu::CommandEncoder {
        // Pass 4: Volumetric 32^3 Smoke Raymarch & Bilateral Depth-Aware Resolve onto `resolve_hdr_view`.
        {
            // Smoke raymarch uses the unjittered camera (stable volumetrics under FSR 3 jitter).
            let smoke_vp = self
                .sessions
                .get(viewport_id)
                .and_then(|s| s.temporal.current)
                .map_or(cam.view_proj, |f| f.unjittered_view_proj);
            let (point_pos_radius, point_color_intensity, point_light_count) =
                self.shadows.dynamic_point_light_uniforms();
            let smoke_params = SmokeRenderParams {
                inv_view_proj: smoke_vp.inverse(),
                eye_pos: cam.eye,
                sun_dir: lighting.sun_dir,
                sun_color: lighting.sun_color,
                sky_color: lighting.sky_color,
                ground_color: lighting.ground_color,
                z_near: 4.0,
                z_far: 24_000.0,
                time_sec: elapsed_sec,
                full_width: render_w,
                full_height: render_h,
                point_pos_radius,
                point_color_intensity,
                point_light_count,
            };
            let session = self.sessions.get_mut(viewport_id).expect("session exists");
            let targets = session.targets.as_ref().expect("targets initialized");
            session.smoke_system.render(
                &self.gpu.device,
                &self.gpu.queue,
                &mut encoder,
                &smoke_params,
                targets.sampled_depth_view(),
                &targets.resolve_hdr_view,
                self.shadows.bind_group(),
            );
        }

        if is_pov {
            self.encode_viewmodel_and_muzzle(
                &mut encoder, viewport_id, aperture, pov_arms_ref, pov_wpn_ref,
            );
        }

        // Pass 5: Full Multi-Pass Post-Processing Stack + per-object actor/viewmodel motion vectors.
        {
            let resolve = |r: &ModelRef| {
                resolve_model_ref_parts(
                    self.default_ct_agent.as_ref(),
                    self.default_t_agent.as_ref(),
                    &self.default_weapons,
                    &self.cosmetics_cache,
                    r,
                )
            };
            let actor_motion_draws: Vec<_> = queued_draws
                .iter()
                .filter_map(|q| resolve(&q.model).map(|m| (m, q.base_slot)))
                .collect();
            let vm_arms = is_pov.then_some(pov_arms_ref).flatten().and_then(resolve);
            let vm_wpn = is_pov.then_some(pov_wpn_ref).flatten().and_then(resolve);
            let actor_motion = &self.actor_motion;
            let gpu = &self.gpu;
            let cur_bones_buf = &self.actor_bones_buf;
            let prev_bones_buf = &self.prev_actor_bones_buf;

            let eye_source = [cam.eye.x, -cam.eye.z, cam.eye.y];
            let post_effects = self.map.as_ref().map_or_else(Default::default, |map| {
                vibe_cs_source_assets::blend_post_volumes(&map.post_volumes, eye_source)
            });
            let session = self.sessions.get_mut(viewport_id).expect("session exists");
            let has_fire_particles = !session.fire_system.particles().is_empty();
            let has_ambient_bloom = self.map.as_ref()
                .and_then(|map| map.ambient_particles.as_ref())
                .is_some_and(crate::map_lighting_gpu::GpuAmbientParticles::has_effects_bloom);
            let has_effects_bloom = quality.bloom_enabled && (has_fire_particles || has_ambient_bloom);
            let has_fire_reactive =
                (quality.bloom_enabled || quality.temporal_upscaler_active()) && has_fire_particles;
            let targets = session.targets.as_ref().expect("targets initialized");
            let post_inputs = PostProcessInputs {
                hdr_view: &targets.resolve_hdr_view,
                depth_view: &targets.depth_view,
                depth_multisampled: samples > 1,
                render_width: render_w,
                render_height: render_h,
                output_width: output_w,
                output_height: output_h,
                tonemap: lighting.tonemap,
                exposure: lighting.exposure_params,
                bloom: lighting.bloom,
                quality,
                aperture: aperture.uv,
                letterbox_enabled: aperture.letterboxed,
                dt_seconds: dt_sec,
                reset_history: false,
                fade_color: [0.0; 4],
                fade_mode: 0.0,
                color_correction_default_weight: 1.0 - post_effects.color_correction_weight,
            };
            let post_options = PostProcessOptions {
                full_screen_gamma: DEFAULT_FULL_SCREEN_GAMMA,
                fire_bloom_view: has_effects_bloom.then_some(&targets.fire_bloom_view),
                reactive_fire_view: has_fire_reactive.then_some(&targets.fire_bloom_view),
                reactive_smoke_view: session.smoke_system.active_color_view(),
                vm_depth_view: (is_pov && session.viewmodel.visible)
                    .then_some(&targets.vm_depth_view),
            };
            let temporal_frame = session.temporal.current;
            let vm_motion = session.viewmodel.motion_state();
            let vm_draws: Vec<_> = vm_arms
                .into_iter()
                .map(|m| (m, session.viewmodel.arms_base_slot))
                .chain(vm_wpn.into_iter().map(|m| (m, session.viewmodel.weapon_base_slot)))
                .collect();
            let vp_px = (aperture.vp_x, aperture.vp_y, aperture.vp_w, aperture.vp_h);
            session.post.set_fsr3_frame(temporal_frame);
            session.post.execute_with_options_and_motion(
                &mut encoder,
                &gpu.queue,
                &post_inputs,
                &post_options,
                &targets.output_view,
                |enc, motion_view| {
                    let Some(frame) = temporal_frame else { return };
                    actor_motion.encode(&gpu.device, &gpu.queue, enc, &DynamicMotionPass {
                        label: "actor-motion-3p",
                        cur_vp_jittered: cam.view_proj,
                        cur_vp_unjittered: frame.unjittered_view_proj,
                        prev_vp_unjittered: frame.prev_unjittered_view_proj,
                        aperture: aperture.uv,
                        clip_plane,
                        viewport_px: vp_px,
                        cur_bones: cur_bones_buf,
                        prev_bones: prev_bones_buf,
                        depth_view: &targets.depth_view,
                        motion_view,
                        use_vm_slot: false,
                    }, &actor_motion_draws);
                    if let Some((vm_cur, vm_prev, vm_proj, vm_prev_proj)) = vm_motion {
                        actor_motion.encode(&gpu.device, &gpu.queue, enc, &DynamicMotionPass {
                            label: "actor-motion-vm",
                            cur_vp_jittered: vm_proj,
                            cur_vp_unjittered: vm_proj,
                            prev_vp_unjittered: vm_prev_proj,
                            aperture: aperture.uv,
                            clip_plane: [0.0, -1.0, 0.0, 1e9],
                            viewport_px: vp_px,
                            cur_bones: vm_cur,
                            prev_bones: vm_prev,
                            depth_view: &targets.vm_depth_view,
                            motion_view,
                            use_vm_slot: true,
                        }, &vm_draws);
                    }
                },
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
                    pov_overlay_state,
                );
            }
        }
        encoder
    }

    /// Submits `encoder` and performs synchronous CPU RGBA8 readback (headless PNG / benches / fallback).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn finish_frame_readback(
        &mut self,
        mut encoder: wgpu::CommandEncoder,
        viewport_id: &str,
        output_w: u32,
        output_h: u32,
        t_frame_start: Instant,
        t_encode_start: Instant,
        stage_marks: &[Instant; 8],
    ) -> Vec<u8> {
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
        let t_submitted = Instant::now();

        let slice = targets.staging_buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = self.gpu.device.poll(wgpu::PollType::wait_indefinitely());
        let _ = rx.recv();
        let t_gpu_done = Instant::now();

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
        let t_end = Instant::now();
        let ms = |a: Instant, b: Instant| b.duration_since(a).as_secs_f64() * 1000.0;
        self.last_frame_timing = FrameTiming {
            cpu_prep_ms: ms(t_frame_start, t_encode_start),
            cpu_encode_ms: ms(t_encode_start, t_submitted),
            gpu_wait_ms: ms(t_submitted, t_gpu_done),
            readback_copy_ms: ms(t_gpu_done, t_end),
            prep_stage_ms: std::array::from_fn(|i| ms(stage_marks[i], stage_marks[i + 1])),
        };
        packet
    }
}
