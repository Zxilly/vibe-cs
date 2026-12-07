use bytemuck::Zeroable;
use glam::{Mat4, Vec3};
use vibe_cs_source_assets::{NativeAmbient, NativeWind};
use wgpu::util::DeviceExt;

use crate::{
    camera::{source_dir_to_world, source_to_world},
    gpu::GpuContext,
};

use super::{MapFullPipelines, RopeUniforms, RopeVertex};

// 鈹€鈹€ Ambient Ropes / Cables & Wind (`GpuAmbientRopes`) 鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€鈹€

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

            let base_vert = verts.len() as u32;
            for step in 0..=subs {
                let frac = step as f32 / subs as f32;
                let pos = start.lerp(end, frac);
                let r_side = (seg.width * 0.5)
                    * (seg.radius_scales[0][0] * (1.0 - frac) + seg.radius_scales[1][0] * frac);
                let r_up = (seg.width * 0.5)
                    * (seg.radius_scales[0][1] * (1.0 - frac) + seg.radius_scales[1][1] * frac);
                let col_r = (seg.node_colors[0][0] * (1.0 - frac) + seg.node_colors[1][0] * frac) * seg.color[0];
                let col_g = (seg.node_colors[0][1] * (1.0 - frac) + seg.node_colors[1][1] * frac) * seg.color[1];
                let col_b = (seg.node_colors[0][2] * (1.0 - frac) + seg.node_colors[1][2] * frac) * seg.color[2];

                for side in [-1.0f32, 1.0f32] {
                    verts.push(RopeVertex {
                        pos: pos.to_array(),
                        span: span.to_array(),
                        curve: [frac, cat_q, offset, scale],
                        cable: [r_side.max(0.1), r_up.max(0.1), sway_amp, phase_seed],
                        color: [col_r, col_g, col_b, side],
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
