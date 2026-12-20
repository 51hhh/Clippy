use super::providers::{LocalOfflineProvider, OpenAiCompatibleProvider};
use super::types::{
    OpenAiModelInfo, ProviderCredentials, ProviderTranslation, TranslationError,
    TranslationProvider, TranslationRequest, TranslationResult,
};
use std::sync::atomic::{AtomicU64, Ordering};
use url::{Host, Url};

const MAX_INPUT_BYTES: usize = 1_048_576;

pub(crate) trait ProviderClient {
    fn translate(
        &self,
        request: &TranslationRequest,
        credentials: &ProviderCredentials,
    ) -> Result<ProviderTranslation, TranslationError>;
}

/// 翻译领域服务，负责 request-id 分配以及陈旧结果保护。
pub struct TranslationService {
    latest_request_id: AtomicU64,
}

impl Default for TranslationService {
    fn default() -> Self {
        Self::new()
    }
}

impl TranslationService {
    pub fn new() -> Self {
        Self {
            latest_request_id: AtomicU64::new(0),
        }
    }

    pub fn next_request_id(&self) -> u64 {
        self.latest_request_id.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// 将外部 request-id 提升为当前序列，供重试保持自己的 ID。
    pub fn register_request_id(&self, request_id: u64) -> u64 {
        if request_id == 0 {
            return self.next_request_id();
        }
        let mut current = self.latest_request_id.load(Ordering::Acquire);
        while current < request_id {
            match self.latest_request_id.compare_exchange(
                current,
                request_id,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(next) => current = next,
            }
        }
        request_id
    }

    pub fn is_latest(&self, request_id: u64) -> bool {
        self.latest_request_id.load(Ordering::Acquire) == request_id
    }

    pub fn latest_request_id(&self) -> u64 {
        self.latest_request_id.load(Ordering::Acquire)
    }

    pub fn translate(
        &self,
        mut request: TranslationRequest,
        credentials: ProviderCredentials,
    ) -> Result<TranslationResult, TranslationError> {
        validate_request(&request)?;
        request.request_id = self.register_request_id(request.request_id);
        let client = provider_client(request.provider);
        self.translate_with_client(request, &credentials, client)
    }

    fn translate_with_client(
        &self,
        request: TranslationRequest,
        credentials: &ProviderCredentials,
        client: &dyn ProviderClient,
    ) -> Result<TranslationResult, TranslationError> {
        self.ensure_latest(request.request_id)?;
        let result = client.translate(&request, credentials)?;
        self.ensure_latest(request.request_id)?;

        Ok(TranslationResult {
            request_id: request.request_id,
            provider: request.provider,
            translated_text: result.translated_text,
            detected_source_language: result.detected_source_language,
            target_language: request.target_language,
        })
    }

    fn ensure_latest(&self, request_id: u64) -> Result<(), TranslationError> {
        if !self.is_latest(request_id) {
            return Err(TranslationError::StaleRequest {
                request_id,
                latest_request_id: self.latest_request_id.load(Ordering::Acquire),
            });
        }
        Ok(())
    }
}

pub fn shutdown_offline_worker() {
    super::providers::local_offline::shutdown_worker();
}

/// 控制是否在非 debug 构建（如 QA 包）中允许开发覆盖环境变量（如 `CLIPPY_TRANSLATE_WORKER_PATH`）。
pub fn set_allow_dev_env_overrides(allow: bool) {
    super::providers::local_offline::set_allow_dev_env_overrides(allow);
}

/// 查询 OpenAI 兼容服务或 Cloudflare 网关公开的模型/别名列表，供设置页连接测试与快捷切换使用。
pub fn fetch_openai_models(
    endpoint: &str,
    credentials: &ProviderCredentials,
) -> Result<Vec<String>, TranslationError> {
    super::providers::openai_compatible::list_models(endpoint, credentials)
}

/// 查询 OpenAI 兼容服务或 Cloudflare 网关模型目录及其可选定位徽章与说明。
pub fn fetch_openai_model_catalog(
    endpoint: &str,
    credentials: &ProviderCredentials,
) -> Result<Vec<OpenAiModelInfo>, TranslationError> {
    super::providers::openai_compatible::list_model_catalog(endpoint, credentials)
}

pub use super::providers::openai_compatible::FormulaVisionResult;

/// 调用支持视觉输入的 OpenAI 兼容端点识别图片中的数学公式为 LaTeX（附带实际执行模型与降级信息）。
pub fn recognize_formula_vision(
    endpoint: &str,
    model: Option<&str>,
    png_bytes: &[u8],
    credentials: &ProviderCredentials,
) -> Result<FormulaVisionResult, TranslationError> {
    super::providers::openai_compatible::recognize_formula_vision(
        endpoint,
        model,
        png_bytes,
        credentials,
    )
}

/// provider 到实现的唯一映射。
fn provider_client(provider: TranslationProvider) -> &'static dyn ProviderClient {
    match provider {
        TranslationProvider::LocalOffline => &LocalOfflineProvider,
        TranslationProvider::OpenAiCompatible => &OpenAiCompatibleProvider,
    }
}

fn validate_request(request: &TranslationRequest) -> Result<(), TranslationError> {
    if request.text.trim().is_empty() {
        return Err(TranslationError::EmptyInput);
    }
    if request.text.len() > MAX_INPUT_BYTES {
        return Err(TranslationError::InputTooLarge);
    }
    if request.provider != TranslationProvider::LocalOffline {
        validate_endpoint(request.endpoint())?;
    }
    Ok(())
}

/// 仅允许 HTTPS；HTTP 只为本地自托管服务保留，避免把密钥发送到明文远端。
pub fn validate_endpoint(endpoint: &str) -> Result<(), TranslationError> {
    if endpoint.is_empty() || endpoint != endpoint.trim() {
        return Err(TranslationError::InvalidEndpoint);
    }
    let parsed = Url::parse(endpoint).map_err(|_| TranslationError::InvalidEndpoint)?;
    if parsed.cannot_be_a_base()
        || parsed.host().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(TranslationError::InvalidEndpoint);
    }

    match (parsed.scheme(), parsed.host()) {
        ("https", Some(_)) => Ok(()),
        ("http", Some(Host::Domain(host))) if host.eq_ignore_ascii_case("localhost") => Ok(()),
        ("http", Some(Host::Ipv4(address))) if address.is_loopback() => Ok(()),
        ("http", Some(Host::Ipv6(address))) if address.is_loopback() => Ok(()),
        _ => Err(TranslationError::InvalidEndpoint),
    }
}

/// 判断端点是否为本机回环明文 HTTP（如 Ollama），用于决定是否允许无系统钥匙串凭据直连。
pub fn is_loopback_http(endpoint: &str) -> bool {
    let Ok(parsed) = Url::parse(endpoint.trim()) else {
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

/// 判断端点是否为 `https://*.workers.dev` 网关（用于默认模型提示，不授予匿名鉴权）。
pub fn is_workers_dev_endpoint(endpoint: &str) -> bool {
    let Ok(parsed) = Url::parse(endpoint.trim()) else {
        return false;
    };
    if parsed.scheme() != "https" {
        return false;
    }
    matches!(
        parsed.host(),
        Some(Host::Domain(host)) if host.to_ascii_lowercase().ends_with(".workers.dev")
    )
}

/// 解析遗留的路径令牌端点（`https://<host>/.../s/<token>(/v1)?`），返回 `(clean_v1_url, token)`。
pub fn parse_legacy_token_endpoint(endpoint: &str) -> Option<(String, String)> {
    let parsed = Url::parse(endpoint.trim()).ok()?;
    if parsed.scheme() != "https"
        || parsed.host().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return None;
    }
    let segments: Vec<&str> = parsed.path_segments()?.collect();
    let s_pos = segments.iter().position(|seg| *seg == "s")?;
    let token = *segments.get(s_pos + 1)?;
    if token.len() < 24
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return None;
    }
    let trailing = &segments[s_pos + 2..];
    let trailing_ok = matches!(trailing, [] | [""] | ["v1"] | ["v1", ""]);
    if !trailing_ok {
        return None;
    }
    let host = parsed.host_str()?;
    let port_suffix = parsed.port().map(|p| format!(":{p}")).unwrap_or_default();
    let prefix_segments: Vec<&str> = segments[..s_pos]
        .iter()
        .copied()
        .filter(|s| !s.is_empty())
        .collect();
    let clean_url = if prefix_segments.is_empty() {
        format!("https://{host}{port_suffix}/v1")
    } else {
        format!(
            "https://{host}{port_suffix}/{}/v1",
            prefix_segments.join("/")
        )
    };
    Some((clean_url, token.to_string()))
}

/// 将任意 `/s/<segment>` 路径段（含短或畸形令牌）掩码为 `/s/<redacted>` 以便安全展示。
pub fn redact_endpoint_for_display(endpoint: &str) -> String {
    let trimmed = endpoint.trim();
    let bytes = trimmed.as_bytes();
    let mut out = String::with_capacity(trimmed.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx..].starts_with(b"/s/") {
            let after_s = idx + 3;
            let seg_end = trimmed[after_s..]
                .find(['/', '?', '#'])
                .map(|rel| after_s + rel)
                .unwrap_or(trimmed.len());
            if seg_end > after_s {
                out.push_str("/s/<redacted>");
                idx = seg_end;
                continue;
            }
        }
        let ch = trimmed[idx..].chars().next().expect("non-empty slice");
        out.push(ch);
        idx += ch.len_utf8();
    }
    out
}

/// 判断端点是否携带自托管路径随机密钥（如 `https://host/s/<token>/v1`）。
#[deprecated(note = "use parse_legacy_token_endpoint")]
pub fn is_embedded_token_endpoint(endpoint: &str) -> bool {
    let Ok(parsed) = Url::parse(endpoint.trim()) else {
        return false;
    };
    if parsed.scheme() != "https" || parsed.host().is_none() {
        return false;
    }
    let Some(mut segments) = parsed.path_segments() else {
        return false;
    };
    while let Some(seg) = segments.next() {
        if seg == "s" {
            if let Some(token) = segments.next() {
                if token.len() >= 24
                    && token
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                {
                    return true;
                }
            }
        }
    }
    false
}

/// 是否允许不单独填写系统钥匙串 API Key（仅本地回环明文 HTTP 允许匿名直连）。
pub fn endpoint_allows_anonymous_auth(endpoint: &str) -> bool {
    is_loopback_http(endpoint)
}

pub(super) fn append_endpoint_path(endpoint: &str, path: &str) -> String {
    let base = endpoint.trim_end_matches('/');
    if base.ends_with(path) {
        base.to_string()
    } else {
        format!("{base}{path}")
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::MockServer;
    use super::super::types::ProviderOptions;
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    fn request(request_id: u64) -> TranslationRequest {
        TranslationRequest::with_options(
            "Hello".to_string(),
            "auto".to_string(),
            "zh-CN".to_string(),
            TranslationProvider::OpenAiCompatible,
            ProviderOptions {
                endpoint: "https://example.test/v1".to_string(),
                model: None,
                ..ProviderOptions::default()
            },
            request_id,
        )
    }

    struct CountingClient {
        calls: AtomicUsize,
    }

    impl ProviderClient for CountingClient {
        fn translate(
            &self,
            _request: &TranslationRequest,
            _credentials: &ProviderCredentials,
        ) -> Result<ProviderTranslation, TranslationError> {
            self.calls.fetch_add(1, AtomicOrdering::Relaxed);
            Ok(ProviderTranslation {
                translated_text: "你好".to_string(),
                detected_source_language: Some("en".to_string()),
            })
        }
    }

    #[test]
    fn endpoint_policy_accepts_https_and_local_http_only() {
        assert!(validate_endpoint("https://api.openai.com/v1").is_ok());
        assert!(validate_endpoint("http://localhost:11434/v1").is_ok());
        assert!(validate_endpoint("http://127.0.0.1:11434/v1").is_ok());
        assert!(validate_endpoint("http://127.42.0.9:5000/v1").is_ok());
        assert!(validate_endpoint("http://[::1]:5000").is_ok());
        assert!(validate_endpoint("http://translate.example").is_err());
        assert!(validate_endpoint("http://localhost.example:5000").is_err());
        assert!(validate_endpoint("http://192.168.1.2:5000").is_err());
        assert!(validate_endpoint("https://user:pass@example").is_err());
        assert!(validate_endpoint("https://example.test?key=value").is_err());
        assert!(validate_endpoint("https://example.test/#fragment").is_err());
        assert!(validate_endpoint(" https://example.test").is_err());
    }

    #[test]
    fn local_offline_requests_do_not_require_an_http_endpoint() {
        let request = TranslationRequest::with_options(
            "Hello".to_string(),
            "en".to_string(),
            "zh".to_string(),
            TranslationProvider::LocalOffline,
            ProviderOptions::default(),
            1,
        );
        assert!(validate_request(&request).is_ok());
    }

    #[test]
    fn endpoint_path_is_appended_once() {
        assert_eq!(
            append_endpoint_path("https://example.test/v1", "/chat/completions"),
            "https://example.test/v1/chat/completions"
        );
        assert_eq!(
            append_endpoint_path(
                "https://example.test/v1/chat/completions",
                "/chat/completions"
            ),
            "https://example.test/v1/chat/completions"
        );
    }

    #[test]
    #[allow(deprecated)]
    fn embedded_token_endpoints_require_https_and_long_token() {
        assert!(is_embedded_token_endpoint(
            "https://clippy-translate.example.workers.dev/s/clippy_0123456789abcdef0123456789abcdef/v1"
        ));
        assert!(!endpoint_allows_anonymous_auth(
            "https://clippy-translate.example.workers.dev/s/clippy_0123456789abcdef0123456789abcdef/v1"
        ));
        assert!(endpoint_allows_anonymous_auth("http://127.0.0.1:11434/v1"));
        assert!(!is_embedded_token_endpoint(
            "http://clippy-translate.example.workers.dev/s/clippy_0123456789abcdef0123456789abcdef/v1"
        ));
        assert!(!is_embedded_token_endpoint(
            "https://clippy-translate.example.workers.dev/s/short_token/v1"
        ));
        assert!(!is_embedded_token_endpoint("https://api.openai.com/v1"));
    }

    #[test]
    fn legacy_endpoint_parser_redactor_and_workers_dev_helpers() {
        let token = "clippy_0123456789abcdef0123456789abcdef";
        let legacy = format!("https://clippy-translate.example.workers.dev/s/{token}/v1");
        assert_eq!(
            parse_legacy_token_endpoint(&legacy),
            Some((
                "https://clippy-translate.example.workers.dev/v1".to_string(),
                token.to_string(),
            ))
        );
        assert_eq!(
            parse_legacy_token_endpoint(&format!("https://host.example/proxy/s/{token}")),
            Some((
                "https://host.example/proxy/v1".to_string(),
                token.to_string(),
            ))
        );
        assert_eq!(
            parse_legacy_token_endpoint(&format!("http://host.example/s/{token}/v1")),
            None
        );
        assert_eq!(
            parse_legacy_token_endpoint("https://host.example/s/short/v1"),
            None
        );
        assert_eq!(
            parse_legacy_token_endpoint("https://api.openai.com/v1"),
            None
        );

        assert_eq!(
            redact_endpoint_for_display(&legacy),
            "https://clippy-translate.example.workers.dev/s/<redacted>/v1"
        );
        assert_eq!(
            redact_endpoint_for_display("https://host.example/s/clippy_short/v1"),
            "https://host.example/s/<redacted>/v1"
        );
        assert_eq!(
            redact_endpoint_for_display("https://api.openai.com/v1"),
            "https://api.openai.com/v1"
        );

        assert!(is_workers_dev_endpoint(
            "https://my-app.example.workers.dev/v1"
        ));
        assert!(!is_workers_dev_endpoint(
            "http://my-app.example.workers.dev/v1"
        ));
        assert!(!is_workers_dev_endpoint("https://api.openai.com/v1"));
    }

    #[test]
    fn request_ids_make_newer_request_current() {
        let service = TranslationService::new();
        let first = service.next_request_id();
        let second = service.next_request_id();
        assert!(second > first);
        assert!(!service.is_latest(first));
        assert!(service.is_latest(second));
    }

    #[test]
    fn stale_request_is_rejected_before_provider_call() {
        let service = TranslationService::new();
        let first = service.next_request_id();
        let second = service.next_request_id();
        let client = CountingClient {
            calls: AtomicUsize::new(0),
        };

        let error = service
            .translate_with_client(request(first), &ProviderCredentials::default(), &client)
            .unwrap_err();

        assert_eq!(
            error,
            TranslationError::StaleRequest {
                request_id: first,
                latest_request_id: second,
            }
        );
        assert_eq!(client.calls.load(AtomicOrdering::Relaxed), 0);
    }

    #[test]
    fn openai_provider_sends_bearer_auth_over_loopback_http() {
        let server = MockServer::json_once(serde_json::json!({
            "choices": [{ "message": { "content": "Bonjour" } }]
        }));
        let service = TranslationService::new();
        let request = TranslationRequest::with_options(
            "Hello".to_string(),
            "auto".to_string(),
            "fr".to_string(),
            TranslationProvider::OpenAiCompatible,
            ProviderOptions {
                endpoint: format!("{}/v1", server.base_url),
                model: Some("local-model".to_string()),
                ..ProviderOptions::default()
            },
            2,
        );

        let result = service
            .translate(
                request,
                ProviderCredentials::new(Some("local-secret".to_string()), None),
            )
            .unwrap();
        let captured = server.recv();
        server.finish();

        assert_eq!(captured.target(), "/v1/chat/completions");
        assert_eq!(
            captured.header("authorization").as_deref(),
            Some("Bearer local-secret")
        );
        assert_eq!(captured.json()["model"], "local-model");
        assert_eq!(
            captured.json()["messages"][1]["content"],
            "<source_text>\nHello\n</source_text>"
        );
        assert_eq!(result.translated_text, "Bonjour");
    }
}
