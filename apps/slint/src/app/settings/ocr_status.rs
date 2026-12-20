use super::{send, App, AppWindow, Message, OcrStatus};
use crate::locale::{message, tr};
use clippy_vision::{
    health_status, invalidate_executable_cache, NativeOcr, OcrHealthStatus, MISSING_MODELS_MESSAGE,
    NATIVE_OCR_ENGINE_ID,
};
use slint::Weak;
#[cfg(target_os = "linux")]
use std::process::Command;
use std::{
    sync::Arc,
    thread::{self, JoinHandle},
};

#[derive(Default)]
pub(in crate::app) struct OcrChecks {
    worker: Option<JoinHandle<()>>,
    next: Option<(Weak<AppWindow>, Target)>,
}

enum Target {
    Disabled,
    Bundled {
        native: Arc<NativeOcr>,
        unsaved: bool,
    },
    System {
        unsaved: bool,
    },
}

pub(super) fn refresh(app: &mut App, owner: Weak<AppWindow>) {
    refresh_for_candidate(app, owner, None);
}

pub(super) fn refresh_for_candidate(
    app: &mut App,
    owner: Weak<AppWindow>,
    candidate: Option<&str>,
) {
    let Some(window) = owner.upgrade() else {
        return;
    };
    let enabled = match candidate {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed == "1" || trimmed.starts_with("1|") {
                true
            } else if trimmed == "0" || trimmed.starts_with("0|") {
                false
            } else {
                app.config.ocr_enabled
            }
        }
        None => app.config.ocr_enabled,
    };
    let unsaved = enabled != app.config.ocr_enabled;

    let target = if !enabled {
        Target::Disabled
    } else if let Some(native) = app.vision.native_engine() {
        Target::Bundled { native, unsaved }
    } else {
        Target::System { unsaved }
    };

    if matches!(target, Target::Disabled) {
        let mut s = status_base(false, 0, "OCR disabled", "");
        s.engine = tr("OCR disabled").into();
        s.enhanced_state = tr("Disabled").into();
        if unsaved {
            s.unsaved_hint = tr("Save to apply the OCR changes.").into();
        }
        window.set_ocr_status(s);
        return;
    }

    window.set_ocr_status(OcrStatus {
        title: tr("Checking OCR…").into(),
        checking: true,
        tone: 0,
        unsaved_hint: if unsaved {
            tr("Save to apply the OCR changes.").into()
        } else {
            "".into()
        },
        ..Default::default()
    });
    app.ocr_checks.next = Some((owner, target));
    app.ocr_checks.start_next();
}

/// 在 Linux 上触发系统包管理器安装 Tesseract 与中英文语言包。
pub(super) fn install_tesseract(owner: Weak<AppWindow>) {
    let worker_owner = owner.clone();
    if let Err(error) = thread::Builder::new()
        .name("clippy-install-tesseract".into())
        .spawn(move || {
            let outcome = run_tesseract_install();
            send(Message::TesseractInstallFinished(worker_owner, outcome));
        })
    {
        send(Message::TesseractInstallFinished(
            owner,
            Err(error.to_string()),
        ));
    }
}

#[cfg(target_os = "linux")]
fn run_tesseract_install() -> Result<String, String> {
    let has_pkexec = Command::new("which")
        .arg("pkexec")
        .output()
        .is_ok_and(|o| o.status.success());
    let has_apt = Command::new("which")
        .arg("apt-get")
        .output()
        .is_ok_and(|o| o.status.success());
    if !(has_pkexec && has_apt) {
        return Err(tr(
            "Install tesseract-ocr and tesseract-ocr-chi-sim with your package manager.",
        )
        .to_string());
    }
    let output = Command::new("pkexec")
        .args([
            "apt-get",
            "install",
            "-y",
            "tesseract-ocr",
            "tesseract-ocr-chi-sim",
        ])
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        invalidate_executable_cache();
        Ok(tr("Tesseract installation completed").to_string())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if stderr.is_empty() {
            Err(tr("Tesseract installation was cancelled or failed").to_string())
        } else {
            Err(stderr)
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn run_tesseract_install() -> Result<String, String> {
    Err(tr("Automatic Tesseract install is only available on Linux.").to_string())
}

impl OcrChecks {
    fn start_next(&mut self) {
        if self.worker.is_some() {
            return;
        }
        let Some((owner, target)) = self.next.take() else {
            return;
        };
        let Some(window) = owner.upgrade() else {
            return;
        };
        if matches!(target, Target::Disabled) {
            return;
        }
        match thread::Builder::new()
            .name("clippy-ocr-status".into())
            .spawn(move || {
                send(Message::OcrChecked(owner, check(target)));
            }) {
            Ok(worker) => self.worker = Some(worker),
            Err(error) => window.set_ocr_status(status_base(
                false,
                3,
                "Could not check OCR",
                error.to_string(),
            )),
        }
    }

    pub(super) fn complete(&mut self, owner: Weak<AppWindow>, status: OcrStatus) {
        self.join();
        if let Some(window) = owner.upgrade() {
            window.set_ocr_status(status);
        }
        self.start_next();
    }

    fn join(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for OcrChecks {
    fn drop(&mut self) {
        self.join();
    }
}

pub(in crate::app) fn format_health_status(
    health: &OcrHealthStatus,
    bundled: bool,
    unsaved: bool,
) -> OcrStatus {
    let models_summary = format_model_identities(health);
    let enhanced_state = match health.enhanced_state {
        "ready" => tr("Ready"),
        "not_configured" => tr("Not configured"),
        _ => tr("Invalid"),
    };
    let config_source = match health.configuration_source {
        "settings" => tr("Settings manifest"),
        "environment" => tr("Development override"),
        _ => tr("None"),
    };
    let pipeline = [
        health.pipeline_id.as_deref().unwrap_or(""),
        health.runtime_identity.as_deref().unwrap_or(""),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" · ");

    let mut out = if health.enhanced_state == "ready" {
        let source = if health.configuration_source == "environment" {
            "environment"
        } else {
            "saved manifest"
        };
        status_base(
            true,
            1,
            "Enhanced OCR",
            message(
                "The {0} configuration and its model checksums passed validation.",
                &[&tr(source)],
            ),
        )
    } else {
        let (title, detail, tone, available) = if health.tesseract_available {
            (
                "Tesseract",
                "System Tesseract passed its version check.",
                if health.issue_code.is_some() { 2 } else { 1 },
                true,
            )
        } else {
            (
                "OCR unavailable",
                "Install a Clippy package with OCR or configure system Tesseract.",
                3,
                false,
            )
        };
        if let Some(issue) = health.issue_code {
            let reason = match issue {
                "manifest_path_invalid" => "The enhanced manifest path must be absolute.",
                "manifest_missing" => "The enhanced manifest file could not be found.",
                "manifest_format_invalid" => {
                    "The enhanced manifest contains invalid JSON or fields."
                }
                "manifest_contract_invalid" | "parameters_invalid" => {
                    "The enhanced manifest has unsupported options."
                }
                "python_missing" => "The configured Python executable could not be found.",
                "script_missing" | "runtime_module_missing" => {
                    "An enhanced OCR script or module is missing."
                }
                "model_missing" => "A model listed in the enhanced manifest is missing.",
                "model_hash_mismatch" => "An enhanced OCR model failed checksum validation.",
                _ => "The enhanced OCR configuration could not be verified.",
            };
            let action = if health.configuration_source == "environment" {
                " Review the OCR configuration and recheck OCR."
            } else if bundled {
                " Clear the enhanced manifest and save to use bundled OCR."
            } else {
                " Review the enhanced manifest and recheck OCR."
            };
            status_base(
                available,
                if available { 2 } else { tone },
                title,
                format!("{} {}{}", tr(detail), tr(reason), tr(action)),
            )
        } else {
            status_base(available, tone, title, detail)
        }
    };

    out.engine = match health.active_engine {
        "ppocrv6+edgegnn" => tr("Enhanced OCR").into(),
        "tesseract" => "Tesseract".into(),
        _ => tr("Unavailable").into(),
    };
    out.pipeline = pipeline.into();
    out.enhanced_state = enhanced_state.into();
    out.config_source = config_source.into();
    out.models_summary = models_summary.into();
    let mut fallback_parts = Vec::new();
    if let Some(reason) = health.fallback_reason {
        fallback_parts.push(reason.to_string());
    }
    if (health.issue_code.is_some() || health.fallback_reason.is_some())
        && !health.missing_items.is_empty()
    {
        fallback_parts.push(health.missing_items.join(", "));
    }
    out.fallback_detail = fallback_parts.join(" · ").into();
    out.can_install_tesseract = cfg!(target_os = "linux") && !health.tesseract_available;
    if unsaved {
        out.unsaved_hint = tr("Save to apply the OCR changes.").into();
    }
    out
}

fn format_model_identities(health: &OcrHealthStatus) -> String {
    let Ok(serde_json::Value::Array(items)) = serde_json::to_value(&health.model_identities) else {
        return String::new();
    };
    items
        .into_iter()
        .filter_map(|item| {
            let role = item.get("role")?.as_str()?;
            let sha = item.get("sha256")?.as_str()?;
            let short = &sha[..sha.len().min(8)];
            Some(format!("{role}:{short}"))
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn check(target: Target) -> OcrStatus {
    match target {
        Target::Disabled => unreachable!("停用状态不启动探测线程"),
        Target::Bundled { native, unsaved } => {
            let mut out = match native.check_runtime() {
                Err(error) => {
                    let mut s = status_base(
                        false,
                        3,
                        "Bundled OCR needs repair",
                        message(
                            "{0}. Reinstall Clippy to restore the bundled files.",
                            &[&error],
                        ),
                    );
                    s.enhanced_state = tr("Invalid").into();
                    s.config_source = tr("Bundled").into();
                    s
                }
                Ok(()) => match native.check_models() {
                    Ok(()) => {
                        let mut s = status_base(
                            true,
                            1,
                            "PP-OCRv6",
                            "Runtime ready and offline PP-OCRv6 model checksums match.",
                        );
                        s.enhanced_state = tr("Ready").into();
                        s.config_source = tr("Offline models").into();
                        s.models_summary = native.models_dir().display().to_string().into();
                        s
                    }
                    Err(error) if error == MISSING_MODELS_MESSAGE => {
                        let mut s = status_base(false, 2, "PP-OCRv6 models missing", error);
                        s.enhanced_state = tr("Not downloaded").into();
                        s.config_source = tr("Offline models").into();
                        s.models_summary = native.models_dir().display().to_string().into();
                        s.can_download_models = true;
                        s
                    }
                    Err(error) => {
                        let mut s = status_base(
                            false,
                            3,
                            "PP-OCRv6 models need repair",
                            message("{0}. Re-download the offline OCR models.", &[&error]),
                        );
                        s.enhanced_state = tr("Invalid").into();
                        s.config_source = tr("Offline models").into();
                        s.models_summary = native.models_dir().display().to_string().into();
                        s.can_download_models = true;
                        s
                    }
                },
            };
            out.engine = tr("PP-OCRv6").into();
            out.pipeline = NATIVE_OCR_ENGINE_ID.into();
            if unsaved {
                out.unsaved_hint = tr("Save to apply the OCR changes.").into();
            }
            out
        }
        Target::System { unsaved } => {
            invalidate_executable_cache();
            let health = health_status("");
            format_health_status(&health, false, unsaved)
        }
    }
}

fn status_base(
    available: bool,
    tone: i32,
    title: &str,
    detail: impl Into<slint::SharedString>,
) -> OcrStatus {
    OcrStatus {
        available,
        tone,
        title: tr(title).into(),
        detail: tr(detail.into().as_str()).into(),
        checking: false,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_status_populates_metadata_and_install_flag() {
        let health = OcrHealthStatus {
            available: false,
            active_engine: "unavailable",
            enhanced_state: "invalid",
            configuration_source: "settings",
            pipeline_id: Some("ppocrv6+edgegnn".into()),
            runtime_identity: Some("ort-1.20".into()),
            model_identities: Vec::new(),
            tesseract_available: false,
            fallback_reason: Some("manifest_missing"),
            issue_code: Some("manifest_missing"),
            missing_items: vec!["/bad/manifest.json".into()],
        };
        let view = format_health_status(&health, false, true);
        assert!(!view.available);
        assert_eq!(view.tone, 3);
        assert_eq!(view.pipeline, "ppocrv6+edgegnn · ort-1.20");
        assert!(view.fallback_detail.contains("manifest_missing"));
        assert!(!view.unsaved_hint.is_empty());
        assert_eq!(view.can_install_tesseract, cfg!(target_os = "linux"));
    }
}
