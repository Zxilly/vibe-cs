//! Stage 8a: shadow passes, sky pass, opaque world/actors pass, depth resolve, and shared draw helpers.

use crate::{
    actor_cosmetics_gpu::ActorPbrPipelines,
    camera::CameraMatrices,
    decals_gpu::CharacterDecalProjector,
    map_lighting_gpu::BatchVisibilityResult,
    post_gpu::SaoLayer,
    shadows_gpu::ShadowCosmeticDraw,
    smoke_gpu::ParticleShadowInputs,
    viewmodel_gpu::{FirstPersonLegsParams, FirstPersonLegsPass},
};

use super::{
    NativeSceneEngine,
    targets::resolve_msaa_depth,
    types::ApertureRect,
    uniforms_stage::FrameDrawPrep,
    world_passes::{ClusterBuffers, SkyLayer, WorldFrameInputs, gradient_fog, reconstruction},
};

pub(super) use super::batch_draw::{
    draw_extended_batch_list, draw_opaque_without_overlays, draw_static_world_overlays,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BatchFilter {
    All,
    OpaqueDepthPrepass,
    OpaqueAndCutout,
    OpaqueAndCutoutPrepassed,
    WaterOnly,
    TransparentNonWater,
}

impl NativeSceneEngine {
    // The isolated heat-haze fixture replays opaque draws without preparing a new frame.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_shadow_and_opaque_passes(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        viewport_id: &str,
        aperture: ApertureRect,
        _width: u32,
        _height: u32,
        _samples: u32,
        prepass: bool,
        ranges: &[BatchVisibilityResult],
        draws: &[ShadowCosmeticDraw<'_>],
        prep: &FrameDrawPrep,
    ) {
        let cam = self.sessions[viewport_id]
            .camera
            .matrices(aperture.scene_aspect);
        self.encode_world_passes(
            encoder,
            viewport_id,
            aperture,
            &cam,
            &WorldFrameInputs::default(),
            &[],
            prepass,
            ranges,
            draws,
            prep,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_world_passes<'a>(
        &'a self,
        encoder: &mut wgpu::CommandEncoder,
        viewport_id: &str,
        aperture: ApertureRect,
        cam: &CameraMatrices,
        inputs: &WorldFrameInputs<'_>,
        legs: &[ShadowCosmeticDraw<'_>],
        run_depth_prepass: bool,
        world_vis_ranges: &'a [BatchVisibilityResult],
        shadow_cosmetic_draws: &'a [ShadowCosmeticDraw<'a>],
        draw_prep: &'a FrameDrawPrep,
    ) {
        let session = &self.sessions[viewport_id];
        let targets = session
            .targets
            .as_ref()
            .expect("offscreen targets initialized");
        let (render_w, render_h) = (targets.render_width, targets.render_height);
        let samples = targets.sample_count;
        let (device, queue) = (&self.gpu.device, &self.gpu.queue);
        let world = &targets.world_passes;
        let map_variant = self.pipelines.map_full.variant(samples);
        let prim_variant = self.pipelines.variant(samples);
        let probes = self
            .map
            .as_ref()
            .map_or(&self.fallback_actor_lighting.lighting_bg, |m| {
                &m.lighting.lighting_bg
            });
        let shadow_bg = self.shadows.bind_group();
        let has_water = self
            .map
            .as_ref()
            .is_some_and(|m| m.has_water && m.water_in_view);

        let hdr_view = targets
            .msaa_hdr_view
            .as_ref()
            .unwrap_or(&targets.resolve_hdr_view);

        if let Some(map) = self
            .map
            .as_ref()
            .filter(|m| m.lighting.active_local_light_count > 0)
        {
            let c = world.clusters.get_or_init(|| ClusterBuffers::new(device));
            let (tiles, bins, words) = c.gather(device, encoder, map);
            world.lights.encode_tile_cull(
                device, encoder, &tiles, &c.items, &c.planes, &c.tiles, words,
            );
            world
                .lights
                .encode_depthbin_cull(device, encoder, &bins, &c.items, &c.bins, words);
            c.publish(device, encoder, &map.lighting.light_clusters_buf);
        }

        // #6 Depth prepass, #7 GPU Hi-Z depth pyramid (`depth_pyramid_cs:c120ced0`), and
        // #8 early inferno influence (`inferno:7acbf73d`) run before color/sky passes.
        if run_depth_prepass {
            self.encode_opaque_depth(
                encoder,
                targets,
                aperture,
                samples,
                world_vis_ranges,
                shadow_cosmetic_draws,
            );
            targets.depth_pyramid.encode(encoder);
            if session.fire_system.has_inferno_fields() {
                let (iw, ih) = (
                    targets.inferno_influence_width,
                    targets.inferno_influence_height,
                );
                let sx = iw as f32 / render_w as f32;
                let sy = ih as f32 / render_h as f32;
                let ix = (aperture.vp_x as f32 * sx).floor() as u32;
                let iy = (aperture.vp_y as f32 * sy).floor() as u32;
                let i_w = ((aperture.vp_w as f32 * sx).round() as u32)
                    .clamp(1, iw.saturating_sub(ix).max(1));
                let i_h = ((aperture.vp_h as f32 * sy).round() as u32)
                    .clamp(1, ih.saturating_sub(iy).max(1));
                session.fire_system.encode_inferno_influence(
                    &self.gpu.device,
                    encoder,
                    &targets.depth_view,
                    samples > 1,
                    Some(session.smoke_system.noise_3d_view()),
                    &targets.inferno_influence_view,
                    (ix, iy, i_w, i_h),
                );
            }
        }
        let particle_bg = inputs
            .particles
            .as_ref()
            .filter(|p| run_depth_prepass && p.collect.count > 0)
            .map(|p| {
                let mut particles = world.particles.lock().unwrap();
                let visibility = particles.encode(
                    device,
                    encoder,
                    ParticleShadowInputs {
                        view_size: [render_w, render_h],
                        collect: p.collect,
                        depth: &targets.depth_view,
                        atlas: p.atlas,
                        comparison: p.comparison,
                        depth_numerator: p.depth_numerator,
                        distance_fade: p.distance_fade,
                    },
                );
                self.shadows.bind_group_with_ao_proxy_and_particle(
                    device,
                    p.sao,
                    p.cones,
                    p.proxy_depth,
                    Some(visibility),
                )
            });
        let sao_bg = session.post.run_sao(encoder, SaoLayer::World);
        let opaque_lighting_bg = particle_bg.as_ref().or(sao_bg).unwrap_or(shadow_bg);

        // #13 Static Opaque + Dynamic Props, #8 Inferno Upscale, #17 Main-World Ropes (with AO),
        // #20 Opaque Characters, and #22 Dynamic World Decals (after characters).
        {
            let mut pass = targets.world_pass(
                encoder,
                "hdr-opaque-world-pass",
                aperture,
                None,
                true,
                run_depth_prepass,
            );
            if !legs.is_empty() {
                let pipeline = world.legs.get_or_init(|| {
                    FirstPersonLegsPass::new(
                        device,
                        queue,
                        &self.pipelines.actor_pbr.frame_bgl,
                        samples,
                    )
                });
                pipeline.render_prepass(
                    &mut pass,
                    queue,
                    &FirstPersonLegsParams {
                        eye_pos: cam.eye.to_array(),
                        cam_forward: cam.forward.to_array(),
                        legs_fade: inputs.legs_fade,
                        disable_distortion: inputs.disable_legs_distortion,
                    },
                    &self.actor_frame_bg,
                    legs,
                );
            }

            if let Some(map) = &self.map {
                // #13 Static opaque/cutout world + dynamic props (excluding static overlays).
                draw_opaque_without_overlays(
                    &mut pass,
                    map_variant,
                    &map.frame_bg,
                    &map.lighting.lighting_bg,
                    opaque_lighting_bg,
                    &map.world_batches,
                    Some(world_vis_ranges),
                    run_depth_prepass,
                );
                for prop in &map.dynamic_props {
                    if prop.visible {
                        draw_opaque_without_overlays(
                            &mut pass,
                            map_variant,
                            &map.frame_bg,
                            &map.lighting.lighting_bg,
                            opaque_lighting_bg,
                            &prop.batches,
                            None,
                            run_depth_prepass,
                        );
                    }
                }
                // #14 Standalone static world overlays (`csgo_static_overlay:36f91c8e`).
                draw_static_world_overlays(
                    &mut pass,
                    map_variant,
                    &map.frame_bg,
                    &map.lighting.lighting_bg,
                    opaque_lighting_bg,
                    &map.world_batches,
                    Some(world_vis_ranges),
                );
                for prop in &map.dynamic_props {
                    if prop.visible {
                        draw_static_world_overlays(
                            &mut pass,
                            map_variant,
                            &map.frame_bg,
                            &map.lighting.lighting_bg,
                            opaque_lighting_bg,
                            &prop.batches,
                            None,
                        );
                    }
                }
                // #8 Early inferno ground influence upscale onto opaque world before characters.
                if run_depth_prepass && session.fire_system.has_inferno_fields() {
                    session.fire_system.render_inferno_upscale(&mut pass);
                }
            }
        }
        if let Some(map) = &self.map {
            let sky = world
                .sky_layer
                .get_or_init(|| SkyLayer::new(device, hdr_view.texture()));
            for draw in inputs.sky_occluders {
                world
                    .sky
                    .slam_sky_depth(device, encoder, &targets.depth_view, draw);
            }
            world.sky.preserve_depth(
                device,
                encoder,
                &targets.depth_view,
                &targets.sky_depth_view,
            );
            self.encode_sky_pass(encoder, targets, &sky.hdr, aperture, samples, shadow_bg);
            {
                let mut pass =
                    targets.world_pass(encoder, "sky-composite", aperture, None, false, true);
                pass.set_pipeline(&sky.pipeline);
                pass.set_bind_group(0, &sky.group, &[]);
                pass.draw(0..3, 0..1);
            }
            for draw in inputs.sky_occluders {
                world
                    .sky
                    .restore_depth(device, encoder, &targets.depth_view, draw);
            }
            // #17 Main-world cables/ropes need their frame group rebound after sky.
            if let Some(ropes) = &map.ambient_ropes {
                let mut pass =
                    targets.world_pass(encoder, "world-ropes", aperture, None, false, true);
                pass.set_pipeline(&map_variant.ambient_ropes);
                pass.set_bind_group(0, &map.frame_bg, &[]);
                pass.set_bind_group(2, &ropes.bind_group, &[]);
                pass.set_bind_group(1, &map.lighting.lighting_bg, &[]);
                pass.set_bind_group(3, opaque_lighting_bg, &[]);
                pass.set_vertex_buffer(0, ropes.vertex_buf.slice(..));
                pass.set_index_buffer(ropes.index_buf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..ropes.index_count, 0, 0..1);
            }
        }

        if !inputs.refractors.is_empty() {
            targets.copy_opaque_color(encoder);
            world.refract.encode(
                device,
                encoder,
                &targets.opaque_color_view,
                &targets.depth_view,
                (hdr_view, &targets.sky_depth_view),
                inputs.refractors,
            );
        }
        if !inputs.character_decals.is_empty() {
            let mut projectors = world.decals.lock().unwrap();
            for (i, decal) in inputs
                .character_decals
                .iter()
                .filter(|d| d.mesh.index_count != 0)
                .enumerate()
            {
                if i == projectors.len() {
                    projectors.push(CharacterDecalProjector::new(
                        device,
                        &self.pipelines.actor_pbr.frame_bgl,
                    ));
                }
                projectors[i].encode_projection(
                    device,
                    queue,
                    encoder,
                    &decal.params,
                    decal.previous,
                    decal.texture,
                    decal.heightfield,
                    &self.actor_frame_bg,
                    &decal.mesh,
                );
                projectors[i].encode_generate_normals(
                    device,
                    encoder,
                    decal.heightfield,
                    decal.normals,
                );
            }
        }

        {
            let mut pass =
                targets.world_pass(encoder, "hdr-opaque-actors", aperture, None, false, true);
            // #20 Opaque & cutout skinned operators, weapons, holsters, dropped weapons, C4.
            if !shadow_cosmetic_draws.is_empty() {
                draw_cosmetic_actors(
                    &mut pass,
                    &self.pipelines.actor_pbr,
                    &self.actor_frame_bg,
                    probes,
                    opaque_lighting_bg,
                    shadow_cosmetic_draws,
                    samples,
                    false,
                );
            }

            if draw_prep.opaque_vert_count > 0
                && let Some(vb) = &self.prim_opaque_vb
            {
                pass.set_pipeline(&prim_variant.prim_opaque);
                pass.set_bind_group(0, &self.prim_uniforms.bind_group, &[]);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.draw(0..draw_prep.opaque_vert_count, 0..1);
            }

            // Depth-writing combat FX meshes (casings, mags, grenades, debris) belong to the
            // opaque pass so downstream translucent passes can attach scene depth read-only.
            session.combat_fx.render_opaque_meshes(&mut pass);

            // #22 Dynamic world opaque decals (bullet holes, blood, scorches) AFTER character forward (#20).
            session.decals.render_opaque(&mut pass);
        }

        // #21 MSAA depth resolve (for smoke/fire/FX/post-smoke translucency soft depth).
        if let Some(resolved_depth_view) = &targets.resolved_depth_view {
            resolve_msaa_depth(
                encoder,
                &self.pipelines,
                &targets.depth_copy_bg,
                resolved_depth_view,
                "depth-resolve-msaa-pass",
            );
        }

        let depth = targets.sampled_depth_view();
        let view = reconstruction(cam, aperture);
        world.reconstruct.encode_linear_depth(
            device,
            queue,
            encoder,
            &view,
            depth,
            &world.linear_depth,
        );
        world.reconstruct.encode_normals(
            device,
            queue,
            encoder,
            &view,
            depth,
            &world.normals,
            true,
        );

        // Forward shading already applies the gradient. Keep the independent scattering
        // target for consumers without compositing it over already fogged surfaces.
        if let Some(map) = self
            .map
            .as_ref()
            .filter(|m| m.lighting.uniforms.grad_fog[2] > 0.0)
        {
            world.fog.lock().unwrap().encode_evaluate(
                device,
                queue,
                encoder,
                render_w,
                render_h,
                &gradient_fog(&map.lighting.uniforms, &view),
                depth,
            );
        }
        if has_water || session.fire_system.has_heat_haze() {
            targets.copy_opaque_color(encoder);
        }
        if has_water {
            let mut water = world.water.lock().unwrap();
            let copy = water.encode_depth_copy(device, encoder, render_w, render_h, depth);
            targets.filterable_water_depth(device, encoder, copy);
            if session.smoke_system.has_active_smoke()
                && let Some(s) = &inputs.water_smoke
            {
                let reflection = water.reflection_depth_view().unwrap();
                drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("clear-water-reflection-depth"),
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: reflection,
                        stencil_ops: None,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                    }),
                    ..Default::default()
                }));
                water.encode_smoke_depth_for_reflection(
                    device,
                    queue,
                    encoder,
                    &s.params,
                    s.zeroth_moment,
                    s.blue_noise,
                    s.half,
                    s.quarter,
                    reflection,
                );
            }
        }
    }

    /// Encodes CS2 #16: 2D sky backdrop + PVS-gated 3D skybox + sky ropes (no world AO) + sky effects.
    #[allow(clippy::too_many_arguments)]
    fn encode_sky_pass<'a>(
        &'a self,
        encoder: &mut wgpu::CommandEncoder,
        targets: &'a super::targets::OffscreenTargets,
        hdr_view: &'a wgpu::TextureView,
        aperture: ApertureRect,
        samples: u32,
        shadow_bg: &'a wgpu::BindGroup,
    ) {
        let map_variant = self.pipelines.map_full.variant(samples);
        let prim_variant = self.pipelines.variant(samples);
        let mut pass = targets.world_pass(
            encoder,
            "hdr-sky-pass",
            aperture,
            Some(hdr_view),
            true,
            true,
        );
        if let Some(map) = &self.map {
            pass.set_pipeline(&prim_variant.sky);
            pass.set_bind_group(0, &map.sky_bg, &[]);
            pass.draw(0..3, 0..1);

            // VXVS sky-cluster PVS: skip 3D skybox geometry, ropes and effects when no sky is visible.
            let sky_visible = map.visibility.sky_visible();
            if sky_visible && !map.sky_batches.is_empty() {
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
                // Sky ropes stay on `shadow_bg` (sky lighting without main-world SAO / AO proxy).
                if let Some(ropes) = &map.sky_ambient_ropes {
                    pass.set_pipeline(&map_variant.ambient_ropes);
                    pass.set_bind_group(2, &ropes.bind_group, &[]);
                    pass.set_bind_group(1, &map.lighting.sky_lighting_bg, &[]);
                    pass.set_bind_group(3, shadow_bg, &[]);
                    pass.set_vertex_buffer(0, ropes.vertex_buf.slice(..));
                    pass.set_index_buffer(ropes.index_buf.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..ropes.index_count, 0, 0..1);
                }
            }

            for layer in map.sky_effects.layers.iter().filter(|_| sky_visible) {
                let pipe = match (layer.additive, layer.depth_test) {
                    (true, true) => &map_variant.sky_effect_additive,
                    (true, false) => &map_variant.sky_effect_additive_no_depth,
                    (false, true) => &map_variant.sky_effect_translucent,
                    (false, false) => &map_variant.sky_effect_translucent_no_depth,
                };
                pass.set_pipeline(pipe);
                pass.set_bind_group(1, &layer.bind_group, &[]);
                pass.set_vertex_buffer(0, layer.vertex_buf.slice(..));
                pass.set_index_buffer(layer.index_buf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..layer.index_count, 0, 0..1);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_cosmetic_actors<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    pipelines: &'a ActorPbrPipelines,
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
    let mut current_pipeline_ptr: Option<*const wgpu::RenderPipeline> = None;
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
            let pipeline = pipelines.select_pipeline(samples, draw, false);
            let pipeline_ptr = std::ptr::from_ref(pipeline);
            if current_pipeline_ptr != Some(pipeline_ptr) {
                pass.set_pipeline(pipeline);
                current_pipeline_ptr = Some(pipeline_ptr);
            }
            pass.set_bind_group(2, &draw.material_bg, &[]);
            pass.draw_indexed(
                draw.first_index..draw.first_index + draw.index_count,
                0,
                queued.base_slot..queued.base_slot + 1,
            );
        }
    }
}
