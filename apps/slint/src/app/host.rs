//! Slint 与原生窗口生命周期之间的适配。

use super::{capture, post, Event};
use crate::AppWindow;
use anyhow::{Context, Result};
use clippy_platform::{
    file_dialog,
    session::{self, DesktopSession},
    tray_watcher,
};
use slint::{
    winit_030::{
        winit::window::{UserAttentionType, WindowAttributes},
        WinitWindowAccessor,
    },
    ComponentHandle,
};
use std::path::PathBuf;

#[cfg(target_os = "linux")]
use slint::winit_030::winit::{
    event_loop::EventLoop,
    platform::{
        startup_notify::WindowAttributesExtStartupNotify, wayland::EventLoopBuilderExtWayland,
        x11::EventLoopBuilderExtX11,
    },
    window::ActivationToken,
};

#[cfg(target_os = "linux")]
thread_local! {
    static ACTIVATION_TOKEN: std::cell::Cell<Option<String>> = const { std::cell::Cell::new(None) };
}

pub(super) fn initialize_window_backend() -> Result<()> {
    let session = session::current();
    if !matches!(session, DesktopSession::X11 | DesktopSession::Wayland) {
        return Ok(());
    }
    let selector = slint::BackendSelector::new();
    #[cfg(target_os = "linux")]
    let selector = {
        let mut builder = EventLoop::with_user_event();
        if session == DesktopSession::X11 {
            builder.with_x11();
        } else {
            builder.with_wayland();
        }
        selector.with_winit_event_loop_builder(builder)
    };
    let selector = if session == DesktopSession::Wayland {
        selector
            .with_winit_custom_application_handler(capture::CaptureWindowEvents)
            .with_winit_window_attributes_hook(wayland_window_attributes)
    } else {
        selector
    };
    selector
        .select()
        .context("Cannot initialize the desktop event loop")
}

fn wayland_window_attributes(attributes: WindowAttributes) -> WindowAttributes {
    let attributes = capture::wayland_window_attributes(attributes);
    #[cfg(target_os = "linux")]
    if let Some(token) = ACTIVATION_TOKEN.take() {
        return attributes.with_activation_token(ActivationToken::from_raw(token));
    }
    attributes
}

pub(super) struct Activation;

impl Activation {
    pub(super) fn for_next_window(_token: Option<String>) -> Self {
        #[cfg(target_os = "linux")]
        ACTIVATION_TOKEN.set(_token.filter(|token| !token.trim().is_empty()));
        Self
    }
}

impl Drop for Activation {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        ACTIVATION_TOKEN.take();
    }
}

pub(super) fn watch_tray() -> Option<tray_watcher::Watcher> {
    tray_watcher::Watcher::start(|event| match event {
        tray_watcher::Event::Recreate => post(Event::ReconnectTray),
    })
    .inspect_err(|error| eprintln!("Clippy: Could not monitor system tray availability: {error}"))
    .ok()
    .flatten()
}

pub(super) fn request_window_attention<W: ComponentHandle>(
    window: &W,
    #[allow(unused_variables)] title: &str,
    #[allow(unused_variables)] raise_main: bool,
) {
    let mut focused = true;
    let _ = window.window().with_winit_window(|native| {
        focused = native.has_focus();
    });
    if focused {
        return;
    }
    #[cfg(target_os = "linux")]
    if session::is_gnome()
        && session::is_wayland()
        && clippy_platform::gnome_extension::activate_window(std::process::id(), title, raise_main)
            .unwrap_or(false)
    {
        return;
    }
    let _ = window.window().with_winit_window(|native| {
        if !native.has_focus() {
            native.request_user_attention(Some(UserAttentionType::Informational));
        }
    });
}

pub(super) async fn choose_file(
    owner: AppWindow,
    request: file_dialog::Request,
) -> Result<Option<PathBuf>> {
    let native = owner.window().winit_window().await?;
    drop(owner);
    file_dialog::select(request, native).await
}
