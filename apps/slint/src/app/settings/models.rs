//! 设置页中的离线模型下载、取消与清理管理（PP-OCRv6 与 CTranslate2 双语模型包）。

use super::{ocr_status, send, App, AppWindow, Message, SETTINGS_UI};
use crate::locale::{message, tr};
use crate::OfflineModelItem;
use anyhow::{anyhow, ensure, Result};
use clippy_platform::paths::AppPaths;
use clippy_translate::{
    models::{
        delete_ocr_models, delete_translate_model, download_ocr_models, download_translate_model,
        ocr_models_installed, translate_model_installed, ModelDownloadError, OcrDownloadProgress,
    },
    shutdown_offline_worker,
};
use slint::{ComponentHandle, ModelRc, VecModel, Weak};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

const PROGRESS_THROTTLE: Duration = Duration::from_millis(120);

#[derive(Default)]
pub(super) struct ModelUiState {
    pub(super) installed: HashMap<String, bool>,
    pub(super) downloads: HashMap<String, ActiveDownload>,
    pub(super) errors: HashMap<String, String>,
}

pub(super) struct ActiveDownload {
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) progress: String,
}

fn model_specs() -> [(&'static str, &'static str, &'static str); 3] {
    [
        ("ocr", tr("PP-OCRv6 Offline OCR"), "~38 MB"),
        ("en-zh", tr("English → Chinese (CTranslate2)"), "~67 MB"),
        ("zh-en", tr("Chinese → English (CTranslate2)"), "~71 MB"),
    ]
}

fn refresh_installed(paths: &AppPaths) {
    let entries: Vec<(&'static str, bool)> = model_specs()
        .into_iter()
        .map(|(id, _, _)| {
            let installed = match id {
                "ocr" => ocr_models_installed(&paths.ocr_models_dir),
                pair => translate_model_installed(&paths.translate_models_dir, pair),
            };
            (id, installed)
        })
        .collect();
    SETTINGS_UI.with(|state| {
        let mut s = state.borrow_mut();
        s.models.installed.clear();
        for (id, installed) in entries {
            s.models.installed.insert(id.to_string(), installed);
        }
    });
}

fn render_window(window: &AppWindow, paths: &AppPaths) {
    let needs_refresh = SETTINGS_UI.with(|state| state.borrow().models.installed.is_empty());
    if needs_refresh {
        refresh_installed(paths);
    }
    window.set_models_dir_path(paths.models_dir.display().to_string().into());
    let items: Vec<OfflineModelItem> = SETTINGS_UI.with(|state| {
        let s = state.borrow();
        model_specs()
            .into_iter()
            .map(|(id, name, size_label)| {
                let installed = s.models.installed.get(id).copied().unwrap_or(false);
                let active = s.models.downloads.get(id);
                let error = s.models.errors.get(id).cloned().unwrap_or_default();
                let status_text = if active.is_some() {
                    String::new()
                } else if !error.is_empty() {
                    error
                } else if installed {
                    tr("Ready").to_string()
                } else {
                    String::new()
                };
                OfflineModelItem {
                    id: id.into(),
                    name: name.into(),
                    size_label: size_label.into(),
                    installed,
                    downloading: active.is_some(),
                    progress_text: active
                        .map(|entry| entry.progress.clone())
                        .unwrap_or_default()
                        .into(),
                    status_text: status_text.into(),
                }
            })
            .collect()
    });
    window.set_offline_models(ModelRc::new(VecModel::from(items)));
}

pub(super) fn sync_window(window: &AppWindow, paths: &AppPaths) {
    refresh_installed(paths);
    render_window(window, paths);
}

pub(super) fn handle_action(app: &mut App, action: &str, model_id: &str) -> Result<()> {
    let Some(window) = app.window.as_ref().map(ComponentHandle::as_weak) else {
        return Ok(());
    };
    match action.trim() {
        "download" => start_download(app, window, model_id),
        "cancel" => {
            cancel_download(app, window, model_id);
            Ok(())
        }
        "delete" => delete_one(app, window, model_id),
        "clear-all" => clear_all(app, window),
        _ => Ok(()),
    }
}

fn start_download(app: &mut App, owner: Weak<AppWindow>, model_id: &str) -> Result<()> {
    ensure!(
        matches!(model_id, "ocr" | "en-zh" | "zh-en"),
        "Unknown offline model"
    );
    let already_downloading = SETTINGS_UI.with(|state| {
        let mut s = state.borrow_mut();
        if s.models.downloads.contains_key(model_id) {
            return true;
        }
        s.models.errors.remove(model_id);
        s.models.downloads.insert(
            model_id.to_string(),
            ActiveDownload {
                cancel: Arc::new(AtomicBool::new(false)),
                progress: tr("Starting download…").to_string(),
            },
        );
        false
    });
    ensure!(!already_downloading, tr("Model is already downloading"));

    let cancel = SETTINGS_UI.with(|state| {
        state
            .borrow()
            .models
            .downloads
            .get(model_id)
            .expect("刚插入下载项")
            .cancel
            .clone()
    });
    if let Some(window) = owner.upgrade() {
        render_window(&window, &app.paths);
    }

    match model_id {
        "ocr" => app.vision.reset_ocr_worker(),
        _ => shutdown_offline_worker(),
    }

    let id = model_id.to_string();
    let paths = app.paths.clone();
    let spawn_owner = owner.clone();
    if let Err(error) = thread::Builder::new()
        .name(format!("clippy-model-dl-{id}"))
        .spawn(move || {
            let outcome = match id.as_str() {
                "ocr" => run_ocr_download(&spawn_owner, &id, &paths, &cancel),
                pair => run_translate_download(&spawn_owner, &id, pair, &paths, &cancel),
            };
            send(Message::ModelFinished(spawn_owner, id, outcome));
        })
    {
        SETTINGS_UI.with(|state| {
            state.borrow_mut().models.downloads.remove(model_id);
        });
        if let Some(window) = owner.upgrade() {
            render_window(&window, &app.paths);
        }
        return Err(error.into());
    }
    app.clear_settings_error();
    Ok(())
}

fn run_ocr_download(
    owner: &Weak<AppWindow>,
    id: &str,
    paths: &AppPaths,
    cancel: &AtomicBool,
) -> std::result::Result<(), String> {
    let mut last_sent = Instant::now() - PROGRESS_THROTTLE;
    download_ocr_models(
        &paths.ocr_models_dir,
        cancel,
        &mut |progress: OcrDownloadProgress<'_>| {
            if last_sent.elapsed() >= PROGRESS_THROTTLE
                || progress
                    .total_bytes
                    .is_some_and(|total| progress.downloaded_bytes >= total)
            {
                last_sent = Instant::now();
                let text = format_ocr_progress(&progress);
                send(Message::ModelProgress(owner.clone(), id.to_string(), text));
            }
        },
    )
    .map_err(format_download_error)
}

fn run_translate_download(
    owner: &Weak<AppWindow>,
    id: &str,
    pair: &str,
    paths: &AppPaths,
    cancel: &AtomicBool,
) -> std::result::Result<(), String> {
    let mut last_sent = Instant::now() - PROGRESS_THROTTLE;
    let outcome = download_translate_model(
        pair,
        &paths.translate_models_dir,
        cancel,
        &mut |downloaded, total| {
            let at_end = total.is_some_and(|expected| downloaded >= expected);
            if last_sent.elapsed() >= PROGRESS_THROTTLE || at_end {
                last_sent = Instant::now();
                let text = if at_end {
                    tr("Extracting and verifying model…").to_string()
                } else {
                    format_byte_progress(downloaded, total)
                };
                send(Message::ModelProgress(owner.clone(), id.to_string(), text));
            }
        },
    );
    outcome.map_err(format_download_error)
}

fn cancel_download(app: &mut App, owner: Weak<AppWindow>, model_id: &str) {
    SETTINGS_UI.with(|state| {
        let mut s = state.borrow_mut();
        if let Some(entry) = s.models.downloads.get_mut(model_id) {
            entry.cancel.store(true, Ordering::Release);
            entry.progress = tr("Cancelling…").to_string();
        }
    });
    if let Some(window) = owner.upgrade() {
        render_window(&window, &app.paths);
    }
}

fn delete_one(app: &mut App, owner: Weak<AppWindow>, model_id: &str) -> Result<()> {
    let busy_downloading =
        SETTINGS_UI.with(|state| state.borrow().models.downloads.contains_key(model_id));
    ensure!(
        !busy_downloading,
        tr("Cancel the active download before deleting this model")
    );
    match model_id {
        "ocr" => {
            app.vision.reset_ocr_worker();
            delete_ocr_models(&app.paths.ocr_models_dir).map_err(|error| anyhow!("{error}"))?;
            ocr_status::refresh(app, owner.clone());
        }
        "en-zh" | "zh-en" => {
            shutdown_offline_worker();
            delete_translate_model(model_id, &app.paths.translate_models_dir)
                .map_err(|error| anyhow!("{error}"))?;
        }
        _ => anyhow::bail!("Unknown offline model"),
    }
    SETTINGS_UI.with(|state| {
        state.borrow_mut().models.errors.remove(model_id);
    });
    if let Some(window) = owner.upgrade() {
        sync_window(&window, &app.paths);
    }
    app.clear_settings_error();
    Ok(())
}

fn clear_all(app: &mut App, owner: Weak<AppWindow>) -> Result<()> {
    let any_downloading = SETTINGS_UI.with(|state| !state.borrow().models.downloads.is_empty());
    ensure!(
        !any_downloading,
        tr("Cancel active downloads before clearing all models")
    );
    app.vision.reset_ocr_worker();
    shutdown_offline_worker();
    crate::clean_models(app.identity)?;
    SETTINGS_UI.with(|state| {
        state.borrow_mut().models.errors.clear();
    });
    ocr_status::refresh(app, owner.clone());
    if let Some(window) = owner.upgrade() {
        sync_window(&window, &app.paths);
    }
    app.clear_settings_error();
    Ok(())
}

pub(super) fn on_progress(
    app: &App,
    owner: Weak<AppWindow>,
    model_id: String,
    progress_text: String,
) {
    SETTINGS_UI.with(|state| {
        let mut s = state.borrow_mut();
        if let Some(entry) = s.models.downloads.get_mut(&model_id) {
            entry.progress = progress_text;
        }
    });
    if let Some(window) = owner.upgrade() {
        render_window(&window, &app.paths);
    }
}

pub(super) fn on_finished(
    app: &mut App,
    owner: Weak<AppWindow>,
    model_id: String,
    outcome: std::result::Result<(), String>,
) {
    SETTINGS_UI.with(|state| {
        let mut s = state.borrow_mut();
        s.models.downloads.remove(&model_id);
        match &outcome {
            Ok(()) => {
                s.models.errors.remove(&model_id);
            }
            Err(error) => {
                s.models.errors.insert(model_id.clone(), error.clone());
            }
        }
    });
    if outcome.is_ok() {
        match model_id.as_str() {
            "ocr" => app.vision.reset_ocr_worker(),
            _ => shutdown_offline_worker(),
        }
    }
    if let Some(window) = owner.upgrade() {
        sync_window(&window, &app.paths);
    }
    if model_id == "ocr" {
        ocr_status::refresh(app, owner);
    }
    match outcome {
        Ok(()) => app.clear_settings_error(),
        Err(error) => app.set_settings_error(error),
    }
}

fn format_ocr_progress(progress: &OcrDownloadProgress<'_>) -> String {
    let bytes_part = format_byte_progress(progress.downloaded_bytes, progress.total_bytes);
    format!(
        "({}/{}) {} · {bytes_part}",
        progress.file_index, progress.total_files, progress.file_name
    )
}

fn format_byte_progress(downloaded: u64, total: Option<u64>) -> String {
    let downloaded_mb = downloaded as f64 / (1024.0 * 1024.0);
    match total {
        Some(expected) if expected > 0 => {
            let total_mb = expected as f64 / (1024.0 * 1024.0);
            let pct = (downloaded.saturating_mul(100) / expected).min(100);
            format!("{downloaded_mb:.1} / {total_mb:.1} MB ({pct}%)")
        }
        _ => format!("{downloaded_mb:.1} MB"),
    }
}

fn format_download_error(error: ModelDownloadError) -> String {
    match error {
        ModelDownloadError::Cancelled => tr("Download cancelled").to_string(),
        ModelDownloadError::ChecksumMismatch { file } => {
            message("Checksum mismatch for {0}", &[&file])
        }
        ModelDownloadError::HttpStatus(status) => {
            message("Download server returned HTTP {0}", &[&status])
        }
        ModelDownloadError::Network(detail) => {
            message("Model network request failed: {0}", &[&detail])
        }
        ModelDownloadError::InvalidUrl => tr("Invalid model URL or unsupported scheme").to_string(),
        ModelDownloadError::InvalidArchive(detail) => {
            message("Invalid model archive: {0}", &[&detail])
        }
        ModelDownloadError::UnknownModel(pair) => {
            message("Unknown translation model pair: {0}", &[&pair])
        }
        ModelDownloadError::Io(detail) => message("Model storage error: {0}", &[&detail]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clippy_platform::identity::PRODUCTION_IDENTITY;

    #[test]
    fn refresh_installed_populates_and_updates_cached_model_states() {
        let root = tempfile::tempdir().unwrap();
        let paths = AppPaths::from_data_root(root.path(), &PRODUCTION_IDENTITY);

        refresh_installed(&paths);
        SETTINGS_UI.with(|state| {
            let s = state.borrow();
            assert_eq!(s.models.installed.get("ocr"), Some(&false));
            assert_eq!(s.models.installed.get("en-zh"), Some(&false));
            assert_eq!(s.models.installed.get("zh-en"), Some(&false));
        });

        let en_zh_dir = paths.translate_models_dir.join("en-zh");
        std::fs::create_dir_all(&en_zh_dir).unwrap();
        std::fs::write(en_zh_dir.join("model.bin"), b"stub").unwrap();
        std::fs::write(en_zh_dir.join("sentencepiece.model"), b"stub").unwrap();

        refresh_installed(&paths);
        SETTINGS_UI.with(|state| {
            let s = state.borrow();
            assert_eq!(s.models.installed.get("ocr"), Some(&false));
            assert_eq!(s.models.installed.get("en-zh"), Some(&true));
            assert_eq!(s.models.installed.get("zh-en"), Some(&false));
        });
    }
}
