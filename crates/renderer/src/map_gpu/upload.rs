use std::{collections::HashMap, sync::Arc, time::Instant};

use bytemuck::Zeroable;
use glam::{Mat4, Vec3};
use vibe_cs_source_assets::{NativeActorProbes, NativeMapScene};
use wgpu::util::DeviceExt;

use crate::{
    actor_probes_gpu::ActorProbesGpu,
    camera::{source_dir_to_world, source_to_world},
    gpu::GpuContext,
    map_lighting_gpu::{
        ExtendedDrawBucket, FullFrameUniforms, GpuAmbientParticles, GpuAmbientRopes,
        GpuMapLighting, GpuMapMaterialExtended, GpuSkyEffects,
    },
    pipelines::{PipelineSet, SkyUniforms},
};

use super::{
    GpuBatch, GpuMapScene,
    dynamic_props::upload_dynamic_props,
    textures::{FallbackViews, upload_backdrop_cube, upload_texture_2d},
    vertices::{CpuScenePrep, extended_bucket_sort_key, prepare_cpu_scene},
};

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

        // Overlap CPU-heavy spatial index + vertex packing (BVH, VXVS PVS, world & sky vertices)
        // with GPU uploads of lightmaps, sky backdrop, IBL probes, local lights, and ambient effects.
        let (
            (
                mut tex_cache,
                mut vol_cache,
                lm_tuple,
                sky_tuple,
                samp_repeat,
                samp_clamp,
                frame_uniform_buf,
                water_frame_uniform_buf,
                sky_frame_uniform_buf,
                sky_uniform_buf,
                frame_bg,
                sky_frame_bg,
                sky_bg,
                raw_actor_probes,
                actor_probes,
                lighting,
                sky_effects,
                ambient_ropes,
                ambient_particles,
                sky_ambient_ropes,
            ),
            CpuScenePrep {
                visibility,
                collision_bvh,
                packed_world,
                packed_sky,
            },
        ) = rayon::join(
            || {
                let fallbacks = FallbackViews::new(device, queue);
                let samp_repeat = device.create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("map-sampler-repeat"),
                    address_mode_u: wgpu::AddressMode::Repeat,
                    address_mode_v: wgpu::AddressMode::Repeat,
                    address_mode_w: wgpu::AddressMode::Repeat,
                    mag_filter: wgpu::FilterMode::Linear,
                    min_filter: wgpu::FilterMode::Linear,
                    mipmap_filter: wgpu::MipmapFilterMode::Linear,
                    anisotropy_clamp: 16,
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
                let vol_cache: HashMap<usize, wgpu::TextureView> = HashMap::new();

                let upload_lm = |idx: usize,
                                 cache: &mut HashMap<(usize, bool), wgpu::TextureView>|
                 -> Option<wgpu::TextureView> {
                    if let Some(view) = cache.get(&(idx, false)) {
                        return Some(view.clone());
                    }
                    let desc = scene.textures.get(idx)?;
                    let view =
                        upload_texture_2d(device, queue, desc, false, gpu.has_bc_compression)?;
                    cache.insert((idx, false), view.clone());
                    Some(view)
                };

                let lm_tuple = if let Some(lm) = &scene.lighting.lightmap {
                    let irr = upload_lm(lm.irradiance, &mut tex_cache);
                    let dir = lm.directional.and_then(|i| upload_lm(i, &mut tex_cache));
                    let sh = upload_lm(lm.shadow, &mut tex_cache);
                    let (has_i, has_d, has_s) = (irr.is_some(), dir.is_some(), sh.is_some());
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

                let sky_tuple = if let Some(bd) = &scene.backdrop {
                    if let Some(cube) =
                        upload_backdrop_cube(device, queue, bd, gpu.has_bc_compression)
                    {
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
                        (
                            fallbacks.cube_view.clone(),
                            false,
                            0.0,
                            [1.0; 3],
                            0.0,
                            0.0,
                            0.0,
                            1.0,
                        )
                    }
                } else {
                    (
                        fallbacks.cube_view.clone(),
                        false,
                        0.0,
                        [1.0; 3],
                        0.0,
                        0.0,
                        0.0,
                        1.0,
                    )
                };

                let zero_frame = FullFrameUniforms::zeroed();
                let frame_uniform_buf =
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("map-full-frame-uniforms"),
                        contents: bytemuck::bytes_of(&zero_frame),
                        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    });
                let water_frame_uniform_buf =
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("map-water-frame-uniforms"),
                        contents: bytemuck::bytes_of(&zero_frame),
                        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    });
                let sky_frame_uniform_buf =
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("sky-full-frame-uniforms"),
                        contents: bytemuck::bytes_of(&zero_frame),
                        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    });
                let sky_uniform_buf =
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("sky-backdrop-uniforms"),
                        contents: bytemuck::bytes_of(&SkyUniforms {
                            inv_view_proj: Mat4::IDENTITY.to_cols_array_2d(),
                            eye_pos: [0.0; 4],
                            intensity: [1.0; 4],
                            sky_fallback: [0.45, 0.65, 0.95, 1.0],
                            ground_fallback: [0.18, 0.16, 0.14, 1.0],
                            params: [0.0, 0.0, 1.0, 0.0],
                            grad_fog: [0.0; 4],
                            grad_fog_height: [0.0; 4],
                            grad_fog_color: [0.0; 4],
                        }),
                        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    });

                let make_frame_bg = |buf: &wgpu::Buffer, label: &str| {
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some(label),
                        layout: &pipelines.map_full.frame_bgl,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: buf.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::TextureView(&lm_tuple.0),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: wgpu::BindingResource::TextureView(&lm_tuple.1),
                            },
                            wgpu::BindGroupEntry {
                                binding: 3,
                                resource: wgpu::BindingResource::TextureView(&lm_tuple.2),
                            },
                            wgpu::BindGroupEntry {
                                binding: 4,
                                resource: wgpu::BindingResource::TextureView(&sky_tuple.0),
                            },
                            wgpu::BindGroupEntry {
                                binding: 5,
                                resource: wgpu::BindingResource::TextureView(&fallbacks.black_view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 6,
                                resource: wgpu::BindingResource::TextureView(&fallbacks.white_view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 7,
                                resource: wgpu::BindingResource::Sampler(&samp_repeat),
                            },
                            wgpu::BindGroupEntry {
                                binding: 8,
                                resource: wgpu::BindingResource::Sampler(&samp_clamp),
                            },
                            wgpu::BindGroupEntry {
                                binding: 9,
                                resource: wgpu::BindingResource::TextureView(&fallbacks.black_view),
                            },
                        ],
                    })
                };
                let frame_bg = make_frame_bg(&frame_uniform_buf, "map-full-frame-bg");
                let sky_frame_bg = make_frame_bg(&sky_frame_uniform_buf, "sky-full-frame-bg");

                let raw_actor_probes = scene.lighting.actor_probes.as_ref().map(Arc::clone);
                let actor_probes = match raw_actor_probes.as_deref() {
                    Some(probes) => {
                        ActorProbesGpu::upload(gpu, &pipelines.actor_pbr.probes_bgl, probes)
                    }
                    None => ActorProbesGpu::upload(
                        gpu,
                        &pipelines.actor_pbr.probes_bgl,
                        &NativeActorProbes::default(),
                    ),
                };
                let lighting =
                    GpuMapLighting::upload(gpu, &pipelines.map_full, scene, Some(&actor_probes));
                let sky_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("sky-bg"),
                    layout: &pipelines.sky_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: sky_uniform_buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&sky_tuple.0),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(&samp_clamp),
                        },
                    ],
                });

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
                let ambient_ropes =
                    GpuAmbientRopes::upload(gpu, &pipelines.map_full, &scene.ambient);
                let ambient_particles =
                    GpuAmbientParticles::upload(gpu, &pipelines.map_full, &scene.ambient);
                let sky_ambient_ropes = scene.sky.as_ref().and_then(|sky| {
                    GpuAmbientRopes::upload(gpu, &pipelines.map_full, &sky.ambient)
                });
                (
                    tex_cache,
                    vol_cache,
                    lm_tuple,
                    sky_tuple,
                    samp_repeat,
                    samp_clamp,
                    frame_uniform_buf,
                    water_frame_uniform_buf,
                    sky_frame_uniform_buf,
                    sky_uniform_buf,
                    frame_bg,
                    sky_frame_bg,
                    sky_bg,
                    raw_actor_probes,
                    actor_probes,
                    lighting,
                    sky_effects,
                    ambient_ropes,
                    ambient_particles,
                    sky_ambient_ropes,
                )
            },
            || prepare_cpu_scene(scene),
        );
        let (lm_irr_view, lm_dir_view, lm_sh_view, has_lm, has_dir_lm, has_sh_lm, shadow_mask) =
            lm_tuple;
        let (
            sky_cube_view,
            has_sky_cube,
            sky_max_lod,
            backdrop_intensity,
            backdrop_yaw_rad,
            backdrop_shader_rot_rad,
            backdrop_horizon,
            backdrop_gain,
        ) = sky_tuple;

        let mut world_min = Vec3::splat(f32::INFINITY);
        let mut world_max = Vec3::splat(f32::NEG_INFINITY);
        let mut world_batches = Vec::with_capacity(scene.batches.len());
        let mut has_water = false;
        let mut water_bounds = Vec::new();

        let world_mega = super::mega_buffers::MegaBuffers::build(
            device,
            "map-world",
            scene
                .batches
                .iter()
                .zip(packed_world.iter())
                .map(|(b, (v, _, _))| (v.as_slice(), b.indices.as_slice())),
        );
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
                    water_bounds.push((bmin, bmax));
                }
                let (vertex_buffer, index_buffer, first_index, base_vertex) =
                    world_mega.slot(batch_index);
                world_batches.push(GpuBatch {
                    batch_index,
                    order: batch.order,
                    overlay: batch.overlay,
                    vertex_buffer,
                    index_buffer,
                    index_count: batch.indices.len() as u32,
                    first_index,
                    base_vertex,
                    material,
                });
            }
        }
        if !world_min.is_finite() {
            world_min = Vec3::splat(-512.0);
            world_max = Vec3::splat(512.0);
        }

        world_batches.sort_by_key(|b| {
            (
                extended_bucket_sort_key(b.material.bucket),
                b.overlay,
                b.order,
            )
        });

        // 3D Skybox batches.
        let mut sky_batches = Vec::new();
        let mut sky_ref_world = None;
        if let Some(sky) = &scene.sky {
            sky_ref_world = Some((source_to_world(sky.reference), sky.camera));
            let sky_mega = super::mega_buffers::MegaBuffers::build(
                device,
                "map-sky",
                sky.batches
                    .iter()
                    .zip(packed_sky.iter())
                    .map(|(b, (v, _, _))| (v.as_slice(), b.indices.as_slice())),
            );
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
                    let (vertex_buffer, index_buffer, first_index, base_vertex) =
                        sky_mega.slot(batch_index);
                    sky_batches.push(GpuBatch {
                        batch_index,
                        order: batch.order,
                        overlay: batch.overlay,
                        vertex_buffer,
                        index_buffer,
                        index_count: batch.indices.len() as u32,
                        first_index,
                        base_vertex,
                        material,
                    });
                }
            }
            sky_batches.sort_by_key(|b| {
                (
                    extended_bucket_sort_key(b.material.bucket),
                    b.overlay,
                    b.order,
                )
            });
        }

        // Dynamic props (doors / breakables).
        let dynamic_props =
            upload_dynamic_props(gpu, pipelines, scene, &mut tex_cache, &mut vol_cache);

        let sun_dir = source_dir_to_world(scene.lighting.sun_direction);
        let sun_color = Vec3::from_array(scene.lighting.sun_color);
        let (sky_sun_dir, sky_sun_color) = scene.sky.as_ref().map_or((sun_dir, sun_color), |sky| {
            (
                source_dir_to_world(sky.sun_direction),
                Vec3::from_array(sky.sun_color),
            )
        });
        let sky_horizon_fog_dist = scene
            .lighting
            .fog
            .gradient
            .filter(|g| g.enabled && g.max_opacity > 0.0)
            .map_or(0.0, |g| g.end.max(0.0));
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
            sky_sun_dir,
            sky_sun_color,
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
            post_volumes: scene.lighting.post_volumes.clone(),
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
            sky_ambient_ropes,
            sky_horizon_fog_dist,
            ambient_ropes,
            ambient_particles,
            visibility,
            collision_bvh,
            world_batches,
            sky_batches,
            dynamic_props,
            has_water,
            water_bounds,
            water_in_view: has_water,
            upload_ms,
        }
    }
}
