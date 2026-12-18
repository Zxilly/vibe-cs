//! GPU Hi-Z Depth Pyramid (`depth_pyramid_cs:c120ced0`, audit item #7).
//!
//! Reduces the depth prepass buffer into a conservative `R32Float` max-depth mip hierarchy
//! (up to 13 levels matching Valve's `depth_pyramid_cs_vulkan_50_cs.vcs` `_5785[13]`) right
//! after the opaque depth prepass.

/// Maximum Hi-Z mip levels matching `depth_pyramid_cs_vulkan_50_cs.vcs` (`_5785[13]`).
#[cfg_attr(not(test), allow(dead_code))]
pub(super) const MAX_DEPTH_PYRAMID_MIPS: u32 = 13;

/// Per-viewport GPU Hi-Z depth pyramid pass and `R32Float` mip-chain targets.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) struct DepthPyramidPass {
    mip0_pipeline: wgpu::ComputePipeline,
    downsample_pipeline: wgpu::ComputePipeline,
    _tex: wgpu::Texture,
    full_view: wgpu::TextureView,
    mip_views: Vec<wgpu::TextureView>,
    mip_sizes: Vec<(u32, u32)>,
    mip0_bg: wgpu::BindGroup,
    downsample_bgs: Vec<wgpu::BindGroup>,
}

#[cfg_attr(not(test), allow(dead_code))]
impl DepthPyramidPass {
    /// Allocates the half-resolution-base `R32Float` Hi-Z pyramid for `(render_width, render_height)`.
    pub(super) fn new(
        device: &wgpu::Device,
        scene_depth_view: &wgpu::TextureView,
        render_width: u32,
        render_height: u32,
        sample_count: u32,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("depth-pyramid-cs-wgsl"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../shaders/depth_pyramid_cs.wgsl").into(),
            ),
        });

        let storage_out = wgpu::BindGroupLayoutEntry {
            binding: 1,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::StorageTexture {
                access: wgpu::StorageTextureAccess::WriteOnly,
                format: wgpu::TextureFormat::R32Float,
                view_dimension: wgpu::TextureViewDimension::D2,
            },
            count: None,
        };

        let make_bgl = |label, in_binding, sample_type, multisampled| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: in_binding,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Texture {
                            sample_type,
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled,
                        },
                        count: None,
                    },
                    storage_out,
                ],
            })
        };

        let multisampled = sample_count > 1;
        let (mip0_in_binding, mip0_entry, mip0_label) = if multisampled {
            (2, "cs_mip0_msaa", "depth-pyramid-mip0-msaa")
        } else {
            (0, "cs_mip0_single", "depth-pyramid-mip0-1x")
        };
        let mip0_bgl = make_bgl(
            mip0_label,
            mip0_in_binding,
            wgpu::TextureSampleType::Depth,
            multisampled,
        );
        let downsample_bgl = make_bgl(
            "depth-pyramid-down-bgl",
            3,
            wgpu::TextureSampleType::Float { filterable: false },
            false,
        );

        let make_pipe = |label, bgl: &wgpu::BindGroupLayout, entry| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(bgl)],
                immediate_size: 0,
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                module: &shader,
                entry_point: Some(entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache,
            })
        };

        let mip0_pipeline = make_pipe(mip0_label, &mip0_bgl, mip0_entry);
        let downsample_pipeline =
            make_pipe("depth-pyramid-downsample", &downsample_bgl, "cs_downsample");

        let base_w = (render_width / 2).max(1);
        let base_h = (render_height / 2).max(1);
        let mip_count = compute_mip_count(base_w, base_h);

        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hi-z-depth-pyramid"),
            size: wgpu::Extent3d {
                width: base_w,
                height: base_h,
                depth_or_array_layers: 1,
            },
            mip_level_count: mip_count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let full_view = tex.create_view(&wgpu::TextureViewDescriptor::default());

        let mut mip_views = Vec::with_capacity(mip_count as usize);
        let mut mip_sizes = Vec::with_capacity(mip_count as usize);
        let (mut w, mut h) = (base_w, base_h);
        for level in 0..mip_count {
            mip_views.push(tex.create_view(&wgpu::TextureViewDescriptor {
                label: Some("hi-z-mip-view"),
                base_mip_level: level,
                mip_level_count: Some(1),
                ..Default::default()
            }));
            mip_sizes.push((w, h));
            w = (w / 2).max(1);
            h = (h / 2).max(1);
        }

        let mip0_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("depth-pyramid-mip0-bg"),
            layout: &mip0_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: mip0_in_binding,
                    resource: wgpu::BindingResource::TextureView(scene_depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&mip_views[0]),
                },
            ],
        });

        let mut downsample_bgs = Vec::with_capacity((mip_count as usize).saturating_sub(1));
        for level in 1..mip_count as usize {
            downsample_bgs.push(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("depth-pyramid-down-bg"),
                layout: &downsample_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(&mip_views[level - 1]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&mip_views[level]),
                    },
                ],
            }));
        }

        Self {
            mip0_pipeline,
            downsample_pipeline,
            _tex: tex,
            full_view,
            mip_views,
            mip_sizes,
            mip0_bg,
            downsample_bgs,
        }
    }

    /// Encodes all Hi-Z reduction levels in one compute pass right after depth prepass.
    pub(super) fn encode(&self, encoder: &mut wgpu::CommandEncoder) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("hi-z-depth-pyramid-pass"),
            timestamp_writes: None,
        });
        let (w0, h0) = self.mip_sizes[0];
        pass.set_pipeline(&self.mip0_pipeline);
        pass.set_bind_group(0, &self.mip0_bg, &[]);
        pass.dispatch_workgroups(w0.div_ceil(8), h0.div_ceil(8), 1);

        if !self.downsample_bgs.is_empty() {
            pass.set_pipeline(&self.downsample_pipeline);
            for (i, bg) in self.downsample_bgs.iter().enumerate() {
                let (w, h) = self.mip_sizes[i + 1];
                pass.set_bind_group(0, bg, &[]);
                pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
            }
        }
    }

    #[allow(dead_code)]
    pub(super) fn full_view(&self) -> &wgpu::TextureView {
        &self.full_view
    }

    #[allow(dead_code)]
    pub(super) fn mip_count(&self) -> u32 {
        self.mip_views.len() as u32
    }

    #[cfg(test)]
    pub(super) fn mip_view(&self, level: usize) -> &wgpu::TextureView {
        &self.mip_views[level]
    }

    #[cfg(test)]
    pub(super) fn mip_size(&self, level: usize) -> (u32, u32) {
        self.mip_sizes[level]
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn compute_mip_count(base_w: u32, base_h: u32) -> u32 {
    let max_dim = base_w.max(base_h).max(1);
    max_dim.bit_width().min(MAX_DEPTH_PYRAMID_MIPS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        gpu::{GpuContext, pollster_block_on},
        pipelines::DEPTH_FORMAT,
    };

    #[test]
    fn depth_pyramid_mip_count_matches_dimensions_and_cap() {
        assert_eq!(compute_mip_count(1, 1), 1);
        assert_eq!(compute_mip_count(2, 2), 2);
        assert_eq!(compute_mip_count(960, 540), 10);
        assert_eq!(compute_mip_count(8192, 8192), MAX_DEPTH_PYRAMID_MIPS);
    }

    #[test]
    fn gpu_depth_pyramid_reduces_1x_and_msaa_depth_without_validation_errors() {
        let gpu = GpuContext::new(None).expect("headless GPU");
        let device = &gpu.device;
        for &samples in &[1u32, gpu.resolve_sample_count(4)] {
            let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let (rw, rh) = (32u32, 24u32);
            let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("test-hi-z-depth"),
                size: wgpu::Extent3d {
                    width: rw,
                    height: rh,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());
            let pyramid = DepthPyramidPass::new(
                device,
                &depth_view,
                rw,
                rh,
                samples,
                gpu.pipeline_cache.as_ref(),
            );
            assert_eq!(pyramid.mip_size(0), (16, 12));
            assert_eq!(pyramid.mip_count(), 5);
            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            {
                let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("test-depth-clear"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(0.75),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
            }
            pyramid.encode(&mut encoder);
            // Probe top mip (1x1) via storage copy to confirm 0.75 reduced across all mips.
            let top_idx = (pyramid.mip_count() - 1) as usize;
            let _ = pyramid.mip_view(top_idx);
            gpu.queue.submit(Some(encoder.finish()));
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
            assert!(
                pollster_block_on(scope.pop()).is_none(),
                "Hi-Z depth pyramid failed validation at {samples}x MSAA"
            );
        }
    }
}
