use std::{sync::Arc, time::Duration};

use chrono::Utc;
use serde_json::{Value, json};
use tauri::ipc::Channel;
use uuid::Uuid;
use vibe_cs_domain::{AgentSessionEntry, AgentTurnStatus, LlmParameterStyle};

use crate::{
    agent::{
        runner::chat,
        types::{AgentBridge, AgentChatInput},
    },
    bridge::DesktopBridge,
};

#[tokio::test]
async fn host_preparation_failure_persists_turn_without_renderer_writes() {
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let session = storage
        .create_agent_session("Host lifecycle".to_owned())
        .await
        .unwrap();
    let state = AgentBridge::new(
        storage.clone(),
        DesktopBridge::new(Arc::new(tokio::sync::OnceCell::new())),
    );
    let project_id = Uuid::new_v4();
    let input = serde_json::from_value(json!({
        "requestId":Uuid::new_v4(),"sessionId":session.id,"projectId":project_id,
        "message":"Keep my instruction", "retryOf":null, "workspaceContext":{
            "projectId":project_id,"lens":"quick","selectedClipId":null,"selectedClipIds":[],
            "targetTrackId":null,"targetTrackIds":[],"playheadSeconds":null,"rangeInSeconds":null,"rangeOutSeconds":null
        }
    })).unwrap();
    let _ = chat(&state, input, Channel::new(|_| Ok(()))).await;
    let persisted = storage
        .get_agent_session(session.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        persisted.entries.len(),
        2,
        "the host must own the durable request and terminal reply"
    );
    assert!(matches!(
        &persisted.entries[1],
        vibe_cs_domain::AgentSessionEntry::Assistant {
            status: Some(vibe_cs_domain::AgentTurnStatus::Failed),
            error: Some(_),
            ..
        }
    ));
}

async fn lifecycle_fixture(
    outcome: &'static str,
) -> (AgentBridge, AgentChatInput, tokio::task::JoinHandle<()>) {
    use axum::{Router, response::IntoResponse, routing::post};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let counter = Arc::new(AtomicUsize::new(0));
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let address = listener.local_addr().unwrap();
    let router = Router::new().route(
        "/v1/chat/completions",
        post(move || {
            let counter = Arc::clone(&counter);
            async move {
                let index = counter.fetch_add(1, Ordering::SeqCst);
                if index > 0 && outcome == "stall" {
                    std::future::pending::<()>().await;
                }
                if index > 0 && outcome == "fail" {
                    return (axum::http::StatusCode::BAD_GATEWAY, "test provider failed")
                        .into_response();
                }
                let (delta, finish) = if index == 0 {
                    (json!({"role":"assistant","tool_calls":[{"index":0,"id":"read-current","type":"function","function":{"name":"read_workspace","arguments":"{}"}}]}), "tool_calls")
                } else {
                    (json!({"role":"assistant","content":"The workspace is current."}), "stop")
                };
                let chunk = |delta: Value, finish: Option<&str>| json!({"id":"host-test","object":"chat.completion.chunk","created":0,"model":"host-test","choices":[{"index":0,"delta":delta,"finish_reason":finish}]});
                let body = format!(
                    "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                    chunk(delta, None),
                    chunk(json!({}), Some(finish))
                );
                ([("content-type", "text/event-stream")], body).into_response()
            }
        }),
    );
    let provider = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let mut config = vibe_cs_domain::AppConfig::default();
    config.llm.api_key = "host-test-key".to_owned();
    config.llm.base_url = format!("http://{address}/v1");
    config.llm.model = "host-test".to_owned();
    config.llm.provider = "host-test".to_owned();
    config.llm.parameter_style = LlmParameterStyle::OpenAi;
    storage.put_config(config).await.unwrap();
    let project_id = Uuid::new_v4();
    let story_id = Uuid::new_v4();
    let project: vibe_cs_domain::Project = serde_json::from_value(json!({
        "id":project_id,"name":"Host turn","revision":1,"created_at":Utc::now(),"updated_at":Utc::now(),
        "document":{"width":1920,"height":1080,"fps":60,"duration_seconds":0,"story_track_id":story_id,
            "tracks":[{"id":story_id,"name":"Story","kind":"video","order":0,"muted":false,"solo":false,"volume":1,"pan":0,"keyframes":[],"locked":false,"hidden":false,"clips":[]}],
            "markers":[],"settings":{"source_demo_ids":[],"ripple_sequence_markers":false,"use_media_proxies":false}}
    })).unwrap();
    storage.create_project(project).await.unwrap();
    let session = storage
        .create_agent_session("Host lifecycle".to_owned())
        .await
        .unwrap();
    let input = serde_json::from_value(json!({
        "requestId":Uuid::new_v4(),"sessionId":session.id,"projectId":project_id,"retryOf":null,
        "message":"Read the workspace and finish", "workspaceContext":{
            "projectId":project_id,"lens":"quick","selectedClipId":null,"selectedClipIds":[],
            "targetTrackId":null,"targetTrackIds":[],"playheadSeconds":null,"rangeInSeconds":null,"rangeOutSeconds":null
        }
    })).unwrap();
    (
        AgentBridge::new(
            storage,
            DesktopBridge::new(Arc::new(tokio::sync::OnceCell::new())),
        ),
        input,
        provider,
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_model_tool_turn_is_durable_before_complete_and_releases_lease() {
    let (state, input, provider) = lifecycle_fixture("complete").await;
    let project_id = input.project_id;
    let completed = Arc::new(std::sync::Mutex::new(None));
    let observed = Arc::clone(&completed);
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        chat(
            &state,
            input,
            Channel::new(move |body| {
                let event: Value = body.deserialize().unwrap();
                if event["type"] == "complete" {
                    *observed.lock().unwrap() = Some(event["turn"].clone());
                }
                Ok(())
            }),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    provider.abort();
    let persisted = state
        .storage
        .get_agent_session(result.session_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(persisted.entries.last(), Some(&result.turn));
    assert_eq!(
        completed.lock().unwrap().as_ref(),
        Some(&serde_json::to_value(&result.turn).unwrap())
    );
    assert!(
        matches!(&result.turn,AgentSessionEntry::Assistant {status:Some(AgentTurnStatus::Completed),tool_calls,content,..} if tool_calls.len()==1 && content=="The workspace is current.")
    );
    assert!(
        state
            .storage
            .get_project_edit_lease(project_id)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(state.cancellations.lock().await.len(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropped_ipc_waiter_cancels_host_and_persists_completed_tool_evidence() {
    let (state, input, provider) = lifecycle_fixture("stall").await;
    let project_id = input.project_id;
    let session_id = input.session_id;
    let tool_finished = Arc::new(tokio::sync::Notify::new());
    let observed = Arc::clone(&tool_finished);
    let runner = state.clone();
    let waiter = tokio::spawn(async move {
        chat(
            &runner,
            input,
            Channel::new(move |body| {
                let event: Value = body.deserialize().unwrap();
                if event["type"] == "toolCallFinished" {
                    observed.notify_one();
                }
                Ok(())
            }),
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(5), tool_finished.notified())
        .await
        .unwrap();
    assert!(
        state
            .storage
            .get_project_edit_lease(project_id)
            .await
            .unwrap()
            .is_some()
    );
    waiter.abort();
    tokio::time::timeout(Duration::from_secs(5),async {
        loop {
            let session = state.storage.get_agent_session(session_id).await.unwrap().unwrap();
            if matches!(session.entries.last(),Some(AgentSessionEntry::Assistant {status:Some(AgentTurnStatus::Cancelled),tool_calls,..}) if tool_calls.len()==1) { break; }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    provider.abort();
    assert!(
        state
            .storage
            .get_project_edit_lease(project_id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disconnected_channel_cancels_the_host_turn_without_losing_its_tools() {
    let (state, input, provider) = lifecycle_fixture("stall").await;
    let project_id = input.project_id;
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        chat(
            &state,
            input,
            Channel::new(move |body| {
                let event: Value = body.deserialize().unwrap();
                if event["type"] == "toolCallFinished" {
                    return Err(std::io::Error::other("test disconnected renderer").into());
                }
                Ok(())
            }),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    provider.abort();
    assert!(
        matches!(&result.turn,AgentSessionEntry::Assistant {status:Some(AgentTurnStatus::Cancelled),tool_calls,..} if tool_calls.len()==1)
    );
    assert!(
        state
            .storage
            .get_project_edit_lease(project_id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn provider_failure_keeps_completed_tools_and_terminalizes_the_same_host_turn() {
    let (state, input, provider) = lifecycle_fixture("fail").await;
    let project_id = input.project_id;
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        chat(&state, input, Channel::new(|_| Ok(()))),
    )
    .await
    .unwrap()
    .unwrap();
    provider.abort();
    assert!(
        matches!(&result.turn,AgentSessionEntry::Assistant {status:Some(AgentTurnStatus::Failed),error:Some(_),tool_calls,..} if tool_calls.len()==1)
    );
    assert!(
        state
            .storage
            .get_project_edit_lease(project_id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn runner_panic_is_terminalized_by_the_host_supervisor() {
    let (state, input, provider) = lifecycle_fixture("complete").await;
    let project_id = input.project_id;
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        chat(
            &state,
            input,
            Channel::new(|body| {
                let event: Value = body.deserialize().unwrap();
                assert_ne!(event["type"], "toolCallStarted", "test runner interruption");
                Ok(())
            }),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    provider.abort();
    assert!(matches!(
        &result.turn,
        AgentSessionEntry::Assistant {
            status: Some(AgentTurnStatus::Failed),
            error: Some(_),
            ..
        }
    ));
    assert!(
        state
            .storage
            .get_project_edit_lease(project_id)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(state.cancellations.lock().await.len(), 0);
}
