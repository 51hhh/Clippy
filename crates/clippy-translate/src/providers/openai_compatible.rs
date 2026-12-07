use super::super::http::post_json;
use super::super::service::{append_endpoint_path, ProviderClient};
use super::super::types::{
    ProviderCredentials, ProviderTranslation, TranslationError, TranslationRequest,
};
use serde_json::json;
use url::{Host, Url};

pub(crate) struct OpenAiCompatibleProvider;

impl ProviderClient for OpenAiCompatibleProvider {
    fn translate(
        &self,
        request: &TranslationRequest,
        credentials: &ProviderCredentials,
    ) -> Result<ProviderTranslation, TranslationError> {
        let is_loopback = is_loopback_http(request.endpoint());
        let api_key = match credentials.key() {
            Some(key) => Some(key),
            None if is_loopback => None,
            None => return Err(TranslationError::MissingApiKey),
        };
        let endpoint = append_endpoint_path(request.endpoint(), "/chat/completions");
        let body = request_body(request);

        let response = post_json(&endpoint, &body, api_key)?;
        parse_response(&response)
    }
}

fn is_loopback_http(endpoint: &str) -> bool {
    let Ok(parsed) = Url::parse(endpoint) else {
        return false;
    };
    if parsed.scheme() != "http" {
        return false;
    }
    match parsed.host() {
        Some(Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

fn request_body(request: &TranslationRequest) -> serde_json::Value {
    let model = request.model().unwrap_or("gpt-4o-mini");
    let source = if request.source_language.eq_ignore_ascii_case("auto") {
        "the automatically detected source language".to_string()
    } else {
        request.source_language.clone()
    };
    let system = format!(
        "You are a professional translator. Translate the user's text from {source} into {}. \
         Preserve formatting, line breaks, and technical terms or code snippets verbatim where appropriate. \
         Output only the translated text with no explanations, prefixes, or commentary.",
        request.target_language
    );
    json!({
        "model": model,
        "temperature": 0,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": request.text}
        ]
    })
}

fn parse_response(response: &serde_json::Value) -> Result<ProviderTranslation, TranslationError> {
    let translated_text = response
        .get("choices")
        .and_then(|choices| choices.as_array())
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(serde_json::Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .ok_or(TranslationError::InvalidResponse)?
        .to_string();

    Ok(ProviderTranslation {
        translated_text,
        detected_source_language: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::MockServer;
    use crate::types::{ProviderOptions, TranslationProvider};

    fn remote_request() -> TranslationRequest {
        TranslationRequest::with_options(
            "Hello".to_string(),
            "auto".to_string(),
            "zh-CN".to_string(),
            TranslationProvider::OpenAiCompatible,
            ProviderOptions {
                endpoint: "https://example.test/v1".to_string(),
                model: Some("custom-model".to_string()),
                ..ProviderOptions::default()
            },
            8,
        )
    }

    #[test]
    fn payload_keeps_user_text_separate_from_translation_instruction() {
        let body = request_body(&remote_request());
        assert_eq!(body["model"], "custom-model");
        assert_eq!(body["temperature"], 0);
        assert_eq!(body["messages"][0]["role"], "system");
        assert!(body["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("automatically detected"));
        assert!(body["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("Preserve formatting"));
        assert_eq!(body["messages"][1]["role"], "user");
        assert_eq!(body["messages"][1]["content"], "Hello");
    }

    #[test]
    fn response_requires_non_empty_first_message_content() {
        let response = json!({
            "choices": [{ "message": { "content": "你好" } }]
        });
        assert_eq!(
            parse_response(&response).unwrap(),
            ProviderTranslation {
                translated_text: "你好".to_string(),
                detected_source_language: None,
            }
        );
        assert_eq!(
            parse_response(&json!({"choices": []})),
            Err(TranslationError::InvalidResponse)
        );
    }

    #[test]
    fn remote_provider_rejects_missing_key_before_network_access() {
        assert_eq!(
            OpenAiCompatibleProvider.translate(&remote_request(), &ProviderCredentials::default()),
            Err(TranslationError::MissingApiKey)
        );
    }

    #[test]
    fn loopback_http_endpoint_allows_empty_api_key_for_local_llm() {
        let server = MockServer::json_once(serde_json::json!({
            "choices": [{ "message": { "content": "你好，世界" } }]
        }));
        let request = TranslationRequest::with_options(
            "Hello world".to_string(),
            "auto".to_string(),
            "zh-CN".to_string(),
            TranslationProvider::OpenAiCompatible,
            ProviderOptions {
                endpoint: format!("{}/v1", server.base_url),
                model: Some("qwen2.5:7b".to_string()),
                ..ProviderOptions::default()
            },
            9,
        );

        let result = OpenAiCompatibleProvider
            .translate(&request, &ProviderCredentials::default())
            .unwrap();
        let captured = server.recv();
        server.finish();

        assert_eq!(captured.target(), "/v1/chat/completions");
        assert_eq!(captured.header("authorization"), None);
        assert_eq!(result.translated_text, "你好，世界");
    }
}
