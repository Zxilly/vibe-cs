//! 3D probe volume atlas packing and `wgpu` 3D texture upload helpers.

use vibe_cs_source_assets::{NativeActorLightingGrid, NativeProbeVolume};

use super::eval::decode_rgb9e5;
use super::{CUBE_FACE_COUNT, CUBE_GRID_COLS, CUBE_GRID_ROWS};

pub(super) struct Placement<'a> {
    pub(super) x: u32,
    pub(super) y: u32,
    pub(super) z: u32,
    pub(super) index: usize,
    pub(super) volume: &'a NativeProbeVolume,
}

pub(super) struct PackedAtlas<'a> {
    pub(super) size: [u32; 3],
    pub(super) placements: Vec<Placement<'a>>,
}

pub(super) fn pack_probe_volumes<'a>(volumes: &[&'a NativeProbeVolume]) -> PackedAtlas<'a> {
    let mut sorted: Vec<(usize, &'a NativeProbeVolume)> =
        volumes.iter().copied().enumerate().collect();
    sorted.sort_by(|a, b| {
        b.1.dimensions[2]
            .cmp(&a.1.dimensions[2])
            .then_with(|| b.1.dimensions[1].cmp(&a.1.dimensions[1]))
            .then_with(|| a.0.cmp(&b.0))
    });
    let max_w = volumes.iter().map(|v| v.dimensions[0]).max().unwrap_or(1);
    let max_h = volumes.iter().map(|v| v.dimensions[1]).max().unwrap_or(1);

    let mut best: Option<(u64, PackedAtlas<'a>)> = None;
    for cols in 1..=4u32 {
        for rows in 1..=4u32 {
            let mut x = 0u32;
            let mut y = 0u32;
            let mut z = 0u32;
            let mut shelf = 0u32;
            let mut layer = 0u32;
            let mut used_x = 0u32;
            let mut used_y = 0u32;
            let mut placements = Vec::with_capacity(sorted.len());

            for &(index, volume) in &sorted {
                let [nx, ny, nz] = volume.dimensions;
                if x + nx > max_w * cols {
                    x = 0;
                    y += shelf;
                    shelf = 0;
                }
                if y + ny > max_h * rows {
                    x = 0;
                    y = 0;
                    shelf = 0;
                    z += layer;
                    layer = 0;
                }
                placements.push(Placement {
                    x,
                    y,
                    z,
                    index,
                    volume,
                });
                x += nx;
                shelf = shelf.max(ny);
                layer = layer.max(nz);
                used_x = used_x.max(x);
                used_y = used_y.max(y + shelf);
            }
            let depth = (z + layer).max(1);
            let width = used_x.max(1);
            let height = used_y.max(1);
            let cells = u64::from(width) * u64::from(height) * u64::from(depth);
            if best
                .as_ref()
                .is_none_or(|(best_cells, _)| cells < *best_cells)
            {
                best = Some((
                    cells,
                    PackedAtlas {
                        size: [width, height, depth],
                        placements,
                    },
                ));
            }
        }
    }

    best.expect("pack search grid is non-empty").1
}

pub(super) fn create_placeholder_volume_textures(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    cube_format: wgpu::TextureFormat,
) -> (wgpu::Texture, wgpu::Texture) {
    let cube_tex = upload_cube_3d(
        device,
        queue,
        cube_format,
        CUBE_GRID_COLS,
        CUBE_GRID_ROWS,
        1,
        &[0u32; CUBE_FACE_COUNT],
    );
    let sun_tex = upload_r8_3d(device, queue, 1, 1, 1, &[255u8]);
    (cube_tex, sun_tex)
}

pub(super) fn upload_cube_3d(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
    depth: u32,
    words: &[u32],
) -> wgpu::Texture {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("actor-probe-cube-3d"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: depth,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });

    if format == wgpu::TextureFormat::Rgb9e5Ufloat {
        queue.write_texture(
            tex.as_image_copy(),
            bytemuck::cast_slice(words),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: depth,
            },
        );
    } else {
        // Fallback: decode RGB9_E5 to IEEE-754 half-float RGBA16F.
        let mut halfs = Vec::with_capacity(words.len() * 4);
        let one_f16 = f32_to_f16(1.0);
        for &w in words {
            let [r, g, b] = decode_rgb9e5(w);
            halfs.push(f32_to_f16(r));
            halfs.push(f32_to_f16(g));
            halfs.push(f32_to_f16(b));
            halfs.push(one_f16);
        }
        queue.write_texture(
            tex.as_image_copy(),
            bytemuck::cast_slice(&halfs),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 8),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: depth,
            },
        );
    }

    tex
}

pub(super) fn upload_r8_3d(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    width: u32,
    height: u32,
    depth: u32,
    data: &[u8],
) -> wgpu::Texture {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("actor-probe-sun-3d"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: depth,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        tex.as_image_copy(),
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: depth,
        },
    );
    tex
}

pub(super) fn upload_lighting_grid(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    grid: Option<&NativeActorLightingGrid>,
) -> (wgpu::Texture, bool, [f32; 3], [f32; 3], [f32; 3]) {
    if let Some(g) = grid {
        let [dx, dy, dz] = g.dimensions;
        let expected = (dx as usize) * (dy as usize) * (dz as usize);
        if dx > 0 && dy > 0 && dz > 0 && g.step > 0.0 && g.data.len() >= expected {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("actor-probe-grid-3d"),
                size: wgpu::Extent3d {
                    width: dx,
                    height: dy,
                    depth_or_array_layers: dz,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D3,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            queue.write_texture(
                tex.as_image_copy(),
                bytemuck::cast_slice(&g.data[..expected]),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(dx * 4),
                    rows_per_image: Some(dy),
                },
                wgpu::Extent3d {
                    width: dx,
                    height: dy,
                    depth_or_array_layers: dz,
                },
            );
            let inv_size = [
                1.0 / (dx as f32 * g.step),
                1.0 / (dy as f32 * g.step),
                1.0 / (dz as f32 * g.step),
            ];
            let half_texel = [0.5 / dx as f32, 0.5 / dy as f32, 0.5 / dz as f32];
            return (tex, true, g.origin, inv_size, half_texel);
        }
    }

    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("actor-probe-grid-fallback"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        tex.as_image_copy(),
        &[90u8, 90, 90, 255],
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
    (tex, false, [0.0; 3], [0.0; 3], [0.5; 3])
}

fn f32_to_f16(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let mantissa = bits & 0x007f_ffff;
    if exp <= 0 {
        if exp < -10 {
            return sign;
        }
        let m = (mantissa | 0x0080_0000) >> (1 - exp);
        return sign | ((m + 0x1000) >> 13) as u16;
    }
    if exp >= 31 {
        return sign | 0x7c00;
    }
    sign | ((exp as u16) << 10) | ((mantissa + 0x1000) >> 13) as u16
}
