use std::{sync::Arc, time::Duration};

use chrono::Utc;
use serde_json::json;
use tauri::ipc::Channel;
use uuid::Uuid;
use vibe_cs_agent::{
    AgentConfig as EmbeddedAgentConfig, AgentProviderProtocol as EmbeddedAgentProviderProtocol,
    AgentRequest as EmbeddedAgentRequest, AgentStreamEvent as EmbeddedAgentStreamEvent,
    AgentToolHost, Cancellation,
};
use vibe_cs_domain::{AgentTurnMetadata, LlmParameterStyle, ProjectEditLease};
use vibe_cs_storage::ProjectLeaseAcquire;

use crate::agent_context::{model_history, turn_context};

use super::{
    evidence::load_project_evidence,
    stream::{AgentTurnStream, CancelAgentOnDrop},
    tool_host::DesktopAgentToolHost,
    types::{
        AgentBridge, AgentChatInput, AgentChatResult, AgentCommandError, AgentEvent, AgentStatus,
        AgentToolCallStarted, domain_tool_call, validate_workspace_context,
    },
};

pub(super) async fn status(state: &AgentBridge) -> Result<AgentStatus, AgentCommandError> {
    let (config, api_key) = resolved_agent_config(state).await?;
    Ok(AgentStatus {
        runtime_available: true,
        configured: !api_key.is_empty()
            && !config.llm.model.is_empty()
            && !config.llm.base_url.is_empty(),
        provider: config.llm.provider,
        model: config.llm.model,
        streaming: true,
    })
}

async fn resolved_agent_config(
    state: &AgentBridge,
) -> Result<(vibe_cs_domain::AppConfig, String), AgentCommandError> {
    let config = state
        .storage
        .get_config()
        .await
        .map_err(|error| {
            AgentCommandError::internal(format!("unable to read agent configuration: {error}"))
        })?
        .unwrap_or_default();
    #[cfg(all(debug_assertions, not(test)))]
    let mut config = config;
    #[cfg(all(debug_assertions, not(test)))]
    let development_key = std::env::var("VIBE_CS_AGENT_API_KEY")
        .ok()
        .filter(|value| !value.trim().is_empty());
    #[cfg(all(debug_assertions, not(test)))]
    if development_key.is_some() {
        "kimi-for-coding".clone_into(&mut config.llm.provider);
        "k3".clone_into(&mut config.llm.model);
        "https://api.kimi.com/coding/v1".clone_into(&mut config.llm.base_url);
    }
    #[cfg(all(debug_assertions, not(test)))]
    let api_key = development_key.unwrap_or_else(|| config.llm.api_key.clone());
    #[cfg(any(not(debug_assertions), test))]
    let api_key = config.llm.api_key.clone();
    Ok((config, api_key))
}

pub(super) async fn cancel(
    state: &AgentBridge,
    request_id: Uuid,
) -> Result<bool, AgentCommandError> {
    let cancellation = state.cancellations.lock().await.get(&request_id).cloned();
    if let Some(cancellation) = cancellation {
        cancellation.cancel();
        return Ok(true);
    }
    Ok(false)
}

pub(super) async fn chat(
    state: &AgentBridge,
    input: AgentChatInput,
    on_event: Channel<AgentEvent>,
) -> Result<AgentChatResult, AgentCommandError> {
    let message = input.message.trim();
    if message.is_empty() || message.chars().count() > 8_000 {
        return Err(AgentCommandError::invalid(
            "agent message must contain between 1 and 8000 characters",
        ));
    }
    validate_workspace_context(&input)?;
    let cancellation = Arc::new(Cancellation::new());
    {
        let mut cancellations = state.cancellations.lock().await;
        if cancellations.contains_key(&input.request_id) {
            return Err(AgentCommandError::invalid(
                "agent request identifier is already active",
            ));
        }
        cancellations.insert(input.request_id, Arc::clone(&cancellation));
    }
    let _waiter = CancelAgentOnDrop(Arc::clone(&cancellation));
    let owned_state = state.clone();
    // The supervisor outlives a dropped IPC waiter. It always owns terminal persistence.
    tokio::spawn(async move {
        let stream = Arc::new(AgentTurnStream::new(on_event, Arc::clone(&cancellation)));
        let result = run_owned_agent_chat(&owned_state, input.clone(), Arc::clone(&stream)).await;
        stream.stop_heartbeat();
        owned_state
            .cancellations
            .lock()
            .await
            .remove(&input.request_id);
        result
    })
    .await
    .map_err(|error| AgentCommandError::internal(format!("Agent supervisor failed: {error}")))?
}

async fn run_owned_agent_chat(
    state: &AgentBridge,
    input: AgentChatInput,
    stream: Arc<AgentTurnStream>,
) -> Result<AgentChatResult, AgentCommandError> {
    let turn = state
        .storage
        .begin_agent_turn(
            input.session_id,
            input.request_id,
            input.message.clone(),
            input.retry_of,
        )
        .await
        .map_err(|error| {
            AgentCommandError::internal(format!("unable to start durable Agent turn: {error}"))
        })?;
    stream.send(AgentEvent::Started {
        session_id: input.session_id,
    });
    let runner_state = state.clone();
    let runner_input = input.clone();
    let runner_stream = Arc::clone(&stream);
    let session_lock = state.session_lock(input.session_id).await;
    let session_guard = tokio::select! {
        guard = session_lock.lock() => Some(guard),
        () = stream.cancellation.cancelled() => None,
    };
    let result = if session_guard.is_some() {
        tokio::spawn(async move {
            run_scheduled_agent_chat(
                &runner_state,
                &runner_input,
                &runner_stream,
                runner_input.session_id,
                &runner_stream.cancellation,
            )
            .await
        })
        .await
        .unwrap_or_else(|error| {
            Err(AgentCommandError::internal(format!(
                "Agent runner failed: {error}"
            )))
        })
    } else {
        Err(AgentCommandError::unavailable(
            "agent request was cancelled",
        ))
    };
    stream.flush();
    let update = stream.build_terminal_update(result);
    let mut retry_delay = Duration::from_millis(25);
    let terminal = loop {
        match state
            .storage
            .finish_agent_turn(
                input.session_id,
                input.request_id,
                turn.id(),
                update.clone(),
            )
            .await
        {
            Ok(Some(turn)) => break turn,
            Ok(None) => {
                return Err(AgentCommandError::internal(
                    "Agent session disappeared before its turn finished",
                ));
            }
            Err(error) if error.is_transient() => {
                tokio::time::sleep(retry_delay).await;
                retry_delay = (retry_delay * 2).min(Duration::from_secs(1));
            }
            Err(error) => {
                if let Err(cleanup) = state
                    .storage
                    .release_agent_turn_lease(input.session_id, input.request_id)
                    .await
                {
                    tracing::error!(%cleanup, "unable to release failed Agent turn lease");
                }
                return Err(AgentCommandError::internal(format!(
                    "unable to save terminal Agent turn: {error}"
                )));
            }
        }
    };
    stream.stop_heartbeat();
    stream.send(AgentEvent::Complete {
        turn: terminal.clone(),
    });
    Ok(AgentChatResult {
        session_id: input.session_id,
        turn: terminal,
    })
}

async fn run_scheduled_agent_chat(
    state: &AgentBridge,
    input: &AgentChatInput,
    on_event: &AgentTurnStream,
    session_id: Uuid,
    cancellation: &Cancellation,
) -> Result<AgentTurnMetadata, AgentCommandError> {
    let _chat_permit = tokio::select! {
        permit = state.chat_gate.acquire() => permit
            .map_err(|_| AgentCommandError::unavailable("agent scheduler is closed"))?,
        () = cancellation.cancelled() => return Err(AgentCommandError::unavailable("agent request was cancelled")),
    };
    run_agent_chat(state, input, on_event, session_id, cancellation).await
}

async fn run_agent_chat(
    state: &AgentBridge,
    input: &AgentChatInput,
    on_event: &AgentTurnStream,
    session_id: Uuid,
    cancellation: &Cancellation,
) -> Result<AgentTurnMetadata, AgentCommandError> {
    let message = input.message.trim();
    let session = state
        .storage
        .get_agent_session(session_id)
        .await
        .map_err(|error| {
            AgentCommandError::internal(format!("unable to read durable Agent session: {error}"))
        })?
        .ok_or_else(|| AgentCommandError::invalid("Agent session does not exist"))?;
    let history = model_history(&session, input.request_id).map_err(AgentCommandError::invalid)?;
    let history_bytes = history
        .iter()
        .map(|message| message.role.len() + message.content.len())
        .sum::<usize>();
    let (config, api_key) = resolved_agent_config(state).await?;
    if api_key.is_empty() || config.llm.model.is_empty() || config.llm.base_url.is_empty() {
        return Err(AgentCommandError::unavailable(
            "configure an AI provider in Vibe CS settings first",
        ));
    }
    let project = state
        .storage
        .get_project(input.project_id)
        .await
        .map_err(|error| AgentCommandError::internal(format!("unable to read Project: {error}")))?
        .ok_or_else(|| AgentCommandError::invalid("Project does not exist"))?;
    let bundle = load_project_evidence(state, &project).await?;
    let mut workspace = serde_json::to_value(&input.workspace_context)
        .map_err(|error| AgentCommandError::internal(error.to_string()))?;
    if let Some(object) = workspace.as_object_mut() {
        object.insert(
            "resources".to_owned(),
            json!({
                "demoIds": bundle.demo_ids,
                "projectId": project.id,
                "projectRevision": project.revision,
            }),
        );
    }
    let tool_host = Arc::new(DesktopAgentToolHost {
        cinematic: bundle.cinematic,
        evidence: bundle.evidence,
        workspace: workspace.clone(),
        bridge: state.clone(),
        project_id: project.id,
        session_id,
        turn_id: input.request_id,
    }) as Arc<dyn AgentToolHost>;
    let provider = config.llm.provider.clone();
    let model = config.llm.model.clone();
    let context = turn_context(&workspace, &project);
    let context_bytes = serde_json::to_vec(&json!({
        "workspace": workspace,
        "project": context.project,
    }))
    .map_err(|error| AgentCommandError::internal(error.to_string()))?
    .len();
    tracing::info!(
        request_id = %input.request_id,
        project_id = %project.id,
        host_context_bytes = context_bytes,
        model_history_messages = history.len(),
        model_history_bytes = history_bytes,
        "Agent context assembled"
    );
    let lease = acquire_project_lease(state, &project, session_id, input.request_id).await?;
    let lease_heartbeat = spawn_lease_heartbeat(
        state.storage.clone(),
        project.id,
        lease.id,
        Arc::clone(&on_event.cancellation),
    );
    *on_event.heartbeat.lock().expect("Agent heartbeat lock") = Some(lease_heartbeat);
    let request = EmbeddedAgentRequest {
        request_id: input.request_id.to_string(),
        message: message.to_owned(),
        history,
        config: EmbeddedAgentConfig {
            provider: config.llm.provider,
            model: config.llm.model,
            base_url: config.llm.base_url,
            api_key,
            provider_protocol: match config.llm.parameter_style {
                LlmParameterStyle::OpenAi => EmbeddedAgentProviderProtocol::OpenAi,
                LlmParameterStyle::Anthropic => EmbeddedAgentProviderProtocol::Anthropic,
            },
            custom_instructions: config.llm.prompt,
            provider_parameters: config.llm.parameters,
        },
        context,
        tool_host,
    };
    let response = vibe_cs_agent::run_agent(request, cancellation, |event| match event {
        EmbeddedAgentStreamEvent::TextDelta(delta) => {
            on_event.send(AgentEvent::TextDelta { delta });
        }
        EmbeddedAgentStreamEvent::ToolCallStarted { id, name, input } => {
            on_event.send(AgentEvent::ToolCallStarted {
                tool_call: AgentToolCallStarted { id, name, input },
            });
        }
        EmbeddedAgentStreamEvent::ToolCallFinished(tool_call) => {
            on_event.send(AgentEvent::ToolCallFinished {
                tool_call: domain_tool_call(tool_call),
            });
        }
    })
    .await
    .map_err(|error| match error {
        vibe_cs_agent::AgentError::Invalid(message) => AgentCommandError::invalid(message),
        vibe_cs_agent::AgentError::Cancelled => AgentCommandError::unavailable(error.to_string()),
        vibe_cs_agent::AgentError::Provider(message) => AgentCommandError::unavailable(message),
        vibe_cs_agent::AgentError::Stalled { timeout_seconds } => AgentCommandError::unavailable(
            format!("Agent 在 {timeout_seconds} 秒内没有产生新进展。"),
        ),
    });
    let usage = response?.usage;
    Ok(AgentTurnMetadata {
        provider,
        model,
        input_tokens: usage.map(|item| item.input_tokens),
        output_tokens: usage.map(|item| item.output_tokens),
        total_tokens: usage.map(|item| item.total_tokens),
        cached_input_tokens: usage.map(|item| item.cached_input_tokens),
        reasoning_tokens: usage.map(|item| item.reasoning_tokens),
        // No provider pricing table is configured. Unknown is honest; zero
        // would claim the call was free.
        estimated_cost_usd: None,
    })
}

async fn acquire_project_lease(
    state: &AgentBridge,
    project: &vibe_cs_domain::Project,
    session_id: Uuid,
    turn_id: Uuid,
) -> Result<ProjectEditLease, AgentCommandError> {
    let lease = ProjectEditLease {
        id: Uuid::new_v4(),
        project_id: project.id,
        session_id,
        turn_id,
        base_revision: project.revision,
        acquired_at: Utc::now(),
        heartbeat_at: Utc::now(),
    };
    match state
        .storage
        .acquire_project_edit_lease(lease)
        .await
        .map_err(|error| {
            AgentCommandError::internal(format!("unable to acquire Project edit lease: {error}"))
        })? {
        ProjectLeaseAcquire::Acquired(lease) => Ok(lease),
        ProjectLeaseAcquire::Held(lease) => Err(AgentCommandError::unavailable(format!(
            "Project is already being edited by Agent turn {}",
            lease.turn_id
        ))),
    }
}

fn spawn_lease_heartbeat(
    storage: vibe_cs_storage::Storage,
    project_id: Uuid,
    lease_id: Uuid,
    cancellation: Arc<Cancellation>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(10));
        interval.tick().await;
        loop {
            interval.tick().await;
            if !matches!(
                storage
                    .heartbeat_project_edit_lease(project_id, lease_id)
                    .await,
                Ok(true)
            ) {
                cancellation.cancel();
                break;
            }
        }
    })
}
