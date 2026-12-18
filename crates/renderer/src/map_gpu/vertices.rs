use glam::Vec3;
use vibe_cs_source_assets::{NativeBatch, NativeMapScene};

use crate::{
    camera::{source_dir_to_world, source_to_world},
    decals_gpu::WorldCollisionBvh,
    map_lighting_gpu::{ExtendedDrawBucket, MapVisibilityCuller},
    pipelines::MapVertex,
};

use super::{DrawBucket, mega_buffers::MegaBuffers};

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

/// Packs an authored Source-space tangent (bitangent sign in `w`) into the `Snorm8x4`
/// `MapVertex::tangent`. `source_dir_to_world` is the proper rotation `(x, y, z) -> (x, z, -y)`
/// (determinant +1), so `cross(N, T)` maps to `cross(RN, RT)` and the sign carries over
/// unchanged. A zero tangent stays all-zero: the shader's "derive from UVs" marker.
pub(crate) fn pack_tangent(tangent: [f32; 4]) -> [i8; 4] {
    let dir = source_dir_to_world([tangent[0], tangent[1], tangent[2]]);
    if dir == Vec3::ZERO {
        return [0; 4];
    }
    let full_scale = f32::from(i8::MAX);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a unit component times i8::MAX rounds into -127..=127"
    )]
    let snorm = |value: f32| (value * full_scale).round().clamp(-full_scale, full_scale) as i8;
    let sign = if tangent[3] < 0.0 { -i8::MAX } else { i8::MAX };
    [snorm(dir.x), snorm(dir.y), snorm(dir.z), sign]
}

pub(super) fn pack_batch_vertices_into(batch: &NativeBatch, out: &mut [MapVertex]) -> (Vec3, Vec3) {
    let mut bmin = Vec3::splat(f32::INFINITY);
    let mut bmax = Vec3::splat(f32::NEG_INFINITY);

    for (i, dst) in out.iter_mut().enumerate() {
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
        let vlight = batch.vlight.get(i).copied().unwrap_or([51, 51, 51, 255]);
        let paint = batch.paint.get(i).copied().unwrap_or([0, 0, 0, 255]);
        let vcolor = batch.colors.get(i).copied().unwrap_or([255, 255, 255, 255]);
        let tangent = batch.tangents.get(i).copied().map_or([0; 4], pack_tangent);

        *dst = MapVertex {
            pos: wp.to_array(),
            normal,
            uv,
            uv2,
            lm_uv,
            tint,
            vlight,
            paint,
            vcolor,
            tangent,
        };
    }

    (bmin, bmax)
}

pub(super) fn pack_batch_vertices(batch: &NativeBatch) -> (Vec<MapVertex>, Vec3, Vec3) {
    let vc = batch.positions.len();
    let mut verts = vec![bytemuck::Zeroable::zeroed(); vc];
    let (bmin, bmax) = pack_batch_vertices_into(batch, &mut verts);
    (verts, bmin, bmax)
}

pub(super) struct CpuScenePrep {
    pub(super) visibility: MapVisibilityCuller,
    pub(super) collision_bvh: WorldCollisionBvh,
    pub(super) world_mega: MegaBuffers,
    pub(super) world_bounds: Vec<(Vec3, Vec3)>,
    pub(super) sky_mega: Option<MegaBuffers>,
}

/// Builds the VXVS PVS culler, parallel collision BVH, and directly-packed GPU mega-buffers
/// concurrently across CPU cores so GPU lightmap/texture/IBL/lighting uploads overlap with CPU work.
pub(super) fn prepare_cpu_scene(device: &wgpu::Device, scene: &NativeMapScene) -> CpuScenePrep {
    let (visibility, (collision_bvh, ((world_mega, world_bounds), sky_mega))) = rayon::join(
        || MapVisibilityCuller::new(scene.visibility.clone(), &scene.batches),
        || {
            rayon::join(
                || WorldCollisionBvh::from_map_scene(scene),
                || {
                    let world =
                        MegaBuffers::build_from_native_batches(device, "map-world", &scene.batches);
                    let sky = scene.sky.as_ref().map(|sky| {
                        MegaBuffers::build_from_native_batches(device, "map-sky", &sky.batches).0
                    });
                    (world, sky)
                },
            )
        },
    );
    CpuScenePrep {
        visibility,
        collision_bvh,
        world_mega,
        world_bounds,
        sky_mega,
    }
}
