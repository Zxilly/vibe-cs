//! Shared, transport-agnostic models for the `Vibe CS` application.

mod agent_session;
mod analysis;
mod analysis_run;
mod audio_intelligence;
mod capture_bounds;
pub mod compact_replay_frames;
mod config;
mod cosmetics;
mod demo;
mod editor;
mod error;
mod insights;
mod match_history;
mod media;
pub mod players;
mod project;
mod recording;
mod replay_request;
mod review_metadata;
mod round_equipment;
mod round_replay;
mod smoke_field;

pub use agent_session::*;
pub use analysis::*;
pub use analysis_run::*;
pub use audio_intelligence::*;
pub use capture_bounds::*;
pub use config::*;
pub use cosmetics::*;
pub use demo::*;
pub use editor::*;
pub use error::*;
pub use insights::*;
pub use match_history::*;
pub use media::*;
pub use players::*;
pub use project::*;
pub use recording::*;
pub use replay_request::*;
pub use review_metadata::*;
pub use round_equipment::*;
pub use round_replay::*;
pub use smoke_field::*;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: u64,
    pub page: u32,
    pub page_size: u32,
}

impl<T> Page<T> {
    #[must_use]
    pub const fn empty(page: u32, page_size: u32) -> Self {
        Self {
            items: Vec::new(),
            total: 0,
            page,
            page_size,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_empty_keeps_requested_window() {
        let page = Page::<DemoRecord>::empty(3, 48);
        assert_eq!(page.items.len(), 0);
        assert_eq!(page.total, 0);
        assert_eq!(page.page, 3);
        assert_eq!(page.page_size, 48);
    }

    #[test]
    fn config_debug_redacts_secrets() {
        let mut config = AppConfig::default();
        config.llm.api_key = "llm-secret".to_owned();
        config.llm.parameters = serde_json::json!({
            "temperature": 0.2,
            "provider_token": "parameter-secret"
        });
        config.steam.web_api_key = "steam-api-secret".to_owned();
        config.steam.authentication_code = "steam-auth-secret".to_owned();
        config.steam.known_share_code = "steam-share-secret".to_owned();

        let rendered = format!("{config:?}");
        assert!(!rendered.contains("llm-secret"));
        assert!(!rendered.contains("parameter-secret"));
        assert!(!rendered.contains("steam-api-secret"));
        assert!(!rendered.contains("steam-auth-secret"));
        assert!(!rendered.contains("steam-share-secret"));
        assert!(rendered.contains("[REDACTED]"));
    }

    #[test]
    fn llm_provider_parameters_are_open_but_cannot_replace_agent_structure() {
        assert!(
            validate_llm_provider_parameters(&serde_json::json!({
                "temperature": 0.2,
                "reasoning": {"effort": "high"},
                "thinking": {"type": "adaptive"},
                "output_config": {"effort": "high"}
            }))
            .is_ok()
        );
        assert!(validate_llm_provider_parameters(&serde_json::json!([])).is_err());
        for reserved in [
            "model",
            "messages",
            "tools",
            "tool_choice",
            "stream",
            "api_key",
        ] {
            let mut parameters = serde_json::Map::new();
            parameters.insert(reserved.to_owned(), serde_json::Value::Bool(true));
            assert!(
                validate_llm_provider_parameters(&serde_json::Value::Object(parameters)).is_err(),
                "{reserved} must stay runtime-owned"
            );
        }
    }

    #[test]
    fn omitted_llm_parameters_mean_provider_defaults() {
        let config = serde_json::from_value::<LlmConfig>(serde_json::json!({
            "provider": "openrouter",
            "model": "stealth/ox-alpha",
            "base_url": "https://openrouter.ai/api/v1",
            "api_key": "secret",
            "prompt": ""
        }))
        .expect("LLM config without optional provider parameters");
        assert_eq!(config.parameter_style, LlmParameterStyle::OpenAi);
        assert_eq!(config.parameters, serde_json::json!({}));
    }

    #[test]
    fn review_metadata_has_one_bounded_contract_for_demo_player_and_round_subjects() {
        let tag_id = uuid::Uuid::new_v4();
        ReviewMetadataUpdate {
            comment: "Review the B retake".to_owned(),
            tag_ids: vec![tag_id],
        }
        .validate()
        .expect("bounded review metadata");

        assert!(
            ReviewMetadataUpdate {
                comment: "x".repeat(REVIEW_COMMENT_MAX_CHARS + 1),
                tag_ids: Vec::new(),
            }
            .validate()
            .is_err()
        );
        assert!(
            ReviewMetadataUpdate {
                comment: String::new(),
                tag_ids: vec![tag_id, tag_id],
            }
            .validate()
            .is_err()
        );

        let round = RoundReviewMetadata {
            demo_id: uuid::Uuid::new_v4(),
            source_sha256: "a".repeat(64),
            round: 13,
            comment: "Late utility".to_owned(),
            tags: Vec::new(),
            updated_at: chrono::Utc::now(),
        };
        let encoded = serde_json::to_value(&round).expect("round review metadata");
        assert_eq!(
            serde_json::from_value::<RoundReviewMetadata>(encoded)
                .expect("strict round review metadata"),
            round
        );
    }
}
