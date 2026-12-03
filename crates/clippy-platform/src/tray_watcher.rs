use futures_util::StreamExt;
use std::{thread, time::Duration};
use tokio::sync::oneshot;
use zbus::{names::BusName, proxy::CacheProperties, Connection};

const WATCHER_BUS: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const SNI_PREFIX: &str = "org.kde.StatusNotifierItem-";
const SNI_QUERY_TIMEOUT: Duration = Duration::from_millis(250);

#[derive(Clone, Copy)]
struct Timings {
    initial_settle_delay: Duration,
    watcher_ready_delay: Duration,
    confirm_retry_delays: [Duration; 3],
}

const DEFAULT_TIMINGS: Timings = Timings {
    initial_settle_delay: Duration::from_millis(1500),
    watcher_ready_delay: Duration::from_millis(250),
    confirm_retry_delays: [
        Duration::from_millis(1500),
        Duration::from_millis(3000),
        Duration::from_millis(5000),
    ],
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum WaitOutcome {
    Stop,
    WatcherOnline,
    Timeout,
}

/// 监视 session D-Bus 上的 `org.kde.StatusNotifierWatcher`：
/// 启动初期若因锁屏或桌面插件加载顺序导致初始托盘注册失败，
/// 则在 Watcher 上线后通知主线程重新创建 `ClippyTray`；确认注册成功后自动退出，
/// 稳态下不保留常驻后台线程。
pub struct Watcher {
    stop: Option<oneshot::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Watcher {
    pub fn start(on_watcher_ready: impl Fn() + Send + 'static) -> std::io::Result<Self> {
        Self::start_with(None, std::process::id(), DEFAULT_TIMINGS, on_watcher_ready)
    }

    fn start_with(
        bus_address: Option<String>,
        pid: u32,
        timings: Timings,
        on_watcher_ready: impl Fn() + Send + 'static,
    ) -> std::io::Result<Self> {
        let (stop_tx, stop_rx) = oneshot::channel();
        let thread = thread::Builder::new()
            .name("clippy-tray-watch".into())
            .spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                let _ = runtime.block_on(watch_loop(
                    bus_address,
                    pid,
                    timings,
                    stop_rx,
                    on_watcher_ready,
                ));
            })?;
        Ok(Self {
            stop: Some(stop_tx),
            thread: Some(thread),
        })
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn is_own_sni_bus_name(name: &str, pid: u32) -> bool {
    let prefix = format!("{SNI_PREFIX}{pid}-");
    name.strip_prefix(&prefix)
        .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
}

fn sni_item_service(entry: &str) -> &str {
    entry.split('/').next().unwrap_or(entry)
}

async fn has_own_sni_service(conn: &Connection, dbus: &zbus::fdo::DBusProxy<'_>, pid: u32) -> bool {
    if let Ok(names) = dbus.list_names().await {
        if names
            .iter()
            .any(|name| is_own_sni_bus_name(name.as_str(), pid))
        {
            return true;
        }
    }
    has_own_sni_via_watcher(conn, dbus, pid)
        .await
        .unwrap_or(false)
}

async fn has_own_sni_via_watcher(
    conn: &Connection,
    dbus: &zbus::fdo::DBusProxy<'_>,
    pid: u32,
) -> zbus::Result<bool> {
    let watcher = tokio::time::timeout(
        SNI_QUERY_TIMEOUT,
        zbus::proxy::Builder::<zbus::Proxy<'_>>::new(conn)
            .destination(WATCHER_BUS)?
            .path(WATCHER_PATH)?
            .interface(WATCHER_BUS)?
            .cache_properties(CacheProperties::No)
            .build(),
    )
    .await
    .map_err(|_| zbus::Error::Failure("StatusNotifierWatcher proxy timed out".into()))??;
    let items: Vec<String> = tokio::time::timeout(
        SNI_QUERY_TIMEOUT,
        watcher.get_property("RegisteredStatusNotifierItems"),
    )
    .await
    .map_err(|_| zbus::Error::Failure("StatusNotifierWatcher query timed out".into()))??;
    for entry in items {
        let service = sni_item_service(&entry);
        if service.is_empty() {
            continue;
        }
        let Ok(bus_name) = BusName::try_from(service) else {
            continue;
        };
        if dbus
            .get_connection_unix_process_id(bus_name)
            .await
            .is_ok_and(|owner_pid| owner_pid == pid)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn watcher_has_owner(dbus: &zbus::fdo::DBusProxy<'_>) -> bool {
    let Ok(name) = BusName::try_from(WATCHER_BUS) else {
        return false;
    };
    dbus.name_has_owner(name).await.unwrap_or(false)
}

async fn sleep_or_stop(duration: Duration, stop: &mut oneshot::Receiver<()>) -> bool {
    tokio::select! {
        _ = &mut *stop => false,
        _ = tokio::time::sleep(duration) => true,
    }
}

async fn wait_for_watcher_online(
    duration: Duration,
    stop: &mut oneshot::Receiver<()>,
    name_changed: &mut zbus::fdo::NameOwnerChangedStream,
) -> WaitOutcome {
    let sleep = tokio::time::sleep(duration);
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            _ = &mut *stop => return WaitOutcome::Stop,
            _ = &mut sleep => return WaitOutcome::Timeout,
            signal = name_changed.next() => match signal {
                Some(event) => {
                    if event
                        .args()
                        .ok()
                        .is_some_and(|args| args.new_owner.is_some())
                    {
                        return WaitOutcome::WatcherOnline;
                    }
                }
                None => return WaitOutcome::Stop,
            }
        }
    }
}

async fn wait_until_watcher_online(
    stop: &mut oneshot::Receiver<()>,
    name_changed: &mut zbus::fdo::NameOwnerChangedStream,
) -> bool {
    loop {
        tokio::select! {
            _ = &mut *stop => return false,
            signal = name_changed.next() => match signal {
                Some(event) => {
                    if event
                        .args()
                        .ok()
                        .is_some_and(|args| args.new_owner.is_some())
                    {
                        return true;
                    }
                }
                None => return false,
            }
        }
    }
}

async fn watch_loop(
    bus_address: Option<String>,
    pid: u32,
    timings: Timings,
    mut stop: oneshot::Receiver<()>,
    on_watcher_ready: impl Fn(),
) -> zbus::Result<()> {
    let builder = match bus_address.as_deref() {
        Some(address) => zbus::connection::Builder::address(address)?,
        None => zbus::connection::Builder::session()?,
    };
    let conn = tokio::select! {
        _ = &mut stop => return Ok(()),
        conn = builder.build() => conn?,
    };
    let dbus = zbus::fdo::DBusProxy::new(&conn).await?;
    // 先订阅 NameOwnerChanged，再检查当前 SNI 与 Watcher 状态，避免启动窗口漏信号。
    let mut name_changed = dbus
        .receive_name_owner_changed_with_args(&[(0, WATCHER_BUS)])
        .await?;

    let mut need_settle_delay =
        match wait_for_watcher_online(timings.initial_settle_delay, &mut stop, &mut name_changed)
            .await
        {
            WaitOutcome::Stop => return Ok(()),
            WaitOutcome::WatcherOnline => true,
            WaitOutcome::Timeout => {
                if has_own_sni_service(&conn, &dbus, pid).await {
                    return Ok(());
                }
                if watcher_has_owner(&dbus).await {
                    false
                } else {
                    if !wait_until_watcher_online(&mut stop, &mut name_changed).await {
                        return Ok(());
                    }
                    true
                }
            }
        };

    loop {
        if need_settle_delay && !sleep_or_stop(timings.watcher_ready_delay, &mut stop).await {
            return Ok(());
        }
        if has_own_sni_service(&conn, &dbus, pid).await {
            return Ok(());
        }
        on_watcher_ready();

        let mut watcher_reappeared = false;
        for (index, delay) in timings.confirm_retry_delays.iter().copied().enumerate() {
            match wait_for_watcher_online(delay, &mut stop, &mut name_changed).await {
                WaitOutcome::Stop => return Ok(()),
                WaitOutcome::WatcherOnline => {
                    watcher_reappeared = true;
                    break;
                }
                WaitOutcome::Timeout => {
                    if has_own_sni_service(&conn, &dbus, pid).await {
                        return Ok(());
                    }
                    if index + 1 < timings.confirm_retry_delays.len()
                        && watcher_has_owner(&dbus).await
                    {
                        on_watcher_ready();
                    }
                }
            }
        }

        if watcher_reappeared {
            need_settle_delay = true;
            continue;
        }
        if !wait_until_watcher_online(&mut stop, &mut name_changed).await {
            return Ok(());
        }
        need_settle_delay = true;
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read};
    use std::process::{Child, Command, Stdio};
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc,
    };

    const FAST_TIMINGS: Timings = Timings {
        initial_settle_delay: Duration::from_millis(80),
        watcher_ready_delay: Duration::from_millis(30),
        confirm_retry_delays: [
            Duration::from_millis(80),
            Duration::from_millis(120),
            Duration::from_millis(160),
        ],
    };

    pub(crate) struct DaemonGuard(Child);
    impl Drop for DaemonGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    pub(crate) fn spawn_isolated_bus(tag: &str) -> (tempfile::TempDir, DaemonGuard, String) {
        let dir = tempfile::tempdir().unwrap();
        let conf_path = dir.path().join("dbus.conf");
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::fs::write(
            &conf_path,
            format!(
                "<!DOCTYPE busconfig PUBLIC \"-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN\"\n\
                 \"http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd\">\n\
                 <busconfig>\n\
                   <type>session</type>\n\
                   <listen>unix:abstract=clippy-tray-{tag}-{}-{unique}</listen>\n\
                   <policy context=\"default\">\n\
                     <allow send_destination=\"*\" eavesdrop=\"true\"/>\n\
                     <allow eavesdrop=\"true\"/>\n\
                     <allow own=\"*\"/>\n\
                     <allow user=\"*\"/>\n\
                   </policy>\n\
                 </busconfig>\n",
                std::process::id(),
            ),
        )
        .unwrap();

        let mut child = Command::new("dbus-daemon")
            .args(["--nofork", "--print-address=1"])
            .arg(format!("--config-file={}", conf_path.display()))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn isolated dbus-daemon");
        let stdout = child.stdout.take().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let guard = DaemonGuard(child);

        let mut address = String::new();
        BufReader::new(stdout).read_line(&mut address).unwrap();
        let address = address.trim().to_owned();
        if !address.starts_with("unix:") {
            let mut err = String::new();
            let _ = stderr.read_to_string(&mut err);
            panic!("unexpected bus address: {address:?} (stderr: {err})");
        }
        (dir, guard, address)
    }

    #[test]
    fn matches_own_sni_bus_names_and_extracts_item_services() {
        assert!(is_own_sni_bus_name("org.kde.StatusNotifierItem-42-1", 42));
        assert!(is_own_sni_bus_name("org.kde.StatusNotifierItem-42-19", 42));
        assert!(!is_own_sni_bus_name("org.kde.StatusNotifierItem-42-", 42));
        assert!(!is_own_sni_bus_name("org.kde.StatusNotifierItem-43-1", 42));
        assert!(!is_own_sni_bus_name(
            "org.kde.StatusNotifierItem-42-abc",
            42
        ));
        assert_eq!(
            sni_item_service(":1.42/org/ayatana/NotificationItem/clippy/Menu"),
            ":1.42"
        );
        assert_eq!(
            sni_item_service("org.kde.StatusNotifierItem-42-1/StatusNotifierItem"),
            "org.kde.StatusNotifierItem-42-1"
        );
        assert_eq!(
            sni_item_service("org.kde.StatusNotifierItem-42-1"),
            "org.kde.StatusNotifierItem-42-1"
        );
    }

    #[test]
    fn isolated_dbus_watcher_reconnects_when_status_notifier_appears_late() {
        let (_dir, _daemon, address) = spawn_isolated_bus("late-watcher");
        let pid = std::process::id();
        let triggers = Arc::new(AtomicUsize::new(0));
        let trigger_count = Arc::clone(&triggers);
        let (tx, rx) = mpsc::channel();

        let mut watcher =
            Watcher::start_with(Some(address.clone()), pid, FAST_TIMINGS, move || {
                trigger_count.fetch_add(1, Ordering::SeqCst);
                let _ = tx.send(());
            })
            .unwrap();

        // 在 Watcher 尚未上线期间，不应提前触发重连。
        thread::sleep(Duration::from_millis(160));
        assert_eq!(triggers.load(Ordering::SeqCst), 0);

        let (peer_tx, mut peer_rx) = tokio::sync::mpsc::channel::<String>(2);
        let (peer_stop_tx, peer_stop_rx) = oneshot::channel::<()>();
        let peer_address = address.clone();
        let peer_thread = thread::spawn(move || {
            let helper_runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            helper_runtime.block_on(async move {
                let mut conns = Vec::new();
                let mut stop = peer_stop_rx;
                loop {
                    tokio::select! {
                        _ = &mut stop => break,
                        name = peer_rx.recv() => match name {
                            Some(name) => {
                                let conn = zbus::connection::Builder::address(peer_address.as_str())
                                    .unwrap()
                                    .name(name.as_str())
                                    .unwrap()
                                    .build()
                                    .await
                                    .unwrap();
                                conns.push(conn);
                            }
                            None => break,
                        }
                    }
                }
            });
        });

        peer_tx.blocking_send(WATCHER_BUS.to_owned()).unwrap();

        rx.recv_timeout(Duration::from_secs(2))
            .expect("StatusNotifierWatcher 上线后应触发一次托盘重建");
        assert_eq!(triggers.load(Ordering::SeqCst), 1);

        let sni_name = format!("{SNI_PREFIX}{pid}-1");
        peer_tx.blocking_send(sni_name).unwrap();

        let thread = watcher.thread.take().unwrap();
        thread.join().unwrap();
        assert_eq!(
            triggers.load(Ordering::SeqCst),
            1,
            "确认自有 SNI 已在线后应停止重试并自动退出"
        );
        let _ = peer_stop_tx.send(());
        peer_thread.join().unwrap();
    }

    #[test]
    fn dropping_watcher_without_status_notifier_exits_promptly() {
        let (_dir, _daemon, address) = spawn_isolated_bus("drop-prompt");
        let triggers = Arc::new(AtomicUsize::new(0));
        let trigger_count = Arc::clone(&triggers);
        let watcher =
            Watcher::start_with(Some(address), std::process::id(), FAST_TIMINGS, move || {
                trigger_count.fetch_add(1, Ordering::SeqCst);
            })
            .unwrap();

        thread::sleep(Duration::from_millis(140));
        let started = std::time::Instant::now();
        drop(watcher);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "Drop Watcher 应立即唤醒并 join 线程"
        );
        assert_eq!(triggers.load(Ordering::SeqCst), 0);
    }
}
