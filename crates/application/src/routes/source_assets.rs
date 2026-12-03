use std::collections::BTreeMap;

use axum::{
    Json, Router,
    body::Body,
    extract::{Path, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{
    AgentAppearance, ApiError, ApiResult, AppState, GloveAppearance, InstalledAssetRequest,
    MapAssetRequest, MapGeometryCacheSummary, PlayerAssetRole, RadarOverviewData,
    WeaponDecorations, WeaponPaint, extract::ApiQuery,
};

const PLAYER_ASSET: &str = "application/vnd.vibe-cs.player-asset";

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/maps/{map_name}/radar", get(radar_image))
        .route("/api/maps/{map_name}/radar/metadata", get(radar_metadata))
        .route(
            "/api/source-assets/map-geometry",
            get(map_geometry_cache).delete(clear_map_geometry_cache),
        )
        .route("/api/source-assets/map-scene/{map_name}", get(map_scene))
        .route(
            "/api/source-assets/map-light-probes/{map_name}",
            get(map_light_probes),
        )
        .route("/api/source-assets/player-kit", get(player_kit))
        .route("/api/source-assets/utility-sprites", get(utility_sprites))
        .route("/api/source-assets/agents/{character}", get(agent))
        .route("/api/source-assets/weapons/{item}", get(weapon))
        .route("/api/source-assets/hud-icons", get(hud_icons))
}

async fn hud_icons(State(state): State<AppState>) -> ApiResult<Json<BTreeMap<String, String>>> {
    Ok(Json(state.source_assets.hud_icons().await?))
}

async fn map_geometry_cache(
    State(state): State<AppState>,
) -> ApiResult<Json<MapGeometryCacheSummary>> {
    Ok(Json(state.source_assets.map_geometry_cache().await?))
}

async fn clear_map_geometry_cache(State(state): State<AppState>) -> ApiResult<StatusCode> {
    state.source_assets.clear_map_geometry_cache().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn map_scene(
    State(state): State<AppState>,
    Path(map_name): Path<String>,
) -> ApiResult<Response> {
    let scene = state
        .source_assets
        .map_asset(map_name, MapAssetRequest::Scene)
        .await?;
    Ok(artifact(scene, "application/vnd.vibe-cs.map-scene"))
}

async fn map_light_probes(
    State(state): State<AppState>,
    Path(map_name): Path<String>,
) -> ApiResult<Response> {
    let probes = state
        .source_assets
        .map_asset(map_name, MapAssetRequest::LightProbes)
        .await?;
    Ok(artifact(probes, "application/vnd.vibe-cs.map-light-probes"))
}

async fn player_kit(State(state): State<AppState>) -> ApiResult<Response> {
    player_asset(&state, InstalledAssetRequest::Kit).await
}

async fn utility_sprites(State(state): State<AppState>) -> ApiResult<Response> {
    let bytes = state
        .source_assets
        .installed_asset(InstalledAssetRequest::UtilitySprites)
        .await?;
    Ok(artifact(bytes, "application/octet-stream"))
}

#[derive(Debug, Deserialize)]
struct AgentQuery {
    #[serde(default)]
    role: PlayerAssetRole,
    mesh_group_mask: Option<String>,
    glove: Option<u16>,
    kit: Option<u32>,
    seed: Option<u32>,
    wear: Option<f32>,
}

async fn agent(
    State(state): State<AppState>,
    Path(character): Path<String>,
    ApiQuery(query): ApiQuery<AgentQuery>,
) -> ApiResult<Response> {
    let character = item_definition(&character)?;
    let mesh_group_mask = query
        .mesh_group_mask
        .as_deref()
        .map(|mask| {
            u64::from_str_radix(mask, 16)
                .map_err(|_| ApiError::invalid("mesh group mask must be hexadecimal"))
        })
        .transpose()?;
    let paint = optional_paint(query.kit, query.seed, query.wear)?;
    let glove = query.glove.map(|item| GloveAppearance { item, paint });
    player_asset(
        &state,
        InstalledAssetRequest::Agent {
            character,
            appearance: AgentAppearance {
                mesh_group_mask: match query.role {
                    PlayerAssetRole::ThirdPerson => mesh_group_mask,
                    PlayerAssetRole::FirstPerson => None,
                },
                glove,
                role: query.role,
            },
        },
    )
    .await
}

/// `kit` omitted or 0 asks for the weapon unskinned, whatever `seed` and
/// `wear` say; any other kit needs both.
#[derive(Debug, Deserialize)]
struct WeaponQuery {
    #[serde(default)]
    role: PlayerAssetRole,
    kit: Option<u32>,
    seed: Option<u32>,
    wear: Option<f32>,
    decorations: Option<String>,
}

async fn weapon(
    State(state): State<AppState>,
    Path(item): Path<String>,
    ApiQuery(query): ApiQuery<WeaponQuery>,
) -> ApiResult<Response> {
    let item = item_definition(&item)?;
    let paint = optional_paint(query.kit, query.seed, query.wear)?;
    let decorations = query
        .decorations
        .as_deref()
        .map(|encoded| {
            if encoded.len() > 1024 {
                return Err(ApiError::invalid("weapon decorations exceed their bound"));
            }
            serde_json::from_str::<WeaponDecorations>(encoded)
                .map_err(|_| ApiError::invalid("invalid weapon decorations"))
        })
        .transpose()?
        .unwrap_or_default();
    player_asset(
        &state,
        InstalledAssetRequest::Weapon {
            item,
            paint,
            decorations: WeaponDecorations {
                role: query.role,
                ..decorations
            },
        },
    )
    .await
}

fn optional_paint(
    kit: Option<u32>,
    seed: Option<u32>,
    wear: Option<f32>,
) -> ApiResult<Option<WeaponPaint>> {
    Ok(match kit.and_then(std::num::NonZeroU32::new) {
        None => None,
        Some(kit) => {
            let (Some(seed), Some(wear)) = (seed, wear) else {
                return Err(ApiError::invalid("a paint kit needs a seed and a wear"));
            };
            Some(
                WeaponPaint::new(kit, seed, wear)
                    .ok_or_else(|| ApiError::invalid("wear must lie between 0 and 1"))?,
            )
        }
    })
}

fn item_definition(value: &str) -> ApiResult<u16> {
    value
        .parse()
        .map_err(|_| ApiError::invalid("an item definition index is a number below 65536"))
}

async fn player_asset(state: &AppState, request: InstalledAssetRequest) -> ApiResult<Response> {
    let bytes = state.source_assets.installed_asset(request).await?;
    Ok(artifact(bytes, PLAYER_ASSET))
}

/// A generated binary artifact.
fn artifact(bytes: Vec<u8>, content_type: &'static str) -> Response {
    let mut response = Body::from(bytes).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    // The source package fingerprint is checked on every request. A browser's
    // day-long cache must not hide a CS2 update or a cache cleanup.
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

/// The radar overview transform published by `/api/maps/{map}/radar/metadata`.
#[derive(Debug, Serialize, TS)]
#[ts(export)]
struct RadarTransformResponse {
    pos_x: f64,
    pos_y: f64,
    scale: f64,
    rotate: bool,
    zoom: Option<f64>,
}

/// Radar overview metadata. `image_url` points at this service's own radar
/// route, never at a third-party image host.
#[derive(Debug, Serialize, TS)]
#[ts(export)]
struct RadarMetadataResponse {
    map_name: String,
    transform: Option<RadarTransformResponse>,
    image_url: Option<String>,
    image_mime: Option<String>,
    browser_displayable: bool,
}

async fn load_overview(state: &AppState, map_name: String) -> ApiResult<RadarOverviewData> {
    state
        .source_assets
        .radar_overview(map_name)
        .await
        .map_err(Into::into)
}

async fn radar_metadata(
    State(state): State<AppState>,
    Path(map_name): Path<String>,
) -> ApiResult<Json<RadarMetadataResponse>> {
    let overview = load_overview(&state, map_name).await?;
    let image_url = overview
        .image
        .as_ref()
        .map(|_| format!("/api/maps/{}/radar", overview.map_name));
    let image_mime = overview
        .image
        .as_ref()
        .map(|image| image.content_type.clone());
    let browser_displayable = overview
        .image
        .as_ref()
        .is_some_and(|image| image.browser_displayable);
    Ok(Json(RadarMetadataResponse {
        map_name: overview.map_name,
        transform: overview.transform.map(|transform| RadarTransformResponse {
            pos_x: transform.position_x,
            pos_y: transform.position_y,
            scale: transform.scale,
            rotate: transform.rotate,
            zoom: transform.zoom,
        }),
        image_url,
        image_mime,
        browser_displayable,
    }))
}

async fn radar_image(
    State(state): State<AppState>,
    Path(map_name): Path<String>,
) -> ApiResult<Response> {
    let overview = load_overview(&state, map_name).await?;
    let image = overview
        .image
        .ok_or_else(|| ApiError::not_found("radar image"))?;
    let content_type = HeaderValue::from_str(&image.content_type).map_err(|_| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "invalid_asset_content_type",
            "Radar asset adapter returned an invalid content type",
        )
    })?;
    let mut response = Body::from(image.bytes).into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, content_type);
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=86400"),
    );
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok(response)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use async_trait::async_trait;
    use axum::body::to_bytes;
    use vibe_cs_domain::DomainError;

    use super::*;
    use crate::{RadarImageData, RadarTransformData, SourceAssetPort};

    #[derive(Debug)]
    struct FixtureAssets;

    #[async_trait]
    impl SourceAssetPort for FixtureAssets {
        async fn hud_icons(&self) -> Result<BTreeMap<String, String>, DomainError> {
            Ok(BTreeMap::from([(
                "equipment/ak47".to_owned(),
                "<svg/>".to_owned(),
            )]))
        }
        async fn map_asset(
            &self,
            map_name: String,
            request: MapAssetRequest,
        ) -> Result<Vec<u8>, DomainError> {
            if map_name == "de_absent" {
                return Err(DomainError::DependencyUnavailable("map scene".to_owned()));
            }
            Ok(match request {
                MapAssetRequest::Scene => b"VMSCfixture".to_vec(),
                MapAssetRequest::LightProbes => b"VLPVfixture".to_vec(),
            })
        }
        /// Echoes the request, or stands for an installation without that agent.
        async fn installed_asset(
            &self,
            request: InstalledAssetRequest,
        ) -> Result<Vec<u8>, DomainError> {
            if request
                == (InstalledAssetRequest::Agent {
                    character: 1,
                    appearance: AgentAppearance::default(),
                })
            {
                return Err(DomainError::DependencyUnavailable("agent".to_owned()));
            }
            Ok(format!("{request:?}").into_bytes())
        }
        async fn map_geometry_cache(&self) -> Result<MapGeometryCacheSummary, DomainError> {
            Ok(MapGeometryCacheSummary {
                files: 1,
                bytes: 11,
            })
        }
        async fn clear_map_geometry_cache(&self) -> Result<(), DomainError> {
            Ok(())
        }

        async fn radar_overview(&self, map_name: String) -> Result<RadarOverviewData, DomainError> {
            Ok(RadarOverviewData {
                map_name: map_name.to_ascii_lowercase(),
                transform: Some(RadarTransformData {
                    position_x: -2_048.0,
                    position_y: 3_072.0,
                    scale: 4.0,
                    rotate: false,
                    zoom: None,
                }),
                image: Some(RadarImageData {
                    bytes: b"\x89PNGfixture".to_vec(),
                    content_type: "image/png".to_owned(),
                    browser_displayable: true,
                }),
            })
        }
    }

    async fn test_state() -> (tempfile::TempDir, AppState) {
        let directory = tempfile::tempdir().expect("temporary directory");
        let storage = vibe_cs_storage::Storage::open_in_memory()
            .await
            .expect("storage");
        let state = AppState::new(storage, directory.path().to_path_buf())
            .with_source_assets(Arc::new(FixtureAssets));
        (directory, state)
    }

    #[tokio::test]
    async fn metadata_exposes_only_the_local_asset_route_and_transform() {
        let (_directory, state) = test_state().await;
        let Json(metadata) = radar_metadata(State(state), Path("DE_SAFE".to_owned()))
            .await
            .expect("metadata");

        assert_eq!(metadata.map_name, "de_safe");
        assert_eq!(
            metadata.image_url.as_deref(),
            Some("/api/maps/de_safe/radar")
        );
        assert_eq!(metadata.image_mime.as_deref(), Some("image/png"));
        assert!(metadata.browser_displayable);
        assert!((metadata.transform.expect("transform").scale - 4.0).abs() < f64::EPSILON);
    }

    #[tokio::test]
    async fn image_response_preserves_verified_mime_and_hardening_headers() {
        let (_directory, state) = test_state().await;
        let response = radar_image(State(state), Path("de_safe".to_owned()))
            .await
            .expect("image");

        assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
        assert_eq!(
            response.headers()[header::X_CONTENT_TYPE_OPTIONS],
            "nosniff"
        );
        assert_eq!(
            to_bytes(response.into_body(), 64).await.expect("body"),
            &b"\x89PNGfixture"[..]
        );
    }

    #[tokio::test]
    async fn hud_icons_are_published_by_name() {
        use axum::http::Request;
        use tower::ServiceExt;
        let (_directory, state) = test_state().await;
        let response = router()
            .with_state(state)
            .oneshot(
                Request::builder()
                    .uri("/api/source-assets/hud-icons")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            to_bytes(response.into_body(), 64).await.unwrap(),
            &br#"{"equipment/ak47":"<svg/>"}"#[..]
        );
    }

    #[tokio::test]
    async fn map_routes_dispatch_the_scene_cache_summary_and_cleanup() {
        use axum::http::Request;
        use tower::ServiceExt;
        let (_directory, state) = test_state().await;
        let app = router().with_state(state);
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/source-assets/map-scene/de_safe")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/vnd.vibe-cs.map-scene"
        );
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(
            response.headers()[header::X_CONTENT_TYPE_OPTIONS],
            "nosniff"
        );
        assert_eq!(
            to_bytes(response.into_body(), 64).await.unwrap(),
            &b"VMSCfixture"[..]
        );
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/source-assets/map-light-probes/de_safe")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/vnd.vibe-cs.map-light-probes"
        );
        assert_eq!(
            to_bytes(response.into_body(), 64).await.unwrap(),
            &b"VLPVfixture"[..]
        );
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/source-assets/map-scene/de_absent")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/source-assets/map-geometry")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let summary: MapGeometryCacheSummary =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(
            summary,
            MapGeometryCacheSummary {
                files: 1,
                bytes: 11
            }
        );
        let response = app
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/source-assets/map-geometry")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
    }

    #[tokio::test]
    async fn player_routes_validate_their_parameters_and_carry_the_artifact() {
        use std::num::NonZeroU32;

        use axum::http::Request;
        use tower::ServiceExt;
        let (_directory, state) = test_state().await;
        let app = router().with_state(state);
        let get = |uri: &str| {
            app.clone().oneshot(
                Request::builder()
                    .uri(format!("/api/source-assets/{uri}"))
                    .body(Body::empty())
                    .unwrap(),
            )
        };
        let painted = |kit, seed, wear| InstalledAssetRequest::Weapon {
            item: 7,
            paint: Some(WeaponPaint::new(NonZeroU32::new(kit).unwrap(), seed, wear).unwrap()),
            decorations: WeaponDecorations::default(),
        };
        let unskinned = InstalledAssetRequest::Weapon {
            item: 7,
            paint: None,
            decorations: WeaponDecorations::default(),
        };
        for (uri, request) in [
            ("player-kit", InstalledAssetRequest::Kit),
            ("utility-sprites", InstalledAssetRequest::UtilitySprites),
            (
                "agents/5037",
                InstalledAssetRequest::Agent {
                    character: 5037,
                    appearance: AgentAppearance::default(),
                },
            ),
            ("weapons/7", unskinned),
            (
                "agents/5037?role=firstperson&mesh_group_mask=ff&glove=5030",
                InstalledAssetRequest::Agent {
                    character: 5037,
                    appearance: AgentAppearance {
                        role: PlayerAssetRole::FirstPerson,
                        glove: Some(GloveAppearance {
                            item: 5030,
                            paint: None,
                        }),
                        ..AgentAppearance::default()
                    },
                },
            ),
            (
                "weapons/7?role=firstperson",
                InstalledAssetRequest::Weapon {
                    item: 7,
                    paint: None,
                    decorations: WeaponDecorations {
                        role: PlayerAssetRole::FirstPerson,
                        ..WeaponDecorations::default()
                    },
                },
            ),
            ("weapons/7?kit=0&seed=3&wear=0.5", unskinned),
            (
                "weapons/7?kit=44&seed=661&wear=0.1549",
                painted(44, 661, 0.15),
            ),
            ("weapons/7?kit=44&seed=0&wear=1", painted(44, 0, 1.0)),
        ] {
            let response = get(uri).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{uri}");
            let expected_type = if request == InstalledAssetRequest::UtilitySprites {
                "application/octet-stream"
            } else {
                PLAYER_ASSET
            };
            assert_eq!(response.headers()[header::CONTENT_TYPE], expected_type);
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            assert_eq!(
                response.headers()[header::X_CONTENT_TYPE_OPTIONS],
                "nosniff"
            );
            assert_eq!(
                to_bytes(response.into_body(), 256).await.unwrap(),
                format!("{request:?}").as_bytes(),
                "{uri}"
            );
        }
        for uri in [
            "agents/x",
            "agents/65536",
            "agents/-1",
            "agents/5037?role=world",
            "weapons/7?role=pov",
            "weapons/7?kit=44",
            "weapons/7?kit=44&seed=1",
            "weapons/7?kit=44&seed=1&wear=1.01",
            "weapons/7?kit=44&seed=1&wear=-0.1",
            "weapons/7?kit=44&seed=1&wear=NaN",
            "weapons/7?kit=44&seed=1&wear=inf",
            "weapons/7?kit=-1",
        ] {
            let response = get(uri).await.unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{uri}");
        }
        let response = get("agents/1").await.unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
}
