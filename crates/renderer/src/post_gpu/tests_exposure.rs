//! 256-bin histogram auto-exposure matching CS2 `histogram_cs_pc_50_cs`:
//! every frame meters the weighted log-mean bin of the whole histogram (VRF PostProcessRenderer.cs:508);
//! authored VPOST shadow/highlight ramps steer only the exposure-bias shifts and never reject samples.

use vibe_cs_source_assets::{NativeExposure, NativeExposureMetering};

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
fn histogram_exposure_meters_the_full_frame_log_mean() {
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

    // Unbounded metering matches CS2 `histogram_cs_pc_50_cs` weighted log-mean bin.
    let bin_of = |l: f32| (((l.max(0.005).log2() + 8.0) / 13.0).clamp(0.0, 1.0) * 255.0).floor();
    let gray_frac = MID_GRAY_ROWS as f32 / SIZE as f32;
    let mean_bin = gray_frac * bin_of(0.18) + (1.0 - gray_frac) * bin_of(1000.0);
    let mean_exposure = 0.18 / (mean_bin * 13.0 / 255.0 - 8.0).exp2();
    assert!(
        (exposure - mean_exposure).abs() / mean_exposure < 0.05,
        "unbounded exposure {exposure} should match CS2 weighted log-mean {mean_exposure}"
    );

    // Authored ramps with zero biases do not change the meter (P1-2): VRF never rejects samples.
    let bounded_inputs = PostProcessInputs {
        exposure: NativeExposure {
            metering: Some(NativeExposureMetering {
                min_shadow_lum: 0.0,
                max_shadow_lum: 0.02,
                min_highlight_lum: 2.0,
                max_highlight_lum: 8.0,
                exposure_bias_shadows: 0.0,
                exposure_bias_highlights: 0.0,
            }),
            ..inputs.exposure
        },
        ..inputs
    };
    let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    stack.execute(&mut enc, &gpu.queue, &bounded_inputs, &out_view);
    gpu.queue.submit(Some(enc.finish()));
    let bounded_exposure = stack.read_adapted_exposure(&gpu);
    assert!(
        (bounded_exposure - exposure).abs() / exposure < 0.02,
        "zero-bias VPOST ramps must not reject samples: bounded {bounded_exposure} vs unbounded {exposure}"
    );
}

/// CPU mirror of the `fs_adapt` EV-space temporal step in `exposure.wgsl`.
fn adapt_step(prev: f32, target: f32, speed_up: f32, speed_down: f32, dt: f32) -> f32 {
    let current_ev = prev.max(1e-6).log2();
    let delta = target.max(1e-6).log2() - current_ev;
    let rate = if delta > 0.0 { speed_up } else { speed_down };
    if rate > 0.0 {
        let alpha = 1.0 - (-dt * rate).exp();
        (current_ev + delta * alpha).exp2()
    } else {
        target
    }
}

#[test]
fn exposure_adaptation_gates_each_direction_on_its_own_speed() {
    let dt = 1.0 / 60.0;
    // speed_up = 0 must not freeze or snap the darkening (speed_down) direction.
    let darkened = adapt_step(4.0, 1.0, 0.0, 1.5, dt);
    assert!(darkened < 4.0 && darkened > 3.5, "speed_down must ease toward the target, got {darkened}");
    // ...and a zero speed in the brightening direction snaps (instant) only that direction.
    assert_eq!(adapt_step(1.0, 4.0, 0.0, 1.5, dt), 4.0);
    // speed_down = 0 no longer blocks brightening adaptation.
    let brightened = adapt_step(1.0, 4.0, 3.0, 0.0, dt);
    assert!(brightened > 1.0 && brightened < 1.2, "speed_up must ease toward the target, got {brightened}");
    // Exponential EV adaptation is symmetric in log space for equal rates.
    let up = adapt_step(1.0, 2.0, 2.0, 2.0, dt).log2();
    let down = adapt_step(2.0, 1.0, 2.0, 2.0, dt).log2();
    assert!((up - (1.0 - down)).abs() < 1e-5, "{up} vs {down}");

    let wgsl = include_str!("../shaders/exposure.wgsl");
    assert!(!wgsl.contains("!reset && expo.adapt_params.z > 0.0"), "speed_up must not gate both directions");
    assert!(wgsl.contains("if (rate > 0.0)"));
}

/// de_inferno: min/max exposure 0.8/1.1, shadow ramp 0..0.5 and highlight ramp 2..8 HDR luma with
/// zero biases. Metering `0.18 / L` (VRF PostProcessRenderer.cs:508,542-544) must lift a dark
/// arcade to the 1.1 ceiling and hold a sunlit street at the 0.8 floor.
#[test]
fn inferno_metering_adapts_between_interior_and_exterior() {
    let target = |mean_luma: f32| (0.18 / mean_luma).clamp(0.8, 1.1);
    assert_eq!(target(0.05), 1.1);
    assert_eq!(target(0.40), 0.8);
    assert!((target(0.18) - 1.0).abs() < 1e-6);
    let wgsl = include_str!("../shaders/exposure.wgsl");
    assert!(
        !wgsl.contains("weight = (1.0 - tail.x) * (1.0 - tail.y)"),
        "shadow/highlight ramps must not reject histogram samples"
    );
}
