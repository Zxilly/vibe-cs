mod protocol;
#[cfg(test)]
mod tests;
mod validation;

use std::fmt;

use serde::Serialize;
use url::Url;

use self::{
    protocol::{
        AgentProbeFunction, AgentProbeRequest, AgentProbeTool, ChatMessage, ChatRequest,
        ChatResponse, CommentaryPayload, ResponseFormat,
    },
    validation::{
        AGENT_PROBE_TOOL_NAME, read_bounded_response, validate_agent_stream, validate_commentary,
        validate_evidence_ids,
    },
};
use crate::{IntegrationError, IntegrationResult};

#[derive(Clone, Default, PartialEq, Eq)]
pub struct SecretString(String);

impl SecretString {
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(if self.is_empty() {
            "SecretString(unset)"
        } else {
            "SecretString([REDACTED])"
        })
    }
}

#[derive(Clone)]
pub struct OpenAiConfig {
    pub provider: String,
    pub base_url: Url,
    pub model: String,
    pub api_key: SecretString,
    pub maximum_commentary_chars: usize,
    pub provider_parameters: serde_json::Value,
}

impl fmt::Debug for OpenAiConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OpenAiConfig")
            .field("provider", &self.provider)
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("api_key", &self.api_key)
            .field("maximum_commentary_chars", &self.maximum_commentary_chars)
            .field(
                "provider_parameter_keys",
                &self
                    .provider_parameters
                    .as_object()
                    .map(|parameters| parameters.keys().collect::<Vec<_>>()),
            )
            .finish()
    }
}

impl OpenAiConfig {
    /// Validates provider, endpoint, model, and response limits.
    ///
    /// # Errors
    ///
    /// Returns an error for missing or unsafe configuration.
    pub fn validate(&self) -> IntegrationResult<()> {
        if self.provider.trim().is_empty() {
            return Err(IntegrationError::NotConfigured {
                integration: "LLM",
                message: "provider is empty".to_owned(),
            });
        }
        if !matches!(self.base_url.scheme(), "http" | "https") || self.base_url.host_str().is_none()
        {
            return Err(IntegrationError::InvalidConfiguration(
                "LLM base URL must be an absolute HTTP(S) URL".to_owned(),
            ));
        }
        if !self.base_url.username().is_empty() || self.base_url.password().is_some() {
            return Err(IntegrationError::InvalidConfiguration(
                "credentials must not be embedded in the LLM URL".to_owned(),
            ));
        }
        if self.base_url.query().is_some() || self.base_url.fragment().is_some() {
            return Err(IntegrationError::InvalidConfiguration(
                "LLM base URL must not contain a query or fragment".to_owned(),
            ));
        }
        let host = self.base_url.host_str().unwrap_or_default();
        let loopback = host.eq_ignore_ascii_case("localhost")
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|address| address.is_loopback());
        if self.base_url.scheme() != "https" && !loopback {
            return Err(IntegrationError::InvalidConfiguration(
                "remote LLM endpoints must use HTTPS; HTTP is restricted to loopback".to_owned(),
            ));
        }
        if self.model.trim().is_empty() {
            return Err(IntegrationError::NotConfigured {
                integration: "LLM",
                message: "model is empty".to_owned(),
            });
        }
        if self.maximum_commentary_chars == 0 || self.maximum_commentary_chars > 16_000 {
            return Err(IntegrationError::InvalidConfiguration(
                "commentary character limit must be between 1 and 16000".to_owned(),
            ));
        }
        vibe_cs_domain::validate_llm_provider_parameters(&self.provider_parameters)
            .map_err(IntegrationError::InvalidConfiguration)?;
        Ok(())
    }

    fn endpoint(&self) -> Url {
        let mut base = self.base_url.clone();
        base.set_query(None);
        base.set_fragment(None);
        let path = base.path().trim_end_matches('/');
        base.set_path(&format!("{path}/chat/completions"));
        base
    }

    fn uses_kimi_agent_protocol(&self) -> bool {
        self.provider.to_ascii_lowercase().contains("kimi")
            || self
                .base_url
                .host_str()
                .is_some_and(|host| host.eq_ignore_ascii_case("api.kimi.com"))
            || self.model.to_ascii_lowercase().starts_with("k3")
    }
}

#[derive(Debug, Clone)]
pub struct OpenAiClient {
    http: reqwest::Client,
    config: OpenAiConfig,
}

impl OpenAiClient {
    /// Creates a bounded OpenAI-compatible HTTP client.
    ///
    /// # Errors
    ///
    /// Returns an error when configuration validation or HTTP client setup fails.
    pub fn new(config: OpenAiConfig) -> IntegrationResult<Self> {
        config.validate()?;
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(45))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self { http, config })
    }

    /// Requests a short JSON commentary and returns its validated text field.
    ///
    /// # Errors
    ///
    /// Returns an error for missing credentials, oversized input/response,
    /// transport/status failures, or non-conforming JSON.
    pub async fn commentary(&self, system: &str, context: &str) -> IntegrationResult<String> {
        let payload = self.request_commentary(system, context).await?;
        validate_commentary(&payload.commentary, self.config.maximum_commentary_chars)?;
        Ok(payload.commentary.trim().to_owned())
    }

    /// Requests evidence-linked commentary for a server-constructed review.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid JSON shape, missing evidence identifiers,
    /// oversized fields, or any transport/configuration failure.
    pub async fn structured_review(
        &self,
        system: &str,
        context: &str,
    ) -> IntegrationResult<StructuredCommentary> {
        let payload = self.request_commentary(system, context).await?;
        validate_commentary(&payload.commentary, self.config.maximum_commentary_chars)?;
        validate_evidence_ids(&payload.evidence_ids)?;
        Ok(StructuredCommentary {
            commentary: payload.commentary.trim().to_owned(),
            evidence_ids: payload.evidence_ids,
        })
    }

    /// Exercises the same streamed Chat Completions + tools surface used by
    /// the in-process Rig agent. The probe deliberately avoids structured
    /// response settings and sampling parameters rejected by Kimi K3.
    ///
    /// # Errors
    ///
    /// Returns an integration error when credentials or endpoint settings are
    /// invalid, the provider rejects the request, or its bounded SSE response
    /// does not implement the expected Chat Completions stream.
    pub async fn agent_capabilities(&self) -> IntegrationResult<AgentCapabilities> {
        if self.config.api_key.is_empty() {
            return Err(IntegrationError::NotConfigured {
                integration: "LLM",
                message: "API key is empty".to_owned(),
            });
        }
        let request = AgentProbeRequest {
            model: &self.config.model,
            messages: [ChatMessage {
                role: "user",
                content: "Call the vibe_cs_health_check tool exactly once with an empty object.",
            }],
            stream: true,
            // K3 may emit bounded reasoning before the required tool call.
            max_tokens: 128,
            tools: [AgentProbeTool {
                kind: "function",
                function: AgentProbeFunction {
                    name: AGENT_PROBE_TOOL_NAME,
                    description: "A no-op capability declaration for connection testing.",
                    parameters: serde_json::json!({
                        "type": "object",
                        "properties": {},
                        "additionalProperties": false,
                    }),
                },
            }],
            tool_choice: "required",
        };
        let request = self.with_provider_parameters(request)?;
        let response = self
            .http
            .post(self.config.endpoint())
            .bearer_auth(self.config.api_key.expose())
            .json(&request)
            .send()
            .await?;
        let status = response.status();
        let bytes = read_bounded_response(response, 1024 * 1024).await?;
        if !status.is_success() {
            return Err(IntegrationError::HttpStatus {
                status: status.as_u16(),
                message: "provider rejected the agent compatibility probe".to_owned(),
            });
        }
        validate_agent_stream(&bytes)?;
        Ok(AgentCapabilities {
            protocol: "openai_chat_completions",
            chat: true,
            stream: true,
            tools: true,
        })
    }

    async fn request_commentary(
        &self,
        system: &str,
        context: &str,
    ) -> IntegrationResult<CommentaryPayload> {
        if self.config.api_key.is_empty() {
            return Err(IntegrationError::NotConfigured {
                integration: "LLM",
                message: "API key is empty".to_owned(),
            });
        }
        if system.len() > 32 * 1024 {
            return Err(IntegrationError::InvalidInput(
                "LLM system prompt is too large".to_owned(),
            ));
        }
        if context.len() > 256 * 1024 {
            return Err(IntegrationError::InvalidInput(
                "LLM context is too large".to_owned(),
            ));
        }
        let kimi_agent_protocol = self.config.uses_kimi_agent_protocol();
        let request = ChatRequest {
            model: &self.config.model,
            messages: [
                ChatMessage {
                    role: "system",
                    content: system,
                },
                ChatMessage {
                    role: "user",
                    content: context,
                },
            ],
            temperature: (!kimi_agent_protocol).then_some(0.2),
            response_format: (!kimi_agent_protocol).then_some(ResponseFormat {
                kind: "json_object",
            }),
        };
        let request = self.with_provider_parameters(request)?;
        let response = self
            .http
            .post(self.config.endpoint())
            .bearer_auth(self.config.api_key.expose())
            .json(&request)
            .send()
            .await?;
        let status = response.status();
        let bytes = read_bounded_response(response, 1024 * 1024).await?;
        if !status.is_success() {
            return Err(IntegrationError::HttpStatus {
                status: status.as_u16(),
                message: String::from_utf8_lossy(&bytes).chars().take(500).collect(),
            });
        }
        let response: ChatResponse = serde_json::from_slice(&bytes)?;
        let response_content = response
            .choices
            .first()
            .ok_or_else(|| IntegrationError::Protocol("LLM response has no choices".to_owned()))?
            .message
            .content
            .trim();
        serde_json::from_str(response_content).map_err(|error| {
            IntegrationError::Protocol(format!(
                "LLM did not return the requested JSON commentary: {error}"
            ))
        })
    }

    fn with_provider_parameters<T: Serialize>(
        &self,
        request: T,
    ) -> IntegrationResult<serde_json::Value> {
        let mut request = serde_json::to_value(request)?;
        let request = request.as_object_mut().ok_or_else(|| {
            IntegrationError::Protocol("LLM request did not serialize to an object".to_owned())
        })?;
        if let Some(parameters) = self.config.provider_parameters.as_object() {
            for (key, value) in parameters {
                request.insert(key.clone(), value.clone());
            }
        }
        Ok(serde_json::Value::Object(std::mem::take(request)))
    }
}

/// Validated structured response returned by an OpenAI-compatible endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuredCommentary {
    pub commentary: String,
    pub evidence_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentCapabilities {
    pub protocol: &'static str,
    pub chat: bool,
    pub stream: bool,
    pub tools: bool,
}
