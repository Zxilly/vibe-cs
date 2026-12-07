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
        let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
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
        let targets = self.targets.as_ref().expect("targets initialized");
        let device = &self.device;

        // 鈹€鈹€ 2. Auto-Exposure Histogram & Temporal Adaptation 鈹€鈹€
        let use_auto_exposure = inputs.exposure.enabled && inputs.exposure.max > inputs.exposure.min;
        let user_bias = inputs.quality.exposure_bias.clamp(0.1, 8.0);
        let map_bias_scale = inputs.exposure.bias_scale.max(1e-4);
        // Apply user exposure_bias once through bias_scale while keeping tone_range.y fixed at 2.8 (P2-2).
        let bias_scale = map_bias_scale * user_bias;
        let fixed_exposure = inputs.tonemap.scale / (ENGINE_EXPOSURE_FACTOR * map_bias_scale);
        let active_expo_idx = if use_auto_exposure {
            let reset = !self.expo_initialized || inputs.reset_history || inputs.dt_seconds < 0.0;
            let src_idx = self.expo_history_index;
            let dst_idx = 1 - src_idx;

            let (bounded, m_bounds, m_bias) = match inputs.exposure.metering {
                Some(m) => {
                    let sh = m.min_shadow_lum >= 0.0 && m.max_shadow_lum > m.min_shadow_lum;
                    let hi = m.min_highlight_lum >= 0.0 && m.max_highlight_lum > m.min_highlight_lum;
                    (
                        sh || hi,
                        [
                            if sh { m.max_shadow_lum } else { 0.0 },
                            if sh { 1.0 / (m.max_shadow_lum - m.min_shadow_lum) } else { 0.0 },
                            if hi { m.min_highlight_lum } else { 0.0 },
                            if hi { 1.0 / (m.max_highlight_lum - m.min_highlight_lum) } else { 0.0 },
                        ],
                        [
                            if sh { m.exposure_bias_shadows } else { 0.0 },
                            if hi { m.exposure_bias_highlights } else { 0.0 },
                        ],
                    )
                }
                None => (false, [0.0; 4], [0.0; 2]),
            };

            let expo_u = ExposureUniforms {
                metering_bounds: m_bounds,
                metering_flags: [
                    m_bias[0],
                    m_bias[1],
                    if bounded { 1.0 } else { 0.0 },
                    if reset { 1.0 } else { 0.0 },
                ],
                adapt_params: [
                    inputs.exposure.min.max(1e-4),
                    inputs.exposure.max.max(inputs.exposure.min + 1e-4),
                    inputs.exposure.speed_up.max(0.0),
                    inputs.exposure.speed_down.max(0.0),
                ],
                frame_params: [
                    inputs.exposure.compensation.max(1e-4),
                    if reset { 0.0 } else { inputs.dt_seconds.max(0.0) },
                    (targets.render_w * targets.render_h) as f32,
                    0.0,
                ],
            };
            queue.write_buffer(&self.expo_buf, 0, bytemuck::bytes_of(&expo_u));

            let meter_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("expo-meter-bg"),
                layout: &self.expo_meter_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.expo_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(inputs.hdr_view) },
                ],
            });
            run_fs_pass(encoder, "expo-meter", &targets.expo_tiles.view, &self.expo_meter_pipe, &[&meter_bg]);

            let reduce_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("expo-reduce-bg"),
                layout: &self.expo_reduce_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.expo_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&targets.expo_tiles.view) },
                ],
            });
            run_fs_pass(encoder, "expo-reduce", &targets.expo_groups.view, &self.expo_reduce_pipe, &[&reduce_bg]);

            let adapt_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("expo-adapt-bg"),
                layout: &self.expo_adapt_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.expo_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&targets.expo_groups.view) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&self.expo_history[src_idx].view) },
                ],
            });
            run_fs_pass(encoder, "expo-adapt", &self.expo_history[dst_idx].view, &self.expo_adapt_pipe, &[&adapt_bg]);

            self.expo_history_index = dst_idx;
            self.expo_initialized = true;
            dst_idx
        } else {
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
