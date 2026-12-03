use super::signal_activation;
use std::{io, path::PathBuf, sync::mpsc, thread, time::Duration};
use tokio::sync::oneshot;
use zbus::{connection::Builder, Connection};

const INTERFACE: &str = "org.SingleInstance.DBus";

pub(super) struct Lease {
    stop: Option<oneshot::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Lease {
    pub(super) fn acquire(id: &str, activation: PathBuf) -> io::Result<Option<Self>> {
        Self::acquire_on(id, activation, None)
    }

    fn acquire_on(
        id: &str,
        activation: PathBuf,
        address: Option<String>,
    ) -> io::Result<Option<Self>> {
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
                    match open_legacy_endpoint(&name, activation, address.as_deref()).await {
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
    address: Option<&str>,
) -> zbus::Result<Option<Connection>> {
    // 与 v0.1.x 中的 Tauri 插件共享 D-Bus 名称与激活方法。
    let bus = || match address {
        Some(address) => Builder::address(address),
        None => Builder::session(),
    };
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
    use crate::tray_watcher::tests::spawn_isolated_bus;

    #[tokio::test(flavor = "current_thread")]
    async fn published_tauri_dbus_name_and_callback_work_in_both_startup_orders() {
        let (folder, _daemon, address) = spawn_isolated_bus("instance");
        let marker = folder.path().join("open-panel");
        let legacy_marker = folder.path().join("old-panel");
        let bus = || Builder::address(address.as_str());
        let name = "com.clippy.compat.SingleInstance";
        let path = "/com/clippy/compat/SingleInstance";

        let legacy = bus()
            .unwrap()
            .name(name)
            .unwrap()
            .serve_at(path, Activation(legacy_marker.clone()))
            .unwrap()
            .build()
            .await
            .unwrap();
        let start = || {
            let (address, marker) = (address.clone(), marker.clone());
            tokio::task::spawn_blocking(move || {
                Lease::acquire_on("com.clippy.compat", marker, Some(address))
            })
        };
        assert!(start().await.unwrap().unwrap().is_none());
        assert!(legacy_marker.exists());
        assert!(legacy.release_name(name).await.unwrap());
        legacy.close().await.unwrap();

        let slint = start().await.unwrap().unwrap().unwrap();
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
}
