use std::{path::PathBuf, sync::Arc};

use serde_json::{Value, json};
use tokio::sync::RwLock;
use vibe_cs_application::IntegrationPort;
use vibe_cs_domain::{AppConfig, DomainError};
use vibe_cs_integrations::GsiState;
use vibe_cs_storage::Storage;

use crate::integration::{
    RuntimeIntegrationPort,
    gsi::{GSI_FILE_NAME, marker_path, validate_loopback_uri},
};

#[tokio::test]
async fn retired_obs_capabilities_are_not_runtime_dependencies() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let port = RuntimeIntegrationPort::new(storage, PathBuf::from("unused"));

    for capability in ["obs_status", "obs_test", "obs_start", "obs_diagnose"] {
        let error = port
            .request(capability, Value::Null)
            .await
            .expect_err("retired capability");
        assert!(
            matches!(error, DomainError::DependencyUnavailable(ref message)
                if message == &format!("unsupported integration capability: {capability}"))
        );
    }
}

#[test]
fn llm_connection_tests_use_ephemeral_fields_and_preserve_saved_secrets() {
    let mut saved = AppConfig::default();
    saved.llm.api_key = "saved-llm-secret".to_owned();

    let llm = RuntimeIntegrationPort::llm_test_config(
        saved,
        &json!({
            "provider": "openai-compatible",
            "model": "test-model",
            "base_url": "https://example.test/v1",
            "api_key": "********",
            "prompt": ""
        }),
    )
    .expect("LLM test config");
    assert_eq!(llm.llm.model, "test-model");
    assert_eq!(llm.llm.api_key, "saved-llm-secret");
}

#[tokio::test]
async fn status_values_never_serialize_integration_secrets() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let mut config = AppConfig::default();
    config.llm.provider = "compatible".to_owned();
    config.llm.model = "model".to_owned();
    config.llm.base_url =
        "https://url-user:url-secret@example.test/v1?api_key=query-secret".to_owned();
    config.llm.api_key = "llm-secret-value".to_owned();
    storage.put_config(config).await.expect("config");
    let port = RuntimeIntegrationPort::new(storage, PathBuf::from("unused"));

    let status = port
        .request("llm_status", Value::Null)
        .await
        .expect("status");
    let encoded = serde_json::to_string(&status).expect("JSON");
    assert!(!encoded.contains("llm-secret-value"));
    assert!(!encoded.contains("url-secret"));
    assert!(!encoded.contains("query-secret"));
    assert_eq!(status["has_api_key"], true);
}

#[tokio::test]
async fn gsi_ingest_validates_the_game_and_updates_the_live_snapshot() {
    let storage = Storage::open_in_memory().await.expect("storage");
    let shared_state = Arc::new(RwLock::new(GsiState::default()));
    let port = RuntimeIntegrationPort::new_with_state(
        storage,
        PathBuf::from("unused"),
        Arc::clone(&shared_state),
    );
    let accepted = port
        .request(
            "gsi_ingest",
            json!({
                "provider": { "appid": 730, "timestamp": 1 },
                "map": { "name": "de_mirage", "round": 4 }
            }),
        )
        .await
        .expect("ingest CS2 payload");
    assert_eq!(accepted["accepted"], true);
    let status = port
        .request("gsi_status", Value::Null)
        .await
        .expect("GSI status");
    assert_eq!(status["state"]["sequence"], 1);
    assert_eq!(status["state"]["latest"]["map"]["name"], "de_mirage");
    assert_eq!(shared_state.read().await.sequence, 1);

    let error = port
        .request("gsi_ingest", json!({ "provider": { "appid": 570 } }))
        .await
        .expect_err("another game must be rejected");
    assert!(matches!(error, DomainError::InvalidInput(_)));
}

#[tokio::test]
async fn gsi_installation_keeps_a_secret_free_recovery_marker_and_restores() {
    let root = tempfile::tempdir().expect("temporary directory");
    let executable = root.path().join("game/bin/win64/cs2.exe");
    tokio::fs::create_dir_all(executable.parent().expect("executable parent"))
        .await
        .expect("game directory");
    tokio::fs::write(&executable, b"stub")
        .await
        .expect("executable");
    let target = root.path().join("game/csgo/cfg").join(GSI_FILE_NAME);
    tokio::fs::create_dir_all(target.parent().expect("configuration parent"))
        .await
        .expect("configuration directory");
    tokio::fs::write(&target, b"original")
        .await
        .expect("original configuration");

    let storage = Storage::open_in_memory().await.expect("storage");
    storage
        .put_config(AppConfig {
            cs2_path: executable.to_string_lossy().into_owned(),
            ..AppConfig::default()
        })
        .await
        .expect("config");
    let port = RuntimeIntegrationPort::new(storage, root.path().join("data"));
    port.request(
        "gsi_install",
        json!({
            "uri": "http://127.0.0.1:47831/gsi",
            "token": "private-gsi-token",
            "overwrite": true,
        }),
    )
    .await
    .expect("install");
    let installed = tokio::fs::read_to_string(&target)
        .await
        .expect("installed configuration");
    assert!(installed.contains("private-gsi-token"));
    let recovery = port
        .request("config_backup_status", Value::Null)
        .await
        .expect("recovery status");
    let encoded = serde_json::to_string(&recovery).expect("JSON");
    assert_eq!(recovery["recovery_required"], true);
    assert!(!encoded.contains("private-gsi-token"));

    port.request("config_backup_restore", Value::Null)
        .await
        .expect("restore");
    assert_eq!(
        tokio::fs::read(&target)
            .await
            .expect("restored configuration"),
        b"original"
    );
    assert!(!marker_path(&root.path().join("data")).exists());
}

#[test]
fn gsi_endpoint_is_limited_to_loopback_http() {
    assert!(validate_loopback_uri("http://127.0.0.1:47831/gsi").is_ok());
    assert!(validate_loopback_uri("https://127.0.0.1/gsi").is_err());
    assert!(validate_loopback_uri("http://example.test/gsi").is_err());
}
