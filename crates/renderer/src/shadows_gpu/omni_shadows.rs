//! Full-sphere 6-face planar omni local dynamic shadows.
//!
//! Tiled local atlas layout (`LOCAL_SHADOW_ATLAS_SIZE` = 2048, a 4x4 grid of 512px tiles inside the
//! single `shadow_local_depth` binding, so the `@group(3)` layout is unchanged):
//! - tiles `0..=3` (row 0): Spot / Barn / Rect directional local slots,
//! - tiles `4..=9`: omni caster 0 faces `+X, -X, +Y, -Y, +Z, -Z`,
//! - tiles `10..=15`: omni caster 1 faces `+X, -X, +Y, -Y, +Z, -Z`.
//!
//! Each face is a planar perspective frustum of [`OMNI_FACE_FOV_DEG`]: the 90 degree cube face plus a
//! ~9 texel guard band, so receivers projected through their dominant-axis face always land inside the
//! rendered tile with room for PCF taps and normal offsets (no cube-edge leaks or seams).

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

use crate::camera::{look_at_rh, perspective_rh};

use super::{
    CLIP_TO_TEX_WGPU, LOCAL_ATLAS_GRID, LOCAL_ATLAS_TILE_COUNT, LOCAL_SHADOW_TILE_SIZE,
    MAX_LOCAL_SHADOW_SLOTS, MAX_OMNI_SHADOW_CASTERS, ShadowSystem,
    uniforms::{LocalShadowSlotState, ShadowPassUniforms},
};

/// Number of planar cube faces rendered per omni caster.
pub(super) const OMNI_FACE_COUNT: usize = 6;
/// Per-face FOV: 90 degree cube face plus a guard band (`tan(46deg)` leaves ~8.8 texels per side at 512px).
pub(super) const OMNI_FACE_FOV_DEG: f32 = 92.0;
/// Total omni face tiles inside the local atlas.
pub(super) const OMNI_FACE_TILE_COUNT: usize = MAX_OMNI_SHADOW_CASTERS * OMNI_FACE_COUNT;

const _: () = assert!(MAX_LOCAL_SHADOW_SLOTS + OMNI_FACE_TILE_COUNT <= LOCAL_ATLAS_TILE_COUNT);

/// Face forward axes in renderer (Y-up) world space; order matches `omni_shadow_face_index` in WGSL.
pub(super) const OMNI_FACE_DIRS: [Vec3; OMNI_FACE_COUNT] = [
    Vec3::X,
    Vec3::NEG_X,
    Vec3::Y,
    Vec3::NEG_Y,
    Vec3::Z,
    Vec3::NEG_Z,
];
const OMNI_FACE_UPS: [Vec3; OMNI_FACE_COUNT] =
    [Vec3::Y, Vec3::Y, Vec3::NEG_Z, Vec3::Z, Vec3::Y, Vec3::Y];

/// Pixel origin of atlas tile `tile` (row-major 4x4 grid).
pub(super) const fn atlas_tile_viewport(tile: usize) -> (u32, u32) {
    (
        (tile % LOCAL_ATLAS_GRID) as u32 * LOCAL_SHADOW_TILE_SIZE,
        (tile / LOCAL_ATLAS_GRID) as u32 * LOCAL_SHADOW_TILE_SIZE,
    )
}

/// Normalized `[u_min, v_min, u_size, v_size]` rect of atlas tile `tile`.
pub(super) fn atlas_tile_rect(tile: usize) -> [f32; 4] {
    let inv = 1.0 / LOCAL_ATLAS_GRID as f32;
    [
        (tile % LOCAL_ATLAS_GRID) as f32 * inv,
        (tile / LOCAL_ATLAS_GRID) as f32 * inv,
        inv,
        inv,
    ]
}

/// Atlas tile index of face `face` of omni caster `omni`.
pub(super) const fn omni_face_tile(omni: usize, face: usize) -> usize {
    MAX_LOCAL_SHADOW_SLOTS + omni * OMNI_FACE_COUNT + face
}

/// One active dynamic omni caster with its six planar face projections.
#[derive(Debug, Clone, Copy)]
pub(super) struct OmniShadowSlotState {
    pub(super) light_index: i32,
    pub(super) position: Vec3,
    pub(super) face_view_proj: [Mat4; OMNI_FACE_COUNT],
    pub(super) face_shadow: [Mat4; OMNI_FACE_COUNT],
}

impl Default for OmniShadowSlotState {
    fn default() -> Self {
        Self {
            light_index: -1,
            position: Vec3::ZERO,
            face_view_proj: [Mat4::IDENTITY; OMNI_FACE_COUNT],
            face_shadow: [Mat4::IDENTITY; OMNI_FACE_COUNT],
        }
    }
}

impl OmniShadowSlotState {
    /// Builds the six `+X, -X, +Y, -Y, +Z, -Z` face projections around `position`.
    pub(super) fn new(light_index: i32, position: Vec3, near: f32, far: f32) -> Self {
        let proj = perspective_rh(OMNI_FACE_FOV_DEG.to_radians(), 1.0, near, far);
        let face_view_proj: [Mat4; OMNI_FACE_COUNT] = std::array::from_fn(|f| {
            proj * look_at_rh(position, position + OMNI_FACE_DIRS[f], OMNI_FACE_UPS[f])
        });
        let face_shadow = face_view_proj.map(|vp| CLIP_TO_TEX_WGPU * vp);
        Self {
            light_index,
            position,
            face_view_proj,
            face_shadow,
        }
    }
}

/// Directional (Spot / Barn / Rect) and omni local shadow casters selected for this frame.
#[derive(Debug, Default)]
pub(super) struct LocalShadowSelection {
    pub(super) directional: Vec<LocalShadowSlotState>,
    pub(super) omni: Vec<OmniShadowSlotState>,
}

/// Omni cube-face block appended to `ShadowSystemUniforms` (matches `OmniShadowUniforms` in WGSL,
/// 1008 bytes, 16-byte aligned).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct OmniShadowUniforms {
    /// `omni * 6 + face` world-to-tile-texture matrices (faces `+X, -X, +Y, -Y, +Z, -Z`).
    pub face_matrices: [[[f32; 4]; 4]; OMNI_FACE_TILE_COUNT],
    /// `omni * 6 + face` atlas tile rects `[u_min, v_min, u_size, v_size]`.
    pub face_tiles: [[f32; 4]; OMNI_FACE_TILE_COUNT],
    /// Omni caster world positions (`xyz`), `w` unused.
    pub pos: [[f32; 4]; MAX_OMNI_SHADOW_CASTERS],
    /// `[light_index0, light_index1, active_omni_count, 0]` (`-1` = unused).
    pub slots: [i32; 4],
}

impl Default for OmniShadowUniforms {
    fn default() -> Self {
        Self {
            face_matrices: [Mat4::IDENTITY.to_cols_array_2d(); OMNI_FACE_TILE_COUNT],
            face_tiles: std::array::from_fn(|i| atlas_tile_rect(MAX_LOCAL_SHADOW_SLOTS + i)),
            pos: [[0.0; 4]; MAX_OMNI_SHADOW_CASTERS],
            slots: [-1, -1, 0, 0],
        }
    }
}

/// Packs up to [`MAX_OMNI_SHADOW_CASTERS`] active omni casters into the uniform block.
pub(super) fn pack_omni_uniforms(slots: &[OmniShadowSlotState]) -> OmniShadowUniforms {
    let mut u = OmniShadowUniforms::default();
    let count = slots.len().min(MAX_OMNI_SHADOW_CASTERS);
    for (o, slot) in slots.iter().take(count).enumerate() {
        for (f, m) in slot.face_shadow.iter().enumerate() {
            u.face_matrices[o * OMNI_FACE_COUNT + f] = m.to_cols_array_2d();
        }
        u.pos[o] = [slot.position.x, slot.position.y, slot.position.z, 0.0];
        u.slots[o] = slot.light_index;
    }
    u.slots[2] = count as i32;
    u
}

impl ShadowSystem {
    /// Stores the selected omni casters and uploads one depth-pass uniform per cube face tile.
    pub(super) fn write_omni_shadow_passes(
        &mut self,
        queue: &wgpu::Queue,
        omni: &[OmniShadowSlotState],
    ) {
        self.omni_slots = [OmniShadowSlotState::default(); MAX_OMNI_SHADOW_CASTERS];
        self.active_omni_count = omni.len().min(MAX_OMNI_SHADOW_CASTERS);
        for (o, slot) in omni.iter().take(self.active_omni_count).enumerate() {
            self.omni_slots[o] = *slot;
            for (f, (dir, vp)) in OMNI_FACE_DIRS
                .iter()
                .zip(slot.face_view_proj.iter())
                .enumerate()
            {
                let pass_u = ShadowPassUniforms {
                    light_view_proj: vp.to_cols_array_2d(),
                    clip_plane: [0.0, -1.0, 0.0, 1e9],
                    light_dir_flags: [dir.x, dir.y, dir.z, 0.0],
                };
                queue.write_buffer(
                    &self.local_pass_uniform_bufs[omni_face_tile(o, f)],
                    0,
                    bytemuck::bytes_of(&pass_u),
                );
            }
        }
    }

    /// Packed omni uniforms for the active casters.
    pub(super) fn omni_uniforms(&self) -> OmniShadowUniforms {
        pack_omni_uniforms(&self.omni_slots[..self.active_omni_count])
    }

    /// Light indices of active omni casters (`-1` = unused).
    pub(super) fn omni_light_indices(&self) -> [i32; MAX_OMNI_SHADOW_CASTERS] {
        std::array::from_fn(|o| {
            if o < self.active_omni_count {
                self.omni_slots[o].light_index
            } else {
                -1
            }
        })
    }
}
