use vibe_cs_source_assets::{Encoding, NativeTexture};

use super::clip_and_probes::smoothstep;

#[derive(Clone, Copy)]
pub(super) enum FallbackDecalTex {
    ModulateBullet,
    AlphaBullet,
    ModulateScorch,
    BloodAlbedo,
}

pub(super) fn make_radial_rgba(edge: u32, rgb: [u8; 3], max_a: u8) -> Vec<u8> {
    let mut data = Vec::with_capacity((edge * edge * 4) as usize);
    let half = edge as f32 * 0.5;
    for y in 0..edge {
        for x in 0..edge {
            let dx = (x as f32 + 0.5 - half) / half;
            let dy = (y as f32 + 0.5 - half) / half;
            let r = (dx * dx + dy * dy).sqrt();
            let a = ((1.0 - r).clamp(0.0, 1.0) * f32::from(max_a)).round() as u8;
            data.extend_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
        }
    }
    data
}

/// Procedural blood fallback using `1.0 - r.sqrt()` alpha profile (P1-5) so CS2's 0.86 coverage
/// threshold never paints a solid red blob.
pub(super) fn make_blood_fallback_rgba(edge: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut data = Vec::with_capacity((edge * edge * 4) as usize);
    let half = edge as f32 * 0.5;
    for y in 0..edge {
        for x in 0..edge {
            let dx = (x as f32 + 0.5 - half) / half;
            let dy = (y as f32 + 0.5 - half) / half;
            let r = (dx * dx + dy * dy).sqrt();
            let a = ((1.0 - r.sqrt()).clamp(0.0, 1.0) * 255.0).round() as u8;
            data.extend_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
        }
    }
    data
}

/// Linear neutral-gray (128) bullet crater fallback for multiply (`Dst * Src`) decals.
pub(super) fn make_modulate_bullet_rgba(edge: u32) -> Vec<u8> {
    let mut data = Vec::with_capacity((edge * edge * 4) as usize);
    let half = edge as f32 * 0.5;
    for y in 0..edge {
        for x in 0..edge {
            let dx = (x as f32 + 0.5 - half) / half;
            let dy = (y as f32 + 0.5 - half) / half;
            let r = (dx * dx + dy * dy).sqrt();
            let hole = (1.0 - smoothstep(0.10, 0.72, r)).clamp(0.0, 1.0);
            let v = (128.0 * (1.0 - hole * 0.82)).round().clamp(0.0, 128.0) as u8;
            data.extend_from_slice(&[v, v, v, 255]);
        }
    }
    data
}

/// Neutral-gray (128) radial scorch fallback for 2x modulate (`Dst * Src + Src * Dst`) decals.
pub(super) fn make_modulate_scorch_rgba(edge: u32) -> Vec<u8> {
    let mut data = Vec::with_capacity((edge * edge * 4) as usize);
    let half = edge as f32 * 0.5;
    for y in 0..edge {
        for x in 0..edge {
            let dx = (x as f32 + 0.5 - half) / half;
            let dy = (y as f32 + 0.5 - half) / half;
            let r = (dx * dx + dy * dy).sqrt();
            let a = ((1.0 - smoothstep(0.15, 0.95, r)) * 230.0).round() as u8;
            data.extend_from_slice(&[38, 34, 30, a]);
        }
    }
    data
}

pub(super) fn upload_rgba_2d(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    w: u32,
    h: u32,
    rgba: &[u8],
    srgb: bool,
) -> wgpu::TextureView {
    let format = if srgb {
        wgpu::TextureFormat::Rgba8UnormSrgb
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    };
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("decal-rgba-tex"),
        size: wgpu::Extent3d {
            width: w.max(1),
            height: h.max(1),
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
    queue.write_texture(
        tex.as_image_copy(),
        rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w.max(1) * 4),
            rows_per_image: Some(h.max(1)),
        },
        wgpu::Extent3d {
            width: w.max(1),
            height: h.max(1),
            depth_or_array_layers: 1,
        },
    );
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

pub(crate) fn upload_native_texture_2d(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    tex_desc: &NativeTexture,
    srgb: bool,
    has_bc: bool,
) -> Option<wgpu::TextureView> {
    let (format, block_dim, bytes_per_block) = match tex_desc.encoding {
        Encoding::Rgba8 => (
            if srgb {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
            1u32,
            4u32,
        ),
        Encoding::R8 => (wgpu::TextureFormat::R8Unorm, 1, 1),
        Encoding::Bc1 if has_bc => (
            if srgb {
                wgpu::TextureFormat::Bc1RgbaUnormSrgb
            } else {
                wgpu::TextureFormat::Bc1RgbaUnorm
            },
            4,
            8,
        ),
        Encoding::Bc3 if has_bc => (
            if srgb {
                wgpu::TextureFormat::Bc3RgbaUnormSrgb
            } else {
                wgpu::TextureFormat::Bc3RgbaUnorm
            },
            4,
            16,
        ),
        Encoding::Bc5 if has_bc => (wgpu::TextureFormat::Bc5RgUnorm, 4, 16),
        Encoding::Bc6h if has_bc => (wgpu::TextureFormat::Bc6hRgbUfloat, 4, 16),
        Encoding::Bc7 if has_bc => (
            if srgb {
                wgpu::TextureFormat::Bc7RgbaUnormSrgb
            } else {
                wgpu::TextureFormat::Bc7RgbaUnorm
            },
            4,
            16,
        ),
        _ => return None,
    };

    let top = tex_desc.mips.first()?;
    if top.width == 0 || top.height == 0 {
        return None;
    }
    let width = if block_dim > 1 {
        top.width.max(4)
    } else {
        top.width
    };
    let height = if block_dim > 1 {
        top.height.max(4)
    } else {
        top.height
    };
    if block_dim > 1 && (!width.is_multiple_of(block_dim) || !height.is_multiple_of(block_dim)) {
        return None;
    }

    let blocks_w = width.div_ceil(block_dim);
    let blocks_h = height.div_ceil(block_dim);
    let expected = (blocks_w * blocks_h * bytes_per_block) as usize;
    if top.data.len() < expected {
        return None;
    }

    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("native-utility-tex-2d"),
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
    queue.write_texture(
        tex.as_image_copy(),
        &top.data[..expected],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(blocks_w * bytes_per_block),
            rows_per_image: Some(blocks_h),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    Some(tex.create_view(&wgpu::TextureViewDescriptor::default()))
}

pub(super) fn upload_decal_tex(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    tex_desc: &NativeTexture,
    srgb: bool,
    has_bc: bool,
    fallback_kind: FallbackDecalTex,
) -> wgpu::TextureView {
    upload_native_texture_2d(device, queue, tex_desc, srgb, has_bc).unwrap_or_else(|| {
        let (fallback, fb_srgb) = match fallback_kind {
            FallbackDecalTex::ModulateBullet => (make_modulate_bullet_rgba(16), false),
            FallbackDecalTex::AlphaBullet => (make_radial_rgba(16, [58, 60, 64], 225), true),
            FallbackDecalTex::ModulateScorch => (make_modulate_scorch_rgba(16), true),
            FallbackDecalTex::BloodAlbedo => (make_blood_fallback_rgba(16, [110, 12, 10]), true),
        };
        upload_rgba_2d(device, queue, 16, 16, &fallback, fb_srgb)
    })
}

pub(super) fn tex_2d_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}
