use crate::{gnome_settings, private_files};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs,
    future::Future,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use zbus::{connection::Builder, zvariant::OwnedValue, Connection, Proxy};

const UUID: &str = "clippy-windows@clippy.local";
const VERSION: u32 = 10;
const LEGACY_SHORTCUT_PROTOCOL_VERSION: u32 = 6;
const METADATA: &str =
    include_str!("../../../gnome-extension/clippy-windows@clippy.local/metadata.json");
const SCRIPT: &str =
    include_str!("../../../gnome-extension/clippy-windows@clippy.local/extension.js");
const METADATA_FILE: &str = "metadata.json";
const SCRIPT_FILE: &str = "extension.js";
const TOKEN_FILE: &str = "token";
const LEGACY_CAPTURE_SHORTCUT_FILE: &str = "capture-shortcut";
const SHELL_BUS: &str = "org.gnome.Shell";
const SHELL_PATH: &str = "/org/gnome/Shell";
const EXTENSIONS_INTERFACE: &str = "org.gnome.Shell.Extensions";
const HELPER_PATH: &str = "/org/gnome/Shell/Extensions/ClippyWindows";
const HELPER_INTERFACE: &str = "org.gnome.Shell.Extensions.ClippyWindows";
const CAPTURE_API_VERSION: u32 = 1;
const SCHEMA: &str = "org.gnome.shell";
const ENABLED: &str = "enabled-extensions";
const DISABLED: &str = "disabled-extensions";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Refresh,
    Install,
    Enable,
    Disable,
    Remove,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    NotInstalled,
    Disabled,
    AwaitingLogin,
    Ready,
    UpdateAvailable,
    NeedsRepair,
    UserExtensionsOff,
    Unavailable,
    ManagedElsewhere,
    UnsupportedShell,
}

pub struct Status {
    pub state: State,
    pub version: Option<u32>,
    pub running_version: Option<u32>,
    pub removable: bool,
}

#[derive(Deserialize)]
struct Manifest {
    uuid: String,
    version: u32,
    #[serde(rename = "shell-version")]
    shell_versions: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Bundle {
    Missing,
    Local { version: u32, complete: bool },
    Foreign,
}

impl Bundle {
    fn version(self) -> Option<u32> {
        match self {
            Self::Local { version, .. } => Some(version),
            _ => None,
        }
    }
}

struct Registration {
    path: PathBuf,
    version: Option<u32>,
}

struct Shell {
    bus: Connection,
    directory: PathBuf,
}

struct Snapshot {
    bundle: Bundle,
    registration: Option<Registration>,
    running: Option<u32>,
    capture_ready: bool,
    compatible: bool,
    user_extensions: bool,
    enabled: bool,
}

pub fn manage(action: Action) -> Result<Status> {
    ensure!(
        crate::session::is_gnome() && crate::session::is_wayland(),
        "The helper is used on GNOME Wayland"
    );
    block_on(manage_async(action))
}

async fn manage_async(action: Action) -> Result<Status> {
    let shell = Shell {
        bus: connect(Duration::from_millis(750)).await?,
        directory: directory()?,
    };
    let current = shell.snapshot().await?;
    if action == Action::Refresh {
        return shell.status(current).await;
    }
    ensure!(
        !shell.protected(&current),
        "This extension is managed outside this copy of Clippy"
    );
    ensure!(
        current.compatible,
        "This GNOME Shell version is outside the bundled helper's supported range"
    );
    let registered = current.registration.is_some();
    if matches!(action, Action::Install | Action::Remove)
        && current.running == Some(LEGACY_SHORTCUT_PROTOCOL_VERSION)
    {
        // 从遗留 v6 升级或清理时，先通知内存中的旧扩展释放截图快捷键 grab，再写盘切换。
        let _ = shell.release_legacy_v6_capture_shortcut().await;
    }
    match action {
        Action::Install => {
            install_files(&shell.directory, current.bundle)?;
            shell.set_enabled(true, registered).await?;
        }
        Action::Enable => {
            ensure!(
                matches!(current.bundle, Bundle::Local { complete: true, .. }),
                "Install the helper before enabling it"
            );
            shell.set_enabled(true, registered).await?;
        }
        Action::Disable | Action::Remove => {
            ensure!(
                matches!(current.bundle, Bundle::Local { .. }),
                "The helper is no longer installed"
            );
            shell.set_enabled(false, registered).await?;
            ensure!(
                shell.wait_for_running(false).await?,
                "GNOME has not finished disabling the helper"
            );
            if action == Action::Remove {
                set_membership(DISABLED, false)?;
                remove_files(&shell.directory)?;
            }
        }
        Action::Refresh => unreachable!(),
    }
    if matches!(action, Action::Install | Action::Enable) && registered && current.user_extensions {
        shell.wait_for_running(true).await?;
    }
    let updated = shell.snapshot().await?;
    shell.status(updated).await
}

fn block_on<T>(future: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("Cannot initialize the GNOME extension D-Bus runtime")?
        .block_on(future)
}

impl Shell {
    async fn extensions(&self) -> Result<Proxy<'_>> {
        Ok(Proxy::new(&self.bus, SHELL_BUS, SHELL_PATH, EXTENSIONS_INTERFACE).await?)
    }

    async fn snapshot(&self) -> Result<Snapshot> {
        let extensions = self.extensions().await?;
        let info: HashMap<String, OwnedValue> =
            extensions.call("GetExtensionInfo", &(UUID,)).await?;
        let registration = if info.is_empty() {
            None
        } else {
            let path: &str = info
                .get("path")
                .context("GNOME did not return the extension path")?
                .try_into()?;
            let version = info
                .get("version")
                .map(f64::try_from)
                .transpose()?
                .map(|version| version as u32);
            Some(Registration {
                path: path.into(),
                version,
            })
        };
        let shell_version: String = extensions.get_property("ShellVersion").await?;
        let major = shell_version
            .split('.')
            .next()
            .expect("split has at least one entry");
        let bundle = bundle_at(&self.directory)?;
        let running = self.running_version().await?;
        Ok(Snapshot {
            bundle,
            registration,
            running,
            capture_ready: running == Some(VERSION)
                && helper_version(&self.bus, "GetCaptureApiVersion").await?
                    == Some(CAPTURE_API_VERSION),
            compatible: embedded()
                .shell_versions
                .iter()
                .any(|version| version == major),
            user_extensions: extensions.get_property("UserExtensionsEnabled").await?,
            enabled: matches!(bundle, Bundle::Local { .. })
                && listed(ENABLED)?
                && !listed(DISABLED)?,
        })
    }

    fn protected(&self, snapshot: &Snapshot) -> bool {
        snapshot.bundle == Bundle::Foreign
            || installed_version(snapshot).is_some_and(|version| version > VERSION)
            || snapshot
                .registration
                .as_ref()
                .is_some_and(|entry| entry.path != self.directory)
    }

    async fn status(&self, snapshot: Snapshot) -> Result<Status> {
        let protected = self.protected(&snapshot);
        let state = if protected {
            State::ManagedElsewhere
        } else if !snapshot.compatible {
            State::UnsupportedShell
        } else {
            match snapshot.bundle {
                Bundle::Missing => State::NotInstalled,
                Bundle::Foreign => unreachable!("外部扩展已单独处理"),
                Bundle::Local { version, .. } if version < VERSION => State::UpdateAvailable,
                Bundle::Local {
                    complete: false, ..
                } => State::NeedsRepair,
                Bundle::Local { .. } if !snapshot.enabled && snapshot.running.is_none() => {
                    State::Disabled
                }
                Bundle::Local { .. } if !snapshot.user_extensions => State::UserExtensionsOff,
                Bundle::Local { version, .. }
                    if snapshot
                        .registration
                        .as_ref()
                        .and_then(|entry| entry.version)
                        != Some(version)
                        || snapshot.running.is_some_and(|running| running != version)
                        || (snapshot.running.is_some() && !snapshot.capture_ready) =>
                {
                    State::AwaitingLogin
                }
                Bundle::Local { .. } if snapshot.running.is_none() => State::Unavailable,
                Bundle::Local { .. } => {
                    let token = read_token(&self.directory)?
                        .context("The helper's private token is unavailable")?;
                    window_reply(&self.bus, &token).await?;
                    State::Ready
                }
            }
        };
        Ok(Status {
            state,
            version: if state == State::NotInstalled {
                None
            } else {
                installed_version(&snapshot)
            },
            running_version: snapshot.running,
            removable: !protected
                && snapshot.compatible
                && matches!(snapshot.bundle, Bundle::Local { .. }),
        })
    }

    async fn running_version(&self) -> Result<Option<u32>> {
        helper_version(&self.bus, "GetVersion").await
    }

    async fn release_legacy_v6_capture_shortcut(&self) -> Result<()> {
        let Some(token) = read_token(&self.directory)? else {
            return Ok(());
        };
        match self
            .bus
            .call_method(
                Some(SHELL_BUS),
                HELPER_PATH,
                Some(HELPER_INTERFACE),
                "SetCaptureShortcut",
                &(token.as_str(), ""),
            )
            .await
        {
            Ok(_) => Ok(()),
            Err(zbus::Error::MethodError(name, _, _))
                if matches!(
                    name.as_str(),
                    "org.freedesktop.DBus.Error.UnknownMethod"
                        | "org.freedesktop.DBus.Error.UnknownObject"
                        | "org.freedesktop.DBus.Error.ServiceUnknown"
                        | "org.freedesktop.DBus.Error.NameHasNoOwner"
                ) =>
            {
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }

    async fn set_enabled(&self, enabled: bool, registered: bool) -> Result<()> {
        if registered {
            let method = if enabled {
                "EnableExtension"
            } else {
                "DisableExtension"
            };
            let accepted: bool = self.extensions().await?.call(method, &(UUID,)).await?;
            ensure!(accepted, "GNOME rejected the helper's requested state");
        } else {
            // 新目录要等下次登录才会进入 GNOME 的注册表，先保存用户选择。
            if enabled {
                set_membership(DISABLED, false)?;
            }
            set_membership(ENABLED, enabled)?;
        }
        Ok(())
    }

    async fn wait_for_running(&self, expected: bool) -> Result<bool> {
        let deadline = Instant::now() + Duration::from_millis(400);
        loop {
            if self.running_version().await?.is_some() == expected {
                return Ok(true);
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }
}

fn installed_version(snapshot: &Snapshot) -> Option<u32> {
    snapshot.bundle.version().max(snapshot.running).max(
        snapshot
            .registration
            .as_ref()
            .and_then(|entry| entry.version),
    )
}

fn embedded() -> Manifest {
    let manifest: Manifest = serde_json::from_str(METADATA).expect("内嵌的扩展清单经过门禁校验");
    assert_eq!((manifest.uuid.as_str(), manifest.version), (UUID, VERSION));
    manifest
}

fn directory() -> Result<PathBuf> {
    Ok(dirs::data_dir()
        .context("Cannot locate the GNOME extension data directory")?
        .join("gnome-shell/extensions")
        .join(UUID))
}

fn entry(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn bundle_at(path: &Path) -> Result<Bundle> {
    let Some(directory) = entry(path)? else {
        return Ok(Bundle::Missing);
    };
    if !directory.is_dir() {
        return Ok(Bundle::Foreign);
    }
    for name in [METADATA_FILE, SCRIPT_FILE, TOKEN_FILE] {
        if entry(&path.join(name))?.is_some_and(|item| !item.is_file()) {
            return Ok(Bundle::Foreign);
        }
    }
    let Some(metadata) = read_optional(&path.join(METADATA_FILE))? else {
        return Ok(Bundle::Foreign);
    };
    let Ok(manifest) = serde_json::from_slice::<Manifest>(&metadata) else {
        return Ok(Bundle::Foreign);
    };
    if manifest.uuid != UUID {
        return Ok(Bundle::Foreign);
    }
    let complete = metadata == METADATA.as_bytes()
        && read_optional(&path.join(SCRIPT_FILE))?.as_deref() == Some(SCRIPT.as_bytes())
        && read_token(path)?.is_some();
    Ok(Bundle::Local {
        version: manifest.version,
        complete,
    })
}

fn read_optional(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn read_token(directory: &Path) -> Result<Option<String>> {
    let path = directory.join(TOKEN_FILE);
    if !entry(&path)?.is_some_and(|item| item.is_file()) || !private_files::is_private(&path) {
        return Ok(None);
    }
    let token = read_optional(&path)?.and_then(|bytes| String::from_utf8(bytes).ok());
    Ok(token
        .map(|value| value.trim().to_owned())
        .filter(|value| value.len() >= 16))
}

fn install_files(path: &Path, bundle: Bundle) -> Result<()> {
    match bundle {
        Bundle::Missing => {
            let parent = path.parent().expect("扩展目录位于用户 extensions 目录");
            fs::create_dir_all(parent)?;
            let staging = tempfile::tempdir_in(parent)?;
            write_bundle(staging.path())?;
            fs::rename(staging.path(), path)?;
        }
        Bundle::Local { version, .. } if version <= VERSION => write_bundle(path)?,
        _ => anyhow::bail!("The installed extension must be managed externally"),
    }
    Ok(())
}

fn write_bundle(path: &Path) -> Result<()> {
    if read_token(path)?.is_none() {
        let mut bytes = [0u8; 32];
        fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        let token = bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        write_asset(path, TOKEN_FILE, token.as_bytes())?;
    }
    // 最后提交清单，避免 GNOME 在安装过程中读到新版本和旧脚本。
    write_asset(path, SCRIPT_FILE, SCRIPT.as_bytes())?;
    write_asset(path, METADATA_FILE, METADATA.as_bytes())?;
    remove_optional_file(&path.join(LEGACY_CAPTURE_SHORTCUT_FILE))?;
    Ok(())
}

fn remove_optional_file(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn write_asset(directory: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let destination = directory.join(name);
    if read_optional(&destination)?.as_deref() != Some(bytes) {
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        file.write_all(bytes)?;
        file.as_file().sync_all()?;
        file.persist(destination)?;
    }
    Ok(())
}

fn remove_files(path: &Path) -> Result<()> {
    for name in [
        SCRIPT_FILE,
        TOKEN_FILE,
        METADATA_FILE,
        LEGACY_CAPTURE_SHORTCUT_FILE,
    ] {
        remove_optional_file(&path.join(name))?;
    }
    if fs::read_dir(path)?.next().is_none() {
        fs::remove_dir(path)?;
    }
    Ok(())
}

fn listed(key: &str) -> Result<bool> {
    let raw = gnome_settings::run(&["get", SCHEMA, key])?;
    Ok(parse_entries(&raw)?.into_iter().any(is_our_entry))
}

fn is_our_entry(entry: &str) -> bool {
    &entry[1..entry.len() - 1] == UUID
}

fn set_membership(key: &str, enabled: bool) -> Result<()> {
    let raw = gnome_settings::run(&["get", SCHEMA, key])?;
    let Some(value) = change_entries(&raw, enabled)? else {
        return Ok(());
    };
    gnome_settings::run(&["set", SCHEMA, key, &value])?;
    Ok(())
}

fn change_entries(raw: &str, enabled: bool) -> Result<Option<String>> {
    let mut entries = parse_entries(raw)?;
    if entries.iter().copied().any(is_our_entry) == enabled {
        return Ok(None);
    }
    let entry = format!("'{UUID}'");
    if enabled {
        entries.push(&entry);
    } else {
        entries.retain(|entry| !is_our_entry(entry));
    }
    Ok(Some(format!("@as [{}]", entries.join(", "))))
}

fn parse_entries(value: &str) -> Result<Vec<&str>> {
    let array = value.strip_prefix("@as ").unwrap_or(value);
    let mut remaining = array
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .context("Cannot read GNOME's extension list")?
        .trim();
    let mut entries = Vec::new();
    while !remaining.is_empty() {
        let quote = remaining.chars().next().expect("已排除空条目");
        ensure!(matches!(quote, '\'' | '"'), "Invalid GNOME extension entry");
        let mut escaped = false;
        let end = remaining
            .char_indices()
            .skip(1)
            .find_map(|(index, character)| {
                if std::mem::take(&mut escaped) {
                    return None;
                }
                escaped = character == '\\';
                (character == quote).then_some(index + 1)
            })
            .context("Unterminated GNOME extension entry")?;
        let (entry, tail) = remaining.split_at(end);
        entries.push(entry);
        if tail.trim().is_empty() {
            break;
        }
        remaining = tail
            .trim_start()
            .strip_prefix(',')
            .context("Invalid GNOME extension list")?
            .trim_start();
        ensure!(
            !remaining.is_empty(),
            "Invalid trailing GNOME extension entry"
        );
    }
    Ok(entries)
}

#[derive(Deserialize)]
pub(crate) struct ShellWindow {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    #[serde(default)]
    pub pid: u32,
    #[serde(default)]
    pub title: String,
}

pub(crate) fn windows() -> Result<Vec<ShellWindow>> {
    let Some(token) = read_token(&directory()?)? else {
        return Ok(Vec::new());
    };
    // 窗口列表在冻结图交付后单独读取，Shell 应答慢也不阻塞框选。
    block_on(async move {
        let connection = connect(Duration::from_millis(300)).await?;
        window_reply(&connection, &token).await
    })
}

/// 查询当前进程指定标题窗口的 GNOME Shell 逻辑坐标 `(x, y)`。
pub fn window_origin(pid: u32, title: &str) -> Result<Option<(i32, i32)>> {
    Ok(window_rect(pid, title)?.map(|(x, y, _, _)| (x, y)))
}

/// 查询当前进程指定标题窗口的 GNOME Shell 逻辑矩形 `(x, y, width, height)`。
pub fn window_rect(pid: u32, title: &str) -> Result<Option<(i32, i32, i32, i32)>> {
    if title.is_empty() {
        return Ok(None);
    }
    Ok(windows()?
        .into_iter()
        .find(|window| window.pid == pid && window.title == title)
        .map(|window| (window.x, window.y, window.width, window.height)))
}

/// 在 GNOME Wayland 下请求扩展激活 Clippy 自己的窗口，绕过客户端聚焦限制。
///
/// 扩展未安装、尚未注销升级到 v7（`UnknownMethod`）或当前找不到窗口时安全返回 `Ok(false)`。
pub fn activate_window(pid: u32, title: &str, above: bool) -> Result<bool> {
    call_window_bool(title, "ActivateWindow", |token| {
        (token, pid, title.to_owned(), above)
    })
}

/// 在 GNOME Wayland 下预先登记即将显示窗口的摆放坐标与置顶状态（D-Bus v9）。
///
/// 扩展会在窗口创建或首次映射时即刻搬到目标位置并跳过 GNOME Shell 缩放弹出动画；
/// 若扩展尚未升级到 v9（`UnknownMethod`）则安全返回 `Ok(false)`，由调用方回退 `PlaceWindow`。
pub fn prepare_window_placement(
    pid: u32,
    marker: &str,
    position: Option<(i32, i32)>,
    above: bool,
) -> Result<bool> {
    let (x, y, reposition) = match position {
        Some((x, y)) => (x, y, true),
        None => (0, 0, false),
    };
    call_window_bool(marker, "PrepareWindowPlacement", |token| {
        (token, pid, marker.to_owned(), x, y, reposition, above)
    })
}

/// 在 GNOME Wayland 下请求扩展调整 Clippy 自己的窗口位置与置顶状态。
///
/// `position` 为 `None` 时仅更新置顶层级，不移动窗口；找不到窗口或扩展未就绪时返回 `Ok(false)`。
pub fn place_window(
    pid: u32,
    marker: &str,
    position: Option<(i32, i32)>,
    above: bool,
) -> Result<bool> {
    let (x, y, reposition) = match position {
        Some((x, y)) => (x, y, true),
        None => (0, 0, false),
    };
    call_window_bool(marker, "PlaceWindow", |token| {
        (token, pid, marker.to_owned(), x, y, reposition, above)
    })
}

/// 查询当前 GNOME Shell 中正在运行的扩展协议版本。
pub fn running_version() -> Option<u32> {
    if !crate::session::is_gnome() || !crate::session::is_wayland() {
        return None;
    }
    block_on(async {
        let bus = connect(Duration::from_millis(150)).await?;
        helper_version(&bus, "GetVersion").await
    })
    .ok()
    .flatten()
}

/// 在 GNOME Wayland 下由 Shell 扩展绘制选区外侧纯视觉细框（D-Bus v8）。
pub fn show_capture_border(
    selection: crate::recording_control::PhysicalRect,
    color: &str,
) -> Result<bool> {
    let Ok(width) = i32::try_from(selection.width) else {
        return Ok(false);
    };
    let Ok(height) = i32::try_from(selection.height) else {
        return Ok(false);
    };
    let color = color.to_owned();
    call_bool("ShowCaptureBorder", move |token| {
        (token, selection.x, selection.y, width, height, color)
    })
}

/// 隐藏 GNOME Wayland 选区外侧细框（D-Bus v8）。
pub fn hide_capture_border() -> Result<bool> {
    call_bool("HideCaptureBorder", |token| (token,))
}

fn call_window_bool<A>(
    title: &str,
    method: &'static str,
    build_args: impl FnOnce(String) -> A,
) -> Result<bool>
where
    A: serde::Serialize + zbus::zvariant::DynamicType + Send + 'static,
{
    if title.is_empty() {
        return Ok(false);
    }
    call_bool(method, build_args)
}

fn call_bool<A>(method: &'static str, build_args: impl FnOnce(String) -> A) -> Result<bool>
where
    A: serde::Serialize + zbus::zvariant::DynamicType + Send + 'static,
{
    if !crate::session::is_gnome() || !crate::session::is_wayland() {
        return Ok(false);
    }
    let Some(token) = read_token(&directory()?)? else {
        return Ok(false);
    };
    let args = build_args(token);
    block_on(async move {
        let connection = connect(Duration::from_millis(250)).await?;
        match connection
            .call_method(
                Some(SHELL_BUS),
                HELPER_PATH,
                Some(HELPER_INTERFACE),
                method,
                &args,
            )
            .await
        {
            Ok(reply) => Ok(reply.body().deserialize()?),
            Err(zbus::Error::MethodError(name, _, _))
                if matches!(
                    name.as_str(),
                    "org.freedesktop.DBus.Error.UnknownMethod"
                        | "org.freedesktop.DBus.Error.UnknownObject"
                        | "org.freedesktop.DBus.Error.ServiceUnknown"
                        | "org.freedesktop.DBus.Error.NameHasNoOwner"
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(error.into()),
        }
    })
}

async fn connect(timeout: Duration) -> Result<Connection> {
    Ok(Builder::session()?.method_timeout(timeout).build().await?)
}

async fn helper_version(bus: &Connection, method: &str) -> Result<Option<u32>> {
    match bus
        .call_method(
            Some(SHELL_BUS),
            HELPER_PATH,
            Some(HELPER_INTERFACE),
            method,
            &(),
        )
        .await
    {
        Ok(reply) => Ok(Some(reply.body().deserialize()?)),
        Err(zbus::Error::MethodError(name, _, _))
            if matches!(
                name.as_str(),
                "org.freedesktop.DBus.Error.UnknownMethod"
                    | "org.freedesktop.DBus.Error.UnknownObject"
                    | "org.freedesktop.DBus.Error.ServiceUnknown"
                    | "org.freedesktop.DBus.Error.NameHasNoOwner"
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn capture_token_matches(token: &str) -> bool {
    directory()
        .and_then(|directory| read_token(&directory))
        .is_ok_and(|stored| stored.as_deref() == Some(token))
}

pub(crate) struct CaptureShortcuts<'a> {
    bus: &'a Connection,
    service: &'a str,
    token: String,
}

impl<'a> CaptureShortcuts<'a> {
    pub(crate) async fn detect(bus: &'a Connection, service: &'a str) -> Result<Option<Self>> {
        let Some(token) = read_token(&directory()?)? else {
            return Ok(None);
        };
        Ok(
            (helper_version(bus, "GetCaptureApiVersion").await? == Some(CAPTURE_API_VERSION))
                .then_some(Self {
                    bus,
                    service,
                    token,
                }),
        )
    }

    pub(crate) async fn claim(&self) -> Result<()> {
        let registered: bool = self
            .bus
            .call_method(
                Some(SHELL_BUS),
                HELPER_PATH,
                Some(HELPER_INTERFACE),
                "ClaimCaptureShortcut",
                &(&self.token, self.service),
            )
            .await?
            .body()
            .deserialize()?;
        ensure!(
            registered,
            "GNOME Shell could not register the screenshot shortcut"
        );
        Ok(())
    }

    pub(crate) async fn release(&self) -> Result<()> {
        self.bus
            .call_method(
                Some(SHELL_BUS),
                HELPER_PATH,
                Some(HELPER_INTERFACE),
                "ReleaseCaptureShortcut",
                &(&self.token, self.service),
            )
            .await?;
        Ok(())
    }
}

pub(crate) async fn finish_capture(
    bus: &Connection,
    service: &str,
    token: &str,
    serial: u32,
) -> Result<()> {
    // 冻结完成后通知 Shell 释放原来的弹窗，普通桌面截图不经过这条消息。
    let message = zbus::Message::method_call(HELPER_PATH, "FinishCapture")?
        .destination(SHELL_BUS)?
        .interface(HELPER_INTERFACE)?
        .with_flags(zbus::message::Flags::NoReplyExpected)?
        .build(&(token, service, serial))?;
    bus.send(&message).await?;
    Ok(())
}

async fn window_reply(connection: &Connection, token: &str) -> Result<Vec<ShellWindow>> {
    let reply = connection
        .call_method(
            Some(SHELL_BUS),
            HELPER_PATH,
            Some(HELPER_INTERFACE),
            "GetWindows",
            &(token,),
        )
        .await?;
    let json: String = reply.body().deserialize()?;
    Ok(serde_json::from_str(&json)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::{fs::symlink, fs::PermissionsExt};

    #[test]
    fn embedded_helper_has_the_expected_protocol_and_private_token() {
        assert!(embedded().shell_versions.contains(&"50".to_owned()));
        assert!(SCRIPT.contains(&format!("const PROTOCOL_VERSION = {VERSION};")));
        assert!(SCRIPT.contains("<method name=\"PlaceWindow\">"));
        assert!(SCRIPT.contains("<method name=\"PrepareWindowPlacement\">"));
        assert!(SCRIPT.contains("<method name=\"ActivateWindow\">"));
        assert!(SCRIPT.contains("<method name=\"ShowCaptureBorder\">"));
        assert!(SCRIPT.contains("<method name=\"HideCaptureBorder\">"));
        assert!(SCRIPT.contains(HELPER_PATH));
        assert!(SCRIPT.contains(&format!("const TOKEN_FILE_NAME = '{TOKEN_FILE}';")));

        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(UUID);
        install_files(&path, Bundle::Missing).unwrap();
        assert!(matches!(
            bundle_at(&path).unwrap(),
            Bundle::Local {
                version: VERSION,
                complete: true
            }
        ));
        let token = path.join(TOKEN_FILE);
        assert_eq!(
            fs::metadata(&token).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(read_token(&path).unwrap().unwrap().len(), 64);
    }

    #[test]
    fn upgrade_keeps_a_valid_token_and_removal_keeps_other_files() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(UUID);
        install_files(&path, Bundle::Missing).unwrap();
        let old_token = fs::read(path.join(TOKEN_FILE)).unwrap();
        let mut manifest = serde_json::from_str::<serde_json::Value>(METADATA).unwrap();
        manifest["version"] = (VERSION - 1).into();
        fs::write(
            path.join(METADATA_FILE),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        fs::write(path.join(LEGACY_CAPTURE_SHORTCUT_FILE), b"<Control>1").unwrap();
        fs::write(path.join("local-notes.txt"), b"personal notes").unwrap();

        install_files(&path, bundle_at(&path).unwrap()).unwrap();
        assert!(fs::read(path.join(TOKEN_FILE)).unwrap() == old_token);
        assert!(!path.join(LEGACY_CAPTURE_SHORTCUT_FILE).exists());
        remove_files(&path).unwrap();
        assert!(!path.join(TOKEN_FILE).exists());
        assert_eq!(
            fs::read(path.join("local-notes.txt")).unwrap(),
            b"personal notes"
        );
    }

    #[test]
    fn later_versions_and_linked_files_cannot_be_overwritten() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(UUID);
        fs::create_dir(&path).unwrap();
        let mut manifest = serde_json::from_str::<serde_json::Value>(METADATA).unwrap();
        manifest["version"] = (VERSION + 1).into();
        fs::write(
            path.join(METADATA_FILE),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        assert!(install_files(&path, bundle_at(&path).unwrap()).is_err());
        assert_eq!(bundle_at(&path).unwrap().version(), Some(VERSION + 1));

        let other = temp.path().join("other.js");
        fs::write(&other, b"owned by someone else").unwrap();
        fs::write(path.join(METADATA_FILE), METADATA).unwrap();
        symlink(&other, path.join(SCRIPT_FILE)).unwrap();
        assert!(install_files(&path, bundle_at(&path).unwrap()).is_err());
        assert_eq!(fs::read(&other).unwrap(), b"owned by someone else");
    }

    #[test]
    fn extension_lists_preserve_other_entries_with_commas_and_escapes() {
        let raw = r#"['other@local', "another'@local", 'comma,inside@local', 'slash\\name@local']"#;
        let enabled = change_entries(raw, true).unwrap().unwrap();
        assert!(parse_entries(&enabled)
            .unwrap()
            .into_iter()
            .any(is_our_entry));
        assert!(change_entries(&enabled, true).unwrap().is_none());
        let disabled = change_entries(&enabled, false).unwrap().unwrap();
        assert_eq!(
            parse_entries(&disabled).unwrap(),
            parse_entries(raw).unwrap()
        );
        assert!(change_entries("@as []", false).unwrap().is_none());
        assert!(change_entries("['other@local', invalid]", true).is_err());
    }
}
