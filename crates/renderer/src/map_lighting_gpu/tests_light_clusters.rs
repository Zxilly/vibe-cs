//! Froxel-clustered baked local lights: >16 active lights must all reach the shader.

use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;

use super::{
    CLUSTER_MAX_LIGHTS, CLUSTER_X, CLUSTER_Y, CLUSTER_Z, GpuMapLighting, LightClusterGrid,
    MapFullPipelines, tests::synthetic_lighting,
};
use crate::gpu::GpuContext;

const GRID_W: usize = 6;
const GRID_H: usize = 4;
const LIGHT_COUNT: usize = GRID_W * GRID_H;
const LIGHT_RANGE: f32 = 30.0;
const EYE: Vec3 = Vec3::new(0.0, 0.0, 600.0);

fn light_world(i: usize) -> Vec3 {
    let x = -250.0 + 100.0 * (i % GRID_W) as f32;
    let y = -120.0 + 80.0 * (i / GRID_W) as f32;
    Vec3::new(x, y, 0.0)
}

fn view_proj() -> Mat4 {
    let proj = crate::camera::perspective_rh(65.0_f32.to_radians(), 16.0 / 9.0, 2.0, 10_000.0);
    proj * crate::camera::look_at_rh(EYE, Vec3::ZERO, Vec3::Y)
}

/// Extracts `start..=end-of-block` from the production shader so the test runs the real lookup.
fn shader_slice<'a>(src: &'a str, start: &str, end: &str) -> &'a str {
    let i = src
        .find(start)
        .unwrap_or_else(|| panic!("missing `{start}`"));
    let j = src[i..]
        .find(end)
        .unwrap_or_else(|| panic!("missing `{end}`"))
        + i
        + end.len();
    &src[i..j]
}

fn probe_shader(src: &str) -> String {
    let light = shader_slice(src, "struct GpuLocalLight {", "};");
    let uniforms = shader_slice(src, "struct LightingUniforms {", "};");
    let lookup = shader_slice(
        src,
        "@group(2) @binding(15) var<uniform> light_clusters",
        "return (cell[k >> 2u] >> ((k & 3u) * 8u)) & 0xFFu;\n}",
    );
    let shading = shader_slice(
        src,
        "struct LocalLightsOut {",
        "return LocalLightsOut(diffuse, specular, transmitted);\n}",
    );
    let shadow = crate::shadows_gpu::SHADOW_SAMPLE_WGSL;
    let ggx = shader_slice(shadow, "fn csgo_sun_ggx(", "\n}");
    let fresnel = shader_slice(shadow, "fn csgo_sun_fresnel(", "\n}");
    format!(
        "{light}\n{uniforms}\n@group(2) @binding(0) var<uniform> lighting: LightingUniforms;\n\
         @group(2) @binding(6) var<storage, read> local_lights: array<GpuLocalLight>;\n\
         {lookup}\n{ggx}\n{fresnel}\n{shading}\n{}",
        r"
// Unshadowed omnidirectional lights, no cookie or barn projection.
struct ProbeFrame { sky_color: vec4<f32>, };
const frame = ProbeFrame(vec4<f32>(0.0));
fn sample_local_shadow_atlas(i: i32, p: vec3<f32>, n: vec3<f32>) -> f32 { return 1.0; }
fn project_cookie(layer: i32, ndc: vec2<f32>) -> vec3<f32> { return vec3<f32>(1.0); }
fn soft_edge(p: vec2<f32>, core: vec2<f32>, roundness: f32) -> f32 { return 1.0; }

@group(0) @binding(0) var<storage, read> probes: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read_write> out_words: array<u32>;

@compute @workgroup_size(1)
fn cs_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let p = probes[gid.x].xyz;
    // Same iteration as `eval_baked_local_lights` / `eval_actor_local_lights`.
    let count = min(u32(lighting.ibl_flags.w + 0.5), MAX_ACTIVE_LOCAL_LIGHTS);
    let cluster = local_light_cluster(p);
    let iter_count = select(count, min(count, LIGHT_CLUSTER_MAX), cluster >= 0);
    var mask = 0u;
    var visited = 0u;
    for (var k: u32 = 0u; k < iter_count; k = k + 1u) {
        let i = local_light_slot(cluster, k);
        if (i >= count) { break; }
        let lt = local_lights[i];
        if (lt.weight_pad.x <= 0.0) { continue; }
        visited = visited + 1u;
        if (distance(p, lt.pos_range.xyz) < lt.pos_range.w) {
            mask = mask | (1u << u32(lt.weight_pad.z + 0.5));
        }
    }
    let n = vec3<f32>(0., 0., 1.);
    let v = vec3<f32>(-0.8, 0., 0.6);
    let lit = eval_baked_local_lights(p, n, n, 0., v, 0.25, vec3<f32>(0.04),
        vec4<f32>(0.), false, n, (gid.x & 1u) == 0u);
    out_words[gid.x * 4u] = mask;
    out_words[gid.x * 4u + 1u] = visited;
    out_words[gid.x * 4u + 2u] = bitcast<u32>(cluster);
    out_words[gid.x * 4u + 3u] = bitcast<u32>(lit.specular.x / lit.diffuse.x);
}
"
    )
}

#[test]
fn light_cluster_grid_bins_spheres_into_overlapping_cells_only() {
    let vp = view_proj();
    let mut grid = LightClusterGrid::default();
    grid.build(
        vp,
        (0..LIGHT_COUNT).map(|i| (i, light_world(i), LIGHT_RANGE)),
    );
    let mut seen = [false; LIGHT_COUNT];
    let mut max_per_cell = 0;
    for z in 0..CLUSTER_Z {
        for y in 0..CLUSTER_Y {
            for x in 0..CLUSTER_X {
                let cell = grid.cell_lights(x, y, z);
                max_per_cell = max_per_cell.max(cell.len());
                for slot in cell {
                    seen[slot as usize] = true;
                }
            }
        }
    }
    assert!(
        seen.iter().all(|s| *s),
        "every light (incl. slots >= 16) is binned: {seen:?}"
    );
    assert!(max_per_cell <= CLUSTER_MAX_LIGHTS);
    // Well separated spheres: no cell needs more than a handful of lights.
    assert!(
        max_per_cell < LIGHT_COUNT / 2,
        "culling must reduce per-cell lists ({max_per_cell})"
    );
}

#[test]
fn clustered_local_lights_shade_beyond_sixteen_on_vulkan() {
    let gpu = GpuContext::new(None).expect("gpu context");
    let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
    let mut pipelines = MapFullPipelines::new(&gpu, &shadow_bgl);
    pipelines.ensure_variant(&gpu, 1);

    let mut lighting = synthetic_lighting();
    let template = lighting.baked_local_lights[1].clone();
    lighting.baked_local_lights = (0..LIGHT_COUNT)
        .map(|i| {
            let w = light_world(i) + Vec3::new(4.0, 0.0, 3.0);
            let mut lt = template.clone();
            // Source (Z-up) -> world (Y-up): world = (sx, sz, -sy).
            lt.position = [w.x, -w.z, w.y];
            lt.range = LIGHT_RANGE;
            lt.min_roughness = 0.5;
            lt.baked_shadow_index = None;
            lt
        })
        .collect();
    let mut gpu_lighting =
        GpuMapLighting::upload_parts(&gpu, &pipelines, &lighting, None, None, None);
    let vp = view_proj();
    assert_eq!(
        gpu_lighting.update_local_lights(&gpu.queue, EYE, vp),
        LIGHT_COUNT
    );

    let device = &gpu.device;
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("light-cluster-probe"),
        source: wgpu::ShaderSource::Wgsl(
            probe_shader(include_str!("../shaders/map_full.wgsl")).into(),
        ),
    });
    let buffer_entry = |binding: u32, ty: wgpu::BufferBindingType| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let io_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("probe-io-bgl"),
        entries: &[
            buffer_entry(0, wgpu::BufferBindingType::Storage { read_only: true }),
            buffer_entry(1, wgpu::BufferBindingType::Storage { read_only: false }),
        ],
    });
    let light_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("probe-light-bgl"),
        entries: &[
            buffer_entry(0, wgpu::BufferBindingType::Uniform),
            buffer_entry(6, wgpu::BufferBindingType::Storage { read_only: true }),
            buffer_entry(15, wgpu::BufferBindingType::Uniform),
        ],
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("probe-layout"),
        bind_group_layouts: &[Some(&io_bgl), None, Some(&light_bgl)],
        immediate_size: 0,
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("probe-pipeline"),
        layout: Some(&layout),
        module: &module,
        entry_point: Some("cs_main"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    });

    let probes: Vec<[f32; 4]> = (0..LIGHT_COUNT)
        .map(|i| light_world(i).extend(1.0).to_array())
        .collect();
    let probe_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("probe-points"),
        contents: bytemuck::cast_slice(&probes),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let out_size = (LIGHT_COUNT * 4 * 4) as u64;
    let out_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("probe-out"),
        size: out_size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("probe-readback"),
        size: out_size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let io_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &io_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: probe_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: out_buf.as_entire_binding(),
            },
        ],
    });
    let light_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &light_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: gpu_lighting.uniform_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: gpu_lighting.local_lights_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 15,
                resource: gpu_lighting.light_clusters_buf.as_entire_binding(),
            },
        ],
    });
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &io_bg, &[]);
        pass.set_bind_group(2, &light_bg, &[]);
        pass.dispatch_workgroups(LIGHT_COUNT as u32, 1, 1);
    }
    enc.copy_buffer_to_buffer(&out_buf, 0, &readback, 0, out_size);
    gpu.queue.submit([enc.finish()]);
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, |r| r.expect("map probe readback"));
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    let words: Vec<u32> = bytemuck::cast_slice(
        &readback
            .slice(..)
            .get_mapped_range()
            .expect("mapped probe range"),
    )
    .to_vec();

    for (i, &[mask, visited, cluster, ratio]) in words.as_chunks::<4>().0.iter().enumerate() {
        let cluster = cluster as i32;
        assert!(cluster >= 0, "probe {i} must resolve to a cluster cell");
        assert_eq!(
            mask,
            1 << i,
            "probe {i} is lit by exactly its own light (mask {mask:#x})"
        );
        assert!(
            (visited as usize) < LIGHT_COUNT / 2,
            "probe {i} iterated {visited} lights; cluster culling must skip distant lights"
        );
        // N.H = 1, N.L = N.V = L.H = 0.6. The light raises roughness to
        // 0.5, so D = 16 and k = 0.28125. Dividing cancels attenuation.
        let expected = if i.is_multiple_of(2) {
            (0.04 + 0.96 * 0.4_f32.powi(5)) * 16.0 / (4.0 * 0.7125 * 0.7125)
        } else {
            0.04 * 16.0 / (0.6 * 0.6 * 4.0)
        };
        let measured = f32::from_bits(ratio);
        assert!((measured - expected).abs() < 1e-4, "probe {i}: {measured}");
    }
}
