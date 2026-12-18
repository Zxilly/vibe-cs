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
    pub proxies: Option<(&'a super::AoProxies, Mat4)>,
    pub depth: &'a wgpu::TextureView,
    pub projection: Mat4,
    pub z_near: f32,
    pub z_far: f32,
    /// Framebuffer-space viewport [x, y, width, height].
    pub viewport: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct SaoUniforms {
    pub(super) depth_proj: [f32; 4],
    pub(super) view_ray: [f32; 4],
    pub(super) viewport: [f32; 4],
    /// `[radius, bias, strength, power]` for CS2 `ssao_scalable_ambient_obscurance`.
    pub(super) sao_params: [f32; 4],
}

/// Packs the `ssao_scalable_ambient_obscurance` inputs for `sao.wgsl`.
///
/// scenesystem.dll 0x1822df..0x1825c8 binds `ScreenWidth` (viewport +0xc), `ScreenHeight`
/// (+0x10), the projection terms and `ProjScale = ScreenWidth / tan(fov * 0.5 * pi / 180)`.
/// The compiled VFX expressions then build `g_vProjInfo` from those terms and
/// `g_vRadiusConsts.w = ProjScale * Radius`. The camera FOV field read there is not decoded, so
/// its meaning is empirical: desktop A/B against native frames matched best with the vertical FOV
/// our projection is built from, over the horizontal or 4:3 FOV. That makes `ProjScale` equal
/// `viewport width / tan(fov_y / 2)` = `viewport width * p[1][1]`.
pub(super) fn sao_uniforms(
    projection: Mat4,
    z_near: f32,
    z_far: f32,
    viewport: [u32; 4],
) -> SaoUniforms {
    let p = projection.to_cols_array_2d();
    SaoUniforms {
        depth_proj: [
            z_near,
            1.0 - z_near / z_far,
            viewport[2] as f32 * p[1][1],
            0.0,
        ],
        view_ray: [
            1.0 / p[0][0],
            1.0 / p[1][1],
            p[2][0] / p[0][0],
            p[2][1] / p[1][1],
        ],
        viewport: viewport.map(|value| value as f32),
        // scenesystem.dll 0xc5b7, 0xc667, 0xc717 defaults: radius=30, bias=0.5, power=1.4;
        // calibrated strength=1.30 tightens shutter/floor/calf recess contact shadows toward native CS2.
        sao_params: [30.0, 0.5, 1.30, 1.4],
    }
}

#[derive(Default)]
pub(super) struct SaoSlot {
    active: bool,
    targets: Option<SaoTargets>,
}

struct SaoTargets {
    proxy: Option<super::ao_proxy::ProxyPass>,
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
            let vis = TexturePair::new(
                device,
                "sao-visibility",
                size.width,
                size.height,
                SAO_FORMAT,
            );
            let scratch =
                TexturePair::new(device, "sao-scratch", size.width, size.height, SAO_FORMAT);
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
            let lighting_bg = shadows.bind_group_with_screen_shadows(
                device,
                &vis.view,
                [size.width, size.height],
                None,
            );
            slot.targets = Some(SaoTargets {
                proxy: None,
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

        let targets = slot.targets.as_mut().expect("SAO targets prepared");
        if let Some((proxies, view_proj)) = inputs.proxies {
            let pass = targets.proxy.get_or_insert_with(|| {
                super::ao_proxy::ProxyPass::new(
                    &self.device,
                    shadows,
                    inputs.depth,
                    &targets.vis.view,
                )
            });
            pass.prepare(
                &self.device,
                inputs.depth,
                proxies,
                view_proj,
                inputs.viewport,
            );
        } else {
            targets.proxy = None;
        }
        let uniforms = sao_uniforms(
            inputs.projection,
            inputs.z_near,
            inputs.z_far,
            inputs.viewport,
        );
        queue.write_buffer(&targets.uniforms, 0, bytemuck::bytes_of(&uniforms));
    }

    /// Encodes SAO directly after the matching depth prepass. The returned lighting group
    /// binds the current visibility textures.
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
        Some(
            targets
                .proxy
                .as_ref()
                .and_then(|pass| pass.encode(encoder))
                .unwrap_or(&targets.lighting_bg),
        )
    }
}
