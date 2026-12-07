mod llm_and_gsi;
mod playback_cache;
mod playback_stop;
mod steam_download_guard;
mod steam_download_lifecycle;
mod steam_import;

use std::{
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
};

use async_trait::async_trait;
use bzip2::{Compression, write::BzEncoder};
use chrono::{DateTime, Utc};
use uuid::Uuid;
use vibe_cs_domain::{DemoRecord, DemoStatus, SteamConfig};
use vibe_cs_integrations::{
    DemoDownloadObserver, DemoDownloadProgress, DemoDownloadRequest, DownloadCancellation,
    IntegrationError, MatchHistoryRequest, SecretString, SteamMatchReference,
};

use super::{
    RuntimeIntegrationPort, playback_tracking::TrackedPlaybackState,
    steam_history::RuntimeSteamBackend,
};

#[derive(Debug)]
struct FakeSteamBackend {
    history: Vec<SteamMatchReference>,
    block_download: bool,
}

#[async_trait]
impl RuntimeSteamBackend for FakeSteamBackend {
    async fn history(
        &self,
        _api_key: SecretString,
        request: MatchHistoryRequest,
    ) -> Result<Vec<SteamMatchReference>, IntegrationError> {
        request.validate()?;
        Ok(self.history.clone())
    }

    async fn download(
        &self,
        _api_key: SecretString,
        request: DemoDownloadRequest,
        cancellation: DownloadCancellation,
        observer: Arc<dyn DemoDownloadObserver>,
    ) -> Result<PathBuf, IntegrationError> {
        request.validate()?;
        if self.block_download {
            observer
                .update(DemoDownloadProgress {
                    downloaded_bytes: 1,
                    total_bytes: Some(10),
                })
                .await?;
            loop {
                if cancellation.is_cancelled() {
                    return Err(IntegrationError::Cancelled);
                }
                tokio::task::yield_now().await;
            }
        }
        let mut encoder = BzEncoder::new(Vec::new(), Compression::best());
        encoder
            .write_all(b"PBDEMS2\0fixture!")
            .map_err(|source| IntegrationError::Io {
                path: request.destination.clone(),
                source,
            })?;
        let archive = encoder.finish().map_err(|source| IntegrationError::Io {
            path: request.destination.clone(),
            source,
        })?;
        tokio::fs::write(&request.destination, &archive)
            .await
            .map_err(|source| IntegrationError::Io {
                path: request.destination.clone(),
                source,
            })?;
        observer
            .update(DemoDownloadProgress {
                downloaded_bytes: u64::try_from(archive.len()).unwrap_or(u64::MAX),
                total_bytes: Some(u64::try_from(archive.len()).unwrap_or(u64::MAX)),
            })
            .await?;
        Ok(request.destination)
    }
}

#[derive(Debug)]
struct PanickingSteamBackend;

#[async_trait]
impl RuntimeSteamBackend for PanickingSteamBackend {
    async fn history(
        &self,
        _api_key: SecretString,
        request: MatchHistoryRequest,
    ) -> Result<Vec<SteamMatchReference>, IntegrationError> {
        request.validate()?;
        Ok(Vec::new())
    }

    async fn download(
        &self,
        _api_key: SecretString,
        _request: DemoDownloadRequest,
        _cancellation: DownloadCancellation,
        _observer: Arc<dyn DemoDownloadObserver>,
    ) -> Result<PathBuf, IntegrationError> {
        panic!("injected Steam backend panic");
    }
}

fn same_path_for_test(left: &Path, right: &Path) -> bool {
    let normalize = |path: &Path| {
        std::fs::canonicalize(path)
            .unwrap_or_else(|_| path.to_path_buf())
            .to_string_lossy()
            .trim_start_matches(r"\\?\")
            .to_lowercase()
    };
    normalize(left) == normalize(right)
}

fn sharing_code(match_id: u64, outcome_id: u64, token: u16) -> String {
    const ALPHABET: &[u8; 57] = b"ABCDEFGHJKLMNOPQRSTUVWXYZabcdefhijkmnopqrstuvwxyz23456789";
    let mut bytes = [0_u8; 18];
    bytes[0..8].copy_from_slice(&match_id.to_le_bytes());
    bytes[8..16].copy_from_slice(&outcome_id.to_le_bytes());
    bytes[16..18].copy_from_slice(&token.to_le_bytes());
    let mut compact = String::with_capacity(25);
    for _ in 0..25 {
        let mut remainder = 0_u16;
        for byte in bytes.iter_mut().rev() {
            let value = (remainder << 8) | u16::from(*byte);
            *byte = u8::try_from(value / 57).unwrap_or_default();
            remainder = value % 57;
        }
        compact.push(ALPHABET[usize::from(remainder)] as char);
    }
    format!(
        "CSGO-{}-{}-{}-{}-{}",
        &compact[0..5],
        &compact[5..10],
        &compact[10..15],
        &compact[15..20],
        &compact[20..25]
    )
}

fn steam_config(known_share_code: String) -> SteamConfig {
    SteamConfig {
        steam_id: "76561198000000000".to_owned(),
        web_api_key: "a".repeat(32),
        authentication_code: "ABCD-EFGHI-JKLM".to_owned(),
        known_share_code,
        maximum_results: 20,
    }
}

fn steam_executable(directory: &Path) -> PathBuf {
    let executable = directory.join(if cfg!(windows) { "steam.exe" } else { "steam" });
    std::fs::write(&executable, b"steam stub").expect("Steam stub");
    executable
}

fn cataloged_demo(path: &str, match_date: Option<DateTime<Utc>>) -> DemoRecord {
    let now = Utc::now();
    DemoRecord {
        id: Uuid::new_v4(),
        path: path.to_owned(),
        file_name: "match.dem".to_owned(),
        display_name: "Cataloged match".to_owned(),
        source: "download".to_owned(),
        status: DemoStatus::Ready,
        map_name: Some("de_nuke".to_owned()),
        match_date,
        duration_seconds: Some(2_345.5),
        total_rounds: Some(24),
        team_a_name: Some("Alpha".to_owned()),
        team_b_name: Some("Bravo".to_owned()),
        team_a_score: Some(13),
        team_b_score: Some(11),
        player_names: vec!["Player One".to_owned()],
        remark: "analyzed locally".to_owned(),
        content_sha256: Some("a".repeat(64)),
        file_size: 16,
        created_at: now - chrono::Duration::days(10),
        updated_at: now - chrono::Duration::days(1),
    }
}

#[cfg(unix)]
fn create_directory_link(original: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(original, link)
}

#[cfg(windows)]
fn create_directory_link(original: &Path, link: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_dir(original, link)
}

fn spawn_running_playback_test_child() -> tokio::process::Child {
    #[cfg(windows)]
    let mut process = {
        let mut process = tokio::process::Command::new("ping.exe");
        process.args(["-n", "30", "127.0.0.1"]);
        process
    };
    #[cfg(not(windows))]
    let mut process = {
        let mut process = tokio::process::Command::new("sleep");
        process.arg("30");
        process
    };
    process
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    process.spawn().expect("long-running test child")
}

fn spawn_exiting_playback_test_child() -> tokio::process::Child {
    #[cfg(windows)]
    let mut process = {
        let mut process = tokio::process::Command::new("cmd.exe");
        process.args(["/D", "/S", "/C", "exit /B 0"]);
        process
    };
    #[cfg(not(windows))]
    let mut process = {
        let mut process = tokio::process::Command::new("sh");
        process.args(["-c", "exit 0"]);
        process
    };
    process
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    process.spawn().expect("exiting test child")
}

fn assert_tracked_playback_is_running(
    port: &RuntimeIntegrationPort,
    expected_token: Uuid,
    expected_process_id: u32,
) {
    let mut tracked = port
        .tracked_playback
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match &mut *tracked {
        TrackedPlaybackState::Active {
            token,
            process_id,
            child,
        } => {
            assert_eq!(*token, expected_token);
            assert_eq!(*process_id, expected_process_id);
            assert!(
                child
                    .try_wait()
                    .expect("inspect tracked test child")
                    .is_none(),
                "tracked test child exited unexpectedly"
            );
        }
        state => panic!("expected active playback, got {state:?}"),
    }
}

fn assert_tracked_playback_is_stopped(
    port: &RuntimeIntegrationPort,
    expected_token: Uuid,
    expected_process_id: u32,
) {
    let tracked = port
        .tracked_playback
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert!(matches!(
        &*tracked,
        TrackedPlaybackState::Stopped { token, process_id }
            if *token == expected_token && *process_id == expected_process_id
    ));
}
