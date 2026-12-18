//! FSR 3 temporal upscaler unit tests: Halton jitter, phase count, projection sign, camera cuts, policy.

use glam::{Mat4, Vec3, Vec4};

use crate::engine::{
    FsrMode, RenderQuality, UpscalerMethod,
    jitter::{
        HistoryKey, halton, is_camera_cut, jitter_offset, jitter_phase_count, jitter_projection,
    },
};

#[test]
fn native_quality_uses_msaa_without_a_second_antialiasing_pass() {
    let q = RenderQuality::default();
    assert_eq!(q.effective_msaa_samples(), 4);
    assert!(!q.cmaa2_active());
    assert!(!q.temporal_upscaler_active());
    assert!(
        RenderQuality {
            msaa_samples: 1,
            ..q
        }
        .cmaa2_active()
    );
}

#[test]
fn halton_2_3_sequence_matches_reference() {
    let b2: Vec<f32> = (1..=4).map(|i| halton(i, 2)).collect();
    let b3: Vec<f32> = (1..=4).map(|i| halton(i, 3)).collect();
    assert_eq!(b2, vec![0.5, 0.25, 0.75, 0.125]);
    for (a, b) in b3.iter().zip([1.0 / 3.0, 2.0 / 3.0, 1.0 / 9.0, 4.0 / 9.0]) {
        assert!((a - b).abs() < 1e-6);
    }
    for i in 0..64 {
        let [jx, jy] = jitter_offset(i, 32);
        assert!((-0.5..=0.5).contains(&jx) && (-0.5..=0.5).contains(&jy));
    }
    assert_eq!(jitter_offset(3, 8), jitter_offset(11, 8));
}

#[test]
fn adaptive_phase_count_follows_ratio() {
    assert_eq!(jitter_phase_count(1.0), 8);
    assert_eq!(jitter_phase_count(1.3), 14);
    assert_eq!(jitter_phase_count(1.5), 18);
    assert_eq!(jitter_phase_count(1.7), 24);
    assert_eq!(jitter_phase_count(2.0), 32);
    assert_eq!(jitter_phase_count(3.0), 32);
}

#[test]
#[allow(clippy::many_single_char_names)]
fn jitter_projection_shifts_by_exact_render_pixels() {
    let (w, h) = (1280_u32, 720_u32);
    let (f, a, n, z) = (
        1.0 / 0.6_f32.tan(),
        w as f32 / h as f32,
        4.0_f32,
        24_000.0_f32,
    );
    let proj = Mat4::from_cols(
        Vec4::new(f / a, 0.0, 0.0, 0.0),
        Vec4::new(0.0, f, 0.0, 0.0),
        Vec4::new(0.0, 0.0, z / (n - z), -1.0),
        Vec4::new(0.0, 0.0, n * z / (n - z), 0.0),
    );
    let p = Vec4::new(30.0, -12.0, -500.0, 1.0);
    let to_px = |m: Mat4| {
        let c = m * p;
        let ndc = c.truncate() / c.w;
        (
            (ndc.x * 0.5 + 0.5) * w as f32,
            (0.5 - ndc.y * 0.5) * h as f32,
        )
    };
    let (x0, y0) = to_px(proj);
    let (x1, y1) = to_px(jitter_projection(proj, [0.25, -0.375], w, h));
    assert!((x1 - x0 - 0.25).abs() < 1e-3, "x shift {}", x1 - x0);
    assert!((y1 - y0 + 0.375).abs() < 1e-3, "y shift {}", y1 - y0);
}

#[test]
fn camera_cut_detection() {
    let base = HistoryKey {
        eye: Vec3::ZERO,
        forward: Vec3::X,
        dims: [853, 480, 1280, 720],
        map_generation: 1,
        view_tag: 0,
    };
    assert!(is_camera_cut(None, &base));
    assert!(!is_camera_cut(
        Some(&base),
        &HistoryKey {
            eye: Vec3::new(10.0, 0.0, 0.0),
            ..base
        }
    ));
    assert!(is_camera_cut(
        Some(&base),
        &HistoryKey {
            eye: Vec3::new(300.0, 0.0, 0.0),
            ..base
        }
    ));
    assert!(is_camera_cut(
        Some(&base),
        &HistoryKey {
            forward: Vec3::Y,
            ..base
        }
    ));
    assert!(is_camera_cut(
        Some(&base),
        &HistoryKey {
            dims: [640, 360, 1280, 720],
            ..base
        }
    ));
    assert!(is_camera_cut(
        Some(&base),
        &HistoryKey {
            map_generation: 2,
            ..base
        }
    ));
    assert!(is_camera_cut(
        Some(&base),
        &HistoryKey {
            view_tag: 3,
            ..base
        }
    ));
}

#[test]
fn fsr_policy_render_dims_and_msaa() {
    let mut q = RenderQuality::default();
    assert_eq!(q.fsr_mode, FsrMode::Off);
    assert_eq!(q.render_dims(1920, 1080), (1920, 1080));
    q.fsr_mode = FsrMode::Quality;
    assert_eq!(q.render_dims(1920, 1080), (1280, 720));
    assert_eq!(q.effective_msaa_samples(), 1);
    q.upscaler_method = UpscalerMethod::Spatial;
    assert_eq!(q.effective_msaa_samples(), q.msaa_samples);
    q.fsr_mode = FsrMode::Performance;
    assert_eq!(q.render_dims(1920, 1080), (960, 540));
    let parsed: RenderQuality =
        serde_json::from_str(r#"{"fsrMode":"ultra-quality","upscalerMethod":"spatial"}"#)
            .expect("parse");
    assert_eq!(parsed.fsr_mode, FsrMode::UltraQuality);
    assert_eq!(parsed.upscaler_method, UpscalerMethod::Spatial);
}

// ── Real Vulkan GPU tests for the FSR 3 temporal compute accumulator ──

mod gpu {
    use glam::Vec3;

    use super::super::{
        Fsr3Frame, PostProcessInputs, PostProcessOptions, PostProcessStack,
        tests::{sample_exposure, sample_tonemap},
    };
    use crate::{
        engine::{FsrMode, RenderQuality, UpscalerMethod, jitter::jitter_offset},
        gpu::GpuContext,
        pipelines::{DEPTH_FORMAT, HDR_FORMAT},
    };

    const RW: u32 = 64;
    const RH: u32 = 64;
    const OW: u32 = 96;
    const OH: u32 = 96;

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

    fn tex(
        gpu: &GpuContext,
        w: u32,
        h: u32,
        format: wgpu::TextureFormat,
        usage: wgpu::TextureUsages,
    ) -> wgpu::Texture {
        gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("fsr3-test-tex"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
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

    /// Uploads a constant or 4px-checker (`invert` flips phase) HDR pattern.
    fn upload_hdr(
        gpu: &GpuContext,
        target: &wgpu::Texture,
        width: u32,
        height: u32,
        pattern: impl Fn(u32, u32) -> f32,
    ) {
        let mut data = Vec::with_capacity((width * height * 8) as usize);
        for y in 0..height {
            for x in 0..width {
                let val = f16_bits(pattern(x, y));
                for c in [val, val, val, f16_bits(1.0)] {
                    data.extend_from_slice(&c.to_le_bytes());
                }
            }
        }
        gpu.queue.write_texture(
            target.as_image_copy(),
            &data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 8),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }

    fn checker(invert: bool) -> impl Fn(u32, u32) -> f32 {
        move |x, y| {
            if (((x / 4) + (y / 4)) % 2 == 0) ^ invert {
                2.0
            } else {
                0.05
            }
        }
    }

    struct Rig {
        gpu: GpuContext,
        hdr: wgpu::Texture,
        depth: wgpu::Texture,
        fire: wgpu::Texture,
        out: wgpu::Texture,
    }

    impl Rig {
        fn new() -> Option<Self> {
            let gpu = GpuContext::new(None).expect("gpu context");
            if gpu.backend != wgpu::Backend::Vulkan {
                eprintln!("Skipping Vulkan FFX test on {:?}", gpu.backend);
                return None;
            }
            let u = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
            let hdr = tex(&gpu, RW, RH, HDR_FORMAT, u);
            let fire = tex(&gpu, RW / 4, RH / 4, HDR_FORMAT, u);
            let depth = tex(
                &gpu,
                RW,
                RH,
                DEPTH_FORMAT,
                wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            );
            let out = tex(
                &gpu,
                OW,
                OH,
                wgpu::TextureFormat::Rgba8Unorm,
                wgpu::TextureUsages::RENDER_ATTACHMENT,
            );
            let dv = depth.create_view(&wgpu::TextureViewDescriptor::default());
            let mut enc = gpu
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            drop(enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("fsr3-test-depth-clear"),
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
            gpu.queue.submit([enc.finish()]);
            upload_hdr(&gpu, &fire, RW / 4, RH / 4, |_, _| 100.0);
            Some(Self {
                gpu,
                hdr,
                depth,
                fire,
                out,
            })
        }

        /// Runs one FSR 3 frame and returns the display-res history (luma per pixel).
        fn frame(
            &self,
            stack: &mut PostProcessStack,
            idx: u32,
            reset: bool,
            reactive: bool,
        ) -> Vec<f32> {
            let vp = crate::camera::perspective_rh(1.2, 1.0, 4.0, 24_000.0)
                * crate::camera::look_at_rh(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y);
            stack.set_fsr3_frame(Some(Fsr3Frame {
                jitter_px: jitter_offset(idx, 18),
                proj: crate::camera::perspective_rh(1.2, 1.0, 4.0, 24_000.0),
                fov_y_rad: 1.2,
                unjittered_view_proj: vp,
                prev_unjittered_view_proj: vp,
                eye: Vec3::ZERO,
                reset_history: reset,
                frame_index: idx,
            }));
            let (hv, dv, fv, ov) = [&self.hdr, &self.depth, &self.fire, &self.out]
                .map(|t| t.create_view(&wgpu::TextureViewDescriptor::default()))
                .into();
            let inputs = PostProcessInputs {
                hdr_view: &hv,
                depth_view: &dv,
                depth_multisampled: false,
                render_width: RW,
                render_height: RH,
                output_width: OW,
                output_height: OH,
                tonemap: sample_tonemap(),
                exposure: sample_exposure(false),
                bloom: None,
                quality: RenderQuality {
                    fsr_mode: FsrMode::Quality,
                    upscaler_method: UpscalerMethod::Temporal,
                    fsr_sharpness: 0.0,
                    ..RenderQuality::default()
                },
                aperture: [0.0, 0.0, 1.0, 1.0],
                letterbox_enabled: false,
                dt_seconds: 0.016,
                reset_history: false,
                exposure_pre_roll: 0,
                fade_color: [0.0; 4],
                fade_mode: 0.0,
                color_correction_default_weight: 0.0,
            };
            let options = PostProcessOptions {
                fire_bloom_view: reactive.then_some(&fv),
                ..PostProcessOptions::default()
            };
            let mut enc = self
                .gpu
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            stack.execute_with_options(&mut enc, &self.gpu.queue, &inputs, &options, &ov);
            let buf = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("fsr3-test-readback"),
                size: u64::from(OW * OH * 8),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            enc.copy_texture_to_buffer(
                stack
                    .fsr3_history_texture()
                    .expect("fsr3 history")
                    .as_image_copy(),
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
            self.gpu.queue.submit([enc.finish()]);
            buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
            let _ = self.gpu.device.poll(wgpu::PollType::wait_indefinitely());
            let bytes = buf
                .slice(..)
                .get_mapped_range()
                .expect("map readback")
                .to_vec();
            bytes
                .as_chunks::<8>()
                .0
                .iter()
                .map(|p| f16_to_f32(u16::from_le_bytes([p[2], p[3]])))
                .collect()
        }
    }

    fn mean_abs_diff(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<f32>() / a.len() as f32
    }

    #[test]
    fn fsr3_multi_frame_halton_accumulation_converges_on_vulkan() {
        let Some(rig) = Rig::new() else { return };
        let mut stack = PostProcessStack::new(&rig.gpu);
        upload_hdr(&rig.gpu, &rig.hdr, RW, RH, checker(false));
        let mut prev: Vec<f32> = Vec::new();
        let mut last_delta = f32::MAX;
        for i in 0..16 {
            let cur = rig.frame(&mut stack, i, i == 0, false);
            assert!(
                cur.iter().all(|v| v.is_finite() && *v >= 0.0),
                "non-finite / negative history at frame {i}"
            );
            if !prev.is_empty() {
                last_delta = mean_abs_diff(&cur, &prev);
            }
            prev = cur;
        }
        let mean = prev.iter().sum::<f32>() / prev.len() as f32;
        let std = (prev.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / prev.len() as f32).sqrt();
        eprintln!(
            "[FSR3 GPU] converge mean={mean:.3} std={std:.3} last_frame_delta={last_delta:.4}"
        );
        assert!(
            (0.6..1.5).contains(&mean),
            "accumulated mean {mean} drifted from checker mean ~1.0"
        );
        assert!(
            std > 0.4,
            "output lost the 4px checker (blurred), std={std}"
        );
        assert!(
            last_delta < 0.25,
            "history did not settle (delta {last_delta})"
        );
    }

    #[test]
    fn official_ffx_jitter_and_provider_match_engine_convention_on_vulkan() {
        let Some(rig) = Rig::new() else { return };
        let mut ffx = crate::upscaler_vk::FfxUpscaler::new(
            &rig.gpu.device,
            (1280, 720),
            (1920, 1080),
            crate::upscaler_vk::ffx_abi::FFX_UPSCALE_ENABLE_HIGH_DYNAMIC_RANGE,
        )
        .expect("official AMD FidelityFX upscaler context");
        eprintln!("[FFX] provider version: {}", ffx.provider_version);
        let phases = ffx.jitter_phase_count(1280, 1920).expect("phase count");
        assert_eq!(
            phases as u32,
            crate::engine::jitter::jitter_phase_count(1.5),
            "phase count"
        );
        for i in 0..phases {
            let official = ffx.jitter_offset(i, phases).expect("jitter offset");
            let ours = jitter_offset(i as u32, phases as u32);
            assert!(
                (official[0] - ours[0]).abs() < 1e-5 && (official[1] - ours[1]).abs() < 1e-5,
                "jitter {i}: ffx {official:?} vs engine {ours:?}"
            );
        }
        let depth_range = crate::upscaler_vk::depth_range_from_projection(
            &crate::camera::perspective_rh(1.2, 1.0, 4.0, 24_000.0),
        );
        assert!(
            !depth_range.inverted
                && (depth_range.near - 4.0).abs() < 1e-2
                && (depth_range.far / 24_000.0 - 1.0).abs() < 1e-2,
            "{depth_range:?}"
        );
    }
}
