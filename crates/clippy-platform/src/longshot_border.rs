//! 长截图零 Slint 原生选区外侧边框与 X11 非抢焦 HUD 辅助。
//!
//! 边框严格贴合在选区外缘（2px 纯色细条），在保持选区内部 100% 鼠标/滚轮/键盘穿透的
//! 同时绝不落入抓帧像素。

use crate::recording_control::PhysicalRect;

#[cfg(any(target_os = "linux", target_os = "windows", test))]
const BORDER_THICKNESS_PX: i32 = 2;

/// 长截图外侧边框语义色调。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BorderTone {
    Active,
    Warning,
}

impl BorderTone {
    pub fn rgb(self) -> [u8; 3] {
        match self {
            Self::Active => [0x22, 0xc5, 0x5e],
            Self::Warning => [0xf5, 0x9e, 0x0b],
        }
    }

    pub fn hex(self) -> &'static str {
        match self {
            Self::Active => "#22c55e",
            Self::Warning => "#f59e0b",
        }
    }
}

/// 生成严格处于 `selection` 外部且互不入侵的 4 条外侧边框矩形；若遇边界溢出则裁去或省略对应边。
pub fn exterior_edge_rects(
    selection: PhysicalRect,
    screen_bounds: Option<PhysicalRect>,
    thickness: i32,
) -> [Option<PhysicalRect>; 4] {
    if thickness <= 0 || selection.width == 0 || selection.height == 0 {
        return [None, None, None, None];
    }
    let sx = i64::from(selection.x);
    let sy = i64::from(selection.y);
    let sw = i64::from(selection.width);
    let sh = i64::from(selection.height);
    let t = i64::from(thickness);

    let raw = [
        (sx - t, sy - t, sw + 2 * t, t),
        (sx - t, sy + sh, sw + 2 * t, t),
        (sx - t, sy, t, sh),
        (sx + sw, sy, t, sh),
    ];

    raw.map(|(x, y, w, h)| {
        let mut left = x;
        let mut top = y;
        let mut right = x.checked_add(w)?;
        let mut bottom = y.checked_add(h)?;
        if let Some(bounds) = screen_bounds {
            let b_left = i64::from(bounds.x);
            let b_top = i64::from(bounds.y);
            let b_right = b_left.checked_add(i64::from(bounds.width))?;
            let b_bottom = b_top.checked_add(i64::from(bounds.height))?;
            left = left.max(b_left);
            top = top.max(b_top);
            right = right.min(b_right);
            bottom = bottom.min(b_bottom);
        }
        if left >= right || top >= bottom {
            return None;
        }
        // 二次不变量确认：边框不得侵占 selection 内部哪怕 1 像素。
        let overlaps_selection = left < sx + sw && right > sx && top < sy + sh && bottom > sy;
        if overlaps_selection {
            return None;
        }
        Some(PhysicalRect {
            x: i32::try_from(left).ok()?,
            y: i32::try_from(top).ok()?,
            width: u32::try_from(right - left).ok()?,
            height: u32::try_from(bottom - top).ok()?,
        })
    })
}

/// 跨平台原生极轻外侧边框句柄（无需任何 Slint GPU/Skia 窗口上下文）。
pub struct SelectionBorder {
    #[cfg(target_os = "linux")]
    inner: linux::LinuxBorder,
    #[cfg(target_os = "windows")]
    inner: win32::WinBorder,
}

impl SelectionBorder {
    pub fn open(
        selection: PhysicalRect,
        screen_bounds: Option<PhysicalRect>,
        tone: BorderTone,
    ) -> Option<Self> {
        #[cfg(target_os = "linux")]
        {
            linux::LinuxBorder::open(selection, screen_bounds, tone).map(|inner| Self { inner })
        }
        #[cfg(target_os = "windows")]
        {
            win32::WinBorder::open(selection, screen_bounds, tone).map(|inner| Self { inner })
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            let _ = (selection, screen_bounds, tone);
            None
        }
    }

    pub fn set_tone(&mut self, tone: BorderTone) {
        #[cfg(target_os = "linux")]
        self.inner.set_tone(tone);
        #[cfg(target_os = "windows")]
        self.inner.set_tone(tone);
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        let _ = tone;
    }
}

/// 在 X11 下将浮窗标记为 `_NET_WM_WINDOW_TYPE_UTILITY` 且初始时间戳置零，防止映射时抢夺焦点。
#[cfg(target_os = "linux")]
pub fn configure_x11_non_activating_hud(
    handle: raw_window_handle::WindowHandle<'_>,
) -> anyhow::Result<()> {
    use raw_window_handle::RawWindowHandle;
    use x11rb::{
        connection::Connection as _,
        protocol::xproto::{AtomEnum, ConnectionExt as _, PropMode},
        wrapper::ConnectionExt as _,
    };

    if crate::session::is_wayland() {
        return Ok(());
    }
    let window_id = match handle.as_raw() {
        RawWindowHandle::Xlib(h) => u32::try_from(h.window)?,
        RawWindowHandle::Xcb(h) => h.window.get(),
        _ => return Ok(()),
    };
    let (connection, _) = x11rb::connect(None)?;
    let type_atom = connection
        .intern_atom(false, b"_NET_WM_WINDOW_TYPE")?
        .reply()?
        .atom;
    let utility_atom = connection
        .intern_atom(false, b"_NET_WM_WINDOW_TYPE_UTILITY")?
        .reply()?
        .atom;
    let user_time_atom = connection
        .intern_atom(false, b"_NET_WM_USER_TIME")?
        .reply()?
        .atom;
    connection
        .change_property32(
            PropMode::REPLACE,
            window_id,
            type_atom,
            AtomEnum::ATOM,
            &[utility_atom],
        )?
        .check()?;
    connection
        .change_property32(
            PropMode::REPLACE,
            window_id,
            user_time_atom,
            AtomEnum::CARDINAL,
            &[0],
        )?
        .check()?;
    connection.flush()?;
    Ok(())
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{exterior_edge_rects, BorderTone, BORDER_THICKNESS_PX};
    use crate::recording_control::PhysicalRect;
    use x11rb::{
        connection::Connection as _,
        image::PixelLayout,
        protocol::xproto::{
            ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux, Window, WindowClass,
        },
        rust_connection::RustConnection,
        COPY_DEPTH_FROM_PARENT,
    };

    pub(super) enum LinuxBorder {
        X11(Box<X11Border>),
        Gnome(PhysicalRect),
    }

    pub(super) struct X11Border {
        connection: RustConnection,
        layout: PixelLayout,
        bars: Vec<(Window, u16, u16)>,
    }

    impl LinuxBorder {
        pub(super) fn open(
            selection: PhysicalRect,
            screen_bounds: Option<PhysicalRect>,
            tone: BorderTone,
        ) -> Option<Self> {
            if !crate::session::is_wayland() {
                return X11Border::open(selection, screen_bounds, tone)
                    .map(Box::new)
                    .map(Self::X11);
            }
            if crate::session::is_gnome()
                && crate::gnome_extension::show_capture_border(selection, tone.hex())
                    .unwrap_or(false)
            {
                return Some(Self::Gnome(selection));
            }
            None
        }

        pub(super) fn set_tone(&mut self, tone: BorderTone) {
            match self {
                Self::X11(border) => border.set_tone(tone),
                Self::Gnome(selection) => {
                    let _ = crate::gnome_extension::show_capture_border(*selection, tone.hex());
                }
            }
        }
    }

    impl Drop for LinuxBorder {
        fn drop(&mut self) {
            if let Self::Gnome(_) = self {
                let _ = crate::gnome_extension::hide_capture_border();
            }
        }
    }

    impl X11Border {
        fn open(
            selection: PhysicalRect,
            screen_bounds: Option<PhysicalRect>,
            tone: BorderTone,
        ) -> Option<Self> {
            let (connection, screen_num) = x11rb::connect(None).ok()?;
            let screen = &connection.setup().roots[screen_num];
            let visual = *screen
                .allowed_depths
                .iter()
                .flat_map(|depth| &depth.visuals)
                .find(|visual| visual.visual_id == screen.root_visual)?;
            let layout = PixelLayout::from_visual_type(visual).ok()?;
            let pixel = encode_pixel(layout, tone.rgb());
            let root = screen.root;
            let root_visual = screen.root_visual;

            let edges = exterior_edge_rects(selection, screen_bounds, BORDER_THICKNESS_PX);
            let mut bars = Vec::with_capacity(4);
            let aux = CreateWindowAux::new()
                .background_pixel(pixel)
                .override_redirect(1);
            for rect in edges.into_iter().flatten() {
                let (Ok(x), Ok(y), Ok(w), Ok(h)) = (
                    i16::try_from(rect.x),
                    i16::try_from(rect.y),
                    u16::try_from(rect.width),
                    u16::try_from(rect.height),
                ) else {
                    continue;
                };
                let Ok(win) = connection.generate_id() else {
                    continue;
                };
                if connection
                    .create_window(
                        COPY_DEPTH_FROM_PARENT,
                        win,
                        root,
                        x,
                        y,
                        w,
                        h,
                        0,
                        WindowClass::INPUT_OUTPUT,
                        root_visual,
                        &aux,
                    )
                    .is_ok()
                {
                    let _ = connection.map_window(win);
                    bars.push((win, w, h));
                }
            }
            if bars.is_empty() {
                return None;
            }
            let _ = connection.flush();
            Some(Self {
                connection,
                layout,
                bars,
            })
        }

        fn set_tone(&self, tone: BorderTone) {
            let pixel = encode_pixel(self.layout, tone.rgb());
            let aux = ChangeWindowAttributesAux::new().background_pixel(pixel);
            for &(win, w, h) in &self.bars {
                let _ = self.connection.change_window_attributes(win, &aux);
                let _ = self.connection.clear_area(false, win, 0, 0, w, h);
            }
            let _ = self.connection.flush();
        }
    }

    impl Drop for X11Border {
        fn drop(&mut self) {
            for &(win, _, _) in &self.bars {
                let _ = self.connection.destroy_window(win);
            }
            let _ = self.connection.flush();
        }
    }

    fn encode_pixel(layout: PixelLayout, [r, g, b]: [u8; 3]) -> u32 {
        let expand = |v: u8| (u16::from(v) << 8) | u16::from(v);
        layout.encode((expand(r), expand(g), expand(b)))
    }
}

#[cfg(target_os = "windows")]
mod win32 {
    use super::{exterior_edge_rects, BorderTone, BORDER_THICKNESS_PX};
    use crate::recording_control::{windows_exclusion, PhysicalRect, WindowExclusionCapability};
    use std::{
        cell::Cell,
        ptr,
        sync::mpsc,
        thread::{self, JoinHandle},
    };
    use windows_sys::Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{
            BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, InvalidateRect,
            PAINTSTRUCT,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
            GetMessageW, PostMessageW, PostQuitMessage, RegisterClassW, SetWindowDisplayAffinity,
            ShowWindow, TranslateMessage, MSG, SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE, WM_APP,
            WM_CLOSE, WM_ERASEBKGND, WM_NCDESTROY, WM_PAINT, WNDCLASSW, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
        },
    };

    const WM_SET_BORDER_COLOR: u32 = WM_APP + 1;

    thread_local! {
        static BORDER_COLOR: Cell<COLORREF> = const { Cell::new(0) };
        static BORDER_WINDOWS: Cell<usize> = const { Cell::new(0) };
    }

    fn colorref([r, g, b]: [u8; 3]) -> COLORREF {
        (u32::from(b) << 16) | (u32::from(g) << 8) | u32::from(r)
    }

    pub(super) struct WinBorder {
        hwnds: Vec<isize>,
        thread: Option<JoinHandle<()>>,
    }

    impl WinBorder {
        pub(super) fn open(
            selection: PhysicalRect,
            screen_bounds: Option<PhysicalRect>,
            tone: BorderTone,
        ) -> Option<Self> {
            let rects: Vec<PhysicalRect> =
                exterior_edge_rects(selection, screen_bounds, BORDER_THICKNESS_PX)
                    .into_iter()
                    .flatten()
                    .collect();
            if rects.is_empty() {
                return None;
            }
            let initial = colorref(tone.rgb());
            let (tx, rx) = mpsc::sync_channel(1);
            let native_exclusion = windows_exclusion() == WindowExclusionCapability::Native;
            let thread = thread::Builder::new()
                .name("clippy-longshot-border".into())
                .spawn(move || {
                    BORDER_COLOR.set(initial);
                    let class_name: Vec<u16> = "ClippyLongshotBorder\0".encode_utf16().collect();
                    let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
                    let wc = WNDCLASSW {
                        lpfnWndProc: Some(border_wnd_proc),
                        hInstance: hinstance,
                        lpszClassName: class_name.as_ptr(),
                        ..Default::default()
                    };
                    unsafe { RegisterClassW(&wc) };

                    let ex_style =
                        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
                    let mut created = Vec::with_capacity(rects.len());
                    for rect in rects {
                        let hwnd = unsafe {
                            CreateWindowExW(
                                ex_style,
                                class_name.as_ptr(),
                                ptr::null(),
                                WS_POPUP,
                                rect.x,
                                rect.y,
                                rect.width as i32,
                                rect.height as i32,
                                ptr::null_mut(),
                                ptr::null_mut(),
                                hinstance,
                                ptr::null(),
                            )
                        };
                        if !hwnd.is_null() {
                            unsafe {
                                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                                if native_exclusion {
                                    let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
                                }
                            }
                            created.push(hwnd as isize);
                        }
                    }
                    let count = created.len();
                    BORDER_WINDOWS.set(count);
                    let _ = tx.send(created);
                    if count == 0 {
                        return;
                    }
                    let mut msg = MSG::default();
                    while unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) } > 0 {
                        unsafe {
                            TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                    let _ = &class_name;
                })
                .ok()?;

            let Ok(hwnds) = rx.recv() else {
                let _ = thread.join();
                return None;
            };
            if hwnds.is_empty() {
                let _ = thread.join();
                return None;
            }
            Some(Self {
                hwnds,
                thread: Some(thread),
            })
        }

        pub(super) fn set_tone(&self, tone: BorderTone) {
            let color = colorref(tone.rgb()) as WPARAM;
            for &raw in &self.hwnds {
                unsafe {
                    PostMessageW(raw as HWND, WM_SET_BORDER_COLOR, color, 0);
                }
            }
        }
    }

    impl Drop for WinBorder {
        fn drop(&mut self) {
            for &raw in &self.hwnds {
                unsafe {
                    PostMessageW(raw as HWND, WM_CLOSE, 0, 0);
                }
            }
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    unsafe extern "system" fn border_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_SET_BORDER_COLOR => {
                BORDER_COLOR.set(wparam as COLORREF);
                InvalidateRect(hwnd, ptr::null(), 1);
                0
            }
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut client = RECT::default();
                GetClientRect(hwnd, &mut client);
                let brush = CreateSolidBrush(BORDER_COLOR.get());
                FillRect(hdc, &client, brush);
                DeleteObject(brush as _);
                EndPaint(hwnd, &ps);
                0
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_NCDESTROY => {
                let left = BORDER_WINDOWS.get().saturating_sub(1);
                BORDER_WINDOWS.set(left);
                if left == 0 {
                    PostQuitMessage(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exterior_border_never_intersects_selection_even_at_screen_edges() {
        let screen = PhysicalRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let sel = PhysicalRect {
            x: 200,
            y: 120,
            width: 800,
            height: 500,
        };
        let edges: Vec<_> = exterior_edge_rects(sel, Some(screen), BORDER_THICKNESS_PX)
            .into_iter()
            .flatten()
            .collect();
        assert_eq!(edges.len(), 4);
        for edge in edges {
            let intersects = edge.x < sel.x + sel.width as i32
                && edge.x + edge.width as i32 > sel.x
                && edge.y < sel.y + sel.height as i32
                && edge.y + edge.height as i32 > sel.y;
            assert!(!intersects, "边框 {edge:?} 不得与选区重叠");
        }

        // 全屏贴边选区会自动省略超出屏幕的那条外边，而不会内缩进选区
        let full = exterior_edge_rects(screen, Some(screen), BORDER_THICKNESS_PX);
        assert!(full.iter().all(Option::is_none));
    }
}
