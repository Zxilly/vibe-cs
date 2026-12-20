#[path = "tests_fire_heat_haze.rs"]
mod fire_heat_haze;
#[path = "tests_ragdoll.rs"]
mod ragdoll;

use glam::{Mat4, Vec3};
use vibe_cs_source_assets::{
    NativeActorBone, NativeActorDraw, NativeActorMaterial, NativeAlphaMode, NativeAnimationKit,
    NativeBoneTransform, NativeKitSkeleton, NativeModelRole, NativeSkinnedModel,
};

use crate::{
    actor_cosmetics_gpu::GpuCosmeticModel,
    camera::{CameraMode, perspective_rh, source_horizontal_to_vertical_fov_deg},
    gpu::{GpuContext, pollster_block_on},
    viewmodel_gpu::{
        SOURCE_TO_EYE_MAT, VIEWMODEL_FAR, VIEWMODEL_NEAR, ViewmodelFrameInput, ViewmodelProfile,
    },
};

use super::super::{
    NativeSceneEngine,
    types::{DEFAULT_VIEWPORT_ID, ModelRef, RenderQuality, compute_aperture_rect},
};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Pixel {
    color: [f32; 4],
    depth: f32,
}

// Probe the actual sampled depth and HDR views without extra production texture usages.
fn read_scene(
    gpu: &GpuContext,
    mut encoder: wgpu::CommandEncoder,
    color: &wgpu::TextureView,
    depth: &wgpu::TextureView,
) -> Vec<Pixel> {
    let device = &gpu.device;
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("test-hdr-depth-probe"),
        source: wgpu::ShaderSource::Wgsl(
            r"
            @group(0) @binding(0) var hdr: texture_2d<f32>;
            @group(0) @binding(1) var depth: texture_depth_2d;
            @group(0) @binding(2) var<storage, read_write> results: array<f32>;

            @compute @workgroup_size(8, 8)
            fn main(@builtin(global_invocation_id) id: vec3<u32>) {
                let size = textureDimensions(hdr);
                if (any(id.xy >= size)) { return; }
                let coord = vec2<i32>(id.xy);
                let color = textureLoad(hdr, coord, 0);
                let offset = (id.y * size.x + id.x) * 5;
                results[offset] = color.r;
                results[offset + 1] = color.g;
                results[offset + 2] = color.b;
                results[offset + 3] = color.a;
                results[offset + 4] = textureLoad(depth, coord, 0);
            }
            "
            .into(),
        ),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("test-hdr-depth-probe"),
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    });
    let (w, h) = (color.texture().width(), color.texture().height());
    let size = u64::from(w * h) * std::mem::size_of::<Pixel>() as u64;
    let result = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(color),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(depth),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: result.as_entire_binding(),
            },
        ],
    });
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
    }
    encoder.copy_buffer_to_buffer(&result, 0, &staging, 0, size);
    gpu.queue.submit(Some(encoder.finish()));
    let slice = staging.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| {
        result.expect("map test pixels");
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("test submission finished");
    let mapped = slice.get_mapped_range().expect("GPU probe result");
    bytemuck::cast_slice(&mapped).to_vec()
}

fn quality(msaa_samples: u32) -> RenderQuality {
    RenderQuality {
        msaa_samples,
        bloom_enabled: false,
        cmaa2_enabled: false,
        ..Default::default()
    }
}

fn supported_samples(gpu: &GpuContext) -> Vec<u32> {
    let mut samples = vec![1, 4];
    if gpu.resolve_sample_count(2) == 2 {
        samples.insert(1, 2);
    }
    let adapter = gpu.adapter.get_info();
    eprintln!(
        "{} ({:?}) MSAA sample counts: {samples:?}",
        adapter.name, adapter.backend
    );
    samples
}

#[test]
fn viewmodel_gpu_preserves_hardware_coverage_and_resolves_cutout_depth() {
    let mut engine = NativeSceneEngine::new_headless(None).expect("headless GPU");
    let viewport = DEFAULT_VIEWPORT_ID;
    let edge = 96;
    let profile = ViewmodelProfile {
        fov: 90.0,
        offset_x: 0.0,
        offset_y: 0.0,
        offset_z: 0.0,
    };
    let model = viewmodel_fixture(profile.fov, edge);
    engine.default_ct_agent = Some(GpuCosmeticModel::upload(
        &engine.gpu,
        &engine.pipelines.actor_pbr,
        &model,
        false,
    ));
    let skeleton = NativeKitSkeleton {
        path: "fixture.vnmskel".into(),
        names: vec!["root".into()],
        parents: vec![None],
        bind: vec![NativeBoneTransform::IDENTITY],
        secondary_mounts: std::collections::BTreeMap::default(),
    };
    let kit = NativeAnimationKit {
        skeletons: vec![skeleton.clone(), skeleton],
        class_clips: Vec::new(),
        deltas: Vec::new(),
        action_clips: std::collections::BTreeMap::default(),
        weapons: Vec::new(),
        transition_durations: <_>::default(),
    };
    let aperture = compute_aperture_rect(CameraMode::Pov, edge, edge, Some(1.0));

    for (samples, left_handed) in supported_samples(&engine.gpu)
        .into_iter()
        .flat_map(|n| [(n, false), (n, true)])
    {
        let scope = engine
            .gpu
            .device
            .push_error_scope(wgpu::ErrorFilter::Validation);
        engine.pipelines.ensure_variant(&engine.gpu, samples);
        engine.set_quality_for(viewport, quality(samples));
        engine.sync_viewport_resources(viewport, edge, edge, edge, edge, samples);
        let session = engine.sessions.get_mut(viewport).unwrap();
        let model = engine.default_ct_agent.as_ref().unwrap();
        assert!(session.viewmodel.prepare(
            &engine.gpu,
            &engine.pipelines.actor_pbr,
            &kit,
            model,
            None,
            1.0,
            &ViewmodelFrameInput {
                weapon_item: None,
                action_branch: "idle",
                action_age_sec: 0.0,
                inspection_draw: None,
                muzzle_pose_age: None,
                casing: None,
                eject_pose_age: None,
                idle_age_sec: 0.0,
                camera_to_world: Mat4::IDENTITY,
                player_source_pos: [0.0; 3],
                weapon_kick: glam::Quat::IDENTITY,
                bob_sway: crate::viewmodel_gpu::ViewmodelBobAndSway::default(),
                profile,
                left_handed,
                ironsight: 0.0,
                hide_viewmodel: false,
                sun_dir_world: Vec3::Y,
                sun_color: Vec3::ZERO,
                sun_min_roughness: 0.04,
                sky_color: Vec3::X,
                ground_color: Vec3::Z,
                mip_bias: 0.0,
                has_sky_cube: false,
                backdrop_intensity: [1.0; 3],
                backdrop_yaw_rad: 0.0,
                charm_impulses: &[],
            },
        ));
        engine.prepare_frame_sao(
            viewport,
            Mat4::IDENTITY,
            Mat4::IDENTITY,
            [0.0, -1.0, 0.0, 1e9],
            aperture,
            quality(samples),
        );
        let targets = engine.sessions[viewport].targets.as_ref().unwrap();
        assert_eq!(targets.vm_msaa.is_some(), samples > 1);
        let scene_alpha = if samples > 1 { 0.75 } else { 1.0 };
        let mut encoder = engine
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        // The scene already contains volumetric smoke at this point in the frame.
        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.resolve_hdr_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.25,
                            g: 0.25,
                            b: 0.5,
                            a: f64::from(scene_alpha),
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
        }
        engine.encode_viewmodel_and_muzzle(
            &mut encoder,
            viewport,
            aperture,
            Some(&ModelRef::DefaultCt),
            None,
        );
        let pixels = read_scene(
            &engine.gpu,
            encoder,
            &targets.resolve_hdr_view,
            &targets.vm_depth_view,
        );
        let validation = pollster_block_on(scope.pop());
        assert!(
            validation.is_none(),
            "{samples}x viewmodel validation: {validation:?}"
        );

        let pixel = |x, y| {
            let column = if left_handed { edge - 1 - x } else { x };
            pixels[(y * edge + column) as usize]
        };
        // Opposite windings on the same two-sided fabric must keep facing
        // sky (red) and ground (blue) after the viewmodel is mirrored.
        let front = pixel(80, 80).color;
        let back = pixel(90, 90).color;
        assert!(front[0] > front[2], "left={left_handed} front={front:?}");
        assert!(back[2] > back[0], "left={left_handed} back={back:?}");
        let background = pixel(0, 0);
        assert_eq!(background.color, [0.25, 0.25, 0.5, scene_alpha]);
        assert_eq!(background.depth, 1.0);
        for p in [pixel(15, 15), pixel(63, 15)] {
            assert_eq!(
                p.color,
                [1.0, 0.0, 0.0, scene_alpha],
                "{samples}x solid or cutout"
            );
            assert!((0.0..1.0).contains(&p.depth));
        }
        let lens = pixel(15, 63);
        assert_eq!(
            lens.color,
            [0.125, 0.625, 0.25, scene_alpha],
            "{samples}x glass"
        );
        assert_eq!(lens.depth, 1.0);
        let additive = pixel(63, 63);
        assert_eq!(
            additive.color,
            [0.25, 0.75, 0.5, scene_alpha],
            "{samples}x additive"
        );
        assert_eq!(additive.depth, 1.0);

        let silhouette = |left, right| {
            (0..edge / 2)
                .flat_map(|y| (left..right).map(move |x| pixel(x, y)))
                .filter(|p| p.color[0] > 0.25 && p.color[0] < 1.0)
                .collect::<Vec<_>>()
        };
        for edge_pixels in [silhouette(0, edge / 2), silhouette(edge / 2, edge)] {
            assert_eq!(
                edge_pixels.is_empty(),
                samples == 1,
                "{samples}x silhouette"
            );
            for p in edge_pixels {
                let coverage = (p.color[0] - 0.25) / 0.75;
                assert_eq!(
                    coverage * samples as f32,
                    (coverage * samples as f32).round()
                );
                assert_eq!(p.color[2], 0.5 * (1.0 - coverage), "premultiplied edge");
                assert_eq!(p.color[3], scene_alpha, "preserve scene alpha");
            }
        }
    }
}

fn viewmodel_fixture(h_fov: f32, size: u32) -> NativeSkinnedModel {
    let identity = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];
    let project = perspective_rh(
        source_horizontal_to_vertical_fov_deg(h_fov).to_radians(),
        1.0,
        VIEWMODEL_NEAR,
        VIEWMODEL_FAR,
    );
    let mut positions = Vec::new();
    let mut vertex = |x: f32, y: f32| {
        let ndc_x = 2.0 * x / size as f32 - 1.0;
        let ndc_y = 1.0 - 2.0 * y / size as f32;
        let eye = Vec3::new(
            6.0 * ndc_x / project.x_axis.x,
            6.0 * ndc_y / project.y_axis.y,
            -6.0,
        );
        positions.push(SOURCE_TO_EYE_MAT.inverse().transform_point3(eye).to_array());
    };
    for (x, y) in [(0.0, 0.0), (48.0, 0.0), (0.0, 48.0), (48.0, 48.0)] {
        // Diagonal edges cross multiple subpixel sample positions.
        for (dx, dy) in [(5.13, 5.73), (42.31, 9.57), (9.61, 42.22)] {
            vertex(x + dx, y + dy);
        }
    }
    // A front and a back face in the unused corner of the additive quadrant.
    for (x, y) in [(76., 76.), (94., 94.)] {
        vertex(x, y);
        vertex(76., 94.);
        vertex(94., 76.);
    }
    NativeSkinnedModel {
        role: NativeModelRole::FirstPerson,
        model_path: "fixture.vmdl".into(),
        ao_capsules: Vec::new(),
        twist_constraints: Vec::new(),
        rig: None,
        attachments: Vec::new(),
        bones: vec![NativeActorBone {
            name: "root".into(),
            parent: None,
            bind: NativeBoneTransform::IDENTITY,
        }],
        inverse_binds: vec![identity],
        attach_inv_bind: identity,
        thrown_bones: Vec::new(),
        positions,
        normals: vec![[0.0, 0.0, 1.0]; 18],
        tangents: Vec::new(),
        uvs: [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]].repeat(6),
        uvs2: vec![[0.0; 2]; 18],
        sss_curvatures: vec![None; 18],
        joints: vec![[0; 4]; 18],
        weights: vec![[255, 0, 0, 0]; 18],
        indices: (0..18).collect(),
        draws: (0..5)
            .map(|i| NativeActorDraw {
                first_index: i * 3,
                index_count: if i == 4 { 6 } else { 3 },
                material: i as usize,
            })
            .collect(),
        textures: Vec::new(),
        materials: [
            (NativeAlphaMode::Opaque, [1.0, 0.0, 0.0], 1.0, false, true),
            (NativeAlphaMode::Cutout, [1.0, 0.0, 0.0], 0.625, false, true),
            (NativeAlphaMode::Blend, [0.0, 1.0, 0.0], 0.5, false, true),
            (NativeAlphaMode::Blend, [0.0, 1.0, 0.0], 0.5, true, true),
            (NativeAlphaMode::Opaque, [1.0; 3], 1.0, false, false),
        ]
        .into_iter()
        .map(
            |(alpha_mode, linear_tint, alpha, additive, unlit)| NativeActorMaterial {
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
                alpha_mode,
                alpha_cutout: alpha_mode == NativeAlphaMode::Cutout,
                alpha_cutoff: 0.5,
                additive,
                unlit,
                two_sided: true,
                metalness: 0.0,
                reflectance: 0.04,
                tint: [1.0, 1.0, 1.0, alpha],
                linear_tint,
                ironsight_opacity: None,
                label: None,
                sticker_finishes: Vec::new(),
            },
        )
        .collect(),
    }
}
