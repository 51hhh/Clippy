/// Linux 会话类型与原生桌面。Wayland 会话中可同时存在 XWayland。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DesktopSession {
    X11,
    Wayland,
    Native,
    Unknown,
}

impl DesktopSession {
    pub fn from_linux_environment(
        session_type: Option<&str>,
        has_wayland_display: bool,
        has_x11_display: bool,
    ) -> Self {
        match session_type.map(str::trim) {
            Some(value) if value.eq_ignore_ascii_case("wayland") => Self::Wayland,
            Some(value) if value.eq_ignore_ascii_case("x11") => Self::X11,
            _ if has_wayland_display => Self::Wayland,
            _ if has_x11_display => Self::X11,
            _ => Self::Unknown,
        }
    }

    pub fn has_xwayland(self, has_x11_display: bool) -> bool {
        self == Self::Wayland && has_x11_display
    }
}

pub fn current() -> DesktopSession {
    #[cfg(target_os = "linux")]
    return DesktopSession::from_linux_environment(
        std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
        display_is_set("WAYLAND_DISPLAY"),
        display_is_set("DISPLAY"),
    );
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    return DesktopSession::Native;
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    DesktopSession::Unknown
}

#[cfg(target_os = "linux")]
fn display_is_set(variable: &str) -> bool {
    std::env::var_os(variable).is_some_and(|value| !value.is_empty())
}

pub fn has_xwayland() -> bool {
    #[cfg(target_os = "linux")]
    return current().has_xwayland(display_is_set("DISPLAY"));
    #[cfg(not(target_os = "linux"))]
    false
}

pub fn is_wayland() -> bool {
    current() == DesktopSession::Wayland
}

pub fn linux_desktop_name(desktop: Option<&str>, session: Option<&str>) -> Option<String> {
    let mut first = None;
    let mut kde = false;
    for part in [desktop, session]
        .into_iter()
        .flatten()
        .flat_map(|value| value.split(':'))
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let part = part.to_ascii_lowercase();
        if part == "gnome" {
            return Some(part);
        }
        kde |= part == "kde" || part.starts_with("plasma");
        first.get_or_insert(part);
    }
    if kde {
        return Some("kde".into());
    }
    first
}

pub fn desktop_name() -> Option<String> {
    #[cfg(target_os = "linux")]
    return linux_desktop_name(
        std::env::var("XDG_CURRENT_DESKTOP").ok().as_deref(),
        std::env::var("XDG_SESSION_DESKTOP").ok().as_deref(),
    );
    #[cfg(not(target_os = "linux"))]
    None
}

pub fn is_gnome() -> bool {
    desktop_name().as_deref() == Some("gnome")
}

#[cfg(target_os = "linux")]
pub(crate) fn is_kde() -> bool {
    desktop_name().as_deref() == Some("kde")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_linux_session_takes_precedence_over_stale_display_variables() {
        let x11 = DesktopSession::from_linux_environment(Some(" X11 "), true, true);
        assert_eq!(x11, DesktopSession::X11);
        assert!(!x11.has_xwayland(true));
        let wayland = DesktopSession::from_linux_environment(Some("Wayland"), false, true);
        assert_eq!(wayland, DesktopSession::Wayland);
        assert!(wayland.has_xwayland(true));
        assert!(!wayland.has_xwayland(false));
    }

    #[test]
    fn missing_session_type_falls_back_to_display_availability() {
        use DesktopSession::{Unknown, Wayland, X11};
        assert_eq!(
            DesktopSession::from_linux_environment(None, true, true),
            Wayland
        );
        assert_eq!(
            DesktopSession::from_linux_environment(None, false, true),
            X11
        );
        assert_eq!(
            DesktopSession::from_linux_environment(Some("tty"), false, false),
            Unknown
        );
    }

    #[test]
    fn recognizes_composite_gnome_and_plasma_names() {
        assert_eq!(
            linux_desktop_name(Some("ubuntu: GNOME"), None).as_deref(),
            Some("gnome")
        );
        assert_eq!(
            linux_desktop_name(None, Some("plasmawayland")).as_deref(),
            Some("kde")
        );
        assert_eq!(
            linux_desktop_name(Some(" Xfce "), None).as_deref(),
            Some("xfce")
        );
    }
}
