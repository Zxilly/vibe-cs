//! Depth copy and MSAA depth-resolve fullscreen pipelines for water refraction and soft VFX.

use super::types::{DEPTH_FORMAT, OPAQUE_DEPTH_COPY_FORMAT};

const DEPTH_COPY_WGSL_BODY: &str = r"
struct VsOut {
    @builtin(position) pos: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    let x = f32((vid << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(vid & 2u) * 2.0 - 1.0;
    var out: VsOut;
    out.pos = vec4<f32>(x, -y, 0.0, 1.0);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) f32 {
    let pix = vec2<i32>(in.pos.xy);
    return load_src_depth(pix);
}
";

const DEPTH_RESOLVE_MSAA_WGSL: &str = r"
@group(0) @binding(0) var src_depth: texture_depth_multisampled_2d;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    let x = f32((vid << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(vid & 2u) * 2.0 - 1.0;
    var out: VsOut;
    out.pos = vec4<f32>(x, -y, 0.0, 1.0);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @builtin(frag_depth) f32 {
    let pix = vec2<i32>(in.pos.xy);
    return textureLoad(src_depth, pix, 0);
}
";

pub(super) fn create_depth_copy_pipeline(
    device: &wgpu::Device,
    cache: Option<&wgpu::PipelineCache>,
    label: &str,
    multisampled: bool,
) -> (wgpu::BindGroupLayout, wgpu::RenderPipeline) {
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled,
            },
            count: None,
        }],
    });
    let src = if multisampled {
        format!(
            "@group(0) @binding(0) var src_depth: texture_depth_multisampled_2d;\n\
             fn load_src_depth(pix: vec2<i32>) -> f32 {{ return textureLoad(src_depth, pix, 0); }}\n\
             {DEPTH_COPY_WGSL_BODY}"
        )
    } else {
        format!(
            "@group(0) @binding(0) var src_depth: texture_depth_2d;\n\
             fn load_src_depth(pix: vec2<i32>) -> f32 {{ return textureLoad(src_depth, pix, 0); }}\n\
             {DEPTH_COPY_WGSL_BODY}"
        )
    };
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(src.into()),
    });
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let pipe = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&pl),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: OPAQUE_DEPTH_COPY_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache,
    });
    (bgl, pipe)
}

pub(super) fn create_depth_resolve_msaa_pipeline(
    device: &wgpu::Device,
    cache: Option<&wgpu::PipelineCache>,
    depth_copy_msaa_bgl: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let depth_resolve_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("depth-resolve-msaa-shader"),
        source: wgpu::ShaderSource::Wgsl(DEPTH_RESOLVE_MSAA_WGSL.into()),
    });
    let depth_resolve_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("depth-resolve-msaa-pl"),
        bind_group_layouts: &[Some(depth_copy_msaa_bgl)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("depth-resolve-msaa"),
        layout: Some(&depth_resolve_pl),
        vertex: wgpu::VertexState {
            module: &depth_resolve_shader,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &depth_resolve_shader,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache,
    })
}
