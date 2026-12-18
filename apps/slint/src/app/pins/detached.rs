use super::super::editor;
use super::layout::{detached_adjustments_rect, detached_edit_bar_rect, LogicalRect};
#[cfg(target_os = "linux")]
use super::layout::{pick_monitor_for_rect, DETACHED_EDIT_BAR_W};
#[cfg(target_os = "linux")]
use super::{current_monitor_logical_size, pin_window_title};
use super::{edit_inline_sync, send, Action, Message, View};
use crate::{ClippyTheme, PinAdjustmentsWindow, PinEditBarWindow, PinnedWindow};
use anyhow::Result;
use clippy_capture::editor::Adjustments;
use slint::winit_030::{winit::window::WindowLevel, WinitWindowAccessor};
#[cfg(target_os = "macos")]
use slint::LogicalPosition as SlintLogicalPosition;
#[cfg(not(target_os = "macos"))]
use slint::PhysicalPosition as SlintPhysicalPosition;
use slint::{CloseRequestResponse, ComponentHandle, LogicalSize, Timer};
#[cfg(not(target_os = "linux"))]
use std::marker::PhantomData;
use std::time::Duration;
#[cfg(target_os = "linux")]
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    thread,
};

pub(super) const AUX_SLOT_EDIT_BAR: u8 = 0;
pub(super) const AUX_SLOT_ADJUSTMENTS: u8 = 1;
pub(super) const ENSURE_EDIT_BAR_DELAYS_MS: &[u64] = &[10, 20, 40, 80, 150, 250];
pub(super) const WAYLAND_REPOSITION_DEBOUNCE: Duration = Duration::from_millis(24);

#[cfg(target_os = "linux")]
pub(super) type AuxPlacementGenerations = HashMap<(i64, u8), u64>;

#[derive(Clone, Default)]
pub(super) struct AuxPlacementTrackers {
    #[cfg(target_os = "linux")]
    map: Arc<Mutex<AuxPlacementGenerations>>,
    #[cfg(not(target_os = "linux"))]
    _phantom: PhantomData<()>,
}

impl AuxPlacementTrackers {
    pub(super) fn clear_pin(
        &self,
        #[cfg_attr(not(target_os = "linux"), allow(unused_variables))] id: i64,
    ) {
        #[cfg(target_os = "linux")]
        if let Ok(mut map) = self.map.lock() {
            map.remove(&(id, AUX_SLOT_EDIT_BAR));
            map.remove(&(id, AUX_SLOT_ADJUSTMENTS));
        }
    }

    pub(super) fn clear_slot(
        &self,
        #[cfg_attr(not(target_os = "linux"), allow(unused_variables))] id: i64,
        #[cfg_attr(not(target_os = "linux"), allow(unused_variables))] slot: u8,
    ) {
        #[cfg(target_os = "linux")]
        if let Ok(mut map) = self.map.lock() {
            map.remove(&(id, slot));
        }
    }

    #[cfg(target_os = "linux")]
    fn bump(&self, id: i64, slot: u8) -> u64 {
        bump_generation_map(&self.map, (id, slot))
    }
}

#[derive(Clone, Copy)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) enum WaylandMove {
    Keep,
    Absolute((i32, i32)),
    Delta((i32, i32)),
}

#[derive(Clone, Copy)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) enum WaylandPlaceTiming {
    Immediate,
    PreRegistered,
    Update,
}

pub(super) enum DetachedAnchor {
    #[cfg(target_os = "linux")]
    Wayland {
        pin: LogicalRect,
        monitor: LogicalRect,
    },
    Native {
        pin: LogicalRect,
        monitor: LogicalRect,
        #[cfg_attr(target_os = "macos", allow(dead_code))]
        origin_phys: (i32, i32),
        scale: f64,
    },
}

impl DetachedAnchor {
    pub(super) fn pin(&self) -> LogicalRect {
        match self {
            #[cfg(target_os = "linux")]
            Self::Wayland { pin, .. } => *pin,
            Self::Native { pin, .. } => *pin,
        }
    }

    pub(super) fn monitor(&self) -> LogicalRect {
        match self {
            #[cfg(target_os = "linux")]
            Self::Wayland { monitor, .. } => *monitor,
            Self::Native { monitor, .. } => *monitor,
        }
    }
}

pub(super) fn pin_edit_bar_title(id: i64) -> String {
    format!("Clippy Pin Edit #{id}")
}

pub(super) fn pin_adjustments_title(id: i64) -> String {
    format!("Clippy Pin Adjust #{id}")
}

pub(super) fn schedule_ensure_edit_bar(id: i64, generation: u64, attempt: usize) {
    let delay = ENSURE_EDIT_BAR_DELAYS_MS
        .get(attempt)
        .copied()
        .unwrap_or(250);
    Timer::single_shot(Duration::from_millis(delay), move || {
        send(Message::View(
            id,
            Action::EnsureEditBar(generation, attempt),
        ));
    });
}

#[cfg(target_os = "linux")]
pub(super) fn bump_generation_map<K: Eq + std::hash::Hash + Copy>(
    generations: &Arc<Mutex<HashMap<K, u64>>>,
    key: K,
) -> u64 {
    let mut map = generations
        .lock()
        .expect("placement generation lock poisoned");
    let entry = map.entry(key).or_insert(0);
    *entry += 1;
    *entry
}

#[cfg(target_os = "linux")]
pub(super) fn spawn_gnome_placement_worker<K, F>(
    generations: &Arc<Mutex<HashMap<K, u64>>>,
    key: K,
    generation: u64,
    marker: String,
    above: bool,
    timing: WaylandPlaceTiming,
    resolve_position: F,
) where
    K: Eq + std::hash::Hash + Copy + Send + 'static,
    F: FnOnce() -> Option<(i32, i32)> + Send + 'static,
{
    let generations = generations.clone();
    let is_current = move || {
        generations
            .lock()
            .ok()
            .is_some_and(|map| map.get(&key).copied() == Some(generation))
    };
    let _ = thread::Builder::new()
        .name("clippy-pin-place".into())
        .spawn(move || {
            let pid = std::process::id();
            let position = resolve_position();
            let delays: &[u64] = match timing {
                WaylandPlaceTiming::PreRegistered => &[120],
                WaylandPlaceTiming::Immediate => &[0, 30, 60, 100, 160, 260, 420],
                WaylandPlaceTiming::Update => &[0, 40, 120],
            };
            let mut placed = false;
            for &delay_ms in delays {
                if delay_ms > 0 {
                    thread::sleep(Duration::from_millis(delay_ms));
                }
                if !is_current() {
                    return;
                }
                if matches!(
                    clippy_platform::gnome_extension::place_window(pid, &marker, position, above),
                    Ok(true)
                ) {
                    placed = true;
                    break;
                }
            }
            // 初次映射后 Mutter 可能短暂重置层级，成功后再补确认一次。
            if placed && matches!(timing, WaylandPlaceTiming::Immediate) {
                thread::sleep(Duration::from_millis(120));
                if is_current() {
                    let _ = clippy_platform::gnome_extension::place_window(
                        pid, &marker, position, above,
                    );
                }
            }
        });
}

pub(super) fn detached_mode_supported() -> bool {
    #[cfg(target_os = "linux")]
    if clippy_platform::session::is_wayland() {
        return clippy_platform::session::is_gnome()
            && clippy_platform::gnome_extension::running_version().is_some();
    }
    true
}

fn window_has_adjustments(window: &PinnedWindow) -> bool {
    window.get_grayscale_value()
        || window.get_brightness_value().abs() > 0.5
        || window.get_contrast_value().abs() > 0.5
        || window.get_saturation_value().abs() > 0.5
        || window.get_corner_value() > 0.5
        || window.get_watermark_mode() > 0
}

pub(super) fn sync_edit_bar(window: &PinnedWindow, bar: &PinEditBarWindow) {
    bar.set_above(window.get_above());
    bar.set_tools(window.get_tools());
    bar.set_selected_tool(window.get_selected_tool());
    bar.set_selected_color(window.get_selected_color());
    bar.set_stroke_value(window.get_stroke_value());
    bar.set_text_capsule(window.get_text_capsule());
    bar.set_next_step_number(window.get_next_step_number());
    bar.set_can_undo(window.get_can_undo());
    bar.set_can_redo(window.get_can_redo());
    bar.set_has_selection(window.get_selected_object().active);
    bar.set_has_adjustments(window_has_adjustments(window));
    bar.set_show_adjustments(window.get_show_adjustments());
    bar.set_copied_feedback(window.get_copied_feedback());
    bar.set_busy(window.get_busy());
}

pub(super) fn sync_adjustments_window(window: &PinnedWindow, adj: &PinAdjustmentsWindow) {
    adj.set_above(window.get_above());
    adj.set_grayscale_value(window.get_grayscale_value());
    adj.set_brightness_value(window.get_brightness_value());
    adj.set_contrast_value(window.get_contrast_value());
    adj.set_saturation_value(window.get_saturation_value());
    adj.set_corner_value(window.get_corner_value());
    adj.set_watermark_mode(window.get_watermark_mode());
    let wm_text = window.get_watermark_text();
    if adj.get_watermark_text() != wm_text {
        adj.set_watermark_text(wm_text);
    }
    adj.set_watermark_include_date(window.get_watermark_include_date());
    adj.set_watermark_opacity(window.get_watermark_opacity());
    adj.set_busy(window.get_busy());
}

pub(super) fn sync_view_aux_windows(view: &View) {
    if let Some(bar) = &view.edit_bar {
        sync_edit_bar(&view.window, bar);
    }
    if let Some(adj) = &view.adjustments_window {
        sync_adjustments_window(&view.window, adj);
    }
}

pub(super) fn resolve_detached_anchor(
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))] id: i64,
    window: &PinnedWindow,
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))] known_wayland: Option<(
        i32,
        i32,
        f64,
        f64,
    )>,
    size_override: Option<(f64, f64)>,
) -> Option<DetachedAnchor> {
    #[cfg(target_os = "linux")]
    if clippy_platform::session::is_wayland() {
        if !clippy_platform::session::is_gnome() {
            return None;
        }
        let pid = std::process::id();
        let live = clippy_platform::gnome_extension::window_rect(pid, &pin_window_title(id))
            .ok()
            .flatten()
            .filter(|(_, _, w, h)| *w > 0 && *h > 0);
        let pin = if let Some((x, y, w, h)) = live {
            let (width, height) = size_override.unwrap_or((f64::from(w), f64::from(h)));
            LogicalRect {
                x: f64::from(x),
                y: f64::from(y),
                width: width.max(1.0),
                height: height.max(1.0),
            }
        } else if let Some((x, y, width, height)) = known_wayland {
            LogicalRect {
                x: f64::from(x),
                y: f64::from(y),
                width: width.max(1.0),
                height: height.max(1.0),
            }
        } else {
            return None;
        };
        let mut monitors: Vec<LogicalRect> = clippy_platform::capture::wayland_logical_monitors()
            .into_iter()
            .filter(|item| item.width > 0 && item.height > 0)
            .map(|item| LogicalRect {
                x: f64::from(item.x),
                y: f64::from(item.y),
                width: f64::from(item.width),
                height: f64::from(item.height),
            })
            .collect();
        if monitors.is_empty() {
            if let Some((w, h)) = current_monitor_logical_size(window) {
                monitors.push(LogicalRect {
                    x: 0.0,
                    y: 0.0,
                    width: w,
                    height: h,
                });
            }
        }
        let monitor = pick_monitor_for_rect(pin, &monitors)?;
        return Some(DetachedAnchor::Wayland { pin, monitor });
    }

    let win_scale = f64::from(window.window().scale_factor()).max(0.5);
    window
        .window()
        .with_winit_window(|native| {
            let pos = native.outer_position().ok()?;
            let monitor = native
                .current_monitor()
                .or_else(|| native.primary_monitor())
                .or_else(|| native.available_monitors().next())?;
            let msize = monitor.size();
            if msize.width == 0 || msize.height == 0 {
                return None;
            }
            let inner = native.inner_size();
            #[cfg(target_os = "macos")]
            {
                let mfactor = monitor.scale_factor().max(0.5);
                let mon_pos = monitor.position().to_logical::<f64>(mfactor);
                let mon_size = msize.to_logical::<f64>(mfactor);
                let pin_pos = pos.to_logical::<f64>(mfactor);
                let inner_logical = inner.to_logical::<f64>(win_scale);
                let (width, height) =
                    size_override.unwrap_or((inner_logical.width, inner_logical.height));
                Some(DetachedAnchor::Native {
                    pin: LogicalRect {
                        x: pin_pos.x,
                        y: pin_pos.y,
                        width: width.max(1.0),
                        height: height.max(1.0),
                    },
                    monitor: LogicalRect {
                        x: mon_pos.x,
                        y: mon_pos.y,
                        width: mon_size.width,
                        height: mon_size.height,
                    },
                    origin_phys: (0, 0),
                    scale: mfactor,
                })
            }
            #[cfg(not(target_os = "macos"))]
            {
                let mpos = monitor.position();
                let (width, height) = size_override.unwrap_or((
                    f64::from(inner.width) / win_scale,
                    f64::from(inner.height) / win_scale,
                ));
                Some(DetachedAnchor::Native {
                    pin: LogicalRect {
                        x: f64::from(pos.x - mpos.x) / win_scale,
                        y: f64::from(pos.y - mpos.y) / win_scale,
                        width: width.max(1.0),
                        height: height.max(1.0),
                    },
                    monitor: LogicalRect {
                        x: 0.0,
                        y: 0.0,
                        width: f64::from(msize.width) / win_scale,
                        height: f64::from(msize.height) / win_scale,
                    },
                    origin_phys: (mpos.x, mpos.y),
                    scale: win_scale,
                })
            }
        })
        .flatten()
}

fn resolve_live_bar_rect(
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))] id: i64,
    bar: &PinEditBarWindow,
    anchor: &DetachedAnchor,
) -> LogicalRect {
    match anchor {
        #[cfg(target_os = "linux")]
        DetachedAnchor::Wayland { pin, monitor } => {
            if let Ok(Some((bx, by, bw, bh))) = clippy_platform::gnome_extension::window_rect(
                std::process::id(),
                &pin_edit_bar_title(id),
            ) {
                if bw > 0 && bh > 0 {
                    return LogicalRect {
                        x: f64::from(bx),
                        y: f64::from(by),
                        width: DETACHED_EDIT_BAR_W.min(f64::from(bw)).max(1.0),
                        height: f64::from(bh).max(1.0),
                    };
                }
            }
            detached_edit_bar_rect(*pin, *monitor)
        }
        DetachedAnchor::Native {
            pin,
            monitor,
            origin_phys,
            scale,
        } => {
            #[cfg(target_os = "macos")]
            let live = {
                let _ = origin_phys;
                bar.window().with_winit_window(|native| {
                    let pos = native.outer_position().ok()?.to_logical::<f64>(*scale);
                    let inner = native.inner_size();
                    if inner.width == 0 || inner.height == 0 {
                        return None;
                    }
                    let logical =
                        inner.to_logical::<f64>(f64::from(bar.window().scale_factor()).max(0.5));
                    Some(LogicalRect {
                        x: pos.x,
                        y: pos.y,
                        width: logical.width.max(1.0),
                        height: logical.height.max(1.0),
                    })
                })
            };
            #[cfg(not(target_os = "macos"))]
            let live = bar.window().with_winit_window(|native| {
                let pos = native.outer_position().ok()?;
                let inner = native.inner_size();
                if inner.width == 0 || inner.height == 0 {
                    return None;
                }
                Some(LogicalRect {
                    x: f64::from(pos.x - origin_phys.0) / *scale,
                    y: f64::from(pos.y - origin_phys.1) / *scale,
                    width: (f64::from(inner.width) / *scale).max(1.0),
                    height: (f64::from(inner.height) / *scale).max(1.0),
                })
            });
            live.flatten()
                .unwrap_or_else(|| detached_edit_bar_rect(*pin, *monitor))
        }
    }
}

fn configure_aux_native_window(aux: &slint::Window, above: bool) {
    aux.with_winit_window(|native| {
        native.set_window_level(if above {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        });
        native.set_resizable(false);
    });
}

fn apply_aux_native_geometry(aux: &slint::Window, rect: LogicalRect, anchor: &DetachedAnchor) {
    let target_w = rect.width.round().max(1.0);
    let target_h = rect.height.round().max(1.0);
    let needs_resize = aux
        .with_winit_window(|native| {
            let factor = f64::from(aux.scale_factor()).max(0.5);
            let cur = native.inner_size().to_logical::<f64>(factor);
            (cur.width - target_w).abs() >= 1.5 || (cur.height - target_h).abs() >= 1.5
        })
        .unwrap_or(true);
    if needs_resize {
        aux.set_size(LogicalSize::new(target_w as f32, target_h as f32));
    }

    match anchor {
        #[cfg(target_os = "linux")]
        DetachedAnchor::Wayland { .. } => {}
        DetachedAnchor::Native {
            origin_phys, scale, ..
        } => {
            #[cfg(target_os = "macos")]
            {
                let _ = (origin_phys, scale);
                aux.set_position(SlintLogicalPosition::new(rect.x as f32, rect.y as f32));
            }
            #[cfg(not(target_os = "macos"))]
            {
                let px = origin_phys.0 + (rect.x * *scale).round() as i32;
                let py = origin_phys.1 + (rect.y * *scale).round() as i32;
                let needs_move = aux
                    .with_winit_window(|native| {
                        native
                            .outer_position()
                            .map(|cur| (cur.x - px).abs() > 1 || (cur.y - py).abs() > 1)
                            .unwrap_or(true)
                    })
                    .unwrap_or(true);
                if needs_move {
                    aux.set_position(SlintPhysicalPosition::new(px, py));
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn place_aux_window(
    trackers: &AuxPlacementTrackers,
    id: i64,
    slot: u8,
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))] marker: String,
    aux: &slint::Window,
    rect: LogicalRect,
    anchor: &DetachedAnchor,
    above: bool,
    initial_show: bool,
) -> Result<()> {
    apply_aux_native_geometry(aux, rect, anchor);

    #[cfg(target_os = "linux")]
    if matches!(anchor, DetachedAnchor::Wayland { .. }) {
        let pos = Some((rect.x.round() as i32, rect.y.round() as i32));
        let pid = std::process::id();
        let pre_registered = if initial_show {
            clippy_platform::gnome_extension::prepare_window_placement(pid, &marker, pos, above)
                .unwrap_or(false)
        } else {
            false
        };
        if initial_show {
            aux.show()?;
        }
        configure_aux_native_window(aux, above);
        let generation = trackers.bump(id, slot);
        let timing = if initial_show {
            if pre_registered {
                WaylandPlaceTiming::PreRegistered
            } else {
                WaylandPlaceTiming::Immediate
            }
        } else {
            WaylandPlaceTiming::Update
        };
        spawn_gnome_placement_worker(
            &trackers.map,
            (id, slot),
            generation,
            marker,
            above,
            timing,
            move || pos,
        );
        return Ok(());
    }

    let _ = (trackers, id, slot);
    if initial_show {
        aux.show()?;
        apply_aux_native_geometry(aux, rect, anchor);
    }
    configure_aux_native_window(aux, above);
    Ok(())
}

fn create_edit_bar_window(id: i64, window: &PinnedWindow, theme: i32) -> Result<PinEditBarWindow> {
    let bar = PinEditBarWindow::new()?;
    bar.global::<ClippyTheme>().set_index(theme);
    bar.set_window_title(pin_edit_bar_title(id).into());
    sync_edit_bar(window, &bar);

    bar.on_select_tool(move |tool| {
        super::super::use_app(|app| {
            let Some(view) = app.pins.views.get_mut(&id) else {
                return;
            };
            if !view.window.get_editing() {
                return;
            }
            view.window.set_selected_tool(tool);
            view.window.invoke_cancel_inline_text();
            if let Some(inline) = view.editor.as_mut() {
                if inline.canvas.tool_changed(tool as usize) {
                    view.window.set_selected_object(crate::CanvasBox::default());
                }
            }
            sync_view_aux_windows(view);
        });
    });
    bar.on_color_changed(move |color| {
        super::super::use_app(|app| {
            if let Some(view) = app.pins.views.get(&id) {
                view.window.set_selected_color(color);
            }
        });
    });
    bar.on_stroke_changed(move |stroke| {
        super::super::use_app(|app| {
            if let Some(view) = app.pins.views.get(&id) {
                view.window.set_stroke_value(stroke);
            }
        });
    });
    bar.on_text_capsule_changed(move |capsule| {
        super::super::use_app(|app| {
            if let Some(view) = app.pins.views.get(&id) {
                view.window.set_text_capsule(capsule);
            }
        });
    });
    bar.on_undo(move || send(Message::View(id, Action::Undo)));
    bar.on_redo(move || send(Message::View(id, Action::Redo)));
    bar.on_delete_selected(move || send(Message::View(id, Action::DeleteSelected)));
    bar.on_toggle_adjustments(move || send(Message::View(id, Action::ToggleAdjustments)));
    bar.on_reset_step(move || {
        edit_inline_sync(id, |view, inline| {
            inline.canvas.reset_step_counter();
            view.window
                .set_next_step_number(inline.canvas.next_step_number());
        });
    });
    bar.on_copy_pin(move || send(Message::View(id, Action::Copy)));
    bar.on_save_pin(move || send(Message::View(id, Action::Save)));
    bar.on_done_action(move || send(Message::View(id, Action::ToggleEdit)));
    bar.window().on_close_requested(move || {
        send(Message::View(id, Action::ToggleEdit));
        CloseRequestResponse::KeepWindowShown
    });
    Ok(bar)
}

fn create_adjustments_window(
    id: i64,
    window: &PinnedWindow,
    theme: i32,
) -> Result<PinAdjustmentsWindow> {
    let adj = PinAdjustmentsWindow::new()?;
    adj.global::<ClippyTheme>().set_index(theme);
    adj.set_window_title(pin_adjustments_title(id).into());
    sync_adjustments_window(window, &adj);

    adj.on_adjustments(
        move |grayscale,
              brightness,
              contrast,
              saturation,
              corner_radius,
              watermark_mode,
              watermark_text,
              watermark_include_date,
              watermark_opacity| {
            send(Message::View(
                id,
                Action::Adjust(Adjustments {
                    grayscale,
                    brightness,
                    contrast,
                    saturation,
                    corner_radius,
                    watermark: editor::watermark_from_ui(
                        watermark_mode,
                        watermark_text.as_str(),
                        watermark_include_date,
                        watermark_opacity,
                    ),
                }),
            ))
        },
    );
    adj.on_close_panel(move || send(Message::View(id, Action::ToggleAdjustments)));
    adj.window().on_close_requested(move || {
        send(Message::View(id, Action::ToggleAdjustments));
        CloseRequestResponse::KeepWindowShown
    });
    Ok(adj)
}

pub(super) fn open_edit_bar_at(
    trackers: &AuxPlacementTrackers,
    id: i64,
    window: &PinnedWindow,
    theme: i32,
    anchor: &DetachedAnchor,
) -> Result<PinEditBarWindow> {
    let bar = create_edit_bar_window(id, window, theme)?;
    let bar_rect = detached_edit_bar_rect(anchor.pin(), anchor.monitor());
    place_aux_window(
        trackers,
        id,
        AUX_SLOT_EDIT_BAR,
        pin_edit_bar_title(id),
        bar.window(),
        bar_rect,
        anchor,
        window.get_above(),
        true,
    )?;
    Ok(bar)
}

pub(super) fn open_adjustments_at(
    trackers: &AuxPlacementTrackers,
    id: i64,
    window: &PinnedWindow,
    bar: &PinEditBarWindow,
    theme: i32,
    anchor: &DetachedAnchor,
) -> Result<PinAdjustmentsWindow> {
    let adj = create_adjustments_window(id, window, theme)?;
    let bar_rect = resolve_live_bar_rect(id, bar, anchor);
    let adj_rect = detached_adjustments_rect(
        bar_rect,
        anchor.pin(),
        anchor.monitor(),
        window.get_watermark_mode() > 0,
    );
    place_aux_window(
        trackers,
        id,
        AUX_SLOT_ADJUSTMENTS,
        pin_adjustments_title(id),
        adj.window(),
        adj_rect,
        anchor,
        window.get_above(),
        true,
    )?;
    Ok(adj)
}

pub(super) fn reposition_aux_windows(
    trackers: &AuxPlacementTrackers,
    id: i64,
    view: &View,
    known_wayland: Option<(i32, i32, f64, f64)>,
    size_override: Option<(f64, f64)>,
) {
    let Some(bar) = &view.edit_bar else {
        return;
    };
    let Some(anchor) = resolve_detached_anchor(id, &view.window, known_wayland, size_override)
    else {
        return;
    };
    let above = view.window.get_above();
    let bar_rect = detached_edit_bar_rect(anchor.pin(), anchor.monitor());
    let _ = place_aux_window(
        trackers,
        id,
        AUX_SLOT_EDIT_BAR,
        pin_edit_bar_title(id),
        bar.window(),
        bar_rect,
        &anchor,
        above,
        false,
    );
    if let Some(adj) = &view.adjustments_window {
        let adj_rect = detached_adjustments_rect(
            bar_rect,
            anchor.pin(),
            anchor.monitor(),
            view.window.get_watermark_mode() > 0,
        );
        let _ = place_aux_window(
            trackers,
            id,
            AUX_SLOT_ADJUSTMENTS,
            pin_adjustments_title(id),
            adj.window(),
            adj_rect,
            &anchor,
            above,
            false,
        );
    }
}

pub(super) fn apply_aux_above_level(trackers: &AuxPlacementTrackers, id: i64, view: &View) {
    let above = view.window.get_above();
    sync_view_aux_windows(view);
    let slots = [
        (
            AUX_SLOT_EDIT_BAR,
            pin_edit_bar_title(id),
            view.edit_bar.as_ref().map(|bar| bar.window()),
        ),
        (
            AUX_SLOT_ADJUSTMENTS,
            pin_adjustments_title(id),
            view.adjustments_window.as_ref().map(|adj| adj.window()),
        ),
    ];
    for (slot, marker, window_opt) in slots {
        let Some(aux) = window_opt else {
            continue;
        };
        configure_aux_native_window(aux, above);
        #[cfg(target_os = "linux")]
        if clippy_platform::session::is_gnome() && clippy_platform::session::is_wayland() {
            let generation = trackers.bump(id, slot);
            spawn_gnome_placement_worker(
                &trackers.map,
                (id, slot),
                generation,
                marker,
                above,
                WaylandPlaceTiming::Update,
                || None,
            );
        }
        #[cfg(not(target_os = "linux"))]
        let _ = (trackers, slot, marker);
    }
}

pub(super) fn raise_or_reposition_aux_windows(
    trackers: &AuxPlacementTrackers,
    id: i64,
    view: &View,
) {
    if let Some(bar) = &view.edit_bar {
        let _ = bar.show();
    }
    if let Some(adj) = &view.adjustments_window {
        let _ = adj.show();
    }
    reposition_aux_windows(trackers, id, view, None, None);
}
