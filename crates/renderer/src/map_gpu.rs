//! Direct GPU uploader and runtime holder for in-memory [`NativeMapScene`] objects over the
//! full Source 2 `map_full.wgsl` pipeline (`GpuMapLighting`, `GpuMapMaterialExtended`,
//! `GpuSkyEffects`, `GpuAmbientRopes`, `MapVisibilityCuller`, `ActorProbesGpu`, and
//! `WorldCollisionBvh`).

use std::{collections::HashMap, time::Instant};

use bytemuck::Zeroable;
use glam::{EulerRot, Mat4, Vec3};
use rayon::prelude::*;
use vibe_cs_source_assets::{
    DynamicPropKind, Encoding, NativeActorProbes, NativeBackdrop, NativeBatch, NativeBloom,
    NativeColorLut, NativeExposure, NativeLocalLight, NativeMapScene, NativeSunShadow,
    NativeTexture, NativeTonemap, NativeWind, SkyCamera,
};
use wgpu::util::DeviceExt;

use crate::{
    actor_probes_gpu::ActorProbesGpu,
    camera::{source_dir_to_world, source_to_world},
    decals_gpu::WorldCollisionBvh,
    gpu::GpuContext,
    map_lighting_gpu::{
        ExtendedDrawBucket, FullFrameUniforms, GpuAmbientParticles, GpuAmbientRopes,
        GpuMapLighting, GpuMapMaterialExtended, GpuSkyEffects, MapVisibilityCuller,
    },
    pipelines::{MapVertex, PipelineSet, SkyUniforms},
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
    /// Original index inside `NativeMapScene::batches` (used to look up `MapVisibilityCuller` results).
    pub batch_index: usize,
    pub order: i32,
    pub overlay: bool,
    pub vertex_buffer: wgpu::Buffer,
    pub index_buffer: wgpu::Buffer,
    pub index_count: u32,
    pub material: GpuMapMaterialExtended,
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
    pub generation: u64,
    pub world_min: Vec3,
    pub world_max: Vec3,
    pub sun_dir: Vec3,
    pub sun_color: Vec3,
    pub sun_shadow: Option<NativeSunShadow>,
    pub sky_color: Vec3,
    pub ground_color: Vec3,
    pub has_lightmap: bool,
    pub has_dir_lightmap: bool,
    pub has_lm_shadows: bool,
    pub shadow_mask: [f32; 4],
    pub has_sky_cube: bool,
    pub sky_max_lod: f32,
    pub exposure: f32,
    pub exposure_params: NativeExposure,
    pub tonemap: NativeTonemap,
    pub bloom: Option<NativeBloom>,
    pub color_correction: Option<NativeColorLut>,
    pub baked_local_lights: Vec<NativeLocalLight>,
    pub wind: Option<NativeWind>,
    pub wind_dir_world: Vec3,
    pub backdrop_intensity: [f32; 3],
    pub backdrop_yaw_rad: f32,
    pub backdrop_shader_rot_rad: f32,
    pub backdrop_horizon: f32,
    pub backdrop_gain: f32,
    pub sky_ref_world: Option<(Vec3, SkyCamera)>,

    pub sky_cube_view: wgpu::TextureView,
    lm_irr_view: wgpu::TextureView,
    lm_dir_view: wgpu::TextureView,
    lm_sh_view: wgpu::TextureView,
    samp_repeat: wgpu::Sampler,
    samp_clamp: wgpu::Sampler,

    pub frame_uniform_buf: wgpu::Buffer,
    pub water_frame_uniform_buf: wgpu::Buffer,
    pub sky_frame_uniform_buf: wgpu::Buffer,
    pub sky_uniform_buf: wgpu::Buffer,
    pub frame_bg: wgpu::BindGroup,
    pub sky_frame_bg: wgpu::BindGroup,
    pub sky_bg: wgpu::BindGroup,

    pub lighting: GpuMapLighting,
    pub actor_probes: ActorProbesGpu,
    pub raw_actor_probes: Option<NativeActorProbes>,
    pub sky_effects: GpuSkyEffects,
    pub ambient_ropes: Option<GpuAmbientRopes>,
    pub ambient_particles: Option<GpuAmbientParticles>,
    pub visibility: MapVisibilityCuller,
    pub collision_bvh: WorldCollisionBvh,

    pub world_batches: Vec<GpuBatch>,
    pub sky_batches: Vec<GpuBatch>,
    pub dynamic_props: Vec<GpuDynamicProp>,
    pub has_water: bool,
    pub upload_ms: f64,
}

impl std::fmt::Debug for GpuMapScene {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuMapScene")
            .field("generation", &self.generation)
            .field("world_batches", &self.world_batches.len())
            .field("sky_batches", &self.sky_batches.len())
            .field("dynamic_props", &self.dynamic_props.len())
            .field("has_water", &self.has_water)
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
    /// Uploads an in-memory [`NativeMapScene`] directly onto the native `wgpu` device using the
    /// full Source 2 lighting, material, visibility, probe, rope, skybox, and collision stack.
    pub fn upload(
        gpu: &GpuContext,
        pipelines: &PipelineSet,
        scene: &NativeMapScene,
        generation: u64,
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
        let mut vol_cache: HashMap<usize, wgpu::TextureView> = HashMap::new();

        let upload_lm = |idx: usize, cache: &mut HashMap<(usize, bool), wgpu::TextureView>| -> Option<wgpu::TextureView> {
            if let Some(view) = cache.get(&(idx, false)) {
                return Some(view.clone());
            }
            let desc = scene.textures.get(idx)?;
            let view = upload_texture_2d(device, queue, desc, false, gpu.has_bc_compression)?;
            cache.insert((idx, false), view.clone());
            Some(view)
        };

        // Lightmap textures.
        let (lm_irr_view, lm_dir_view, lm_sh_view, has_lm, has_dir_lm, has_sh_lm, shadow_mask) =
            if let Some(lm) = &scene.lighting.lightmap {
                let irr = upload_lm(lm.irradiance, &mut tex_cache);
                let dir = lm.directional.and_then(|i| upload_lm(i, &mut tex_cache));
                let sh = upload_lm(lm.shadow, &mut tex_cache);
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
            sky_max_lod,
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
                    bd.levels.len().saturating_sub(1) as f32,
                    bd.intensity,
                    bd.yaw.to_radians(),
                    shader[0] * std::f32::consts::TAU,
                    shader[1],
                    shader[2].max(0.05),
                )
            } else {
                (fallbacks.cube_view.clone(), false, 0.0, [1.0; 3], 0.0, 0.0, 0.0, 1.0)
            }
        } else {
            (fallbacks.cube_view.clone(), false, 0.0, [1.0; 3], 0.0, 0.0, 0.0, 1.0)
        };

        let zero_frame = FullFrameUniforms::zeroed();
        let frame_uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("map-full-frame-uniforms"),
            contents: bytemuck::bytes_of(&zero_frame),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let water_frame_uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("map-water-frame-uniforms"),
            contents: bytemuck::bytes_of(&zero_frame),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let sky_frame_uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("sky-full-frame-uniforms"),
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
                layout: &pipelines.map_full.frame_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&lm_irr_view) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&lm_dir_view) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&lm_sh_view) },
                    wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&sky_cube_view) },
                    wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&fallbacks.black_view) },
                    wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(&fallbacks.white_view) },
                    wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::Sampler(&samp_repeat) },
                    wgpu::BindGroupEntry { binding: 8, resource: wgpu::BindingResource::Sampler(&samp_clamp) },
                ],
            })
        };
        let frame_bg = make_frame_bg(&frame_uniform_buf, "map-full-frame-bg");
        let sky_frame_bg = make_frame_bg(&sky_frame_uniform_buf, "sky-full-frame-bg");
        let sky_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sky-bg"),
            layout: &pipelines.sky_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: sky_uniform_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&sky_cube_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&samp_clamp) },
            ],
        });

        // Full Source 2 lighting (Local IBL + BRDF LUT + baked local lights + cookies + fog + wetness).
        let lighting = GpuMapLighting::upload(gpu, &pipelines.map_full, scene);

        // 6-direction Source 2 actor light probes + coarse fallback grid.
        let raw_actor_probes = scene.lighting.actor_probes.clone();
        let actor_probes = match &scene.lighting.actor_probes {
            Some(probes) => ActorProbesGpu::upload(gpu, &pipelines.actor_pbr.probes_bgl, probes),
            None => ActorProbesGpu::upload(
                gpu,
                &pipelines.actor_pbr.probes_bgl,
                &NativeActorProbes::default(),
            ),
        };

        // 3D Skybox effects (clouds/beams), Ambient ropes (catenary cables) & Ambient map particles.
        let sky_effects = scene
            .sky
            .as_ref()
            .map(|sky| {
                GpuSkyEffects::upload(
                    gpu,
                    &pipelines.map_full,
                    scene,
                    &sky.effects,
                    Some(&sky.fog),
                    sky.camera.scale.max(1.0),
                )
            })
            .unwrap_or_default();
        let ambient_ropes = GpuAmbientRopes::upload(gpu, &pipelines.map_full, &scene.ambient);
        let ambient_particles =
            GpuAmbientParticles::upload(gpu, &pipelines.map_full, &scene.ambient);

        // VXVS octree PVS + frustum + clip-plane + distance-fade visibility culler & collision BVH.
        let visibility = MapVisibilityCuller::new(scene.visibility.clone(), &scene.batches);
        let collision_bvh = WorldCollisionBvh::from_map_scene(scene);

        // Pack all main world batch vertices in parallel via rayon.
        let packed_world: Vec<(Vec<MapVertex>, Vec3, Vec3)> = scene
            .batches
            .par_iter()
            .map(pack_batch_vertices)
            .collect();

        let mut world_min = Vec3::splat(f32::INFINITY);
        let mut world_max = Vec3::splat(f32::NEG_INFINITY);
        let mut world_batches = Vec::with_capacity(scene.batches.len());
        let mut has_water = false;

        for (batch_index, (batch, (verts, bmin, bmax))) in
            scene.batches.iter().zip(packed_world).enumerate()
        {
            if verts.is_empty() || batch.indices.is_empty() {
                continue;
            }
            world_min = world_min.min(bmin);
            world_max = world_max.max(bmax);
            if let Some(mat) = scene.materials.get(batch.material) {
                let material = GpuMapMaterialExtended::upload(
                    gpu,
                    &pipelines.map_full,
                    scene,
                    batch,
                    mat,
                    Mat4::IDENTITY,
                    false,
                    false,
                    &mut tex_cache,
                    &mut vol_cache,
                );
                if material.bucket == ExtendedDrawBucket::Water {
                    has_water = true;
                }
                let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("map-batch-vb"),
                    contents: bytemuck::cast_slice(&verts),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("map-batch-ib"),
                    contents: bytemuck::cast_slice(&batch.indices),
                    usage: wgpu::BufferUsages::INDEX,
                });
                world_batches.push(GpuBatch {
                    batch_index,
                    order: batch.order,
                    overlay: batch.overlay,
                    vertex_buffer,
                    index_buffer,
                    index_count: batch.indices.len() as u32,
                    material,
                });
            }
        }
        if !world_min.is_finite() {
            world_min = Vec3::splat(-512.0);
            world_max = Vec3::splat(512.0);
        }

        world_batches.sort_by_key(|b| (extended_bucket_sort_key(b.material.bucket), b.overlay, b.order));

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
            for (batch_index, (batch, (verts, _, _))) in
                sky.batches.iter().zip(packed_sky).enumerate()
            {
                if verts.is_empty() || batch.indices.is_empty() {
                    continue;
                }
                if let Some(mat) = scene.materials.get(batch.material) {
                    let material = GpuMapMaterialExtended::upload(
                        gpu,
                        &pipelines.map_full,
                        scene,
                        batch,
                        mat,
                        Mat4::IDENTITY,
                        true,
                        false,
                        &mut tex_cache,
                        &mut vol_cache,
                    );
                    let vertex_buffer =
                        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("sky-batch-vb"),
                            contents: bytemuck::cast_slice(&verts),
                            usage: wgpu::BufferUsages::VERTEX,
                        });
                    let index_buffer =
                        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("sky-batch-ib"),
                            contents: bytemuck::cast_slice(&batch.indices),
                            usage: wgpu::BufferUsages::INDEX,
                        });
                    sky_batches.push(GpuBatch {
                        batch_index,
                        order: batch.order,
                        overlay: batch.overlay,
                        vertex_buffer,
                        index_buffer,
                        index_count: batch.indices.len() as u32,
                        material,
                    });
                }
            }
            sky_batches
                .sort_by_key(|b| (extended_bucket_sort_key(b.material.bucket), b.overlay, b.order));
        }

        // Dynamic props (doors / breakables).
        let mut dynamic_props = Vec::with_capacity(scene.dynamic_props.len());
        for prop in &scene.dynamic_props {
            let pivot_world = source_to_world(prop.pivot_origin);
            let model_mat = prop_model_matrix(pivot_world, prop.initial_angles);
            let mut prop_batches = Vec::with_capacity(prop.batches.len());
            for (batch_index, batch) in prop.batches.iter().enumerate() {
                let (verts, _, _) = pack_batch_vertices(batch);
                if verts.is_empty() || batch.indices.is_empty() {
                    continue;
                }
                if let Some(mat) = scene.materials.get(batch.material) {
                    let material = GpuMapMaterialExtended::upload(
                        gpu,
                        &pipelines.map_full,
                        scene,
                        batch,
                        mat,
                        model_mat,
                        false,
                        true,
                        &mut tex_cache,
                        &mut vol_cache,
                    );
                    let vertex_buffer =
                        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("prop-batch-vb"),
                            contents: bytemuck::cast_slice(&verts),
                            usage: wgpu::BufferUsages::VERTEX,
                        });
                    let index_buffer =
                        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("prop-batch-ib"),
                            contents: bytemuck::cast_slice(&batch.indices),
                            usage: wgpu::BufferUsages::INDEX,
                        });
                    prop_batches.push(GpuBatch {
                        batch_index,
                        order: batch.order,
                        overlay: batch.overlay,
                        vertex_buffer,
                        index_buffer,
                        index_count: batch.indices.len() as u32,
                        material,
                    });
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
        let wind = scene.ambient.wind;
        let wind_dir_world = wind.map_or(Vec3::X, |w| source_dir_to_world(w.direction));

        let upload_ms = start.elapsed().as_secs_f64() * 1000.0;
        tracing::info!(
            world_batches = world_batches.len(),
            sky_batches = sky_batches.len(),
            dynamic_props = dynamic_props.len(),
            textures = tex_cache.len(),
            ibl_probes = lighting.probe_count,
            local_lights = lighting.total_local_lights,
            actor_probe_boxes = actor_probes.box_count,
            bvh_tris = collision_bvh.triangle_count(),
            upload_ms = format!("{upload_ms:.1}"),
            "uploaded full native Source 2 map scene to GPU"
        );

        Self {
            generation,
            world_min,
            world_max,
            sun_dir,
            sun_color,
            sun_shadow: scene.lighting.sun_shadow,
            sky_color,
            ground_color,
            has_lightmap: has_lm,
            has_dir_lightmap: has_dir_lm,
            has_lm_shadows: has_sh_lm,
            shadow_mask,
            has_sky_cube,
            sky_max_lod,
            exposure: scene.lighting.exposure,
            exposure_params: scene.lighting.exposure_params,
            tonemap: scene.lighting.tonemap,
            bloom: scene.lighting.bloom,
            color_correction: scene.lighting.color_correction.clone(),
            baked_local_lights: scene.lighting.baked_local_lights.clone(),
            wind,
            wind_dir_world,
            backdrop_intensity,
            backdrop_yaw_rad,
            backdrop_shader_rot_rad,
            backdrop_horizon,
            backdrop_gain,
            sky_ref_world,
            sky_cube_view,
            lm_irr_view,
            lm_dir_view,
            lm_sh_view,
            samp_repeat,
            samp_clamp,
            frame_uniform_buf,
            water_frame_uniform_buf,
            sky_frame_uniform_buf,
            sky_uniform_buf,
            frame_bg,
            sky_frame_bg,
            sky_bg,
            lighting,
            actor_probes,
            raw_actor_probes,
            sky_effects,
            ambient_ropes,
            ambient_particles,
            visibility,
            collision_bvh,
            world_batches,
            sky_batches,
            dynamic_props,
            has_water,
            upload_ms,
        }
    }

    /// Creates a `@group(0)` frame bind group referencing a viewport's resolved opaque scene color
    /// and copied opaque depth texture for water refraction, caustics, shore foam, and SSR.
    pub fn create_water_frame_bg(
        &self,
        device: &wgpu::Device,
        frame_bgl: &wgpu::BindGroupLayout,
        opaque_color_view: &wgpu::TextureView,
        opaque_depth_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("map-water-frame-bg"),
            layout: frame_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.water_frame_uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.lm_irr_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self.lm_dir_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&self.lm_sh_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&self.sky_cube_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(opaque_color_view),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(opaque_depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::Sampler(&self.samp_repeat),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::Sampler(&self.samp_clamp),
                },
            ],
        })
    }

    /// Matches replay dynamic prop tracks to map dynamic props and applies visibility & transforms.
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
                        candidates.push((
                            prio,
                            dist,
                            prop.entity_index,
                            track.entity_index,
                            prop_idx,
                            track_idx,
                        ));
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
                            candidates.push((
                                2,
                                dist,
                                prop.entity_index,
                                track.entity_index,
                                prop_idx,
                                track_idx,
                            ));
                        }
                    }
                } else if prop.entity_index == track.entity_index {
                    candidates.push((
                        3,
                        0.0,
                        prop.entity_index,
                        track.entity_index,
                        prop_idx,
                        track_idx,
                    ));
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
                    batch.material.uniforms.model = mat;
                    queue.write_buffer(
                        &batch.material.uniform_buf,
                        0,
                        bytemuck::bytes_of(&batch.material.uniforms),
                    );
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

/// Returns `true` when `bucket` renders during the opaque/cutout pre-water stage.
#[must_use]
pub const fn is_opaque_or_cutout_bucket(bucket: ExtendedDrawBucket) -> bool {
    matches!(
        bucket,
        ExtendedDrawBucket::Standard(
            DrawBucket::OpaqueFront
                | DrawBucket::OpaqueDouble
                | DrawBucket::CutoutFront
                | DrawBucket::CutoutDouble
        ) | ExtendedDrawBucket::CutoutA2CFront
            | ExtendedDrawBucket::CutoutA2CDouble
    )
}

const fn extended_bucket_sort_key(bucket: ExtendedDrawBucket) -> u8 {
    match bucket {
        ExtendedDrawBucket::Standard(DrawBucket::OpaqueFront) => 0,
        ExtendedDrawBucket::Standard(DrawBucket::OpaqueDouble) => 1,
        ExtendedDrawBucket::Standard(DrawBucket::CutoutFront) => 2,
        ExtendedDrawBucket::Standard(DrawBucket::CutoutDouble) => 3,
        ExtendedDrawBucket::CutoutA2CFront => 4,
        ExtendedDrawBucket::CutoutA2CDouble => 5,
        ExtendedDrawBucket::Water => 6,
        ExtendedDrawBucket::Standard(DrawBucket::Multiply) => 7,
        ExtendedDrawBucket::Standard(DrawBucket::Mod2x) => 8,
        ExtendedDrawBucket::Glass => 9,
        ExtendedDrawBucket::Standard(DrawBucket::Blend) => 10,
        ExtendedDrawBucket::Standard(DrawBucket::Additive) => 11,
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

fn wgpu_format(
    encoding: Encoding,
    srgb: bool,
    has_bc: bool,
) -> Option<(wgpu::TextureFormat, u32, u32)> {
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
