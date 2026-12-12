use wgpu::BindingResource::{Sampler, TextureView};

use super::{
    PostProcessStack, TexturePair,
    pass_helpers::run_fs_pass,
    pipelines::{effect_group, effect_pipeline},
};
use crate::pipelines::HDR_FORMAT;

/// Inputs from the highlighted-object draws (11fead4, 11ff6fb). No selection
/// or visibility is inferred from scene luminance or depth.
#[derive(Debug, Clone)]
pub struct OutlineGlowsFrame {
    /// Solid premultiplied RGB with inverse coverage alpha (clear to opaque black).
    /// Full, half or quarter render resolution. Supply a linear-sampling view.
    pub solid: wgpu::TextureView,
    /// Resolved full-resolution uint stencil, zero outside highlighted objects.
    pub stencil: wgpu::TextureView,
    /// glow_outline_width, read for the vertical pass at 11ff371.
    pub width: f32,
}

pub struct OutlineGlowsPass {
    frame: Option<OutlineGlowsFrame>,
    width: wgpu::Buffer,
    reduce_full: wgpu::RenderPipeline,
    reduce_half: wgpu::RenderPipeline,
    horizontal: wgpu::RenderPipeline,
    vertical: wgpu::RenderPipeline,
    screen: wgpu::RenderPipeline,
    quarter: Option<TexturePair>,
    scratch: Option<TexturePair>,
    color: Option<TexturePair>,
}

impl std::fmt::Debug for OutlineGlowsPass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutlineGlowsPass")
            .field("pending", &self.frame.is_some())
            .finish_non_exhaustive()
    }
}

impl PostProcessStack {
    /// Supply the highlighted objects for one execution; never reuse a stale stencil.
    pub fn set_outline_glows_frame(&mut self, frame: OutlineGlowsFrame) {
        self.outlines
            .get_or_insert_with(|| OutlineGlowsPass::new(&self.device))
            .frame = Some(frame);
    }
}

const MASK: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

impl OutlineGlowsPass {
    fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("outline-glows"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/outline_glows.wgsl").into()),
        });
        let filter = |entry| effect_pipeline(device, &shader, entry, MASK);
        Self {
            frame: None,
            width: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("glow-outline-width"),
                size: size_of::<f32>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            reduce_full: filter("reduce_full"),
            reduce_half: filter("reduce_half"),
            horizontal: filter("blur_x"),
            vertical: filter("blur_y"),
            screen: effect_pipeline(device, &shader, "stencil_to_screen", HDR_FORMAT),
            quarter: None,
            scratch: None,
            color: None,
        }
    }

    pub(super) fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
    ) -> wgpu::TextureView {
        let Some(frame) = self.frame.take() else {
            return scene.clone();
        };
        let dims = |v: &wgpu::TextureView| (v.texture().width(), v.texture().height());
        let full = dims(scene);
        assert_eq!(dims(&frame.stencil), full);
        // 11fe7d1..11fe83d: integer division; quarter-size solid masks
        // skip DownsampleToQuarter entirely (11feca3).
        let reduced = |div: u32| ((full.0 / div).max(1), (full.1 / div).max(1));
        let size = reduced(4);
        let quarter = TexturePair::resized(&mut self.quarter, device, "glow-quarter", size, MASK);
        let scratch = TexturePair::resized(&mut self.scratch, device, "glow-quarter-2", size, MASK);
        let color = TexturePair::resized(&mut self.color, device, "glow-screen", full, HDR_FORMAT);
        queue.write_buffer(&self.width, 0, bytemuck::bytes_of(&frame.width));
        let filter =
            |pipe, src| effect_group(device, pipe, [(0, TextureView(src)), (1, Sampler(sampler))]);
        let input = if dims(&frame.solid) == size {
            &frame.solid
        } else {
            let pipe = if dims(&frame.solid) == full {
                &self.reduce_full
            } else {
                assert_eq!(dims(&frame.solid), reduced(2));
                &self.reduce_half
            };
            let bg = filter(pipe, &frame.solid);
            run_fs_pass(encoder, "glow-reduce", quarter, pipe, &[&bg]);
            quarter
        };
        let x = filter(&self.horizontal, input);
        run_fs_pass(encoder, "glow-x", scratch, &self.horizontal, &[&x]);
        let y = effect_group(
            device,
            &self.vertical,
            [
                (0, TextureView(scratch)),
                (1, Sampler(sampler)),
                (2, self.width.as_entire_binding()),
            ],
        );
        run_fs_pass(encoder, "glow-y", quarter, &self.vertical, &[&y]);
        let resolve = effect_group(
            device,
            &self.screen,
            [
                (0, TextureView(quarter)),
                (1, Sampler(sampler)),
                (3, TextureView(scene)),
                (4, TextureView(&frame.stencil)),
            ],
        );
        run_fs_pass(
            encoder,
            "glow-stencil-to-screen",
            color,
            &self.screen,
            &[&resolve],
        );
        color.clone()
    }
}
