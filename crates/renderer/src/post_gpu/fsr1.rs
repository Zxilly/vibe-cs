use super::{Fsr1Uniforms, PostProcessInputs, PostProcessStack, pass_helpers::run_fs_pass};

impl PostProcessStack {
    pub(super) fn run_fsr1_pass<'a>(
        &'a self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        inputs: &PostProcessInputs<'a>,
    ) -> &'a wgpu::TextureView {
        let targets = self.targets.as_ref().expect("targets initialized");
        let device = &self.device;

        // 鈹€鈹€ 4. Spatial FSR 1 (EASU + RCAS) 鈹€鈹€
        let needs_upscale = targets.render_w != targets.out_w || targets.render_h != targets.out_h;
        let sharpness = inputs.quality.fsr_sharpness.clamp(0.0, 1.0);
        let run_fsr = needs_upscale || sharpness > 0.01;
        let present_hdr_view: &wgpu::TextureView = if run_fsr {
            let fsr_u = Fsr1Uniforms {
                params: [sharpness, 0.0, 0.0, 0.0],
            };
            queue.write_buffer(&self.fsr1_buf, 0, bytemuck::bytes_of(&fsr_u));

            let rcas_input_view = if needs_upscale {
                let easu_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("fsr1-easu-bg"),
                    layout: &self.fsr1_bgl,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: self.fsr1_buf.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(inputs.hdr_view) },
                    ],
                });
                run_fs_pass(encoder, "fsr1-easu", &targets.fsr_easu.view, &self.fsr1_easu_pipe, &[&easu_bg]);
                &targets.fsr_easu.view
            } else {
                inputs.hdr_view
            };

            if sharpness > 0.01 {
                let rcas_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("fsr1-rcas-bg"),
                    layout: &self.fsr1_bgl,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: self.fsr1_buf.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(rcas_input_view) },
                    ],
                });
                run_fs_pass(encoder, "fsr1-rcas", &targets.fsr_rcas.view, &self.fsr1_rcas_pipe, &[&rcas_bg]);
                &targets.fsr_rcas.view
            } else {
                rcas_input_view
            }
        } else {
            inputs.hdr_view
        };
        present_hdr_view
    }

    /// Runs only the RCAS sharpening pass over an already display-resolution HDR view (used after
    /// NVIDIA DLSS 4 when `fsr_sharpness > 0.01`, since DLSS 4 deprecates built-in sharpening).
    pub(super) fn run_rcas_only<'a>(
        &'a self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        source_view: &'a wgpu::TextureView,
        sharpness: f32,
    ) -> &'a wgpu::TextureView {
        let sharpness = sharpness.clamp(0.0, 1.0);
        if sharpness <= 0.01 {
            return source_view;
        }
        let targets = self.targets.as_ref().expect("targets initialized");
        let fsr_u = Fsr1Uniforms {
            params: [sharpness, 0.0, 0.0, 0.0],
        };
        queue.write_buffer(&self.fsr1_buf, 0, bytemuck::bytes_of(&fsr_u));
        let rcas_bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("dlss-rcas-bg"),
            layout: &self.fsr1_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.fsr1_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(source_view),
                },
            ],
        });
        run_fs_pass(
            encoder,
            "dlss-rcas",
            &targets.fsr_rcas.view,
            &self.fsr1_rcas_pipe,
            &[&rcas_bg],
        );
        &targets.fsr_rcas.view
    }
}
