use bytemuck::{Pod, Zeroable};
use wgpu::BindingResource::{Sampler, TextureView};

use super::{
    PostProcessInputs, PostProcessStack, TexturePair,
    pass_helpers::{prepend_depth_helpers, run_fs_pass},
    pipelines::{effect_group, effect_pipeline},
};
use crate::pipelines::HDR_FORMAT;

/// Camera and ordered Dof2CBParams samples for a single frame. The offsets and
/// transition radii are supplied together; the shader does not generate a disk.
#[derive(Debug, Clone)]
pub struct Dof2Frame {
    pub inverse_view_projection: glam::Mat4,
    /// World-space plane [normal.xyz, -dot(normal, camera_origin)].
    pub lens_plane: [f32; 4],
    /// Near fully blurred, near focused, far focused, far fully blurred.
    pub distances: [f32; 4],
    pub uv_scale: [f32; 2],
    pub depth_range: [f32; 2],
    pub radius: f32,
    /// Up to 256 [du, dv, smoothstep_start, smoothstep_end] records.
    pub taps: std::sync::Arc<[[f32; 4]]>,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Lens {
    inverse_view_projection: [[f32; 4]; 4],
    plane: [f32; 4],
    ramps: [f32; 4],
    uv_scale: [f32; 2],
    depth_range: [f32; 2],
    radius: f32,
    count: u32,
    padding: [u32; 2],
    taps: [[f32; 4]; 256],
}

/// Separate normalized CoC and linear HDR gather (client.dll 11fa9b4, 11facce).
pub struct Dof2Pass {
    frame: Option<Dof2Frame>,
    params: wgpu::Buffer,
    coc_pipes: [wgpu::RenderPipeline; 2],
    gather: wgpu::RenderPipeline,
    coc: Option<TexturePair>,
    color: Option<TexturePair>,
}

impl std::fmt::Debug for Dof2Pass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dof2Pass")
            .field("pending", &self.frame.is_some())
            .finish_non_exhaustive()
    }
}

impl PostProcessStack {
    /// Schedule focus for the next execution only. Absent frame data disables DOF.
    pub fn set_dof2_frame(&mut self, frame: Dof2Frame) {
        let [near, start, end, far] = frame.distances;
        assert!(near < start && start <= end && end < far);
        assert_ne!(frame.depth_range[0], frame.depth_range[1]);
        assert!(frame.taps.len() <= 256 && frame.taps.iter().all(|t| t[2] < t[3]));
        self.dof2
            .get_or_insert_with(|| Dof2Pass::new(&self.device))
            .frame = Some(frame);
    }
}

impl Dof2Pass {
    fn new(device: &wgpu::Device) -> Self {
        let modules = [false, true].map(|msaa| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("dof2"),
                source: wgpu::ShaderSource::Wgsl(
                    prepend_depth_helpers(1, msaa, include_str!("../shaders/dof2.wgsl")).into(),
                ),
            })
        });
        let gather = effect_pipeline(device, &modules[0], "dof_final", HDR_FORMAT);
        Self {
            frame: None,
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("dof2-lens"),
                size: size_of::<Lens>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            coc_pipes: modules
                .map(|m| effect_pipeline(device, &m, "dof_coc", wgpu::TextureFormat::R16Float)),
            gather,
            coc: None,
            color: None,
        }
    }

    pub(super) fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        inputs: &PostProcessInputs<'_>,
        sampler: &wgpu::Sampler,
    ) -> wgpu::TextureView {
        let Some(frame) = self.frame.take() else {
            return inputs.hdr_view.clone();
        };
        // client.dll 11fa59b..11fa644: the two saturated affine CoC ramps.
        let [near, start, end, far] = frame.distances;
        let mut lens = Lens {
            inverse_view_projection: frame.inverse_view_projection.to_cols_array_2d(),
            plane: frame.lens_plane,
            ramps: [
                -1.0 / (start - near),
                1.0 + near / (start - near),
                1.0 / (far - end),
                -end / (far - end),
            ],
            uv_scale: frame.uv_scale,
            depth_range: frame.depth_range,
            radius: frame.radius,
            count: frame.taps.len() as u32,
            ..Lens::zeroed()
        };
        lens.taps[..frame.taps.len()].copy_from_slice(&frame.taps);
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&lens));
        let size = (inputs.render_width, inputs.render_height);
        let coc = TexturePair::resized(
            &mut self.coc,
            device,
            "dof2-coc",
            size,
            wgpu::TextureFormat::R16Float,
        );
        let color = TexturePair::resized(&mut self.color, device, "dof2-final", size, HDR_FORMAT);
        let pipe = &self.coc_pipes[usize::from(inputs.depth_multisampled)];
        let depth = effect_group(
            device,
            pipe,
            [
                (0, self.params.as_entire_binding()),
                (1, TextureView(inputs.depth_view)),
            ],
        );
        run_fs_pass(encoder, "dof2-coc", coc, pipe, &[&depth]);
        let blur = effect_group(
            device,
            &self.gather,
            [
                (0, self.params.as_entire_binding()),
                (2, TextureView(inputs.hdr_view)),
                (3, TextureView(coc)),
                (4, Sampler(sampler)),
            ],
        );
        run_fs_pass(encoder, "dof2-final", color, &self.gather, &[&blur]);
        color.clone()
    }
}
