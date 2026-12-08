//! First-person CS2 screen states drawn by the POV overlay pass: low-HP desaturation with a red
//! edge pulse, directional damage vignette, underwater grade + wave warp and inside-smoke grade.
//! Fully skipped (no copy, no draw) when none of them is active.

use super::helpers::create_copy_texture;
use super::pov_overlay::SceneCopyTarget;
use super::{PovOverlayRenderer, PovOverlayUniforms};

/// HP below which the low-health grade kicks in (dead players get no grade).
pub const POV_LOW_HEALTH_THRESHOLD: i32 = 35;
/// Lifetime of the directional damage indicator after a `Hurt` event.
pub const POV_DAMAGE_INDICATOR_SEC: f32 = 1.0;

/// Most recent damage taken by the POV player.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PovDamageHit {
    /// Attacker bearing relative to the view in radians (0 = ahead, +pi/2 = right).
    pub view_yaw_rad: f32,
    /// Seconds since the hit.
    pub age_sec: f32,
}

/// Camera / player state feeding the first-person screen FX.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PovScreenState {
    pub health: i32,
    pub damage: Option<PovDamageHit>,
    /// Eye below an active water surface.
    pub underwater: bool,
    /// Smoke density `[0, 1]` sampled from the occupied voxels at the eye.
    pub smoke_density: f32,
    /// Seconds driving the HP pulse and water warp.
    pub time_sec: f32,
}

/// `[[low_hp, damage, underwater, smoke], [damage_yaw, time, 0, 0]]`, or `None` when inactive.
#[must_use]
pub fn pov_screen_fx_params(s: &PovScreenState) -> Option<[[f32; 4]; 2]> {
    let low_hp = if s.health > 0 && s.health < POV_LOW_HEALTH_THRESHOLD {
        0.4 + 0.6 * (1.0 - s.health as f32 / POV_LOW_HEALTH_THRESHOLD as f32)
    } else {
        0.0
    };
    let (damage, yaw) = s
        .damage
        .filter(|d| (0.0..POV_DAMAGE_INDICATOR_SEC).contains(&d.age_sec))
        .map_or((0.0, 0.0), |d| (1.0 - d.age_sec / POV_DAMAGE_INDICATOR_SEC, d.view_yaw_rad));
    let underwater = f32::from(u8::from(s.underwater));
    let smoke = s.smoke_density.clamp(0.0, 1.0);
    if low_hp <= 0.0 && damage <= 0.0 && underwater <= 0.0 && smoke <= 0.0 {
        return None;
    }
    Some([[low_hp, damage, underwater, smoke], [yaw, s.time_sec, 0.0, 0.0]])
}

impl PovOverlayRenderer {
    /// Copies the presented frame and redraws it through `fs_screen_fx`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_screen_fx(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target_tex: &wgpu::Texture,
        target_view: &wgpu::TextureView,
        size: (u32, u32),
        target_format: wgpu::TextureFormat,
        params: [[f32; 4]; 2],
    ) {
        let (width, height) = size;
        let scene_copy = self.ensure_scene_copy(device, width, height, target_format);
        encoder.copy_texture_to_texture(
            target_tex.as_image_copy(),
            scene_copy.texture.as_image_copy(),
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        let u = PovOverlayUniforms {
            screen_fx: params[0],
            screen_fx_extra: params[1],
            ..bytemuck::Zeroable::zeroed()
        };
        queue.write_buffer(&self.screen_fx_buf, 0, bytemuck::bytes_of(&u));
        let scene_view = self.scene_copy.as_ref().expect("scene copy").view.clone();
        let bg = self.make_bind_group_with(device, &self.screen_fx_buf, &scene_view, &self.fallback_transparent);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("pov-screen-fx-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.screen_fx_pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Scene-copy texture shared by the screen FX and flashbang passes (reallocated on resize).
    pub(super) fn ensure_scene_copy(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> &SceneCopyTarget {
        let needs_realloc = self
            .scene_copy
            .as_ref()
            .is_none_or(|c| c.width != width || c.height != height || c.format != format);
        if needs_realloc {
            let (texture, view) = create_copy_texture(device, "pov-scene-copy", width, height, format);
            self.scene_copy = Some(SceneCopyTarget { texture, view, width, height, format });
        }
        self.scene_copy.as_ref().expect("scene copy")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_fx_is_a_no_op_when_no_state_is_active() {
        assert_eq!(pov_screen_fx_params(&PovScreenState::default()), None);
        let healthy = PovScreenState { health: 100, time_sec: 3.0, ..PovScreenState::default() };
        assert_eq!(pov_screen_fx_params(&healthy), None);
        let stale_hit = PovScreenState {
            health: 80,
            damage: Some(PovDamageHit { view_yaw_rad: 1.0, age_sec: POV_DAMAGE_INDICATOR_SEC + 0.1 }),
            ..PovScreenState::default()
        };
        assert_eq!(pov_screen_fx_params(&stale_hit), None);
    }

    #[test]
    fn screen_fx_activates_each_cs2_state() {
        let low = pov_screen_fx_params(&PovScreenState { health: 20, ..PovScreenState::default() }).unwrap();
        assert!(low[0][0] > 0.4);
        let hit = PovScreenState {
            health: 90,
            damage: Some(PovDamageHit { view_yaw_rad: -1.2, age_sec: 0.25 }),
            ..PovScreenState::default()
        };
        let hit = pov_screen_fx_params(&hit).unwrap();
        assert!((hit[0][1] - 0.75).abs() < 1e-5 && (hit[1][0] + 1.2).abs() < 1e-5);
        let water = pov_screen_fx_params(&PovScreenState { health: 90, underwater: true, ..PovScreenState::default() });
        assert_eq!(water.unwrap()[0][2], 1.0);
        let smoke = pov_screen_fx_params(&PovScreenState { health: 90, smoke_density: 0.6, ..PovScreenState::default() });
        assert_eq!(smoke.unwrap()[0][3], 0.6);
    }
}
