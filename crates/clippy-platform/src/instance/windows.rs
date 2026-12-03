use super::signal_activation;
use crate::windows_events::{wide, EventWindow};
use std::io;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, SetLastError, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, HANDLE,
};
use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::Threading::{CreateMutexW, OpenMutexW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, SendMessageTimeoutW, SMTO_ABORTIFHUNG, WM_COPYDATA,
};

// 保留 Tauri single-instance 2.4.1 的原有协议，覆盖已经安装的 v0.1.x。
const TAURI_ACTIVATE: usize = 1542;

pub(super) struct Lease {
    _mutex: MutexHandle,
    _window: EventWindow,
}

impl Lease {
    pub(super) fn acquire(id: &str, activation: PathBuf) -> io::Result<Option<Self>> {
        let mutex = wide(&format!("{id}-sim"));
        let class = format!("{id}-sic");
        let title = format!("{id}-siw");

        let existing = unsafe { OpenMutexW(SYNCHRONIZE, 0, mutex.as_ptr()) };
        if !existing.is_null() {
            unsafe { CloseHandle(existing) };
            activate_existing(&class, &title);
            return Ok(None);
        }
        if unsafe { GetLastError() } != ERROR_FILE_NOT_FOUND {
            return Err(io::Error::last_os_error());
        }

        // 旧版看见 mutex 已存在时还要找到此窗口才会退出，因此先让窗口可查找。
        let window = EventWindow::start(&class, &title, WM_COPYDATA, move || {
            // 只转发打开面板，不读取跨进程传来的参数或工作目录。
            let _ = signal_activation(&activation);
        })?;
        let (mutex, already_exists) = create_mutex(&mutex)?;
        if already_exists {
            drop(mutex);
            drop(window);
            activate_existing(&class, &title);
            return Ok(None);
        }
        Ok(Some(Self {
            _mutex: mutex,
            _window: window,
        }))
    }
}

struct MutexHandle(usize);

impl Drop for MutexHandle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0 as HANDLE) };
    }
}

fn create_mutex(name: &[u16]) -> io::Result<(MutexHandle, bool)> {
    unsafe {
        SetLastError(0);
        let handle = CreateMutexW(null(), 0, name.as_ptr());
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok((
            MutexHandle(handle as usize),
            GetLastError() == ERROR_ALREADY_EXISTS,
        ))
    }
}

fn activate_existing(class: &str, title: &str) {
    let mut payload = *b"|Clippy\0";
    let data = COPYDATASTRUCT {
        dwData: TAURI_ACTIVATE,
        cbData: payload.len() as u32,
        lpData: payload.as_mut_ptr().cast(),
    };
    unsafe {
        let window = FindWindowW(wide(class).as_ptr(), wide(title).as_ptr());
        if !window.is_null() {
            SendMessageTimeoutW(
                window,
                WM_COPYDATA,
                0,
                &data as *const _ as isize,
                SMTO_ABORTIFHUNG,
                500,
                null_mut(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_tauri_mutex_and_activation_work_in_both_startup_orders() {
        let folder = tempfile::tempdir().unwrap();
        let marker = folder.path().join("activation");
        let id = format!("com.clippy.test.{}", std::process::id());
        let name = wide(&format!("{id}-sim"));

        let (legacy, exists) = create_mutex(&name).unwrap();
        assert!(!exists);
        assert!(Lease::acquire(&id, marker.clone()).unwrap().is_none());
        assert!(!marker.exists());
        drop(legacy);

        let slint = Lease::acquire(&id, marker.clone()).unwrap().unwrap();
        let (legacy, exists) = create_mutex(&name).unwrap();
        assert!(exists);
        activate_existing(&format!("{id}-sic"), &format!("{id}-siw"));
        assert!(marker.exists());
        drop(legacy);
        drop(slint);
        assert!(!create_mutex(&name).unwrap().1);
    }
}
