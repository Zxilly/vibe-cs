use std::cell::RefCell;

use vibe_cs_source_assets::{Encoding, NativeBackdrop, NativeTexture};

#[derive(Clone)]
pub(crate) struct FallbackViews {
    pub(crate) white_view: wgpu::TextureView,
    pub(crate) flat_normal_view: wgpu::TextureView,
    pub(crate) black_view: wgpu::TextureView,
    pub(crate) cube_view: wgpu::TextureView,
}

thread_local! {
    static SCOPED_FALLBACKS: RefCell<Option<FallbackViews>> = const { RefCell::new(None) };
}

/// RAII guard sharing a single set of fallback textures across all material uploads in one
/// `GpuMapScene::upload` call without retaining GPU resources past the scope.
pub(super) struct FallbackCacheGuard {
    prev: Option<FallbackViews>,
}

impl Drop for FallbackCacheGuard {
    fn drop(&mut self) {
        SCOPED_FALLBACKS.with(|cell| {
            *cell.borrow_mut() = self.prev.take();
        });
    }
}

pub(super) fn enter_fallback_cache(views: &FallbackViews) -> FallbackCacheGuard {
    let prev = SCOPED_FALLBACKS.with(|cell| cell.borrow_mut().replace(views.clone()));
    FallbackCacheGuard { prev }
}

pub(crate) fn upload_fallback_textures(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> FallbackViews {
    if let Some(cached) = SCOPED_FALLBACKS.with(|cell| cell.borrow().clone()) {
        return cached;
    }
    FallbackViews::new(device, queue)
}

impl FallbackViews {
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let make_1x1 = |label: &str, format: wgpu::TextureFormat, pixel: [u8; 4]| {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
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
                &pixel,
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
        };

        let cube_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("fallback-cube"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 6,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::Cube),
        });
        let cube_pixels = [140u8, 175, 220, 255].repeat(6);
        queue.write_texture(
            cube_tex.as_image_copy(),
            &cube_pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 6,
            },
        );
        let cube_view = cube_tex.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::Cube),
            ..Default::default()
        });

        Self {
            white_view: make_1x1(
                "fallback-white",
                wgpu::TextureFormat::Rgba8Unorm,
                [255, 255, 255, 255],
            ),
            flat_normal_view: make_1x1(
                "fallback-normal",
                wgpu::TextureFormat::Rgba8Unorm,
                [128, 128, 180, 255],
            ),
            black_view: make_1x1(
                "fallback-black",
                wgpu::TextureFormat::Rgba8Unorm,
                [0, 0, 0, 255],
            ),
            cube_view,
        }
    }
}

fn wgpu_format(
    encoding: Encoding,
    srgb: bool,
    has_bc: bool,
) -> Option<(wgpu::TextureFormat, u32, u32)> {
    match encoding {
        Encoding::Rgba8 => Some((
            if srgb {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
            1,
            4,
        )),
        Encoding::R8 => Some((wgpu::TextureFormat::R8Unorm, 1, 1)),
        Encoding::Bc1 if has_bc => Some((
            if srgb {
                wgpu::TextureFormat::Bc1RgbaUnormSrgb
            } else {
                wgpu::TextureFormat::Bc1RgbaUnorm
            },
            4,
            8,
        )),
        Encoding::Bc3 if has_bc => Some((
            if srgb {
                wgpu::TextureFormat::Bc3RgbaUnormSrgb
            } else {
                wgpu::TextureFormat::Bc3RgbaUnorm
            },
            4,
            16,
        )),
        Encoding::Bc4 if has_bc => Some((wgpu::TextureFormat::Bc4RUnorm, 4, 8)),
        Encoding::Bc5 if has_bc => Some((wgpu::TextureFormat::Bc5RgUnorm, 4, 16)),
        Encoding::Bc6h if has_bc => Some((wgpu::TextureFormat::Bc6hRgbUfloat, 4, 16)),
        Encoding::Bc7 if has_bc => Some((
            if srgb {
                wgpu::TextureFormat::Bc7RgbaUnormSrgb
            } else {
                wgpu::TextureFormat::Bc7RgbaUnorm
            },
            4,
            16,
        )),
        _ => None,
    }
}

pub(crate) fn upload_native_texture_2d(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    desc: &NativeTexture,
    srgb: bool,
    has_bc: bool,
) -> Option<wgpu::TextureView> {
    upload_texture_2d(device, queue, desc, srgb, has_bc)
}

pub(super) fn upload_texture_2d(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    desc: &NativeTexture,
    srgb: bool,
    has_bc: bool,
) -> Option<wgpu::TextureView> {
    let top = desc.mips.first()?;
    let (format, block_dim, block_bytes) =
        wgpu_format(desc.encoding, srgb && !desc.linear, has_bc)?;
    let top_w = top.width.max(block_dim);
    let top_h = top.height.max(block_dim);
    if block_dim > 1 && (!top_w.is_multiple_of(block_dim) || !top_h.is_multiple_of(block_dim)) {
        return None;
    }

    let valid_count = desc
        .mips
        .iter()
        .enumerate()
        .take_while(|(level, mip)| {
            let expected_w = (top.width >> *level).max(1);
            let expected_h = (top.height >> *level).max(1);
            let blocks_x = mip.width.div_ceil(block_dim);
            let blocks_y = mip.height.div_ceil(block_dim);
            let expected_bytes = (blocks_x * block_bytes * blocks_y) as usize;
            mip.width == expected_w && mip.height == expected_h && mip.data.len() >= expected_bytes
        })
        .count();
    if valid_count == 0 {
        return None;
    }

    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("map-tex-2d"),
        size: wgpu::Extent3d {
            width: top.width,
            height: top.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: valid_count as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });

    for (level, mip) in desc.mips.iter().take(valid_count).enumerate() {
        let blocks_x = mip.width.div_ceil(block_dim);
        let blocks_y = mip.height.div_ceil(block_dim);
        let bytes_per_row = blocks_x * block_bytes;
        let expected_bytes = (bytes_per_row * blocks_y) as usize;
        if mip.data.len() < expected_bytes {
            break;
        }
        let copy_w = if block_dim > 1 {
            blocks_x * block_dim
        } else {
            mip.width
        };
        let copy_h = if block_dim > 1 {
            blocks_y * block_dim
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
            &mip.data[..expected_bytes],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: Some(blocks_y),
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

pub(super) fn upload_backdrop_cube(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    bd: &NativeBackdrop,
    has_bc: bool,
) -> Option<wgpu::TextureView> {
    if !has_bc || bd.levels.is_empty() || bd.size < 4 || !bd.size.is_multiple_of(4) {
        return None;
    }
    let mip_count = bd.levels.len() as u32;
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("sky-backdrop-cube"),
        size: wgpu::Extent3d {
            width: bd.size,
            height: bd.size,
            depth_or_array_layers: 6,
        },
        mip_level_count: mip_count,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bc6hRgbUfloat,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });

    for (level, data) in bd.levels.iter().enumerate() {
        let edge = (bd.size >> level).max(1);
        let blocks = edge.div_ceil(4);
        let bytes_per_row = blocks * 16;
        let face_bytes = (bytes_per_row * blocks) as usize;
        if data.len() < face_bytes * 6 {
            break;
        }
        let copy_edge = blocks * 4;
        for face in 0..6u32 {
            let start = face as usize * face_bytes;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &tex,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: face,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &data[start..start + face_bytes],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bytes_per_row),
                    rows_per_image: Some(blocks),
                },
                wgpu::Extent3d {
                    width: copy_edge,
                    height: copy_edge,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    Some(tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::Cube),
        ..Default::default()
    }))
}
