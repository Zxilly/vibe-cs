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
    let mut missing_alias_count = current;
    missing_alias_count["player"]
        .as_object_mut()
        .expect("player object")
        .remove("aliases_total");
    assert!(serde_json::from_value::<PlayerProfile>(missing_alias_count).is_err());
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
