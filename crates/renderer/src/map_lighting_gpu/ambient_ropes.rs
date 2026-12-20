use bytemuck::Zeroable;
use glam::{Mat4, Vec3};
use vibe_cs_source_assets::{NativeAmbient, NativeCableMaterial, NativeWind};
use wgpu::util::DeviceExt;

use crate::{camera::source_to_world, gpu::GpuContext};

use super::{
    MapFullPipelines, RopeUniforms, RopeVertex, ambient_particle_vpcf::ambient_srgb_to_linear,
};

// 鈹€鈹€ Ambient Ropes / Cables & Wind (`GpuAmbientRopes`) 鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€

fn pack_rope_vertex_color(albedo: Vec3, material: NativeCableMaterial, side: f32) -> [f32; 4] {
    // The existing Float32x4 attribute carries exact 24-bit integers. The
    // vertex shader unpacks each word before interpolation.
    let unorm = |value: f32, max: u32| (value.clamp(0.0, 1.0) * max as f32).round() as u32;
    let pair = |color, surface| ((unorm(surface, 4095) << 12) | unorm(color, 4095)) as f32;
    let [nx, ny] = material.normal_octahedral;
    let normal_ao =
        unorm(nx, 255) | (unorm(ny, 255) << 8) | (unorm(material.ambient_occlusion, 255) << 16);
    [
        pair(albedo.x, material.roughness),
        pair(albedo.y, material.reflectance),
        pair(albedo.z, material.metalness),
        side * (normal_ao + 1) as f32,
    ]
}

/// Evaluates CS2 `env_wind` base speed + alternating gusts at replay time `seconds`.
#[must_use]
pub fn sample_map_wind(wind: Option<&NativeWind>, seconds: f32) -> f32 {
    let Some(w) = wind else { return 0.0 };
    let [short, long] = w.gust_interval;
    let dur = w.gust_duration;
    let period = (short + long + 2.0 * dur).max(0.01);
    let phase = seconds - (seconds / period).floor() * period;
    let gust_t = if phase < short + dur {
        phase - short
    } else {
        phase - short - dur - long
    };
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let base = lerp(w.min_speed, w.max_speed, 0.5 + 0.5 * (seconds * 0.49).sin());
    if dur <= 0.0 || gust_t <= 0.0 || gust_t >= dur {
        return base;
    }
    let peak = lerp(
        w.gust_speed[0],
        w.gust_speed[1],
        0.5 + 0.5 * ((seconds / period).floor() * 2.39996).sin(),
    );
    let env = (std::f32::consts::PI * gust_t / dur).sin().powi(2);
    lerp(base, peak, env)
}

/// GPU cable ribbon mesh and draw uniforms built from [`NativeAmbient`].
pub struct GpuAmbientRopes {
    pub vertex_buf: wgpu::Buffer,
    pub index_buf: wgpu::Buffer,
    pub index_count: u32,
    pub uniform_buf: wgpu::Buffer,
    pub bind_group: wgpu::BindGroup,
    pub segment_count: usize,
}

impl std::fmt::Debug for GpuAmbientRopes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuAmbientRopes")
            .field("segment_count", &self.segment_count)
            .field("index_count", &self.index_count)
            .finish_non_exhaustive()
    }
}

impl GpuAmbientRopes {
    pub fn upload(
        gpu: &GpuContext,
        pipelines: &MapFullPipelines,
        ambient: &NativeAmbient,
    ) -> Option<Self> {
        if ambient.ropes.is_empty() {
            return None;
        }
        let mut verts = Vec::new();
        let mut indices = Vec::new();

        for seg in &ambient.ropes {
            let points = &seg.particles;
            let last = points.len() - 1;
            let material = seg.cable_material.unwrap_or_default();
            let tint = Vec3::from_array(ambient_srgb_to_linear(seg.color))
                * Vec3::from_array(material.albedo_tint);
            let [start_color, end_color] = seg
                .node_colors
                .map(|color| Vec3::from_array(ambient_srgb_to_linear(color)) * tint);

            let base_vert = verts.len() as u32;
            for (step, &point) in points.iter().enumerate() {
                let frac = step as f32 / last as f32;
                // cables.vfx evaluates the Catmull-Rom endpoints and duplicates
                // the pins for the missing neighbours of the first/last knot.
                let prev = source_to_world(points[step.saturating_sub(1)]);
                let next = source_to_world(points[(step + 1).min(last)]);
                let r_side = (seg.width * 0.5)
                    * (seg.radius_scales[0][0] * (1.0 - frac) + seg.radius_scales[1][0] * frac);
                let r_up = (seg.width * 0.5)
                    * (seg.radius_scales[0][1] * (1.0 - frac) + seg.radius_scales[1][1] * frac);
                let albedo = start_color.lerp(end_color, frac);

                for side in [-1.0f32, 1.0f32] {
                    verts.push(RopeVertex {
                        pos: source_to_world(point).to_array(),
                        tangent: (next - prev).to_array(),
                        cable: [r_side, r_up],
                        color: pack_rope_vertex_color(albedo, material, side),
                    });
                }
            }
            for step in 0..last as u32 {
                let i0 = base_vert + step * 2;
                let i1 = i0 + 1;
                let i2 = i0 + 2;
                let i3 = i0 + 3;
                indices.extend_from_slice(&[i0, i2, i1, i1, i2, i3]);
            }
        }

        if indices.is_empty() {
            return None;
        }

        let device = &gpu.device;
        let vertex_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ambient-ropes-vb"),
            contents: bytemuck::cast_slice(&verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let index_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ambient-ropes-ib"),
            contents: bytemuck::cast_slice(&indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ambient-ropes-ubo"),
            contents: bytemuck::bytes_of(&RopeUniforms::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ambient-ropes-bg"),
            layout: &pipelines.rope_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            }],
        });

        Some(Self {
            vertex_buf,
            index_buf,
            index_count: indices.len() as u32,
            uniform_buf,
            bind_group,
            segment_count: ambient.ropes.len(),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &self,
        queue: &wgpu::Queue,
        view: Mat4,
        proj: Mat4,
        eye: Vec3,
        vp_w: f32,
        vp_h: f32,
        sun_dir: Vec3,
        sun_color: Vec3,
        ambient_color: Vec3,
        probe_lit: bool,
    ) {
        let u = RopeUniforms {
            view: view.to_cols_array_2d(),
            proj: proj.to_cols_array_2d(),
            eye: [eye.x, eye.y, eye.z, 0.0],
            sun_dir_vp_w: [sun_dir.x, sun_dir.y, sun_dir.z, vp_w.max(1.0)],
            sun_col_vp_h: [sun_color.x, sun_color.y, sun_color.z, vp_h.max(1.0)],
            ambient_col: [
                ambient_color.x,
                ambient_color.y,
                ambient_color.z,
                if probe_lit { 1.0 } else { 0.0 },
            ],
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&u));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rope_vertex_packs_albedo_pbr_normal_and_side_into_the_gpu_attribute() {
        let material = NativeCableMaterial {
            roughness: 3072.0 / 4095.0,
            reflectance: 164.0 / 4095.0,
            metalness: 1024.0 / 4095.0,
            normal_octahedral: [99.0 / 255.0, 128.0 / 255.0],
            ambient_occlusion: 202.0 / 255.0,
            ..NativeCableMaterial::default()
        };
        let albedo = Vec3::new(100.0, 513.0, 2048.0) / 4095.0;
        let mut vertex = RopeVertex::zeroed();
        let color_attribute = RopeVertex::LAYOUT.attributes[3];
        assert_eq!(color_attribute.format, wgpu::VertexFormat::Float32x4);
        assert_eq!(color_attribute.shader_location, 3);
        for side in [-1.0, 1.0] {
            vertex.color = pack_rope_vertex_color(albedo, material, side);
            let bytes = bytemuck::bytes_of(&vertex);
            let actual: &[f32] = bytemuck::cast_slice(&bytes[color_attribute.offset as usize..]);
            assert_eq!(
                actual,
                [
                    0xC00_064 as f32,
                    0x0A4_201 as f32,
                    0x400_800 as f32,
                    side * (0xCA_80_63 + 1) as f32,
                ]
            );
        }
        let zero = NativeCableMaterial {
            normal_octahedral: [0.0; 2],
            ambient_occlusion: 0.0,
            ..material
        };
        assert_eq!(pack_rope_vertex_color(albedo, zero, -1.0)[3], -1.0);
    }
}
