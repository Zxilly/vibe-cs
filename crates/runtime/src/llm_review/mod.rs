use std::collections::VecDeque;

use async_trait::async_trait;
use chrono::Utc;
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use uuid::Uuid;
use vibe_cs_application::{LlmReviewRequest, LlmReviewResult, ReviewPort};
use vibe_cs_domain::{AppConfig, DomainError};
use vibe_cs_storage::Storage;

mod client;
mod evidence;
#[cfg(test)]
mod tests;

use self::client::{integration_error, review_client, system_prompt, validate_citations};
use self::evidence::{build_evidence, normalized_player_id};

const MAXIMUM_COMMENTARY_CHARS: usize = 3_000;
const MAXIMUM_CACHE_ENTRIES: usize = 64;

#[derive(Debug, Default)]
struct ReviewCache {
    entries: VecDeque<(String, LlmReviewResult)>,
}

impl ReviewCache {
    fn get(&self, key: &str) -> Option<LlmReviewResult> {
        self.entries
            .iter()
            .find(|(candidate, _)| candidate == key)
            .map(|(_, result)| {
                let mut result = result.clone();
                result.cached = true;
                result
            })
    }

    fn insert(&mut self, key: String, result: LlmReviewResult) {
        if self.entries.len() == MAXIMUM_CACHE_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back((key, result));
    }
}

/// Generates explicitly requested, evidence-bounded match reviews.
#[derive(Debug)]
pub struct RuntimeReviewPort {
    storage: Storage,
    cache: Mutex<ReviewCache>,
}

impl RuntimeReviewPort {
    pub fn new(storage: Storage) -> Self {
        Self {
            storage,
            cache: Mutex::new(ReviewCache::default()),
        }
    }
}

#[async_trait]
impl ReviewPort for RuntimeReviewPort {
    async fn review(
        &self,
        demo_id: Uuid,
        request: LlmReviewRequest,
    ) -> Result<LlmReviewResult, DomainError> {
        let analysis = self
            .storage
            .get_analysis(demo_id)
            .await
            .map_err(|error| storage_error(&error))?
            .ok_or_else(|| DomainError::NotFound("demo analysis".to_owned()))?;
        let config = self
            .storage
            .get_config()
            .await
            .map_err(|error| storage_error(&error))?
            .unwrap_or_default();
        let client = review_client(&config)?;
        let prepared = build_evidence(&analysis, &request)?;
        let cache_key = cache_key(&config, &request, &prepared.sha256)?;
        if let Some(result) = self.cache.lock().await.get(&cache_key) {
            return Ok(result);
        }

        let system = system_prompt(&config, request.scope, request.tone)?;
        let review = client
            .structured_review(&system, &prepared.json)
            .await
            .map_err(integration_error)?;
        validate_citations(&review, &prepared.allowed_ids)?;

        let result = LlmReviewResult {
            demo_id,
            scope: request.scope,
            player_id: normalized_player_id(&request),
            highlight_ids: prepared.selected_highlight_ids,
            tone: request.tone,
            commentary: review.commentary,
            evidence_ids: review.evidence_ids,
            evidence_sha256: prepared.sha256,
            provider: config.llm.provider.trim().to_owned(),
            model: config.llm.model.trim().to_owned(),
            generated_at: Utc::now(),
            cached: false,
        };
        self.cache.lock().await.insert(cache_key, result.clone());
        Ok(result)
    }
}

fn cache_key(
    config: &AppConfig,
    request: &LlmReviewRequest,
    evidence_sha256: &str,
) -> Result<String, DomainError> {
    let request = serde_json::to_vec(request)
        .map_err(|error| DomainError::Internal(format!("serialize review request: {error}")))?;
    let mut hash = Sha256::new();
    hash.update(evidence_sha256.as_bytes());
    hash.update([0]);
    hash.update(config.llm.provider.as_bytes());
    hash.update([0]);
    hash.update(config.llm.model.as_bytes());
    hash.update([0]);
    hash.update(config.llm.base_url.as_bytes());
    hash.update([0]);
    hash.update(config.llm.api_key.as_bytes());
    hash.update([0]);
    hash.update(config.llm.prompt.as_bytes());
    hash.update([0]);
    hash.update(request);
    Ok(hex::encode(hash.finalize()))
}

fn storage_error(error: &vibe_cs_storage::StorageError) -> DomainError {
    DomainError::Internal(format!("storage operation failed: {error}"))
}
