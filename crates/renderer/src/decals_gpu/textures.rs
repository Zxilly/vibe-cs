use vibe_cs_source_assets::{Encoding, NativeTexture};

/// Neutral 1x1 transparent placeholder matching `08e0becc:worldDecals.ts::createDecalPlaceholders`.
pub(super) const PLACEHOLDER_DECAL_RGBA: [u8; 4] = [128, 128, 128, 0];
/// Neutral 1x1 flat octahedral normal placeholder (`(128, 128, 38, 255)`).
pub(super) const PLACEHOLDER_NORMAL_RGBA: [u8; 4] = [128, 128, 38, 255];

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
        Encoding::Bc4 if has_bc => (wgpu::TextureFormat::Bc4RUnorm, 4, 8),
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

    let valid_mips: Vec<_> = tex_desc
        .mips
        .iter()
        .enumerate()
        .take_while(|(level, mip)| {
            let exp_w = (top.width >> *level).max(1);
            let exp_h = (top.height >> *level).max(1);
            let bw = mip.width.div_ceil(block_dim);
            let bh = mip.height.div_ceil(block_dim);
            let exp_bytes = (bw * bh * bytes_per_block) as usize;
            mip.width == exp_w && mip.height == exp_h && mip.data.len() >= exp_bytes
        })
        .collect();
    if valid_mips.is_empty() {
        return None;
    }

    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("native-utility-tex-2d"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: valid_mips.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    for (level, mip) in valid_mips {
        let bw = mip.width.div_ceil(block_dim);
        let bh = mip.height.div_ceil(block_dim);
        let bpr = bw * bytes_per_block;
        let exp_bytes = (bpr * bh) as usize;
        let copy_w = if block_dim > 1 {
            bw * block_dim
        } else {
            mip.width
        };
        let copy_h = if block_dim > 1 {
            bh * block_dim
        } else {
            mip.height
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: level as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &mip.data[..exp_bytes],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bpr),
                rows_per_image: Some(bh),
            },
            wgpu::Extent3d {
                width: copy_w,
                height: copy_h,
                depth_or_array_layers: 1,
            },
        );
    }
    Some(tex.create_view(&wgpu::TextureViewDescriptor::default()))
}

pub(super) fn upload_decal_tex(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    tex_desc: &NativeTexture,
    srgb: bool,
    has_bc: bool,
) -> wgpu::TextureView {
    upload_native_texture_2d(device, queue, tex_desc, srgb, has_bc)
        .unwrap_or_else(|| upload_rgba_2d(device, queue, 1, 1, &PLACEHOLDER_DECAL_RGBA, false))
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
