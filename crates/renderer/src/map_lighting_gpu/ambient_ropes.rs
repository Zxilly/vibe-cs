use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use vibe_cs_source_assets::{NativeAmbient, NativeCableMaterial, NativeFogLayer, NativeWind};
use wgpu::util::DeviceExt;

use crate::{
    camera::{source_dir_to_world, source_to_world},
    gpu::GpuContext,
};

use super::{
    MapFullPipelines, RopeUniforms, RopeVertex, ambient_particle_vpcf::ambient_srgb_to_linear,
};

// 鈹€鈹€ Ambient Ropes / Cables & Wind (`GpuAmbientRopes`) 鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct RopeFogUniforms {
    distance: [f32; 4],
    height: [f32; 4],
    color: [f32; 4],
}

impl RopeFogUniforms {
    /// `world_scale`/`origin_y` match `LightingUniforms::grad_fog_{height,color}.w`
    /// so `fs_rope` evaluates the same distance/altitude as `eval_map_fog`.
    fn new(fog: Option<NativeFogLayer>, world_scale: f32, origin_y: f32) -> Self {
        let Some(fog) = fog.filter(|fog| fog.enabled && fog.max_opacity > 0.0) else {
            return Self::zeroed();
        };
        let span = (fog.end - fog.start).max(1e-3);
        let height = fog.height.map_or([0.0; 4], |[start, end, exponent]| {
            let span = end - start;
            // Same degenerate-band guard as `local_lights.rs::pack_height`.
            if span.abs() < 1e-5 || exponent <= 0.0 {
                return [0.0; 4];
            }
            [end / span, -1.0 / span, exponent, world_scale]
        });
        Self {
            distance: [-fog.start / span, 1.0 / span, fog.max_opacity, fog.exponent],
            height: [height[0], height[1], height[2], world_scale],
            color: [fog.color[0], fog.color[1], fog.color[2], origin_y],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct RopeDrawUniforms {
    frame: RopeUniforms,
    fog: RopeFogUniforms,
}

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

/// Fits an analytic catenary `(q, offset, scale)` to a rope span in Y-up world coordinates.
#[must_use]
pub fn rope_catenary(horizontal: f32, rise: f32, slack: f32) -> (f32, f32, f32) {
    if horizontal < 0.01 || slack <= 0.0 {
        return (0.0, 0.0, 0.0);
    }
    let chord = horizontal.hypot(rise);
    let arc = chord + horizontal * slack.min(3.0) * 0.014;
    let ratio = ((arc - rise) * (arc + rise)).max(0.0).sqrt() / horizontal;
    let mut lo = 0.0f32;
    let mut hi = 8.0f32;
    for _ in 0..24 {
        let q = f32::midpoint(lo, hi);
        if q.abs() < 1e-6 || q.sinh() / q < ratio {
            lo = q;
        } else {
            hi = q;
        }
    }
    let q = f32::midpoint(lo, hi);
    let offset = (rise / arc.max(1e-5)).clamp(-0.999_99, 0.999_99).atanh();
    let scale = if q > 1e-6 { horizontal / (2.0 * q) } else { 0.0 };
    (q, offset, scale)
}

/// GPU catenary rope/cable ribbon mesh and wind uniforms built from [`NativeAmbient`].
pub struct GpuAmbientRopes {
    pub vertex_buf: wgpu::Buffer,
    pub index_buf: wgpu::Buffer,
    pub index_count: u32,
    pub uniform_buf: wgpu::Buffer,
    pub bind_group: wgpu::BindGroup,
    pub wind: Option<NativeWind>,
    pub wind_dir_world: Vec3,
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
        world_scale: f32,
        origin_y: f32,
    ) -> Option<Self> {
        if ambient.ropes.is_empty() {
            return None;
        }
        let mut verts = Vec::new();
        let mut indices = Vec::new();

        for (seg_idx, seg) in ambient.ropes.iter().enumerate() {
            let start = source_to_world(seg.start);
            let end = source_to_world(seg.end);
            let span = end - start;
            let len = span.length();
            if len < 0.001 {
                continue;
            }
            let horiz = span.x.hypot(span.z);
            let (cat_q, offset, scale) = rope_catenary(horiz, span.y, seg.slack);
            let subs = usize::from(seg.subdivisions).clamp(1, 64);
            let sway_amp = (len * 0.018).min(8.0);
            let phase_seed = (seg_idx as f32) * 2.399_963_f32;
            let material = seg.cable_material.unwrap_or_default();
            let tint = Vec3::from_array(ambient_srgb_to_linear(seg.color))
                * Vec3::from_array(material.albedo_tint);
            let [start_color, end_color] = seg.node_colors.map(|color| {
                Vec3::from_array(ambient_srgb_to_linear(color)) * tint
            });

            let base_vert = verts.len() as u32;
            for step in 0..=subs {
                let frac = step as f32 / subs as f32;
                let pos = start.lerp(end, frac);
                let r_side = (seg.width * 0.5)
                    * (seg.radius_scales[0][0] * (1.0 - frac) + seg.radius_scales[1][0] * frac);
                let r_up = (seg.width * 0.5)
                    * (seg.radius_scales[0][1] * (1.0 - frac) + seg.radius_scales[1][1] * frac);
                let albedo = start_color.lerp(end_color, frac);

                for side in [-1.0f32, 1.0f32] {
                    verts.push(RopeVertex {
                        pos: pos.to_array(),
                        span: span.to_array(),
                        curve: [frac, cat_q, offset, scale],
                        cable: [r_side.max(0.1), r_up.max(0.1), sway_amp, phase_seed],
                        color: pack_rope_vertex_color(albedo, material, side),
                    });
                }
            }
            for step in 0..subs as u32 {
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
            contents: bytemuck::bytes_of(&RopeDrawUniforms {
                frame: RopeUniforms::zeroed(),
                fog: RopeFogUniforms::new(ambient.gradient_fog, world_scale, origin_y),
            }),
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

        let wind_dir_world = ambient
            .wind
            .map_or(Vec3::X, |w| source_dir_to_world(w.direction));

        Some(Self {
            vertex_buf,
            index_buf,
            index_count: indices.len() as u32,
            uniform_buf,
            bind_group,
            wind: ambient.wind,
            wind_dir_world,
            segment_count: ambient.ropes.len(),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &self,
        queue: &wgpu::Queue,
        view_proj: Mat4,
        view: Mat4,
        proj: Mat4,
        eye: Vec3,
        time_sec: f32,
        vp_w: f32,
        vp_h: f32,
        sun_dir: Vec3,
        sun_color: Vec3,
        ambient_color: Vec3,
    ) {
        let speed = sample_map_wind(self.wind.as_ref(), time_sec);
        let u = RopeUniforms {
            view_proj: view_proj.to_cols_array_2d(),
            view: view.to_cols_array_2d(),
            proj: proj.to_cols_array_2d(),
            eye_time: [eye.x, eye.y, eye.z, time_sec],
            wind_dir_spd: [self.wind_dir_world.x, self.wind_dir_world.y, self.wind_dir_world.z, speed],
            sun_dir_vp_w: [sun_dir.x, sun_dir.y, sun_dir.z, vp_w.max(1.0)],
            sun_col_vp_h: [sun_color.x, sun_color.y, sun_color.z, vp_h.max(1.0)],
            ambient_col: [ambient_color.x, ambient_color.y, ambient_color.z, 0.0],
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
        let color_attribute = RopeVertex::LAYOUT.attributes[4];
        assert_eq!(color_attribute.format, wgpu::VertexFormat::Float32x4);
        assert_eq!(color_attribute.shader_location, 4);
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

    #[test]
    fn rope_fog_is_packed_after_the_per_frame_uniforms() {
        let fog = NativeFogLayer {
            enabled: true,
            start: 64.0,
            end: 192.0,
            max_opacity: 0.75,
            color: [0.25, 0.5, 1.0],
            height: Some([32.0, 96.0, 2.0]),
            exponent: 1.25,
            lod: 0.0,
        };
        let uniform = RopeDrawUniforms {
            frame: RopeUniforms::zeroed(),
            fog: RopeFogUniforms::new(Some(fog), 2.0, 16.0),
        };
        let words: &[f32] = bytemuck::cast_slice(&bytemuck::bytes_of(&uniform)[272..]);
        assert_eq!(
            words,
            [
                -0.5, 1.0 / 128.0, 0.75, 1.25, 1.5, -1.0 / 64.0, 2.0, 2.0, 0.25, 0.5, 1.0, 16.0,
            ]
        );
    }
}
