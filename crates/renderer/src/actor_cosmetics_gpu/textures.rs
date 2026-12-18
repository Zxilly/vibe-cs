//! GPU texture upload helpers for split-sum BRDF LUT and weapon sticker texture arrays.

use vibe_cs_source_assets::{
    Encoding, NativeBrdfLut, NativeModelRole, NativeSkinnedModel, NativeStickerFinish,
    NativeStickerFinishKind, NativeTexture,
};

use super::MAX_STICKER_FINISHES;
pub(super) fn upload_actor_brdf_lut(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    lut: Option<&NativeBrdfLut>,
) -> (wgpu::TextureView, bool) {
    if let Some(lut) = lut {
        let expected = (lut.edge * lut.edge * 4) as usize;
        if lut.edge >= 2 && lut.data.len() >= expected {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("actor-brdf-lut-rg16f"),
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

    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("actor-brdf-fallback"),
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
    // Half-float (0.0, 1.0) = [0x0000, 0x3C00]
    let fallback_rg: [u16; 2] = [0x0000, 0x3C00];
    queue.write_texture(
        tex.as_image_copy(),
        bytemuck::cast_slice(&fallback_rg),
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

// ---------------------------------------------------------------------------
// Internal geometry, sticker array, and eye helpers
// ---------------------------------------------------------------------------

pub(super) struct StickerArrayUpload {
    pub(super) data_view: wgpu::TextureView,
    pub(super) color_view: wgpu::TextureView,
    pub(super) proj_size: [u32; 2],
    pub(super) count: u32,
    pub(super) levels: [[f32; 4]; MAX_STICKER_FINISHES],
    pub(super) meta: [[f32; 4]; MAX_STICKER_FINISHES],
    pub(super) extra: [[f32; 4]; MAX_STICKER_FINISHES],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct StickerFinishGpuRow {
    pub(super) levels: [f32; 4],
    pub(super) meta: [f32; 4],
    pub(super) extra: [f32; 4],
}

/// Packs one typed [`NativeStickerFinish`] into the exact `actor_pbr.wgsl` uniform lanes.
pub(super) fn pack_sticker_finish_gpu(
    finish: &NativeStickerFinish,
    role: NativeModelRole,
    primary_size: [u32; 2],
    color_size: [u32; 2],
    flake_layer: usize,
) -> StickerFinishGpuRow {
    match finish.kind {
        NativeStickerFinishKind::Holo {
            levels,
            boost_factor,
            clamp_spectrum,
            ..
        } => {
            let inv_bf = if boost_factor.abs() > 1e-6 {
                1.0 / boost_factor
            } else {
                0.0
            };
            StickerFinishGpuRow {
                levels: [levels[0], levels[1], levels[2], finish.sfx_boost],
                meta: [
                    primary_size[0] as f32,
                    primary_size[1] as f32,
                    inv_bf,
                    f32::from(u8::from(clamp_spectrum)),
                ],
                extra: [0.0, 0.0, primary_size[0] as f32, primary_size[1] as f32],
            }
        }
        NativeStickerFinishKind::Glitter {
            albedo_levels,
            glitter_scale,
            automatic_pbr,
            ..
        } => {
            let role_scale = if role == NativeModelRole::FirstPerson {
                1.0
            } else {
                0.5
            };
            StickerFinishGpuRow {
                levels: [
                    albedo_levels[0],
                    albedo_levels[1],
                    albedo_levels[2],
                    finish.sfx_boost,
                ],
                meta: [
                    primary_size[0] as f32,
                    primary_size[1] as f32,
                    role_scale * glitter_scale,
                    f32::from(u8::from(automatic_pbr)),
                ],
                extra: [
                    1.0,
                    flake_layer as f32,
                    color_size[0] as f32,
                    color_size[1] as f32,
                ],
            }
        }
    }
}

pub(super) fn upload_sticker_arrays(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    model: &NativeSkinnedModel,
    finishes: &[NativeStickerFinish],
) -> Option<StickerArrayUpload> {
    if finishes.is_empty() {
        return None;
    }
    let finish_count = finishes.len().min(MAX_STICKER_FINISHES);
    let get_rgba = |idx: usize| -> Option<&NativeTexture> {
        let t = model.textures.get(idx)?;
        (t.encoding == Encoding::Rgba8 && !t.mips.is_empty()).then_some(t)
    };

    let mut projections: Vec<&NativeTexture> = Vec::with_capacity(finish_count);
    let mut flakes: Vec<&NativeTexture> = Vec::new();
    let mut colors: Vec<&NativeTexture> = Vec::with_capacity(finish_count);

    let mut levels = [[0.0f32; 4]; MAX_STICKER_FINISHES];
    let mut meta = [[0.0f32; 4]; MAX_STICKER_FINISHES];
    let mut extra = [[0.0f32; 4]; MAX_STICKER_FINISHES];

    for (row, finish) in finishes.iter().take(finish_count).enumerate() {
        let proj = get_rgba(finish.projection_texture)?;
        projections.push(proj);
        let packed = match finish.kind {
            NativeStickerFinishKind::Holo {
                spectrum_texture, ..
            } => {
                let spectrum = get_rgba(spectrum_texture)?;
                let s_mip = &spectrum.mips[0];
                colors.push(spectrum);
                pack_sticker_finish_gpu(
                    finish,
                    model.role,
                    [s_mip.width, s_mip.height],
                    [s_mip.width, s_mip.height],
                    0,
                )
            }
            NativeStickerFinishKind::Glitter {
                flake_normal_texture,
                color_texture,
                ..
            } => {
                let flake = get_rgba(flake_normal_texture)?;
                let color = get_rgba(color_texture)?;
                let f_mip = &flake.mips[0];
                let c_mip = &color.mips[0];
                let flake_layer = finish_count + flakes.len();
                flakes.push(flake);
                colors.push(color);
                pack_sticker_finish_gpu(
                    finish,
                    model.role,
                    [f_mip.width, f_mip.height],
                    [c_mip.width, c_mip.height],
                    flake_layer,
                )
            }
        };
        levels[row] = packed.levels;
        meta[row] = packed.meta;
        extra[row] = packed.extra;
    }

    let proj_size = [projections[0].mips[0].width, projections[0].mips[0].height];
    let mut data_layers = projections;
    data_layers.extend(flakes);
    let data_view = upload_rgba_texture_array(device, queue, &data_layers, false)?;
    let color_view = upload_rgba_texture_array(device, queue, &colors, true)?;

    Some(StickerArrayUpload {
        data_view,
        color_view,
        proj_size,
        count: finish_count as u32,
        levels,
        meta,
        extra,
    })
}

fn upload_rgba_texture_array(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layers: &[&NativeTexture],
    srgb: bool,
) -> Option<wgpu::TextureView> {
    if layers.is_empty() {
        return None;
    }
    let width = layers.iter().map(|l| l.mips[0].width).max()?.max(1);
    let height = layers.iter().map(|l| l.mips[0].height).max()?.max(1);
    let layer_count = layers.len() as u32;
    let format = if srgb {
        wgpu::TextureFormat::Rgba8UnormSrgb
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    };
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("sticker-finish-array"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: layer_count,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
    });

    let mut tiled = vec![0u8; (width * height * 4) as usize];
    for (idx, layer) in layers.iter().enumerate() {
        let mip = &layer.mips[0];
        let lw = mip.width.max(1) as usize;
        let lh = mip.height.max(1) as usize;
        let w = width as usize;
        let h = height as usize;
        for y in 0..h {
            let src_row = (y % lh) * lw * 4;
            let dst_row = y * w * 4;
            let mut x = 0usize;
            while x < w {
                let copy_px = lw.min(w - x);
                let byte_len = copy_px * 4;
                if src_row + byte_len <= mip.data.len() {
                    tiled[dst_row + x * 4..dst_row + x * 4 + byte_len]
                        .copy_from_slice(&mip.data[src_row..src_row + byte_len]);
                }
                x += lw;
            }
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: idx as u32,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &tiled,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }

    Some(tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    }))
}

pub(super) fn create_fallback_2d_array(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("fallback-2d-array"),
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
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
    });
    queue.write_texture(
        tex.as_image_copy(),
        &[0u8, 0, 0, 0],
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
    tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    })
}
