use std::fmt;

/// 运行时桌面与会话形态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopSession {
    LinuxGnomeWayland,
    LinuxWaylandPortal,
    LinuxX11,
    Windows,
    MacOs,
}

/// 全局快捷键后端形态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutBackend {
    GnomeCustomKeybindings,
    WaylandGlobalShortcutsPortal,
    NativeHotKey,
}

/// 屏幕捕获后端形态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureBackend {
    GnomeMutterScreenCast,
    WaylandPortalOrScreencopy,
    X11Randr,
    WindowsGraphicsCapture,
    MacScreenCaptureKit,
}

/// 自动粘贴权限模型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PastePermissionModel {
    WaylandPortal,
    MacAccessibility,
    NotRequired,
}

/// 窗口速选几何与定位后端。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowPickBackend {
    GnomeShellHelper,
    X11NetWm,
    WindowsNative,
    MacCoreGraphics,
    Unavailable,
}

/// 剪贴板访问模型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardBackend {
    Native,
    WaylandXWaylandOrPortal,
}

/// 已检测到的 XDG Desktop Portal 接口与版本。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortalInterface {
    pub name: &'static str,
    pub version: Option<u32>,
}

impl PortalInterface {
    pub fn format_label(&self) -> String {
        match self.version {
            Some(version) => format!("{} v{version}", self.name),
            None => self.name.to_owned(),
        }
    }
}

/// 根据操作系统与运行时会话自动判定的平台能力画像。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlatformProfile {
    pub session: DesktopSession,
    pub xwayland: bool,
    pub shortcuts: ShortcutBackend,
    pub capture: CaptureBackend,
    pub paste_permission: PastePermissionModel,
    pub window_pick: WindowPickBackend,
    pub clipboard: ClipboardBackend,
    pub supports_tmux: bool,
    pub os: &'static str,
    pub arch: &'static str,
}

impl PlatformProfile {
    /// 获取当前进程的平台与会话能力画像（纯内存环境读取，无阻塞 I/O）。
    pub fn current() -> Self {
        #[cfg(target_os = "linux")]
        let (is_wayland, is_gnome, has_display, has_wayland) = (
            crate::session::is_wayland(),
            crate::session::is_gnome(),
            std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty()),
            std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()),
        );
        #[cfg(not(target_os = "linux"))]
        let (is_wayland, is_gnome, has_display, has_wayland) = (false, false, false, false);

        Self::resolve(
            std::env::consts::OS,
            std::env::consts::ARCH,
            is_wayland,
            is_gnome,
            has_display,
            has_wayland,
        )
    }

    pub fn is_wayland(&self) -> bool {
        matches!(
            self.session,
            DesktopSession::LinuxGnomeWayland | DesktopSession::LinuxWaylandPortal
        )
    }

    pub fn is_gnome(&self) -> bool {
        matches!(self.session, DesktopSession::LinuxGnomeWayland)
    }

    pub fn shortcuts_desktop_managed(&self) -> bool {
        matches!(
            self.shortcuts,
            ShortcutBackend::WaylandGlobalShortcutsPortal
        )
    }

    fn resolve(
        os: &'static str,
        arch: &'static str,
        is_wayland: bool,
        is_gnome: bool,
        has_display: bool,
        has_wayland: bool,
    ) -> Self {
        match os {
            "windows" => Self {
                session: DesktopSession::Windows,
                xwayland: false,
                shortcuts: ShortcutBackend::NativeHotKey,
                capture: CaptureBackend::WindowsGraphicsCapture,
                paste_permission: PastePermissionModel::NotRequired,
                window_pick: WindowPickBackend::WindowsNative,
                clipboard: ClipboardBackend::Native,
                supports_tmux: false,
                os,
                arch,
            },
            "macos" => Self {
                session: DesktopSession::MacOs,
                xwayland: false,
                shortcuts: ShortcutBackend::NativeHotKey,
                capture: CaptureBackend::MacScreenCaptureKit,
                paste_permission: PastePermissionModel::MacAccessibility,
                window_pick: WindowPickBackend::MacCoreGraphics,
                clipboard: ClipboardBackend::Native,
                supports_tmux: false,
                os,
                arch,
            },
            _ if is_wayland && is_gnome => Self {
                session: DesktopSession::LinuxGnomeWayland,
                xwayland: has_display,
                shortcuts: ShortcutBackend::GnomeCustomKeybindings,
                capture: CaptureBackend::GnomeMutterScreenCast,
                paste_permission: PastePermissionModel::WaylandPortal,
                window_pick: WindowPickBackend::GnomeShellHelper,
                clipboard: ClipboardBackend::WaylandXWaylandOrPortal,
                supports_tmux: true,
                os,
                arch,
            },
            _ if is_wayland => Self {
                session: DesktopSession::LinuxWaylandPortal,
                xwayland: has_display,
                shortcuts: ShortcutBackend::WaylandGlobalShortcutsPortal,
                capture: CaptureBackend::WaylandPortalOrScreencopy,
                paste_permission: PastePermissionModel::WaylandPortal,
                window_pick: WindowPickBackend::Unavailable,
                clipboard: ClipboardBackend::WaylandXWaylandOrPortal,
                supports_tmux: true,
                os,
                arch,
            },
            _ => Self {
                session: DesktopSession::LinuxX11,
                xwayland: has_wayland,
                shortcuts: ShortcutBackend::NativeHotKey,
                capture: CaptureBackend::X11Randr,
                paste_permission: PastePermissionModel::NotRequired,
                window_pick: WindowPickBackend::X11NetWm,
                clipboard: ClipboardBackend::Native,
                supports_tmux: true,
                os,
                arch,
            },
        }
    }
}

impl fmt::Display for DesktopSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::LinuxGnomeWayland => "Wayland (GNOME)",
            Self::LinuxWaylandPortal => "Wayland",
            Self::LinuxX11 => "X11",
            Self::Windows => "Windows",
            Self::MacOs => "macOS",
        };
        f.write_str(label)
    }
}

/// 探测 Linux 桌面 Portal 接口与版本（通过原生 zbus 查询，不派生外部 gdbus 进程）。
pub fn probe_portals() -> Vec<PortalInterface> {
    #[cfg(target_os = "linux")]
    {
        probe_portals_linux()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Vec::new()
    }
}

#[cfg(target_os = "linux")]
fn probe_portals_linux() -> Vec<PortalInterface> {
    use std::time::Duration;

    const PORTAL_BUS: &str = "org.freedesktop.portal.Desktop";
    const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
    const WANTED: [(&str, &str); 5] = [
        ("org.freedesktop.portal.Screenshot", "Screenshot"),
        ("org.freedesktop.portal.ScreenCast", "ScreenCast"),
        ("org.freedesktop.portal.GlobalShortcuts", "GlobalShortcuts"),
        ("org.freedesktop.portal.RemoteDesktop", "RemoteDesktop"),
        ("org.freedesktop.portal.Clipboard", "Clipboard"),
    ];

    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return Vec::new();
    };
    runtime.block_on(async {
        let Ok(Ok(bus)) =
            tokio::time::timeout(Duration::from_millis(350), zbus::Connection::session()).await
        else {
            return Vec::new();
        };
        let Ok(dbus) = zbus::fdo::DBusProxy::new(&bus).await else {
            return Vec::new();
        };
        let has_owner = tokio::time::timeout(
            Duration::from_millis(250),
            dbus.name_has_owner(PORTAL_BUS.try_into().expect("valid bus name")),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or(false);
        if !has_owner && !crate::session::is_wayland() {
            // X11 / QA 隔离会话未运行 Portal 守护进程时直接跳过，避免触发 D-Bus 按需拉起。
            return Vec::new();
        }
        let Ok(props) = zbus::fdo::PropertiesProxy::builder(&bus)
            .destination(PORTAL_BUS)
            .and_then(|b| b.path(PORTAL_PATH))
            .map(|b| b.cache_properties(zbus::proxy::CacheProperties::No))
        else {
            return Vec::new();
        };
        let Ok(props) = props.build().await else {
            return Vec::new();
        };

        let mut found = Vec::new();
        for (iface, label) in WANTED {
            let Ok(iface_name) = iface.try_into() else {
                continue;
            };
            let reply =
                tokio::time::timeout(Duration::from_millis(200), props.get(iface_name, "version"))
                    .await;
            if let Ok(Ok(value)) = reply {
                let version = u32::try_from(&value).ok();
                found.push(PortalInterface {
                    name: label,
                    version,
                });
            }
        }
        found
    })
}

/// 探测 Linux 终端复用器 `tmux` 版本（非 Linux 平台固定返回 `None`）。
pub fn probe_tmux_version() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let output = std::process::Command::new("tmux").arg("-V").output().ok()?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_backends_for_all_desktop_and_os_profiles() {
        let gnome = PlatformProfile::resolve("linux", "x86_64", true, true, true, true);
        assert_eq!(gnome.session, DesktopSession::LinuxGnomeWayland);
        assert_eq!(gnome.shortcuts, ShortcutBackend::GnomeCustomKeybindings);
        assert_eq!(gnome.capture, CaptureBackend::GnomeMutterScreenCast);
        assert_eq!(gnome.paste_permission, PastePermissionModel::WaylandPortal);
        assert_eq!(gnome.window_pick, WindowPickBackend::GnomeShellHelper);
        assert!(gnome.xwayland);
        assert!(!gnome.shortcuts_desktop_managed());

        let kde = PlatformProfile::resolve("linux", "x86_64", true, false, false, true);
        assert_eq!(kde.session, DesktopSession::LinuxWaylandPortal);
        assert_eq!(kde.shortcuts, ShortcutBackend::WaylandGlobalShortcutsPortal);
        assert_eq!(kde.capture, CaptureBackend::WaylandPortalOrScreencopy);
        assert_eq!(kde.window_pick, WindowPickBackend::Unavailable);
        assert!(kde.shortcuts_desktop_managed());

        let x11 = PlatformProfile::resolve("linux", "x86_64", false, false, true, false);
        assert_eq!(x11.session, DesktopSession::LinuxX11);
        assert_eq!(x11.shortcuts, ShortcutBackend::NativeHotKey);
        assert_eq!(x11.capture, CaptureBackend::X11Randr);
        assert_eq!(x11.paste_permission, PastePermissionModel::NotRequired);
        assert_eq!(x11.window_pick, WindowPickBackend::X11NetWm);

        let win = PlatformProfile::resolve("windows", "x86_64", false, false, false, false);
        assert_eq!(win.session, DesktopSession::Windows);
        assert_eq!(win.shortcuts, ShortcutBackend::NativeHotKey);
        assert_eq!(win.capture, CaptureBackend::WindowsGraphicsCapture);
        assert_eq!(win.paste_permission, PastePermissionModel::NotRequired);
        assert_eq!(win.window_pick, WindowPickBackend::WindowsNative);
        assert!(!win.supports_tmux);

        let mac = PlatformProfile::resolve("macos", "aarch64", false, false, false, false);
        assert_eq!(mac.session, DesktopSession::MacOs);
        assert_eq!(mac.shortcuts, ShortcutBackend::NativeHotKey);
        assert_eq!(mac.capture, CaptureBackend::MacScreenCaptureKit);
        assert_eq!(mac.paste_permission, PastePermissionModel::MacAccessibility);
        assert_eq!(mac.window_pick, WindowPickBackend::MacCoreGraphics);
        assert!(!mac.supports_tmux);
    }

    #[test]
    fn formats_portal_interface_labels_with_and_without_versions() {
        assert_eq!(
            PortalInterface {
                name: "RemoteDesktop",
                version: Some(2),
            }
            .format_label(),
            "RemoteDesktop v2"
        );
        assert_eq!(
            PortalInterface {
                name: "Clipboard",
                version: None,
            }
            .format_label(),
            "Clipboard"
        );
    }
}
