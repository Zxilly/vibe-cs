//! Persistent offscreen native `wgpu` rendering engine producing RGBA8 frame packets for
//! Tauri binary IPC presentation and headless PNG verification.

use std::path::Path;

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
        DEPTH_FORMAT, FrameUniforms, HDR_FORMAT, PipelineSet, PostUniforms, PrimitiveFrameUniforms,
        SkyUniforms,
    },
    scene::{
        SceneFrameSnapshot, apply_camera_for_snapshot, build_dynamic_primitives,
        cutaway_clip_plane, pick_player,
    },
};

/// Render quality settings synchronized with the frontend quality popover.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderQuality {
    pub resolution_scale: f32,
    pub exposure_bias: f32,
}

impl Default for RenderQuality {
    fn default() -> Self {
        Self {
            resolution_scale: 1.0,
            exposure_bias: 1.0,
        }
    }
}

struct OffscreenTargets {
    width: u32,
    height: u32,
    padded_bpr: u32,
    msaa_hdr_view: wgpu::TextureView,
    resolve_hdr_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    post_bg: wgpu::BindGroup,
    output_tex: wgpu::Texture,
    output_view: wgpu::TextureView,
    staging_buf: wgpu::Buffer,
}

/// Core stateful native `wgpu` 3D renderer.
pub struct NativeSceneEngine {
    pub gpu: GpuContext,
    pub pipelines: PipelineSet,
    pub camera: CameraRig,
    pub quality: RenderQuality,
    pub map: Option<GpuMapScene>,
    pub map_name: Option<String>,
    pub actors: Option<GpuActorPack>,
    pub snapshot: SceneFrameSnapshot,
    output_format: wgpu::TextureFormat,
    post_uniform_buf: wgpu::Buffer,
    post_sampler: wgpu::Sampler,
    prim_uniform_buf: wgpu::Buffer,
    prim_bg: wgpu::BindGroup,
    actor_bones_buf: wgpu::Buffer,
    actor_bones_cap: usize,
    actor_skin_bg: wgpu::BindGroup,
    actor_bones_scratch: Vec<[[f32; 4]; 4]>,
    targets: Option<OffscreenTargets>,
    last_aspect: f32,
    elapsed_sec: f32,
}

impl std::fmt::Debug for NativeSceneEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeSceneEngine")
            .field("adapter", &self.gpu.adapter_name)
            .field("backend", &self.gpu.backend)
            .field("map_name", &self.map_name)
            .field("last_aspect", &self.last_aspect)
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
        let post_uniform_buf = gpu
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("post-uniforms"),
                contents: bytemuck::bytes_of(&PostUniforms {
                    tone_curve: [0.0, 0.001, 0.0, 0.001],
                    tone_range: [1.0, 2.8, 2.83, 1.0],
                    aperture: [0.0, 0.0, 1.0, 1.0],
                    post_flags: [0.0, 4.0, 24_000.0, 0.45],
                    proj_info: [1280.0, 720.0, 1.0, 0.6],
                }),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
        let post_sampler = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("post-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let prim_uniform_buf = gpu
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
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
            camera: CameraRig::default(),
            quality: RenderQuality::default(),
            map: None,
            map_name: None,
            actors: None,
            snapshot: SceneFrameSnapshot::default(),
            output_format,
            post_uniform_buf,
            post_sampler,
            prim_uniform_buf,
            prim_bg,
            actor_bones_buf,
            actor_bones_cap: initial_bone_cap,
            actor_skin_bg,
            actor_bones_scratch: Vec::with_capacity(initial_bone_cap),
            targets: None,
            last_aspect: 16.0 / 9.0,
            elapsed_sec: 0.0,
        }
    }

    /// Uploads an in-memory CS2 [`NativeActorPack`] (CT/T agents + 3D weapons + clips) to GPU.
    pub fn load_actor_pack(&mut self, pack: &NativeActorPack) -> f64 {
        let gpu_pack = GpuActorPack::upload(&self.gpu, &self.pipelines, pack);
        let upload_ms = gpu_pack.upload_ms;
        self.actors = Some(gpu_pack);
        upload_ms
    }

    /// Uploads an in-memory [`NativeMapScene`] directly onto the GPU.
    pub fn load_map_scene(&mut self, map_name: String, scene: &NativeMapScene) -> f64 {
        let gpu_map = GpuMapScene::upload(&self.gpu, &self.pipelines, scene);
        let upload_ms = gpu_map.upload_ms;
        self.camera
            .frame_bounds(gpu_map.world_min, gpu_map.world_max);
        self.map = Some(gpu_map);
        self.map_name = Some(map_name);
        upload_ms
    }

    pub fn unload_map(&mut self) {
        self.map = None;
        self.map_name = None;
    }

    pub fn set_snapshot(&mut self, snap: SceneFrameSnapshot) {
        if let Some(map) = &mut self.map {
            for prop in &snap.dynamic_props {
                map.update_prop(
                    &self.gpu.queue,
                    prop.entity_index,
                    prop.visible,
                    prop.angles,
                );
            }
        }
        apply_camera_for_snapshot(&mut self.camera, &snap);
        self.snapshot = snap;
    }

    pub fn pick_player_at(&self, u: f32, v: f32) -> Option<String> {
        let (origin, dir) = self.camera.ray_from_uv(u, v, self.last_aspect);
        pick_player(&self.snapshot, origin, dir)
    }

    fn ensure_targets(&mut self, width: u32, height: u32) {
        let w = width.max(2);
        let h = height.max(2);
        if self
            .targets
            .as_ref()
            .is_some_and(|t| t.width == w && t.height == h)
        {
            return;
        }
        let device = &self.gpu.device;
        let samples = self.gpu.sample_count;
        let size = wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        };
        let msaa_hdr = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hdr-msaa"),
            size,
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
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
            sample_count: samples,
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
            format: self.output_format,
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
            layout: &self.pipelines.post_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.post_uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&resolve_hdr_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.post_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&depth_view),
                },
            ],
        });
        let output_view = output_tex.create_view(&wgpu::TextureViewDescriptor::default());
        self.targets = Some(OffscreenTargets {
            width: w,
            height: h,
            padded_bpr,
            msaa_hdr_view: msaa_hdr.create_view(&wgpu::TextureViewDescriptor::default()),
            resolve_hdr_view,
            depth_view,
            post_bg,
            output_tex,
            output_view,
            staging_buf,
        });
    }

    /// Renders a single offscreen frame scaled by `self.quality.resolution_scale` and returns a
    /// binary packet `[width_u32_le, height_u32_le, ...tightly_packed_rgba8]` ready for zero-copy
    /// Tauri binary IPC into a frontend `<canvas>`.
    pub fn render_frame_packet(&mut self, css_width: u32, css_height: u32, dt_sec: f32) -> Vec<u8> {
        self.elapsed_sec += dt_sec;

        let scale = self.quality.resolution_scale.clamp(0.5, 1.5);
        let render_w = ((css_width.max(2) as f32 * scale).round() as u32).clamp(2, 2560);
        let render_h = ((css_height.max(2) as f32 * scale).round() as u32).clamp(2, 1440);
        let aspect = render_w as f32 / render_h as f32;
        self.last_aspect = aspect;
        self.ensure_targets(render_w, render_h);

        let device = &self.gpu.device;
        let queue = &self.gpu.queue;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("vibe-cs-frame-encoder"),
        });

        let cam = self.camera.matrices(aspect);
        let clip_plane = cutaway_clip_plane(&self.snapshot);

        // Compute dynamic primitives buffer (players/contact shadows, smokes, fire, tracers, C4).
        let has_actor_models = self.actors.is_some() && self.map.is_some();
        let (opaque_prims, alpha_prims) =
            build_dynamic_primitives(&self.snapshot, self.camera.mode, has_actor_models);

        // Pose and pack GPU skinning matrices for all visible CS2 agents & held 3D weapons.
        let queued_actors = if let Some(actors) = &self.actors {
            actors.build_frame_draws(
                &self.snapshot,
                self.camera.mode,
                self.elapsed_sec,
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
                self.actor_skin_bg =
                    self.gpu
                        .device
                        .create_bind_group(&wgpu::BindGroupDescriptor {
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

        let (sun_dir, sun_color, sky_color, ground_color, tone_curve, tone_range) =
            if let Some(map) = &self.map {
                // Update map frame uniforms.
                let frame_u = FrameUniforms {
                    view_proj: cam.view_proj.to_cols_array_2d(),
                    eye_pos: [cam.eye.x, cam.eye.y, cam.eye.z, self.elapsed_sec],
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
                    exposure: [map.exposure * self.quality.exposure_bias, 0.0, 1.0, 0.0],
                    shadow_mask: map.shadow_mask,
                };
                queue.write_buffer(&map.frame_uniform_buf, 0, bytemuck::bytes_of(&frame_u));

                // Update 2D sky backdrop uniforms.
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
                        0.0,
                    ],
                };
                queue.write_buffer(&map.sky_uniform_buf, 0, bytemuck::bytes_of(&sky_u));

                // Update 3D skybox camera uniforms if present.
                if let Some((sky_ref, sky_cam)) = map.sky_ref_world {
                    let scale = sky_cam.scale.max(1.0);
                    let sky_origin = source_to_world(sky_cam.origin);
                    let sky_eye = (cam.eye - sky_ref) / scale + sky_origin;
                    let sky_view = look_at_rh(sky_eye, sky_eye + cam.forward * 100.0, Vec3::Y);
                    let sky_vp = cam.proj * sky_view;
                    let sky_frame_u = FrameUniforms {
                        view_proj: sky_vp.to_cols_array_2d(),
                        eye_pos: [sky_eye.x, sky_eye.y, sky_eye.z, self.elapsed_sec],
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
                        exposure: [map.exposure * self.quality.exposure_bias, 0.0, 1.0, 1.0],
                        shadow_mask: [1.0, 0.0, 0.0, 0.0],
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
                    [
                        tm.u,
                        tm.scale * self.quality.exposure_bias,
                        tm.white,
                        tm.gain,
                    ],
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
                    [
                        0.30 * 0.30 * 0.20,
                        2.2 * self.quality.exposure_bias,
                        11.2,
                        1.0,
                    ],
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

        // Aperture letterbox in camera mode when target aspect differs from viewport aspect.
        let (ax0, ay0, ax1, ay1, letterbox) =
            compute_aperture(self.camera.mode, aspect, self.snapshot.camera_aspect_ratio);
        let tan_half_y = (cam.fov_y_rad * 0.5).tan();
        let tan_half_x = tan_half_y * aspect;
        let post_u = PostUniforms {
            tone_curve,
            tone_range,
            aperture: [ax0, ay0, ax1, ay1],
            post_flags: [if letterbox { 1.0 } else { 0.0 }, 4.0, 24_000.0, 0.42],
            proj_info: [render_w as f32, render_h as f32, tan_half_x, tan_half_y],
        };
        queue.write_buffer(&self.post_uniform_buf, 0, bytemuck::bytes_of(&post_u));

        let targets = self
            .targets
            .as_ref()
            .expect("offscreen targets initialized");

        // Pass 1: HDR 3D Skybox + 2D Sky Backdrop.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("hdr-sky-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.msaa_hdr_view,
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
            if let Some(map) = &self.map {
                pass.set_pipeline(&self.pipelines.sky);
                pass.set_bind_group(0, &map.sky_bg, &[]);
                pass.draw(0..3, 0..1);
                if !map.sky_batches.is_empty() {
                    draw_batch_list(
                        &mut pass,
                        &self.pipelines,
                        &map.sky_frame_bg,
                        &map.sky_batches,
                    );
                }
            }
        }

        // Pass 2: Main World Geometry + Dynamic Props + Actors + Utilities (clears depth, keeps sky color).
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("hdr-world-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.msaa_hdr_view,
                    depth_slice: None,
                    resolve_target: Some(&targets.resolve_hdr_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Discard,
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

            if let Some(map) = &self.map {
                draw_batch_list(
                    &mut pass,
                    &self.pipelines,
                    &map.frame_bg,
                    &map.world_batches,
                );
                for prop in &map.dynamic_props {
                    if prop.visible {
                        draw_batch_list(&mut pass, &self.pipelines, &map.frame_bg, &prop.batches);
                    }
                }
                // Draw real GPU-skinned CS2 agents, held 3D weapons, and C4 into the HDR & depth targets.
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
                                    &self.pipelines.actor_opaque_double
                                } else {
                                    &self.pipelines.actor_opaque_front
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
                pass.set_pipeline(&self.pipelines.prim_opaque);
                pass.set_bind_group(0, &self.prim_bg, &[]);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.draw(0..opaque_prims.len() as u32, 0..1);
            }
            if let Some(vb) = &alpha_vb {
                pass.set_pipeline(&self.pipelines.prim_alpha);
                pass.set_bind_group(0, &self.prim_bg, &[]);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.draw(0..alpha_prims.len() as u32, 0..1);
            }
        }

        // Pass 3: Tonemap HDR into the persistent offscreen RGBA8 target.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("post-tonemap-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.output_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.067,
                            g: 0.094,
                            b: 0.153,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            pass.set_pipeline(&self.pipelines.post);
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

    /// Renders a headless frame and writes it to a PNG file on disk.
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

fn draw_batch_list<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    pipelines: &'a PipelineSet,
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

fn compute_aperture(
    mode: CameraMode,
    viewport_aspect: f32,
    camera_aspect: Option<f32>,
) -> (f32, f32, f32, f32, bool) {
    if mode != CameraMode::Camera {
        return (0.0, 0.0, 1.0, 1.0, false);
    }
    let Some(target) = camera_aspect.filter(|a| *a > 0.1) else {
        return (0.0, 0.0, 1.0, 1.0, false);
    };
    if (viewport_aspect - target).abs() < 0.01 {
        return (0.0, 0.0, 1.0, 1.0, false);
    }
    if viewport_aspect > target {
        let w = target / viewport_aspect;
        let pad = (1.0 - w) * 0.5;
        (pad, 0.0, 1.0 - pad, 1.0, true)
    } else {
        let h = viewport_aspect / target;
        let pad = (1.0 - h) * 0.5;
        (0.0, pad, 1.0, 1.0 - pad, true)
    }
}

// Keep CameraMatrices referenced for callers inspecting view/proj.
pub fn camera_matrices(rig: &CameraRig, aspect: f32) -> CameraMatrices {
    rig.matrices(aspect)
}
