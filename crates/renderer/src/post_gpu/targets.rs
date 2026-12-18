use crate::{gpu::GpuContext, pipelines::HDR_FORMAT};

use super::{BLOOM_BASE_DIVISOR, BLOOM_MIP_COUNT, PostProcessStack};

pub(super) struct TexturePair {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) tex: wgpu::Texture,
    pub(super) view: wgpu::TextureView,
}

impl TexturePair {
    pub(super) fn resized<'a>(
        slot: &'a mut Option<Self>,
        device: &wgpu::Device,
        label: &str,
        size: (u32, u32),
        format: wgpu::TextureFormat,
    ) -> &'a wgpu::TextureView {
        if slot.as_ref().is_none_or(|t| (t.width, t.height) != size) {
            *slot = Some(Self::new(device, label, size.0, size.1, format));
        }
        &slot.as_ref().expect("effect target").view
    }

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
    pub(super) bloom_mips: [BloomMipTargets; BLOOM_MIP_COUNT],
    pub(super) spatial_source: Option<TexturePair>,
    pub(super) fsr_easu: Option<TexturePair>,
    pub(super) dlss_rcas: Option<TexturePair>,
    /// Cached internal bind groups rebuilt only on viewport resize (avoids 19 VkDescriptorSet allocs/frame).
    pub(super) expo_adapt_bgs: [wgpu::BindGroup; 2],
    pub(super) bloom_down_bgs: [wgpu::BindGroup; BLOOM_MIP_COUNT - 1],
    pub(super) bloom_blur_h_bgs: [wgpu::BindGroup; BLOOM_MIP_COUNT],
    pub(super) bloom_blur_v_bgs: [wgpu::BindGroup; BLOOM_MIP_COUNT],
    pub(super) bloom_up_bgs: [wgpu::BindGroup; BLOOM_MIP_COUNT - 1],
    /// Cached external-view bind groups (rebuilt only when referenced TextureViews or flags change).
    pub(super) expo_hist_bg_cache: Option<(wgpu::TextureView, wgpu::BindGroup)>,
    pub(super) bloom_thresh_bg_cache:
        [Option<(wgpu::TextureView, wgpu::TextureView, wgpu::BindGroup)>; 2],
    pub(super) comp_g0_bg_cache: Option<(wgpu::TextureView, wgpu::BindGroup)>,
    pub(super) comp_g1_bg_cache: [Option<(bool, wgpu::BindGroup)>; 2],
    pub(super) fsr1_easu_bg_cache: Option<(wgpu::TextureView, wgpu::BindGroup)>,
    pub(super) fsr1_rcas_bg_cache: Option<(wgpu::TextureView, wgpu::BindGroup)>,
    #[allow(clippy::type_complexity)]
    pub(super) fsr3_inputs_bg_cache: Option<(
        wgpu::TextureView,
        wgpu::TextureView,
        wgpu::TextureView,
        wgpu::TextureView,
        wgpu::BindGroup,
    )>,
    /// FSR 3 render-res motion vectors (`Rg16Float`), allocated lazily when temporal is active.
    pub(super) fsr3_motion: Option<TexturePair>,
    /// FSR 3 render-res reactive mask (`R8Unorm`), allocated lazily when temporal is active.
    pub(super) fsr3_reactive: Option<TexturePair>,
}

impl PostProcessStack {
    /// Allocates or resizes intermediate Bloom, Exposure, and FSR 1 offscreen targets.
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

    pub(super) fn ensure_targets_internal(
        &mut self,
        render_w: u32,
        render_h: u32,
        out_w: u32,
        out_h: u32,
    ) {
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
        let bloom_mips = std::array::from_fn(|level| {
            let div = BLOOM_BASE_DIVISOR << level;
            let mw = (rw / div).max(1);
            let mh = (rh / div).max(1);
            BloomMipTargets {
                image: TexturePair::new(
                    device,
                    &format!("post-bloom-mip-{level}"),
                    mw,
                    mh,
                    HDR_FORMAT,
                ),
                scratch: TexturePair::new(
                    device,
                    &format!("post-bloom-scratch-{level}"),
                    mw,
                    mh,
                    HDR_FORMAT,
                ),
            }
        });

        let expo_adapt_bgs = std::array::from_fn(|src_idx| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("expo-adapt-bg"),
                layout: &self.expo_adapt_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.expo_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: self.expo_hist_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: self.expo_target_history.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(
                            &self.expo_history[src_idx].view,
                        ),
                    },
                ],
            })
        });
        let bloom_down_bgs = std::array::from_fn(|idx| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("bloom-down-bg"),
                layout: &self.bloom_filter_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.bloom_down_bufs[idx].as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&bloom_mips[idx].image.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&self.fallback_black_hdr.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::Sampler(&self.linear_clamp),
                    },
                ],
            })
        });
        let bloom_blur_h_bgs = std::array::from_fn(|level| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("bloom-blur-h-bg"),
                layout: &self.bloom_filter_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.bloom_blur_h_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&bloom_mips[level].image.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&self.fallback_black_hdr.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::Sampler(&self.linear_clamp),
                    },
                ],
            })
        });
        let bloom_blur_v_bgs = std::array::from_fn(|level| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("bloom-blur-v-bg"),
                layout: &self.bloom_filter_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.bloom_blur_v_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(
                            &bloom_mips[level].scratch.view,
                        ),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&self.fallback_black_hdr.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::Sampler(&self.linear_clamp),
                    },
                ],
            })
        });
        let first_up = BLOOM_MIP_COUNT - 2;
        let bloom_up_bgs = std::array::from_fn(|level| {
            let src_view = if level == first_up {
                &bloom_mips[BLOOM_MIP_COUNT - 1].image.view
            } else {
                &bloom_mips[level + 1].scratch.view
            };
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("bloom-up-bg"),
                layout: &self.bloom_filter_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.bloom_up_bufs[level].as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(src_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&bloom_mips[level].image.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::Sampler(&self.linear_clamp),
                    },
                ],
            })
        });

        self.targets = Some(PostTargets {
            render_w: rw,
            render_h: rh,
            out_w: ow,
            out_h: oh,
            bloom_mips,
            spatial_source: None,
            fsr_easu: None,
            dlss_rcas: None,
            expo_adapt_bgs,
            bloom_down_bgs,
            bloom_blur_h_bgs,
            bloom_blur_v_bgs,
            bloom_up_bgs,
            expo_hist_bg_cache: None,
            bloom_thresh_bg_cache: [None, None],
            comp_g0_bg_cache: None,
            comp_g1_bg_cache: [None, None],
            fsr1_easu_bg_cache: None,
            fsr1_rcas_bg_cache: None,
            fsr3_inputs_bg_cache: None,
            fsr3_motion: None,
            fsr3_reactive: None,
        });
    }
}

pub(super) fn create_init_r32f(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    value: f32,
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

pub(super) fn create_init_depth_one(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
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
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("post-fallback-vm-depth-init"),
    });
    drop(enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("post-fallback-vm-depth-clear"),
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(1.0),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    }));
    queue.submit([enc.finish()]);
    TexturePair {
        width: 1,
        height: 1,
        tex,
        view,
    }
}
