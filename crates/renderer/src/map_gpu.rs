//! Direct GPU uploader and renderer for in-memory [`NativeMapScene`] objects.

use std::{collections::HashMap, time::Instant};

use glam::{EulerRot, Mat4, Vec3};
use rayon::prelude::*;
use vibe_cs_source_assets::{
    DynamicPropKind, Encoding, NativeAlphaMode, NativeBackdrop, NativeBatch, NativeBlend,
    NativeMapScene, NativeMaterial, NativeTexture, NativeTonemap, SkyCamera,
};
use wgpu::util::DeviceExt;

use crate::{
    camera::{source_dir_to_world, source_to_world},
    gpu::GpuContext,
    pipelines::{BatchUniforms, FrameUniforms, MapVertex, PipelineSet, SkyUniforms},
    scene::RenderPropState,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawBucket {
    OpaqueFront,
    OpaqueDouble,
    CutoutFront,
    CutoutDouble,
    Blend,
    Additive,
    Multiply,
    Mod2x,
}

#[derive(Debug)]
pub struct GpuBatch {
    pub bucket: DrawBucket,
    pub order: i32,
    pub overlay: bool,
    pub vertex_buffer: wgpu::Buffer,
    pub index_buffer: wgpu::Buffer,
    pub index_count: u32,
    pub uniform_buffer: wgpu::Buffer,
    pub bind_group: wgpu::BindGroup,
    pub base_uniforms: BatchUniforms,
}

#[derive(Debug)]
pub struct GpuDynamicProp {
    pub entity_index: usize,
    pub kind: DynamicPropKind,
    pub name: Option<String>,
    pub pivot_source: [f32; 3],
    pub pivot_world: Vec3,
    pub initially_visible: bool,
    pub initial_angles: [f32; 3],
    pub visible: bool,
    pub current_angles: [f32; 3],
    pub batches: Vec<GpuBatch>,
}

pub struct GpuMapScene {
    pub world_min: Vec3,
    pub world_max: Vec3,
    pub sun_dir: Vec3,
    pub sun_color: Vec3,
    pub sky_color: Vec3,
    pub ground_color: Vec3,
    pub has_lightmap: bool,
    pub has_dir_lightmap: bool,
    pub has_lm_shadows: bool,
    pub shadow_mask: [f32; 4],
    pub has_sky_cube: bool,
    pub exposure: f32,
    pub tonemap: NativeTonemap,
    pub backdrop_intensity: [f32; 3],
    pub backdrop_yaw_rad: f32,
    pub backdrop_shader_rot_rad: f32,
    pub backdrop_horizon: f32,
    pub backdrop_gain: f32,
    pub sky_ref_world: Option<(Vec3, SkyCamera)>,

    pub frame_uniform_buf: wgpu::Buffer,
    pub sky_frame_uniform_buf: wgpu::Buffer,
    pub sky_uniform_buf: wgpu::Buffer,
    pub frame_bg: wgpu::BindGroup,
    pub actor_frame_bg: wgpu::BindGroup,
    pub sky_frame_bg: wgpu::BindGroup,
    pub sky_bg: wgpu::BindGroup,

    pub world_batches: Vec<GpuBatch>,
    pub sky_batches: Vec<GpuBatch>,
    pub dynamic_props: Vec<GpuDynamicProp>,
    pub upload_ms: f64,
}

impl std::fmt::Debug for GpuMapScene {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuMapScene")
            .field("world_batches", &self.world_batches.len())
            .field("sky_batches", &self.sky_batches.len())
            .field("dynamic_props", &self.dynamic_props.len())
            .field("upload_ms", &self.upload_ms)
            .finish_non_exhaustive()
    }
}

pub(crate) struct FallbackViews {
    pub(crate) white_view: wgpu::TextureView,
    pub(crate) flat_normal_view: wgpu::TextureView,
    pub(crate) black_view: wgpu::TextureView,
    pub(crate) cube_view: wgpu::TextureView,
}

pub(crate) fn upload_fallback_textures(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> FallbackViews {
    FallbackViews::new(device, queue)
}

impl FallbackViews {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let make_1x1 = |label: &str, format: wgpu::TextureFormat, pixel: [u8; 4]| {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            queue.write_texture(
                tex.as_image_copy(),
                &pixel,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4),
                    rows_per_image: Some(1),
                },
                wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            tex.create_view(&wgpu::TextureViewDescriptor::default())
        };

        let cube_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("fallback-cube"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 6,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::Cube),
        });
        let cube_pixels = [140u8, 175, 220, 255].repeat(6);
        queue.write_texture(
            cube_tex.as_image_copy(),
            &cube_pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 6,
            },
        );
        let cube_view = cube_tex.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::Cube),
            ..Default::default()
        });

        Self {
            white_view: make_1x1("fallback-white", wgpu::TextureFormat::Rgba8Unorm, [255, 255, 255, 255]),
            flat_normal_view: make_1x1("fallback-normal", wgpu::TextureFormat::Rgba8Unorm, [128, 128, 180, 255]),
            black_view: make_1x1("fallback-black", wgpu::TextureFormat::Rgba8Unorm, [0, 0, 0, 255]),
            cube_view,
        }
    }
}

impl GpuMapScene {
    /// Uploads an in-memory [`NativeMapScene`] directly onto the native `wgpu` device.
    pub fn upload(
        gpu: &GpuContext,
        pipelines: &PipelineSet,
        scene: &NativeMapScene,
    ) -> Self {
        let start = Instant::now();
        let device = &gpu.device;
        let queue = &gpu.queue;

        let fallbacks = FallbackViews::new(device, queue);
        let samp_repeat = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("map-sampler-repeat"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        let samp_clamp = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("map-sampler-clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let mut tex_cache: HashMap<(usize, bool), wgpu::TextureView> = HashMap::new();
        let mut get_tex = |idx: usize, srgb: bool| -> Option<wgpu::TextureView> {
            if let Some(view) = tex_cache.get(&(idx, srgb)) {
                return Some(view.clone());
            }
            let desc = scene.textures.get(idx)?;
            let view = upload_texture_2d(device, queue, desc, srgb, gpu.has_bc_compression)?;
            tex_cache.insert((idx, srgb), view.clone());
            Some(view)
        };

        // Lightmap textures.
        let (lm_irr_view, lm_dir_view, lm_sh_view, has_lm, has_dir_lm, has_sh_lm, shadow_mask) =
            if let Some(lm) = &scene.lighting.lightmap {
                let irr = get_tex(lm.irradiance, false);
                let dir = lm.directional.and_then(|i| get_tex(i, false));
                let sh = get_tex(lm.shadow, false);
                let has_i = irr.is_some();
                let has_d = dir.is_some();
                let has_s = sh.is_some();
                (
                    irr.unwrap_or_else(|| fallbacks.black_view.clone()),
                    dir.unwrap_or_else(|| fallbacks.flat_normal_view.clone()),
                    sh.unwrap_or_else(|| fallbacks.black_view.clone()),
                    has_i,
                    has_d,
                    has_s,
                    lm.shadow_mask,
                )
            } else {
                (
                    fallbacks.black_view.clone(),
                    fallbacks.flat_normal_view.clone(),
                    fallbacks.black_view.clone(),
                    false,
                    false,
                    false,
                    [1.0, 0.0, 0.0, 0.0],
                )
            };

        // 2D BC6H sky cubemap backdrop.
        let (
            sky_cube_view,
            has_sky_cube,
            backdrop_intensity,
            backdrop_yaw_rad,
            backdrop_shader_rot_rad,
            backdrop_horizon,
            backdrop_gain,
        ) = if let Some(bd) = &scene.backdrop {
            if let Some(cube) = upload_backdrop_cube(device, queue, bd, gpu.has_bc_compression) {
                let shader = bd.shader.unwrap_or([0.0, 0.0, 1.0]);
                (
                    cube,
                    true,
                    bd.intensity,
                    bd.yaw.to_radians(),
                    shader[0] * std::f32::consts::TAU,
                    shader[1],
                    shader[2].max(0.05),
                )
            } else {
                (fallbacks.cube_view.clone(), false, [1.0; 3], 0.0, 0.0, 0.0, 1.0)
            }
        } else {
            (fallbacks.cube_view.clone(), false, [1.0; 3], 0.0, 0.0, 0.0, 1.0)
        };

        let zero_frame = FrameUniforms {
            view_proj: Mat4::IDENTITY.to_cols_array_2d(),
            eye_pos: [0.0; 4],
            sun_dir: [0.0, 1.0, 0.0, 0.0],
            sun_color: [1.0; 4],
            sky_color: [0.5, 0.65, 0.9, 0.0],
            ground_color: [0.25, 0.22, 0.2, 0.0],
            clip_plane: [0.0, -1.0, 0.0, 1e9],
            exposure: [1.0, 1.0, 1.0, 0.0],
            shadow_mask,
            backdrop_intensity: [
                backdrop_intensity[0],
                backdrop_intensity[1],
                backdrop_intensity[2],
                backdrop_yaw_rad,
            ],
        };
        let frame_uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("map-frame-uniforms"),
            contents: bytemuck::bytes_of(&zero_frame),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let sky_frame_uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("sky-frame-uniforms"),
            contents: bytemuck::bytes_of(&zero_frame),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let sky_uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("sky-backdrop-uniforms"),
            contents: bytemuck::bytes_of(&SkyUniforms {
                inv_view_proj: Mat4::IDENTITY.to_cols_array_2d(),
                eye_pos: [0.0; 4],
                intensity: [1.0; 4],
                sky_fallback: [0.45, 0.65, 0.95, 1.0],
                ground_fallback: [0.18, 0.16, 0.14, 1.0],
                params: [0.0, 0.0, 1.0, 0.0],
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let make_frame_bg = |buf: &wgpu::Buffer, label: &str| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &pipelines.map_frame_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&lm_irr_view) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&lm_dir_view) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&lm_sh_view) },
                    wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&sky_cube_view) },
                    wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::Sampler(&samp_repeat) },
                    wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::Sampler(&samp_clamp) },
                ],
            })
        };
        let frame_bg = make_frame_bg(&frame_uniform_buf, "map-frame-bg");
        let actor_frame_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("actor-frame-bg"),
            layout: &pipelines.actor_frame_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: frame_uniform_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&sky_cube_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&samp_repeat) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&samp_clamp) },
            ],
        });
        let sky_frame_bg = make_frame_bg(&sky_frame_uniform_buf, "sky-frame-bg");
        let sky_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sky-bg"),
            layout: &pipelines.sky_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: sky_uniform_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&sky_cube_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&samp_clamp) },
            ],
        });

        // Pack all main world batch vertices in parallel via rayon (direct f32, no dequantization).
        let packed_world: Vec<(Vec<MapVertex>, Vec3, Vec3)> = scene
            .batches
            .par_iter()
            .map(pack_batch_vertices)
            .collect();

        let mut world_min = Vec3::splat(f32::INFINITY);
        let mut world_max = Vec3::splat(f32::NEG_INFINITY);
        let mut world_batches = Vec::with_capacity(scene.batches.len());
        for (batch, (verts, bmin, bmax)) in scene.batches.iter().zip(packed_world) {
            if verts.is_empty() || batch.indices.is_empty() {
                continue;
            }
            world_min = world_min.min(bmin);
            world_max = world_max.max(bmax);
            if let Some(mat) = scene.materials.get(batch.material) {
                world_batches.push(build_gpu_batch(
                    device,
                    pipelines,
                    batch,
                    mat,
                    &verts,
                    &batch.indices,
                    Mat4::IDENTITY,
                    false,
                    false,
                    &fallbacks,
                    &mut get_tex,
                ));
            }
        }
        if !world_min.is_finite() {
            world_min = Vec3::splat(-512.0);
            world_max = Vec3::splat(512.0);
        }

        world_batches.sort_by_key(|b| (bucket_sort_key(b.bucket), b.overlay, b.order));

        // 3D Skybox batches.
        let mut sky_batches = Vec::new();
        let mut sky_ref_world = None;
        if let Some(sky) = &scene.sky {
            sky_ref_world = Some((source_to_world(sky.reference), sky.camera));
            let packed_sky: Vec<(Vec<MapVertex>, Vec3, Vec3)> = sky
                .batches
                .par_iter()
                .map(pack_batch_vertices)
                .collect();
            for (batch, (verts, _, _)) in sky.batches.iter().zip(packed_sky) {
                if verts.is_empty() || batch.indices.is_empty() {
                    continue;
                }
                if let Some(mat) = scene.materials.get(batch.material) {
                    sky_batches.push(build_gpu_batch(
                        device,
                        pipelines,
                        batch,
                        mat,
                        &verts,
                        &batch.indices,
                        Mat4::IDENTITY,
                        true,
                        false,
                        &fallbacks,
                        &mut get_tex,
                    ));
                }
            }
            sky_batches.sort_by_key(|b| (bucket_sort_key(b.bucket), b.overlay, b.order));
        }

        // Dynamic props (doors / breakables).
        let mut dynamic_props = Vec::with_capacity(scene.dynamic_props.len());
        for prop in &scene.dynamic_props {
            let pivot_world = source_to_world(prop.pivot_origin);
            let model_mat = prop_model_matrix(pivot_world, prop.initial_angles);
            let mut prop_batches = Vec::with_capacity(prop.batches.len());
            for batch in &prop.batches {
                let (verts, _, _) = pack_batch_vertices(batch);
                if verts.is_empty() || batch.indices.is_empty() {
                    continue;
                }
                if let Some(mat) = scene.materials.get(batch.material) {
                    prop_batches.push(build_gpu_batch(
                        device,
                        pipelines,
                        batch,
                        mat,
                        &verts,
                        &batch.indices,
                        model_mat,
                        false,
                        true,
                        &fallbacks,
                        &mut get_tex,
                    ));
                }
            }
            dynamic_props.push(GpuDynamicProp {
                entity_index: prop.entity_index,
                kind: prop.kind,
                name: prop.name.clone(),
                pivot_source: prop.pivot_origin,
                pivot_world,
                initially_visible: prop.initially_visible,
                initial_angles: prop.initial_angles,
                visible: prop.initially_visible,
                current_angles: prop.initial_angles,
                batches: prop_batches,
            });
        }

        let sun_dir = source_dir_to_world(scene.lighting.sun_direction);
        let sun_color = Vec3::from_array(scene.lighting.sun_color);
        let sky_color = Vec3::from_array(scene.lighting.sky_color);
        let ground_color = Vec3::from_array(scene.lighting.ground_color);
        let exposure = scene.lighting.exposure;
        let tonemap = scene.lighting.tonemap;

        let upload_ms = start.elapsed().as_secs_f64() * 1000.0;
        tracing::info!(
            world_batches = world_batches.len(),
            sky_batches = sky_batches.len(),
            dynamic_props = dynamic_props.len(),
            textures = tex_cache.len(),
            upload_ms = format!("{upload_ms:.1}"),
            "uploaded native wgpu map scene directly from memory"
        );

        Self {
            world_min,
            world_max,
            sun_dir,
            sun_color,
            sky_color,
            ground_color,
            has_lightmap: has_lm,
            has_dir_lightmap: has_dir_lm,
            has_lm_shadows: has_sh_lm,
            shadow_mask,
            has_sky_cube,
            exposure,
            tonemap,
            backdrop_intensity,
            backdrop_yaw_rad,
            backdrop_shader_rot_rad,
            backdrop_horizon,
            backdrop_gain,
            sky_ref_world,
            frame_uniform_buf,
            sky_frame_uniform_buf,
            sky_uniform_buf,
            frame_bg,
            actor_frame_bg,
            sky_frame_bg,
            sky_bg,
            world_batches,
            sky_batches,
            dynamic_props,
            upload_ms,
        }
    }

    /// Matches replay dynamic prop tracks to map dynamic props (using kind + pivot proximity <= 8
    /// units + targetname priority, matching `968dc392:mapSceneObjects.ts:matchDynamicProps`) and
    /// applies visibility and rotation transforms for the active viewport frame.
    pub fn apply_dynamic_props(&mut self, queue: &wgpu::Queue, tracks: &[RenderPropState]) {
        const MATCH_TOLERANCE: f32 = 8.0;
        if self.dynamic_props.is_empty() {
            return;
        }

        let prop_matches_kind = |prop: &GpuDynamicProp, kind: &str| -> bool {
            if kind.is_empty() {
                return true;
            }
            match prop.kind {
                DynamicPropKind::Breakable => kind.eq_ignore_ascii_case("breakable"),
                DynamicPropKind::RotatingDoor => {
                    kind.eq_ignore_ascii_case("rotating_door")
                        || kind.eq_ignore_ascii_case("rotatingdoor")
                }
            }
        };

        // Candidate tuple: (priority, distance, prop_entity_index, track_entity_index, prop_idx, track_idx)
        let mut candidates: Vec<(u8, f32, usize, usize, usize, usize)> = Vec::new();
        for (prop_idx, prop) in self.dynamic_props.iter().enumerate() {
            for (track_idx, track) in tracks.iter().enumerate() {
                if !prop_matches_kind(prop, &track.kind) {
                    continue;
                }
                if let Some(origin) = track.spawn_origin {
                    let dx = prop.pivot_source[0] - origin[0];
                    let dy = prop.pivot_source[1] - origin[1];
                    let dz = prop.pivot_source[2] - origin[2];
                    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
                    let named = prop.name.is_some() && prop.name == track.name;
                    if dist <= MATCH_TOLERANCE {
                        let prio = u8::from(!named);
                        candidates.push((prio, dist, prop.entity_index, track.entity_index, prop_idx, track_idx));
                    } else if named {
                        let unique_prop = self
                            .dynamic_props
                            .iter()
                            .filter(|other| other.kind == prop.kind && other.name == prop.name)
                            .count()
                            == 1;
                        let unique_track = tracks
                            .iter()
                            .filter(|other| other.kind == track.kind && other.name == track.name)
                            .count()
                            == 1;
                        if unique_prop && unique_track {
                            candidates.push((2, dist, prop.entity_index, track.entity_index, prop_idx, track_idx));
                        }
                    }
                } else if prop.entity_index == track.entity_index {
                    candidates.push((3, 0.0, prop.entity_index, track.entity_index, prop_idx, track_idx));
                }
            }
        }

        candidates.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.total_cmp(&b.1))
                .then_with(|| a.2.cmp(&b.2))
                .then_with(|| a.3.cmp(&b.3))
        });

        let mut matched_track: Vec<Option<usize>> = vec![None; self.dynamic_props.len()];
        let mut used_track = vec![false; tracks.len()];
        for (_, _, _, _, prop_idx, track_idx) in candidates {
            if matched_track[prop_idx].is_some() || used_track[track_idx] {
                continue;
            }
            matched_track[prop_idx] = Some(track_idx);
            used_track[track_idx] = true;
        }

        for (prop_idx, prop) in self.dynamic_props.iter_mut().enumerate() {
            let (next_visible, next_angles) = if let Some(track_idx) = matched_track[prop_idx] {
                let track = &tracks[track_idx];
                let visible = match prop.kind {
                    DynamicPropKind::Breakable => track.visible,
                    DynamicPropKind::RotatingDoor => prop.initially_visible,
                };
                let angles = match prop.kind {
                    DynamicPropKind::RotatingDoor => track.angles,
                    DynamicPropKind::Breakable => prop.initial_angles,
                };
                (visible, angles)
            } else {
                (prop.initially_visible, prop.initial_angles)
            };

            prop.visible = next_visible;
            if prop.current_angles != next_angles {
                prop.current_angles = next_angles;
                let mat = prop_model_matrix(prop.pivot_world, next_angles).to_cols_array_2d();
                for batch in &mut prop.batches {
                    batch.base_uniforms.model = mat;
                    queue.write_buffer(&batch.uniform_buffer, 0, bytemuck::bytes_of(&batch.base_uniforms));
                }
            }
        }
    }
}

pub(crate) fn prop_model_matrix(pivot_world: Vec3, source_angles_deg: [f32; 3]) -> Mat4 {
    let pitch = source_angles_deg[0].to_radians();
    let yaw = source_angles_deg[1].to_radians();
    let roll = source_angles_deg[2].to_radians();
    // Source Rz(yaw) * Ry(pitch) * Rx(roll) mapped into Y-up (x, z, -y) is Ry(yaw) * Rz(-pitch) * Rx(roll).
    let rot = Mat4::from_euler(EulerRot::YZX, yaw, -pitch, roll);
    Mat4::from_translation(pivot_world) * rot
}

const fn bucket_sort_key(bucket: DrawBucket) -> u8 {
    match bucket {
        DrawBucket::OpaqueFront => 0,
        DrawBucket::OpaqueDouble => 1,
        DrawBucket::CutoutFront => 2,
        DrawBucket::CutoutDouble => 3,
        DrawBucket::Multiply => 4,
        DrawBucket::Mod2x => 5,
        DrawBucket::Blend => 6,
        DrawBucket::Additive => 7,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_gpu_batch(
    device: &wgpu::Device,
    pipelines: &PipelineSet,
    batch: &NativeBatch,
    mat: &NativeMaterial,
    verts: &[MapVertex],
    indices: &[u32],
    model: Mat4,
    is_sky: bool,
    is_dynamic_prop: bool,
    fallbacks: &FallbackViews,
    get_tex: &mut impl FnMut(usize, bool) -> Option<wgpu::TextureView>,
) -> GpuBatch {
    let is_mod2x = matches!(mat.alpha, NativeAlphaMode::Mod2x | NativeAlphaMode::Multiply);
    let base_view = mat
        .texture
        .and_then(|i| get_tex(i, !is_mod2x))
        .unwrap_or_else(|| fallbacks.white_view.clone());
    let tint_mask_view = mat
        .tint_mask
        .and_then(|i| get_tex(i, false))
        .unwrap_or_else(|| fallbacks.white_view.clone());

    let mut layer1_view = fallbacks.white_view.clone();
    let mut layer2_view = fallbacks.white_view.clone();
    let mut height0_view = fallbacks.white_view.clone();
    let mut height1_view = fallbacks.white_view.clone();

    let mut blend_kind: u32 = 0;
    let mut l0_u = [1.0, 0.0, 0.0, 1.0];
    let mut l0_v = [0.0, 1.0, 0.0, 0.0];
    let mut l1_u = [1.0, 0.0, 0.0, 1.0];
    let mut l1_v = [0.0, 1.0, 0.0, 0.0];
    let mut l2_u = [1.0, 0.0, 0.0, 1.0];
    let mut l2_v = [0.0, 1.0, 0.0, 0.0];
    let mut hband0 = [1.0, 0.0, 0.5, 0.0];
    let mut hband1 = [1.0, 0.0, 0.5, 0.0];
    let mut hband2 = [1.0, 0.0, 0.5, 0.0];
    let mut color_tint = [1.0, 1.0, 1.0, if batch.overlay { 1.0 } else { 0.0 }];
    let mut tint1 = [1.0; 4];
    let mut tint2 = [1.0; 4];
    let mut model_tint_amount = 0.0_f32;
    let mut mask_channel = 0.0_f32;
    let mut flags: u32 = 0;

    if mat.unlit {
        flags |= 1;
    }
    if batch.has_lightmap && !is_sky {
        flags |= 2;
    }
    if mat.tint_mask.is_some() {
        flags |= 16;
    }
    if batch.has_vertex_light {
        flags |= 32;
    }
    if mat.is_water {
        flags |= 64;
    }
    if mat.alpha == NativeAlphaMode::Cutout {
        flags |= 512;
    }
    if is_mod2x {
        flags |= 1024;
    }
    if is_sky {
        flags |= 2048;
    }
    if is_dynamic_prop {
        flags |= 8192;
    }

    if let Some(blend) = &mat.blend {
        match blend {
            NativeBlend::Height {
                new_blending,
                color_tint: ct,
                model_tint_amount: mta,
                layers,
            } => {
                if *new_blending {
                    flags |= 256;
                }
                color_tint[0] = ct[0];
                color_tint[1] = ct[1];
                color_tint[2] = ct[2];
                model_tint_amount = *mta;
                blend_kind = layers.len().clamp(1, 3) as u32;
                if let Some(l0) = layers.first() {
                    l0_u = [l0.uv[0], l0.uv[1], l0.uv[2], f32::from(l0.uv_set)];
                    l0_v = [l0.uv[3], l0.uv[4], l0.uv[5], 0.0];
                    hband0 = [l0.height_scale, l0.height_zero, l0.softness, l0.mask_with_height];
                    if let Some(v) = get_tex(l0.height, false) {
                        height0_view = v;
                    }
                }
                if let Some(l1) = layers.get(1) {
                    l1_u = [l1.uv[0], l1.uv[1], l1.uv[2], f32::from(l1.uv_set)];
                    l1_v = [l1.uv[3], l1.uv[4], l1.uv[5], 0.0];
                    hband1 = [l1.height_scale, l1.height_zero, l1.softness, l1.mask_with_height];
                    if let Some(v) = get_tex(l1.texture, true) {
                        layer1_view = v;
                    }
                    if let Some(v) = get_tex(l1.height, false) {
                        height1_view = v;
                    }
                }
                if let Some(l2) = layers.get(2) {
                    l2_u = [l2.uv[0], l2.uv[1], l2.uv[2], f32::from(l2.uv_set)];
                    l2_v = [l2.uv[3], l2.uv[4], l2.uv[5], 0.0];
                    hband2 = [l2.height_scale, l2.height_zero, l2.softness, l2.mask_with_height];
                    if let Some(v) = get_tex(l2.texture, true) {
                        layer2_view = v;
                    }
                }
            }
            NativeBlend::Mask {
                layer2,
                layer1_uv,
                layer2_uv,
                tint1: t1,
                tint2: t2,
                mask_texture,
                mask_channel: ch,
            } => {
                blend_kind = 4;
                l0_u = [layer1_uv[0], layer1_uv[1], layer1_uv[2], 1.0];
                l0_v = [layer1_uv[3], layer1_uv[4], layer1_uv[5], 0.0];
                l1_u = [layer2_uv[0], layer2_uv[1], layer2_uv[2], 1.0];
                l1_v = [layer2_uv[3], layer2_uv[4], layer2_uv[5], 0.0];
                tint1 = [t1[0], t1[1], t1[2], 1.0];
                tint2 = [t2[0], t2[1], t2[2], 1.0];
                if let Some(v) = get_tex(*layer2, true) {
                    layer1_view = v;
                }
                if let Some(tex) = mask_texture {
                    mask_channel = f32::from(*ch);
                    if let Some(v) = get_tex(*tex, false) {
                        height0_view = v;
                    }
                }
            }
            NativeBlend::Decal { texture, multiply } => {
                blend_kind = 5;
                if *multiply {
                    flags |= 128;
                }
                if let Some(v) = get_tex(*texture, true) {
                    layer1_view = v;
                }
            }
        }
    }

    let mut normal0_view = fallbacks.flat_normal_view.clone();
    let mut normal1_view = fallbacks.flat_normal_view.clone();
    let mut n0_u = [1.0, 0.0, 0.0, 1.0];
    let mut n0_v = [0.0, 1.0, 0.0, 0.0];
    if let Some((ni, uv, uv_set)) = mat.normal0
        && let Some(v) = get_tex(ni, false)
    {
        normal0_view = v;
        n0_u = [uv[0], uv[1], uv[2], f32::from(uv_set)];
        n0_v = [uv[3], uv[4], uv[5], 0.0];
        flags |= 4;
    }
    if let Some(ni) = mat.normal1
        && let Some(v) = get_tex(ni, false)
    {
        normal1_view = v;
        flags |= 8;
    }

    let mut ao0_view = fallbacks.white_view.clone();
    let mut ao0_u = [1.0, 0.0, 0.0, 1.0];
    let mut ao0_v = [0.0, 1.0, 0.0, 0.0];
    if let Some((ai, uv, uv_set, ch)) = mat.ao0 {
        let maybe_view = if Some(ai) == mat.texture && ch == 3 {
            // Alpha channel of an sRGB base texture is always linear in Vulkan/DX12; reuse it directly.
            Some(base_view.clone())
        } else {
            get_tex(ai, false)
        };
        if let Some(v) = maybe_view {
            ao0_view = v;
            ao0_u = [uv[0], uv[1], uv[2], f32::from(uv_set)];
            ao0_v = [uv[3], uv[4], uv[5], f32::from(ch)];
            flags |= 4096;
        }
    }

    let (uv_scale, uv_offset) = if matches!(mat.blend, Some(NativeBlend::Height { .. } | NativeBlend::Mask { .. })) {
        ([1.0, 1.0], [0.0, 0.0])
    } else {
        (
            [
                if mat.uv_scale[0] == 0.0 { 1.0 } else { mat.uv_scale[0] },
                if mat.uv_scale[1] == 0.0 { 1.0 } else { mat.uv_scale[1] },
            ],
            mat.uv_offset,
        )
    };

    let base_uniforms = BatchUniforms {
        model: model.to_cols_array_2d(),
        params0: [
            flags as f32,
            blend_kind as f32,
            mat.alpha_cutoff,
            if matches!(mat.alpha, NativeAlphaMode::Blend | NativeAlphaMode::Additive) {
                mat.opacity
            } else {
                1.0
            },
        ],
        params1: [mat.metalness, mat.reflectance, model_tint_amount, mask_channel],
        uv_xform: [uv_scale[0], uv_scale[1], uv_offset[0], uv_offset[1]],
        l0_u,
        l0_v,
        l1_u,
        l1_v,
        l2_u,
        l2_v,
        hband0,
        hband1,
        hband2,
        n0_u,
        n0_v,
        ao0_u,
        ao0_v,
        color_tint,
        tint1,
        tint2,
    };

    let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("map-batch-uniform"),
        contents: bytemuck::bytes_of(&base_uniforms),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("map-batch-bg"),
        layout: &pipelines.map_batch_bgl,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: uniform_buffer.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&base_view) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&layer1_view) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&layer2_view) },
            wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&height0_view) },
            wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&height1_view) },
            wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(&normal0_view) },
            wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::TextureView(&normal1_view) },
            wgpu::BindGroupEntry { binding: 8, resource: wgpu::BindingResource::TextureView(&tint_mask_view) },
            wgpu::BindGroupEntry { binding: 9, resource: wgpu::BindingResource::TextureView(&ao0_view) },
        ],
    });

    let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("map-batch-vb"),
        contents: bytemuck::cast_slice(verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("map-batch-ib"),
        contents: bytemuck::cast_slice(indices),
        usage: wgpu::BufferUsages::INDEX,
    });

    let bucket = match mat.alpha {
        NativeAlphaMode::Opaque => {
            if mat.is_water {
                DrawBucket::Blend
            } else if mat.two_sided {
                DrawBucket::OpaqueDouble
            } else {
                DrawBucket::OpaqueFront
            }
        }
        NativeAlphaMode::Cutout => {
            if mat.two_sided {
                DrawBucket::CutoutDouble
            } else {
                DrawBucket::CutoutFront
            }
        }
        NativeAlphaMode::Blend => DrawBucket::Blend,
        NativeAlphaMode::Additive => DrawBucket::Additive,
        NativeAlphaMode::Multiply => DrawBucket::Multiply,
        NativeAlphaMode::Mod2x => DrawBucket::Mod2x,
    };

    GpuBatch {
        bucket,
        order: batch.order,
        overlay: batch.overlay,
        vertex_buffer,
        index_buffer,
        index_count: indices.len() as u32,
        uniform_buffer,
        bind_group,
        base_uniforms,
    }
}

fn pack_batch_vertices(batch: &NativeBatch) -> (Vec<MapVertex>, Vec3, Vec3) {
    let vc = batch.positions.len();
    let mut verts = Vec::with_capacity(vc);
    let mut bmin = Vec3::splat(f32::INFINITY);
    let mut bmax = Vec3::splat(f32::NEG_INFINITY);

    for i in 0..vc {
        let wp = source_to_world(batch.positions[i]);
        bmin = bmin.min(wp);
        bmax = bmax.max(wp);

        let normal = batch.normals.get(i).copied().map_or([0.0, 0.0, 0.0], |n| {
            // Source Z-up to renderer Y-up: (x, z, -y).
            [n[0], n[2], -n[1]]
        });
        let uv = batch.uvs.get(i).copied().unwrap_or([0.0, 0.0]);
        let uv2 = batch.uvs2.get(i).copied().unwrap_or([0.0, 0.0]);
        let lm_uv = batch.lightmap_uvs.get(i).copied().unwrap_or([0.0, 0.0]);
        let tint = batch.tints.get(i).copied().unwrap_or([255, 255, 255, 255]);
        let vlight = batch.vlight.get(i).copied().unwrap_or([128, 128, 128, 255]);
        let paint = batch.paint.get(i).copied().unwrap_or([0, 0, 0, 255]);
        let vcolor = batch.colors.get(i).copied().unwrap_or([255, 255, 255, 255]);

        verts.push(MapVertex {
            pos: wp.to_array(),
            normal,
            uv,
            uv2,
            lm_uv,
            tint,
            vlight,
            paint,
            vcolor,
        });
    }

    (verts, bmin, bmax)
}

fn wgpu_format(encoding: Encoding, srgb: bool, has_bc: bool) -> Option<(wgpu::TextureFormat, u32, u32)> {
    match encoding {
        Encoding::Rgba8 => Some((
            if srgb {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
            1,
            4,
        )),
        Encoding::R8 => Some((wgpu::TextureFormat::R8Unorm, 1, 1)),
        Encoding::Bc1 if has_bc => Some((
            if srgb {
                wgpu::TextureFormat::Bc1RgbaUnormSrgb
            } else {
                wgpu::TextureFormat::Bc1RgbaUnorm
            },
            4,
            8,
        )),
        Encoding::Bc3 if has_bc => Some((
            if srgb {
                wgpu::TextureFormat::Bc3RgbaUnormSrgb
            } else {
                wgpu::TextureFormat::Bc3RgbaUnorm
            },
            4,
            16,
        )),
        Encoding::Bc4 if has_bc => Some((wgpu::TextureFormat::Bc4RUnorm, 4, 8)),
        Encoding::Bc5 if has_bc => Some((wgpu::TextureFormat::Bc5RgUnorm, 4, 16)),
        Encoding::Bc6h if has_bc => Some((wgpu::TextureFormat::Bc6hRgbUfloat, 4, 16)),
        Encoding::Bc7 if has_bc => Some((
            if srgb {
                wgpu::TextureFormat::Bc7RgbaUnormSrgb
            } else {
                wgpu::TextureFormat::Bc7RgbaUnorm
            },
            4,
            16,
        )),
        _ => None,
    }
}

pub(crate) fn upload_native_texture_2d(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    desc: &NativeTexture,
    srgb: bool,
    has_bc: bool,
) -> Option<wgpu::TextureView> {
    upload_texture_2d(device, queue, desc, srgb, has_bc)
}

fn upload_texture_2d(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    desc: &NativeTexture,
    srgb: bool,
    has_bc: bool,
) -> Option<wgpu::TextureView> {
    let top = desc.mips.first()?;
    let (format, block_dim, block_bytes) = wgpu_format(desc.encoding, srgb, has_bc)?;
    let top_w = top.width.max(block_dim);
    let top_h = top.height.max(block_dim);
    if block_dim > 1 && (!top_w.is_multiple_of(block_dim) || !top_h.is_multiple_of(block_dim)) {
        return None;
    }

    let valid_mips: Vec<_> = desc
        .mips
        .iter()
        .enumerate()
        .take_while(|(level, mip)| {
            let expected_w = (top.width >> *level).max(1);
            let expected_h = (top.height >> *level).max(1);
            mip.width == expected_w && mip.height == expected_h
        })
        .collect();
    if valid_mips.is_empty() {
        return None;
    }

    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("map-tex-2d"),
        size: wgpu::Extent3d {
            width: top.width,
            height: top.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: valid_mips.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });

    for (level, mip) in valid_mips {
        let blocks_x = mip.width.div_ceil(block_dim);
        let blocks_y = mip.height.div_ceil(block_dim);
        let bytes_per_row = blocks_x * block_bytes;
        let expected_bytes = (bytes_per_row * blocks_y) as usize;
        if mip.data.len() < expected_bytes {
            break;
        }
        let copy_w = if block_dim > 1 {
            blocks_x * block_dim
        } else {
            mip.width
        };
        let copy_h = if block_dim > 1 {
            blocks_y * block_dim
        } else {
            mip.height
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: level as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &mip.data[..expected_bytes],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: Some(blocks_y),
            },
            wgpu::Extent3d {
                width: copy_w,
                height: copy_h,
                depth_or_array_layers: 1,
            },
        );
    }

    Some(tex.create_view(&wgpu::TextureViewDescriptor::default()))
}

fn upload_backdrop_cube(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    bd: &NativeBackdrop,
    has_bc: bool,
) -> Option<wgpu::TextureView> {
    if !has_bc || bd.levels.is_empty() || bd.size < 4 || !bd.size.is_multiple_of(4) {
        return None;
    }
    let mip_count = bd.levels.len() as u32;
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("sky-backdrop-cube"),
        size: wgpu::Extent3d {
            width: bd.size,
            height: bd.size,
            depth_or_array_layers: 6,
        },
        mip_level_count: mip_count,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bc6hRgbUfloat,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });

    for (level, data) in bd.levels.iter().enumerate() {
        let edge = (bd.size >> level).max(1);
        let blocks = edge.div_ceil(4);
        let bytes_per_row = blocks * 16;
        let face_bytes = (bytes_per_row * blocks) as usize;
        if data.len() < face_bytes * 6 {
            break;
        }
        let copy_edge = blocks * 4;
        for face in 0..6u32 {
            let start = face as usize * face_bytes;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &tex,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d { x: 0, y: 0, z: face },
                    aspect: wgpu::TextureAspect::All,
                },
                &data[start..start + face_bytes],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bytes_per_row),
                    rows_per_image: Some(blocks),
                },
                wgpu::Extent3d {
                    width: copy_edge,
                    height: copy_edge,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    Some(tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::Cube),
        ..Default::default()
    }))
}
