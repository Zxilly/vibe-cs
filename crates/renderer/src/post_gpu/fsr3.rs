//! FSR 3-style temporal super resolution: display-res ping-pong HDR history + compute accumulator,
//! followed by the shared FSR 1 RCAS sharpening pass.

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

use super::{Fsr1Uniforms, PostProcessInputs, PostProcessOptions, PostProcessStack, pass_helpers::run_fs_pass};

const HISTORY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// Per-frame temporal description produced by the engine jitter stage.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fsr3Frame {
    /// Sub-pixel jitter in render pixels (+x right, +y down).
    pub jitter_px: [f32; 2],
    pub unjittered_view_proj: Mat4,
    pub prev_unjittered_view_proj: Mat4,
    pub eye: Vec3,
    /// Discard history and re-initialize from the current upscaled frame.
    pub reset_history: bool,
    pub frame_index: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Fsr3Uniforms {
    inv_vp: [[f32; 4]; 4],
    prev_vp: [[f32; 4]; 4],
    eye: [f32; 4],
    sizes: [f32; 4],
    jitter: [f32; 4],
    aperture: [f32; 4],
}

/// Lazily-created FSR 3 GPU resources (owned by [`PostProcessStack`]).
pub(super) struct Fsr3State {
    bgl: wgpu::BindGroupLayout,
    pipe: wgpu::ComputePipeline,
    buf: wgpu::Buffer,
    sampler: wgpu::Sampler,
    dummy_reactive: wgpu::TextureView,
    inputs_bgl: wgpu::BindGroupLayout,
    inputs_pipe: wgpu::RenderPipeline,
    history: Vec<(wgpu::Texture, wgpu::TextureView)>,
    size: (u32, u32),
    /// Index of the history texture written this frame.
    cur: usize,
}

fn history_tex(device: &wgpu::Device, w: u32, h: u32, i: usize) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(if i == 0 { "fsr3-history-a" } else { "fsr3-history-b" }),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HISTORY_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

impl Fsr3State {
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let tex = |binding: u32, sample_type: wgpu::TextureSampleType| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let float = wgpu::TextureSampleType::Float { filterable: true };
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fsr3-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                tex(1, float),
                tex(2, wgpu::TextureSampleType::Depth),
                tex(3, float),
                tex(4, float),
                tex(7, float),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: HISTORY_FORMAT,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fsr3-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/fsr3.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fsr3-layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipe = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("fsr3-accumulate"),
            layout: Some(&layout),
            module: &module,
            entry_point: Some("cs_accumulate"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fsr3-uniforms"),
            size: std::mem::size_of::<Fsr3Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("fsr3-linear-clamp"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let dummy = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("fsr3-reactive-dummy"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        queue.write_texture(
            dummy.as_image_copy(),
            &[0u8],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(1), rows_per_image: Some(1) },
            wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );
        let dummy_reactive = dummy.create_view(&wgpu::TextureViewDescriptor::default());
        let (inputs_bgl, inputs_pipe) = super::fsr3_inputs::build_pipeline(device);
        Self {
            bgl,
            pipe,
            buf,
            sampler,
            dummy_reactive,
            inputs_bgl,
            inputs_pipe,
            history: Vec::new(),
            size: (0, 0),
            cur: 0,
        }
    }

    /// Ensures display-res history targets; returns `true` if they were (re)allocated.
    fn ensure(&mut self, device: &wgpu::Device, w: u32, h: u32) -> bool {
        if self.size == (w, h) && self.history.len() == 2 {
            return false;
        }
        self.history = (0..2).map(|i| history_tex(device, w, h, i)).collect();
        self.size = (w, h);
        self.cur = 0;
        true
    }
}

impl PostProcessStack {
    /// Installs the engine's temporal frame description used by the next `execute*` call.
    pub fn set_fsr3_frame(&mut self, frame: Option<Fsr3Frame>) {
        self.fsr3_frame = frame;
    }

    /// Discards temporal history on the next FSR 3 frame (seek / cut / explicit invalidate).
    pub fn request_fsr3_reset(&mut self) {
        self.fsr3_force_reset = true;
    }

    /// Prepares FSR 3 resources and flips the history ping-pong. Returns `false` if FSR 3 is inactive.
    pub(super) fn prepare_fsr3(&mut self, queue: &wgpu::Queue, inputs: &PostProcessInputs<'_>) -> bool {
        if !inputs.quality.fsr3_temporal_active() || inputs.depth_multisampled {
            self.fsr3_force_reset = true;
            return false;
        }
        let Some(frame) = self.fsr3_frame else { return false };
        let device = self.device.clone();
        let state = self.fsr3.get_or_insert_with(|| Fsr3State::new(&device, queue));
        let realloc = state.ensure(&device, inputs.output_width.max(1), inputs.output_height.max(1));
        state.cur ^= 1;
        if let Some(t) = self.targets.as_mut().filter(|t| t.fsr3_motion.is_none() || t.fsr3_reactive.is_none()) {
            let (motion, reactive) = super::fsr3_inputs::create_targets(&device, t.render_w, t.render_h);
            t.fsr3_motion = Some(motion);
            t.fsr3_reactive = Some(reactive);
        }
        let reset = frame.reset_history || realloc || self.fsr3_force_reset;
        self.fsr3_force_reset = false;
        let u = Fsr3Uniforms {
            inv_vp: frame.unjittered_view_proj.inverse().to_cols_array_2d(),
            prev_vp: frame.prev_unjittered_view_proj.to_cols_array_2d(),
            eye: [frame.eye.x, frame.eye.y, frame.eye.z, 1.0],
            sizes: [
                inputs.render_width as f32,
                inputs.render_height as f32,
                inputs.output_width as f32,
                inputs.output_height as f32,
            ],
            jitter: [frame.jitter_px[0], frame.jitter_px[1], if reset { 1.0 } else { 0.0 }, 1.0],
            aperture: inputs.aperture,
        };
        queue.write_buffer(&state.buf, 0, bytemuck::bytes_of(&u));
        true
    }

    /// Runs the temporal accumulator + RCAS; returns the display-res HDR view for composite.
    pub(super) fn run_fsr3_pass<'a>(
        &'a self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        inputs: &PostProcessInputs<'a>,
        options: &PostProcessOptions<'a>,
    ) -> &'a wgpu::TextureView {
        let state = self.fsr3.as_ref().expect("fsr3 prepared");
        let targets = self.targets.as_ref().expect("targets initialized");
        let device = &self.device;
        let (out_view, prev_view) = (&state.history[state.cur].1, &state.history[state.cur ^ 1].1);
        let (Some(motion), Some(reactive_t)) = (&targets.fsr3_motion, &targets.fsr3_reactive) else {
            unreachable!("fsr3 inputs prepared")
        };
        super::fsr3_inputs::run_inputs_pass(
            encoder,
            device,
            &state.inputs_bgl,
            &state.inputs_pipe,
            &super::fsr3_inputs::InputsPassViews {
                uniforms: &state.buf,
                depth: inputs.depth_view,
                reactive_src: options.fire_bloom_view.unwrap_or(&state.dummy_reactive),
                sampler: &state.sampler,
                motion_out: &motion.view,
                reactive_out: &reactive_t.view,
            },
        );
        let reactive = &reactive_t.view;
        let tv = wgpu::BindingResource::TextureView;
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fsr3-bg"),
            layout: &state.bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: state.buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: tv(inputs.hdr_view) },
                wgpu::BindGroupEntry { binding: 2, resource: tv(inputs.depth_view) },
                wgpu::BindGroupEntry { binding: 3, resource: tv(prev_view) },
                wgpu::BindGroupEntry { binding: 4, resource: tv(reactive) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::Sampler(&state.sampler) },
                wgpu::BindGroupEntry { binding: 6, resource: tv(out_view) },
                wgpu::BindGroupEntry { binding: 7, resource: tv(&motion.view) },
            ],
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("fsr3-accumulate"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&state.pipe);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(state.size.0.div_ceil(8), state.size.1.div_ceil(8), 1);
        }
        let sharpness = inputs.quality.fsr_sharpness.clamp(0.0, 1.0);
        if sharpness <= 0.01 {
            return out_view;
        }
        let fsr_u = Fsr1Uniforms { params: [sharpness, 0.0, 0.0, 0.0] };
        queue.write_buffer(&self.fsr1_buf, 0, bytemuck::bytes_of(&fsr_u));
        let rcas_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fsr3-rcas-bg"),
            layout: &self.fsr1_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.fsr1_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: tv(out_view) },
            ],
        });
        run_fs_pass(encoder, "fsr3-rcas", &targets.fsr_rcas.view, &self.fsr1_rcas_pipe, &[&rcas_bg]);
        &targets.fsr_rcas.view
    }
}

#[cfg(test)]
impl PostProcessStack {
    /// Display-res HDR history texture written by the most recent FSR 3 frame.
    pub(super) fn fsr3_history_texture(&self) -> Option<&wgpu::Texture> {
        self.fsr3.as_ref().map(|s| &s.history[s.cur].0)
    }
}
