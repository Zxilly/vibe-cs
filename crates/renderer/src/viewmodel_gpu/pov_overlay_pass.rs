//! Per-frame rendering for the POV optics and flashbang overlay pass.

use super::helpers::{create_copy_texture, smoothstep01};
use super::optics::zoom_progress;
use super::pov_overlay::FlashCaptureTarget;
use super::screen_fx::pov_screen_fx_params;
use super::{
    ITEM_AUG, ITEM_SG553, PovOverlayRenderer, PovOverlayState, PovOverlayUniforms,
    pov_flash_alphas, pov_weapon_optics,
};

impl PovOverlayRenderer {
    /// Renders active sniper scope, AUG/SG553 red-dot sight, and CS2 flashbang blind + afterimage
    /// over the tonemapped presentation target.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target_tex: &wgpu::Texture,
        target_view: &wgpu::TextureView,
        width: u32,
        height: u32,
        target_format: wgpu::TextureFormat,
        state: &PovOverlayState,
    ) {
        if width == 0 || height == 0 {
            return;
        }
        let item = state
            .scope_transition
            .map(|t| t.item_def)
            .or(state.weapon_item);
        let is_rifle_sight = matches!(item, Some(ITEM_AUG | ITEM_SG553));
        let is_sniper = item
            .and_then(pov_weapon_optics)
            .is_some_and(|o| o.hide_viewmodel_when_zoomed);

        let scope_opacity = if !self.has_scope_sprites || !is_sniper {
            0.0
        } else if let Some(tr) = state.scope_transition {
            let start = f32::from(u8::from(tr.from_level > 0));
            let target = f32::from(u8::from(tr.to_level > 0));
            start + (target - start) * zoom_progress(tr.item_def, tr.to_level, tr.elapsed_sec)
        } else if state.scope_alpha > 0.0 {
            state.scope_alpha.clamp(0.0, 1.0)
        } else {
            f32::from(u8::from(state.zoom_level > 0))
        };

        let sight_opacity = if !is_rifle_sight {
            0.0
        } else if let Some(tr) = state.scope_transition {
            let start = f32::from(u8::from(tr.from_level > 0));
            let target = f32::from(u8::from(tr.to_level > 0));
            start + (target - start) * zoom_progress(tr.item_def, tr.to_level, tr.elapsed_sec)
        } else {
            f32::from(u8::from(state.zoom_level > 0))
        };

        let (flash_alpha, screenshot_alpha) = pov_flash_alphas(state);
        let screen_fx = pov_screen_fx_params(&state.screen);
        if screen_fx.is_none()
            && scope_opacity <= 0.0
            && sight_opacity <= 0.0
            && flash_alpha <= 0.0
            && state.flash_capture_onset_tick.is_none()
        {
            return;
        }

        let short_side = width.min(height) as f32;
        let move_blur = smoothstep01(((state.movement - 0.25) / 0.6).clamp(0.0, 1.0));
        let blur = state.scope_inaccuracy.clamp(0.0, 1.0).max(move_blur);
        let dot_rgb = state.rifle_dot_color.unwrap_or([0.32, 1.0, 0.09]);

        // 0. First-person screen states (low HP, damage, underwater, inside smoke) under the optics.
        if let Some(params) = screen_fx {
            let size = (width, height);
            self.render_screen_fx(
                encoder,
                device,
                queue,
                target_tex,
                target_view,
                size,
                target_format,
                params,
            );
        }

        // 1. Scope or AUG/SG553 red-dot pass.
        if sight_opacity > 0.0 || scope_opacity > 0.0 {
            let (aperture_x, aperture_y, opacity, line_blur_w, pipe) = if sight_opacity > 0.0 {
                let ratio = if item == Some(ITEM_SG553) { 0.51 } else { 0.55 };
                let lens_size = (ratio * short_side).max(1.0);
                (
                    width as f32 / lens_size,
                    height as f32 / lens_size,
                    sight_opacity,
                    0.01,
                    &self.rifle_pipeline,
                )
            } else {
                let lens_size = ((790.0 / 972.0) * short_side).max(1.0);
                (
                    width as f32 / lens_size,
                    height as f32 / lens_size,
                    scope_opacity,
                    (7.0 + 21.0 * blur) / 790.0,
                    &self.sniper_pipeline,
                )
            };

            let u = PovOverlayUniforms {
                scope_params: [aperture_x, aperture_y, opacity, blur],
                extra_params: [line_blur_w, 0.0, 0.0, 0.0],
                dot_color: [dot_rgb[0], dot_rgb[1], dot_rgb[2], 1.0],
                screen_fx: [0.0; 4],
                screen_fx_extra: [0.0; 4],
                optic_params: [state.look_sway[0], state.look_sway[1], 0.0, 0.0],
            };
            queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&u));
            let bg = self.make_bind_group(
                device,
                &self.fallback_transparent,
                &self.fallback_transparent,
            );
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pov-scope-overlay-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }

        // 2. Capture flash-onset afterimage BEFORE drawing the white flash overlay so the
        //    afterimage preserves the un-blinded frame rather than an already-flashed white screen.
        if let Some(onset) = state.flash_capture_onset_tick {
            let needs_realloc = self.flash_capture.as_ref().is_none_or(|cap| {
                cap.width != width || cap.height != height || cap.format != target_format
            });
            if needs_realloc {
                let (texture, view) = create_copy_texture(
                    device,
                    "pov-flash-afterimage",
                    width,
                    height,
                    target_format,
                );
                self.flash_capture = Some(FlashCaptureTarget {
                    texture,
                    view,
                    width,
                    height,
                    format: target_format,
                    onset_tick: onset,
                    view_id: state.flash_view_id.clone(),
                });
            } else if let Some(cap) = self.flash_capture.as_mut() {
                cap.onset_tick = onset;
                cap.view_id.clone_from(&state.flash_view_id);
            }
            let cap = self.flash_capture.as_ref().expect("flash capture");
            encoder.copy_texture_to_texture(
                target_tex.as_image_copy(),
                cap.texture.as_image_copy(),
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }

        // 3. Flashbang blind + captured afterimage pass.
        if flash_alpha > 0.0 {
            self.ensure_scene_copy(device, width, height, target_format);
            let scene_copy = self.scene_copy.as_ref().expect("scene copy");
            encoder.copy_texture_to_texture(
                target_tex.as_image_copy(),
                scene_copy.texture.as_image_copy(),
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );

            let matches_capture = self.flash_capture.as_ref().is_some_and(|cap| {
                state
                    .flash_onset_tick
                    .is_some_and(|o| (o - cap.onset_tick).abs() < 1e-3)
                    && cap.view_id == state.flash_view_id
            });
            let (flash_view, eff_shot_alpha) = if matches_capture {
                (&self.flash_capture.as_ref().unwrap().view, screenshot_alpha)
            } else {
                (&self.fallback_transparent, 0.0)
            };

            let u = PovOverlayUniforms {
                scope_params: [1.0, 1.0, 0.0, 0.0],
                extra_params: [0.01, flash_alpha, eff_shot_alpha, 0.0],
                dot_color: [dot_rgb[0], dot_rgb[1], dot_rgb[2], 1.0],
                screen_fx: [0.0; 4],
                screen_fx_extra: [0.0; 4],
                optic_params: [0.0; 4],
            };
            queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&u));
            let bg = self.make_bind_group(device, &scene_copy.view, flash_view);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pov-flash-overlay-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.flash_pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}
