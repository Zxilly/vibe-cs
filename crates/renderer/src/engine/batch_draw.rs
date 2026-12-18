//! Shared map batch-list draw helper: binds the shared groups and mega VB/IB once per list.
//!
//! Supports CS2 Render Graph item #14 (`csgo_static_overlay:36f91c8e`, `client.dll` RVAs
//! `0x11ded91` / `0x11f28d3`): static world overlays (`batch.overlay == true`) can be drawn
//! as a standalone pass after `#13` static opaque and before `#15` sky occluder.

use std::sync::{Arc, Mutex};

use crate::{
    map_gpu::{DrawBucket, GpuBatch, GpuMapScene, is_opaque_or_cutout_bucket},
    map_lighting_gpu::{BatchVisibilityResult, ExtendedDrawBucket, MapFullSampledPipelines},
    pipelines::{DEPTH_FORMAT, HDR_FORMAT},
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

type CachedBundle = Option<Arc<wgpu::RenderBundle>>;
type DepthBundleEntry = ((u64, u32, u64, wgpu::BindGroup), CachedBundle);
type OpaqueBundleEntry = (
    (u64, u32, bool, u64, wgpu::BindGroup),
    CachedBundle,
    CachedBundle,
);
type SkyBundleEntry = ((u64, u32, wgpu::BindGroup), CachedBundle);

#[derive(Default)]
struct WorldBundleCacheInner {
    last_vis_hash: Option<u64>,
    stable_vis_hash: Option<u64>,
    depth_prepass: Option<DepthBundleEntry>,
    opaque_world: Option<OpaqueBundleEntry>,
    sky: Option<SkyBundleEntry>,
}

/// Cached pre-recorded `wgpu::RenderBundle`s for steady-camera PVS/frustum-culled world batches
/// and static 3D skybox geometry. Uses a 2-frame stability latch for world visibility so moving
/// cameras never build throwaway bundles and always keep full PVS+frustum culling.
#[derive(Default)]
pub(super) struct WorldBundleCache {
    inner: Mutex<WorldBundleCacheInner>,
}

impl WorldBundleCache {
    /// Computes a fast fingerprint of visible opaque world index ranges and records whether
    /// visibility has been stable for at least 2 consecutive frames.
    pub(super) fn begin_world_frame(
        &self,
        map: &GpuMapScene,
        visibility: &[BatchVisibilityResult],
    ) -> Option<u64> {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mix = |h: &mut u64, v: u64| {
            *h ^= v;
            *h = h.wrapping_mul(0x0000_0100_0000_01b3);
        };
        mix(&mut h, map.generation);
        for batch in &map.world_batches[..map.opaque_end] {
            if let Some(vis) = visibility.get(batch.batch_index)
                && vis.visible
                && !vis.index_ranges.is_empty()
            {
                mix(&mut h, batch.batch_index as u64);
                mix(&mut h, vis.index_ranges.len() as u64);
                for range in &vis.index_ranges {
                    mix(
                        &mut h,
                        (u64::from(range.start) << 32) | u64::from(range.end),
                    );
                }
            }
        }
        let mut inner = self.inner.lock().unwrap();
        if inner.last_vis_hash == Some(h) {
            inner.stable_vis_hash = Some(h);
            Some(h)
        } else {
            inner.last_vis_hash = Some(h);
            inner.stable_vis_hash = None;
            None
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn depth_prepass_bundle(
        &self,
        device: &wgpu::Device,
        pipelines: &MapFullSampledPipelines,
        map: &GpuMapScene,
        visibility: &[BatchVisibilityResult],
        shadow_bg: &wgpu::BindGroup,
        samples: u32,
        stable_vis_hash: u64,
    ) -> Option<Arc<wgpu::RenderBundle>> {
        let mut inner = self.inner.lock().unwrap();
        if let Some(((map_gen, s, vh, bg), bundle)) = &inner.depth_prepass
            && *map_gen == map.generation
            && *s == samples
            && *vh == stable_vis_hash
            && bg == shadow_bg
        {
            return bundle.clone();
        }
        let bundle = build_culled_world_bundle(
            device,
            "world-depth-prepass-bundle",
            &[],
            samples,
            pipelines,
            &map.frame_bg,
            &map.lighting.lighting_bg,
            shadow_bg,
            &map.world_batches[..map.opaque_end],
            Some(visibility),
            BatchFilter::OpaqueDepthPrepass,
            OverlayMode::IncludeAll,
        );
        inner.depth_prepass = Some((
            (map.generation, samples, stable_vis_hash, shadow_bg.clone()),
            bundle.clone(),
        ));
        bundle
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn opaque_world_bundles(
        &self,
        device: &wgpu::Device,
        pipelines: &MapFullSampledPipelines,
        map: &GpuMapScene,
        visibility: &[BatchVisibilityResult],
        opaque_lighting_bg: &wgpu::BindGroup,
        samples: u32,
        prepassed: bool,
        stable_vis_hash: u64,
    ) -> (
        Option<Arc<wgpu::RenderBundle>>,
        Option<Arc<wgpu::RenderBundle>>,
    ) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(((map_gen, s, pre, vh, bg), opaque, overlay)) = &inner.opaque_world
            && *map_gen == map.generation
            && *s == samples
            && *pre == prepassed
            && *vh == stable_vis_hash
            && bg == opaque_lighting_bg
        {
            return (opaque.clone(), overlay.clone());
        }
        let filter = if prepassed {
            BatchFilter::OpaqueAndCutoutPrepassed
        } else {
            BatchFilter::OpaqueAndCutout
        };
        let opaque = build_culled_world_bundle(
            device,
            "world-opaque-bundle",
            &[Some(HDR_FORMAT)],
            samples,
            pipelines,
            &map.frame_bg,
            &map.lighting.lighting_bg,
            opaque_lighting_bg,
            &map.world_batches[..map.opaque_end],
            Some(visibility),
            filter,
            OverlayMode::ExcludeStaticOverlays,
        );
        let overlay = build_culled_world_bundle(
            device,
            "world-static-overlay-bundle",
            &[Some(HDR_FORMAT)],
            samples,
            pipelines,
            &map.frame_bg,
            &map.lighting.lighting_bg,
            opaque_lighting_bg,
            &map.world_batches[..map.opaque_end],
            Some(visibility),
            BatchFilter::OpaqueAndCutout,
            OverlayMode::StaticOverlaysOnly,
        );
        inner.opaque_world = Some((
            (
                map.generation,
                samples,
                prepassed,
                stable_vis_hash,
                opaque_lighting_bg.clone(),
            ),
            opaque.clone(),
            overlay.clone(),
        ));
        (opaque, overlay)
    }

    pub(super) fn sky_bundle(
        &self,
        device: &wgpu::Device,
        pipelines: &MapFullSampledPipelines,
        map: &GpuMapScene,
        shadow_bg: &wgpu::BindGroup,
        samples: u32,
    ) -> Option<Arc<wgpu::RenderBundle>> {
        if map.sky_batches.is_empty() {
            return None;
        }
        let mut inner = self.inner.lock().unwrap();
        if let Some(((map_gen, s, bg), bundle)) = &inner.sky
            && *map_gen == map.generation
            && *s == samples
            && bg == shadow_bg
        {
            return bundle.clone();
        }
        let bundle = build_culled_world_bundle(
            device,
            "sky-batches-bundle",
            &[Some(HDR_FORMAT)],
            samples,
            pipelines,
            &map.sky_frame_bg,
            &map.lighting.sky_lighting_bg,
            shadow_bg,
            &map.sky_batches,
            None,
            BatchFilter::All,
            OverlayMode::IncludeAll,
        );
        inner.sky = Some(((map.generation, samples, shadow_bg.clone()), bundle.clone()));
        bundle
    }
}

#[allow(clippy::too_many_arguments)]
fn build_culled_world_bundle(
    device: &wgpu::Device,
    label: &str,
    color_formats: &[Option<wgpu::TextureFormat>],
    sample_count: u32,
    pipelines: &MapFullSampledPipelines,
    frame_bg: &wgpu::BindGroup,
    lighting_bg: &wgpu::BindGroup,
    shadow_bg: &wgpu::BindGroup,
    batches: &[GpuBatch],
    visibility: Option<&[BatchVisibilityResult]>,
    filter: BatchFilter,
    mode: OverlayMode,
) -> Option<Arc<wgpu::RenderBundle>> {
    let mut encoder = device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
        label: Some(label),
        color_formats,
        depth_stencil: Some(wgpu::RenderBundleDepthStencil {
            format: DEPTH_FORMAT,
            depth_read_only: false,
            stencil_read_only: false,
        }),
        sample_count,
        multiview: None,
    });
    let mut current_pipeline = None;
    let mut shared_groups_bound = false;
    let mut bound_vb: Option<&wgpu::Buffer> = None;
    let mut bound_ib: Option<&wgpu::Buffer> = None;
    let mut drew_any = false;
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
            let pipeline = select_batch_pipeline(pipelines, bucket, batch.overlay, filter);
            encoder.set_pipeline(pipeline);
            if !shared_groups_bound {
                encoder.set_bind_group(0, frame_bg, &[]);
                encoder.set_bind_group(2, lighting_bg, &[]);
                encoder.set_bind_group(3, shadow_bg, &[]);
                shared_groups_bound = true;
            }
            current_pipeline = Some(pipeline_key);
        }
        encoder.set_bind_group(1, &batch.material.bind_group, &[]);
        if bound_vb != Some(&batch.vertex_buffer) {
            encoder.set_vertex_buffer(0, batch.vertex_buffer.slice(..));
            bound_vb = Some(&batch.vertex_buffer);
        }
        if bound_ib != Some(&batch.index_buffer) {
            encoder.set_index_buffer(batch.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            bound_ib = Some(&batch.index_buffer);
        }
        if let Some(vis) = vis_entry {
            for range in &vis.index_ranges {
                if range.end <= batch.index_count && range.start < range.end {
                    encoder.draw_indexed(
                        (batch.first_index + range.start)..(batch.first_index + range.end),
                        batch.base_vertex,
                        0..1,
                    );
                    drew_any = true;
                }
            }
        } else {
            encoder.draw_indexed(
                batch.first_index..batch.first_index + batch.index_count,
                batch.base_vertex,
                0..1,
            );
            drew_any = true;
        }
    }
    if !drew_any {
        return None;
    }
    Some(Arc::new(encoder.finish(&wgpu::RenderBundleDescriptor {
        label: Some(label),
    })))
}

fn select_batch_pipeline(
    pipelines: &MapFullSampledPipelines,
    bucket: ExtendedDrawBucket,
    is_overlay: bool,
    filter: BatchFilter,
) -> &wgpu::RenderPipeline {
    let prepassed = filter == BatchFilter::OpaqueAndCutoutPrepassed;
    if filter == BatchFilter::OpaqueDepthPrepass {
        match bucket {
            ExtendedDrawBucket::Standard(DrawBucket::OpaqueFront) => &pipelines.depth_prepass_front,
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
        if is_overlay { overlay } else { world }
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
            let pipeline = select_batch_pipeline(pipelines, bucket, batch.overlay, filter);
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
