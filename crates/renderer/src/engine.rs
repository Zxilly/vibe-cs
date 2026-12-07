//! Persistent offscreen native `wgpu` rendering engine producing RGBA8 frame packets for
//! Tauri binary IPC presentation and headless PNG verification.
//!
//! Supports multiple independent [`ViewportSession`]s keyed by `viewport_id` sharing one GPU
//! [`GpuMapScene`] and [`GpuActorPack`].

use std::{collections::HashMap, path::Path};

use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};
use vibe_cs_source_assets::{NativeActorPack, NativeMapScene};
use wgpu::util::DeviceExt;

use crate::{
    actors_gpu::GpuActorPack,
    camera::{CameraMatrices, CameraMode, CameraRig, look_at_rh, source_to_world},
    gpu::{GpuContext, GpuError},
    map_gpu::{DrawBucket, GpuBatch, GpuMapScene},
    pipelines::{
        DEPTH_FORMAT, FrameUniforms, HDR_FORMAT, PipelineSet, PostUniforms,
        PrimitiveFrameUniforms, SampledPipelines, SkyUniforms,
    },
    scene::{
        SceneFrameSnapshot, apply_camera_for_snapshot, build_dynamic_primitives,
        cutaway_clip_plane, pick_player, reset_camera_for_snapshot,
    },
};

pub const DEFAULT_VIEWPORT_ID: &str = "default";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QualityLevel {
    Off,
    Medium,
    High,
}

impl QualityLevel {
    #[must_use]
    pub const fn ao_strength(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Medium => 0.35,
            Self::High => 0.55,
        }
    }

    #[must_use]
    pub const fn pom_strength(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Medium => 0.65,
            Self::High => 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShadowMode {
    Sun,
    All,
}

const fn default_resolution_scale() -> f32 {
    1.0
}
const fn default_exposure_bias() -> f32 {
    1.0
}
const fn default_msaa_samples() -> u32 {
    4
}
const fn default_ao_level() -> QualityLevel {
    QualityLevel::Medium
}
const fn default_shadow_mode() -> ShadowMode {
    ShadowMode::All
}
const fn default_pom_level() -> QualityLevel {
    QualityLevel::High
}
const fn default_bloom_enabled() -> bool {
    true
}
const fn default_fsr_sharpness() -> f32 {
    0.2
}

/// Render quality settings synchronized with the frontend 7-control quality popover.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderQuality {
    #[serde(default = "default_resolution_scale")]
    pub resolution_scale: f32,
    #[serde(default = "default_exposure_bias")]
    pub exposure_bias: f32,
    #[serde(default = "default_msaa_samples")]
    pub msaa_samples: u32,
    #[serde(default = "default_ao_level")]
    pub ao_level: QualityLevel,
    #[serde(default = "default_shadow_mode")]
    pub shadow_mode: ShadowMode,
    #[serde(default = "default_pom_level")]
    pub pom_level: QualityLevel,
    #[serde(default = "default_bloom_enabled")]
    pub bloom_enabled: bool,
    #[serde(default = "default_fsr_sharpness")]
    pub fsr_sharpness: f32,
}

impl Default for RenderQuality {
    fn default() -> Self {
        Self {
            resolution_scale: default_resolution_scale(),
            exposure_bias: default_exposure_bias(),
            msaa_samples: default_msaa_samples(),
            ao_level: default_ao_level(),
            shadow_mode: default_shadow_mode(),
            pom_level: default_pom_level(),
            bloom_enabled: default_bloom_enabled(),
            fsr_sharpness: default_fsr_sharpness(),
        }
    }
}

struct OffscreenTargets {
    width: u32,
    height: u32,
    sample_count: u32,
    padded_bpr: u32,
    msaa_hdr_view: Option<wgpu::TextureView>,
    resolve_hdr_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    post_bg: wgpu::BindGroup,
    output_tex: wgpu::Texture,
    output_view: wgpu::TextureView,
    staging_buf: wgpu::Buffer,
}

/// Independent per-viewport rendering session sharing the engine's GPU map and actor assets.
pub struct ViewportSession {
    pub camera: CameraRig,
    pub snapshot: SceneFrameSnapshot,
    pub quality: RenderQuality,
    targets: Option<OffscreenTargets>,
    pub last_aspect: f32,
    pub last_aperture: [f32; 4],
    pub elapsed_sec: f32,
    framed_map: Option<String>,
}

impl std::fmt::Debug for ViewportSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewportSession")
            .field("mode", &self.camera.mode)
            .field("quality", &self.quality)
            .field("last_aspect", &self.last_aspect)
            .field("framed_map", &self.framed_map)
            .finish_non_exhaustive()
    }
}

impl Default for ViewportSession {
    fn default() -> Self {
        Self {
            camera: CameraRig::default(),
            snapshot: SceneFrameSnapshot::default(),
            quality: RenderQuality::default(),
            targets: None,
            last_aspect: 16.0 / 9.0,
            last_aperture: [0.0, 0.0, 1.0, 1.0],
            elapsed_sec: 0.0,
            framed_map: None,
        }
    }
}

/// Core stateful native `wgpu` 3D renderer serving multiple independent [`ViewportSession`]s.
pub struct NativeSceneEngine {
    pub gpu: GpuContext,
    pub pipelines: PipelineSet,
    pub map: Option<GpuMapScene>,
    pub map_name: Option<String>,
    pub actors: Option<GpuActorPack>,
    sessions: HashMap<String, ViewportSession>,
    output_format: wgpu::TextureFormat,
    post_uniform_buf: wgpu::Buffer,
    post_sampler: wgpu::Sampler,
    prim_uniform_buf: wgpu::Buffer,
    prim_bg: wgpu::BindGroup,
    actor_bones_buf: wgpu::Buffer,
    actor_bones_cap: usize,
    actor_skin_bg: wgpu::BindGroup,
    actor_bones_scratch: Vec<[[f32; 4]; 4]>,
}

impl std::fmt::Debug for NativeSceneEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeSceneEngine")
            .field("adapter", &self.gpu.adapter_name)
            .field("backend", &self.gpu.backend)
            .field("map_name", &self.map_name)
            .field("session_count", &self.sessions.len())
            .finish_non_exhaustive()
    }
}

impl NativeSceneEngine {
    /// Creates an offscreen native Vulkan/DX12/Metal engine backed by the disk pipeline cache.
    pub fn new_headless(cache_dir: Option<&Path>) -> Result<Self, GpuError> {
        let gpu = GpuContext::new(cache_dir)?;
        Ok(Self::from_gpu(gpu, wgpu::TextureFormat::Rgba8UnormSrgb))
    }

    /// Creates an engine using an initialized [`GpuContext`] and target RGBA8 format.
    pub fn from_gpu(gpu: GpuContext, output_format: wgpu::TextureFormat) -> Self {
        let pipelines = PipelineSet::new(&gpu, output_format);
        let post_uniform_buf = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("post-uniforms"),
            contents: bytemuck::bytes_of(&PostUniforms {
                tone_curve: [0.0, 0.001, 0.0, 0.001],
                tone_range: [1.0, 2.8, 2.83, 1.0],
                aperture: [0.0, 0.0, 1.0, 1.0],
                post_flags: [0.0, 4.0, 24_000.0, 0.35],
                proj_info: [1280.0, 720.0, 1.0, 0.6],
                effect_params: [1.0, 0.2, 0.0, 0.0],
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let post_sampler = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("post-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let prim_uniform_buf = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("prim-uniforms"),
            contents: bytemuck::bytes_of(&PrimitiveFrameUniforms {
                view_proj: Mat4::IDENTITY.to_cols_array_2d(),
                eye_pos: [0.0; 4],
                sun_dir: [0.0, 1.0, 0.0, 0.0],
                sun_color: [1.0; 4],
                sky_color: [0.5, 0.65, 0.9, 1.0],
                ground_color: [0.22, 0.2, 0.18, 1.0],
                clip_plane: [0.0, -1.0, 0.0, 1e9],
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let prim_bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("prim-bg"),
            layout: &pipelines.prim_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: prim_uniform_buf.as_entire_binding(),
            }],
        });

        let initial_bone_cap = 2048usize;
        let actor_bones_buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("actor-skin-bones"),
            size: (initial_bone_cap * std::mem::size_of::<[[f32; 4]; 4]>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let actor_skin_bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("actor-skin-bg"),
            layout: &pipelines.actor_skin_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: actor_bones_buf.as_entire_binding(),
            }],
        });

        Self {
            gpu,
            pipelines,
            map: None,
            map_name: None,
            actors: None,
            sessions: HashMap::new(),
            output_format,
            post_uniform_buf,
            post_sampler,
            prim_uniform_buf,
            prim_bg,
            actor_bones_buf,
            actor_bones_cap: initial_bone_cap,
            actor_skin_bg,
            actor_bones_scratch: Vec::with_capacity(initial_bone_cap),
        }
    }

    /// Ensures a viewport session exists for `viewport_id`, framing the currently loaded map if any.
    pub fn ensure_viewport(&mut self, viewport_id: &str) -> &mut ViewportSession {
        if !self.sessions.contains_key(viewport_id) {
            let mut session = ViewportSession::default();
            if let Some(map) = &self.map {
                session.camera.frame_bounds(map.world_min, map.world_max);
                session.framed_map.clone_from(&self.map_name);
            }
            self.sessions.insert(viewport_id.to_owned(), session);
        }
        self.sessions.get_mut(viewport_id).expect("session inserted")
    }

    /// Creates a viewport session explicitly.
    pub fn create_viewport(&mut self, viewport_id: &str) {
        let _ = self.ensure_viewport(viewport_id);
    }

    /// Destroys a viewport session and frees its offscreen GPU targets without unloading the shared map.
    pub fn destroy_viewport(&mut self, viewport_id: &str) {
        self.sessions.remove(viewport_id);
    }

    #[must_use]
    pub fn session(&self, viewport_id: &str) -> Option<&ViewportSession> {
        self.sessions.get(viewport_id)
    }

    pub fn session_mut(&mut self, viewport_id: &str) -> &mut ViewportSession {
        self.ensure_viewport(viewport_id)
    }

    #[must_use]
    pub fn viewport_count(&self) -> usize {
        self.sessions.len()
    }

    /// Uploads an in-memory CS2 [`NativeActorPack`] (CT/T agents + 3D weapons + clips) to GPU.
    pub fn load_actor_pack(&mut self, pack: &NativeActorPack) -> f64 {
        let gpu_pack = GpuActorPack::upload(&self.gpu, &self.pipelines, pack);
        let upload_ms = gpu_pack.upload_ms;
        self.actors = Some(gpu_pack);
        upload_ms
    }

    /// Uploads an in-memory [`NativeMapScene`] directly onto the GPU and frames active viewports.
    pub fn load_map_scene(&mut self, map_name: String, scene: &NativeMapScene) -> f64 {
        let gpu_map = GpuMapScene::upload(&self.gpu, &self.pipelines, scene);
        let upload_ms = gpu_map.upload_ms;
        let bounds = (gpu_map.world_min, gpu_map.world_max);
        for session in self.sessions.values_mut() {
            if session.framed_map.as_deref() != Some(map_name.as_str()) {
                session.camera.frame_bounds(bounds.0, bounds.1);
                session.framed_map = Some(map_name.clone());
            }
        }
        self.map = Some(gpu_map);
        self.map_name = Some(map_name);
        upload_ms
    }

    pub fn unload_map(&mut self) {
        self.map = None;
        self.map_name = None;
        for session in self.sessions.values_mut() {
            session.framed_map = None;
        }
    }

    pub fn set_snapshot_for(&mut self, viewport_id: &str, snap: SceneFrameSnapshot) {
        let session = self.ensure_viewport(viewport_id);
        apply_camera_for_snapshot(&mut session.camera, &snap);
        session.snapshot = snap;
    }

    pub fn set_snapshot(&mut self, snap: SceneFrameSnapshot) {
        self.set_snapshot_for(DEFAULT_VIEWPORT_ID, snap);
    }

    pub fn set_quality_for(&mut self, viewport_id: &str, quality: RenderQuality) {
        let session = self.ensure_viewport(viewport_id);
        session.quality = quality;
    }

    pub fn reset_camera_for(&mut self, viewport_id: &str) {
        let bounds = self.map.as_ref().map(|m| (m.world_min, m.world_max));
        let session = self.ensure_viewport(viewport_id);
        reset_camera_for_snapshot(&mut session.camera, &session.snapshot, bounds);
    }

    pub fn pick_player_for(&self, viewport_id: &str, u: f32, v: f32) -> Option<String> {
        let session = self.sessions.get(viewport_id)?;
        let [ax0, ay0, ax1, ay1] = session.last_aperture;
        if u < ax0 || u > ax1 || v < ay0 || v > ay1 {
            return None;
        }
        let local_u = (u - ax0) / (ax1 - ax0).max(1e-4);
        let local_v = (v - ay0) / (ay1 - ay0).max(1e-4);
        let (origin, dir) = session
            .camera
            .ray_from_uv(local_u, local_v, session.last_aspect);
        pick_player(&session.snapshot, origin, dir)
    }

    /// Renders a single offscreen frame for `viewport_id` scaled by `session.quality.resolution_scale`
    /// and returns `[width_u32_le, height_u32_le, ...tightly_packed_rgba8]`.
    pub fn render_frame_packet_for(
        &mut self,
        viewport_id: &str,
        css_width: u32,
        css_height: u32,
        dt_sec: f32,
    ) -> Vec<u8> {
        let _ = self.ensure_viewport(viewport_id);

        // Compute dimensions, sample count, and step camera damping.
        let (render_w, render_h, samples, aperture, cam, clip_plane, quality, elapsed_sec) = {
            let session = self.sessions.get_mut(viewport_id).expect("session exists");
            session.elapsed_sec += dt_sec;
            let _ = session.camera.step_damping(dt_sec);

            let scale = session.quality.resolution_scale.clamp(0.5, 1.5);
            let render_w = ((css_width.max(2) as f32 * scale).round() as u32).clamp(2, 2560);
            let render_h = ((css_height.max(2) as f32 * scale).round() as u32).clamp(2, 1440);
            let samples = self.gpu.resolve_sample_count(session.quality.msaa_samples);

            let aperture = compute_aperture_rect(
                session.camera.mode,
                render_w,
                render_h,
                session.snapshot.camera_aspect_ratio,
            );
            session.last_aspect = aperture.scene_aspect;
            session.last_aperture = aperture.uv;

            let cam = session.camera.matrices(aperture.scene_aspect);
            let clip_plane = cutaway_clip_plane(&session.snapshot, session.camera.mode);
            (
                render_w,
                render_h,
                samples,
                aperture,
                cam,
                clip_plane,
                session.quality,
                session.elapsed_sec,
            )
        };

        // Ensure pipeline variant for the session's MSAA sample count is compiled.
        self.pipelines.ensure_variant(&self.gpu, samples);

        // Ensure session-local offscreen targets match `(render_w, render_h, samples)`.
        {
            let needs_alloc = self
                .sessions
                .get(viewport_id)
                .and_then(|s| s.targets.as_ref())
                .is_none_or(|t| {
                    t.width != render_w || t.height != render_h || t.sample_count != samples
                });
            if needs_alloc {
                let new_targets = create_offscreen_targets(
                    &self.gpu.device,
                    &self.pipelines,
                    self.output_format,
                    &self.post_uniform_buf,
                    &self.post_sampler,
                    render_w,
                    render_h,
                    samples,
                );
                if let Some(session) = self.sessions.get_mut(viewport_id) {
                    session.targets = Some(new_targets);
                }
            }
        }

        // Apply this viewport's dynamic prop states to the shared GPU map right before encoding.
        if let Some(map) = &mut self.map
            && let Some(session) = self.sessions.get(viewport_id)
        {
            map.apply_dynamic_props(&self.gpu.queue, &session.snapshot.dynamic_props);
        }

        let session = self.sessions.get(viewport_id).expect("session exists");
        let device = &self.gpu.device;
        let queue = &self.gpu.queue;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("vibe-cs-frame-encoder"),
        });

        let has_actor_models = self.actors.is_some() && self.map.is_some();
        let (opaque_prims, alpha_prims) =
            build_dynamic_primitives(&session.snapshot, session.camera.mode, has_actor_models);

        let queued_actors = if let Some(actors) = &self.actors {
            actors.build_frame_draws(
                &session.snapshot,
                session.camera.mode,
                elapsed_sec,
                &mut self.actor_bones_scratch,
            )
        } else {
            Vec::new()
        };
        if !self.actor_bones_scratch.is_empty() {
            if self.actor_bones_scratch.len() > self.actor_bones_cap {
                let new_cap = self.actor_bones_scratch.len().next_power_of_two();
                self.actor_bones_buf = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("actor-skin-bones"),
                    size: (new_cap * std::mem::size_of::<[[f32; 4]; 4]>()) as u64,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.actor_skin_bg = self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("actor-skin-bg"),
                    layout: &self.pipelines.actor_skin_bgl,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.actor_bones_buf.as_entire_binding(),
                    }],
                });
                self.actor_bones_cap = new_cap;
            }
            self.gpu.queue.write_buffer(
                &self.actor_bones_buf,
                0,
                bytemuck::cast_slice(&self.actor_bones_scratch),
            );
        }
        let opaque_vb = (!opaque_prims.is_empty()).then(|| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("prim-opaque-vb"),
                contents: bytemuck::cast_slice(&opaque_prims),
                usage: wgpu::BufferUsages::VERTEX,
            })
        });
        let alpha_vb = (!alpha_prims.is_empty()).then(|| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("prim-alpha-vb"),
                contents: bytemuck::cast_slice(&alpha_prims),
                usage: wgpu::BufferUsages::VERTEX,
            })
        });

        let shadow_mode_all = if quality.shadow_mode == ShadowMode::All {
            1.0
        } else {
            0.0
        };
        let pom_strength = quality.pom_level.pom_strength();

        let (sun_dir, sun_color, sky_color, ground_color, tone_curve, tone_range) =
            if let Some(map) = &self.map {
                let frame_u = FrameUniforms {
                    view_proj: cam.view_proj.to_cols_array_2d(),
                    eye_pos: [cam.eye.x, cam.eye.y, cam.eye.z, elapsed_sec],
                    sun_dir: [
                        map.sun_dir.x,
                        map.sun_dir.y,
                        map.sun_dir.z,
                        if map.has_lightmap { 1.0 } else { 0.0 },
                    ],
                    sun_color: [
                        map.sun_color.x,
                        map.sun_color.y,
                        map.sun_color.z,
                        if map.has_dir_lightmap { 1.0 } else { 0.0 },
                    ],
                    sky_color: [
                        map.sky_color.x,
                        map.sky_color.y,
                        map.sky_color.z,
                        if map.has_lm_shadows { 1.0 } else { 0.0 },
                    ],
                    ground_color: [
                        map.ground_color.x,
                        map.ground_color.y,
                        map.ground_color.z,
                        if map.has_sky_cube { 1.0 } else { 0.0 },
                    ],
                    clip_plane,
                    exposure: [
                        map.exposure * quality.exposure_bias,
                        shadow_mode_all,
                        pom_strength,
                        0.0,
                    ],
                    shadow_mask: map.shadow_mask,
                    backdrop_intensity: [
                        map.backdrop_intensity[0],
                        map.backdrop_intensity[1],
                        map.backdrop_intensity[2],
                        map.backdrop_yaw_rad,
                    ],
                };
                queue.write_buffer(&map.frame_uniform_buf, 0, bytemuck::bytes_of(&frame_u));

                let sky_u = SkyUniforms {
                    inv_view_proj: cam.view_proj.inverse().to_cols_array_2d(),
                    eye_pos: [cam.eye.x, cam.eye.y, cam.eye.z, 1.0],
                    intensity: [
                        map.backdrop_intensity[0],
                        map.backdrop_intensity[1],
                        map.backdrop_intensity[2],
                        map.backdrop_yaw_rad,
                    ],
                    sky_fallback: [map.sky_color.x, map.sky_color.y, map.sky_color.z, 1.0],
                    ground_fallback: [
                        map.ground_color.x,
                        map.ground_color.y,
                        map.ground_color.z,
                        1.0,
                    ],
                    params: [
                        if map.has_sky_cube { 1.0 } else { 0.0 },
                        map.backdrop_horizon,
                        map.backdrop_gain,
                        map.backdrop_shader_rot_rad,
                    ],
                };
                queue.write_buffer(&map.sky_uniform_buf, 0, bytemuck::bytes_of(&sky_u));

                if let Some((sky_ref, sky_cam)) = map.sky_ref_world {
                    let scale = sky_cam.scale.max(1.0);
                    let sky_origin = source_to_world(sky_cam.origin);
                    let sky_eye = (cam.eye - sky_ref) / scale + sky_origin;
                    // Preserve camera roll in the 3D skybox view as well!
                    let sky_view = look_at_rh(sky_eye, sky_eye + cam.forward * 100.0, cam.up);
                    let sky_vp = cam.proj * sky_view;
                    let sky_frame_u = FrameUniforms {
                        view_proj: sky_vp.to_cols_array_2d(),
                        eye_pos: [sky_eye.x, sky_eye.y, sky_eye.z, elapsed_sec],
                        sun_dir: [map.sun_dir.x, map.sun_dir.y, map.sun_dir.z, 0.0],
                        sun_color: [map.sun_color.x, map.sun_color.y, map.sun_color.z, 0.0],
                        sky_color: [map.sky_color.x, map.sky_color.y, map.sky_color.z, 0.0],
                        ground_color: [
                            map.ground_color.x,
                            map.ground_color.y,
                            map.ground_color.z,
                            if map.has_sky_cube { 1.0 } else { 0.0 },
                        ],
                        clip_plane: [0.0, -1.0, 0.0, 1e9],
                        exposure: [
                            map.exposure * quality.exposure_bias,
                            shadow_mode_all,
                            0.0,
                            1.0,
                        ],
                        shadow_mask: [1.0, 0.0, 0.0, 0.0],
                        backdrop_intensity: [
                            map.backdrop_intensity[0],
                            map.backdrop_intensity[1],
                            map.backdrop_intensity[2],
                            map.backdrop_yaw_rad,
                        ],
                    };
                    queue.write_buffer(
                        &map.sky_frame_uniform_buf,
                        0,
                        bytemuck::bytes_of(&sky_frame_u),
                    );
                }
                let tm = map.tonemap;
                (
                    map.sun_dir,
                    map.sun_color,
                    map.sky_color,
                    map.ground_color,
                    [tm.p, tm.q, tm.r, tm.s],
                    [tm.u, tm.scale * quality.exposure_bias, tm.white, tm.gain],
                )
            } else {
                (
                    Vec3::new(0.4, 0.8, 0.4).normalize(),
                    Vec3::new(1.0, 0.96, 0.88),
                    Vec3::new(0.35, 0.45, 0.65),
                    Vec3::new(0.14, 0.14, 0.16),
                    [
                        0.22 * 0.28,
                        0.30 * (0.10 * 0.30 - 0.02),
                        0.30 * 0.22,
                        0.30 * 0.30,
                    ],
                    [0.30 * 0.30 * 0.20, 2.2 * quality.exposure_bias, 11.2, 1.0],
                )
            };

        let prim_u = PrimitiveFrameUniforms {
            view_proj: cam.view_proj.to_cols_array_2d(),
            eye_pos: [cam.eye.x, cam.eye.y, cam.eye.z, 1.0],
            sun_dir: [sun_dir.x, sun_dir.y, sun_dir.z, 0.0],
            sun_color: [sun_color.x, sun_color.y, sun_color.z, 0.0],
            sky_color: [sky_color.x, sky_color.y, sky_color.z, 0.0],
            ground_color: [ground_color.x, ground_color.y, ground_color.z, 0.0],
            clip_plane,
        };
        queue.write_buffer(&self.prim_uniform_buf, 0, bytemuck::bytes_of(&prim_u));

        let tan_half_y = (cam.fov_y_rad * 0.5).tan();
        let tan_half_x = tan_half_y * aperture.scene_aspect;
        let ssao_strength = quality.ao_level.ao_strength();
        let post_u = PostUniforms {
            tone_curve,
            tone_range,
            aperture: aperture.uv,
            post_flags: [
                if aperture.letterboxed { 1.0 } else { 0.0 },
                4.0,
                24_000.0,
                ssao_strength,
            ],
            proj_info: [render_w as f32, render_h as f32, tan_half_x, tan_half_y],
            effect_params: [
                if quality.bloom_enabled { 1.0 } else { 0.0 },
                quality.fsr_sharpness.clamp(0.0, 1.0),
                0.0,
                0.0,
            ],
        };
        queue.write_buffer(&self.post_uniform_buf, 0, bytemuck::bytes_of(&post_u));

        let targets = session
            .targets
            .as_ref()
            .expect("offscreen targets initialized");
        let variant = self.pipelines.variant(samples);
        let hdr_view = targets
            .msaa_hdr_view
            .as_ref()
            .unwrap_or(&targets.resolve_hdr_view);
        let resolve_target = targets
            .msaa_hdr_view
            .as_ref()
            .map(|_| &targets.resolve_hdr_view);

        // Pass 1: HDR 3D Skybox + 2D Sky Backdrop (projected into exact aperture sub-viewport).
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
                pass.set_pipeline(&variant.sky);
                pass.set_bind_group(0, &map.sky_bg, &[]);
                pass.draw(0..3, 0..1);
                if !map.sky_batches.is_empty() {
                    draw_batch_list(&mut pass, variant, &map.sky_frame_bg, &map.sky_batches);
                }
            }
        }

        // Pass 2: Main World Geometry + Dynamic Props + Actors + Utilities + Camera Diagnostics.
        {
            let world_store = if resolve_target.is_some() {
                wgpu::StoreOp::Discard
            } else {
                wgpu::StoreOp::Store
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("hdr-world-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: hdr_view,
                    depth_slice: None,
                    resolve_target,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: world_store,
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
                draw_batch_list(&mut pass, variant, &map.frame_bg, &map.world_batches);
                for prop in &map.dynamic_props {
                    if prop.visible {
                        draw_batch_list(&mut pass, variant, &map.frame_bg, &prop.batches);
                    }
                }
                if let Some(actors) = &self.actors
                    && !queued_actors.is_empty()
                {
                    pass.set_bind_group(0, &map.actor_frame_bg, &[]);
                    pass.set_bind_group(1, &self.actor_skin_bg, &[]);
                    for queued in &queued_actors {
                        if let Some(model) = actors.model_for(&queued.kind) {
                            pass.set_vertex_buffer(0, model.vertex_buffer.slice(..));
                            pass.set_index_buffer(
                                model.index_buffer.slice(..),
                                wgpu::IndexFormat::Uint32,
                            );
                            for draw in &model.draws {
                                pass.set_pipeline(if draw.two_sided {
                                    &variant.actor_opaque_double
                                } else {
                                    &variant.actor_opaque_front
                                });
                                pass.set_bind_group(2, &draw.material_bg, &[]);
                                pass.draw_indexed(
                                    draw.first_index..draw.first_index + draw.index_count,
                                    0,
                                    queued.base_slot..queued.base_slot + 1,
                                );
                            }
                        }
                    }
                }
            }
            if let Some(vb) = &opaque_vb {
                pass.set_pipeline(&variant.prim_opaque);
                pass.set_bind_group(0, &self.prim_bg, &[]);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.draw(0..opaque_prims.len() as u32, 0..1);
            }
            if let Some(vb) = &alpha_vb {
                pass.set_pipeline(&variant.prim_alpha);
                pass.set_bind_group(0, &self.prim_bg, &[]);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.draw(0..alpha_prims.len() as u32, 0..1);
            }
        }

        // Pass 3: SSAO + Bloom + Filmic Tonemap + RCAS Sharpening + Letterbox matte into RGBA8.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("post-tonemap-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.output_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            pass.set_pipeline(&variant.post);
            pass.set_bind_group(0, &targets.post_bg, &[]);
            pass.draw(0..3, 0..1);
        }

        encoder.copy_texture_to_buffer(
            targets.output_tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &targets.staging_buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(targets.padded_bpr),
                    rows_per_image: Some(render_h),
                },
            },
            wgpu::Extent3d {
                width: render_w,
                height: render_h,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));

        let slice = targets.staging_buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let _ = rx.recv();

        let unpadded_bpr = (render_w * 4) as usize;
        let padded_bpr = targets.padded_bpr as usize;
        let mut packet = Vec::with_capacity(8 + unpadded_bpr * render_h as usize);
        packet.extend_from_slice(&render_w.to_le_bytes());
        packet.extend_from_slice(&render_h.to_le_bytes());

        let mapped = slice.get_mapped_range().expect("mapped staging buffer");
        if padded_bpr == unpadded_bpr {
            packet.extend_from_slice(&mapped[..unpadded_bpr * render_h as usize]);
        } else {
            for row in 0..render_h as usize {
                let start = row * padded_bpr;
                packet.extend_from_slice(&mapped[start..start + unpadded_bpr]);
            }
        }
        drop(mapped);
        targets.staging_buf.unmap();
        packet
    }

    /// Convenience wrapper rendering the default viewport session.
    pub fn render_frame_packet(&mut self, css_width: u32, css_height: u32, dt_sec: f32) -> Vec<u8> {
        self.render_frame_packet_for(DEFAULT_VIEWPORT_ID, css_width, css_height, dt_sec)
    }

    /// Renders a headless frame for the default viewport and writes it to a PNG file on disk.
    pub fn render_headless_png(
        &mut self,
        width: u32,
        height: u32,
        path: &Path,
    ) -> std::io::Result<()> {
        let packet = self.render_frame_packet(width, height, 0.016);
        let actual_w = u32::from_le_bytes([packet[0], packet[1], packet[2], packet[3]]);
        let actual_h = u32::from_le_bytes([packet[4], packet[5], packet[6], packet[7]]);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = std::fs::File::create(path)?;
        let mut encoder = png::Encoder::new(file, actual_w, actual_h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(std::io::Error::other)?;
        writer
            .write_image_data(&packet[8..])
            .map_err(std::io::Error::other)
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        self.output_format
    }
}

#[allow(clippy::too_many_arguments)]
fn create_offscreen_targets(
    device: &wgpu::Device,
    pipelines: &PipelineSet,
    output_format: wgpu::TextureFormat,
    post_uniform_buf: &wgpu::Buffer,
    post_sampler: &wgpu::Sampler,
    width: u32,
    height: u32,
    sample_count: u32,
) -> OffscreenTargets {
    let w = width.max(2);
    let h = height.max(2);
    let size = wgpu::Extent3d {
        width: w,
        height: h,
        depth_or_array_layers: 1,
    };
    let msaa_hdr_view = (sample_count > 1).then(|| {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hdr-msaa"),
            size,
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        tex.create_view(&wgpu::TextureViewDescriptor::default())
    });
    let resolve_hdr = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("hdr-resolve"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let depth = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("scene-depth"),
        size,
        mip_level_count: 1,
        sample_count,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let output_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("offscreen-output"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: output_format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let unpadded_bpr = w * 4;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded_bpr = unpadded_bpr.div_ceil(align) * align;
    let staging_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("offscreen-readback"),
        size: u64::from(padded_bpr) * u64::from(h),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let resolve_hdr_view = resolve_hdr.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
    let post_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("post-bg"),
        layout: pipelines.post_bgl_for(sample_count),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: post_uniform_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&resolve_hdr_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(post_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&depth_view),
            },
        ],
    });
    let output_view = output_tex.create_view(&wgpu::TextureViewDescriptor::default());
    OffscreenTargets {
        width: w,
        height: h,
        sample_count,
        padded_bpr,
        msaa_hdr_view,
        resolve_hdr_view,
        depth_view,
        post_bg,
        output_tex,
        output_view,
        staging_buf,
    }
}

fn draw_batch_list<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    pipelines: &'a SampledPipelines,
    frame_bg: &'a wgpu::BindGroup,
    batches: &'a [GpuBatch],
) {
    let mut current_bucket: Option<DrawBucket> = None;
    for batch in batches {
        if current_bucket != Some(batch.bucket) {
            let pipeline = match batch.bucket {
                DrawBucket::OpaqueFront => &pipelines.map_opaque_front,
                DrawBucket::OpaqueDouble => &pipelines.map_opaque_double,
                DrawBucket::CutoutFront => &pipelines.map_cutout_front,
                DrawBucket::CutoutDouble => &pipelines.map_cutout_double,
                DrawBucket::Blend => &pipelines.map_blend,
                DrawBucket::Additive => &pipelines.map_additive,
                DrawBucket::Multiply => &pipelines.map_multiply,
                DrawBucket::Mod2x => &pipelines.map_mod2x,
            };
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, frame_bg, &[]);
            current_bucket = Some(batch.bucket);
        }
        pass.set_bind_group(1, &batch.bind_group, &[]);
        pass.set_vertex_buffer(0, batch.vertex_buffer.slice(..));
        pass.set_index_buffer(batch.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..batch.index_count, 0, 0..1);
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ApertureRect {
    pub vp_x: u32,
    pub vp_y: u32,
    pub vp_w: u32,
    pub vp_h: u32,
    pub uv: [f32; 4],
    pub scene_aspect: f32,
    pub letterboxed: bool,
}

/// Computes the exact letterboxed sub-viewport rectangle inside `(render_w, render_h)` so the
/// 3D scene projects at `camera_aspect_ratio` without cropping or stretching.
pub(crate) fn compute_aperture_rect(
    mode: CameraMode,
    render_w: u32,
    render_h: u32,
    camera_aspect: Option<f32>,
) -> ApertureRect {
    let full_aspect = render_w as f32 / render_h as f32;
    if mode != CameraMode::Camera {
        return ApertureRect {
            vp_x: 0,
            vp_y: 0,
            vp_w: render_w,
            vp_h: render_h,
            uv: [0.0, 0.0, 1.0, 1.0],
            scene_aspect: full_aspect,
            letterboxed: false,
        };
    }
    let Some(target) = camera_aspect.filter(|a| a.is_finite() && *a > 0.1) else {
        return ApertureRect {
            vp_x: 0,
            vp_y: 0,
            vp_w: render_w,
            vp_h: render_h,
            uv: [0.0, 0.0, 1.0, 1.0],
            scene_aspect: full_aspect,
            letterboxed: false,
        };
    };
    if (full_aspect - target).abs() < 0.005 {
        return ApertureRect {
            vp_x: 0,
            vp_y: 0,
            vp_w: render_w,
            vp_h: render_h,
            uv: [0.0, 0.0, 1.0, 1.0],
            scene_aspect: target,
            letterboxed: false,
        };
    }
    let (vp_x, vp_y, vp_w, vp_h) = if full_aspect > target {
        let vp_h = render_h;
        let vp_w = ((render_h as f32 * target).round() as u32).clamp(2, render_w);
        let vp_x = (render_w - vp_w) / 2;
        (vp_x, 0, vp_w, vp_h)
    } else {
        let vp_w = render_w;
        let vp_h = ((render_w as f32 / target).round() as u32).clamp(2, render_h);
        let vp_y = (render_h - vp_h) / 2;
        (0, vp_y, vp_w, vp_h)
    };
    let w_f = render_w as f32;
    let h_f = render_h as f32;
    ApertureRect {
        vp_x,
        vp_y,
        vp_w,
        vp_h,
        uv: [
            vp_x as f32 / w_f,
            vp_y as f32 / h_f,
            (vp_x + vp_w) as f32 / w_f,
            (vp_y + vp_h) as f32 / h_f,
        ],
        scene_aspect: vp_w as f32 / vp_h as f32,
        letterboxed: true,
    }
}

// Keep CameraMatrices referenced for callers inspecting view/proj.
pub fn camera_matrices(rig: &CameraRig, aspect: f32) -> CameraMatrices {
    rig.matrices(aspect)
}
