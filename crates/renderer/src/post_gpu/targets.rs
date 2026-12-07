use crate::{gpu::GpuContext, pipelines::HDR_FORMAT};

use super::{BLOOM_BASE_DIVISOR, BLOOM_MIP_COUNT, EXPOSURE_TILE_SIZE, PostProcessStack};

pub(super) struct TexturePair {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) tex: wgpu::Texture,
    pub(super) view: wgpu::TextureView,
}

impl TexturePair {
    pub(super) fn new(
        device: &wgpu::Device,
        label: &str,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> Self {
        let w = width.max(1);
        let h = height.max(1);
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            width: w,
            height: h,
            tex,
            view,
        }
    }
}

pub(super) struct BloomMipTargets {
    pub(super) image: TexturePair,
    pub(super) scratch: TexturePair,
}

pub(super) struct PostTargets {
    pub(super) render_w: u32,
    pub(super) render_h: u32,
    pub(super) out_w: u32,
    pub(super) out_h: u32,
    pub(super) sao_vis: TexturePair,
    pub(super) sao_scratch: TexturePair,
    pub(super) bloom_mips: [BloomMipTargets; BLOOM_MIP_COUNT],
    pub(super) expo_tiles: TexturePair,
    pub(super) expo_groups: TexturePair,
    pub(super) fsr_easu: TexturePair,
    pub(super) fsr_rcas: TexturePair,
    /// FSR 3 render-res motion vectors (`Rg16Float`), allocated lazily when temporal is active.
    pub(super) fsr3_motion: Option<TexturePair>,
    /// FSR 3 render-res reactive mask (`R8Unorm`), allocated lazily when temporal is active.
    pub(super) fsr3_reactive: Option<TexturePair>,
}

impl PostProcessStack {
    /// Allocates or resizes intermediate SAO, Bloom, Exposure, and FSR 1 offscreen targets.
    pub fn ensure_targets(
        &mut self,
        _gpu: &GpuContext,
        render_w: u32,
        render_h: u32,
        out_w: u32,
        out_h: u32,
    ) {
        self.ensure_targets_internal(render_w, render_h, out_w, out_h);
    }

    pub(super) fn ensure_targets_internal(&mut self, render_w: u32, render_h: u32, out_w: u32, out_h: u32) {
        let rw = render_w.max(1);
        let rh = render_h.max(1);
        let ow = out_w.max(1);
        let oh = out_h.max(1);
        if let Some(t) = &self.targets
            && t.render_w == rw
            && t.render_h == rh
            && t.out_w == ow
            && t.out_h == oh
        {
            return;
        }
        let device = &self.device;
        let half_w = rw.div_ceil(2);
        let half_h = rh.div_ceil(2);
        let sao_vis = TexturePair::new(device, "post-sao-vis", half_w, half_h, wgpu::TextureFormat::Rg32Float);
        let sao_scratch = TexturePair::new(device, "post-sao-scratch", half_w, half_h, wgpu::TextureFormat::Rg32Float);

        let bloom_mips = std::array::from_fn(|level| {
            let div = BLOOM_BASE_DIVISOR << level;
            let mw = (rw / div).max(1);
            let mh = (rh / div).max(1);
            BloomMipTargets {
                image: TexturePair::new(device, &format!("post-bloom-mip-{level}"), mw, mh, HDR_FORMAT),
                scratch: TexturePair::new(device, &format!("post-bloom-scratch-{level}"), mw, mh, HDR_FORMAT),
            }
        });

        let tiles_w = rw.div_ceil(EXPOSURE_TILE_SIZE);
        let tiles_h = rh.div_ceil(EXPOSURE_TILE_SIZE);
        let groups_w = tiles_w.div_ceil(EXPOSURE_TILE_SIZE);
        let groups_h = tiles_h.div_ceil(EXPOSURE_TILE_SIZE);
        let expo_tiles = TexturePair::new(device, "post-expo-tiles", tiles_w, tiles_h, wgpu::TextureFormat::Rgba32Uint);
        let expo_groups = TexturePair::new(device, "post-expo-groups", groups_w, groups_h, wgpu::TextureFormat::Rgba32Uint);

        let fsr_easu = TexturePair::new(device, "post-fsr-easu", ow, oh, HDR_FORMAT);
        let fsr_rcas = TexturePair::new(device, "post-fsr-rcas", ow, oh, HDR_FORMAT);

        self.targets = Some(PostTargets {
            render_w: rw,
            render_h: rh,
            out_w: ow,
            out_h: oh,
            sao_vis,
            sao_scratch,
            bloom_mips,
            expo_tiles,
            expo_groups,
            fsr_easu,
            fsr_rcas,
            fsr3_motion: None,
            fsr3_reactive: None,
        });
    }
}

pub(super) fn create_init_r32f(device: &wgpu::Device, queue: &wgpu::Queue, label: &str, value: f32) -> TexturePair {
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
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        tex.as_image_copy(),
        bytemuck::bytes_of(&value),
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
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    TexturePair {
        width: 1,
        height: 1,
        tex,
        view,
    }
}

pub(super) fn create_init_rg32f(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    value: [f32; 2],
) -> TexturePair {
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
        format: wgpu::TextureFormat::Rg32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        tex.as_image_copy(),
        bytemuck::bytes_of(&value),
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
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    TexturePair {
        width: 1,
        height: 1,
        tex,
        view,
    }
}
