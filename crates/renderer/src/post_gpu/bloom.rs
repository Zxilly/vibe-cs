use bytemuck::Zeroable;
use vibe_cs_source_assets::NativeBloom;

use super::{
    BLOOM_MIN_EXTENT, BLOOM_MIP_COUNT, BloomUniforms, PostProcessInputs, PostProcessOptions,
    PostProcessStack,
    exposure::ExposurePassResult,
    pass_helpers::{run_additive_fs_pass, run_fs_pass},
};

pub(super) struct BloomPassResult {
    pub(super) run_bloom: bool,
    pub(super) add_s: f32,
    pub(super) screen_s: f32,
    pub(super) blur_s: f32,
    pub(super) strongest_bloom: f32,
}

impl PostProcessStack {
    pub(super) fn run_bloom_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        inputs: &PostProcessInputs<'_>,
        options: &PostProcessOptions<'_>,
        expo: &ExposurePassResult,
    ) -> BloomPassResult {
        let targets = self.targets.as_ref().expect("targets initialized");
        let device = &self.device;
        let use_auto_exposure = expo.use_auto_exposure;
        let bias_scale = expo.bias_scale;
        let fixed_exposure = expo.fixed_exposure;
        let active_expo_idx = expo.active_expo_idx;

        // 鈹€鈹€ 3. 4-Mip SourceBloom Pyramid (+ optional isolated smoke-occluded fire bloom) 鈹€鈹€
        let has_fire_bloom = options.fire_bloom_view.is_some();
        let has_map_bloom = inputs.bloom.is_some();
        let bloom_settings = inputs.bloom.unwrap_or(NativeBloom {
            add_strength: if has_fire_bloom { 1.0 } else { 0.25 },
            screen_strength: 0.0,
            blur_strength: 0.0,
            threshold: 1.05,
            threshold_width: 1.661,
            skybox_strength: Some(1.0),
            start_value: None,
            blend_mode: Some(0),
            weights: [0.2; 5],
            tints: [[1.0; 3]; 5],
        });
        let (add_s, screen_s, blur_s) = bloom_strengths(&bloom_settings);
        let strongest_bloom = add_s.max(screen_s).max(blur_s);
        let scene_bloom_strength = if inputs.quality.bloom_enabled && (has_map_bloom || !has_fire_bloom) {
            strongest_bloom
        } else {
            0.0
        };
        let first_mip = &targets.bloom_mips[0];
        let mip_big_enough = first_mip.image.width >= BLOOM_MIN_EXTENT
            && first_mip.image.height >= BLOOM_MIN_EXTENT;
        let run_bloom = mip_big_enough
            && ((inputs.quality.bloom_enabled && strongest_bloom > 1e-5) || has_fire_bloom);

        if run_bloom {
            let sky_s = bloom_settings.skybox_strength.unwrap_or(1.0).max(0.0);
            let thresh_u = BloomUniforms {
                thresh_params: [
                    bloom_settings.threshold,
                    bloom_settings.threshold_width.max(0.0001),
                    scene_bloom_strength,
                    sky_s,
                ],
                exposure_params: [
                    fixed_exposure,
                    bias_scale,
                    if use_auto_exposure { 1.0 } else { 0.0 },
                    if (sky_s - 1.0).abs() > 1e-4 { 1.0 } else { 0.0 },
                ],
                pass_params: [0.0, 0.0, first_mip.image.width as f32, first_mip.image.height as f32],
                src_tint: [1.0; 4],
                cur_tint: [1.0; 4],
            };
            queue.write_buffer(&self.bloom_thresh_buf, 0, bytemuck::bytes_of(&thresh_u));

            let (b_bgl, b_pipe) = if inputs.depth_multisampled {
                (&self.bloom_msaa_bgl, &self.bloom_thresh_msaa_pipe)
            } else {
                (&self.bloom_single_bgl, &self.bloom_thresh_single_pipe)
            };
            let thresh_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("bloom-thresh-bg"),
                layout: b_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.bloom_thresh_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(inputs.hdr_view) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&self.expo_history[active_expo_idx].view) },
                    wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&self.linear_clamp) },
                    wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(inputs.depth_view) },
                ],
            });
            run_fs_pass(encoder, "bloom-threshold", &first_mip.image.view, b_pipe, &[&thresh_bg]);

            // Composite isolated smoke-occluded fire/HE bloom radiance additively into mip 0
            // before the 4-mip Gaussian blur & tent upsample chain (`968dc392:sourceBloom.ts`).
            if let Some(fire_view) = options.fire_bloom_view {
                let fire_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("fire-bloom-add-bg"),
                    layout: &self.fire_bloom_bgl,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(fire_view) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.linear_clamp) },
                    ],
                });
                run_additive_fs_pass(
                    encoder,
                    "bloom-add-fire",
                    &first_mip.image.view,
                    &self.fire_bloom_add_pipe,
                    &[&fire_bg],
                );
            }

            // Downsample + separable Gaussian blur per mip
            for level in 0..BLOOM_MIP_COUNT {
                if level > 0 {
                    let prev_view = &targets.bloom_mips[level - 1].image.view;
                    let down_u = BloomUniforms::zeroed();
                    queue.write_buffer(&self.bloom_down_bufs[level - 1], 0, bytemuck::bytes_of(&down_u));
                    let down_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("bloom-down-bg"),
                        layout: &self.bloom_filter_bgl,
                        entries: &[
                            wgpu::BindGroupEntry { binding: 0, resource: self.bloom_down_bufs[level - 1].as_entire_binding() },
                            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(prev_view) },
                            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&self.fallback_black_hdr.view) },
                            wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&self.linear_clamp) },
                        ],
                    });
                    run_fs_pass(
                        encoder,
                        "bloom-downsample",
                        &targets.bloom_mips[level].image.view,
                        &self.bloom_down_pipe,
                        &[&down_bg],
                    );
                }

                let blur_h_u = BloomUniforms {
                    pass_params: [1.0, 0.0, 0.0, 0.0],
                    ..BloomUniforms::zeroed()
                };
                let blur_v_u = BloomUniforms {
                    pass_params: [0.0, 1.0, 0.0, 0.0],
                    ..BloomUniforms::zeroed()
                };
                queue.write_buffer(&self.bloom_blur_h_bufs[level], 0, bytemuck::bytes_of(&blur_h_u));
                queue.write_buffer(&self.bloom_blur_v_bufs[level], 0, bytemuck::bytes_of(&blur_v_u));

                let blur_h_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("bloom-blur-h-bg"),
                    layout: &self.bloom_filter_bgl,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: self.bloom_blur_h_bufs[level].as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&targets.bloom_mips[level].image.view) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&self.fallback_black_hdr.view) },
                        wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&self.linear_clamp) },
                    ],
                });
                run_fs_pass(
                    encoder,
                    "bloom-blur-h",
                    &targets.bloom_mips[level].scratch.view,
                    &self.bloom_blur_pipe,
                    &[&blur_h_bg],
                );

                let blur_v_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("bloom-blur-v-bg"),
                    layout: &self.bloom_filter_bgl,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: self.bloom_blur_v_bufs[level].as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&targets.bloom_mips[level].scratch.view) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&self.fallback_black_hdr.view) },
                        wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&self.linear_clamp) },
                    ],
                });
                run_fs_pass(
                    encoder,
                    "bloom-blur-v",
                    &targets.bloom_mips[level].image.view,
                    &self.bloom_blur_pipe,
                    &[&blur_v_bg],
                );
            }

            // Tent upsample pyramid: level 2 -> 1 -> 0 (final 4-corner)
            let top_mip = BLOOM_MIP_COUNT - 1;
            let first_up = top_mip - 1;
            for level in (0..=first_up).rev() {
                let src_view = if level == first_up {
                    &targets.bloom_mips[top_mip].image.view
                } else {
                    &targets.bloom_mips[level + 1].scratch.view
                };
                let mip = &targets.bloom_mips[level];
                let src_tint = if level == first_up {
                    weighted_tint(&bloom_settings, BLOOM_MIP_COUNT)
                } else {
                    [1.0, 1.0, 1.0, 0.0]
                };
                let mut cur_tint = weighted_tint(&bloom_settings, level + 1);
                if level == 0 {
                    let t0 = weighted_tint(&bloom_settings, 0);
                    cur_tint[0] += t0[0];
                    cur_tint[1] += t0[1];
                    cur_tint[2] += t0[2];
                }
                let up_u = BloomUniforms {
                    pass_params: [0.0, 0.0, mip.image.width as f32, mip.image.height as f32],
                    src_tint,
                    cur_tint,
                    ..BloomUniforms::zeroed()
                };
                queue.write_buffer(&self.bloom_up_bufs[level], 0, bytemuck::bytes_of(&up_u));
                let up_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("bloom-up-bg"),
                    layout: &self.bloom_filter_bgl,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: self.bloom_up_bufs[level].as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(src_view) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&mip.image.view) },
                        wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&self.linear_clamp) },
                    ],
                });
                let pipe = if level == 0 {
                    &self.bloom_final_pipe
                } else {
                    &self.bloom_tent_pipe
                };
                run_fs_pass(encoder, "bloom-upsample", &mip.scratch.view, pipe, &[&up_bg]);
            }
        }

        BloomPassResult {
            run_bloom,
            add_s,
            screen_s,
            blur_s,
            strongest_bloom,
        }
    }
}

fn bloom_strengths(bloom: &NativeBloom) -> (f32, f32, f32) {
    match bloom.blend_mode {
        Some(0) => (bloom.add_strength, 0.0, 0.0),
        Some(1) => (0.0, bloom.screen_strength, 0.0),
        Some(2) => (0.0, 0.0, bloom.blur_strength),
        _ => (bloom.add_strength, bloom.screen_strength, bloom.blur_strength),
    }
}

fn weighted_tint(bloom: &NativeBloom, idx: usize) -> [f32; 4] {
    let i = idx.min(4);
    let w = bloom.weights[i];
    let t = bloom.tints[i];
    [t[0] * w, t[1] * w, t[2] * w, 0.0]
}
