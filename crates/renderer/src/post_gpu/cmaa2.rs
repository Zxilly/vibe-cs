//! CMAA2-style post-tonemap anti-aliasing (`shaders/cmaa2.wgsl`).
//!
//! Runs after the composite on the 1x MSAA path without DLSS / FSR 3 temporal AA (see
//! [`crate::engine::RenderQuality::cmaa2_active`]): the composite renders into a cached
//! output-format source texture, then one full-screen pass writes the anti-aliased frame to the
//! real output. When inactive the composite writes straight to the output and nothing is allocated.

struct Cmaa2Source {
    width: u32,
    height: u32,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

pub(super) struct Cmaa2Pass {
    format: wgpu::TextureFormat,
    bgl: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    source: Option<Cmaa2Source>,
}

impl Cmaa2Pass {
    pub(super) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cmaa2-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/cmaa2.wgsl").into()),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cmaa2-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cmaa2-pl"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cmaa2-pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_cmaa2"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(format.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self {
            format,
            bgl,
            pipeline,
            source: None,
        }
    }

    /// Composite render target that CMAA2 reads; (re)allocated only when the output size changes.
    pub(super) fn source_view(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> wgpu::TextureView {
        let stale = self
            .source
            .as_ref()
            .is_none_or(|s| s.width != width || s.height != height);
        if stale {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("cmaa2-source"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("cmaa2-bg"),
                layout: &self.bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                }],
            });
            self.source = Some(Cmaa2Source {
                width,
                height,
                view,
                bind_group,
            });
        }
        self.source.as_ref().expect("cmaa2 source").view.clone()
    }

    /// Anti-aliases the source written by the composite into `output_view`.
    pub(super) fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output_view: &wgpu::TextureView,
    ) {
        let Some(source) = &self.source else { return };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("cmaa2-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &source.bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
#[path = "tests_cmaa2.rs"]
mod tests;
