//! Live Vulkan tests verifying:
//! 1. Per-object skinned motion vectors (`actor_motion.wgsl`) write exact non-zero `prev_uv - cur_uv`
//!    for moving actors under a stationary camera while leaving static background at zero.
//! 2. Smoke coverage + bloom-independent fire radiance both populate `reactive_tex` (`R8Unorm`).

use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;

use crate::{
    actor_cosmetics_gpu::ActorVertexFull,
    camera::{look_at_rh, perspective_rh},
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};

use super::{
    actor_motion::{ActorMotionPass, DynamicMotionPass},
    fsr3_inputs::{self, InputsPassViews, MOTION_FORMAT, REACTIVE_FORMAT},
};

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

fn f16_bits(v: f32) -> u16 {
    let b = v.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    let exp = ((b >> 23) & 0xff) as i32 - 127 + 15;
    if v == 0.0 || exp <= 0 {
        return sign;
    }
    sign | ((exp.min(30) as u16) << 10) | ((b >> 13) & 0x3ff) as u16
}

fn quad_mesh(device: &wgpu::Device) -> (wgpu::Buffer, wgpu::Buffer) {
    let mk_v = |x: f32, y: f32| ActorVertexFull {
        pos: [x, y, 0.0],
        normal: [0.0, 0.0, 1.0],
        smooth_normal: [0.0, 0.0, 1.0],
        tangent: [1.0, 0.0, 0.0, 1.0],
        uv: [0.0, 0.0],
        uv2: [0.0, 0.0],
        joints: [0, 0, 0, 0],
        weights: [255, 0, 0, 0],
        sss_curvature: [0.0; 2],
    };
    let verts = [
        mk_v(-12.0, -12.0),
        mk_v(12.0, -12.0),
        mk_v(12.0, 12.0),
        mk_v(-12.0, 12.0),
    ];
    let idx: [u32; 6] = [0, 1, 2, 0, 2, 3];
    let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("motion-test-vb"),
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("motion-test-ib"),
        contents: bytemuck::cast_slice(&idx),
        usage: wgpu::BufferUsages::INDEX,
    });
    (vb, ib)
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct InUbo {
    inv_vp: [[f32; 4]; 4],
    prev_vp: [[f32; 4]; 4],
    eye: [f32; 4],
    sizes: [f32; 4],
    jitter: [f32; 4],
    aperture: [f32; 4],
}

#[test]
fn actor_motion_pass_writes_per_object_mv_and_reactive_captures_smoke_and_fire() {
    let gpu = GpuContext::new(None).expect("gpu");
    let (w, h) = (64u32, 64u32);
    let depth = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("am-depth"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let motion = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("am-motion"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: MOTION_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let reactive = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("am-reactive"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: REACTIVE_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let fire = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("am-fire"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let smoke = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("am-smoke"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });

    // Left half has fire radiance, right half has volumetric smoke alpha=0.8 (bloom disabled).
    let mut fire_bytes = Vec::with_capacity((w * h * 8) as usize);
    let mut smoke_bytes = Vec::with_capacity((w * h * 8) as usize);
    for _y in 0..h {
        for x in 0..w {
            let f = if x < w / 2 {
                f16_bits(4.0)
            } else {
                f16_bits(0.0)
            };
            let sa = if x >= w / 2 {
                f16_bits(0.8)
            } else {
                f16_bits(0.0)
            };
            for c in [f, f, f, f16_bits(1.0)] {
                fire_bytes.extend_from_slice(&c.to_le_bytes());
            }
            for c in [f16_bits(0.5), f16_bits(0.5), f16_bits(0.5), sa] {
                smoke_bytes.extend_from_slice(&c.to_le_bytes());
            }
        }
    }
    let layout_hdr = wgpu::TexelCopyBufferLayout {
        offset: 0,
        bytes_per_row: Some(w * 8),
        rows_per_image: Some(h),
    };
    let ext = wgpu::Extent3d {
        width: w,
        height: h,
        depth_or_array_layers: 1,
    };
    gpu.queue
        .write_texture(fire.as_image_copy(), &fire_bytes, layout_hdr, ext);
    gpu.queue
        .write_texture(smoke.as_image_copy(), &smoke_bytes, layout_hdr, ext);

    let (dv, mv, rv, fv, sv) = [&depth, &motion, &reactive, &fire, &smoke]
        .map(|t| t.create_view(&wgpu::TextureViewDescriptor::default()))
        .into();

    // Stationary camera looking down -Z at a quad that moved +10 units in +X since previous frame.
    let vp = perspective_rh(1.0, 1.0, 4.0, 1000.0)
        * look_at_rh(Vec3::new(0.0, 0.0, 80.0), Vec3::ZERO, Vec3::Y);
    let cur_bone = Mat4::from_translation(Vec3::new(0.0, 0.0, 0.0)).to_cols_array_2d();
    let prev_bone = Mat4::from_translation(Vec3::new(-10.0, 0.0, 0.0)).to_cols_array_2d();
    let cur_buf = gpu
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("am-cur-bones"),
            contents: bytemuck::bytes_of(&cur_bone),
            usage: wgpu::BufferUsages::STORAGE,
        });
    let prev_buf = gpu
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("am-prev-bones"),
            contents: bytemuck::bytes_of(&prev_bone),
            usage: wgpu::BufferUsages::STORAGE,
        });
    let (vb, ib) = quad_mesh(&gpu.device);
    let (in_bgl, in_pipe) = fsr3_inputs::build_pipeline(&gpu.device);
    let sampler = gpu
        .device
        .create_sampler(&wgpu::SamplerDescriptor::default());
    let ubo = gpu
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("am-in-ubo"),
            contents: bytemuck::bytes_of(&InUbo {
                inv_vp: vp.inverse().to_cols_array_2d(),
                prev_vp: vp.to_cols_array_2d(),
                eye: [0.0, 0.0, 80.0, 1.0],
                sizes: [w as f32, h as f32, w as f32, h as f32],
                jitter: [0.0, 0.0, 0.0, 1.0],
                aperture: [0.0, 0.0, 1.0, 1.0],
            }),
            usage: wgpu::BufferUsages::UNIFORM,
        });
    let motion_pass = ActorMotionPass::new(&gpu.device);
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    drop(enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("am-clear-depth"),
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &dv,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(1.0),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        ..Default::default()
    }));
    let mut inputs_bg_cache = None;
    fsr3_inputs::run_inputs_pass(
        &mut enc,
        &gpu.device,
        &in_bgl,
        &in_pipe,
        &InputsPassViews {
            uniforms: &ubo,
            depth: &dv,
            vm_depth: &dv,
            reactive_src: &fv,
            smoke_src: &sv,
            sampler: &sampler,
            motion_out: &mv,
            reactive_out: &rv,
        },
        &mut inputs_bg_cache,
    );
    motion_pass.encode_raw_mesh(
        &gpu.device,
        &gpu.queue,
        &mut enc,
        &DynamicMotionPass {
            label: "am-pass",
            cur_vp_jittered: vp,
            cur_vp_unjittered: vp,
            prev_vp_unjittered: vp,
            aperture: [0.0, 0.0, 1.0, 1.0],
            clip_plane: [0.0, -1.0, 0.0, 1e9],
            viewport_px: (0, 0, w, h),
            cur_bones: &cur_buf,
            prev_bones: &prev_buf,
            depth_view: &dv,
            motion_view: &mv,
            use_vm_slot: false,
        },
        &vb,
        &ib,
        6,
        0,
    );

    let mbuf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("am-m-read"),
        size: u64::from(w * h * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let rbuf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("am-r-read"),
        size: u64::from(256 * h),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    enc.copy_texture_to_buffer(
        motion.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &mbuf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(h),
            },
        },
        ext,
    );
    enc.copy_texture_to_buffer(
        reactive.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &rbuf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(h),
            },
        },
        ext,
    );
    gpu.queue.submit([enc.finish()]);
    mbuf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    rbuf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());

    let mraw = mbuf
        .slice(..)
        .get_mapped_range()
        .expect("map motion")
        .to_vec();
    let rraw = rbuf
        .slice(..)
        .get_mapped_range()
        .expect("map reactive")
        .to_vec();
    let sample_mv = |x: u32, y: u32| {
        let off = ((y * w + x) * 4) as usize;
        (
            f16_to_f32(u16::from_le_bytes([mraw[off], mraw[off + 1]])),
            f16_to_f32(u16::from_le_bytes([mraw[off + 2], mraw[off + 3]])),
        )
    };
    let center_mv = sample_mv(w / 2, h / 2);
    let corner_mv = sample_mv(1, 1);
    let fire_react = f32::from(rraw[(h as usize / 2) * 256 + 4]) / 255.0;
    let smoke_react = f32::from(rraw[(h as usize / 2) * 256 + (w as usize - 4)]) / 255.0;
    eprintln!(
        "[ACTOR MOTION] center_mv={center_mv:?} corner_mv={corner_mv:?} fire_react={fire_react:.3} smoke_react={smoke_react:.3}"
    );
    assert!(
        center_mv.0 < -0.05 && center_mv.1.abs() < 0.01,
        "moving actor must write negative prev_u-cur_u MV: {center_mv:?}"
    );
    assert!(
        corner_mv.0.abs() < 1e-3 && corner_mv.1.abs() < 1e-3,
        "static sky corner must stay zero: {corner_mv:?}"
    );
    assert!(
        fire_react > 0.9,
        "fire radiance must drive reactive mask: {fire_react}"
    );
    assert!(
        smoke_react > 0.6,
        "smoke alpha must drive reactive mask: {smoke_react}"
    );
}
