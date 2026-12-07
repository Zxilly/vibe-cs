//! Shared viewmodel draw, skeleton sampling, projection, and helper texture utilities.

use glam::{Mat4, Quat, Vec3, Vec4};
use vibe_cs_source_assets::{NativeBoneTransform, NativePoseTrack};

use crate::actor_cosmetics_gpu::{ActorPbrPipelines, GpuCosmeticModel};

use super::{ITEM_AUG, ITEM_SG553};
// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

pub(super) fn draw_model_depth<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    model: &'a GpuCosmeticModel,
    base_slot: u32,
) {
    pass.set_vertex_buffer(0, model.vertex_buffer.slice(..));
    pass.set_index_buffer(model.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
    for draw in &model.draws {
        if draw.alpha_mode == vibe_cs_source_assets::NativeAlphaMode::Blend || draw.additive {
            continue;
        }
        pass.draw_indexed(
            draw.first_index..draw.first_index + draw.index_count,
            0,
            base_slot..base_slot + 1,
        );
    }
}

pub(super) fn draw_model_color<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    pipelines: &'a ActorPbrPipelines,
    model: &'a GpuCosmeticModel,
    base_slot: u32,
    samples: u32,
    left_handed: bool,
    transparent_pass: bool,
) {
    pass.set_vertex_buffer(0, model.vertex_buffer.slice(..));
    pass.set_index_buffer(model.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
    for draw in &model.draws {
        let is_trans =
            draw.additive || draw.alpha_mode == vibe_cs_source_assets::NativeAlphaMode::Blend;
        if is_trans != transparent_pass {
            continue;
        }
        pass.set_pipeline(pipelines.select_pipeline(samples, draw, left_handed));
        pass.set_bind_group(2, &draw.material_bg, &[]);
        pass.draw_indexed(
            draw.first_index..draw.first_index + draw.index_count,
            0,
            base_slot..base_slot + 1,
        );
    }
}

pub(super) fn rifle_sight_shift(item: u16) -> Option<[f32; 3]> {
    match item {
        ITEM_AUG => Some([1.3662, 3.6318, 0.0043]),
        ITEM_SG553 => Some([0.0699, 5.2019, 1.1901]),
        _ => None,
    }
}

pub(super) fn sample_viewmodel_skeleton(
    bind: &[NativeBoneTransform],
    active: Option<&NativePoseTrack>,
    age: f32,
    idle: Option<&NativePoseTrack>,
    idle_age: f32,
) -> Vec<NativeBoneTransform> {
    let base = if let Some(idle_t) = idle
        && !idle_t.frames.is_empty()
    {
        let phase = if idle_t.duration > 1e-4 {
            (idle_age / idle_t.duration).rem_euclid(1.0)
        } else {
            0.0
        };
        sample_track_frame(&idle_t.frames, phase)
    } else {
        bind.to_vec()
    };

    let Some(act) = active else {
        return base;
    };
    if act.frames.is_empty() {
        return base;
    }
    let phase = if act.duration > 1e-4 {
        (age / act.duration).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let sampled = sample_track_frame(&act.frames, phase);
    if !act.additive {
        return sampled;
    }
    base.iter()
        .zip(&sampled)
        .map(|(b, a)| {
            let qb = Quat::from_array(b.rotation).normalize();
            let qa = Quat::from_array(a.rotation).normalize();
            NativeBoneTransform {
                rotation: (qb * qa).normalize().to_array(),
                translation: [
                    b.translation[0] + a.translation[0],
                    b.translation[1] + a.translation[1],
                    b.translation[2] + a.translation[2],
                ],
                scale: b.scale + a.scale,
            }
        })
        .collect()
}

pub(super) fn sample_track_frame(
    frames: &[Vec<NativeBoneTransform>],
    phase: f32,
) -> Vec<NativeBoneTransform> {
    if frames.len() <= 1 {
        return frames.first().cloned().unwrap_or_default();
    }
    let max_f = frames.len() - 1;
    let f = phase.clamp(0.0, 1.0) * max_f as f32;
    let low = (f.floor() as usize).min(max_f);
    let high = (low + 1).min(max_f);
    let frac = (f - low as f32).clamp(0.0, 1.0);
    if low == high {
        return frames[low].clone();
    }
    frames[low]
        .iter()
        .zip(&frames[high])
        .map(|(a, b)| {
            let qa = Quat::from_array(a.rotation).normalize();
            let mut qb = Quat::from_array(b.rotation).normalize();
            if qa.dot(qb) < 0.0 {
                qb = -qb;
            }
            NativeBoneTransform {
                rotation: qa.slerp(qb, frac).to_array(),
                translation: Vec3::from_array(a.translation)
                    .lerp(Vec3::from_array(b.translation), frac)
                    .to_array(),
                scale: a.scale + (b.scale - a.scale) * frac,
            }
        })
        .collect()
}

pub(super) fn find_secondary(track: &NativePoseTrack, rig_id: usize) -> Option<&NativePoseTrack> {
    if track.skeleton_id == rig_id {
        return Some(track);
    }
    for child in &track.secondary {
        if let Some(found) = find_secondary(child, rig_id) {
            return Some(found);
        }
    }
    None
}

pub(super) fn map_model_bones(
    model_names: &[String],
    model_parents: &[Option<usize>],
    model_bind: &[NativeBoneTransform],
    skel_names: &[String],
    skel_world: &[Mat4],
) -> Vec<Mat4> {
    let mut out = vec![Mat4::IDENTITY; model_names.len()];
    for i in 0..model_names.len() {
        if let Some(s_idx) = skel_names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(&model_names[i]))
            && let Some(&sw) = skel_world.get(s_idx)
        {
            out[i] = sw;
        } else {
            let local = motion_to_mat4(model_bind[i]);
            out[i] = model_parents[i]
                .and_then(|p| out.get(p).copied())
                .map_or(local, |pm| pm * local);
        }
    }
    out
}

pub(super) fn compose_skeleton(parents: &[Option<usize>], local: &[NativeBoneTransform]) -> Vec<Mat4> {
    let mut out = vec![Mat4::IDENTITY; local.len()];
    for i in 0..local.len() {
        let m = motion_to_mat4(local[i]);
        out[i] = parents[i].map_or(m, |p| out[p] * m);
    }
    out
}

pub(super) fn motion_to_mat4(m: NativeBoneTransform) -> Mat4 {
    let q = Quat::from_array(m.rotation).normalize();
    let s = if m.scale.is_finite() && m.scale > 0.001 {
        m.scale
    } else {
        1.0
    };
    Mat4::from_scale_rotation_translation(Vec3::splat(s), q, Vec3::from_array(m.translation))
}

pub(super) fn transform_aabb_min_max(mat: Mat4, bmin: Vec3, bmax: Vec3) -> (Vec3, Vec3) {
    let mut out_min = Vec3::splat(f32::INFINITY);
    let mut out_max = Vec3::splat(f32::NEG_INFINITY);
    for xi in 0..2 {
        for yi in 0..2 {
            for zi in 0..2 {
                let c = Vec3::new(
                    if xi == 0 { bmin.x } else { bmax.x },
                    if yi == 0 { bmin.y } else { bmax.y },
                    if zi == 0 { bmin.z } else { bmax.z },
                );
                let tc = mat.transform_point3(c);
                out_min = out_min.min(tc);
                out_max = out_max.max(tc);
            }
        }
    }
    (out_min, out_max)
}

pub(super) fn ortho_rh(left: f32, right: f32, bottom: f32, top: f32, near: f32, far: f32) -> Mat4 {
    let rml = right - left;
    let tmb = top - bottom;
    let fmn = far - near;
    Mat4::from_cols(
        Vec4::new(2.0 / rml, 0.0, 0.0, 0.0),
        Vec4::new(0.0, 2.0 / tmb, 0.0, 0.0),
        Vec4::new(0.0, 0.0, -1.0 / fmn, 0.0),
        Vec4::new(
            -(right + left) / rml,
            -(top + bottom) / tmb,
            -near / fmn,
            1.0,
        ),
    )
}

pub(super) fn smoothstep01(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

pub(super) fn create_1x1_rgba(device: &wgpu::Device, queue: &wgpu::Queue, px: [u8; 4]) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("pov-fallback-1x1"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        tex.as_image_copy(),
        &px,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

pub(super) fn create_copy_texture(
    device: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

