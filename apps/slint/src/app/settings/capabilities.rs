#[cfg(target_os = "linux")]
use std::process::Command;

use clippy_core::config::AppConfig;
use clippy_platform::{
    capabilities::{Availability, Capabilities, ClipboardBackend, PasteBackend},
    capture::Backend as CaptureBackend,
    session::DesktopSession,
    shortcuts::Backend as ShortcutBackend,
};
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
    platform: Capabilities,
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
            platform: Capabilities::current(),
        }
    }
}

/// 在后台线程中执行耗时的系统能力探测（tmux 版本与 Wayland Portal 接口）。
pub(in crate::app) fn collect_system_probe() -> SystemProbe {
    let platform = Capabilities::probe();
    SystemProbe {
        tmux_version: detect_tmux_version(),
        portal_summary: probe_portal_summary(&platform),
        platform,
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

fn probe_portal_summary(platform: &Capabilities) -> String {
    let wayland = platform.session == DesktopSession::Wayland;
    let portal = &platform.portal;
    let interfaces: Vec<_> = [
        ("Screenshot", portal.screenshot),
        ("ScreenCast", portal.screen_cast),
        ("GlobalShortcuts", portal.global_shortcuts),
        ("RemoteDesktop", portal.remote_desktop),
        ("Clipboard", portal.clipboard),
    ]
    .into_iter()
    .filter_map(|(label, status)| {
        status
            .version()
            .map(|version| format!("{label} v{version}"))
    })
    .collect();
    if interfaces.is_empty() && wayland {
        return tr("Desktop portal interfaces could not be verified.").into();
    }
    if interfaces.is_empty() {
        return String::new();
    }
    let title = match (wayland, platform.gnome) {
        (true, true) => tr("GNOME Wayland portal interfaces"),
        (true, false) => tr("Wayland portal interfaces"),
        _ => tr("Desktop portals"),
    };
    format!("{title}: {}", interfaces.join(" · "))
}

fn tone(status: Availability) -> i32 {
    match status {
        Availability::Available => 1,
        Availability::PermissionRequired | Availability::Unverified => 2,
        Availability::Unavailable => 3,
    }
}

fn paste_status_info(
    auto_paste: bool,
    backend: PasteBackend,
    status: Availability,
) -> (SharedString, i32) {
    if !auto_paste {
        return (tr("Auto-paste disabled").into(), 0);
    }
    let value = match (backend, status) {
        (_, Availability::Unavailable) => tr("Auto-paste unavailable").to_owned(),
        (PasteBackend::RemoteDesktop, _) => format!(
            "{} · {}",
            tr("Auto-paste enabled"),
            tr("Wayland · desktop permissions apply"),
        ),
        (
            PasteBackend::Accessibility,
            Availability::PermissionRequired | Availability::Unverified,
        ) => tr("Ensure Accessibility access is granted in System Settings if paste fails")
            .to_owned(),
        _ => tr("Paste permission is ready").to_owned(),
    };
    (value.into(), tone(status))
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
    let platform = &probe.platform;
    let session = match platform.session {
        DesktopSession::Wayland if platform.gnome => tr("Wayland (GNOME)"),
        DesktopSession::Wayland => tr("Wayland"),
        DesktopSession::X11 => tr("X11"),
        DesktopSession::Native => tr("Native desktop session"),
        DesktopSession::Unknown => tr("No desktop session detected"),
    };
    let mut parts = vec![session.to_owned()];
    if platform.xwayland {
        parts.push(tr("XWayland available").to_owned());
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
    let platform = &probe.platform;
    let wayland = platform.session == DesktopSession::Wayland;
    let (clipboard_val, clipboard_tone, clipboard_detail) = match platform.clipboard {
        ClipboardBackend::Wayland => (
            tr("Wayland clipboard"),
            2,
            tr("Background access depends on the compositor and portal authorization"),
        ),
        ClipboardBackend::Native => (tr("Available"), 1, ""),
        ClipboardBackend::Unavailable => (tr("Unavailable"), 3, ""),
    };
    let (paste_val, paste_detail) = match platform.paste {
        PasteBackend::RemoteDesktop => (tr("Wayland portal"), tr("Uses the RemoteDesktop portal")),
        PasteBackend::Accessibility => (
            tr("Accessibility"),
            tr("Uses System Accessibility permission"),
        ),
        PasteBackend::Native => (tr("Native input"), ""),
        PasteBackend::Unavailable => (tr("Unavailable"), ""),
    };
    let (shortcut_val, shortcut_detail) = match platform.shortcuts {
        ShortcutBackend::Portal => (
            tr("Desktop portal"),
            tr("Managed through XDG GlobalShortcuts portal"),
        ),
        ShortcutBackend::Gnome => (
            tr("GNOME shortcuts"),
            tr("Managed through GNOME settings and the desktop extension"),
        ),
        ShortcutBackend::Native => (tr("Native registration"), ""),
        ShortcutBackend::Unavailable => (tr("Unavailable"), ""),
    };
    let (capture_val, capture_detail) = match platform.capture {
        Some(CaptureBackend::ScreenCastPortal) => (
            tr("Desktop portal"),
            tr("Select a display through the ScreenCast portal"),
        ),
        Some(CaptureBackend::Mutter) => ("Mutter", tr("Uses the GNOME screen capture service")),
        Some(CaptureBackend::Wlroots) => ("wlroots screencopy", ""),
        Some(CaptureBackend::X11) => ("X11 RandR", ""),
        Some(CaptureBackend::Windows) => (
            tr("Native capture"),
            tr("Uses Windows Graphics Capture for recording"),
        ),
        Some(CaptureBackend::Macos) => (
            tr("Native capture"),
            tr("Uses macOS screen capture permissions"),
        ),
        None if platform.capture_status == Availability::Unverified => {
            (tr("Checking desktop capture…"), "")
        }
        None => (tr("Unavailable"), ""),
    };

    let (pick_val, pick_tone, pick_detail) = if wayland && platform.gnome {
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
    } else if platform.session != DesktopSession::Unknown {
        (tr("Native"), 1, "")
    } else {
        (tr("Unavailable"), 3, "")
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
            tone: if config.auto_paste {
                tone(platform.paste_status)
            } else {
                0
            },
        },
        CapabilityItem {
            label: tr("Global shortcuts").into(),
            value: shortcut_val.into(),
            detail: shortcut_detail.into(),
            tone: tone(platform.shortcut_status),
        },
        CapabilityItem {
            label: tr("Screen capture").into(),
            value: capture_val.into(),
            detail: capture_detail.into(),
            tone: tone(platform.capture_status),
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
    let (paste_status, paste_status_tone) = paste_status_info(
        config.auto_paste,
        probe.platform.paste,
        probe.platform.paste_status,
    );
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
    fn portal_summary_displays_versions_only_for_verified_interfaces() {
        use clippy_platform::capabilities::Interface;
        let mut platform = Capabilities::current();
        platform.session = DesktopSession::Wayland;
        platform.portal.screen_cast = Interface::Version(4);
        platform.portal.global_shortcuts = Interface::Missing;
        let summary = probe_portal_summary(&platform);
        assert!(summary.contains("ScreenCast v4"));
        assert!(!summary.contains("GlobalShortcuts"));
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
        let (msg, tone) = paste_status_info(
            true,
            PasteBackend::RemoteDesktop,
            Availability::PermissionRequired,
        );
        assert_eq!(tone, 2);
        assert!(msg.contains("Wayland"));
        let (disabled, dtone) = paste_status_info(
            false,
            PasteBackend::RemoteDesktop,
            Availability::PermissionRequired,
        );
        assert_eq!(dtone, 0);
        assert!(!disabled.is_empty());
    }
}
