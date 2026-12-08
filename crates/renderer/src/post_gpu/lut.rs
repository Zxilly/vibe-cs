use vibe_cs_source_assets::NativeColorLut;

use crate::gpu::GpuContext;

use super::PostProcessStack;

pub(super) struct LutGpu {
    pub(super) size: u32,
    pub(super) _tex: wgpu::Texture,
    pub(super) view: wgpu::TextureView,
    pub(super) has_lut: bool,
}

impl PostProcessStack {
    pub fn upload_lut(&mut self, gpu: &GpuContext, lut: Option<&NativeColorLut>) {
        let Some(lut) = lut else {
            self.lut = create_identity_lut(&gpu.device, &gpu.queue);
            if let Some(t) = &mut self.targets {
                t.comp_g1_bg_cache = [None, None];
            }
            return;
        };
        let size = lut.size as u32;
        let expected = lut.size * lut.size * lut.size * 4;
        if size < 2 || lut.data.len() < expected {
            self.lut = create_identity_lut(&gpu.device, &gpu.queue);
            if let Some(t) = &mut self.targets {
                t.comp_g1_bg_cache = [None, None];
            }
            return;
        }
        let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("post-color-lut-3d"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: size,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        gpu.queue.write_texture(
            tex.as_image_copy(),
            &lut.data[..expected],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size * 4),
                rows_per_image: Some(size),
            },
            wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: size,
            },
        );
        let view = tex.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D3),
            ..Default::default()
        });
        self.lut = LutGpu {
            size,
            _tex: tex,
            view,
            has_lut: true,
        };
        if let Some(t) = &mut self.targets {
            t.comp_g1_bg_cache = [None, None];
        }
    }
}

pub(super) fn create_identity_lut(device: &wgpu::Device, queue: &wgpu::Queue) -> LutGpu {
    let size = 2u32;
    let mut data = Vec::with_capacity((size * size * size * 4) as usize);
    for b in 0..size {
        for g in 0..size {
            for r in 0..size {
                data.push((r * 255) as u8);
                data.push((g * 255) as u8);
                data.push((b * 255) as u8);
                data.push(255);
            }
        }
    }
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("post-identity-lut-3d"),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: size,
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
        &data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size * 4),
            rows_per_image: Some(size),
        },
        wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: size,
        },
    );
    let view = tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D3),
        ..Default::default()
    });
    LutGpu {
        size,
        _tex: tex,
        view,
        has_lut: false,
    }
}
