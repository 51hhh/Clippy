use crate::windows_events::{wide, EventWindow};
use std::io;
use std::ptr::null_mut;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, RegisterWindowMessageW, MSGFLT_ALLOW,
};

pub struct Watcher {
    _window: EventWindow,
}

impl Watcher {
    pub fn start(on_taskbar_created: impl Fn() + Send + 'static) -> io::Result<Self> {
        let message = taskbar_created_message()?;
        let window = EventWindow::start(
            "Clippy.Slint.TrayEvents",
            "Clippy tray events",
            message,
            on_taskbar_created,
        )?;
        // Explorer 在标准权限运行时也能通知以管理员身份启动的 Clippy。
        unsafe { ChangeWindowMessageFilterEx(window.handle(), message, MSGFLT_ALLOW, null_mut()) };
        Ok(Self { _window: window })
    }
}

fn taskbar_created_message() -> io::Result<u32> {
    let message = unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) };
    if message == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetParent, IsWindow, PostMessageW};

    #[test]
    fn hidden_top_level_window_keeps_listening_across_taskbar_broadcasts() {
        let (sent, received) = mpsc::channel();
        let watcher = crate::tray_watcher::Watcher::start(move |event| {
            let _ = sent.send(event);
        })
        .unwrap()
        .unwrap();
        let handle = watcher._backend._window.handle();
        assert!(unsafe { GetParent(handle) }.is_null());
        let message = taskbar_created_message().unwrap();
        for _ in 0..2 {
            assert_ne!(unsafe { PostMessageW(handle, message, 0, 0) }, 0);
            assert_eq!(
                received.recv_timeout(Duration::from_secs(2)).unwrap(),
                crate::tray_watcher::Event::Recreate
            );
        }
        drop(watcher);
        assert_eq!(unsafe { IsWindow(handle) }, 0);
    }
}
