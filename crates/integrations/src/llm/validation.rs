use std::collections::HashSet;

use futures_util::StreamExt as _;

use crate::{IntegrationError, IntegrationResult};

pub(super) const AGENT_PROBE_TOOL_NAME: &str = "vibe_cs_health_check";
const MAXIMUM_PROBE_TOOL_ARGUMENT_BYTES: usize = 4 * 1024;

pub(super) fn validate_agent_stream(bytes: &[u8]) -> IntegrationResult<()> {
    let body = std::str::from_utf8(bytes)
        .map_err(|_| IntegrationError::Protocol("LLM stream is not UTF-8".to_owned()))?;
    let mut saw_choice = false;
    let mut saw_done = false;
    let mut tool_call_id = String::new();
    let mut tool_name = String::new();
    let mut tool_arguments = String::new();
    let mut saw_function_type = false;
    for line in body.lines() {
        let Some(data) = line.trim().strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data == "[DONE]" {
            saw_done = true;
            continue;
        }
        let value: serde_json::Value = serde_json::from_str(data).map_err(|_| {
            IntegrationError::Protocol("LLM returned an invalid event stream".to_owned())
        })?;
        let choices = value
            .get("choices")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| {
                IntegrationError::Protocol("LLM stream event has no choices".to_owned())
            })?;
        if !choices.is_empty() {
            saw_choice = true;
        }
        for choice in choices {
            let Some(tool_calls) = choice
                .get("delta")
                .and_then(|delta| delta.get("tool_calls"))
                .and_then(serde_json::Value::as_array)
            else {
                continue;
            };
            for tool_call in tool_calls {
                if tool_call.get("index").and_then(serde_json::Value::as_u64) != Some(0) {
                    return Err(IntegrationError::Protocol(
                        "LLM capability probe returned an unexpected tool call".to_owned(),
                    ));
                }
                if let Some(id) = tool_call.get("id").and_then(serde_json::Value::as_str) {
                    if id.is_empty()
                        || id.len() > 256
                        || (!tool_call_id.is_empty() && id != tool_call_id)
                    {
                        return Err(IntegrationError::Protocol(
                            "LLM capability probe returned an invalid tool call id".to_owned(),
                        ));
                    }
                    if tool_call_id.is_empty() {
                        tool_call_id.push_str(id);
                    }
                }
                if let Some(kind) = tool_call.get("type").and_then(serde_json::Value::as_str) {
                    if kind != "function" {
                        return Err(IntegrationError::Protocol(
                            "LLM capability probe returned a non-function tool call".to_owned(),
                        ));
                    }
                    saw_function_type = true;
                }
                if let Some(function) = tool_call.get("function") {
                    if let Some(name) = function.get("name").and_then(serde_json::Value::as_str) {
                        tool_name.push_str(name);
                        if tool_name.len() > AGENT_PROBE_TOOL_NAME.len()
                            || !AGENT_PROBE_TOOL_NAME.starts_with(&tool_name)
                        {
                            return Err(IntegrationError::Protocol(
                                "LLM capability probe called the wrong tool".to_owned(),
                            ));
                        }
                    }
                    if let Some(arguments) = function
                        .get("arguments")
                        .and_then(serde_json::Value::as_str)
                    {
                        let next_length = tool_arguments.len().checked_add(arguments.len()).ok_or(
                            IntegrationError::ResponseLimit(MAXIMUM_PROBE_TOOL_ARGUMENT_BYTES),
                        )?;
                        if next_length > MAXIMUM_PROBE_TOOL_ARGUMENT_BYTES {
                            return Err(IntegrationError::ResponseLimit(
                                MAXIMUM_PROBE_TOOL_ARGUMENT_BYTES,
                            ));
                        }
                        tool_arguments.push_str(arguments);
                    }
                }
            }
        }
    }
    let arguments: serde_json::Value = serde_json::from_str(&tool_arguments).map_err(|_| {
        IntegrationError::Protocol(
            "LLM capability probe returned invalid tool arguments".to_owned(),
        )
    })?;
    if !saw_choice
        || !saw_done
        || !saw_function_type
        || tool_call_id.is_empty()
        || tool_name != AGENT_PROBE_TOOL_NAME
        || arguments
            .as_object()
            .is_none_or(|object| !object.is_empty())
    {
        return Err(IntegrationError::Protocol(
            "LLM did not complete the required streamed tool call".to_owned(),
        ));
    }
    Ok(())
}

pub(super) async fn read_bounded_response(
    response: reqwest::Response,
    maximum_bytes: usize,
) -> IntegrationResult<Vec<u8>> {
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        append_bounded(&mut bytes, &chunk, maximum_bytes)?;
    }
    Ok(bytes)
}

pub(super) fn append_bounded(
    bytes: &mut Vec<u8>,
    chunk: &[u8],
    maximum_bytes: usize,
) -> IntegrationResult<()> {
    let next_len = bytes
        .len()
        .checked_add(chunk.len())
        .ok_or(IntegrationError::ResponseLimit(maximum_bytes))?;
    if next_len > maximum_bytes {
        return Err(IntegrationError::ResponseLimit(maximum_bytes));
    }
    bytes.extend_from_slice(chunk);
    Ok(())
}

pub(super) fn validate_commentary(commentary: &str, maximum_chars: usize) -> IntegrationResult<()> {
    let commentary = commentary.trim();
    if commentary.is_empty() || commentary.chars().count() > maximum_chars {
        return Err(IntegrationError::Protocol(
            "LLM commentary is empty or too long".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn validate_evidence_ids(evidence_ids: &[String]) -> IntegrationResult<()> {
    if evidence_ids.is_empty() || evidence_ids.len() > 32 {
        return Err(IntegrationError::Protocol(
            "LLM review must cite between 1 and 32 evidence identifiers".to_owned(),
        ));
    }
    let mut unique = HashSet::with_capacity(evidence_ids.len());
    for evidence_id in evidence_ids {
        if evidence_id.is_empty()
            || evidence_id.len() > 128
            || !evidence_id.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'_' | b'-' | b'.')
            })
            || !unique.insert(evidence_id)
        {
            return Err(IntegrationError::Protocol(
                "LLM review contains an invalid or duplicate evidence identifier".to_owned(),
            ));
        }
    }
    Ok(())
}
