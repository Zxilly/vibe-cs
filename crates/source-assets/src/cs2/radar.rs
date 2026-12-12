use std::path::PathBuf;

use crate::{RadarTransform, Result, SourceAssetError, parse_overview_text};

pub(super) const MAX_RADAR_OVERVIEW_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RadarResourceKind {
    OverviewText,
    RadarDds,
    RadarPng,
    RadarVtex,
    LowerRadarDds,
    LowerRadarPng,
    LowerRadarVtex,
    SpectatorDds,
    SpectatorPng,
    SpectatorVtex,
    PanoramaPng,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RadarResourceOrigin {
    LooseFile {
        path: PathBuf,
    },
    VpkEntry {
        directory_path: PathBuf,
        virtual_path: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadarResourceDescriptor {
    pub kind: RadarResourceKind,
    pub virtual_path: String,
    pub size: u64,
    pub crc32: Option<u32>,
    pub origin: RadarResourceOrigin,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadarOverviewLocation {
    pub map_name: String,
    pub resources: Vec<RadarResourceDescriptor>,
}

impl RadarOverviewLocation {
    pub fn has_overview_text(&self) -> bool {
        self.resources
            .iter()
            .any(|resource| resource.kind == RadarResourceKind::OverviewText)
    }

    pub fn has_radar_image(&self) -> bool {
        self.resources
            .iter()
            .any(|resource| resource.kind != RadarResourceKind::OverviewText)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadarResource {
    pub descriptor: RadarResourceDescriptor,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadarOverview {
    pub map_name: String,
    pub resources: Vec<RadarResource>,
}

impl RadarOverview {
    pub fn get(&self, kind: RadarResourceKind) -> Option<&RadarResource> {
        self.resources
            .iter()
            .find(|resource| resource.descriptor.kind == kind)
    }

    pub fn radar_transform(&self) -> Result<RadarTransform> {
        let text = self
            .get(RadarResourceKind::OverviewText)
            .ok_or_else(|| SourceAssetError::OverviewTextNotFound(self.map_name.clone()))?;
        parse_overview_text(&text.bytes)
    }

    pub fn select_display_resource(&self) -> Option<RadarDisplayResource<'_>> {
        select_display_resource(&self.resources)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RadarDisplayResource<'a> {
    pub index: usize,
    pub resource: &'a RadarResource,
    pub mime_type: &'static str,
    pub browser_displayable: bool,
}

pub fn select_display_resource(resources: &[RadarResource]) -> Option<RadarDisplayResource<'_>> {
    let (index, resource) = resources
        .iter()
        .enumerate()
        .filter_map(|(index, resource)| {
            if matches!(
                resource.descriptor.kind,
                RadarResourceKind::PanoramaPng
                    | RadarResourceKind::RadarPng
                    | RadarResourceKind::LowerRadarPng
                    | RadarResourceKind::SpectatorPng
            ) && !resource.bytes.starts_with(b"\x89PNG\r\n\x1a\n")
            {
                return None;
            }
            display_priority(resource.descriptor.kind).map(|rank| (rank, (index, resource)))
        })
        .min_by_key(|(rank, _)| *rank)?
        .1;
    let (mime_type, browser_displayable) = match resource.descriptor.kind {
        RadarResourceKind::PanoramaPng
        | RadarResourceKind::RadarPng
        | RadarResourceKind::LowerRadarPng
        | RadarResourceKind::SpectatorPng => ("image/png", true),
        RadarResourceKind::RadarDds
        | RadarResourceKind::LowerRadarDds
        | RadarResourceKind::SpectatorDds => ("image/vnd-ms.dds", false),
        RadarResourceKind::RadarVtex
        | RadarResourceKind::LowerRadarVtex
        | RadarResourceKind::SpectatorVtex => ("application/octet-stream", false),
        RadarResourceKind::OverviewText => return None,
    };
    Some(RadarDisplayResource {
        index,
        resource,
        mime_type,
        browser_displayable,
    })
}

const fn display_priority(kind: RadarResourceKind) -> Option<u8> {
    match kind {
        RadarResourceKind::PanoramaPng => Some(0),
        RadarResourceKind::RadarPng => Some(1),
        RadarResourceKind::LowerRadarPng => Some(2),
        RadarResourceKind::SpectatorPng => Some(3),
        RadarResourceKind::RadarDds => Some(4),
        RadarResourceKind::LowerRadarDds => Some(5),
        RadarResourceKind::SpectatorDds => Some(6),
        RadarResourceKind::RadarVtex => Some(7),
        RadarResourceKind::LowerRadarVtex => Some(8),
        RadarResourceKind::SpectatorVtex => Some(9),
        RadarResourceKind::OverviewText => None,
    }
}

pub(super) fn radar_candidates(map_name: &str) -> [(RadarResourceKind, String); 12] {
    [
        (
            RadarResourceKind::OverviewText,
            format!("resource/overviews/{map_name}.txt"),
        ),
        (
            RadarResourceKind::RadarDds,
            format!("resource/overviews/{map_name}_radar.dds"),
        ),
        (
            RadarResourceKind::RadarPng,
            format!("resource/overviews/{map_name}_radar.png"),
        ),
        (
            RadarResourceKind::LowerRadarDds,
            format!("resource/overviews/{map_name}_lower_radar.dds"),
        ),
        (
            RadarResourceKind::LowerRadarPng,
            format!("resource/overviews/{map_name}_lower_radar.png"),
        ),
        (
            RadarResourceKind::SpectatorDds,
            format!("resource/overviews/{map_name}_radar_spectate.dds"),
        ),
        (
            RadarResourceKind::SpectatorPng,
            format!("resource/overviews/{map_name}_radar_spectate.png"),
        ),
        (
            RadarResourceKind::PanoramaPng,
            format!("panorama/images/overheadmaps/{map_name}_radar.png"),
        ),
        (
            RadarResourceKind::RadarVtex,
            format!("panorama/images/overheadmaps/{map_name}_radar.vtex_c"),
        ),
        (
            RadarResourceKind::RadarVtex,
            format!("panorama/images/overheadmaps/{map_name}_radar_psd.vtex_c"),
        ),
        (
            RadarResourceKind::LowerRadarVtex,
            format!("panorama/images/overheadmaps/{map_name}_lower_radar.vtex_c"),
        ),
        (
            RadarResourceKind::SpectatorVtex,
            format!("panorama/images/overheadmaps/{map_name}_radar_spectate.vtex_c"),
        ),
    ]
}

pub(super) fn enforce_resource_size(actual: u64, limit: u64) -> Result<()> {
    if actual > limit {
        return Err(SourceAssetError::LimitExceeded {
            kind: "radar resource",
            actual,
            limit,
        });
    }
    Ok(())
}

pub(super) fn enforce_radar_aggregate_size(
    resources: &[RadarResourceDescriptor],
    limit: u64,
) -> Result<()> {
    resources.iter().try_fold(0_u64, |total, resource| {
        checked_radar_aggregate_size(total, resource.size, limit)
    })?;
    Ok(())
}

pub(super) fn checked_radar_aggregate_size(
    consumed: u64,
    additional: u64,
    limit: u64,
) -> Result<u64> {
    let actual = consumed
        .checked_add(additional)
        .ok_or(SourceAssetError::ArithmeticOverflow(
            "radar overview aggregate size",
        ))?;
    if actual > limit {
        return Err(SourceAssetError::LimitExceeded {
            kind: "radar overview aggregate",
            actual,
            limit,
        });
    }
    Ok(actual)
}
