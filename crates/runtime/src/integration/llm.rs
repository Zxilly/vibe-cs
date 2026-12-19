use url::Url;
use vibe_cs_application::{LlmCapabilities, LlmProtocol, LlmTestResult};
use vibe_cs_domain::{AppConfig, DomainError, LlmConfig};
use vibe_cs_integrations::{OpenAiClient, OpenAiConfig, SecretString};

use super::{RuntimeIntegrationPort, integration_error, is_secret_placeholder};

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

    pub(super) fn llm_test_config(mut config: AppConfig, mut requested: LlmConfig) -> AppConfig {
        if is_secret_placeholder(&requested.api_key) {
            requested.api_key = config.llm.api_key;
        }
        config.llm = requested;
        config
    }

    pub(super) async fn llm_agent_test(
        &self,
        config: &AppConfig,
    ) -> Result<LlmTestResult, DomainError> {
        let capabilities = Self::llm_client(config)?
            .agent_capabilities()
            .await
            .map_err(integration_error)?;
        Ok(LlmTestResult {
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
