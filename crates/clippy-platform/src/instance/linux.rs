use super::signal_activation;
use crate::session::{self, DesktopSession};
use std::env;
use std::{io, path::PathBuf, sync::mpsc, thread, time::Duration};
use tokio::sync::oneshot;
use zbus::{
    address::transport::{Transport, Unix, UnixSocket},
    connection::Builder,
    Address, Connection,
};

const INTERFACE: &str = "org.SingleInstance.DBus";

pub(super) struct Lease {
    uses_standard_bus: bool,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Lease {
    pub(super) fn acquire(id: &str, activation: PathBuf) -> io::Result<Option<Self>> {
        let address = Address::session().map_err(io::Error::other)?;
        let standard_bus = (session::current() == DesktopSession::X11
            && env::var("DBUS_SESSION_BUS_ADDRESS").is_ok())
        .then(|| {
            let runtime = env::var_os("XDG_RUNTIME_DIR")
                .filter(|dir| !dir.is_empty())
                .map_or_else(
                    || PathBuf::from(format!("/run/user/{}", rustix::process::geteuid().as_raw())),
                    PathBuf::from,
                );
            Address::new(Transport::Unix(Unix::new(UnixSocket::File(
                runtime.join("bus"),
            ))))
        })
        .filter(|standard| *standard != address);
        Self::acquire_with_standard_bus(id, activation, address, standard_bus)
    }

    fn acquire_with_standard_bus(
        id: &str,
        activation: PathBuf,
        address: Address,
        standard_bus: Option<Address>,
    ) -> io::Result<Option<Self>> {
        match (
            Self::acquire_on(id, activation.clone(), address),
            standard_bus,
        ) {
            (Err(error), Some(standard_bus)) if bus_unavailable(&error) => {
                // 已运行的旧版可能从用户运行目录取得端点，即使本进程的显式地址已失效。
                let mut lease = Self::acquire_on(id, activation, standard_bus)?;
                if let Some(lease) = &mut lease {
                    lease.uses_standard_bus = true;
                }
                Ok(lease)
            }
            (outcome, _) => outcome,
        }
    }

    pub(super) fn uses_standard_bus(&self) -> bool {
        self.uses_standard_bus
    }

    fn acquire_on(id: &str, activation: PathBuf, address: Address) -> io::Result<Option<Self>> {
        let name = format!("{id}.SingleInstance");
        let (ready, startup) = mpsc::sync_channel(1);
        let (stop, stopped) = oneshot::channel();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let thread = thread::Builder::new()
            .name("clippy-legacy-activation".into())
            .spawn(move || {
                runtime.block_on(async move {
                    match open_legacy_endpoint(&name, activation, address).await {
                        Ok(Some(connection)) => {
                            if ready.send(Ok(true)).is_ok() {
                                let _ = stopped.await;
                            }
                            let _ = connection.release_name(name.as_str()).await;
                            let _ = connection.close().await;
                        }
                        outcome => {
                            let _ = ready.send(outcome.map(|_| false));
                        }
                    }
                });
            })?;
        match startup.recv() {
            Ok(Ok(true)) => Ok(Some(Self {
                uses_standard_bus: false,
                stop: Some(stop),
                thread: Some(thread),
            })),
            outcome => {
                let _ = thread.join();
                match outcome {
                    Ok(result) => result.map(|_| None).map_err(io::Error::other),
                    Err(error) => Err(io::Error::other(error)),
                }
            }
        }
    }
}

pub(super) fn can_use_file_lock(error: &io::Error) -> bool {
    session::current() == DesktopSession::X11 && bus_unavailable(error)
}

fn bus_unavailable(error: &io::Error) -> bool {
    matches!(
        error.get_ref().and_then(|error| error.downcast_ref::<zbus::Error>()),
        Some(zbus::Error::Connection(cause, address))
            if matches!(address.transport(), Transport::Unix(_))
                && matches!(cause.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused)
    )
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

async fn open_legacy_endpoint(
    name: &str,
    activation: PathBuf,
    address: Address,
) -> zbus::Result<Option<Connection>> {
    // 与 v0.1.x 中的 Tauri 插件共享 D-Bus 名称与激活方法。
    let bus = || Builder::address(address.clone());
    let path = format!("/{}", name.replace('.', "/").replace('-', "_"));
    let builder = bus()?.method_timeout(Duration::from_millis(500));
    match builder
        .name(name)?
        .serve_at(path.as_str(), Activation(activation))?
        .replace_existing_names(false)
        .allow_name_replacements(false)
        .build()
        .await
    {
        Ok(connection) => Ok(Some(connection)),
        Err(zbus::Error::NameTaken) => {
            if let Ok(connection) = bus()?
                .method_timeout(Duration::from_millis(500))
                .build()
                .await
            {
                let _ = connection
                    .call_method(
                        Some(name),
                        path.as_str(),
                        Some(INTERFACE),
                        "ExecuteCallback",
                        &(vec!["Clippy"], ""),
                    )
                    .await;
            }
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

struct Activation(PathBuf);

#[zbus::interface(name = "org.SingleInstance.DBus")]
impl Activation {
    fn execute_callback(&self, _argv: Vec<String>, _cwd: String) {
        let _ = signal_activation(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray_watcher::spawn_isolated_bus;

    #[tokio::test(flavor = "current_thread")]
    async fn published_tauri_dbus_name_and_callback_work_in_both_startup_orders() {
        let (folder, _daemon, address) = spawn_isolated_bus("instance");
        let marker = folder.path().join("open-panel");
        let legacy_marker = folder.path().join("old-panel");
        let bus = || Builder::address(address.as_str());
        let name = "com.clippy.compat.SingleInstance";
        let path = "/com/clippy/compat/SingleInstance";
        let missing = Address::new(Transport::Unix(Unix::new(UnixSocket::File(
            folder.path().join("missing-bus"),
        ))));

        let legacy = bus()
            .unwrap()
            .name(name)
            .unwrap()
            .serve_at(path, Activation(legacy_marker.clone()))
            .unwrap()
            .build()
            .await
            .unwrap();
        let address: Address = address.parse().unwrap();
        let start = |address, standard_bus| {
            let marker = marker.clone();
            tokio::task::spawn_blocking(move || {
                Lease::acquire_with_standard_bus("com.clippy.compat", marker, address, standard_bus)
            })
        };
        assert!(start(missing.clone(), Some(address.clone()))
            .await
            .unwrap()
            .unwrap()
            .is_none());
        assert!(legacy_marker.exists());
        assert!(legacy.release_name(name).await.unwrap());
        legacy.close().await.unwrap();

        let slint = start(missing, Some(address))
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(slint.uses_standard_bus());
        let duplicate = bus().unwrap().name(name).unwrap().build().await;
        assert!(matches!(duplicate, Err(zbus::Error::NameTaken)));
        bus()
            .unwrap()
            .build()
            .await
            .unwrap()
            .call_method(
                Some(name),
                path,
                Some(INTERFACE),
                "ExecuteCallback",
                &(vec!["old"], ""),
            )
            .await
            .unwrap();
        assert!(marker.exists());
        drop(slint);
    }

    #[test]
    fn bus_unavailable_matches_unix_socket_errors_and_lock_fallback_signals_activation() {
        let unix = Address::new(Transport::Unix(Unix::new(UnixSocket::File(PathBuf::from(
            "/tmp/clippy-missing-dbus-test",
        )))));
        let not_found = io::Error::other(zbus::Error::Connection(
            io::Error::from(io::ErrorKind::NotFound).into(),
            unix.clone(),
        ));
        let refused = io::Error::other(zbus::Error::Connection(
            io::Error::from(io::ErrorKind::ConnectionRefused).into(),
            unix,
        ));
        let name_taken = io::Error::other(zbus::Error::NameTaken);
        assert!(bus_unavailable(&not_found));
        assert!(bus_unavailable(&refused));
        assert!(!bus_unavailable(&name_taken));

        // 模拟无总线 X11 场景下 legacy 回退为 None 后的文件锁持有、初次唤醒与重复转发。
        let dir = tempfile::tempdir().unwrap();
        let activation = dir.path().join("open-panel");
        let owner = super::super::Instance::acquire_data_lock(
            dir.path(),
            "no-bus",
            activation.clone(),
            None,
        )
        .unwrap();
        signal_activation(&activation).unwrap();
        assert!(owner.take_activation().unwrap());
        assert!(matches!(
            super::super::Instance::acquire_data_lock(dir.path(), "no-bus", activation, None)
                .unwrap(),
            super::super::Instance::Forwarded
        ));
        assert!(owner.take_activation().unwrap());
        assert!(!owner.take_activation().unwrap());
    }
}
