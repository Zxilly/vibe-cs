use bytemuck::Zeroable;
use glam::{Mat4, Vec3};
use vibe_cs_source_assets::{NativeBackdrop, NativeLighting, NativeMapScene, NativeSky};
use wgpu::util::DeviceExt;

use crate::{
    actor_probes_gpu::{ActorProbesGpu, create_actor_probes_bgl},
    gpu::GpuContext,
    map_gpu::upload_fallback_textures,
};

use super::{
    CLUSTER_COUNT, GpuLocalLight, LightClusterGrid, LightingUniforms, MAX_ACTIVE_LOCAL_LIGHTS,
    MapFullPipelines, extract_frustum_planes,
    ibl::{upload_bc6h_cube, upload_brdf_lut, upload_local_ibl},
    local_lights::{build_lighting_uniforms, upload_local_lights_and_cookies},
    smooth_unit,
};

// 鈹€鈹€ GpuMapLighting (Local IBL + Baked Local Lights + Fog + Wet Weather) 鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€

pub(super) struct CachedLocalLight {
    pub(super) packed: GpuLocalLight,
    pub(super) center_world: Vec3,
    pub(super) radius: f32,
    pub(super) position_world: Vec3,
    pub(super) range: f32,
    pub(super) distance_fade: Option<[f32; 2]>,
    pub(super) priority: i32,
}

/// GPU resources for Source 2 local IBL reflections, baked local lights, gradient/cubemap fog,
/// and wet weather, bound at `@group(2)` in `map_full.wgsl`.
pub struct GpuMapLighting {
    pub uniforms: LightingUniforms,
    pub uniform_buf: wgpu::Buffer,
    pub sky_uniform_buf: wgpu::Buffer,
    pub local_lights_buf: wgpu::Buffer,
    /// Froxel cluster grid (`array<vec4<u32>, CLUSTER_COUNT>` of byte-packed light slots).
    pub light_clusters_buf: wgpu::Buffer,
    pub lighting_bg: wgpu::BindGroup,
    pub sky_lighting_bg: wgpu::BindGroup,
    pub has_local_ibl: bool,
    pub has_brdf_lut: bool,
    pub probe_count: usize,
    pub total_local_lights: usize,
    pub active_local_light_count: usize,
    all_lights: Vec<CachedLocalLight>,
    active_scratch: Box<[GpuLocalLight]>,
    cluster_grid: LightClusterGrid,
}

impl std::fmt::Debug for GpuMapLighting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuMapLighting")
            .field("has_local_ibl", &self.has_local_ibl)
            .field("has_brdf_lut", &self.has_brdf_lut)
            .field("probe_count", &self.probe_count)
            .field("total_local_lights", &self.total_local_lights)
            .field("active_local_light_count", &self.active_local_light_count)
            .finish_non_exhaustive()
    }
}

/// Map vertices already include the atlas scale. Recover the original
/// `R16G16_UNORM` codes before hashing, without shifting the sampled UVs.
pub(super) fn lightmap_hash_scale(uv_scale: [f32; 2]) -> [f32; 2] {
    uv_scale.map(|scale| f32::from(u16::MAX) / scale)
}

impl GpuMapLighting {
    /// Uploads all lighting, local IBL, BRDF LUT, local lights + cookies, fog, and wet weather
    /// resources from [`NativeMapScene`] directly to the GPU.
    pub fn upload(
        gpu: &GpuContext,
        pipelines: &MapFullPipelines,
        scene: &NativeMapScene,
        probes: Option<&ActorProbesGpu>,
    ) -> Self {
        Self::upload_parts(
            gpu,
            pipelines,
            &scene.lighting,
            scene.backdrop.as_ref(),
            scene.sky.as_ref(),
            probes,
        )
    }

    pub fn upload_parts(
        gpu: &GpuContext,
        pipelines: &MapFullPipelines,
        lighting: &NativeLighting,
        backdrop: Option<&NativeBackdrop>,
        sky: Option<&NativeSky>,
        probes: Option<&ActorProbesGpu>,
    ) -> Self {
        let device = &gpu.device;
        // Placeholder probes (box_count = 0, no grid) keep the bind group valid without a map.
        let placeholder_probes;
        let probes = if let Some(p) = probes {
            p
        } else {
            placeholder_probes = ActorProbesGpu::empty(gpu, &create_actor_probes_bgl(device));
            &placeholder_probes
        };
        let queue = &gpu.queue;
        let fallbacks = upload_fallback_textures(device, queue);

        // 1. Local IBL (octahedral Rgb9e5Ufloat mip atlas + 3D Rg32Uint lookup grid + OBB probes)
        let (ibl_atlas_view, ibl_grid_view, probe_indices_buf, probes_buf, ibl_meta) =
            upload_local_ibl(device, queue, lighting.local_ibl.as_ref());

        // 2. Environment BRDF LUT (RG16F)
        let brdf_src = lighting.environment_brdf.as_ref().or_else(|| {
            lighting
                .local_ibl
                .as_ref()
                .and_then(|ibl| ibl.environment_brdf.as_ref())
        });
        let (brdf_view, has_brdf_lut) = upload_brdf_lut(device, queue, brdf_src);

        // 3. Baked Local Lights + 2D Array Cookie Texture
        let (all_lights, cookies_view) =
            upload_local_lights_and_cookies(device, queue, &lighting.baked_local_lights);
        let mut active_scratch =
            vec![GpuLocalLight::zeroed(); MAX_ACTIVE_LOCAL_LIGHTS].into_boxed_slice();
        let initial_count = all_lights.len().min(MAX_ACTIVE_LOCAL_LIGHTS);
        for (slot, (idx, src)) in active_scratch
            .iter_mut()
            .zip(all_lights.iter().enumerate().take(initial_count))
        {
            let mut packed = src.packed;
            packed.weight_pad[2] = idx as f32;
            *slot = packed;
        }
        let local_lights_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("map-local-lights-ssbo"),
            contents: bytemuck::cast_slice(&active_scratch),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });
        let cluster_grid = LightClusterGrid::default();
        let light_clusters_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("map-light-clusters-ubo"),
            contents: bytemuck::cast_slice(&cluster_grid.cells),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        // 4. World & Sky Fog Cubemaps + Uniforms
        let world_fog_cube = lighting
            .fog
            .fog_backdrop
            .as_ref()
            .or(backdrop)
            .and_then(|bd| upload_bc6h_cube(device, queue, bd, gpu.has_bc_compression));
        let has_world_fog_cube = world_fog_cube.is_some();
        let world_fog_cube_view = world_fog_cube.unwrap_or_else(|| fallbacks.cube_view.clone());

        let mut uniforms = build_lighting_uniforms(
            &ibl_meta,
            has_brdf_lut,
            initial_count,
            &lighting.fog,
            lighting.fog.fog_backdrop.as_ref().or(backdrop),
            has_world_fog_cube,
            1.0,
            0.0,
            lighting.wet_weather.as_ref(),
        );
        if let Some(atlas) = &lighting.lightmap {
            uniforms.wet_extra[2..].copy_from_slice(&lightmap_hash_scale(atlas.uv_scale));
        }
        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("map-lighting-uniforms"),
            contents: bytemuck::bytes_of(&uniforms),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let (sky_fog_cube_view, sky_uniforms) = if let Some(sky) = sky {
            let sky_bd = sky
                .fog_backdrop
                .as_ref()
                .or(sky.fog.fog_backdrop.as_ref())
                .or(backdrop);
            let sky_cube =
                sky_bd.and_then(|bd| upload_bc6h_cube(device, queue, bd, gpu.has_bc_compression));
            let has_sky_cube = sky_cube.is_some();
            let view = sky_cube.unwrap_or_else(|| world_fog_cube_view.clone());
            let scale = sky.camera.scale.max(1e-4);
            let sky_ibl_meta = super::ibl::IblMeta {
                has_ibl: false,
                ..ibl_meta
            };
            let sky_u = build_lighting_uniforms(
                &sky_ibl_meta,
                has_brdf_lut,
                0,
                &sky.fog,
                sky_bd,
                has_sky_cube,
                scale,
                sky.reference[2] - sky.camera.origin[2] * scale,
                lighting.wet_weather.as_ref(),
            );
            (view, sky_u)
        } else {
            (world_fog_cube_view.clone(), uniforms)
        };
        let sky_uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("sky-lighting-uniforms"),
            contents: bytemuck::bytes_of(&sky_uniforms),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let make_bg = |label: &str, u_buf: &wgpu::Buffer, fog_view: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &pipelines.lighting_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: u_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&ibl_atlas_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&ibl_grid_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: probe_indices_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: probes_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::TextureView(&brdf_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: local_lights_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: wgpu::BindingResource::TextureView(&cookies_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 8,
                        resource: wgpu::BindingResource::TextureView(fog_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 9,
                        resource: probes.uniform_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 10,
                        resource: probes.boxes_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 11,
                        resource: wgpu::BindingResource::TextureView(&probes.cube_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 12,
                        resource: wgpu::BindingResource::TextureView(&probes.sun_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 13,
                        resource: wgpu::BindingResource::TextureView(&probes.grid_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 14,
                        resource: wgpu::BindingResource::Sampler(&probes.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 15,
                        resource: light_clusters_buf.as_entire_binding(),
                    },
                ],
            })
        };

        let lighting_bg = make_bg("map-lighting-bg", &uniform_buf, &world_fog_cube_view);
        let sky_lighting_bg = make_bg("sky-lighting-bg", &sky_uniform_buf, &sky_fog_cube_view);

        let total_local_lights = all_lights.len();
        Self {
            uniforms,
            uniform_buf,
            sky_uniform_buf,
            local_lights_buf,
            light_clusters_buf,
            lighting_bg,
            sky_lighting_bg,
            has_local_ibl: ibl_meta.has_ibl,
            has_brdf_lut,
            probe_count: ibl_meta.probe_count,
            total_local_lights,
            active_local_light_count: initial_count,
            all_lights,
            active_scratch,
            cluster_grid,
        }
    }

    /// Selects and uploads the top [`MAX_ACTIVE_LOCAL_LIGHTS`] baked local lights ranked by
    /// authored priority, frustum visibility margin, distance fade, and camera proximity, then
    /// bins them into the screen-space froxel cluster grid.
    /// Ranking inputs: authored priority, frustum visibility margin, distance fade, and camera proximity.
    pub fn update_local_lights(
        &mut self,
        queue: &wgpu::Queue,
        camera_world: Vec3,
        view_proj: Mat4,
    ) -> usize {
        const FRUSTUM_MARGIN: f32 = 64.0;
        const PRIORITY_DIST: f32 = 512.0;
        const BUDGET_FEATHER: f32 = 0.15;
        if self.all_lights.is_empty() {
            return 0;
        }
        let planes = extract_frustum_planes(view_proj);

        let mut ranked: Vec<(usize, i32, f32, f32)> = Vec::with_capacity(self.all_lights.len());
        for (idx, lt) in self.all_lights.iter().enumerate() {
            let mut clearance = f32::INFINITY;
            for p in &planes {
                let d = p.x * lt.center_world.x
                    + p.y * lt.center_world.y
                    + p.z * lt.center_world.z
                    + p.w
                    + lt.radius;
                clearance = clearance.min(d);
            }
            let mut vis = if clearance >= 0.0 {
                1.0
            } else {
                smooth_unit(1.0 + clearance / FRUSTUM_MARGIN)
            };
            if vis <= 0.0 {
                continue;
            }
            if let Some([start, end]) = lt.distance_fade {
                let dx = ((camera_world.x - lt.position_world.x).abs() - lt.range).max(0.0);
                let dy = ((camera_world.y - lt.position_world.y).abs() - lt.range).max(0.0);
                let dz = ((camera_world.z - lt.position_world.z).abs() - lt.range).max(0.0);
                let d2 = dx * dx + dy * dy + dz * dz;
                let s2 = start * start;
                let e2 = end * end;
                if d2 >= e2 {
                    continue;
                }
                if d2 > s2 {
                    vis *= (e2 - d2) / (e2 - s2).max(1e-5);
                }
            }
            let dist = lt.center_world.distance(camera_world);
            let score = vis / (1.0 + dist / PRIORITY_DIST);
            ranked.push((idx, lt.priority, score, vis));
        }

        ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.total_cmp(&a.2)));
        let count = ranked.len().min(MAX_ACTIVE_LOCAL_LIGHTS);
        let excluded = ranked.get(count).copied();

        for (slot, &(idx, prio, score, vis)) in ranked.iter().take(count).enumerate() {
            let mut packed = self.all_lights[idx].packed;
            let cutoff = excluded.filter(|e| e.1 == prio).map_or(0.0, |e| e.2);
            let weight = if cutoff <= 0.0 {
                vis
            } else {
                vis * smooth_unit((score / cutoff - 1.0) / BUDGET_FEATHER)
            };
            packed.weight_pad[0] = weight;
            packed.weight_pad[2] = idx as f32;
            self.active_scratch[slot] = packed;
        }

        if count > 0 {
            queue.write_buffer(
                &self.local_lights_buf,
                0,
                bytemuck::cast_slice(&self.active_scratch[..count]),
            );
        }
        let active = &self.active_scratch[..count];
        let all_lights = &self.all_lights;
        self.cluster_grid.build(
            view_proj,
            active
                .iter()
                .enumerate()
                .filter(|(_, lt)| lt.weight_pad[0] > 0.0)
                .map(|(slot, lt)| {
                    let src = &all_lights[lt.weight_pad[2] as usize];
                    (slot, src.center_world, src.radius)
                }),
        );
        debug_assert_eq!(self.cluster_grid.cells.len(), CLUSTER_COUNT);
        queue.write_buffer(
            &self.light_clusters_buf,
            0,
            bytemuck::cast_slice(&self.cluster_grid.cells),
        );
        self.active_local_light_count = count;
        self.uniforms.ibl_flags[3] = count as f32;
        self.uniforms.cluster_view_proj = view_proj.to_cols_array_2d();
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&self.uniforms));
        count
    }
}
