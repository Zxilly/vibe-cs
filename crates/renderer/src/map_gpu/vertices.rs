use glam::Vec3;
use vibe_cs_source_assets::NativeBatch;

use crate::{
    camera::source_to_world,
    map_lighting_gpu::ExtendedDrawBucket,
    pipelines::MapVertex,
};

use super::DrawBucket;

/// Returns `true` when `bucket` renders during the opaque/cutout pre-water stage.
#[must_use]
pub const fn is_opaque_or_cutout_bucket(bucket: ExtendedDrawBucket) -> bool {
    matches!(
        bucket,
        ExtendedDrawBucket::Standard(
            DrawBucket::OpaqueFront
                | DrawBucket::OpaqueDouble
                | DrawBucket::CutoutFront
                | DrawBucket::CutoutDouble
        ) | ExtendedDrawBucket::CutoutA2CFront
            | ExtendedDrawBucket::CutoutA2CDouble
    )
}

pub(super) const fn extended_bucket_sort_key(bucket: ExtendedDrawBucket) -> u8 {
    match bucket {
        ExtendedDrawBucket::Standard(DrawBucket::OpaqueFront) => 0,
        ExtendedDrawBucket::Standard(DrawBucket::OpaqueDouble) => 1,
        ExtendedDrawBucket::Standard(DrawBucket::CutoutFront) => 2,
        ExtendedDrawBucket::Standard(DrawBucket::CutoutDouble) => 3,
        ExtendedDrawBucket::CutoutA2CFront => 4,
        ExtendedDrawBucket::CutoutA2CDouble => 5,
        ExtendedDrawBucket::Water => 6,
        ExtendedDrawBucket::Standard(DrawBucket::Multiply) => 7,
        ExtendedDrawBucket::Standard(DrawBucket::Mod2x) => 8,
        ExtendedDrawBucket::Glass => 9,
        ExtendedDrawBucket::Standard(DrawBucket::Blend) => 10,
        ExtendedDrawBucket::Standard(DrawBucket::Additive) => 11,
    }
}

pub(super) fn pack_batch_vertices(batch: &NativeBatch) -> (Vec<MapVertex>, Vec3, Vec3) {
    let vc = batch.positions.len();
    let mut verts = Vec::with_capacity(vc);
    let mut bmin = Vec3::splat(f32::INFINITY);
    let mut bmax = Vec3::splat(f32::NEG_INFINITY);

    for i in 0..vc {
        let wp = source_to_world(batch.positions[i]);
        bmin = bmin.min(wp);
        bmax = bmax.max(wp);

        let normal = batch.normals.get(i).copied().map_or([0.0, 0.0, 0.0], |n| {
            // Source Z-up to renderer Y-up: (x, z, -y).
            [n[0], n[2], -n[1]]
        });
        let uv = batch.uvs.get(i).copied().unwrap_or([0.0, 0.0]);
        let uv2 = batch.uvs2.get(i).copied().unwrap_or([0.0, 0.0]);
        let lm_uv = batch.lightmap_uvs.get(i).copied().unwrap_or([0.0, 0.0]);
        let tint = batch.tints.get(i).copied().unwrap_or([255, 255, 255, 255]);
        let vlight = batch.vlight.get(i).copied().unwrap_or([128, 128, 128, 255]);
        let paint = batch.paint.get(i).copied().unwrap_or([0, 0, 0, 255]);
        let vcolor = batch.colors.get(i).copied().unwrap_or([255, 255, 255, 255]);

        verts.push(MapVertex {
            pos: wp.to_array(),
            normal,
            uv,
            uv2,
            lm_uv,
            tint,
            vlight,
            paint,
            vcolor,
        });
    }

    (verts, bmin, bmax)
}
