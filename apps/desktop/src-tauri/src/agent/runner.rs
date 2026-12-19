use std::{
    future::Future,
    panic::{AssertUnwindSafe, catch_unwind},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use serde_json::{Value, json};
use tauri::ipc::Channel;
use tokio::sync::Mutex;
use uuid::Uuid;
use vibe_cs_agent::{
    AgentConfig as EmbeddedAgentConfig, AgentProviderProtocol as EmbeddedAgentProviderProtocol,
    AgentRequest as EmbeddedAgentRequest, AgentStreamEvent as EmbeddedAgentStreamEvent,
    AgentToolHost, Cancellation,
};
use vibe_cs_domain::{AgentTurnMetadata, LlmParameterStyle};

use crate::agent_context::{app_overview_context, app_turn_context, model_history, turn_context};

use super::{
    evidence::{load_demos_evidence, load_project_evidence},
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
    // Single detached task so terminal turn state is persisted even if the IPC caller drops.
    tokio::spawn(async move {
        let stream = Arc::new(AgentTurnStream::new(on_event, Arc::clone(&cancellation)));
        let result = run_turn(&owned_state, input.clone(), &stream).await;
        owned_state
            .cancellations
            .lock()
            .await
            .remove(&input.request_id);
        result
    })
    .await
    .map_err(|error| AgentCommandError::internal(format!("Agent task failed: {error}")))?
}

async fn run_turn(
    state: &AgentBridge,
    input: AgentChatInput,
    stream: &AgentTurnStream,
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

    let gate_guard = tokio::select! {
        guard = state.turn_gate.lock() => Some(guard),
        () = stream.cancellation.cancelled() => None,
    };

    let result = if let Some(_guard) = gate_guard {
        catch_unwind_future(execute_agent_request(
            state,
            &input,
            stream,
            input.session_id,
            &stream.cancellation,
        ))
        .await
        .unwrap_or_else(|()| {
            Err(AgentCommandError::internal(
                "Agent execution panicked before completing the turn",
            ))
        })
    } else {
        Err(AgentCommandError::unavailable(
            "agent request was cancelled",
        ))
    };

    stream.flush();
    let update = stream.build_terminal_update(result);
    let terminal = state
        .storage
        .finish_agent_turn(input.session_id, input.request_id, turn.id(), update)
        .await
        .map_err(|error| {
            AgentCommandError::internal(format!("unable to save terminal Agent turn: {error}"))
        })?
        .ok_or_else(|| {
            AgentCommandError::internal("Agent session disappeared before its turn finished")
        })?;
    stream.send(AgentEvent::Complete {
        turn: terminal.clone(),
    });
    Ok(AgentChatResult {
        session_id: input.session_id,
        turn: terminal,
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "single cohesive host turn setup supporting both Project-bound and App-wide turns"
)]
async fn execute_agent_request(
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
    let (config, api_key) = resolved_agent_config(state).await?;
    if api_key.is_empty() || config.llm.model.is_empty() || config.llm.base_url.is_empty() {
        return Err(AgentCommandError::unavailable(
            "configure an AI provider in Vibe CS settings first",
        ));
    }
    let mut workspace = serde_json::to_value(&input.workspace_context)
        .map_err(|error| AgentCommandError::internal(error.to_string()))?;

    let (context, cinematic, evidence) = if let Some(project_id) = input.project_id {
        let project = state
            .storage
            .get_project(project_id)
            .await
            .map_err(|error| {
                AgentCommandError::internal(format!("unable to read Project: {error}"))
            })?
            .ok_or_else(|| AgentCommandError::invalid("Project does not exist"))?;
        let bundle = load_project_evidence(state, &project).await?;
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
        let ctx = turn_context(&workspace, &project);
        (ctx, bundle.cinematic, bundle.evidence)
    } else {
        let overview = app_overview_context(&state.storage)
            .await
            .map_err(AgentCommandError::internal)?;
        let (cinematic, evidence) =
            if let Some(active_demo_id) = input.workspace_context.active_demo_id {
                match load_demos_evidence(state, &[active_demo_id]).await {
                    Ok(bundle) => (bundle.cinematic, bundle.evidence),
                    Err(_) => (Vec::new(), Value::Null),
                }
            } else {
                (Vec::new(), Value::Null)
            };
        let ctx = app_turn_context(&workspace, overview);
        (ctx, cinematic, evidence)
    };

    let tool_host = Arc::new(DesktopAgentToolHost {
        cinematic,
        evidence,
        workspace,
        bridge: state.clone(),
        active_project_id: Mutex::new(input.project_id),
        session_id,
        turn_id: input.request_id,
    }) as Arc<dyn AgentToolHost>;

    let provider = config.llm.provider.clone();
    let model = config.llm.model.clone();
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
            custom_instructions: config.llm.prompt.trim().to_owned(),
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
    })?;

    let usage = response.usage;
    Ok(AgentTurnMetadata {
        provider,
        model,
        input_tokens: usage.map(|item| item.input_tokens),
        output_tokens: usage.map(|item| item.output_tokens),
        total_tokens: usage.map(|item| item.total_tokens),
        cached_input_tokens: usage.map(|item| item.cached_input_tokens),
        reasoning_tokens: usage.map(|item| item.reasoning_tokens),
        estimated_cost_usd: None,
    })
}

async fn catch_unwind_future<F: Future>(future: F) -> Result<F::Output, ()> {
    let mut pinned = Box::pin(future);
    std::future::poll_fn(move |cx: &mut Context<'_>| {
        match catch_unwind(AssertUnwindSafe(|| Pin::as_mut(&mut pinned).poll(cx))) {
            Ok(Poll::Ready(output)) => Poll::Ready(Ok(output)),
            Ok(Poll::Pending) => Poll::Pending,
            Err(_) => Poll::Ready(Err(())),
        }
    })
    .await
}
