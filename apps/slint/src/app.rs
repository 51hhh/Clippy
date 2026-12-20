use crate::locale::{message, tr};
use crate::{build_label, clip_row, AppWindow, CaptureAction, ClipRow, ClippyTray, ShortcutField};
use anyhow::{Context, Result};
use clippy_core::{
    config::{parse_config_json, serialize_config_json, AppConfig},
    image_output::SaveTarget,
};
use clippy_platform::{
    capture::{FrozenCapture, Region, RegionCancellation, ScreenSharingCancelled},
    identity::{DeploymentIdentity, DistributionChannel},
    instance::Instance,
    paste::{capture_target, Target},
    paths::AppPaths,
    private_files::{commit_private_replacement, restrict_directory, write_private},
    shortcuts::{Activation, CaptureHandoff, Shortcuts, Status as ShortcutStatus},
};
use clippy_storage::{
    ClipListPage, ClipListRequest, StorageDispatchError, StorageError, StorageRuntime,
};
use slint::{
    winit_030::WinitWindowAccessor, CloseRequestResponse, ComponentHandle, Model, ModelRc,
    SharedString, Timer, TimerMode, VecModel, Weak,
};

const HISTORY_PAGE_SIZE: i64 = 50;
const BLUR_HIDE_DELAY: Duration = Duration::from_millis(200);
use std::{
    cell::RefCell,
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    thread::JoinHandle,
    time::{Duration, Instant},
};

mod capture;
mod clipboard;
mod codec_pane;
mod editor;
mod host;
mod image_project;
mod launcher;
mod longshot;
mod pins;
mod preview;
mod preview_document;
mod recording;
mod settings;
mod thumbnails;
mod tools;
mod update;
mod upgrade;
mod vision;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn create_tray(product_name: &str) -> Result<ClippyTray> {
    let tray = ClippyTray::new()?;
    tray.set_product_name(product_name.into());
    tray.on_open_panel(|| handle(Event::Open(false)));
    tray.on_open_png(|| handle(Event::ChoosePng));
    tray.on_screenshot(|| handle(Event::CaptureStart));
    tray.on_delayed_screenshot(|| {
        use_app(|app| {
            app.status("Screenshot in 3 seconds");
            app.delayed_capture
                .start(TimerMode::SingleShot, Duration::from_secs(3), || {
                    post(Event::CaptureStart);
                });
        });
    });
    tray.on_save_screens(|| use_app(App::save_screens));
    tray.on_open_settings(|| handle(Event::Open(true)));
    tray.on_open_actions(|| handle(Event::Launcher(launcher::Message::OpenFromTray)));
    tray.on_open_workspace(|| handle(Event::Pins(pins::Message::Workspace)));
    tray.on_recordings(|| handle(Event::Recordings(recording::Message::Show)));
    tray.on_recording_pause(|| {
        handle(Event::Recordings(recording::Message::Control(
            recording::Control::PauseResume,
        )))
    });
    tray.on_recording_stop(|| {
        handle(Event::Recordings(recording::Message::Control(
            recording::Control::Stop,
        )))
    });
    tray.on_finish_scrolling(|| {
        handle(Event::Longshot(longshot::Message::Action(
            longshot::Action::Finish,
        )))
    });
    tray.on_cancel_scrolling(|| {
        handle(Event::Longshot(longshot::Message::Action(
            longshot::Action::Cancel,
        )))
    });
    tray.on_quit(|| use_app(App::request_quit));
    Ok(tray)
}

pub fn run(identity: &'static DeploymentIdentity) -> Result<()> {
    crate::memory::configure_allocator();
    let paths = AppPaths::resolve(identity)?;
    #[cfg(windows)]
    if update::handle_windows_update(identity, &paths)? {
        return Ok(());
    }
    fs::create_dir_all(&paths.data_dir)?;
    restrict_directory(&paths.data_dir)?;
    #[cfg(target_os = "macos")]
    let macos_startup = update::begin_macos_startup(identity, &paths)?;
    let instance = Instance::acquire_for(&paths.data_dir, identity)?;
    if matches!(instance, Instance::Forwarded) {
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    let macos_acknowledgement =
        macos_startup.and_then(clippy_update::macos::Startup::after_instance);
    let allow_dev_env_overrides =
        identity.channel == DistributionChannel::Qa || cfg!(debug_assertions);
    clippy_vision::set_allow_dev_env_overrides(allow_dev_env_overrides);
    clippy_translate::service::set_allow_dev_env_overrides(allow_dev_env_overrides);
    host::initialize_window_backend()?;
    let config = load_config(&paths, identity)?;
    if identity.channel == DistributionChannel::Production {
        upgrade::backup_existing(&paths)?;
    }
    let storage = if config.storage_mode == "memory" {
        StorageRuntime::in_memory()?
    } else {
        StorageRuntime::open(&paths.database_file)?
    };
    let clipboard =
        clipboard::Worker::start(storage.client(), paths.data_dir.clone(), config.max_history)?;
    let paste_permission = clipboard.permission_state();
    let tray = create_tray(identity.product_name)?;
    crate::locale::apply(&config.language);
    let tray_watcher = host::watch_tray();
    let tray_result = tray.show();

    let shortcuts = Shortcuts::start(
        identity.current_platform(),
        &config.global_shortcut,
        &config.pin_shortcut,
        &config.capture_shortcut,
        |action| post(Event::GlobalShortcut(action)),
        |message| post(Event::ShortcutStatus(message)),
    );
    let shortcut_status = shortcuts
        .as_ref()
        .err()
        .map(|error| error.to_string())
        .unwrap_or_default();
    #[cfg(not(target_os = "macos"))]
    let action_status = update::startup_status(identity);
    #[cfg(target_os = "macos")]
    let action_status = if macos_acknowledgement
        .as_ref()
        .is_some_and(clippy_update::macos::StartupAcknowledgement::restored)
    {
        "Update failed. The previous version is running."
    } else {
        ""
    };
    let vision = vision::Vision::new(identity.channel, &paths.ocr_models_dir);
    APP.with(|app| {
        app.replace(Some(App {
            identity,
            config,
            paths,
            window: None,
            target: None,
            clipboard,
            paste_permission,
            storage,
            generation: 0,
            history_in_flight: false,
            history_pending: None,
            history_retry: Timer::default(),
            panel_had_focus: false,
            blur_hide: Timer::default(),
            busy: false,
            file_dialog_pending: false,
            archive_export: None,
            ocr_checks: settings::OcrChecks::default(),
            update: update::State::default(),
            #[cfg(target_os = "linux")]
            gnome_helper_busy: false,
            settings_save_pending: None,
            shortcuts: shortcuts.ok(),
            shortcut_status,
            #[cfg(target_os = "linux")]
            portal_shortcuts: crate::PortalShortcutView {
                detail: "Waiting for the desktop shortcut service…".into(),
                ..Default::default()
            },
            action_status: action_status.into(),
            capture_selection: None,
            capture_after_close: None,
            capture_clipboard_views: None,
            capture_shutdown: RegionCancellation::default(),
            delayed_capture: Timer::default(),
            idle_reclaim: Timer::default(),
            attention_retry: Timer::default(),
            editor: None,
            editor_id: 0,
            editor_import_pending: false,
            pins: pins::Pins::default(),
            preview: preview::Preview::default(),
            thumbnails: thumbnails::Thumbnails::default(),
            tray,
            tray_watcher,
            longshot: None,
            capture_task_id: 0,
            vision,
            recordings: recording::Recordings::default(),
            tools: tools::Tools::default(),
            codec: codec_pane::CodecState::default(),
            launcher: launcher::Launcher::default(),
        }))
    });
    let timer = Timer::default();
    let instance = std::rc::Rc::new(instance);
    let activation = std::rc::Rc::clone(&instance);
    timer.start(TimerMode::Repeated, Duration::from_millis(300), move || {
        if activation.take_activation().unwrap_or(false) {
            handle(Event::Open(false));
        }
    });
    if tray_result.is_err() || std::env::args_os().skip(1).any(|arg| arg == "--open") {
        handle(Event::Open(false));
    }
    #[cfg(target_os = "linux")]
    update::acknowledge_startup_in_event_loop(identity);
    #[cfg(target_os = "macos")]
    if let Some(acknowledgement) = macos_acknowledgement {
        update::acknowledge_macos_startup_in_event_loop(acknowledgement);
    }
    let result = slint::run_event_loop_until_quit();
    timer.stop();
    let mut app = APP
        .with(|state| state.borrow_mut().take())
        .expect("事件循环的应用状态已初始化");
    app.capture_shutdown.cancel();
    app.tray_watcher.take();
    app.vision.shutdown();
    app.join_archive_export();
    let prepared_update = app.update.take_restart();
    drop(app);
    // 单实例锁要保留到应用状态清理完，再交给启动的新进程。
    drop(timer);
    drop(instance);
    result?;
    if let Some(prepared) = prepared_update {
        prepared.finish()?;
    }
    Ok(())
}

fn load_config(paths: &AppPaths, identity: &DeploymentIdentity) -> Result<AppConfig> {
    match fs::read_to_string(&paths.config_file) {
        Ok(json) => {
            let mut config = parse_config_json(&json).context("Invalid Clippy configuration")?;
            config.migrate();
            if migrate_legacy_translation_endpoints(&mut config, identity) {
                if let Err(error) = App::write_config(&paths.config_file, &config) {
                    eprintln!("Clippy: Could not persist migrated translation endpoint: {error:#}");
                }
            }
            Ok(config)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mut config = AppConfig {
                auto_paste: false,
                ..AppConfig::default()
            };
            if identity.channel == DistributionChannel::Qa {
                config.global_shortcut = "Ctrl+Alt+Shift+J".into();
                config.pin_shortcut = "Ctrl+Alt+Shift+P".into();
                config.capture_shortcut = "Ctrl+Alt+Shift+K".into();
            }
            Ok(config)
        }
        Err(error) => Err(error.into()),
    }
}

/// 将遗留 `/s/<token>/v1` 翻译端点迁移至系统钥匙串 + 规范 `/v1` 地址。
/// 若系统钥匙串不可用则保留原配置不做破坏性丢弃，界面展示侧由脱敏函数掩码处理。
fn migrate_legacy_translation_endpoints(
    config: &mut AppConfig,
    identity: &DeploymentIdentity,
) -> bool {
    let ns = settings::namespace(identity);
    let mut changed = false;
    for service in &mut config.translation_services {
        if service.provider
            != clippy_translate::types::TranslationProvider::OpenAiCompatible.as_str()
        {
            continue;
        }
        let Some((clean_endpoint, token)) =
            clippy_translate::service::parse_legacy_token_endpoint(&service.endpoint)
        else {
            continue;
        };
        match clippy_translate::secrets::set_credentials_in(
            &ns,
            clippy_translate::types::TranslationProvider::OpenAiCompatible,
            &token,
            None,
        ) {
            Ok(()) => {
                service.endpoint = clean_endpoint;
                changed = true;
            }
            Err(error) => {
                eprintln!(
                    "Clippy: Legacy translation token could not be migrated to system keychain ({error}); endpoint stays redacted until API key is entered."
                );
            }
        }
    }
    changed
}

enum Event {
    Open(bool),
    ChoosePng,
    GlobalShortcut(Activation),
    WindowFocused(Weak<AppWindow>, bool),
    Hide,
    HistoryChanged,
    LoadMore,
    DismissActionStatus,
    HistoryPage {
        generation: u64,
        append: bool,
        result: Result<ClipListPage, StorageError>,
    },
    ClipboardStatus(String),
    ShortcutStatus(ShortcutStatus),
    Copied(Result<(Option<Target>, Option<u64>)>),
    #[cfg(target_os = "linux")]
    ForegroundClipboard(
        clippy_platform::clipboard::foreground::Ticket,
        Result<clippy_platform::clipboard::Offer>,
        clipboard::Finish,
    ),
    Pasted(Result<()>),
    Permission(Result<()>, bool),
    PermissionStateChanged(clippy_platform::paste::PermissionState),
    #[cfg(target_os = "linux")]
    PermissionForgotten(Result<()>),
    #[cfg(target_os = "linux")]
    TmuxCaptured(Result<String>),
    Settings(settings::Message),
    Update(update::Message),
    Tools(tools::Message),
    Codec(codec_pane::Message),
    Launcher(launcher::Message),
    Preview(preview::Message),
    Thumbnails(thumbnails::Message),
    Changed(Result<(), StorageError>),
    CaptureStart,
    CaptureReady {
        started: Instant,
        result: Result<FrozenCapture>,
        monitors: Vec<slint::winit_030::winit::monitor::MonitorHandle>,
    },
    CaptureWindows {
        started: Instant,
        result: Result<Vec<Vec<clippy_platform::capture::window_pick::WindowTarget>>>,
    },
    CaptureOverlayCleared(Instant),
    CaptureOverlayClearTimedOut(Instant),
    CaptureWindowDestroyed(slint::winit_030::winit::window::WindowId, Instant),
    CaptureCancel,
    CaptureSelection {
        area: capture::Area,
        action: CaptureAction,
    },
    CaptureScan(capture::ScanMessage),
    CaptureClipboard(
        Result<image::RgbaImage>,
        Instant,
        clipboard::Origin,
        Option<pins::PinOrigin>,
    ),
    CaptureFinished(Result<String>, Instant),
    CapturePin(Result<capture::EditedCapture>, Option<pins::PinOrigin>),
    CaptureRecognize(Result<Arc<image::RgbaImage>>),
    CaptureFormula(Result<Arc<image::RgbaImage>>),
    EditorOpen(Result<capture::EditedCapture>, Option<pins::PinOrigin>),
    EditorAction(editor::Action),
    EditorRenderSlow(u64, u64),
    EditorRendered(u64, Result<image::RgbaImage>),
    EditorOutput(u64, Result<String>),
    EditorRevisionSaved(u64, Result<PathBuf>, clipboard::Origin),
    EditorOpenFile(slint::Weak<AppWindow>, PathBuf),
    EditorFileOpened(slint::Weak<AppWindow>, Result<image_project::Prepared>),
    Pins(pins::Message),
    LongshotStart(Result<(Region, image::RgbaImage)>),
    Longshot(longshot::Message),
    Vision(vision::Message),
    RecordingStart(Result<(Region, (u32, u32))>),
    Recordings(recording::Message),
    ReconnectTray,
}

fn post(event: Event) {
    let _ = slint::invoke_from_event_loop(move || handle(event));
}

fn handle(event: Event) {
    use_app(|app| app.handle(event));
}

fn use_app(f: impl FnOnce(&mut App)) {
    APP.with(|state| {
        if let Some(app) = state.borrow_mut().as_mut() {
            f(app);
        }
    });
}

#[derive(Clone, Copy)]
enum HistoryQuerySpec {
    Reload,
    Refresh { limit: i64 },
    Append { offset: i64 },
}

struct App {
    identity: &'static DeploymentIdentity,
    config: AppConfig,
    paths: AppPaths,
    window: Option<AppWindow>,
    target: Option<Target>,
    clipboard: clipboard::Worker,
    paste_permission: clippy_platform::paste::PermissionState,
    storage: StorageRuntime,
    generation: u64,
    history_in_flight: bool,
    history_pending: Option<HistoryQuerySpec>,
    history_retry: Timer,
    panel_had_focus: bool,
    blur_hide: Timer,
    busy: bool,
    file_dialog_pending: bool,
    archive_export: Option<JoinHandle<()>>,
    ocr_checks: settings::OcrChecks,
    update: update::State,
    #[cfg(target_os = "linux")]
    gnome_helper_busy: bool,
    settings_save_pending: Option<Box<AppConfig>>,
    shortcuts: Option<Shortcuts>,
    shortcut_status: String,
    #[cfg(target_os = "linux")]
    portal_shortcuts: crate::PortalShortcutView,
    action_status: SharedString,
    capture_selection: Option<capture::Selection>,
    capture_after_close: Option<Box<capture::PendingOutput>>,
    capture_clipboard_views: Option<capture::ClipboardViews>,
    capture_shutdown: RegionCancellation,
    delayed_capture: Timer,
    idle_reclaim: Timer,
    attention_retry: Timer,
    editor: Option<editor::View>,
    editor_id: u64,
    editor_import_pending: bool,
    pins: pins::Pins,
    preview: preview::Preview,
    thumbnails: thumbnails::Thumbnails,
    tray: ClippyTray,
    tray_watcher: Option<clippy_platform::tray_watcher::Watcher>,
    longshot: Option<longshot::View>,
    capture_task_id: u64,
    vision: vision::Vision,
    recordings: recording::Recordings,
    tools: tools::Tools,
    codec: codec_pane::CodecState,
    launcher: launcher::Launcher,
}

impl App {
    fn request_quit(&mut self) {
        #[cfg(target_os = "linux")]
        if self.update.system_installing() {
            self.status("Wait for the system update to finish before quitting");
            return;
        }
        let _ = slint::quit_event_loop();
    }

    pub(super) fn sync_open_window_themes(&self, theme: i32) {
        self.codec.set_theme(theme);
        self.tools.set_theme(theme);
        self.launcher.set_theme(theme);
        self.pins.set_theme(theme);
        self.recordings.set_theme(theme);
        self.vision.set_theme(theme);
        if let Some(editor) = &self.editor {
            editor.set_theme(theme);
        }
        if let Some(longshot) = &self.longshot {
            longshot.set_theme(theme);
        }
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::GlobalShortcut(action)
                if !self.window.as_ref().is_some_and(|window| {
                    window.get_recording_shortcut() != ShortcutField::None
                }) =>
            {
                match action {
                    Activation::Open => self.toggle_panel(None),
                    Activation::OpenWithToken(token) => self.toggle_panel(Some(token)),
                    Activation::Pin => {
                        let selected = self
                            .window
                            .as_ref()
                            .filter(|window| {
                                should_pin_selected(
                                    true,
                                    window.get_show_settings(),
                                    window.get_loading_history(),
                                    window_has_focus(window),
                                )
                            })
                            .and_then(|window| window.get_selected_id().parse::<i64>().ok());
                        if let Some(id) = selected {
                            self.pin_message(pins::Message::PinClip(id));
                        } else {
                            self.pin_message(pins::Message::PinLatest);
                        }
                    }
                    Activation::Capture(handoff) => self.start_capture_with_handoff(handoff),
                }
            }
            Event::GlobalShortcut(_) => {}
            Event::Open(settings) if self.capture_selection.is_none() => {
                if let Err(error) = self.open(settings) {
                    eprintln!("Unable to open Clippy: {error}");
                }
            }
            Event::Open(_) => {}
            Event::ChoosePng => {
                if self.capture_selection.is_none() {
                    if let Err(error) = self.open(false).and_then(|()| settings::choose_png(self)) {
                        self.status(error.to_string());
                    }
                }
            }
            Event::WindowFocused(owner, focused) => self.handle_window_focus(owner, focused),
            Event::Hide => self.hide(),
            Event::HistoryChanged => self.refresh_loaded_history(),
            Event::LoadMore => self.load_more(),
            Event::DismissActionStatus => {
                self.action_status = SharedString::default();
                if let Some(window) = &self.window {
                    window.set_action_status(Default::default());
                }
            }
            Event::HistoryPage {
                generation,
                append,
                result,
            } => {
                self.history_in_flight = false;
                if generation != self.generation {
                    if self.history_pending.is_some() {
                        self.request_history();
                    }
                    return;
                }
                let preserve_scroll = matches!(
                    self.history_pending.take(),
                    Some(HistoryQuerySpec::Refresh { .. })
                );
                if let Some(window) = &self.window {
                    window.set_loading_history(false);
                    window.set_loading_more(false);
                    match result {
                        Ok(page) => {
                            let counts = page.counts;
                            let incoming = page.items.into_iter().map(clip_row).collect::<Vec<_>>();
                            if append {
                                let existing = window.get_clips();
                                if let Some(vec_model) =
                                    existing.as_any().downcast_ref::<VecModel<ClipRow>>()
                                {
                                    for row in incoming {
                                        vec_model.push(row);
                                    }
                                } else {
                                    let mut merged = existing.iter().collect::<Vec<_>>();
                                    merged.extend(incoming);
                                    window.set_clips(ModelRc::new(VecModel::from(merged)));
                                }
                                if window.get_selected_index() < 0 {
                                    let refreshed = window.get_clips();
                                    if refreshed.row_count() > 0 {
                                        window.set_selected_index(0);
                                        if let Some(first) = refreshed.row_data(0) {
                                            window.set_selected_id(first.id);
                                        }
                                    }
                                }
                            } else {
                                let prev_id = window.get_selected_id();
                                let prev_index = window.get_selected_index();
                                let (next_index, next_id) =
                                    compute_next_selection(&incoming, prev_id.as_str(), prev_index);
                                let scroll = preserve_scroll.then(|| {
                                    history_scroll_after_refresh(
                                        window.get_clips(),
                                        &incoming,
                                        window.get_history_scroll_position(),
                                    )
                                });
                                window.set_selected_index(next_index);
                                window.set_selected_id(next_id);
                                window.set_clips(ModelRc::new(VecModel::from(incoming)));
                                if let Some(scroll) = scroll {
                                    window.set_history_scroll_request(
                                        crate::HistoryScrollRequest {
                                            position: scroll,
                                            revision: window
                                                .get_history_scroll_request()
                                                .revision
                                                .wrapping_add(1),
                                        },
                                    );
                                }
                            }
                            window.set_all_count(counts.all as i32);
                            window.set_favorite_count(counts.favorites as i32);
                            let active_total = if window.get_favorites_only() {
                                counts.favorites
                            } else {
                                counts.all
                            };
                            window.set_total_count(active_total as i32);
                            window.set_can_load_more(page.has_more);
                            window.set_history_status(match active_total {
                                0 if !window.get_query().trim().is_empty() => {
                                    tr("No matching items").into()
                                }
                                0 if window.get_favorites_only() => tr("No favorites yet").into(),
                                0 => tr("Clipboard history is empty").into(),
                                1 => tr("1 item").into(),
                                _ => message("{0} items", &[&active_total]).into(),
                            });
                            self.refresh_thumbnails();
                        }
                        Err(error) => {
                            let status: SharedString =
                                message("History unavailable: {0}", &[&error]).into();
                            if append {
                                self.status(status);
                            } else {
                                window.set_history_status(status);
                            }
                        }
                    }
                }
            }
            Event::ClipboardStatus(message) => self.status(message),
            Event::ShortcutStatus(ShortcutStatus::Message(message)) => {
                self.shortcut_status = message;
                if let Some(window) = &self.window {
                    window.set_shortcut_status(self.shortcut_status.clone().into());
                }
                settings::sync_overview(self);
            }
            #[cfg(target_os = "linux")]
            Event::ShortcutStatus(ShortcutStatus::Portal(bindings)) => {
                self.portal_shortcuts = settings::portal_shortcut_view(bindings);
                if let Some(window) = &self.window {
                    settings::show_portal_shortcuts(window, &self.portal_shortcuts);
                }
            }
            Event::Copied(Ok((Some(target), generation))) if self.config.auto_paste => {
                self.hide();
                if let Err(error) = self
                    .clipboard
                    .submit(clipboard::Request::Paste { target, generation })
                {
                    self.complete(message("Copied. {0}", &[&error]));
                }
            }
            Event::Copied(Ok(_)) => self.complete_silent(),
            Event::Copied(Err(error)) => self.complete(message("Could not copy: {0}", &[&error])),
            #[cfg(target_os = "linux")]
            Event::ForegroundClipboard(ticket, result, finish) => {
                clipboard::foreground::publish(ticket, result, finish);
            }
            Event::Pasted(Ok(())) => self.complete_silent(),
            Event::Pasted(Err(error)) => {
                eprintln!("Copied. Auto paste unavailable: {error}");
                self.complete(message("Copied. Auto paste unavailable: {0}", &[&error]));
            }
            Event::Permission(result, clipboard) => {
                self.paste_permission = self.clipboard.permission_state();
                settings::sync_overview(self);
                if self.window.as_ref().is_some_and(|w| w.get_show_settings()) {
                    self.finish_settings_permission(result.map_err(|error| {
                        anyhow::anyhow!(message("Paste permission unavailable: {0}", &[&error]))
                    }));
                } else {
                    self.complete(match result {
                        Ok(()) if clipboard => {
                            tr("Wayland clipboard permission is ready").to_owned()
                        }
                        Ok(()) => tr("Paste permission is ready").to_owned(),
                        Err(error) => message("Paste permission unavailable: {0}", &[&error]),
                    });
                }
            }
            Event::PermissionStateChanged(state) => {
                self.paste_permission = state;
                settings::sync_overview(self);
            }
            #[cfg(target_os = "linux")]
            Event::PermissionForgotten(result) => {
                self.paste_permission = self.clipboard.permission_state();
                settings::sync_overview(self);
                if self.window.as_ref().is_some_and(|w| w.get_show_settings()) {
                    self.finish_settings_permission(result);
                } else {
                    self.complete(match result {
                        Ok(()) => tr("Saved paste permission removed").to_owned(),
                        Err(error) => error.to_string(),
                    });
                }
            }
            #[cfg(target_os = "linux")]
            Event::TmuxCaptured(result) => {
                let result = result.and_then(|text| {
                    self.clipboard.submit(clipboard::Request::WriteText {
                        text,
                        finish: Box::new(|result| {
                            post(Event::Copied(result.map(|()| (None, None))))
                        }),
                    })
                });
                if let Err(error) = result {
                    self.complete(message("Could not capture tmux pane: {0}", &[&error]));
                }
            }
            Event::Settings(message) => self.settings_message(message),
            Event::Update(message) => self.update_message(message),
            Event::Tools(message) => self.tools_message(message),
            Event::Codec(message) => self.codec_message(message),
            Event::Launcher(message) => self.launcher_message(message),
            Event::Preview(message) => self.preview_message(message),
            Event::Thumbnails(message) => self.thumbnails_message(message),
            Event::Changed(result) => {
                if let Err(error) = result {
                    self.status(message("Could not update history: {0}", &[&error]));
                }
                self.refresh_loaded_history();
            }
            Event::CaptureStart => self.start_capture(),
            Event::CaptureReady {
                started,
                result,
                monitors,
            } => {
                let diagnostic = self.identity.channel == DistributionChannel::Qa;
                if diagnostic {
                    eprintln!(
                        "capture_freeze elapsed_ms={:.1}",
                        started.elapsed().as_secs_f64() * 1000.0
                    );
                }
                let theme = settings::theme_index(&self.config.theme);
                match result.and_then(|frozen| {
                    capture::present(
                        frozen,
                        started,
                        diagnostic,
                        theme,
                        self.config.ocr_enabled,
                        &monitors,
                        self.vision.native_engine(),
                    )
                }) {
                    Ok(selection) => self.capture_selection = Some(selection),
                    Err(error) if error.is::<ScreenSharingCancelled>() => {
                        self.complete(tr("Screenshot cancelled"));
                    }
                    Err(error) => self.capture_error(error),
                }
            }
            Event::CaptureWindows { started, result } => {
                if let Some(selection) = &self.capture_selection {
                    selection.install_window_targets(
                        started,
                        result,
                        self.identity.channel == DistributionChannel::Qa,
                    );
                }
            }
            Event::CaptureOverlayCleared(started) => {
                if let Some(pending) = &mut self.capture_after_close {
                    pending.overlay_cleared(started);
                }
            }
            Event::CaptureOverlayClearTimedOut(started) => {
                if self
                    .capture_after_close
                    .as_ref()
                    .is_some_and(|pending| pending.is_clearing(started))
                {
                    self.capture_after_close.take();
                    self.capture_error(anyhow::anyhow!(
                        "The capture overlay did not clear in time"
                    ));
                }
            }
            Event::CaptureWindowDestroyed(id, closed) => {
                if self
                    .capture_after_close
                    .as_ref()
                    .is_some_and(|pending| pending.window_id == id)
                {
                    if let Err(error) = self.capture_after_close.take().unwrap().start(closed) {
                        self.capture_error(error);
                    }
                }
            }
            Event::CaptureCancel => {
                if self.capture_selection.take().is_some()
                    || self.capture_after_close.take().is_some()
                {
                    self.set_busy(false);
                    self.schedule_idle_reclaim();
                }
            }
            Event::CaptureSelection { area, action } => {
                if let Some(selection) = self.capture_selection.take() {
                    use capture::{Destination, StillDestination};
                    let destination = match action {
                        CaptureAction::Copy => Destination::Still(StillDestination::Clipboard(
                            selection.clipboard_origin(&self.clipboard),
                        )),
                        CaptureAction::Edit => Destination::Still(StillDestination::Editor),
                        CaptureAction::Pin => Destination::Still(StillDestination::Pin),
                        CaptureAction::Recognize => Destination::Still(StillDestination::Recognize),
                        CaptureAction::Formula => Destination::Still(StillDestination::Formula),
                        CaptureAction::Longshot => Destination::Longshot,
                        CaptureAction::Record => Destination::Record,
                        CaptureAction::Save => {
                            Destination::Still(StillDestination::File(SaveTarget::from_config(
                                &self.config,
                                &self.paths.screenshot_default(self.identity),
                            )))
                        }
                    };
                    match capture::output(selection, area, destination) {
                        Ok(capture::Output::Started) => (),
                        Ok(capture::Output::Closing(output)) => {
                            self.capture_after_close = Some(output)
                        }
                        Ok(capture::Output::Clipboard(views)) => {
                            self.capture_clipboard_views = Some(views)
                        }
                        Err(error) => self.capture_error(error.into()),
                    }
                }
            }
            Event::CaptureScan(message) => self.capture_scan_message(message),
            Event::CaptureClipboard(result, started, origin, pin_origin) => {
                let result = result.and_then(|image| {
                    if let Some(pin_origin) = pin_origin {
                        self.pins.remember_origin(&image, pin_origin);
                    }
                    self.clipboard.submit_origin(
                        clipboard::Request::WriteImage {
                            image: Arc::new(image),
                            finish: Box::new(move |result| {
                                post(Event::CaptureFinished(
                                    result.map(|()| tr("Screenshot copied").to_owned()),
                                    started,
                                ))
                            }),
                        },
                        origin,
                    )
                });
                if let Err(error) = result {
                    post(Event::CaptureFinished(Err(error), started));
                }
            }
            Event::CaptureFinished(result, started) => {
                let foreground = self.capture_clipboard_views.take().is_some();
                match result {
                    Ok(status) => {
                        if self.identity.channel == DistributionChannel::Qa {
                            eprintln!(
                                "capture_commit elapsed_ms={:.1}",
                                started.elapsed().as_secs_f64() * 1000.0
                            );
                        }
                        self.complete(status);
                    }
                    Err(error) if foreground => {
                        eprintln!("Screenshot copy unavailable: {error:#}");
                        let detail = format!("{error:#}");
                        self.complete(message("Screenshot copy unavailable: {0}", &[&detail]));
                    }
                    Err(error) => self.capture_error(error),
                }
            }
            Event::CapturePin(result, origin) => {
                if let Err(error) = result.and_then(|(image, project)| {
                    self.pins.create_with_origin(
                        pins::PinRequest::Capture,
                        project,
                        image,
                        self.storage.client(),
                        false,
                        origin,
                    )
                }) {
                    self.capture_error(error);
                }
            }
            Event::CaptureRecognize(result) => {
                self.set_busy(false);
                if let Err(error) =
                    result.and_then(|image| self.analyze_image(image, vision::Mode::Recognize))
                {
                    self.capture_error(error);
                }
            }
            Event::CaptureFormula(result) => {
                self.set_busy(false);
                if let Err(error) = result.and_then(|image| self.recognize_formula(image)) {
                    self.capture_error(error);
                }
            }
            Event::EditorOpen(result, origin) => match result {
                Ok((image, project)) => {
                    if let Err(error) = self.pins.create_with_origin(
                        pins::PinRequest::CaptureEdit,
                        project,
                        image,
                        self.storage.client(),
                        true,
                        origin,
                    ) {
                        self.capture_error(error);
                    }
                }
                Err(error) => self.capture_error(error),
            },
            Event::EditorAction(action) => self.edit(action),
            Event::EditorRenderSlow(id, generation) => self.editor_render_slow(id, generation),
            Event::EditorRendered(id, result) => self.editor_rendered(id, result),
            Event::EditorOutput(id, result) => self.editor_output(id, result),
            Event::EditorRevisionSaved(id, result, origin) => {
                self.editor_revision_saved(id, result, origin)
            }
            Event::EditorOpenFile(owner, path) => self.open_editor_file(owner, path),
            Event::EditorFileOpened(owner, result) => self.editor_file_opened(owner, result),
            Event::Pins(message) => self.pin_message(message),
            Event::LongshotStart(result) => self.start_longshot(result),
            Event::Longshot(message) => self.longshot_message(message),
            Event::Vision(message) => self.vision_message(message),
            Event::RecordingStart(input) => self.start_recording(input),
            Event::Recordings(message) => self.recording_message(message),
            Event::ReconnectTray => self.reconnect_tray(),
        }
    }

    pub(super) fn sync_recording_tray(&self) {
        self.tray.set_recording(self.recordings.is_recording());
        self.tray.set_recording_paused(self.recordings.is_paused());
    }

    fn reconnect_tray(&mut self) {
        let scrolling = self.tray.get_scrolling();
        match create_tray(self.identity.product_name) {
            Ok(tray) => {
                tray.set_scrolling(scrolling);
                self.tray = tray;
                self.sync_recording_tray();
                if let Err(error) = self.tray.show() {
                    eprintln!("Clippy: Unable to restore system tray icon: {error}");
                }
            }
            Err(error) => {
                eprintln!("Clippy: Unable to recreate system tray icon: {error}");
            }
        }
    }

    fn toggle_panel(&mut self, activation_token: Option<String>) {
        if self.capture_selection.is_some() {
            return;
        }
        let wayland = clippy_platform::session::is_wayland();
        let decision = match &self.window {
            Some(window) => decide_toggle(
                true,
                window.get_show_settings(),
                window_has_focus(window),
                self.file_dialog_pending,
                wayland,
            ),
            None => decide_toggle(false, false, false, self.file_dialog_pending, wayland),
        };
        match decision {
            ToggleDecision::Hide => self.hide(),
            ToggleDecision::OpenPanel
            | ToggleDecision::RaiseExisting
            | ToggleDecision::RecreateWayland => {
                if let Err(error) = self.open_with_token(false, activation_token) {
                    eprintln!("Unable to open Clippy: {error}");
                }
            }
        }
    }

    fn open(&mut self, settings: bool) -> Result<()> {
        self.open_with_token(settings, None)
    }

    fn open_with_token(&mut self, settings: bool, activation_token: Option<String>) -> Result<()> {
        self.idle_reclaim.stop();
        self.attention_retry.stop();
        let wayland = clippy_platform::session::is_wayland();
        let existing_focused = self.window.as_ref().is_some_and(window_has_focus);
        let next_target =
            if should_refresh_paste_target(self.config.auto_paste, settings, existing_focused) {
                capture_target()
            } else {
                None
            };

        if let Some(window) = &self.window {
            if window.get_show_settings() == settings {
                if !settings && !existing_focused {
                    self.target = next_target;
                } else if settings {
                    self.target = None;
                }
                match decide_reopen_same_mode(
                    settings,
                    existing_focused,
                    self.file_dialog_pending,
                    wayland,
                ) {
                    ReopenExistingAction::ReuseInPlace => {
                        self.blur_hide.stop();
                        if settings {
                            window.set_settings_error(Default::default());
                            settings::show(window, self.identity);
                            self.update.show(window, self.identity);
                        }
                        raise_existing_window(window, !settings);
                        let _ = window.show();
                        return Ok(());
                    }
                    ReopenExistingAction::RecreateWayland => {
                        // winit 在 Wayland 上不支持对已创建表面 focus/raise，重建顶层表面以恢复到前台。
                        let preserved_target = self.target;
                        self.hide();
                        self.target = preserved_target;
                    }
                }
            } else {
                self.hide();
                self.target = next_target;
            }
        } else {
            self.target = next_target;
        }

        let _token = host::Activation::for_next_window(activation_token);

        self.panel_had_focus = false;
        self.blur_hide.stop();
        let window = AppWindow::new()?;
        window.set_product_name(self.identity.product_name.into());
        window.set_build_label(build_label(self.identity).into());
        window.set_auto_paste(self.config.auto_paste);
        window.set_show_settings(settings);
        window.set_busy(self.busy);
        window.set_file_dialog_pending(self.file_dialog_pending);
        window.set_settings_save_pending(self.settings_save_pending.is_some());
        #[cfg(target_os = "linux")]
        settings::show_portal_shortcuts(&window, &self.portal_shortcuts);
        window.set_action_status(tr(self.action_status.as_str()).into());
        window.set_shortcut_status(self.shortcut_status.clone().into());
        window.set_settings_error(Default::default());
        settings::connect(&window, &self.config, &self.paths);
        if settings {
            settings::show(&window, self.identity);
            self.update.show(&window, self.identity);
            update::connect(&window);
        }
        window.on_reload_history(|| use_app(App::reload));
        window.on_load_more(|| post(Event::LoadMore));
        window.on_dismiss_action_status(|| post(Event::DismissActionStatus));
        window.on_close_panel(|| post(Event::Hide));
        window.on_copy_item(|id, paste| use_app(|app| app.copy(id.as_str(), paste)));
        window.on_modify_item(|id, favorite| use_app(|app| app.modify(id.as_str(), favorite)));
        window.on_set_auto_paste(|value| use_app(|app| app.set_auto_paste(value)));
        window.on_authorize_paste(|| use_app(App::authorize));
        window.on_edit_history_image(|id| {
            if let Ok(id) = id.parse() {
                post(Event::Pins(pins::Message::History(
                    id,
                    pins::ImageDestination::Viewer,
                )));
            }
        });
        window.on_show_preview(|open| post(Event::Preview(preview::Message::Show(open))));
        window.on_preview_selection_changed(|| post(Event::Preview(preview::Message::Selection)));
        window.on_translate_preview(|text| {
            post(Event::Preview(preview::Message::Translate(
                text.to_string(),
            )));
        });
        window.on_translate_preview_local(|text| {
            post(Event::Preview(preview::Message::TranslateLocal(
                text.to_string(),
            )));
        });
        window.on_translate_preview_cloud(|text| {
            post(Event::Preview(preview::Message::TranslateCloud(
                text.to_string(),
            )));
        });
        window.on_copy_preview_text(|text| {
            post(Event::Preview(preview::Message::CopyText(text.to_string())));
        });
        window.on_history_viewport_changed(|first, end| {
            post(Event::Thumbnails(thumbnails::Message::Viewport(first, end)));
        });
        window.on_open_launcher(|| post(Event::Launcher(launcher::Message::OpenFromHistory)));
        window.on_pin_selected_item(|id| {
            if let Ok(id) = id.parse::<i64>() {
                post(Event::Pins(pins::Message::PinClip(id)));
            }
        });
        window.on_open_codec(|| post(Event::Codec(codec_pane::Message::Toggle)));
        window.window().on_close_requested(|| {
            post(Event::Hide);
            CloseRequestResponse::HideWindow
        });
        // 在阻塞等待合成器首次配置期间并行发起历史查询，缩短冷开启或重建后的内容首帧时间。
        let qa_panel = self.identity.channel == DistributionChannel::Qa;
        self.window = Some(window);
        self.reload();
        if let Err(error) = self
            .window
            .as_ref()
            .expect("panel window registered")
            .show()
        {
            self.hide();
            return Err(error.into());
        }
        if wayland {
            self.attention_retry
                .start(TimerMode::SingleShot, Duration::from_millis(120), || {
                    use_app(App::request_attention_if_unfocused)
                });
        } else if let Some(window) = &self.window {
            raise_existing_window(window, false);
        }
        if qa_panel {
            eprintln!("panel_shown");
        }
        Ok(())
    }

    fn request_attention_if_unfocused(&mut self) {
        let Some(window) = &self.window else {
            return;
        };
        let show_settings = window.get_show_settings();
        let title = if show_settings {
            tr("Clippy Settings")
        } else {
            self.identity.product_name
        };
        host::request_window_attention(window, title, !show_settings);
    }

    fn hide(&mut self) {
        self.panel_had_focus = false;
        self.blur_hide.stop();
        self.history_pending = None;
        self.history_retry.stop();
        self.attention_retry.stop();
        self.preview.select(None);
        self.thumbnails.clear();
        if let Some(window) = self.window.take() {
            window.set_loading_more(false);
            window.set_clips(ModelRc::default());
            window.set_preview(crate::ClipPreview::default());
            if self.file_dialog_pending {
                // 选择器准备期间可能仍持有底层窗口，不能依赖销毁来隐藏它。
                window
                    .window()
                    .with_winit_window(|window| window.set_visible(false));
            }
            let _ = window.hide();
            if self.identity.channel == DistributionChannel::Qa {
                eprintln!("panel_hidden");
            }
        }
        self.target = None;
        self.schedule_idle_reclaim();
    }

    fn has_active_windows_or_tasks(&self) -> bool {
        self.window.is_some()
            || self.busy
            || self.file_dialog_pending
            || self.archive_export.is_some()
            || self.capture_selection.is_some()
            || self.capture_after_close.is_some()
            || self.capture_clipboard_views.is_some()
            || self.editor.is_some()
            || self.editor_import_pending
            || self.pins.has_active_ui()
            || self.longshot.is_some()
            || self.vision.has_active_work()
            || self.recordings.has_active_work()
            || self.codec.is_open()
            || self.tools.is_open()
            || self.launcher.is_open()
    }

    pub(super) fn schedule_idle_reclaim(&self) {
        self.idle_reclaim.stop();
        if self.has_active_windows_or_tasks() {
            return;
        }
        self.idle_reclaim
            .start(TimerMode::SingleShot, Duration::from_millis(1500), || {
                use_app(|app| {
                    if !app.has_active_windows_or_tasks() {
                        crate::memory::reclaim_unused();
                    }
                });
            });
    }

    fn can_auto_hide_on_blur(&self) -> bool {
        let Some(window) = &self.window else {
            return false;
        };
        should_auto_hide_on_blur(
            window.get_show_settings(),
            self.codec.is_open(),
            window.get_preview_open(),
            self.tools.is_open(),
            self.launcher.is_open(),
            self.file_dialog_pending,
            self.busy,
            self.capture_selection.is_some()
                || self.capture_after_close.is_some()
                || self.longshot.is_some()
                || self.editor_import_pending,
            self.pins.has_focused_window() || self.editor.is_some(),
        )
    }

    fn handle_window_focus(&mut self, owner: Weak<AppWindow>, focused: bool) {
        let is_current_window = owner.upgrade().is_some_and(|candidate| {
            self.window
                .as_ref()
                .is_some_and(|active| std::ptr::eq(candidate.window(), active.window()))
        });
        if !is_current_window {
            return;
        }
        if focused {
            self.blur_hide.stop();
            self.attention_retry.stop();
            if self
                .window
                .as_ref()
                .is_some_and(|window| !window.get_show_settings())
            {
                self.panel_had_focus = true;
            }
            return;
        }
        if !self.panel_had_focus || !self.can_auto_hide_on_blur() {
            return;
        }
        self.blur_hide
            .start(TimerMode::SingleShot, BLUR_HIDE_DELAY, || {
                use_app(|app| {
                    let still_unfocused = app
                        .window
                        .as_ref()
                        .is_some_and(|window| !window_has_focus(window));
                    if app.panel_had_focus && still_unfocused && app.can_auto_hide_on_blur() {
                        app.hide();
                    }
                });
            });
    }

    fn reload(&mut self) {
        self.schedule_history_query(HistoryQuerySpec::Reload);
    }

    fn refresh_loaded_history(&mut self) {
        let Some(window) = &self.window else { return };
        if matches!(self.history_pending, Some(HistoryQuerySpec::Reload)) {
            self.reload();
            return;
        }
        let loaded = i64::try_from(window.get_clips().row_count()).unwrap_or(i64::MAX);
        let mut limit = loaded.max(HISTORY_PAGE_SIZE);
        let anchor = (window.get_history_scroll_position() as i64)
            .max(i64::from(window.get_selected_index()));
        if matches!(self.history_pending, Some(HistoryQuerySpec::Append { .. }))
            || (anchor >= (loaded - 10).max(1) && loaded > 0)
        {
            // 接近页尾时留出新条目插入所需的空间，保住可见行和选中行。
            limit = limit.saturating_add(HISTORY_PAGE_SIZE);
        }
        if let Some(HistoryQuerySpec::Refresh { limit: pending }) = self.history_pending {
            limit = limit.max(pending);
        }
        self.schedule_history_query(HistoryQuerySpec::Refresh { limit });
    }

    fn load_more(&mut self) {
        let Some(window) = &self.window else { return };
        if self.history_in_flight
            || window.get_loading_history()
            || window.get_loading_more()
            || !window.get_can_load_more()
        {
            return;
        }
        let offset = i64::try_from(window.get_clips().row_count()).unwrap_or(i64::MAX);
        window.set_loading_more(true);
        self.schedule_history_query(HistoryQuerySpec::Append { offset });
    }

    fn schedule_history_query(&mut self, spec: HistoryQuerySpec) {
        let Some(window) = &self.window else { return };
        if !matches!(spec, HistoryQuerySpec::Append { .. }) {
            window.set_loading_history(true);
            window.set_loading_more(false);
        }
        self.generation += 1;
        self.history_pending = Some(spec);
        if !self.history_in_flight && !self.history_retry.running() {
            self.request_history();
        }
    }

    fn request_history(&mut self) {
        let Some(window) = &self.window else {
            self.history_pending = None;
            return;
        };
        let Some(spec) = self.history_pending else {
            return;
        };
        let query = window.get_query();
        let query = (!query.is_empty()).then(|| query.to_string());
        let favorites = window.get_favorites_only();
        let append = matches!(spec, HistoryQuerySpec::Append { .. });
        let request = match spec {
            HistoryQuerySpec::Refresh { limit } => Ok(ClipListRequest::refresh_prefix(
                self.generation,
                query,
                favorites,
                limit,
            )),
            HistoryQuerySpec::Reload | HistoryQuerySpec::Append { .. } => {
                let offset = match spec {
                    HistoryQuerySpec::Append { offset } => offset,
                    _ => 0,
                };
                ClipListRequest::new(self.generation, query, favorites, offset, HISTORY_PAGE_SIZE)
            }
        };
        let result = request.and_then(|request| {
            self.storage
                .client()
                .list_clips_page(request, move |generation, result| {
                    post(Event::HistoryPage {
                        generation,
                        append,
                        result,
                    })
                })
        });
        match result {
            Ok(()) => {
                self.history_in_flight = true;
                self.history_retry.stop();
            }
            Err(StorageDispatchError::QueueFull) => {
                if !self.history_retry.running() {
                    self.history_retry.start(
                        TimerMode::Repeated,
                        Duration::from_millis(32),
                        || use_app(App::request_history),
                    );
                }
            }
            Err(error) => {
                self.history_pending = None;
                self.history_retry.stop();
                window.set_loading_history(false);
                window.set_loading_more(false);
                self.status(message("History unavailable: {0}", &[&error]));
            }
        }
    }

    fn copy(&mut self, id: &str, paste: bool) {
        if self.busy || id.is_empty() || self.window.as_ref().unwrap().get_loading_history() {
            return;
        }
        let id = id
            .parse()
            .expect("The clipboard model carries database IDs");
        let target = if paste && self.config.auto_paste {
            self.target
        } else {
            None
        };
        match self.clipboard.submit_from(
            clipboard::Request::Copy { id, target },
            self.window.as_ref().unwrap().window(),
        ) {
            Ok(()) => self.set_busy(true),
            Err(error) => self.status(error.to_string()),
        }
    }

    fn modify(&mut self, id: &str, favorite: bool) {
        if self.busy || id.is_empty() {
            return;
        }
        let id = id
            .parse()
            .expect("The clipboard model carries database IDs");
        let result = self.storage.client().execute(
            move |database| {
                if favorite {
                    database.toggle_favorite(id).map(|_| ())
                } else {
                    database.delete_clip(id)
                }
            },
            |result| post(Event::Changed(result)),
        );
        if let Err(error) = result {
            self.status(message("Could not update history: {0}", &[&error]));
        }
    }

    fn set_auto_paste(&mut self, value: bool) {
        let next = AppConfig {
            auto_paste: value,
            ..self.config.clone()
        };
        if let Err(error) = self.save_config(&next) {
            self.set_settings_error(message("Could not save settings: {0}", &[&error]));
            return;
        }
        self.config = next;
        if let Some(window) = &self.window {
            window.set_auto_paste(value);
        }
        if !value {
            self.target = None;
            let _ = self.clipboard.submit(clipboard::Request::ClosePermission);
        }
        settings::sync_overview(self);
    }

    fn save_config(&self, config: &AppConfig) -> Result<()> {
        anyhow::ensure!(
            self.settings_save_pending.is_none(),
            tr("Wait for the shortcut save to finish").to_owned()
        );
        Self::write_config(&self.paths.config_file, config)
    }

    fn write_config(path: &Path, config: &AppConfig) -> Result<()> {
        // 保留固定 `.tmp` 目标名以兼容 X11 故障注入契约（config.tmp）；
        // `write_private` 内部已使用 PID + 原子计数 + `O_NOFOLLOW` 临时文件原子替换 `temporary`。
        let temporary = path.with_extension("tmp");
        write_private(&temporary, serialize_config_json(config)?.as_bytes())?;
        if let Err(error) = commit_private_replacement(&temporary, path) {
            let _ = fs::remove_file(&temporary);
            return Err(error.into());
        }
        Ok(())
    }

    fn authorize(&mut self) {
        let available = self.config.auto_paste;
        #[cfg(target_os = "linux")]
        let available = available || clippy_platform::session::is_wayland();
        if !self.busy && available {
            match self.clipboard.submit(clipboard::Request::Authorize) {
                Ok(()) => self.set_busy(true),
                Err(error) => self.set_settings_error(error.to_string()),
            }
        }
    }

    fn finish_settings_permission(&mut self, result: Result<()>) {
        self.set_busy(false);
        self.settings_result(result.map(|()| String::new()));
        self.schedule_idle_reclaim();
    }

    fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
        if let Some(window) = &self.window {
            window.set_busy(busy);
        }
    }

    fn status(&mut self, message: impl Into<SharedString>) {
        self.action_status = message.into();
        if let Some(window) = &self.window {
            window.set_action_status(tr(self.action_status.as_str()).into());
        }
    }

    fn complete(&mut self, message: impl Into<slint::SharedString>) {
        self.set_busy(false);
        self.status(message);
        self.schedule_idle_reclaim();
    }

    fn complete_silent(&mut self) {
        self.set_busy(false);
        self.schedule_idle_reclaim();
    }

    fn start_capture(&mut self) {
        self.start_capture_with_handoff(None);
    }

    fn start_capture_with_handoff(&mut self, handoff: Option<CaptureHandoff>) {
        self.delayed_capture.stop();
        if self.longshot.is_some() {
            if let Some(done) = handoff {
                done();
            }
            self.longshot_message(longshot::Message::Action(longshot::Action::Finish));
            return;
        }
        if self.busy {
            return;
        }
        let started = Instant::now();
        let cancellation = self.capture_shutdown.clone();
        let panel = self.window.is_some() || self.launcher.is_open();
        self.set_busy(true);
        self.launcher.close();
        self.hide();
        if panel {
            Timer::single_shot(Duration::from_millis(32), move || {
                if let Err(error) = capture::start(started, cancellation, handoff) {
                    use_app(|app| app.capture_error(error.into()));
                }
            });
        } else if let Err(error) = capture::start(started, cancellation, handoff) {
            self.capture_error(error.into());
        }
    }

    fn save_screens(&mut self) {
        if self.busy {
            return;
        }
        self.delayed_capture.stop();
        let target =
            SaveTarget::from_config(&self.config, &self.paths.screenshot_default(self.identity));
        let panel = self.window.is_some();
        self.set_busy(true);
        self.hide();
        if panel {
            Timer::single_shot(Duration::from_millis(32), move || {
                if let Err(error) = capture::save_screens(target) {
                    use_app(|app| app.capture_error(error.into()));
                }
            });
        } else if let Err(error) = capture::save_screens(target) {
            self.capture_error(error.into());
        }
    }

    fn capture_error(&mut self, error: anyhow::Error) {
        self.capture_clipboard_views.take();
        eprintln!("Screenshot unavailable: {error:#}");
        self.complete(format!("Screenshot unavailable: {error:#}"));
        if let Err(error) = self.open(false) {
            eprintln!("Unable to open Clippy: {error}");
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToggleDecision {
    Hide,
    OpenPanel,
    RaiseExisting,
    RecreateWayland,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReopenExistingAction {
    ReuseInPlace,
    RecreateWayland,
}

fn decide_toggle(
    has_window: bool,
    show_settings: bool,
    focused: bool,
    file_dialog_pending: bool,
    wayland: bool,
) -> ToggleDecision {
    if !has_window || show_settings {
        return ToggleDecision::OpenPanel;
    }
    if focused {
        return ToggleDecision::Hide;
    }
    if wayland && !file_dialog_pending {
        ToggleDecision::RecreateWayland
    } else {
        ToggleDecision::RaiseExisting
    }
}

fn decide_reopen_same_mode(
    settings: bool,
    focused: bool,
    file_dialog_pending: bool,
    wayland: bool,
) -> ReopenExistingAction {
    if !settings && wayland && !file_dialog_pending && !focused {
        ReopenExistingAction::RecreateWayland
    } else {
        ReopenExistingAction::ReuseInPlace
    }
}

fn should_pin_selected(
    has_window: bool,
    show_settings: bool,
    loading_history: bool,
    focused: bool,
) -> bool {
    has_window && !show_settings && !loading_history && focused
}

fn should_refresh_paste_target(
    auto_paste: bool,
    settings: bool,
    existing_window_focused: bool,
) -> bool {
    auto_paste && !settings && !existing_window_focused
}

/// 仅当主列表窗口无任何打开中的子栏/模态流程时，失去焦点后自动隐藏（对齐 legacy onWindowBlur）。
#[allow(clippy::too_many_arguments)]
fn should_auto_hide_on_blur(
    show_settings: bool,
    codec_open: bool,
    preview_open: bool,
    tools_open: bool,
    launcher_open: bool,
    file_dialog_pending: bool,
    busy: bool,
    capturing: bool,
    owned_window_focused: bool,
) -> bool {
    !show_settings
        && !codec_open
        && !preview_open
        && !tools_open
        && !launcher_open
        && !file_dialog_pending
        && !busy
        && !capturing
        && !owned_window_focused
}

/// 刷新或删除条目后恢复选中行：原 ID 仍在则跟随原条目，否则钳位至同位置后继而非跳回第 0 行。
fn compute_next_selection(
    rows: &[crate::ClipRow],
    prev_id: &str,
    prev_index: i32,
) -> (i32, SharedString) {
    if rows.is_empty() {
        return (-1, SharedString::default());
    }
    let next_index = rows
        .iter()
        .position(|row| !prev_id.is_empty() && row.id.as_str() == prev_id)
        .unwrap_or_else(|| {
            if prev_index < 0 {
                0
            } else {
                usize::try_from(prev_index).unwrap_or(0).min(rows.len() - 1)
            }
        });
    (next_index as i32, rows[next_index].id.clone())
}

/// 让原来位于视口顶部的条目继续停在相同的像素位置。
fn history_scroll_after_refresh(
    previous: ModelRc<ClipRow>,
    next: &[ClipRow],
    position: f32,
) -> f32 {
    let index = position.floor() as usize;
    if index == 0 {
        return position;
    }
    previous
        .row_data(index)
        .and_then(|row| next.iter().position(|item| item.id == row.id))
        .map_or(position, |index| index as f32 + position.fract())
}

fn window_has_focus(window: &AppWindow) -> bool {
    window
        .window()
        .with_winit_window(|native| native.has_focus() && !native.is_minimized().unwrap_or(false))
        .unwrap_or(false)
}

fn raise_existing_window(window: &AppWindow, focus_history: bool) {
    let wayland = clippy_platform::session::is_wayland();
    let _ = window.window().with_winit_window(|native| {
        if wayland {
            if !native.has_focus() {
                native.request_user_attention(Some(
                    slint::winit_030::winit::window::UserAttentionType::Informational,
                ));
            }
        } else {
            native.set_minimized(false);
            native.set_visible(true);
            native.focus_window();
        }
    });
    if focus_history {
        window.set_history_focus_request(window.get_history_focus_request() + 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_keeps_the_deep_viewport_and_selection_when_new_history_is_prepended() {
        let rows = (0..250)
            .map(|index| ClipRow {
                id: index.to_string().into(),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let previous = ModelRc::new(VecModel::from(rows.clone()));
        let mut refreshed = rows;
        refreshed.insert(
            0,
            ClipRow {
                id: "new".into(),
                ..Default::default()
            },
        );
        assert_eq!(
            history_scroll_after_refresh(previous.clone(), &refreshed, 220.25),
            221.25
        );
        assert_eq!(
            compute_next_selection(&refreshed, "229", 229),
            (230, "229".into())
        );
        assert_eq!(history_scroll_after_refresh(previous, &refreshed, 0.0), 0.0);
    }

    #[test]
    fn toggle_hides_focused_panel_and_raises_or_recreates_unfocused_panel() {
        assert_eq!(
            decide_toggle(false, false, false, false, true),
            ToggleDecision::OpenPanel
        );
        assert_eq!(
            decide_toggle(true, true, true, false, true),
            ToggleDecision::OpenPanel
        );
        assert_eq!(
            decide_toggle(true, false, true, false, true),
            ToggleDecision::Hide
        );
        assert_eq!(
            decide_toggle(true, false, true, false, false),
            ToggleDecision::Hide
        );
        assert_eq!(
            decide_toggle(true, false, false, false, true),
            ToggleDecision::RecreateWayland
        );
        assert_eq!(
            decide_toggle(true, false, false, true, true),
            ToggleDecision::RaiseExisting
        );
        assert_eq!(
            decide_toggle(true, false, false, false, false),
            ToggleDecision::RaiseExisting
        );
    }

    #[test]
    fn explicit_reopen_recreates_unfocused_wayland_panel_without_losing_settings() {
        assert_eq!(
            decide_reopen_same_mode(false, false, false, true),
            ReopenExistingAction::RecreateWayland
        );
        assert_eq!(
            decide_reopen_same_mode(false, true, false, true),
            ReopenExistingAction::ReuseInPlace
        );
        assert_eq!(
            decide_reopen_same_mode(true, false, false, true),
            ReopenExistingAction::ReuseInPlace
        );
        assert_eq!(
            decide_reopen_same_mode(false, false, false, false),
            ReopenExistingAction::ReuseInPlace
        );
    }

    #[test]
    fn pin_only_targets_selected_row_when_panel_has_focus_and_excludes_self_paste() {
        assert!(should_pin_selected(true, false, false, true));
        assert!(!should_pin_selected(true, false, false, false));
        assert!(!should_pin_selected(true, true, false, true));
        assert!(!should_pin_selected(true, false, true, true));
        assert!(!should_pin_selected(false, false, false, false));

        assert!(should_refresh_paste_target(true, false, false));
        assert!(!should_refresh_paste_target(true, false, true));
        assert!(!should_refresh_paste_target(true, true, false));
        assert!(!should_refresh_paste_target(false, false, false));
    }

    #[test]
    fn blur_auto_hide_requires_panel_without_open_sidebars_or_modals() {
        assert!(should_auto_hide_on_blur(
            false, false, false, false, false, false, false, false, false
        ));
        assert!(!should_auto_hide_on_blur(
            true, false, false, false, false, false, false, false, false
        ));
        assert!(!should_auto_hide_on_blur(
            false, true, false, false, false, false, false, false, false
        ));
        assert!(!should_auto_hide_on_blur(
            false, false, true, false, false, false, false, false, false
        ));
        assert!(!should_auto_hide_on_blur(
            false, false, false, true, false, false, false, false, false
        ));
        assert!(!should_auto_hide_on_blur(
            false, false, false, false, true, false, false, false, false
        ));
        assert!(!should_auto_hide_on_blur(
            false, false, false, false, false, true, false, false, false
        ));
        assert!(!should_auto_hide_on_blur(
            false, false, false, false, false, false, true, false, false
        ));
        assert!(!should_auto_hide_on_blur(
            false, false, false, false, false, false, false, true, false
        ));
        assert!(!should_auto_hide_on_blur(
            false, false, false, false, false, false, false, false, true
        ));
    }

    #[test]
    fn selection_follows_id_or_clamps_to_successor_index_after_delete() {
        let make = |id: &str| crate::ClipRow {
            id: id.into(),
            ..Default::default()
        };
        let rows = vec![make("10"), make("9"), make("8")];
        assert_eq!(
            compute_next_selection(&rows, "9", 0),
            (1, SharedString::from("9"))
        );
        assert_eq!(
            compute_next_selection(&rows, "deleted", 1),
            (1, SharedString::from("9"))
        );
        assert_eq!(
            compute_next_selection(&rows, "deleted", 9),
            (2, SharedString::from("8"))
        );
        assert_eq!(
            compute_next_selection(&rows, "", -1),
            (0, SharedString::from("10"))
        );
        assert_eq!(
            compute_next_selection(&[], "9", 1),
            (-1, SharedString::default())
        );
    }
}
