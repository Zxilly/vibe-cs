//! Mixed-resolution six-moment translucency. Formats are renderer choices:
//! blendable MRTs for producers, separate writable textures for compute results.
use super::{SmokeDepthMaskPass, draw, fullscreen, inputs, surface, uniform};
use crate::pipelines::HDR_FORMAT;
use wgpu::{
    BindingResource::{Sampler, TextureView as Tex},
    TextureFormat::{R16Float, R32Float, Rg16Float},
    TextureUsages as Usage, TextureView,
};

/// Shared by static and dynamic producers. B0 is optical depth, not opacity.
/// Both moment and weighted-color passes accumulate additively from zero.
#[derive(Debug)]
pub struct MboitBuffers {
    pub zeroth: TextureView,
    pub moments: TextureView,
    pub extra: TextureView,
    pub output: TextureView,
}

impl MboitBuffers {
    pub fn new(device: &wgpu::Device, size: [u32; 2]) -> Self {
        let make = |label, format| surface(device, label, size, format, Usage::RENDER_ATTACHMENT);
        Self {
            zeroth: make("mboit-b0", R16Float),
            moments: make("mboit-b", Rg16Float),
            extra: make("mboit-extra", HDR_FORMAT),
            output: make("mboit-output", HDR_FORMAT),
        }
    }

    fn targets(&self) -> [&TextureView; 3] {
        [&self.zeroth, &self.moments, &self.extra]
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct MixedFilter {
    /// PerView c23.zw and the two CS globals, in shader order.
    pub near: f32,
    pub far: f32,
    pub depth_threshold: f32,
    pub joined_sigma: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct MixedDepth {
    pub inverse_view_projection: [[f32; 4]; 4],
    pub eye: [f32; 4],
    pub forward: [f32; 4],
    /// c23.xy, c16.zw
    pub depth: [f32; 4],
    pub near_far: [f32; 2],
    pub discard_smoke_behind: u32,
    pub ignore_smoke_depth: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixedStage {
    Moments,
    Color,
}

#[derive(Clone, Copy, Debug)]
pub enum MboitFinal<'a> {
    Resolve {
        zeroth: &'a TextureView,
        high: Option<&'a TextureView>,
    },
    /// D8 produces the gap candidate image, not the full-res mask itself.
    CoverGaps {
        mask: &'a TextureView,
    },
    Opaque,
}

#[derive(Debug)]
pub struct MboitSystem {
    pub full: MboitBuffers,
    pub half: MboitBuffers,
    pub quarter: MboitBuffers,
    /// D0 compute result for material pass 2, D1 result for final resolve.
    pub resolved: MboitBuffers,
    /// D0 merged logarithmic interval at half resolution.
    pub merged_depth: TextureView,
    bilinear: wgpu::Sampler,
    combine: wgpu::RenderPipeline,
    low_high: wgpu::RenderPipeline,
    low_high_color: wgpu::RenderPipeline,
    depth: wgpu::RenderPipeline,
    moments: wgpu::ComputePipeline,
    color: wgpu::ComputePipeline,
    resolve: wgpu::RenderPipeline,
    resolve_hi: wgpu::RenderPipeline,
    gaps: wgpu::RenderPipeline,
    opaque: wgpu::RenderPipeline,
}

impl MboitSystem {
    pub fn new(device: &wgpu::Device, size: [u32; 2]) -> Self {
        let half = size.map(|n| n.div_ceil(2));
        let combine =
            device.create_shader_module(wgpu::include_wgsl!("../shaders/mboit_combine.wgsl"));
        let upsample =
            device.create_shader_module(wgpu::include_wgsl!("../shaders/mboit_upsample.wgsl"));
        let final_shader =
            device.create_shader_module(wgpu::include_wgsl!("../shaders/mboit_final.wgsl"));
        let compute = |entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: None,
                module: &upsample,
                entry_point: Some(entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            })
        };
        let finish = |entry| {
            fullscreen(
                device,
                &final_shader,
                "vs_main",
                entry,
                &[HDR_FORMAT],
                false,
            )
        };
        let targets = [R16Float, Rg16Float, HDR_FORMAT];
        let storage = |label, format| surface(device, label, size, format, Usage::STORAGE_BINDING);
        Self {
            full: MboitBuffers::new(device, size),
            half: MboitBuffers::new(device, half),
            quarter: MboitBuffers::new(device, size.map(|n| n.div_ceil(4))),
            resolved: MboitBuffers {
                zeroth: storage("mixed-b0", R32Float),
                moments: storage("mixed-b", HDR_FORMAT),
                extra: storage("mixed-extra", HDR_FORMAT),
                output: storage("mixed-output", HDR_FORMAT),
            },
            merged_depth: surface(
                device,
                "mixed-half-depth",
                half,
                HDR_FORMAT,
                Usage::STORAGE_BINDING | Usage::RENDER_ATTACHMENT,
            ),
            bilinear: device.create_sampler(&wgpu::SamplerDescriptor {
                min_filter: wgpu::FilterMode::Linear,
                mag_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            combine: fullscreen(device, &combine, "vs_flat", "combine", &targets, false),
            low_high: fullscreen(device, &combine, "vs_main", "low_high", &targets, false),
            low_high_color: fullscreen(
                device,
                &combine,
                "vs_main",
                "low_high_output",
                &[HDR_FORMAT],
                false,
            ),
            depth: fullscreen(
                device,
                &combine,
                "vs_flat",
                "upscale_depth",
                &[HDR_FORMAT],
                false,
            ),
            moments: compute("moments_main"),
            color: compute("color_main"),
            resolve: finish("final_main"),
            resolve_hi: finish("final_hi"),
            gaps: finish("cover_gaps"),
            opaque: finish("opaque"),
        }
    }

    /// D0/1. Write a distinct producer set, e.g. full to half before dynamic draws.
    pub fn encode_mixed_combine(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        src: &MboitBuffers,
        dst: &MboitBuffers,
    ) {
        let group = inputs(
            device,
            &self.combine.get_bind_group_layout(0),
            &[
                (1, Sampler(&self.bilinear)),
                (2, Tex(&src.zeroth)),
                (3, Tex(&src.moments)),
                (4, Tex(&src.extra)),
            ],
        );
        draw(encoder, &self.combine, &group, &dst.targets(), None);
    }

    /// D2/4. Low/high are raw device Z; smoke is the low-res log interval.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_low_high(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        stage: MixedStage,
        params: &MixedDepth,
        src: &MboitBuffers,
        dst: &MboitBuffers,
        low: &TextureView,
        high: &TextureView,
        smoke: &TextureView,
    ) {
        let p = uniform(device, params);
        let mut bindings = vec![
            (0, p.as_entire_binding()),
            (1, Sampler(&self.bilinear)),
            (2, Tex(&src.zeroth)),
            (5, Tex(low)),
            (6, Tex(high)),
            (7, Tex(smoke)),
        ];
        let targets = dst.targets();
        let color = [&dst.output];
        let (pipeline, outputs): (_, &[&TextureView]) = match stage {
            MixedStage::Moments => {
                bindings.extend([(3, Tex(&src.moments)), (4, Tex(&src.extra))]);
                (&self.low_high, &targets)
            }
            MixedStage::Color => {
                bindings.push((8, Tex(&src.output)));
                (&self.low_high_color, &color)
            }
        };
        let group = inputs(device, &pipeline.get_bind_group_layout(0), &bindings);
        draw(encoder, pipeline, &group, outputs, None);
    }

    /// PS D8, alternative to the compute shader's interval output.
    pub fn encode_mixed_depth(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        half: &TextureView,
        quarter: &TextureView,
    ) {
        let group = inputs(
            device,
            &self.depth.get_bind_group_layout(0),
            &[
                (1, Sampler(&self.bilinear)),
                (7, Tex(quarter)),
                (9, Tex(half)),
            ],
        );
        draw(encoder, &self.depth, &group, &[&self.merged_depth], None);
    }

    /// CS D0 or D1. Both read the original B0 pyramid. Bind the actual smoke
    /// log intervals, not the scene Z pyramid or the volume depth attachment.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_mixed_upsample(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        stage: MixedStage,
        filter: &MixedFilter,
        scene: &SmokeDepthMaskPass,
        half_depth: &TextureView,
        quarter_depth: &TextureView,
    ) {
        let p = uniform(device, filter);
        let mut bindings = vec![
            (0, p.as_entire_binding()),
            (1, Tex(&scene.quarter.linear)),
            (2, Tex(&scene.half.linear)),
            (3, Tex(&scene.linear_full)),
            (4, Tex(quarter_depth)),
            (5, Tex(half_depth)),
            (6, Tex(&self.quarter.zeroth)),
            (7, Tex(&self.half.zeroth)),
        ];
        let dst = &self.resolved;
        let pipeline = match stage {
            MixedStage::Moments => {
                bindings.extend([
                    (8, Tex(&self.quarter.moments)),
                    (9, Tex(&self.half.moments)),
                    (10, Tex(&self.quarter.extra)),
                    (11, Tex(&self.half.extra)),
                    (12, Tex(&self.full.extra)),
                    (13, Tex(&dst.extra)),
                    (14, Tex(&self.full.zeroth)),
                    (15, Tex(&self.full.moments)),
                    (16, Tex(&dst.zeroth)),
                    (17, Tex(&dst.moments)),
                    (18, Tex(&self.merged_depth)),
                ]);
                &self.moments
            }
            MixedStage::Color => {
                bindings.extend([
                    (10, Tex(&self.quarter.output)),
                    (11, Tex(&self.half.output)),
                    (12, Tex(&self.full.output)),
                    (13, Tex(&dst.output)),
                ]);
                &self.color
            }
        };
        let group = inputs(device, &pipeline.get_bind_group_layout(0), &bindings);
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &group, &[]);
        let size = dst.output.texture().size();
        pass.dispatch_workgroups(size.width.div_ceil(8), size.height.div_ceil(8), 1);
    }

    /// Write the native PS result to a separate equal-sized RGBA16F target.
    pub fn encode_final(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        weighted: &TextureView,
        mode: MboitFinal<'_>,
        output: &TextureView,
    ) {
        let mut bindings = vec![(0, Tex(weighted))];
        let pipeline = match mode {
            MboitFinal::Resolve { zeroth, high } => {
                bindings.push((1, Tex(zeroth)));
                if let Some(hi) = high {
                    bindings.push((2, Tex(hi)));
                    &self.resolve_hi
                } else {
                    &self.resolve
                }
            }
            MboitFinal::CoverGaps { mask } => {
                bindings.push((3, Tex(mask)));
                &self.gaps
            }
            MboitFinal::Opaque => &self.opaque,
        };
        let group = inputs(device, &pipeline.get_bind_group_layout(0), &bindings);
        draw(encoder, pipeline, &group, &[output], None);
    }
}
