//! 设置和诊断使用的只读平台能力。这里不打开捕获会话，也不申请授权。

use crate::{
    capture::{self, Backend as CaptureBackend},
    session::{self, DesktopSession},
    shortcuts::{self, Backend as ShortcutBackend},
};

#[cfg(target_os = "linux")]
mod portal;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Availability {
    Available,
    PermissionRequired,
    Unavailable,
    Unverified,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Interface {
    #[default]
    Unverified,
    Missing,
    Version(u32),
}

impl Interface {
    pub fn version(self) -> Option<u32> {
        match self {
            Self::Version(version) => Some(version),
            _ => None,
        }
    }

    pub fn permission(self) -> Availability {
        match self {
            Self::Version(_) => Availability::PermissionRequired,
            Self::Missing => Availability::Unavailable,
            Self::Unverified => Availability::Unverified,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Portal {
    pub screenshot: Interface,
    pub screen_cast: Interface,
    pub global_shortcuts: Interface,
    pub remote_desktop: Interface,
    pub clipboard: Interface,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClipboardBackend {
    Native,
    Wayland,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PasteBackend {
    Native,
    Accessibility,
    RemoteDesktop,
    Unavailable,
}

/// 窗口速选几何与定位后端。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WindowPickBackend {
    GnomeShellHelper,
    X11NetWm,
    WindowsNative,
    MacCoreGraphics,
    CompositeFallback,
    Unavailable,
}

#[derive(Clone, Debug)]
pub struct Capabilities {
    pub session: DesktopSession,
    pub gnome: bool,
    pub xwayland: bool,
    pub supports_tmux: bool,
    pub capture: Option<CaptureBackend>,
    pub capture_status: Availability,
    pub shortcuts: ShortcutBackend,
    pub shortcut_status: Availability,
    pub clipboard: ClipboardBackend,
    pub paste: PasteBackend,
    pub paste_status: Availability,
    pub window_pick: WindowPickBackend,
    pub portal: Portal,
}

impl Capabilities {
    /// 在界面首帧同步读取宿主配置，动态接口留给后台探测。
    pub fn current() -> Self {
        Self::from_backends(capture::backend_hint(), Portal::default(), false)
    }

    pub fn probe() -> Self {
        #[cfg(target_os = "linux")]
        let portal = if matches!(
            session::current(),
            DesktopSession::X11 | DesktopSession::Wayland
        ) {
            portal::probe()
        } else {
            Portal::default()
        };
        #[cfg(not(target_os = "linux"))]
        let portal = Portal::default();
        Self::from_backends(capture::probe_backend(), portal, true)
    }

    fn from_backends(capture: Option<CaptureBackend>, portal: Portal, probed: bool) -> Self {
        Self::from_parts(
            std::env::consts::OS,
            session::current(),
            session::is_gnome(),
            session::has_xwayland(),
            capture,
            portal,
            probed,
        )
    }

    fn from_parts(
        os: &str,
        session: DesktopSession,
        gnome: bool,
        xwayland: bool,
        capture: Option<CaptureBackend>,
        portal: Portal,
        probed: bool,
    ) -> Self {
        use Availability::{Available, Unavailable, Unverified};
        let capture_status = match capture {
            Some(CaptureBackend::ScreenCastPortal) => portal.screen_cast.permission(),
            #[cfg(target_os = "macos")]
            Some(CaptureBackend::Macos) if probed => {
                if objc2_core_graphics::CGPreflightScreenCaptureAccess() {
                    Available
                } else {
                    Availability::PermissionRequired
                }
            }
            Some(CaptureBackend::Macos | CaptureBackend::Mutter) => Unverified,
            Some(_) => Available,
            None if session == DesktopSession::Wayland && !probed => Unverified,
            None => Unavailable,
        };
        let shortcuts = shortcuts::backend_for(session, gnome);
        let shortcut_status = match shortcuts {
            ShortcutBackend::Native => Available,
            ShortcutBackend::Gnome => Unverified,
            ShortcutBackend::Portal => portal.global_shortcuts.permission(),
            ShortcutBackend::Unavailable => Unavailable,
        };
        let (clipboard, paste, paste_status) = match session {
            DesktopSession::Wayland => (
                ClipboardBackend::Wayland,
                PasteBackend::RemoteDesktop,
                portal.remote_desktop.permission(),
            ),
            DesktopSession::Native if os == "macos" => {
                #[cfg(target_os = "macos")]
                let status = if !probed {
                    Unverified
                } else if objc2_core_graphics::CGPreflightPostEventAccess() {
                    Available
                } else {
                    Availability::PermissionRequired
                };
                #[cfg(not(target_os = "macos"))]
                let status = Unverified;
                (
                    ClipboardBackend::Native,
                    PasteBackend::Accessibility,
                    status,
                )
            }
            DesktopSession::X11 | DesktopSession::Native => {
                (ClipboardBackend::Native, PasteBackend::Native, Available)
            }
            DesktopSession::Unknown => (
                ClipboardBackend::Unavailable,
                PasteBackend::Unavailable,
                Unavailable,
            ),
        };
        let window_pick = match session {
            DesktopSession::Wayland if gnome => WindowPickBackend::GnomeShellHelper,
            DesktopSession::Wayland => WindowPickBackend::CompositeFallback,
            DesktopSession::X11 => WindowPickBackend::X11NetWm,
            DesktopSession::Native if os == "macos" => WindowPickBackend::MacCoreGraphics,
            DesktopSession::Native => WindowPickBackend::WindowsNative,
            DesktopSession::Unknown => WindowPickBackend::Unavailable,
        };
        Self {
            session,
            gnome,
            xwayland,
            supports_tmux: os == "linux" && session != DesktopSession::Unknown,
            capture,
            capture_status,
            shortcuts,
            shortcut_status,
            clipboard,
            paste,
            paste_status,
            window_pick,
            portal,
        }
    }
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
    fn a_portal_version_only_confirms_that_permission_can_be_requested() {
        assert_eq!(
            Interface::Version(2).permission(),
            Availability::PermissionRequired
        );
        assert_eq!(Interface::Missing.permission(), Availability::Unavailable);
        assert_eq!(Interface::Unverified.permission(), Availability::Unverified);
    }

    #[test]
    fn resolves_platform_backends_and_window_pick_across_targets() {
        let gnome = Capabilities::from_parts(
            "linux",
            DesktopSession::Wayland,
            true,
            true,
            Some(CaptureBackend::Mutter),
            Portal::default(),
            true,
        );
        assert_eq!(gnome.shortcuts, ShortcutBackend::Gnome);
        assert_eq!(gnome.paste, PasteBackend::RemoteDesktop);
        assert_eq!(gnome.window_pick, WindowPickBackend::GnomeShellHelper);
        assert!(gnome.supports_tmux);
        assert!(gnome.xwayland);

        let wayland = Capabilities::from_parts(
            "linux",
            DesktopSession::Wayland,
            false,
            false,
            Some(CaptureBackend::ScreenCastPortal),
            Portal {
                screen_cast: Interface::Version(4),
                ..Portal::default()
            },
            true,
        );
        assert_eq!(wayland.shortcuts, ShortcutBackend::Portal);
        assert_eq!(wayland.capture_status, Availability::PermissionRequired);
        assert_eq!(wayland.window_pick, WindowPickBackend::CompositeFallback);
        assert!(wayland.supports_tmux);

        let win = Capabilities::from_parts(
            "windows",
            DesktopSession::Native,
            false,
            false,
            Some(CaptureBackend::Windows),
            Portal::default(),
            true,
        );
        assert_eq!(win.shortcuts, ShortcutBackend::Native);
        assert_eq!(win.paste, PasteBackend::Native);
        assert_eq!(win.paste_status, Availability::Available);
        assert_eq!(win.window_pick, WindowPickBackend::WindowsNative);
        assert!(!win.supports_tmux);

        let mac = Capabilities::from_parts(
            "macos",
            DesktopSession::Native,
            false,
            false,
            Some(CaptureBackend::Macos),
            Portal::default(),
            false,
        );
        assert_eq!(mac.paste, PasteBackend::Accessibility);
        assert_eq!(mac.window_pick, WindowPickBackend::MacCoreGraphics);
        assert!(!mac.supports_tmux);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_uses_native_paths_without_portal_queries() {
        let current = Capabilities::probe();
        assert_eq!(current.session, DesktopSession::Native);
        assert_eq!(current.capture, Some(CaptureBackend::Windows));
        assert_eq!(current.shortcuts, ShortcutBackend::Native);
        assert_eq!(current.clipboard, ClipboardBackend::Native);
        assert_eq!(current.paste, PasteBackend::Native);
        assert_eq!(current.window_pick, WindowPickBackend::WindowsNative);
        assert!(!current.supports_tmux);
        assert_eq!(current.portal, Portal::default());
    }
}
