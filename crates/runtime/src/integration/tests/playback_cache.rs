use std::{ffi::OsString, sync::Arc};

use chrono::Utc;
use serde_json::json;
use tokio::sync::RwLock;
use vibe_cs_application::IntegrationPort;
use vibe_cs_demo::{ParseCancellation, ValidationLimits, validate_demo};
use vibe_cs_domain::{AppConfig, DomainError};
use vibe_cs_integrations::GsiState;
use vibe_cs_storage::Storage;

use super::{create_directory_link, steam_executable};
use crate::integration::{
    RuntimeIntegrationPort,
    gsi::GSI_FILE_NAME,
    playback::{MAXIMUM_PLAYBACK_TICK, build_playback_command, validate_playback_player},
    playback_cache::{
        is_managed_playback_name, open_or_create_playback_cache, open_playback_data_directory,
        prune_playback_cache, stage_managed_playback,
    },
    playback_cache_io::verify_managed_playback_mapping,
};

#[test]
fn playback_command_keeps_all_dynamic_values_in_separate_arguments() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let executable = directory
        .path()
        .join(if cfg!(windows) { "cs2.exe" } else { "cs2" });
    let demo = directory.path().join("match with spaces.dem");
    let steam = steam_executable(directory.path());
    std::fs::write(&executable, b"stub").expect("CS2 stub");
    std::fs::write(&demo, b"PBDEMS2\0").expect("demo stub");
    let config = AppConfig {
        cs2_path: executable.to_string_lossy().into_owned(),
        steam_path: steam.to_string_lossy().into_owned(),
        ..AppConfig::default()
    };

    let command = build_playback_command(
        &config,
        &json!({
            "path": demo,
            "start_tick": 42_000,
            "player": "Player One",
            "timescale": 0.5,
        }),
    )
    .expect("playback command");
    let args = command
        .args
        .iter()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect::<Vec<_>>();

    assert_eq!(args.first().map(String::as_str), Some("-steam"));
    assert_eq!(
        command.environment.get(&OsString::from("SteamAppId")),
        Some(&OsString::from("730"))
    );
    assert!(
        args.windows(2)
            .any(|pair| pair == ["+demo_gototick", "42000"])
    );
    assert!(
        args.windows(2)
            .any(|pair| pair == ["+spec_player", "Player One"])
    );
    assert!(
        args.windows(2)
            .any(|pair| pair == ["+demo_timescale", "0.5"])
    );
    assert!(args.iter().any(|argument| argument == "+playdemo"));
}

#[test]
fn playback_player_rejects_console_injection_characters() {
    assert!(validate_playback_player("player;quit").is_err());
    assert!(validate_playback_player("player\nquit").is_err());
    assert!(validate_playback_player("player one").is_ok());
}

#[test]
fn playback_command_rejects_ticks_outside_the_game_console_range() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let executable = directory
        .path()
        .join(if cfg!(windows) { "cs2.exe" } else { "cs2" });
    let demo = directory.path().join("match.dem");
    let steam = steam_executable(directory.path());
    std::fs::write(&executable, b"stub").expect("CS2 stub");
    std::fs::write(&demo, b"PBDEMS2\0fixture!").expect("demo fixture");
    let config = AppConfig {
        cs2_path: executable.to_string_lossy().into_owned(),
        steam_path: steam.to_string_lossy().into_owned(),
        ..AppConfig::default()
    };

    let result = build_playback_command(
        &config,
        &json!({ "path": demo, "start_tick": MAXIMUM_PLAYBACK_TICK + 1 }),
    );

    assert!(matches!(result, Err(DomainError::InvalidInput(_))));
}

#[tokio::test]
async fn playback_preflight_validates_content_hash_and_reports_fresh_control_evidence() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let game = directory.path().join("game");
    let executable = game
        .join("bin/win64")
        .join(if cfg!(windows) { "cs2.exe" } else { "cs2" });
    let gsi_config = game.join("csgo/cfg").join(GSI_FILE_NAME);
    let demo = directory.path().join("verified.dem");
    let steam = steam_executable(directory.path());
    std::fs::create_dir_all(executable.parent().expect("executable parent"))
        .expect("create executable directory");
    std::fs::create_dir_all(gsi_config.parent().expect("GSI parent"))
        .expect("create GSI directory");
    std::fs::write(&executable, b"stub").expect("CS2 stub");
    std::fs::write(&gsi_config, b"managed").expect("GSI config");
    std::fs::write(&demo, b"PBDEMS2\0fixture!").expect("demo fixture");

    let storage = Storage::open_in_memory().await.expect("storage");
    storage
        .put_config(AppConfig {
            cs2_path: executable.to_string_lossy().into_owned(),
            steam_path: steam.to_string_lossy().into_owned(),
            ..AppConfig::default()
        })
        .await
        .expect("config");
    let gsi = Arc::new(RwLock::new(GsiState::default()));
    let port = RuntimeIntegrationPort::new_with_state(
        storage,
        directory.path().join("data"),
        Arc::clone(&gsi),
    );
    port.apply_gsi(
        serde_json::from_value(json!({
            "provider": { "appid": 730 },
            "map": { "name": "de_mirage", "phase": "live" },
            "player": { "name": "Player One", "activity": "playing" }
        }))
        .expect("GSI payload"),
        Utc::now(),
    )
    .await;

    let response = port
        .request(
            "demo_playback_preflight",
            json!({ "path": demo, "start_tick": 1_024 }),
        )
        .await
        .expect("preflight");
    assert_eq!(response["ready"], true);
    assert_eq!(response["demo_size"], 16);
    assert_eq!(response["status"]["gsi_ready"], true);
    assert_eq!(response["status"]["map_name"], "de_mirage");
    assert_eq!(response["arguments"][0], "-steam");
    let sha256 = response["demo_sha256"]
        .as_str()
        .expect("validated hash")
        .to_owned();
    assert_eq!(sha256.len(), 64);

    let mismatch = port
        .request(
            "demo_playback_preflight",
            json!({ "path": demo, "expected_sha256": "0".repeat(64) }),
        )
        .await
        .expect_err("changed content must fail");
    assert!(matches!(mismatch, DomainError::Conflict(_)));
}

#[test]
fn managed_playback_snapshot_is_content_addressed_and_rejects_source_drift() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let source = directory.path().join("source.dem");
    std::fs::write(&source, b"PBDEMS2\0fixture!").expect("source demo");
    let validated = validate_demo(
        &source,
        ValidationLimits::default(),
        &ParseCancellation::default(),
    )
    .expect("validated source");
    let data_directory = open_playback_data_directory(directory.path()).expect("data capability");
    std::fs::write(&source, b"PBDEMS2\0changed!").expect("changed source");

    let cache = directory.path().join("playback-cache");
    let error = stage_managed_playback(&data_directory, &validated)
        .expect_err("source drift must be rejected");

    assert!(matches!(error, DomainError::Conflict(_)));
    let published = std::fs::read_dir(&cache)
        .expect("cache directory")
        .filter_map(Result::ok)
        .filter(|entry| is_managed_playback_name(&entry.file_name().to_string_lossy()))
        .count();
    assert_eq!(published, 0);

    std::fs::write(&source, b"PBDEMS2\0fixture!").expect("restore source");
    let snapshot = stage_managed_playback(&data_directory, &validated).expect("managed snapshot");
    assert_ne!(snapshot.path, source);
    assert_eq!(
        validate_demo(
            &snapshot.path,
            ValidationLimits::default(),
            &ParseCancellation::default()
        )
        .expect("snapshot validation")
        .sha256,
        validated.sha256
    );
}

#[test]
fn relative_data_directory_produces_an_absolute_capability_bound_launch_path() {
    let current_directory = std::env::current_dir().expect("current directory");
    let test_root = current_directory
        .join("target")
        .join("runtime-capability-tests");
    std::fs::create_dir_all(&test_root).expect("relative test root");
    let directory = tempfile::Builder::new()
        .prefix("relative-data-")
        .tempdir_in(&test_root)
        .expect("relative temporary directory");
    let data_path = directory.path().join("data");
    std::fs::create_dir(&data_path).expect("data directory");
    let relative_data_path = data_path
        .strip_prefix(&current_directory)
        .expect("test data is below the current directory");
    assert!(!relative_data_path.is_absolute());
    let source = directory.path().join("source.dem");
    std::fs::write(&source, b"PBDEMS2\0fixture!").expect("source demo");
    let validated = validate_demo(
        &source,
        ValidationLimits::default(),
        &ParseCancellation::default(),
    )
    .expect("validated source");

    let data_directory =
        open_playback_data_directory(relative_data_path).expect("relative data capability");
    let snapshot = stage_managed_playback(&data_directory, &validated).expect("managed snapshot");

    assert!(data_directory.path.is_absolute());
    assert!(snapshot.path.is_absolute());
    assert!(snapshot.path.starts_with(&data_directory.path));
    verify_managed_playback_mapping(&snapshot.directory, &snapshot.file, &snapshot.path)
        .expect("absolute launch path remains bound to the capability file");
}

#[test]
fn managed_playback_rejects_a_static_cache_link_without_touching_external_files() {
    let data = tempfile::tempdir().expect("data directory");
    let external = tempfile::tempdir().expect("external directory");
    let source = data.path().join("source.dem");
    std::fs::write(&source, b"PBDEMS2\0fixture!").expect("source demo");
    let validated = validate_demo(
        &source,
        ValidationLimits::default(),
        &ParseCancellation::default(),
    )
    .expect("validated source");
    let external_demo = external.path().join(format!("{}.dem", validated.sha256));
    std::fs::write(&external_demo, b"external sentinel").expect("external sentinel");
    if let Err(error) = create_directory_link(external.path(), &data.path().join("playback-cache"))
    {
        #[cfg(windows)]
        if error.kind() == std::io::ErrorKind::PermissionDenied {
            return;
        }
        panic!("create static cache link: {error}");
    }
    let data_directory = open_playback_data_directory(data.path()).expect("data capability");

    let error = stage_managed_playback(&data_directory, &validated)
        .expect_err("linked cache must be rejected");

    assert!(matches!(error, DomainError::Conflict(_)));
    assert_eq!(
        std::fs::read(&external_demo).expect("read external sentinel"),
        b"external sentinel"
    );
}

#[test]
fn capability_prune_never_unlinks_an_external_managed_name() {
    let data = tempfile::tempdir().expect("data directory");
    let external = tempfile::tempdir().expect("external directory");
    let data_directory = open_playback_data_directory(data.path()).expect("data capability");
    let cache = open_or_create_playback_cache(&data_directory.directory).expect("cache capability");
    let protected = format!("{}.dem", "f".repeat(64));
    for digit in ['a', 'b', 'c', 'd', 'f'] {
        std::fs::write(
            data.path()
                .join("playback-cache")
                .join(format!("{}.dem", digit.to_string().repeat(64))),
            b"cached",
        )
        .expect("cache entry");
    }
    let external_name = format!("{}.dem", "a".repeat(64));
    let external_demo = external.path().join(&external_name);
    std::fs::write(&external_demo, b"external sentinel").expect("external sentinel");

    prune_playback_cache(&cache, std::ffi::OsStr::new(&protected)).expect("prune cache");

    assert_eq!(
        std::fs::read(&external_demo).expect("read external sentinel"),
        b"external sentinel"
    );
    assert!(data.path().join("playback-cache").join(protected).exists());
}

#[cfg(not(windows))]
#[test]
fn replaced_data_ancestor_is_rejected_before_cache_mutation() {
    let root = tempfile::tempdir().expect("temporary directory");
    let data_path = root.path().join("data");
    let detached_path = root.path().join("detached-data");
    std::fs::create_dir(&data_path).expect("data directory");
    let data_directory = open_playback_data_directory(&data_path).expect("data capability");
    std::fs::rename(&data_path, &detached_path).expect("detach original data directory");
    std::fs::create_dir_all(data_path.join("playback-cache")).expect("replacement cache directory");
    let source = root.path().join("source.dem");
    std::fs::write(&source, b"PBDEMS2\0fixture!").expect("source demo");
    let validated = validate_demo(
        &source,
        ValidationLimits::default(),
        &ParseCancellation::default(),
    )
    .expect("validated source");
    let replacement_sentinel = data_path
        .join("playback-cache")
        .join(format!("{}.dem", validated.sha256));
    std::fs::write(&replacement_sentinel, b"replacement sentinel").expect("replacement sentinel");

    let error = stage_managed_playback(&data_directory, &validated)
        .expect_err("replaced data ancestor must be rejected");

    assert!(matches!(error, DomainError::Conflict(_)));
    assert_eq!(
        std::fs::read(&replacement_sentinel).expect("read replacement sentinel"),
        b"replacement sentinel"
    );
    assert!(!detached_path.join("playback-cache").exists());
}

#[cfg(windows)]
#[test]
fn playback_capability_guards_deny_file_and_ancestor_mutation_until_released() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let managed_root = directory.path().join("managed-root");
    let data = managed_root.join("data");
    std::fs::create_dir_all(&data).expect("data directory");
    let source = directory.path().join("source.dem");
    std::fs::write(&source, b"PBDEMS2\0fixture!").expect("source demo");
    let validated = validate_demo(
        &source,
        ValidationLimits::default(),
        &ParseCancellation::default(),
    )
    .expect("validated source");
    let data_directory = open_playback_data_directory(&data).expect("data capability");
    let snapshot = stage_managed_playback(&data_directory, &validated).expect("managed snapshot");

    assert!(
        std::fs::OpenOptions::new()
            .write(true)
            .open(&snapshot.path)
            .is_err()
    );
    assert!(
        std::fs::rename(
            data.join("playback-cache"),
            data.join("moved-playback-cache")
        )
        .is_err()
    );
    assert!(std::fs::rename(&data, directory.path().join("moved-data")).is_err());
    assert!(std::fs::rename(&managed_root, directory.path().join("moved-managed-root")).is_err());
    let path = snapshot.path.clone();
    drop(snapshot);
    drop(data_directory);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .expect("write access after guard release");
}
