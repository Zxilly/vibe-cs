use std::sync::Arc;
use std::time::Duration;

use rig_core::providers::openai;
use rig_reqwest::ReqwestClient;
use serde_json::json;
use tokio::{io::AsyncWriteExt, net::TcpListener};

use super::{TestToolHost, read_anthropic_http_json, read_http_json, stream_chunk, write_sse};
use crate::{
    AgentConfig, AgentContext, AgentError, AgentProviderProtocol, AgentRequest, AgentStreamEvent,
    Cancellation, CapturedToolCallStatus, provider_http_client, run_agent,
    run_agent_with_model_and_inactivity_timeout,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn provider_requests_do_not_follow_redirects() {
    let destination = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind redirect destination");
    let destination_address = destination.local_addr().expect("destination address");
    let provider = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind provider");
    let provider_address = provider.local_addr().expect("provider address");
    let redirect = tokio::spawn(async move {
        let (mut stream, _) = provider.accept().await.expect("provider request");
        let _ = read_http_json(&mut stream).await;
        stream
            .write_all(
                format!(
                    "HTTP/1.1 307 Temporary Redirect\r\nlocation: http://{destination_address}/stolen\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .expect("write redirect");
    });

    let result = run_agent(
        AgentRequest {
            request_id: "redirect-policy".into(),
            message: "hello".into(),
            history: Vec::new(),
            config: AgentConfig {
                provider: "redirect-test".into(),
                model: "redirect-test-model".into(),
                base_url: format!("http://{provider_address}/v1"),
                api_key: "rig-e2e-secret".into(),
                provider_protocol: AgentProviderProtocol::OpenAi,
                custom_instructions: String::new(),
                provider_parameters: json!({}),
            },
            context: AgentContext::default(),
            tool_host: Arc::new(TestToolHost::default()),
        },
        &Cancellation::new(),
        |_| {},
    )
    .await;

    redirect.await.expect("redirect response");
    assert!(matches!(result, Err(AgentError::Provider(_))));
    assert!(
        tokio::time::timeout(Duration::from_millis(100), destination.accept())
            .await
            .is_err(),
        "the provider authorization request must not cross a redirect"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_anthropic_compatible_models_receive_a_max_token_budget() {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind provider");
    let address = listener.local_addr().expect("provider address");
    let provider = tokio::spawn(async move {
        let accepted = tokio::time::timeout(Duration::from_secs(1), listener.accept())
            .await
            .ok()?
            .ok()?;
        let (mut stream, _) = accepted;
        let request = read_anthropic_http_json(&mut stream).await;
        stream
            .write_all(
                b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
            )
            .await
            .expect("write bounded provider response");
        Some(request)
    });

    let result = run_agent(
        AgentRequest {
            request_id: "anthropic-compatible-model".into(),
            message: "hello".into(),
            history: Vec::new(),
            config: AgentConfig {
                provider: "anthropic-compatible".into(),
                model: "k3".into(),
                base_url: format!("http://{address}/v1"),
                api_key: "anthropic-compatible-secret".into(),
                provider_protocol: AgentProviderProtocol::Anthropic,
                custom_instructions: String::new(),
                provider_parameters: json!({}),
            },
            context: AgentContext::default(),
            tool_host: Arc::new(TestToolHost::default()),
        },
        &Cancellation::new(),
        |_| {},
    )
    .await;
    assert!(
        result.is_err(),
        "the bounded mock response is intentionally an error"
    );
    let request = provider
        .await
        .expect("provider task")
        .expect("unknown Anthropic-compatible models must reach the provider");

    assert_eq!(request["model"], "k3");
    assert_eq!(request["max_tokens"], 2_048);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tool_loop_has_no_fixed_total_turn_ceiling() {
    const TOOL_TURNS: usize = 40;
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind provider");
    let address = listener.local_addr().expect("provider address");
    let provider = tokio::spawn(async move {
        let mut requests = Vec::new();
        for index in 0..=TOOL_TURNS {
            let (mut stream, _) = listener.accept().await.expect("provider request");
            requests.push(read_http_json(&mut stream).await);
            let chunks = if index < TOOL_TURNS {
                vec![
                    stream_chunk(
                        &json!({"role":"assistant","tool_calls":[{
                            "index":0,
                            "id":format!("call-context-{index}"),
                            "type":"function",
                            "function":{"name":"read_workspace","arguments":"{}"}
                        }]}),
                        None,
                    ),
                    stream_chunk(&json!({}), Some("tool_calls")),
                ]
            } else {
                vec![
                    stream_chunk(
                        &json!({"role":"assistant","content":"已完成全部结构化检查。"}),
                        None,
                    ),
                    stream_chunk(&json!({}), Some("stop")),
                    json!({
                        "id":"chatcmpl-rig-e2e", "object":"chat.completion.chunk", "created":0,
                        "model":"rig-e2e-model", "choices":[],
                        "usage":{
                            "prompt_tokens":120, "completion_tokens":9, "total_tokens":129,
                            "prompt_tokens_details":{"cached_tokens":35},
                            "completion_tokens_details":{"reasoning_tokens":2}
                        }
                    }),
                ]
            };
            write_sse(&mut stream, &chunks).await;
        }
        requests
    });

    let mut events = Vec::new();
    let response = tokio::time::timeout(
        Duration::from_secs(20),
        run_agent(
            AgentRequest {
                request_id: "unbounded-tool-loop".into(),
                message: "完成所有结构化检查。".into(),
                history: Vec::new(),
                config: AgentConfig {
                    provider: "rig-e2e".into(),
                    model: "rig-e2e-model".into(),
                    base_url: format!("http://{address}/v1"),
                    api_key: "rig-e2e-secret".into(),
                    provider_protocol: AgentProviderProtocol::OpenAi,
                    custom_instructions: String::new(),
                    provider_parameters: json!({}),
                },
                context: AgentContext {
                    workspace: json!({"demoIds":["demo-1"]}),
                    ..AgentContext::default()
                },
                tool_host: Arc::new(TestToolHost::default()),
            },
            &Cancellation::new(),
            |event| events.push(event),
        ),
    )
    .await
    .expect("agent timeout")
    .expect("agent response");
    let requests = provider.await.expect("provider task");

    assert_eq!(requests.len(), TOOL_TURNS + 1);
    assert_eq!(response.tool_calls.len(), TOOL_TURNS);
    assert!(response.tool_calls.iter().enumerate().all(|(index, call)| {
        call.id == format!("unbounded-tool-loop:tool:{}", index + 1)
            && call.status == CapturedToolCallStatus::Completed
    }));
    let started = events
        .iter()
        .filter_map(|event| match event {
            AgentStreamEvent::ToolCallStarted { id, .. } => Some(id),
            _ => None,
        })
        .collect::<Vec<_>>();
    let finished = events
        .iter()
        .filter_map(|event| match event {
            AgentStreamEvent::ToolCallFinished(call) => Some(&call.id),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(started.len(), TOOL_TURNS);
    assert_eq!(finished.len(), TOOL_TURNS);
    assert_eq!(started, finished);
    assert_eq!(response.content, "已完成全部结构化检查。");
    let streamed_text = events
        .iter()
        .filter_map(|event| match event {
            AgentStreamEvent::TextDelta(text) => Some(text.as_str()),
            _ => None,
        })
        .collect::<String>();
    assert_eq!(streamed_text, response.content);
    let usage = response.usage.expect("provider-reported token usage");
    assert_eq!(
        (
            usage.input_tokens,
            usage.output_tokens,
            usage.total_tokens,
            usage.cached_input_tokens,
            usage.reasoning_tokens
        ),
        (120, 9, 129, 35, 2),
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inactivity_watchdog_reports_completed_tool_results() {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind provider");
    let address = listener.local_addr().expect("provider address");
    let provider = tokio::spawn(async move {
        let (mut first, _) = listener.accept().await.expect("first provider request");
        let _ = read_http_json(&mut first).await;
        write_sse(
            &mut first,
            &[
                stream_chunk(
                    &json!({"role":"assistant","tool_calls":[{
                        "index":0,
                        "id":"call-context",
                        "type":"function",
                        "function":{"name":"read_workspace","arguments":"{}"}
                    }]}),
                    None,
                ),
                stream_chunk(&json!({}), Some("tool_calls")),
            ],
        )
        .await;

        let (mut stalled, _) = listener.accept().await.expect("continuation request");
        let _ = read_http_json(&mut stalled).await;
        std::future::pending::<()>().await;
    });
    let client = openai::OpenAIConfig::new("rig-e2e-secret")
        .with_base_url(format!("http://{address}/v1"))
        .connect(ReqwestClient::from(
            provider_http_client().expect("provider client"),
        ));
    let mut events = Vec::new();
    let result = run_agent_with_model_and_inactivity_timeout(
        AgentRequest {
            request_id: "watchdog-tool-result".into(),
            message: "Read the workspace, then finish.".into(),
            history: Vec::new(),
            config: AgentConfig {
                provider: "rig-e2e".into(),
                model: "rig-e2e-model".into(),
                base_url: format!("http://{address}/v1"),
                api_key: "rig-e2e-secret".into(),
                provider_protocol: AgentProviderProtocol::OpenAi,
                custom_instructions: String::new(),
                provider_parameters: json!({}),
            },
            context: AgentContext {
                workspace: json!({"projectId":"project-1"}),
                ..AgentContext::default()
            },
            tool_host: Arc::new(TestToolHost::default()),
        },
        client.chat("rig-e2e-model"),
        &Cancellation::new(),
        Duration::from_millis(100),
        |event| events.push(event),
    )
    .await;
    provider.abort();

    assert!(matches!(result, Err(AgentError::Stalled { .. })));
    let finished = events
        .iter()
        .filter_map(|event| match event {
            AgentStreamEvent::ToolCallFinished(call) => Some(call),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(finished.len(), 1);
    assert_eq!(finished[0].name, "read_workspace");
    assert_eq!(finished[0].status, CapturedToolCallStatus::Completed);
}

#[tokio::test]
async fn cancellation_drains_a_tool_result_already_completed_by_the_host() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let provider = tokio::spawn(async move {
        let (mut connection, _) = listener.accept().await.unwrap();
        let _ = read_http_json(&mut connection).await;
        write_sse(
            &mut connection,
            &[
                stream_chunk(
                    &json!({"role":"assistant","tool_calls":[{"index":0,"id":"cancel-after-read","type":"function","function":{"name":"read_workspace","arguments":"{}"}}]}),
                    None,
                ),
                stream_chunk(&json!({}), Some("tool_calls")),
            ],
        )
        .await;
    });
    let cancellation = Cancellation::new();
    let mut events = Vec::new();
    let result = run_agent(
        AgentRequest {
            request_id: "cancel-after-read".to_owned(),
            message: "Read the current workspace".to_owned(),
            history: Vec::new(),
            config: AgentConfig {
                provider: "test".to_owned(),
                model: "rig-e2e-model".to_owned(),
                base_url: format!("http://{address}/v1"),
                api_key: "rig-e2e-secret".to_owned(),
                provider_protocol: AgentProviderProtocol::OpenAi,
                custom_instructions: String::new(),
                provider_parameters: json!({}),
            },
            context: AgentContext::default(),
            tool_host: Arc::new(TestToolHost {
                cancel_after_read: Some(cancellation.clone()),
            }),
        },
        &cancellation,
        |event| events.push(event),
    )
    .await;
    provider.await.unwrap();
    assert!(result.is_err());
    assert!(cancellation.is_cancelled());
    let finished = events
        .iter()
        .filter_map(|event| match event {
            AgentStreamEvent::ToolCallFinished(call) => Some(call),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(finished.len(), 1);
    assert_eq!(finished[0].status, CapturedToolCallStatus::Completed);
}
