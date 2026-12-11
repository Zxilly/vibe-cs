//! Shared map batch-list draw helper: binds the shared groups and mega VB/IB once per list.

use crate::{
    map_gpu::{DrawBucket, GpuBatch, is_opaque_or_cutout_bucket},
    map_lighting_gpu::{BatchVisibilityResult, ExtendedDrawBucket, MapFullSampledPipelines},
};

use super::render_pass::BatchFilter;

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_extended_batch_list<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    pipelines: &'a MapFullSampledPipelines,
    frame_bg: &'a wgpu::BindGroup,
    // Frame group with the opaque scene copy (`opaque_flags.x = 1`) for `Glass` refraction.
    glass_frame_bg: Option<&'a wgpu::BindGroup>,
    lighting_bg: &'a wgpu::BindGroup,
    shadow_bg: &'a wgpu::BindGroup,
    batches: &'a [GpuBatch],
    visibility: Option<&'a [BatchVisibilityResult]>,
    filter: BatchFilter,
) {
    let mut current_pipeline = None;
    let mut shared_groups_bound = false;
    let mut bound_frame: Option<&wgpu::BindGroup> = None;
    let mut bound_vb: Option<&wgpu::Buffer> = None;
    let mut bound_ib: Option<&wgpu::Buffer> = None;
    for batch in batches {
        let bucket = batch.material.bucket;
        let include = match filter {
            BatchFilter::All => true,
            BatchFilter::OpaqueDepthPrepass => {
                // A2C cutouts drop MSAA samples by coverage in the colour pass; a coverage-less
                // prepass would leave those samples at prepass depth with clear colour, so they
                // write their own depth in the (depth-writing) A2C colour pipelines instead.
                !batch.overlay
                    && is_opaque_or_cutout_bucket(bucket)
                    && !matches!(bucket, ExtendedDrawBucket::CutoutA2CFront | ExtendedDrawBucket::CutoutA2CDouble)
            }
            BatchFilter::OpaqueAndCutout | BatchFilter::OpaqueAndCutoutPrepassed => {
                is_opaque_or_cutout_bucket(bucket)
            }
            BatchFilter::WaterOnly => bucket == ExtendedDrawBucket::Water,
            BatchFilter::TransparentNonWater => {
                !is_opaque_or_cutout_bucket(bucket) && bucket != ExtendedDrawBucket::Water
            }
        };
        if !include {
            continue;
        }
        let vis_entry = visibility.and_then(|v| v.get(batch.batch_index));
        if let Some(vis) = vis_entry
            && (!vis.visible || vis.index_ranges.is_empty())
        {
            continue;
        }

        let pipeline_key = (bucket, batch.overlay && filter != BatchFilter::OpaqueDepthPrepass);
        if current_pipeline != Some(pipeline_key) {
            let prepassed = filter == BatchFilter::OpaqueAndCutoutPrepassed;
            let pipeline = if filter == BatchFilter::OpaqueDepthPrepass {
                match bucket {
                    ExtendedDrawBucket::Standard(DrawBucket::OpaqueFront) => {
                        &pipelines.depth_prepass_front
                    }
                    ExtendedDrawBucket::Standard(DrawBucket::OpaqueDouble) => {
                        &pipelines.depth_prepass_double
                    }
                    ExtendedDrawBucket::Standard(DrawBucket::CutoutFront) => &pipelines.depth_prepass_cutout_front,
                    _ => &pipelines.depth_prepass_cutout_double,
                }
            } else {
                let (world, overlay) = match bucket {
                    ExtendedDrawBucket::Standard(DrawBucket::OpaqueFront) => (
                        if prepassed {
                            &pipelines.opaque_front_prepassed
                        } else {
                            &pipelines.opaque_front
                        },
                        &pipelines.overlay.opaque_front,
                    ),
                    ExtendedDrawBucket::Standard(DrawBucket::OpaqueDouble) => (
                        if prepassed {
                            &pipelines.opaque_double_prepassed
                        } else {
                            &pipelines.opaque_double
                        },
                        &pipelines.overlay.opaque_double,
                    ),
                    ExtendedDrawBucket::Standard(DrawBucket::CutoutFront) => {
                        (&pipelines.cutout_front, &pipelines.overlay.cutout_front)
                    }
                    ExtendedDrawBucket::Standard(DrawBucket::CutoutDouble) => {
                        (&pipelines.cutout_double, &pipelines.overlay.cutout_double)
                    }
                    ExtendedDrawBucket::CutoutA2CFront => (&pipelines.cutout_a2c_front, &pipelines.overlay.cutout_a2c_front),
                    ExtendedDrawBucket::CutoutA2CDouble => (&pipelines.cutout_a2c_double, &pipelines.overlay.cutout_a2c_double),
                    ExtendedDrawBucket::Water => (&pipelines.water, &pipelines.overlay.water),
                    ExtendedDrawBucket::Glass => (&pipelines.glass, &pipelines.overlay.glass),
                    ExtendedDrawBucket::Standard(DrawBucket::Blend) => (&pipelines.blend, &pipelines.overlay.blend),
                    ExtendedDrawBucket::Standard(DrawBucket::Additive) => (&pipelines.additive, &pipelines.overlay.additive),
                    ExtendedDrawBucket::Standard(DrawBucket::Multiply) => (&pipelines.multiply, &pipelines.overlay.multiply),
                    ExtendedDrawBucket::Standard(DrawBucket::Mod2x) => (&pipelines.mod2x, &pipelines.overlay.mod2x),
                };
                if batch.overlay { overlay } else { world }
            };
            pass.set_pipeline(pipeline);
            // Every map-full / depth-prepass pipeline shares the same layout for groups 0, 2 and 3.
            let want_frame = match (bucket, glass_frame_bg) {
                (ExtendedDrawBucket::Glass, Some(glass)) => glass,
                _ => frame_bg,
            };
            if !bound_frame.is_some_and(|bound| std::ptr::eq(bound, want_frame)) {
                pass.set_bind_group(0, want_frame, &[]);
                bound_frame = Some(want_frame);
            }
            if !shared_groups_bound {
                pass.set_bind_group(2, lighting_bg, &[]);
                pass.set_bind_group(3, shadow_bg, &[]);
                shared_groups_bound = true;
            }
            current_pipeline = Some(pipeline_key);
        }

        pass.set_bind_group(1, &batch.material.bind_group, &[]);
        if bound_vb != Some(&batch.vertex_buffer) {
            pass.set_vertex_buffer(0, batch.vertex_buffer.slice(..));
            bound_vb = Some(&batch.vertex_buffer);
        }
        if bound_ib != Some(&batch.index_buffer) {
            pass.set_index_buffer(batch.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            bound_ib = Some(&batch.index_buffer);
        }
        if let Some(vis) = vis_entry {
            for range in &vis.index_ranges {
                if range.end <= batch.index_count && range.start < range.end {
                    pass.draw_indexed(
                        (batch.first_index + range.start)..(batch.first_index + range.end),
                        batch.base_vertex,
                        0..1,
                    );
                }
            }
        } else {
            pass.draw_indexed(
                batch.first_index..batch.first_index + batch.index_count,
                batch.base_vertex,
                0..1,
            );
        }
    }
}
