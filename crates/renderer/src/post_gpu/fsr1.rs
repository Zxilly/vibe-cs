use super::{Fsr1Uniforms, PostProcessInputs, PostProcessStack, pass_helpers::run_fs_pass};

impl PostProcessStack {
    pub(super) fn run_fsr1_pass(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        inputs: &PostProcessInputs<'_>,
    ) -> wgpu::TextureView {
        let targets = self.targets.as_mut().expect("targets initialized");
        let device = &self.device;

        // ── 4. Spatial FSR 1 (EASU + RCAS) ──
        let needs_upscale = targets.render_w != targets.out_w || targets.render_h != targets.out_h;
        let sharpness = inputs.quality.fsr_sharpness.clamp(0.0, 1.0);
        let run_fsr = needs_upscale || sharpness > 0.01;
        if !run_fsr {
            return inputs.hdr_view.clone();
        }

        let fsr_u = Fsr1Uniforms {
            params: [sharpness, f32::from(inputs.pre_exposed()), 0.0, 0.0],
        };
        queue.write_buffer(&self.fsr1_buf, 0, bytemuck::bytes_of(&fsr_u));

        let rcas_input_view = if needs_upscale {
            let need_easu = !matches!(
                &targets.fsr1_easu_bg_cache,
                Some((v, _)) if v == inputs.hdr_view
            );
            if need_easu {
                let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("fsr1-easu-bg"),
                    layout: &self.fsr1_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: self.fsr1_buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(inputs.hdr_view),
                        },
                    ],
                });
                targets.fsr1_easu_bg_cache = Some((inputs.hdr_view.clone(), bg));
            }
            let easu_bg = &targets.fsr1_easu_bg_cache.as_ref().expect("easu bg cached").1;
            run_fs_pass(
                encoder,
                "fsr1-easu",
                &targets.fsr_easu.view,
                &self.fsr1_easu_pipe,
                &[easu_bg],
            );
            targets.fsr_easu.view.clone()
        } else {
            inputs.hdr_view.clone()
        };

        if sharpness > 0.01 {
            let need_rcas = !matches!(
                &targets.fsr1_rcas_bg_cache,
                Some((v, _)) if v == &rcas_input_view
            );
            if need_rcas {
                let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("fsr1-rcas-bg"),
                    layout: &self.fsr1_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: self.fsr1_buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&rcas_input_view),
                        },
                    ],
                });
                targets.fsr1_rcas_bg_cache = Some((rcas_input_view, bg));
            }
            let rcas_bg = &targets.fsr1_rcas_bg_cache.as_ref().expect("rcas bg cached").1;
            run_fs_pass(
                encoder,
                "fsr1-rcas",
                &targets.fsr_rcas.view,
                &self.fsr1_rcas_pipe,
                &[rcas_bg],
            );
            targets.fsr_rcas.view.clone()
        } else {
            rcas_input_view
        }
    }

    /// Runs only the RCAS sharpening pass over an already display-resolution HDR view (used after
    /// NVIDIA DLSS 4 when `fsr_sharpness > 0.01`, since DLSS 4 deprecates built-in sharpening).
    pub(super) fn run_rcas_only(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        source_view: &wgpu::TextureView,
        sharpness: f32,
    ) -> wgpu::TextureView {
        let sharpness = sharpness.clamp(0.0, 1.0);
        if sharpness <= 0.01 {
            return source_view.clone();
        }
        let targets = self.targets.as_mut().expect("targets initialized");
        let fsr_u = Fsr1Uniforms {
            params: [sharpness, 0.0, 0.0, 0.0],
        };
        queue.write_buffer(&self.fsr1_buf, 0, bytemuck::bytes_of(&fsr_u));
        let need_rcas = !matches!(
            &targets.fsr1_rcas_bg_cache,
            Some((v, _)) if v == source_view
        );
        if need_rcas {
            let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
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
            targets.fsr1_rcas_bg_cache = Some((source_view.clone(), bg));
        }
        let rcas_bg = &targets.fsr1_rcas_bg_cache.as_ref().expect("rcas bg cached").1;
        run_fs_pass(
            encoder,
            "dlss-rcas",
            &targets.fsr_rcas.view,
            &self.fsr1_rcas_pipe,
            &[rcas_bg],
        );
        targets.fsr_rcas.view.clone()
    }
}
