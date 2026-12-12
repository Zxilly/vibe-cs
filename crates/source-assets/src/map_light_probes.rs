//! Direct in-memory six-direction HDR irradiance and sun visibility probe volumes
//! for moving actors, smoke, and volumetric effects.
//!
//! Replaces the pre-release `.vlpv` binary container with zero-serialization
//! in-memory structs ready for direct GPU upload by `vibe-cs-renderer`.

use serde::{Deserialize, Serialize};

use crate::{MapSceneSources, Result, VpkArchive};

/// Maximum number of probe volumes accepted from a single map.
pub const MAX_PROBE_VOLUMES: usize = 65_535;
/// Hard cap on decoded irradiance payload bytes across all probe volumes (128 MiB).
pub const MAX_PROBE_IRRADIANCE_BYTES: usize = 128 * 1024 * 1024;

/// One Source 2 light probe volume (`env_light_probe_volume` / `env_combined_light_probe_volume`)
/// unpacked directly into GPU-ready `RGB9_E5` 6-face ambient cubes and `R8` sun visibility.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeProbeVolume {
    pub origin: [f32; 3],
    /// World-to-volume rotation, one local axis per row.
    pub rows: [[f32; 3]; 3],
    pub scales: [f32; 3],
    pub mins: [f32; 3],
    pub maxs: [f32; 3],
    pub dimensions: [u32; 3],
    /// Six `RGB9_E5` packed words per cell, in `+X, +Y, +Z, -X, -Y, -Z` order.
    /// X varies fastest, then Y, then Z (`6 * dx * dy * dz` words total).
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub irradiance_rgb9e5: Vec<u32>,
    /// `[1, 1, 1]` when sun visibility is constant across the volume, else `dimensions`.
    pub sun_dimensions: [u32; 3],
    /// Linear `R8` sun visibility (`255 - shadow`), 1 byte when constant across the volume.
    #[serde(with = "crate::fast_serde::bytes")]
    pub sun: Vec<u8>,
    /// Source units over which the volume fades into the one around it along its local X/Y/Z
    /// (`edge_fade_dists`); `0` keeps a hard edge.
    #[serde(default)]
    pub edge_fade_dists: [f32; 3],
    /// Probe-volume selection priority, `LightProbeVolumeData_t._m1[i]._m3` (int) in the official
    /// `smoke_volume_lpv` pick (lpv.vfx:202-216): among volumes containing a point the higher value
    /// wins. Shipped CS2 entities carry no `priority` key; the only integer ordering key on
    /// `env_combined_light_probe_volume` is `indoor_outdoor_level` (`de_inferno`: -1/0/1), so it is
    /// sourced from that key (mapping inferred, the engine CPU side is not on disk).
    #[serde(default)]
    pub priority: i32,
}

/// Coarse world-space 3D grid of averaged irradiance and direct-sun visibility
/// for moving actors. X varies fastest, then Y, then Z.
/// Irradiance is `(rgb / 255)^2 * 4`, and alpha is linear sun visibility.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeActorLightingGrid {
    pub origin: [f32; 3],
    pub step: f32,
    pub dimensions: [u32; 3],
    #[serde(with = "crate::fast_serde::pod_vec")]
    pub data: Vec<[u8; 4]>,
}

/// Complete in-memory light probe data for actors and volumetric shading on a map.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NativeActorProbes {
    /// Six-direction HDR probe volumes sorted in native selection priority (innermost / highest level first).
    pub volumes: Vec<NativeProbeVolume>,
    /// Coarse world-space ambient + sun lookup grid covering playable map geometry.
    pub grid: Option<NativeActorLightingGrid>,
}

/// Reads just the world's six-direction probe volumes directly into memory from
/// the map's VPK packages without assembling full map geometry.
pub fn load_native_actor_probes(sources: &MapSceneSources) -> Result<NativeActorProbes> {
    let archives = sources
        .packages
        .iter()
        .map(VpkArchive::open)
        .collect::<Result<Vec<_>>>()?;
    let refs = archives.iter().collect::<Vec<_>>();
    let volumes = crate::map_render::load_probe_volumes(&refs, &sources.map_name)?;
    Ok(NativeActorProbes {
        volumes,
        grid: None,
    })
}
