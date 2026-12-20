use crate::{
    identity::PlatformIdentity,
    session::{self, DesktopSession},
};
#[cfg(target_os = "linux")]
use anyhow::Context;
use anyhow::{bail, Result};
use global_hotkey::{hotkey::HotKey, GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::sync::{Arc, Mutex};

#[cfg(target_os = "linux")]
mod gnome;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Open,
    Pin,
    Capture,
}

#[cfg(target_os = "linux")]
impl Action {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Open => "Open Clipboard",
            Self::Pin => "Pin selected clipboard item",
            Self::Capture => "Screenshot",
        }
    }

    const fn portal_id_suffix(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Pin => "pin",
            Self::Capture => "capture",
        }
    }
}

pub type CaptureHandoff = Box<dyn FnOnce() + Send>;

pub enum Activation {
    Open,
    OpenWithToken(String),
    Pin,
    Capture(Option<CaptureHandoff>),
}

impl From<Action> for Activation {
    fn from(action: Action) -> Self {
        match action {
            Action::Open => Self::Open,
            Action::Pin => Self::Pin,
            Action::Capture => Self::Capture(None),
        }
    }
}

type Dispatch = Arc<dyn Fn(Activation) + Send + Sync>;
type Report = Arc<dyn Fn(Status) + Send + Sync>;

pub enum Status {
    Message(String),
    #[cfg(target_os = "linux")]
    Portal(Option<PortalBindings>),
}

#[cfg(target_os = "linux")]
pub struct PortalBindings {
    pub version: u32,
    pub open: String,
    pub pin: String,
    pub capture: String,
}

pub struct Shortcuts {
    native: Option<NativeShortcuts>,
    #[cfg(target_os = "linux")]
    wayland: Option<wayland::Worker>,
}

pub struct Bindings([(Action, HotKey); 3]);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Backend {
    Native,
    Gnome,
    Portal,
    Unavailable,
}

pub fn backend() -> Backend {
    backend_for(session::current(), session::is_gnome())
}

pub(crate) fn backend_for(session: DesktopSession, gnome: bool) -> Backend {
    match session {
        DesktopSession::Native | DesktopSession::X11 => Backend::Native,
        DesktopSession::Wayland if gnome => Backend::Gnome,
        DesktopSession::Wayland => Backend::Portal,
        DesktopSession::Unknown => Backend::Unavailable,
    }
}

pub fn probe_system_conflicts() -> Vec<(String, String)> {
    #[cfg(target_os = "linux")]
    if backend() == Backend::Gnome {
        return gnome::probe_system_conflicts();
    }
    Vec::new()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Rebind {
    Applied,
    Pending,
}

#[cfg(all(test, target_os = "windows"))]
mod windows_tests {
    use super::*;
    use crate::{identity::SLINT_QA_IDENTITY, private_files};

    #[test]
    fn native_rebind_releases_the_replacement_on_persistence_failure() {
        const PANEL: &str = "Ctrl+Alt+Shift+F17";
        const PIN: &str = "Ctrl+Alt+Shift+F18";
        const CAPTURE: &str = "Ctrl+Alt+Shift+F19";
        const REPLACEMENT: &str = "Ctrl+Alt+Shift+F20";
        let mut shortcuts = Shortcuts::start(
            SLINT_QA_IDENTITY.current_platform(),
            PANEL,
            PIN,
            CAPTURE,
            |_| {},
            |Status::Message(message)| panic!("{message}"),
        )
        .unwrap();
        let original_key = PANEL.parse::<HotKey>().unwrap();
        let replacement_key = REPLACEMENT.parse::<HotKey>().unwrap();
        let probe = GlobalHotKeyManager::new().unwrap();
        assert!(probe.register(original_key).is_err());

        let error = shortcuts
            .rebind(
                validate(REPLACEMENT, PIN, CAPTURE).unwrap(),
                || bail!("Fixture failed to write config"),
                |_| panic!("Win32 rebind is synchronous"),
            )
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "Fixture failed to write config");
        assert!(probe.register(original_key).is_err());
        probe.register(replacement_key).unwrap();
        probe.unregister(replacement_key).unwrap();

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shortcuts.json");
        let saved = path.clone();
        let outcome = shortcuts
            .rebind(
                validate(REPLACEMENT, PIN, CAPTURE).unwrap(),
                move || {
                    private_files::write_private(&saved, REPLACEMENT.as_bytes()).map_err(Into::into)
                },
                |_| panic!("Win32 rebind is synchronous"),
            )
            .unwrap();
        assert!(outcome == Rebind::Applied);
        assert_eq!(std::fs::read_to_string(path).unwrap(), REPLACEMENT);
        assert!(probe.register(replacement_key).is_err());
        probe.register(original_key).unwrap();
        probe.unregister(original_key).unwrap();
    }
}

struct NativeShortcuts {
    manager: GlobalHotKeyManager,
    registered: Vec<HotKey>,
    active: Arc<Mutex<Vec<(Action, HotKey)>>>,
}

pub fn can_parse(shortcut: &str) -> bool {
    shortcut.parse::<HotKey>().is_ok()
}

pub fn validate(panel: &str, pin: &str, capture: &str) -> Result<Bindings> {
    let panel = panel
        .parse::<HotKey>()
        .map_err(|error| anyhow::anyhow!("Clipboard shortcut: {error}"))?;
    let pin = pin
        .parse::<HotKey>()
        .map_err(|error| anyhow::anyhow!("Pin shortcut: {error}"))?;
    let capture = capture
        .parse::<HotKey>()
        .map_err(|error| anyhow::anyhow!("Screenshot shortcut: {error}"))?;
    if panel.id() == capture.id() || panel.id() == pin.id() || pin.id() == capture.id() {
        bail!("The clipboard, pin and screenshot shortcuts must differ");
    }
    Ok(Bindings([
        (Action::Open, panel),
        (Action::Pin, pin),
        (Action::Capture, capture),
    ]))
}

impl Shortcuts {
    pub fn start(
        identity: &PlatformIdentity,
        panel: &str,
        pin: &str,
        capture: &str,
        dispatch: impl Fn(Activation) + Send + Sync + 'static,
        report: impl Fn(Status) + Send + Sync + 'static,
    ) -> Result<Self> {
        let report: Report = Arc::new(report);
        let mut bindings = Vec::new();
        for (action, config) in [
            (Action::Open, panel),
            (Action::Pin, pin),
            (Action::Capture, capture),
        ] {
            if config.trim().is_empty() {
                continue;
            }
            match config.parse::<HotKey>() {
                Ok(key)
                    if !bindings
                        .iter()
                        .any(|(_, used): &(_, HotKey)| used.id() == key.id()) =>
                {
                    bindings.push((action, key));
                }
                Ok(_) => report(Status::Message(format!(
                    "{action:?} shortcut conflicts with another Clippy action"
                ))),
                Err(error) => report(Status::Message(format!("{action:?} shortcut: {error}"))),
            }
        }
        let dispatch: Dispatch = Arc::new(dispatch);
        let backend = backend();
        #[cfg(target_os = "linux")]
        if matches!(backend, Backend::Gnome | Backend::Portal) {
            let gnome = backend == Backend::Gnome;
            if bindings.is_empty() {
                if !gnome {
                    report(Status::Portal(None));
                    bail!("No global shortcut is configured");
                }
                report(Status::Message("No global shortcut is configured".into()));
            }
            return Ok(Self {
                native: None,
                wayland: Some(wayland::Worker::start(
                    *identity, gnome, bindings, dispatch, report,
                )?),
            });
        }
        let _ = identity;
        if backend == Backend::Unavailable {
            bail!("Global shortcuts require a desktop session");
        }
        if bindings.is_empty() {
            report(Status::Message("No global shortcut is configured".into()));
        }
        let manager = GlobalHotKeyManager::new()?;
        bindings.retain(|(action, key)| match manager.register(*key) {
            Ok(()) => true,
            Err(error) => {
                report(Status::Message(format!("{action:?} shortcut: {error}")));
                false
            }
        });
        let registered = bindings.iter().map(|(_, key)| *key).collect();
        let active = Arc::new(Mutex::new(bindings));
        let dispatch_bindings = Arc::clone(&active);
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state() == HotKeyState::Pressed {
                let action = dispatch_bindings
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .find_map(|(action, key)| (key.id() == event.id()).then_some(*action));
                if let Some(action) = action {
                    dispatch(action.into());
                }
            }
        }));
        Ok(Self {
            native: Some(NativeShortcuts {
                manager,
                registered,
                active,
            }),
            #[cfg(target_os = "linux")]
            wayland: None,
        })
    }

    pub fn rebind(
        &mut self,
        bindings: Bindings,
        persist: impl FnOnce() -> Result<()> + Send + 'static,
        _completed: impl FnOnce(Result<()>) + Send + 'static,
    ) -> Result<Rebind> {
        if let Some(native) = self.native.as_mut() {
            native.rebind(bindings, persist)?;
            return Ok(Rebind::Applied);
        }
        #[cfg(target_os = "linux")]
        if let Some(worker) = &self.wayland {
            worker.update_gnome(gnome::Update {
                bindings,
                persist: Box::new(persist),
                completed: Box::new(_completed),
            })?;
            return Ok(Rebind::Pending);
        }
        bail!("Global shortcuts are unavailable on this desktop")
    }

    #[cfg(target_os = "linux")]
    pub fn configure_portal(
        &self,
        completed: impl FnOnce(Result<()>) + Send + 'static,
    ) -> Result<()> {
        self.wayland
            .as_ref()
            .context("The desktop shortcut service is unavailable")?
            .configure_portal(Box::new(completed))
    }
}

impl NativeShortcuts {
    fn set_registered(&mut self, key: HotKey, registered: bool) -> global_hotkey::Result<()> {
        if registered {
            self.manager.register(key)?;
            self.registered.push(key);
        } else {
            self.manager.unregister(key)?;
            self.registered.retain(|current| *current != key);
        }
        Ok(())
    }

    fn rebind(&mut self, next: Bindings, persist: impl FnOnce() -> Result<()>) -> Result<()> {
        let mut rollback = Vec::new();
        let applied = (|| {
            for (action, key) in next.0 {
                if !self.registered.contains(&key) {
                    self.set_registered(key, true)
                        .map_err(|error| anyhow::anyhow!("{action:?} shortcut: {error}"))?;
                    rollback.push((key, false));
                }
            }
            for key in self.registered.clone() {
                if !next.0.iter().any(|(_, next_key)| *next_key == key) {
                    self.set_registered(key, false)?;
                    rollback.push((key, true));
                }
            }
            persist()
        })();
        if let Err(error) = applied {
            let failures = rollback
                .into_iter()
                .rev()
                .filter_map(|(key, registered)| self.set_registered(key, registered).err())
                .map(|error| error.to_string())
                .collect::<Vec<_>>();
            if failures.is_empty() {
                return Err(error);
            }
            bail!(
                "{error}. Could not restore shortcuts: {}",
                failures.join(", ")
            );
        }
        // 交换动作使用的按键只需换分派表，仍然需要的物理按键始终保留注册。
        *self.active.lock().unwrap_or_else(|e| e.into_inner()) = next.0.into();
        Ok(())
    }
}

#[cfg(target_os = "linux")]
mod wayland {
    use super::*;
    use ashpd::desktop::{
        global_shortcuts::{GlobalShortcuts, NewShortcut, Shortcut},
        ResponseError,
    };
    use futures_util::StreamExt;
    use global_hotkey::hotkey::{Code, Modifiers};
    use std::collections::HashMap;
    use std::thread;
    use std::time::Duration;
    use tokio::sync::{mpsc, oneshot};
    use zbus::zvariant::{OwnedValue, Value};

    type Configure = Box<dyn FnOnce(Result<()>) + Send>;

    pub(super) struct Worker {
        gnome_commands: Option<mpsc::Sender<gnome::Command>>,
        portal_configuration: Option<mpsc::Sender<Configure>>,
        stop: Option<oneshot::Sender<()>>,
        thread: Option<thread::JoinHandle<()>>,
    }

    impl Worker {
        pub(super) fn start(
            identity: PlatformIdentity,
            gnome: bool,
            bindings: Vec<(Action, HotKey)>,
            dispatch: Dispatch,
            report: Report,
        ) -> std::io::Result<Self> {
            let (send_command, commands) = mpsc::channel(8);
            let endpoint = send_command.clone();
            let (configure, configuration) = mpsc::channel(1);
            let (stop, stopped) = oneshot::channel();
            let thread = thread::Builder::new()
                .name("clippy-shortcuts".into())
                .spawn(move || {
                    let result = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .map_err(anyhow::Error::from)
                        .and_then(|runtime| {
                            if gnome {
                                runtime.block_on(gnome::run(
                                    identity, &bindings, &dispatch, &report, endpoint, commands,
                                    stopped,
                                ))
                            } else {
                                runtime.block_on(portal_loop(
                                    identity,
                                    &bindings,
                                    &dispatch,
                                    &report,
                                    configuration,
                                    stopped,
                                ))
                            }
                        });
                    if let Err(error) = result {
                        if !gnome {
                            report(Status::Portal(None));
                        }
                        report(Status::Message(format!(
                            "Global shortcuts unavailable: {error}"
                        )));
                    }
                })?;
            Ok(Self {
                gnome_commands: gnome.then_some(send_command),
                portal_configuration: (!gnome).then_some(configure),
                stop: Some(stop),
                thread: Some(thread),
            })
        }

        pub(super) fn update_gnome(&self, update: gnome::Update) -> Result<()> {
            self.gnome_commands
                .as_ref()
                .context("Use your desktop settings to manage shortcuts")?
                .try_send(gnome::Command::Update(update))
                .map_err(|_| anyhow::anyhow!("GNOME global shortcuts are unavailable"))
        }

        pub(super) fn configure_portal(&self, configure: Configure) -> Result<()> {
            self.portal_configuration
                .as_ref()
                .context("The desktop shortcut service is unavailable")?
                .try_send(configure)
                .map_err(|_| anyhow::anyhow!("The desktop shortcut service is unavailable"))
        }
    }

    impl Drop for Worker {
        fn drop(&mut self) {
            self.gnome_commands.take();
            if let Some(stop) = self.stop.take() {
                let _ = stop.send(());
            }
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    fn xkb_key_name(code: Code) -> Result<&'static str> {
        let name = match code {
            Code::KeyA => "a",
            Code::KeyB => "b",
            Code::KeyC => "c",
            Code::KeyD => "d",
            Code::KeyE => "e",
            Code::KeyF => "f",
            Code::KeyG => "g",
            Code::KeyH => "h",
            Code::KeyI => "i",
            Code::KeyJ => "j",
            Code::KeyK => "k",
            Code::KeyL => "l",
            Code::KeyM => "m",
            Code::KeyN => "n",
            Code::KeyO => "o",
            Code::KeyP => "p",
            Code::KeyQ => "q",
            Code::KeyR => "r",
            Code::KeyS => "s",
            Code::KeyT => "t",
            Code::KeyU => "u",
            Code::KeyV => "v",
            Code::KeyW => "w",
            Code::KeyX => "x",
            Code::KeyY => "y",
            Code::KeyZ => "z",
            Code::Digit0 => "0",
            Code::Digit1 => "1",
            Code::Digit2 => "2",
            Code::Digit3 => "3",
            Code::Digit4 => "4",
            Code::Digit5 => "5",
            Code::Digit6 => "6",
            Code::Digit7 => "7",
            Code::Digit8 => "8",
            Code::Digit9 => "9",
            Code::F1 => "F1",
            Code::F2 => "F2",
            Code::F3 => "F3",
            Code::F4 => "F4",
            Code::F5 => "F5",
            Code::F6 => "F6",
            Code::F7 => "F7",
            Code::F8 => "F8",
            Code::F9 => "F9",
            Code::F10 => "F10",
            Code::F11 => "F11",
            Code::F12 => "F12",
            Code::F13 => "F13",
            Code::F14 => "F14",
            Code::F15 => "F15",
            Code::F16 => "F16",
            Code::F17 => "F17",
            Code::F18 => "F18",
            Code::F19 => "F19",
            Code::F20 => "F20",
            Code::F21 => "F21",
            Code::F22 => "F22",
            Code::F23 => "F23",
            Code::F24 => "F24",
            Code::ArrowDown => "Down",
            Code::ArrowUp => "Up",
            Code::ArrowLeft => "Left",
            Code::ArrowRight => "Right",
            Code::Enter => "Return",
            Code::Space => "space",
            Code::Tab => "Tab",
            Code::Escape => "Escape",
            Code::Backspace => "BackSpace",
            Code::Delete => "Delete",
            Code::Insert => "Insert",
            Code::Home => "Home",
            Code::End => "End",
            Code::PageUp => "Page_Up",
            Code::PageDown => "Page_Down",
            Code::PrintScreen => "Print",
            Code::Pause => "Pause",
            Code::ScrollLock => "Scroll_Lock",
            Code::CapsLock => "Caps_Lock",
            Code::NumLock => "Num_Lock",
            Code::Backquote => "grave",
            Code::Minus => "minus",
            Code::Equal => "equal",
            Code::BracketLeft => "bracketleft",
            Code::BracketRight => "bracketright",
            Code::Backslash => "backslash",
            Code::Semicolon => "semicolon",
            Code::Quote => "apostrophe",
            Code::Comma => "comma",
            Code::Period => "period",
            Code::Slash => "slash",
            Code::Numpad0 => "KP_0",
            Code::Numpad1 => "KP_1",
            Code::Numpad2 => "KP_2",
            Code::Numpad3 => "KP_3",
            Code::Numpad4 => "KP_4",
            Code::Numpad5 => "KP_5",
            Code::Numpad6 => "KP_6",
            Code::Numpad7 => "KP_7",
            Code::Numpad8 => "KP_8",
            Code::Numpad9 => "KP_9",
            Code::NumpadAdd => "KP_Add",
            Code::NumpadSubtract => "KP_Subtract",
            Code::NumpadMultiply => "KP_Multiply",
            Code::NumpadDivide => "KP_Divide",
            Code::NumpadDecimal => "KP_Decimal",
            Code::NumpadEnter => "KP_Enter",
            Code::NumpadEqual => "KP_Equal",
            _ => bail!("This key is unavailable in the desktop shortcuts backend"),
        };
        Ok(name)
    }

    pub(super) fn trigger(hotkey: HotKey, gnome: bool) -> Result<String> {
        let key = xkb_key_name(hotkey.key)?;
        let mut result = String::new();
        for (flag, name, portal) in [
            (Modifiers::CONTROL, "Control", "CTRL"),
            (Modifiers::ALT, "Alt", "ALT"),
            (Modifiers::SHIFT, "Shift", "SHIFT"),
            (Modifiers::SUPER, "Super", "LOGO"),
        ] {
            if hotkey.mods.contains(flag) {
                if gnome {
                    result.push_str(&format!("<{name}>"));
                } else {
                    result.push_str(portal);
                    result.push('+');
                }
            }
        }
        result.push_str(key);
        Ok(result)
    }

    fn activation_for_portal(action: Action, options: &HashMap<String, OwnedValue>) -> Activation {
        if action == Action::Open {
            if let Some(token) = options
                .get("activation_token")
                .and_then(|value| match &**value {
                    Value::Str(token) if !token.trim().is_empty() => {
                        Some(token.as_str().to_owned())
                    }
                    _ => None,
                })
            {
                return Activation::OpenWithToken(token);
            }
        }
        action.into()
    }

    async fn portal_loop(
        identity: PlatformIdentity,
        bindings: &[(Action, HotKey)],
        dispatch: &Dispatch,
        report: &Report,
        mut configuration: tokio::sync::mpsc::Receiver<Configure>,
        mut stop: oneshot::Receiver<()>,
    ) -> Result<()> {
        let portal = GlobalShortcuts::new().await?;
        let session = tokio::select! {
            _ = &mut stop => return Ok(()),
            session = portal.create_session(Default::default()) => session?,
        };
        let result = async {
            let session_id = serde_json::to_value(&session)?;
            let mut active = Box::pin(portal.receive_activated().await?);
            let mut changed = Box::pin(portal.receive_shortcuts_changed().await?);
            let mut closed = Box::pin(session.receive_closed().await?);
            let mut requested = Vec::new();
            for &(action, key) in bindings {
                let preferred = trigger(key, false)?;
                let id = format!("{}.{}", identity.shortcut_namespace, action.portal_id_suffix());
                let shortcut =
                    NewShortcut::new(&id, action.label()).preferred_trigger(Some(preferred.as_str()));
                requested.push((action, id, shortcut));
            }
            let shortcuts = requested.iter().map(|(_, _, key)| key.clone()).collect::<Vec<_>>();
            let request = tokio::select! {
                _ = &mut stop => return Ok(()),
                result = portal.bind_shortcuts(&session, &shortcuts, None, Default::default()) => result?,
            };
            let mut accepted = match request.response() {
                Ok(response) => response.shortcuts().to_vec(),
                Err(ashpd::Error::Response(ResponseError::Cancelled)) => Vec::new(),
                Err(error) => return Err(error.into()),
            };
            report_portal(portal.version(), &requested, &accepted, report);
            loop {
                tokio::select! {
                    _ = &mut stop => return Ok(()),
                    _ = closed.next() => bail!("the desktop closed the shortcut session"),
                    request = configuration.recv() => {
                        let Some(completed) = request else { return Ok(()) };
                        let result = tokio::select! {
                            _ = &mut stop => return Ok(()),
                            result = tokio::time::timeout(Duration::from_secs(4), portal.configure_shortcuts(
                                &session, None, Default::default(),
                            )) => match result {
                                Ok(response) => response.map_err(anyhow::Error::from),
                                Err(_) => Err(anyhow::anyhow!("The desktop shortcut settings timed out")),
                            },
                        };
                        completed(result);
                    }
                    event = changed.next() => {
                        let Some(event) = event else { bail!("portal disconnected") };
                        if session_id.as_str() == Some(event.session_handle().as_str()) {
                            accepted = event.shortcuts().to_vec();
                            report_portal(portal.version(), &requested, &accepted, report);
                        }
                    }
                    event = active.next() => {
                        let Some(event) = event else { bail!("portal disconnected") };
                        if session_id.as_str() == Some(event.session_handle().as_str()) {
                            if let Some((action, _, _)) = requested.iter().find(|(_, id, _)| {
                                id == event.shortcut_id()
                                    && accepted.iter().any(|key| key.id() == id)
                            }) {
                                dispatch(activation_for_portal(*action, event.options()));
                            }
                        }
                    }
                }
            }
        }.await;
        let _ = tokio::time::timeout(Duration::from_secs(1), session.close()).await;
        result
    }

    fn report_portal(
        version: u32,
        requested: &[(Action, String, NewShortcut)],
        accepted: &[Shortcut],
        report: &Report,
    ) {
        let mut state = PortalBindings {
            version,
            open: String::new(),
            pin: String::new(),
            capture: String::new(),
        };
        for (action, id, _) in requested {
            if let Some(binding) = accepted.iter().find(|shortcut| shortcut.id() == id) {
                let description = match action {
                    Action::Open => &mut state.open,
                    Action::Pin => &mut state.pin,
                    Action::Capture => &mut state.capture,
                };
                description.push_str(binding.trigger_description());
            }
        }
        report(Status::Portal(Some(state)));
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use zbus::zvariant::Str;

        #[test]
        fn portal_shortcut_syntax_matches_desktop_specification() {
            let key = "Ctrl+Shift+S".parse().unwrap();
            assert_eq!(trigger(key, false).unwrap(), "CTRL+SHIFT+s");
            assert_eq!(
                trigger("Alt+BracketLeft".parse().unwrap(), false).unwrap(),
                "ALT+bracketleft"
            );
            assert_eq!(
                trigger("Ctrl+Shift+Equal".parse().unwrap(), false).unwrap(),
                "CTRL+SHIFT+equal"
            );
            assert_eq!(
                trigger("Ctrl+PrintScreen".parse().unwrap(), true).unwrap(),
                "<Control>Print"
            );
            assert_eq!(
                trigger("Ctrl+NumpadAdd".parse().unwrap(), false).unwrap(),
                "CTRL+KP_Add"
            );
            assert!(trigger("AudioVolumeUp".parse().unwrap(), false).is_err());
        }

        #[test]
        fn portal_activation_preserves_non_empty_activation_token_for_open() {
            let mut options = HashMap::new();
            options.insert(
                "activation_token".to_owned(),
                OwnedValue::from(Str::from("xdg-token-123")),
            );
            assert!(matches!(
                activation_for_portal(Action::Open, &options),
                Activation::OpenWithToken(token) if token == "xdg-token-123"
            ));
            assert!(matches!(
                activation_for_portal(Action::Pin, &options),
                Activation::Pin
            ));

            let empty = HashMap::new();
            assert!(matches!(
                activation_for_portal(Action::Open, &empty),
                Activation::Open
            ));
        }
    }
}
