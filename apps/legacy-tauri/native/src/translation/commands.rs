use super::content::{
    cache_ocr_text, load_clip_input, prepare_clip_text, ClipTranslationInput, PreparedClipText,
};
use super::secrets;
use super::types::{
    ProviderOptions, ServiceTranslation, TranslationBatch, TranslationError, TranslationProvider,
    TranslationRequest, TranslationResult,
};
use crate::commands::AppState;
use crate::models::{AppConfig, TranslationHistoryEntry, TranslationServiceConfig};
use crate::storage::{NewTranslation, StorageEngine};
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use tauri::State;

/// 当前启用的第一个服务。截图选区的浮层只有一张卡的位置，只用主服务。
fn primary_service(config: &AppConfig) -> Result<&TranslationServiceConfig, TranslationError> {
    config
        .enabled_translation_services()
        .into_iter()
        .next()
        .ok_or(TranslationError::NoServiceEnabled)
}

/// 参与本次请求的服务。`providers` 非空时只保留其中的服务，供单服务重试使用。
/// 配置里认不出的 provider 名（例如更新版本写入的服务）跳过而不是让整批失败。
fn selected_services(
    config: &AppConfig,
    providers: &[TranslationProvider],
) -> Result<Vec<(TranslationProvider, TranslationServiceConfig)>, TranslationError> {
    let selected: Vec<(TranslationProvider, TranslationServiceConfig)> = config
        .enabled_translation_services()
        .into_iter()
        .filter_map(
            |service| match TranslationProvider::from_str(&service.provider) {
                Ok(provider) => Some((provider, service.clone())),
                Err(_) => {
                    log::warn!("配置中存在无法识别的翻译服务名，已跳过");
                    None
                }
            },
        )
        .filter(|(provider, _)| providers.is_empty() || providers.contains(provider))
        .collect();
    if selected.is_empty() {
        return Err(TranslationError::NoServiceEnabled);
    }
    Ok(selected)
}

fn parse_providers(providers: Option<Vec<String>>) -> Result<Vec<TranslationProvider>, String> {
    providers
        .unwrap_or_default()
        .iter()
        .map(|provider| TranslationProvider::from_str(provider).map_err(ipc_error))
        .collect()
}

/// 服务配置里的空字符串一律表示「用 provider 默认值」，在此统一折叠成 None。
fn provider_options(service: &TranslationServiceConfig) -> ProviderOptions {
    fn non_empty(value: &str) -> Option<String> {
        let value = value.trim();
        (!value.is_empty()).then(|| value.to_string())
    }

    ProviderOptions {
        endpoint: service.endpoint.trim().to_string(),
        model: non_empty(&service.model),
        models_dir: None,
        worker_path: None,
    }
}

/// 调用方给的一次翻译输入。语言与 request-id 为 None 时回落到配置或服务分配，
/// 打包成结构是为了不在命令层传一长串同类型的 `Option<String>`。
#[derive(Clone)]
pub(crate) struct TranslationInputs {
    pub text: String,
    pub source_language: Option<String>,
    pub target_language: Option<String>,
    pub request_id: Option<u64>,
}

fn request_from_config(
    config: &AppConfig,
    provider: TranslationProvider,
    options: ProviderOptions,
    inputs: TranslationInputs,
    service: &super::service::TranslationService,
) -> TranslationRequest {
    // 方向解析对所有入口一致：文本本来就是目标语言时换向，避免自译自。
    let direction = super::direction::resolve_direction(
        config,
        &inputs.text,
        inputs.source_language.as_deref(),
        inputs.target_language.as_deref(),
    );
    TranslationRequest::with_options(
        inputs.text,
        direction.source,
        direction.target,
        provider,
        options,
        inputs
            .request_id
            .unwrap_or_else(|| service.next_request_id()),
    )
}

/// 显式触发文本翻译。不会由剪贴板 watcher 自动调用。
/// `providers` 为空表示所有启用的服务，指定单个服务即为该服务的重试。
#[tauri::command]
pub async fn translate_text(
    text: String,
    source_language: Option<String>,
    target_language: Option<String>,
    request_id: Option<u64>,
    providers: Option<Vec<String>>,
    state: State<'_, AppState>,
) -> Result<TranslationBatch, String> {
    let providers = parse_providers(providers)?;
    let request_id = reserve_request_id(&state.translation, request_id);
    let batch = translate_configured_batch(
        state.translation.clone(),
        state.config.clone(),
        TranslationInputs {
            text: text.clone(),
            source_language,
            target_language,
            request_id: Some(request_id),
        },
        providers,
    )
    .await
    .map_err(ipc_error)?;
    // 临时文本不属于任何剪贴板条目，历史里以 clip_id = 0 记录。
    record_translations(state.storage.clone(), None, text, batch.services.clone()).await;
    Ok(batch)
}

/// 根据剪贴板条目翻译文本、HTML 纯文本或图片的本地 OCR 结果。
#[tauri::command]
pub async fn translate_clip(
    id: i64,
    source_language: Option<String>,
    target_language: Option<String>,
    request_id: Option<u64>,
    providers: Option<Vec<String>>,
    state: State<'_, AppState>,
) -> Result<TranslationBatch, String> {
    let providers = parse_providers(providers)?;
    let request_id = reserve_request_id(&state.translation, request_id);
    let storage = state.storage.clone();
    let input = run_blocking({
        let storage = storage.clone();
        move || load_clip_input(&storage, id)
    })
    .await
    .map_err(ipc_error)?;
    let text = resolve_clip_text(input, storage).await.map_err(ipc_error)?;
    let batch = translate_configured_batch(
        state.translation.clone(),
        state.config.clone(),
        TranslationInputs {
            text: text.clone(),
            source_language,
            target_language,
            request_id: Some(request_id),
        },
        providers,
    )
    .await
    .map_err(ipc_error)?;
    record_translations(
        state.storage.clone(),
        Some(id),
        text,
        batch.services.clone(),
    )
    .await;
    Ok(batch)
}

/// 翻译记录，最新的在前。`clip_id` 为 None 时返回全部记录。
#[tauri::command]
pub async fn translation_history(
    clip_id: Option<i64>,
    limit: Option<i64>,
    state: State<'_, AppState>,
) -> Result<Vec<TranslationHistoryEntry>, String> {
    let storage = state.storage.clone();
    let limit = limit.unwrap_or(50);
    run_blocking(move || {
        storage
            .lock()
            .map_err(|_| TranslationError::Internal)?
            .translation_history(clip_id, limit)
            .map_err(|_| TranslationError::Internal)
    })
    .await
    .map_err(ipc_error)
}

/// 朗读一段文本。前端只会拿它读自己已经显示出来的译文，
/// 与 `translate_text` 同一信任级别：文本由用户的显式动作提供。
#[tauri::command]
pub async fn speak_text(
    text: String,
    language: Option<String>,
) -> Result<super::tts::SpokenText, String> {
    run_blocking(move || super::tts::fetch_audio(&text, language.as_deref()))
        .await
        .map_err(ipc_error)
}

/// 朗读剪贴板条目自身的文本。走与翻译相同的内容选择，
/// 敏感条目在这里同样被拒绝，绝不会发往 dictvoice。
#[tauri::command]
pub async fn speak_clip(
    id: i64,
    language: Option<String>,
    state: State<'_, AppState>,
) -> Result<super::tts::SpokenText, String> {
    let storage = state.storage.clone();
    let input = run_blocking({
        let storage = storage.clone();
        move || load_clip_input(&storage, id)
    })
    .await
    .map_err(ipc_error)?;
    let text = resolve_clip_text(input, storage).await.map_err(ipc_error)?;
    run_blocking(move || super::tts::fetch_audio(&text, language.as_deref()))
        .await
        .map_err(ipc_error)
}

/// 清空翻译记录。译文一旦落盘，用户必须有办法把它删掉。
#[tauri::command]
pub async fn clear_translation_history(state: State<'_, AppState>) -> Result<(), String> {
    let storage = state.storage.clone();
    run_blocking(move || {
        storage
            .lock()
            .map_err(|_| TranslationError::Internal)?
            .clear_translation_history()
            .map_err(|_| TranslationError::Internal)
    })
    .await
    .map_err(ipc_error)
}

/// 把成功的译文写入翻译历史。历史是附带功能，写失败只记日志，不影响本次翻译结果。
pub(crate) async fn record_translations(
    storage: Arc<Mutex<StorageEngine>>,
    clip_id: Option<i64>,
    source_text: String,
    services: Vec<ServiceTranslation>,
) {
    let recorded = run_blocking(move || {
        let storage = storage.lock().map_err(|_| TranslationError::Internal)?;
        for service in &services {
            let ServiceTranslation::Ok {
                provider,
                translated_text,
                detected_source_language,
                target_language,
            } = service
            else {
                continue;
            };
            let entry = NewTranslation {
                clip_id,
                provider: provider.as_str(),
                // 服务没报告检测结果时记 auto，不要假装知道源语言。
                source_language: detected_source_language
                    .as_deref()
                    .unwrap_or(super::direction::AUTO_LANGUAGE),
                target_language,
                source_text: &source_text,
                translated_text,
            };
            storage
                .record_translation(&entry)
                .map_err(|_| TranslationError::Internal)?;
        }
        Ok(())
    })
    .await;
    if recorded.is_err() {
        log::warn!("翻译历史写入失败");
    }
}

/// 保存指定 provider 的凭据。密钥只进入系统 keyring。
/// `api_secret` 只有双字段服务（有道 appSecret）需要，其余服务传 null。
#[tauri::command]
pub async fn set_translation_api_key(
    provider: String,
    api_key: String,
    api_secret: Option<String>,
) -> Result<(), String> {
    let provider = TranslationProvider::from_str(&provider).map_err(ipc_error)?;
    run_blocking(move || secrets::set_credentials(provider, &api_key, api_secret.as_deref()))
        .await
        .map_err(ipc_error)
}

#[tauri::command]
pub async fn has_translation_api_key(provider: String) -> Result<bool, String> {
    let provider = TranslationProvider::from_str(&provider).map_err(ipc_error)?;
    run_blocking(move || secrets::has_credentials(provider))
        .await
        .map_err(ipc_error)
}

#[tauri::command]
pub async fn delete_translation_api_key(provider: String) -> Result<(), String> {
    let provider = TranslationProvider::from_str(&provider).map_err(ipc_error)?;
    run_blocking(move || secrets::delete_credentials(provider))
        .await
        .map_err(ipc_error)
}

/// 同步 keyring、SQLite、OCR 与 HTTP 操作统一离开异步 IPC 执行线程。
async fn run_blocking<T, F>(task: F) -> Result<T, TranslationError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, TranslationError> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|_| TranslationError::Internal)?
}

/// 前端拿到的仍然是不泄漏底层上下文的 `ipc_message()`，完整原因只留在本地日志。
pub(crate) fn ipc_error(error: TranslationError) -> String {
    let message = error.ipc_message();
    log_translation_error("翻译请求", error);
    message
}

/// 空输入和被新请求取代都是正常交互结果，不该出现在 warn 级日志里。
fn log_translation_error(context: &str, error: TranslationError) {
    let expected = matches!(
        error,
        TranslationError::EmptyInput | TranslationError::StaleRequest { .. }
    );
    if expected {
        crate::error::note(&format!("{context}被跳过"), error);
    } else {
        crate::error::report(&format!("{context}失败"), error);
    }
}

/// spawn_blocking 闭包只携带最小状态，避免把 Tauri State 引用跨线程移动。
struct TranslationCommandState {
    service: Arc<super::service::TranslationService>,
    config: Arc<Mutex<AppConfig>>,
}

/// 在 OCR 等前置工作开始前登记 request-id，让较新的显式请求可以淘汰旧请求。
pub(crate) fn reserve_request_id(
    service: &super::service::TranslationService,
    request_id: Option<u64>,
) -> u64 {
    service.register_request_id(request_id.unwrap_or_default())
}

/// 使用当前配置、系统 keyring 和 TranslationService 翻译显式文本。
/// 截图、剪贴板和普通文本入口共享此处，避免不同入口形成凭据或 provider 分支。
pub(crate) async fn translate_configured_text(
    service: Arc<super::service::TranslationService>,
    config: Arc<Mutex<AppConfig>>,
    text: String,
    source_language: Option<String>,
    target_language: Option<String>,
    request_id: u64,
) -> Result<TranslationResult, TranslationError> {
    let command_state = TranslationCommandState { service, config };
    let inputs = TranslationInputs {
        text,
        source_language,
        target_language,
        request_id: Some(request_id),
    };
    run_blocking(move || translate_with_state(&command_state, inputs)).await
}

fn translate_with_state(
    state: &TranslationCommandState,
    inputs: TranslationInputs,
) -> Result<TranslationResult, TranslationError> {
    let config = state
        .config
        .lock()
        .map_err(|_| TranslationError::Internal)?
        .clone();
    let service_config = primary_service(&config)?;
    let provider = TranslationProvider::from_str(&service_config.provider)?;
    translate_one_service(&state.service, &config, provider, service_config, inputs)
}

/// 单个服务的完整同步流程。凭据读取也在这里，keyring 调用同样是阻塞操作，
/// 放进各自的 spawn_blocking 任务里才不会串行化。
pub(crate) type TranslationGuard = Arc<dyn Fn() -> Result<(), TranslationError> + Send + Sync>;

/// 凭据可能等待系统keyring；必须在读取完成后重新授权，再进入provider发送。
pub(crate) fn guarded_credentials<C, T>(
    credentials: impl FnOnce() -> Result<C, TranslationError>,
    guard: Option<&TranslationGuard>,
    send: impl FnOnce(C) -> Result<T, TranslationError>,
) -> Result<T, TranslationError> {
    let credentials = credentials()?;
    if let Some(guard) = guard {
        guard()?;
    }
    send(credentials)
}

fn translate_one_service(
    service: &super::service::TranslationService,
    config: &AppConfig,
    provider: TranslationProvider,
    service_config: &TranslationServiceConfig,
    inputs: TranslationInputs,
) -> Result<TranslationResult, TranslationError> {
    translate_one_service_guarded(service, config, provider, service_config, inputs, None)
}

fn translate_one_service_guarded(
    service: &super::service::TranslationService,
    config: &AppConfig,
    provider: TranslationProvider,
    service_config: &TranslationServiceConfig,
    inputs: TranslationInputs,
    guard: Option<&TranslationGuard>,
) -> Result<TranslationResult, TranslationError> {
    let options = provider_options(service_config);
    let request = request_from_config(config, provider, options, inputs, service);
    guarded_credentials(
        || secrets::get_credentials(provider),
        guard,
        |credentials| service.translate(request, credentials),
    )
}

/// 并行执行所有参与服务。任一服务失败只影响它自己的结果卡，
/// 整批仅在输入非法、没有启用服务或请求已被更新的请求取代时才失败。
async fn translate_configured_batch(
    service: Arc<super::service::TranslationService>,
    config: Arc<Mutex<AppConfig>>,
    inputs: TranslationInputs,
    providers: Vec<TranslationProvider>,
) -> Result<TranslationBatch, TranslationError> {
    translate_configured_batch_guarded(service, config, inputs, providers, None).await
}

async fn translate_configured_batch_guarded(
    service: Arc<super::service::TranslationService>,
    config: Arc<Mutex<AppConfig>>,
    inputs: TranslationInputs,
    providers: Vec<TranslationProvider>,
    guard: Option<TranslationGuard>,
) -> Result<TranslationBatch, TranslationError> {
    let snapshot = config
        .lock()
        .map_err(|_| TranslationError::Internal)?
        .clone();
    let selected = selected_services(&snapshot, &providers)?;
    let request_id = inputs
        .request_id
        .unwrap_or_else(|| service.next_request_id());

    let mut tasks = Vec::with_capacity(selected.len());
    for (provider, service_config) in selected {
        let service = service.clone();
        let guard = guard.clone();
        let snapshot = snapshot.clone();
        let mut inputs = inputs.clone();
        inputs.request_id = Some(request_id);
        tasks.push((
            provider,
            tauri::async_runtime::spawn_blocking(move || {
                translate_one_service_guarded(
                    &service,
                    &snapshot,
                    provider,
                    &service_config,
                    inputs,
                    guard.as_ref(),
                )
            }),
        ));
    }

    let mut services = Vec::with_capacity(tasks.len());
    for (provider, task) in tasks {
        let result = task.await.map_err(|_| TranslationError::Internal)?;
        if let Err(error) = &result {
            // 失败原因只留在本地日志，前端只拿到稳定错误码。
            log_translation_error(&format!("{} 翻译", provider.as_str()), error.clone());
        }
        services.push(ServiceTranslation::from_result(provider, result));
    }

    // 请求已被更新的请求取代时整批作废，避免旧结果覆盖新结果。
    if !service.is_latest(request_id) {
        return Err(TranslationError::StaleRequest {
            request_id,
            latest_request_id: service.latest_request_id(),
        });
    }

    Ok(TranslationBatch {
        request_id,
        services,
    })
}

async fn resolve_clip_text(
    input: ClipTranslationInput,
    storage: Arc<Mutex<StorageEngine>>,
) -> Result<String, TranslationError> {
    match prepare_clip_text(input)? {
        PreparedClipText::Ready(text) => Ok(text),
        PreparedClipText::NeedsOcr { clip_id, image } => {
            let cache_storage = Arc::clone(&storage);
            let text = crate::ocr::recognize_clip(clip_id, image, move |text| {
                if cache_ocr_text(&cache_storage, clip_id, text).is_err() {
                    log::warn!("翻译 OCR 缓存写入失败");
                }
                Ok(())
            })
            .await
            .map_err(|_| TranslationError::OcrFailed)?;
            if text.trim().is_empty() {
                return Err(TranslationError::EmptyInput);
            }
            Ok(text)
        }
    }
}

/// 查看器提供可信本地 OCR 文本与独立会话 service，复用同一配置/凭据/provider批处理。
pub(crate) async fn translate_viewer_text(
    service: Arc<super::service::TranslationService>,
    config: Arc<Mutex<AppConfig>>,
    inputs: TranslationInputs,
    providers: Option<Vec<String>>,
    guard: TranslationGuard,
) -> Result<TranslationBatch, TranslationError> {
    let providers = parse_providers(providers)
        .map_err(|_| TranslationError::UnsupportedProvider("viewer".into()))?;
    translate_configured_batch_guarded(service, config, inputs, providers, Some(guard)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config_with(enabled: &[&str]) -> AppConfig {
        let mut config = AppConfig::default();
        for service in &mut config.translation_services {
            service.enabled = enabled.contains(&service.provider.as_str());
        }
        config
    }

    #[test]
    fn all_enabled_services_participate_in_the_default_selection() {
        let config = config_with(&["local_offline", "openai_compatible"]);
        let selected = selected_services(&config, &[]).unwrap();
        let providers: Vec<&str> = selected
            .iter()
            .map(|(provider, _)| provider.as_str())
            .collect();
        // 顺序跟随配置顺序，结果卡的排列才是稳定的。
        assert_eq!(providers, ["local_offline", "openai_compatible"]);
    }

    #[test]
    fn a_provider_filter_narrows_the_selection_to_one_service() {
        let config = config_with(&["local_offline", "openai_compatible"]);
        let selected =
            selected_services(&config, &[TranslationProvider::OpenAiCompatible]).unwrap();
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].0, TranslationProvider::OpenAiCompatible);
    }

    #[test]
    fn filtering_a_disabled_service_reports_no_service_enabled() {
        let config = config_with(&["local_offline"]);
        assert_eq!(
            selected_services(&config, &[TranslationProvider::OpenAiCompatible]),
            Err(TranslationError::NoServiceEnabled)
        );
        assert_eq!(
            selected_services(&config_with(&[]), &[]),
            Err(TranslationError::NoServiceEnabled)
        );
    }

    #[test]
    fn unknown_service_names_are_skipped_instead_of_failing_the_batch() {
        let mut config = config_with(&["local_offline"]);
        config
            .translation_services
            .push(TranslationServiceConfig::new(
                "service-from-a-newer-version",
                true,
            ));
        let selected = selected_services(&config, &[]).unwrap();
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].0, TranslationProvider::LocalOffline);
    }

    /// 命令级请求构造必须复用方向解析，不能在不同入口再猜一次源语言。
    fn direction_request(
        config: &AppConfig,
        text: &str,
        source: Option<&str>,
        target: Option<&str>,
    ) -> TranslationRequest {
        request_from_config(
            config,
            TranslationProvider::LocalOffline,
            ProviderOptions::default(),
            TranslationInputs {
                text: text.to_string(),
                source_language: source.map(str::to_string),
                target_language: target.map(str::to_string),
                request_id: Some(7),
            },
            &super::super::service::TranslationService::new(),
        )
    }

    #[test]
    fn auto_latin_requests_keep_the_configured_target_instead_of_assuming_english() {
        let mut config = config_with(&["local_offline"]);
        config.translation_source_language = "auto".to_string();
        config.translation_target_language = "en".to_string();
        config.preferred_languages = vec!["en".to_string(), "zh".to_string()];
        for text in [
            "Bonjour le monde",
            "Hola mundo",
            "Guten Morgen",
            "Hello there",
        ] {
            let request = direction_request(&config, text, None, None);
            assert_eq!(request.target_language, "en", "{text}");
            // 拉丁脚本不能确定是哪门语言，实际源语言仍交给服务检测。
            assert_eq!(request.source(), None, "{text}");
        }
    }

    #[test]
    fn explicit_english_requests_can_switch_to_the_preferred_counterpart() {
        let mut config = config_with(&["local_offline"]);
        config.translation_target_language = "en".to_string();
        config.preferred_languages = vec!["en".to_string(), "zh".to_string()];
        // 设置源语言与单次调用显式源语言都必须参与命令级换向。
        for (configured_source, source_override) in [("en", None), ("auto", Some("en"))] {
            config.translation_source_language = configured_source.to_string();
            let request = direction_request(&config, "Hello there", source_override, None);
            assert_eq!(request.target_language, "zh");
            assert_eq!(request.source(), Some("en"));
            // 显式目标优先，即使源=目标也不能擅自换向。
            assert_eq!(
                direction_request(&config, "Hello there", source_override, Some("en"))
                    .target_language,
                "en"
            );
        }
    }

    #[test]
    fn known_chinese_requests_keep_the_existing_direction_rules() {
        let mut config = config_with(&["local_offline"]);
        config.translation_source_language = "auto".to_string();
        config.translation_target_language = "zh".to_string();
        config.preferred_languages = vec!["zh".to_string(), "en".to_string()];
        let automatic = direction_request(&config, "你好，世界", None, None);
        assert_eq!(automatic.target_language, "en");
        assert_eq!(automatic.source(), None);
        let explicit = direction_request(&config, "你好，世界", Some("zh"), None);
        assert_eq!(explicit.target_language, "en");
        assert_eq!(explicit.source(), Some("zh"));
        assert_eq!(
            direction_request(&config, "你好，世界", None, Some("zh")).target_language,
            "zh"
        );
        config.translation_target_language = "en".to_string();
        assert_eq!(
            direction_request(&config, "你好，世界", None, None).target_language,
            "en"
        );
    }

    #[test]
    fn provider_names_from_the_frontend_are_validated() {
        assert_eq!(
            parse_providers(Some(vec![
                "local_offline".to_string(),
                "openai_compatible".to_string(),
            ]))
            .unwrap(),
            [
                TranslationProvider::LocalOffline,
                TranslationProvider::OpenAiCompatible,
            ]
        );
        assert!(parse_providers(None).unwrap().is_empty());
        assert!(parse_providers(Some(vec!["not-a-service".to_string()])).is_err());
    }
}
