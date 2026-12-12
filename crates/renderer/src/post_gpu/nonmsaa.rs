use vibe_cs_source_assets::NativeMip;
use wgpu::util::DeviceExt;

use crate::gpu::GpuContext;

use super::{
    PostProcessInputs, PostProcessStack,
    exposure::ExposurePassResult,
    pass_helpers::{create_fs_pipeline, run_fs_pass},
    targets::TexturePair,
};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg11b10Ufloat;

pub(super) struct BlueNoiseResolve {
    pipeline: wgpu::RenderPipeline,
    params: wgpu::Buffer,
    target: Option<ResolvedColor>,
    noise: wgpu::TextureView,
    sampler: wgpu::Sampler,
}

struct ResolvedColor {
    source: wgpu::TextureView,
    image: TexturePair,
    groups: [wgpu::BindGroup; 2],
}

impl PostProcessInputs<'_> {
    // External scene input is always RGBA16F. Only the native resolve produces packed color.
    pub(super) fn pre_exposed(&self) -> bool {
        self.hdr_view.texture().format() == FORMAT
    }
}

impl PostProcessStack {
    pub(crate) fn set_resolve_noise(&mut self, gpu: &GpuContext, mip: Option<&NativeMip>) {
        let device = &self.device;
        self.resolve = None;
        let Some(mip) = mip else { return };
        if !device
            .features()
            .contains(wgpu::Features::RG11B10UFLOAT_RENDERABLE)
        {
            return;
        }
        let texture = device.create_texture_with_data(
            &gpu.queue,
            &wgpu::TextureDescriptor {
                label: Some("resolve-blue-noise"),
                size: wgpu::Extent3d {
                    width: mip.width,
                    height: mip.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &mip.data,
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("nonmsaa-resolve"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../shaders/nonmsaa_resolve.wgsl").into(),
            ),
        });
        self.resolve = Some(BlueNoiseResolve {
            pipeline: create_fs_pipeline(
                device,
                gpu.pipeline_cache.as_ref(),
                "nonmsaa-resolve",
                &[Some(&self.color_exposure_bgl)],
                &shader,
                "fs_resolve",
                FORMAT,
            ),
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("resolve-params"),
                size: size_of::<[[f32; 4]; 2]>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            target: None,
            noise: texture.create_view(&wgpu::TextureViewDescriptor::default()),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("resolve-point-wrap"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                ..Default::default()
            }),
        });
    }

    pub(super) fn resolve_color(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        inputs: &PostProcessInputs<'_>,
        expo: &ExposurePassResult,
    ) -> wgpu::TextureView {
        // client.dll 120c7f9 -> 120d078, 120d355..399, 120d518..537. Only the
        // single-sample, post-enabled R11G11B10 path; no inferred upscaler permutation.
        let Some(pass) = &mut self.resolve else {
            return inputs.hdr_view.clone();
        };
        if inputs.depth_multisampled
            || inputs.quality.temporal_upscaler_active()
            || (inputs.render_width, inputs.render_height)
                != (inputs.output_width, inputs.output_height)
        {
            return inputs.hdr_view.clone();
        }
        // 121a9df..121aa4a calls RandomFloat(0,1) twice. Use independent uniform
        // offsets, not a guessed frame function or a claim of shared engine RNG state.
        let Ok(bits) = getrandom::u64() else {
            return inputs.hdr_view.clone();
        };
        let [x, y] = [bits as u32, (bits >> 32) as u32].map(|n| (n >> 8) as f32 / 16_777_216.0);
        // 1252fe: mode 2; 12601a: amount 4; 1adc05c: 1/255.
        let params = [
            [x, y, 1.0 / pass.noise.texture().width() as f32, 4.0 / 255.0],
            [
                expo.fixed_exposure,
                expo.bias_scale,
                f32::from(expo.use_auto_exposure),
                0.0,
            ],
        ];
        queue.write_buffer(&pass.params, 0, bytemuck::bytes_of(&params));
        if pass
            .target
            .as_ref()
            .is_none_or(|t| &t.source != inputs.hdr_view)
        {
            let groups = self.expo_history.each_ref().map(|history| {
                self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("nonmsaa-resolve-bg"),
                    layout: &self.color_exposure_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: pass.params.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(inputs.hdr_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(&pass.noise),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::TextureView(&history.view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: wgpu::BindingResource::Sampler(&pass.sampler),
                        },
                    ],
                })
            });
            pass.target = Some(ResolvedColor {
                source: inputs.hdr_view.clone(),
                image: TexturePair::new(
                    &self.device,
                    "resolved-color",
                    inputs.render_width,
                    inputs.render_height,
                    FORMAT,
                ),
                groups,
            });
        }
        let target = pass.target.as_ref().expect("resolve target initialized");
        run_fs_pass(
            encoder,
            "nonmsaa-resolve",
            &target.image.view,
            &pass.pipeline,
            &[&target.groups[expo.active_expo_idx]],
        );
        target.image.view.clone()
    }
}
