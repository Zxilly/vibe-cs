use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use async_trait::async_trait;
use chrono::Utc;
use tokio::sync::Mutex;
use uuid::Uuid;
use vibe_cs_domain::{
    DomainError, LlmConfig, MatchDownloadJob, MatchDownloadStatus,
    MatchHistoryQuery as DomainQuery, Page, SteamMatchRecord,
};

use super::*;
use crate::{
    DemoPlaybackLaunch, DemoPlaybackLaunchRequest, DemoPlaybackStop, IntegrationPort,
    LlmCapabilities, LlmProtocol, LlmTestResult, MatchHistorySyncResult,
};

#[derive(Debug, Default)]
struct CapturingIntegrations {
    calls: AtomicUsize,
    events: Mutex<Vec<String>>,
    last_history: Mutex<Option<DomainQuery>>,
    last_llm: Mutex<Option<LlmConfig>>,
    last_download: Mutex<Option<String>>,
    last_cancel: Mutex<Option<Uuid>>,
}

fn stub_download_job(id: Uuid, match_record_id: String) -> MatchDownloadJob {
    let now = Utc::now();
    MatchDownloadJob {
        id,
        match_record_id,
        status: MatchDownloadStatus::Queued,
        downloaded_bytes: 0,
        total_bytes: None,
        progress: 0.0,
        demo_id: None,
        error: None,
        error_code: None,
        created_at: now,
        updated_at: now,
    }
}

#[async_trait]
impl IntegrationPort for CapturingIntegrations {
    async fn llm_test(&self, config: LlmConfig) -> Result<LlmTestResult, DomainError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.events.lock().await.push("llm_test".to_owned());
        *self.last_llm.lock().await = Some(config.clone());
        Ok(LlmTestResult {
            ok: true,
            provider: config.provider,
            model: config.model,
            capabilities: LlmCapabilities {
                protocol: LlmProtocol::OpenaiChatCompletions,
                chat: true,
                stream: true,
                tools: true,
            },
        })
    }

    async fn play_demo(
        &self,
        _request: DemoPlaybackLaunchRequest,
    ) -> Result<DemoPlaybackLaunch, DomainError> {
        Err(DomainError::DependencyUnavailable("demo_play".to_owned()))
    }

    async fn stop_demo(&self, _session_token: Uuid) -> Result<DemoPlaybackStop, DomainError> {
        Err(DomainError::DependencyUnavailable("demo_stop".to_owned()))
    }

    async fn list_match_history(
        &self,
        query: DomainQuery,
    ) -> Result<Page<SteamMatchRecord>, DomainError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.events.lock().await.push("match_history".to_owned());
        *self.last_history.lock().await = Some(query);
        Ok(Page {
            items: Vec::new(),
            total: 0,
            page: 1,
            page_size: 50,
        })
    }

    async fn sync_match_history(&self) -> Result<MatchHistorySyncResult, DomainError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.events
            .lock()
            .await
            .push("match_history_sync".to_owned());
        Ok(MatchHistorySyncResult {
            synced: 0,
            created: 0,
            total: 0,
            cursor_advanced: false,
        })
    }

    async fn start_match_download(
        &self,
        match_id: String,
    ) -> Result<MatchDownloadJob, DomainError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.events
            .lock()
            .await
            .push("match_history_download".to_owned());
        *self.last_download.lock().await = Some(match_id.clone());
        Ok(stub_download_job(Uuid::new_v4(), match_id))
    }

    async fn list_active_match_downloads(&self) -> Result<Vec<MatchDownloadJob>, DomainError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.events
            .lock()
            .await
            .push("match_history_downloads_active".to_owned());
        Ok(Vec::new())
    }

    async fn cancel_match_download(&self, job_id: Uuid) -> Result<MatchDownloadJob, DomainError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.events
            .lock()
            .await
            .push("match_history_download_cancel".to_owned());
        *self.last_cancel.lock().await = Some(job_id);
        Ok(stub_download_job(job_id, "account:match".to_owned()))
    }
}

async fn test_state(integrations: Arc<CapturingIntegrations>) -> (tempfile::TempDir, AppState) {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let state =
        AppState::new(storage, directory.path().to_path_buf()).with_integrations(integrations);
    (directory, state)
}

#[tokio::test]
async fn llm_connection_test_forwards_unsaved_form_configuration() {
    let integrations = Arc::new(CapturingIntegrations::default());
    let (_directory, state) = test_state(Arc::clone(&integrations)).await;
    let llm_config = LlmConfig {
        provider: "openai-compatible".to_owned(),
        model: "test-model".to_owned(),
        base_url: "https://example.test/v1".to_owned(),
        api_key: "temporary".to_owned(),
        ..LlmConfig::default()
    };

    let llm_response = llm_test(State(state), ApiJson(llm_config.clone()))
        .await
        .expect("LLM test request");
    assert!(llm_response.0.capabilities.chat);
    assert!(llm_response.0.capabilities.stream);
    assert!(llm_response.0.capabilities.tools);
    assert_eq!(
        integrations.last_llm.lock().await.as_ref(),
        Some(&llm_config)
    );
}

#[tokio::test]
async fn match_history_routes_forward_paging_sync_and_job_controls() {
    let integrations = Arc::new(CapturingIntegrations::default());
    let (_directory, state) = test_state(Arc::clone(&integrations)).await;

    let _ = match_history(
        State(state.clone()),
        ApiQuery(MatchHistoryQuery {
            steam_id: None,
            search: Some("nuke".to_owned()),
            page: 2,
            page_size: 25,
        }),
    )
    .await
    .expect("list history");
    let _ = match_history_sync(State(state.clone()))
        .await
        .expect("sync history");
    let _ = match_history_download(
        State(state.clone()),
        ApiJson(MatchHistoryDownloadRequest {
            match_id: "account:match".to_owned(),
        }),
    )
    .await
    .expect("start download");
    let _ = match_history_active_downloads(State(state.clone()))
        .await
        .expect("list active downloads");
    let job_id = Uuid::new_v4();
    let _ = match_history_download_cancel(State(state), AxumPath(job_id.to_string()))
        .await
        .expect("cancel download");

    let events = integrations.events.lock().await;
    assert_eq!(
        *events,
        vec![
            "match_history",
            "match_history_sync",
            "match_history_download",
            "match_history_downloads_active",
            "match_history_download_cancel",
        ]
    );
    let history = integrations.last_history.lock().await;
    assert_eq!(history.as_ref().and_then(|q| q.page), Some(2));
    assert_eq!(history.as_ref().and_then(|q| q.page_size), Some(25));
    assert_eq!(
        history.as_ref().and_then(|q| q.search.as_deref()),
        Some("nuke")
    );
    assert_eq!(
        integrations.last_download.lock().await.as_deref(),
        Some("account:match")
    );
    assert_eq!(*integrations.last_cancel.lock().await, Some(job_id));
}
