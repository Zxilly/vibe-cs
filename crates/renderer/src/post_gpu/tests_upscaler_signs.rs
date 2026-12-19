//! Live Vulkan verification of jitter & motion-vector sign conventions for BOTH Official AMD
//! FidelityFX FSR 3.1.6 and Official NVIDIA DLSS 4 (v310.9.16, Transformer Preset K).

use crate::{
    engine::{FsrMode, jitter::jitter_offset},
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
    upscaler_vk::{DlssDispatchInputs, DlssUpscaler, FfxDispatchInputs, FfxUpscaler, ffx_abi},
};

const RW: u32 = 128;
const RH: u32 = 128;
const OW: u32 = 192;
const OH: u32 = 192;

fn f16_bits(v: f32) -> u16 {
    let b = v.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    let exp = ((b >> 23) & 0xff) as i32 - 127 + 15;
    if v == 0.0 || exp <= 0 {
        return sign;
    }
    sign | ((exp.min(30) as u16) << 10) | ((b >> 13) & 0x3ff) as u16
}

fn f16_to_f32(h: u16) -> f32 {
    let exp = i32::from((h >> 10) & 0x1f);
    let man = f32::from(h & 0x3ff);
    let mag = match exp {
        0 => man * 2f32.powi(-24),
        31 => f32::NAN,
        e => (1.0 + man / 1024.0) * 2f32.powi(e - 15),
    };
    if h & 0x8000 != 0 { -mag } else { mag }
}

/// High-frequency analytical scene in UV space `[0, 1]^2` containing vertical, horizontal, and
/// diagonal features near display-resolution Nyquist (above render-resolution Nyquist).
fn scene_luma(u: f32, v: f32) -> f32 {
    let sx = (u * 56.0 * std::f32::consts::TAU * 0.5).sin();
    let sy = (v * 56.0 * std::f32::consts::TAU * 0.5).sin();
    let sd = ((u * 0.7 + v * 0.7) * 44.0 * std::f32::consts::TAU * 0.5).sin();
    let wave = 0.5 + 0.25 * sx + 0.15 * sy + 0.10 * sd;
    0.1 + 1.4 * wave.clamp(0.0, 1.0)
}

fn mk_tex(
    gpu: &GpuContext,
    w: u32,
    h: u32,
    fmt: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("sign-test"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: fmt,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

fn upload_color(gpu: &GpuContext, tex: &wgpu::Texture, jitter_px: [f32; 2], pan_uv: [f32; 2]) {
    // Matches `jitter_projection`: world point at unjittered pixel p draws at p + jitter_px,
    // so render pixel center (x + 0.5, y + 0.5) samples unjittered pixel (x + 0.5 - jx, y + 0.5 - jy).
    let mut data = Vec::with_capacity((RW * RH * 8) as usize);
    for y in 0..RH {
        for x in 0..RW {
            let u = (x as f32 + 0.5 - jitter_px[0]) / RW as f32 + pan_uv[0];
            let v = (y as f32 + 0.5 - jitter_px[1]) / RH as f32 + pan_uv[1];
            let h = f16_bits(scene_luma(u, v));
            for c in [h, h, h, f16_bits(1.0)] {
                data.extend_from_slice(&c.to_le_bytes());
            }
        }
    }
    gpu.queue.write_texture(
        tex.as_image_copy(),
        &data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(RW * 8),
            rows_per_image: Some(RH),
        },
        wgpu::Extent3d {
            width: RW,
            height: RH,
            depth_or_array_layers: 1,
        },
    );
}

fn upload_motion(gpu: &GpuContext, tex: &wgpu::Texture, mv_uv: [f32; 2]) {
    let hx = f16_bits(mv_uv[0]).to_le_bytes();
    let hy = f16_bits(mv_uv[1]).to_le_bytes();
    let mut data = Vec::with_capacity((RW * RH * 4) as usize);
    for _ in 0..(RW * RH) {
        data.extend_from_slice(&hx);
        data.extend_from_slice(&hy);
    }
    gpu.queue.write_texture(
        tex.as_image_copy(),
        &data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(RW * 4),
            rows_per_image: Some(RH),
        },
        wgpu::Extent3d {
            width: RW,
            height: RH,
            depth_or_array_layers: 1,
        },
    );
}

fn read_luma(gpu: &GpuContext, tex: &wgpu::Texture) -> Vec<f32> {
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("sign-readback"),
        size: u64::from(OW * OH * 8),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    enc.copy_texture_to_buffer(
        tex.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(OW * 8),
                rows_per_image: Some(OH),
            },
        },
        wgpu::Extent3d {
            width: OW,
            height: OH,
            depth_or_array_layers: 1,
        },
    );
    gpu.queue.submit([enc.finish()]);
    buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    let bytes = buf.slice(..).get_mapped_range().expect("map").to_vec();
    bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|p| f16_to_f32(u16::from_le_bytes([p[2], p[3]])))
        .collect()
}

fn eval_psnr(got: &[f32], pan_uv: [f32; 2]) -> f32 {
    let mut mse = 0.0f64;
    let mut n = 0usize;
    for y in 16..(OH - 16) {
        for x in 16..(OW - 16) {
            let u = (x as f32 + 0.5) / OW as f32 + pan_uv[0];
            let v = (y as f32 + 0.5) / OH as f32 + pan_uv[1];
            let d = f64::from(got[(y * OW + x) as usize] - scene_luma(u, v));
            mse += d * d;
            n += 1;
        }
    }
    mse /= n as f64;
    (10.0 * (1.5_f64 * 1.5_f64 / mse.max(1e-12)).log10()) as f32
}

struct Targets {
    color: wgpu::Texture,
    depth: wgpu::Texture,
    motion: wgpu::Texture,
    reactive: wgpu::Texture,
    output: wgpu::Texture,
}

impl Targets {
    fn new(gpu: &GpuContext) -> Self {
        let ro = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
        let color = mk_tex(gpu, RW, RH, HDR_FORMAT, ro);
        let depth = mk_tex(
            gpu,
            RW,
            RH,
            DEPTH_FORMAT,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let motion = mk_tex(gpu, RW, RH, wgpu::TextureFormat::Rg16Float, ro);
        let reactive = mk_tex(gpu, RW, RH, wgpu::TextureFormat::R8Unorm, ro);
        let output = mk_tex(
            gpu,
            OW,
            OH,
            HDR_FORMAT,
            wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let dv = depth.create_view(&wgpu::TextureViewDescriptor::default());
        let ov_init = output.create_view(&wgpu::TextureViewDescriptor::default());
        let mut enc = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        drop(enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &dv,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.5),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        }));
        drop(enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &ov_init,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        }));
        gpu.queue.submit([enc.finish()]);
        gpu.queue.write_texture(
            reactive.as_image_copy(),
            &vec![0u8; (RW * RH) as usize],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(RW),
                rows_per_image: Some(RH),
            },
            wgpu::Extent3d {
                width: RW,
                height: RH,
                depth_or_array_layers: 1,
            },
        );
        Self {
            color,
            depth,
            motion,
            reactive,
            output,
        }
    }
}

#[test]
fn verify_fsr3_and_dlss_jitter_and_mv_signs_on_vulkan() {
    let gpu = GpuContext::new(None).expect("gpu");
    if gpu.backend != wgpu::Backend::Vulkan {
        eprintln!("Skipping Vulkan motion vector test on {:?}", gpu.backend);
        return;
    }
    let t = Targets::new(&gpu);
    let (cv, dv, mv, rv, ov) = [&t.color, &t.depth, &t.motion, &t.reactive, &t.output]
        .map(|x| x.create_view(&wgpu::TextureViewDescriptor::default()))
        .into();

    // 1) AMD FSR 3.1.6 sign sweep (fresh context per case so auto-exposure/history are isolated)
    if crate::upscaler_vk::fsr3_available() {
        let flags = ffx_abi::FFX_UPSCALE_ENABLE_HIGH_DYNAMIC_RANGE
            | ffx_abi::FFX_UPSCALE_ENABLE_AUTO_EXPOSURE;
        let mut best_static = ("", 0.0f32);
        let mut pos_static = 0.0f32;
        for (label, js) in [
            ("(+x,+y)", [1.0f32, 1.0]),
            ("(-x,-y)", [-1.0, -1.0]),
            ("(-x,+y)", [-1.0, 1.0]),
            ("(+x,-y)", [1.0, -1.0]),
        ] {
            let mut ffx = FfxUpscaler::new(&gpu.device, (RW, RH), (OW, OH), flags).expect("ffx");
            upload_motion(&gpu, &t.motion, [0.0, 0.0]);
            for i in 0..18u32 {
                let j = jitter_offset(i, 18);
                upload_color(&gpu, &t.color, j, [0.0, 0.0]);
                let mut enc = gpu
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                ffx.dispatch(
                    &gpu.queue,
                    &mut enc,
                    &FfxDispatchInputs {
                        color: &t.color,
                        depth: &t.depth,
                        motion: &t.motion,
                        reactive: &t.reactive,
                        output: &t.output,
                        jitter_px: [j[0] * js[0], j[1] * js[1]],
                        motion_vector_scale: [RW as f32, RH as f32],
                        render_size: (RW, RH),
                        sharpness: 0.0,
                        frame_time_ms: 16.6,
                        reset: i == 0,
                        camera_near: 4.0,
                        camera_far: 24_000.0,
                        fov_y_rad: 1.2,
                    },
                )
                .expect("ffx dispatch");
                gpu.queue.submit([enc.finish()]);
            }
            let got = read_luma(&gpu, &t.output);
            let mean = got.iter().sum::<f32>() / got.len() as f32;
            let psnr = eval_psnr(&got, [0.0, 0.0]);
            eprintln!("[SIGN FSR3 STATIC] jitter_sign={label} mean={mean:.3} psnr={psnr:.2} dB");
            if label == "(+x,+y)" {
                pos_static = psnr;
            }
            if psnr > best_static.1 {
                best_static = (label, psnr);
            }
        }
        assert_eq!(
            best_static.0, "(+x,+y)",
            "FSR 3.1.6 static jitter sign must be (+x,+y); got {best_static:?}"
        );
        assert!(
            pos_static > 28.0,
            "FSR 3.1.6 static PSNR too low: {pos_static:.2}"
        );

        // Moving pan: pan_uv increases by delta per frame => prev_uv - cur_uv = +delta_pan
        let dpan = [1.5 / RW as f32, 1.0 / RH as f32];
        let mut best_moving = ("", 0.0f32);
        for (label, mvs, js) in [
            ("mv=+1 j=+1", [1.0f32, 1.0], [1.0f32, 1.0]),
            ("mv=+1 j=-1", [1.0, 1.0], [-1.0, -1.0]),
            ("mv=-1 j=+1", [-1.0, -1.0], [1.0, 1.0]),
            ("mv=-1 j=-1", [-1.0, -1.0], [-1.0, -1.0]),
        ] {
            let mut ffx = FfxUpscaler::new(&gpu.device, (RW, RH), (OW, OH), flags).expect("ffx");
            upload_motion(&gpu, &t.motion, dpan);
            let mut pan = [0.0f32, 0.0];
            for i in 0..16u32 {
                pan = [dpan[0] * i as f32, dpan[1] * i as f32];
                let j = jitter_offset(i, 18);
                upload_color(&gpu, &t.color, j, pan);
                let mut enc = gpu
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                ffx.dispatch(
                    &gpu.queue,
                    &mut enc,
                    &FfxDispatchInputs {
                        color: &t.color,
                        depth: &t.depth,
                        motion: &t.motion,
                        reactive: &t.reactive,
                        output: &t.output,
                        jitter_px: [j[0] * js[0], j[1] * js[1]],
                        motion_vector_scale: [RW as f32 * mvs[0], RH as f32 * mvs[1]],
                        render_size: (RW, RH),
                        sharpness: 0.0,
                        frame_time_ms: 16.6,
                        reset: i == 0,
                        camera_near: 4.0,
                        camera_far: 24_000.0,
                        fov_y_rad: 1.2,
                    },
                )
                .expect("ffx move");
                gpu.queue.submit([enc.finish()]);
            }
            let psnr = eval_psnr(&read_luma(&gpu, &t.output), pan);
            eprintln!("[SIGN FSR3 MOVING] {label} psnr={psnr:.2} dB");
            if psnr > best_moving.1 {
                best_moving = (label, psnr);
            }
        }
        assert_eq!(
            best_moving.0, "mv=+1 j=+1",
            "FSR 3.1.6 moving signs must be mv=+1 j=+1; got {best_moving:?}"
        );
    }

    // 2) NVIDIA DLSS 4 (v310.9.16, Preset K) sign sweep
    if crate::upscaler_vk::dlss_available() {
        let mut dlss = match DlssUpscaler::new(
            &gpu.device,
            &gpu.queue,
            (RW, RH),
            (OW, OH),
            FsrMode::Quality,
            false,
        ) {
            Ok(dlss) => dlss,
            Err(error) => {
                eprintln!("[DLSS4] unavailable after capability probe: {error:?}");
                return;
            }
        };
        eprintln!("[DLSS4] created: {dlss:?}");
        let mut best_static = ("", 0.0f32);
        for (label, js) in [
            ("(+x,+y)", [1.0f32, 1.0]),
            ("(-x,-y)", [-1.0, -1.0]),
            ("(-x,+y)", [-1.0, 1.0]),
            ("(+x,-y)", [1.0, -1.0]),
        ] {
            upload_motion(&gpu, &t.motion, [0.0, 0.0]);
            for i in 0..18u32 {
                let j = jitter_offset(i, 18);
                upload_color(&gpu, &t.color, j, [0.0, 0.0]);
                let mut enc = gpu
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                dlss.dispatch(
                    &gpu.queue,
                    &mut enc,
                    &DlssDispatchInputs {
                        color_view: &cv,
                        depth_view: &dv,
                        motion_view: &mv,
                        reactive_view: &rv,
                        output_view: &ov,
                        jitter_px: [j[0] * js[0], j[1] * js[1]],
                        motion_vector_scale: [RW as f32, RH as f32],
                        render_size: (RW, RH),
                        frame_time_ms: 16.6,
                        reset: i == 0,
                    },
                )
                .expect("dlss dispatch");
                gpu.queue.submit([enc.finish()]);
            }
            let psnr = eval_psnr(&read_luma(&gpu, &t.output), [0.0, 0.0]);
            eprintln!("[SIGN DLSS4 STATIC] jitter_sign={label} psnr={psnr:.2} dB");
            if psnr > best_static.1 {
                best_static = (label, psnr);
            }
        }
        assert_eq!(
            best_static.0, "(+x,+y)",
            "DLSS 4 static jitter sign must be (+x,+y); got {best_static:?}"
        );
        assert!(
            best_static.1 > 32.0,
            "DLSS 4 static PSNR too low: {:.2}",
            best_static.1
        );

        let dpan = [1.5 / RW as f32, 1.0 / RH as f32];
        let mut best_moving = ("", 0.0f32);
        for (label, mvs, js) in [
            ("mv=+1 j=+1", [1.0f32, 1.0], [1.0f32, 1.0]),
            ("mv=+1 j=-1", [1.0, 1.0], [-1.0, -1.0]),
            ("mv=-1 j=+1", [-1.0, -1.0], [1.0, 1.0]),
            ("mv=-1 j=-1", [-1.0, -1.0], [-1.0, -1.0]),
        ] {
            upload_motion(&gpu, &t.motion, dpan);
            let mut pan = [0.0f32, 0.0];
            for i in 0..16u32 {
                pan = [dpan[0] * i as f32, dpan[1] * i as f32];
                let j = jitter_offset(i, 18);
                upload_color(&gpu, &t.color, j, pan);
                let mut enc = gpu
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                dlss.dispatch(
                    &gpu.queue,
                    &mut enc,
                    &DlssDispatchInputs {
                        color_view: &cv,
                        depth_view: &dv,
                        motion_view: &mv,
                        reactive_view: &rv,
                        output_view: &ov,
                        jitter_px: [j[0] * js[0], j[1] * js[1]],
                        motion_vector_scale: [RW as f32 * mvs[0], RH as f32 * mvs[1]],
                        render_size: (RW, RH),
                        frame_time_ms: 16.6,
                        reset: i == 0,
                    },
                )
                .expect("dlss move");
                gpu.queue.submit([enc.finish()]);
            }
            let psnr = eval_psnr(&read_luma(&gpu, &t.output), pan);
            eprintln!("[SIGN DLSS4 MOVING] {label} psnr={psnr:.2} dB");
            if psnr > best_moving.1 {
                best_moving = (label, psnr);
            }
        }
        assert_eq!(
            best_moving.0, "mv=+1 j=+1",
            "DLSS 4 moving signs must be mv=+1 j=+1; got {best_moving:?}"
        );
        assert!(
            best_moving.1 > 32.0,
            "DLSS 4 moving PSNR too low: {:.2}",
            best_moving.1
        );
    }
}
