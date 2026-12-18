//! Shared map batch-list draw helper: binds the shared groups and mega VB/IB once per list.
//!
//! Supports CS2 Render Graph item #14 (`csgo_static_overlay:36f91c8e`, `client.dll` RVAs
//! `0x11ded91` / `0x11f28d3`): static world overlays (`batch.overlay == true`) can be drawn
//! as a standalone pass after `#13` static opaque and before `#15` sky occluder.

use crate::{
    map_gpu::{DrawBucket, GpuBatch, is_opaque_or_cutout_bucket},
    map_lighting_gpu::{BatchVisibilityResult, ExtendedDrawBucket, MapFullSampledPipelines},
};

use super::render_pass::BatchFilter;

/// Returns whether a batch belongs to CS2's standalone `#14` static world overlay layer
/// (`csgo_static_overlay:36f91c8e`: `overlay = true`, `NoZPrepass = true`).
#[inline]
#[allow(dead_code)]
pub(crate) fn is_static_world_overlay_batch(batch: &GpuBatch) -> bool {
    batch.overlay && is_opaque_or_cutout_bucket(batch.material.bucket)
}

/// Returns `true` when `batches` contains at least one `#14` static world overlay batch.
#[must_use]
#[allow(dead_code)]
pub(crate) fn has_static_world_overlays(batches: &[GpuBatch]) -> bool {
    batches.iter().any(is_static_world_overlay_batch)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
enum OverlayMode {
    /// Existing combined behavior (used by `draw_extended_batch_list`).
    IncludeAll,
    /// Exclude `#14` static world overlays so `#13` static opaque draws cleanly without interleaving.
    ExcludeStaticOverlays,
    /// Draw ONLY `#14` static world overlays in a dedicated pass (`C 11ded91, 11f28d3`).
    StaticOverlaysOnly,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_extended_batch_list<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    pipelines: &'a MapFullSampledPipelines,
    frame_bg: &'a wgpu::BindGroup,
    lighting_bg: &'a wgpu::BindGroup,
    shadow_bg: &'a wgpu::BindGroup,
    batches: &'a [GpuBatch],
    visibility: Option<&'a [BatchVisibilityResult]>,
    filter: BatchFilter,
) {
    draw_batch_list_with_overlay_mode(
        pass,
        pipelines,
        frame_bg,
        lighting_bg,
        shadow_bg,
        batches,
        visibility,
        filter,
        OverlayMode::IncludeAll,
    );
}

/// Draws `#13` opaque/cutout world geometry while excluding `#14` static world overlays so they
/// can be submitted in their own standalone pass via [`draw_static_world_overlays`].
#[allow(clippy::too_many_arguments, dead_code)]
pub(crate) fn draw_opaque_without_overlays<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    pipelines: &'a MapFullSampledPipelines,
    frame_bg: &'a wgpu::BindGroup,
    lighting_bg: &'a wgpu::BindGroup,
    shadow_bg: &'a wgpu::BindGroup,
    batches: &'a [GpuBatch],
    visibility: Option<&'a [BatchVisibilityResult]>,
    prepassed: bool,
) {
    let filter = if prepassed {
        BatchFilter::OpaqueAndCutoutPrepassed
    } else {
        BatchFilter::OpaqueAndCutout
    };
    draw_batch_list_with_overlay_mode(
        pass,
        pipelines,
        frame_bg,
        lighting_bg,
        shadow_bg,
        batches,
        visibility,
        filter,
        OverlayMode::ExcludeStaticOverlays,
    );
}

/// Draws CS2's standalone `#14` static world overlay layer (`csgo_static_overlay:36f91c8e`,
/// `client.dll` RVAs `0x11ded91` / `0x11f28d3`) using dedicated overlay pipelines.
#[allow(clippy::too_many_arguments, dead_code)]
pub(crate) fn draw_static_world_overlays<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    pipelines: &'a MapFullSampledPipelines,
    frame_bg: &'a wgpu::BindGroup,
    lighting_bg: &'a wgpu::BindGroup,
    shadow_bg: &'a wgpu::BindGroup,
    batches: &'a [GpuBatch],
    visibility: Option<&'a [BatchVisibilityResult]>,
) {
    draw_batch_list_with_overlay_mode(
        pass,
        pipelines,
        frame_bg,
        lighting_bg,
        shadow_bg,
        batches,
        visibility,
        BatchFilter::OpaqueAndCutout,
        OverlayMode::StaticOverlaysOnly,
    );
}

fn include_batch_for_mode(
    bucket: ExtendedDrawBucket,
    overlay: bool,
    filter: BatchFilter,
    mode: OverlayMode,
) -> bool {
    let base_include = match filter {
        BatchFilter::All => true,
        BatchFilter::OpaqueDepthPrepass => {
            // A2C cutouts drop MSAA samples by coverage in the colour pass; a coverage-less
            // prepass would leave those samples at prepass depth with clear colour, so they
            // write their own depth in the (depth-writing) A2C colour pipelines instead.
            !overlay
                && is_opaque_or_cutout_bucket(bucket)
                && !matches!(
                    bucket,
                    ExtendedDrawBucket::CutoutA2CFront | ExtendedDrawBucket::CutoutA2CDouble
                )
        }
        BatchFilter::OpaqueAndCutout | BatchFilter::OpaqueAndCutoutPrepassed => {
            is_opaque_or_cutout_bucket(bucket)
        }
        BatchFilter::WaterOnly => bucket == ExtendedDrawBucket::Water,
        BatchFilter::TransparentNonWater => {
            !is_opaque_or_cutout_bucket(bucket) && bucket != ExtendedDrawBucket::Water
        }
    };
    if !base_include {
        return false;
    }
    match mode {
        OverlayMode::IncludeAll => true,
        OverlayMode::ExcludeStaticOverlays => !overlay,
        OverlayMode::StaticOverlaysOnly => overlay,
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_batch_list_with_overlay_mode<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    pipelines: &'a MapFullSampledPipelines,
    frame_bg: &'a wgpu::BindGroup,
    lighting_bg: &'a wgpu::BindGroup,
    shadow_bg: &'a wgpu::BindGroup,
    batches: &'a [GpuBatch],
    visibility: Option<&'a [BatchVisibilityResult]>,
    filter: BatchFilter,
    mode: OverlayMode,
) {
    let mut current_pipeline = None;
    let mut shared_groups_bound = false;
    let mut bound_vb: Option<&wgpu::Buffer> = None;
    let mut bound_ib: Option<&wgpu::Buffer> = None;
    for batch in batches {
        let bucket = batch.material.bucket;
        if !include_batch_for_mode(bucket, batch.overlay, filter, mode) {
            continue;
        }
        let vis_entry = visibility.and_then(|v| v.get(batch.batch_index));
        if let Some(vis) = vis_entry
            && (!vis.visible || vis.index_ranges.is_empty())
        {
            continue;
        }

        let pipeline_key = (
            bucket,
            batch.overlay && filter != BatchFilter::OpaqueDepthPrepass,
        );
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
                    ExtendedDrawBucket::Standard(DrawBucket::CutoutFront) => {
                        &pipelines.depth_prepass_cutout_front
                    }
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
                    ExtendedDrawBucket::CutoutA2CFront => (
                        &pipelines.cutout_a2c_front,
                        &pipelines.overlay.cutout_a2c_front,
                    ),
                    ExtendedDrawBucket::CutoutA2CDouble => (
                        &pipelines.cutout_a2c_double,
                        &pipelines.overlay.cutout_a2c_double,
                    ),
                    ExtendedDrawBucket::Water => (&pipelines.water, &pipelines.overlay.water),
                    ExtendedDrawBucket::Glass => (&pipelines.glass, &pipelines.overlay.glass),
                    ExtendedDrawBucket::Standard(DrawBucket::Blend) => {
                        (&pipelines.blend, &pipelines.overlay.blend)
                    }
                    ExtendedDrawBucket::Standard(DrawBucket::Additive) => {
                        (&pipelines.additive, &pipelines.overlay.additive)
                    }
                    ExtendedDrawBucket::Standard(DrawBucket::Multiply) => {
                        (&pipelines.multiply, &pipelines.overlay.multiply)
                    }
                    ExtendedDrawBucket::Standard(DrawBucket::Mod2x) => {
                        (&pipelines.mod2x, &pipelines.overlay.mod2x)
                    }
                };
                if batch.overlay { overlay } else { world }
            };
            pass.set_pipeline(pipeline);
            // Every map-full / depth-prepass pipeline shares the same layout for groups 0, 2 and 3.
            if !shared_groups_bound {
                pass.set_bind_group(0, frame_bg, &[]);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_world_overlay_partition_is_disjoint_and_complete() {
        let buckets = [
            ExtendedDrawBucket::Standard(DrawBucket::OpaqueFront),
            ExtendedDrawBucket::Standard(DrawBucket::OpaqueDouble),
            ExtendedDrawBucket::Standard(DrawBucket::CutoutFront),
            ExtendedDrawBucket::Standard(DrawBucket::CutoutDouble),
            ExtendedDrawBucket::CutoutA2CFront,
            ExtendedDrawBucket::CutoutA2CDouble,
            ExtendedDrawBucket::Water,
            ExtendedDrawBucket::Glass,
            ExtendedDrawBucket::Standard(DrawBucket::Blend),
        ];
        for bucket in buckets {
            for overlay in [false, true] {
                let combined = include_batch_for_mode(
                    bucket,
                    overlay,
                    BatchFilter::OpaqueAndCutout,
                    OverlayMode::IncludeAll,
                );
                let without = include_batch_for_mode(
                    bucket,
                    overlay,
                    BatchFilter::OpaqueAndCutout,
                    OverlayMode::ExcludeStaticOverlays,
                );
                let only = include_batch_for_mode(
                    bucket,
                    overlay,
                    BatchFilter::OpaqueAndCutout,
                    OverlayMode::StaticOverlaysOnly,
                );
                assert_eq!(
                    combined,
                    without || only,
                    "partition must cover all opaque/cutout"
                );
                assert!(!(without && only), "partition must be disjoint");
                if overlay && is_opaque_or_cutout_bucket(bucket) {
                    assert!(only && !without);
                }
            }
        }
    }
}
