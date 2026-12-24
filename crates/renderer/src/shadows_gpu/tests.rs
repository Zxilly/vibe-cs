use glam::{Mat4, Vec3};
use vibe_cs_source_assets::{NativeLocalLight, NativeLocalLightKind, NativeLocalLightShape};

use super::{
    SUN_CASCADE_0_SIZE, SUN_CASCADE_SIZES, ShadowCasterBounds, ShadowPassUniforms,
    ShadowSystemUniforms,
    frustum::{SUN_CASCADE_CROSSFADE, build_light_basis, fit_texel_snapped_cascade},
    local_shadows::select_local_shadow_lights,
};
use crate::{camera::CameraMatrices, gpu::GpuContext};

#[test]
fn viewmodel_sun_projection_isolated_from_world_filters_at_each_quality() {
    use super::{ShadowQuality, VIEWMODEL_SUN_LAYER, frustum::viewmodel_sun_tile};
    for (quality, enabled) in [
        (ShadowQuality::Off, false),
        (ShadowQuality::Fast, false),
        (ShadowQuality::Medium, true),
        (ShadowQuality::High, true),
        (ShadowQuality::Full, true),
    ] {
        let count = quality.sun_cascade_count();
        assert_eq!(viewmodel_sun_tile(false, count), [0.0; 4]);
        let [origin, scale, depth_per_texel, layer] = viewmodel_sun_tile(true, count);
        assert_eq!(scale > 0.0, enabled);
        if enabled {
            assert_eq!(layer as usize, VIEWMODEL_SUN_LAYER);
            let dim = SUN_CASCADE_0_SIZE as f32;
            let world = SUN_CASCADE_SIZES[layer as usize] as f32;
            // Smoke's 3x3 PCF reaches one texel beyond a world edge;
            // leave one bilinear footprint for each tile as well.
            assert!(world + 2.0 < origin * dim - 1.0);
            assert!((origin + scale) * dim + 1.0 < dim);
            assert!(depth_per_texel > 0.0);
        }
    }
}

#[test]
fn viewmodel_sun_projection_tracks_eye_space_and_preserves_mirrored_depth() {
    use super::{CLIP_TO_TEX_WGPU, frustum::viewmodel_sun_projection};
    use crate::camera::perspective_rh;

    let sun = Vec3::new(-0.372, 0.866, -0.335).normalize();
    for aspect in [0.5, 1.0, 4.0 / 3.0, 16.0 / 9.0, 2.7] {
        let eye = Vec3::new(3200.0, 277.0, -1190.0) * aspect;
        let proj = perspective_rh(1.1, aspect, 4.0, 24_000.0);
        let view = Mat4::from_rotation_y(0.7) * Mat4::from_translation(-eye);
        let camera = CameraMatrices {
            eye,
            forward: view.inverse().transform_vector3(Vec3::NEG_Z),
            up: Vec3::Y,
            fov_y_rad: 1.1,
            proj,
            view,
            view_proj: proj * view,
        };
        for dir in [sun, Vec3::Y, Vec3::NEG_Y] {
            let to_uvz = CLIP_TO_TEX_WGPU * viewmodel_sun_projection(&camera, dir);
            let center = to_uvz.project_point3(Vec3::new(0.0, 0.0, -20.0));
            assert!(center.abs_diff_eq(Vec3::splat(0.5), 1e-5));
            for hand in [-1.0, 1.0] {
                let receiver = Vec3::new(5.0 * hand, -5.0, -15.0);
                let caster = receiver + view.transform_vector3(dir) * 2.0;
                let a = to_uvz.project_point3(receiver);
                let b = to_uvz.project_point3(caster);
                assert!(a.cmpgt(Vec3::splat(0.035)).all() && a.cmplt(Vec3::splat(0.965)).all());
                assert!(a.truncate().abs_diff_eq(b.truncate(), 1e-5));
                assert!(b.z < a.z);
            }
        }
    }
}

#[test]
fn static_sun_cache_reuses_cascades_during_follow_camera_motion() {
    use super::{ShadowFrameInput, ShadowSystem, create_shadow_sample_bgl};
    use crate::{
        actor_cosmetics_gpu::ActorPbrPipelines, camera::perspective_rh, engine::ShadowMode,
        map_lighting_gpu::MapFullPipelines,
    };

    let gpu = GpuContext::new(None).expect("headless GPU context");
    let shadow_bgl = create_shadow_sample_bgl(&gpu.device);
    let map = MapFullPipelines::new(&gpu, &shadow_bgl);
    let actors = ActorPbrPipelines::new(&gpu, &shadow_bgl);
    let mut shadows = ShadowSystem::new(&gpu, &map.depth_material_bgl, &actors.material_bgl);
    let camera = |x| {
        let eye = Vec3::new(x, 0.0, 0.0);
        let fov_y_rad = std::f32::consts::FRAC_PI_2;
        let proj = perspective_rh(fov_y_rad, 1.0, 4.0, 24_000.0);
        let view = Mat4::from_translation(-eye);
        CameraMatrices {
            eye,
            forward: Vec3::NEG_Z,
            up: Vec3::Y,
            fov_y_rad,
            proj,
            view,
            view_proj: proj * view,
        }
    };
    let prepare = |shadows: &mut ShadowSystem, x, sun_dir, clip_plane| {
        let cam = camera(x);
        let mut input = ShadowFrameInput::from_engine_mode(ShadowMode::Sun, &cam, sun_dir, None);
        input.clip_plane = clip_plane;
        shadows.prepare_frame(&gpu.queue, &input)
    };
    let rebuild = |shadows: &mut ShadowSystem| {
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        shadows.render_sun_cascades(&mut encoder, &[], &[], &[], None, None, None);
        gpu.queue.submit(Some(encoder.finish()));
    };

    let clip_plane = [0.0, -1.0, 0.0, 1e9];
    assert!(prepare(&mut shadows, 0.0, Vec3::Z, clip_plane).static_redraw_needed[0]);
    rebuild(&mut shadows);
    let matrices = shadows.uniforms.sun_cascade_matrices;
    for x in [8.0, 16.0, 24.0, 32.0, 40.0, 48.0] {
        assert_eq!(
            prepare(&mut shadows, x, Vec3::Z, clip_plane).static_redraw_needed,
            [false; 4],
            "camera moved {x} units"
        );
        assert_eq!(shadows.uniforms.sun_cascade_matrices, matrices);
    }

    assert!(prepare(&mut shadows, 150.0, Vec3::Z, clip_plane).static_redraw_needed[0]);
    rebuild(&mut shadows);
    let sun_dir = Vec3::new(0.0, 0.2, 1.0);
    assert!(prepare(&mut shadows, 150.0, sun_dir, clip_plane).static_redraw_needed[0]);
    rebuild(&mut shadows);
    assert!(prepare(&mut shadows, 150.0, sun_dir, [1.0, 0.0, 0.0, 0.0]).static_redraw_needed[0]);
}

pub(super) fn assert_full_cascade_coverage(
    uniforms: &ShadowSystemUniforms,
    camera: &CameraMatrices,
) {
    let split = uniforms.sun_cascade_splits;
    assert_eq!(split, [144.0, (144.0_f32 * 700.0).sqrt(), 700.0, 1750.0]);
    let view_to_world = camera.view.inverse();
    let cascade_near = Mat4::from_cols_array_2d(&uniforms.sun_cascade_matrices[0]);
    let depth_row = glam::Vec4::from_array(uniforms.sun_view_depth);
    for z in [crate::viewmodel_gpu::VIEWMODEL_NEAR, 5.0, 20.0, 40.0] {
        for xy in [(-10.0, -16.0), (0.0, 0.0), (10.0, 8.0)] {
            let world = view_to_world.transform_point3(Vec3::new(xy.0, xy.1, -z));
            let view_depth = world.extend(1.0).dot(depth_row);
            assert!((view_depth - z).abs() < 1e-3 && view_depth < split[0]);
            let uvz = cascade_near.project_point3(world);
            assert!(
                (0.035..0.965).contains(&uvz.x)
                    && (0.035..0.965).contains(&uvz.y)
                    && (0.02..0.98).contains(&uvz.z),
                "cascade 0 fades at near receiver {world:?}: {uvz:?}"
            );
        }
    }
    for (c, &size) in SUN_CASCADE_SIZES.iter().enumerate() {
        let params = uniforms.sun_cascade_params[c];
        assert_eq!(params[2], size as f32 / SUN_CASCADE_0_SIZE as f32);
        assert_eq!(params[3], size as f32);
        let matrix = Mat4::from_cols_array_2d(&uniforms.sun_cascade_matrices[c]);
        // The nominal segment starts inside this map's fitted bounds, even where
        // it overlaps the previous map's crossfade band.
        let start = if c == 0 {
            5.0
        } else {
            split[c - 1] - SUN_CASCADE_CROSSFADE
        };
        for depth in [start, split[c]] {
            let uvz = matrix.project_point3(camera.eye + camera.forward * depth);
            assert!(uvz.cmpge(Vec3::splat(0.02)).all() && uvz.cmple(Vec3::splat(0.98)).all());
        }
    }
}

pub(super) fn assert_sun_layer_written(
    gpu: &GpuContext,
    depth_texture: &wgpu::Texture,
    layer: usize,
    viewport: u32,
) {
    let edge = SUN_CASCADE_0_SIZE;
    let depths = readback_depth_slice(gpu, depth_texture, edge, edge, layer as u32);
    let mut written = 0;
    for (idx, &depth) in depths.iter().enumerate() {
        if depth < 0.999 {
            let x = idx as u32 % edge;
            let y = idx as u32 / edge;
            assert!(
                x < viewport && y < viewport,
                "caster outside layer {layer} viewport"
            );
            written += 1;
        }
    }
    assert!(written > 0, "no caster depth written to layer {layer}");
}

pub(super) fn make_local_light(
    kind: NativeLocalLightKind,
    position: [f32; 3],
    direction: [f32; 3],
    range: f32,
    baked_shadow_index: Option<u8>,
) -> NativeLocalLight {
    NativeLocalLight {
        kind,
        position,
        direction,
        right: [1.0, 0.0, 0.0],
        up: [0.0, 0.0, 1.0],
        color: [1.0, 0.9, 0.8],
        lumens: Some(400.0),
        range,
        falloff: [1.0, 0.0, 1.0],
        shape_size: NativeLocalLightShape {
            width: 32.0,
            height: 32.0,
            inverse_near: 0.01,
            shear: [0.0, 0.0],
            soft_x: 0.1,
            soft_y: 0.1,
            skirt: 0.1,
            skirt_near: 0.1,
            roundness: 0.0,
            inner_angle: 30.0,
            outer_angle: 45.0,
            angle_segment_half_length: 0.0,
        },
        baked_shadow_index,
        min_roughness: 0.05,
        distance_fade: None,
        priority: Some(0),
        dynamic_shadows: true,
        shadow_map_size: None,
        render_diffuse: true,
        render_specular: true,
        illumination: None,
        cookie: None,
        cookie_texture: None,
    }
}

pub(super) fn readback_depth_slice(
    gpu: &GpuContext,
    tex: &wgpu::Texture,
    width: u32,
    height: u32,
    layer: u32,
) -> Vec<f32> {
    let bytes_per_pixel = 4u32;
    let unpadded_bpr = width * bytes_per_pixel;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded_bpr = unpadded_bpr.div_ceil(align) * align;

    let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("shadow-test-depth-readback"),
        size: u64::from(padded_bpr) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("shadow-test-readback-enc"),
        });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: tex,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: 0,
                y: 0,
                z: layer,
            },
            aspect: wgpu::TextureAspect::DepthOnly,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded_bpr),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    gpu.queue.submit(Some(encoder.finish()));

    let slice = staging.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv().expect("map channel").expect("map depth buffer");

    let mapped = slice.get_mapped_range().expect("mapped depth range");
    let mut out = Vec::with_capacity((width * height) as usize);
    for row in 0..height as usize {
        let start = row * padded_bpr as usize;
        let row_bytes = &mapped[start..start + unpadded_bpr as usize];
        out.extend_from_slice(bytemuck::cast_slice::<u8, f32>(row_bytes));
    }
    drop(mapped);
    staging.unmap();
    out
}

#[test]
fn uniform_struct_sizes_match_wgsl_std140_layout() {
    assert_eq!(
        std::mem::offset_of!(ShadowSystemUniforms, viewmodel_sun_matrix),
        1920
    );
    assert_eq!(std::mem::size_of::<ShadowSystemUniforms>(), 2000);
    assert_eq!(std::mem::size_of::<ShadowPassUniforms>(), 96);
    assert_eq!(std::mem::size_of::<ShadowSystemUniforms>() % 16, 0);
    assert_eq!(std::mem::size_of::<ShadowPassUniforms>() % 16, 0);
}

#[test]
fn texel_snapping_is_invariant_under_sub_texel_camera_jitter() {
    let sun_dir = Vec3::new(0.45, 0.78, 0.42).normalize();
    let (right, up) = build_light_basis(sun_dir);

    let recv_min = Vec3::new(-120.0, -80.0, -50.0);
    let recv_max = Vec3::new(120.0, 80.0, 50.0);
    let a = fit_texel_snapped_cascade(SUN_CASCADE_0_SIZE, recv_min, recv_max, right, up, sun_dir);

    // Shift receiver bounds by 25% of one shadow texel in light-space XY: snapped center must match!
    let jitter = Vec3::new(a.texel_world * 0.25, -a.texel_world * 0.2, 0.0);
    let b = fit_texel_snapped_cascade(
        SUN_CASCADE_0_SIZE,
        recv_min + jitter,
        recv_max + jitter,
        right,
        up,
        sun_dir,
    );

    assert!((a.texel_world - b.texel_world).abs() < 1e-6);
    for col in 0..4 {
        for row in 0..4 {
            assert!(
                (a.shadow_matrix.col(col)[row] - b.shadow_matrix.col(col)[row]).abs() < 1e-6,
                "cascade matrix drifted on sub-texel shift at [{col}][{row}]"
            );
        }
    }

    // Verify a static world point shifts by an exact integer number of texels when camera moves by >= 1 texel.
    let big_shift = Vec3::new(a.texel_world * 3.0, a.texel_world * -2.0, 0.0);
    let c = fit_texel_snapped_cascade(
        SUN_CASCADE_0_SIZE,
        recv_min + big_shift,
        recv_max + big_shift,
        right,
        up,
        sun_dir,
    );
    let world_pt = Vec3::new(17.3, 42.1, -9.8);
    let uv_a = a.shadow_matrix.project_point3(world_pt);
    let uv_c = c.shadow_matrix.project_point3(world_pt);
    let du_texels = (uv_a.x - uv_c.x) * SUN_CASCADE_0_SIZE as f32;
    let dv_texels = (uv_a.y - uv_c.y) * SUN_CASCADE_0_SIZE as f32;
    assert!(
        (du_texels - du_texels.round()).abs() < 1e-3,
        "non-integer texel shift du={du_texels}"
    );
    assert!(
        (dv_texels - dv_texels.round()).abs() < 1e-3,
        "non-integer texel shift dv={dv_texels}"
    );
}

#[test]
fn local_atlas_selects_top_4_by_distance_priority_and_culls_invalid() {
    let casters = [ShadowCasterBounds {
        center: Vec3::new(0.0, 36.0, 0.0),
        radius: 40.0,
    }];
    let lights = vec![
        // 0: Omni far -> excluded (5th closest)
        make_local_light(
            NativeLocalLightKind::Omni,
            [300.0, 0.0, 80.0],
            [0.0, 0.0, -1.0],
            500.0,
            None,
        ),
        // 1: Spot close (dist ~84) -> #2
        make_local_light(
            NativeLocalLightKind::Spot,
            [0.0, 0.0, 120.0],
            [0.0, 0.0, -1.0],
            400.0,
            Some(0),
        ),
        // 2: Barn medium (dist ~111) -> #4
        make_local_light(
            NativeLocalLightKind::Barn,
            [40.0, 0.0, 140.0],
            [0.0, 0.0, -1.0],
            450.0,
            Some(1),
        ),
        // 3: Omni directly above caster (dist ~31) -> #1 closest overhead lamp
        make_local_light(
            NativeLocalLightKind::Omni,
            [20.0, 0.0, 60.0],
            [0.0, 0.0, -1.0],
            400.0,
            Some(2),
        ),
        // 4: Rect close (dist ~94) -> #3
        make_local_light(
            NativeLocalLightKind::Rect,
            [0.0, 0.0, 130.0],
            [0.0, 0.0, -1.0],
            400.0,
            None,
        ),
        // 5: Spot pointing away from caster -> culled
        make_local_light(
            NativeLocalLightKind::Spot,
            [0.0, 0.0, 120.0],
            [0.0, 0.0, 1.0],
            400.0,
            Some(3),
        ),
        // 6: Out of range -> culled
        make_local_light(
            NativeLocalLightKind::Spot,
            [2000.0, 0.0, 120.0],
            [0.0, 0.0, -1.0],
            200.0,
            Some(4),
        ),
    ];

    let selected = select_local_shadow_lights(&lights, Vec3::new(0.0, 64.0, 150.0), &casters);
    // Omni lights claim 6-face cube casters (max 2); Spot/Barn/Rect keep the 4 directional tiles.
    let omni: Vec<i32> = selected.omni.iter().map(|s| s.light_index).collect();
    let directional: Vec<i32> = selected.directional.iter().map(|s| s.light_index).collect();
    assert_eq!((omni, directional), (vec![3, 0], vec![1, 4, 2]));
}

#[test]
fn non_dynamic_shadow_lights_never_claim_local_atlas_slots() {
    let down = [0.0, 0.0, -1.0];
    let mut baked_only = make_local_light(
        NativeLocalLightKind::Omni,
        [0.0, 0.0, 64.0],
        down,
        512.0,
        Some(1),
    );
    baked_only.dynamic_shadows = false;
    let mut small = make_local_light(
        NativeLocalLightKind::Omni,
        [256.0, 0.0, 64.0],
        down,
        512.0,
        None,
    );
    small.shadow_map_size = Some(1024);
    let mut large = make_local_light(
        NativeLocalLightKind::Omni,
        [-256.0, 0.0, 64.0],
        down,
        512.0,
        None,
    );
    large.shadow_map_size = Some(2048);
    let lights = [baked_only, small, large];
    let eye = crate::camera::source_to_world([0.0, 0.0, 64.0]);
    let slots = super::local_shadows::select_local_shadow_lights(&lights, eye, &[]);
    // Equidistant casters rank by authored shadowmapsize; the baked-only light is skipped.
    let picked: Vec<i32> = slots.omni.iter().map(|slot| slot.light_index).collect();
    assert_eq!(picked, [2, 1]);
}
