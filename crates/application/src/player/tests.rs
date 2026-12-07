use vibe_cs_domain::DomainError;

use super::*;

#[test]
fn player_comparison_query_requires_exact_current_fields() {
    let query = serde_json::from_value::<PlayerComparisonQuery>(serde_json::json!({
        "left": "76561198000000001",
        "right": "76561198000000002"
    }))
    .expect("current comparison query");

    assert_eq!(query.left, "76561198000000001");
    assert_eq!(query.right, "76561198000000002");
    assert!(
        serde_json::from_value::<PlayerComparisonQuery>(serde_json::json!({
            "left": "76561198000000001"
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<PlayerComparisonQuery>(serde_json::json!({
            "left": "76561198000000001",
            "right": "76561198000000002",
            "players": ["76561198000000001", "76561198000000002"]
        }))
        .is_err()
    );
}

#[test]
fn player_match_query_requires_exact_current_fields() {
    let query = serde_json::from_value::<PlayerMatchQuery>(serde_json::json!({
        "page": 2,
        "page_size": 20
    }))
    .expect("current player match query");

    assert_eq!(query.page, 2);
    assert_eq!(query.page_size, 20);
    assert!(
        serde_json::from_value::<PlayerMatchQuery>(serde_json::json!({
            "page_size": 20
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<PlayerMatchQuery>(serde_json::json!({
            "page": 2,
            "page_size": 20,
            "limit": 20
        }))
        .is_err()
    );
}

#[test]
fn player_heatmap_query_rejects_every_control_character() {
    let query = PlayerHeatmapQuery {
        map: "de_mirage\tpoison".to_owned(),
        kind: PlayerHeatmapKind::All,
    };

    assert!(matches!(
        query.validate(),
        Err(DomainError::InvalidInput(_))
    ));
}

#[test]
fn player_profile_uses_only_the_current_identity_shape() {
    let current = serde_json::json!({
        "player": {
            "steam_id": "76561198000000001",
            "name": "Local Player",
            "aliases": [],
            "aliases_total": 0,
            "last_team": null,
            "last_match_date": null,
            "last_cataloged_at": "2026-08-13T00:00:00Z",
            "stats": {
                "matches": 2,
                "kills": 30,
                "deaths": 20,
                "assists": 8,
                "headshots": 15,
                "damage": 3200,
                "average_adr": 82.25,
                "average_kill_death_ratio": 1.5
            },
            "steam": {
                "state": "not_configured",
                "persona_name": null,
                "real_name": null,
                "profile_url": null,
                "country_code": null,
                "persona_state": null,
                "last_logoff": null,
                "created_at": null,
                "avatar_url": null,
                "reason": "Steam Web API key is not configured"
            }
        },
        "coverage": {
            "projected_demos": 2,
            "total_analyses": 2,
            "projection_complete": true
        }
    });

    serde_json::from_value::<PlayerProfile>(current.clone()).expect("current player profile");
    let mut missing_alias_count = current.clone();
    missing_alias_count["player"]
        .as_object_mut()
        .expect("player object")
        .remove("aliases_total");
    assert!(serde_json::from_value::<PlayerProfile>(missing_alias_count).is_err());
    let mut retired = current;
    retired["scanned_demos"] = serde_json::json!(2);
    assert!(serde_json::from_value::<PlayerProfile>(retired).is_err());
}

#[test]
fn player_match_uses_nullable_match_truth_and_explicit_catalog_time_only() {
    let current = serde_json::json!({
        "demo_id": "ee98d419-cf81-4a3a-831f-e0e19882d3b0",
        "demo_name": "M1 Mirage",
        "map_name": "de_mirage",
        "match_date": null,
        "cataloged_at": "2026-08-13T16:51:52.817524300Z",
        "team": "FURIA",
        "kills": 9,
        "deaths": 14,
        "assists": 6,
        "headshots": 6,
        "damage": 1638,
        "adr": 78.0,
        "kill_death_ratio": 0.642_857_142_857_142_9
    });
    serde_json::from_value::<PlayerMatch>(current.clone()).expect("current player match");

    let mut retired = current;
    retired["played_at"] = retired["cataloged_at"].take();
    retired.as_object_mut().unwrap().remove("cataloged_at");
    assert!(serde_json::from_value::<PlayerMatch>(retired).is_err());
}

#[test]
fn player_match_page_requires_the_exact_requested_steam_identity() {
    let current = serde_json::json!({
        "steam_id": "76561198000000001",
        "items": [],
        "total": 0,
        "page": 1,
        "page_size": 20,
        "coverage": {
            "projected_demos": 2,
            "total_analyses": 2,
            "projection_complete": true
        }
    });
    serde_json::from_value::<PlayerMatchPage>(current.clone()).expect("identity-bound match page");
    let mut missing_identity = current;
    missing_identity
        .as_object_mut()
        .expect("match page object")
        .remove("steam_id");
    assert!(serde_json::from_value::<PlayerMatchPage>(missing_identity).is_err());
}

#[test]
fn player_directory_metrics_use_only_explicit_kill_death_ratio_names() {
    let aggregate = serde_json::json!({
        "matches": 2,
        "kills": 30,
        "deaths": 20,
        "assists": 7,
        "headshots": 12,
        "damage": 2_800,
        "average_adr": 70.0,
        "average_kill_death_ratio": 1.5
    });
    assert!(serde_json::from_value::<PlayerAggregateStats>(aggregate.clone()).is_ok());

    let mut retired = aggregate;
    retired["average_rating"] = retired["average_kill_death_ratio"].take();
    retired
        .as_object_mut()
        .unwrap()
        .remove("average_kill_death_ratio");
    assert!(serde_json::from_value::<PlayerAggregateStats>(retired).is_err());
}
