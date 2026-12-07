use serde_json::{Value, json};
use url::Url;
use vibe_cs_domain::{AppConfig, DomainError};
use vibe_cs_integrations::{OpenAiClient, OpenAiConfig, SecretString};

use super::{
    RuntimeIntegrationPort, integration_error, is_secret_placeholder,
    responses::{LlmCapabilities, LlmProtocol, LlmTestResult, typed_response},
};

impl RuntimeIntegrationPort {
    fn llm_client(config: &AppConfig) -> Result<OpenAiClient, DomainError> {
        let base_url = Url::parse(config.llm.base_url.trim())
            .map_err(|error| DomainError::InvalidInput(format!("invalid LLM base URL: {error}")))?;
        OpenAiClient::new(OpenAiConfig {
            provider: config.llm.provider.clone(),
            base_url,
            model: config.llm.model.clone(),
            api_key: SecretString::new(config.llm.api_key.clone()),
            maximum_commentary_chars: 4_000,
            provider_parameters: config.llm.parameters.clone(),
        })
        .map_err(integration_error)
    }

    pub(super) fn llm_status(config: &AppConfig) -> Value {
        let public_base_url = Url::parse(config.llm.base_url.trim())
            .ok()
            .and_then(|mut url| {
                url.set_username("").ok()?;
                url.set_password(None).ok()?;
                url.set_query(None);
                url.set_fragment(None);
                Some(url.to_string())
            })
            .unwrap_or_default();
        json!({
            "configured": !config.llm.provider.trim().is_empty()
                && !config.llm.model.trim().is_empty()
                && !config.llm.base_url.trim().is_empty()
                && !config.llm.api_key.is_empty(),
            "provider": config.llm.provider,
            "model": config.llm.model,
            "base_url": public_base_url,
            "has_api_key": !config.llm.api_key.is_empty(),
        })
    }

    pub(super) fn llm_test_config(
        mut config: AppConfig,
        request: &Value,
    ) -> Result<AppConfig, DomainError> {
        let mut requested = serde_json::from_value::<vibe_cs_domain::LlmConfig>(request.clone())
            .map_err(|error| {
                DomainError::InvalidInput(format!("invalid LLM test configuration: {error}"))
            })?;
        if is_secret_placeholder(&requested.api_key) {
            requested.api_key = config.llm.api_key;
        }
        config.llm = requested;
        Ok(config)
    }

    pub(super) async fn llm_commentary(
        &self,
        config: &AppConfig,
        request: &Value,
        test: bool,
    ) -> Result<Value, DomainError> {
        let client = Self::llm_client(config)?;
        let (system, context) = if test {
            (
                "Return a JSON object with a concise commentary field.",
                "Connectivity test. Reply with a short confirmation.",
            )
        } else {
            let system = request
                .get("system")
                .and_then(Value::as_str)
                .unwrap_or(config.llm.prompt.as_str());
            let context = request
                .get("context")
                .and_then(Value::as_str)
                .ok_or_else(|| DomainError::InvalidInput("context is required".to_owned()))?;
            if system.len() > 32 * 1024 {
                return Err(DomainError::InvalidInput(
                    "LLM system prompt is too large".to_owned(),
                ));
            }
            (system, context)
        };
        let commentary = client
            .commentary(system, context)
            .await
            .map_err(integration_error)?;
        Ok(json!({ "ok": true, "commentary": commentary }))
    }

    pub(super) async fn llm_agent_test(&self, config: &AppConfig) -> Result<Value, DomainError> {
        let capabilities = Self::llm_client(config)?
            .agent_capabilities()
            .await
            .map_err(integration_error)?;
        typed_response(LlmTestResult {
            ok: true,
            provider: config.llm.provider.clone(),
            model: config.llm.model.clone(),
            capabilities: LlmCapabilities {
                protocol: LlmProtocol::OpenaiChatCompletions,
                chat: capabilities.chat,
                stream: capabilities.stream,
                tools: capabilities.tools,
            },
        })
    }
}
