use clippy_core::config::AppConfig;
use clippy_platform::{
    capabilities::{
        self as platform_caps, CaptureBackend, ClipboardBackend, PastePermissionModel,
        PlatformProfile, PortalInterface, ShortcutBackend, WindowPickBackend,
    },
    paste::PermissionState,
};
use serde_json::Value;
use slint::{ModelRc, SharedString, VecModel};

use crate::{
    locale::{message, tr},
    CapabilityItem, GnomeHelperView, OcrStatus, SettingsOverview,
};

/// 根据后端探测状态构建运行时系统概览视图。
#[derive(Default)]
pub(in crate::app) struct SystemProbe {
    pub(in crate::app) tmux_version: Option<String>,
    pub(in crate::app) portal_summary: String,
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

/// 在后台线程中执行耗时的系统能力探测（tmux 版本与 Wayland Portal 接口）。
pub(in crate::app) fn collect_system_probe() -> SystemProbe {
    let profile = PlatformProfile::current();
    let tmux_version = platform_caps::probe_tmux_version();
    let portal_interfaces = platform_caps::probe_portals();
    let portal_summary = format_portal_summary(&profile, &portal_interfaces);
    SystemProbe {
        tmux_version,
        portal_summary,
    }
}

pub(in crate::app) fn format_portal_summary(
    profile: &PlatformProfile,
    interfaces: &[PortalInterface],
) -> String {
    let labels: Vec<String> = interfaces
        .iter()
        .map(PortalInterface::format_label)
        .collect();
    if profile.is_wayland() {
        if labels.is_empty() {
            return tr(
                "Desktop portal service did not respond; screenshot and global shortcut permissions may be limited.",
            )
            .to_string();
        }
        let prefix = if profile.is_gnome() {
            tr("GNOME Wayland portal interfaces")
        } else {
            tr("Wayland portal interfaces")
        };
        return format!("{prefix}: {}", labels.join(" · "));
    }
    if !labels.is_empty() {
        return format!("{}: {}", tr("Desktop portals"), labels.join(" · "));
    }
    String::new()
}

pub(in crate::app) fn paste_status_info(
    auto_paste: bool,
    model: PastePermissionModel,
    state: PermissionState,
) -> (SharedString, i32) {
    match model {
        PastePermissionModel::NotRequired => {
            if auto_paste {
                (tr("Paste permission is ready").into(), 1)
            } else {
                (tr("Auto-paste disabled").into(), 0)
            }
        }
        PastePermissionModel::WaylandPortal => match state {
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
        PastePermissionModel::MacAccessibility => {
            if state == PermissionState::Active {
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

pub(in crate::app) fn capabilities_header(profile: &PlatformProfile) -> SharedString {
    let mut parts = vec![tr(&profile.session.to_string()).to_string()];
    if profile.xwayland {
        parts.push(tr("XWayland active").to_string());
    }
    parts.push(format!("{} {}", profile.os, profile.arch));
    parts.join(" · ").into()
}

/// 生成 9 项平台运行时能力条目，用于设置页 Capabilities 网格。
#[allow(clippy::too_many_arguments)]
pub(in crate::app) fn build_capability_items_for(
    profile: &PlatformProfile,
    config: &AppConfig,
    autostart_available: bool,
    ocr: &OcrStatus,
    gnome_helper: &GnomeHelperView,
    probe: &SystemProbe,
    paste_state: PermissionState,
    shortcut_status: &str,
) -> Vec<CapabilityItem> {
    let (clipboard_val, clipboard_tone, clipboard_detail) = match profile.clipboard {
        ClipboardBackend::Native => (tr("Available"), 1, ""),
        ClipboardBackend::WaylandXWaylandOrPortal => match paste_state {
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

    let (paste_val, paste_tone, paste_detail) = match profile.paste_permission {
        PastePermissionModel::NotRequired => (tr("Native input"), 1, ""),
        PastePermissionModel::WaylandPortal => match paste_state {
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
        },
        PastePermissionModel::MacAccessibility => {
            if paste_state == PermissionState::Active {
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

    let (shortcut_val, shortcut_tone, shortcut_detail) = match profile.shortcuts {
        ShortcutBackend::GnomeCustomKeybindings => {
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
        ShortcutBackend::WaylandGlobalShortcutsPortal => {
            if shortcut_status.is_empty() {
                (
                    tr("Desktop portal"),
                    2,
                    tr("Managed through XDG GlobalShortcuts portal"),
                )
            } else {
                (tr("Desktop portal"), 3, shortcut_status)
            }
        }
        ShortcutBackend::NativeHotKey => {
            if shortcut_status.is_empty() {
                (tr("Native registration"), 1, "")
            } else {
                (tr("Native registration"), 3, shortcut_status)
            }
        }
    };

    let (capture_val, capture_tone, capture_detail) = match profile.capture {
        CaptureBackend::GnomeMutterScreenCast => (
            tr("GNOME ScreenCast"),
            1,
            tr("Uses GNOME Mutter ScreenCast (PipeWire)"),
        ),
        CaptureBackend::WaylandPortalOrScreencopy => (
            tr("Desktop portal"),
            2,
            tr("Uses ScreenCast / Screenshot desktop portal"),
        ),
        CaptureBackend::X11Randr
        | CaptureBackend::WindowsGraphicsCapture
        | CaptureBackend::MacScreenCaptureKit => (tr("Native capture"), 1, ""),
    };

    let (pick_val, pick_tone, pick_detail) = match profile.window_pick {
        WindowPickBackend::GnomeShellHelper => {
            let detail = if gnome_helper.tone == 1 {
                ""
            } else {
                gnome_helper.detail.as_str()
            };
            (gnome_helper.title.as_str(), gnome_helper.tone, detail)
        }
        WindowPickBackend::Unavailable => (
            tr("Composite fallback"),
            0,
            tr("Per-window picking is supported on GNOME and X11"),
        ),
        WindowPickBackend::X11NetWm
        | WindowPickBackend::WindowsNative
        | WindowPickBackend::MacCoreGraphics => (tr("Native"), 1, ""),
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
        None if profile.supports_tmux => (tr("Unavailable"), 0, tr("tmux binary not found")),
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
    let profile = PlatformProfile::current();
    let paste_permission_model = match profile.paste_permission {
        PastePermissionModel::NotRequired => 0,
        PastePermissionModel::WaylandPortal => 1,
        PastePermissionModel::MacAccessibility => 2,
    };
    let (paste_status, paste_status_tone) =
        paste_status_info(config.auto_paste, profile.paste_permission, paste_state);
    let items = build_capability_items_for(
        &profile,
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
        can_forget_paste: paste_state.can_forget(),
        paste_status,
        paste_status_tone,
        autostart_status: autostart_status_text(autostart_available, autostart_enabled),
        capabilities_summary: capabilities_header(&profile),
        capability_items: ModelRc::new(VecModel::from(items)),
        portal_summary: probe.portal_summary.as_str().into(),
        ..existing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linux_gnome_profile() -> PlatformProfile {
        PlatformProfile {
            session: platform_caps::DesktopSession::LinuxGnomeWayland,
            xwayland: true,
            shortcuts: ShortcutBackend::GnomeCustomKeybindings,
            capture: CaptureBackend::GnomeMutterScreenCast,
            paste_permission: PastePermissionModel::WaylandPortal,
            window_pick: WindowPickBackend::GnomeShellHelper,
            clipboard: ClipboardBackend::WaylandXWaylandOrPortal,
            supports_tmux: true,
            os: "linux",
            arch: "x86_64",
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
    fn portal_summary_formats_detected_interfaces() {
        let profile = linux_gnome_profile();
        let interfaces = vec![
            PortalInterface {
                name: "Screenshot",
                version: Some(2),
            },
            PortalInterface {
                name: "GlobalShortcuts",
                version: Some(1),
            },
        ];
        let summary = format_portal_summary(&profile, &interfaces);
        assert!(summary.contains("Screenshot v2 · GlobalShortcuts v1"));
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
        let probe = SystemProbe {
            tmux_version: Some("tmux 3.4".into()),
            ..Default::default()
        };
        let profile = linux_gnome_profile();
        let items = build_capability_items_for(
            &profile,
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
    }

    #[test]
    fn paste_status_reports_real_wayland_portal_state() {
        let (_, unauthorized_off) = paste_status_info(
            false,
            PastePermissionModel::WaylandPortal,
            PermissionState::Unauthorized,
        );
        assert_eq!(unauthorized_off, 0);

        let (_, unauthorized_on) = paste_status_info(
            true,
            PastePermissionModel::WaylandPortal,
            PermissionState::Unauthorized,
        );
        assert_eq!(unauthorized_on, 2);

        let (_, token_on) = paste_status_info(
            true,
            PastePermissionModel::WaylandPortal,
            PermissionState::TokenSaved,
        );
        assert_eq!(token_on, 1);

        let (_, active) = paste_status_info(
            false,
            PastePermissionModel::WaylandPortal,
            PermissionState::ActiveWithClipboard,
        );
        assert_eq!(active, 1);
    }
}
