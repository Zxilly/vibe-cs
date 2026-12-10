use crate::pipelines::PostUniforms;

use super::{
    BLOOM_BASE_DIVISOR, CompositeUniforms, DEFAULT_FULL_SCREEN_GAMMA, ENGINE_EXPOSURE_FACTOR,
    PostProcessInputs, PostProcessOptions, PostProcessStack, REFERENCE_GAMMA,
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
            post_flags: [u32::from(inputs.letterbox_enabled) as f32, 0.0, 0.0, 0.0],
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
                self.dither_strength,
            ],
        };
        queue.write_buffer(&self.comp_g1_buf, 0, bytemuck::bytes_of(&comp_g1));

        let need_g0 = !matches!(
            &targets.comp_g0_bg_cache,
            Some((view, _)) if view == present_hdr_view
        );
        if need_g0 {
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("post-comp-g0-bg"),
                layout: &self.comp_g0_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.post_g0_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(present_hdr_view) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.linear_clamp) },
                ],
            });
            targets.comp_g0_bg_cache =
                Some((present_hdr_view.clone(), bg));
        }

        let need_g1 = !matches!(
            &targets.comp_g1_bg_cache[active_expo_idx],
            Some((bloom_enabled, _)) if *bloom_enabled == run_bloom
        );
        if need_g1 {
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
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(bloom_view) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&self.expo_history[active_expo_idx].view) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&self.lut.view) },
                    wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&self.linear_clamp) },
                ],
            });
            targets.comp_g1_bg_cache[active_expo_idx] =
                Some((run_bloom, bg));
        }
        let comp_g0_bg = &targets.comp_g0_bg_cache.as_ref().expect("comp g0 cached").1;
        let comp_g1_bg = &targets.comp_g1_bg_cache[active_expo_idx].as_ref().expect("comp g1 cached").1;

        run_fs_pass(
            encoder,
            "post-composite",
            output_view,
            &self.comp_pipe,
            &[comp_g0_bg, comp_g1_bg],
        );
    }
}
