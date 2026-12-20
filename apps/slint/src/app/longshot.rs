use super::{capture, clipboard, editor, host, pins, post, settings, App, Event};
use crate::{locale::tr, ClippyTheme, LongshotHudState, LongshotHudWindow, LongshotPreviewWindow};
use anyhow::{anyhow, Result};
use clippy_capture::{
    editor::Editor,
    longshot::{LongshotSession, TrackingState},
};
use clippy_core::image_output::SaveTarget;
use clippy_platform::{
    capture::{Region, RegionCancellation},
    longshot_border::{BorderTone, SelectionBorder},
    recording_control::{
        plan_control_window, plan_side_preview, ControlSize, ControlWindowPlan, PhysicalRect,
        WindowExclusionCapability,
    },
    session,
};
use image::RgbaImage;
use slint::{
    winit_030::{
        winit::{
            event::WindowEvent,
            raw_window_handle::HasWindowHandle,
            window::{Window, WindowLevel},
        },
        EventResult, WinitWindowAccessor,
    },
    CloseRequestResponse, ComponentHandle, Timer,
};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use slint::{LogicalPosition, LogicalSize};
#[cfg(any(target_os = "windows", target_os = "linux"))]
use slint::{PhysicalPosition, PhysicalSize};
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicU64, Ordering};
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        mpsc::{self, SyncSender},
        Arc,
    },
    thread,
    time::Duration,
};

#[cfg(target_os = "linux")]
static LONGSHOT_PLACE_GEN: AtomicU64 = AtomicU64::new(0);

#[cfg(target_os = "linux")]
fn next_place_generation() -> u64 {
    LONGSHOT_PLACE_GEN.fetch_add(1, Ordering::AcqRel) + 1
}

#[cfg(not(target_os = "linux"))]
fn next_place_generation() -> u64 {
    0
}

mod worker;

const HUD_WIDTH: u32 = 400;
const HUD_COMPACT_HEIGHT: u32 = 48;
const HUD_EXPANDED_HEIGHT: u32 = 78;
const PREVIEW_WIDTH: u32 = 168;
const PREVIEW_MIN_HEIGHT: u32 = 180;
const PREVIEW_MAX_HEIGHT: u32 = 480;
const HUD_MARGIN: u32 = 10;
const GEOMETRY_SAFE_MARGIN: u32 = 2;

pub(super) enum Action {
    TogglePreview,
    HidePreview,
    Undo,
    Finish,
    Copy,
    Save,
    Pin,
    Cancel,
}

enum Command {
    Undo,
    Finish,
    Cancel,
    Export(ExportImage),
    Save(SaveTarget),
}

pub(super) enum ExportImage {
    Copy,
    Pin,
}

pub(super) enum Message {
    Action(Action),
    Feedback(u64, Feedback),
    Finish(u64, Result<RgbaImage>),
    Export(u64, ExportImage, Result<RgbaImage>),
    Exported(u64, Result<String>),
    Failed(u64, anyhow::Error),
}

pub(super) struct Feedback {
    preview: Option<RgbaImage>,
    frames: usize,
    width: u32,
    height: u32,
    can_undo: bool,
    state: TrackingState,
    notice: Option<String>,
}

#[derive(Clone, Copy)]
struct HudPlacement {
    hud_envelope: PhysicalRect,
    selection: PhysicalRect,
    capability: WindowExclusionCapability,
    use_logical: bool,
    can_expand: bool,
}

pub(super) struct View {
    id: u64,
    commands: SyncSender<Command>,
    cancellation: RegionCancellation,
    place_generation: u64,
    finished_image: Option<RgbaImage>,
    hud: Option<LongshotHudWindow>,
    preview: Option<LongshotPreviewWindow>,
    border: Option<SelectionBorder>,
    placement: Option<HudPlacement>,
    preview_rect: Option<PhysicalRect>,
    preview_open: bool,
    status_notice: String,
    tracking_state: TrackingState,
    busy: bool,
}

impl Drop for View {
    fn drop(&mut self) {
        self.cancellation.cancel();
        let _ = self.commands.try_send(Command::Cancel);
        self.border.take();
        if let Some(preview) = &self.preview {
            preview.set_preview(slint::Image::default());
            let _ = preview.hide();
        }
        if let Some(hud) = &self.hud {
            let _ = hud.hide();
        }
    }
}

fn send(message: Message) {
    post(Event::Longshot(message));
}

fn action(action: Action) {
    send(Message::Action(action));
}

fn exclusion_capability() -> Option<WindowExclusionCapability> {
    #[cfg(target_os = "windows")]
    {
        Some(clippy_platform::recording_control::windows_exclusion())
    }
    #[cfg(target_os = "macos")]
    {
        clippy_platform::capture::MacControlWindow::supported()
            .then_some(WindowExclusionCapability::Native)
    }
    #[cfg(target_os = "linux")]
    {
        if !session::is_wayland() {
            return Some(WindowExclusionCapability::GeometryOnly);
        }
        if session::is_gnome()
            && clippy_platform::gnome_extension::running_version().is_some_and(|v| v >= 7)
        {
            return Some(WindowExclusionCapability::GeometryOnly);
        }
        None
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        None
    }
}

fn use_logical_coordinates() -> bool {
    cfg!(target_os = "macos") || session::is_wayland()
}

fn selection_and_monitor(
    region: &Region,
    first_size: (u32, u32),
) -> Result<(PhysicalRect, PhysicalRect)> {
    let geometry = region.geometry();
    let monitor = PhysicalRect {
        x: geometry.x,
        y: geometry.y,
        width: geometry.width,
        height: geometry.height,
    };
    let selection = if use_logical_coordinates() {
        let [left, top, right, bottom] =
            clippy_platform::capture::pixel_rect(geometry.width, geometry.height, region.bounds())?;
        PhysicalRect {
            x: geometry.x + left as i32,
            y: geometry.y + top as i32,
            width: right - left,
            height: bottom - top,
        }
    } else {
        let bounds = region.bounds();
        PhysicalRect {
            x: geometry.x + (bounds[0] * geometry.width as f32).floor() as i32,
            y: geometry.y + (bounds[1] * geometry.height as f32).floor() as i32,
            width: first_size.0.max(1),
            height: first_size.1.max(1),
        }
    };
    Ok((selection, monitor))
}

fn plan_hud_envelope(
    selection: PhysicalRect,
    monitor: PhysicalRect,
    capability: WindowExclusionCapability,
) -> Option<(PhysicalRect, bool)> {
    for (height, margin, can_expand) in [
        (HUD_EXPANDED_HEIGHT, HUD_MARGIN, true),
        (HUD_EXPANDED_HEIGHT, 4, true),
        (HUD_COMPACT_HEIGHT, 4, false),
    ] {
        if let ControlWindowPlan::Visible(rect) = plan_control_window(
            selection,
            &[monitor],
            ControlSize {
                width: HUD_WIDTH,
                height,
            },
            margin,
            capability,
        ) {
            return Some((rect, can_expand));
        }
    }
    None
}

fn hud_rect(placement: HudPlacement, drawer_open: bool) -> PhysicalRect {
    let height = if drawer_open && placement.can_expand {
        HUD_EXPANDED_HEIGHT
    } else {
        HUD_COMPACT_HEIGHT
    };
    let y = if placement.hud_envelope.y + placement.hud_envelope.height as i32
        <= placement.selection.y
    {
        placement.hud_envelope.y + placement.hud_envelope.height as i32 - height as i32
    } else {
        placement.hud_envelope.y
    };
    PhysicalRect {
        x: placement.hud_envelope.x,
        y,
        width: placement.hud_envelope.width,
        height,
    }
}

fn set_window_bounds(window: &slint::Window, rect: PhysicalRect, use_logical: bool) {
    if use_logical {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            window.set_position(LogicalPosition::new(rect.x as f32, rect.y as f32));
            window.set_size(LogicalSize::new(rect.width as f32, rect.height as f32));
        }
        let _ = rect;
    } else {
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            window.set_position(PhysicalPosition::new(rect.x, rect.y));
            window.set_size(PhysicalSize::new(rect.width, rect.height));
        }
        let _ = rect;
    }
}

fn safe_outside_selection(window: &slint::Window, selection: PhysicalRect) -> bool {
    window
        .with_winit_window(|native| {
            let Ok(position) = native.outer_position() else {
                return false;
            };
            let size = native.outer_size();
            let margin = i64::from(GEOMETRY_SAFE_MARGIN);
            let (x, y) = (i64::from(position.x), i64::from(position.y));
            let (left, top) = (i64::from(selection.x), i64::from(selection.y));
            x + i64::from(size.width) + margin <= left
                || y + i64::from(size.height) + margin <= top
                || x >= left + i64::from(selection.width) + margin
                || y >= top + i64::from(selection.height) + margin
        })
        .unwrap_or(false)
}

#[cfg(target_os = "linux")]
fn place_gnome_window(
    marker: String,
    rect: PhysicalRect,
    cancellation: RegionCancellation,
    generation: u64,
) {
    if !session::is_wayland() || !session::is_gnome() {
        return;
    }
    let pid = std::process::id();
    let _ = thread::Builder::new()
        .name("clippy-longshot-place".into())
        .spawn(move || {
            let is_stale = || {
                cancellation.is_cancelled()
                    || LONGSHOT_PLACE_GEN.load(Ordering::Acquire) != generation
            };
            let mut placed = false;
            for delay in [0_u64, 30, 60, 100, 160, 260, 420] {
                if delay > 0 {
                    thread::sleep(Duration::from_millis(delay));
                }
                if is_stale() {
                    return;
                }
                if matches!(
                    clippy_platform::gnome_extension::place_window(
                        pid,
                        &marker,
                        Some((rect.x, rect.y)),
                        true,
                    ),
                    Ok(true)
                ) {
                    placed = true;
                    break;
                }
            }
            // 初次映射后 Mutter 可能短暂重置层级，成功后再补确认一次。
            if placed {
                thread::sleep(Duration::from_millis(120));
                if !is_stale() {
                    let _ = clippy_platform::gnome_extension::place_window(
                        pid,
                        &marker,
                        Some((rect.x, rect.y)),
                        true,
                    );
                }
            }
        });
}

#[cfg(not(target_os = "linux"))]
fn place_gnome_window(
    _marker: String,
    _rect: PhysicalRect,
    _cancellation: RegionCancellation,
    _generation: u64,
) {
}

fn configure_native_window(native: &Window) {
    native.set_window_level(WindowLevel::AlwaysOnTop);
    native.set_resizable(false);
    #[cfg(target_os = "linux")]
    if !session::is_wayland() {
        if let Ok(handle) = native.window_handle() {
            let _ = clippy_platform::longshot_border::configure_x11_non_activating_hud(handle);
        }
    }
}

fn exclude_native_window(_native: &Window, _region: &mut Region) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        clippy_platform::recording_control::exclude_windows_control_from_capture(
            _native.window_handle()?,
        )?;
    }
    #[cfg(target_os = "macos")]
    {
        let handle = _native.window_handle()?;
        let id = clippy_platform::capture::MacControlWindow::from_handle(handle)?;
        _region.exclude_control_window(id);
    }
    Ok(())
}

impl View {
    pub(super) fn set_theme(&self, theme: i32) {
        if let Some(hud) = &self.hud {
            hud.global::<ClippyTheme>().set_index(theme);
        }
        if let Some(preview) = &self.preview {
            preview.global::<ClippyTheme>().set_index(theme);
        }
    }

    fn open(id: u64, region: Region, first: RgbaImage, theme: i32) -> Result<Self> {
        let first_size = first.dimensions();
        let (selection, monitor) = selection_and_monitor(&region, first_size)?;
        let border = SelectionBorder::open(selection, Some(monitor), BorderTone::Active);
        let capability = exclusion_capability();
        let use_logical = use_logical_coordinates();

        let (commands, receiver) = mpsc::sync_channel(8);
        let cancellation = RegionCancellation::default();
        let place_generation = next_place_generation();

        let mut hud: Option<LongshotHudWindow> = None;
        let mut preview: Option<LongshotPreviewWindow> = None;
        let mut placement: Option<HudPlacement> = None;
        let mut preview_rect: Option<PhysicalRect> = None;
        let armed = Rc::new(Cell::new(false));

        if let Some(cap) = capability {
            if let Some((hud_envelope, can_expand)) = plan_hud_envelope(selection, monitor, cap) {
                let hud_place = HudPlacement {
                    hud_envelope,
                    selection,
                    capability: cap,
                    use_logical,
                    can_expand,
                };
                let preview_height = selection
                    .height
                    .clamp(PREVIEW_MIN_HEIGHT, PREVIEW_MAX_HEIGHT);
                let planned_preview = plan_side_preview(
                    selection,
                    Some(hud_envelope),
                    &[monitor],
                    ControlSize {
                        width: PREVIEW_WIDTH,
                        height: preview_height,
                    },
                    if can_expand { HUD_MARGIN } else { 4 },
                    cap,
                );

                let _non_activating = host::NonActivating::for_next_window();
                let hud_win = LongshotHudWindow::new()?;
                hud_win.global::<ClippyTheme>().set_index(theme);
                hud_win.set_frame_count(1);
                hud_win.set_width_px(first_size.0 as i32);
                hud_win.set_height_px(first_size.1 as i32);
                hud_win.set_has_preview(planned_preview.is_some());
                hud_win.set_preview_open(planned_preview.is_some());
                hud_win.on_toggle_preview(|| action(Action::TogglePreview));
                hud_win.on_undo(|| action(Action::Undo));
                hud_win.on_copy(|| action(Action::Copy));
                hud_win.on_save(|| action(Action::Save));
                hud_win.on_pin(|| action(Action::Pin));
                hud_win.on_finish(|| action(Action::Finish));
                hud_win.on_cancel(|| action(Action::Cancel));
                hud_win.window().on_close_requested(|| {
                    action(Action::Cancel);
                    CloseRequestResponse::KeepWindowShown
                });
                set_window_bounds(hud_win.window(), hud_rect(hud_place, false), use_logical);

                let preview_win = if let Some(p_rect) = planned_preview {
                    let preview_win = LongshotPreviewWindow::new()?;
                    preview_win.global::<ClippyTheme>().set_index(theme);
                    preview_win.set_width_px(first_size.0 as i32);
                    preview_win.set_height_px(first_size.1 as i32);
                    preview_win.window().on_close_requested(|| {
                        action(Action::HidePreview);
                        CloseRequestResponse::HideWindow
                    });
                    set_window_bounds(preview_win.window(), p_rect, use_logical);
                    Some(preview_win)
                } else {
                    None
                };

                if cap == WindowExclusionCapability::GeometryOnly && !session::is_wayland() {
                    let armed_hud = armed.clone();
                    hud_win.window().on_winit_window_event(move |host, event| {
                        if armed_hud.get()
                            && matches!(
                                event,
                                WindowEvent::Moved(_)
                                    | WindowEvent::Resized(_)
                                    | WindowEvent::ScaleFactorChanged { .. }
                            )
                            && !safe_outside_selection(host, selection)
                        {
                            let _ = host.hide();
                        }
                        EventResult::Propagate
                    });
                    if let Some(preview_win) = &preview_win {
                        let armed_preview = armed.clone();
                        preview_win
                            .window()
                            .on_winit_window_event(move |host, event| {
                                if armed_preview.get()
                                    && matches!(
                                        event,
                                        WindowEvent::Moved(_)
                                            | WindowEvent::Resized(_)
                                            | WindowEvent::ScaleFactorChanged { .. }
                                    )
                                    && !safe_outside_selection(host, selection)
                                {
                                    action(Action::HidePreview);
                                }
                                EventResult::Propagate
                            });
                    }
                }

                placement = Some(hud_place);
                preview_rect = planned_preview;
                hud = Some(hud_win);
                preview = preview_win;
            }
        }

        let spawn_cancellation = cancellation.clone();
        if let (Some(hud_win), Some(hud_place)) = (&hud, placement) {
            let compact_rect = hud_rect(hud_place, false);
            if hud_place.capability == WindowExclusionCapability::GeometryOnly {
                {
                    let _no_activate = host::NonActivating::for_next_window();
                    set_window_bounds(hud_win.window(), compact_rect, hud_place.use_logical);
                    hud_win.show()?;
                    hud_win.window().with_winit_window(configure_native_window);
                    place_gnome_window(
                        tr("Clippy Scrolling Capture").to_owned(),
                        compact_rect,
                        cancellation.clone(),
                        place_generation,
                    );
                    if let (Some(preview_win), Some(p_rect)) = (&preview, preview_rect) {
                        set_window_bounds(preview_win.window(), p_rect, hud_place.use_logical);
                        preview_win.show()?;
                        preview_win
                            .window()
                            .with_winit_window(configure_native_window);
                        place_gnome_window(
                            tr("Clippy Scrolling Preview").to_owned(),
                            p_rect,
                            cancellation.clone(),
                            place_generation,
                        );
                    }
                }

                let armed_ready = armed.clone();
                Timer::single_shot(Duration::from_millis(90), move || {
                    armed_ready.set(true);
                });

                if session::is_wayland() {
                    let check_cancel = cancellation.clone();
                    Timer::single_shot(Duration::from_millis(160), move || {
                        if check_cancel.is_cancelled() {
                            return;
                        }
                        if let Err(error) =
                            spawn_worker(id, region, first, spawn_cancellation, receiver)
                        {
                            send(Message::Failed(id, error));
                        }
                    });
                } else {
                    spawn_worker(id, region, first, spawn_cancellation, receiver)?;
                }
            } else {
                let hud_weak = hud_win.as_weak();
                let preview_weak = preview.as_ref().map(|p| p.as_weak());
                let check_cancel = cancellation.clone();
                let place_cancel = cancellation.clone();
                let mut receiver = Some(receiver);
                let mut region = Some(region);
                let mut first = Some(first);
                slint::spawn_local(async move {
                    if check_cancel.is_cancelled() {
                        return;
                    }
                    let Some(hud_strong) = hud_weak.upgrade() else {
                        return;
                    };
                    let mut hud_ok = true;
                    match hud_strong.window().winit_window().await {
                        Ok(native) => {
                            configure_native_window(&native);
                            if hud_place.capability == WindowExclusionCapability::Native {
                                if let Some(region_mut) = region.as_mut() {
                                    if let Err(error) = exclude_native_window(&native, region_mut) {
                                        eprintln!("Longshot HUD exclusion failed: {error:#}");
                                        hud_ok = false;
                                    }
                                }
                            }
                        }
                        Err(error) => {
                            eprintln!("Longshot HUD native window error: {error}");
                            hud_ok = false;
                        }
                    }

                    let mut preview_ok = preview_weak.is_some();
                    if let Some(preview_weak) = &preview_weak {
                        if let Some(preview_strong) = preview_weak.upgrade() {
                            match preview_strong.window().winit_window().await {
                                Ok(native) => {
                                    configure_native_window(&native);
                                    if hud_place.capability == WindowExclusionCapability::Native {
                                        if let Some(region_mut) = region.as_mut() {
                                            if let Err(error) =
                                                exclude_native_window(&native, region_mut)
                                            {
                                                eprintln!(
                                                    "Longshot preview exclusion failed: {error:#}"
                                                );
                                                preview_ok = false;
                                            }
                                        }
                                    }
                                }
                                Err(error) => {
                                    eprintln!("Longshot preview native window error: {error}");
                                    preview_ok = false;
                                }
                            }
                        } else {
                            preview_ok = false;
                        }
                    }

                    if check_cancel.is_cancelled() {
                        return;
                    }

                    {
                        let _no_activate = host::NonActivating::for_next_window();
                        if hud_ok {
                            set_window_bounds(
                                hud_strong.window(),
                                compact_rect,
                                hud_place.use_logical,
                            );
                            if let Err(error) = hud_strong.show() {
                                send(Message::Failed(id, error.into()));
                                return;
                            }
                            place_gnome_window(
                                tr("Clippy Scrolling Capture").to_owned(),
                                compact_rect,
                                place_cancel.clone(),
                                place_generation,
                            );
                        } else {
                            let _ = hud_strong.hide();
                        }
                        if let Some(preview_strong) = preview_weak.and_then(|p| p.upgrade()) {
                            if preview_ok {
                                if let Some(p_rect) = preview_rect {
                                    set_window_bounds(
                                        preview_strong.window(),
                                        p_rect,
                                        hud_place.use_logical,
                                    );
                                    let _ = preview_strong.show();
                                    place_gnome_window(
                                        tr("Clippy Scrolling Preview").to_owned(),
                                        p_rect,
                                        place_cancel,
                                        place_generation,
                                    );
                                }
                            } else {
                                let _ = preview_strong.hide();
                                hud_strong.set_has_preview(false);
                                hud_strong.set_preview_open(false);
                            }
                        }
                    }

                    if let (Some(region), Some(first), Some(receiver)) =
                        (region.take(), first.take(), receiver.take())
                    {
                        if let Err(error) =
                            spawn_worker(id, region, first, spawn_cancellation, receiver)
                        {
                            send(Message::Failed(id, error));
                        }
                    }
                })?;
            }
        } else {
            spawn_worker(id, region, first, spawn_cancellation, receiver)?;
        }

        let preview_open = preview.is_some();
        Ok(Self {
            id,
            commands,
            cancellation,
            place_generation,
            finished_image: None,
            hud,
            preview,
            border,
            placement,
            preview_rect,
            preview_open,
            status_notice: String::new(),
            tracking_state: TrackingState::Active,
            busy: false,
        })
    }

    fn hud_state(&self) -> LongshotHudState {
        if self.tracking_state == TrackingState::TrackingLost {
            LongshotHudState::Warning
        } else {
            LongshotHudState::Active
        }
    }

    fn border_tone(&self) -> BorderTone {
        if self.tracking_state == TrackingState::TrackingLost {
            BorderTone::Warning
        } else {
            BorderTone::Active
        }
    }

    fn sync_visual_state(&mut self) {
        let hud_state = self.hud_state();
        let tone = self.border_tone();
        if let Some(border) = &mut self.border {
            border.set_tone(tone);
        }
        if let Some(preview) = &self.preview {
            preview.set_hud_state(hud_state);
        }
        if let Some(hud) = &self.hud {
            hud.set_hud_state(hud_state);
        }
    }

    fn sync_hud_geometry(&self) {
        let (Some(hud), Some(placement)) = (&self.hud, self.placement) else {
            return;
        };
        let drawer_open = !self.status_notice.is_empty();
        let rect = hud_rect(placement, drawer_open);
        set_window_bounds(hud.window(), rect, placement.use_logical);
        place_gnome_window(
            tr("Clippy Scrolling Capture").to_owned(),
            rect,
            self.cancellation.clone(),
            self.place_generation,
        );
    }

    fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
        if let Some(hud) = &self.hud {
            hud.set_busy(busy);
        }
    }

    fn set_notice(&mut self, notice: String) {
        let notice = if self.placement.is_some_and(|place| !place.can_expand) {
            String::new()
        } else {
            notice
        };
        self.status_notice = notice.clone();
        if let Some(hud) = &self.hud {
            hud.set_status_notice(notice.into());
        }
        self.sync_hud_geometry();
    }

    fn toggle_preview(&mut self, show: bool) {
        let Some(preview) = &self.preview else {
            self.preview_open = false;
            return;
        };
        self.preview_open = show;
        if let Some(hud) = &self.hud {
            hud.set_preview_open(show);
        }
        if show {
            if let (Some(p_rect), Some(placement)) = (self.preview_rect, self.placement) {
                let _no_activate = host::NonActivating::for_next_window();
                set_window_bounds(preview.window(), p_rect, placement.use_logical);
                let _ = preview.show();
                preview.window().with_winit_window(configure_native_window);
                place_gnome_window(
                    tr("Clippy Scrolling Preview").to_owned(),
                    p_rect,
                    self.cancellation.clone(),
                    self.place_generation,
                );
            }
        } else {
            let _ = preview.hide();
        }
    }
}

fn spawn_worker(
    id: u64,
    region: Region,
    first: RgbaImage,
    cancellation: RegionCancellation,
    receiver: mpsc::Receiver<Command>,
) -> Result<()> {
    thread::Builder::new()
        .name("clippy-scrolling-capture".into())
        .spawn(move || {
            if let Err(error) = worker::run(id, region, first, cancellation, receiver) {
                send(Message::Failed(id, error));
            }
        })?;
    Ok(())
}

fn feedback(
    session: &LongshotSession,
    state: TrackingState,
    can_undo: bool,
    notice: Option<String>,
    with_preview: bool,
) -> Result<Feedback> {
    let snapshot = session.snapshot();
    let preview = if with_preview {
        Some(session.preview_viewport_pixels(160, PREVIEW_MAX_HEIGHT)?)
    } else {
        None
    };
    Ok(Feedback {
        preview,
        frames: snapshot.frame_count,
        width: snapshot.width,
        height: snapshot.total_height,
        can_undo,
        state,
        notice,
    })
}

impl App {
    pub(super) fn start_longshot(&mut self, result: Result<(Region, RgbaImage)>) {
        let _ = self.longshot.take();
        self.tray.set_scrolling(false);
        self.capture_task_id += 1;
        let theme = settings::theme_index(&self.config.theme);
        match result
            .and_then(|(region, first)| View::open(self.capture_task_id, region, first, theme))
        {
            Ok(view) => {
                self.tray.set_scrolling(true);
                self.longshot = Some(view);
                self.set_busy(false);
            }
            Err(error) => self.capture_error(error),
        }
    }

    pub(super) fn longshot_message(&mut self, message: Message) {
        let Some(view) = self.longshot.as_mut() else {
            return;
        };
        match message {
            Message::Action(Action::Cancel) => {
                self.longshot.take();
                self.tray.set_scrolling(false);
                self.set_busy(false);
                self.schedule_idle_reclaim();
            }
            Message::Action(Action::TogglePreview) => {
                view.toggle_preview(!view.preview_open);
            }
            Message::Action(Action::HidePreview) => {
                view.toggle_preview(false);
            }
            Message::Action(Action::Finish) => {
                if view.busy {
                    return;
                }
                let id = view.id;
                if let Some(image) = view.finished_image.clone() {
                    send(Message::Finish(id, Ok(image)));
                    return;
                }
                view.set_busy(true);
                if view.commands.try_send(Command::Finish).is_err() {
                    send(Message::Failed(
                        id,
                        anyhow!(tr("Capture session closed").to_owned()),
                    ));
                }
            }
            Message::Action(action) if !view.busy => {
                let id = view.id;
                if let Some(image) = view.finished_image.clone() {
                    match action {
                        Action::Undo => {}
                        Action::Copy => {
                            view.set_busy(true);
                            send(Message::Export(id, ExportImage::Copy, Ok(image)));
                        }
                        Action::Pin => {
                            view.set_busy(true);
                            send(Message::Export(id, ExportImage::Pin, Ok(image)));
                        }
                        Action::Save => {
                            view.set_busy(true);
                            let target = SaveTarget::from_config(
                                &self.config,
                                &self.paths.screenshot_default(self.identity),
                            );
                            if let Err(error) = thread::Builder::new()
                                .name("clippy-longshot-save".into())
                                .spawn(move || {
                                    let result = capture::save_png(&image, &target).map(|path| {
                                        crate::locale::message("Saved to {0}", &[&path.display()])
                                    });
                                    send(Message::Exported(id, result));
                                })
                            {
                                send(Message::Exported(id, Err(error.into())));
                            }
                        }
                        _ => unreachable!("其他长截图动作已处理"),
                    }
                    return;
                }
                view.set_busy(true);
                let command = match action {
                    Action::Undo => Command::Undo,
                    Action::Copy => Command::Export(ExportImage::Copy),
                    Action::Pin => Command::Export(ExportImage::Pin),
                    Action::Save => Command::Save(SaveTarget::from_config(
                        &self.config,
                        &self.paths.screenshot_default(self.identity),
                    )),
                    _ => unreachable!("其他长截图动作已处理"),
                };
                if view.commands.try_send(command).is_err() {
                    send(Message::Failed(
                        id,
                        anyhow!(tr("Capture session closed").to_owned()),
                    ));
                }
            }
            Message::Feedback(id, feedback) if id == view.id => {
                view.tracking_state = feedback.state;
                view.set_busy(false);
                if let Some(preview_image) = feedback.preview {
                    if let Some(preview) = &view.preview {
                        preview.set_preview(editor::to_slint(&preview_image));
                    }
                }
                if let Some(preview) = &view.preview {
                    preview.set_width_px(feedback.width as i32);
                    preview.set_height_px(feedback.height as i32);
                }
                if let Some(hud) = &view.hud {
                    hud.set_frame_count(feedback.frames as i32);
                    hud.set_width_px(feedback.width as i32);
                    hud.set_height_px(feedback.height as i32);
                    hud.set_can_undo(feedback.can_undo);
                }
                if let Some(notice) = feedback.notice {
                    view.set_notice(notice);
                }
                view.sync_visual_state();
            }
            Message::Finish(id, result) if id == view.id => match result {
                Ok(image) => match self.open_viewer(image.clone()) {
                    Ok(()) => {
                        self.longshot.take();
                        self.tray.set_scrolling(false);
                        self.set_busy(false);
                        self.schedule_idle_reclaim();
                    }
                    Err(error) => {
                        let keep_hud = self.longshot.as_ref().is_some_and(|view| {
                            view.hud.is_some()
                                && view.placement.is_some_and(|place| place.can_expand)
                        });
                        if keep_hud {
                            if let Some(view) = self.longshot.as_mut() {
                                // 工作线程在 Finish 时已退出，保留成图以便用户在 HUD 内重试或另存/复制/贴图，避免僵尸通道。
                                view.finished_image = Some(image);
                                if let Some(hud) = &view.hud {
                                    hud.set_can_undo(false);
                                }
                                view.set_busy(false);
                                view.set_notice(format!("{error:#}"));
                            }
                        } else {
                            self.longshot.take();
                            self.tray.set_scrolling(false);
                            self.capture_error(error);
                        }
                    }
                },
                Err(error) => {
                    self.longshot.take();
                    self.tray.set_scrolling(false);
                    self.capture_error(error);
                }
            },
            Message::Export(id, destination, result) if id == view.id => {
                let result = result.and_then(|image| {
                    let image = Arc::new(image);
                    match destination {
                        ExportImage::Copy => {
                            self.clipboard.submit(clipboard::Request::WriteImage {
                                image,
                                finish: Box::new(move |result| {
                                    send(Message::Exported(
                                        id,
                                        result.map(|()| tr("Image copied").to_owned()),
                                    ));
                                }),
                            })
                        }
                        ExportImage::Pin => self.pins.create(
                            pins::PinRequest::Longshot(id),
                            Editor::new(image.clone()).snapshot(),
                            image,
                            self.storage.client(),
                        ),
                    }
                });
                if let Err(error) = result {
                    send(Message::Exported(id, Err(error)));
                }
            }
            Message::Exported(id, result) if id == view.id => {
                view.set_busy(false);
                view.set_notice(result.unwrap_or_else(|error| format!("{error:#}")));
            }
            Message::Failed(id, error) if id == view.id => {
                self.longshot.take();
                self.tray.set_scrolling(false);
                self.capture_error(error);
            }
            _ => {}
        }
    }
}
