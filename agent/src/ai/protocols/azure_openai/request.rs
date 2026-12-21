//! How Azure OpenAI is reached, and how its bodies differ from OpenAI's own. Pure.
//!
//! The bodies are OpenAI's: a request is built by the OpenAI cores with the quirks below, and a
//! reply is decoded by them. What the hosted service does differently is where the request goes —
//! the deployment and the API version — and which header carries the key. The URL is built here, as
//! a value; sending it is the transport's.

use std::collections::BTreeMap;

use crate::ai::protocols::endpoint::Envelope;
use crate::ai::protocols::openai_chat::{
    MaxTokensField, Quirks as ChatQuirks, SendReasoning, StructuredOutput, UsageInStream,
};
use crate::ai::protocols::openai_responses::Quirks as ResponsesQuirks;

use super::PROVIDER;

/// The header that carries the key. A Microsoft Entra token goes as a bearer instead.
pub(crate) const KEY_HEADER: &str = "api-key";

/// Chat Completions on Azure: OpenAI's own quirks, except that a model of another maker hosted there
/// (`DeepSeek`) reports its reasoning as `reasoning_content`.
pub(crate) fn chat_quirks() -> ChatQuirks {
    ChatQuirks {
        provider: PROVIDER.into(),
        max_tokens_field: MaxTokensField::MaxCompletionTokens,
        developer_role: false,
        reasoning_field: Some("reasoning_content".into()),
        send_reasoning: SendReasoning::Never,
        usage_in_stream: UsageInStream::End,
        structured_output: StructuredOutput::JsonSchema,
        finish_reasons: BTreeMap::new(),
        error_codes: BTreeMap::new(),
        think_tags: None,
        think_starts_inside: false,
        envelope: Envelope::default(),
    }
}

/// The Responses API on Azure. Today only its name differs: the namespace of the provider options
/// and the provider in message metadata.
pub(crate) fn responses_quirks() -> ResponsesQuirks {
    ResponsesQuirks {
        provider: PROVIDER.into(),
    }
}

/// The two APIs of the service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Api {
    ChatCompletions,
    Responses,
}

impl Api {
    fn path(self) -> &'static str {
        match self {
            Self::ChatCompletions => "/chat/completions",
            Self::Responses => "/responses",
        }
    }
}

/// Where the service is reached: the resource's URL, and how the deployment is named.
///
/// Two generations of the API are in use. The current one keeps the model's deployment out of the
/// URL: the request goes to `/openai/v1` and the deployment is the `model` of the body. The older
/// one puts the deployment in the path of every request. Both take the API version as a query
/// parameter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Endpoint {
    base_url: String,
    api_version: Option<String>,
    deployment_based: bool,
}

impl Endpoint {
    /// The resource's URL, such as `https://my-resource.openai.azure.com`. The current form of the
    /// API.
    pub(crate) fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            api_version: None,
            deployment_based: false,
        }
    }

    /// The `api-version` of the query.
    pub(crate) fn with_api_version(mut self, version: impl Into<String>) -> Self {
        self.api_version = Some(version.into());
        self
    }

    /// The older form: the deployment is part of the path of every request.
    pub(crate) fn deployment_based(mut self) -> Self {
        self.deployment_based = true;
        self
    }

    /// The URL of `api`. `deployment` names the model's deployment, which the older form needs.
    pub(crate) fn url(&self, api: Api, deployment: &str) -> Option<String> {
        let path = if self.deployment_based {
            if deployment.is_empty() {
                return None;
            }
            format!("/openai/deployments/{deployment}{}", api.path())
        } else {
            format!("/openai/v1{}", api.path())
        };
        let mut url = format!("{}{}", self.base_url, path);
        if let Some(version) = &self.api_version {
            url.push_str("?api-version=");
            url.push_str(version);
        }
        Some(url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RESOURCE: &str = "https://my-resource.openai.azure.com";

    fn url(endpoint: &Endpoint, api: Api, deployment: &str) -> String {
        endpoint
            .url(api, deployment)
            .expect("the URL needs no deployment it was not given")
    }

    #[test]
    fn the_current_form_keeps_the_deployment_out_of_the_url() {
        // The form the AI SDK uses by default and pi reaches through the official SDK: the
        // deployment is the `model` of the body, so it is not part of the URL.
        let endpoint = Endpoint::new(RESOURCE).with_api_version("v1");
        assert_eq!(
            url(&endpoint, Api::ChatCompletions, "gpt-5.1"),
            format!("{RESOURCE}/openai/v1/chat/completions?api-version=v1")
        );
        assert_eq!(
            url(&endpoint, Api::Responses, "gpt-5.1"),
            format!("{RESOURCE}/openai/v1/responses?api-version=v1")
        );
        // A dated version is asked for the same way.
        let endpoint = Endpoint::new(RESOURCE).with_api_version("2025-04-01-preview");
        assert_eq!(
            url(&endpoint, Api::Responses, "gpt-5.1"),
            format!("{RESOURCE}/openai/v1/responses?api-version=2025-04-01-preview")
        );
    }

    #[test]
    fn the_older_form_names_the_deployment_in_the_path() {
        // The form async-openai, ADK and Rig build.
        let endpoint = Endpoint::new(RESOURCE)
            .with_api_version("2024-10-21")
            .deployment_based();
        assert_eq!(
            url(&endpoint, Api::ChatCompletions, "gpt-4o"),
            format!("{RESOURCE}/openai/deployments/gpt-4o/chat/completions?api-version=2024-10-21")
        );
        // async-openai builds every endpoint this way, Responses included.
        assert_eq!(
            url(&endpoint, Api::Responses, "gpt-4o"),
            format!("{RESOURCE}/openai/deployments/gpt-4o/responses?api-version=2024-10-21")
        );
        // Without a deployment there is no URL to build.
        assert_eq!(endpoint.url(Api::ChatCompletions, ""), None);
    }

    #[test]
    fn an_endpoint_without_an_api_version_gets_no_query() {
        // A complete `/openai/v1` base is used as it is: the AI SDK sends no version with one.
        let endpoint = Endpoint::new(format!("{RESOURCE}/"));
        assert_eq!(
            url(&endpoint, Api::ChatCompletions, "gpt-5.1"),
            format!("{RESOURCE}/openai/v1/chat/completions")
        );
    }

    #[test]
    fn the_key_goes_in_its_own_header() {
        // Every implementation sends the key this way; a bearer is for a Microsoft Entra token.
        assert_eq!(KEY_HEADER, "api-key");
    }

    #[test]
    fn azure_is_the_namespace_of_its_options() {
        assert_eq!(chat_quirks().provider, PROVIDER);
        assert_eq!(responses_quirks().provider, PROVIDER);
        // The rest is OpenAI's own endpoint.
        assert_eq!(
            chat_quirks(),
            ChatQuirks {
                provider: PROVIDER.into(),
                reasoning_field: Some("reasoning_content".into()),
                ..crate::ai::protocols::openai_chat::Quirks::openai()
            }
        );
    }
}
