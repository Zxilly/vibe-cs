use super::{
    Fsr1Uniforms, PostProcessInputs, PostProcessStack, TexturePair, pass_helpers::run_fs_pass,
};
use crate::pipelines::HDR_FORMAT;

// core fsr_upscale PS 0c6cda0a, S_RCAS (static 2): no reversible HDR
// compression, four-neighbor extrema and one reciprocal refinement.
pub(super) const DISPLAY_RCAS: &str = r"
@fragment
fn fs_display_rcas(in: VsOut) -> @location(0) vec4f {
    let p = vec2i(in.pos.xy);
    let n = textureLoad(input_tex, p + vec2i(0, -1), 0).rgb;
    let w = textureLoad(input_tex, p + vec2i(-1, 0), 0).rgb;
    let e = textureLoad(input_tex, p + vec2i(1, 0), 0).rgb;
    let s = textureLoad(input_tex, p + vec2i(0, 1), 0).rgb;
    let c = textureLoad(input_tex, p, 0).rgb;
    let lo = min(min(n, w), min(e, s));
    let hi = max(max(n, w), max(e, s));
    // On flat black/white channels only one bound is defined.
    let dark = select(vec3f(-0.25), -lo * (0.25 / hi), hi != vec3f(0.0));
    let light = select(vec3f(-0.25), (1.0 - hi) / (4.0 * lo - 4.0), lo != vec3f(1.0));
    let limit = max(dark, light);
    let lobe = clamp(max(limit.x, max(limit.y, limit.z)), -0.1875, 0.0) * fsr.params.x;
    let denom = 4.0 * lobe + 1.0;
    let estimate = bitcast<f32>(2129764351u - bitcast<u32>(denom));
    let inverse = estimate * (2.0 - estimate * denom);
    return vec4f((lobe * (n + w + s + e) + c) * inverse, 1.0);
}
";

fn source_group<'a>(
    cache: &'a mut Option<(wgpu::TextureView, wgpu::BindGroup)>,
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    params: &wgpu::Buffer,
    source: &wgpu::TextureView,
) -> &'a wgpu::BindGroup {
    if cache.as_ref().is_none_or(|(v, _)| v != source) {
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fsr1-source"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(source),
                },
            ],
        });
        *cache = Some((source.clone(), bg));
    }
    &cache.as_ref().expect("source group").1
}

impl PostProcessStack {
    // Called only on temporal dispatch failure. Invalidate the skipped history;
    // the stack handles spatial filtering after grading this unscaled HDR view.
    pub(super) fn run_fsr1_pass(
        &mut self,
        _encoder: &mut wgpu::CommandEncoder,
        _queue: &wgpu::Queue,
        inputs: &PostProcessInputs<'_>,
    ) -> wgpu::TextureView {
        self.fsr3_force_reset = true;
        inputs.hdr_view.clone()
    }

    pub(super) fn needs_spatial(&self, inputs: &PostProcessInputs<'_>) -> bool {
        let t = self.targets.as_ref().expect("targets initialized");
        (t.render_w, t.render_h) != (t.out_w, t.out_h) || inputs.quality.fsr_sharpness > 0.0
    }

    pub(super) fn spatial_source(&mut self) -> wgpu::TextureView {
        let t = self.targets.as_mut().expect("targets initialized");
        t.spatial_source
            .get_or_insert_with(|| {
                TexturePair::new(
                    &self.device,
                    "post-graded",
                    t.render_w,
                    t.render_h,
                    self.output_format,
                )
            })
            .view
            .clone()
    }

    pub(super) fn encode_spatial(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        inputs: &PostProcessInputs<'_>,
        graded: &wgpu::TextureView,
        output: &wgpu::TextureView,
    ) {
        let t = self.targets.as_mut().expect("targets initialized");
        let sharpness = inputs.quality.fsr_sharpness.clamp(0.0, 1.0);
        // Keep the renderer's normalized slider -> stops mapping. 11fd3f1..412
        // supplies exp2(-stops) to the display shader, not a packed-color flag.
        let stops = (1.0 - sharpness) * 2.0;
        let u = Fsr1Uniforms {
            params: [(-stops).exp2(), 0.0, 0.0, 0.0],
        };
        queue.write_buffer(&self.fsr1_buf, 0, bytemuck::bytes_of(&u));
        let group = |cache, src: &wgpu::TextureView| {
            source_group(cache, &self.device, &self.fsr1_bgl, &self.fsr1_buf, src)
        };
        let mut source = graded;
        if (t.render_w, t.render_h) != (t.out_w, t.out_h) {
            let dest = if sharpness > 0.0 {
                &t.fsr_easu
                    .get_or_insert_with(|| {
                        TexturePair::new(
                            &self.device,
                            "post-fsr-easu",
                            t.out_w,
                            t.out_h,
                            self.output_format,
                        )
                    })
                    .view
            } else {
                output
            };
            run_fs_pass(
                encoder,
                "fsr1-easu",
                dest,
                &self.fsr1_easu_pipe,
                &[group(&mut t.fsr1_easu_bg_cache, graded)],
            );
            source = dest;
        }
        if sharpness > 0.0 {
            run_fs_pass(
                encoder,
                "display-rcas",
                output,
                &self.display_rcas_pipe,
                &[group(&mut t.fsr1_rcas_bg_cache, source)],
            );
        }
    }

    /// DLSS-only sharpening remains in linear HDR before composite.
    pub(super) fn run_rcas_only(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        source_view: &wgpu::TextureView,
        sharpness: f32,
    ) -> wgpu::TextureView {
        let sharpness = sharpness.clamp(0.0, 1.0);
        if sharpness <= 0.01 {
            return source_view.clone();
        }
        let t = self.targets.as_mut().expect("targets initialized");
        let u = Fsr1Uniforms {
            params: [sharpness, 0.0, 0.0, 0.0],
        };
        queue.write_buffer(&self.fsr1_buf, 0, bytemuck::bytes_of(&u));
        let bg = source_group(
            &mut t.fsr1_rcas_bg_cache,
            &self.device,
            &self.fsr1_bgl,
            &self.fsr1_buf,
            source_view,
        );
        let dest = t.dlss_rcas.get_or_insert_with(|| {
            TexturePair::new(&self.device, "dlss-rcas", t.out_w, t.out_h, HDR_FORMAT)
        });
        run_fs_pass(
            encoder,
            "dlss-rcas",
            &dest.view,
            &self.fsr1_rcas_pipe,
            &[bg],
        );
        dest.view.clone()
    }
}
