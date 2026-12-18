use bytemuck::Zeroable;
use vibe_cs_source_assets::NativeBloom;

use super::{
    BLOOM_MIN_EXTENT, BLOOM_MIP_COUNT, BloomUniforms, PostProcessInputs, PostProcessOptions,
    PostProcessStack, exposure::ExposurePassResult, pass_helpers::run_fs_pass,
};

// client.dll RVAs 0x11eda0c–0x11eda41, data RVA 0x1b07fbc.
pub(super) const MIN_NORMALIZED_BLOOM_STRENGTH: f32 = 0.000_01;

pub(super) struct BloomPassResult {
    pub(super) run_bloom: bool,
    pub(super) add_s: f32,
    pub(super) screen_s: f32,
    pub(super) blur_s: f32,
    pub(super) strongest_bloom: f32,
}

impl PostProcessStack {
    pub(super) fn run_bloom_pass(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        inputs: &PostProcessInputs<'_>,
        options: &PostProcessOptions<'_>,
        expo: &ExposurePassResult,
    ) -> BloomPassResult {
        let targets = self.targets.as_mut().expect("targets initialized");
        let device = &self.device;
        let use_auto_exposure = expo.use_auto_exposure;
        let fixed_exposure = expo.fixed_exposure;
        let active_expo_idx = expo.active_expo_idx;

        // 鈹€鈹€ 3. 5-Mip SourceBloom Pyramid (+ optional isolated smoke-occluded fire bloom) 鈹€鈹€
        let has_fire_bloom = options.fire_bloom_view.is_some();
        let has_map_bloom = inputs.bloom.is_some();
        let bloom_settings = inputs.bloom.unwrap_or(NativeBloom {
            add_strength: 0.0,
            screen_strength: 0.0,
            blur_strength: 0.0,
            threshold: 0.0,
            threshold_width: 0.0,
            skybox_strength: Some(1.0),
            start_value: None,
            blend_mode: Some(0),
            // The authored basepostprocess.vpost blur weights for the effects-only pyramid.
            weights: [0.151_085, 0.151_085, 0.151_085, 0.151_085, 0.395_662],
            tints: [[1.0; 3]; 5],
        });
        let (add_s, screen_s, blur_s) = effective_bloom_strengths(
            &bloom_settings,
            inputs.quality.bloom_enabled && has_map_bloom,
            has_fire_bloom,
        );
        let strongest_bloom = add_s.max(screen_s).max(blur_s);
        let scene_bloom_strength = if inputs.quality.bloom_enabled && has_map_bloom {
            strongest_bloom
        } else {
            0.0
        };
        let effects = options
            .fire_bloom_view
            .unwrap_or(&self.fallback_black_hdr.view);
        let first_mip_w = targets.bloom_mips[0].image.width;
        let first_mip_h = targets.bloom_mips[0].image.height;
        let mip_big_enough = first_mip_w >= BLOOM_MIN_EXTENT && first_mip_h >= BLOOM_MIN_EXTENT;
        let run_bloom = mip_big_enough
            && ((inputs.quality.bloom_enabled && strongest_bloom >= MIN_NORMALIZED_BLOOM_STRENGTH)
                || has_fire_bloom);

        if run_bloom {
            let [offset, inverse_width] = if scene_bloom_strength > 0.0 {
                let width = bloom_settings.threshold_width;
                [-bloom_settings.threshold / width, width.recip()]
            } else {
                [0.0; 2]
            };
            let thresh_u = BloomUniforms {
                thresh_params: [offset, inverse_width, scene_bloom_strength, 0.0],
                exposure_params: [
                    fixed_exposure,
                    f32::from(inputs.pre_exposed()),
                    f32::from(u8::from(use_auto_exposure)),
                    f32::from(u8::from(has_fire_bloom)),
                ],
                pass_params: [0.0, 0.0, first_mip_w as f32, first_mip_h as f32],
                src_tint: [1.0; 4],
                cur_tint: [1.0; 4],
            };
            queue.write_buffer(&self.bloom_thresh_buf, 0, bytemuck::bytes_of(&thresh_u));

            let need_thresh = !matches!(
                &targets.bloom_thresh_bg_cache[active_expo_idx],
                Some((hdr_view, effects_view, _)) if hdr_view == inputs.hdr_view && effects_view == effects
            );
            if need_thresh {
                let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("bloom-thresh-bg"),
                    layout: &self.color_exposure_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: self.bloom_thresh_buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(inputs.hdr_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(effects),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::TextureView(
                                &self.expo_history[active_expo_idx].view,
                            ),
                        },
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: wgpu::BindingResource::Sampler(&self.linear_clamp),
                        },
                    ],
                });
                targets.bloom_thresh_bg_cache[active_expo_idx] =
                    Some((inputs.hdr_view.clone(), effects.clone(), bg));
            }
            let thresh_bg = &targets.bloom_thresh_bg_cache[active_expo_idx]
                .as_ref()
                .expect("bloom thresh cached")
                .2;
            run_fs_pass(
                encoder,
                "bloom-threshold",
                &targets.bloom_mips[0].image.view,
                &self.bloom_thresh_pipe,
                &[thresh_bg],
            );

            // Downsample + separable Gaussian blur per mip (using cached target bind groups)
            for level in 0..BLOOM_MIP_COUNT {
                if level > 0 {
                    run_fs_pass(
                        encoder,
                        "bloom-downsample",
                        &targets.bloom_mips[level].image.view,
                        &self.bloom_down_pipe,
                        &[&targets.bloom_down_bgs[level - 1]],
                    );
                }

                run_fs_pass(
                    encoder,
                    "bloom-blur-h",
                    &targets.bloom_mips[level].scratch.view,
                    &self.bloom_blur_pipe,
                    &[&targets.bloom_blur_h_bgs[level]],
                );

                run_fs_pass(
                    encoder,
                    "bloom-blur-v",
                    &targets.bloom_mips[level].image.view,
                    &self.bloom_blur_pipe,
                    &[&targets.bloom_blur_v_bgs[level]],
                );
            }

            // Combine coarser mips into the finer levels, ending with the four-corner pass.
            let first_up = BLOOM_MIP_COUNT - 2;
            for level in (0..=first_up).rev() {
                let mip = &targets.bloom_mips[level];
                let (src_tint, cur_tint) = upsample_tints(&bloom_settings, level);
                let src = &targets.bloom_mips[level + 1].image;
                let up_u = BloomUniforms {
                    pass_params: bloom_combine_uv(src.width, src.height),
                    src_tint,
                    cur_tint,
                    ..BloomUniforms::zeroed()
                };
                queue.write_buffer(&self.bloom_up_bufs[level], 0, bytemuck::bytes_of(&up_u));
                let pipe = if level == 0 {
                    &self.bloom_final_pipe
                } else {
                    &self.bloom_tent_pipe
                };
                run_fs_pass(
                    encoder,
                    "bloom-upsample",
                    &mip.scratch.view,
                    pipe,
                    &[&targets.bloom_up_bgs[level]],
                );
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
        _ => (
            bloom.add_strength,
            bloom.screen_strength,
            bloom.blur_strength,
        ),
    }
}

/// Composite blend strengths. Without map scene bloom (quality toggle off or no VPOST bloom) the
/// pyramid only holds the isolated fire/HE radiance, so it is added at unit strength: the map's
/// blur/screen modes must not dim the whole scene by `1 - blur` or remap the fire glow.
pub(super) fn effective_bloom_strengths(
    bloom: &NativeBloom,
    scene_bloom: bool,
    fire_bloom: bool,
) -> (f32, f32, f32) {
    if scene_bloom {
        bloom_strengths(bloom)
    } else if fire_bloom {
        (1.0, 0.0, 0.0)
    } else {
        (0.0, 0.0, 0.0)
    }
}

pub(super) fn weighted_tint(bloom: &NativeBloom, idx: usize) -> [f32; 4] {
    let w = bloom.weights[idx];
    let t = bloom.tints[idx];
    [t[0] * w, t[1] * w, t[2] * w, 0.0]
}

/// `(src_tint, cur_tint)` for the up-pass writing `level`: each of the 5 pyramid levels is scaled by
/// exactly its own `m_flBlurWeight[i] * m_vBlurTint[i]` once (top mip as `src` of the first up-pass,
/// every other level as `cur`); already-tinted upsampled chains pass through at unit tint.
pub(super) fn upsample_tints(bloom: &NativeBloom, level: usize) -> ([f32; 4], [f32; 4]) {
    let top_mip = BLOOM_MIP_COUNT - 1;
    let src = if level + 1 == top_mip {
        weighted_tint(bloom, top_mip)
    } else {
        [1.0, 1.0, 1.0, 0.0]
    };
    (src, weighted_tint(bloom, level))
}

/// client.dll RVAs 0x120186a–0x12018db (compact mip textures).
/// The previous mip covers two destination pixels per texel. The upper
/// bound addresses its last texel center even when the destination is odd.
pub(super) fn bloom_combine_uv(width: u32, height: u32) -> [f32; 4] {
    let [w, h] = [width as f32, height as f32];
    [0.5 / w, 0.5 / h, (w - 0.5) / w, (h - 0.5) / h]
}
