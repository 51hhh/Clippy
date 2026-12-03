use std::io;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "linux")]
use linux as backend;
#[cfg(all(target_os = "linux", test))]
pub(crate) use linux::tests::spawn_isolated_bus;
#[cfg(target_os = "windows")]
use windows as backend;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Recreate,
}

pub struct Watcher {
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    _backend: backend::Watcher,
}

impl Watcher {
    /// 由宿主在 UI 事件循环重新注册托盘。macOS 由菜单栏框架管理。
    pub fn start(_on_event: impl Fn(Event) + Send + 'static) -> io::Result<Option<Self>> {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        return Ok(Some(Self {
            _backend: backend::Watcher::start(move || _on_event(Event::Recreate))?,
        }));
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        Ok(None)
    }
}
