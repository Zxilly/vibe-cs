//! Dynamic replay scene state (players, cosmetics, weapons, grenades, volumetric smoke, ground
//! fire, combat events, C4, camera) and lightweight overlay primitive generation for the native
//! `wgpu` renderer.

mod blast_shake;
mod camera_logic;
mod player_types;
mod primitives;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_blast_shake;
#[cfg(test)]
mod tests_camera_parity;
mod world_types;

pub(crate) use self::world_types::{ResolvedDeathFrame, ScreenHitStyle};
pub use self::{
    blast_shake::{
        HE_SHAKE_DURATION_SEC, HE_SHAKE_RADIUS, he_blast_shake_angles, he_shake_envelope,
    },
    camera_logic::{
        CameraView, ReplayCameraPose, active_pov_player, apply_camera_for_snapshot,
        cutaway_clip_plane, follow_camera_target, is_pov_mode, pick_player,
        reset_camera_for_snapshot, resolve_camera_sample, weapon_name_to_item_def,
    },
    player_types::{
        RenderAim, RenderCharmState, RenderFlashMode, RenderGloveState, RenderInventoryWeapon,
        RenderPaintState, RenderPlayerState, RenderPose, RenderPoseFrame, RenderPoseSample,
        RenderStickerState,
    },
    primitives::build_dynamic_primitives,
    world_types::{
        RenderBombState, RenderCameraSample, RenderCombatEvent, RenderDroppedWeapon,
        RenderFireCell, RenderFireRay, RenderHitPose, RenderPovPresentation, RenderPropState,
        RenderTracerState, RenderUtilityState, SceneFrameSnapshot,
    },
};
