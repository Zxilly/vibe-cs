use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use chrono::{Duration, Utc};
use tempfile::TempDir;
use vibe_cs_application::{
    PlayerComparisonQuery, PlayerDirectoryQuery, PlayerDirectorySort, PlayerDirectorySortDirection,
    PlayerMatchQuery, PlayerPort, SteamProfileState,
};
use vibe_cs_domain::{AppConfig, DomainError};

use super::{FakeBackend, PLAYER_ID, RuntimePlayerPort, fixture, put_player_match};

#[tokio::test]
async fn exact_player_absence_is_not_not_found_until_projection_coverage_is_complete() {
    let temporary = TempDir::new().expect("temp dir");
    let database_path = temporary.path().join("players.sqlite");
    let storage = vibe_cs_storage::Storage::open(&database_path)
        .await
        .expect("storage");
    put_player_match(
        &storage,
        Utc::now() - Duration::days(1),
        PLAYER_ID,
        "Stale Player",
        10,
    )
    .await;
    rusqlite::Connection::open(&database_path)
        .expect("tamper connection")
        .execute(
            "UPDATE player_match_projection_state \
             SET analysis_updated_at = '2000-01-01T00:00:00Z'",
            [],
        )
        .expect("tamper projection state");
    let port = RuntimePlayerPort::new(storage, temporary.path().join("avatar-cache"));
    let missing = "76561198000000999";

    assert!(matches!(
        port.get(PLAYER_ID.to_owned()).await,
        Err(DomainError::DependencyUnavailable(_))
    ));
    assert!(matches!(
        port.matches(
            PLAYER_ID.to_owned(),
            PlayerMatchQuery {
                page: 1,
                page_size: 20,
            },
        )
        .await,
        Err(DomainError::DependencyUnavailable(_))
    ));
    assert!(matches!(
        port.compare(PlayerComparisonQuery {
            left: PLAYER_ID.to_owned(),
            right: missing.to_owned(),
        })
        .await,
        Err(DomainError::DependencyUnavailable(_))
    ));

    let complete_storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("complete empty storage");
    let complete_port = RuntimePlayerPort::new(
        complete_storage,
        temporary.path().join("complete-avatar-cache"),
    );
    assert!(matches!(
        complete_port.get(PLAYER_ID.to_owned()).await,
        Err(DomainError::NotFound(resource)) if resource == "player"
    ));
    assert!(matches!(
        complete_port
            .matches(
                PLAYER_ID.to_owned(),
                PlayerMatchQuery {
                    page: 1,
                    page_size: 20,
                },
            )
            .await,
        Err(DomainError::NotFound(resource)) if resource == "player"
    ));
}

#[tokio::test]
async fn comparison_uses_one_projection_snapshot_and_one_ordered_enrichment() {
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let mut config = AppConfig::default();
    config.steam.web_api_key = "secret".to_owned();
    storage.put_config(config).await.expect("config");
    let temporary = TempDir::new().expect("temp dir");
    let backend = Arc::new(FakeBackend {
        summary_calls: AtomicUsize::new(0),
        avatar_calls: AtomicUsize::new(0),
    });
    let port = RuntimePlayerPort::new(storage.clone(), temporary.path().join("avatar-cache"))
        .with_backend(backend.clone());
    let older = Utc::now() - Duration::days(2);
    let newer = Utc::now() - Duration::days(1);
    let left = "76561198000000002";
    let right = PLAYER_ID;
    put_player_match(&storage, older, right, "Right", 10).await;
    put_player_match(&storage, newer, left, "Left", 20).await;

    let comparison = port
        .compare(PlayerComparisonQuery {
            left: left.to_owned(),
            right: right.to_owned(),
        })
        .await
        .expect("comparison");

    assert_eq!(
        comparison
            .players
            .iter()
            .map(|player| player.steam_id.as_str())
            .collect::<Vec<_>>(),
        [left, right]
    );
    assert_eq!(comparison.coverage.projected_demos, 2);
    assert_eq!(comparison.coverage.total_analyses, 2);
    assert!(comparison.coverage.projection_complete);
    assert_eq!(backend.summary_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn comparison_rejects_invalid_duplicate_and_missing_players_without_partial_results() {
    let (port, _, _temporary) = fixture(false).await;
    let missing = "76561198000000999";

    for query in [
        PlayerComparisonQuery {
            left: "not-a-steam-id".to_owned(),
            right: PLAYER_ID.to_owned(),
        },
        PlayerComparisonQuery {
            left: PLAYER_ID.to_owned(),
            right: PLAYER_ID.to_owned(),
        },
    ] {
        assert!(matches!(
            port.compare(query).await,
            Err(DomainError::InvalidInput(_))
        ));
    }
    assert!(matches!(
        port.compare(PlayerComparisonQuery {
            left: PLAYER_ID.to_owned(),
            right: missing.to_owned(),
        })
        .await,
        Err(DomainError::NotFound(resource)) if resource.contains(missing)
    ));
}

#[tokio::test]
async fn directory_sorts_the_filtered_projection_before_pagination() {
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let temporary = TempDir::new().expect("temp dir");
    let backend = Arc::new(FakeBackend {
        summary_calls: AtomicUsize::new(0),
        avatar_calls: AtomicUsize::new(0),
    });
    let port = RuntimePlayerPort::new(storage.clone(), temporary.path().join("avatar-cache"))
        .with_backend(backend);
    let played_at = Utc::now() - Duration::days(1);
    put_player_match(&storage, played_at, "76561198000000002", "Higher", 30).await;
    put_player_match(
        &storage,
        played_at - Duration::minutes(1),
        PLAYER_ID,
        "Lower",
        10,
    )
    .await;

    let page = port
        .list(PlayerDirectoryQuery {
            search: None,
            page: Some(1),
            page_size: Some(1),
            sort: PlayerDirectorySort::Kills,
            direction: PlayerDirectorySortDirection::Asc,
        })
        .await
        .expect("sorted directory");

    assert_eq!(page.total, 2);
    assert_eq!(page.items[0].steam_id, PLAYER_ID);
}

#[tokio::test]
async fn configured_profiles_and_avatar_cache_use_backend_truthfully() {
    let (port, backend, _temporary) = fixture(true).await;
    let profile = port.get(PLAYER_ID.to_owned()).await.expect("profile");
    assert_eq!(profile.player.steam.state, SteamProfileState::Available);
    assert_eq!(
        profile.player.steam.avatar_url.as_deref(),
        Some("/api/players/76561198000000001/avatar")
    );
    let first = port.avatar(PLAYER_ID.to_owned()).await.expect("avatar");
    let second = port
        .avatar(PLAYER_ID.to_owned())
        .await
        .expect("cached avatar");
    assert!(!first.cached);
    assert!(second.cached);
    assert_eq!(backend.avatar_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn invalid_ids_and_unbounded_queries_are_rejected() {
    let (port, _, _temporary) = fixture(false).await;
    assert!(matches!(
        port.get("not-a-steam-id".to_owned()).await,
        Err(DomainError::InvalidInput(_))
    ));
    assert!(matches!(
        port.list(PlayerDirectoryQuery {
            search: None,
            page: Some(1),
            page_size: Some(101),
            sort: PlayerDirectorySort::LastMatch,
            direction: PlayerDirectorySortDirection::Desc,
        })
        .await,
        Err(DomainError::InvalidInput(_))
    ));
    assert!(matches!(
        port.avatar(PLAYER_ID.to_owned()).await,
        Err(DomainError::DependencyUnavailable(_))
    ));
}
