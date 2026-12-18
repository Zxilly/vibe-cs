use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Instant,
};

use bytemuck::Zeroable;
use glam::{Mat4, Vec3, Vec4};
use vibe_cs_source_assets::{
    NativeActorProbes, NativeAlphaMode, NativeBlend, NativeLocalLight, NativeLocalLightKind,
    NativeMapScene, NativeWaterShader,
};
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
    textures::{FallbackViews, enter_fallback_cache, upload_backdrop_cube, upload_texture_2d},
    vertices::{
        CpuScenePrep, extended_bucket_sort_key, is_opaque_or_cutout_bucket, prepare_cpu_scene,
    },
};

/// Precomputes the same world-space culling sphere as `engine/world_passes.rs::light_bounds`.
fn precompute_light_bounds(light: &NativeLocalLight) -> (Vec3, f32) {
    if let Some(planes) = light.illumination {
        let mut center = Vec3::ZERO;
        let mut radius_sq = 0.0;
        for plane in planes {
            let n = Vec4::from_array(plane).truncate();
            let extent_sq = n.length_squared().max(1e-10).recip();
            center -= n * plane[3] * extent_sq;
            radius_sq += extent_sq;
        }
        return (source_to_world(center.to_array()), radius_sq.sqrt());
    }
    let range = light.range.max(1e-3);
    let s = light.shape_size;
    let radius = if light.kind == NativeLocalLightKind::Barn {
        let scale = 1.0 + range * s.inverse_near;
        let x = s.width * 0.5 * scale + s.shear[0].abs();
        let y = s.height * 0.5 * scale + s.shear[1].abs();
        (range * range + x * x + y * y).sqrt()
    } else {
        range
    };
    (source_to_world(light.position), radius)
}

/// Collects all unique `(texture_index, srgb)` pairs referenced by materials used in `scene`
/// so texture uploads overlap with CPU BVH / PVS / vertex-packing work.
fn collect_scene_texture_keys(scene: &NativeMapScene) -> Vec<(usize, bool)> {
    let mut seen_mats = HashSet::with_capacity(scene.materials.len());
    for b in &scene.batches {
        if !b.positions.is_empty() && !b.indices.is_empty() {
            seen_mats.insert(b.material);
        }
    }
    if let Some(sky) = &scene.sky {
        for b in &sky.batches {
            if !b.positions.is_empty() && !b.indices.is_empty() {
                seen_mats.insert(b.material);
            }
        }
    }
    for prop in &scene.dynamic_props {
        for b in &prop.batches {
            if !b.positions.is_empty() && !b.indices.is_empty() {
                seen_mats.insert(b.material);
            }
        }
    }

    let mut seen = HashSet::with_capacity(scene.textures.len());
    let mut keys = Vec::with_capacity(scene.textures.len());
    let mut push = |idx: usize, srgb: bool| {
        if seen.insert((idx, srgb)) {
            keys.push((idx, srgb));
        }
    };

    for mat_idx in seen_mats {
        let Some(mat) = scene.materials.get(mat_idx) else {
            continue;
        };
        let is_mod2x = mat.alpha == NativeAlphaMode::Mod2x;
        let is_multiply = mat.alpha == NativeAlphaMode::Multiply;
        if let Some(i) = mat.texture {
            push(i, !(is_mod2x || is_multiply));
        }
        if let Some(i) = mat.tint_mask {
            push(i, false);
        }
        if let Some(i) = mat.metalness_texture {
            push(i, false);
        }
        if let Some(blend) = &mat.blend {
            match blend {
                NativeBlend::Height { layers, .. } => {
                    if let Some(l0) = layers.first() {
                        push(l0.height, false);
                    }
                    if let Some(l1) = layers.get(1) {
                        push(l1.texture, true);
                        push(l1.height, false);
                    }
                    if let Some(l2) = layers.get(2) {
                        push(l2.texture, true);
                        push(l2.height, false);
                    }
                    if let Some(ov) = mat.blend_color_overlay {
                        push(ov.texture, true);
                    }
                }
                NativeBlend::Mask {
                    layer2,
                    mask_texture,
                    ..
                } => {
                    push(*layer2, true);
                    if let Some(bm) = mat.blend_mask {
                        push(bm.texture, false);
                    } else if let Some(mt) = mask_texture {
                        push(*mt, false);
                    }
                }
                NativeBlend::Decal { texture, .. } => {
                    push(*texture, true);
                }
            }
        }
        if let Some(tt) = mat.two_texture {
            push(tt.texture, true);
        }
        if let Some((ni, ..)) = mat.normal0 {
            push(ni, false);
        }
        if let Some(ni) = mat.normal1 {
            push(ni, false);
        }
        if let Some((ni, ..)) = mat.normal2 {
            push(ni, false);
        }
        if let Some((ai, ..)) = mat.ao0 {
            push(ai, false);
        }
        if let Some((ai, ..)) = mat.ao1 {
            push(ai, false);
        }
        if let Some((ai, ..)) = mat.ao2 {
            push(ai, false);
        }
        if let Some(det) = mat.details.first() {
            if let Some(ci) = det.color {
                push(ci, false);
            }
            if let Some(ni) = det.normal {
                push(ni, false);
            }
            if let Some(mi) = det.mask {
                push(mi, false);
            }
        }
        if let Some(si) = mat.self_illum
            && let Some(mi) = si.mask_texture
        {
            push(mi, true);
        }
        if let Some(gl) = mat.glass
            && let Some(ti) = gl.tint
        {
            push(ti, true);
        }
        if let Some(px) = mat.parallax {
            push(px.mask, false);
            push(px.layers[0].color, true);
            push(px.layers[1].color, true);
        }
        let trans = mat
            .transmissive
            .or_else(|| mat.foliage.as_ref().and_then(|f| f.transmissive));
        if let Some(tr) = trans
            && let Some(ti) = tr.texture
        {
            push(ti, true);
        }
        if let Some(wet) = mat.wetness {
            if let Some(wh) = wet.height {
                push(wh.texture, false);
            }
            push(wet.waves, false);
        }
        if let Some(wat) = &mat.water {
            push(wat.waves, false);
            if let Some(di) = wat.debris {
                push(di, true);
            }
            if let NativeWaterShader::Fancy(f) = wat.shader
                && let Some(ssr) = f.ssr
            {
                push(ssr.blue_noise, false);
            }
        }
    }
    keys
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

        // Overlap CPU-heavy spatial index + parallel direct-mapped vertex packing (BVH, VXVS PVS,
        // world & sky MegaBuffers) with GPU uploads of lightmaps, all map textures, sky backdrop,
        // IBL probes, local lights, and ambient effects.
        let (
            (
                fallbacks,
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
                world_mega,
                world_bounds,
                sky_mega,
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

                let mut tex_cache: HashMap<(usize, bool), wgpu::TextureView> =
                    HashMap::with_capacity(scene.textures.len());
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
                // Pre-upload unique material textures concurrently with CPU BVH/PVS/mega-buffer work.
                for (idx, srgb) in collect_scene_texture_keys(scene) {
                    if tex_cache.contains_key(&(idx, srgb)) {
                        continue;
                    }
                    if let Some(desc) = scene.textures.get(idx)
                        && let Some(view) =
                            upload_texture_2d(device, queue, desc, srgb, gpu.has_bc_compression)
                    {
                        tex_cache.insert((idx, srgb), view);
                    }
                }
                (
                    fallbacks,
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
            || prepare_cpu_scene(device, scene),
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

        let fallback_guard = enter_fallback_cache(&fallbacks);
        let mut world_min = Vec3::splat(f32::INFINITY);
        let mut world_max = Vec3::splat(f32::NEG_INFINITY);
        let mut world_batches = Vec::with_capacity(scene.batches.len());
        let mut has_water = false;
        let mut water_bounds = Vec::new();

        for (batch_index, (batch, (bmin, bmax))) in
            scene.batches.iter().zip(world_bounds).enumerate()
        {
            if batch.positions.is_empty() || batch.indices.is_empty() {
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
        let opaque_end =
            world_batches.partition_point(|b| is_opaque_or_cutout_bucket(b.material.bucket));
        let water_end = opaque_end
            + world_batches[opaque_end..]
                .partition_point(|b| b.material.bucket == ExtendedDrawBucket::Water);

        // 3D Skybox batches.
        let mut sky_batches = Vec::new();
        let mut sky_ref_world = None;
        if let (Some(sky), Some(sky_mega)) = (&scene.sky, sky_mega) {
            sky_ref_world = Some((source_to_world(sky.reference), sky.camera));
            for (batch_index, batch) in sky.batches.iter().enumerate() {
                if batch.positions.is_empty() || batch.indices.is_empty() {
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
        drop(fallback_guard);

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
            light_bounds_cache: scene
                .lighting
                .baked_local_lights
                .iter()
                .map(precompute_light_bounds)
                .collect(),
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
            batch_has_distance_fade: scene
                .batches
                .iter()
                .map(|b| b.distance_fade.is_some())
                .collect(),
            opaque_end,
            water_end,
            sky_batches,
            dynamic_props,
            has_water,
            water_bounds,
            water_in_view: has_water,
            last_cull_key: None,
            cull_epoch: 0,
            upload_ms,
        }
    }
}
