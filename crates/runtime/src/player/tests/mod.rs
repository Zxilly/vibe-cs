use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use tempfile::TempDir;
use url::Url;
use uuid::Uuid;
use vibe_cs_domain::{AppConfig, DemoRecord, DemoStatus, MatchAnalysis, PlayerStats, TeamSummary};
use vibe_cs_integrations::{IntegrationError, SecretString, SteamAvatarImage, SteamPlayerSummary};

use super::{RuntimePlayerBackend, RuntimePlayerPort};

mod directory;
mod profile;

pub(super) const PLAYER_ID: &str = "76561198000000001";

pub(super) async fn persist_completed_analysis(
    storage: &vibe_cs_storage::Storage,
    analysis: MatchAnalysis,
) -> vibe_cs_storage::Result<()> {
    let demo = storage
        .get_demo(analysis.demo_id)
        .await?
        .expect("fixture demo");
    let fingerprint = vibe_cs_domain::AnalysisInputFingerprint {
        sha256: demo.content_sha256.expect("fixture fingerprint"),
        size: demo.file_size,
    };
    storage
        .set_demo_status(demo.id, DemoStatus::Discovered)
        .await?;
    let run_id = storage.start_analysis_run(demo.id).await?.run.id;
    storage
        .bind_analysis_run_input(run_id, fingerprint.clone())
        .await?;
    storage.mark_analysis_parser_started(run_id).await?;
    storage
        .mark_analysis_input_revalidation_started(run_id)
        .await?;
    storage.mark_analysis_projection_started(run_id).await?;
    storage
        .complete_analysis_run(run_id, analysis, fingerprint)
        .await
        .map(|_| ())
}

#[derive(Debug)]
pub(super) struct FakeBackend {
    pub(super) summary_calls: AtomicUsize,
    pub(super) avatar_calls: AtomicUsize,
}

#[async_trait]
impl RuntimePlayerBackend for FakeBackend {
    async fn summaries(
        &self,
        _api_key: SecretString,
        steam_ids: &[String],
    ) -> Result<Vec<SteamPlayerSummary>, IntegrationError> {
        self.summary_calls.fetch_add(1, Ordering::SeqCst);
        Ok(steam_ids
            .iter()
            .map(|steam_id| SteamPlayerSummary {
                steam_id: steam_id.clone(),
                persona_name: "Public Player".to_owned(),
                profile_url: Url::parse(&format!(
                    "https://steamcommunity.com/profiles/{steam_id}/"
                ))
                .ok(),
                avatar_url: Url::parse(
                    "https://avatars.steamstatic.com/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa_full.jpg",
                )
                .ok(),
                real_name: None,
                country_code: Some("CN".to_owned()),
                persona_state: Some(1),
                last_logoff: None,
                created_at: None,
            })
            .collect())
    }

    async fn avatar(
        &self,
        _api_key: SecretString,
        _url: &Url,
    ) -> Result<SteamAvatarImage, IntegrationError> {
        self.avatar_calls.fetch_add(1, Ordering::SeqCst);
        Ok(SteamAvatarImage {
            bytes: vec![0xff, 0xd8, 0xff, 1],
            mime_type: "image/jpeg",
        })
    }
}

pub(super) async fn fixture(configured: bool) -> (RuntimePlayerPort, Arc<FakeBackend>, TempDir) {
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    if configured {
        let mut config = AppConfig::default();
        config.steam.web_api_key = "secret".to_owned();
        storage.put_config(config).await.expect("config");
    }
    let temporary = TempDir::new().expect("temp dir");
    let backend = Arc::new(FakeBackend {
        summary_calls: AtomicUsize::new(0),
        avatar_calls: AtomicUsize::new(0),
    });
    let port = RuntimePlayerPort::new(storage.clone(), temporary.path().join("avatar-cache"))
        .with_backend(backend.clone());
    let older = Utc::now() - Duration::days(2);
    let newer = Utc::now() - Duration::days(1);
    put_match(&storage, older, "Old Name", 10).await;
    put_match(&storage, newer, "New Name", 20).await;
    (port, backend, temporary)
}

pub(super) async fn put_match(
    storage: &vibe_cs_storage::Storage,
    played_at: DateTime<Utc>,
    name: &str,
    kills: u32,
) {
    put_player_match(storage, played_at, PLAYER_ID, name, kills).await;
}

pub(super) async fn put_player_match(
    storage: &vibe_cs_storage::Storage,
    played_at: DateTime<Utc>,
    steam_id: &str,
    name: &str,
    kills: u32,
) -> Uuid {
    let id = Uuid::new_v4();
    let id_hex = id.simple().to_string();
    storage
        .put_demo(DemoRecord {
            id,
            path: format!("{id}.dem"),
            file_name: format!("{id}.dem"),
            display_name: format!("Match {kills}"),
            source: "test".to_owned(),
            status: DemoStatus::Ready,
            map_name: Some("de_test".to_owned()),
            match_date: Some(played_at),
            duration_seconds: Some(60.0),
            total_rounds: Some(1),
            team_a_name: None,
            team_b_name: None,
            team_a_score: None,
            team_b_score: None,
            player_names: Vec::new(),
            remark: String::new(),
            content_sha256: Some(format!("{id_hex}{id_hex}")),
            file_size: 1,
            created_at: played_at,
            updated_at: played_at,
        })
        .await
        .expect("demo");
    persist_completed_analysis(
        storage,
        MatchAnalysis {
            demo_id: id,
            map_name: "de_test".to_owned(),
            tick_rate: 64.0,
            duration_seconds: 60.0,
            verified_total_ticks: None,
            timeline_events: std::collections::BTreeMap::new(),
            teams: vec![TeamSummary {
                name: "T".to_owned(),
                side: "T".to_owned(),
                score: 1,
                players: vec![steam_id.to_owned()],
            }],
            players: vec![PlayerStats {
                steam_id: steam_id.to_owned(),
                spectator_slot: None,
                name: name.to_owned(),
                team: "T".to_owned(),
                kills,
                deaths: 5,
                assists: 2,
                headshots: 4,
                damage: kills * 100,
                adr: f64::from(kills),
                kill_death_ratio: 1.0,
                score: 0,
            }],
            rounds: Vec::new(),
            highlights: Vec::new(),
        },
    )
    .await
    .expect("analysis");
    id
}
