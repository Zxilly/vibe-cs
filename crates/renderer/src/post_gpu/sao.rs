use bytemuck::{Pod, Zeroable};
use glam::Mat4;

use crate::shadows_gpu::ShadowSystem;

use super::{PostProcessStack, pass_helpers::run_fs_pass, targets::TexturePair};

const SAO_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;

#[derive(Clone, Copy)]
pub(crate) enum SaoLayer {
    World,
    Viewmodel,
}

pub(crate) struct SaoInputs<'a> {
    pub depth: &'a wgpu::TextureView,
    pub projection: Mat4,
    pub z_near: f32,
    pub z_far: f32,
    /// Framebuffer-space viewport [x, y, width, height].
    pub viewport: [u32; 4],
    pub strength: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SaoUniforms {
    depth_proj: [f32; 4],
    view_ray: [f32; 4],
    viewport: [f32; 4],
    params: [f32; 4],
}

#[derive(Default)]
pub(super) struct SaoSlot {
    active: bool,
    targets: Option<SaoTargets>,
}

struct SaoTargets {
    depth: wgpu::TextureView,
    vis: TexturePair,
    scratch: TexturePair,
    uniforms: wgpu::Buffer,
    estimate_bg: wgpu::BindGroup,
    blur_h_bg: wgpu::BindGroup,
    blur_v_bg: wgpu::BindGroup,
    lighting_bg: wgpu::BindGroup,
}

impl PostProcessStack {
    pub(crate) fn prepare_sao(
        &mut self,
        queue: &wgpu::Queue,
        shadows: &ShadowSystem,
        layer: SaoLayer,
        inputs: Option<SaoInputs<'_>>,
    ) {
        let slot = &mut self.sao_targets[layer as usize];
        slot.active = inputs.is_some();
        let Some(inputs) = inputs else { return };
        if slot
            .targets
            .as_ref()
            .is_none_or(|t| &t.depth != inputs.depth)
        {
            let device = &self.device;
            let size = inputs.depth.texture().size();
            let half_w = size.width.div_ceil(2);
            let half_h = size.height.div_ceil(2);
            let vis = TexturePair::new(device, "sao-visibility", half_w, half_h, SAO_FORMAT);
            let scratch = TexturePair::new(device, "sao-scratch", half_w, half_h, SAO_FORMAT);
            let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("sao-uniforms"),
                size: size_of::<SaoUniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let estimate_layout = if inputs.depth.texture().sample_count() > 1 {
                &self.sao_est_msaa_bgl
            } else {
                &self.sao_est_single_bgl
            };
            let bind_input = |label, layout, binding, view: &wgpu::TextureView| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some(label),
                    layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: uniforms.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding,
                            resource: wgpu::BindingResource::TextureView(view),
                        },
                    ],
                })
            };
            let estimate_bg = bind_input("sao-estimate-bg", estimate_layout, 1, inputs.depth);
            let blur_h_bg = bind_input("sao-blur-h-bg", &self.sao_blur_bgl, 2, &vis.view);
            let blur_v_bg = bind_input("sao-blur-v-bg", &self.sao_blur_bgl, 2, &scratch.view);
            let lighting_bg =
                shadows.bind_group_with_screen_shadows(device, &vis.view, [size.width, size.height], None);
            slot.targets = Some(SaoTargets {
                depth: inputs.depth.clone(),
                vis,
                scratch,
                uniforms,
                estimate_bg,
                blur_h_bg,
                blur_v_bg,
                lighting_bg,
            });
        }

        let targets = slot.targets.as_ref().expect("SAO targets prepared");
        let p = inputs.projection.to_cols_array_2d();
        let (radius, thin_occluder, blur_stride) = sao_gtao_params(layer);
        let (depth_key_scale, inv_depth_key_range) = sao_depth_key_params(layer);
        let uniforms = SaoUniforms {
            depth_proj: [
                inputs.z_near,
                1.0 - inputs.z_near / inputs.z_far,
                radius,
                thin_occluder,
            ],
            view_ray: [
                1.0 / p[0][0],
                1.0 / p[1][1],
                p[2][0] / p[0][0],
                p[2][1] / p[1][1],
            ],
            viewport: inputs.viewport.map(|value| value as f32),
            params: [
                inputs.strength,
                depth_key_scale,
                blur_stride,
                inv_depth_key_range,
            ],
        };
        queue.write_buffer(&targets.uniforms, 0, bytemuck::bytes_of(&uniforms));
    }

    /// Encodes SAO directly after the matching depth prepass. The returned lighting group
    /// binds the current half-resolution visibility texture.
    pub(crate) fn run_sao(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        layer: SaoLayer,
    ) -> Option<&wgpu::BindGroup> {
        let slot = &self.sao_targets[layer as usize];
        if !slot.active {
            return None;
        }
        let targets = slot.targets.as_ref().expect("SAO targets prepared");
        let estimate = if targets.depth.texture().sample_count() > 1 {
            &self.sao_est_msaa_pipe
        } else {
            &self.sao_est_single_pipe
        };
        run_fs_pass(
            encoder,
            "sao-estimate",
            &targets.vis.view,
            estimate,
            &[&targets.estimate_bg],
        );
        run_fs_pass(
            encoder,
            "sao-blur-h",
            &targets.scratch.view,
            &self.sao_blur_h_pipe,
            &[&targets.blur_h_bg],
        );
        run_fs_pass(
            encoder,
            "sao-blur-v",
            &targets.vis.view,
            &self.sao_blur_v_pipe,
            &[&targets.blur_v_bg],
        );
        Some(&targets.lighting_bg)
    }
}

/// Bilateral depth-key parameters `(weight_scale, 1 / key_range)` per SAO layer.
/// Keys are `z / range` so world depths up to 24000u stay below the 1.0 sky sentinel,
/// and the blur weight reaches zero at a fixed view-space delta: 2.5u world, 0.625u viewmodel.
pub(crate) fn sao_depth_key_params(layer: SaoLayer) -> (f32, f32) {
    let (range, cutoff) = match layer {
        SaoLayer::World => (24_000.0_f32, 2.5_f32),
        SaoLayer::Viewmodel => (128.0_f32, 0.625_f32),
    };
    (range / cutoff, 1.0 / range)
}

/// GTAO `(effect_radius, thin_occluder_compensation, blur_stride)` per SAO layer.
/// The falloff fades over the outer 61.5% of the radius (VRF `xegtao.comp.slang:16,33-39`) and the
/// thin-occluder factor 0.5 matches `THIN_OCCLUDER_COMPENSATION` (`xegtao.comp.slang:17`). World uses a
/// tight 28u contact radius (barrels, crates, plinths, feet) instead of VRF's 93u; the viewmodel
/// radius covers the ~2u hand-over-weapon gaps.
pub(crate) fn sao_gtao_params(layer: SaoLayer) -> (f32, f32, f32) {
    match layer {
        SaoLayer::World => (28.0, 0.5, 2.0),
        SaoLayer::Viewmodel => (6.0, 0.5, 1.0),
    }
}
