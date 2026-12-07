mod request;
#[cfg(test)]
mod tests;
mod tools;
mod types;

use std::time::Duration;

use futures_util::StreamExt;
use rig_agent::{AgentBuilder, prelude::MultiTurnStreamItem};
use rig_core::{
    DynModel,
    completion::Message,
    operation::Completion,
    providers::{anthropic, openai},
    streaming::{Item, StreamEvent},
};
use rig_reqwest::ReqwestClient;

use crate::request::{current_turn_prompt, safe_error, system_prompt, validate_request};
pub use tools::{CapturedToolCall, CapturedToolCallStatus, query_demo_evidence};
pub use types::{
    AgentConfig, AgentContext, AgentError, AgentProviderProtocol, AgentRequest, AgentResponse,
    AgentStreamEvent, AgentToolHost, AgentUsage, Cancellation, HistoryMessage,
};

const AGENT_INACTIVITY_TIMEOUT: Duration = Duration::from_secs(90);
const PROVIDER_CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// Run one cancellable Rig tool loop and emit host-facing stream events.
///
/// # Errors
///
/// Returns [`AgentError`] when validation, cancellation, or the streamed provider/tool round trip fails.
pub async fn run_agent<F>(
    request: AgentRequest,
    cancellation: &Cancellation,
    emit: F,
) -> Result<AgentResponse, AgentError>
where
    F: FnMut(AgentStreamEvent),
{
    validate_request(&request)?;
    let provider_secret = request.config.api_key.clone();
    let base_url = request.config.base_url.trim_end_matches('/');
    let model_name = request.config.model.clone();
    let http_client = provider_http_client()?;
    match request.config.provider_protocol {
        AgentProviderProtocol::OpenAi => {
            let client = openai::OpenAIConfig::new(provider_secret)
                .with_base_url(base_url)
                .connect(ReqwestClient::from(http_client));
            run_agent_with_model(request, client.chat(model_name), cancellation, emit).await
        }
        AgentProviderProtocol::Anthropic => {
            let client = anthropic::AnthropicConfig::new(provider_secret)
                .with_base_url(base_url)
                .connect(ReqwestClient::from(http_client));
            let mut model = client.completion(model_name);
            if model.wire.default_max_tokens.is_none() {
                model.wire = model.wire.with_default_max_tokens(2_048);
            }
            run_agent_with_model(request, model, cancellation, emit).await
        }
    }
}

fn provider_http_client() -> Result<reqwest::Client, AgentError> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(PROVIDER_CONNECT_TIMEOUT)
        .build()
        .map_err(|error| {
            AgentError::Invalid(format!("unable to configure provider client: {error}"))
        })
}

async fn run_agent_with_model<M, F>(
    request: AgentRequest,
    model: M,
    cancellation: &Cancellation,
    emit: F,
) -> Result<AgentResponse, AgentError>
where
    M: Into<DynModel<Completion>>,
    F: FnMut(AgentStreamEvent),
{
    run_agent_with_model_and_inactivity_timeout(
        request,
        model,
        cancellation,
        AGENT_INACTIVITY_TIMEOUT,
        emit,
    )
    .await
}

async fn run_agent_with_model_and_inactivity_timeout<M, F>(
    request: AgentRequest,
    model: M,
    cancellation: &Cancellation,
    inactivity_timeout: Duration,
    mut emit: F,
) -> Result<AgentResponse, AgentError>
where
    M: Into<DynModel<Completion>>,
    F: FnMut(AgentStreamEvent),
{
    let prompt = current_turn_prompt(&request.message, &request.context);
    let (state, mut tool_events) = tools::ToolState::new(request.tool_host, &request.request_id);
    let dynamic_tools = tools::create_tools(&state);
    let provider_secret = request.config.api_key.clone();
    let preamble = system_prompt(&request.config.custom_instructions);
    let mut agent = AgentBuilder::new(model)
        .name("Vibe CS Copilot")
        .description("Evidence-grounded CS2 demo coach and end-to-end video collaborator")
        .preamble(&preamble)
        .dynamic_tools(dynamic_tools);
    if request
        .config
        .provider_parameters
        .as_object()
        .is_some_and(|parameters| !parameters.is_empty())
    {
        agent = agent.additional_params(request.config.provider_parameters.clone());
    }
    let agent = agent.build();
    let history = request
        .history
        .into_iter()
        .map(|entry| match entry.role.as_str() {
            "assistant" => Message::assistant(entry.content),
            _ => Message::user(entry.content),
        })
        .collect::<Vec<_>>();
    let mut content = String::new();
    let mut usage = None;
    let mut stream = agent
        .prompt(prompt)
        .history(history)
        // A tool count is not a liveness policy. The Agent may take as many
        // useful turns as the task needs; only a period with no text,
        // provider item, or tool lifecycle event trips the watchdog.
        .max_turns(usize::MAX)
        .stream();
    loop {
        let item = tokio::select! {
            () = cancellation.cancelled() => {
                while let Ok(event) = tool_events.try_recv() { emit_tool_lifecycle(event, &mut emit); }
                return Err(AgentError::Cancelled);
            },
            () = tokio::time::sleep(inactivity_timeout) => {
                while let Ok(event) = tool_events.try_recv() { emit_tool_lifecycle(event, &mut emit); }
                return Err(AgentError::Stalled {
                    timeout_seconds: inactivity_timeout.as_secs(),
                });
            },
            tool_event = tool_events.recv() => {
                if let Some(tool_event) = tool_event {
                    emit_tool_lifecycle(tool_event, &mut emit);
                }
                continue;
            },
            item = stream.next() => item,
        };
        let Some(item) = item else {
            while let Ok(tool_event) = tool_events.try_recv() {
                emit_tool_lifecycle(tool_event, &mut emit);
            }
            break;
        };
        let item = match item {
            Ok(item) => item,
            Err(error) => {
                while let Ok(event) = tool_events.try_recv() {
                    emit_tool_lifecycle(event, &mut emit);
                }
                return Err(AgentError::Provider(safe_error(
                    &error.to_string(),
                    &provider_secret,
                )));
            }
        };
        match item {
            MultiTurnStreamItem::StreamAssistantItem(Item::Event(StreamEvent::Text {
                text,
                ..
            })) => {
                emit(AgentStreamEvent::TextDelta(text));
            }
            MultiTurnStreamItem::FinalResponse(response) => {
                usage = AgentUsage::from_reported(response.usage());
                response.output().trim().clone_into(&mut content);
                break;
            }
            _ => {}
        }
    }
    while let Ok(event) = tool_events.try_recv() {
        emit_tool_lifecycle(event, &mut emit);
    }
    let tool_calls = state.snapshot().await;
    let content = content.trim().to_owned();
    if content.is_empty() {
        return Err(AgentError::Provider(
            "model returned an empty response".into(),
        ));
    }
    Ok(AgentResponse {
        content,
        tool_calls,
        usage,
    })
}

fn emit_tool_lifecycle<F>(event: tools::ToolLifecycleEvent, emit: &mut F)
where
    F: FnMut(AgentStreamEvent),
{
    match event {
        tools::ToolLifecycleEvent::Started { id, name, input } => {
            emit(AgentStreamEvent::ToolCallStarted { id, name, input });
        }
        tools::ToolLifecycleEvent::Finished(tool_call) => {
            emit(AgentStreamEvent::ToolCallFinished(tool_call));
        }
    }
}
