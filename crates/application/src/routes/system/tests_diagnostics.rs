use std::path::{Path, PathBuf};

use axum::extract::State;
use vibe_cs_domain::{AppConfig, HlaeStatus, ManagedHlaeReleaseStatus};

use crate::AppState;

use super::{
    diagnostics::{DependencyKind, DependencyState, build_quick_checks, detect_paths},
    hlae::{ManagedHlaeStatusDto, apply_discovered_game_paths, build_hlae_status},
};

/// An HLAE status with nothing installed — the state a first run is in.
fn absent_hlae() -> HlaeStatus {
    HlaeStatus {
        available: false,
        executable: None,
        source2_hook: None,
        source: None,
        managed_release: ManagedHlaeReleaseStatus {
            version: "reviewed-release".to_owned(),
            archive_sha256: "a".repeat(64),
            signing_fingerprint: "reviewed-fingerprint".to_owned(),
            prepared: false,
        },
        messages: vec!["bundled HLAE movie engine is unavailable".to_owned()],
        cs2_executable: None,
        launch_profile_ready: false,
        automatic_launch_enabled: false,
        insecure_mode_required: true,
        vac_servers_prohibited: true,
        demo_playback_only: true,
    }
}

#[test]
fn quick_check_answers_for_every_dependency_the_guide_explains() {
    let checks = build_quick_checks(
        &vibe_cs_integrations::DiscoveredPaths::default(),
        &absent_hlae(),
        &[],
    );

    // Order is the order `/guide` renders, and every kind must appear:
    // a page that explains three dependencies and receives one shows the
    // other two as nothing at all.
    assert_eq!(
        checks.iter().map(|check| check.kind).collect::<Vec<_>>(),
        vec![
            DependencyKind::Game,
            DependencyKind::Hlae,
            DependencyKind::Encoder
        ]
    );
    // Nothing discovered, so every one of them is missing rather than absent.
    assert!(
        checks
            .iter()
            .all(|check| check.state == DependencyState::Missing)
    );
}

#[test]
fn a_build_with_encoders_reports_them_as_the_detail() {
    let checks = build_quick_checks(
        &vibe_cs_integrations::DiscoveredPaths::default(),
        &absent_hlae(),
        &["libx264".to_owned(), "h264_nvenc".to_owned()],
    );

    let encoder = checks
        .iter()
        .find(|check| check.kind == DependencyKind::Encoder)
        .expect("the encoder check");
    assert_eq!(encoder.state, DependencyState::Ready);
    assert_eq!(encoder.detail, "libx264, h264_nvenc");
}

#[test]
fn hlae_runtime_reuses_the_same_automatically_discovered_game_paths() {
    let cs2 = PathBuf::from("C:/SteamLibrary/cs2.exe");
    let steam = PathBuf::from("C:/Steam/steam.exe");
    let resolved = apply_discovered_game_paths(
        AppConfig::default(),
        vibe_cs_integrations::DiscoveredPaths {
            cs2: Some(cs2.clone()),
            steam: Some(steam.clone()),
            steam_libraries: Vec::new(),
        },
    );

    assert_eq!(PathBuf::from(resolved.cs2_path), cs2);
    assert_eq!(PathBuf::from(resolved.steam_path), steam);
}

#[cfg(windows)]
#[test]
fn hlae_status_requires_the_managed_installation() {
    let temporary = tempfile::tempdir().unwrap();
    let cs2 = temporary.path().join("cs2.exe");
    std::fs::write(&cs2, b"fixture").unwrap();
    let config = AppConfig {
        cs2_path: cs2.to_string_lossy().into_owned(),
        ..AppConfig::default()
    };

    let status = build_hlae_status(
        &config,
        temporary.path(),
        &temporary.path().join("managed-hlae"),
    );

    assert!(!status.available);
    assert!(!status.launch_profile_ready);
    assert!(!status.automatic_launch_enabled);
    assert!(status.source.is_none());
    assert!(status.insecure_mode_required);
    assert!(status.vac_servers_prohibited);
    assert!(status.demo_playback_only);
}

#[test]
fn public_hlae_status_omits_retired_discovery_contracts() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let status = build_hlae_status(
        &AppConfig::default(),
        temporary.path(),
        &temporary.path().join("managed-hlae"),
    );
    let value = serde_json::to_value(ManagedHlaeStatusDto::from(status))
        .expect("serialize managed HLAE status");
    let object = value.as_object().expect("status object");

    assert!(!object.contains_key("configured_path"));
    assert!(!object.contains_key("checked_locations"));
    assert!(!object.contains_key("insecure_mode_required"));
    assert!(object.contains_key("managed_release"));
    assert_eq!(
        value["safety_boundary"],
        serde_json::json!({
            "insecure_mode_required": true,
            "vac_servers_prohibited": true,
            "demo_playback_only": true
        })
    );
}

#[tokio::test]
async fn detected_paths_only_exposes_user_managed_game_paths() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let state = AppState::new(storage, directory.path().to_path_buf());
    let response = detect_paths(State(state)).await.expect("detected paths");
    let value = serde_json::to_value(response.0).expect("serialize detected paths");
    let object = value.as_object().expect("detected paths object");

    assert_eq!(
        object.keys().map(String::as_str).collect::<Vec<_>>(),
        ["cs2_path", "steam_path"]
    );
}

#[tokio::test]
async fn custom_bundled_hlae_root_drives_status_and_quick_check_and_prepare_route_is_gone() {
    use axum::{
        body::{Body, to_bytes},
        http::{Method, Request, StatusCode},
    };
    use tower::ServiceExt as _;

    let directory = tempfile::tempdir().expect("temporary directory");
    let custom_hlae_root = directory.path().join("bundled-hlae");
    std::fs::create_dir_all(&custom_hlae_root).expect("custom hlae root");
    // Put a regular file at the expected version directory so verification
    // reports a distinct message that proves `state.hlae_root()` was inspected
    // rather than `data_dir/runtimes/hlae`.
    std::fs::write(
        custom_hlae_root.join(vibe_cs_hlae::HLAE_MANAGED_RELEASE_VERSION),
        b"not-a-directory",
    )
    .expect("sentinel file");

    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let state = AppState::new(storage, directory.path().join("data"))
        .with_hlae_root(custom_hlae_root.clone());
    assert_eq!(state.hlae_root(), &custom_hlae_root);

    let dispatcher = crate::build_dispatcher(state);

    let prepare_response = dispatcher
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/hlae/managed/prepare")
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .expect("prepare request"),
        )
        .await
        .expect("prepare response");
    assert_eq!(prepare_response.status(), StatusCode::NOT_FOUND);

    let status_response = dispatcher
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/hlae/status")
                .body(Body::empty())
                .expect("status request"),
        )
        .await
        .expect("status response");
    assert_eq!(status_response.status(), StatusCode::OK);
    let status_body = to_bytes(status_response.into_body(), 1024 * 1024)
        .await
        .expect("status body");
    let status_json: serde_json::Value = serde_json::from_slice(&status_body).expect("status json");
    assert_eq!(status_json["available"], serde_json::json!(false));
    assert!(
        status_json["messages"]
            .as_array()
            .expect("messages array")
            .iter()
            .any(|message| {
                message
                    .as_str()
                    .is_some_and(|text| text.contains("regular directory"))
            }),
        "expected status to inspect the configured custom hlae_root, got {status_json}"
    );

    let quick_response = dispatcher
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/config/quick-check")
                .body(Body::empty())
                .expect("quick-check request"),
        )
        .await
        .expect("quick-check response");
    assert_eq!(quick_response.status(), StatusCode::OK);
    let quick_body = to_bytes(quick_response.into_body(), 1024 * 1024)
        .await
        .expect("quick-check body");
    let quick_json: serde_json::Value =
        serde_json::from_slice(&quick_body).expect("quick-check json");
    let hlae_check = quick_json["checks"]
        .as_array()
        .expect("checks array")
        .iter()
        .find(|check| check["kind"] == "hlae")
        .expect("hlae check");
    assert_eq!(hlae_check["state"], serde_json::json!("missing"));
    assert!(
        hlae_check["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("regular directory")),
        "expected quick-check to inspect the configured custom hlae_root, got {hlae_check}"
    );
}

#[tokio::test]
async fn bootstrapped_workspace_hlae_root_reports_ready_in_status_and_quick_check() {
    use axum::{
        body::{Body, to_bytes},
        http::{Method, Request, StatusCode},
    };
    use tower::ServiceExt as _;

    let workspace_hlae = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("workspace root")
        .join(".deps")
        .join("hlae");
    if !workspace_hlae
        .join(vibe_cs_hlae::HLAE_MANAGED_RELEASE_VERSION)
        .is_dir()
    {
        return;
    }

    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let state =
        AppState::new(storage, directory.path().join("empty-data")).with_hlae_root(workspace_hlae);
    let dispatcher = crate::build_dispatcher(state);

    let status_response = dispatcher
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/hlae/status")
                .body(Body::empty())
                .expect("status request"),
        )
        .await
        .expect("status response");
    assert_eq!(status_response.status(), StatusCode::OK);
    let status_body = to_bytes(status_response.into_body(), 1024 * 1024)
        .await
        .expect("status body");
    let status_json: serde_json::Value = serde_json::from_slice(&status_body).expect("status json");
    assert_eq!(status_json["available"], serde_json::json!(true));
    assert_eq!(
        status_json["managed_release"]["prepared"],
        serde_json::json!(true)
    );
    assert!(
        status_json["executable"]
            .as_str()
            .is_some_and(|path| path.ends_with("HLAE.exe"))
    );

    let quick_response = dispatcher
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/config/quick-check")
                .body(Body::empty())
                .expect("quick-check request"),
        )
        .await
        .expect("quick-check response");
    assert_eq!(quick_response.status(), StatusCode::OK);
    let quick_body = to_bytes(quick_response.into_body(), 1024 * 1024)
        .await
        .expect("quick-check body");
    let quick_json: serde_json::Value =
        serde_json::from_slice(&quick_body).expect("quick-check json");
    let hlae_check = quick_json["checks"]
        .as_array()
        .expect("checks array")
        .iter()
        .find(|check| check["kind"] == "hlae")
        .expect("hlae check");
    assert_eq!(hlae_check["state"], serde_json::json!("ready"));
}
