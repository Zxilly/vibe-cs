mod streaming;

use std::sync::Arc;

use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

use crate::request::{
    current_turn_prompt, safe_error, system_prompt, validate_base_url, validate_request,
};
use crate::{
    AgentConfig, AgentContext, AgentProviderProtocol, AgentRequest, AgentToolHost, Cancellation,
};

#[derive(Debug, Default)]
pub(super) struct TestToolHost {
    pub(super) cancel_after_read: Option<Cancellation>,
}

#[async_trait::async_trait]
impl AgentToolHost for TestToolHost {
    async fn read_workspace(&self, _input: &Value) -> Result<Value, String> {
        if let Some(cancellation) = &self.cancel_after_read {
            cancellation.cancel();
        }
        Ok(json!({"workspace":{},"project":{"revision":1}}))
    }

    async fn read_demo_evidence(&self, _input: &Value) -> Result<Value, String> {
        Ok(json!({"players":[],"rounds":[],"highlights":[]}))
    }

    async fn read_cinematic_context(&self, _highlight_ids: &[String]) -> Result<Value, String> {
        Ok(json!({"scenes":[]}))
    }

    async fn read_project_delivery(&self, _input: &Value) -> Result<Value, String> {
        Ok(json!({"deliveryGate":{"ready":false},"latestExport":null}))
    }

    async fn apply_project_patch(&self, _input: Value) -> Result<Value, String> {
        Err("not used by this test host".to_owned())
    }

    async fn replace_story_timeline(&self, _input: Value) -> Result<Value, String> {
        Err("not used by this test host".to_owned())
    }
}

#[test]
fn remote_http_is_rejected_but_loopback_is_allowed() {
    assert!(validate_base_url("http://localhost:11434/v1").is_ok());
    assert!(validate_base_url("http://127.0.0.1:8000/v1").is_ok());
    assert!(validate_base_url("http://[::1]:8000/v1").is_ok());
    assert!(validate_base_url("http://example.com/v1").is_err());
    assert!(validate_base_url("https://example.com/v1?token=x").is_err());
}

#[test]
fn current_turn_checkpoint_overrides_stale_project_facts() {
    let context = AgentContext {
        workspace: json!({
            "projectId":"project-1", "selectedClipId":"b", "selectedClipIds":["a","b"],
            "targetTrackId":"story", "targetTrackIds":["story"],
            "playheadSeconds":12.5, "rangeInSeconds":10.0, "rangeOutSeconds":20.0
        }),
        project: json!({
            "id":"project-1",
            "name":"NiKo montage",
            "revision":11,
            "material":{"planned":0,"takes":2,"assets":0,"sequences":1},
            "timeline":{
                "durationSeconds":183.4,
                "storyTrackId":"story",
                "markers":[],"markersTruncated":false,
                "tracks":[{
                    "id":"story",
                    "name":"Story",
                    "kind":"video",
                    "muted":false,
                    "locked":false,
                    "hidden":false,
                    "clips":[
                        {"id":"a","name":"A","material":"take","start":0,"duration":14},
                        {"id":"b","name":"B","material":"take","start":14,"duration":15.8}
                    ]
                }]
            }
        }),
    };

    let prompt = current_turn_prompt("How many clips are recorded?", &context);

    assert!(prompt.contains("authoritative over every older project fact"));
    assert!(prompt.contains("Marker-only edits use the checkpoint marker list"));
    assert!(prompt.contains("When an exact clipId is known"));
    assert!(prompt.contains("\"selectedClipIds\":[\"a\",\"b\"]"));
    assert!(prompt.contains("\"playheadSeconds\":12.5"));
    assert!(prompt.contains("\"rangeInSeconds\":10.0"));
    assert!(prompt.contains("\"revision\":11"));
    assert_eq!(prompt.matches("\"material\":\"take\"").count(), 2);
    assert!(prompt.contains("\"takes\":2"));
    assert!(prompt.contains("\"sequences\":1"));
    assert!(!prompt.contains("source_out"));
    assert!(prompt.ends_with("User request:\nHow many clips are recorded?"));
}

#[test]
fn hlae_marker_edits_do_not_require_story_context() {
    let prompt = system_prompt("");

    assert!(prompt.contains("Marker-only edits use the Current Turn Checkpoint"));
    assert!(prompt.contains("Never read a track for marker-only edits"));
    assert!(prompt.contains("with the narrowest known clipIds"));
    assert!(prompt.contains("only when the requested scope is the whole Story"));
    assert!(prompt.contains("Apply reversible Project edits directly"));
    assert!(!prompt.contains("Auto mode"));
}

#[test]
fn provider_configuration_limits_match_the_desktop_contract() {
    let request =
        |provider: String, model: String, api_key: String, base_url: String| AgentRequest {
            request_id: "request-1".into(),
            message: "hello".into(),
            history: Vec::new(),
            config: AgentConfig {
                provider,
                model,
                base_url,
                api_key,
                provider_protocol: AgentProviderProtocol::OpenAi,
                custom_instructions: String::new(),
                provider_parameters: json!({}),
            },
            context: AgentContext::default(),
            tool_host: Arc::new(TestToolHost::default()),
        };
    assert!(
        validate_request(&request(
            "p".repeat(128),
            "m".repeat(256),
            "k".repeat(16_384),
            "https://example.com/v1".into(),
        ))
        .is_ok()
    );
    assert!(
        validate_request(&request(
            "p".repeat(129),
            "model".into(),
            "key".into(),
            "https://example.com/v1".into(),
        ))
        .is_err()
    );
    assert!(
        validate_request(&request(
            "provider".into(),
            "model".into(),
            "key".into(),
            format!("https://example.com/{}", "x".repeat(2_048)),
        ))
        .is_err()
    );
    let mut structural_override = request(
        "provider".into(),
        "model".into(),
        "key".into(),
        "https://example.com/v1".into(),
    );
    structural_override.config.provider_parameters = json!({"tools": []});
    assert!(validate_request(&structural_override).is_err());
}

#[test]
fn upstream_errors_redact_the_request_secret() {
    let safe = safe_error(
        "provider rejected Bearer super-secret\nretry",
        "super-secret",
    );
    assert!(!safe.contains("super-secret"));
    assert!(!safe.contains('\n'));
}

pub(super) fn stream_chunk(delta: &Value, finish_reason: Option<&str>) -> Value {
    json!({"id":"chatcmpl-rig-e2e","object":"chat.completion.chunk","created":0,
        "model":"rig-e2e-model","choices":[{"index":0,"delta":delta,"finish_reason":finish_reason}]})
}

pub(super) async fn read_http_json(stream: &mut TcpStream) -> Value {
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 8 * 1024];
    let header_end = loop {
        let count = stream.read(&mut buffer).await.expect("read request");
        assert!(count > 0 && bytes.len() + count <= 2 * 1024 * 1024);
        bytes.extend_from_slice(&buffer[..count]);
        if let Some(index) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break index + 4;
        }
    };
    let headers = String::from_utf8_lossy(&bytes[..header_end]);
    assert!(headers.starts_with("POST /v1/chat/completions HTTP/1.1\r\n"));
    assert!(
        headers
            .to_ascii_lowercase()
            .contains("authorization: bearer rig-e2e-secret")
    );
    let length = headers
        .lines()
        .find_map(|line| {
            line.split_once(':')
                .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        })
        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
        .expect("content length");
    while bytes.len() - header_end < length {
        let count = stream.read(&mut buffer).await.expect("read body");
        assert!(count > 0 && bytes.len() + count <= 2 * 1024 * 1024);
        bytes.extend_from_slice(&buffer[..count]);
    }
    serde_json::from_slice(&bytes[header_end..header_end + length]).expect("request JSON")
}

pub(super) async fn read_anthropic_http_json(stream: &mut TcpStream) -> Value {
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 8 * 1024];
    let header_end = loop {
        let count = stream.read(&mut buffer).await.expect("read request");
        assert!(count > 0 && bytes.len() + count <= 2 * 1024 * 1024);
        bytes.extend_from_slice(&buffer[..count]);
        if let Some(index) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break index + 4;
        }
    };
    let headers = String::from_utf8_lossy(&bytes[..header_end]);
    assert!(headers.starts_with("POST /v1/messages HTTP/1.1\r\n"));
    assert!(
        headers
            .to_ascii_lowercase()
            .contains("x-api-key: anthropic-compatible-secret")
    );
    let length = headers
        .lines()
        .find_map(|line| {
            line.split_once(':')
                .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        })
        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
        .expect("content length");
    while bytes.len() - header_end < length {
        let count = stream.read(&mut buffer).await.expect("read body");
        assert!(count > 0 && bytes.len() + count <= 2 * 1024 * 1024);
        bytes.extend_from_slice(&buffer[..count]);
    }
    serde_json::from_slice(&bytes[header_end..header_end + length]).expect("request JSON")
}

pub(super) async fn write_sse(stream: &mut TcpStream, chunks: &[Value]) {
    use std::fmt::Write as _;
    let mut body = chunks.iter().fold(String::new(), |mut body, chunk| {
        write!(body, "data: {chunk}\n\n").expect("write SSE body");
        body
    });
    body.push_str("data: [DONE]\n\n");
    let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream; charset=utf-8\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(response.as_bytes())
        .await
        .expect("write SSE");
    stream.shutdown().await.expect("close SSE");
}
