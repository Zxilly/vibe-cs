use glam::Vec3;

use super::*;
use crate::{
    camera::source_to_world,
    gpu::GpuContext,
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
};

const W: u32 = 160;
const H: u32 = 96;

fn tex(gpu: &GpuContext, format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test-smoke-light-target"),
        size: wgpu::Extent3d {
            width: W,
            height: H,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

/// Renders a fresh procedural smoke cloud and returns the linear RGB at the image center.
fn render_center(gpu: &GpuContext, light: Option<([f32; 4], [f32; 4])>) -> [f32; 3] {
    let mut sys = VolumetricSmokeSystem::new_procedural(gpu);
    let origin = [100.0, 200.0, 50.0];
    sys.update_clouds(
        &gpu.queue,
        &[SmokeCloudInput::procedural(42, origin, 3.0, SmokeTeam::Neutral)],
    );
    let center = source_to_world([100.0, 200.0, 75.0]);
    let hdr = tex(gpu, HDR_FORMAT, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC);
    let depth = tex(
        gpu,
        DEPTH_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let hdr_view = hdr.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
    let eye = center + Vec3::new(0.0, 40.0, 320.0);
    let view = crate::camera::look_at_rh(eye, center, Vec3::Y);
    let proj = crate::camera::perspective_rh(60_f32.to_radians(), W as f32 / H as f32, 4.0, 8000.0);
    let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    {
        let _clear = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &hdr_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    }
    let mut point_pos_radius = [[0.0; 4]; MAX_SMOKE_POINT_LIGHTS];
    let mut point_color_intensity = [[0.0; 4]; MAX_SMOKE_POINT_LIGHTS];
    let mut point_light_count = 0;
    if let Some((pr, ci)) = light {
        point_pos_radius[0] = pr;
        point_color_intensity[0] = ci;
        point_light_count = 1;
    }
    let params = SmokeRenderParams {
        inv_view_proj: (proj * view).inverse(),
        eye_pos: eye,
        sun_dir: Vec3::new(0.4, 0.8, 0.4).normalize(),
        sun_color: Vec3::splat(2.0),
        sky_color: Vec3::new(0.4, 0.55, 0.8),
        ground_color: Vec3::new(0.2, 0.18, 0.16),
        z_near: 4.0,
        z_far: 8000.0,
        time_sec: 3.0,
        full_width: W,
        full_height: H,
        point_pos_radius,
        point_color_intensity,
        point_light_count,
    };
    sys.render(&gpu.device, &gpu.queue, &mut enc, &params, &depth_view, &hdr_view);
    let bpr = W * 8;
    let buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test-smoke-light-readback"),
        size: u64::from(bpr * H),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    enc.copy_texture_to_buffer(
        hdr.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bpr),
                rows_per_image: Some(H),
            },
        },
        wgpu::Extent3d {
            width: W,
            height: H,
            depth_or_array_layers: 1,
        },
    );
    gpu.queue.submit(Some(enc.finish()));
    buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    let data = buf.slice(..).get_mapped_range().expect("mapped readback");
    let mut sum = [0.0_f32; 3];
    for y in (H / 2 - 2)..(H / 2 + 2) {
        for x in (W / 2 - 2)..(W / 2 + 2) {
            let o = (y * bpr + x * 8) as usize;
            for (c, acc) in sum.iter_mut().enumerate() {
                *acc += f16_to_f32(u16::from_le_bytes([data[o + c * 2], data[o + c * 2 + 1]])) / 16.0;
            }
        }
    }
    sum
}

#[test]
fn combat_point_light_brightens_smoke_from_inside() {
    assert_eq!(HDR_FORMAT, wgpu::TextureFormat::Rgba16Float);
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let base = render_center(&gpu, None);
    let center = source_to_world([100.0, 200.0, 75.0]);
    // Warm HE/molotov-style flash inside the camera-facing half of the cloud.
    let light_pos = center + Vec3::new(0.0, 0.0, 90.0);
    let lit = render_center(
        &gpu,
        Some((
            [light_pos.x, light_pos.y, light_pos.z, 320.0],
            [1.0, 0.62, 0.3, 6.0],
        )),
    );
    let luma = |c: [f32; 3]| 0.2125 * c[0] + 0.7154 * c[1] + 0.0721 * c[2];
    assert!(luma(base) > 0.01, "smoke must be visible at the image center: {base:?}");
    assert!(
        luma(lit) > luma(base) * 1.25,
        "combat point light must brighten the smoke volume: base={base:?} lit={lit:?}"
    );
    assert!(lit[0] - base[0] > lit[2] - base[2], "warm light must tint the smoke: {base:?} {lit:?}");
}
