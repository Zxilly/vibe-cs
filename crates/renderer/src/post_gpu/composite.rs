use crate::pipelines::PostUniforms;

use super::{
    BLOOM_BASE_DIVISOR, CompositeUniforms, DEFAULT_FULL_SCREEN_GAMMA, ENGINE_EXPOSURE_FACTOR,
    PostProcessInputs, PostProcessOptions, PostProcessStack, REFERENCE_GAMMA, SAO_DEPTH_KEY_SCALE,
    bloom::BloomPassResult,
    exposure::ExposurePassResult,
    pass_helpers::run_fs_pass,
};

impl PostProcessStack {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_composite_pass(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        inputs: &PostProcessInputs<'_>,
        options: &PostProcessOptions<'_>,
        output_view: &wgpu::TextureView,
        present_hdr_view: &wgpu::TextureView,
        z_near: f32,
        z_far: f32,
        one_minus_n_over_f: f32,
        run_sao: bool,
        ao_strength: f32,
        expo: &ExposurePassResult,
        bloom: &BloomPassResult,
    ) {
        self.grain_time = (self.grain_time + inputs.dt_seconds.max(0.0)) % 64.0;
        let grain_time = self.grain_time;
        let targets = self.targets.as_mut().expect("targets initialized");
        let device = &self.device;
        let first_mip_w = targets.bloom_mips[0].image.width;
        let first_mip_h = targets.bloom_mips[0].image.height;
        let use_auto_exposure = expo.use_auto_exposure;
        let bias_scale = expo.bias_scale;
        let fixed_exposure = expo.fixed_exposure;
        let active_expo_idx = expo.active_expo_idx;
        let run_bloom = bloom.run_bloom;
        let add_s = bloom.add_s;
        let screen_s = bloom.screen_s;
        let blur_s = bloom.blur_s;
        let strongest_bloom = bloom.strongest_bloom;

        // 鈹€鈹€ 5. Final Composite (SAO + Exposure + Bloom + Filmic Tonemap + 3D LUT + Letterbox) 鈹€鈹€
        let post_g0 = PostUniforms {
            tone_curve: [
                inputs.tonemap.p,
                inputs.tonemap.q,
                inputs.tonemap.r,
                inputs.tonemap.s,
            ],
            tone_range: [
                inputs.tonemap.u,
                ENGINE_EXPOSURE_FACTOR,
                inputs.tonemap.white,
                inputs.tonemap.gain,
            ],
            aperture: inputs.aperture,
            post_flags: [
                if inputs.letterbox_enabled { 1.0 } else { 0.0 },
                z_near,
                z_far,
                0.0,
            ],
            proj_info: [targets.out_w as f32, targets.out_h as f32, 1.0, 1.0],
            effect_params: [0.0; 4],
        };
        queue.write_buffer(&self.post_g0_buf, 0, bytemuck::bytes_of(&post_g0));

        let (norm_add, norm_screen, norm_blur) = if strongest_bloom >= 1e-5 {
            (
                add_s / strongest_bloom,
                screen_s / strongest_bloom,
                blur_s / strongest_bloom,
            )
        } else {
            (1.0, 0.0, 0.0)
        };
        let bw = first_mip_w as f32;
        let bh = first_mip_h as f32;
        let rw_f = targets.render_w as f32;
        let rh_f = targets.render_h as f32;
        let bloom_uv = [
            rw_f / (BLOOM_BASE_DIVISOR as f32 * bw),
            rh_f / (BLOOM_BASE_DIVISOR as f32 * bh),
            ((BLOOM_BASE_DIVISOR as f32 * bw - 2.0) / rw_f).clamp(0.0, 1.0),
            ((BLOOM_BASE_DIVISOR as f32 * bh - 2.0) / rh_f).clamp(0.0, 1.0),
        ];

        let lut_scale = if self.lut.has_lut {
            (self.lut.size - 1) as f32 / self.lut.size as f32
        } else {
            0.0
        };
        let lut_offset = if self.lut.has_lut {
            0.5 / self.lut.size as f32
        } else {
            0.5
        };

        let gamma = if options.full_screen_gamma.is_finite() && options.full_screen_gamma > 0.05 {
            options.full_screen_gamma
        } else {
            DEFAULT_FULL_SCREEN_GAMMA
        };
        let gamma_ratio = gamma / REFERENCE_GAMMA;

        let comp_g1 = CompositeUniforms {
            bloom_uv,
            bloom_weights: [norm_add, norm_screen, norm_blur, if run_bloom { blur_s } else { 0.0 }],
            exposure_info: [
                fixed_exposure,
                bias_scale,
                if use_auto_exposure { 1.0 } else { 0.0 },
                if run_bloom { 1.0 } else { 0.0 },
            ],
            lut_info: [
                lut_scale,
                lut_offset,
                inputs.color_correction_default_weight.clamp(0.0, 1.0),
                if self.lut.has_lut { 1.0 } else { 0.0 },
            ],
            ao_info: [
                z_near,
                one_minus_n_over_f,
                if run_sao { ao_strength } else { 0.0 },
                SAO_DEPTH_KEY_SCALE,
            ],
            misc: [rw_f, rh_f, gamma_ratio, inputs.fade_mode],
            fade_color: inputs.fade_color,
            vignette: [
                inputs.effects.vignette_start,
                inputs.effects.vignette_end,
                inputs.effects.vignette_strength,
                inputs.effects.grain_strength,
            ],
            effects: [
                inputs.effects.local_contrast,
                inputs.effects.chromatic_aberration,
                grain_time,
                0.0,
            ],
        };
        queue.write_buffer(&self.comp_g1_buf, 0, bytemuck::bytes_of(&comp_g1));

        let (g0_bgl, comp_pipe) = if inputs.depth_multisampled {
            (&self.comp_g0_msaa_bgl, &self.comp_msaa_pipe)
        } else {
            (&self.comp_g0_single_bgl, &self.comp_single_pipe)
        };
        let need_g0 = !matches!(
            &targets.comp_g0_bg_cache,
            Some((pv, dv, msaa, _)) if pv == present_hdr_view && dv == inputs.depth_view && *msaa == inputs.depth_multisampled
        );
        if need_g0 {
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("post-comp-g0-bg"),
                layout: g0_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.post_g0_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(present_hdr_view) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.linear_clamp) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(inputs.depth_view) },
                ],
            });
            targets.comp_g0_bg_cache =
                Some((present_hdr_view.clone(), inputs.depth_view.clone(), inputs.depth_multisampled, bg));
        }

        let smoke_mask_view = options
            .smoke_mask_view
            .unwrap_or(&self.fallback_smoke_zero.view);
        let vm_depth_view = options
            .vm_depth_view
            .unwrap_or(&self.fallback_vm_depth_one.view);
        let need_g1 = !matches!(
            &targets.comp_g1_bg_cache[active_expo_idx],
            Some((s, b, sm, vm, _))
                if *s == run_sao && *b == run_bloom && sm == smoke_mask_view && vm == vm_depth_view
        );
        if need_g1 {
            let sao_view = if run_sao {
                &targets.sao_vis.view
            } else {
                &self.fallback_sao_white.view
            };
            let bloom_view = if run_bloom {
                &targets.bloom_mips[0].scratch.view
            } else {
                &self.fallback_black_hdr.view
            };
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("post-comp-g1-bg"),
                layout: &self.comp_g1_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.comp_g1_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(sao_view) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(bloom_view) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&self.expo_history[active_expo_idx].view) },
                    wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&self.lut.view) },
                    wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::Sampler(&self.linear_clamp) },
                    wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(smoke_mask_view) },
                    wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::TextureView(vm_depth_view) },
                ],
            });
            targets.comp_g1_bg_cache[active_expo_idx] =
                Some((run_sao, run_bloom, smoke_mask_view.clone(), vm_depth_view.clone(), bg));
        }
        let comp_g0_bg = &targets.comp_g0_bg_cache.as_ref().expect("comp g0 cached").3;
        let comp_g1_bg = &targets.comp_g1_bg_cache[active_expo_idx].as_ref().expect("comp g1 cached").4;

        run_fs_pass(
            encoder,
            "post-composite",
            output_view,
            comp_pipe,
            &[comp_g0_bg, comp_g1_bg],
        );
    }
}
