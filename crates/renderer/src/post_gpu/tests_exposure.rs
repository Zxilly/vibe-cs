//! 256-bin histogram auto-exposure: the 50th-percentile meter must ignore bright outliers.

use vibe_cs_source_assets::NativeExposure;

use super::{tests::sample_tonemap, *};
use crate::pipelines::{DEPTH_FORMAT, HDR_FORMAT};

fn f32_to_f16_bits(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = (((bits >> 23) & 0xff) as i32 - 127 + 15) as u16;
    let man = ((bits >> 13) & 0x3ff) as u16;
    sign | (exp << 10) | man
}

fn texture(gpu: &GpuContext, label: &str, size: u32, format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

#[test]
fn histogram_median_exposure_ignores_bright_sky_and_fire_outliers() {
    const SIZE: u32 = 64;
    const MID_GRAY_ROWS: u32 = 45; // ~70% of the frame at 0.18, the rest a 1000-nit sky/fire blowout.
    let gpu = GpuContext::new(None).expect("gpu context");
    let mut stack = PostProcessStack::new(&gpu);
    stack.ensure_targets(&gpu, SIZE, SIZE, SIZE, SIZE);

    let hdr = texture(&gpu, "expo-test-hdr", SIZE, HDR_FORMAT, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
    let depth = texture(&gpu, "expo-test-depth", SIZE, DEPTH_FORMAT, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT);
    let out = texture(&gpu, "expo-test-out", SIZE, wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureUsages::RENDER_ATTACHMENT);
    let mut texels = Vec::with_capacity((SIZE * SIZE * 8) as usize);
    for y in 0..SIZE {
        let v = f32_to_f16_bits(if y < MID_GRAY_ROWS { 0.18 } else { 1000.0 });
        for _ in 0..SIZE {
            for c in [v, v, v, f32_to_f16_bits(1.0)] {
                texels.extend_from_slice(&c.to_le_bytes());
            }
        }
    }
    gpu.queue.write_texture(
        hdr.as_image_copy(),
        &texels,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SIZE * 8), rows_per_image: Some(SIZE) },
        wgpu::Extent3d { width: SIZE, height: SIZE, depth_or_array_layers: 1 },
    );
    let hdr_view = hdr.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
    let out_view = out.create_view(&wgpu::TextureViewDescriptor::default());

    let inputs = PostProcessInputs {
        hdr_view: &hdr_view,
        depth_view: &depth_view,
        depth_multisampled: false,
        render_width: SIZE,
        render_height: SIZE,
        output_width: SIZE,
        output_height: SIZE,
        z_near: 2.0,
        z_far: 20_000.0,
        proj_matrix: crate::camera::perspective_rh(68.0_f32.to_radians(), 1.0, 2.0, 20_000.0),
        tonemap: sample_tonemap(),
        exposure: NativeExposure {
            enabled: true,
            min: 0.01,
            max: 16.0,
            speed_up: 3.0,
            speed_down: 1.5,
            bias_scale: 1.0,
            compensation: 1.0,
            metering: None,
        },
        bloom: None,
        quality: RenderQuality::default(),
        aperture: [0.0, 0.0, 1.0, 1.0],
        letterbox_enabled: false,
        dt_seconds: 0.016,
        reset_history: true,
        fade_color: [0.0; 4],
        fade_mode: 0.0,
        color_correction_default_weight: 1.0,
        effects: vibe_cs_source_assets::NativePostEffects::default(),
    };
    let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    stack.execute(&mut enc, &gpu.queue, &inputs, &out_view);
    gpu.queue.submit(Some(enc.finish()));
    let exposure = stack.read_adapted_exposure(&gpu);

    // The old bin-mean meter: the outlier rows drag the mean bin (and so the exposure) way down.
    let bin_of = |l: f32| (((l.max(0.005).log2() + 8.0) / 13.0).clamp(0.0, 1.0) * 255.0).floor();
    let gray_frac = MID_GRAY_ROWS as f32 / SIZE as f32;
    let mean_bin = gray_frac * bin_of(0.18) + (1.0 - gray_frac) * bin_of(1000.0);
    let mean_exposure = 0.18 / (mean_bin * 13.0 / 255.0 - 8.0).exp2();

    assert!((0.9..1.15).contains(&exposure), "median exposure {exposure} should meter the 0.18 mid-gray majority");
    assert!(exposure > mean_exposure * 3.0, "median {exposure} must not be pulled down like the mean {mean_exposure}");
}
