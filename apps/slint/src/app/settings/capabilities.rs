#[cfg(target_os = "linux")]
use std::process::Command;

use clippy_core::config::AppConfig;
#[cfg(target_os = "linux")]
use clippy_platform::session;
use serde_json::Value;
use slint::{ModelRc, SharedString, VecModel};

use crate::{
    locale::{message, tr},
    CapabilityItem, GnomeHelperView, OcrStatus, SettingsOverview,
};

/// 根据后端探测状态构建运行时系统概览视图。
pub(in crate::app) struct SystemProbe {
    pub(in crate::app) tmux_version: Option<String>,
    pub(in crate::app) portal_summary: String,
    pub(in crate::app) xwayland: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct StatsFields {
    pub(in crate::app) total: String,
    pub(in crate::app) favorites: String,
    pub(in crate::app) text: String,
    pub(in crate::app) rich: String,
    pub(in crate::app) images: String,
    pub(in crate::app) db_size: String,
    pub(in crate::app) summary: String,
}

impl Default for SystemProbe {
    fn default() -> Self {
        Self {
            tmux_version: None,
            portal_summary: String::new(),
            xwayland: detect_xwayland(),
        }
    }
}

/// 在后台线程中执行耗时的系统能力探测（tmux 版本与 Wayland Portal 接口）。
pub(in crate::app) fn collect_system_probe() -> SystemProbe {
    let wayland = wayland_session();
    let gnome = gnome_session();
    SystemProbe {
        tmux_version: detect_tmux_version(),
        portal_summary: probe_portal_summary(wayland, gnome),
        xwayland: detect_xwayland(),
    }
}

pub(in crate::app) fn detect_tmux_version() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let output = Command::new("tmux").arg("-V").output().ok()?;
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
            return (!text.is_empty()).then_some(text);
        }
        None
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

fn detect_xwayland() -> bool {
    #[cfg(target_os = "linux")]
    {
        let has_display = std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
        let has_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
        wayland_session() && has_display || (!wayland_session() && has_wayland)
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

fn wayland_session() -> bool {
    #[cfg(target_os = "linux")]
    {
        session::is_wayland()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

fn gnome_session() -> bool {
    #[cfg(target_os = "linux")]
    {
        session::is_gnome()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

pub(in crate::app) fn probe_portal_summary(wayland: bool, gnome: bool) -> String {
    #[cfg(target_os = "linux")]
    {
        let interfaces = introspect_portal_interfaces();
        if wayland {
            if interfaces.is_empty() {
                return tr(
                    "Desktop portal service did not respond; screenshot and global shortcut permissions may be limited.",
                )
                .to_string();
            }
            let prefix = if gnome {
                tr("GNOME Wayland portal interfaces")
            } else {
                tr("Wayland portal interfaces")
            };
            return format!("{prefix}: {}", interfaces.join(" · "));
        }
        if !interfaces.is_empty() {
            return format!("{}: {}", tr("Desktop portals"), interfaces.join(" · "));
        }
        String::new()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (wayland, gnome);
        String::new()
    }
}

#[cfg(target_os = "linux")]
fn introspect_portal_interfaces() -> Vec<String> {
    let Ok(output) = Command::new("gdbus")
        .args([
            "introspect",
            "--session",
            "--dest",
            "org.freedesktop.portal.Desktop",
            "--object-path",
            "/org/freedesktop/portal/desktop",
        ])
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&output.stdout);
    parse_portal_interfaces(&text)
}

#[cfg(any(target_os = "linux", test))]
fn parse_portal_interfaces(introspection: &str) -> Vec<String> {
    let wanted = [
        ("org.freedesktop.portal.Screenshot", "Screenshot"),
        ("org.freedesktop.portal.ScreenCast", "ScreenCast"),
        ("org.freedesktop.portal.GlobalShortcuts", "GlobalShortcuts"),
        ("org.freedesktop.portal.RemoteDesktop", "RemoteDesktop"),
        ("org.freedesktop.portal.Clipboard", "Clipboard"),
    ];
    let mut found = Vec::new();
    for (iface, label) in wanted {
        if let Some(pos) = introspection.find(iface) {
            let tail = &introspection[pos..introspection.len().min(pos + 600)];
            if let Some(ver) = extract_portal_version(tail) {
                found.push(format!("{label} v{ver}"));
            } else {
                found.push(label.to_string());
            }
        }
    }
    found
}

#[cfg(any(target_os = "linux", test))]
fn extract_portal_version(snippet: &str) -> Option<u32> {
    let marker = "readonly u version = ";
    let idx = snippet.find(marker)?;
    let rest = &snippet[idx + marker.len()..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

pub(in crate::app) fn paste_status_info(auto_paste: bool, wayland: bool) -> (SharedString, i32) {
    if !auto_paste {
        return (tr("Auto-paste disabled").into(), 0);
    }
    if wayland {
        return (
            format!(
                "{} · {}",
                tr("Auto-paste enabled"),
                tr("Wayland · desktop permissions apply"),
            )
            .into(),
            2,
        );
    }
    #[cfg(target_os = "macos")]
    {
        return (
            tr("Ensure Accessibility access is granted in System Settings if paste fails").into(),
            2,
        );
    }
    #[cfg(not(target_os = "macos"))]
    {
        (tr("Paste permission is ready").into(), 1)
    }
}

pub(in crate::app) fn autostart_status_text(available: bool, enabled: bool) -> SharedString {
    if !available {
        return tr("Login autostart is unavailable in this environment").into();
    }
    if enabled {
        tr("Launches Clippy automatically when you sign in").into()
    } else {
        tr("Enable to launch Clippy when you sign in").into()
    }
}

pub(in crate::app) fn capabilities_header(probe: &SystemProbe) -> SharedString {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let wayland = wayland_session();
    let gnome = gnome_session();
    let mut parts = Vec::new();
    #[cfg(target_os = "linux")]
    {
        if wayland {
            parts.push(if gnome {
                tr("Wayland (GNOME)").to_string()
            } else {
                tr("Wayland").to_string()
            });
            if probe.xwayland {
                parts.push(tr("XWayland active").to_string());
            }
        } else {
            parts.push(tr("X11").to_string());
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (wayland, gnome, probe.xwayland);
        parts.push(tr("Native desktop session").to_string());
    }
    parts.push(format!("{os} {arch}"));
    parts.join(" · ").into()
}

/// 生成 9 项平台运行时能力条目，用于设置页 Capabilities 网格。
pub(in crate::app) fn build_capability_items(
    config: &AppConfig,
    autostart_available: bool,
    ocr: &OcrStatus,
    gnome_helper: &GnomeHelperView,
    probe: &SystemProbe,
) -> Vec<CapabilityItem> {
    let wayland = wayland_session();
    let gnome = gnome_session();

    let (clipboard_val, clipboard_tone, clipboard_detail) = if wayland {
        (
            tr("Desktop portal"),
            2,
            tr("Wayland requires window focus or portal authorization"),
        )
    } else {
        (tr("Available"), 1, "")
    };

    let (paste_val, paste_tone, paste_detail) = if wayland {
        (
            tr("Wayland portal"),
            if config.auto_paste { 1 } else { 2 },
            if config.auto_paste {
                ""
            } else {
                tr("Enable and authorize Wayland input")
            },
        )
    } else if cfg!(target_os = "macos") {
        (
            tr("Accessibility"),
            if config.auto_paste { 1 } else { 0 },
            tr("Uses System Accessibility permission"),
        )
    } else {
        (tr("Native input"), 1, "")
    };

    let (shortcut_val, shortcut_tone, shortcut_detail) = if wayland {
        (
            tr("Desktop portal"),
            2,
            tr("Managed through XDG GlobalShortcuts portal"),
        )
    } else {
        (tr("Native registration"), 1, "")
    };

    let (capture_val, capture_tone, capture_detail) = if wayland {
        (
            tr("Desktop portal"),
            2,
            tr("Uses ScreenCast / Screenshot desktop portal"),
        )
    } else {
        (tr("Native capture"), 1, "")
    };

    let (pick_val, pick_tone, pick_detail) = if wayland && gnome {
        (
            gnome_helper.title.as_str(),
            if gnome_helper.tone == 1 { 1 } else { 2 },
            "",
        )
    } else if wayland {
        (
            tr("Composite fallback"),
            0,
            tr("Per-window picking is supported on GNOME and X11"),
        )
    } else {
        (tr("Native"), 1, "")
    };

    let (ocr_val, ocr_tone, ocr_detail) = if !config.ocr_enabled {
        (tr("OCR disabled"), 0, "")
    } else if ocr.checking {
        (tr("Checking OCR…"), 0, "")
    } else if ocr.available {
        let engine = if ocr.engine.is_empty() {
            ocr.title.as_str()
        } else {
            ocr.engine.as_str()
        };
        (engine, 1, "")
    } else {
        (tr("OCR unavailable"), 3, ocr.detail.as_str())
    };

    let (autostart_val, autostart_tone) = if autostart_available {
        (tr("Available"), 1)
    } else {
        (tr("Unavailable"), 2)
    };

    let (tmux_val, tmux_tone, tmux_detail) = match &probe.tmux_version {
        Some(ver) => (tr("Available"), 1, ver.as_str()),
        None if cfg!(target_os = "linux") => (tr("Unavailable"), 0, tr("tmux binary not found")),
        None => (tr("Linux only"), 0, ""),
    };

    vec![
        CapabilityItem {
            label: tr("Text clipboard").into(),
            value: clipboard_val.into(),
            detail: clipboard_detail.into(),
            tone: clipboard_tone,
        },
        CapabilityItem {
            label: tr("Image clipboard").into(),
            value: clipboard_val.into(),
            detail: clipboard_detail.into(),
            tone: clipboard_tone,
        },
        CapabilityItem {
            label: tr("Automatic paste").into(),
            value: paste_val.into(),
            detail: paste_detail.into(),
            tone: paste_tone,
        },
        CapabilityItem {
            label: tr("Global shortcuts").into(),
            value: shortcut_val.into(),
            detail: shortcut_detail.into(),
            tone: shortcut_tone,
        },
        CapabilityItem {
            label: tr("Screen capture").into(),
            value: capture_val.into(),
            detail: capture_detail.into(),
            tone: capture_tone,
        },
        CapabilityItem {
            label: tr("Window highlight").into(),
            value: pick_val.into(),
            detail: pick_detail.into(),
            tone: pick_tone,
        },
        CapabilityItem {
            label: tr("OCR engine").into(),
            value: ocr_val.into(),
            detail: ocr_detail.into(),
            tone: ocr_tone,
        },
        CapabilityItem {
            label: tr("Start at login").into(),
            value: autostart_val.into(),
            detail: "".into(),
            tone: autostart_tone,
        },
        CapabilityItem {
            label: tr("Terminal pane capture").into(),
            value: tmux_val.into(),
            detail: tmux_detail.into(),
            tone: tmux_tone,
        },
    ]
}

pub(in crate::app) fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

pub(in crate::app) fn format_stats_fields(stats: &Value) -> StatsFields {
    let total = stats["total"].as_u64().unwrap_or(0);
    let favorites = stats["favorites"].as_u64().unwrap_or(0);
    let text = stats["text_count"].as_u64().unwrap_or(0);
    let rich = stats["html_count"].as_u64().unwrap_or(0);
    let images = stats["image_count"].as_u64().unwrap_or(0);
    let db_bytes = stats["db_size"].as_u64().unwrap_or(0);
    let size_mib = db_bytes as f64 / (1024.0 * 1024.0);
    let summary = message(
        "{0} history items · {1} favorites · {2} images · {3} MiB database",
        &[&total, &favorites, &images, &format_args!("{size_mib:.2}")],
    );
    StatsFields {
        total: total.to_string(),
        favorites: favorites.to_string(),
        text: text.to_string(),
        rich: rich.to_string(),
        images: images.to_string(),
        db_size: format_bytes(db_bytes),
        summary,
    }
}

pub(in crate::app) fn build_overview(
    existing: SettingsOverview,
    config: &AppConfig,
    autostart_available: bool,
    autostart_enabled: bool,
    ocr: &OcrStatus,
    gnome_helper: &GnomeHelperView,
    probe: &SystemProbe,
) -> SettingsOverview {
    let (paste_status, paste_status_tone) = paste_status_info(config.auto_paste, wayland_session());
    let items = build_capability_items(config, autostart_available, ocr, gnome_helper, probe);
    SettingsOverview {
        paste_status,
        paste_status_tone,
        autostart_status: autostart_status_text(autostart_available, autostart_enabled),
        capabilities_summary: capabilities_header(probe),
        capability_items: ModelRc::new(VecModel::from(items)),
        portal_summary: probe.portal_summary.as_str().into(),
        ..existing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_bytes_uses_b_kb_and_mb() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(2 * 1024 * 1024), "2.00 MB");
    }

    #[test]
    fn stats_fields_map_all_six_cards() {
        let json = serde_json::json!({
            "total": 42,
            "favorites": 5,
            "text_count": 30,
            "html_count": 7,
            "image_count": 5,
            "db_size": 1536 * 1024
        });
        let fields = format_stats_fields(&json);
        assert_eq!(fields.total, "42");
        assert_eq!(fields.favorites, "5");
        assert_eq!(fields.text, "30");
        assert_eq!(fields.rich, "7");
        assert_eq!(fields.images, "5");
        assert_eq!(fields.db_size, "1.50 MB");
        assert!(fields.summary.contains("42"));
    }

    #[test]
    fn portal_introspection_extracts_versions() {
        let sample = r#"
            interface org.freedesktop.portal.Screenshot {
              properties:
                readonly u version = 2;
            };
            interface org.freedesktop.portal.GlobalShortcuts {
              properties:
                readonly u version = 1;
            };
        "#;
        let parsed = parse_portal_interfaces(sample);
        assert_eq!(parsed, vec!["Screenshot v2", "GlobalShortcuts v1"]);
    }

    #[test]
    fn capability_items_include_all_nine_entries() {
        let config = AppConfig::default();
        let ocr = OcrStatus {
            available: true,
            engine: "Tesseract".into(),
            ..Default::default()
        };
        let gnome = GnomeHelperView::default();
        let probe = SystemProbe {
            tmux_version: Some("tmux 3.4".into()),
            ..Default::default()
        };
        let items = build_capability_items(&config, true, &ocr, &gnome, &probe);
        assert_eq!(items.len(), 9);
        assert_eq!(items[6].value, "Tesseract");
        assert_eq!(items[8].detail, "tmux 3.4");
    }

    #[test]
    fn paste_status_does_not_claim_wayland_portal_ready_from_config_alone() {
        let (msg, tone) = paste_status_info(true, true);
        assert_eq!(tone, 2);
        assert!(msg.contains("Wayland"));
        let (disabled, dtone) = paste_status_info(false, true);
        assert_eq!(dtone, 0);
        assert!(!disabled.is_empty());
    }
}
