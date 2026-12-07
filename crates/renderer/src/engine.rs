//! Native `wgpu` rendering engine supporting both Tauri window surfaces (transparent punch-through
//! viewport scissor) and headless offscreen PNG rendering for automated testing/verification.

use std::path::Path;

use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};
use vibe_cs_source_assets::NativeMapScene;
use wgpu::util::DeviceExt;

use crate::{
    camera::{CameraMatrices, CameraMode, CameraRig, look_at_rh, source_to_world},
    gpu::{GpuContext, GpuError},
    map_gpu::{DrawBucket, GpuBatch, GpuMapScene},
    pipelines::{
        DEPTH_FORMAT, FrameUniforms, HDR_FORMAT, PipelineSet, PostUniforms,
        PrimitiveFrameUniforms, SkyUniforms,
    },
    scene::{
        SceneFrameSnapshot, apply_camera_for_snapshot, build_dynamic_primitives,
        cutaway_clip_plane, pick_player,
    },
};

/// Screen-space viewport rectangle inside the Tauri window (physical pixels).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewportRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub visible: bool,
    /// Opaque window backdrop color outside the 3D viewport so transparent WebView2 never bleeds desktop wallpaper.
    #[serde(default = "default_backdrop_rgba")]
    pub backdrop_rgba: [f32; 4],
}

const fn default_backdrop_rgba() -> [f32; 4] {
    [1.0, 1.0, 1.0, 1.0]
}

impl Default for ViewportRect {
    fn default() -> Self {
        Self {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
            visible: false,
            backdrop_rgba: default_backdrop_rgba(),
        }
    }
}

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
    msaa_hdr_view: wgpu::TextureView,
    resolve_hdr_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    post_bg: wgpu::BindGroup,
}

/// Core stateful native `wgpu` 3D renderer.
pub struct NativeSceneEngine {
    pub gpu: GpuContext,
    pub pipelines: PipelineSet,
    pub camera: CameraRig,
    pub quality: RenderQuality,
    pub map: Option<GpuMapScene>,
    pub map_name: Option<String>,
    pub snapshot: SceneFrameSnapshot,
    pub viewport: ViewportRect,
    output_format: wgpu::TextureFormat,
    post_uniform_buf: wgpu::Buffer,
    post_sampler: wgpu::Sampler,
    prim_uniform_buf: wgpu::Buffer,
    prim_bg: wgpu::BindGroup,
    targets: Option<OffscreenTargets>,
    elapsed_sec: f32,
}

impl std::fmt::Debug for NativeSceneEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeSceneEngine")
            .field("adapter", &self.gpu.adapter_name)
            .field("backend", &self.gpu.backend)
            .field("map_name", &self.map_name)
            .field("viewport", &self.viewport)
            .finish_non_exhaustive()
    }
}

impl NativeSceneEngine {
    /// Creates a headless engine (ideal for automated tests, benchmarks, and thumbnail renders).
    pub fn new_headless(cache_dir: Option<&Path>) -> Result<Self, GpuError> {
        let gpu = GpuContext::new(cache_dir, None)?;
        Ok(Self::from_gpu(gpu, wgpu::TextureFormat::Rgba8UnormSrgb))
    }

    /// Creates an engine paired with a live window `wgpu::Surface` format.
    pub fn from_gpu(gpu: GpuContext, output_format: wgpu::TextureFormat) -> Self {
        let pipelines = PipelineSet::new(&gpu, output_format);
        let post_uniform_buf = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("post-uniforms"),
            contents: bytemuck::bytes_of(&PostUniforms {
                params0: [1.0, 0.0, 0.0, 1.0],
                params1: [1.0, 0.0, 0.0, 0.0],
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

        Self {
            gpu,
            pipelines,
            camera: CameraRig::default(),
            quality: RenderQuality::default(),
            map: None,
            map_name: None,
            snapshot: SceneFrameSnapshot::default(),
            viewport: ViewportRect::default(),
            output_format,
            post_uniform_buf,
            post_sampler,
            prim_uniform_buf,
            prim_bg,
            targets: None,
            elapsed_sec: 0.0,
        }
    }

    /// Uploads an in-memory [`NativeMapScene`] directly onto the GPU.
    pub fn load_map_scene(&mut self, map_name: String, scene: &NativeMapScene) -> f64 {
        let gpu_map = GpuMapScene::upload(&self.gpu, &self.pipelines, scene);
        let upload_ms = gpu_map.upload_ms;
        self.camera.frame_bounds(gpu_map.world_min, gpu_map.world_max);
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
                map.update_prop(&self.gpu.queue, prop.entity_index, prop.visible, prop.angles);
            }
        }
        apply_camera_for_snapshot(&mut self.camera, &snap);
        self.snapshot = snap;
    }

    pub fn pick_player_at(&self, u: f32, v: f32) -> Option<String> {
        let aspect = self.viewport.width.max(1) as f32 / self.viewport.height.max(1) as f32;
        let (origin, dir) = self.camera.ray_from_uv(u, v, aspect);
        pick_player(&self.snapshot, origin, dir)
    }

    fn ensure_targets(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if self.targets.as_ref().is_some_and(|t| t.width == w && t.height == h) {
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
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let resolve_hdr_view = resolve_hdr.create_view(&wgpu::TextureViewDescriptor::default());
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
            ],
        });
        self.targets = Some(OffscreenTargets {
            width: w,
            height: h,
            msaa_hdr_view: msaa_hdr.create_view(&wgpu::TextureViewDescriptor::default()),
            resolve_hdr_view,
            depth_view: depth.create_view(&wgpu::TextureViewDescriptor::default()),
            post_bg,
        });
    }

    /// Renders the current scene into `target_view`, scissored to `rect` inside a full-window target.
    pub fn render_to_view(
        &mut self,
        target_view: &wgpu::TextureView,
        surface_width: u32,
        surface_height: u32,
        rect: ViewportRect,
        dt_sec: f32,
    ) {
        self.elapsed_sec += dt_sec;

        let clamped_x = rect.x.min(surface_width.saturating_sub(1));
        let clamped_y = rect.y.min(surface_height.saturating_sub(1));
        let clamped_w = rect.width.min(surface_width.saturating_sub(clamped_x));
        let clamped_h = rect.height.min(surface_height.saturating_sub(clamped_y));

        let bg_clear = wgpu::Color {
            r: f64::from(rect.backdrop_rgba[0]),
            g: f64::from(rect.backdrop_rgba[1]),
            b: f64::from(rect.backdrop_rgba[2]),
            a: f64::from(rect.backdrop_rgba[3]),
        };

        if !rect.visible || clamped_w < 2 || clamped_h < 2 {
            let mut encoder = self
                .gpu
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("vibe-cs-clear-encoder"),
                });
            {
                let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("clear-backdrop"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(bg_clear),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    ..Default::default()
                });
            }
            self.gpu.queue.submit(Some(encoder.finish()));
            return;
        }

        let scale = self.quality.resolution_scale.clamp(0.5, 1.5);
        let render_w = ((clamped_w as f32 * scale).round() as u32).clamp(2, 4096);
        let render_h = ((clamped_h as f32 * scale).round() as u32).clamp(2, 4096);
        self.ensure_targets(render_w, render_h);

        let device = &self.gpu.device;
        let queue = &self.gpu.queue;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("vibe-cs-frame-encoder"),
        });

        let aspect = clamped_w as f32 / clamped_h as f32;
        let cam = self.camera.matrices(aspect);
        let clip_plane = cutaway_clip_plane(&self.snapshot);

        // Compute dynamic primitives buffer (players, smokes, fire, tracers, C4).
        let (opaque_prims, alpha_prims) =
            build_dynamic_primitives(&self.snapshot, self.camera.mode);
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

        let (sun_dir, sun_color, sky_color, ground_color, exposure) = if let Some(map) = &self.map {
            // Update map frame uniforms.
            let frame_u = FrameUniforms {
                view_proj: cam.view_proj.to_cols_array_2d(),
                eye_pos: [cam.eye.x, cam.eye.y, cam.eye.z, self.elapsed_sec],
                sun_dir: [map.sun_dir.x, map.sun_dir.y, map.sun_dir.z, if map.has_lightmap { 1.0 } else { 0.0 }],
                sun_color: [map.sun_color.x, map.sun_color.y, map.sun_color.z, if map.has_dir_lightmap { 1.0 } else { 0.0 }],
                sky_color: [map.sky_color.x, map.sky_color.y, map.sky_color.z, if map.has_lm_shadows { 1.0 } else { 0.0 }],
                ground_color: [map.ground_color.x, map.ground_color.y, map.ground_color.z, if map.has_sky_cube { 1.0 } else { 0.0 }],
                clip_plane,
                exposure: [map.exposure * self.quality.exposure_bias, 0.0, 1.0, 0.0],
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
                ground_fallback: [map.ground_color.x, map.ground_color.y, map.ground_color.z, 1.0],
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
                    ground_color: [map.ground_color.x, map.ground_color.y, map.ground_color.z, if map.has_sky_cube { 1.0 } else { 0.0 }],
                    clip_plane: [0.0, -1.0, 0.0, 1e9],
                    exposure: [map.exposure * self.quality.exposure_bias, 0.0, 1.0, 1.0],
                };
                queue.write_buffer(&map.sky_frame_uniform_buf, 0, bytemuck::bytes_of(&sky_frame_u));
            }
            (map.sun_dir, map.sun_color, map.sky_color, map.ground_color, map.exposure * self.quality.exposure_bias)
        } else {
            (
                Vec3::new(0.4, 0.8, 0.4).normalize(),
                Vec3::new(1.0, 0.96, 0.88),
                Vec3::new(0.35, 0.45, 0.65),
                Vec3::new(0.14, 0.14, 0.16),
                self.quality.exposure_bias,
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
        let (ax0, ay0, ax1, ay1, letterbox) = compute_aperture(
            self.camera.mode,
            aspect,
            self.snapshot.camera_aspect_ratio,
        );
        let post_u = PostUniforms {
            params0: [exposure, ax0, ay0, ax1],
            params1: [ay1, if letterbox { 1.0 } else { 0.0 }, 0.0, 0.0],
        };
        queue.write_buffer(&self.post_uniform_buf, 0, bytemuck::bytes_of(&post_u));

        let targets = self.targets.as_ref().expect("offscreen targets initialized");

        // Pass 1: HDR 3D Skybox + 2D Sky Backdrop.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("hdr-sky-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.msaa_hdr_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.08, g: 0.10, b: 0.13, a: 1.0 }),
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
                    draw_batch_list(&mut pass, &self.pipelines, &map.sky_frame_bg, &map.sky_batches);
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
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });

            if let Some(map) = &self.map {
                draw_batch_list(&mut pass, &self.pipelines, &map.frame_bg, &map.world_batches);
                for prop in &map.dynamic_props {
                    if prop.visible {
                        draw_batch_list(&mut pass, &self.pipelines, &map.frame_bg, &prop.batches);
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

        // Pass 3: Tonemap HDR into the scissored viewport rect on the output target.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("post-tonemap-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(bg_clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            pass.set_viewport(
                clamped_x as f32,
                clamped_y as f32,
                clamped_w as f32,
                clamped_h as f32,
                0.0,
                1.0,
            );
            pass.set_scissor_rect(clamped_x, clamped_y, clamped_w, clamped_h);
            pass.set_pipeline(&self.pipelines.post);
            pass.set_bind_group(0, &targets.post_bg, &[]);
            pass.draw(0..3, 0..1);
        }

        queue.submit(Some(encoder.finish()));
    }

    /// Renders a headless frame at `width x height` and returns tightly packed RGBA8 pixels.
    pub fn render_headless_rgba(&mut self, width: u32, height: u32) -> Vec<u8> {
        let tex = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("headless-output"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.output_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        let rect = ViewportRect {
            x: 0,
            y: 0,
            width,
            height,
            visible: true,
            backdrop_rgba: [0.067, 0.094, 0.153, 1.0],
        };
        self.render_to_view(&view, width, height, rect, 0.016);

        let unpadded_bpr = width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bpr = unpadded_bpr.div_ceil(align) * align;
        let staging = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("headless-readback"),
            size: u64::from(padded_bpr) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("headless-copy"),
        });
        enc.copy_texture_to_buffer(
            tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bpr),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.gpu.queue.submit(Some(enc.finish()));

        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = self.gpu.device.poll(wgpu::PollType::wait_indefinitely());
        let _ = rx.recv();

        let mapped = slice.get_mapped_range().expect("mapped staging buffer");
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for row in 0..height as usize {
            let start = row * padded_bpr as usize;
            rgba.extend_from_slice(&mapped[start..start + unpadded_bpr as usize]);
        }
        drop(mapped);
        staging.unmap();
        rgba
    }

    /// Renders a headless frame and writes it to a PNG file on disk.
    pub fn render_headless_png(&mut self, width: u32, height: u32, path: &Path) -> std::io::Result<()> {
        let rgba = self.render_headless_rgba(width, height);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = std::fs::File::create(path)?;
        let mut encoder = png::Encoder::new(file, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(std::io::Error::other)?;
        writer.write_image_data(&rgba).map_err(std::io::Error::other)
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
