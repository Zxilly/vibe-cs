use crate::engine::QualityLevel;

use super::{
    PostProcessInputs, PostProcessStack, SAO_BIAS, SAO_DEPTH_KEY_SCALE, SAO_RADIUS, SAO_SKY_DEPTH,
    SaoUniforms, pass_helpers::run_fs_pass,
};

impl PostProcessStack {
    pub(super) fn run_sao_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        inputs: &PostProcessInputs<'_>,
        z_near: f32,
        one_minus_n_over_f: f32,
    ) -> (bool, f32) {
        let targets = self.targets.as_ref().expect("targets initialized");
        let device = &self.device;

        // 鈹€鈹€ 1. Half-resolution SAO + Bilateral Depth-Aware Blur 鈹€鈹€
        let ao_strength = inputs.quality.ao_level.ao_strength();
        let run_sao = inputs.quality.ao_level != QualityLevel::Off && ao_strength > 0.001;
        if run_sao {
            let cols = inputs.proj_matrix.to_cols_array_2d();
            let p00 = if cols[0][0].abs() > 1e-6 { cols[0][0] } else { 1.0 };
            let p11 = if cols[1][1].abs() > 1e-6 { cols[1][1] } else { 1.0 };
            let view_ray = [1.0 / p00, 1.0 / p11, cols[2][0] / p00, cols[2][1] / p11];
            let base_sao = SaoUniforms {
                depth_proj: [z_near, one_minus_n_over_f, SAO_RADIUS, SAO_BIAS],
                view_ray,
                size_params: [
                    targets.sao_vis.width as f32,
                    targets.sao_vis.height as f32,
                    1.0,
                    SAO_SKY_DEPTH,
                ],
                blur_params: [1.0, 0.0, SAO_DEPTH_KEY_SCALE, 0.0],
            };
            queue.write_buffer(&self.sao_est_buf, 0, bytemuck::bytes_of(&base_sao));
            queue.write_buffer(&self.sao_blur_h_buf, 0, bytemuck::bytes_of(&base_sao));
            let blur_v_u = SaoUniforms {
                blur_params: [0.0, 1.0, SAO_DEPTH_KEY_SCALE, 0.0],
                ..base_sao
            };
            queue.write_buffer(&self.sao_blur_v_buf, 0, bytemuck::bytes_of(&blur_v_u));

            let (est_bgl, est_pipe) = if inputs.depth_multisampled {
                (&self.sao_est_msaa_bgl, &self.sao_est_msaa_pipe)
            } else {
                (&self.sao_est_single_bgl, &self.sao_est_single_pipe)
            };
            let est_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("sao-est-bg"),
                layout: est_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.sao_est_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(inputs.depth_view) },
                ],
            });
            run_fs_pass(encoder, "sao-estimate", &targets.sao_vis.view, est_pipe, &[&est_bg]);

            let blur_h_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("sao-blur-h-bg"),
                layout: &self.sao_blur_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.sao_blur_h_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&targets.sao_vis.view) },
                ],
            });
            run_fs_pass(encoder, "sao-blur-h", &targets.sao_scratch.view, &self.sao_blur_pipe, &[&blur_h_bg]);

            let blur_v_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("sao-blur-v-bg"),
                layout: &self.sao_blur_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.sao_blur_v_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&targets.sao_scratch.view) },
                ],
            });
            run_fs_pass(encoder, "sao-blur-v", &targets.sao_vis.view, &self.sao_blur_pipe, &[&blur_v_bg]);
        }

        (run_sao, ao_strength)
    }
}
