//! Stage 8a: shadow passes, sky pass, opaque world/actors pass, depth resolve, and shared draw helpers.

use crate::{
    actor_cosmetics_gpu::ActorPbrPipelines,
    map_lighting_gpu::BatchVisibilityResult,
    post_gpu::SaoLayer,
    shadows_gpu::ShadowCosmeticDraw,
};

use super::{
    NativeSceneEngine,
    targets::resolve_msaa_depth,
    types::ApertureRect,
    uniforms_stage::FrameDrawPrep,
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
    /// Encodes CS2 passes #6 (depth prepass), #7 (Hi-Z depth pyramid), #8 (early inferno influence),
    /// #10-#11 (world SAO + AO proxy), #13/#16 (static opaque + sky), #17 (main-world ropes with AO),
    /// #20 (opaque actors), #22 (dynamic world decals after actors), #21 (depth resolve), and #24 (water copies).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_shadow_and_opaque_passes<'a>(
        &'a self,
        encoder: &mut wgpu::CommandEncoder,
        viewport_id: &str,
        aperture: ApertureRect,
        render_w: u32,
        render_h: u32,
        samples: u32,
        run_depth_prepass: bool,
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
        let has_water = self.map.as_ref().is_some_and(|m| m.has_water && m.water_in_view);

        let session = self.sessions.get(viewport_id).expect("session exists");
        let targets = session
            .targets
            .as_ref()
            .expect("offscreen targets initialized");
        let hdr_view = targets
            .msaa_hdr_view
            .as_ref()
            .unwrap_or(&targets.resolve_hdr_view);

        // #6 Depth prepass, #7 GPU Hi-Z depth pyramid (`depth_pyramid_cs:c120ced0`), and
        // #8 early inferno influence (`inferno:7acbf73d`) run before color/sky passes.
        // Hook #12 (@neon-actors-decals): `FirstPersonLegsPass::render_prepass` runs here when POV legs are queued.
        if run_depth_prepass {
            self.encode_opaque_depth(
                encoder, targets, aperture, samples, world_vis_ranges, shadow_cosmetic_draws,
            );
            targets.depth_pyramid.encode(encoder);
            if session.fire_system.has_inferno_fields() {
                let (iw, ih) = (targets.inferno_influence_width, targets.inferno_influence_height);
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
        // Hook #9 (@astra-shadows): `ParticleShadowSystem::encode` -> `ShadowSystem::bind_group_with_ao_proxy_and_particle`.
        // #10-#11 World SAO + AO proxy.
        let opaque_lighting_bg = session.post.run_sao(encoder, SaoLayer::World).unwrap_or(shadow_bg);

        // #16 Sky pass (2D backdrop + 3D skybox + sky ropes without world AO + sky effects).
        // Uses dedicated `targets.sky_depth_view` so #6 prepass `targets.depth_view` is preserved.
        // Hook #15 (@astra-post-refract): once `SkyOccluderPass` (preserve/slam/restore) and 2D sky
        // `LessEqual` are wired by @verifier, move `encode_sky_pass` between #13 static opaque and #17 ropes.
        self.encode_sky_pass(encoder, targets, hdr_view, aperture, samples, shadow_bg);

        // #13 Static Opaque + Dynamic Props, #8 Inferno Upscale, #17 Main-World Ropes (with AO),
        // #20 Opaque Characters, and #22 Dynamic World Decals (after characters).
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("hdr-opaque-world-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: hdr_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: if run_depth_prepass {
                            wgpu::LoadOp::Load
                        } else {
                            wgpu::LoadOp::Clear(1.0)
                        },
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
                // #17 Main-world cables/ropes: bind `opaque_lighting_bg` (real SAO + AO proxy).
                if let Some(ropes) = &map.ambient_ropes {
                    pass.set_pipeline(&map_variant.ambient_ropes);
                    pass.set_bind_group(2, &ropes.bind_group, &[]);
                    pass.set_bind_group(1, &map.lighting.lighting_bg, &[]);
                    pass.set_bind_group(3, opaque_lighting_bg, &[]);
                    pass.set_vertex_buffer(0, ropes.vertex_buf.slice(..));
                    pass.set_index_buffer(ropes.index_buf.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..ropes.index_count, 0, 0..1);
                }
            }

            // Hook #18 (@astra-post-refract): `OpaqueRefractPass::encode`.
            // Hook #19 (@neon-actors-decals): `CharacterDecalProjector::encode_projection` + `encode_generate_normals`.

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
        // Hook #21 (@neon-actors-decals): `DepthNormalReconstructor::encode_linear_depth` + `encode_normals`.
        if let Some(resolved_depth_view) = &targets.resolved_depth_view {
            resolve_msaa_depth(
                encoder,
                &self.pipelines,
                &targets.depth_copy_bg,
                resolved_depth_view,
                "depth-resolve-msaa-pass",
            );
        }

        // #24 Water and inferno heat haze sample the opaque scene copy.
        let needs_opaque_copy = has_water || session.fire_system.has_heat_haze();
        if needs_opaque_copy {
            targets.resolve_msaa_hdr(encoder);
            encoder.copy_texture_to_texture(
                targets.resolve_hdr_tex.as_image_copy(),
                targets.opaque_color_tex.as_image_copy(),
                wgpu::Extent3d {
                    width: render_w,
                    height: render_h,
                    depth_or_array_layers: 1,
                },
            );
        }
        if has_water {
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
                view: &targets.sky_depth_view,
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
