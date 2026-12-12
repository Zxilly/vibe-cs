//! Official CS2 First-Person Legs Prepass (`csgo_legs_prepass` VS `31d301f2` / PS `8ec206f3`).
//!
//! Clips the local POV player's head and upper torso using Valve's downward cone test at Source
//! Z=55 (`dot(normalize(pos_os - (0, 0, 55)), (0, 0, -1)) >= 0.8`) and distance fade with
//! blue-noise dithering, plus optional downward-look perspective distortion in the vertex shader.

use bytemuck::{Pod, Zeroable};

use crate::{
    actor_cosmetics_gpu::ActorVertexFull,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
    shadows_gpu::ShadowCosmeticDraw,
};

/// Per-frame parameters for [`FirstPersonLegsPass::render_prepass`].
#[derive(Debug, Clone, Copy)]
pub struct FirstPersonLegsParams {
    /// World-space eye position (renderer Y-up).
    pub eye_pos: [f32; 3],
    /// `g_flFirstpersonLegsFade` distance threshold in Source units.
    pub legs_fade: f32,
    /// Camera forward vector in renderer Y-up world space (vertical component `.y` maps to Source `.z`).
    pub cam_forward: [f32; 3],
    /// `g_bDisableFirstpersonLegsDistortion`: disables the downward-look clip-space distortion.
    pub disable_distortion: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct LegsPrepassUniforms {
    /// `xyz`: world eye position, `w`: `g_flFirstpersonLegsFade`.
    eye_and_fade: [f32; 4],
    /// `xyz`: camera forward (world Y-up), `w`: `disable_distortion` (0.0 or 1.0).
    forward_and_disable: [f32; 4],
    /// `xy`: blue-noise texture size mask (`width - 1`, `height - 1`), `zw`: unused.
    noise_mask: [u32; 4],
}

const LEGS_PREPASS_WGSL: &str = r"
// Official CS2 `csgo_legs_prepass` (VS CRC32 31d301f2, PS CRC32 8ec206f3).

struct ActorPbrFrameUniforms {
    view_proj: mat4x4<f32>,
    viewmodel_to_world: mat4x4<f32>,
    eye_pos: vec4<f32>,
    sun_dir: vec4<f32>,
    sun_color: vec4<f32>,
    sky_color: vec4<f32>,
    ground_color: vec3<f32>,
    mip_bias: f32,
    backdrop_intensity: vec4<f32>,
    viewmodel_anchor: vec4<f32>,
    clip_plane: vec4<f32>,
};

struct LegsPrepassUniforms {
    eye_and_fade: vec4<f32>,
    forward_and_disable: vec4<f32>,
    noise_mask: vec4<u32>,
};

@group(0) @binding(0) var<uniform> frame: ActorPbrFrameUniforms;
@group(0) @binding(6) var<storage, read> skin_bones: array<mat4x4<f32>>;

@group(1) @binding(0) var<uniform> legs: LegsPrepassUniforms;
@group(1) @binding(1) var blue_noise: texture_2d<f32>;

struct VertexInput {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) smooth_normal: vec3<f32>,
    @location(3) tangent: vec4<f32>,
    @location(4) uv: vec2<f32>,
    @location(5) uv2: vec2<f32>,
    @location(6) joints: vec4<u32>,
    @location(7) weights: vec4<f32>,
    @location(8) sss_curvature: vec2<f32>,
};

struct VertexOutput {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) pos_os: vec3<f32>,
    @location(1) world_pos: vec3<f32>,
};

fn actor_skin(in: VertexInput, base_slot: u32) -> mat4x4<f32> {
    let raw_w_sum = in.weights.x + in.weights.y + in.weights.z + in.weights.w;
    if (raw_w_sum <= 1e-5) {
        return skin_bones[base_slot];
    }
    let w = in.weights / raw_w_sum;
    return skin_bones[base_slot + in.joints.x] * w.x
        + skin_bones[base_slot + in.joints.y] * w.y
        + skin_bones[base_slot + in.joints.z] * w.z
        + skin_bones[base_slot + in.joints.w] * w.w;
}

@vertex
fn vs_main(in: VertexInput, @builtin(instance_index) base_slot: u32) -> VertexOutput {
    let skin = actor_skin(in, base_slot);
    let wp = (skin * vec4<f32>(in.pos, 1.0)).xyz;
    var clip = frame.view_proj * vec4<f32>(wp, 1.0);

    // `csgo_legs_prepass_vs` (31d301f2) lines 356-377: downward-look legs distortion.
    // Source Z-up `cam_forward.z` equals renderer Y-up `cam_forward.y`.
    if (legs.eye_and_fade.w > 0.0 && legs.forward_and_disable.w < 0.5) {
        let down = clamp(-legs.forward_and_disable.y, 0.0, 1.0);
        let z_term = clamp((in.pos.z + 1.0) * 0.012500000186264515, 0.0, 1.0) * 0.5;
        let dist_t = pow(z_term * (down * down), 1.5);
        let xy = clip.xy * (1.0 + 5.0 * dist_t);
        clip = vec4<f32>(xy.x, xy.y - 200.0 * dist_t, clip.z - 40.0 * dist_t, clip.w);
    }

    var out: VertexOutput;
    out.clip_pos = clip;
    out.pos_os = in.pos;
    out.world_pos = wp;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // `csgo_legs_prepass_ps` (8ec206f3) line 87:
    // Distance fade * downward cone test from Source Z=55 (cos >= 0.8), dithered by blue noise.
    let fade_dist = legs.eye_and_fade.w;
    let dist_from_eye = length(legs.eye_and_fade.xyz - in.world_pos);
    let fade = smoothstep(fade_dist - 35.0, fade_dist, dist_from_eye);
    let cone_dir = normalize(in.pos_os - vec3<f32>(0.0, 0.0, 55.0));
    let cone = step(0.800000011920929, dot(cone_dir, vec3<f32>(0.0, 0.0, -1.0)));
    let coord = vec2<i32>(vec2<u32>(in.clip_pos.xy) & legs.noise_mask.xy);
    let noise_y = textureLoad(blue_noise, coord, 0).y;
    let dither = fma((fade * cone) * 3.0, 2.0, -1.5) + noise_y;
    if (dither < 0.0) {
        discard;
    }
    return vec4<f32>(0.01, 0.01, 0.01, 1.0);
}
";

/// GPU render pass implementing CS2's first-person legs prepass (`csgo_legs_prepass:8ec206f3`).
pub struct FirstPersonLegsPass {
    pipeline: wgpu::RenderPipeline,
    params_bgl: wgpu::BindGroupLayout,
    params_buf: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    noise_mask: [u32; 2],
}

impl std::fmt::Debug for FirstPersonLegsPass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FirstPersonLegsPass")
            .field("noise_mask", &self.noise_mask)
            .finish_non_exhaustive()
    }
}

impl FirstPersonLegsPass {
    /// Creates the first-person legs prepass pipeline compatible with `actor_frame_bgl` at group 0.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        actor_frame_bgl: &wgpu::BindGroupLayout,
        sample_count: u32,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("csgo-legs-prepass-wgsl"),
            source: wgpu::ShaderSource::Wgsl(LEGS_PREPASS_WGSL.into()),
        });
        let params_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("legs-prepass-params-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("legs-prepass-pl"),
            bind_group_layouts: &[Some(actor_frame_bgl), Some(&params_bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("legs-prepass-pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(ActorVertexFull::LAYOUT)],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: sample_count.max(1),
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let params_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("legs-prepass-uniforms"),
            size: std::mem::size_of::<LegsPrepassUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // 1x1 neutral 0.5 fallback until a blue-noise texture is supplied via `set_blue_noise`.
        let fallback_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("legs-prepass-blue-noise-fallback"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        queue.write_texture(
            fallback_tex.as_image_copy(),
            &[128, 128, 128, 255],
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
        let fallback_view = fallback_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = Self::make_bind_group(device, &params_bgl, &params_buf, &fallback_view);

        Self {
            pipeline,
            params_bgl,
            params_buf,
            bind_group,
            noise_mask: [0, 0],
        }
    }

    /// Binds CS2's `textures/dev/blue_noise_256.vtex_c` (power-of-two dimensions) for dithering.
    pub fn set_blue_noise(
        &mut self,
        device: &wgpu::Device,
        view: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) {
        self.noise_mask = [width.saturating_sub(1), height.saturating_sub(1)];
        self.bind_group = Self::make_bind_group(device, &self.params_bgl, &self.params_buf, view);
    }

    fn make_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        params_buf: &wgpu::Buffer,
        noise_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("legs-prepass-bg"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(noise_view),
                },
            ],
        })
    }

    /// Encodes the first-person legs prepass for the local POV player's lower body.
    pub fn render_prepass<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        queue: &wgpu::Queue,
        params: &FirstPersonLegsParams,
        actor_frame_bg: &'a wgpu::BindGroup,
        draws: &'a [ShadowCosmeticDraw<'a>],
    ) {
        if draws.is_empty() {
            return;
        }
        let u = LegsPrepassUniforms {
            eye_and_fade: [
                params.eye_pos[0],
                params.eye_pos[1],
                params.eye_pos[2],
                params.legs_fade,
            ],
            forward_and_disable: [
                params.cam_forward[0],
                params.cam_forward[1],
                params.cam_forward[2],
                if params.disable_distortion { 1.0 } else { 0.0 },
            ],
            noise_mask: [self.noise_mask[0], self.noise_mask[1], 0, 0],
        };
        queue.write_buffer(&self.params_buf, 0, bytemuck::bytes_of(&u));

        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, actor_frame_bg, &[]);
        pass.set_bind_group(1, &self.bind_group, &[]);
        for queued in draws {
            let model = queued.model;
            pass.set_vertex_buffer(0, model.vertex_buffer.slice(..));
            pass.set_index_buffer(model.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            for draw in &model.draws {
                if draw.additive
                    || draw.alpha_mode == vibe_cs_source_assets::NativeAlphaMode::Blend
                {
                    continue;
                }
                pass.draw_indexed(
                    draw.first_index..draw.first_index + draw.index_count,
                    0,
                    queued.base_slot..queued.base_slot + 1,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{actor_cosmetics_gpu::ActorPbrPipelines, gpu::GpuContext};

    #[test]
    fn first_person_legs_prepass_pipeline_compiles_on_vulkan() {
        let gpu = GpuContext::new(None).expect("headless GPU");
        let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
        let actor_pipes = ActorPbrPipelines::new(&gpu, &shadow_bgl);
        let pass = FirstPersonLegsPass::new(&gpu.device, &gpu.queue, &actor_pipes.frame_bgl, 1);
        assert_eq!(pass.noise_mask, [0, 0]);
    }
}
