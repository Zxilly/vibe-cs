use glam::Vec3;
use vibe_cs_source_assets::{
    NativeSpriteFrame, NativeSpriteSequence, NativeSpriteSheet, NativeTexture,
};

use super::pipeline::FxSpriteVertex;
use crate::{decals_gpu::upload_native_texture_2d, gpu::GpuContext};

/// GPU handle for one uploaded CS2 sprite sheet + its compiled animation sequences & frame UV rects.
pub struct GpuSpriteSheet {
    pub view: wgpu::TextureView,
    pub bind_group: wgpu::BindGroup,
    pub frames: Vec<[f32; 4]>,
    pub sequences: Vec<NativeSpriteSequence>,
    pub has_native_texture: bool,
}

impl std::fmt::Debug for GpuSpriteSheet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuSpriteSheet")
            .field("frames", &self.frames.len())
            .field("sequences", &self.sequences.len())
            .field("has_native_texture", &self.has_native_texture)
            .finish_non_exhaustive()
    }
}

impl GpuSpriteSheet {
    /// Uploads a [`NativeSpriteSheet`] as sRGB (preserving full per-sequence metadata and cropped/uncropped rects).
    pub fn from_native(
        gpu: &GpuContext,
        sheet_bgl: &wgpu::BindGroupLayout,
        sheet: &NativeSpriteSheet,
        label: &str,
    ) -> Self {
        Self::from_native_with_srgb(gpu, sheet_bgl, sheet, true, label)
    }

    /// Uploads a [`NativeSpriteSheet`] with explicit sRGB/linear sampling (e.g. `srgb = false` for HDR BC6H sheets).
    pub fn from_native_with_srgb(
        gpu: &GpuContext,
        sheet_bgl: &wgpu::BindGroupLayout,
        sheet: &NativeSpriteSheet,
        srgb: bool,
        label: &str,
    ) -> Self {
        let uploaded = upload_native_texture_2d(
            &gpu.device,
            &gpu.queue,
            &sheet.texture,
            srgb,
            gpu.has_bc_compression,
        );
        let has_native_texture = uploaded.is_some();
        if !has_native_texture {
            tracing::warn!(
                label,
                encoding = ?sheet.texture.encoding,
                mips = sheet.texture.mips.len(),
                "failed to upload CS2 sprite sheet texture; falling back to procedural radial dot"
            );
        }
        let view =
            uploaded.unwrap_or_else(|| make_soft_radial_texture(&gpu.device, &gpu.queue, 32));
        let frames: Vec<[f32; 4]> = sheet
            .sequences
            .iter()
            .flat_map(|seq| seq.frames.iter().map(|f: &NativeSpriteFrame| f.cropped))
            .collect();
        let frames = if frames.is_empty() {
            vec![[0.0, 0.0, 1.0, 1.0]]
        } else {
            frames
        };
        let sequences = if sheet.sequences.is_empty() {
            vec![default_sprite_sequence()]
        } else {
            sheet.sequences.clone()
        };
        let bind_group = create_sheet_bind_group(&gpu.device, sheet_bgl, &view, label);
        Self {
            view,
            bind_group,
            frames,
            sequences,
            has_native_texture,
        }
    }

    /// Uploads a single-frame [`NativeTexture`] as sRGB (e.g. `he_flare`, `he_lens`, `c4_led`).
    pub fn from_texture(
        gpu: &GpuContext,
        sheet_bgl: &wgpu::BindGroupLayout,
        tex: &NativeTexture,
        label: &str,
    ) -> Self {
        Self::from_texture_with_srgb(gpu, sheet_bgl, tex, true, label)
    }

    /// Uploads a single-frame [`NativeTexture`] with explicit sRGB/linear sampling (linear for CS2 `spark.vtex_c` tracers).
    pub fn from_texture_with_srgb(
        gpu: &GpuContext,
        sheet_bgl: &wgpu::BindGroupLayout,
        tex: &NativeTexture,
        srgb: bool,
        label: &str,
    ) -> Self {
        let uploaded =
            upload_native_texture_2d(&gpu.device, &gpu.queue, tex, srgb, gpu.has_bc_compression);
        let has_native_texture = uploaded.is_some();
        let view =
            uploaded.unwrap_or_else(|| make_soft_radial_texture(&gpu.device, &gpu.queue, 32));
        let bind_group = create_sheet_bind_group(&gpu.device, sheet_bgl, &view, label);
        Self {
            view,
            bind_group,
            frames: vec![[0.0, 0.0, 1.0, 1.0]],
            sequences: vec![default_sprite_sequence()],
            has_native_texture,
        }
    }

    /// Creates a procedural radial fallback sprite sheet (used in headless tests).
    pub fn procedural(gpu: &GpuContext, sheet_bgl: &wgpu::BindGroupLayout, label: &str) -> Self {
        let view = make_soft_radial_texture(&gpu.device, &gpu.queue, 32);
        let bind_group = create_sheet_bind_group(&gpu.device, sheet_bgl, &view, label);
        Self {
            view,
            bind_group,
            frames: vec![[0.0, 0.0, 1.0, 1.0]],
            sequences: vec![default_sprite_sequence()],
            has_native_texture: false,
        }
    }

    /// Samples the normalized UV rect `[u0, v0, u1, v1]` at normalized playback progress `t in [0, 1]`
    /// inside a single deterministically selected sequence (preventing multi-sequence sheet strobing).
    #[must_use]
    pub fn uv_at_seq(&self, seq_seed: u32, t: f32) -> [f32; 4] {
        if self.sequences.is_empty() {
            return self.uv_at(t);
        }
        let seq = &self.sequences[seq_seed as usize % self.sequences.len()];
        if seq.frames.is_empty() {
            return self.uv_at(t);
        }
        sample_sequence_frame(seq, t).cropped
    }

    /// Samples the normalized UV rect `[u0, v0, u1, v1]` at normalized playback progress `t in [0, 1]`.
    #[must_use]
    pub fn uv_at(&self, t: f32) -> [f32; 4] {
        let len = self.frames.len();
        if len <= 1 {
            return self.frames.first().copied().unwrap_or([0.0, 0.0, 1.0, 1.0]);
        }
        let idx = ((t.clamp(0.0, 0.9999) * len as f32) as usize).min(len - 1);
        self.frames[idx]
    }

    /// Returns sequences matching `id <= max_id` (or all sequences if `max_id` is `None`).
    #[must_use]
    pub fn filtered_sequences(&self, max_id: Option<u32>) -> Vec<NativeSpriteSequence> {
        let mut out: Vec<NativeSpriteSequence> = self
            .sequences
            .iter()
            .filter(|seq| !seq.frames.is_empty() && max_id.is_none_or(|m| seq.id <= m))
            .cloned()
            .collect();
        if out.is_empty() && !self.sequences.is_empty() {
            out.push(self.sequences[0].clone());
        }
        if out.is_empty() {
            out.push(default_sprite_sequence());
        }
        out
    }
}

/// Samples a timed frame inside a [`NativeSpriteSequence`] using weighted frame durations
/// (matching `968dc392:fireSheetAnimation.ts:fireFrameAt`).
#[must_use]
pub fn sample_sequence_frame(seq: &NativeSpriteSequence, progress: f32) -> NativeSpriteFrame {
    let total = if seq.total_time > 0.0 {
        seq.total_time
    } else {
        seq.frames.iter().map(|f| f.duration.max(0.0)).sum::<f32>()
    };
    let mut time = progress.clamp(0.0, 1.0) * total;
    for frame in &seq.frames {
        if time < frame.duration {
            return frame.clone();
        }
        time -= frame.duration;
    }
    seq.frames.last().cloned().unwrap_or(NativeSpriteFrame {
        duration: 1.0,
        cropped: [0.0, 0.0, 1.0, 1.0],
        uncropped: [0.0, 0.0, 1.0, 1.0],
    })
}

fn default_sprite_sequence() -> NativeSpriteSequence {
    NativeSpriteSequence {
        id: 0,
        clamp: false,
        total_time: 1.0,
        frames: vec![NativeSpriteFrame {
            duration: 1.0,
            cropped: [0.0, 0.0, 1.0, 1.0],
            uncropped: [0.0, 0.0, 1.0, 1.0],
        }],
    }
}

pub(crate) fn create_sheet_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    label: &str,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(view),
        }],
    })
}

pub(crate) fn make_soft_radial_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    edge: u32,
) -> wgpu::TextureView {
    let mut data = Vec::with_capacity((edge * edge * 4) as usize);
    let half = edge as f32 * 0.5;
    for y in 0..edge {
        for x in 0..edge {
            let dx = (x as f32 + 0.5 - half) / half;
            let dy = (y as f32 + 0.5 - half) / half;
            let r2 = dx * dx + dy * dy;
            let a = ((-r2 * 3.0).exp() * (1.0 - r2.sqrt()).clamp(0.0, 1.0) * 255.0).round() as u8;
            data.extend_from_slice(&[255, 255, 255, a]);
        }
    }
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("fx-soft-radial"),
        size: wgpu::Extent3d {
            width: edge,
            height: edge,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        tex.as_image_copy(),
        &data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(edge * 4),
            rows_per_image: Some(edge),
        },
        wgpu::Extent3d {
            width: edge,
            height: edge,
            depth_or_array_layers: 1,
        },
    );
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

/// Appends one camera-facing rotated billboard quad to a vertex/index buffer pair.
#[allow(clippy::too_many_arguments)]
pub fn append_billboard_quad(
    verts: &mut Vec<FxSpriteVertex>,
    indices: &mut Vec<u32>,
    center: Vec3,
    cam_right: Vec3,
    cam_up: Vec3,
    half_w: f32,
    half_h: f32,
    roll_rad: f32,
    uv_rect: [f32; 4],
    color: [f32; 4],
    params: [f32; 4],
) {
    let (s, c) = roll_rad.sin_cos();
    let r = (cam_right * c + cam_up * s) * half_w;
    let u = (-cam_right * s + cam_up * c) * half_h;

    let base = verts.len() as u32;
    let [u0, v0, u1, v1] = uv_rect;
    let corners = [
        (center - r - u, [u0, v1]),
        (center + r - u, [u1, v1]),
        (center + r + u, [u1, v0]),
        (center - r + u, [u0, v0]),
    ];
    for (p, uv) in corners {
        verts.push(FxSpriteVertex {
            pos: p.to_array(),
            uv,
            color,
            params,
        });
    }
    indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

/// Appends a world-oriented quad (used for ground cookies, water ripple rings, ground embers).
#[allow(clippy::too_many_arguments)]
pub fn append_oriented_quad(
    verts: &mut Vec<FxSpriteVertex>,
    indices: &mut Vec<u32>,
    center: Vec3,
    axis_right: Vec3,
    axis_up: Vec3,
    uv_rect: [f32; 4],
    color: [f32; 4],
    params: [f32; 4],
) {
    let base = verts.len() as u32;
    let [u0, v0, u1, v1] = uv_rect;
    let corners = [
        (center - axis_right - axis_up, [u0, v1]),
        (center + axis_right - axis_up, [u1, v1]),
        (center + axis_right + axis_up, [u1, v0]),
        (center - axis_right + axis_up, [u0, v0]),
    ];
    for (p, uv) in corners {
        verts.push(FxSpriteVertex {
            pos: p.to_array(),
            uv,
            color,
            params,
        });
    }
    indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

/// Appends a camera-facing tapered ribbon quad from `tail` (`a`) to `head` (`b`) matching CS2
/// `combatEffects.ts` (`isRibbon`: width tapers from `tail_scale * half_w` at tail to `half_w` at head).
#[allow(clippy::too_many_arguments)]
pub fn append_tapered_ribbon_quad(
    verts: &mut Vec<FxSpriteVertex>,
    indices: &mut Vec<u32>,
    tail: Vec3,
    head: Vec3,
    eye_pos: Vec3,
    half_w: f32,
    tail_scale: f32,
    uv_rect: [f32; 4],
    color: [f32; 4],
    params: [f32; 4],
) {
    let along = head - tail;
    if along.length_squared() < 1e-6 {
        return;
    }
    let mid = (tail + head) * 0.5;
    let to_cam = eye_pos - mid;
    let mut across = along.cross(to_cam);
    if across.length_squared() < 1e-6 {
        across = along.cross(Vec3::Y);
    }
    if across.length_squared() < 1e-6 {
        across = along.cross(Vec3::X);
    }
    let side = across.normalize_or_zero();
    if side.length_squared() < 0.25 {
        return;
    }
    let w_tail = half_w * tail_scale;
    let w_head = half_w;
    let base = verts.len() as u32;
    let [u0, v0, u1, v1] = uv_rect;
    // Match `combatEffects.ts`: tail at `v1` (y=-1 -> corner.y=1), head at `v0` (y=+1 -> corner.y=0).
    let corners = [
        (tail - side * w_tail, [u0, v1]),
        (tail + side * w_tail, [u1, v1]),
        (head + side * w_head, [u1, v0]),
        (head - side * w_head, [u0, v0]),
    ];
    for (p, uv) in corners {
        verts.push(FxSpriteVertex {
            pos: p.to_array(),
            uv,
            color,
            params,
        });
    }
    indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

/// Appends a barrel-aligned muzzle tongue billboard (projects `barrel_dir` onto the camera plane
/// and stretches `0.55 × 1.0` along the barrel axis, matching `combatEffects.ts` `MUZZLE_TONGUE`).
#[allow(clippy::too_many_arguments)]
pub fn append_barrel_aligned_quad(
    verts: &mut Vec<FxSpriteVertex>,
    indices: &mut Vec<u32>,
    center: Vec3,
    barrel_dir: Vec3,
    cam_right: Vec3,
    cam_up: Vec3,
    half_len: f32,
    uv_rect: [f32; 4],
    color: [f32; 4],
    params: [f32; 4],
) {
    let proj_x = barrel_dir.dot(cam_right);
    let proj_y = barrel_dir.dot(cam_up);
    let len_sq = proj_x * proj_x + proj_y * proj_y;
    let (ax, ay) = if len_sq > 1e-4 {
        let inv = len_sq.sqrt().recip();
        (proj_x * inv, proj_y * inv)
    } else {
        (0.0, 1.0)
    };
    let axis_along = (cam_right * ax + cam_up * ay) * half_len;
    let axis_across = (cam_right * ay - cam_up * ax) * (half_len * 0.55);
    let base = verts.len() as u32;
    let [u0, v0, u1, v1] = uv_rect;
    let corners = [
        (center - axis_across - axis_along, [u0, v1]),
        (center + axis_across - axis_along, [u1, v1]),
        (center + axis_across + axis_along, [u1, v0]),
        (center - axis_across + axis_along, [u0, v0]),
    ];
    for (p, uv) in corners {
        verts.push(FxSpriteVertex {
            pos: p.to_array(),
            uv,
            color,
            params,
        });
    }
    indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}
