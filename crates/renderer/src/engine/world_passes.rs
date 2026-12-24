//! Per-viewport world graph resources and authored inputs not present in replay snapshots.

use std::sync::{Mutex, OnceLock};

use glam::{Mat4, Vec3, Vec4};
use wgpu::{Device, TextureView};

use crate::{
    camera::CameraMatrices,
    decals_gpu::{
        CharacterDecalMesh, CharacterDecalParams, CharacterDecalProjector, ReconstructNormalsParams,
    },
    map_gpu::GpuMapScene,
    map_lighting_gpu::{
        CLUSTER_COUNT, CLUSTER_MAX_LIGHTS, CLUSTER_X, CLUSTER_Y, CLUSTER_Z, CullCategoryGpu,
        CullItemGpu, DepthBinCullParamsGpu, GpuLightCullBits, GpuLocalLight, LightingUniforms,
        MAX_ACTIVE_LOCAL_LIGHTS, TileCullParamsGpu, pack_sphere_cull_item,
    },
    pipelines::HDR_FORMAT,
    post_gpu::{OpaqueRefractDraw, OpaqueRefractPass, SkyOccluderDraw, SkyOccluderPass},
    smoke_gpu::{ParticleShadowParams, ParticleShadowSystem},
    viewmodel_gpu::FirstPersonLegsPass,
    volumetric_fog_gpu::{VolumetricFogParams, VolumetricFogPass},
    water_hooks_gpu::{WaterHooksPass, WaterSmokeDepthParams},
};

use super::{NativeSceneEngine, types::ApertureRect};

/// Particle atlas and matching screen visibility inputs. The voxel atlas is not a depth map.
#[derive(Debug)]
pub struct ParticleCasters<'a> {
    pub collect: &'a ParticleShadowParams,
    pub atlas: &'a TextureView,
    pub comparison: &'a wgpu::Sampler,
    pub depth_numerator: f32,
    pub distance_fade: [f32; 2],
    pub sao: &'a TextureView,
    pub cones: &'a TextureView,
    pub proxy_depth: &'a TextureView,
}

/// One projection into an actor's UV2 atlas. Previous and destination views must be distinct.
#[derive(Debug)]
pub struct CharacterDecalDraw<'a> {
    pub params: CharacterDecalParams,
    pub mesh: CharacterDecalMesh<'a>,
    pub texture: &'a TextureView,
    pub previous: Option<&'a TextureView>,
    pub heightfield: &'a TextureView,
    pub normals: &'a TextureView,
}

/// Current reflection-view MBOIT and log depth surfaces, not scene Z or smoke density.
#[derive(Debug)]
pub struct WaterSmoke<'a> {
    pub params: WaterSmokeDepthParams,
    pub zeroth_moment: &'a TextureView,
    pub blue_noise: &'a TextureView,
    pub half: &'a TextureView,
    pub quarter: &'a TextureView,
}

#[derive(Debug, Default)]
pub struct WorldFrameInputs<'a> {
    pub particles: Option<ParticleCasters<'a>>,
    pub sky_occluders: &'a [SkyOccluderDraw<'a>],
    pub refractors: &'a [OpaqueRefractDraw<'a>],
    pub character_decals: &'a [CharacterDecalDraw<'a>],
    pub water_smoke: Option<WaterSmoke<'a>>,
    /// Override the POV leg fade distance in Source units. By default it follows eye pitch.
    pub legs_fade: Option<f32>,
    pub disable_legs_distortion: bool,
}

impl NativeSceneEngine {
    /// Render with frame-local GPU draws supplied alongside the viewport's replay data.
    pub fn render_frame_packet_with_world_inputs(
        &mut self,
        viewport: &str,
        width: u32,
        height: u32,
        dt: f32,
        inputs: &WorldFrameInputs<'_>,
    ) -> Vec<u8> {
        let (encoder, w, h, start, encode_start, marks) =
            self.encode_world_frame(viewport, width, height, dt, false, inputs);
        self.finish_frame_readback(encoder, viewport, w, h, start, encode_start, &marks)
    }
}

pub(super) struct WorldFramePasses {
    pub(super) render_size: wgpu::Extent3d,
    pub(super) sample_count: u32,
    pub(super) lights: OnceLock<GpuLightCullBits>,
    pub(super) clusters: OnceLock<Mutex<ClusterBuffers>>,
    pub(super) fog: Mutex<Option<VolumetricFogPass>>,
    pub(super) particles: Mutex<Option<ParticleShadowSystem>>,
    pub(super) legs: OnceLock<FirstPersonLegsPass>,
    pub(super) sky: OnceLock<SkyOccluderPass>,
    pub(super) sky_layer: OnceLock<SkyLayer>,
    pub(super) refract: OnceLock<OpaqueRefractPass>,
    // Each projector owns one queue-written UBO. Concurrent draws in a submission need distinct UBOs.
    pub(super) decals: Mutex<Vec<CharacterDecalProjector>>,
    pub(super) water: Mutex<Option<WaterHooksPass>>,
}

impl WorldFramePasses {
    pub(super) fn new(size: wgpu::Extent3d, samples: u32) -> Self {
        Self {
            render_size: size,
            sample_count: samples,
            lights: OnceLock::new(),
            clusters: OnceLock::new(),
            fog: Mutex::new(None),
            particles: Mutex::new(None),
            legs: OnceLock::new(),
            sky: OnceLock::new(),
            sky_layer: OnceLock::new(),
            refract: OnceLock::new(),
            decals: Mutex::new(Vec::new()),
            water: Mutex::new(None),
        }
    }
}

pub(super) fn reconstruction(
    cam: &CameraMatrices,
    aperture: ApertureRect,
) -> ReconstructNormalsParams {
    // The fullscreen shaders interpolate over the entire target, including the aperture bars.
    let [left, top, right, bottom] = aperture.uv;
    let scale = Vec3::new(right - left, bottom - top, 1.0);
    let offset = Vec3::new(left + right - 1.0, 1.0 - top - bottom, 0.0);
    let inv_view_proj =
        cam.view_proj.inverse() * Mat4::from_scale(scale.recip()) * Mat4::from_translation(-offset);
    // perspective_rh: ndc_z = -proj[2].z + proj[3].z / linear_z.
    let z = cam.proj.w_axis.z.recip();
    ReconstructNormalsParams {
        inv_view_proj,
        eye_pos: cam.eye,
        cam_forward: cam.forward,
        depth_range: [0.0, 1.0],
        proj_zw: [z, cam.proj.z_axis.z * z],
    }
}

pub(super) fn gradient_fog(
    u: &LightingUniforms,
    view: &ReconstructNormalsParams,
) -> VolumetricFogParams {
    let [bias, slope, opacity, exponent] = u.grad_fog;
    let [r, g, b, origin] = u.grad_fog_color;
    let [height_bias, height_slope, height_exp, scale] = u.grad_fog_height;
    let (hb, hs, he, limit, sign) = if height_exp > 0.0 {
        let hb = height_bias + height_slope * origin;
        let hs = height_slope * scale;
        (hb, hs, height_exp, hb / hs.abs(), -hs.signum())
    } else {
        // No height ramp: constant unit transmittance factor and an unconditional height gate.
        (1.0, 0.0, 1.0, 1.0, 0.0)
    };
    let source = Mat4::from_cols(Vec4::X, Vec4::Z, -Vec4::Y, Vec4::W);
    VolumetricFogParams {
        inv_view_proj: (source * view.inv_view_proj).to_cols_array_2d(),
        camera_pos_enabled: (source * view.eye_pos.extend(1.0)).to_array(),
        start_inv_range: [bias, hb, slope * scale, hs],
        exponents: [exponent, he, 0.0, 0.0],
        fog_color_max: [r, g, b, opacity],
        cull_params: [(-bias / (slope * scale)).max(0.0).powi(2), limit, sign, 0.0],
    }
}

// GpuMapLighting publishes ranked slots only in local_lights_buf. Gather the authored
// bounds by weight_pad.z, then pack the intersection in the existing binding-15 ABI.
const CLUSTER_IO: &str = r"
struct Light { fields: array<vec4f, LIGHT_FIELDS>, weight_pad: vec4f }
struct Item { header: vec4u, bounds: vec4f, depth: vec4f, conic: array<vec4f, 2> }
@group(0) @binding(0) var<storage, read> ranked: array<Light>;
@group(0) @binding(1) var<storage, read> authored: array<Item>;
@group(0) @binding(2) var<storage, read_write> items: array<Item>;
@group(0) @binding(3) var<storage, read_write> planes: array<vec4f>;

@compute @workgroup_size(1)
fn gather(@builtin(global_invocation_id) id: vec3u) {
    let slot = id.x;
    let weight = ranked[slot].weight_pad;
    var item = authored[u32(weight.z)];
    if (weight.x <= 0.0) { item.depth.y = -1.0; }
    let base = slot * 4u;
    item.header = vec4u(base, 0, 4, 0);
    items[slot] = item;
    planes[base] = vec4f(1, 0, -item.bounds.x, 0);
    planes[base+1] = vec4f(-1, 0, item.bounds.z, 0);
    planes[base+2] = vec4f(0, 1, -item.bounds.y, 0);
    planes[base+3] = vec4f(0, -1, item.bounds.w, 0);
}

@group(0) @binding(0) var<storage, read> tiles: array<u32>;
@group(0) @binding(1) var<storage, read> bins: array<u32>;
@group(0) @binding(2) var<storage, read_write> grid: array<vec4u>;

@compute @workgroup_size(GRID_X)
fn pack(@builtin(global_invocation_id) id: vec3u, @builtin(num_workgroups) groups: vec3u) {
    let tile = id.y * GRID_X + id.x;
    var cell = vec4u(0xffffffffu);
    var k = 0u;
    for (var i = 0u; i < WORDS; i++) {
        var mask = tiles[tile * WORDS + i] & bins[id.z * WORDS + i];
        while (mask != 0u && k < CELL_CAP) {
            let slot = i * 32u + countTrailingZeros(mask);
            let shift = (k % 4u) * 8u;
            // FXC cannot dynamically address a vector component for writes.
            let updated = (cell & vec4u(~(255u << shift))) | vec4u(slot << shift);
            cell = select(cell, updated, vec4u(0u, 1u, 2u, 3u) == vec4u(k / 4u));
            mask &= mask - 1u;
            k++;
        }
    }
    grid[id.z * GRID_X * groups.y + tile] = cell;
}
";

type ClusterCacheKey = (u64, u64, usize, [u32; 3], [[u32; 4]; 4], [u32; 4]);

pub(super) struct ClusterBuffers {
    gather: wgpu::ComputePipeline,
    pack: wgpu::ComputePipeline,
    pack_bg: wgpu::BindGroup,
    authored_buf: Option<wgpu::Buffer>,
    authored_cap: usize,
    gather_bg: Option<(u64, usize, wgpu::BindGroup)>,
    all_scratch: Vec<CullItemGpu>,
    last_key: Option<ClusterCacheKey>,
    pub(super) items: wgpu::Buffer,
    pub(super) planes: wgpu::Buffer,
    pub(super) tiles: wgpu::Buffer,
    pub(super) bins: wgpu::Buffer,
    grid: wgpu::Buffer,
}

impl ClusterBuffers {
    pub(super) fn new(device: &Device, cache: Option<&wgpu::PipelineCache>) -> Self {
        let src = format!(
            "const WORDS = {WORDS}u; const LIGHT_FIELDS = {}u; const GRID_X = {CLUSTER_X}u; const CELL_CAP = {CLUSTER_MAX_LIGHTS}u;\n{CLUSTER_IO}",
            std::mem::offset_of!(GpuLocalLight, weight_pad) / size_of::<[f32; 4]>()
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cluster-slot-io"),
            source: wgpu::ShaderSource::Wgsl(src.into()),
        });
        let pipe = |entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: None,
                module: &shader,
                entry_point: Some(entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache,
            })
        };
        let buffer = |label, bytes: usize| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: bytes as u64,
                mapped_at_creation: false,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            })
        };
        let stride = WORDS as usize * size_of::<u32>();
        let gather = pipe("gather");
        let pack = pipe("pack");
        let items = buffer(
            "active-items",
            MAX_ACTIVE_LOCAL_LIGHTS * size_of::<CullItemGpu>(),
        );
        let planes = buffer(
            "active-planes",
            MAX_ACTIVE_LOCAL_LIGHTS * size_of::<[[f32; 4]; 4]>(),
        );
        let tiles = buffer("light-tiles", CLUSTER_X * CLUSTER_Y * stride);
        let bins = buffer("light-bins", CLUSTER_Z * stride);
        let grid = buffer("cluster-slots", CLUSTER_COUNT * size_of::<[u32; 4]>());
        let pack_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cluster-pack-bg"),
            layout: &pack.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: tiles.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: bins.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: grid.as_entire_binding(),
                },
            ],
        });
        Self {
            gather,
            pack,
            pack_bg,
            authored_buf: None,
            authored_cap: 0,
            gather_bg: None,
            all_scratch: Vec::new(),
            last_key: None,
            items,
            planes,
            tiles,
            bins,
            grid,
        }
    }

    pub(super) fn is_up_to_date(&self, map: &GpuMapScene, eye: Vec3) -> bool {
        self.last_key == Some(cluster_cache_key(map, eye))
    }

    pub(super) fn gather(
        &mut self,
        device: &Device,
        queue: &wgpu::Queue,
        enc: &mut wgpu::CommandEncoder,
        map: &GpuMapScene,
        eye: Vec3,
    ) -> (TileCullParamsGpu, DepthBinCullParamsGpu, u32) {
        let lighting = &map.lighting;
        let u = &lighting.uniforms;
        let view = Mat4::from_cols_array_2d(&u.cluster_view_proj);
        self.all_scratch.clear();
        self.all_scratch.reserve(map.light_bounds_cache.len());
        let inv_near = 1.0 / u.cluster_params[0];
        let log_scale = u.cluster_params[1];
        for &(center, radius) in &map.light_bounds_cache {
            let item = if let Some(mut item) = pack_sphere_cull_item(view, center, radius) {
                // Match LightClusterGrid's inclusive floor-and-clamp. Use bin centers so the
                // shader's inclusive depth intervals don't also include an adjacent slice.
                let nx = CLUSTER_X as f32;
                let ny = CLUSTER_Y as f32;
                item.bounds_min_xy = [
                    ((item.bounds_min_xy[0] * 0.5 + 0.5) * nx)
                        .floor()
                        .clamp(0.0, nx - 1.0),
                    ((item.bounds_min_xy[1] * 0.5 + 0.5) * ny)
                        .floor()
                        .clamp(0.0, ny - 1.0),
                ];
                item.bounds_max_xy = [
                    ((item.bounds_max_xy[0] * 0.5 + 0.5) * nx)
                        .floor()
                        .clamp(0.0, nx - 1.0),
                    ((item.bounds_max_xy[1] * 0.5 + 0.5) * ny)
                        .floor()
                        .clamp(0.0, ny - 1.0),
                ];
                let slice = |w: f32| {
                    ((w * inv_near).ln() * log_scale)
                        .floor()
                        .clamp(0.0, (CLUSTER_Z - 1) as f32)
                        + 0.5
                };
                item.depth_min = slice(item.depth_min);
                item.depth_max = slice(item.depth_max);
                item
            } else {
                CullItemGpu {
                    depth_max: -1.0,
                    ..Default::default()
                }
            };
            self.all_scratch.push(item);
        }
        let needed = self.all_scratch.len().max(1);
        if needed > self.authored_cap || self.authored_buf.is_none() {
            let cap = needed.next_power_of_two();
            self.authored_buf = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("authored-light-items"),
                size: (cap * size_of::<CullItemGpu>()) as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.authored_cap = cap;
            self.gather_bg = None;
        }
        let authored_buf = self.authored_buf.as_ref().expect("authored buffer");
        if !self.all_scratch.is_empty() {
            queue.write_buffer(authored_buf, 0, bytemuck::cast_slice(&self.all_scratch));
        }
        let bg_valid = self.gather_bg.as_ref().is_some_and(|(map_gen, cap, _)| {
            *map_gen == map.generation && *cap == self.authored_cap
        });
        if !bg_valid {
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("cluster-gather-bg"),
                layout: &self.gather.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: lighting.local_lights_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: authored_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: self.items.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: self.planes.as_entire_binding(),
                    },
                ],
            });
            self.gather_bg = Some((map.generation, self.authored_cap, bg));
        }
        let count = lighting.active_local_light_count as u32;
        let (_, _, gather_bg) = self.gather_bg.as_ref().expect("gather bg");
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&self.gather);
            pass.set_bind_group(0, gather_bg, &[]);
            pass.dispatch_workgroups(count, 1, 1);
        }
        self.last_key = Some(cluster_cache_key(map, eye));
        let words = WORDS;
        let mut categories = [CullCategoryGpu::default(); 3];
        categories[0] = CullCategoryGpu {
            words_per_entry: words,
            item_end: count,
            ..Default::default()
        };
        let group_offsets = [0, words, words, 0];
        let tile = TileCullParamsGpu {
            tile_count_x: CLUSTER_X as u32,
            tile_count_y: CLUSTER_Y as u32,
            tile_step: [1.0; 2],
            categories,
            group_offsets,
            ..Default::default()
        };
        let depth = DepthBinCullParamsGpu {
            bin_count: CLUSTER_Z as u32,
            depth_step: 1.0,
            categories,
            group_offsets,
            ..Default::default()
        };
        (tile, depth, words)
    }

    pub(super) fn publish(&self, enc: &mut wgpu::CommandEncoder, dst: &wgpu::Buffer) {
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&self.pack);
            pass.set_bind_group(0, &self.pack_bg, &[]);
            pass.dispatch_workgroups(1, CLUSTER_Y as u32, CLUSTER_Z as u32);
        }
        enc.copy_buffer_to_buffer(&self.grid, 0, dst, 0, self.grid.size());
    }
}

fn cluster_cache_key(map: &GpuMapScene, eye: Vec3) -> ClusterCacheKey {
    let u = &map.lighting.uniforms;
    (
        map.generation,
        map.cull_epoch,
        map.lighting.active_local_light_count,
        [eye.x.to_bits(), eye.y.to_bits(), eye.z.to_bits()],
        u.cluster_view_proj.map(|col| col.map(f32::to_bits)),
        u.cluster_params.map(f32::to_bits),
    )
}

const WORDS: u32 = (MAX_ACTIVE_LOCAL_LIGHTS as u32).div_ceil(u32::BITS);

/// The backdrop's Always test and the sky effects' no-depth variants must never
/// overwrite foreground. Present the isolated sky at far Z, retaining MSAA coverage.
pub(super) struct SkyLayer {
    pub(super) hdr: TextureView,
    pub(super) pipeline: wgpu::RenderPipeline,
    pub(super) group: wgpu::BindGroup,
}

impl SkyLayer {
    pub(super) fn new(
        device: &Device,
        scene: &wgpu::Texture,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let hdr = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("sky-layer"),
                size: scene.size(),
                sample_count: scene.sample_count(),
                mip_level_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: scene.format(),
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sky-at-far-depth"), source: wgpu::ShaderSource::Wgsl(r"
                @vertex fn vs(@builtin(vertex_index) i:u32) -> @builtin(position) vec4f {
                    return vec4f(array(vec2f(-1,-1), vec2f(3,-1), vec2f(-1,3))[i], 1, 1);
                }
                @group(0) @binding(0) var sky: texture_2d<f32>;
                @group(0) @binding(0) var ms: texture_multisampled_2d<f32>;
                @fragment fn fs(@builtin(position) p:vec4f) -> @location(0) vec4f {
                    return textureLoad(sky, vec2i(p.xy), 0);
                }
                @fragment fn fs_ms(@builtin(position) p:vec4f, @builtin(sample_index) s:u32) -> @location(0) vec4f {
                    return textureLoad(ms, vec2i(p.xy), i32(s));
                }
            ".into()),
        });
        let count = scene.sample_count();
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sky-at-far-depth"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(if count > 1 { "fs_ms" } else { "fs" }),
                targets: &[Some(HDR_FORMAT.into())],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: crate::pipelines::DEPTH_FORMAT,
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                depth_write_enabled: Some(false),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count,
                ..Default::default()
            },
            multiview_mask: None,
            cache,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sky-layer"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&hdr),
            }],
        });
        Self {
            hdr,
            pipeline,
            group,
        }
    }
}

#[test]
fn engine_world_publishes_ranked_clusters_and_resolved_targets() {
    use crate::camera::source_to_world;
    use crate::map_lighting_gpu::{LightClusterGrid, fallback_native_lighting};
    use vibe_cs_source_assets::{NativeLocalLight, NativeLocalLightKind, NativeLocalLightShape};
    let mut engine = NativeSceneEngine::new_headless(None).unwrap();
    let mut lighting = fallback_native_lighting();
    lighting.fog.gradient = Some(vibe_cs_source_assets::NativeFogLayer {
        enabled: true,
        start: 0.0,
        end: 256.0,
        max_opacity: 1.0,
        color: [1.0; 3],
        height: None,
        exponent: 1.0,
        lod: 0.0,
    });
    lighting.baked_local_lights = (0..33)
        .map(|i| NativeLocalLight {
            kind: NativeLocalLightKind::Omni,
            position: [i as f32 - 16.0, 64.0, 0.0],
            direction: [0.0, 0.0, -1.0],
            right: [1.0, 0.0, 0.0],
            up: [0.0, 1.0, 0.0],
            color: [1.0; 3],
            lumens: None,
            range: 4.0,
            falloff: [1.0, 0.0, 0.0],
            shape_size: NativeLocalLightShape {
                width: 0.0,
                height: 0.0,
                inverse_near: 0.0,
                shear: [0.0; 2],
                soft_x: 0.0,
                soft_y: 0.0,
                skirt: 0.0,
                skirt_near: 0.0,
                roundness: 0.0,
                inner_angle: 180.0,
                outer_angle: 180.0,
                angle_segment_half_length: 0.0,
            },
            baked_shadow_index: None,
            min_roughness: 0.0,
            distance_fade: None,
            priority: Some(i),
            dynamic_shadows: false,
            shadow_map_size: None,
            render_diffuse: true,
            render_specular: true,
            illumination: None,
            cookie: None,
            cookie_texture: None,
        })
        .collect();
    let scene = vibe_cs_source_assets::NativeMapScene {
        shot_geometry: std::sync::Arc::default(),
        textures: vec![],
        foliage_volumes: vec![],
        materials: vec![],
        batches: vec![],
        visibility: None,
        dynamic_props: vec![],
        lighting,
        sky: None,
        backdrop: None,
        ambient: vibe_cs_source_assets::NativeAmbient::default(),
        report: vibe_cs_source_assets::MapSceneReport::default(),
    };
    engine.load_map_scene("test".into(), &scene);
    let map = engine.map.as_mut().unwrap();
    map.has_water = true;
    map.water_bounds
        .push((Vec3::splat(-128.0), Vec3::splat(128.0)));
    let id = "world";
    engine.ensure_viewport(id).camera.eye_override = Some(crate::camera::EyeOverride {
        eye: Vec3::ZERO,
        target: Vec3::NEG_Z,
        up: Vec3::Y,
        fov_y_deg: 90.0,
    });
    for samples in [1, 4] {
        engine.session_mut(id).quality.msaa_samples = samples;
        let (mut encoder, ..) = engine.encode_full_frame_for(id, 64, 64, 0.0);
        let map = engine.map.as_ref().unwrap();
        assert_eq!(map.lighting.active_local_light_count, 33);
        let world = &engine.sessions[id].targets.as_ref().unwrap().world_passes;
        assert!(
            world
                .water
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .water_depth_copy_view()
                .is_some()
        );
        assert!(
            world
                .fog
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .fog_view()
                .is_some()
        );
        let clusters = world.clusters.get().unwrap().lock().unwrap();
        let grid = &clusters.grid;
        let read = engine.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: grid.size(),
            mapped_at_creation: false,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        });
        encoder
            .tail
            .copy_buffer_to_buffer(grid, 0, &read, 0, grid.size());
        drop(clusters);
        engine.gpu.queue.submit(encoder.finish());
        read.slice(..)
            .map_async(wgpu::MapMode::Read, |r| r.unwrap());
        engine
            .gpu
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .unwrap();
        let mut reference = LightClusterGrid::default();
        reference.build(
            Mat4::from_cols_array_2d(&map.lighting.uniforms.cluster_view_proj),
            map.baked_local_lights
                .iter()
                .rev()
                .enumerate()
                .map(|(i, l)| (i, source_to_world(l.position), l.range)),
        );
        let mapped = read.slice(..).get_mapped_range().unwrap();
        let cells: &[[u32; 4]] = bytemuck::cast_slice(&mapped);
        for (actual, expected) in cells.iter().zip(&reference.cells) {
            assert_eq!(actual, expected);
        }
    }

    // Multi-viewport regression: switching Viewport A -> Viewport B -> Viewport A must invalidate
    // Viewport A's per-viewport cluster cache via `map.cull_epoch` so shared `light_clusters_buf`
    // is never left stale after Viewport B rendered from another camera.
    let id_b = "world_b";
    engine.ensure_viewport(id_b).camera.eye_override = Some(crate::camera::EyeOverride {
        eye: Vec3::new(0.0, 0.0, 256.0),
        target: Vec3::new(0.0, 0.0, 255.0),
        up: Vec3::Y,
        fov_y_deg: 90.0,
    });
    engine.session_mut(id_b).quality.msaa_samples = 1;
    let epoch_before_b = engine.map.as_ref().unwrap().cull_epoch;
    let (enc_b, ..) = engine.encode_full_frame_for(id_b, 64, 64, 0.0);
    engine.gpu.queue.submit(enc_b.finish());
    let epoch_after_b = engine.map.as_ref().unwrap().cull_epoch;
    assert!(epoch_after_b > epoch_before_b);
    let world_a = &engine.sessions[id].targets.as_ref().unwrap().world_passes;
    assert!(
        !world_a
            .clusters
            .get()
            .unwrap()
            .lock()
            .unwrap()
            .is_up_to_date(engine.map.as_ref().unwrap(), Vec3::ZERO),
        "Viewport A cluster cache must invalidate when Viewport B bumps map.cull_epoch"
    );
    let (enc_a2, ..) = engine.encode_full_frame_for(id, 64, 64, 0.0);
    engine.gpu.queue.submit(enc_a2.finish());
    let world_a = &engine.sessions[id].targets.as_ref().unwrap().world_passes;
    assert!(
        world_a
            .clusters
            .get()
            .unwrap()
            .lock()
            .unwrap()
            .is_up_to_date(engine.map.as_ref().unwrap(), Vec3::ZERO)
    );
}
