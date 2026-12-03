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

#[derive(Clone, Debug)]
pub struct Capabilities {
    pub session: DesktopSession,
    pub gnome: bool,
    pub xwayland: bool,
    pub capture: Option<CaptureBackend>,
    pub capture_status: Availability,
    pub shortcuts: ShortcutBackend,
    pub shortcut_status: Availability,
    pub clipboard: ClipboardBackend,
    pub paste: PasteBackend,
    pub paste_status: Availability,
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
        use Availability::{Available, Unavailable, Unverified};
        let session = session::current();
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
        let shortcuts = shortcuts::backend();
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
            #[cfg(target_os = "macos")]
            DesktopSession::Native => (
                ClipboardBackend::Native,
                PasteBackend::Accessibility,
                if !probed {
                    Unverified
                } else if objc2_core_graphics::CGPreflightPostEventAccess() {
                    Available
                } else {
                    Availability::PermissionRequired
                },
            ),
            DesktopSession::X11 => (ClipboardBackend::Native, PasteBackend::Native, Available),
            #[cfg(not(target_os = "macos"))]
            DesktopSession::Native => (ClipboardBackend::Native, PasteBackend::Native, Available),
            DesktopSession::Unknown => (
                ClipboardBackend::Unavailable,
                PasteBackend::Unavailable,
                Unavailable,
            ),
        };
        Self {
            session,
            gnome: session::is_gnome(),
            xwayland: session::has_xwayland(),
            capture,
            capture_status,
            shortcuts,
            shortcut_status,
            clipboard,
            paste,
            paste_status,
            portal,
        }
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

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_uses_native_paths_without_portal_queries() {
        let current = Capabilities::probe();
        assert_eq!(current.session, DesktopSession::Native);
        assert_eq!(current.capture, Some(CaptureBackend::Windows));
        assert_eq!(current.shortcuts, ShortcutBackend::Native);
        assert_eq!(current.clipboard, ClipboardBackend::Native);
        assert_eq!(current.paste, PasteBackend::Native);
        assert_eq!(current.portal, Portal::default());
    }
}
