use super::{Completion, PermissionListener, PermissionState};
use crate::private_files::{is_private, replace_private_file, write_private};
use anyhow::{anyhow, bail, Result};
use ashpd::desktop::remote_desktop::{DeviceType, KeyState, RemoteDesktop, SelectDevicesOptions};
use ashpd::desktop::{PersistMode, ResponseError, Session};
use futures_util::StreamExt;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering},
    Arc,
};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use zbus::{
    proxy::SignalStream,
    zvariant::{serialized::Context as DbusContext, to_bytes, OwnedObjectPath, LE},
};

mod clipboard;
pub(crate) use clipboard::Client as ClipboardClient;

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Authorize,
    AuthorizeClipboard,
    Paste,
}

enum Command {
    Input(Operation, Completion),
    Clipboard(clipboard::Request),
}

pub(super) struct Worker {
    commands: mpsc::Sender<Command>,
    clipboard: ClipboardClient,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub(super) fn start(
        path: PathBuf,
        state: Arc<AtomicU8>,
        on_state_change: Option<PermissionListener>,
    ) -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (commands, receiver) = mpsc::channel(2);
        let (stop, stopped) = oneshot::channel();
        let generation = Arc::new(AtomicU64::new(0));
        let concealed = Arc::new(AtomicBool::new(false));
        let clipboard =
            ClipboardClient::new(commands.clone(), generation.clone(), concealed.clone());
        let thread = thread::Builder::new()
            .name("clippy-paste-portal".into())
            .spawn(move || {
                runtime.block_on(run(
                    path,
                    receiver,
                    stopped,
                    generation,
                    concealed,
                    state,
                    on_state_change,
                ))
            })?;
        Ok(Self {
            commands,
            clipboard,
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    pub(super) fn dispatch(&self, operation: Operation, complete: Completion) {
        if let Err(error) = self.commands.try_send(Command::Input(operation, complete)) {
            let Command::Input(_, complete) = error.into_inner() else {
                unreachable!()
            };
            complete(Err(anyhow!(
                "The paste permission service is busy or closed"
            )));
        }
    }

    pub(super) fn clipboard(&self) -> Option<ClipboardClient> {
        self.clipboard.generation().map(|_| self.clipboard.clone())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Active {
    remote: RemoteDesktop,
    session: Session<RemoteDesktop>,
    session_closed: Option<SignalStream<'static>>,
    clipboard: Option<clipboard::Binding>,
}

enum SessionEvent {
    SessionClosed,
    Clipboard(clipboard::Event),
}

pub(super) async fn subscribe_session_closed(
    connection: &zbus::Connection,
    session: &Session<RemoteDesktop>,
) -> Result<(OwnedObjectPath, SignalStream<'static>)> {
    let path: OwnedObjectPath = to_bytes(DbusContext::new_dbus(LE, 0), session)?
        .deserialize()?
        .0;
    let stream = zbus::Proxy::new_owned(
        connection.clone(),
        "org.freedesktop.portal.Desktop",
        path.clone(),
        "org.freedesktop.portal.Session",
    )
    .await?
    .receive_signal("Closed")
    .await?;
    Ok((path, stream))
}

async fn next_session_event(session: &mut Option<Active>) -> SessionEvent {
    let Some(active) = session.as_mut() else {
        return std::future::pending().await;
    };
    if let Some(binding) = active.clipboard.as_mut() {
        return match binding.next().await {
            clipboard::Event::Closed => SessionEvent::SessionClosed,
            event => SessionEvent::Clipboard(event),
        };
    }
    match active.session_closed.as_mut() {
        Some(stream) => {
            let _ = stream.next().await;
            SessionEvent::SessionClosed
        }
        None => std::future::pending().await,
    }
}

async fn run(
    path: PathBuf,
    mut commands: mpsc::Receiver<Command>,
    mut stop: oneshot::Receiver<()>,
    generation: Arc<AtomicU64>,
    concealed: Arc<AtomicBool>,
    state: Arc<AtomicU8>,
    on_state_change: Option<PermissionListener>,
) {
    let mut session: Option<Active> = None;
    let mut attempted_restore = false;
    sync_state(session.as_ref(), &path, &state, on_state_change.as_ref());
    loop {
        let command = tokio::select! {
            biased;
            _ = &mut stop => break,
            event = next_session_event(&mut session) => {
                match event {
                    SessionEvent::SessionClosed => {
                        concealed.store(false, Ordering::Release);
                        close(&mut session, &generation, &path, &state, on_state_change.as_ref()).await;
                    }
                    SessionEvent::Clipboard(event) => {
                        if let Some(active) = session.as_mut() {
                            if let Some(binding) = active.clipboard.as_mut() {
                                tokio::select! {
                                    _ = &mut stop => break,
                                    () = binding.observe(&active.session, event) => (),
                                }
                            }
                        }
                    }
                }
                continue;
            }
            Some(command) = commands.recv() => command,
        };
        match command {
            Command::Input(operation, complete) => {
                let result = tokio::select! {
                    _ = &mut stop => break,
                    result = execute(&mut session, &mut attempted_restore, &path, operation, &generation, &concealed, &state, on_state_change.as_ref()) => result,
                };
                if result.is_err() {
                    concealed.store(false, Ordering::Release);
                    close(
                        &mut session,
                        &generation,
                        &path,
                        &state,
                        on_state_change.as_ref(),
                    )
                    .await;
                } else {
                    sync_state(session.as_ref(), &path, &state, on_state_change.as_ref());
                }
                complete(result);
            }
            Command::Clipboard(request) => {
                if let Some(active) = session.as_mut() {
                    if let Some(binding) = &mut active.clipboard {
                        tokio::select! {
                            _ = &mut stop => break,
                            () = binding.command(&active.session, request) => (),
                        }
                        if generation.load(Ordering::Acquire) == 0 {
                            concealed.store(false, Ordering::Release);
                            close(
                                &mut session,
                                &generation,
                                &path,
                                &state,
                                on_state_change.as_ref(),
                            )
                            .await;
                        }
                        continue;
                    }
                }
                request.closed();
            }
        }
    }
    concealed.store(false, Ordering::Release);
    close(
        &mut session,
        &generation,
        &path,
        &state,
        on_state_change.as_ref(),
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
async fn execute(
    session: &mut Option<Active>,
    attempted_restore: &mut bool,
    path: &Path,
    operation: Operation,
    generation: &Arc<AtomicU64>,
    concealed: &Arc<AtomicBool>,
    state: &AtomicU8,
    on_state_change: Option<&PermissionListener>,
) -> Result<()> {
    let with_clipboard = matches!(operation, Operation::AuthorizeClipboard);
    if with_clipboard
        && session
            .as_ref()
            .is_some_and(|active| active.clipboard.is_none())
    {
        close(session, generation, path, state, on_state_change).await;
    }
    if session.is_none() {
        let token = read_token(path);
        if matches!(operation, Operation::Paste) && (*attempted_restore || token.is_none()) {
            bail!("Enable Wayland paste permission in Clippy first");
        }
        *attempted_restore = true;
        // 清除授权会关闭 worker。新会话需要当前 runtime 可以驱动的 D-Bus 连接。
        let connection = zbus::Connection::session().await?;
        let proxy = RemoteDesktop::with_connection(connection.clone()).await?;
        let created = proxy.create_session(Default::default()).await?;
        let session_closed = if with_clipboard {
            None
        } else {
            Some(subscribe_session_closed(&connection, &created).await?.1)
        };
        *session = Some(Active {
            remote: proxy,
            session: created,
            session_closed,
            clipboard: None,
        });
        let active = session.as_mut().expect("New Portal session");
        let proxy = &active.remote;
        let used_restore_token = proxy.version() >= 2 && token.is_some();
        let mut selection =
            SelectDevicesOptions::default().set_devices(Some(DeviceType::Keyboard.into()));
        if proxy.version() >= 2 {
            selection = selection
                .set_persist_mode(PersistMode::ExplicitlyRevoked)
                .set_restore_token(token.as_deref());
        }
        map_portal_error(
            proxy
                .select_devices(&active.session, selection)
                .await
                .and_then(|request| request.response()),
        )?;
        if with_clipboard {
            active.clipboard = Some(
                clipboard::Binding::prepare(
                    connection,
                    &active.session,
                    generation.clone(),
                    concealed.clone(),
                )
                .await?,
            );
        }
        let started = proxy.start(&active.session, None, Default::default()).await;
        let response = started.and_then(|request| request.response());
        let granted = match response {
            Ok(granted) => granted,
            Err(error) => {
                // Start 已被桌面拒绝或取消时，旧的一次性 restore token 通常已作废。
                if used_restore_token {
                    remove_token_if_exists(path);
                }
                return Err(format_portal_error(error));
            }
        };
        if !granted.devices().contains(DeviceType::Keyboard) {
            if used_restore_token {
                remove_token_if_exists(path);
            }
            bail!("The desktop did not grant keyboard control");
        }
        if with_clipboard && !granted.is_clipboard_enabled() {
            if used_restore_token {
                remove_token_if_exists(path);
            }
            bail!("The desktop did not grant clipboard access");
        }
        apply_granted_restore_token(
            path,
            granted.restore_token(),
            used_restore_token,
            attempted_restore,
        )?;
        if let Some(binding) = &active.clipboard {
            binding.advance();
        }
    }
    if matches!(operation, Operation::Paste) {
        let active = session.as_ref().expect("Authorized Portal session");
        tokio::time::sleep(Duration::from_millis(120)).await;
        let key = |key, state| {
            active
                .remote
                .notify_keyboard_keysym(&active.session, key, state, Default::default())
        };
        key(0xffe3, KeyState::Pressed).await?;
        let pressed = key(0x76, KeyState::Pressed).await;
        let release_v = key(0x76, KeyState::Released).await;
        let release_control = key(0xffe3, KeyState::Released).await;
        pressed?;
        release_v?;
        release_control?;
    }
    Ok(())
}

fn map_portal_error<T>(result: ashpd::Result<T>) -> Result<T> {
    result.map_err(format_portal_error)
}

fn format_portal_error(error: ashpd::Error) -> anyhow::Error {
    match error {
        ashpd::Error::Response(ResponseError::Cancelled) => {
            anyhow!("Wayland authorization was cancelled")
        }
        other => other.into(),
    }
}

fn apply_granted_restore_token(
    path: &Path,
    next_token: Option<&str>,
    used_restore_token: bool,
    attempted_restore: &mut bool,
) -> Result<()> {
    if let Some(next) = next_token.filter(|value| valid_token(value)) {
        let temporary = path.with_extension("tmp");
        write_private(&temporary, next.as_bytes())?;
        replace_private_file(&temporary, path)?;
        // 新令牌已妥善落盘，后续若因锁屏/挂起断开会话，可自动静默续期。
        *attempted_restore = false;
    } else if used_restore_token {
        remove_token_if_exists(path);
    }
    Ok(())
}

fn remove_token_if_exists(path: &Path) {
    let _ = match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    };
}

async fn close(
    session: &mut Option<Active>,
    generation: &AtomicU64,
    path: &Path,
    state: &AtomicU8,
    on_state_change: Option<&PermissionListener>,
) {
    generation.store(0, Ordering::Release);
    if let Some(active) = session.take() {
        drop(active.session_closed);
        drop(active.clipboard);
        let _ = tokio::time::timeout(Duration::from_secs(1), active.session.close()).await;
    }
    sync_state(None, path, state, on_state_change);
}

fn sync_state(
    session: Option<&Active>,
    path: &Path,
    state: &AtomicU8,
    on_state_change: Option<&PermissionListener>,
) {
    let next = match session {
        Some(active) if active.clipboard.is_some() => PermissionState::ActiveWithClipboard,
        Some(_) => PermissionState::Active,
        None if has_saved_token(path) => PermissionState::TokenSaved,
        None => PermissionState::Unauthorized,
    };
    let previous = state.swap(next as u8, Ordering::AcqRel);
    if previous != next as u8 {
        if let Some(listener) = on_state_change {
            listener(next);
        }
    }
}

pub(super) fn has_saved_token(path: &Path) -> bool {
    read_token(path).is_some()
}

fn read_token(path: &Path) -> Option<String> {
    if !is_private(path) || std::fs::metadata(path).ok()?.len() > 4096 {
        return None;
    }
    std::fs::read_to_string(path)
        .ok()
        .filter(|value| valid_token(value))
}

fn valid_token(value: &str) -> bool {
    !value.is_empty() && value.len() <= 4096 && !value.chars().any(char::is_whitespace)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn validates_saved_restore_token_permissions_and_contents() {
        let dir = tempfile::tempdir().unwrap();
        let token_path = dir.path().join("remote-desktop-restore-token");
        assert!(!has_saved_token(&token_path));

        write_private(&token_path, b"valid-restore-token-12345").unwrap();
        assert!(has_saved_token(&token_path));

        std::fs::set_permissions(&token_path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!has_saved_token(&token_path));

        write_private(&token_path, b"token with spaces").unwrap();
        assert!(!has_saved_token(&token_path));

        write_private(&token_path, "a".repeat(4097).as_bytes()).unwrap();
        assert!(!has_saved_token(&token_path));
    }

    #[test]
    fn restore_token_rotation_resets_attempted_restore_and_updates_state() {
        let dir = tempfile::tempdir().unwrap();
        let token_path = dir.path().join("remote-desktop-restore-token");
        let state = AtomicU8::new(PermissionState::Unauthorized as u8);
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded = Arc::clone(&events);
        let listener: PermissionListener = Arc::new(move |next| {
            recorded.lock().unwrap().push(next);
        });

        let mut attempted_restore = true;
        apply_granted_restore_token(
            &token_path,
            Some("new-token-xyz"),
            true,
            &mut attempted_restore,
        )
        .unwrap();
        assert!(!attempted_restore);
        assert!(has_saved_token(&token_path));

        sync_state(None, &token_path, &state, Some(&listener));
        assert_eq!(
            PermissionState::from_u8(state.load(Ordering::Acquire)),
            PermissionState::TokenSaved
        );

        let mut attempted_after_missing = true;
        apply_granted_restore_token(&token_path, None, true, &mut attempted_after_missing).unwrap();
        assert!(attempted_after_missing);
        assert!(!has_saved_token(&token_path));

        sync_state(None, &token_path, &state, Some(&listener));
        assert_eq!(
            *events.lock().unwrap(),
            vec![PermissionState::TokenSaved, PermissionState::Unauthorized]
        );
    }
}
