use bytemuck::Zeroable;
use vibe_cs_source_assets::{NativeBackdrop, NativeBrdfLut, NativeLocalIbl};
use wgpu::util::DeviceExt;

use super::GpuReflectionProbe;

pub(super) struct IblMeta {
    pub(super) has_ibl: bool,
    pub(super) origin: [f32; 3],
    pub(super) cell_size: f32,
    pub(super) dims: [u32; 3],
    pub(super) columns: u32,
    pub(super) max_mip: f32,
    pub(super) probe_count: usize,
}

pub(super) fn upload_local_ibl(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    ibl: Option<&NativeLocalIbl>,
) -> (
    wgpu::TextureView,
    wgpu::TextureView,
    wgpu::Buffer,
    wgpu::Buffer,
    IblMeta,
) {
    let dummy_probe = [GpuReflectionProbe::zeroed()];
    let dummy_idx = [0u32];

    let Some(ibl) = ibl.filter(|i| !i.mips.is_empty() && !i.probes.is_empty()) else {
        let atlas = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ibl-fallback-atlas"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgb9e5Ufloat,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let zero_u32 = 0u32;
        queue.write_texture(
            atlas.as_image_copy(),
            bytemuck::bytes_of(&zero_u32),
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
        let grid = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ibl-fallback-grid"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rg32Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let zero_cell = [0u32; 2];
        queue.write_texture(
            grid.as_image_copy(),
            bytemuck::cast_slice(&zero_cell),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(8),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let idx_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ibl-fallback-indices"),
            contents: bytemuck::cast_slice(&dummy_idx),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let probe_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ibl-fallback-probes"),
            contents: bytemuck::cast_slice(&dummy_probe),
            usage: wgpu::BufferUsages::STORAGE,
        });
        return (
            atlas.create_view(&wgpu::TextureViewDescriptor::default()),
            grid.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D3),
                ..Default::default()
            }),
            idx_buf,
            probe_buf,
            IblMeta {
                has_ibl: false,
                origin: [0.0; 3],
                cell_size: 1.0,
                dims: [1, 1, 1],
                columns: 1,
                max_mip: 0.0,
                probe_count: 0,
            },
        );
    };

    // Upload octahedral Rgb9e5Ufloat mip atlas
    let top = &ibl.mips[0];
    let valid_mips: Vec<_> = ibl
        .mips
        .iter()
        .enumerate()
        .take_while(|(lvl, mip)| {
            mip.width == (top.width >> lvl).max(1)
                && mip.height == (top.height >> lvl).max(1)
                && mip.data.len() >= (mip.width * mip.height * 4) as usize
        })
        .collect();
    let mip_count = valid_mips.len().max(1) as u32;
    let atlas = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("map-ibl-octahedral-atlas"),
        size: wgpu::Extent3d {
            width: top.width.max(1),
            height: top.height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: mip_count,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgb9e5Ufloat,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    for (lvl, mip) in &valid_mips {
        let bpr = mip.width * 4;
        let expected = (bpr * mip.height) as usize;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &atlas,
                mip_level: *lvl as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &mip.data[..expected],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bpr),
                rows_per_image: Some(mip.height),
            },
            wgpu::Extent3d {
                width: mip.width,
                height: mip.height,
                depth_or_array_layers: 1,
            },
        );
    }

    // Upload 3D Rg32Uint lookup grid texture
    let [dx, dy, dz] = ibl.lookup_grid.dimensions;
    let (gx, gy, gz) = (dx.max(1), dy.max(1), dz.max(1));
    let total_cells = (gx * gy * gz) as usize;
    let mut cell_data = vec![[0u32; 2]; total_cells];
    let copy_len = cell_data.len().min(ibl.lookup_grid.cells.len());
    cell_data[..copy_len].copy_from_slice(&ibl.lookup_grid.cells[..copy_len]);
    let grid = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("map-ibl-lookup-grid-3d"),
        size: wgpu::Extent3d {
            width: gx,
            height: gy,
            depth_or_array_layers: gz,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rg32Uint,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        grid.as_image_copy(),
        bytemuck::cast_slice(&cell_data),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(gx * 8),
            rows_per_image: Some(gy),
        },
        wgpu::Extent3d {
            width: gx,
            height: gy,
            depth_or_array_layers: gz,
        },
    );

    // Upload flat probe index list (u16 -> u32 for WGSL storage alignment)
    let probe_indices: Vec<u32> = if ibl.lookup_grid.probe_indices.is_empty() {
        vec![0u32]
    } else {
        ibl.lookup_grid
            .probe_indices
            .iter()
            .map(|&i| u32::from(i))
            .collect()
    };
    let probe_indices_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("map-ibl-probe-indices"),
        contents: bytemuck::cast_slice(&probe_indices),
        usage: wgpu::BufferUsages::STORAGE,
    });

    // Pack OBB probes + SH normalization into storage buffer
    let gpu_probes: Vec<GpuReflectionProbe> = ibl
        .probes
        .iter()
        .map(|pr| {
            let inv_fade = [
                if pr.edge_fade[0] > 1e-4 {
                    1.0 / pr.edge_fade[0]
                } else {
                    1e6
                },
                if pr.edge_fade[1] > 1e-4 {
                    1.0 / pr.edge_fade[1]
                } else {
                    1e6
                },
                if pr.edge_fade[2] > 1e-4 {
                    1.0 / pr.edge_fade[2]
                } else {
                    1e6
                },
            ];
            let is_identity = (pr.rows[0][0] - 1.0).abs() < 1e-4
                && pr.rows[0][1].abs() < 1e-4
                && pr.rows[0][2].abs() < 1e-4
                && pr.rows[1][0].abs() < 1e-4
                && (pr.rows[1][1] - 1.0).abs() < 1e-4
                && pr.rows[1][2].abs() < 1e-4
                && pr.rows[2][0].abs() < 1e-4
                && pr.rows[2][1].abs() < 1e-4
                && (pr.rows[2][2] - 1.0).abs() < 1e-4;

            let (row0, row1, row2, mins, maxs, proj_mins, proj_maxs, slice_enc) = if is_identity {
                let mins = [
                    pr.origin[0] + pr.mins[0],
                    pr.origin[1] + pr.mins[1],
                    pr.origin[2] + pr.mins[2],
                ];
                let maxs = [
                    pr.origin[0] + pr.maxs[0],
                    pr.origin[1] + pr.maxs[1],
                    pr.origin[2] + pr.maxs[2],
                ];
                let pmins = [
                    pr.origin[0] + pr.projection_mins[0],
                    pr.origin[1] + pr.projection_mins[1],
                    pr.origin[2] + pr.projection_mins[2],
                ];
                let pmaxs = [
                    pr.origin[0] + pr.projection_maxs[0],
                    pr.origin[1] + pr.projection_maxs[1],
                    pr.origin[2] + pr.projection_maxs[2],
                ];
                (
                    [pr.origin[0], pr.origin[1], pr.origin[2], 0.0],
                    [inv_fade[0], inv_fade[1], inv_fade[2], 0.0],
                    [0.0; 4],
                    mins,
                    maxs,
                    pmins,
                    pmaxs,
                    -(f32::from(pr.slice) + 1.0),
                )
            } else {
                // OBB inverse: local = rows * (world - origin) = rows * world - rows * origin
                let r0 = pr.rows[0];
                let r1 = pr.rows[1];
                let r2 = pr.rows[2];
                let t0 = -(r0[0] * pr.origin[0] + r0[1] * pr.origin[1] + r0[2] * pr.origin[2]);
                let t1 = -(r1[0] * pr.origin[0] + r1[1] * pr.origin[1] + r1[2] * pr.origin[2]);
                let t2 = -(r2[0] * pr.origin[0] + r2[1] * pr.origin[1] + r2[2] * pr.origin[2]);
                (
                    [r0[0], r0[1], r0[2], t0],
                    [r1[0], r1[1], r1[2], t1],
                    [r2[0], r2[1], r2[2], t2],
                    pr.mins,
                    pr.maxs,
                    pr.projection_mins,
                    pr.projection_maxs,
                    f32::from(pr.slice),
                )
            };

            GpuReflectionProbe {
                row0,
                row1,
                row2,
                mins_slice: [mins[0], mins[1], mins[2], slice_enc],
                maxs_fade0: [maxs[0], maxs[1], maxs[2], inv_fade[0]],
                proj_mins_fade1: [proj_mins[0], proj_mins[1], proj_mins[2], inv_fade[1]],
                proj_maxs_fade2: [proj_maxs[0], proj_maxs[1], proj_maxs[2], inv_fade[2]],
                normalization: pr.normalization.unwrap_or([0.0; 4]),
            }
        })
        .collect();

    let probes_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("map-ibl-probes-ssbo"),
        contents: bytemuck::cast_slice(&gpu_probes),
        usage: wgpu::BufferUsages::STORAGE,
    });

    (
        atlas.create_view(&wgpu::TextureViewDescriptor::default()),
        grid.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D3),
            ..Default::default()
        }),
        probe_indices_buf,
        probes_buf,
        IblMeta {
            has_ibl: true,
            origin: ibl.lookup_grid.origin,
            cell_size: ibl.lookup_grid.cell_size,
            dims: [gx, gy, gz],
            columns: ibl.columns.max(1),
            max_mip: (mip_count.saturating_sub(1)) as f32,
            probe_count: gpu_probes.len(),
        },
    )
}

pub(super) fn upload_brdf_lut(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    lut: Option<&NativeBrdfLut>,
) -> (wgpu::TextureView, bool) {
    if let Some(lut) = lut {
        let expected = (lut.edge * lut.edge * 4) as usize;
        if lut.edge >= 2 && lut.data.len() >= expected {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("map-brdf-lut-rg16f"),
                size: wgpu::Extent3d {
                    width: lut.edge,
                    height: lut.edge,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rg16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            queue.write_texture(
                tex.as_image_copy(),
                &lut.data[..expected],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(lut.edge * 4),
                    rows_per_image: Some(lut.edge),
                },
                wgpu::Extent3d {
                    width: lut.edge,
                    height: lut.edge,
                    depth_or_array_layers: 1,
                },
            );
            return (
                tex.create_view(&wgpu::TextureViewDescriptor::default()),
                true,
            );
        }
    }

    // 1x1 RG16F fallback
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("map-brdf-fallback"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rg16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let zero_rg16 = [0u8; 4];
    queue.write_texture(
        tex.as_image_copy(),
        &zero_rg16,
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
    (
        tex.create_view(&wgpu::TextureViewDescriptor::default()),
        false,
    )
}

pub(super) fn upload_bc6h_cube(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    bd: &NativeBackdrop,
    has_bc: bool,
) -> Option<wgpu::TextureView> {
    if !has_bc || bd.levels.is_empty() || bd.size < 4 || !bd.size.is_multiple_of(4) {
        return None;
    }
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("fog-backdrop-cube"),
        size: wgpu::Extent3d {
            width: bd.size,
            height: bd.size,
            depth_or_array_layers: 6,
        },
        mip_level_count: bd.levels.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bc6hRgbUfloat,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::Cube),
    });
    for (level, data) in bd.levels.iter().enumerate() {
        let edge = (bd.size >> level).max(1);
        let blocks = edge.div_ceil(4);
        let bpr = blocks * 16;
        let face_bytes = (bpr * blocks) as usize;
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
                    bytes_per_row: Some(bpr),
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
