//! client.dll 11de638 -> 11ead00. The optional CollectParticle (11eaf55)
//! and upscale (11eb2a3) branch precedes this full-size CollectWorld path
//! (11eb407), ParticleShadowTemp (11eb73c), BlurX (11eb801) and BlurY (11ebce5).

use wgpu::util::DeviceExt;

use super::{
    DeferredParticleShadows, ParticleShadowBuffer, ParticleShadowParams, deferred::ParticlePass,
};

/// Native inputs for a complete screen-space particle shadow draw.
#[derive(Debug, Clone, Copy)]
pub struct ParticleShadowInputs<'a> {
    /// Full view dimensions (PerView c20.zw), independent of the G-buffer extent.
    pub view_size: [u32; 2],
    /// Receiver rays and caster constants. The encoder derives viewport from the two extents.
    pub collect: &'a ParticleShadowParams,
    pub depth: &'a wgpu::TextureView,
    /// Particle caster depth atlas, not the world CSM array or smoke voxel projection.
    pub atlas: &'a wgpu::TextureView,
    pub comparison: &'a wgpu::Sampler,
    /// PerView c23.z for the blur's reciprocal depth, not the collector's c16.zw.
    pub depth_numerator: f32,
    /// PerViewLighting intercept and slope for the consuming CSM lookup.
    pub distance_fade: [f32; 2],
}

#[derive(Debug)]
struct Targets {
    visibility: wgpu::TextureView,
    temp: wgpu::TextureView,
}

impl Targets {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat, size: wgpu::Extent3d) -> Self {
        let target = |label| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        Self {
            visibility: target("particle-shadow-buffer"),
            temp: target("particle-shadow-temp"),
        }
    }
}

/// One reusable pair of render targets per view. The Y pass replaces the raw visibility.
#[derive(Debug)]
pub struct ParticleShadowSystem {
    format: wgpu::TextureFormat,
    collect: DeferredParticleShadows,
    horizontal: ParticlePass,
    vertical: ParticlePass,
    targets: Option<Targets>,
}

impl ParticleShadowSystem {
    /// Both attachments must preserve RGB and support filtered sampling by lighting.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        const BLUR: &str = include_str!("../shaders/particle_shadow_denoise.wgsl");
        Self {
            format,
            collect: DeferredParticleShadows::new(device, format),
            horizontal: ParticlePass::new(
                device,
                format,
                "particle-shadow-denoise-blur-x",
                BLUR,
                "fs_x",
            ),
            vertical: ParticlePass::new(
                device,
                format,
                "particle-shadow-denoise-blur-y",
                BLUR,
                "fs_y",
            ),
            targets: None,
        }
    }

    /// Encode after the receiver and caster depth passes, before lighting, without submitting.
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        inputs: ParticleShadowInputs<'_>,
    ) -> ParticleShadowBuffer<'_> {
        let [width, height] = inputs.view_size;
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let depth = inputs.depth.texture();
        if depth.sample_count() > 1 {
            assert_eq!(
                size,
                depth.size(),
                "MSAA uses direct receiver pixel coordinates"
            );
        }
        if self
            .targets
            .as_ref()
            .is_some_and(|t| t.visibility.texture().size() != size)
        {
            self.targets = None;
        }
        let targets = self
            .targets
            .get_or_insert_with(|| Targets::new(device, self.format, size));
        let inverse_view_size = inputs.view_size.map(|n| 1.0 / n as f32);
        let [iw, ih] = inverse_view_size;
        let viewport = [iw, ih, depth.width() as f32, depth.height() as f32];
        let params = ParticleShadowParams {
            viewport,
            ..*inputs.collect
        };
        self.collect.encode(
            device,
            encoder,
            &params,
            inputs.depth,
            inputs.atlas,
            inputs.comparison,
            &targets.visibility,
        );
        let blur = [viewport, [inputs.depth_numerator, 0.0, 0.0, 0.0]];
        let uniforms = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("particle-shadow-blur-params"),
            contents: bytemuck::bytes_of(&blur),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        for (pass, input, output) in [
            (&self.horizontal, &targets.visibility, &targets.temp),
            (&self.vertical, &targets.temp, &targets.visibility),
        ] {
            pass.draw(
                device,
                encoder,
                &uniforms,
                inputs.depth,
                input,
                None,
                output,
            );
        }
        ParticleShadowBuffer {
            view: &targets.visibility,
            inverse_view_size,
            distance_fade: inputs.distance_fade,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{gpu::GpuContext, pipelines::DEPTH_FORMAT};
    use bytemuck::Zeroable;

    const SIDE: u32 = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT / 4;
    const MID: u32 = SIDE / 2;

    // Clear to one and draw a half-depth rectangle on the right. Reuse the
    // single-sample fixture as the atlas, sampling inside the rectangle.
    fn depth_step(
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        samples: u32,
    ) -> wgpu::TextureView {
        let depth = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("particle-test-depth"),
                size: wgpu::Extent3d {
                    width: SIDE,
                    height: SIDE,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(
                r"
                @vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
                    let triangle = array(vec2f(-1,-1), vec2f(3,-1), vec2f(-1,3));
                    return vec4f(triangle[i], 0.5, 1);
                }"
                .into(),
            ),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: None,
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        pass.set_scissor_rect(MID, 0, MID, SIDE);
        pass.draw(0..3, 0..1);
        drop(pass);
        depth
    }

    fn read_pixels(
        gpu: &GpuContext,
        mut encoder: wgpu::CommandEncoder,
        view: &wgpu::TextureView,
    ) -> Vec<u8> {
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(SIDE * SIDE * 4),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            view.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    bytes_per_row: Some(SIDE * 4),
                    ..Default::default()
                },
            },
            view.texture().size(),
        );
        gpu.queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| tx.send(result).unwrap());
        gpu.device
            .poll(wgpu::PollType::wait_indefinitely())
            .unwrap();
        rx.recv().unwrap().unwrap();
        slice.get_mapped_range().unwrap().to_vec()
    }

    #[test]
    fn collect_world_and_bilateral_xy_preserve_receiver_edges() {
        let gpu = GpuContext::new(None).expect("gpu context");
        let device = &gpu.device;
        let mut system = ParticleShadowSystem::new(device, wgpu::TextureFormat::Rgba8Unorm);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let atlas = depth_step(device, &mut encoder, 1);
        let msaa = depth_step(device, &mut encoder, 4);
        gpu.queue.submit([encoder.finish()]);
        let comparison = device.create_sampler(&wgpu::SamplerDescriptor {
            compare: Some(wgpu::CompareFunction::LessEqual),
            min_filter: wgpu::FilterMode::Linear,
            mag_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        // q.xy = twice the normalized screen position on the left. Only the
        // upper-left quadrant fits the cascade. Every gather there fails (0.75 > 0.5).
        let mut p = ParticleShadowParams::zeroed();
        p.rays = [
            [0.0, 2.0, 1.0, 0.0],
            [4.0, 2.0, 1.0, 0.0],
            [0.0, -2.0, 1.0, 0.0],
        ];
        p.forward[2] = 1.0;
        p.depth = [0.0, 1.0, 1.0, 0.0];
        p.count = 1;
        p.world_to_shadow[0][0][0] = 1.0;
        p.world_to_shadow[0][1][1] = 1.0;
        p.world_to_shadow[0][3] = [0.0, 0.0, 0.75, 1.0];
        p.tiles[0] = [0.75, 0.5, 0.0, 0.0];

        for depth in [&atlas, &msaa] {
            // Depth delta = numerator * (1/0.5 - 1/1). At half the material
            // threshold each of the three cross-edge taps has weight 1/2.
            for (depth_numerator, x_lit) in [(0.001, 1.5 / 5.5), (0.002, 0.0)] {
                let mut encoder =
                    device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                let inputs = ParticleShadowInputs {
                    view_size: [SIDE; 2],
                    collect: &p,
                    depth,
                    atlas: &atlas,
                    comparison: &comparison,
                    depth_numerator,
                    distance_fade: [-1.0, 0.5],
                };
                let result = system.encode(device, &mut encoder, inputs);
                assert_eq!(result.distance_fade, inputs.distance_fade);
                assert_eq!(result.inverse_view_size, [1.0 / SIDE as f32; 2]);
                let pixels = read_pixels(&gpu, encoder, result.view);
                let check = |x, y, expected: [f32; 4]| {
                    let offset = ((y * SIDE + x) * 4) as usize;
                    let actual = &pixels[offset..offset + 4];
                    for (&byte, value) in actual.iter().zip(expected) {
                        // Allow one UNORM code for intermediate rounding.
                        assert!(
                            byte.abs_diff((value * 255.0).round() as u8) <= 1,
                            "({x},{y}) {actual:?} vs {expected:?}"
                        );
                    }
                };
                let edge = MID - 1;
                let inside = MID / 2;
                check(inside, inside, [0.0; 4]);
                check(SIDE - 1, SIDE - 1, [1.0, 1.0, 1.0, 0.0]);
                let green = 3.0 * (1.0 - x_lit) / 4.0;
                check(edge, inside, [0.0, green, x_lit, 0.0]);
                check(inside, edge, [3.0 / 7.0, 3.0 / 7.0, 3.0 / 7.0, 0.0]);
                check(
                    edge,
                    edge,
                    [
                        3.0 / 7.0,
                        (3.0 + 4.0 * green) / 7.0,
                        (3.0 + 4.0 * x_lit) / 7.0,
                        0.0,
                    ],
                );
                check(inside, MID - 9, [1.0 / 7.0, 1.0 / 7.0, 1.0 / 7.0, 0.0]);
            }
        }
    }
}
