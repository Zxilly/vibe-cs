//! Owned per-viewport GPU pass state for CS2 post-opaque, smoke, viewmodel, post-process,
//! and flashbang passes (#23, #26, #29/#30/#31, #36, #40, #41, #42, #48).

use std::sync::OnceLock;

use crate::{
    actor_cosmetics_gpu::{DEFAULT_PLAYER_VIS_STRENGTH, PlayerVisibilityPass},
    gpu::GpuContext,
    pipelines::HDR_FORMAT,
    post_gpu::{
        Dof2Frame, IronSightBlurPass, OutlineGlowsFrame, OverlaySmokePass, PostProcessStack,
        ScreenParticlesCombinePass,
    },
    shadows_gpu::ShadowCosmeticDraw,
    viewmodel_gpu::{
        CsgoFlashbangOverlayPass, CsgoFlashbangParams, ITEM_AUG, ITEM_SG553, PovOverlayState,
        pov_flash_alphas,
    },
};

use super::types::ApertureRect;

fn create_tex_2d(
    device: &wgpu::Device,
    label: &str,
    size: [u32; 2],
    sample_count: u32,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size[0].max(1),
            height: size[1].max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: sample_count.max(1),
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn clear_color_view(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    view: &wgpu::TextureView,
    color: wgpu::Color,
) {
    let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(color),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
}

struct PlayerVisResources {
    pass: PlayerVisibilityPass,
    msaa_mask: Option<wgpu::TextureView>,
    mask: wgpu::TextureView,
    src_tex: wgpu::Texture,
    src_view: wgpu::TextureView,
}

struct FlashbangResources {
    pass: CsgoFlashbangOverlayPass,
    scene_copy_tex: wgpu::Texture,
    scene_copy_view: wgpu::TextureView,
    fallback_view: wgpu::TextureView,
}

/// Per-viewport GPU passes and transient targets for the post-opaque frame graph.
/// All optional passes/targets allocate lazily on first use to keep target creation fast.
pub(super) struct PostFramePasses {
    render_size: [u32; 2],
    output_size: [u32; 2],
    output_format: wgpu::TextureFormat,
    sample_count: u32,

    // #23 Player Visibility Stencil Proxy + Silhouette Contrast (lazy on first live player)
    player_vis: OnceLock<PlayerVisResources>,

    // #36/#40/#41 Lazy GpuContext-owned post passes
    smoke_log_quarter: Option<wgpu::TextureView>,
    overlay_smoke: Option<OverlaySmokePass>,
    overlay_smoke_active: bool,
    screen_particles: Option<ScreenParticlesCombinePass>,
    iron_sight_blur: Option<IronSightBlurPass>,
    iron_sight_stencil_view: Option<wgpu::TextureView>,

    // #42 Optional per-frame DOF2 / Outline Glows payloads forwarded into PostProcessStack
    pub(super) pending_dof2: Option<Dof2Frame>,
    pub(super) pending_outlines: Option<OutlineGlowsFrame>,

    // #48 Official CS2 csgo_flashbang_overlay:6a69fccf + afterimage capture (lazy on first flash)
    flashbang: Option<FlashbangResources>,
}

impl PostFramePasses {
    pub(super) fn new(
        output_format: wgpu::TextureFormat,
        render_width: u32,
        render_height: u32,
        output_width: u32,
        output_height: u32,
        sample_count: u32,
    ) -> Self {
        let r = [render_width.max(2), render_height.max(2)];
        let o = [output_width.max(2), output_height.max(2)];
        Self {
            render_size: r,
            output_size: o,
            output_format,
            sample_count,
            player_vis: OnceLock::new(),
            smoke_log_quarter: None,
            overlay_smoke: None,
            overlay_smoke_active: false,
            screen_particles: None,
            iron_sight_blur: None,
            iron_sight_stencil_view: None,
            pending_dof2: None,
            pending_outlines: None,
            flashbang: None,
        }
    }

    /// Render the depth-tested player data, then composite contrast onto resolved HDR.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_player_visibility(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        actor_frame_bgl: &wgpu::BindGroupLayout,
        encoder: &mut wgpu::CommandEncoder,
        aperture: ApertureRect,
        depth_view: &wgpu::TextureView,
        actor_frame_bg: &wgpu::BindGroup,
        draws: &[ShadowCosmeticDraw<'_>],
        resolve_hdr_tex: &wgpu::Texture,
        resolve_hdr_view: &wgpu::TextureView,
    ) {
        let pv = self.player_vis.get_or_init(|| {
            use wgpu::{TextureFormat as Fmt, TextureUsages as U};
            let r = self.render_size;
            let rt_tex = U::RENDER_ATTACHMENT | U::TEXTURE_BINDING;
            let copy_tex = U::COPY_DST | U::TEXTURE_BINDING;
            let pass = PlayerVisibilityPass::new(device, actor_frame_bgl, self.sample_count);
            let msaa_mask = (self.sample_count > 1).then(|| {
                create_tex_2d(
                    device,
                    "player-vis-mask-msaa",
                    r,
                    self.sample_count,
                    Fmt::Rgba8Unorm,
                    U::RENDER_ATTACHMENT,
                )
                .1
            });
            let (_, mask) = create_tex_2d(device, "player-vis-mask", r, 1, Fmt::Rgba8Unorm, rt_tex);
            let (src_tex, src_view) =
                create_tex_2d(device, "player-vis-src-hdr", r, 1, HDR_FORMAT, copy_tex);
            PlayerVisResources {
                pass,
                msaa_mask,
                mask,
                src_tex,
                src_view,
            }
        });
        let (view, resolve_target) = match &pv.msaa_mask {
            Some(msaa) => (msaa, Some(&pv.mask)),
            None => (&pv.mask, None),
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("player-visibility-data-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target,
                // Alpha is a minimum reduction. Empty samples must be neutral.
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth_view,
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
        pv.pass.encode_data(queue, &mut pass, actor_frame_bg, draws);
        drop(pass);

        encoder.copy_texture_to_texture(
            resolve_hdr_tex.as_image_copy(),
            pv.src_tex.as_image_copy(),
            wgpu::Extent3d {
                width: self.render_size[0],
                height: self.render_size[1],
                depth_or_array_layers: 1,
            },
        );
        pv.pass.encode_contrast(
            device,
            queue,
            encoder,
            [
                1.0 / self.render_size[0] as f32,
                1.0 / self.render_size[1] as f32,
            ],
            DEFAULT_PLAYER_VIS_STRENGTH,
            &pv.src_view,
            &pv.mask,
            resolve_hdr_view,
        );
    }

    /// #36a: Accumulates camera-in-smoke history and blends the world smoke overlay before VM.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_overlay_smoke_world(
        &mut self,
        gpu: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        resolve_hdr_view: &wgpu::TextureView,
        smoke_color: Option<&wgpu::TextureView>,
        in_smoke: bool,
        dt_sec: f32,
        he_explosion: bool,
        width_ratio: f32,
    ) {
        let Some(color_view) = smoke_color else {
            if self.overlay_smoke_active {
                if let Some(pass) = &mut self.overlay_smoke {
                    pass.reset_history();
                }
                self.overlay_smoke_active = false;
            }
            return;
        };
        if !in_smoke && !self.overlay_smoke_active {
            return;
        }
        self.overlay_smoke_active = true;
        let quarter = [
            self.render_size[0].div_ceil(4),
            self.render_size[1].div_ceil(4),
        ];
        let smoke_log_quarter = self.smoke_log_quarter.get_or_insert_with(|| {
            create_tex_2d(
                &gpu.device,
                "smoke-log-depth-quarter",
                quarter,
                1,
                HDR_FORMAT,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            )
            .1
        });
        let depth_fill = wgpu::Color {
            r: 2.0,
            g: if in_smoke { -1.0 } else { 0.0 },
            b: 0.0,
            a: 0.0,
        };
        clear_color_view(
            encoder,
            "overlay-smoke-depth-clear",
            smoke_log_quarter,
            depth_fill,
        );
        let pass = self
            .overlay_smoke
            .get_or_insert_with(|| OverlaySmokePass::new(gpu));
        pass.update(
            gpu,
            encoder,
            smoke_log_quarter,
            color_view,
            dt_sec,
            he_explosion,
        );
        pass.draw_world(gpu, encoder, resolve_hdr_view, width_ratio);
    }

    /// #36b: Blends the same camera-in-smoke history tick over the POV viewmodel layer.
    pub(super) fn encode_overlay_smoke_viewmodel(
        &self,
        gpu: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        resolve_hdr_view: &wgpu::TextureView,
        width_ratio: f32,
    ) {
        if self.overlay_smoke_active
            && let Some(pass) = &self.overlay_smoke
        {
            pass.draw_viewmodel(gpu, encoder, resolve_hdr_view, width_ratio);
        }
    }

    /// #40/#41/#42: Screen particles combine, iron-sight quarter-res blur, and DOF2/OutlineGlows.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_pre_post_effects(
        &mut self,
        gpu: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        resolve_hdr_view: &wgpu::TextureView,
        post: &mut PostProcessStack,
        is_pov: bool,
        combat: &crate::fx_gpu::CombatFxSystem,
        pov_overlay_state: &PovOverlayState,
    ) {
        if is_pov && combat.has_screen_damage() {
            let pass = self
                .screen_particles
                .get_or_insert_with(|| ScreenParticlesCombinePass::new(gpu, HDR_FORMAT));
            pass.encode(gpu, encoder, resolve_hdr_view, |enc, half| {
                combat.render_screen_damage(enc, half);
            });
        }
        let item = pov_overlay_state
            .scope_transition
            .map(|t| t.item_def)
            .or(pov_overlay_state.weapon_item);
        let iron_sight_amount = if is_pov && matches!(item, Some(ITEM_AUG | ITEM_SG553)) {
            if pov_overlay_state.scope_alpha > 0.0 {
                pov_overlay_state.scope_alpha.clamp(0.0, 1.0)
            } else {
                f32::from(u8::from(pov_overlay_state.zoom_level > 0))
            }
        } else {
            0.0
        };
        if iron_sight_amount > 0.0 {
            let stencil_view = self.iron_sight_stencil_view.get_or_insert_with(|| {
                create_tex_2d(
                    &gpu.device,
                    "iron-sight-stencil",
                    self.render_size,
                    1,
                    wgpu::TextureFormat::R8Uint,
                    wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                )
                .1
            });
            let pass = self
                .iron_sight_blur
                .get_or_insert_with(|| IronSightBlurPass::new(gpu));
            pass.encode(
                gpu,
                encoder,
                resolve_hdr_view,
                stencil_view,
                iron_sight_amount,
            );
        }
        if let Some(dof) = self.pending_dof2.take() {
            post.set_dof2_frame(dof);
        }
        if let Some(outlines) = self.pending_outlines.take() {
            post.set_outline_glows_frame(outlines);
        }
    }
    /// #48: Official CS2 `csgo_flashbang_overlay:6a69fccf` over the session's onset afterimage.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_flashbang_overlay(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output_tex: &wgpu::Texture,
        output_view: &wgpu::TextureView,
        state: &PovOverlayState,
        afterimage: &mut FlashAfterimage,
    ) {
        let [ow, oh] = self.output_size;
        let extent = wgpu::Extent3d {
            width: ow,
            height: oh,
            depth_or_array_layers: 1,
        };
        if let Some(onset) = afterimage.pending.take().or(state.flash_capture_onset_tick) {
            afterimage.capture(
                device,
                encoder,
                output_tex,
                onset,
                state.flash_view_id.clone(),
            );
        }
        let (flash_alpha, screenshot_alpha) = pov_flash_alphas(state);
        if flash_alpha <= 0.0 && screenshot_alpha <= 0.0 {
            return;
        }
        let fb = self.flashbang.get_or_insert_with(|| {
            use wgpu::TextureUsages as U;
            let pass = CsgoFlashbangOverlayPass::new(device, self.output_format);
            let (scene_copy_tex, scene_copy_view) = create_tex_2d(
                device,
                "flashbang-scene-copy",
                self.output_size,
                1,
                self.output_format,
                U::COPY_DST | U::TEXTURE_BINDING,
            );
            let (_, fallback_view) = create_tex_2d(
                device,
                "flashbang-fallback",
                [1, 1],
                1,
                self.output_format,
                U::TEXTURE_BINDING,
            );
            FlashbangResources {
                pass,
                scene_copy_tex,
                scene_copy_view,
                fallback_view,
            }
        });
        encoder.copy_texture_to_texture(
            output_tex.as_image_copy(),
            fb.scene_copy_tex.as_image_copy(),
            extent,
        );
        let (flash_view, eff_shot_alpha) = match afterimage.view_for(state) {
            Some(view) => (view, screenshot_alpha),
            None => (&fb.fallback_view, 0.0),
        };
        let params = CsgoFlashbangParams::new(flash_alpha, eff_shot_alpha, ow, oh);
        fb.pass.encode_srgb_composite(
            device,
            queue,
            encoder,
            &params,
            flash_view,
            &fb.scene_copy_view,
            output_view,
        );
    }
}

/// #50: The scene drawn at a flash onset, shown as the CS2 afterimage for the rest of that flash.
/// It belongs to the viewport session rather than the size-keyed targets, so swapchain presents
/// and readbacks at another size share one history. The composite samples it by normalized UV,
/// so a capture taken at another output size stays valid.
#[derive(Default)]
pub(super) struct FlashAfterimage {
    capture: Option<(wgpu::Texture, wgpu::TextureView)>,
    key: Option<(f64, Option<String>)>,
    /// Onset forced by the replay prime frame, independent of the replay's capture request.
    pending: Option<f64>,
}

impl FlashAfterimage {
    pub(super) fn holds(&self, onset: f64, view_id: Option<&str>) -> bool {
        self.key
            .as_ref()
            .is_some_and(|(at, id)| (at - onset).abs() < 1e-3 && id.as_deref() == view_id)
    }

    /// The next POV overlay pass captures its scene as the afterimage of `onset`. The key is held
    /// at once, so a flash primes at most once even if that pass never runs.
    pub(super) fn request(&mut self, onset: f64, view_id: Option<String>) {
        self.pending = Some(onset);
        self.key = Some((onset, view_id));
    }

    /// A capture taken before streamed models arrived may miss them, so the next paused redraw re-primes.
    pub(super) fn forget(&mut self) {
        self.key = None;
    }

    fn capture(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::Texture,
        onset: f64,
        view_id: Option<String>,
    ) {
        let size = source.size();
        if self
            .capture
            .as_ref()
            .is_none_or(|(tex, _)| tex.size() != size)
        {
            // The CS2 sampler returns linear RGB before the shader's pow(2.2).
            // Preserve the original display bytes, decoding on sample only.
            self.capture = Some(create_tex_2d(
                device,
                "flashbang-afterimage-capture",
                [size.width, size.height],
                1,
                source.format().add_srgb_suffix(),
                wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            ));
        }
        let (tex, _) = self.capture.as_ref().expect("afterimage allocated");
        encoder.copy_texture_to_texture(source.as_image_copy(), tex.as_image_copy(), size);
        self.key = Some((onset, view_id));
    }

    fn view_for(&self, state: &PovOverlayState) -> Option<&wgpu::TextureView> {
        let onset = state.flash_onset_tick?;
        self.holds(onset, state.flash_view_id.as_deref())
            .then(|| self.capture.as_ref().map(|(_, view)| view))
            .flatten()
    }
}

/// Onset to draw before a frame inside a flash. Sequential playback captures the onset itself
/// (the replay requests it on the last frame before and on the frame at the onset tick), so only
/// frames past the onset whose viewport never drew it need the replay sampled there.
pub(super) fn flash_prime_onset(
    onset: Option<f64>,
    remaining: f32,
    tick: f64,
    held: bool,
) -> Option<f64> {
    onset.filter(|&at| remaining > 0.0 && tick.floor() > at && !held)
}

/// Resolves the exact replay tick to sample when priming a flash afterimage on seek.
/// When rendering on a fixed-rate `ReplayShot` grid (e.g., 60 fps), sequential playback captures
/// the first grid frame whose `tick.floor() == onset`. Matching that grid tick aligns the primed
/// afterimage pose with sequential playback and native CS2 capture.
pub(super) fn flash_prime_capture_tick(
    onset: f64,
    target_tick: f64,
    tick_rate: f64,
    shot: Option<crate::ReplayShot>,
) -> f64 {
    if let Some(shot) = shot
        && shot.fps > 0
        && tick_rate.is_finite()
        && tick_rate > 0.0
        && onset >= shot.start_tick as f64
    {
        let step = tick_rate / f64::from(shot.fps);
        let n = ((onset - shot.start_tick as f64) / step).ceil().max(0.0);
        let grid_tick = shot.start_tick as f64 + n * step;
        if grid_tick.floor() == onset && grid_tick < target_tick {
            return grid_tick;
        }
    }
    onset
}

#[cfg(test)]
mod tests {
    use super::{flash_prime_capture_tick, flash_prime_onset};

    const ONSET: f64 = 176_251.0;

    #[test]
    fn seek_into_an_unheld_flash_primes_its_onset() {
        assert_eq!(
            flash_prime_onset(Some(ONSET), 0.70, 176_262.4, false),
            Some(ONSET)
        );
    }

    #[test]
    fn shot_grid_prime_aligns_with_sequential_onset_frame() {
        let shot = Some(crate::ReplayShot {
            start_tick: 176_240,
            fps: 60,
            pov: None,
        });
        let capture = flash_prime_capture_tick(ONSET, 176_262.4, 64.0, shot);
        let expected = 176_240.0 + 11.0 * (64.0 / 60.0);
        assert!((capture - expected).abs() < 1e-6, "{capture} vs {expected}");
        assert_eq!(
            flash_prime_capture_tick(ONSET, 176_262.4, 64.0, None),
            ONSET
        );
    }

    #[test]
    fn held_onset_frame_and_unflashed_frames_need_no_prime() {
        assert_eq!(flash_prime_onset(Some(ONSET), 0.70, 176_262.4, true), None);
        assert_eq!(
            flash_prime_onset(Some(ONSET), 0.86, 176_251.73, false),
            None
        );
        assert_eq!(flash_prime_onset(Some(ONSET), 0.0, 176_262.4, false), None);
        assert_eq!(flash_prime_onset(None, 0.0, 176_250.67, false), None);
    }
}
