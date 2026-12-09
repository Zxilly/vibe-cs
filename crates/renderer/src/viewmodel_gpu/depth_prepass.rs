use glam::Mat4;

use crate::actor_cosmetics_gpu::{ActorPbrPipelines, GpuCosmeticModel};

use super::ViewmodelRenderer;

impl ViewmodelRenderer {
    pub(crate) fn cur_proj(&self) -> Mat4 {
        self.cur_proj
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_depth_prepass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        depth_view: &wgpu::TextureView,
        pipelines: &ActorPbrPipelines,
        arms: &GpuCosmeticModel,
        weapon: Option<&GpuCosmeticModel>,
        samples: u32,
        (x, y, w, h): (u32, u32, u32, u32),
    ) {
        if !self.visible {
            return;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("viewmodel-depth-prepass"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_viewport(x as f32, y as f32, w as f32, h as f32, 0.0, 1.0);
        pass.set_scissor_rect(x, y, w, h);
        pass.set_bind_group(0, &self.frame_bg, &[]);
        for (model, slot) in [
            (Some(arms), self.arms_base_slot),
            (weapon, self.weapon_base_slot),
        ] {
            if let Some(model) = model {
                pipelines.draw_opaque_depth(&mut pass, model, slot, samples, self.left_handed);
            }
        }
    }
}
