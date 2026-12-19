use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::{body::to_bytes, http::Request};
use chrono::{TimeZone, Utc};
use tower::ServiceExt;
use vibe_cs_domain::DomainError;

use super::*;
use crate::{
    AvatarCacheCleanup, AvatarCacheStatus, PlayerAggregateStats, PlayerComparison,
    PlayerComparisonQuery, PlayerDirectoryItem, PlayerDirectorySort, PlayerDirectorySortDirection,
    PlayerHeatmap, PlayerHeatmapKind, PlayerHeatmapPoint, PlayerHeatmapQuery, PlayerPort,
    PlayerProjectionCoverage, PlayerSteamProfile,
};

const PLAYER_ID: &str = "76561198000000001";

#[derive(Debug)]
struct FixturePlayers {
    last_query: Mutex<Option<PlayerDirectoryQuery>>,
    last_comparison: Mutex<Option<PlayerComparisonQuery>>,
}

impl FixturePlayers {
    fn new() -> Self {
        Self {
            last_query: Mutex::new(None),
            last_comparison: Mutex::new(None),
        }
    }
}

#[async_trait]
impl PlayerPort for FixturePlayers {
    async fn list(&self, query: PlayerDirectoryQuery) -> Result<PlayerDirectoryPage, DomainError> {
        *self.last_query.lock().expect("query lock") = Some(query);
        Ok(PlayerDirectoryPage {
            items: Vec::new(),
            total: 0,
            page: 2,
            page_size: 25,
            coverage: coverage(12),
        })
    }

    async fn get(&self, steam_id: String) -> Result<PlayerProfile, DomainError> {
        Ok(PlayerProfile {
            player: PlayerDirectoryItem {
                steam_id,
                name: "Local Player".to_owned(),
                aliases: Vec::new(),
                aliases_total: 0,
                last_team: None,
                last_match_date: None,
                last_cataloged_at: Utc.timestamp_opt(1_700_000_000, 0).unwrap(),
                stats: PlayerAggregateStats::default(),
                steam: PlayerSteamProfile::not_configured(),
            },
            coverage: coverage(1),
        })
    }

    async fn matches(
        &self,
        steam_id: String,
        query: PlayerMatchQuery,
    ) -> Result<PlayerMatchPage, DomainError> {
        Ok(PlayerMatchPage {
            steam_id,
            items: Vec::new(),
            total: 0,
            page: query.page,
            page_size: query.page_size,
            coverage: coverage(12),
        })
    }

    async fn maps(
        &self,
        steam_id: String,
        query: PlayerMapQuery,
    ) -> Result<PlayerMapPage, DomainError> {
        Ok(PlayerMapPage {
            steam_id,
            items: Vec::new(),
            total: 0,
            page: query.page,
            page_size: query.page_size,
            coverage: coverage(12),
        })
    }

    async fn heatmap(
        &self,
        steam_id: String,
        query: PlayerHeatmapQuery,
    ) -> Result<PlayerHeatmap, DomainError> {
        Ok(PlayerHeatmap {
            steam_id,
            map_name: query.map,
            points: vec![PlayerHeatmapPoint {
                demo_id: uuid::Uuid::nil(),
                evidence_id: "demo:00000000-0000-0000-0000-000000000000/event:kill-640".to_owned(),
                round: 7,
                tick: 640,
                kind: PlayerHeatmapKind::Kills,
                x: 100.0,
                y: 200.0,
                floor: 1,
                analysis_href:
                    "/analysis?demo=00000000-0000-0000-0000-000000000000&tab=rounds&round=7&tick=640"
                        .to_owned(),
                replay_href:
                    "/analysis?demo=00000000-0000-0000-0000-000000000000&tab=replay&round=7&tick=640"
                        .to_owned(),
            }],
            total: 1,
            maximum_points: 5_000,
            complete: true,
            coverage: coverage(12),
        })
    }

    async fn compare(&self, query: PlayerComparisonQuery) -> Result<PlayerComparison, DomainError> {
        *self.last_comparison.lock().expect("comparison lock") = Some(query.clone());
        let player = |steam_id: String| PlayerDirectoryItem {
            steam_id,
            name: "Local Player".to_owned(),
            aliases: Vec::new(),
            aliases_total: 0,
            last_team: None,
            last_match_date: None,
            last_cataloged_at: Utc.timestamp_opt(1_700_000_000, 0).unwrap(),
            stats: PlayerAggregateStats::default(),
            steam: PlayerSteamProfile::not_configured(),
        };
        Ok(PlayerComparison {
            players: [player(query.left), player(query.right)],
            coverage: coverage(12),
        })
    }

    async fn avatar(&self, _steam_id: String) -> Result<PlayerAvatar, DomainError> {
        Ok(PlayerAvatar {
            bytes: b"fixture-avatar".to_vec(),
            content_type: "image/jpeg".to_owned(),
            etag: "\"sha256-fixture\"".to_owned(),
            last_modified: Utc.timestamp_opt(1_700_000_000, 0).unwrap(),
            cached: true,
        })
    }

    async fn avatar_cache_status(&self) -> Result<AvatarCacheStatus, DomainError> {
        Ok(AvatarCacheStatus {
            entries: 1,
            bytes: 14,
            maximum_entries: 500,
            maximum_bytes: 64 * 1024 * 1024,
            scan_complete: true,
            checked_at: Utc.timestamp_opt(1_700_000_000, 0).unwrap(),
        })
    }

    async fn clear_avatar_cache(&self) -> Result<AvatarCacheCleanup, DomainError> {
        Ok(AvatarCacheCleanup {
            removed_entries: 1,
            freed_bytes: 14,
            failed_entries: 0,
            scan_complete: true,
            completed_at: Utc.timestamp_opt(1_700_000_000, 0).unwrap(),
        })
    }
}

const fn coverage(projected_demos: u64) -> PlayerProjectionCoverage {
    PlayerProjectionCoverage {
        projected_demos,
        total_analyses: projected_demos,
        projection_complete: true,
    }
}

async fn test_state(players: Arc<FixturePlayers>) -> (tempfile::TempDir, AppState) {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let state = AppState::new(storage, directory.path().to_path_buf()).with_players(players);
    (directory, state)
}

#[tokio::test]
async fn player_list_forwards_bounded_query_fields() {
    let players = Arc::new(FixturePlayers::new());
    let (_directory, state) = test_state(Arc::clone(&players)).await;
    let query = PlayerDirectoryQuery {
        search: Some("local".to_owned()),
        page: Some(2),
        page_size: Some(25),
        sort: PlayerDirectorySort::Kills,
        direction: PlayerDirectorySortDirection::Asc,
    };

    let Json(page) = list_players(State(state), ApiQuery(query.clone()))
        .await
        .expect("player page");

    assert_eq!(page.page, 2);
    assert_eq!(
        players.last_query.lock().expect("query lock").as_ref(),
        Some(&query)
    );
}

#[tokio::test]
async fn player_comparison_forwards_two_explicit_ordered_ids() {
    let players = Arc::new(FixturePlayers::new());
    let (_directory, state) = test_state(Arc::clone(&players)).await;
    let query = PlayerComparisonQuery {
        left: PLAYER_ID.to_owned(),
        right: "76561198000000002".to_owned(),
    };

    let response = router()
        .with_state(state)
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/players/compare?left={}&right={}",
                    query.left, query.right
                ))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let comparison: PlayerComparison = serde_json::from_slice(
        &to_bytes(response.into_body(), 64 * 1024)
            .await
            .expect("comparison body"),
    )
    .expect("player comparison");

    assert_eq!(
        comparison
            .players
            .iter()
            .map(|player| player.steam_id.as_str())
            .collect::<Vec<_>>(),
        [query.left.as_str(), query.right.as_str()]
    );
    assert_eq!(
        players
            .last_comparison
            .lock()
            .expect("comparison lock")
            .as_ref(),
        Some(&query)
    );
}

#[tokio::test]
async fn player_matches_route_returns_the_exact_requested_page() {
    let players = Arc::new(FixturePlayers::new());
    let (_directory, state) = test_state(players).await;
    let response = router()
        .with_state(state)
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/players/{PLAYER_ID}/matches?page=2&page_size=20"
                ))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::OK);
    let page: serde_json::Value = serde_json::from_slice(
        &to_bytes(response.into_body(), 64 * 1024)
            .await
            .expect("player matches body"),
    )
    .expect("player matches page");
    assert_eq!(page["page"], 2);
    assert_eq!(page["page_size"], 20);
    assert_eq!(page["steam_id"], "76561198000000001");
    assert_eq!(page["coverage"]["projected_demos"], 12);
    assert_eq!(page["coverage"]["total_analyses"], 12);
    assert_eq!(page["coverage"]["projection_complete"], true);
    assert_eq!(page["items"], serde_json::json!([]));
}

#[tokio::test]
async fn player_maps_route_returns_the_exact_requested_page() {
    let players = Arc::new(FixturePlayers::new());
    let (_directory, state) = test_state(players).await;
    let response = router()
        .with_state(state)
        .oneshot(
            Request::builder()
                .uri(format!("/api/players/{PLAYER_ID}/maps?page=2&page_size=20"))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::OK);
    let page: serde_json::Value = serde_json::from_slice(
        &to_bytes(response.into_body(), 64 * 1024)
            .await
            .expect("player maps body"),
    )
    .expect("player maps page");
    assert_eq!(page["page"], 2);
    assert_eq!(page["page_size"], 20);
    assert_eq!(page["steam_id"], PLAYER_ID);
    assert_eq!(page["coverage"]["projected_demos"], 12);
    assert_eq!(page["coverage"]["total_analyses"], 12);
    assert_eq!(page["coverage"]["projection_complete"], true);
    assert_eq!(page["items"], serde_json::json!([]));
}

#[tokio::test]
async fn player_heatmap_route_returns_exact_map_scoped_evidence() {
    let players = Arc::new(FixturePlayers::new());
    let (_directory, state) = test_state(players).await;
    let response = router()
        .with_state(state)
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/players/{PLAYER_ID}/heatmap?map=de_mirage&kind=all"
                ))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::OK);
    let heatmap: serde_json::Value = serde_json::from_slice(
        &to_bytes(response.into_body(), 64 * 1024)
            .await
            .expect("player heatmap body"),
    )
    .expect("player heatmap");
    assert_eq!(heatmap["steam_id"], PLAYER_ID);
    assert_eq!(heatmap["map_name"], "de_mirage");
    assert_eq!(heatmap["total"], 1);
    assert_eq!(heatmap["points"][0]["kind"], "kills");
    assert_eq!(heatmap["points"][0]["round"], 7);
    assert_eq!(heatmap["coverage"]["projection_complete"], true);
}

#[tokio::test]
async fn player_matches_route_rejects_missing_unknown_and_out_of_range_query_fields() {
    let players = Arc::new(FixturePlayers::new());
    let (_directory, state) = test_state(players).await;
    let dispatcher = router().with_state(state);

    for uri in [
        format!("/api/players/{PLAYER_ID}/matches?page_size=20"),
        format!("/api/players/{PLAYER_ID}/matches?page=1"),
        format!("/api/players/{PLAYER_ID}/matches?page=1&page_size=20&limit=20"),
        format!("/api/players/{PLAYER_ID}/matches?page=0&page_size=20"),
        format!("/api/players/{PLAYER_ID}/matches?page=10001&page_size=20"),
        format!("/api/players/{PLAYER_ID}/matches?page=1&page_size=0"),
        format!("/api/players/{PLAYER_ID}/matches?page=1&page_size=101"),
    ] {
        let response = dispatcher
            .clone()
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn player_comparison_route_rejects_missing_and_unknown_query_fields() {
    let players = Arc::new(FixturePlayers::new());
    let (_directory, state) = test_state(players).await;
    let dispatcher = router().with_state(state);

    for uri in [
        format!("/api/players/compare?left={PLAYER_ID}"),
        format!("/api/players/compare?left={PLAYER_ID}&right=76561198000000002&players=all"),
    ] {
        let response = dispatcher
            .clone()
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn avatar_get_and_head_return_identical_metadata() {
    let players = Arc::new(FixturePlayers::new());
    let (_directory, state) = test_state(players).await;

    let get = get_avatar(State(state.clone()), Path(PLAYER_ID.to_owned()))
        .await
        .expect("GET avatar");
    let head = head_avatar(State(state), Path(PLAYER_ID.to_owned()))
        .await
        .expect("HEAD avatar");

    for name in [
        header::CONTENT_TYPE,
        header::CONTENT_LENGTH,
        header::ETAG,
        header::LAST_MODIFIED,
        header::CACHE_CONTROL,
        header::X_CONTENT_TYPE_OPTIONS,
        AVATAR_CACHE_HEADER,
    ] {
        assert_eq!(get.headers().get(&name), head.headers().get(&name));
    }
    assert_eq!(get.headers()[header::CONTENT_TYPE], "image/jpeg");
    assert_eq!(get.headers()[header::CONTENT_LENGTH], "14");
    assert_eq!(get.headers()[AVATAR_CACHE_HEADER], "hit");
    assert_eq!(
        to_bytes(get.into_body(), 1024).await.expect("GET body"),
        &b"fixture-avatar"[..]
    );
    assert_eq!(
        to_bytes(head.into_body(), 1024)
            .await
            .expect("HEAD body")
            .len(),
        0
    );
}
