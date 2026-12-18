use glam::{Mat4, Vec3};
use vibe_cs_source_assets::{
    NativeActorBone, NativeActorDraw, NativeActorMaterial, NativeAlphaMode, NativeBoneTransform,
    NativeModelRole, NativeSkinnedModel,
};
use wgpu::util::DeviceExt;

use super::*;
use crate::{
    actor_cosmetics_gpu::{ActorPbrFrameUniforms, ActorPbrPipelines, GpuCosmeticModel},
    gpu::GpuContext,
};

fn texture(
    gpu: &GpuContext,
    label: &str,
    [width, height]: [u32; 2],
    sample_count: u32,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

fn sampled_target() -> wgpu::TextureUsages {
    wgpu::TextureUsages::TEXTURE_BINDING
        | wgpu::TextureUsages::COPY_SRC
        | wgpu::TextureUsages::COPY_DST
        | wgpu::TextureUsages::RENDER_ATTACHMENT
}

/// Dark 0.25 actors against a high-frequency 0.5 / 2.0 RGBA16F checkerboard.
fn checkerboard(width: u32, height: u32, actor: impl Fn(u32, u32) -> bool) -> Vec<[u16; 4]> {
    let mut scene = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let v: u16 = if actor(x, y) {
                0x3400
            } else if (x + y) % 2 == 0 {
                0x3800
            } else {
                0x4000
            };
            scene.push([v, v, v, 0x3c00]);
        }
    }
    scene
}

fn read_texture<T: Pod>(gpu: &GpuContext, texture: &wgpu::Texture) -> Vec<T> {
    let size = texture.size();
    let row = size.width * std::mem::size_of::<T>() as u32;
    assert_eq!(
        row % wgpu::COPY_BYTES_PER_ROW_ALIGNMENT,
        0,
        "readback row must be aligned"
    );
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("visibility-readback"),
        size: u64::from(row * size.height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    enc.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                bytes_per_row: Some(row),
                ..Default::default()
            },
        },
        size,
    );
    gpu.queue.submit(Some(enc.finish()));
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, |result| result.unwrap());
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    let data = buffer.slice(..).get_mapped_range().unwrap();
    let mut out = vec![T::zeroed(); (size.width * size.height) as usize];
    bytemuck::cast_slice_mut::<T, u8>(&mut out).copy_from_slice(&data);
    out
}

fn f16_to_f32(bits: u16) -> f32 {
    let exponent = i32::from((bits >> 10) & 0x1f);
    let mantissa = f32::from(bits & 0x3ff);
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    if exponent == 0 {
        sign * mantissa * 2f32.powi(-24)
    } else {
        sign * (1.0 + mantissa / 1024.0) * 2f32.powi(exponent - 15)
    }
}

/// One opaque, rigidly skinned 48 x 64 unit quad, indexed in both windings.
fn player_quad() -> NativeSkinnedModel {
    let identity_3x4 = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];
    NativeSkinnedModel {
        ao_capsules: Vec::new(),
        role: NativeModelRole::ThirdPerson,
        model_path: "characters/models/test/player_quad.vmdl".to_owned(),
        rig: None,
        attachments: Vec::new(),
        bones: vec![NativeActorBone {
            name: "root".to_owned(),
            parent: None,
            bind: NativeBoneTransform::IDENTITY,
        }],
        inverse_binds: vec![identity_3x4],
        positions: vec![
            [0.0, 0.0, 0.0],
            [48.0, 0.0, 0.0],
            [48.0, 64.0, 0.0],
            [0.0, 64.0, 0.0],
        ],
        normals: vec![[0.0, 0.0, 1.0]; 4],
        tangents: Vec::new(),
        uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
        uvs2: vec![[0.0, 0.0]; 4],
        sss_curvatures: vec![None; 4],
        joints: vec![[0; 4]; 4],
        weights: vec![[255, 0, 0, 0]; 4],
        indices: vec![0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2],
        draws: vec![NativeActorDraw {
            first_index: 0,
            index_count: 12,
            material: 0,
        }],
        materials: vec![NativeActorMaterial {
            albedo: None,
            normal: None,
            normal_roughness_in_blue: false,
            ao: None,
            ao_channel: 0,
            roughness_metalness: None,
            metalness_range: [0.0, 1.0],
            metalness_transition_bias: 1.0,
            metal_from_albedo_alpha: false,
            cloth_sheen: None,
            skin_sss: None,
            anisotropic_gloss: None,
            spherical_anisotropy: None,
            hair: false,
            hair_gloss: [0.0; 3],
            hair_mask: None,
            pearlescent_scale: 0.0,
            eyeballs: None,
            distance_contrast: None,
            self_illum: None,
            detail: None,
            alpha_mode: NativeAlphaMode::Opaque,
            alpha_cutout: false,
            alpha_cutoff: 0.5,
            additive: false,
            unlit: false,
            two_sided: false,
            metalness: 0.0,
            reflectance: 0.04,
            tint: [1.0, 1.0, 1.0, 1.0],
            linear_tint: [1.0, 1.0, 1.0],
            ironsight_opacity: None,
            label: None,
            sticker_finishes: Vec::new(),
        }],
        textures: Vec::new(),
        attach_inv_bind: identity_3x4,
    }
}

#[test]
fn only_the_player_silhouette_changes_in_the_hdr_scene() {
    // A row of 32 RGBA16F pixels fits the 256-byte readback alignment exactly.
    const W: u32 = 32;
    const H: u32 = 16;
    let gpu = GpuContext::new(None).expect("headless GPU");
    let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
    let actor_pipes = ActorPbrPipelines::new(&gpu, &shadow_bgl);
    let vis = PlayerVisibilityPass::new(&gpu.device, &actor_pipes.frame_bgl, 1);

    let extent = wgpu::Extent3d {
        width: W,
        height: H,
        depth_or_array_layers: 1,
    };
    let with_players = texture(&gpu, "vis-src", [W, H], 1, HDR_FORMAT, sampled_target());
    let data_color = texture(
        &gpu,
        "vis-data",
        [W, H],
        1,
        wgpu::TextureFormat::Rgba8Unorm,
        sampled_target(),
    );
    let output = texture(&gpu, "vis-out", [W, H], 1, HDR_FORMAT, sampled_target());
    let actor = |x: u32, y: u32| (12..20).contains(&x) && (4..12).contains(&y);
    let scene = checkerboard(W, H, actor);
    let mut mask = Vec::new();
    for y in 0..H {
        for x in 0..W {
            mask.push(if actor(x, y) {
                [255_u8, 220, 0, 255]
            } else {
                [0, 0, 0, 255]
            });
        }
    }
    let layout = |stride| wgpu::TexelCopyBufferLayout {
        bytes_per_row: Some(W * stride),
        ..Default::default()
    };
    gpu.queue.write_texture(
        with_players.as_image_copy(),
        bytemuck::cast_slice(&scene),
        layout(8),
        extent,
    );
    gpu.queue.write_texture(
        data_color.as_image_copy(),
        bytemuck::cast_slice(&mask),
        layout(4),
        extent,
    );

    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    enc.copy_texture_to_texture(with_players.as_image_copy(), output.as_image_copy(), extent);
    vis.encode_contrast(
        &gpu.device,
        &gpu.queue,
        &mut enc,
        [1.0 / W as f32, 1.0 / H as f32],
        DEFAULT_PLAYER_VIS_STRENGTH,
        &with_players.create_view(&wgpu::TextureViewDescriptor::default()),
        &data_color.create_view(&wgpu::TextureViewDescriptor::default()),
        &output.create_view(&wgpu::TextureViewDescriptor::default()),
    );
    gpu.queue.submit(Some(enc.finish()));
    let pixels: Vec<[u16; 4]> = read_texture(&gpu, &output);
    for (i, (before, after)) in scene.iter().zip(&pixels).enumerate() {
        let x = i % W as usize;
        if !(8..24).contains(&x) {
            assert_eq!(before, after, "background changed at pixel {i}");
        }
        assert_eq!(before[3], after[3], "scene alpha changed at pixel {i}");
    }
    let edge = (8 * W + 12) as usize;
    assert_ne!(scene[edge], pixels[edge], "silhouette contrast was lost");
}

/// Mirrors `PostFramePasses::encode_player_visibility`: depth-tested player data into the
/// multisampled mask, resolve, then the alpha-blended contrast over the resolved HDR scene.
#[test]
fn msaa_player_data_gates_contrast_to_visible_live_players() {
    // 64 texels keep both RGBA8 and RGBA16F readback rows 256-byte aligned.
    const W: u32 = 64;
    const H: u32 = 32;
    // Orthographic world units per pixel. The 8 px tall quad spans a 64 unit player.
    const UNIT: f32 = 8.0;
    let gpu = GpuContext::new(None).expect("headless GPU");
    let samples = gpu.resolve_sample_count(4);
    eprintln!("player visibility data pass sample count: {samples}");
    let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
    let actor_pipes = ActorPbrPipelines::new(&gpu, &shadow_bgl);
    let vis = PlayerVisibilityPass::new(&gpu.device, &actor_pipes.frame_bgl, samples);
    let quad = GpuCosmeticModel::upload(&gpu, &actor_pipes, &player_quad(), false);

    // Bone slots place one quad per draw: x in pixels, feet at world y 128 (row 16),
    // z either side of the 0.5 scene depth cleared below.
    let place = |column: f32, z: f32| {
        Mat4::from_translation(Vec3::new(column * UNIT, 128.0, z)).to_cols_array_2d()
    };
    let bones = [
        place(22.0, -25.0), // 0: prop or corpse, never a live player
        place(6.5, -25.0),  // 1: visible player, left edge on a pixel centre
        place(38.0, -75.0), // 2: live player behind the scene depth
        place(54.0, -25.0), // 3: live player inside the near fade
    ];
    let bones_buf = gpu
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("visibility-test-bones"),
            contents: bytemuck::cast_slice(&bones),
            usage: wgpu::BufferUsages::STORAGE,
        });
    let frame = ActorPbrFrameUniforms {
        // Pixel-space orthographic projection; world z = -25 / -75 maps to depth 0.25 / 0.75.
        view_proj: [
            [2.0 / (W as f32 * UNIT), 0.0, 0.0, 0.0],
            [0.0, 2.0 / (H as f32 * UNIT), 0.0, 0.0],
            [0.0, 0.0, -0.01, 0.0],
            [-1.0, -1.0, 0.0, 1.0],
        ],
        eye_pos: [0.0, 128.0, 0.0, 0.0],
        ..Default::default()
    };
    let frame_buf = gpu
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("visibility-test-frame"),
            contents: bytemuck::bytes_of(&frame),
            usage: wgpu::BufferUsages::UNIFORM,
        });
    let sampler = gpu
        .device
        .create_sampler(&wgpu::SamplerDescriptor::default());
    let fallbacks = crate::map_gpu::upload_fallback_textures(&gpu.device, &gpu.queue);
    let frame_bg = actor_pipes.create_frame_bg(
        &gpu.device,
        &frame_buf,
        &fallbacks.cube_view,
        &sampler,
        &sampler,
        &bones_buf,
    );
    // Origins only feed the data channels: distance to the eye and height above the feet.
    let origin = |distance: f32| Some([0.0, 128.0, -distance]);
    let draws = [
        ShadowCosmeticDraw {
            live_player_origin: None,
            model: &quad,
            base_slot: 0,
        },
        ShadowCosmeticDraw {
            live_player_origin: origin(400.0),
            model: &quad,
            base_slot: 1,
        },
        ShadowCosmeticDraw {
            live_player_origin: origin(400.0),
            model: &quad,
            base_slot: 2,
        },
        ShadowCosmeticDraw {
            live_player_origin: origin(40.0),
            model: &quad,
            base_slot: 3,
        },
    ];

    let size = [W, H];
    let extent = wgpu::Extent3d {
        width: W,
        height: H,
        depth_or_array_layers: 1,
    };
    let attachment = wgpu::TextureUsages::RENDER_ATTACHMENT;
    let depth = texture(&gpu, "vis-depth", size, samples, DEPTH_FORMAT, attachment);
    let msaa_mask = (samples > 1).then(|| {
        texture(
            &gpu,
            "vis-mask-msaa",
            size,
            samples,
            wgpu::TextureFormat::Rgba8Unorm,
            attachment,
        )
    });
    let mask = texture(
        &gpu,
        "vis-mask",
        size,
        1,
        wgpu::TextureFormat::Rgba8Unorm,
        sampled_target(),
    );
    let hdr = texture(&gpu, "vis-hdr", size, 1, HDR_FORMAT, sampled_target());
    let src = texture(&gpu, "vis-src", size, 1, HDR_FORMAT, sampled_target());

    let footprints = [6..13, 22..28, 38..44, 54..60];
    let scene = checkerboard(W, H, |x, y| {
        (8..16).contains(&y) && footprints.iter().any(|f| f.contains(&x))
    });
    gpu.queue.write_texture(
        hdr.as_image_copy(),
        bytemuck::cast_slice(&scene),
        wgpu::TexelCopyBufferLayout {
            bytes_per_row: Some(W * 8),
            ..Default::default()
        },
        extent,
    );

    let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
    let mask_view = mask.create_view(&wgpu::TextureViewDescriptor::default());
    let msaa_view = msaa_mask
        .as_ref()
        .map(|t| t.create_view(&wgpu::TextureViewDescriptor::default()));
    let hdr_view = hdr.create_view(&wgpu::TextureViewDescriptor::default());
    let src_view = src.create_view(&wgpu::TextureViewDescriptor::default());
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    drop(enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("vis-scene-depth"),
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &depth_view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(0.5),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        ..Default::default()
    }));
    let (view, resolve_target) = match &msaa_view {
        Some(msaa) => (msaa, Some(&mask_view)),
        None => (&mask_view, None),
    };
    let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("vis-data"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &depth_view,
            depth_ops: None,
            stencil_ops: None,
        }),
        ..Default::default()
    });
    vis.encode_data(&gpu.queue, &mut pass, &frame_bg, &draws);
    drop(pass);
    enc.copy_texture_to_texture(hdr.as_image_copy(), src.as_image_copy(), extent);
    vis.encode_contrast(
        &gpu.device,
        &gpu.queue,
        &mut enc,
        [1.0 / W as f32, 1.0 / H as f32],
        DEFAULT_PLAYER_VIS_STRENGTH,
        &src_view,
        &mask_view,
        &hdr_view,
    );
    gpu.queue.submit(Some(enc.finish()));

    let data: Vec<[u8; 4]> = read_texture(&gpu, &mask);
    let out: Vec<[u16; 4]> = read_texture(&gpu, &hdr);
    let at = |x: u32, y: u32| (y * W + x) as usize;
    for y in 8..16 {
        // Pixel-centre height above the feet over the 64 unit normalisation.
        let height = ((16 - y) as f32 - 0.5) * UNIT / 64.0;
        for x in 7..12 {
            let [r, g, b, a] = data[at(x, y)];
            assert_eq!((r, a), (255, 255), "visible player coverage at {x},{y}");
            assert!(
                (f32::from(g) - height * 255.0).abs() <= 2.0,
                "player height {g} at {x},{y}, expected {height}"
            );
            assert!(b.abs_diff(128) <= 1, "player distance {b} at {x},{y}");
        }
        if samples > 1 {
            let r = data[at(6, y)][0];
            assert!(
                0 < r && r < 255,
                "{samples}x resolve lost partial edge coverage at 6,{y}: {r}"
            );
        }
        for x in (22..28).chain(38..44) {
            assert_eq!(
                data[at(x, y)],
                [0, 0, 0, 255],
                "prop or occluded player wrote data at {x},{y}"
            );
        }
        for x in 54..60 {
            let [r, g, b, _] = data[at(x, y)];
            assert_eq!(r, 0, "player inside the near fade kept coverage at {x},{y}");
            assert!(
                g > 0 && b.abs_diff(242) <= 1,
                "near player data {g},{b} at {x},{y}"
            );
        }
    }

    for y in 0..H {
        for x in 0..W {
            let (before, after) = (scene[at(x, y)], out[at(x, y)]);
            assert_eq!(before[3], after[3], "scene alpha changed at {x},{y}");
            // The 4x4 taps reach four texels around the visible 6..13 x 8..16 footprint.
            let halo = (2..18).contains(&x) && (4..21).contains(&y);
            if !halo {
                assert_eq!(
                    before, after,
                    "pixel outside the visible player's halo changed at {x},{y}"
                );
            }
        }
    }
    assert_ne!(
        scene[at(9, 8)],
        out[at(9, 8)],
        "silhouette edge contrast was lost"
    );
    assert_ne!(
        scene[at(14, 12)],
        out[at(14, 12)],
        "no halo next to the visible player"
    );
    // Next to the halo the checkerboard is alpha blended, not replaced by a box filter.
    let luma = |p: [u16; 4]| f16_to_f32(p[0]);
    let before = (luma(scene[at(15, 12)]) - luma(scene[at(16, 12)])).abs();
    let after = (luma(out[at(15, 12)]) - luma(out[at(16, 12)])).abs();
    assert!(
        after >= 0.5 * before,
        "checkerboard contrast collapsed {before} -> {after}"
    );
}
