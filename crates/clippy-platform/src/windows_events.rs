use std::io;
use std::ptr::{null, null_mut};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, IsWindow, PostMessageW, PostQuitMessage, RegisterClassW, SetWindowLongPtrW,
    TranslateMessage, UnregisterClassW, CREATESTRUCTW, GWLP_USERDATA, MSG, WM_CLOSE, WM_DESTROY,
    WM_NCCREATE, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

pub(crate) fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 后台 Win32 顶层窗口。通知接收独立于 Slint 窗口和托盘资源的生存期。
pub(crate) struct EventWindow {
    hwnd: usize,
    thread: Option<JoinHandle<()>>,
}

impl EventWindow {
    pub(crate) fn start(
        class: &str,
        title: &str,
        message: u32,
        on_message: impl Fn() + Send + 'static,
    ) -> io::Result<Self> {
        let class = wide(class);
        let title = wide(title);
        let (startup, ready) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("clippy-win32-events".into())
            .spawn(move || {
                let callback = Callback {
                    message,
                    on_message: Box::new(on_message),
                };
                // 创建、泵送与销毁都在此线程。callback 的地址直到 DestroyWindow 返回都有效。
                unsafe { run_window(&class, &title, &callback, startup) };
            })?;
        match ready.recv() {
            Ok(Ok(hwnd)) => Ok(Self {
                hwnd,
                thread: Some(thread),
            }),
            result => {
                let _ = thread.join();
                Err(result.ok().and_then(Result::err).unwrap_or_else(|| {
                    io::Error::other("Win32 event thread exited during startup")
                }))
            }
        }
    }

    pub(crate) fn handle(&self) -> HWND {
        self.hwnd as HWND
    }
}

impl Drop for EventWindow {
    fn drop(&mut self) {
        unsafe { PostMessageW(self.handle(), WM_CLOSE, 0, 0) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Callback {
    message: u32,
    on_message: Box<dyn Fn()>,
}

unsafe fn run_window(
    class: &[u16],
    title: &[u16],
    callback: &Callback,
    startup: mpsc::SyncSender<io::Result<usize>>,
) {
    let module = GetModuleHandleW(null());
    let definition = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: module,
        lpszClassName: class.as_ptr(),
        ..Default::default()
    };
    if RegisterClassW(&definition) == 0 {
        let _ = startup.send(Err(io::Error::last_os_error()));
        return;
    }
    let hwnd = CreateWindowExW(
        WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
        class.as_ptr(),
        title.as_ptr(),
        WS_POPUP,
        0,
        0,
        0,
        0,
        null_mut(),
        null_mut(),
        module,
        (callback as *const Callback).cast(),
    );
    if hwnd.is_null() {
        let _ = startup.send(Err(io::Error::last_os_error()));
    } else {
        if startup.send(Ok(hwnd as usize)).is_ok() {
            let mut message = MSG::default();
            while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if IsWindow(hwnd) != 0 {
            DestroyWindow(hwnd);
        }
    }
    UnregisterClassW(class.as_ptr(), module);
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        match message {
            WM_NCCREATE => {
                if lparam != 0 {
                    let create = &*(lparam as *const CREATESTRUCTW);
                    if !create.lpCreateParams.is_null() {
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
                    }
                }
                DefWindowProcW(hwnd, message, wparam, lparam)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => {
                let callback = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Callback;
                if let Some(callback) = callback
                    .as_ref()
                    .filter(|callback| callback.message == message)
                {
                    (callback.on_message)();
                    return 1;
                }
                DefWindowProcW(hwnd, message, wparam, lparam)
            }
        }
    }))
    .unwrap_or_else(|_| {
        if message == WM_NCCREATE {
            0
        } else {
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
    })
}
