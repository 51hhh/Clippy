use super::{post, use_app, App, Event};
use crate::locale::{message, tr};
use crate::{
    locale, AlternateLanguage, AppWindow, ClippyTheme, FileChoice, GeneralSettings, OcrStatus,
    ShortcutField, TranslationModelPreset, TranslationSettings,
};
use anyhow::{ensure, Context, Result};
use clippy_core::{
    config::{AppConfig, TranslationServiceConfig},
    image_output::expand_user_path,
};
use clippy_platform::{
    capabilities::Capabilities,
    identity::{DeploymentIdentity, DistributionChannel},
    paths::AppPaths,
    session::DesktopSession,
    shortcuts as platform_shortcuts, startup,
};
use clippy_storage::{read_archive, write_new_archive, ArchiveScope};
use clippy_translate::{
    secrets,
    service::{
        endpoint_allows_anonymous_auth, fetch_openai_model_catalog, is_workers_dev_endpoint,
        parse_legacy_token_endpoint, redact_endpoint_for_display, validate_endpoint,
    },
    types::{OpenAiModelInfo, ProviderCredentials, TranslationError, TranslationProvider},
};
use slint::{
    winit_030::{
        winit::{
            event::{ElementState, MouseButton, WindowEvent},
            keyboard::{KeyCode, ModifiersState, PhysicalKey},
        },
        EventResult, WinitWindowAccessor,
    },
    ComponentHandle, Model, ModelRc, SharedString, VecModel,
};
use std::{cell::RefCell, path::PathBuf, sync::mpsc, thread};

mod capabilities;
mod diagnostics;
mod file_dialog;
#[cfg(target_os = "linux")]
mod gnome_helper;
mod models;
mod ocr_status;
mod shortcuts;
pub(super) use ocr_status::OcrChecks;

const THEMES: [&str; 6] = [
    "light",
    "dark",
    "nord",
    "solarized-light",
    "rose",
    "midnight",
];

struct CuratedTranslationPreset {
    id: &'static str,
    badge: &'static str,
    summary: &'static str,
    detail: &'static str,
}

const CURATED_OPENAI_PRESETS: [CuratedTranslationPreset; 6] = [
    CuratedTranslationPreset {
        id: "gemma4",
        badge: "Recommended",
        summary: "~3,000/day · Literary & tech",
        detail: "Gemma 4 26B-A4B (fast mode): best overall balance across literary tone, idioms, CS/biomed terminology, and ~3,000 free calls/day (~3.3 Neurons).",
    },
    CuratedTranslationPreset {
        id: "glm",
        badge: "Ultra Quota",
        summary: "~3,800/day · <2s fallback",
        detail: "GLM-4.7 Flash (fast mode): highest free daily quota (~3,800 calls/day, ~2.6 Neurons) with accurate engineering terminology and safe prompt handling.",
    },
    CuratedTranslationPreset {
        id: "sealion",
        badge: "Low Latency",
        summary: "~1,040/day · 0.8–1.3s APAC",
        detail: "Gemma SEA-LION v4 27B: steadiest 0.8–1.3s response speed for English, Chinese, Japanese, and Southeast Asian languages (~9.6 Neurons/call).",
    },
    CuratedTranslationPreset {
        id: "qwen",
        badge: "CJK & Terms",
        summary: "~475/day · CJK & biomed",
        detail: "Qwen 3.8 27B (fast mode): polished Chinese/Japanese phrasing and top SRE & biomedical terminology (~21 Neurons/call).",
    },
    CuratedTranslationPreset {
        id: "gemma4-deep",
        badge: "Literary",
        summary: "~355/day · Deep thinking",
        detail: "Gemma 4 26B-A4B (thinking enabled): deepest reasoning over irony, poetry, and nuanced prose (~12–25s, ~28 Neurons/call).",
    },
    CuratedTranslationPreset {
        id: "mistral",
        badge: "European",
        summary: "~960/day · 128K EU docs",
        detail: "Mistral Small 3.1 24B: steady quality for French, German, Spanish, and long-context technical documents (~10.4 Neurons/call).",
    },
];

fn default_openai_models() -> Vec<OpenAiModelInfo> {
    CURATED_OPENAI_PRESETS
        .iter()
        .map(|preset| OpenAiModelInfo {
            id: preset.id.to_string(),
            badge: Some(preset.badge.to_string()),
            description: Some(preset.detail.to_string()),
        })
        .collect()
}

struct SettingsUiState {
    provider_drafts: Vec<TranslationServiceConfig>,
    source_draft: Option<String>,
    target_draft: Option<String>,
    keychain_generation: u64,
    keychain_status: Vec<Option<bool>>,
    credentials_nonce: i32,
    translation_test_generation: u64,
    translation_models: Vec<OpenAiModelInfo>,
    system_probe: capabilities::SystemProbe,
    gnome_conflicts: Vec<(String, String)>,
    export_scope: ArchiveScope,
    export_include_sensitive: bool,
    general_sync_token: i32,
    translation_sync_token: i32,
    models: models::ModelUiState,
}

impl Default for SettingsUiState {
    fn default() -> Self {
        Self {
            provider_drafts: Vec::new(),
            source_draft: None,
            target_draft: None,
            keychain_generation: 0,
            keychain_status: Vec::new(),
            credentials_nonce: 0,
            translation_test_generation: 0,
            translation_models: default_openai_models(),
            system_probe: capabilities::SystemProbe::default(),
            gnome_conflicts: Vec::new(),
            export_scope: ArchiveScope::Full,
            export_include_sensitive: false,
            general_sync_token: 0,
            translation_sync_token: 0,
            models: models::ModelUiState::default(),
        }
    }
}

thread_local! {
    static SETTINGS_UI: RefCell<SettingsUiState> = RefCell::new(SettingsUiState::default());
}

pub(super) enum Message {
    Data(Result<String>),
    FileChosen(FileChoice, slint::Weak<AppWindow>, Result<Option<PathBuf>>),
    RefreshOcr(slint::Weak<AppWindow>),
    OcrChecked(slint::Weak<AppWindow>, OcrStatus),
    TesseractInstallFinished(slint::Weak<AppWindow>, std::result::Result<String, String>),
    ModelProgress(slint::Weak<AppWindow>, String, String),
    ModelFinished(
        slint::Weak<AppWindow>,
        String,
        std::result::Result<(), String>,
    ),
    Stats(Result<capabilities::StatsFields>),
    Credentials(usize, Result<String>),
    KeychainChecked(
        slint::Weak<AppWindow>,
        u64,
        usize,
        std::result::Result<bool, String>,
    ),
    TranslationTested(
        slint::Weak<AppWindow>,
        u64,
        std::result::Result<Vec<OpenAiModelInfo>, String>,
    ),
    OpenSettingsRefresh(slint::Weak<AppWindow>),
    SystemProbeReady(slint::Weak<AppWindow>, capabilities::SystemProbe),
    GnomeConflictsReady(slint::Weak<AppWindow>, Vec<(String, String)>),
    DiagnosticsReady(slint::Weak<AppWindow>, diagnostics::DiagnosticsReport),
    #[cfg(target_os = "linux")]
    GnomeHelper(Result<clippy_platform::gnome_extension::Status>),
    ShortcutsSaved(Result<()>),
    #[cfg(target_os = "linux")]
    PortalConfigured(Result<()>),
}

pub(super) fn namespace(identity: &DeploymentIdentity) -> String {
    match identity.channel {
        DistributionChannel::Production => secrets::KEYRING_SERVICE.to_owned(),
        DistributionChannel::Qa => {
            format!("{}.translation", identity.current_platform().application_id)
        }
    }
}

fn send(message: Message) {
    post(Event::Settings(message));
}

pub(super) fn theme_index(name: &str) -> i32 {
    THEMES.iter().position(|theme| *theme == name).unwrap_or(0) as i32
}

fn apply_theme(window: &AppWindow, theme: i32) {
    window.global::<ClippyTheme>().set_index(theme);
}

pub(super) fn connect_titlebar<T: ComponentHandle + 'static>(
    window: &T,
    contains: impl Fn(&T, f32, f32) -> bool + 'static,
) {
    connect_window_events(window, contains, |_, _| EventResult::Propagate);
}

pub(super) fn connect_window_frame<T: ComponentHandle + 'static>(
    window: &T,
    theme: ClippyTheme<'_>,
) {
    connect_window_frame_events(window, theme, |_, _| EventResult::Propagate);
}

pub(super) fn connect_window_frame_events<T: ComponentHandle + 'static>(
    window: &T,
    theme: ClippyTheme<'_>,
    intercept: impl FnMut(&T, &WindowEvent) -> EventResult + 'static,
) {
    let border = theme.get_window_resize_border();
    let height = theme.get_titlebar_height();
    let inset = theme.get_titlebar_drag_inset();
    connect_window_events(
        window,
        move |window, x, y| {
            let native = window.window();
            let width = native.size().to_logical(native.scale_factor()).width;
            x >= border && x < width - inset && y >= border && y < height
        },
        intercept,
    );
}

pub(super) fn connect_window_events<T: ComponentHandle + 'static>(
    window: &T,
    contains: impl Fn(&T, f32, f32) -> bool + 'static,
    mut intercept: impl FnMut(&T, &WindowEvent) -> EventResult + 'static,
) {
    let weak = window.as_weak();
    let mut cursor = None;
    window.window().on_winit_window_event(move |host, event| {
        let Some(window) = weak.upgrade() else {
            return EventResult::Propagate;
        };
        if matches!(intercept(&window, event), EventResult::PreventDefault) {
            return EventResult::PreventDefault;
        }
        match event {
            WindowEvent::CursorMoved { position, .. } => cursor = Some(*position),
            WindowEvent::CursorLeft { .. } => cursor = None,
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                if let Some(position) = cursor {
                    let position = position.to_logical::<f32>(f64::from(host.scale_factor()));
                    if contains(&window, position.x, position.y)
                        && host.with_winit_window(|window| window.drag_window().is_ok())
                            == Some(true)
                    {
                        // 窗口管理器接管拖动后可能吞掉释放事件。按下事件也不交给 Slint。
                        return EventResult::PreventDefault;
                    }
                }
            }
            _ => {}
        }
        EventResult::Propagate
    });
}

fn connect_app_inputs(window: &AppWindow) {
    let mut modifiers = ModifiersState::empty();
    connect_window_events(
        window,
        |window, x, y| window.get_show_settings() && window.invoke_titlebar_contains(x, y),
        move |window, event| {
            match event {
                WindowEvent::DroppedFile(path) if !window.get_show_settings() => {
                    post(Event::EditorOpenFile(window.as_weak(), path.clone()));
                    return EventResult::PreventDefault;
                }
                WindowEvent::ModifiersChanged(value) => modifiers = value.state(),
                WindowEvent::Focused(focused) => {
                    if !*focused {
                        // X11 已注册热键会临时接管键盘，录制仍由 Esc、切页和关闭结束。
                        modifiers = ModifiersState::empty();
                    }
                    post(Event::WindowFocused(window.as_weak(), *focused));
                }
                WindowEvent::KeyboardInput {
                    event,
                    is_synthetic,
                    ..
                } if window.get_recording_shortcut() != ShortcutField::None => {
                    if event.state == ElementState::Pressed && !event.repeat && !is_synthetic {
                        if let PhysicalKey::Code(key) = event.physical_key {
                            if key == KeyCode::Escape {
                                window.set_recording_shortcut(ShortcutField::None);
                            } else if let Some(chord) = shortcuts::recorded_shortcut(key, modifiers)
                            {
                                match window.get_recording_shortcut() {
                                    ShortcutField::Clipboard => {
                                        window.set_panel_shortcut_draft(chord.into())
                                    }
                                    ShortcutField::Pin => {
                                        window.set_pin_shortcut_draft(chord.into())
                                    }
                                    ShortcutField::Screenshot => {
                                        window.set_capture_shortcut_draft(chord.into())
                                    }
                                    ShortcutField::None => {
                                        unreachable!("Shortcut recording is active")
                                    }
                                }
                                window.set_recording_shortcut(ShortcutField::None);
                                refresh_shortcut_conflicts(window);
                            }
                        }
                    }
                    return EventResult::PreventDefault;
                }
                _ => {}
            }
            EventResult::Propagate
        },
    );
}

pub(super) fn choose_png(app: &mut App) -> Result<()> {
    file_dialog::start(app, FileChoice::OpenImage, "")
}

pub(super) fn connect(window: &AppWindow, config: &AppConfig, paths: &AppPaths) {
    init_ui_state(config);
    populate(window, config);
    models::sync_window(window, paths);
    let destination = format_translation_destination(config);
    window.set_translation_destination(destination.into());
    window.set_cloud_translation_available(super::vision::has_cloud_translation(config));
    let index = config
        .enabled_translation_services()
        .first()
        .and_then(|service| service.provider.parse::<TranslationProvider>().ok())
        .and_then(|provider| {
            TranslationProvider::all()
                .iter()
                .position(|item| *item == provider)
        })
        .unwrap_or(0);
    window.set_provider_index(index as i32);
    translation(window, config, index as i32).expect("设置页中的翻译服务索引有效");
    sync_translation_models_from_state(window);
    let caps = Capabilities::current();
    window.set_tmux_available(caps.supports_tmux);
    connect_app_inputs(window);
    if window.get_show_settings() {
        window.set_alternate_languages(ModelRc::new(VecModel::from(alternate_language_options(
            &config.preferred_languages,
        ))));
        let defaults = AppConfig::default();
        window.set_shortcut_defaults(ModelRc::new(VecModel::from(vec![
            SharedString::from(defaults.global_shortcut),
            defaults.pin_shortcut.into(),
            defaults.capture_shortcut.into(),
        ])));
        let wayland = caps.session == DesktopSession::Wayland;
        window.set_wayland_session(wayland);
        window.set_gnome_session(wayland && caps.gnome);
        #[cfg(target_os = "linux")]
        if window.get_wayland_session() && window.get_gnome_session() {
            gnome_helper::connect(window);
        }
        #[cfg(target_os = "linux")]
        if window.get_wayland_session() && !window.get_gnome_session() {
            window.on_configure_portal_shortcuts(|| {
                use_app(|app| {
                    if let Err(error) = app.configure_portal_shortcuts() {
                        app.set_settings_error(error.to_string());
                    }
                })
            });
        }
        let owner = window.as_weak();
        window.on_refresh_ocr_status(move || send(Message::RefreshOcr(owner.clone())));
        window.on_model_action(|action, model_id| {
            use_app(|app| {
                if let Err(error) = models::handle_action(app, action.as_str(), model_id.as_str()) {
                    app.set_settings_error(error.to_string());
                }
            })
        });
    }
    window.on_apply_general(|settings| {
        use_app(|app| {
            let result = app.apply_general(settings);
            app.settings_result(result);
        })
    });
    window.on_select_provider(|index| {
        use_app(|app| {
            let window = app.window.as_ref().expect("设置窗口已打开");
            window.set_provider_index(index);
            if let Err(error) = show_provider_draft(window, &app.config, index) {
                app.set_settings_error(error.to_string());
            } else {
                start_keychain_check(app, index);
            }
        })
    });
    let settings_window = window.as_weak();
    window.on_toggle_alternate_language(move |index| {
        let window = settings_window.upgrade().expect("设置窗口已打开");
        toggle_alternate_language(&window.get_alternate_languages(), index as usize);
    });
    window.on_apply_translation(|index, value| {
        use_app(|app| {
            if index < 0 {
                stash_provider_draft((-1 - index) as usize, &value);
                return;
            }
            let result = app.apply_translation(index, value);
            app.settings_result(result);
        })
    });
    window.on_test_translation_connection(|endpoint, api_key| {
        use_app(|app| {
            start_translation_test(app, endpoint.as_str(), api_key.as_str());
        })
    });
    window.on_store_credentials(|index, key, secret| {
        use_app(|app| {
            let result = app.write_credentials(index, Some((key.to_string(), secret.to_string())));
            match result {
                Ok(_) => app.clear_settings_error(),
                Err(error) => app.set_settings_error(error.to_string()),
            }
        })
    });
    window.on_delete_credentials(|index| {
        use_app(|app| {
            let result = app.write_credentials(index, None);
            match result {
                Ok(_) => app.clear_settings_error(),
                Err(error) => app.set_settings_error(error.to_string()),
            }
        })
    });
    window.on_forget_paste(|| {
        use_app(|app| {
            #[cfg(target_os = "linux")]
            {
                match app
                    .clipboard
                    .submit(super::clipboard::Request::ForgetPermission)
                {
                    Ok(()) => {
                        app.target = None;
                        app.set_busy(true);
                    }
                    Err(error) => app.set_settings_error(error.to_string()),
                }
            }
            #[cfg(not(target_os = "linux"))]
            app.set_settings_error(tr("Manage paste access in your system privacy settings."));
        })
    });
    window.on_set_autostart(|enabled| {
        use_app(|app| {
            let message = startup::set_enabled(app.identity, enabled).map(|_| {
                app.window
                    .as_ref()
                    .expect("设置窗口已打开")
                    .set_autostart(enabled);
                sync_overview(app);
                "Login startup updated".into()
            });
            app.settings_result(message);
        })
    });
    window.on_data_action(|action, path| {
        use_app(|app| {
            if let Err(error) = app.data_action(action, path.as_str()) {
                app.set_settings_error(error.to_string());
            }
        })
    });
    window.on_clear_clipboard_history(|| {
        use_app(|app| {
            if let Err(error) = app.clear_clipboard_history() {
                app.set_settings_error(error.to_string());
            }
        })
    });
    window.on_choose_path(|kind, path| {
        use_app(|app| {
            if let Err(error) = file_dialog::start(app, kind, path.as_str()) {
                app.set_settings_error(error.to_string());
            }
        })
    });
}

pub(super) fn show(window: &AppWindow, identity: &DeploymentIdentity) {
    match startup::enabled(identity) {
        Ok(enabled) => {
            window.set_autostart_available(true);
            window.set_autostart(enabled);
        }
        Err(_) => window.set_autostart_available(false),
    }
    send(Message::OpenSettingsRefresh(window.as_weak()));
}

fn init_ui_state(config: &AppConfig) {
    SETTINGS_UI.with(|state| {
        let mut s = state.borrow_mut();
        s.provider_drafts = merged_provider_drafts(config);
        s.source_draft = Some(config.translation_source_language.clone());
        s.target_draft = Some(config.translation_target_language.clone());
        if s.keychain_status.len() != TranslationProvider::all().len() {
            s.keychain_status = vec![None; TranslationProvider::all().len()];
        }
    });
}

fn merged_provider_drafts(config: &AppConfig) -> Vec<TranslationServiceConfig> {
    TranslationProvider::all()
        .into_iter()
        .map(|provider| {
            config
                .translation_services
                .iter()
                .find(|entry| entry.provider == provider.as_str())
                .cloned()
                .unwrap_or_else(|| TranslationServiceConfig::new(provider.as_str(), false))
        })
        .collect()
}

fn populate(window: &AppWindow, config: &AppConfig) {
    let theme = theme_index(&config.theme);
    let token = SETTINGS_UI.with(|state| {
        let mut s = state.borrow_mut();
        s.general_sync_token += 1;
        s.general_sync_token
    });
    window.set_general_settings(GeneralSettings {
        max_history: config.max_history.to_string().into(),
        panel_shortcut: config.global_shortcut.clone().into(),
        pin_shortcut: config.pin_shortcut.clone().into(),
        capture_shortcut: config.capture_shortcut.clone().into(),
        theme,
        language: locale::preference_index(&config.language),
        save_directory: config.screenshot_save_dir.clone().into(),
        filename_template: config.screenshot_filename_template.clone().into(),
        ocr_enabled: config.ocr_enabled,
        ocr_result_mode: i32::from(config.ocr_result_mode == "clipboard"),
        save_scope: 0,
        sync_token: token,
    });
    apply_theme(window, theme);
}

#[cfg(target_os = "linux")]
pub(super) fn portal_shortcut_view(
    bindings: Option<platform_shortcuts::PortalBindings>,
) -> crate::PortalShortcutView {
    let Some(bindings) = bindings else {
        return crate::PortalShortcutView {
            detail: "Global shortcuts are unavailable on this desktop.".into(),
            ..Default::default()
        };
    };
    let configurable = bindings.version >= 2;
    crate::PortalShortcutView {
        available: true,
        configurable,
        detail: if configurable {
            "Managed by your desktop."
        } else {
            "Change these shortcuts in your desktop settings."
        }
        .into(),
        open: bindings.open.into(),
        pin: bindings.pin.into(),
        capture: bindings.capture.into(),
    }
}

#[cfg(target_os = "linux")]
pub(super) fn show_portal_shortcuts(window: &AppWindow, view: &crate::PortalShortcutView) {
    window.set_portal_shortcuts(crate::PortalShortcutView {
        detail: tr(view.detail.as_str()).into(),
        ..view.clone()
    });
}

fn provider(index: i32) -> Result<TranslationProvider> {
    TranslationProvider::all()
        .get(index as usize)
        .copied()
        .context(tr("Select a translation provider"))
}

fn stash_provider_draft(index: usize, value: &TranslationSettings) {
    SETTINGS_UI.with(|state| {
        let mut s = state.borrow_mut();
        if let Some(entry) = s.provider_drafts.get_mut(index) {
            entry.enabled = value.enabled;
            entry.endpoint = value.endpoint.to_string();
            entry.model = value.model.to_string();
        }
        s.source_draft = Some(value.source.to_string());
        s.target_draft = Some(value.target.to_string());
    });
}

fn provider_display_name(provider: TranslationProvider) -> &'static str {
    match provider {
        TranslationProvider::LocalOffline => tr("Local Offline (CTranslate2)"),
        TranslationProvider::OpenAiCompatible => tr("OpenAI-compatible"),
    }
}

fn destination_summary(services: &[TranslationServiceConfig]) -> String {
    let enabled: Vec<String> = services
        .iter()
        .filter(|entry| entry.enabled)
        .map(|entry| {
            let name = entry
                .provider
                .parse::<TranslationProvider>()
                .map(provider_display_name)
                .unwrap_or(entry.provider.as_str());
            if entry.endpoint.trim().is_empty() {
                name.to_string()
            } else {
                format!(
                    "{name} ({})",
                    redact_endpoint_for_display(entry.endpoint.trim())
                )
            }
        })
        .collect();
    if enabled.is_empty() {
        tr("No translation service enabled").to_string()
    } else {
        message("Active translation providers: {0}", &[&enabled.join(", ")])
    }
}

fn keychain_status_text(
    _provider: TranslationProvider,
    known: Option<bool>,
) -> (SharedString, bool, bool) {
    match known {
        None => ("".into(), false, true),
        Some(true) => (tr("Stored in system keychain").into(), true, false),
        Some(false) => (tr("No credentials stored").into(), false, false),
    }
}

fn show_provider_draft(window: &AppWindow, config: &AppConfig, index: i32) -> Result<()> {
    let provider = provider(index)?;
    let idx = index as usize;
    let (entry, source, target, known, summary, token, cred_nonce) = SETTINGS_UI.with(|state| {
        let mut s = state.borrow_mut();
        if s.provider_drafts.is_empty() {
            s.provider_drafts = merged_provider_drafts(config);
        }
        let entry = s
            .provider_drafts
            .get(idx)
            .cloned()
            .unwrap_or_else(|| TranslationServiceConfig::new(provider.as_str(), false));
        let source = s
            .source_draft
            .clone()
            .unwrap_or_else(|| config.translation_source_language.clone());
        let target = s
            .target_draft
            .clone()
            .unwrap_or_else(|| config.translation_target_language.clone());
        let known = s.keychain_status.get(idx).copied().flatten();
        let summary = destination_summary(&config.translation_services);
        s.translation_sync_token += 1;
        (
            entry,
            source,
            target,
            known,
            summary,
            s.translation_sync_token,
            s.credentials_nonce,
        )
    });
    let (credentials_status, has_credentials, credentials_checking) =
        keychain_status_text(provider, known);
    window.set_translation_settings(TranslationSettings {
        enabled: entry.enabled,
        endpoint: entry.endpoint.into(),
        model: entry.model.into(),
        source: source.into(),
        target: target.into(),
        has_credentials,
        credentials_checking,
        credentials_status,
        destination_summary: summary.into(),
        sync_token: token,
        credentials_nonce: cred_nonce,
    });
    Ok(())
}

fn refresh_translation_keychain_view(
    window: &AppWindow,
    config: &AppConfig,
    idx: usize,
    clear_inputs: bool,
) {
    let Ok(provider) = provider(idx as i32) else {
        return;
    };
    let (known, summary, cred_nonce) = SETTINGS_UI.with(|state| {
        let mut s = state.borrow_mut();
        if clear_inputs {
            s.credentials_nonce += 1;
        }
        (
            s.keychain_status.get(idx).copied().flatten(),
            destination_summary(&config.translation_services),
            s.credentials_nonce,
        )
    });
    let (credentials_status, has_credentials, credentials_checking) =
        keychain_status_text(provider, known);
    let mut current = window.get_translation_settings();
    current.has_credentials = has_credentials;
    current.credentials_checking = credentials_checking;
    current.credentials_status = credentials_status;
    current.destination_summary = summary.into();
    current.credentials_nonce = cred_nonce;
    window.set_translation_settings(current);
}

pub(super) fn format_translation_destination(config: &AppConfig) -> String {
    let local_enabled = config.translation_services.iter().any(|service| {
        service.enabled && service.provider == TranslationProvider::LocalOffline.as_str()
    });
    let cloud_service = config.translation_services.iter().find(|service| {
        service.enabled
            && service.provider == TranslationProvider::OpenAiCompatible.as_str()
            && !service.endpoint.trim().is_empty()
    });
    match (local_enabled, cloud_service) {
        (true, Some(cloud)) => {
            let model = effective_cloud_model(cloud);
            if model.is_empty() {
                message(
                    "Local Offline → {0}",
                    &[&provider_display_name(
                        TranslationProvider::OpenAiCompatible,
                    )],
                )
            } else {
                message("Local Offline → Cloud ({0})", &[&model])
            }
        }
        (true, None) => provider_display_name(TranslationProvider::LocalOffline).to_string(),
        (false, _) => {
            let Some(service) = config.enabled_translation_services().into_iter().next() else {
                return String::new();
            };
            let provider_name = service
                .provider
                .parse::<TranslationProvider>()
                .map(provider_display_name)
                .unwrap_or(service.provider.as_str());
            if service.provider == TranslationProvider::OpenAiCompatible.as_str() {
                let model = effective_cloud_model(service);
                if !model.is_empty() {
                    return format!("{provider_name} · {model}");
                }
            }
            provider_name.to_string()
        }
    }
}

fn effective_cloud_model(service: &TranslationServiceConfig) -> &str {
    let model = service.model.trim();
    if !model.is_empty() {
        model
    } else if is_workers_dev_endpoint(&service.endpoint)
        || parse_legacy_token_endpoint(&service.endpoint).is_some()
    {
        "gemma4"
    } else {
        ""
    }
}

fn canonicalize_service_order(drafts: &mut [TranslationServiceConfig]) {
    // 始终保持本地离线为第一顺位、云端为第二顺位，保证双引擎时默认先用本地、再按需切换云端。
    drafts.sort_by_key(|entry| {
        usize::from(entry.provider != TranslationProvider::LocalOffline.as_str())
    });
}

fn truncate_summary(text: &str, max_chars: usize) -> String {
    let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        return String::new();
    }
    let mut chars = clean.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

fn build_translation_model_presets(models: &[OpenAiModelInfo]) -> Vec<TranslationModelPreset> {
    models
        .iter()
        .take(12)
        .map(|entry| {
            if let Some(curated) = CURATED_OPENAI_PRESETS
                .iter()
                .find(|preset| preset.id == entry.id)
            {
                TranslationModelPreset {
                    id: entry.id.as_str().into(),
                    badge: tr(curated.badge).into(),
                    summary: tr(curated.summary).into(),
                    detail: tr(curated.detail).into(),
                }
            } else {
                let badge = entry
                    .badge
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(tr)
                    .unwrap_or_else(|| tr("Custom"));
                let detail = entry
                    .description
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or_default();
                let summary = truncate_summary(detail, 34);
                TranslationModelPreset {
                    id: entry.id.as_str().into(),
                    badge: badge.into(),
                    summary: summary.into(),
                    detail: detail.into(),
                }
            }
        })
        .collect()
}

fn sync_translation_models(window: &AppWindow, models: &[OpenAiModelInfo]) {
    let items = build_translation_model_presets(models);
    window.set_translation_models(ModelRc::new(VecModel::from(items)));
}

fn sync_translation_models_from_state(window: &AppWindow) {
    let models = SETTINGS_UI.with(|state| state.borrow().translation_models.clone());
    sync_translation_models(window, &models);
}

fn start_translation_test(app: &App, endpoint: &str, api_key_draft: &str) {
    let Some(window) = &app.window else {
        return;
    };
    let endpoint = endpoint.trim().to_owned();
    let api_key_draft = api_key_draft.trim().to_owned();
    let owner = window.as_weak();
    let gen = SETTINGS_UI.with(|state| {
        let mut s = state.borrow_mut();
        s.translation_test_generation += 1;
        s.translation_test_generation
    });
    let ns = namespace(app.identity);
    window.set_translation_testing(true);
    window.set_translation_test_tone(2);
    window.set_translation_test_status(tr("Testing connection…").into());

    if let Err(error) = thread::Builder::new()
        .name("clippy-translation-test".into())
        .spawn(move || {
            let result = (|| -> std::result::Result<Vec<OpenAiModelInfo>, TranslationError> {
                let (clean_endpoint, legacy_token) = match parse_legacy_token_endpoint(&endpoint) {
                    Some((clean, token)) => (clean, Some(token)),
                    None => (endpoint.clone(), None),
                };
                validate_endpoint(&clean_endpoint)?;
                let credentials = if !api_key_draft.is_empty() {
                    ProviderCredentials::new(Some(api_key_draft), None)
                } else if let Some(token) = legacy_token {
                    ProviderCredentials::new(Some(token), None)
                } else {
                    match secrets::get_credentials_in(&ns, TranslationProvider::OpenAiCompatible) {
                        Ok(creds) => creds,
                        Err(TranslationError::KeyringUnavailable)
                            if endpoint_allows_anonymous_auth(&clean_endpoint) =>
                        {
                            ProviderCredentials::default()
                        }
                        Err(err) => return Err(err),
                    }
                };
                fetch_openai_model_catalog(&clean_endpoint, &credentials)
            })()
            .map_err(|err| err.to_string());
            send(Message::TranslationTested(owner, gen, result));
        })
    {
        window.set_translation_testing(false);
        window.set_translation_test_tone(3);
        window.set_translation_test_status(error.to_string().into());
    }
}

fn start_keychain_check(app: &App, index: i32) {
    let Ok(prov) = provider(index) else {
        return;
    };
    if !prov.requires_credentials() {
        return;
    }
    let Some(window) = &app.window else {
        return;
    };
    let owner = window.as_weak();
    let idx = index as usize;
    let gen = SETTINGS_UI.with(|state| {
        let mut s = state.borrow_mut();
        s.keychain_generation += 1;
        s.keychain_generation
    });
    let ns = namespace(app.identity);
    let mut current = window.get_translation_settings();
    current.credentials_checking = true;
    window.set_translation_settings(current.clone());
    if let Err(error) = thread::Builder::new()
        .name("clippy-keychain-probe".into())
        .spawn(move || {
            let result = secrets::get_credentials_in(&ns, prov)
                .map(|creds| creds.complete_for(prov))
                .map_err(|e| e.to_string());
            send(Message::KeychainChecked(owner, gen, idx, result));
        })
    {
        current.credentials_checking = false;
        current.credentials_status = error.to_string().into();
        window.set_translation_settings(current);
    }
}

fn translation(window: &AppWindow, config: &AppConfig, index: i32) -> Result<()> {
    init_ui_state(config);
    show_provider_draft(window, config, index)
}

fn alternate_language_options(preferred: &[String]) -> Vec<AlternateLanguage> {
    let mut options: Vec<_> = ["en", "zh", "ja", "ko", "es", "fr", "de"]
        .into_iter()
        .map(|code| AlternateLanguage {
            code: code.into(),
            priority: 0,
        })
        .collect();
    let mut priority = 1;
    for code in preferred {
        if let Some(option) = options
            .iter_mut()
            .find(|option| option.code.as_str() == code)
        {
            if option.priority != 0 {
                continue;
            }
            option.priority = priority;
        } else {
            options.push(AlternateLanguage {
                code: code.as_str().into(),
                priority,
            });
        }
        priority += 1;
    }
    options
}

fn toggle_alternate_language(options: &ModelRc<AlternateLanguage>, index: usize) {
    let mut selected = options.row_data(index).expect("备选语言来自设置页");
    if selected.priority == 0 {
        selected.priority = options
            .iter()
            .map(|option| option.priority)
            .max()
            .unwrap_or(0)
            + 1;
    } else {
        for (row, mut option) in options.iter().enumerate() {
            if option.priority > selected.priority {
                option.priority -= 1;
                options.set_row_data(row, option);
            }
        }
        selected.priority = 0;
    }
    options.set_row_data(index, selected);
}

fn selected_alternate_languages(options: &ModelRc<AlternateLanguage>) -> Vec<String> {
    let mut selected: Vec<_> = options
        .iter()
        .filter(|option| option.priority > 0)
        .collect();
    selected.sort_unstable_by_key(|option| option.priority);
    selected
        .into_iter()
        .map(|option| option.code.to_string())
        .collect()
}

fn language(value: &str, optional: bool) -> Result<String> {
    let value = value.trim();
    if optional && value.is_empty() {
        return Ok("auto".into());
    }
    ensure!(
        !value.is_empty()
            && value.len() <= 24
            && value
                .split('-')
                .all(|part| !part.is_empty()
                    && part.bytes().all(|byte| byte.is_ascii_alphanumeric())),
        tr("Enter a language code such as en or zh-Hans").to_owned()
    );
    ensure!(
        optional || !value.eq_ignore_ascii_case("auto"),
        tr("Select a target language").to_owned()
    );
    Ok(value.to_owned())
}

fn refresh_shortcut_conflicts(window: &AppWindow) {
    let panel = window.get_panel_shortcut_draft();
    let pin = window.get_pin_shortcut_draft();
    let capture = window.get_capture_shortcut_draft();
    let internal =
        shortcuts::detect_internal_conflicts(panel.as_str(), pin.as_str(), capture.as_str());
    let [p_c, pin_c, cap_c] = SETTINGS_UI.with(|state| {
        let bindings = &state.borrow().gnome_conflicts;
        let resolve = |i: usize, chord: &str| {
            if !internal[i].is_empty() {
                internal[i].clone()
            } else {
                shortcuts::match_system_conflict(chord, bindings)
            }
        };
        [
            resolve(0, panel.as_str()),
            resolve(1, pin.as_str()),
            resolve(2, capture.as_str()),
        ]
    });
    let mut view = window.get_update_view();
    view.overview.panel_conflict = p_c.into();
    view.overview.pin_conflict = pin_c.into();
    view.overview.capture_conflict = cap_c.into();
    window.set_update_view(view);
}

pub(super) fn sync_overview(app: &App) {
    let Some(window) = &app.window else {
        return;
    };
    let ocr = window.get_ocr_status();
    let gnome = window.get_gnome_helper();
    let autostart_available = window.get_autostart_available();
    let autostart_enabled = window.get_autostart();
    let mut view = window.get_update_view();
    view.overview = SETTINGS_UI.with(|state| {
        let s = state.borrow();
        capabilities::build_overview(
            view.overview.clone(),
            &app.config,
            autostart_available,
            autostart_enabled,
            &ocr,
            &gnome,
            &s.system_probe,
            app.paste_permission,
            app.shortcut_status.as_str(),
        )
    });
    window.set_update_view(view);
}

impl App {
    pub(super) fn set_settings_error(&mut self, message: impl Into<slint::SharedString>) {
        let text: slint::SharedString = message.into();
        let localized: slint::SharedString = if text.is_empty() {
            Default::default()
        } else {
            tr(text.as_str()).into()
        };
        self.action_status = localized.clone();
        if let Some(window) = &self.window {
            if window.get_show_settings() {
                window.set_settings_error(localized);
            } else {
                window.set_action_status(localized);
            }
        }
    }

    pub(super) fn clear_settings_error(&mut self) {
        self.action_status = Default::default();
        if let Some(window) = &self.window {
            window.set_settings_error(Default::default());
            window.set_action_status(Default::default());
        }
    }

    pub(super) fn settings_result(&mut self, result: Result<String>) {
        match result {
            Ok(_) => self.clear_settings_error(),
            Err(error) => self.set_settings_error(error.to_string()),
        }
    }

    fn apply_general(&mut self, value: GeneralSettings) -> Result<String> {
        let save_general = value.save_scope == 0 || value.save_scope == 1;
        let save_screenshot = value.save_scope == 0 || value.save_scope == 2;
        let (max_history, theme, language) =
            match resolve_general_fields(&self.config, &value, save_general) {
                Ok(fields) => {
                    if save_general {
                        set_history_error(self.window.as_ref(), "");
                    }
                    fields
                }
                Err((history_err, error)) => {
                    if let Some(msg) = history_err {
                        set_history_error(self.window.as_ref(), msg);
                    }
                    return Err(error);
                }
            };
        let backend = platform_shortcuts::backend();
        let portal = backend == platform_shortcuts::Backend::Portal;
        let (panel, pin, capture) = if portal {
            (
                &*self.config.global_shortcut,
                &*self.config.pin_shortcut,
                &*self.config.capture_shortcut,
            )
        } else {
            (
                if save_general {
                    value.panel_shortcut.trim()
                } else {
                    &*self.config.global_shortcut
                },
                if save_general {
                    value.pin_shortcut.trim()
                } else {
                    &*self.config.pin_shortcut
                },
                if save_screenshot {
                    value.capture_shortcut.trim()
                } else {
                    &*self.config.capture_shortcut
                },
            )
        };
        let shortcuts = (!portal)
            .then(|| platform_shortcuts::validate(panel, pin, capture))
            .transpose()?;
        let shortcuts_changed = self.config.global_shortcut != panel
            || self.config.pin_shortcut != pin
            || self.config.capture_shortcut != capture;
        let rebind_needed = !portal && (shortcuts_changed || !self.shortcut_status.is_empty());

        let next = merge_general_config(
            &self.config,
            &value,
            save_general,
            save_screenshot,
            (max_history, theme, language),
            [panel, pin, capture],
        );
        if rebind_needed {
            let shortcuts = shortcuts.expect("只有本地管理的快捷键可以编辑");
            ensure!(
                self.settings_save_pending.is_none(),
                tr("Wait for the shortcut save to finish").to_owned()
            );
            let path = self.paths.config_file.clone();
            let config = next.clone();
            let rebind = self
                .shortcuts
                .as_mut()
                .context(if backend == platform_shortcuts::Backend::Gnome {
                    tr("GNOME global shortcuts are unavailable").to_owned()
                } else {
                    tr("Global shortcuts are unavailable on this desktop").to_owned()
                })?
                .rebind(
                    shortcuts,
                    move || Self::write_config(&path, &config),
                    |result| send(Message::ShortcutsSaved(result)),
                )?;
            if rebind == platform_shortcuts::Rebind::Pending {
                self.settings_save_pending = Some(Box::new(next));
                if let Some(window) = &self.window {
                    window.set_settings_save_pending(true);
                }
                return Ok("Applying shortcuts…".into());
            }
            self.handle(Event::ShortcutStatus(platform_shortcuts::Status::Message(
                String::new(),
            )));
        } else {
            self.save_config(&next)?;
        }
        self.apply_saved_general(next);
        Ok("Settings saved".into())
    }

    #[cfg(target_os = "linux")]
    fn configure_portal_shortcuts(&self) -> Result<()> {
        ensure!(
            self.portal_shortcuts.configurable,
            tr("Open your desktop settings to manage shortcuts")
        );
        self.shortcuts
            .as_ref()
            .context(tr("The desktop shortcut service is unavailable"))?
            .configure_portal(|result| send(Message::PortalConfigured(result)))
    }

    fn apply_saved_general(&mut self, next: AppConfig) {
        let language_changed = next.language != self.config.language;
        let ocr_changed = next.ocr_enabled != self.config.ocr_enabled;
        if language_changed {
            self.recordings.remember_audio();
            locale::apply(&next.language);
            super::preview_document::trim_cache();
            self.launcher.refresh_language();
            self.recordings.refresh_language();
            self.pins.refresh_language();
            self.codec.refresh_language();
            self.tools.refresh_language();
            #[cfg(target_os = "linux")]
            if let Some(window) = &self.window {
                show_portal_shortcuts(window, &self.portal_shortcuts);
            }
            if let Some(editor) = self.editor.as_ref() {
                editor.refresh_language();
            }
        }
        self.clipboard.set_limit(next.max_history);
        self.pins
            .set_editable_save_available(next.storage_mode != "memory");
        self.pins.set_ocr_enabled(next.ocr_enabled);
        if let Some(editor) = self.editor.as_ref() {
            editor.set_ocr_enabled(next.ocr_enabled);
        }
        self.launcher.set_ocr_enabled(next.ocr_enabled);
        self.config = next;
        self.sync_open_window_themes(theme_index(&self.config.theme));
        if let Some(owner) = self.window.as_ref().map(ComponentHandle::as_weak) {
            #[cfg(target_os = "linux")]
            let mut refresh_gnome_helper = false;
            if let Some(window) = owner.upgrade() {
                let active_provider = window.get_provider_index();
                populate(&window, &self.config);
                refresh_shortcut_conflicts(&window);
                if language_changed {
                    models::sync_window(&window, &self.paths);
                    sync_translation_models_from_state(&window);
                    window.set_translation_destination(
                        format_translation_destination(&self.config).into(),
                    );
                    window.set_cloud_translation_available(super::vision::has_cloud_translation(
                        &self.config,
                    ));
                    let _ = show_provider_draft(&window, &self.config, active_provider);
                    self.update.show(&window, self.identity);
                    #[cfg(target_os = "linux")]
                    if window.get_wayland_session() && window.get_gnome_session() {
                        refresh_gnome_helper = true;
                    }
                }
            }
            #[cfg(target_os = "linux")]
            if refresh_gnome_helper {
                // 直接调用内部请求入口，避免在 APP.borrow_mut() 作用域内同步触发 invoke 导致 RefCell 重入 panic。
                gnome_helper::request(self, crate::GnomeHelperAction::Refresh);
            }
            if language_changed || ocr_changed {
                ocr_status::refresh(self, owner);
            }
            if language_changed {
                let _ = self.data_action(0, "");
            }
        }
        sync_overview(self);
    }

    fn apply_translation(&mut self, index: i32, value: TranslationSettings) -> Result<String> {
        let _provider = provider(index)?;
        let source = language(value.source.as_str(), true)?;
        let target = language(value.target.as_str(), false)?;
        let mut endpoint_input = value.endpoint.trim().to_owned();
        let mut migrated_token: Option<String> = None;
        if _provider == TranslationProvider::OpenAiCompatible {
            if let Some((clean_url, token)) = parse_legacy_token_endpoint(&endpoint_input) {
                let ns = namespace(self.identity);
                secrets::set_credentials_in(
                    &ns,
                    TranslationProvider::OpenAiCompatible,
                    &token,
                    None,
                )
                .context(tr(
                    "Could not save the legacy endpoint token to the system keychain",
                ))?;
                endpoint_input = clean_url;
                migrated_token = Some(token);
            }
        }
        let mut drafts = SETTINGS_UI.with(|state| {
            let mut s = state.borrow_mut();
            if s.provider_drafts.is_empty() {
                s.provider_drafts = merged_provider_drafts(&self.config);
            }
            if let Some(entry) = s.provider_drafts.get_mut(index as usize) {
                entry.enabled = value.enabled;
                entry.endpoint = endpoint_input.clone();
                entry.model = value.model.trim().into();
            }
            if migrated_token.is_some() {
                if let Some(slot) = s.keychain_status.get_mut(index as usize) {
                    *slot = Some(true);
                }
            }
            s.source_draft = Some(source.clone());
            s.target_draft = Some(target.clone());
            s.provider_drafts.clone()
        });
        validate_and_normalize_services(&mut drafts)?;
        canonicalize_service_order(&mut drafts);

        let mut next = self.config.clone();
        next.translation_services = drafts;
        next.translation_source_language = source;
        next.translation_target_language = target;
        let window = self.window.as_ref().expect("设置窗口已打开");
        next.preferred_languages = selected_alternate_languages(&window.get_alternate_languages());
        let languages_changed = self.config.translation_source_language
            != next.translation_source_language
            || self.config.translation_target_language != next.translation_target_language
            || self.config.preferred_languages != next.preferred_languages;
        self.save_config(&next)?;
        self.config = next;
        let destination = format_translation_destination(&self.config);
        window.set_translation_destination(destination.into());
        window.set_cloud_translation_available(super::vision::has_cloud_translation(&self.config));
        self.vision
            .sync_translation_config(&self.config, languages_changed);
        self.preview
            .sync_translation_config(self.window.as_ref(), &self.config, languages_changed);
        self.tools
            .sync_translation_config(&self.config, languages_changed);
        translation(window, &self.config, index)?;
        Ok("Translation settings saved".into())
    }

    fn write_credentials(
        &mut self,
        index: i32,
        credentials: Option<(String, String)>,
    ) -> Result<()> {
        ensure!(!self.busy, "Wait for the current operation");
        let provider = provider(index)?;
        validate_credentials_input(provider, &credentials)?;
        let namespace = namespace(self.identity);
        let idx = index as usize;
        thread::Builder::new()
            .name("clippy-keychain".into())
            .spawn(move || {
                let result = match credentials {
                    Some((key, secret)) => {
                        let secret_arg = (!secret.trim().is_empty()).then_some(secret.trim());
                        secrets::set_credentials_in(&namespace, provider, key.trim(), secret_arg)
                            .map(|()| "Credentials saved to the system keychain".into())
                    }
                    None => secrets::delete_credentials_in(&namespace, provider)
                        .map(|()| "Stored credentials removed".into()),
                };
                send(Message::Credentials(idx, result.map_err(Into::into)));
            })?;
        self.set_busy(true);
        Ok(())
    }

    fn clear_clipboard_history(&mut self) -> Result<()> {
        ensure!(!self.busy, tr("Wait for the current operation"));
        self.storage
            .client()
            .execute(clippy_storage::StorageEngine::clear_history, |result| {
                send(Message::Data(
                    result
                        .map(|()| "Clipboard history cleared".into())
                        .map_err(Into::into),
                ));
            })?;
        self.set_busy(true);
        Ok(())
    }

    fn data_action(&mut self, action: i32, path: &str) -> Result<()> {
        let client = self.storage.client();
        match action {
            0 => client.execute(
                |storage| storage.get_stats(),
                |result| {
                    send(Message::Stats(
                        result
                            .map(|stats| capabilities::format_stats_fields(&stats))
                            .map_err(Into::into),
                    ));
                },
            )?,
            1 | 2 => {
                ensure!(
                    !self.busy && self.archive_export.is_none(),
                    tr("Wait for the current operation")
                );
                let (parsed_scope, parsed_sensitive, raw_path) = if action == 1 {
                    shortcuts::parse_export_payload(path)
                } else {
                    (ArchiveScope::Full, false, path)
                };
                let (scope, include_sensitive) =
                    if action == 1 && path.starts_with("clippy-export:") {
                        (parsed_scope, parsed_sensitive)
                    } else {
                        SETTINGS_UI.with(|state| {
                            let s = state.borrow();
                            (s.export_scope, s.export_include_sensitive)
                        })
                    };
                let path = expand_user_path(raw_path.trim());
                ensure!(
                    path.is_absolute() && path.to_string_lossy().ends_with(".clippy.zip"),
                    tr("Enter an absolute .clippy.zip path")
                );
                if action == 1 {
                    let (ready, snapshot) = mpsc::sync_channel(1);
                    client.execute(
                        move |storage| storage.export_archive_snapshot(scope, include_sensitive),
                        move |result| {
                            // SQLite 只交付快照，大归档的校验和 I/O 不能挡住新入库。
                            let _ = ready.try_send(result);
                        },
                    )?;
                    self.archive_export = Some(
                        thread::Builder::new()
                            .name("clippy-archive-export".into())
                            .spawn(move || {
                                let result = snapshot
                                    .recv()
                                    .context(tr("Archive snapshot unavailable"))
                                    .and_then(|result| result.map_err(Into::into))
                                    .and_then(|snapshot| {
                                        write_new_archive(&path, &snapshot)
                                            .map_err(anyhow::Error::msg)
                                    })
                                    .map(|archive| {
                                        message(
                                            "Exported {0} clips and {1} pins to {2}",
                                            &[&archive.clips, &archive.workspaces, &archive.path],
                                        )
                                    });
                                send(Message::Data(result));
                            })?,
                    );
                } else {
                    thread::Builder::new().name("clippy-archive-import".into()).spawn(move || {
                        let queued = read_archive(&path).map_err(anyhow::Error::msg).and_then(|snapshot| {
                            client.execute(move |storage| storage.import_archive_snapshot(&snapshot), |result| {
                                send(Message::Data(result.map(|summary| message(
                                    "Imported {0} clips and {1} pins · {2} clips merged",
                                    &[&summary.clips_added, &summary.workspaces_added, &summary.clips_merged],
                                )).map_err(Into::into)));
                            }).map_err(Into::into)
                        });
                        if let Err(error) = queued { send(Message::Data(Err(error))); }
                    })?;
                }
                self.set_busy(true);
            }
            #[cfg(target_os = "linux")]
            3 => self.capture_tmux()?,
            4 => self.start_diagnostics(),
            5 => self.apply_theme_immediate(path)?,
            7 => self.start_install_tesseract(),
            8 => self.refresh_ocr_candidate(path),
            9 => self.clear_translation_history()?,
            12 => self.handle_diagnostics_action(path)?,
            13 => {
                let url = path.trim();
                if !url.is_empty() {
                    ensure!(
                        super::preview_document::is_safe_https_url(url),
                        tr("Blocked non-HTTPS external link").to_owned()
                    );
                    open::that_detached(url).map_err(|e| {
                        anyhow::anyhow!(message("Could not open release page: {0}", &[&e]))
                    })?;
                }
            }
            14 => {
                if let Some((scope_str, sens_str)) = path.split_once('|') {
                    let scope = match scope_str {
                        "favorites" => ArchiveScope::Favorites,
                        "pin_workspace" => ArchiveScope::PinWorkspace,
                        _ => ArchiveScope::Full,
                    };
                    let inc = sens_str == "1";
                    SETTINGS_UI.with(|state| {
                        let mut s = state.borrow_mut();
                        s.export_scope = scope;
                        s.export_include_sensitive = inc;
                    });
                }
            }
            15 => sync_overview(self),
            16 if !path.is_empty() => {
                if let Some(window) = &self.window {
                    self.clipboard.submit_from(
                        super::clipboard::Request::WriteText {
                            text: path.to_owned(),
                            finish: Box::new(|result| {
                                let status = result.map_or_else(
                                    |error| error.to_string(),
                                    |()| tr("Copied").into(),
                                );
                                post(Event::ClipboardStatus(status));
                            }),
                        },
                        window.window(),
                    )?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn apply_theme_immediate(&mut self, payload: &str) -> Result<()> {
        let index = payload
            .trim()
            .parse::<i32>()
            .context(tr("Select a theme"))?;
        let theme = THEMES.get(index as usize).context(tr("Select a theme"))?;
        if let Some(window) = &self.window {
            apply_theme(window, index);
        }
        self.sync_open_window_themes(index);
        let next = AppConfig {
            theme: (*theme).into(),
            ..self.config.clone()
        };
        self.save_config(&next)?;
        self.config = next;
        Ok(())
    }

    fn refresh_ocr_candidate(&mut self, draft: &str) {
        if let Some(window) = &self.window {
            let owner = window.as_weak();
            ocr_status::refresh_for_candidate(self, owner, Some(draft));
        }
    }

    fn start_install_tesseract(&mut self) {
        if self.busy {
            self.set_settings_error(tr("Wait for the current operation"));
            return;
        }
        if let Some(window) = &self.window {
            let owner = window.as_weak();
            self.set_busy(true);
            ocr_status::install_tesseract(owner);
        }
    }

    fn clear_translation_history(&mut self) -> Result<()> {
        ensure!(!self.busy, tr("Wait for the current operation"));
        self.storage.client().execute(
            clippy_storage::StorageEngine::clear_translation_history,
            |result| {
                send(Message::Data(
                    result
                        .map(|()| tr("Translation history cleared").to_string())
                        .map_err(Into::into),
                ));
            },
        )?;
        self.set_busy(true);
        Ok(())
    }

    fn start_diagnostics(&mut self) {
        let Some(window) = &self.window else {
            return;
        };
        let mut view = window.get_update_view();
        if view.overview.diagnostics_busy {
            return;
        }
        view.overview.diagnostics_busy = true;
        window.set_update_view(view);
        let owner = window.as_weak();
        let identity = self.identity;
        let paths = self.paths.clone();
        let config = self.config.clone();
        #[cfg(target_os = "linux")]
        let gnome_helper = window.get_gnome_helper();
        let ocr_status = window.get_ocr_status();
        let build_label = window.get_build_label().to_string();
        if let Err(error) = thread::Builder::new()
            .name("clippy-diagnostics".into())
            .spawn(move || {
                let report = diagnostics::collect_report(
                    identity,
                    &paths,
                    &config,
                    #[cfg(target_os = "linux")]
                    &gnome_helper,
                    &ocr_status,
                    &build_label,
                );
                send(Message::DiagnosticsReady(owner, report));
            })
        {
            let mut view = window.get_update_view();
            view.overview.diagnostics_busy = false;
            window.set_update_view(view);
            self.set_settings_error(error.to_string());
        }
    }

    fn handle_diagnostics_action(&mut self, action: &str) -> Result<()> {
        match action.trim() {
            "copy" => {
                let Some(window) = &self.window else {
                    return Ok(());
                };
                let report = window
                    .get_update_view()
                    .overview
                    .diagnostics_report
                    .to_string();
                if report.trim().is_empty() {
                    return Ok(());
                }
                self.clipboard
                    .submit(super::clipboard::Request::WriteText {
                        text: report,
                        finish: Box::new(|result| {
                            send(Message::Data(
                                result.map(|()| tr("Diagnostics copied to clipboard").to_string()),
                            ));
                        }),
                    })?;
            }
            "issue" => {
                open::that_detached(diagnostics::CAPTURE_ISSUE_URL).map_err(|e| {
                    anyhow::anyhow!(message("Could not open issue page: {0}", &[&e]))
                })?;
            }
            _ => self.start_diagnostics(),
        }
        Ok(())
    }

    fn handle_open_settings_refresh(&mut self, owner: slint::Weak<AppWindow>) {
        init_ui_state(&self.config);
        if let Some(window) = owner.upgrade() {
            models::sync_window(&window, &self.paths);
            sync_translation_models_from_state(&window);
            let active = window.get_provider_index();
            let _ = show_provider_draft(&window, &self.config, active);
            refresh_shortcut_conflicts(&window);
            start_keychain_check(self, active);
        }
        sync_overview(self);
        let _ = self.data_action(0, "");

        let probe_owner = owner.clone();
        thread::Builder::new()
            .name("clippy-system-probe".into())
            .spawn(move || {
                let probe = capabilities::collect_system_probe();
                send(Message::SystemProbeReady(probe_owner, probe));
            })
            .ok();

        let conflict_owner = owner;
        thread::Builder::new()
            .name("clippy-gnome-conflicts".into())
            .spawn(move || {
                let bindings = shortcuts::probe_gnome_system_bindings();
                send(Message::GnomeConflictsReady(conflict_owner, bindings));
            })
            .ok();
    }

    pub(super) fn join_archive_export(&mut self) {
        if let Some(worker) = self.archive_export.take() {
            let _ = worker.join();
        }
    }

    #[cfg(target_os = "linux")]
    fn capture_tmux(&mut self) -> Result<()> {
        use clippy_core::clipboard::MAX_CLIPBOARD_TEXT_BYTES;
        use std::{
            io::{ErrorKind, Read},
            process::{Command, Stdio},
        };
        ensure!(!self.busy, "Wait for the current operation");
        thread::Builder::new()
            .name("clippy-tmux".into())
            .spawn(move || {
                let result = (|| {
                    let mut child = Command::new("tmux")
                        .args(["capture-pane", "-p"])
                        .stdin(Stdio::null())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::null())
                        .spawn()
                        .map_err(|err| {
                            if err.kind() == ErrorKind::NotFound {
                                anyhow::anyhow!(tr("tmux is not installed"))
                            } else {
                                err.into()
                            }
                        })?;
                    let mut text = String::new();
                    let mut output = child
                        .stdout
                        .take()
                        .expect("tmux stdout 已重定向")
                        .take((MAX_CLIPBOARD_TEXT_BYTES + 1) as u64);
                    let read = output.read_to_string(&mut text);
                    drop(output);
                    let status = child.wait()?;
                    read?;
                    ensure!(
                        text.len() <= MAX_CLIPBOARD_TEXT_BYTES,
                        "tmux pane exceeds the clipboard limit"
                    );
                    ensure!(status.success(), tr("No active tmux pane").to_owned());
                    Ok(text)
                })();
                post(Event::TmuxCaptured(result));
            })?;
        self.set_busy(true);
        Ok(())
    }

    pub(super) fn settings_message(&mut self, message: Message) {
        match message {
            Message::RefreshOcr(owner) => ocr_status::refresh(self, owner),
            Message::OcrChecked(owner, status) => {
                self.ocr_checks.complete(owner, status);
                sync_overview(self);
            }
            Message::TesseractInstallFinished(owner, outcome) => {
                self.set_busy(false);
                match outcome {
                    Ok(_) => {
                        self.clear_settings_error();
                        ocr_status::refresh(self, owner);
                    }
                    Err(err) => self.set_settings_error(err),
                }
            }
            Message::ModelProgress(owner, model_id, progress_text) => {
                models::on_progress(self, owner, model_id, progress_text);
            }
            Message::ModelFinished(owner, model_id, outcome) => {
                models::on_finished(self, owner, model_id, outcome);
            }
            Message::FileChosen(kind, window, result) => {
                file_dialog::completed(self, kind, window, result);
            }
            Message::Data(result) => {
                self.join_archive_export();
                self.set_busy(false);
                let ok = result.is_ok();
                if let Err(ref error) = result {
                    if let Some(window) = &self.window {
                        window.set_data_status(tr(&error.to_string()).into());
                    }
                }
                self.settings_result(result);
                if ok {
                    self.reload();
                    let _ = self.data_action(0, "");
                }
            }
            Message::Stats(result) => {
                let error = match &result {
                    Ok(fields) => {
                        if let Some(window) = &self.window {
                            let mut view = window.get_update_view();
                            view.overview.stats_total = fields.total.clone().into();
                            view.overview.stats_favorites = fields.favorites.clone().into();
                            view.overview.stats_text = fields.text.clone().into();
                            view.overview.stats_rich = fields.rich.clone().into();
                            view.overview.stats_images = fields.images.clone().into();
                            view.overview.stats_db_size = fields.db_size.clone().into();
                            window.set_update_view(view);
                        }
                        None
                    }
                    Err(error) => Some(error.to_string()),
                };
                if let Some(window) = &self.window {
                    window.set_data_status(error.unwrap_or_default().into());
                }
            }
            Message::Credentials(idx, result) => {
                self.set_busy(false);
                let ok = result.is_ok();
                if ok {
                    let stored = result.as_ref().is_ok_and(|msg| msg.contains("saved"));
                    SETTINGS_UI.with(|state| {
                        let mut s = state.borrow_mut();
                        if idx < s.keychain_status.len() {
                            s.keychain_status[idx] = Some(stored);
                        }
                    });
                    if let Some(window) = &self.window {
                        refresh_translation_keychain_view(window, &self.config, idx, true);
                    }
                }
                self.settings_result(result);
            }
            Message::KeychainChecked(owner, gen, idx, result) => {
                let current = SETTINGS_UI.with(|state| {
                    let mut s = state.borrow_mut();
                    if let Ok(has) = result {
                        if idx < s.keychain_status.len() {
                            s.keychain_status[idx] = Some(has);
                        }
                    }
                    s.keychain_generation == gen
                });
                if current {
                    if let Some(window) = owner.upgrade() {
                        if window.get_provider_index() == idx as i32 {
                            refresh_translation_keychain_view(&window, &self.config, idx, false);
                        }
                    }
                }
            }
            Message::TranslationTested(owner, gen, result) => {
                let current =
                    SETTINGS_UI.with(|state| state.borrow().translation_test_generation == gen);
                if !current {
                    return;
                }
                if let Some(window) = owner.upgrade() {
                    window.set_translation_testing(false);
                    match result {
                        Ok(models) => {
                            let count = models.len().to_string();
                            SETTINGS_UI.with(|state| {
                                state.borrow_mut().translation_models = models.clone();
                            });
                            sync_translation_models(&window, &models);
                            window.set_translation_test_tone(1);
                            window.set_translation_test_status(
                                crate::locale::message(
                                    "Connected · {0} models available",
                                    &[&count],
                                )
                                .into(),
                            );
                        }
                        Err(error_text) => {
                            window.set_translation_test_tone(3);
                            let localized = tr(&error_text);
                            window.set_translation_test_status(
                                crate::locale::message("Connection failed: {0}", &[&localized])
                                    .into(),
                            );
                        }
                    }
                }
            }
            Message::OpenSettingsRefresh(owner) => self.handle_open_settings_refresh(owner),
            Message::SystemProbeReady(owner, probe) => {
                SETTINGS_UI.with(|state| {
                    state.borrow_mut().system_probe = probe;
                });
                if owner
                    .upgrade()
                    .zip(self.window.as_ref())
                    .is_some_and(|(o, w)| std::ptr::eq(o.window(), w.window()))
                {
                    sync_overview(self);
                }
            }
            Message::GnomeConflictsReady(owner, bindings) => {
                SETTINGS_UI.with(|state| {
                    state.borrow_mut().gnome_conflicts = bindings;
                });
                if let Some(window) = owner.upgrade() {
                    refresh_shortcut_conflicts(&window);
                }
            }
            Message::DiagnosticsReady(owner, report) => {
                if let Some(window) = owner.upgrade() {
                    let mut view = window.get_update_view();
                    view.overview.diagnostics_busy = false;
                    view.overview.diagnostics_report = report.report.into();
                    window.set_update_view(view);
                    self.status(report.summary);
                }
            }
            #[cfg(target_os = "linux")]
            Message::GnomeHelper(result) => gnome_helper::completed(self, result),
            Message::ShortcutsSaved(result) => {
                let next = self
                    .settings_save_pending
                    .take()
                    .expect("设置保存请求有待应用的配置");
                if let Some(window) = &self.window {
                    window.set_settings_save_pending(false);
                }
                let result = result.map(|()| {
                    self.apply_saved_general(*next);
                    self.handle(Event::ShortcutStatus(platform_shortcuts::Status::Message(
                        String::new(),
                    )));
                    "Settings saved".into()
                });
                self.settings_result(result);
            }
            #[cfg(target_os = "linux")]
            Message::PortalConfigured(result) => {
                self.settings_result(result.map(|()| "Desktop shortcut settings requested".into()));
            }
        }
    }
}

fn validate_and_normalize_services(drafts: &mut [TranslationServiceConfig]) -> Result<()> {
    for entry in drafts {
        entry.endpoint = entry.endpoint.trim().into();
        entry.model = entry.model.trim().into();
        entry.region.clear();
        entry.project.clear();
        let prov = entry
            .provider
            .parse::<TranslationProvider>()
            .context(tr("Select a translation provider"))?;
        if entry.enabled && prov == TranslationProvider::OpenAiCompatible {
            ensure!(
                !entry.endpoint.is_empty(),
                tr("Required endpoint URL for OpenAI-compatible services (HTTPS or loopback HTTP).")
            );
        }
        if !entry.endpoint.is_empty() {
            validate_endpoint(&entry.endpoint)
                .map_err(|_| anyhow::anyhow!(tr("Enter a valid HTTP(S) endpoint")))?;
        }
    }
    Ok(())
}

fn validate_credentials_input(
    _provider: TranslationProvider,
    credentials: &Option<(String, String)>,
) -> Result<()> {
    if let Some((key, _secret)) = credentials {
        ensure!(!key.trim().is_empty(), tr("API key"));
    }
    Ok(())
}

fn parse_history_limit(raw: &str) -> std::result::Result<u32, &'static str> {
    match raw.trim().parse::<u32>() {
        Ok(n) if n <= 100_000 => Ok(n),
        _ => Err(tr(
            "Enter a non-negative integer up to 100000 for history limit.",
        )),
    }
}

fn set_history_error(window: Option<&AppWindow>, msg: &str) {
    if let Some(window) = window {
        let mut view = window.get_update_view();
        view.overview.history_error = msg.into();
        window.set_update_view(view);
    }
}

fn resolve_general_fields(
    current: &AppConfig,
    value: &GeneralSettings,
    save_general: bool,
) -> std::result::Result<(u32, String, String), (Option<&'static str>, anyhow::Error)> {
    if !save_general {
        return Ok((
            current.max_history,
            current.theme.clone(),
            current.language.clone(),
        ));
    }
    let max_history = parse_history_limit(value.max_history.as_str())
        .map_err(|msg| (Some(msg), anyhow::anyhow!("{msg}")))?;
    let theme = THEMES
        .get(value.theme as usize)
        .context(tr("Select a theme"))
        .map_err(|err| (None, err))?;
    let language = locale::preference(value.language)
        .context(tr("Select an interface language"))
        .map_err(|err| (None, err))?;
    Ok((max_history, (*theme).into(), language.into()))
}

fn merge_general_config(
    current: &AppConfig,
    value: &GeneralSettings,
    save_general: bool,
    save_screenshot: bool,
    general: (u32, String, String),
    shortcuts: [&str; 3],
) -> AppConfig {
    let (max_history, theme, language) = general;
    let [panel, pin, capture] = shortcuts;
    AppConfig {
        max_history: if save_general {
            max_history
        } else {
            current.max_history
        },
        global_shortcut: panel.into(),
        pin_shortcut: pin.into(),
        capture_shortcut: capture.into(),
        theme: if save_general {
            theme
        } else {
            current.theme.clone()
        },
        language: if save_general {
            language
        } else {
            current.language.clone()
        },
        screenshot_save_dir: if save_screenshot {
            value.save_directory.trim().into()
        } else {
            current.screenshot_save_dir.clone()
        },
        screenshot_filename_template: if save_screenshot {
            value.filename_template.trim().into()
        } else {
            current.screenshot_filename_template.clone()
        },
        ocr_enabled: if save_screenshot {
            value.ocr_enabled
        } else {
            current.ocr_enabled
        },
        ocr_result_mode: if save_screenshot {
            if value.ocr_result_mode == 1 {
                "clipboard".into()
            } else {
                "preview".into()
            }
        } else {
            current.ocr_result_mode.clone()
        },
        ..current.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alternate_languages_save_in_selection_order() {
        let options = ModelRc::new(VecModel::from(alternate_language_options(&[
            "fr".into(),
            "zh-Hant".into(),
            "en".into(),
            "fr".into(),
        ])));
        assert_eq!(
            selected_alternate_languages(&options),
            ["fr", "zh-Hant", "en"]
        );

        toggle_alternate_language(&options, 5);
        toggle_alternate_language(&options, 2);
        toggle_alternate_language(&options, 5);
        assert_eq!(
            selected_alternate_languages(&options),
            ["zh-Hant", "en", "ja", "fr"]
        );
    }

    #[test]
    fn physical_keys_produce_supported_portable_shortcuts() {
        let ctrl_alt = ModifiersState::CONTROL | ModifiersState::ALT;
        assert_eq!(
            shortcuts::recorded_shortcut(KeyCode::KeyK, ctrl_alt).as_deref(),
            Some("Ctrl+Alt+K")
        );
        assert_eq!(
            shortcuts::recorded_shortcut(KeyCode::F8, ctrl_alt).as_deref(),
            Some("Ctrl+Alt+F8")
        );
        assert_eq!(
            shortcuts::recorded_shortcut(KeyCode::NumpadAdd, ModifiersState::CONTROL).as_deref(),
            Some("Ctrl+NumpadAdd")
        );
        assert!(shortcuts::recorded_shortcut(KeyCode::KeyK, ModifiersState::SHIFT).is_none());
        assert!(
            shortcuts::recorded_shortcut(KeyCode::ControlLeft, ModifiersState::CONTROL).is_none()
        );
        assert!(shortcuts::recorded_shortcut(KeyCode::Escape, ctrl_alt).is_none());
        assert!(platform_shortcuts::validate("Ctrl+Alt+K", "Ctrl+2", "Alt+Control+KeyK").is_err());
        assert!(platform_shortcuts::validate("Ctrl+Alt+K", "Ctrl+2", "Control+Digit2").is_err());
    }

    #[test]
    fn translation_services_validation_enforces_endpoint_and_keeps_all_drafts() {
        let config = AppConfig {
            translation_services: vec![TranslationServiceConfig {
                model: "gpt-4o-mini".into(),
                ..TranslationServiceConfig::new("openai_compatible", true)
            }],
            ..Default::default()
        };
        let mut drafts = merged_provider_drafts(&config);
        assert_eq!(drafts.len(), 2);
        assert!(validate_and_normalize_services(&mut drafts).is_err());

        drafts[1].endpoint = "http://remote.example.com/v1".into();
        assert!(validate_and_normalize_services(&mut drafts).is_err());

        drafts[1].endpoint = "http://127.0.0.1:11434/v1".into();
        assert!(validate_and_normalize_services(&mut drafts).is_ok());

        let summary = destination_summary(&drafts);
        assert!(summary.contains("127.0.0.1:11434"));
    }

    #[test]
    fn credentials_validation_rejects_blank_api_key() {
        assert!(validate_credentials_input(
            TranslationProvider::OpenAiCompatible,
            &Some(("   ".into(), "".into())),
        )
        .is_err());
        assert!(validate_credentials_input(
            TranslationProvider::OpenAiCompatible,
            &Some(("sk-test-key".into(), "".into())),
        )
        .is_ok());
    }

    #[test]
    fn parse_history_limit_enforces_range() {
        assert_eq!(parse_history_limit(" 0 "), Ok(0));
        assert_eq!(parse_history_limit("100000"), Ok(100_000));
        assert!(parse_history_limit("100001").is_err());
        assert!(parse_history_limit("-1").is_err());
        assert!(parse_history_limit("abc").is_err());
    }

    #[test]
    fn screenshot_save_scope_skips_general_validation_and_preserves_general_fields() {
        let current = AppConfig {
            max_history: 500,
            theme: "dark".into(),
            language: "zh-CN".into(),
            global_shortcut: "Ctrl+Shift+V".into(),
            pin_shortcut: "Ctrl+Shift+P".into(),
            capture_shortcut: "Ctrl+Shift+A".into(),
            ..Default::default()
        };
        let value = GeneralSettings {
            max_history: "invalid".into(),
            theme: 99,
            language: 99,
            save_directory: " /tmp/shots ".into(),
            filename_template: " shot-{ts}.png ".into(),
            ocr_enabled: false,
            ocr_result_mode: 1,
            save_scope: 2,
            ..Default::default()
        };
        assert!(resolve_general_fields(&current, &value, true).is_err());
        let resolved = resolve_general_fields(&current, &value, false).expect("应跳过常规页校验");
        assert_eq!(resolved, (500, "dark".into(), "zh-CN".into()));

        let merged = merge_general_config(
            &current,
            &value,
            false,
            true,
            resolved,
            [
                current.global_shortcut.as_str(),
                current.pin_shortcut.as_str(),
                "Ctrl+Alt+S",
            ],
        );
        assert_eq!(merged.max_history, 500);
        assert_eq!(merged.theme, "dark");
        assert_eq!(merged.language, "zh-CN");
        assert_eq!(merged.global_shortcut, "Ctrl+Shift+V");
        assert_eq!(merged.pin_shortcut, "Ctrl+Shift+P");
        assert_eq!(merged.capture_shortcut, "Ctrl+Alt+S");
        assert_eq!(merged.screenshot_save_dir, "/tmp/shots");
        assert_eq!(merged.screenshot_filename_template, "shot-{ts}.png");
        assert!(!merged.ocr_enabled);
        assert_eq!(merged.ocr_result_mode, "clipboard");
    }

    #[test]
    fn curated_presets_enrich_known_models_and_preserve_custom_entries() {
        let presets = build_translation_model_presets(&[
            OpenAiModelInfo {
                id: "gemma4".into(),
                badge: None,
                description: None,
            },
            OpenAiModelInfo {
                id: "custom-model".into(),
                badge: None,
                description: Some("Local Ollama multilingual fine-tuned translator".into()),
            },
        ]);
        assert_eq!(presets.len(), 2);
        assert_eq!(presets[0].id.as_str(), "gemma4");
        assert!(!presets[0].badge.is_empty());
        assert!(!presets[0].summary.is_empty());
        assert!(!presets[0].detail.is_empty());
        assert_eq!(presets[1].id.as_str(), "custom-model");
        assert_eq!(presets[1].badge.as_str(), tr("Custom"));
        assert!(presets[1].summary.contains("Local Ollama"));
    }

    #[test]
    fn translation_destination_formats_active_provider_and_model() {
        let mut config = AppConfig {
            translation_services: vec![TranslationServiceConfig {
                model: "qwen".into(),
                endpoint: "https://translate.example/s/clippy_0123456789abcdef0123456789abcdef/v1"
                    .into(),
                ..TranslationServiceConfig::new("openai_compatible", true)
            }],
            ..Default::default()
        };
        assert_eq!(
            format_translation_destination(&config),
            format!(
                "{} · qwen",
                provider_display_name(TranslationProvider::OpenAiCompatible)
            )
        );

        config.translation_services[0].model.clear();
        assert_eq!(
            format_translation_destination(&config),
            format!(
                "{} · gemma4",
                provider_display_name(TranslationProvider::OpenAiCompatible)
            )
        );

        // 双引擎同时启用时，显示本地优先再切换云端的路径提示。
        config
            .translation_services
            .insert(0, TranslationServiceConfig::new("local_offline", true));
        assert_eq!(
            format_translation_destination(&config),
            message("Local Offline → Cloud ({0})", &[&"gemma4"])
        );

        // 保存时始终维持 local_offline 排在首位。
        let mut reversed = vec![
            TranslationServiceConfig::new("openai_compatible", true),
            TranslationServiceConfig::new("local_offline", true),
        ];
        canonicalize_service_order(&mut reversed);
        assert_eq!(reversed[0].provider, "local_offline");
        assert_eq!(reversed[1].provider, "openai_compatible");
    }
}
