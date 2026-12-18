use glam::{Mat4, Vec3};

use super::{
    CharacterDecalProjector, CollisionTriangle, DecalRenderParams, DepthNormalReconstructor,
    ReconstructNormalsParams, WorldCollisionBvh, WorldDecalSystem, types::SurfaceMaterialKind,
};
use crate::{actor_cosmetics_gpu::ActorPbrPipelines, gpu::GpuContext, pipelines::DEPTH_FORMAT};

#[test]
fn bullet_decals_route_surfaces_to_distinct_profiles() {
    assert_eq!(SurfaceMaterialKind::Concrete.decal_slot(), 0.0);
    assert_eq!(SurfaceMaterialKind::Wood.decal_slot(), 1.0);
    assert_eq!(SurfaceMaterialKind::Metal.decal_slot(), 2.0);
    assert_eq!(SurfaceMaterialKind::Glass.decal_slot(), 6.0);
    assert_eq!(SurfaceMaterialKind::Dirt.decal_slot(), 0.0);
}

#[test]
fn opaque_and_translucent_decals_split_into_separate_draw_ranges() {
    let gpu = GpuContext::new(None).expect("headless GPU");
    let bvh = WorldCollisionBvh::from_triangles(vec![
        CollisionTriangle::new(
            Vec3::new(-100.0, 0.0, -50.0),
            Vec3::new(100.0, 0.0, -50.0),
            Vec3::new(100.0, 100.0, -50.0),
            false,
            SurfaceMaterialKind::Glass,
        ),
        CollisionTriangle::new(
            Vec3::new(-100.0, 0.0, -50.0),
            Vec3::new(100.0, 100.0, -50.0),
            Vec3::new(-100.0, 100.0, -50.0),
            false,
            SurfaceMaterialKind::Glass,
        ),
    ]);
    let mut decals = WorldDecalSystem::new_procedural(&gpu, 1);
    let hit = decals.add_bullet_impact(
        &bvh,
        Vec3::new(0.0, 50.0, 0.0),
        Vec3::new(0.0, 50.0, -50.0),
        None,
        7,
    );
    assert!(hit.is_some());
    decals.prepare(
        &gpu.queue,
        &DecalRenderParams {
            view_proj: Mat4::IDENTITY,
            eye_pos: Vec3::ZERO,
            sun_dir: Vec3::Y,
            sun_color: Vec3::ONE,
            sky_color: Vec3::ONE,
            ground_color: Vec3::ONE,
            clip_plane: [0.0, -1.0, 0.0, 1e9],
            pom_strength: 1.0,
            time_sec: 1.0,
        },
    );
    assert!(!decals.has_opaque_decals());
    assert!(decals.has_translucent_decals());
}

#[test]
fn character_decal_projector_and_normal_reconstructor_compile_and_encode() {
    let gpu = GpuContext::new(None).expect("headless GPU");
    let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
    let actor_pipes = ActorPbrPipelines::new(&gpu, &shadow_bgl);

    // #19 Character Decal Projector + Normal Generator
    let projector = CharacterDecalProjector::new(&gpu.device, &actor_pipes.frame_bgl);
    let make_rgba = |label: &str| {
        gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: 16,
                height: 16,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    };
    let hf = make_rgba("test-hf").create_view(&wgpu::TextureViewDescriptor::default());
    let norm = make_rgba("test-norm").create_view(&wgpu::TextureViewDescriptor::default());

    // #21 Depth-to-Linear-Depth + Reconstruct Normals
    let recon = DepthNormalReconstructor::new(&gpu.device);
    let depth_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test-depth"),
        size: wgpu::Extent3d {
            width: 16,
            height: 16,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let lin_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test-linear-depth"),
        size: wgpu::Extent3d {
            width: 16,
            height: 16,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let n_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test-recon-normals"),
        size: wgpu::Extent3d {
            width: 16,
            height: 16,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rg16Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });

    let params = ReconstructNormalsParams {
        inv_view_proj: Mat4::IDENTITY,
        eye_pos: Vec3::ZERO,
        cam_forward: Vec3::NEG_Z,
        depth_range: [0.0, 1.0],
        proj_zw: ReconstructNormalsParams::proj_zw_from_near_far(4.0, 4000.0),
    };
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    projector.encode_generate_normals(&gpu.device, &mut enc, &hf, &norm);
    let depth_v = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let lin_v = lin_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let n_v = n_tex.create_view(&wgpu::TextureViewDescriptor::default());
    recon.encode_linear_depth(&gpu.device, &gpu.queue, &mut enc, &params, &depth_v, &lin_v);
    recon.encode_normals(
        &gpu.device,
        &gpu.queue,
        &mut enc,
        &params,
        &depth_v,
        &n_v,
        false,
    );
    recon.encode_normals(
        &gpu.device,
        &gpu.queue,
        &mut enc,
        &params,
        &depth_v,
        &n_v,
        true,
    );
    gpu.queue.submit(Some(enc.finish()));
}
