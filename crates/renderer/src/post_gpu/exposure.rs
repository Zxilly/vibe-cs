use crate::gpu::GpuContext;

use super::{
    ENGINE_EXPOSURE_FACTOR, ExposureUniforms, PostProcessInputs, PostProcessStack,
    pass_helpers::run_fs_pass,
};

pub(super) struct ExposurePassResult {
    pub(super) use_auto_exposure: bool,
    pub(super) bias_scale: f32,
    pub(super) fixed_exposure: f32,
    pub(super) active_expo_idx: usize,
}

impl PostProcessStack {
    /// Uploads a map's 3D color-grading LUT (or resets to an identity LUT when `None`).
    /// Reads back the current GPU-adapted auto-exposure scalar (`expo_history`, R32Float 1x1).
    /// Diagnostics only: blocks on a device poll.
    pub fn read_adapted_exposure(&self, gpu: &GpuContext) -> f32 {
        let tex = &self.expo_history[self.expo_history_index].tex;
        let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("post-expo-readback"),
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        enc.copy_texture_to_buffer(
            tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        gpu.queue.submit(Some(enc.finish()));
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = gpu.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        let value = match rx.recv() {
            Ok(Ok(())) => slice
                .get_mapped_range()
                .map_or(f32::NAN, |m| f32::from_le_bytes([m[0], m[1], m[2], m[3]])),
            _ => f32::NAN,
        };
        staging.unmap();
        value
    }

    pub(super) fn run_exposure_pass(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        inputs: &PostProcessInputs<'_>,
    ) -> ExposurePassResult {
        let targets = self.targets.as_mut().expect("targets initialized");
        let device = &self.device;

        // 鈹€鈹€ 2. Auto-Exposure Histogram & Temporal Adaptation 鈹€鈹€
        let use_auto_exposure =
            inputs.exposure.enabled && inputs.exposure.max > inputs.exposure.min;
        let user_bias = inputs.quality.exposure_bias.clamp(0.1, 8.0);
        let map_bias_scale = inputs.exposure.bias_scale.max(1e-4);
        // Apply the user exposure bias once, before the fixed shader curve factor.
        let bias_scale = map_bias_scale * user_bias;
        let fixed_exposure = inputs.tonemap.scale / (ENGINE_EXPOSURE_FACTOR * map_bias_scale);
        let active_expo_idx = if use_auto_exposure {
            let reset = !self.expo_initialized || inputs.reset_history || inputs.dt_seconds < 0.0;
            let src_idx = self.expo_history_index;
            let dst_idx = 1 - src_idx;

            let (metering_lums, metering_bias) =
                inputs.exposure.metering.map_or(([0.0; 4], [0.0; 4]), |m| {
                    (
                        [
                            m.min_shadow_lum,
                            m.max_shadow_lum,
                            m.min_highlight_lum,
                            m.max_highlight_lum,
                        ],
                        [
                            m.exposure_bias_shadows,
                            m.exposure_bias_highlights,
                            1.0,
                            0.0,
                        ],
                    )
                });
            let expo_u = ExposureUniforms {
                reset_history: [f32::from(u8::from(reset)), 0.0, 0.0, 0.0],
                adapt_params: [
                    inputs.exposure.min,
                    inputs.exposure.max,
                    inputs.exposure.speed_up,
                    inputs.exposure.speed_down,
                ],
                frame_params: [
                    inputs.exposure.compensation,
                    if reset {
                        0.0
                    } else {
                        inputs.dt_seconds.max(0.0)
                    },
                    if reset {
                        inputs.exposure_pre_roll.min(256) as f32
                    } else {
                        0.0
                    },
                    0.0,
                ],
                metering_lums,
                metering_bias,
            };
            queue.write_buffer(&self.expo_buf, 0, bytemuck::bytes_of(&expo_u));

            let need_rebuild = !matches!(
                &targets.expo_hist_bg_cache,
                Some((v, _)) if v == inputs.hdr_view
            );
            if need_rebuild {
                let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("expo-hist-bg"),
                    layout: &self.expo_hist_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: self.expo_buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(inputs.hdr_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: self.expo_hist_buf.as_entire_binding(),
                        },
                    ],
                });
                targets.expo_hist_bg_cache = Some((inputs.hdr_view.clone(), bg));
            }
            let hist_bg = &targets
                .expo_hist_bg_cache
                .as_ref()
                .expect("expo hist bg cached")
                .1;
            encoder.clear_buffer(&self.expo_hist_buf, 0, None);
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("expo-histogram"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.expo_hist_pipe);
                pass.set_bind_group(0, hist_bg, &[]);
                pass.dispatch_workgroups(
                    targets.render_w.div_ceil(16),
                    targets.render_h.div_ceil(16),
                    1,
                );
            }
            run_fs_pass(
                encoder,
                "expo-adapt",
                &self.expo_history[dst_idx].view,
                &self.expo_adapt_pipe,
                &[&targets.expo_adapt_bgs[src_idx]],
            );

            self.expo_history_index = dst_idx;
            self.expo_initialized = true;
            dst_idx
        } else {
            self.expo_initialized = false;
            self.expo_history_index
        };

        ExposurePassResult {
            use_auto_exposure,
            bias_scale,
            fixed_exposure,
            active_expo_idx,
        }
    }
}
