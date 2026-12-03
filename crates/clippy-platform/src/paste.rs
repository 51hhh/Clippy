use crate::capabilities::{PastePermissionModel, PlatformProfile};
use anyhow::{bail, Result};
use std::path::Path;
use std::sync::{
    atomic::{AtomicU8, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
mod portal;
#[cfg(target_os = "linux")]
pub(crate) use portal::ClipboardClient;

/// 自动粘贴 / Wayland 输入与剪贴板授权状态。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum PermissionState {
    #[default]
    NotRequired = 0,
    Unauthorized = 1,
    TokenSaved = 2,
    Active = 3,
    ActiveWithClipboard = 4,
}

impl PermissionState {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Active | Self::ActiveWithClipboard)
    }

    pub fn has_saved_token(self) -> bool {
        matches!(self, Self::TokenSaved)
    }

    pub fn can_forget(self) -> bool {
        matches!(
            self,
            Self::TokenSaved | Self::Active | Self::ActiveWithClipboard
        )
    }

    pub fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Unauthorized,
            2 => Self::TokenSaved,
            3 => Self::Active,
            4 => Self::ActiveWithClipboard,
            _ => Self::NotRequired,
        }
    }
}

pub type PermissionListener = Arc<dyn Fn(PermissionState) + Send + Sync>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Target(Focus);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Focus {
    #[cfg(target_os = "linux")]
    X11(u32),
    #[cfg(target_os = "linux")]
    Wayland,
    #[cfg(target_os = "windows")]
    Win32(usize, u32),
    #[cfg(target_os = "macos")]
    Mac(i32),
}

/// 面板显示前取目标，粘贴时只确认焦点已经自然回到该目标。
pub fn capture_target() -> Option<Target> {
    #[cfg(target_os = "linux")]
    {
        if crate::session::is_wayland() {
            return Some(Target(Focus::Wayland));
        }
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::ConnectionExt;
        let (connection, screen) = x11rb::connect(None).ok()?;
        let focus = connection.get_input_focus().ok()?.reply().ok()?.focus;
        let root = connection.setup().roots[screen].root;
        (focus > 1 && focus != root).then_some(Target(Focus::X11(focus)))
    }
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId,
        };
        let window = unsafe { GetForegroundWindow() };
        if window.is_null() {
            return None;
        }
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(window, &mut pid) };
        (pid != 0 && pid != std::process::id())
            .then_some(Target(Focus::Win32(window as usize, pid)))
    }
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::NSWorkspace;
        let application = NSWorkspace::sharedWorkspace().frontmostApplication()?;
        let pid = application.processIdentifier();
        (pid > 0 && pid as u32 != std::process::id()).then_some(Target(Focus::Mac(pid)))
    }
}

type Completion = Box<dyn FnOnce(Result<()>) + Send>;

pub struct Paste {
    #[cfg(target_os = "linux")]
    portal: Option<portal::Worker>,
    #[cfg(target_os = "linux")]
    token_path: std::path::PathBuf,
    state: Arc<AtomicU8>,
    on_state_change: Option<PermissionListener>,
}

impl Paste {
    pub fn new(data_directory: &Path) -> Self {
        Self::build(data_directory, None)
    }

    pub fn with_state_listener(data_directory: &Path, listener: PermissionListener) -> Self {
        Self::build(data_directory, Some(listener))
    }

    fn build(data_directory: &Path, on_state_change: Option<PermissionListener>) -> Self {
        #[cfg(target_os = "linux")]
        let token_path = data_directory.join("remote-desktop-restore-token");
        #[cfg(not(target_os = "linux"))]
        let _ = data_directory;

        let initial = match PlatformProfile::current().paste_permission {
            PastePermissionModel::NotRequired => PermissionState::NotRequired,
            PastePermissionModel::MacAccessibility => PermissionState::Unauthorized,
            PastePermissionModel::WaylandPortal => {
                #[cfg(target_os = "linux")]
                if portal::has_saved_token(&token_path) {
                    PermissionState::TokenSaved
                } else {
                    PermissionState::Unauthorized
                }
                #[cfg(not(target_os = "linux"))]
                PermissionState::Unauthorized
            }
        };
        Self {
            #[cfg(target_os = "linux")]
            portal: None,
            #[cfg(target_os = "linux")]
            token_path,
            state: Arc::new(AtomicU8::new(initial as u8)),
            on_state_change,
        }
    }

    pub fn permission_state(&self) -> PermissionState {
        PermissionState::from_u8(self.state.load(Ordering::Acquire))
    }

    pub fn authorize(&mut self, complete: Completion) {
        #[cfg(target_os = "linux")]
        if crate::session::is_wayland() {
            self.dispatch_portal(portal::Operation::Authorize, complete);
            return;
        }
        #[cfg(target_os = "macos")]
        {
            let settings = enigo::Settings {
                open_prompt_to_get_permissions: true,
                ..Default::default()
            };
            let result = enigo::Enigo::new(&settings).map(|_| ()).map_err(Into::into);
            if result.is_ok() {
                self.publish_state(PermissionState::Active);
            }
            complete(result);
            return;
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.publish_state(PermissionState::NotRequired);
            complete(Ok(()));
        }
    }

    pub fn inject(&mut self, target: Target, complete: Completion) {
        #[cfg(target_os = "linux")]
        if target.0 == Focus::Wayland {
            self.dispatch_portal(portal::Operation::Paste, complete);
            return;
        }
        complete(inject_native(target));
    }

    #[cfg(target_os = "linux")]
    pub fn authorize_clipboard(&mut self, complete: Completion) {
        self.dispatch_portal(portal::Operation::AuthorizeClipboard, complete);
    }

    #[cfg(target_os = "linux")]
    pub fn clipboard(&self) -> Option<crate::clipboard::Clipboard> {
        self.portal
            .as_ref()?
            .clipboard()
            .map(crate::clipboard::Clipboard::with_portal)
    }

    pub fn close(&mut self) {
        #[cfg(target_os = "linux")]
        {
            self.portal.take();
            self.refresh_idle_state();
        }
    }

    pub fn forget_permission(&mut self) -> Result<()> {
        self.close();
        #[cfg(target_os = "linux")]
        match std::fs::remove_file(&self.token_path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        self.refresh_idle_state();
        Ok(())
    }

    fn publish_state(&self, next: PermissionState) {
        let previous = self.state.swap(next as u8, Ordering::AcqRel);
        if previous != next as u8 {
            if let Some(listener) = &self.on_state_change {
                listener(next);
            }
        }
    }

    fn refresh_idle_state(&self) {
        let next = match PlatformProfile::current().paste_permission {
            PastePermissionModel::NotRequired => PermissionState::NotRequired,
            PastePermissionModel::MacAccessibility => PermissionState::Unauthorized,
            PastePermissionModel::WaylandPortal => {
                #[cfg(target_os = "linux")]
                if portal::has_saved_token(&self.token_path) {
                    PermissionState::TokenSaved
                } else {
                    PermissionState::Unauthorized
                }
                #[cfg(not(target_os = "linux"))]
                PermissionState::Unauthorized
            }
        };
        self.publish_state(next);
    }

    #[cfg(target_os = "linux")]
    fn dispatch_portal(&mut self, operation: portal::Operation, complete: Completion) {
        if self.portal.is_none() {
            match portal::Worker::start(
                self.token_path.clone(),
                self.state.clone(),
                self.on_state_change.clone(),
            ) {
                Ok(worker) => self.portal = Some(worker),
                Err(error) => {
                    complete(Err(error.into()));
                    return;
                }
            }
        }
        self.portal
            .as_ref()
            .expect("Portal worker established")
            .dispatch(operation, complete);
    }
}

/// 查询当前平台的无状态默认/持久化权限状态（用于 UI 启动与静态快照）。
pub fn initial_permission_state(data_directory: &Path) -> PermissionState {
    match PlatformProfile::current().paste_permission {
        PastePermissionModel::NotRequired => PermissionState::NotRequired,
        PastePermissionModel::MacAccessibility => PermissionState::Unauthorized,
        PastePermissionModel::WaylandPortal => {
            #[cfg(target_os = "linux")]
            if portal::has_saved_token(&data_directory.join("remote-desktop-restore-token")) {
                PermissionState::TokenSaved
            } else {
                PermissionState::Unauthorized
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = data_directory;
                PermissionState::Unauthorized
            }
        }
    }
}

fn inject_native(target: Target) -> Result<()> {
    use enigo::{Direction::*, Enigo, Key, Keyboard, Settings};
    let settings = Settings {
        open_prompt_to_get_permissions: false,
        ..Settings::default()
    };
    let mut input = Enigo::new(&settings)?;
    wait_for_focus(target, capture_target)?;
    let modifier = if cfg!(target_os = "macos") {
        Key::Meta
    } else {
        Key::Control
    };
    input.key(modifier, Press)?;
    let key = Key::Unicode('v');
    let click = input.key(key, Click);
    if click.is_err() {
        let _ = input.key(key, Release);
    }
    let release = input.key(modifier, Release);
    click?;
    release?;
    Ok(())
}

fn wait_for_focus(target: Target, mut focused: impl FnMut() -> Option<Target>) -> Result<()> {
    let deadline = Instant::now() + Duration::from_millis(450);
    loop {
        match focused() {
            Some(current) if current == target => return Ok(()),
            Some(_) => bail!("Paste target changed"),
            None if Instant::now() >= deadline => bail!("Paste target did not regain focus"),
            None => std::thread::sleep(Duration::from_millis(15)),
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn accepts_own_target_after_focus_settles_and_rejects_third_window() {
        let target = Target(Focus::X11(90));
        let mut sequence = [None, Some(target)].into_iter();
        assert!(wait_for_focus(target, || sequence.next().unwrap()).is_ok());
        assert!(wait_for_focus(target, || Some(Target(Focus::X11(91)))).is_err());
    }
}
