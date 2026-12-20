use glam::Vec3;
use vibe_cs_source_assets::{
    MotionScale, NativeSpriteFrame, NativeSpriteMotion, NativeSpriteSequence, NativeSpriteSheet,
    NativeTexture,
};

use super::pipeline::FxSpriteVertex;
use crate::{decals_gpu::upload_native_texture_2d, gpu::GpuContext};

/// GPU handle for one uploaded CS2 sprite sheet + its compiled animation sequences & frame UV rects.
pub struct GpuSpriteSheet {
    pub view: wgpu::TextureView,
    pub bind_group: wgpu::BindGroup,
    pub frames: Vec<[f32; 4]>,
    pub sequences: Vec<NativeSpriteSequence>,
    motion: Option<MotionAtlas>,
    pub has_native_texture: bool,
}

struct MotionAtlas {
    sequences: Vec<NativeSpriteSequence>,
    uv_scale: [f32; 2],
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
    /// Base image and a second filtered texture for per-sheet effects.
    pub(crate) fn layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fx-sheet-bgl"),
            entries: &[0, 1, 2].map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }),
        })
    }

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
        Self::from_native_with_layer(gpu, sheet_bgl, sheet, srgb, None, label)
    }

    pub(crate) fn from_native_with_layer(
        gpu: &GpuContext,
        sheet_bgl: &wgpu::BindGroupLayout,
        sheet: &NativeSpriteSheet,
        srgb: bool,
        second: Option<&wgpu::TextureView>,
        label: &str,
    ) -> Self {
        Self::from_native_with_layers(gpu, sheet_bgl, sheet, srgb, second, None, label)
    }

    pub(crate) fn from_native_with_layers(
        gpu: &GpuContext,
        sheet_bgl: &wgpu::BindGroupLayout,
        sheet: &NativeSpriteSheet,
        srgb: bool,
        second: Option<&wgpu::TextureView>,
        layer: Option<&wgpu::TextureView>,
        label: &str,
    ) -> Self {
        let uploaded = upload_native_texture_2d(
            &gpu.device,
            &gpu.queue,
            &sheet.texture,
            srgb,
            gpu.has_bc_compression,
        );
        let Some(view) = uploaded else {
            tracing::warn!(
                label,
                encoding = ?sheet.texture.encoding,
                mips = sheet.texture.mips.len(),
                "failed to upload CS2 sprite sheet texture; falling back to procedural radial dot"
            );
            // The radial sprite covers one full frame. Atlas UVs would sample only
            // a small, often nearly uniform patch of the replacement texture.
            return Self::procedural(gpu, sheet_bgl, label);
        };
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
        let bind_group = create_sheet_bind_group(
            &gpu.device,
            sheet_bgl,
            [&view, second.unwrap_or(&view), layer.unwrap_or(&view)],
            label,
        );
        Self {
            view,
            bind_group,
            frames,
            sequences,
            motion: None,
            has_native_texture: true,
        }
    }

    pub(super) fn with_motion(
        gpu: &GpuContext,
        layout: &wgpu::BindGroupLayout,
        base: &NativeSpriteSheet,
        flow: &NativeSpriteMotion,
        label: &str,
    ) -> Self {
        Self::with_motion_and_layer(gpu, layout, base, flow, None, label)
    }

    pub(super) fn with_motion_and_layer(
        gpu: &GpuContext,
        layout: &wgpu::BindGroupLayout,
        base: &NativeSpriteSheet,
        flow: &NativeSpriteMotion,
        layer: Option<&wgpu::TextureView>,
        label: &str,
    ) -> Self {
        let view = upload_native_texture_2d(
            &gpu.device,
            &gpu.queue,
            &flow.sheet.texture,
            false,
            gpu.has_bc_compression,
        );
        let mut sheet = Self::from_native_with_layers(
            gpu,
            layout,
            base,
            true,
            view.as_ref(),
            layer,
            label,
        );
        if sheet.has_native_texture && view.is_some() {
            sheet.motion = Some(MotionAtlas {
                sequences: flow.sheet.sequences.clone(),
                uv_scale: flow.uv_scale,
            });
        }
        sheet
    }

    /// Find the motion by color sequence id. The sequence order, timings
    /// and atlas packing of the two textures need not match.
    pub(super) fn apply_motion(
        &self,
        quad: &mut [FxSpriteVertex; 4],
        seed: u32,
        progress: f32,
        scale: MotionScale,
    ) {
        let Some(motion) = &self.motion else { return };
        let id = self.sequences[seed as usize % self.sequences.len()].id;
        let Some(seq) = motion_sequence(&motion.sequences, id) else {
            return;
        };
        let rects = motion_rects(seq, progress);
        let scale = match scale {
            MotionScale::Texture => motion.uv_scale,
            MotionScale::Texels([x, y]) => [
                x / self.view.texture().width() as f32,
                y / self.view.texture().height() as f32,
            ],
        };
        for v in quad {
            v.motion_uv = motion_uv(rects, v.card_uv);
            v.motion_scale = scale;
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

    /// Uploads a single-frame [`NativeTexture`] with explicit sRGB/linear sampling.
    pub fn from_texture_with_srgb(
        gpu: &GpuContext,
        sheet_bgl: &wgpu::BindGroupLayout,
        tex: &NativeTexture,
        srgb: bool,
        label: &str,
    ) -> Self {
        let uploaded =
            upload_native_texture_2d(&gpu.device, &gpu.queue, tex, srgb, gpu.has_bc_compression);
        Self::single_frame(gpu, sheet_bgl, uploaded, None, label)
    }

    pub(super) fn single_frame(
        gpu: &GpuContext,
        sheet_bgl: &wgpu::BindGroupLayout,
        uploaded: Option<wgpu::TextureView>,
        second: Option<&wgpu::TextureView>,
        label: &str,
    ) -> Self {
        Self::single_frame_with_layer(gpu, sheet_bgl, uploaded, second, None, label)
    }

    pub(super) fn single_frame_with_layer(
        gpu: &GpuContext,
        sheet_bgl: &wgpu::BindGroupLayout,
        uploaded: Option<wgpu::TextureView>,
        second: Option<&wgpu::TextureView>,
        layer: Option<&wgpu::TextureView>,
        label: &str,
    ) -> Self {
        let has_native_texture = uploaded.is_some();
        let view =
            uploaded.unwrap_or_else(|| make_soft_radial_texture(&gpu.device, &gpu.queue, 32));
        let bind_group = create_sheet_bind_group(
            &gpu.device,
            sheet_bgl,
            [&view, second.unwrap_or(&view), layer.unwrap_or(&view)],
            label,
        );
        Self {
            view,
            bind_group,
            frames: vec![[0.0, 0.0, 1.0, 1.0]],
            sequences: vec![default_sprite_sequence()],
            motion: None,
            has_native_texture,
        }
    }

    /// Creates a procedural radial fallback sprite sheet (used in headless tests).
    pub fn procedural(gpu: &GpuContext, sheet_bgl: &wgpu::BindGroupLayout, label: &str) -> Self {
        Self::single_frame(gpu, sheet_bgl, None, None, label)
    }

    /// Choose the same sequence throughout the lifetime of one particle.
    pub(super) fn sample_card(&self, seed: u32, t: f32, blend: bool) -> CardSample {
        if blend && !self.sequences.is_empty() {
            let seq = &self.sequences[seed as usize % self.sequences.len()];
            if !seq.frames.is_empty() {
                return sample_blended_card(seq, t);
            }
        }
        CardSample::still(self.frame_at_seq(seed, t))
    }

    pub(super) fn frame_at_seq(&self, seq_seed: u32, t: f32) -> NativeSpriteFrame {
        if !self.sequences.is_empty() {
            let seq = &self.sequences[seq_seed as usize % self.sequences.len()];
            if !seq.frames.is_empty() {
                return sample_sequence_frame(seq, t);
            }
        }
        let uv = self.uv_at(t);
        NativeSpriteFrame {
            duration: 1.,
            cropped: uv,
            uncropped: uv,
        }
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

pub(crate) fn motion_sequence(
    sequences: &[NativeSpriteSequence],
    id: u32,
) -> Option<&NativeSpriteSequence> {
    sequences
        .iter()
        .find(|s| s.id == id)
        .or_else(|| sequences.iter().find(|s| s.id == 0))
}

pub(crate) fn motion_rects(seq: &NativeSpriteSequence, progress: f32) -> [[f32; 4]; 2] {
    let flow = sample_blended_card(seq, progress);
    [flow.frame.uncropped, flow.next]
}

pub(crate) fn motion_uv(rects: [[f32; 4]; 2], [x, y]: [f32; 2]) -> [f32; 4] {
    let [first, next] =
        rects.map(|[u, v, right, bottom]| [u + (right - u) * x, v + (bottom - v) * y]);
    [first[0], first[1], next[0], next[1]]
}

#[derive(Debug, Clone)]
pub(crate) struct CardSample {
    pub frame: NativeSpriteFrame,
    pub(crate) next: [f32; 4],
    pub(crate) weight: f32,
}

impl CardSample {
    pub(crate) fn still(frame: NativeSpriteFrame) -> Self {
        Self {
            next: frame.uncropped,
            frame,
            weight: 0.,
        }
    }

    pub(super) fn set_next(&self, vertex: &mut FxSpriteVertex, layer: usize) {
        let [x, y] = vertex.card_uv;
        let [u, v, right, bottom] = self.next;
        let encode = |n: f32| (n * f32::from(u16::MAX)).round() as u16;
        vertex.next_uv[layer] = [encode(u + x * (right - u)), encode(v + y * (bottom - v))];
        vertex.frame_blend[layer] = encode(self.weight);
    }
}

/// One pair of timed frames shares a single card. Their packed atlas origins
/// are unrelated, so combine the bounds in the coordinate system of the art.
pub(crate) fn sample_blended_card(seq: &NativeSpriteSequence, progress: f32) -> CardSample {
    let (index, weight) = sequence_key(seq, progress);
    let mut frame = seq.frames[index].clone();
    let next = seq.frames.get(index + 1).unwrap_or_else(|| {
        if seq.clamp {
            &seq.frames[index]
        } else {
            &seq.frames[0]
        }
    });
    if weight == 0. || frame.uncropped == next.uncropped {
        return CardSample::still(frame);
    }
    for i in 0..4 {
        let axis = i % 2;
        let a = frame.uncropped;
        let b = next.uncropped;
        let s = (next.cropped[i] - b[axis]) / (b[axis + 2] - b[axis]);
        let bound = a[axis] + s * (a[axis + 2] - a[axis]);
        frame.cropped[i] = if i < 2 {
            frame.cropped[i].min(bound)
        } else {
            frame.cropped[i].max(bound)
        };
    }
    CardSample {
        frame,
        next: next.uncropped,
        weight,
    }
}

/// Map atlas crops back into the original card. RenderTrails narrows only
/// across U. Its two ends stay at the authored positions, with V reversed
/// by the muzzle beam and spark graphs.
pub(super) fn fit_sprite_quad(
    quad: &mut [FxSpriteVertex; 4],
    sample: &CardSample,
    trail_taper: Option<f32>,
) {
    let [u0, v0, u1, v1] = sample.frame.uncropped;
    let [bl, br, tr, tl] = (*quad).map(|v| Vec3::from_array(v.pos));
    for (i, vertex) in quad.iter_mut().enumerate() {
        let x = (vertex.uv[0] - u0) / (u1 - u0);
        let y = if let Some(taper) = trail_taper {
            let tail = i < 2;
            vertex.uv[1] = if tail { v0 } else { v1 };
            vertex.card_uv = [x, if tail { 0. } else { 1. }];
            // The fragment divides U by the interpolated half-width.
            // Its absolute scale cancels, so only the ratio is needed.
            vertex.params[1] = 10.;
            vertex.params[2] = if tail { taper } else { 1. };
            vertex.card_uv[1]
        } else {
            let v = (vertex.uv[1] - v0) / (v1 - v0);
            vertex.card_uv = [x, v];
            1. - v
        };
        sample.set_next(vertex, 0);
        vertex.pos = bl.lerp(br, x).lerp(tl.lerp(tr, x), y).to_array();
    }
}

fn sequence_key(seq: &NativeSpriteSequence, progress: f32) -> (usize, f32) {
    let total = if seq.total_time > 0.0 {
        seq.total_time
    } else {
        seq.frames.iter().map(|f| f.duration.max(0.0)).sum::<f32>()
    };
    let mut time = progress.clamp(0.0, 1.0) * total;
    for (i, frame) in seq.frames.iter().enumerate() {
        if time < frame.duration {
            return (i, time / frame.duration);
        }
        time -= frame.duration;
    }
    (seq.frames.len().saturating_sub(1), 0.)
}

/// Samples a timed frame inside a [`NativeSpriteSequence`] using weighted frame durations.
#[must_use]
pub fn sample_sequence_frame(seq: &NativeSpriteSequence, progress: f32) -> NativeSpriteFrame {
    let (i, _) = sequence_key(seq, progress);
    seq.frames.get(i).cloned().unwrap_or(NativeSpriteFrame {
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

pub(crate) fn create_sheet_bind_group<const N: usize>(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    views: [&wgpu::TextureView; N],
    label: &str,
) -> wgpu::BindGroup {
    let entries: [_; N] = std::array::from_fn(|i| wgpu::BindGroupEntry {
        binding: i as u32,
        resource: wgpu::BindingResource::TextureView(views[i]),
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &entries,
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
            card_uv: [0.; 2],
            next_uv: [[0; 2]; 2],
            frame_blend: [0; 2],
            motion_uv: [0.; 4],
            motion_scale: [0.; 2],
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
            card_uv: [0.; 2],
            next_uv: [[0; 2]; 2],
            frame_blend: [0; 2],
            motion_uv: [0.; 4],
            motion_scale: [0.; 2],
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
    [tail_color, head_color]: [[f32; 4]; 2],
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
        (tail - side * w_tail, [u0, v1], tail_color),
        (tail + side * w_tail, [u1, v1], tail_color),
        (head + side * w_head, [u1, v0], head_color),
        (head - side * w_head, [u0, v0], head_color),
    ];
    for (p, uv, color) in corners {
        verts.push(FxSpriteVertex {
            pos: p.to_array(),
            uv,
            card_uv: [0.; 2],
            next_uv: [[0; 2]; 2],
            frame_blend: [0; 2],
            motion_uv: [0.; 4],
            motion_scale: [0.; 2],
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
            card_uv: [0.; 2],
            next_uv: [[0; 2]; 2],
            frame_blend: [0; 2],
            motion_uv: [0.; 4],
            motion_scale: [0.; 2],
            color,
            params,
        });
    }
    indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

#[test]
fn muzzle_frames_crossfade_in_card_space_before_the_bloom_layer() {
    let mut seq = NativeSpriteSequence {
        id: 0,
        clamp: true,
        total_time: 4.,
        frames: vec![
            NativeSpriteFrame {
                duration: 3.,
                cropped: [0.125, 0.125, 0.375, 0.375],
                uncropped: [0., 0., 0.5, 0.5],
            },
            NativeSpriteFrame {
                duration: 1.,
                cropped: [0.5, 0.75, 0.75, 1.],
                uncropped: [0.5, 0.5, 1., 1.],
            },
        ],
    };
    let card = sample_blended_card(&seq, 0.25);
    assert_eq!(card.frame.cropped, [0., 0.125, 0.375, 0.5]);
    let mut verts = Vec::new();
    append_billboard_quad(
        &mut verts,
        &mut Vec::new(),
        Vec3::ZERO,
        Vec3::X,
        Vec3::Y,
        2.,
        2.,
        0.,
        card.frame.cropped,
        [1.; 4],
        [0.; 4],
    );
    let quad = verts.first_chunk_mut().unwrap();
    fit_sprite_quad(quad, &card, None);
    assert_eq!(quad[0].pos, [-2., -2., 0.]);
    assert_eq!(quad[2].pos, [1., 1., 0.]);
    assert_eq!(quad[0].next_uv[0], [32768, u16::MAX]);
    assert_eq!(quad[2].next_uv[0], [57343, 40959]);
    assert_eq!(quad[0].frame_blend, [21845, 0]);
    assert_eq!(sample_blended_card(&seq, 0.875).weight, 0.);
    seq.clamp = false;
    let steam = sample_blended_card(&seq, 0.875);
    super::muzzle_bloom::place_steam(quad, &steam);
    assert_eq!(quad[0].frame_blend, [21845, 32768]);
    assert_eq!(quad[0].card_uv, [0.5, 1.]);
    assert_eq!(quad[0].next_uv[1], [0, 32768]);
}

#[test]
fn muzzle_crop_preserves_rotated_centers_and_reversed_beam_taper() {
    let frame = NativeSpriteFrame {
        duration: 1.,
        cropped: [0.25, 0.25, 0.5, 0.625],
        uncropped: [0.125, 0.125, 0.625, 0.625],
    };
    let mut verts = Vec::new();
    let mut indices = Vec::new();
    append_billboard_quad(
        &mut verts,
        &mut indices,
        Vec3::ZERO,
        Vec3::X,
        Vec3::Y,
        4.,
        4.,
        std::f32::consts::FRAC_PI_2,
        frame.cropped,
        [1.; 4],
        [0.; 4],
    );
    let quad = verts.first_chunk_mut().unwrap();
    let card = CardSample::still(frame);
    fit_sprite_quad(quad, &card, None);
    assert!(Vec3::from_array(quad[0].pos).abs_diff_eq(Vec3::new(4., -2., 0.), 1e-5));
    assert!(Vec3::from_array(quad[2].pos).abs_diff_eq(Vec3::new(-2., 2., 0.), 1e-5));
    assert_eq!(quad[0].uv, [0.25, 0.625]);
    assert_eq!(quad[2].uv, [0.5, 0.25]);
    assert_eq!(quad[0].card_uv, [0.25, 1.]);
    assert_eq!(quad[2].card_uv, [0.75, 0.25]);

    verts.clear();
    indices.clear();
    append_tapered_ribbon_quad(
        &mut verts,
        &mut indices,
        Vec3::ZERO,
        Vec3::Y * 8.,
        Vec3::Z * 10.,
        2.,
        3.,
        [0.25, 0.625, 0.5, 0.25],
        [[1., 0., 0., 1.], [0., 0., 1., 1.]],
        [0.; 4],
    );
    let quad = verts.first_chunk_mut().unwrap();
    fit_sprite_quad(quad, &card, Some(3.));
    assert_eq!(quad[0].pos, [-3., 0., 0.]);
    assert_eq!(quad[2].pos, [1., 8., 0.]);
    assert_eq!(quad[0].uv, [0.25, 0.125]);
    assert_eq!(quad[2].uv, [0.5, 0.625]);
    assert_eq!(quad[0].color, [1., 0., 0., 1.]);
    assert_eq!(quad[2].color, [0., 0., 1., 1.]);
    // At y = 4 the geometrical centre has barycentrics 1/3, 1/6, 1/2
    // on the first triangle. Unweighted U would be 5/12, off centre.
    let mut u = 0.;
    let mut w = 0.;
    for (v, b) in quad.iter().zip([1. / 3., 1. / 6., 0.5]) {
        assert_eq!(v.params[1], 10.);
        u += v.uv[0] * b * v.params[2];
        w += b * v.params[2];
    }
    assert!((u / w - 0.375).abs() < 1e-6);
}
