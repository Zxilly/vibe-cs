use vibe_cs_source_assets::{
    NativeBloom, NativeColorLut, NativeExposure, NativeExposureMetering, NativeTonemap,
};

use super::*;
use crate::{
    engine::QualityLevel,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};

pub(super) fn sample_tonemap() -> NativeTonemap {
    NativeTonemap {
        shoulder: 1.0,
        linear_strength: 0.30,
        linear_angle: 0.22 / 0.30,
        toe_strength: 0.06,
        toe_num: 0.0,
        toe_den: 1.0,
        scale: 2.8,
        white: 11.2,
        gain: 1.08,
    }
}

pub(super) fn sample_exposure(enabled: bool) -> NativeExposure {
    NativeExposure {
        enabled,
        min: 0.25,
        max: 4.0,
        speed_up: 3.0,
        speed_down: 1.5,
        bias_scale: 1.0,
        compensation: 1.0,
        metering: Some(NativeExposureMetering {
            min_shadow_lum: 0.02,
            max_shadow_lum: 0.08,
            min_highlight_lum: 1.5,
            max_highlight_lum: 4.0,
            exposure_bias_shadows: -0.25,
            exposure_bias_highlights: 0.25,
        }),
    }
}

pub(super) fn readback_rgba8(gpu: &GpuContext, tex: &wgpu::Texture, w: u32, h: u32) -> Vec<u8> {
    let padded_bpr = (w * 4).div_ceil(256) * 256;
    let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("post-test-staging"),
        size: u64::from(padded_bpr * h),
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
                bytes_per_row: Some(padded_bpr),
                rows_per_image: Some(h),
            },
        },
        wgpu::Extent3d {
            width: w,
            height: h,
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
    rx.recv().expect("map recv").expect("map ok");
    let mapped = slice.get_mapped_range().expect("mapped range");
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for row in 0..h as usize {
        let start = row * padded_bpr as usize;
        out.extend_from_slice(&mapped[start..start + (w as usize) * 4]);
    }
    drop(mapped);
    staging.unmap();
    out
}

#[test]
fn post_process_stack_compiles_and_executes_all_passes_on_vulkan() {
    let gpu = GpuContext::new(None).expect("gpu context");
    let mut stack = PostProcessStack::new(&gpu);

    // Upload a synthetic 16^3 warm color-grading LUT
    let lut_size = 16usize;
    let mut lut_data = Vec::with_capacity(lut_size * lut_size * lut_size * 4);
    for b in 0..lut_size {
        for g in 0..lut_size {
            for r in 0..lut_size {
                let rf = (r as f32 / (lut_size - 1) as f32 * 255.0).round() as u8;
                let gf = (g as f32 / (lut_size - 1) as f32 * 240.0).round() as u8;
                let bf = (b as f32 / (lut_size - 1) as f32 * 220.0).round() as u8;
                lut_data.extend_from_slice(&[rf, gf, bf, 255]);
            }
        }
    }
    stack.upload_lut(
        &gpu,
        Some(&NativeColorLut {
            size: lut_size,
            data: lut_data,
        }),
    );

    // Render resolution 160x90 -> Output resolution 320x180 (exercises FSR 1 EASU + RCAS + SAO + Bloom + Exposure + LUT + Letterbox)
    let (rw, rh, ow, oh) = (160u32, 90u32, 320u32, 180u32);
    stack.ensure_targets(&gpu, rw, rh, ow, oh);

    let hdr_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test-hdr"),
        size: wgpu::Extent3d {
            width: rw,
            height: rh,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let depth_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test-depth"),
        size: wgpu::Extent3d {
            width: rw,
            height: rh,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let out_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test-out"),
        size: wgpu::Extent3d {
            width: ow,
            height: oh,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });

    let hdr_view = hdr_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let out_view = out_tex.create_view(&wgpu::TextureViewDescriptor::default());

    // Clear HDR to bright mid-tone linear color (0.8, 0.5, 0.3) and depth to 0.5
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let _clear_pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("test-clear-hdr"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &hdr_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.8,
                        g: 0.5,
                        b: 0.3,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.5),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    }

    let inputs = PostProcessInputs {
        hdr_view: &hdr_view,
        depth_view: &depth_view,
        depth_multisampled: false,
        render_width: rw,
        render_height: rh,
        output_width: ow,
        output_height: oh,
        tonemap: sample_tonemap(),
        exposure: sample_exposure(true),
        bloom: Some(NativeBloom {
            add_strength: 0.35,
            screen_strength: 0.0,
            blur_strength: 0.0,
            threshold: 0.4,
            threshold_width: 0.5,
            skybox_strength: Some(0.5),
            start_value: None,
            blend_mode: Some(0),
            weights: [0.2; 5],
            tints: [[1.0; 3]; 5],
        }),
        quality: RenderQuality {
            ao_level: QualityLevel::High,
            bloom_enabled: true,
            ..RenderQuality::default()
        },
        aperture: [0.0, 0.1, 1.0, 0.9],
        letterbox_enabled: true,
        dt_seconds: 0.016,
        reset_history: true,
        exposure_pre_roll: 0,
        fade_color: [0.0; 4],
        fade_mode: 0.0,
        color_correction_default_weight: 0.0,
    };

    stack.execute(&mut enc, &gpu.queue, &inputs, &out_view);
    gpu.queue.submit(Some(enc.finish()));

    // Run a second frame to test temporal EV adaptation path (reset_history = false)
    let mut enc2 = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let inputs2 = PostProcessInputs {
        reset_history: false,
        ..inputs
    };
    stack.execute(&mut enc2, &gpu.queue, &inputs2, &out_view);
    gpu.queue.submit(Some(enc2.finish()));

    let pixels = readback_rgba8(&gpu, &out_tex, ow, oh);
    // Top row (y = 0) should be letterboxed black (0, 0, 0, 255)
    assert_eq!(
        &pixels[0..4],
        &[0, 0, 0, 255],
        "letterbox top bar must be black"
    );
    // Center pixel should be non-black warm graded output (R > G > B)
    let center_idx = ((oh / 2) * ow + (ow / 2)) as usize * 4;
    let center = &pixels[center_idx..center_idx + 4];
    assert!(
        center[0] > 40 && center[0] > center[1] && center[1] > center[2],
        "unexpected center pixel {center:?}"
    );

    // Also exercise the MSAA depth path (`depth_multisampled = true`) when GPU supports 4x MSAA!
    let msaa = gpu.resolve_sample_count(4);
    if msaa > 1 {
        let msaa_depth = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-depth-msaa"),
            size: wgpu::Extent3d {
                width: rw,
                height: rh,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: msaa,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let msaa_depth_view = msaa_depth.create_view(&wgpu::TextureViewDescriptor::default());
        let mut enc_m = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let _clear = enc_m.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("test-clear-msaa-depth"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &msaa_depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.5),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        let inputs_m = PostProcessInputs {
            depth_view: &msaa_depth_view,
            depth_multisampled: true,
            reset_history: false,
            ..inputs
        };
        stack.execute(&mut enc_m, &gpu.queue, &inputs_m, &out_view);
        gpu.queue.submit(Some(enc_m.finish()));
        let _ = gpu.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
    }
}
