use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use thiserror::Error;

/// 翻译服务类型。字符串值是稳定的 IPC/config 合同，不能随意更改。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationProvider {
    #[serde(rename = "local_offline")]
    LocalOffline,
    #[serde(rename = "openai_compatible")]
    OpenAiCompatible,
}

impl TranslationProvider {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LocalOffline => "local_offline",
            Self::OpenAiCompatible => "openai_compatible",
        }
    }

    /// 全部服务，顺序即设置页与默认优先顺序。
    pub fn all() -> [Self; 2] {
        [Self::LocalOffline, Self::OpenAiCompatible]
    }

    /// 官方 API 基址。OpenAI-compatible 由用户在设置中配置，本地离线模型不走 HTTP。
    pub fn default_endpoint(self) -> &'static str {
        ""
    }

    /// 该服务是否需要第二个凭据字段。当前两个引擎都不使用双字段凭据。
    pub fn requires_api_secret(self) -> bool {
        false
    }

    /// 没有凭据时是否不可用（仅用于 UI 提示；回环地址本地模型允许无密钥直连）。
    pub fn requires_credentials(self) -> bool {
        matches!(self, Self::OpenAiCompatible)
    }
}

impl std::str::FromStr for TranslationProvider {
    type Err = TranslationError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let normalized = value.trim().to_ascii_lowercase();
        if let Some(provider) = Self::all()
            .into_iter()
            .find(|provider| provider.as_str() == normalized)
        {
            return Ok(provider);
        }
        match normalized.as_str() {
            "local-offline" | "offline" => Ok(Self::LocalOffline),
            "openai-compatible" | "openai" => Ok(Self::OpenAiCompatible),
            other => Err(TranslationError::UnsupportedProvider(other.to_string())),
        }
    }
}

/// 单个服务的可配置参数。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProviderOptions {
    pub endpoint: String,
    pub model: Option<String>,
    pub models_dir: Option<PathBuf>,
    pub worker_path: Option<PathBuf>,
}

/// 单个服务的凭据。刻意不实现 Debug/Serialize，避免密钥进日志或跨 IPC。
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ProviderCredentials {
    api_key: Option<String>,
    api_secret: Option<String>,
}

impl ProviderCredentials {
    pub fn new(api_key: Option<String>, api_secret: Option<String>) -> Self {
        Self {
            api_key: Self::clean(api_key),
            api_secret: Self::clean(api_secret),
        }
    }

    fn clean(value: Option<String>) -> Option<String> {
        value.filter(|value| !value.trim().is_empty())
    }

    pub fn key(&self) -> Option<&str> {
        self.api_key.as_deref()
    }

    pub fn secret(&self) -> Option<&str> {
        self.api_secret.as_deref()
    }

    pub fn is_empty(&self) -> bool {
        self.api_key.is_none() && self.api_secret.is_none()
    }

    pub fn complete_for(&self, provider: TranslationProvider) -> bool {
        self.api_key.is_some() && (!provider.requires_api_secret() || self.api_secret.is_some())
    }
}

/// 单次请求的服务参数。凭据刻意不放进此结构，避免被序列化或误记录。
#[derive(Clone, PartialEq, Eq)]
pub struct TranslationRequest {
    pub text: String,
    pub source_language: String,
    pub target_language: String,
    pub provider: TranslationProvider,
    pub options: ProviderOptions,
    pub request_id: u64,
}

impl TranslationRequest {
    pub fn with_options(
        text: String,
        source_language: String,
        target_language: String,
        provider: TranslationProvider,
        options: ProviderOptions,
        request_id: u64,
    ) -> Self {
        Self {
            text,
            source_language,
            target_language,
            provider,
            options,
            request_id,
        }
    }

    pub fn endpoint(&self) -> &str {
        let configured = self.options.endpoint.trim_end_matches('/');
        if configured.is_empty() {
            self.provider.default_endpoint()
        } else {
            configured
        }
    }

    pub fn model(&self) -> Option<&str> {
        self.options
            .model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty())
    }

    /// 源语言为空或 auto 时返回 None，交给服务自行检测。
    pub fn source(&self) -> Option<&str> {
        Self::non_empty(Some(self.source_language.as_str()))
            .filter(|value| !value.eq_ignore_ascii_case("auto"))
    }

    fn non_empty(value: Option<&str>) -> Option<&str> {
        value.map(str::trim).filter(|value| !value.is_empty())
    }
}

/// 返回给前端的翻译结果。request_id 用于丢弃并发请求的陈旧结果。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TranslationResult {
    pub request_id: u64,
    pub provider: TranslationProvider,
    pub translated_text: String,
    pub detected_source_language: Option<String>,
    /// 本次实际使用的目标语言。自动换向后它可能与设置里的目标语言不同。
    pub target_language: String,
}

/// 单个服务的结果。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ServiceTranslation {
    Ok {
        provider: TranslationProvider,
        translated_text: String,
        detected_source_language: Option<String>,
        target_language: String,
    },
    Error {
        provider: TranslationProvider,
        code: String,
    },
}

impl ServiceTranslation {
    pub fn from_result(
        provider: TranslationProvider,
        result: Result<TranslationResult, TranslationError>,
    ) -> Self {
        match result {
            Ok(result) => Self::Ok {
                provider,
                translated_text: result.translated_text,
                detected_source_language: result.detected_source_language,
                target_language: result.target_language,
            },
            Err(error) => Self::Error {
                provider,
                code: error.code().to_string(),
            },
        }
    }
}

/// 一次翻译请求中所有参与服务的结果，顺序与配置里的服务顺序一致。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TranslationBatch {
    pub request_id: u64,
    pub services: Vec<ServiceTranslation>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderTranslation {
    pub translated_text: String,
    pub detected_source_language: Option<String>,
}

/// 从 OpenAI 兼容 `/models` 接口拉取的模型摘要与定位说明。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenAiModelInfo {
    pub id: String,
    pub badge: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum TranslationError {
    #[error("Translation input is empty")]
    EmptyInput,
    #[error("Translation input is too large")]
    InputTooLarge,
    #[error("Sensitive clipboard items cannot be sent to translation services")]
    SensitiveContent,
    #[error("A translation API key is required for this provider")]
    MissingApiKey,
    #[error("The translation service credentials are incomplete")]
    IncompleteCredentials,
    #[error("Secure credential storage is unavailable")]
    KeyringUnavailable,
    #[error("The clipboard item is unavailable")]
    ClipUnavailable,
    #[error("The clipboard image is unavailable")]
    ImageUnavailable,
    #[error("The capture selection is unavailable")]
    CaptureUnavailable,
    #[error("Local OCR could not extract text from the image")]
    OcrFailed,
    #[error("Invalid translation endpoint")]
    InvalidEndpoint,
    #[error("Unsupported translation provider: {0}")]
    UnsupportedProvider(String),
    #[error("No translation service is enabled")]
    NoServiceEnabled,
    #[error("Offline translation model is not installed")]
    ModelNotInstalled,
    #[error("This language pair is not supported by the offline translation model")]
    UnsupportedLanguagePair,
    #[error("Translation request timed out")]
    Timeout,
    #[error("Translation network request failed")]
    Network,
    #[error("Translation service returned HTTP {status}")]
    HttpStatus { status: u16 },
    #[error("The translation service rejected the credentials")]
    InvalidCredentials,
    #[error("The translation service is rate limiting requests")]
    RateLimited,
    #[error("The translation service quota is exhausted")]
    QuotaExceeded,
    #[error("Translation response exceeded the 1 MB limit")]
    ResponseTooLarge,
    #[error("Translation service returned an invalid response")]
    InvalidResponse,
    #[error("The translation service endpoint no longer works")]
    ProviderEndpointBroken,
    #[error("Translation request {request_id} was superseded by request {latest_request_id}")]
    StaleRequest {
        request_id: u64,
        latest_request_id: u64,
    },
    #[error("Translation is temporarily unavailable")]
    Internal,
}

impl TranslationError {
    pub fn retryable(&self) -> bool {
        matches!(self, Self::Network | Self::Timeout)
            || matches!(self, Self::HttpStatus { status } if *status >= 500)
    }

    /// IPC 错误码是前端可依赖的稳定合同；消息不得携带底层 I/O、DB 或密钥信息。
    pub fn ipc_message(&self) -> String {
        let message = match self {
            Self::EmptyInput => "Translation input is empty",
            Self::InputTooLarge => "Translation input is too large",
            Self::SensitiveContent => {
                "Sensitive clipboard items cannot be sent to translation services"
            }
            Self::MissingApiKey => "A translation API key is required for this provider",
            Self::IncompleteCredentials => "The translation service credentials are incomplete",
            Self::KeyringUnavailable => "Secure credential storage is unavailable",
            Self::ClipUnavailable => "The clipboard item is unavailable",
            Self::ImageUnavailable => "The clipboard image is unavailable",
            Self::CaptureUnavailable => "The capture selection is unavailable",
            Self::OcrFailed => "Local OCR could not extract text from the image",
            Self::InvalidEndpoint => "Invalid translation endpoint",
            Self::UnsupportedProvider(_) => "Unsupported translation provider",
            Self::NoServiceEnabled => "No translation service is enabled",
            Self::ModelNotInstalled => "Offline translation model is not installed",
            Self::UnsupportedLanguagePair => {
                "This language pair is not supported by the offline translation model"
            }
            Self::Timeout => "Translation request timed out",
            Self::Network => "Translation network request failed",
            Self::HttpStatus { .. } => "Translation service rejected the request",
            Self::InvalidCredentials => "The translation service rejected the credentials",
            Self::RateLimited => "The translation service is rate limiting requests",
            Self::QuotaExceeded => "The translation service quota is exhausted",
            Self::ResponseTooLarge => "Translation response exceeded the 1 MB limit",
            Self::InvalidResponse => "Translation service returned an invalid response",
            Self::ProviderEndpointBroken => "The translation service endpoint no longer works",
            Self::StaleRequest { .. } => "A newer translation request is active",
            Self::Internal => "Translation is temporarily unavailable",
        };
        format!("translation.{}: {message}", self.code())
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::EmptyInput => "empty_input",
            Self::InputTooLarge => "input_too_large",
            Self::SensitiveContent => "sensitive_content",
            Self::MissingApiKey => "missing_api_key",
            Self::IncompleteCredentials => "incomplete_credentials",
            Self::KeyringUnavailable => "keyring_unavailable",
            Self::ClipUnavailable => "clip_unavailable",
            Self::ImageUnavailable => "image_unavailable",
            Self::CaptureUnavailable => "capture_unavailable",
            Self::OcrFailed => "ocr_failed",
            Self::InvalidEndpoint => "invalid_endpoint",
            Self::UnsupportedProvider(_) => "unsupported_provider",
            Self::NoServiceEnabled => "no_service_enabled",
            Self::ModelNotInstalled => "model_not_installed",
            Self::UnsupportedLanguagePair => "unsupported_language_pair",
            Self::Timeout => "timeout",
            Self::Network => "network",
            Self::HttpStatus { .. } => "http_status",
            Self::InvalidCredentials => "invalid_credentials",
            Self::RateLimited => "rate_limited",
            Self::QuotaExceeded => "quota_exceeded",
            Self::ResponseTooLarge => "response_too_large",
            Self::InvalidResponse => "invalid_response",
            Self::ProviderEndpointBroken => "provider_endpoint_broken",
            Self::StaleRequest { .. } => "stale_request",
            Self::Internal => "internal",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    #[test]
    fn service_translation_serializes_as_a_tagged_union() {
        let ok = ServiceTranslation::from_result(
            TranslationProvider::LocalOffline,
            Ok(TranslationResult {
                request_id: 7,
                provider: TranslationProvider::LocalOffline,
                translated_text: "你好".to_string(),
                detected_source_language: Some("en".to_string()),
                target_language: "zh".to_string(),
            }),
        );
        assert_eq!(
            serde_json::to_value(&ok).unwrap(),
            serde_json::json!({
                "status": "ok",
                "provider": "local_offline",
                "translated_text": "你好",
                "detected_source_language": "en",
                "target_language": "zh",
            })
        );

        let failed = ServiceTranslation::from_result(
            TranslationProvider::OpenAiCompatible,
            Err(TranslationError::HttpStatus { status: 503 }),
        );
        assert_eq!(
            serde_json::to_value(&failed).unwrap(),
            serde_json::json!({
                "status": "error",
                "provider": "openai_compatible",
                "code": "http_status",
            })
        );
    }

    #[test]
    fn provider_values_are_stable() {
        let expected = ["local_offline", "openai_compatible"];
        let actual: Vec<&str> = TranslationProvider::all()
            .into_iter()
            .map(TranslationProvider::as_str)
            .collect();
        assert_eq!(actual, expected);

        for value in expected {
            let provider = TranslationProvider::from_str(value).unwrap();
            assert_eq!(provider.as_str(), value);
            assert_eq!(
                serde_json::to_value(provider).unwrap(),
                serde_json::json!(value)
            );
        }
        assert_eq!(
            TranslationProvider::from_str("local-offline").unwrap(),
            TranslationProvider::LocalOffline
        );
        assert_eq!(
            TranslationProvider::from_str("openai-compatible").unwrap(),
            TranslationProvider::OpenAiCompatible
        );
    }

    #[test]
    fn provider_credential_requirements_match_two_engine_model() {
        assert!(!TranslationProvider::LocalOffline.requires_credentials());
        assert!(TranslationProvider::OpenAiCompatible.requires_credentials());
        assert!(!TranslationProvider::LocalOffline.requires_api_secret());
        assert!(!TranslationProvider::OpenAiCompatible.requires_api_secret());
    }

    #[test]
    fn request_normalizes_options_and_source() {
        let request = TranslationRequest::with_options(
            "Hello".to_string(),
            "auto".to_string(),
            "zh".to_string(),
            TranslationProvider::OpenAiCompatible,
            ProviderOptions {
                endpoint: "https://api.example.com/v1/".to_string(),
                model: Some("  ".to_string()),
                ..ProviderOptions::default()
            },
            1,
        );
        assert_eq!(request.endpoint(), "https://api.example.com/v1");
        assert_eq!(request.source(), None);
        assert_eq!(request.model(), None);

        let explicit = TranslationRequest::with_options(
            "Hello".to_string(),
            " en ".to_string(),
            "zh".to_string(),
            TranslationProvider::LocalOffline,
            ProviderOptions::default(),
            2,
        );
        assert_eq!(explicit.source(), Some("en"));
        assert_eq!(explicit.endpoint(), "");
    }

    #[test]
    fn credentials_complete_with_non_empty_key() {
        let key_only = ProviderCredentials::new(Some("sk-test".to_string()), None);
        assert!(key_only.complete_for(TranslationProvider::OpenAiCompatible));

        let blank = ProviderCredentials::new(Some("  ".to_string()), Some(String::new()));
        assert!(blank.is_empty());
        assert_eq!(blank.key(), None);
        assert_eq!(blank.secret(), None);
    }

    #[test]
    fn only_network_and_server_errors_are_retryable() {
        assert!(TranslationError::Network.retryable());
        assert!(TranslationError::Timeout.retryable());
        assert!(TranslationError::HttpStatus { status: 503 }.retryable());
        assert!(!TranslationError::HttpStatus { status: 401 }.retryable());
        assert!(!TranslationError::ModelNotInstalled.retryable());
        assert!(!TranslationError::InvalidResponse.retryable());
    }

    #[test]
    fn ipc_errors_have_stable_codes_and_hide_internal_context() {
        let unsupported = TranslationError::UnsupportedProvider("private-provider".to_string());
        assert_eq!(
            unsupported.ipc_message(),
            "translation.unsupported_provider: Unsupported translation provider"
        );
        assert!(!unsupported.ipc_message().contains("private-provider"));

        assert_eq!(
            TranslationError::ModelNotInstalled.ipc_message(),
            "translation.model_not_installed: Offline translation model is not installed"
        );
        assert_eq!(
            TranslationError::UnsupportedLanguagePair.ipc_message(),
            "translation.unsupported_language_pair: This language pair is not supported by the offline translation model"
        );
    }
}
