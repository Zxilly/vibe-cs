use glam::Mat4;

use crate::{
    map_lighting_gpu::BatchVisibilityResult,
    post_gpu::{SaoInputs, SaoLayer},
    shadows_gpu::ShadowCosmeticDraw,
    viewmodel_gpu::{VIEWMODEL_FAR, VIEWMODEL_NEAR},
};

use super::{
    NativeSceneEngine,
    batch_draw::WorldBundleCache,
    render_pass::{BatchFilter, draw_extended_batch_list},
    targets::OffscreenTargets,
    types::{ApertureRect, RenderQuality},
};

impl NativeSceneEngine {
    pub(super) fn prepare_frame_sao(
        &mut self,
        viewport_id: &str,
        projection: Mat4,
        view_proj: Mat4,
        clip_plane: [f32; 4],
        aperture: ApertureRect,
        quality: RenderQuality,
    ) -> bool {
        // The depth-only world pipeline cannot apply the fragment cutaway plane.
        let run_depth_prepass = self.map.is_some() && clip_plane[3] > 1e8;
        let session = self.sessions.get_mut(viewport_id).expect("session exists");
        let targets = session.targets.as_ref().expect("targets initialized");
        let viewport = [aperture.vp_x, aperture.vp_y, aperture.vp_w, aperture.vp_h];
        let enabled = quality.ao_level != super::QualityLevel::Off;
        session.post.prepare_sao(
            &self.gpu.queue,
            &self.shadows,
            SaoLayer::World,
            (run_depth_prepass && enabled).then_some(SaoInputs {
                depth: &targets.depth_view,
                proxies: Some((&self.ao_proxies, view_proj)),
                projection,
                z_near: 4.0,
                z_far: 24_000.0,
                viewport,
            }),
        );
        session.post.prepare_sao(
            &self.gpu.queue,
            &self.shadows,
            SaoLayer::Viewmodel,
            (session.viewmodel.visible && enabled).then_some(SaoInputs {
                depth: targets.viewmodel_depth_attachment(),
                proxies: None,
                projection: session.viewmodel.cur_proj(),
                z_near: VIEWMODEL_NEAR,
                z_far: VIEWMODEL_FAR,
                viewport,
            }),
        );
        run_depth_prepass
    }

    /// Pass 1.5 writes the depth of opaque world geometry, dynamic props and actors.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_opaque_depth(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        targets: &OffscreenTargets,
        world_bundles: &WorldBundleCache,
        stable_vis_hash: Option<u64>,
        aperture: ApertureRect,
        samples: u32,
        world_vis_ranges: &[BatchVisibilityResult],
        actors: &[ShadowCosmeticDraw<'_>],
    ) {
        let map_variant = self.pipelines.map_full.variant(samples);
        let shadow_bg = self.shadows.bind_group();
        let depth_bundle = stable_vis_hash.and_then(|vh| {
            self.map.as_ref().and_then(|map| {
                world_bundles.depth_prepass_bundle(
                    &self.gpu.device,
                    map_variant,
                    map,
                    world_vis_ranges,
                    shadow_bg,
                    samples,
                    vh,
                )
            })
        });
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
            if let Some(bundle) = depth_bundle.as_deref() {
                pass.execute_bundles(std::iter::once(bundle));
            } else if stable_vis_hash.is_none() {
                draw_extended_batch_list(
                    &mut pass,
                    map_variant,
                    &map.frame_bg,
                    &map.lighting.lighting_bg,
                    shadow_bg,
                    &map.world_batches[..map.opaque_end],
                    Some(world_vis_ranges),
                    BatchFilter::OpaqueDepthPrepass,
                );
            }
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

        if !actors.is_empty() {
            let actor_pbr = &self.pipelines.actor_pbr;
            pass.set_bind_group(0, &self.actor_frame_bg, &[]);
            for actor in actors {
                actor_pbr.draw_opaque_depth(
                    &mut pass,
                    actor.model,
                    actor.base_slot,
                    samples,
                    false,
                );
            }
        }
    }
}
