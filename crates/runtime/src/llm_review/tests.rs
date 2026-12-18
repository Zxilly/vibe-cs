use std::collections::BTreeSet;

use chrono::Utc;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use url::Url;
use uuid::Uuid;
use vibe_cs_application::{LlmReviewRequest, ReviewPort, ReviewScope, ReviewTone};
use vibe_cs_domain::{
    AppConfig, Highlight, HighlightKind, MatchAnalysis, PlayerStats, RoundSummary, TeamSummary,
};
use vibe_cs_integrations::StructuredCommentary;
use vibe_cs_storage::Storage;

use super::{
    RuntimeReviewPort,
    client::{validate_citations, validate_provider_url},
    evidence::build_evidence,
};

async fn persist_completed_analysis(storage: &vibe_cs_storage::Storage, analysis: MatchAnalysis) {
    let demo = storage.get_demo(analysis.demo_id).await.unwrap().unwrap();
    let fingerprint = vibe_cs_domain::AnalysisInputFingerprint {
        sha256: demo.content_sha256.unwrap(),
        size: demo.file_size,
    };
    storage
        .set_demo_status(demo.id, vibe_cs_domain::DemoStatus::Discovered)
        .await
        .unwrap();
    let run_id = storage.start_analysis_run(demo.id).await.unwrap().run.id;
    storage
        .bind_analysis_run_input(run_id, fingerprint.clone())
        .await
        .unwrap();
    storage.mark_analysis_parser_started(run_id).await.unwrap();
    storage
        .mark_analysis_input_revalidation_started(run_id)
        .await
        .unwrap();
    storage
        .mark_analysis_projection_started(run_id)
        .await
        .unwrap();
    storage
        .complete_analysis_run(run_id, analysis, fingerprint)
        .await
        .unwrap();
}

fn analysis() -> MatchAnalysis {
    MatchAnalysis {
        demo_id: Uuid::nil(),
        map_name: "de_mirage".to_owned(),
        tick_rate: 64.0,
        duration_seconds: 1_200.0,
        verified_total_ticks: None,
        timeline_events: std::collections::BTreeMap::new(),
        teams: vec![TeamSummary {
            name: "Alpha".to_owned(),
            side: "A".to_owned(),
            score: 13,
            players: vec!["p1".to_owned()],
        }],
        players: vec![
            PlayerStats {
                steam_id: "p1".to_owned(),
                spectator_slot: None,
                name: "Alice".to_owned(),
                team: "A".to_owned(),
                kills: 20,
                deaths: 10,
                assists: 5,
                headshots: 10,
                damage: 2_000,
                adr: 100.0,
                kill_death_ratio: 1.3,
                score: 42,
            },
            PlayerStats {
                steam_id: "p2".to_owned(),
                spectator_slot: None,
                name: "Bob".to_owned(),
                team: "B".to_owned(),
                kills: 10,
                deaths: 20,
                assists: 2,
                headshots: 3,
                damage: 1_000,
                adr: 50.0,
                kill_death_ratio: 0.7,
                score: 20,
            },
        ],
        rounds: vec![RoundSummary {
            number: 1,
            start_tick: 0,
            end_tick: 4_000,
            winner: "A".to_owned(),
            reason: "elimination".to_owned(),
            team_a_score: 1,
            team_b_score: 0,
            events: Vec::new(),
        }],
        highlights: vec![
            Highlight {
                id: "h1".to_owned(),
                player_id: "p1".to_owned(),
                round: 1,
                start_tick: 100,
                end_tick: 200,
                kind: HighlightKind::MultiKill,
                title: "Double".to_owned(),
                description: "Two kills".to_owned(),
                score: 0.9,
                tags: vec!["2k".to_owned()],
                victims: vec!["p2".to_owned()],
            },
            Highlight {
                id: "h2".to_owned(),
                player_id: "p2".to_owned(),
                round: 1,
                start_tick: 300,
                end_tick: 400,
                kind: HighlightKind::Fail,
                title: "Miss".to_owned(),
                description: "Failed attempt".to_owned(),
                score: 0.2,
                tags: Vec::new(),
                victims: Vec::new(),
            },
        ],
    }
}

#[test]
fn player_review_contains_only_selected_player_highlights() {
    let evidence = build_evidence(
        &analysis(),
        &LlmReviewRequest {
            scope: ReviewScope::Player,
            player_id: Some("p1".to_owned()),
            highlight_ids: Vec::new(),
            tone: ReviewTone::Coach,
        },
    )
    .expect("evidence");
    let value: Value = serde_json::from_str(&evidence.json).expect("json");
    assert_eq!(value["players"].as_array().map(Vec::len), Some(1));
    assert_eq!(value["highlights"].as_array().map(Vec::len), Some(1));
    assert_eq!(evidence.selected_highlight_ids, ["h1"]);
    assert!(evidence.allowed_ids.contains("player:p1"));
    assert!(!evidence.allowed_ids.contains("player:p2"));
}

#[test]
fn player_evidence_names_the_derived_metric_as_kill_death_ratio() {
    let evidence = build_evidence(
        &analysis(),
        &LlmReviewRequest {
            scope: ReviewScope::Match,
            player_id: None,
            highlight_ids: Vec::new(),
            tone: ReviewTone::Coach,
        },
    )
    .expect("evidence");
    let value: Value = serde_json::from_str(&evidence.json).expect("json");
    let player = &value["players"][0];

    assert_eq!(player["kill_death_ratio"], serde_json::json!(2.0));
    assert!(player.get("rating").is_none());
}

#[test]
fn unknown_or_cross_player_highlight_is_rejected() {
    for highlight_id in ["missing", "h2"] {
        let result = build_evidence(
            &analysis(),
            &LlmReviewRequest {
                scope: ReviewScope::Player,
                player_id: Some("p1".to_owned()),
                highlight_ids: vec![highlight_id.to_owned()],
                tone: ReviewTone::Direct,
            },
        );
        assert!(result.is_err());
    }
}

#[test]
fn provider_url_policy_separates_local_and_remote_endpoints() {
    assert!(
        validate_provider_url("local", &Url::parse("http://127.0.0.1:11434/v1").unwrap()).is_ok()
    );
    assert!(
        validate_provider_url("local", &Url::parse("http://example.test/v1").unwrap()).is_err()
    );
    assert!(
        validate_provider_url(
            "openai-compatible",
            &Url::parse("https://example.test/v1").unwrap()
        )
        .is_ok()
    );
    assert!(
        validate_provider_url(
            "openai-compatible",
            &Url::parse("http://example.test/v1").unwrap()
        )
        .is_err()
    );
}

#[test]
fn citations_must_be_from_server_evidence_catalog() {
    let allowed = BTreeSet::from(["round:1".to_owned()]);
    assert!(
        validate_citations(
            &StructuredCommentary {
                commentary: "review".to_owned(),
                evidence_ids: vec!["round:1".to_owned()],
            },
            &allowed
        )
        .is_ok()
    );
    assert!(
        validate_citations(
            &StructuredCommentary {
                commentary: "review".to_owned(),
                evidence_ids: vec!["round:99".to_owned()],
            },
            &allowed
        )
        .is_err()
    );
}

#[tokio::test]
async fn review_calls_the_configured_service_and_caches_only_valid_success() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind fake LLM");
    let address = listener.local_addr().expect("fake LLM address");
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept request");
        let mut request = Vec::new();
        loop {
            let mut buffer = [0_u8; 4_096];
            let read = stream.read(&mut buffer).await.expect("read request");
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            let Some(header_end) = request.windows(4).position(|part| part == b"\r\n\r\n") else {
                continue;
            };
            let headers = String::from_utf8_lossy(&request[..header_end]);
            let content_length = headers
                .lines()
                .find_map(|line| {
                    line.split_once(':').and_then(|(name, value)| {
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    })
                })
                .unwrap_or_default();
            if request.len() >= header_end + 4 + content_length {
                break;
            }
        }
        let request_text = String::from_utf8_lossy(&request);
        assert!(request_text.starts_with("POST /v1/chat/completions HTTP/1.1"));
        assert!(!request_text.contains("client supplied prompt"));

        let content = serde_json::to_string(&json!({
            "commentary": "Alice 的击杀与评分形成正向证据。",
            "evidence_ids": ["player:p1"]
        }))
        .expect("content");
        let body = serde_json::to_vec(&json!({
            "choices": [{ "message": { "content": content } }]
        }))
        .expect("response body");
        let headers = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream
            .write_all(headers.as_bytes())
            .await
            .expect("write response headers");
        stream.write_all(&body).await.expect("write response body");
    });

    let storage = Storage::open_in_memory().await.expect("storage");
    let now = Utc::now();
    storage
        .put_demo(vibe_cs_domain::DemoRecord {
            id: Uuid::nil(),
            path: "C:\\demos\\review.dem".to_owned(),
            file_name: "review.dem".to_owned(),
            display_name: "Review".to_owned(),
            source: "test".to_owned(),
            status: vibe_cs_domain::DemoStatus::Ready,
            map_name: Some("de_mirage".to_owned()),
            match_date: Some(now),
            duration_seconds: Some(1_200.0),
            total_rounds: Some(1),
            team_a_name: Some("Alpha".to_owned()),
            team_b_name: Some("Beta".to_owned()),
            team_a_score: Some(1),
            team_b_score: Some(0),
            player_names: vec!["Player One".to_owned()],
            remark: String::new(),
            content_sha256: Some("a".repeat(64)),
            file_size: 128,
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("demo");
    persist_completed_analysis(&storage, analysis()).await;
    let mut config = AppConfig::default();
    config.llm.provider = "local".to_owned();
    config.llm.model = "review-model".to_owned();
    config.llm.base_url = format!("http://{address}/v1");
    config.llm.api_key = "test-secret".to_owned();
    storage.put_config(config).await.expect("config");
    let port = RuntimeReviewPort::new(storage);
    let request = LlmReviewRequest {
        scope: ReviewScope::Player,
        player_id: Some("p1".to_owned()),
        highlight_ids: Vec::new(),
        tone: ReviewTone::Analytical,
    };
    let first = port
        .review(Uuid::nil(), request.clone())
        .await
        .expect("first review");
    assert!(!first.cached);
    assert_eq!(first.model, "review-model");
    assert_eq!(first.evidence_ids, ["player:p1"]);
    server.await.expect("fake LLM server");

    let cached = port
        .review(Uuid::nil(), request)
        .await
        .expect("cached review");
    assert!(cached.cached);
    assert_eq!(cached.generated_at, first.generated_at);
}
