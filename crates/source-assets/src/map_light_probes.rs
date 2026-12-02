//! Six-direction HDR irradiance and sun visibility for smoke. Unlike geometry,
//! this volume data is requested only by a preview that needs volumetric light.
use serde::{Deserialize, Serialize};

use crate::{MapSceneSources, Result, VpkArchive, container::Format};

pub const MAP_LIGHT_PROBES_MAX_BYTES: usize = 128 * 1024 * 1024;
pub const MAP_LIGHT_PROBES_REVISION: u32 = 1;
pub(crate) const MAX_VOLUMES: usize = 65_535;
pub(crate) const FORMAT: Format = Format {
    magic: *b"VLPV",
    version: 1,
    limit: MAP_LIGHT_PROBES_MAX_BYTES,
    label: "map light probes",
    bytes_label: "map light probe bytes",
};

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Manifest {
    /// Native selection priority, highest first.
    pub(crate) volumes: Vec<ProbeVolume>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProbeVolume {
    pub(crate) origin: [f32; 3],
    /// World-to-volume rotation, one local axis per row.
    pub(crate) rows: [[f32; 3]; 3],
    pub(crate) scales: [f32; 3],
    pub(crate) mins: [f32; 3],
    pub(crate) maxs: [f32; 3],
    pub(crate) dimensions: [u32; 3],
    /// Six little-endian `RGB9_E5` words per cell, in +X, +Y, +Z, -X, -Y, -Z order. X varies fastest.
    pub(crate) irradiance: usize,
    /// A constant sun field needs one R8 texel even in a large irradiance box.
    pub(crate) sun_dimensions: [u32; 3],
    pub(crate) sun: usize,
}

/// Reads just the world's probe volumes from the same packages as the map scene.
pub fn build_map_light_probes(sources: &MapSceneSources) -> Result<Vec<u8>> {
    let archives = sources
        .packages
        .iter()
        .map(VpkArchive::open)
        .collect::<Result<Vec<_>>>()?;
    crate::map_render::artifact_bytes(&archives.iter().collect::<Vec<_>>(), &sources.map_name)
}

pub fn validate_map_light_probes(bytes: &[u8]) -> Result<()> {
    let (manifest, binary) = FORMAT.open::<Manifest>(bytes)?;
    if manifest.volumes.len() > MAX_VOLUMES {
        return Err(FORMAT.invalid("volume count"));
    }
    let mut end = 0;
    for probe in manifest.volumes {
        if probe
            .origin
            .iter()
            .chain(probe.rows.iter().flatten())
            .chain(&probe.mins)
            .chain(&probe.maxs)
            .chain(&probe.scales)
            .any(|v| !v.is_finite())
            || (0..3).any(|i| probe.scales[i] == 0.0 || probe.maxs[i] <= probe.mins[i])
        {
            return Err(FORMAT.invalid("volume coordinates"));
        }
        let dims = probe.dimensions;
        if dims.into_iter().any(|v| v == 0 || v > u32::from(u16::MAX))
            || (probe.sun_dimensions != [1; 3] && probe.sun_dimensions != dims)
        {
            return Err(FORMAT.invalid("volume dimensions"));
        }
        let length = dims
            .into_iter()
            .try_fold(24_usize, |n, v| n.checked_mul(v as usize))
            .filter(|&n| n <= FORMAT.limit)
            .ok_or_else(|| FORMAT.invalid("irradiance size"))?;
        if probe.irradiance != end || probe.sun != end + length {
            return Err(FORMAT.invalid("probe offsets"));
        }
        let sun_bytes = if probe.sun_dimensions == [1; 3] {
            1
        } else {
            length / 24
        };
        FORMAT.view(binary, probe.sun, sun_bytes)?;
        end = (probe.sun + sun_bytes).next_multiple_of(4);
    }
    if end != binary.len() {
        return Err(FORMAT.invalid("probe payload size"));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
