use glam::Mat4;
use vibe_cs_source_assets::{
    Encoding, NativeMip, NativeParticleEmitter, NativeParticleKind, NativeSpriteFrame,
    NativeSpriteSequence, NativeSpriteSheet, NativeTexture,
};

use super::*;
use crate::map_lighting_gpu::{GpuAmbientParticles, MapFullPipelines};

#[path = "tests_trail.rs"]
mod trail;
#[path = "tests_trail_sampling.rs"]
mod trail_sampling;

#[test]
fn animated_ground_splash_uses_the_sheet_batch() {
    let ambient =
        NativeAmbient {
            emitters: vec![NativeParticleEmitter {
            position: [0.0; 3],
            angles: [0.0; 3],
            effect_name: "particles/rain_fx/rain_edge_ground.vpcf".into(),
            kind: NativeParticleKind::Rain,
            bounds: None,
            scale: [1.0; 3],
            tint: [1.0; 3],
            start_active: true,
            velocity: None,
            texture: Some(concat!(
                r#"#vpcf1={"layers":[{"style":"ripple","texture":"atlas.vtex","#,
                r#""sheet":{"animationRate":1,"centerY":1},"rate":20,"life":[0.4,0.6],"#,
                r#""radius":[3,8],"radiusScale":[0,4],"alpha":[0.25,0.5],"additive":true}]}"#,
            ).into()),
            snapshot: None,
        }],
            ..NativeAmbient::default()
        };
    let cpu = crate::map_lighting_gpu::build_ambient_particle_data(&ambient).unwrap();
    assert!(cpu.instances.is_empty());
    let instances = &cpu.sheet_instances["atlas.vtex"];
    assert_eq!(instances.len(), 10);
    for instance in instances {
        assert_eq!(instance.timing_mask, [1.0, 1.0, 1.0, 0.0]);
        assert_eq!(instance.appearance[..2], [0.0, 4.0]);
        assert!((0.25..=0.5).contains(&instance.tint[3]));
    }
}

fn test_ambient() -> NativeAmbient {
    let mut ambient = NativeAmbient::default();
    ambient.spritecards.insert(
        "test.vtex".into(),
        NativeSpriteSheet {
            texture: NativeTexture {
                encoding: Encoding::Rgba8,
                linear: false,
                mips: vec![NativeMip {
                    width: 1,
                    height: 1,
                    data: vec![255; 4],
                }],
            },
            sequences: Vec::new(),
        },
    );
    ambient.emitters.push(NativeParticleEmitter {
        position: [0.0, 2.0, 0.0],
        angles: [0.0; 3],
        effect_name: "test.vpcf".into(),
        kind: NativeParticleKind::Other,
        bounds: None,
        scale: [1.0; 3],
        tint: [1.0; 3],
        start_active: true,
        velocity: None,
        texture: Some(concat!(
            r#"#vpcf1={"layers":[],"glow":{"radius":[48,48],"alpha":0.5,"color":[1,0,0],"renderers":["#,
            r#"{"texture":"test.vtex","effectsBloom":false,"radiusScale":0.01,"alphaScale":0.5,"selfIllum":1,"overbright":9,"featheringMaxDistance":2},"#,
            r#"{"texture":"test.vtex","effectsBloom":true,"radiusScale":0.01,"alphaScale":0.5,"selfIllum":1,"overbright":9,"featheringMaxDistance":2}]}}"#,
        ).into()),
        snapshot: None,
    });
    ambient
}

#[test]
fn ambient_spritecard_wgsl_validates() {
    let world = format!(
        "{}\n{}",
        include_str!("../../shaders/map_full.wgsl"),
        crate::shadows_gpu::SHADOW_SAMPLE_WGSL,
    );
    let rope = format!(
        "{}\n{}",
        include_str!("../../shaders/rope.wgsl"),
        crate::shadows_gpu::SHADOW_SAMPLE_WGSL,
    );
    for shader in [
        SHADER,
        trail::TRAIL,
        include_str!("../../shaders/sky.wgsl"),
        &world,
        &rope,
    ] {
        let module = wgpu::naga::front::wgsl::parse_str(shader).expect("ambient WGSL parses");
        wgpu::naga::valid::Validator::new(
            wgpu::naga::valid::ValidationFlags::all(),
            wgpu::naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("ambient WGSL validates");
    }
}

#[test]
fn ambient_spritecard_feathers_overbright_hdr_and_effects_bloom_on_vulkan() {
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let shadow = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
    let mut pipelines = MapFullPipelines::new_uncompiled(&gpu, &shadow);
    pipelines.ensure_variant(&gpu, 1);
    let ambient = test_ambient();
    let batches = glow_instances(&ambient);
    assert_eq!(batches.len(), 2);
    for batch in batches.values() {
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].center_radius[3], 48.0 * 0.01);
        assert_eq!(batch[0].light_feather, [1.0, 9.0, 2.0]);
    }
    check_targets(&gpu, &pipelines, &ambient, 0.0, [0x3c80; 2]);
}

pub(super) fn trail_ambient() -> NativeAmbient {
    let mut ambient = test_ambient();
    let layers = [false, true].map(|bloom| {
        serde_json::json!({
            "style":"spark", "texture":"test.vtex", "additive":true, "secondary":bloom,
            "initial":1, "radius":[0.5,0.5], "life":[1,1], "velocity":[[0,0,2],[0,0,2]],
            "alpha":if bloom { [0.75; 2] } else { [0.5; 2] }, "color":[[1,0,0,1],[1,0,0,1]],
            "trail":{
                "duration":[0.5,0.5], "lengthScale":1, "minLength":0, "maxLength":1,
                "lengthFadeInTime":0, "ignoreDt":false, "constrainRadiusToLengthRatio":1,
                "clampV":true, "clampUv":bloom, "effectsBloom":bloom, "scaleOffsetV":[-1,1],
                "sequence":[4,4], "fitLifetime":true, "animationRate":0.5, "bursts":[],
                "yaw":[180,180], "flipUvBasedOnPitchYaw":bloom,
                "textures":["test.vtex"], "overbright":if bloom { 2 } else { 1 },
                "featheringMode":"PARTICLE_DEPTH_FEATHERING_ON_OPTIONAL", "featheringMaxDist":2
            }
        })
    });
    ambient.emitters[0].texture = Some(format!("#vpcf1={}", serde_json::json!({"layers":layers})));
    ambient
}

#[test]
fn ambient_live_trail_shares_simulation_and_routes_bloom_on_vulkan() {
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let shadow = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
    let mut pipelines = MapFullPipelines::new_uncompiled(&gpu, &shadow);
    pipelines.ensure_variant(&gpu, 1);
    pipelines.ensure_variant(&gpu, 4);
    let mut ambient = trail_ambient();
    assert!(crate::map_lighting_gpu::build_ambient_particle_data(&ambient).is_none());
    // At t=.25 the segment spans +/- .5. Feather .5, alpha .5/.75, bloom overbright 2.
    check_targets(&gpu, &pipelines, &ambient, 0.25, [0x3400, 0x3a00]);

    let atlas = ambient.spritecards.get_mut("test.vtex").unwrap();
    atlas.texture.mips[0].width = 2;
    atlas.texture.mips[0].data = vec![255, 255, 255, 255, 0, 0, 0, 255];
    atlas.sequences.push(NativeSpriteSequence {
        id: 4,
        clamp: true,
        total_time: 2.0,
        frames: [[0.0, 0.0, 0.5, 1.0], [0.5, 0.0, 1.0, 1.0]]
            .map(|uv| NativeSpriteFrame {
                duration: 1.0,
                cropped: uv,
                uncropped: uv,
            })
            .into(),
    });
    // Quarter blend from white to black, not the midpoint of the entire atlas.
    check_targets(&gpu, &pipelines, &ambient, 0.25, [0x3200, 0x3880]);
}

fn check_targets(
    gpu: &GpuContext,
    pipelines: &MapFullPipelines,
    ambient: &NativeAmbient,
    time: f32,
    expected: [u16; 2],
) {
    let particles = GpuAmbientParticles::upload(gpu, pipelines, ambient).unwrap();
    assert!(particles.has_effects_bloom());
    let projection = crate::camera::perspective_rh(1.0, 1.0, 1.0, 5.0);
    particles.update_camera_and_time(&gpu.queue, Mat4::IDENTITY, projection, 2.0);
    assert_eq!(particles.particle_count(), 0);
    particles.update_camera_and_time(&gpu.queue, Mat4::IDENTITY, projection, time);
    particles.update_camera_and_time(&gpu.queue, Mat4::IDENTITY, projection, time);
    assert_eq!(particles.particle_count(), u32::from(time > 0.0));
    let extent = wgpu::Extent3d {
        width: 3,
        height: 3,
        depth_or_array_layers: 1,
    };
    let texture = |format, usage| {
        gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-ambient-spritecard"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    };
    let hdr = texture(
        HDR_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let depth = texture(
        DEPTH_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let hdr_view = hdr.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
    let read = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test-ambient-spritecard-readback"),
        size: 16,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let behind_sprite = projection.project_point3(glam::Vec3::new(0.0, 0.0, -3.0)).z;
    drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &depth_view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(behind_sprite),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        ..Default::default()
    }));
    for bloom in [false, true] {
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &hdr_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: (!bloom).then_some(
                    wgpu::RenderPassDepthStencilAttachment {
                        view: &depth_view,
                        depth_ops: None,
                        stencil_ops: None,
                    },
                ),
                ..Default::default()
            });
            if bloom {
                particles.render_effects_bloom(
                    &gpu.device,
                    &mut pass,
                    pipelines,
                    1,
                    &depth_view,
                    [1.0, 1.0, 0.0, 0.0],
                );
            } else {
                particles.render(&mut pass, pipelines, 1, &gpu.device, &depth_view);
            }
        }
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                origin: wgpu::Origin3d { x: 1, y: 1, z: 0 },
                ..hdr.as_image_copy()
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &read,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 8 * u64::from(bloom),
                    ..Default::default()
                },
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
    }
    gpu.queue.submit(Some(encoder.finish()));
    let slice = read.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| tx.send(result).unwrap());
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    rx.recv().unwrap().unwrap();
    let bytes = slice.get_mapped_range().unwrap();
    for (pixel, expected) in bytes.as_chunks::<8>().0.iter().zip(expected) {
        let red = u16::from_le_bytes(pixel[..2].try_into().unwrap());
        assert!(
            // WARP quantizes the interpolated atlas sample to an 8-bit weight.
            red.abs_diff(expected)
                <= if gpu.backend == wgpu::Backend::Dx12
                    && gpu.adapter.get_info().device_type == wgpu::DeviceType::Cpu
                {
                    8
                } else {
                    1
                },
            "half-float red {red:#x}, expected {expected:#x}"
        );
        assert_eq!(pixel[2..6], [0; 4], "green and blue remain zero");
    }
}
