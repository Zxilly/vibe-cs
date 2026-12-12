use std::path::{Path, PathBuf};

use vibe_cs_application::{RadarImageData, RadarOverviewData, RadarTransformData};
use vibe_cs_domain::DomainError;
use vibe_cs_source_assets::{
    Cs2AssetStore, RadarOverview, RadarResourceKind, SourceAssetError, decode_vtex_to_browser_image,
};

pub(super) fn installation_root_from_executable(executable: &Path) -> Option<PathBuf> {
    let executable = std::fs::canonicalize(executable).ok()?;
    executable
        .ancestors()
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case("game"))
        })
        .and_then(Path::parent)
        .map(Path::to_path_buf)
}

pub(super) fn extract_radar_overview(
    store: &Cs2AssetStore,
    map_name: &str,
) -> Result<RadarOverviewData, DomainError> {
    let mut overview = store
        .extract_radar_overview(map_name)
        .map_err(map_source_asset_error)?;
    let transform = match overview.radar_transform() {
        Ok(transform) => Some(RadarTransformData {
            position_x: transform.pos_x,
            position_y: transform.pos_y,
            scale: transform.scale,
            rotate: transform.rotate.unwrap_or(false),
            zoom: transform.zoom,
        }),
        Err(SourceAssetError::OverviewTextNotFound(_)) => None,
        Err(error) => return Err(map_source_asset_error(error)),
    };
    let image = select_radar_image(&mut overview)?;
    Ok(RadarOverviewData {
        map_name: overview.map_name,
        transform,
        image,
    })
}

fn select_radar_image(overview: &mut RadarOverview) -> Result<Option<RadarImageData>, DomainError> {
    let display = overview
        .select_display_resource()
        .map(|d| (d.index, d.mime_type, d.browser_displayable));
    if let Some((index, mime_type, true)) = display {
        return Ok(Some(RadarImageData {
            bytes: std::mem::take(&mut overview.resources[index].bytes),
            content_type: mime_type.to_owned(),
            browser_displayable: true,
        }));
    }

    let mut first_decode_error = None;
    for resource in overview.resources.iter().filter(|resource| {
        matches!(
            resource.descriptor.kind,
            RadarResourceKind::RadarVtex
                | RadarResourceKind::LowerRadarVtex
                | RadarResourceKind::SpectatorVtex
        )
    }) {
        match decode_vtex_to_browser_image(&resource.bytes) {
            Ok(decoded) => {
                return Ok(Some(RadarImageData {
                    bytes: decoded.bytes,
                    content_type: decoded.mime_type.to_owned(),
                    browser_displayable: true,
                }));
            }
            Err(error @ SourceAssetError::UnsupportedCompiledTextureFormat(_)) => {
                first_decode_error.get_or_insert(error);
            }
            Err(error) => return Err(map_source_asset_error(error)),
        }
    }

    if let Some((index, mime_type, _)) = display {
        return Ok(Some(RadarImageData {
            bytes: std::mem::take(&mut overview.resources[index].bytes),
            content_type: mime_type.to_owned(),
            browser_displayable: false,
        }));
    }
    if let Some(error) = first_decode_error {
        return Err(map_source_asset_error(error));
    }
    Ok(None)
}

pub(super) fn map_source_asset_error(error: SourceAssetError) -> DomainError {
    match error {
        SourceAssetError::InvalidMapName(map_name) => {
            DomainError::InvalidInput(format!("invalid map name: {map_name:?}"))
        }
        SourceAssetError::RadarOverviewNotFound(map_name)
        | SourceAssetError::OverviewTextNotFound(map_name) => {
            DomainError::NotFound(format!("radar overview for {map_name}"))
        }
        SourceAssetError::Cs2ContentNotFound(path) => DomainError::DependencyUnavailable(format!(
            "CS2 content directory was not found below {}",
            path.display()
        )),
        SourceAssetError::Io { path, source } => DomainError::DependencyUnavailable(format!(
            "unable to read local game asset {}: {source}",
            path.display()
        )),
        SourceAssetError::InvalidPhysics(reason) => DomainError::DependencyUnavailable(format!(
            "local map geometry is unsupported or invalid: {reason}"
        )),
        error @ (SourceAssetError::InvalidKv3(_) | SourceAssetError::InvalidResource { .. }) => {
            DomainError::DependencyUnavailable(format!(
                "local game resource is unsupported or invalid: {error}"
            ))
        }
        error => DomainError::Internal(format!("local game asset is invalid: {error}")),
    }
}
