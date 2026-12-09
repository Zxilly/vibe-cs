//! Stage 8a: shadow passes, sky pass, opaque world/actors pass, depth resolve, and shared draw helpers.

use crate::{
    actor_cosmetics_gpu::ActorPbrPipelines,
    map_gpu::{DrawBucket, GpuBatch, is_opaque_or_cutout_bucket},
    map_lighting_gpu::{BatchVisibilityResult, ExtendedDrawBucket, MapFullSampledPipelines},
    shadows_gpu::ShadowCosmeticDraw,
};

use super::{
    NativeSceneEngine,
    types::{ApertureRect, ModelRef},
    uniforms_stage::FrameDrawPrep,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BatchFilter {
    All,
    OpaqueDepthPrepass,
    OpaqueAndCutout,
    WaterOnly,
    TransparentNonWater,
}

impl NativeSceneEngine {
    /// Encodes Pass 0 (CSM + local shadows + viewmodel self-shadow), Pass 1 (sky backdrop + 3D sky),
    /// Pass 2 (opaque/cutout world + props + ropes + decals + actors), and Pass 2b (depth resolve + water copy).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_shadow_and_opaque_passes<'a>(
        &'a self,
        encoder: &mut wgpu::CommandEncoder,
        viewport_id: &str,
        aperture: ApertureRect,
        render_w: u32,
        render_h: u32,
        samples: u32,
        is_pov: bool,
        pov_arms_ref: Option<&ModelRef>,
        pov_wpn_ref: Option<&ModelRef>,
        world_vis_ranges: &'a [BatchVisibilityResult],
        shadow_cosmetic_draws: &'a [ShadowCosmeticDraw<'a>],
        draw_prep: &'a FrameDrawPrep,
    ) {
        // Pass 0b: Viewmodel Self-Shadow!
        if is_pov
            && let Some(a_ref) = pov_arms_ref
            && let Some(arms_m) = self.resolve_model_ref(a_ref)
        {
            let wpn_m = pov_wpn_ref.and_then(|r| self.resolve_model_ref(r));
            let session = self.sessions.get(viewport_id).expect("session exists");
            session
                .viewmodel
                .render_self_shadow(encoder, &self.pipelines.actor_pbr, arms_m, wpn_m);
        }

        let map_variant = self.pipelines.map_full.variant(samples);
        let prim_variant = self.pipelines.variant(samples);
        let probes = self
            .map
            .as_ref()
            .map_or(&self.fallback_actor_lighting.lighting_bg, |m| &m.lighting.lighting_bg);
        let shadow_bg = self.shadows.bind_group();
        let has_water = self.map.as_ref().is_some_and(|m| m.has_water);

        let session = self.sessions.get(viewport_id).expect("session exists");
        let targets = session
            .targets
            .as_ref()
            .expect("offscreen targets initialized");
        let hdr_view = targets
            .msaa_hdr_view
            .as_ref()
            .unwrap_or(&targets.resolve_hdr_view);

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
                    // Sky frame + lighting groups are still bound from the batch list.
                    if let Some(ropes) = &map.sky_ambient_ropes {
                        pass.set_pipeline(&map_variant.ambient_ropes);
                        pass.set_bind_group(2, &ropes.bind_group, &[]);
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

        // Pass 1.5: Depth-Only Opaque World Prepass (restores Hardware Early-Z / Hi-Z rejection
        // before heavy `map_full.wgsl` shading when cutaway clip_plane is inactive).
        let run_depth_prepass = self.map.is_some()
            && crate::scene::cutaway_clip_plane(&session.snapshot, session.camera.mode)[3] > 1e8;
        if run_depth_prepass {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("hdr-opaque-depth-prepass"),
                color_attachments: &[],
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
                    Some(world_vis_ranges),
                    BatchFilter::OpaqueDepthPrepass,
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
                            BatchFilter::OpaqueDepthPrepass,
                        );
                    }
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
                draw_extended_batch_list(
                    &mut pass,
                    map_variant,
                    &map.frame_bg,
                    &map.lighting.lighting_bg,
                    shadow_bg,
                    &map.world_batches,
                    Some(world_vis_ranges),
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
                    probes,
                    shadow_bg,
                    shadow_cosmetic_draws,
                    samples,
                    false,
                );
            }

            if draw_prep.opaque_vert_count > 0
                && let Some(vb) = &self.prim_opaque_vb
            {
                pass.set_pipeline(&prim_variant.prim_opaque);
                pass.set_bind_group(0, &self.prim_bg, &[]);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.draw(0..draw_prep.opaque_vert_count, 0..1);
            }

            // Depth-writing combat FX meshes (casings, mags, grenades, debris) belong to the
            // opaque pass so Pass 3 can attach scene depth read-only.
            session.combat_fx.render_opaque_meshes(&mut pass);
        }

        let needs_opaque_copy = has_water || session.fire_system.has_heat_haze();
        if needs_opaque_copy {
            targets.resolve_msaa_hdr(encoder);
        }

        // Pass 2b: MSAA depth resolve (for smoke/fire/FX soft depth) + opaque water copies.
        // At 1x those passes sample `depth_view` directly; no full-res depth copy.
        if let Some(resolved_depth_view) = &targets.resolved_depth_view {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("depth-resolve-msaa-pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: resolved_depth_view,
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

        // Water refraction and inferno heat haze both sample the opaque scene copy.
        if needs_opaque_copy {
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
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_extended_batch_list<'a>(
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
            BatchFilter::OpaqueDepthPrepass => matches!(
                bucket,
                ExtendedDrawBucket::Standard(DrawBucket::OpaqueFront | DrawBucket::OpaqueDouble)
            ),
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
            let pipeline = if filter == BatchFilter::OpaqueDepthPrepass {
                match bucket {
                    ExtendedDrawBucket::Standard(DrawBucket::OpaqueDouble) => {
                        &pipelines.depth_prepass_double
                    }
                    _ => &pipelines.depth_prepass_front,
                }
            } else {
                match bucket {
                    ExtendedDrawBucket::Standard(DrawBucket::OpaqueFront) => {
                        &pipelines.opaque_front
                    }
                    ExtendedDrawBucket::Standard(DrawBucket::OpaqueDouble) => {
                        &pipelines.opaque_double
                    }
                    ExtendedDrawBucket::Standard(DrawBucket::CutoutFront) => {
                        &pipelines.cutout_front
                    }
                    ExtendedDrawBucket::Standard(DrawBucket::CutoutDouble) => {
                        &pipelines.cutout_double
                    }
                    ExtendedDrawBucket::CutoutA2CFront => &pipelines.cutout_a2c_front,
                    ExtendedDrawBucket::CutoutA2CDouble => &pipelines.cutout_a2c_double,
                    ExtendedDrawBucket::Water => &pipelines.water,
                    ExtendedDrawBucket::Glass => &pipelines.glass,
                    ExtendedDrawBucket::Standard(DrawBucket::Blend) => &pipelines.blend,
                    ExtendedDrawBucket::Standard(DrawBucket::Additive) => &pipelines.additive,
                    ExtendedDrawBucket::Standard(DrawBucket::Multiply) => &pipelines.multiply,
                    ExtendedDrawBucket::Standard(DrawBucket::Mod2x) => &pipelines.mod2x,
                }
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
