//! Shared `@group` layout for map lighting (`LightingUniforms`, local IBL, BRDF LUT, baked local
//! lights + cookies, fog cube and 6-direction actor probes). Used by `map_full.wgsl` (group 2) and
//! `actor_pbr.wgsl` (group 1) so both bind the same `GpuMapLighting::lighting_bg`.

use vibe_cs_source_assets::{NativeAtmosphere, NativeExposure, NativeLighting, NativeTonemap};

use super::{GpuMapLighting, MapFullPipelines};
use crate::gpu::GpuContext;

/// Creates the map lighting bind-group layout (bindings 0-14).
pub fn create_map_lighting_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let ubo = |binding: u32, vis: wgpu::ShaderStages| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let storage_ro = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let tex2d =
        |binding: u32, vis: wgpu::ShaderStages, filterable: bool| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: vis,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
    let tex3d = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D3,
            multisampled: false,
        },
        count: None,
    };
    let tex_cube = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::Cube,
            multisampled: false,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("map-full-lighting-bgl"),
        entries: &[
            ubo(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
            tex2d(1, wgpu::ShaderStages::FRAGMENT, true), // ibl_atlas (Rgb9e5Ufloat)
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Uint,
                    view_dimension: wgpu::TextureViewDimension::D3,
                    multisampled: false,
                },
                count: None,
            }, // ibl_grid (Rg32Uint 3D)
            storage_ro(3),                                // ibl_probe_indices
            storage_ro(4),                                // ibl_probes
            tex2d(5, wgpu::ShaderStages::FRAGMENT, true), // brdf_lut (Rg16Float)
            storage_ro(6),                                // local_lights
            wgpu::BindGroupLayoutEntry {
                binding: 7,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            }, // light_cookies (2D array)
            tex_cube(8),                                  // fog_cube
            // 6-direction actor light probes (pixel/foliage probes + no-lightmap props)
            ubo(9, wgpu::ShaderStages::FRAGMENT), // probe_params
            storage_ro(10),                       // probe_boxes
            tex3d(11),                            // probe_cube
            tex3d(12),                            // probe_sun
            tex3d(13),                            // probe_grid
            wgpu::BindGroupLayoutEntry {
                binding: 14,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            }, // probe_sampler
            ubo(15, wgpu::ShaderStages::FRAGMENT), // light_clusters (froxel grid)
        ],
    })
}

/// Neutral lighting (no fog, no local lights, no IBL, placeholder probes) bound as the actor
/// `@group(1)` when no map is loaded.
pub fn fallback_native_lighting() -> NativeLighting {
    NativeLighting {
        sun_direction: [0.0, 0.0, 1.0],
        sun_color: [0.0; 3],
        sun_shadow: None,
        sky_color: [0.0; 3],
        ground_color: [0.0; 3],
        exposure: 1.0,
        exposure_params: NativeExposure {
            enabled: false,
            min: 1.0,
            max: 1.0,
            speed_up: 3.0,
            speed_down: 1.5,
            bias_scale: 1.0,
            compensation: 1.0,
            metering: None,
        },
        tonemap: NativeTonemap {
            shoulder: 1.0,
            linear_strength: 0.30,
            linear_angle: 0.22 / 0.30,
            toe_strength: 0.06,
            toe_num: 0.0,
            toe_den: 1.0,
            scale: 2.8,
            white: 11.2,
            gain: 1.0,
        },
        bloom: None,
        color_correction: None,
        local_ibl: None,
        environment_brdf: None,
        baked_local_lights: Vec::new(),
        fog: NativeAtmosphere::default(),
        wet_weather: None,
        lightmap: None,
        has_light_probes: false,
        actor_probes: None,
        post_volumes: Vec::new(),
    }
}

/// Uploads [`fallback_native_lighting`] so actor pipelines always have a valid lighting group.
pub fn upload_fallback_actor_lighting(
    gpu: &GpuContext,
    pipelines: &MapFullPipelines,
) -> GpuMapLighting {
    GpuMapLighting::upload_parts(
        gpu,
        pipelines,
        &fallback_native_lighting(),
        None,
        None,
        None,
    )
}
