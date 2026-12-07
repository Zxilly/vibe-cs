use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpListener,
    sync::oneshot,
};
use url::Url;

use super::{
    protocol::CommentaryPayload,
    validation::{
        append_bounded, validate_agent_stream, validate_commentary, validate_evidence_ids,
    },
    *,
};

async fn provider_mock(response: String) -> (Url, oneshot::Receiver<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("listener");
    let address = listener.local_addr().expect("address");
    let (sender, receiver) = oneshot::channel();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept");
        let mut request = Vec::new();
        let mut buffer = [0_u8; 4096];
        let mut expected = None;
        loop {
            let read = socket.read(&mut buffer).await.expect("read request");
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            if expected.is_none()
                && let Some(header_end) = request.windows(4).position(|value| value == b"\r\n\r\n")
            {
                let headers = String::from_utf8_lossy(&request[..header_end]);
                let content_length = headers
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                expected = Some(header_end + 4 + content_length);
            }
            if expected.is_some_and(|length| request.len() >= length) {
                break;
            }
        }
        let _ = sender.send(request);
        socket
            .write_all(response.as_bytes())
            .await
            .expect("response");
    });
    (
        Url::parse(&format!("http://{address}/v1")).expect("URL"),
        receiver,
    )
}

#[test]
fn secrets_are_redacted() {
    let secret = SecretString::new("do-not-print");
    let rendered = format!("{secret:?}");
    assert!(!rendered.contains("do-not-print"));
    assert!(rendered.contains("REDACTED"));
}

#[test]
fn builds_compatible_endpoint_without_discarding_v1() {
    let config = OpenAiConfig {
        provider: "compatible".to_owned(),
        base_url: Url::parse("https://example.test/v1/").unwrap(),
        model: "model".to_owned(),
        api_key: SecretString::new("secret"),
        maximum_commentary_chars: 400,
        provider_parameters: serde_json::json!({}),
    };
    assert_eq!(
        config.endpoint().as_str(),
        "https://example.test/v1/chat/completions"
    );
}

#[test]
fn remote_provider_requires_https_without_query_credentials() {
    let config = |base_url: &str| OpenAiConfig {
        provider: "compatible".to_owned(),
        base_url: Url::parse(base_url).expect("URL"),
        model: "model".to_owned(),
        api_key: SecretString::new("secret"),
        maximum_commentary_chars: 400,
        provider_parameters: serde_json::json!({}),
    };
    assert!(config("http://example.test/v1").validate().is_err());
    assert!(
        config("https://example.test/v1?token=secret")
            .validate()
            .is_err()
    );
    assert!(config("http://127.0.0.1:11434/v1").validate().is_ok());
    assert!(config("https://example.test/v1").validate().is_ok());
}

#[test]
fn structured_review_requires_unique_safe_evidence_ids() {
    assert!(validate_evidence_ids(&["round:12".to_owned()]).is_ok());
    assert!(validate_evidence_ids(&[]).is_err());
    assert!(validate_evidence_ids(&["round:12".to_owned(), "round:12".to_owned()]).is_err());
    assert!(validate_evidence_ids(&["round 12".to_owned()]).is_err());
}

#[test]
fn commentary_payload_rejects_unrequested_fields() {
    let result = serde_json::from_str::<CommentaryPayload>(
        r#"{"commentary":"ok","evidence_ids":["demo:1"],"html":"<b>x</b>"}"#,
    );
    assert!(result.is_err());
}

#[test]
fn response_and_commentary_limits_are_enforced_before_use() {
    let mut bytes = vec![1, 2];
    assert!(append_bounded(&mut bytes, &[3], 3).is_ok());
    assert!(append_bounded(&mut bytes, &[4], 3).is_err());
    assert!(validate_commentary("ok", 2).is_ok());
    assert!(validate_commentary("too long", 2).is_err());
}

#[tokio::test]
async fn kimi_agent_probe_matches_stream_and_tools_protocol_without_unsupported_fields() {
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_health\",\"type\":\"function\",\"function\":{\"name\":\"vibe_cs_health_check\",\"arguments\":\"{\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"}\"}}]}}]}\n\n",
        "data: [DONE]\n\n"
    );
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let (base_url, captured) = provider_mock(response).await;
    let client = OpenAiClient::new(OpenAiConfig {
        provider: "kimi-code".to_owned(),
        base_url,
        model: "k3".to_owned(),
        api_key: SecretString::new("unit-test-secret"),
        maximum_commentary_chars: 400,
        provider_parameters: serde_json::json!({"reasoning_effort": "low"}),
    })
    .expect("client");
    let capabilities = client.agent_capabilities().await.expect("probe");
    assert_eq!(
        capabilities,
        AgentCapabilities {
            protocol: "openai_chat_completions",
            chat: true,
            stream: true,
            tools: true,
        }
    );
    let request = captured.await.expect("captured request");
    let body_start = request
        .windows(4)
        .position(|value| value == b"\r\n\r\n")
        .expect("headers")
        + 4;
    let payload: serde_json::Value =
        serde_json::from_slice(&request[body_start..]).expect("request JSON");
    assert_eq!(payload["model"], "k3");
    assert_eq!(payload["stream"], true);
    assert!(
        payload["tools"]
            .as_array()
            .is_some_and(|tools| tools.len() == 1)
    );
    assert_eq!(payload["tool_choice"], "required");
    assert_eq!(payload["reasoning_effort"], "low");
    assert!(payload.get("temperature").is_none());
    assert!(payload.get("response_format").is_none());
}

#[test]
fn agent_probe_rejects_text_only_streams() {
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"OK\"}}]}\n\n",
        "data: [DONE]\n\n"
    );
    assert!(validate_agent_stream(body.as_bytes()).is_err());
}

#[test]
fn agent_probe_requires_the_function_tool_call_envelope() {
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_health\",\"function\":{\"name\":\"vibe_cs_health_check\",\"arguments\":\"{}\"}}]}}]}\n\n",
        "data: [DONE]\n\n"
    );
    assert!(validate_agent_stream(body.as_bytes()).is_err());
}

#[tokio::test]
async fn provider_probe_rejection_does_not_echo_response_or_secret() {
    let response = "HTTP/1.1 400 Bad Request\r\nContent-Length: 37\r\nConnection: close\r\n\r\nrejected unit-test-secret temperature".to_owned();
    let (base_url, _captured) = provider_mock(response).await;
    let client = OpenAiClient::new(OpenAiConfig {
        provider: "kimi-code".to_owned(),
        base_url,
        model: "k3".to_owned(),
        api_key: SecretString::new("unit-test-secret"),
        maximum_commentary_chars: 400,
        provider_parameters: serde_json::json!({}),
    })
    .expect("client");
    let error = client.agent_capabilities().await.expect_err("rejected");
    let rendered = error.to_string();
    assert!(!rendered.contains("unit-test-secret"));
    assert!(!rendered.contains("temperature"));
}
