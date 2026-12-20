//! Native Vulkan/DX12 `wgpu` 3D renderer for Vibe CS.
//!
//! Replaces the browser WebGPU / Three.js TSL pipeline with a dedicated Rust renderer that:
//! - Loads Source 2 maps directly from CS2 VPK archives into memory (`NativeMapScene`) with
//!   zero intermediate binary serialization or JS/IPC copies.
//! - Uses a compact set of 12 precompiled native WGSL pipelines backed by a persistent disk
//!   `wgpu::PipelineCache` (Vulkan `VkPipelineCache`) for millisecond warm starts.
//! - Renders offscreen on a dedicated native Vulkan thread into persistent RGBA8 targets and
//!   streams raw binary frame packets over Tauri IPC directly to a normal `<canvas>`, eliminating
//!   transparent-window HWND compositing and airspace bugs.

pub mod actor_cosmetics_gpu;
pub mod actor_probes_gpu;
pub mod animation_rig;
pub mod camera;
pub mod decals_gpu;
pub mod engine;
pub mod fire_gpu;
pub mod fx_gpu;
pub mod gpu;
pub mod host;
mod host_present;
mod host_worker;
pub mod map_gpu;
pub mod map_lighting_gpu;
pub mod pipelines;
pub mod post_gpu;
pub mod ragdoll;
pub mod replay_store;
pub mod scene;
pub mod shadows_gpu;
pub mod smoke_gpu;
pub mod upscaler_vk;
pub mod viewmodel_gpu;
pub mod volumetric_fog_gpu;
pub mod water_hooks_gpu;
pub mod win32_surface;

pub use camera::{
    CameraMode, CameraRig, EyeOverride, source_horizontal_to_vertical_fov_deg,
    source_quat_to_forward_up,
};
pub use engine::{
    DEFAULT_VIEWPORT_ID, FsrMode, NativeSceneEngine, QualityLevel, RenderQuality, ShadowMode,
    UpscalerMethod, ViewportSession,
};
pub use gpu::{GpuContext, GpuError};
pub use host::{CameraInput, NativeViewportHost, RendererInfo};
pub use replay_store::{
    NativeReplayStore, ReplayBombPhase, ReplayBombTransition, ReplayBreakableTransition,
    ReplayCameraDiagnostic, ReplayDecalCursor, ReplayLookCosmetics, ReplayRosterEntry, ReplayRound,
    ReplayShot, ReplayStoreError, ReplaySupplements, ReplayViewControl,
};
pub use scene::{
    RenderAim, RenderBombState, RenderCameraSample, RenderCharmState, RenderCombatEvent,
    RenderDroppedWeapon, RenderFireCell, RenderFireRay, RenderGloveState, RenderInventoryWeapon,
    RenderPaintState, RenderPlayerState, RenderPose, RenderPoseFrame, RenderPoseSample,
    RenderPovPresentation, RenderPropState, RenderStickerState, RenderTracerState,
    RenderUtilityState, SceneFrameSnapshot,
};

#[cfg(test)]
#[path = "lib_tests/mod.rs"]
mod tests;
