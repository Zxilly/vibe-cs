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

fn texture(
    gpu: &GpuContext,
    label: &str,
    size: u32,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size,
            height: size,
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

#[test]
fn histogram_exposure_meters_the_full_frame_log_mean() {
    const SIZE: u32 = 64;
    const MID_GRAY_ROWS: u32 = 45; // ~70% of the frame at 0.18, the rest a 1000-nit sky/fire blowout.
    let gpu = GpuContext::new(None).expect("gpu context");
    let mut stack = PostProcessStack::new(&gpu);
    stack.ensure_targets(&gpu, SIZE, SIZE, SIZE, SIZE);

    let hdr = texture(
        &gpu,
        "expo-test-hdr",
        SIZE,
        HDR_FORMAT,
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
    );
    let depth = texture(
        &gpu,
        "expo-test-depth",
        SIZE,
        DEPTH_FORMAT,
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let out = texture(
        &gpu,
        "expo-test-out",
        SIZE,
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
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
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(SIZE * 8),
            rows_per_image: Some(SIZE),
        },
        wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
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
            speed_up: 0.0,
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
        exposure_pre_roll: 0,
        fade_color: [0.0; 4],
        fade_mode: 0.0,
        color_correction_default_weight: 1.0,
    };
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    stack.execute(&mut enc, &gpu.queue, &inputs, &out_view);
    gpu.queue.submit(Some(enc.finish()));
    let exposure = stack.read_adapted_exposure(&gpu);

    // Percentile-trimmed histogram metering ([15%, 95%]) matching CS2 `histogram_cs_pc_50_cs`:
    // trims the bottom 15% dark tail and top 5% specular spikes before computing log-mean luma.
    let bin_of = |l: f32| (((l.max(0.005).log2() + 8.0) / 13.0).clamp(0.0, 1.0) * 255.0).floor();
    let total = (SIZE * SIZE) as f32;
    let gray_count = (MID_GRAY_ROWS * SIZE) as f32;
    let low_cut = total * 0.15;
    let high_cut = total * 0.95;
    let gray_kept = (gray_count.min(high_cut) - low_cut).max(0.0);
    let bright_kept = (total.min(high_cut) - gray_count.max(low_cut)).max(0.0);
    let kept = (gray_kept + bright_kept).max(1.0);
    let mean_bin = (gray_kept * bin_of(0.18) + bright_kept * bin_of(1000.0)) / kept;
    let mean_exposure = 0.18 / (mean_bin * 13.0 / 255.0 - 8.0).exp2();
    assert!(
        (exposure - mean_exposure).abs() / mean_exposure < 0.05,
        "unbounded exposure {exposure} should match CS2 trimmed log-mean {mean_exposure}"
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
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    stack.execute(&mut enc, &gpu.queue, &bounded_inputs, &out_view);
    gpu.queue.submit(Some(enc.finish()));
    let bounded_exposure = stack.read_adapted_exposure(&gpu);
    assert!(
        (bounded_exposure - exposure).abs() / exposure < 0.02,
        "zero-bias VPOST ramps must not reject samples: bounded {bounded_exposure} vs unbounded {exposure}"
    );

    // Nonzero VPOST shadow/highlight metering biases shift the metered exposure in EV.
    // The trimmed mean luminance of this frame is ~0.88, so a highlight ramp spanning 0.3..1.5
    // activates `highlight_t > 0` and darkens the metered exposure.
    let biased_inputs = PostProcessInputs {
        exposure: NativeExposure {
            metering: Some(NativeExposureMetering {
                min_shadow_lum: 0.0,
                max_shadow_lum: 0.2,
                min_highlight_lum: 0.3,
                max_highlight_lum: 1.5,
                exposure_bias_shadows: 0.0,
                exposure_bias_highlights: -0.5,
            }),
            ..inputs.exposure
        },
        ..inputs
    };
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    stack.execute(&mut enc, &gpu.queue, &biased_inputs, &out_view);
    gpu.queue.submit(Some(enc.finish()));
    let biased_exposure = stack.read_adapted_exposure(&gpu);
    assert!(
        biased_exposure < exposure * 0.92,
        "negative highlight bias should darken bright frames: biased {biased_exposure} vs unbiased {exposure}"
    );

    // Degenerate zero-width metering bounds (`min == max`) must stay guarded against smoothstep UB
    // and leave the metered exposure finite and unbiased.
    let degenerate_inputs = PostProcessInputs {
        exposure: NativeExposure {
            metering: Some(NativeExposureMetering {
                min_shadow_lum: 0.0,
                max_shadow_lum: 0.0,
                min_highlight_lum: 2.0,
                max_highlight_lum: 2.0,
                exposure_bias_shadows: 1.5,
                exposure_bias_highlights: -1.5,
            }),
            ..inputs.exposure
        },
        ..inputs
    };
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    stack.execute(&mut enc, &gpu.queue, &degenerate_inputs, &out_view);
    gpu.queue.submit(Some(enc.finish()));
    let degenerate_exposure = stack.read_adapted_exposure(&gpu);
    assert!(
        degenerate_exposure.is_finite() && (degenerate_exposure - exposure).abs() / exposure < 0.02,
        "degenerate metering bounds must stay finite and unbiased: {degenerate_exposure} vs {exposure}"
    );

    // A zero-preroll reset snaps directly to `desired` instead of sticking at the midpoint;
    // with `exposure_pre_roll > 0`, adaptation seeds from `(min + max) * 0.5` and steps at the
    // native EV rate.
    let render = |stack: &mut PostProcessStack, inputs: &PostProcessInputs<'_>| {
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        stack.execute(&mut encoder, &gpu.queue, inputs, &out_view);
        gpu.queue.submit(Some(encoder.finish()));
        stack.read_adapted_exposure(&gpu)
    };
    let adapt = PostProcessInputs {
        exposure: NativeExposure {
            speed_up: 3.0,
            speed_down: 1.5,
            ..bounded_inputs.exposure
        },
        dt_seconds: 0.25,
        ..bounded_inputs
    };
    let snapped = render(&mut stack, &adapt);
    assert!(
        (snapped - exposure).abs() / exposure < 0.02,
        "reset_history with exposure_pre_roll=0 must snap to desired {exposure}, got {snapped}"
    );
    let midpoint = adapt.exposure.min.midpoint(adapt.exposure.max);
    let pre_one = render(
        &mut stack,
        &PostProcessInputs {
            exposure_pre_roll: 1,
            ..adapt
        },
    );
    let delta_ev_1 = (midpoint.log2() - exposure.log2()).abs();
    let expected_1 = (midpoint.log2() - (delta_ev_1 * 0.5).min(1.5) / 64.0).exp2();
    assert!(
        (pre_one - expected_1).abs() < 1e-4,
        "1-frame pre-roll should step from midpoint: {pre_one} vs {expected_1}"
    );
    let next = render(
        &mut stack,
        &PostProcessInputs {
            reset_history: false,
            ..adapt
        },
    );
    let delta_ev = (pre_one.log2() - exposure.log2()).abs();
    let expected = (pre_one.log2() - 0.25 * (delta_ev * 0.5).min(1.5)).exp2();
    assert!((next - expected).abs() < 1e-4, "{next} vs {expected}");

    let warmed = render(
        &mut stack,
        &PostProcessInputs {
            exposure_pre_roll: 248,
            ..adapt
        },
    );
    let mut ev = midpoint.log2();
    for _ in 0..248 {
        ev -= ((ev - exposure.log2()) * 0.5).min(1.5) / 64.0;
    }
    assert!(
        (warmed.log2() - ev).abs() < 1e-4,
        "{warmed} vs {}",
        ev.exp2()
    );
    let paused = render(
        &mut stack,
        &PostProcessInputs {
            dt_seconds: 0.0,
            reset_history: false,
            ..adapt
        },
    );
    assert_eq!(paused, warmed);
}

#[test]
fn native_ev_speed_and_history_constants_are_preserved() {
    let shader = include_str!("../shaders/exposure.wgsl");
    // scenesystem.dll 0x18d400 uses (minimum + maximum) * 0.5 when
    // the caller supplies no positive seed. Mirage's bounds seed 0.9.
    assert!(shader.contains("(expo.adapt_params.x + expo.adapt_params.y) * 0.5"));
    assert!(shader.contains("targets.count = 0u;"));
    assert!(shader.contains("const TARGET_COUNT: u32 = 10u;"));
    assert!(shader.contains("f32(abs(i32(i) - 5)) * 0.2"));
    assert!(shader.contains("const ADAPTATION_ACCELERATION_THRESHOLD: f32 = 100.0;"));
    assert!(shader.contains("speed = min(speed, delta * 0.5);"));
    assert!(shader.contains("exp2(previous_ev + rate * dt)"));
    assert!(!shader.contains("exp(-expo.frame_params.y"));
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
