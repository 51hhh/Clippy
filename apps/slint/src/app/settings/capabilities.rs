use clippy_core::config::AppConfig;
use clippy_platform::{
    capabilities::{
        self as platform_caps, Availability, Capabilities, ClipboardBackend, PasteBackend,
        WindowPickBackend,
    },
    capture::Backend as CaptureBackend,
    paste::PermissionState,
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
        tmux_version: platform_caps::probe_tmux_version(),
        portal_summary: probe_portal_summary(&platform),
        platform,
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

pub(in crate::app) fn paste_status_info(
    auto_paste: bool,
    backend: PasteBackend,
    availability: Availability,
    state: PermissionState,
) -> (SharedString, i32) {
    if backend == PasteBackend::Unavailable || availability == Availability::Unavailable {
        return (tr("Auto-paste unavailable").into(), 3);
    }
    match backend {
        PasteBackend::Native => {
            if auto_paste {
                (tr("Paste permission is ready").into(), 1)
            } else {
                (tr("Auto-paste disabled").into(), 0)
            }
        }
        PasteBackend::RemoteDesktop => match state {
            PermissionState::ActiveWithClipboard => (
                tr(if auto_paste {
                    "Wayland input & clipboard session active"
                } else {
                    "Wayland clipboard session active · auto-paste off"
                })
                .into(),
                1,
            ),
            PermissionState::Active => (
                tr(if auto_paste {
                    "Wayland input session active"
                } else {
                    "Wayland session active · auto-paste off"
                })
                .into(),
                1,
            ),
            PermissionState::TokenSaved => {
                if auto_paste {
                    (tr("Saved Wayland permission token ready").into(), 1)
                } else {
                    (tr("Saved Wayland token ready · auto-paste off").into(), 0)
                }
            }
            PermissionState::Unauthorized | PermissionState::NotRequired => {
                if auto_paste {
                    (tr("Wayland permission required for auto-paste").into(), 2)
                } else {
                    (
                        tr("Not authorized · optional until auto-paste or background sync is needed")
                            .into(),
                        0,
                    )
                }
            }
        },
        PasteBackend::Accessibility => {
            if state == PermissionState::Active || availability == Availability::Available {
                if auto_paste {
                    (tr("Accessibility permission ready").into(), 1)
                } else {
                    (tr("Accessibility ready · auto-paste off").into(), 0)
                }
            } else if auto_paste {
                (
                    tr("Grant Accessibility access in System Settings if paste fails").into(),
                    2,
                )
            } else {
                (tr("Auto-paste disabled").into(), 0)
            }
        }
        PasteBackend::Unavailable => unreachable!("unavailable handled above"),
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
    paste_state: PermissionState,
    shortcut_status: &str,
) -> Vec<CapabilityItem> {
    let platform = &probe.platform;
    let (clipboard_val, clipboard_tone, clipboard_detail) = match platform.clipboard {
        ClipboardBackend::Native => (tr("Available"), 1, ""),
        ClipboardBackend::Unavailable => (tr("Unavailable"), 3, ""),
        ClipboardBackend::Wayland => match paste_state {
            PermissionState::ActiveWithClipboard => (
                tr("Wayland portal"),
                1,
                tr("Background clipboard sync active"),
            ),
            PermissionState::TokenSaved => (
                tr("Focus / saved token"),
                1,
                tr("Ready to restore background portal access"),
            ),
            _ => (
                tr("Focus / portal"),
                2,
                tr("Wayland requires window focus or portal authorization"),
            ),
        },
    };

    let (paste_val, paste_tone, paste_detail) = match platform.paste {
        PasteBackend::Unavailable => (tr("Unavailable"), 3, ""),
        PasteBackend::Native => (tr("Native input"), 1, ""),
        PasteBackend::RemoteDesktop => {
            if platform.paste_status == Availability::Unavailable {
                (
                    tr("Wayland portal"),
                    3,
                    tr("RemoteDesktop desktop portal is unavailable"),
                )
            } else {
                match paste_state {
                    PermissionState::Active | PermissionState::ActiveWithClipboard => {
                        (tr("Wayland portal"), 1, tr("RemoteDesktop session active"))
                    }
                    PermissionState::TokenSaved => (
                        tr("Wayland portal"),
                        if config.auto_paste { 1 } else { 0 },
                        tr("Saved token ready to restore automatically"),
                    ),
                    PermissionState::Unauthorized | PermissionState::NotRequired => (
                        tr("Wayland portal"),
                        if config.auto_paste { 2 } else { 0 },
                        tr("Authorize Wayland input to enable auto paste"),
                    ),
                }
            }
        }
        PasteBackend::Accessibility => {
            if paste_state == PermissionState::Active
                || platform.paste_status == Availability::Available
            {
                (
                    tr("Accessibility"),
                    1,
                    tr("Accessibility permission granted"),
                )
            } else {
                (
                    tr("Accessibility"),
                    if config.auto_paste { 2 } else { 0 },
                    tr("Uses System Accessibility permission"),
                )
            }
        }
    };

    let (shortcut_val, shortcut_tone, shortcut_detail) = match platform.shortcuts {
        ShortcutBackend::Gnome => {
            if shortcut_status.is_empty() {
                (
                    tr("GNOME keybindings"),
                    1,
                    tr("Managed via GNOME custom keybindings & D-Bus"),
                )
            } else {
                (tr("GNOME keybindings"), 3, shortcut_status)
            }
        }
        ShortcutBackend::Portal => {
            if shortcut_status.is_empty() {
                (
                    tr("Desktop portal"),
                    tone(platform.shortcut_status),
                    tr("Managed through XDG GlobalShortcuts portal"),
                )
            } else {
                (tr("Desktop portal"), 3, shortcut_status)
            }
        }
        ShortcutBackend::Native => {
            if shortcut_status.is_empty() {
                (tr("Native registration"), 1, "")
            } else {
                (tr("Native registration"), 3, shortcut_status)
            }
        }
        ShortcutBackend::Unavailable => (tr("Unavailable"), 3, shortcut_status),
    };

    let (capture_val, capture_tone, capture_detail) = match platform.capture {
        Some(CaptureBackend::Mutter) => (
            tr("GNOME ScreenCast"),
            1,
            tr("Uses GNOME Mutter ScreenCast (PipeWire)"),
        ),
        Some(CaptureBackend::Wlroots) => ("wlroots screencopy", 1, ""),
        Some(CaptureBackend::ScreenCastPortal) => (
            tr("Desktop portal"),
            tone(platform.capture_status),
            tr("Select a display through the ScreenCast portal"),
        ),
        Some(CaptureBackend::X11) => ("X11 RandR", tone(platform.capture_status), ""),
        Some(CaptureBackend::Windows) => (
            tr("Native capture"),
            tone(platform.capture_status),
            tr("Uses Windows Graphics Capture for recording"),
        ),
        Some(CaptureBackend::Macos) => (
            tr("Native capture"),
            tone(platform.capture_status),
            tr("Uses macOS screen capture permissions"),
        ),
        None if platform.capture_status == Availability::Unverified => {
            (tr("Checking desktop capture…"), 0, "")
        }
        None => (tr("Unavailable"), 3, ""),
    };

    let (pick_val, pick_tone, pick_detail) = match platform.window_pick {
        WindowPickBackend::GnomeShellHelper => {
            let detail = if gnome_helper.tone == 1 {
                ""
            } else {
                gnome_helper.detail.as_str()
            };
            (gnome_helper.title.as_str(), gnome_helper.tone, detail)
        }
        WindowPickBackend::CompositeFallback => (
            tr("Composite fallback"),
            0,
            tr("Per-window picking is supported on GNOME and X11"),
        ),
        WindowPickBackend::X11NetWm
        | WindowPickBackend::WindowsNative
        | WindowPickBackend::MacCoreGraphics => (tr("Native"), 1, ""),
        WindowPickBackend::Unavailable => (tr("Unavailable"), 3, ""),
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
        None if platform.supports_tmux => (tr("Unavailable"), 0, tr("tmux binary not found")),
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

#[allow(clippy::too_many_arguments)]
pub(in crate::app) fn build_overview(
    existing: SettingsOverview,
    config: &AppConfig,
    autostart_available: bool,
    autostart_enabled: bool,
    ocr: &OcrStatus,
    gnome_helper: &GnomeHelperView,
    probe: &SystemProbe,
    paste_state: PermissionState,
    shortcut_status: &str,
) -> SettingsOverview {
    let paste_permission_model = match probe.platform.paste {
        PasteBackend::RemoteDesktop => 1,
        PasteBackend::Accessibility => 2,
        PasteBackend::Native | PasteBackend::Unavailable => 0,
    };
    let (paste_status, paste_status_tone) = paste_status_info(
        config.auto_paste,
        probe.platform.paste,
        probe.platform.paste_status,
        paste_state,
    );
    let items = build_capability_items(
        config,
        autostart_available,
        ocr,
        gnome_helper,
        probe,
        paste_state,
        shortcut_status,
    );
    SettingsOverview {
        paste_permission_model,
        can_forget_paste: probe.platform.paste == PasteBackend::RemoteDesktop
            && paste_state.can_forget(),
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
    use clippy_platform::capabilities::Interface;

    fn gnome_probe() -> SystemProbe {
        let mut platform = Capabilities::current();
        platform.session = DesktopSession::Wayland;
        platform.gnome = true;
        platform.xwayland = true;
        platform.supports_tmux = true;
        platform.capture = Some(CaptureBackend::Mutter);
        platform.capture_status = Availability::Unverified;
        platform.shortcuts = ShortcutBackend::Gnome;
        platform.shortcut_status = Availability::Unverified;
        platform.clipboard = ClipboardBackend::Wayland;
        platform.paste = PasteBackend::RemoteDesktop;
        platform.paste_status = Availability::PermissionRequired;
        platform.window_pick = WindowPickBackend::GnomeShellHelper;
        SystemProbe {
            tmux_version: Some("tmux 3.4".into()),
            portal_summary: String::new(),
            platform,
        }
    }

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
        let mut probe = gnome_probe();
        probe.platform.portal.screen_cast = Interface::Version(4);
        probe.platform.portal.global_shortcuts = Interface::Missing;
        let summary = probe_portal_summary(&probe.platform);
        assert!(summary.contains("ScreenCast v4"));
        assert!(!summary.contains("GlobalShortcuts"));
    }

    #[test]
    fn capability_items_reflect_gnome_wayland_backends_and_helper_errors() {
        let config = AppConfig::default();
        let ocr = OcrStatus {
            available: true,
            engine: "Tesseract".into(),
            ..Default::default()
        };
        let gnome = GnomeHelperView {
            title: "Sign out to finish setup · v7".into(),
            detail:
                "Installed v7 (currently running v6). Sign out and back in to load the new helper."
                    .into(),
            tone: 2,
            ..Default::default()
        };
        let probe = gnome_probe();
        let items = build_capability_items(
            &config,
            true,
            &ocr,
            &gnome,
            &probe,
            PermissionState::TokenSaved,
            "",
        );
        assert_eq!(items.len(), 9);
        assert_eq!(items[0].tone, 1);
        assert_eq!(items[3].value, "GNOME keybindings");
        assert_eq!(items[3].tone, 1);
        assert_eq!(items[4].value, "GNOME ScreenCast");
        assert_eq!(items[4].tone, 1);
        assert_eq!(items[5].detail, gnome.detail);
        assert_eq!(items[6].value, "Tesseract");
        assert_eq!(items[8].detail, "tmux 3.4");

        let failed_shortcuts = build_capability_items(
            &config,
            true,
            &ocr,
            &gnome,
            &probe,
            PermissionState::TokenSaved,
            "Pin shortcut conflict",
        );
        assert_eq!(failed_shortcuts[3].tone, 3);
        assert_eq!(failed_shortcuts[3].detail, "Pin shortcut conflict");
    }

    #[test]
    fn paste_status_reports_real_wayland_portal_state() {
        let (_, unauthorized_off) = paste_status_info(
            false,
            PasteBackend::RemoteDesktop,
            Availability::PermissionRequired,
            PermissionState::Unauthorized,
        );
        assert_eq!(unauthorized_off, 0);

        let (_, unauthorized_on) = paste_status_info(
            true,
            PasteBackend::RemoteDesktop,
            Availability::PermissionRequired,
            PermissionState::Unauthorized,
        );
        assert_eq!(unauthorized_on, 2);

        let (_, token_on) = paste_status_info(
            true,
            PasteBackend::RemoteDesktop,
            Availability::PermissionRequired,
            PermissionState::TokenSaved,
        );
        assert_eq!(token_on, 1);

        let (_, active) = paste_status_info(
            false,
            PasteBackend::RemoteDesktop,
            Availability::PermissionRequired,
            PermissionState::ActiveWithClipboard,
        );
        assert_eq!(active, 1);
    }
}
