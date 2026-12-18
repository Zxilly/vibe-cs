//! Per-viewport world graph resources and authored inputs not present in replay snapshots.

use std::sync::{Mutex, OnceLock};

use glam::{Mat4, Vec3, Vec4};
use wgpu::{Device, TextureFormat, TextureView, util::DeviceExt};

use crate::{
    camera::{CameraMatrices, source_to_world},
    decals_gpu::{
        CharacterDecalMesh, CharacterDecalParams, CharacterDecalProjector,
        DepthNormalReconstructor, ReconstructNormalsParams,
    },
    map_gpu::GpuMapScene,
    map_lighting_gpu::{
        CLUSTER_COUNT, CLUSTER_MAX_LIGHTS, CLUSTER_X, CLUSTER_Y, CLUSTER_Z, CullCategoryGpu,
        CullItemGpu, DepthBinCullParamsGpu, GpuLightCullBits, GpuLocalLight, LightingUniforms,
        MAX_ACTIVE_LOCAL_LIGHTS, TileCullParamsGpu, pack_sphere_cull_item,
    },
    pipelines::{HDR_FORMAT, PipelineSet},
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
    /// A zero fade threshold disables the shader's optional distance distortion.
    pub legs_fade: f32,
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
    pub(super) lights: GpuLightCullBits,
    pub(super) clusters: OnceLock<ClusterBuffers>,
    pub(super) fog: Mutex<VolumetricFogPass>,
    pub(super) particles: Mutex<ParticleShadowSystem>,
    pub(super) legs: OnceLock<FirstPersonLegsPass>,
    pub(super) sky: SkyOccluderPass,
    pub(super) sky_layer: OnceLock<SkyLayer>,
    pub(super) refract: OpaqueRefractPass,
    // Each projector owns one queue-written UBO. Concurrent draws in a submission need distinct UBOs.
    pub(super) decals: Mutex<Vec<CharacterDecalProjector>>,
    pub(super) reconstruct: DepthNormalReconstructor,
    pub(super) linear_depth: TextureView,
    pub(super) normals: TextureView,
    pub(super) water: Mutex<WaterHooksPass>,
}

impl WorldFramePasses {
    pub(super) fn new(
        device: &Device,
        pipelines: &PipelineSet,
        size: wgpu::Extent3d,
        samples: u32,
    ) -> Self {
        let target = |label, format| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size,
                    format,
                    sample_count: 1,
                    mip_level_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        Self {
            lights: GpuLightCullBits::new(device),
            clusters: OnceLock::new(),
            fog: Mutex::new(VolumetricFogPass::new(device, HDR_FORMAT)),
            particles: Mutex::new(ParticleShadowSystem::new(device, HDR_FORMAT)),
            legs: OnceLock::new(),
            sky: SkyOccluderPass::new(device, size.width, size.height, samples),
            sky_layer: OnceLock::new(),
            refract: OpaqueRefractPass::new(device, HDR_FORMAT, samples),
            decals: Mutex::new(vec![CharacterDecalProjector::new(
                device,
                &pipelines.actor_pbr.frame_bgl,
            )]),
            reconstruct: DepthNormalReconstructor::new(device),
            linear_depth: target("world-linear-depth", TextureFormat::R32Float),
            normals: target("world-normals", TextureFormat::Rg16Float),
            water: Mutex::new(WaterHooksPass::new(device)),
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

pub(super) struct ClusterBuffers {
    gather: wgpu::ComputePipeline,
    pack: wgpu::ComputePipeline,
    pub(super) items: wgpu::Buffer,
    pub(super) planes: wgpu::Buffer,
    pub(super) tiles: wgpu::Buffer,
    pub(super) bins: wgpu::Buffer,
    grid: wgpu::Buffer,
}

impl ClusterBuffers {
    pub(super) fn new(device: &Device) -> Self {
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
                cache: None,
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
        Self {
            gather: pipe("gather"),
            pack: pipe("pack"),
            items: buffer(
                "active-items",
                MAX_ACTIVE_LOCAL_LIGHTS * size_of::<CullItemGpu>(),
            ),
            planes: buffer(
                "active-planes",
                MAX_ACTIVE_LOCAL_LIGHTS * size_of::<[[f32; 4]; 4]>(),
            ),
            tiles: buffer("light-tiles", CLUSTER_X * CLUSTER_Y * stride),
            bins: buffer("light-bins", CLUSTER_Z * stride),
            grid: buffer("cluster-slots", CLUSTER_COUNT * size_of::<[u32; 4]>()),
        }
    }

    pub(super) fn gather(
        &self,
        device: &Device,
        enc: &mut wgpu::CommandEncoder,
        map: &GpuMapScene,
    ) -> (TileCullParamsGpu, DepthBinCullParamsGpu, u32) {
        let lighting = &map.lighting;
        let u = &lighting.uniforms;
        let view = Mat4::from_cols_array_2d(&u.cluster_view_proj);
        let all: Vec<_> = map
            .baked_local_lights
            .iter()
            .map(|light| {
                let (center, radius) = light_bounds(light);
                let Some(mut item) = pack_sphere_cull_item(view, center, radius) else {
                    return CullItemGpu {
                        depth_max: -1.0,
                        ..Default::default()
                    };
                };
                // Match LightClusterGrid's inclusive floor-and-clamp. Use bin centers so the
                // shader's inclusive depth intervals don't also include an adjacent slice.
                let tile = |xy: [f32; 2]| {
                    std::array::from_fn(|i| {
                        let n = [CLUSTER_X, CLUSTER_Y][i] as f32;
                        ((xy[i] * 0.5 + 0.5) * n).floor().clamp(0.0, n - 1.0)
                    })
                };
                let slice = |w: f32| {
                    ((w / u.cluster_params[0]).ln() * u.cluster_params[1])
                        .floor()
                        .clamp(0.0, (CLUSTER_Z - 1) as f32)
                        + 0.5
                };
                item.bounds_min_xy = tile(item.bounds_min_xy);
                item.bounds_max_xy = tile(item.bounds_max_xy);
                item.depth_min = slice(item.depth_min);
                item.depth_max = slice(item.depth_max);
                item
            })
            .collect();
        let source = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("authored-light-items"),
            contents: bytemuck::cast_slice(&all),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let count = lighting.active_local_light_count as u32;
        dispatch(
            device,
            enc,
            &self.gather,
            [
                &lighting.local_lights_buf,
                &source,
                &self.items,
                &self.planes,
            ],
            [count, 1, 1],
        );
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

    pub(super) fn publish(
        &self,
        device: &Device,
        enc: &mut wgpu::CommandEncoder,
        dst: &wgpu::Buffer,
    ) {
        dispatch(
            device,
            enc,
            &self.pack,
            [&self.tiles, &self.bins, &self.grid],
            [1, CLUSTER_Y as u32, CLUSTER_Z as u32],
        );
        enc.copy_buffer_to_buffer(&self.grid, 0, dst, 0, self.grid.size());
    }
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
    pub(super) fn new(device: &Device, scene: &wgpu::Texture) -> Self {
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
            cache: None,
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

fn dispatch<const N: usize>(
    device: &Device,
    enc: &mut wgpu::CommandEncoder,
    pipe: &wgpu::ComputePipeline,
    buffers: [&wgpu::Buffer; N],
    [x, y, z]: [u32; 3],
) {
    let entries: [_; N] = std::array::from_fn(|i| wgpu::BindGroupEntry {
        binding: i as u32,
        resource: buffers[i].as_entire_binding(),
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("cluster-slot-io"),
        layout: &pipe.get_bind_group_layout(0),
        entries: &entries,
    });
    let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
    pass.set_pipeline(pipe);
    pass.set_bind_group(0, &group, &[]);
    pass.dispatch_workgroups(x, y, z);
}

// Same authored illumination box or barn extent as map_lighting_gpu/local_lights.rs.
fn light_bounds(light: &vibe_cs_source_assets::NativeLocalLight) -> (Vec3, f32) {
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
    let radius = if light.kind == vibe_cs_source_assets::NativeLocalLightKind::Barn {
        let scale = 1.0 + range * s.inverse_near;
        let x = s.width * 0.5 * scale + s.shear[0].abs();
        let y = s.height * 0.5 * scale + s.shear[1].abs();
        (range * range + x * x + y * y).sqrt()
    } else {
        range
    };
    (source_to_world(light.position), radius)
}

#[test]
fn engine_world_publishes_ranked_clusters_and_resolved_targets() {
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
                .water_depth_copy_view()
                .is_some()
        );
        assert!(world.fog.lock().unwrap().fog_view().is_some());
        let grid = &world.clusters.get().unwrap().grid;
        let read = engine.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: grid.size(),
            mapped_at_creation: false,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        });
        encoder.copy_buffer_to_buffer(grid, 0, &read, 0, grid.size());
        engine.gpu.queue.submit([encoder.finish()]);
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
}
