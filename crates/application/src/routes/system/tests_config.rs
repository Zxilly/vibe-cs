use axum::extract::State;
use vibe_cs_domain::AppConfig;

use crate::{ApiJson, AppState};

use super::{
    config::{ConfigDto, merge_llm_api_key, put_config, validate_config},
    directory_usage,
};

#[test]
fn public_config_uses_only_canonical_current_fields() {
    let config = AppConfig {
        locale: "en-US".to_owned(),
        cs2_path: "C:/Game/game.exe".to_owned(),
        ..AppConfig::default()
    };
    let dto = ConfigDto::from(config);
    assert_eq!(dto.locale, "en-US");
    assert_eq!(dto.cs2_path, "C:/Game/game.exe");
    let json = serde_json::to_string(&dto).expect("serialize public config");
    for retired in [
        "language",
        "game_path",
        "output_directory",
        "analysis_mode",
        "obs",
        "ffmpeg_path",
        "ffprobe_path",
        "preferred_encoder",
        "hlae_path",
    ] {
        assert!(!json.contains(&format!("\"{retired}\"")));
    }
}

#[test]
fn config_response_exposes_only_native_hlae_recording_controls() {
    let response = serde_json::to_value(ConfigDto::from(AppConfig::default()))
        .expect("serialize public configuration");
    let recording = response["recording"]
        .as_object()
        .expect("recording configuration object");
    let mut fields = recording.keys().map(String::as_str).collect::<Vec<_>>();
    fields.sort_unstable();

    assert_eq!(
        fields,
        [
            "camera_fov",
            "flash_alpha",
            "fps",
            "post_roll_seconds",
            "pre_roll_seconds",
            "resolution",
            "show_hud",
            "show_radar",
            "viewmodel_fov",
            // One three-valued enum where `mute_voice` and
            // `isolate_target_voice` used to be. §10 note 5.
            "voice",
        ]
    );
}

#[test]
fn serialized_config_never_contains_credentials() {
    let mut config = AppConfig::default();
    config.llm.api_key = "llm-private-value".to_owned();
    config.steam.web_api_key = "steam-api-private-value".to_owned();
    config.steam.authentication_code = "steam-auth-private-value".to_owned();
    config.steam.known_share_code = "steam-share-private-value".to_owned();
    let dto = ConfigDto::from(config);
    let json = serde_json::to_string(&dto).expect("serialize config response");
    assert!(!json.contains("\"obs\""));
    assert!(!json.contains("obs_host"));
    assert!(!json.contains("obs_port"));
    assert!(!json.contains("obs_has_password"));
    assert!(!json.contains("ffmpeg_path"));
    assert!(!json.contains("ffprobe_path"));
    assert!(!json.contains("preferred_encoder"));
    assert!(!json.contains("hlae_path"));
    assert!(!json.contains("llm-private-value"));
    assert!(!json.contains("steam-api-private-value"));
    assert!(!json.contains("steam-auth-private-value"));
    assert!(!json.contains("steam-share-private-value"));
    assert!(json.contains("\"llm_has_api_key\":true"));
    assert!(json.contains("\"steam_has_web_api_key\":true"));
    assert!(json.contains("\"steam_has_authentication_code\":true"));
    assert!(json.contains("\"steam_has_share_code\":true"));
    assert!(json.contains("\"clear_llm_api_key\":false"));
}

#[tokio::test]
async fn retired_configuration_fields_are_rejected() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let state = AppState::new(storage, directory.path().to_path_buf());
    let canonical = serde_json::to_value(ConfigDto::from(AppConfig::default()))
        .expect("serialize public configuration");
    for (path, value) in [
        ("obs", serde_json::json!({ "host": "127.0.0.1" })),
        ("ffmpeg_path", serde_json::json!("C:\\Tools\\ffmpeg.exe")),
        ("ffprobe_path", serde_json::json!("C:\\Tools\\ffprobe.exe")),
        ("preferred_encoder", serde_json::json!("h264_nvenc")),
        ("hlae_path", serde_json::json!("C:\\Tools\\HLAE.exe")),
    ] {
        let mut payload = canonical.clone();
        payload[path] = value;
        assert!(
            put_config(State(state.clone()), ApiJson(payload))
                .await
                .is_err()
        );
    }
    let mut recording_payload = canonical;
    recording_payload["recording"]["capture_delay_ms"] = serde_json::json!(250);
    assert!(
        put_config(State(state), ApiJson(recording_payload))
            .await
            .is_err()
    );
}

#[test]
fn llm_key_can_be_preserved_replaced_or_explicitly_cleared() {
    let mut current = AppConfig::default();
    current.llm.provider = "openai-compatible".to_owned();
    current.llm.base_url = "https://provider.example/v1".to_owned();
    current.llm.api_key = "saved-secret".to_owned();

    let mut preserved = current.clone();
    preserved.llm.api_key.clear();
    merge_llm_api_key(&current, &mut preserved, false).expect("preserve secret");
    assert_eq!(preserved.llm.api_key, "saved-secret");

    let mut replaced = current.clone();
    replaced.llm.base_url = "https://new-provider.example/v1".to_owned();
    replaced.llm.api_key = "new-secret".to_owned();
    merge_llm_api_key(&current, &mut replaced, false).expect("replace secret");
    assert_eq!(replaced.llm.api_key, "new-secret");

    let mut cleared = current.clone();
    cleared.llm.base_url = "https://new-provider.example/v1".to_owned();
    cleared.llm.api_key.clear();
    merge_llm_api_key(&current, &mut cleared, true).expect("clear secret");
    assert_eq!(cleared.llm.api_key, "");
}

#[test]
fn llm_scope_change_never_reuses_a_redacted_key() {
    let mut current = AppConfig::default();
    current.llm.provider = "openai-compatible".to_owned();
    current.llm.base_url = "https://provider.example/v1".to_owned();
    current.llm.api_key = "saved-secret".to_owned();
    let mut updated = current.clone();
    updated.llm.base_url = "https://new-provider.example/v1".to_owned();
    updated.llm.api_key.clear();

    assert!(merge_llm_api_key(&current, &mut updated, false).is_err());
    assert_eq!(updated.llm.api_key, "");
}

#[test]
fn llm_provider_parameters_are_validated_before_persistence() {
    let mut config = AppConfig::default();
    config.llm.parameters = serde_json::json!({
        "temperature": 0.2,
        "reasoning_effort": "high",
        "thinking": {"type": "adaptive"}
    });
    assert!(validate_config(&config).is_ok());

    config.llm.parameters = serde_json::json!({"tools": []});
    assert!(validate_config(&config).is_err());
    config.llm.parameters = serde_json::json!(["not", "an", "object"]);
    assert!(validate_config(&config).is_err());
}

#[test]
fn native_hlae_recording_controls_are_validated_at_the_configuration_boundary() {
    let mut config = AppConfig::default();
    assert!(validate_config(&config).is_ok());
    config.recording.pre_roll_seconds = -1.0;
    assert!(validate_config(&config).is_err());
    config.recording.pre_roll_seconds = 3.0;
    config.recording.fps = 144;
    assert!(validate_config(&config).is_err());
    config.recording.fps = 60;
    config.recording.camera_fov = 200.0;
    assert!(validate_config(&config).is_err());
    config.recording.camera_fov = 90.0;
    config.recording.viewmodel_fov = 40.0;
    assert!(validate_config(&config).is_err());
    config.recording.viewmodel_fov = 68.0;
    // The voice combination this used to reject is unrepresentable now
    // (§10 note 5): `voice` is one three-valued enum, so every value it can
    // hold is legal and there is nothing left here to validate.
    for policy in [
        vibe_cs_domain::RecordingVoicePolicy::AllPlayers,
        vibe_cs_domain::RecordingVoicePolicy::Muted,
        vibe_cs_domain::RecordingVoicePolicy::TargetOnly,
    ] {
        config.recording.voice = policy;
        assert!(validate_config(&config).is_ok());
    }
}

#[test]
fn steam_credentials_are_validated_at_the_configuration_boundary() {
    let mut config = AppConfig {
        steam: vibe_cs_domain::SteamConfig {
            steam_id: "76561198000000000".to_owned(),
            web_api_key: "a".repeat(32),
            authentication_code: "ABCD-EFGHI-JKLM".to_owned(),
            known_share_code: "CSGO-ABCDE-ABCDE-ABCDE-ABCDE-ABCDE".to_owned(),
            maximum_results: 20,
        },
        ..AppConfig::default()
    };
    assert!(validate_config(&config).is_ok());
    config.steam.web_api_key = "not-a-key".to_owned();
    assert!(validate_config(&config).is_err());
    config.steam.web_api_key = "a".repeat(32);
    config.steam.known_share_code = "CSGO-ABCDI-ABCDE-ABCDE-ABCDE-ABCDE".to_owned();
    assert!(validate_config(&config).is_err());
}

#[test]
fn watch_configuration_accepts_only_bounded_absolute_paths() {
    let mut config = AppConfig {
        demo_watch_paths: vec!["relative/demos".to_owned()],
        ..AppConfig::default()
    };
    assert!(validate_config(&config).is_err());
    let absolute = std::env::current_dir()
        .expect("current directory")
        .join("demos");
    config.demo_watch_paths = (0..65)
        .map(|index| {
            absolute
                .join(index.to_string())
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert!(validate_config(&config).is_err());
    config.demo_watch_paths = vec![absolute.to_string_lossy().into_owned()];
    assert!(validate_config(&config).is_ok());
}

#[test]
fn directory_usage_counts_files_without_following_links() {
    let root = tempfile::tempdir().expect("temporary directory");
    std::fs::create_dir(root.path().join("nested")).expect("nested directory");
    std::fs::write(root.path().join("first.bin"), [0_u8; 3]).expect("first file");
    std::fs::write(root.path().join("nested/second.bin"), [0_u8; 5]).expect("second file");

    let usage = directory_usage(root.path(), 16);

    assert_eq!(usage.bytes, 8);
    assert_eq!(usage.files, 2);
    assert_eq!(usage.directories, 2);
    assert!(usage.complete);
}

#[test]
fn directory_usage_reports_a_bounded_partial_scan() {
    let root = tempfile::tempdir().expect("temporary directory");
    std::fs::write(root.path().join("first.bin"), [0_u8; 3]).expect("first file");

    let usage = directory_usage(root.path(), 1);

    assert!(!usage.complete);
    assert_eq!(usage.files, 0);
    assert_eq!(usage.directories, 1);
}
