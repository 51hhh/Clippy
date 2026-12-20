use super::{editor, pins::PinOrigin, post, vision, Event};
use crate::{
    locale::{message, tr},
    CanvasBox, CaptureAnnotation, CaptureMark, CaptureMosaic, CapturePoint, CaptureTool,
    CaptureWindow, CaptureWindowTarget, ClippyTheme,
};
use anyhow::{Context, Result};
use clippy_capture::{
    annotation::{Bounds, History, ObjectDrag, Point, Shape},
    corner_detect::{decontaminate_window_corners, detect_window_corner_radius},
    editor::{Adjustments, DocumentWatermark, Editor, ImageProject, Tool, WatermarkMode},
    project::MAX_TEXT_BYTES,
    redact::{detect_sensitive_regions, RedactOcrLine},
    region_detect::{detect_visual_regions, DetectedRegion},
    render_v2::{mosaic_preview, DEFAULT_MOSAIC_CELL, MAX_EFFECT_WORK_PIXELS, MAX_RENDERER_PIXELS},
};
use clippy_core::image_output::{filename_candidates, SaveTarget};
use clippy_platform::capture::{
    self,
    desktop::{Composition, DesktopSelection, Frame, OutputGeometry},
    window_pick, CaptureOutput, DesktopRect, FrozenCapture, FrozenOutput, FrozenPixels, Region,
    RegionCancellation,
};
use clippy_platform::shortcuts::CaptureHandoff;
use clippy_storage::StoredPinPlacement;
use clippy_vision::NativeOcr;
use image::{
    codecs::png::{CompressionType, FilterType, PngEncoder},
    ExtendedColorType, ImageBuffer, ImageEncoder, RgbaImage,
};
use slint::winit_030::{
    invoke_from_active_event_loop,
    winit::{
        event::WindowEvent,
        event_loop::ActiveEventLoop,
        monitor::MonitorHandle,
        window::{Fullscreen, WindowAttributes, WindowId, WindowLevel},
    },
    EventResult, WinitWindowAccessor,
};
use slint::{
    CloseRequestResponse, ComponentHandle, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel,
};
#[cfg(target_os = "macos")]
use slint::{LogicalPosition, LogicalSize};
#[cfg(not(target_os = "macos"))]
use slint::{PhysicalPosition, PhysicalSize};
use std::{
    cell::{Cell, RefCell},
    fmt::Write as _,
    fs, io,
    path::PathBuf,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

mod desktop;
mod scan;

use super::clipboard;

pub(super) use scan::Message as ScanMessage;

pub(super) struct Selection {
    views: Vec<View>,
    started: Instant,
    scan: Rc<scan::Overlay>,
}

impl Selection {
    pub(super) fn clipboard_origin(&self, worker: &clipboard::Worker) -> clipboard::Origin {
        self.views
            .iter()
            .map(|view| worker.origin(view.window.window()))
            .find(|origin| origin.is_foreground())
            .unwrap_or_default()
    }

    pub(super) fn install_window_targets(
        &self,
        started: Instant,
        result: Result<Vec<Vec<window_pick::WindowTarget>>>,
        diagnostics: bool,
    ) {
        if self.started != started {
            return;
        }
        let targets = match result {
            Ok(targets) => targets,
            Err(error) => {
                if diagnostics {
                    eprintln!("capture_windows unavailable: {error}");
                }
                return;
            }
        };
        if diagnostics {
            eprintln!(
                "capture_windows candidates={} elapsed_ms={:.1}",
                targets.iter().map(Vec::len).sum::<usize>(),
                started.elapsed().as_secs_f64() * 1000.0,
            );
        }
        for (view, targets) in self.views.iter().zip(targets) {
            let targets: Vec<_> = targets
                .into_iter()
                .map(|target| {
                    let [left, top, right, bottom] = target.pixels.map(|edge| edge as i32);
                    CaptureWindowTarget {
                        left,
                        top,
                        right,
                        bottom,
                        title: target.title.into(),
                    }
                })
                .collect();
            view.window
                .set_window_targets(ModelRc::new(VecModel::from(targets)));
        }
    }
}

struct View {
    window: CaptureWindow,
    frame: OverlayFrame,
}

struct OverlayFrame {
    pixels: SharedPixelBuffer<Rgba8Pixel>,
    output: Option<CaptureOutput>,
}

impl OverlayFrame {
    fn output(&self) -> &CaptureOutput {
        self.output.as_ref().expect("框选中的冻结帧持有显示器")
    }

    fn geometry(&self) -> DesktopRect {
        self.output().geometry()
    }

    fn output_geometry(&self) -> OutputGeometry {
        OutputGeometry {
            desktop: self.geometry(),
            pixels: self.output().size(),
        }
    }
}

impl From<FrozenOutput> for OverlayFrame {
    fn from(FrozenOutput { output, pixels }: FrozenOutput) -> Self {
        Self {
            pixels: overlay_pixels(pixels),
            output: Some(output),
        }
    }
}

fn overlay_pixels(pixels: FrozenPixels) -> SharedPixelBuffer<Rgba8Pixel> {
    // 转成 Slint 缓冲后释放采集帧，预览和裁剪共同持有同一份像素。
    SharedPixelBuffer::clone_from_slice(&pixels.rgba, pixels.width, pixels.height)
}

pub(super) enum StillDestination {
    Clipboard(clipboard::Origin),
    File(SaveTarget),
    Editor,
    Pin,
    Recognize,
    Formula,
}

pub(super) enum Destination {
    Still(StillDestination),
    Longshot,
    Record,
}

pub(super) enum Output {
    Started,
    Closing(Box<PendingOutput>),
    Clipboard(ClipboardViews),
}

pub(super) struct ClipboardViews {
    _views: Vec<View>,
}

impl ClipboardViews {
    fn hold(views: Vec<View>) -> Self {
        // 保留框选时获得焦点的原生窗口，异步编码期间先撤掉可见内容。
        for view in &views {
            view.window.set_blank(true);
            view.window
                .window()
                .with_winit_window(|native| native.request_redraw());
        }
        Self { _views: views }
    }
}

pub(super) enum Area {
    Display { index: usize, bounds: [f32; 4] },
    Desktop(Composition),
}

pub(super) type EditedCapture = (Arc<RgbaImage>, ImageProject);

pub(super) struct PendingOutput {
    pub window_id: WindowId,
    started: Instant,
    clearing_overlay: Option<View>,
    job: OutputJob,
}

impl PendingOutput {
    pub fn is_clearing(&self, started: Instant) -> bool {
        self.started == started && self.clearing_overlay.is_some()
    }

    pub fn overlay_cleared(&mut self, started: Instant) {
        if self.is_clearing(started) {
            self.clearing_overlay.take();
        }
    }

    pub fn start(mut self, closed: Instant) -> Result<()> {
        anyhow::ensure!(
            self.clearing_overlay.is_none(),
            "The capture overlay closed before its transparent frame"
        );
        self.job
            .region
            .as_mut()
            .expect("Portal 续采需要选区")
            .overlay_closed(closed)?;
        self.job.start()?;
        Ok(())
    }
}

struct OutputJob {
    region: Option<Region>,
    bounds: [f32; 4],
    marks: Vec<OutputMark>,
    corner_radius: f32,
    decontaminate_corners: bool,
    watermark: DocumentWatermark,
    pin_origin: Option<PinOrigin>,
    pixels: SharedPixelBuffer<Rgba8Pixel>,
    destination: Destination,
}

struct OutputMark {
    geometry: CaptureMark,
    points: Vec<[f32; 2]>,
    text: String,
}

impl From<CaptureAnnotation> for OutputMark {
    fn from(mark: CaptureAnnotation) -> Self {
        Self {
            geometry: mark.geometry,
            points: mark.points.iter().map(|point| [point.x, point.y]).collect(),
            text: mark.text.to_string(),
        }
    }
}

#[derive(Default)]
struct PenStroke {
    points: Vec<CapturePoint>,
    path: String,
}

impl PenStroke {
    fn sample(&mut self, point: CapturePoint, width: f32, height: f32) -> bool {
        if self.points.len() == editor::MAX_STROKE_POINTS || self.points.last() == Some(&point) {
            return false;
        }
        let command = if self.points.is_empty() { 'M' } else { 'L' };
        write!(
            self.path,
            "{command}{:.2} {:.2} ",
            point.x * width,
            point.y * height
        )
        .expect("写入 String 无 I/O");
        self.points.push(point);
        true
    }
}

pub(super) struct CaptureWindowEvents;

impl slint::winit_030::CustomApplicationHandler for CaptureWindowEvents {
    fn window_event(
        &mut self,
        _: &ActiveEventLoop,
        id: WindowId,
        _native: Option<&slint::winit_030::winit::window::Window>,
        _: Option<&slint::Window>,
        event: &WindowEvent,
    ) -> EventResult {
        #[cfg(target_os = "linux")]
        if let (Some(window), WindowEvent::Focused(true)) = (_native, event) {
            clipboard::foreground::attach(window);
        }
        if matches!(event, WindowEvent::Destroyed) {
            post(Event::CaptureWindowDestroyed(id, Instant::now()));
        }
        EventResult::Propagate
    }

    #[cfg(target_os = "linux")]
    fn about_to_wait(&mut self, _: &ActiveEventLoop) -> EventResult {
        clipboard::foreground::service();
        EventResult::Propagate
    }

    #[cfg(target_os = "linux")]
    fn exiting(&mut self, _: &ActiveEventLoop) -> EventResult {
        clipboard::foreground::shutdown();
        EventResult::Propagate
    }
}

impl Drop for View {
    fn drop(&mut self) {
        clear_redact_handlers();
        self.window.set_frame(slint::Image::default());
        self.window.set_marks(ModelRc::default());
        let _ = self.window.hide();
    }
}

pub(super) fn start(
    started: Instant,
    cancellation: RegionCancellation,
    handoff: Option<CaptureHandoff>,
) -> io::Result<()> {
    thread::Builder::new()
        .name("clippy-freeze".into())
        .spawn(move || {
            capture::freeze_selection(&cancellation, |result| {
                if result.is_ok() {
                    if let Some(handoff) = handoff {
                        handoff();
                    }
                }
                let outputs = result
                    .as_ref()
                    .ok()
                    .filter(|capture| !capture.uses_portal())
                    .map(|capture| {
                        capture
                            .outputs
                            .iter()
                            .map(|frame| (frame.output.geometry(), frame.output.size()))
                            .collect::<Vec<_>>()
                    });
                if clippy_platform::session::is_wayland() {
                    let _ = invoke_from_active_event_loop(move |event_loop| {
                        super::handle(Event::CaptureReady {
                            started,
                            result,
                            monitors: event_loop.available_monitors().collect(),
                        });
                    });
                } else {
                    post(Event::CaptureReady {
                        started,
                        result,
                        monitors: Vec::new(),
                    });
                }
                if let Some(outputs) = outputs {
                    post(Event::CaptureWindows {
                        started,
                        result: window_pick::for_outputs(&outputs),
                    });
                }
            });
        })?;
    Ok(())
}

thread_local! {
    static CAPTURE_FULLSCREEN: Cell<Option<Fullscreen>> = const { Cell::new(None) };
}

pub(super) fn wayland_window_attributes(attributes: WindowAttributes) -> WindowAttributes {
    match CAPTURE_FULLSCREEN.take() {
        Some(fullscreen) => attributes.with_fullscreen(Some(fullscreen)),
        None => attributes,
    }
}

fn new_wayland_window(
    name: &str,
    single_output: bool,
    monitors: &[MonitorHandle],
) -> Result<CaptureWindow> {
    let target = monitors
        .iter()
        .find(|monitor| monitor.name().as_deref() == Some(name));
    if target.is_none() && (!single_output || monitors.len() > 1) {
        anyhow::bail!("{}", message("Cannot match Wayland output {0}", &[&name]));
    }
    // 首次提交窗口前指定输出，避免合成器根据临时尺寸将窗口分配给相邻屏幕。
    CAPTURE_FULLSCREEN.set(Some(Fullscreen::Borderless(target.cloned())));
    let window = CaptureWindow::new();
    if let Ok(window) = &window {
        let _ = window.window();
    }
    CAPTURE_FULLSCREEN.take();
    Ok(window?)
}

pub(super) fn present(
    capture: FrozenCapture,
    started: Instant,
    diagnostics: bool,
    theme: i32,
    ocr_enabled: bool,
    monitors: &[MonitorHandle],
    native_ocr: Option<Arc<NativeOcr>>,
) -> Result<Selection> {
    REDACT_HANDLERS.with(|map| {
        for entry in map.borrow_mut().drain() {
            entry.1.cancel.store(true, Ordering::Release);
        }
    });
    let single_output = capture.output_count == 1;
    let portal_stream = capture.uses_portal();
    let views: Vec<_> = capture
        .outputs
        .into_iter()
        .enumerate()
        .map(|(index, output)| {
            let wayland = clippy_platform::session::is_wayland();
            let window = if wayland {
                new_wayland_window(output.output.name(), single_output, monitors)?
            } else {
                CaptureWindow::new()?
            };
            window.global::<ClippyTheme>().set_index(theme);
            window.set_portal_stream(portal_stream);
            window.set_ocr_enabled(ocr_enabled);
            window.set_today_date(clippy_capture::render_v2::current_watermark_date().into());
            let frame = OverlayFrame::from(output);
            let view = View { window, frame };
            let geometry = view.frame.geometry();
            let pixels = &view.frame.pixels;
            let source_size = (pixels.width(), pixels.height());
            view.window.set_source_width(pixels.width() as i32);
            view.window.set_source_height(pixels.height() as i32);
            view.window
                .set_frame(slint::Image::from_rgba8(pixels.clone()));
            #[cfg(target_os = "macos")]
            {
                // Core Graphics 的全局坐标是逻辑点，Retina 帧保留独立的源像素尺寸。
                let window = view.window.window();
                window.set_position(LogicalPosition::new(geometry.x as f32, geometry.y as f32));
                window.set_size(LogicalSize::new(
                    geometry.width as f32,
                    geometry.height as f32,
                ));
            }
            #[cfg(not(target_os = "macos"))]
            {
                let window = view.window.window();
                if !wayland {
                    window.set_position(PhysicalPosition::new(geometry.x, geometry.y));
                    window.set_size(PhysicalSize::new(geometry.width, geometry.height));
                }
            }
            view.window.on_cancel(|| post(Event::CaptureCancel));
            view.window.on_window_at({
                let window = view.window.as_weak();
                move |x, y| {
                    window
                        .unwrap()
                        .get_window_targets()
                        .iter()
                        .position(|target| {
                            x >= target.left as f32
                                && x < target.right as f32
                                && y >= target.top as f32
                                && y < target.bottom as f32
                        })
                        .map_or(-1, |index| index as i32)
                }
            });
            configure_annotations(&view.window, pixels, native_ocr.clone());
            configure_smart_snap_and_corners(&view.window, pixels);
            view.window.window().on_close_requested(|| {
                post(Event::CaptureCancel);
                CloseRequestResponse::HideWindow
            });
            view.window.on_confirm({
                let window = view.window.as_weak();
                move |action, left, top, right, bottom| {
                    post(Event::CaptureSelection {
                        action,
                        area: Area::Display {
                            index,
                            bounds: capture_bounds(
                                &window.unwrap(),
                                source_size,
                                [left, top, right, bottom],
                            ),
                        },
                    });
                }
            });
            let ready_name = view.frame.output().name().to_owned();
            let placement_window = view.window.as_weak();
            let mut first_redraw = true;
            let mut blank_frame_submitted = false;
            view.window
                .window()
                .on_winit_window_event(move |window, event| {
                    if matches!(
                        event,
                        WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
                    ) {
                        if let Some(overlay) = placement_window.upgrade() {
                            overlay.invoke_invalidate_scan();
                        }
                    }
                    if matches!(event, WindowEvent::RedrawRequested) {
                        if diagnostics && first_redraw {
                            first_redraw = false;
                            eprintln!(
                                "capture_overlay output={ready_name} elapsed_ms={:.1}",
                                started.elapsed().as_secs_f64() * 1000.0
                            );
                        }
                        if portal_stream
                            && placement_window
                                .upgrade()
                                .is_some_and(|overlay| overlay.get_blank())
                        {
                            if blank_frame_submitted {
                                post(Event::CaptureOverlayCleared(started));
                                return EventResult::PreventDefault;
                            }
                            // Wayland 的下一次重绘由本次提交的帧回调推进。
                            blank_frame_submitted = true;
                            window.with_winit_window(|native| native.request_redraw());
                        }
                    }
                    EventResult::Propagate
                });
            view.window.show()?;
            if !wayland {
                view.window.window().with_winit_window(|native| {
                    native.set_window_level(WindowLevel::AlwaysOnTop);
                });
            }
            Ok(view)
        })
        .collect::<Result<_>>()?;
    let scan = scan::connect(&views, started);
    if views.len() > 1 {
        desktop::connect(&views, &scan);
    }
    Ok(Selection {
        views,
        started,
        scan,
    })
}

fn capture_bounds(window: &CaptureWindow, size: (u32, u32), manual: [f32; 4]) -> [f32; 4] {
    let index = window.get_snapped_window();
    if index >= 0 {
        let target = window
            .get_window_targets()
            .row_data(index as usize)
            .expect("吸附目标来自当前覆盖层的窗口列表");
        return window_pick::normalized_pixel_bounds(
            [target.left, target.top, target.right, target.bottom].map(|edge| edge as u32),
            size,
        );
    }
    if window.get_visual_snapped_selection() {
        let target = window.get_visual_snap_target();
        if target.right > target.left && target.bottom > target.top {
            return window_pick::normalized_pixel_bounds(
                [target.left, target.top, target.right, target.bottom]
                    .map(|edge| edge.max(0) as u32),
                size,
            );
        }
    }
    manual
}

fn desktop_rect_is_logical() -> bool {
    cfg!(target_os = "macos")
        || (cfg!(target_os = "linux") && clippy_platform::session::is_wayland())
}

fn view_monitor_info(view: &View) -> (Option<String>, f64) {
    let winit_name = view
        .window
        .window()
        .with_winit_window(|native| native.current_monitor().and_then(|item| item.name()))
        .flatten();
    let name = winit_name.or_else(|| Some(view.frame.output().name().to_owned()));
    let scale = f64::from(view.window.window().scale_factor()).max(0.5);
    (name, scale)
}

fn capture_pin_origin_for_display(
    display_name: Option<String>,
    geometry: DesktopRect,
    bounds: [f32; 4],
    display_scale: f64,
    desktop_rect_is_logical: bool,
) -> PinOrigin {
    let scale = display_scale.max(0.5);
    let rect_scale = if desktop_rect_is_logical { 1.0 } else { scale };
    let disp_x = f64::from(geometry.x) / rect_scale;
    let disp_y = f64::from(geometry.y) / rect_scale;
    let disp_w = (f64::from(geometry.width) / rect_scale).max(1.0);
    let disp_h = (f64::from(geometry.height) / rect_scale).max(1.0);
    let [x1, y1, x2, y2] = bounds.map(|value| f64::from(value.clamp(0.0, 1.0)));
    let (left, right) = (x1.min(x2), x1.max(x2));
    let (top, bottom) = (y1.min(y2), y1.max(y2));
    let logical_w = ((right - left) * disp_w).max(1.0);
    let logical_h = ((bottom - top) * disp_h).max(1.0);
    PinOrigin {
        logical_size: (logical_w, logical_h),
        placement: StoredPinPlacement {
            x: disp_x + left * disp_w,
            y: disp_y + top * disp_h,
            display_name,
            display_x: disp_x,
            display_y: disp_y,
            display_width: disp_w,
            display_height: disp_h,
            display_scale: scale,
        },
    }
}

fn desktop_anchor_view(views: &[View], selection: DesktopSelection) -> Option<&View> {
    views
        .iter()
        .find(|view| {
            let rect = view.frame.geometry();
            let rx = f64::from(rect.x);
            let ry = f64::from(rect.y);
            selection.left >= rx
                && selection.left < rx + f64::from(rect.width)
                && selection.top >= ry
                && selection.top < ry + f64::from(rect.height)
        })
        .or_else(|| {
            views
                .iter()
                .filter_map(|view| {
                    let part = selection.intersect(view.frame.geometry())?;
                    let area = (part.right - part.left) * (part.bottom - part.top);
                    Some((area, view))
                })
                .max_by(|(a, _), (b, _)| a.total_cmp(b))
                .map(|(_, view)| view)
        })
        .or_else(|| views.first())
}

fn capture_pin_origin_for_desktop(
    selection: DesktopSelection,
    anchor_name: Option<String>,
    anchor_geometry: DesktopRect,
    anchor_scale: f64,
    desktop_rect_is_logical: bool,
) -> PinOrigin {
    let scale = anchor_scale.max(0.5);
    let rect_scale = if desktop_rect_is_logical { 1.0 } else { scale };
    let disp_x = f64::from(anchor_geometry.x) / rect_scale;
    let disp_y = f64::from(anchor_geometry.y) / rect_scale;
    let disp_w = (f64::from(anchor_geometry.width) / rect_scale).max(1.0);
    let disp_h = (f64::from(anchor_geometry.height) / rect_scale).max(1.0);
    let logical_w = ((selection.right - selection.left) / rect_scale).max(1.0);
    let logical_h = ((selection.bottom - selection.top) / rect_scale).max(1.0);
    PinOrigin {
        logical_size: (logical_w, logical_h),
        placement: StoredPinPlacement {
            x: selection.left / rect_scale,
            y: selection.top / rect_scale,
            display_name: anchor_name,
            display_x: disp_x,
            display_y: disp_y,
            display_width: disp_w,
            display_height: disp_h,
            display_scale: scale,
        },
    }
}

fn watermark_from_window(window: &CaptureWindow) -> DocumentWatermark {
    let mode = match window.get_watermark_mode() {
        1 => WatermarkMode::Corner,
        2 => WatermarkMode::Tiled,
        _ => WatermarkMode::Off,
    };
    DocumentWatermark {
        mode,
        text: window.get_watermark_text().to_string(),
        include_date: window.get_watermark_include_date(),
        opacity: window.get_watermark_opacity(),
    }
    .normalized()
}

#[derive(Clone)]
struct ActiveMarkDrag {
    drag: ObjectDrag,
    origin: CaptureAnnotation,
    sel_w: f32,
    sel_h: f32,
}

struct OverlayAnnotations {
    history: History<CaptureAnnotation>,
    selected_index: Option<usize>,
    drag: Option<ActiveMarkDrag>,
    step_next: i32,
    last_sel_size: [f32; 2],
    redact_generation: u64,
}

impl OverlayAnnotations {
    fn new() -> Self {
        Self {
            history: History::from_annotations(Vec::new()),
            selected_index: None,
            drag: None,
            step_next: 1,
            last_sel_size: [0.0, 0.0],
            redact_generation: 0,
        }
    }

    fn clear_selection(&mut self) {
        self.selected_index = None;
        self.drag = None;
    }

    fn recompute_step_next(&mut self) {
        let max_step = self
            .history
            .entries()
            .iter()
            .filter(|entry| entry.geometry.tool == CaptureTool::Step)
            .map(|entry| entry.geometry.step_number.max(1))
            .max()
            .unwrap_or(0);
        self.step_next = (max_step + 1).clamp(1, 999);
    }

    fn selected_bounds(&self) -> CanvasBox {
        self.selected_index
            .and_then(|idx| self.history.entries().get(idx))
            .map(|mark| annotation_bounds(mark, self.last_sel_size[0], self.last_sel_size[1]))
            .unwrap_or_default()
    }
}

fn annotation_shape(mark: &CaptureAnnotation, width: f64, height: f64) -> (Shape, f64) {
    let g = &mark.geometry;
    let stroke = f64::from(g.stroke);
    let shape = match g.tool {
        CaptureTool::Pen => Shape::Stroke(
            mark.points
                .iter()
                .map(|pt| [f64::from(pt.x) * width, f64::from(pt.y) * height])
                .collect(),
        ),
        CaptureTool::Line => Shape::Line([
            [f64::from(g.x0) * width, f64::from(g.y0) * height],
            [f64::from(g.x1) * width, f64::from(g.y1) * height],
        ]),
        CaptureTool::Arrow => Shape::Arrow(
            [
                [f64::from(g.x0) * width, f64::from(g.y0) * height],
                [f64::from(g.x1) * width, f64::from(g.y1) * height],
            ],
            stroke,
        ),
        CaptureTool::Text => Shape::text(
            [f64::from(g.x0) * width, f64::from(g.y0) * height],
            stroke,
            mark.text.as_str(),
        ),
        CaptureTool::Step => {
            let cx = f64::from(g.x0) * width;
            let cy = f64::from(g.y0) * height;
            let radius = ((11.0 + stroke * 2.2) / 1.0).clamp(12.0, 42.0);
            let tx = f64::from(g.x1) * width;
            let ty = f64::from(g.y1) * height;
            let has_tail = (tx - cx).hypot(ty - cy) >= 8.0;
            let min_x = (cx - radius).min(if has_tail { tx } else { cx });
            let min_y = (cy - radius).min(if has_tail { ty } else { cy });
            let max_x = (cx + radius).max(if has_tail { tx } else { cx });
            let max_y = (cy + radius).max(if has_tail { ty } else { cy });
            Shape::Area(Bounds::between([min_x, min_y], [max_x, max_y]))
        }
        CaptureTool::Rectangle => Shape::Rectangle(Bounds::between(
            [f64::from(g.x0) * width, f64::from(g.y0) * height],
            [f64::from(g.x1) * width, f64::from(g.y1) * height],
        )),
        CaptureTool::Ellipse => Shape::Ellipse(Bounds::between(
            [f64::from(g.x0) * width, f64::from(g.y0) * height],
            [f64::from(g.x1) * width, f64::from(g.y1) * height],
        )),
        _ => Shape::Area(Bounds::between(
            [f64::from(g.x0) * width, f64::from(g.y0) * height],
            [f64::from(g.x1) * width, f64::from(g.y1) * height],
        )),
    };
    let radius = stroke / 2.0;
    (shape, radius)
}

fn annotation_bounds(mark: &CaptureAnnotation, sel_w: f32, sel_h: f32) -> CanvasBox {
    let w = f64::from(sel_w.max(1.0));
    let h = f64::from(sel_h.max(1.0));
    let (shape, _) = annotation_shape(mark, w, h);
    let b = shape.bounds();
    CanvasBox {
        active: true,
        left: (b.left / w).clamp(0.0, 1.0) as f32,
        top: (b.top / h).clamp(0.0, 1.0) as f32,
        right: (b.right / w).clamp(0.0, 1.0) as f32,
        bottom: (b.bottom / h).clamp(0.0, 1.0) as f32,
    }
}

fn hit_annotation(
    entries: &[CaptureAnnotation],
    [nx, ny]: [f32; 2],
    [sel_w, sel_h]: [f32; 2],
) -> Option<ObjectDrag> {
    let w = f64::from(sel_w.max(1.0));
    let h = f64::from(sel_h.max(1.0));
    let point = [
        f64::from(nx.clamp(0.0, 1.0)) * w,
        f64::from(ny.clamp(0.0, 1.0)) * h,
    ];
    let iter = entries.iter().enumerate().rev();
    let is_vector = |mark: &CaptureAnnotation| mark.geometry.tool != CaptureTool::Mosaic;
    iter.clone()
        .filter(|(_, m)| is_vector(m))
        .chain(iter.filter(|(_, m)| !is_vector(m)))
        .find_map(|(index, mark)| {
            let (shape, radius) = annotation_shape(mark, w, h);
            shape.hit(point, radius.max(6.0)).then(|| {
                ObjectDrag::new(
                    index,
                    shape.bounds().normalized([w, h]),
                    [f64::from(nx), f64::from(ny)],
                )
            })
        })
}

fn shift_annotation(
    origin: &CaptureAnnotation,
    shift: Point,
    sel_w: f32,
    sel_h: f32,
) -> CaptureAnnotation {
    let dx = shift[0] as f32;
    let dy = shift[1] as f32;
    let mut moved = origin.clone();
    moved.geometry.x0 = (moved.geometry.x0 + dx).clamp(0.0, 1.0);
    moved.geometry.y0 = (moved.geometry.y0 + dy).clamp(0.0, 1.0);
    moved.geometry.x1 = (moved.geometry.x1 + dx).clamp(0.0, 1.0);
    moved.geometry.y1 = (moved.geometry.y1 + dy).clamp(0.0, 1.0);
    if moved.geometry.tool == CaptureTool::Pen {
        let mut pts = Vec::with_capacity(origin.points.row_count());
        let mut path = String::new();
        for (i, pt) in origin.points.iter().enumerate() {
            let next = CapturePoint {
                x: (pt.x + dx).clamp(0.0, 1.0),
                y: (pt.y + dy).clamp(0.0, 1.0),
            };
            let cmd = if i == 0 { 'M' } else { 'L' };
            let _ = write!(path, "{cmd}{:.2} {:.2} ", next.x * sel_w, next.y * sel_h);
            pts.push(next);
        }
        moved.points = ModelRc::new(VecModel::from(pts));
        moved.path = path.into();
    } else if moved.geometry.tool == CaptureTool::Mosaic {
        moved.mosaic.x = (moved.mosaic.x + dx).clamp(0.0, 1.0);
        moved.mosaic.y = (moved.mosaic.y + dy).clamp(0.0, 1.0);
    }
    moved
}

fn resample_mosaic(
    window: &CaptureWindow,
    source: &SharedPixelBuffer<Rgba8Pixel>,
    geometry: &CaptureMark,
    selection: [f32; 4],
) -> Result<CaptureMosaic> {
    let bounds = capture_bounds(window, (source.width(), source.height()), selection);
    let viewport = capture::pixel_rect(source.width(), source.height(), bounds)?;
    let width = viewport[2] - viewport[0];
    let height = viewport[3] - viewport[1];
    let pixels = ImageBuffer::from_raw(source.width(), source.height(), source.as_bytes())
        .expect("冻结帧已校验尺寸与 RGBA 布局");
    let preview = mosaic_preview(
        &pixels,
        viewport,
        [geometry.x0, geometry.y0],
        [geometry.x1, geometry.y1],
    );
    let [x0, y0, x1, y1] = preview.bounds;
    Ok(CaptureMosaic {
        source: editor::to_slint(&preview.tiles),
        x: x0 as f32 / width as f32,
        y: y0 as f32 / height as f32,
        width: (x1 - x0) as f32 / width as f32,
        height: (y1 - y0) as f32 / height as f32,
        tiled_width: (preview.tiles.width() * DEFAULT_MOSAIC_CELL) as f32 / width as f32,
        tiled_height: (preview.tiles.height() * DEFAULT_MOSAIC_CELL) as f32 / height as f32,
        work_pixels: ((x1 - x0) * (y1 - y0)) as i32,
    })
}

fn sync_overlay_annotations(
    window: &CaptureWindow,
    marks: &VecModel<CaptureAnnotation>,
    state: &OverlayAnnotations,
) {
    marks.set_vec(state.history.entries().to_vec());
    window.set_can_undo_marks(state.history.can_undo());
    window.set_can_redo_marks(state.history.can_redo());
    window.set_selected_mark(state.selected_bounds());
    window.set_next_step_number(state.step_next);
}

fn configure_annotations(
    window: &CaptureWindow,
    source: &SharedPixelBuffer<Rgba8Pixel>,
    native_ocr: Option<Arc<NativeOcr>>,
) {
    let marks = Rc::new(VecModel::default());
    let state = Rc::new(RefCell::new(OverlayAnnotations::new()));
    window.set_marks(ModelRc::from(marks.clone()));
    window.on_add_mark({
        let marks = marks.clone();
        let state = state.clone();
        let window = window.as_weak();
        move |mark| {
            let window = window.unwrap();
            let mut state = state.borrow_mut();
            if mark.geometry.tool == CaptureTool::Mosaic {
                let work: u64 = state
                    .history
                    .entries()
                    .iter()
                    .map(|entry| entry.mosaic.work_pixels as u64)
                    .sum();
                if work + mark.mosaic.work_pixels as u64 > MAX_EFFECT_WORK_PIXELS {
                    window.set_annotation_error(
                        tr("Remove a mosaic area before adding another").into(),
                    );
                    return false;
                }
            }
            if mark.geometry.tool == CaptureTool::Text {
                if mark.text.len() > MAX_TEXT_BYTES {
                    window.set_annotation_error(tr("Enter a shorter annotation").into());
                    return false;
                }
                if mark.text.trim().is_empty() {
                    return true;
                }
            }
            if mark.geometry.tool == CaptureTool::Step {
                state.step_next = (mark.geometry.step_number + 1).clamp(1, 999);
            }
            window.set_annotation_error(Default::default());
            state.clear_selection();
            state.history.push(mark);
            sync_overlay_annotations(&window, &marks, &state);
            window.invoke_invalidate_scan();
            true
        }
    });
    window.on_reset_step_number({
        let state = state.clone();
        let window = window.as_weak();
        move || {
            let window = window.unwrap();
            let mut state = state.borrow_mut();
            state.step_next = 1;
            window.set_next_step_number(1);
        }
    });
    window.on_undo_mark({
        let marks = marks.clone();
        let state = state.clone();
        let window = window.as_weak();
        move || {
            let window = window.unwrap();
            let mut state = state.borrow_mut();
            state.clear_selection();
            if state.history.undo() {
                state.recompute_step_next();
                sync_overlay_annotations(&window, &marks, &state);
                window.invoke_invalidate_scan();
            }
        }
    });
    window.on_redo_mark({
        let marks = marks.clone();
        let state = state.clone();
        let window = window.as_weak();
        move || {
            let window = window.unwrap();
            let mut state = state.borrow_mut();
            state.clear_selection();
            if state.history.redo() {
                state.recompute_step_next();
                sync_overlay_annotations(&window, &marks, &state);
                window.invoke_invalidate_scan();
            }
        }
    });
    window.on_clear_marks({
        let marks = marks.clone();
        let state = state.clone();
        let window = window.as_weak();
        move || {
            let window = window.unwrap();
            let mut state = state.borrow_mut();
            state.clear_selection();
            state.history.clear();
            state.step_next = 1;
            state.redact_generation = state.redact_generation.wrapping_add(1);
            clear_redact_handlers();
            window.set_redact_pending(false);
            sync_overlay_annotations(&window, &marks, &state);
            window.invoke_invalidate_scan();
        }
    });
    window.on_select_mark({
        let state = state.clone();
        let window = window.as_weak();
        move |x, y, width, height| {
            let window = window.unwrap();
            let mut state = state.borrow_mut();
            state.last_sel_size = [width.max(1.0), height.max(1.0)];
            let hit = hit_annotation(state.history.entries(), [x, y], [width, height]);
            if let Some(drag) = hit {
                let origin = state.history.entries()[drag.index].clone();
                state.selected_index = Some(drag.index);
                state.drag = Some(ActiveMarkDrag {
                    drag,
                    origin,
                    sel_w: width.max(1.0),
                    sel_h: height.max(1.0),
                });
            } else {
                state.clear_selection();
            }
            window.set_selected_mark(state.selected_bounds());
        }
    });
    window.on_move_mark({
        let marks = marks.clone();
        let state = state.clone();
        let window = window.as_weak();
        move |x, y| {
            let window = window.unwrap();
            let state = state.borrow();
            let Some(active) = state.drag.as_ref() else {
                return;
            };
            let shift = active
                .drag
                .offset([f64::from(x.clamp(0.0, 1.0)), f64::from(y.clamp(0.0, 1.0))]);
            let moved = shift_annotation(&active.origin, shift, active.sel_w, active.sel_h);
            window.set_selected_mark(annotation_bounds(&moved, active.sel_w, active.sel_h));
            marks.set_row_data(active.drag.index, moved);
        }
    });
    window.on_finish_move_mark({
        let marks = marks.clone();
        let state = state.clone();
        let source = source.clone();
        let window = window.as_weak();
        move |x, y, left, top, right, bottom| {
            let window = window.unwrap();
            let mut state = state.borrow_mut();
            let Some(active) = state.drag.take() else {
                return;
            };
            let shift = active
                .drag
                .offset([f64::from(x.clamp(0.0, 1.0)), f64::from(y.clamp(0.0, 1.0))]);
            if shift == [0.0, 0.0] {
                sync_overlay_annotations(&window, &marks, &state);
                return;
            }
            let mut moved = shift_annotation(&active.origin, shift, active.sel_w, active.sel_h);
            if moved.geometry.tool == CaptureTool::Mosaic {
                match resample_mosaic(
                    &window,
                    &source,
                    &moved.geometry,
                    [left, top, right, bottom],
                ) {
                    Ok(mosaic) => moved.mosaic = mosaic,
                    Err(error) => {
                        window.set_annotation_error(
                            message("Could not apply mosaic: {0}", &[&error]).into(),
                        );
                        sync_overlay_annotations(&window, &marks, &state);
                        return;
                    }
                }
            }
            state.history.replace(active.drag.index, moved);
            state.selected_index = Some(active.drag.index);
            sync_overlay_annotations(&window, &marks, &state);
            window.invoke_invalidate_scan();
        }
    });
    window.on_erase_mark_at({
        let marks = marks.clone();
        let state = state.clone();
        let window = window.as_weak();
        move |x, y, width, height| {
            let window = window.unwrap();
            let mut state = state.borrow_mut();
            state.clear_selection();
            if let Some(hit) = hit_annotation(state.history.entries(), [x, y], [width, height]) {
                state.history.remove(hit.index);
                state.recompute_step_next();
                sync_overlay_annotations(&window, &marks, &state);
                window.invoke_invalidate_scan();
            } else {
                window.set_selected_mark(CanvasBox::default());
            }
        }
    });
    window.on_delete_selected_mark({
        let marks = marks.clone();
        let state = state.clone();
        let window = window.as_weak();
        move || {
            let window = window.unwrap();
            let mut state = state.borrow_mut();
            if let Some(index) = state.selected_index.take() {
                state.drag = None;
                state.history.remove(index);
                state.recompute_step_next();
                sync_overlay_annotations(&window, &marks, &state);
                window.invoke_invalidate_scan();
            }
        }
    });
    window.on_clear_selected_mark({
        let state = state.clone();
        let window = window.as_weak();
        move || {
            let window = window.unwrap();
            state.borrow_mut().clear_selection();
            window.set_selected_mark(CanvasBox::default());
        }
    });
    let pen = Rc::new(RefCell::new(PenStroke::default()));
    window.on_sample_pen({
        let pen = pen.clone();
        let window = window.as_weak();
        move |begin, x, y, width, height| {
            let mut pen = pen.borrow_mut();
            if begin {
                pen.points.clear();
                pen.path.clear();
            }
            if pen.sample(CapturePoint { x, y }, width, height) {
                window.unwrap().set_pen_path(pen.path.as_str().into());
            }
        }
    });
    window.on_finish_pen({
        let window = window.as_weak();
        move |geometry| {
            let window = window.unwrap();
            let PenStroke { points, path } = std::mem::take(&mut *pen.borrow_mut());
            window.set_pen_path(Default::default());
            if points.len() > 1 {
                window.invoke_add_mark(CaptureAnnotation {
                    geometry,
                    points: ModelRc::new(VecModel::from(points)),
                    path: path.into(),
                    ..Default::default()
                });
            }
        }
    });
    window.on_render_mosaic({
        let source = source.clone();
        let window = window.as_weak();
        move |mark, left, top, right, bottom| {
            let window = window.unwrap();
            let bounds = capture_bounds(
                &window,
                (source.width(), source.height()),
                [left, top, right, bottom],
            );
            if let Err(error) = start_mosaic(&window, &source, mark, bounds) {
                window
                    .set_annotation_error(message("Could not apply mosaic: {0}", &[&error]).into());
            }
        }
    });
    window.on_smart_redact({
        let source = source.clone();
        let marks = marks.clone();
        let state = state.clone();
        let window = window.as_weak();
        move |left, top, right, bottom| {
            let window = window.unwrap();
            let bounds = capture_bounds(
                &window,
                (source.width(), source.height()),
                [left, top, right, bottom],
            );
            if let Err(error) = start_smart_redact(
                &window,
                &source,
                bounds,
                native_ocr.clone(),
                marks.clone(),
                state.clone(),
            ) {
                window.set_redact_pending(false);
                window.set_annotation_error(
                    message("Could not redact selection: {0}", &[&error]).into(),
                );
            }
        }
    });
}

#[derive(Default)]
struct SnapState {
    last_cell: Option<(i32, i32, i32)>,
    layers: Vec<DetectedRegion>,
    layer_idx: usize,
    has_os_outer: bool,
}

fn region_to_target(region: DetectedRegion) -> CaptureWindowTarget {
    CaptureWindowTarget {
        left: region.x,
        top: region.y,
        right: region.x + region.width,
        bottom: region.y + region.height,
        title: Default::default(),
    }
}

fn apply_detected_corner_radius(
    window: &CaptureWindow,
    source: &SharedPixelBuffer<Rgba8Pixel>,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
) {
    let w = source.width();
    let h = source.height();
    let x = (left.max(0) as u32).min(w);
    let y = (top.max(0) as u32).min(h);
    let rw = (right.max(0) as u32).min(w).saturating_sub(x);
    let rh = (bottom.max(0) as u32).min(h).saturating_sub(y);
    let Some(image) = ImageBuffer::from_raw(w, h, source.as_bytes()) else {
        return;
    };
    let detected = detect_window_corner_radius(&image, (x, y, rw, rh), true);
    if !window.get_corner_manual_override() {
        window.set_corner_radius(detected.radius as i32);
        window.set_corner_auto_detected(detected.radius > 0);
    }
}

fn configure_smart_snap_and_corners(
    window: &CaptureWindow,
    source: &SharedPixelBuffer<Rgba8Pixel>,
) {
    let snap = Rc::new(RefCell::new(SnapState::default()));
    window.on_detect_window_corner_radius({
        let source = source.clone();
        let window = window.as_weak();
        move |win_index| {
            let Some(window) = window.upgrade() else {
                return;
            };
            if win_index < 0 {
                return;
            }
            let Some(target) = window.get_window_targets().row_data(win_index as usize) else {
                return;
            };
            apply_detected_corner_radius(
                &window,
                &source,
                target.left,
                target.top,
                target.right,
                target.bottom,
            );
        }
    });
    window.on_detect_selection_corner_radius({
        let source = source.clone();
        let window = window.as_weak();
        move |left, top, right, bottom| {
            let Some(window) = window.upgrade() else {
                return;
            };
            apply_detected_corner_radius(&window, &source, left, top, right, bottom);
        }
    });
    window.on_hover_snap_point({
        let source = source.clone();
        let snap = snap.clone();
        let window = window.as_weak();
        move |x_px, y_px, os_win_idx| {
            let Some(window) = window.upgrade() else {
                return;
            };
            let cell = ((x_px as i32) / 8, (y_px as i32) / 8, os_win_idx);
            let mut snap = snap.borrow_mut();
            if snap.last_cell == Some(cell) {
                return;
            }
            snap.last_cell = Some(cell);
            let os_outer = if os_win_idx >= 0 {
                window
                    .get_window_targets()
                    .row_data(os_win_idx as usize)
                    .map(|t| DetectedRegion {
                        x: t.left,
                        y: t.top,
                        width: (t.right - t.left).max(0),
                        height: (t.bottom - t.top).max(0),
                    })
            } else {
                None
            };
            let Some(image) =
                ImageBuffer::from_raw(source.width(), source.height(), source.as_bytes())
            else {
                return;
            };
            let detected = detect_visual_regions(&image, x_px as i32, y_px as i32, os_outer);
            snap.layers.clear();
            if let Some(outer) = os_outer {
                snap.layers.push(outer);
                for region in detected {
                    if region != outer && region.area() < outer.area() - 200 {
                        snap.layers.push(region);
                    }
                }
                snap.has_os_outer = true;
                snap.layer_idx = 0;
                window.set_visual_snap_active(false);
            } else {
                snap.layers = detected;
                snap.has_os_outer = false;
                snap.layer_idx = 0;
                if let Some(&first) = snap.layers.first() {
                    window.set_visual_snap_target(region_to_target(first));
                    window.set_visual_snap_active(true);
                } else {
                    window.set_visual_snap_active(false);
                }
            }
            window.set_snap_layer_index(0);
            window.set_snap_layer_count(snap.layers.len() as i32);
        }
    });
    window.on_cycle_snap_layer({
        let snap = snap.clone();
        let window = window.as_weak();
        move || {
            let Some(window) = window.upgrade() else {
                return;
            };
            let mut snap = snap.borrow_mut();
            if snap.layers.len() <= 1 {
                return;
            }
            snap.layer_idx = (snap.layer_idx + 1) % snap.layers.len();
            let idx = snap.layer_idx;
            window.set_snap_layer_index(idx as i32);
            if snap.has_os_outer && idx == 0 {
                window.set_visual_snap_active(false);
            } else if let Some(&region) = snap.layers.get(idx) {
                window.set_visual_snap_target(region_to_target(region));
                window.set_visual_snap_active(true);
            }
        }
    });
}

type RedactApplyHandler = Rc<dyn Fn(Result<Vec<clippy_capture::redact::RedactMatch>>, [u32; 4])>;

struct RedactEntry {
    cancel: Arc<AtomicBool>,
    apply: RedactApplyHandler,
}

thread_local! {
    static REDACT_HANDLERS: RefCell<std::collections::HashMap<u64, RedactEntry>> =
        RefCell::new(std::collections::HashMap::new());
    static NEXT_REDACT_TOKEN: Cell<u64> = const { Cell::new(1) };
}

fn clear_redact_handlers() {
    REDACT_HANDLERS.with(|map| {
        for (_, entry) in map.borrow_mut().drain() {
            entry.cancel.store(true, Ordering::Release);
        }
    });
}

fn next_redact_token() -> u64 {
    NEXT_REDACT_TOKEN.with(|cell| {
        let id = cell.get();
        cell.set(id + 1);
        id
    })
}

fn start_smart_redact(
    window: &CaptureWindow,
    source: &SharedPixelBuffer<Rgba8Pixel>,
    selection: [f32; 4],
    native_ocr: Option<Arc<NativeOcr>>,
    marks: Rc<VecModel<CaptureAnnotation>>,
    state: Rc<RefCell<OverlayAnnotations>>,
) -> Result<()> {
    let viewport = capture::pixel_rect(source.width(), source.height(), selection)?;
    let sel_w = viewport[2] - viewport[0];
    let sel_h = viewport[3] - viewport[1];
    anyhow::ensure!(
        u64::from(sel_w) * u64::from(sel_h) <= MAX_RENDERER_PIXELS,
        "Select a smaller area"
    );
    let cropped = capture::crop_rgba(
        source.as_bytes(),
        source.width(),
        source.height(),
        selection,
    )?;
    let token = next_redact_token();
    let expected_gen = {
        let mut state_ref = state.borrow_mut();
        state_ref.redact_generation = state_ref.redact_generation.wrapping_add(1);
        state_ref.redact_generation
    };
    let handler_window = window.as_weak();
    let handler_source = source.clone();
    let apply: RedactApplyHandler = Rc::new(move |result, viewport| {
        let Some(window) = handler_window.upgrade() else {
            return;
        };
        if state.borrow().redact_generation != expected_gen {
            return;
        }
        window.set_redact_pending(false);
        match result {
            Err(error) => {
                window.set_annotation_error(
                    message("Could not redact selection: {0}", &[&error]).into(),
                );
            }
            Ok(hits) if hits.is_empty() => {
                window.set_annotation_error(tr("No sensitive values detected").into());
            }
            Ok(hits) => {
                let Some(pixels) = ImageBuffer::from_raw(
                    handler_source.width(),
                    handler_source.height(),
                    handler_source.as_bytes(),
                ) else {
                    return;
                };
                let sw = (viewport[2] - viewport[0]).max(1) as f32;
                let sh = (viewport[3] - viewport[1]).max(1) as f32;
                let mut state_ref = state.borrow_mut();
                let mut existing_work: u64 = state_ref
                    .history
                    .entries()
                    .iter()
                    .map(|entry| entry.mosaic.work_pixels as u64)
                    .sum();
                let mut batch = Vec::with_capacity(hits.len());
                for hit in hits {
                    let nx0 = (hit.bounds[0] / sw).clamp(0.0, 1.0);
                    let ny0 = (hit.bounds[1] / sh).clamp(0.0, 1.0);
                    let nx1 = (hit.bounds[2] / sw).clamp(0.0, 1.0);
                    let ny1 = (hit.bounds[3] / sh).clamp(0.0, 1.0);
                    let preview = mosaic_preview(&pixels, viewport, [nx0, ny0], [nx1, ny1]);
                    let [x0, y0, x1, y1] = preview.bounds;
                    let work = u64::from((x1 - x0).saturating_mul(y1 - y0));
                    if existing_work + work > MAX_EFFECT_WORK_PIXELS {
                        break;
                    }
                    existing_work += work;
                    let mosaic = CaptureMosaic {
                        source: editor::to_slint(&preview.tiles),
                        x: x0 as f32 / sw,
                        y: y0 as f32 / sh,
                        width: (x1 - x0) as f32 / sw,
                        height: (y1 - y0) as f32 / sh,
                        tiled_width: (preview.tiles.width() * DEFAULT_MOSAIC_CELL) as f32 / sw,
                        tiled_height: (preview.tiles.height() * DEFAULT_MOSAIC_CELL) as f32 / sh,
                        work_pixels: work as i32,
                    };
                    batch.push(CaptureAnnotation {
                        geometry: CaptureMark {
                            x0: nx0,
                            y0: ny0,
                            x1: nx1,
                            y1: ny1,
                            tool: CaptureTool::Mosaic,
                            ink: Default::default(),
                            stroke: 4.0,
                            step_number: 0,
                            capsule: false,
                        },
                        mosaic,
                        ..Default::default()
                    });
                }
                if !batch.is_empty() {
                    state_ref.clear_selection();
                    state_ref.history.push_batch(batch);
                    sync_overlay_annotations(&window, &marks, &state_ref);
                    window.invoke_invalidate_scan();
                }
            }
        }
    });
    let cancel = Arc::new(AtomicBool::new(false));
    clear_redact_handlers();
    REDACT_HANDLERS.with(|map| {
        map.borrow_mut().insert(
            token,
            RedactEntry {
                cancel: cancel.clone(),
                apply,
            },
        );
    });

    window.set_annotation_error(Default::default());
    window.set_redact_pending(true);
    let worker_cancel = cancel.clone();
    if let Err(error) = thread::Builder::new()
        .name("clippy-smart-redact".into())
        .spawn(move || {
            let result = vision::recognize(Arc::new(cropped), native_ocr, worker_cancel.clone())
                .map(|ocr| {
                    let quad_buf: Vec<(String, [[f32; 2]; 4])> = ocr
                        .lines
                        .iter()
                        .filter(|l| l.accepted && l.quad.len() == 4)
                        .map(|l| {
                            (
                                l.text.clone(),
                                [
                                    [l.quad[0][0] as f32, l.quad[0][1] as f32],
                                    [l.quad[1][0] as f32, l.quad[1][1] as f32],
                                    [l.quad[2][0] as f32, l.quad[2][1] as f32],
                                    [l.quad[3][0] as f32, l.quad[3][1] as f32],
                                ],
                            )
                        })
                        .collect();
                    let line_refs: Vec<RedactOcrLine<'_>> = quad_buf
                        .iter()
                        .map(|(text, quad)| RedactOcrLine {
                            text: text.as_str(),
                            quad: *quad,
                        })
                        .collect();
                    detect_sensitive_regions(&line_refs, None)
                });

            if worker_cancel.load(Ordering::Acquire) {
                let _ = slint::invoke_from_event_loop(move || {
                    REDACT_HANDLERS.with(|map| map.borrow_mut().remove(&token));
                });
                return;
            }
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(entry) = REDACT_HANDLERS.with(|map| map.borrow_mut().remove(&token)) {
                    if !entry.cancel.load(Ordering::Acquire) {
                        (entry.apply)(result, viewport);
                    }
                }
            });
        })
    {
        cancel.store(true, Ordering::Release);
        REDACT_HANDLERS.with(|map| map.borrow_mut().remove(&token));
        window.set_redact_pending(false);
        return Err(error.into());
    }
    Ok(())
}

fn start_mosaic(
    window: &CaptureWindow,
    source: &SharedPixelBuffer<Rgba8Pixel>,
    geometry: CaptureMark,
    selection: [f32; 4],
) -> Result<()> {
    let viewport = capture::pixel_rect(source.width(), source.height(), selection)?;
    let width = viewport[2] - viewport[0];
    let height = viewport[3] - viewport[1];
    anyhow::ensure!(
        u64::from(width) * u64::from(height) <= MAX_RENDERER_PIXELS,
        "Select a smaller area"
    );
    let source = source.clone();
    let handle = window.as_weak();
    thread::Builder::new()
        .name("clippy-mosaic-preview".into())
        .spawn(move || {
            let pixels = ImageBuffer::from_raw(source.width(), source.height(), source.as_bytes())
                .expect("冻结帧已校验尺寸与 RGBA 布局");
            let preview = mosaic_preview(
                &pixels,
                viewport,
                [geometry.x0, geometry.y0],
                [geometry.x1, geometry.y1],
            );
            let [x0, y0, x1, y1] = preview.bounds;
            // 关闭覆盖层会取消交付，工作线程只持有源缓冲直到本次采样结束。
            let _ = handle.upgrade_in_event_loop(move |window| {
                let mosaic = CaptureMosaic {
                    source: editor::to_slint(&preview.tiles),
                    x: x0 as f32 / width as f32,
                    y: y0 as f32 / height as f32,
                    width: (x1 - x0) as f32 / width as f32,
                    height: (y1 - y0) as f32 / height as f32,
                    tiled_width: (preview.tiles.width() * DEFAULT_MOSAIC_CELL) as f32
                        / width as f32,
                    tiled_height: (preview.tiles.height() * DEFAULT_MOSAIC_CELL) as f32
                        / height as f32,
                    work_pixels: ((x1 - x0) * (y1 - y0)) as i32,
                };
                window.invoke_add_mark(CaptureAnnotation {
                    geometry,
                    mosaic,
                    ..Default::default()
                });
                window.set_mosaic_pending(false);
            });
        })?;
    window.set_annotation_error(Default::default());
    window.set_mosaic_pending(true);
    Ok(())
}

pub(super) fn output(
    selection: Selection,
    area: Area,
    destination: Destination,
) -> io::Result<Output> {
    let keep_foreground = matches!(
        &destination,
        Destination::Still(StillDestination::Clipboard(origin)) if origin.is_foreground()
    );
    let (index, bounds) = match area {
        Area::Display { index, bounds } => (index, bounds),
        Area::Desktop(composition) => {
            let Destination::Still(destination) = destination else {
                unreachable!("跨屏工具栏只提供静态截图动作");
            };
            return output_desktop(selection, composition, destination, keep_foreground);
        }
    };
    let Selection {
        mut views, started, ..
    } = selection;
    let mut selected = views.swap_remove(index);
    let needs_stream = matches!(destination, Destination::Longshot | Destination::Record);
    let pin_origin = matches!(
        destination,
        Destination::Still(
            StillDestination::Pin | StillDestination::Editor | StillDestination::Clipboard(_)
        )
    )
    .then(|| {
        let (display_name, display_scale) = view_monitor_info(&selected);
        capture_pin_origin_for_display(
            display_name,
            selected.frame.geometry(),
            bounds,
            display_scale,
            desktop_rect_is_logical(),
        )
    });
    let output = selected.frame.output.take().expect("选区来自冻结帧");
    let window_id = if needs_stream && output.uses_portal() {
        Some(
            selected
                .window
                .window()
                .with_winit_window(|window| window.id())
                .expect("截图确认事件来自已映射的窗口"),
        )
    } else {
        None
    };
    let region = needs_stream
        .then(|| output.select(bounds))
        .transpose()
        .map_err(io::Error::other)?;
    let (marks, corner_radius, decontaminate_corners, watermark) = if needs_stream {
        (Vec::new(), 0.0, false, DocumentWatermark::default())
    } else {
        let radius = selected.window.get_corner_radius().max(0) as f32;
        let clean = radius > 0.0
            && (selected.window.get_snapped_window() >= 0
                || selected.window.get_visual_snapped_selection()
                || selected.window.get_corner_auto_detected());
        (
            selected
                .window
                .get_marks()
                .iter()
                .map(OutputMark::from)
                .collect(),
            radius,
            clean,
            watermark_from_window(&selected.window),
        )
    };
    let job = OutputJob {
        region,
        bounds,
        marks,
        corner_radius,
        decontaminate_corners,
        watermark,
        pin_origin,
        pixels: selected.frame.pixels.clone(),
        destination,
    };
    if let Some(window_id) = window_id {
        views.clear();
        // 先提交透明画面，避免合成器用带选框的旧画面播放窗口关闭动画。
        selected.window.set_blank(true);
        selected
            .window
            .window()
            .with_winit_window(|native| native.request_redraw());
        slint::Timer::single_shot(Duration::from_secs(1), move || {
            post(Event::CaptureOverlayClearTimedOut(started));
        });
        return Ok(Output::Closing(Box::new(PendingOutput {
            window_id,
            started,
            clearing_overlay: Some(selected),
            job,
        })));
    }
    let output = if keep_foreground {
        views.push(selected);
        Output::Clipboard(ClipboardViews::hold(views))
    } else {
        drop(views);
        drop(selected);
        Output::Started
    };
    job.start()?;
    Ok(output)
}

fn output_desktop(
    selection: Selection,
    composition: Composition,
    destination: StillDestination,
    keep_foreground: bool,
) -> io::Result<Output> {
    let pin_origin = matches!(
        destination,
        StillDestination::Pin | StillDestination::Editor | StillDestination::Clipboard(_)
    )
    .then(|| {
        let desktop_sel = composition.selection();
        let anchor = desktop_anchor_view(&selection.views, desktop_sel);
        let (anchor_name, anchor_scale) = anchor.map_or((None, 1.0), view_monitor_info);
        let anchor_geometry = anchor.map_or_else(
            || DesktopRect {
                x: desktop_sel.left.floor() as i32,
                y: desktop_sel.top.floor() as i32,
                width: ((desktop_sel.right - desktop_sel.left).ceil() as u32).max(1),
                height: ((desktop_sel.bottom - desktop_sel.top).ceil() as u32).max(1),
            },
            |view| view.frame.geometry(),
        );
        capture_pin_origin_for_desktop(
            desktop_sel,
            anchor_name,
            anchor_geometry,
            anchor_scale,
            desktop_rect_is_logical(),
        )
    });
    let snapshot = DesktopSnapshot::new(&selection.views, composition);
    let output = if keep_foreground {
        Output::Clipboard(ClipboardViews::hold(selection.views))
    } else {
        drop(selection);
        Output::Started
    };
    thread::Builder::new()
        .name("clippy-screenshot-output".into())
        .spawn(move || {
            let started = Instant::now();
            finish_still(
                Ok(snapshot.render()),
                &[],
                0.0,
                DocumentWatermark::default(),
                pin_origin,
                destination,
                started,
            );
        })?;
    Ok(output)
}

struct DesktopSnapshot {
    composition: Composition,
    frames: Vec<(OutputGeometry, SharedPixelBuffer<Rgba8Pixel>)>,
}

impl DesktopSnapshot {
    fn new(views: &[View], composition: Composition) -> Self {
        let frames = views
            .iter()
            .filter(|view| composition.intersects(view.frame.geometry()))
            .map(|view| (view.frame.output_geometry(), view.frame.pixels.clone()))
            .collect();
        Self {
            composition,
            frames,
        }
    }

    fn render(self) -> RgbaImage {
        self.composition
            .render(self.frames.iter().map(|(output, pixels)| Frame {
                output: *output,
                rgba: pixels.as_bytes(),
            }))
    }
}

impl OutputJob {
    fn start(self) -> io::Result<()> {
        let Self {
            region,
            bounds,
            marks,
            corner_radius,
            decontaminate_corners,
            watermark,
            pin_origin,
            pixels,
            destination,
        } = self;
        thread::Builder::new()
            .name("clippy-screenshot-output".into())
            .spawn(move || {
                let started = Instant::now();
                let (width, height) = (pixels.width(), pixels.height());
                if matches!(destination, Destination::Record) {
                    let region = region.expect("录屏需要续采选区");
                    post(Event::RecordingStart(
                        capture::pixel_rect(width, height, bounds).map(
                            |[left, top, right, bottom]| (region, (right - left, bottom - top)),
                        ),
                    ));
                    return;
                }
                let mut result = capture::crop_rgba(pixels.as_bytes(), width, height, bounds);
                if corner_radius > 0.0 {
                    if let Ok(cropped) = result.as_mut() {
                        let should_clean = decontaminate_corners
                            || capture::pixel_rect(width, height, bounds)
                                .ok()
                                .and_then(|[left, top, right, bottom]| {
                                    let full = ImageBuffer::<image::Rgba<u8>, _>::from_raw(
                                        width,
                                        height,
                                        pixels.as_bytes(),
                                    )?;
                                    Some(
                                        detect_window_corner_radius(
                                            &full,
                                            (left, top, right - left, bottom - top),
                                            true,
                                        )
                                        .radius
                                            > 0,
                                    )
                                })
                                .unwrap_or(false);
                        if should_clean {
                            decontaminate_window_corners(cropped, corner_radius);
                        }
                    }
                }
                match destination {
                    Destination::Still(destination) => finish_still(
                        result,
                        &marks,
                        corner_radius,
                        watermark,
                        pin_origin,
                        destination,
                        started,
                    ),
                    Destination::Longshot => {
                        let region = region.expect("长截图需要续采选区");
                        post(Event::LongshotStart(result.map(|image| (region, image))))
                    }
                    Destination::Record => unreachable!(),
                }
            })?;
        Ok(())
    }
}

fn finish_still(
    result: Result<RgbaImage>,
    marks: &[OutputMark],
    corner_radius: f32,
    watermark: DocumentWatermark,
    pin_origin: Option<PinOrigin>,
    destination: StillDestination,
    started: Instant,
) {
    match destination {
        StillDestination::File(target) => post(Event::CaptureFinished(
            result.and_then(|image| {
                let image = render_marks(image, marks, corner_radius, watermark)?;
                let path = save_png(&image, &target)?;
                Ok(message("Saved to {0}", &[&path.display()]))
            }),
            started,
        )),
        StillDestination::Clipboard(origin) => post(Event::CaptureClipboard(
            result.and_then(|image| render_marks(image, marks, corner_radius, watermark)),
            started,
            origin,
            pin_origin,
        )),
        StillDestination::Editor => post(Event::EditorOpen(
            result.and_then(|image| edit_project(image, marks, corner_radius, watermark)),
            pin_origin,
        )),
        StillDestination::Pin => post(Event::CapturePin(
            result.and_then(|image| edit_project(image, marks, corner_radius, watermark)),
            pin_origin,
        )),
        StillDestination::Recognize => post(Event::CaptureRecognize(
            result
                .and_then(|image| render_marks(image, marks, corner_radius, watermark))
                .map(Arc::new),
        )),
        StillDestination::Formula => post(Event::CaptureFormula(
            result
                .and_then(|image| render_marks(image, marks, corner_radius, watermark))
                .map(Arc::new),
        )),
    }
}

fn make_project(
    source: Arc<RgbaImage>,
    marks: &[OutputMark],
    corner_radius: f32,
    watermark: DocumentWatermark,
) -> Result<ImageProject> {
    let mut editor = Editor::new(source);
    if corner_radius > 0.0 || !watermark.is_default() {
        editor.set_adjustments(Adjustments {
            corner_radius,
            watermark,
            ..Adjustments::default()
        });
    }
    for mark in marks {
        let geometry = &mark.geometry;
        let ink = geometry.ink;
        let color = format!("#{:02x}{:02x}{:02x}", ink.red(), ink.green(), ink.blue());
        let endpoints = [[geometry.x0, geometry.y0], [geometry.x1, geometry.y1]];
        match geometry.tool {
            CaptureTool::Step => {
                editor
                    .annotate_step(
                        &endpoints,
                        &color,
                        geometry.stroke,
                        Some(geometry.step_number.max(1) as u32),
                    )
                    .map_err(anyhow::Error::msg)?;
            }
            CaptureTool::Text => {
                editor
                    .annotate_text(
                        [geometry.x0, geometry.y0],
                        &color,
                        geometry.stroke,
                        &mark.text,
                        geometry.capsule,
                    )
                    .map_err(anyhow::Error::msg)?;
            }
            other => {
                let tool = match other {
                    CaptureTool::Rectangle => Tool::Rectangle,
                    CaptureTool::Ellipse => Tool::Ellipse,
                    CaptureTool::Line => Tool::Line,
                    CaptureTool::Arrow => Tool::Arrow,
                    CaptureTool::Highlight => Tool::Highlight,
                    CaptureTool::Pen => Tool::Pen,
                    CaptureTool::Mosaic => Tool::Mosaic,
                    CaptureTool::Spotlight => Tool::Spotlight,
                    CaptureTool::Select
                    | CaptureTool::Object
                    | CaptureTool::Eraser
                    | CaptureTool::Text
                    | CaptureTool::Step => {
                        unreachable!("非标注或已处理分支")
                    }
                };
                let points = if other == CaptureTool::Pen {
                    mark.points.as_slice()
                } else {
                    &endpoints
                };
                editor
                    .annotate(tool, points, &color, geometry.stroke, &mark.text)
                    .map_err(anyhow::Error::msg)?;
            }
        }
    }
    Ok(editor.snapshot())
}

fn render_marks(
    image: RgbaImage,
    marks: &[OutputMark],
    corner_radius: f32,
    watermark: DocumentWatermark,
) -> Result<RgbaImage> {
    if marks.is_empty() && corner_radius <= 0.0 && watermark.mode == WatermarkMode::Off {
        return Ok(image);
    }
    make_project(Arc::new(image), marks, corner_radius, watermark)?
        .render()
        .map_err(anyhow::Error::msg)
}

fn edit_project(
    image: RgbaImage,
    marks: &[OutputMark],
    corner_radius: f32,
    watermark: DocumentWatermark,
) -> Result<EditedCapture> {
    let needs_render =
        !marks.is_empty() || corner_radius > 0.0 || watermark.mode != WatermarkMode::Off;
    let source = Arc::new(image);
    let project = make_project(source.clone(), marks, corner_radius, watermark)?;
    let rendered = if !needs_render {
        source
    } else {
        Arc::new(project.render().map_err(anyhow::Error::msg)?)
    };
    Ok((rendered, project))
}

pub(super) fn save_png(image: &RgbaImage, target: &SaveTarget) -> Result<PathBuf> {
    save_rgba(image.as_raw(), image.width(), image.height(), target)
}

#[cfg(target_os = "linux")]
pub(super) fn system_screenshot(
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<Option<RgbaImage>> {
    use clippy_capture::{image_validation::decode_strict_png, project::MAX_SOURCE_PNG_BYTES};
    use io::Read;
    use std::sync::atomic::Ordering;

    let Some(path) = capture::system_screenshot()? else {
        return Ok(None);
    };
    if cancelled.load(Ordering::Acquire) {
        return Ok(None);
    }
    let metadata = path
        .metadata()
        .context(tr("Cannot read the system screenshot").to_owned())?;
    anyhow::ensure!(
        metadata.is_file() && metadata.len() <= MAX_SOURCE_PNG_BYTES as u64,
        tr("The system screenshot is not a regular PNG within the size limit").to_owned()
    );
    let mut png = Vec::new();
    fs::File::open(path)?
        .take(MAX_SOURCE_PNG_BYTES as u64 + 1)
        .read_to_end(&mut png)?;
    let image = decode_strict_png(&png, MAX_SOURCE_PNG_BYTES, "System screenshot")
        .map_err(anyhow::Error::msg)?;
    Ok(Some(image))
}

pub(super) fn save_screens(target: SaveTarget) -> io::Result<()> {
    thread::Builder::new()
        .name("clippy-screenshot-save".into())
        .spawn(move || {
            let started = Instant::now();
            let result = capture::freeze().and_then(|outputs| {
                let mut paths = Vec::with_capacity(outputs.len());
                for screen in outputs {
                    let image = screen.pixels;
                    let saved = save_rgba(&image.rgba, image.width, image.height, &target)
                        .with_context(|| {
                            message(
                                "Saved {0} screen(s). Could not save {1}",
                                &[&paths.len(), &screen.output.name()],
                            )
                        })?;
                    paths.push(saved.display().to_string());
                }
                Ok(message("Saved {0}", &[&paths.join(", ")]))
            });
            post(Event::CaptureFinished(result, started));
        })?;
    Ok(())
}

fn save_rgba(rgba: &[u8], width: u32, height: u32, target: &SaveTarget) -> Result<PathBuf> {
    commit_png(
        target,
        |file| {
            PngEncoder::new_with_quality(file, CompressionType::Fast, FilterType::Adaptive)
                .write_image(rgba, width, height, ExtendedColorType::Rgba8)?;
            Ok(())
        },
        || Ok(()),
    )
}

pub(super) fn commit_png(
    target: &SaveTarget,
    write: impl FnOnce(&mut fs::File) -> Result<()>,
    before_commit: impl FnOnce() -> Result<()>,
) -> Result<PathBuf> {
    fs::create_dir_all(&target.directory)?;
    let stem = target.filename_stem("clippy-screenshot");
    let mut staging = tempfile::Builder::new()
        .prefix(".clippy-save-")
        .tempfile_in(&target.directory)?;
    write(staging.as_file_mut())?;
    staging.as_file().sync_all()?;
    before_commit()?;
    for candidate in filename_candidates(&stem) {
        let path = target.directory.join(candidate);
        match staging.persist_noclobber(&path) {
            Ok(_) => return Ok(path),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                staging = error.file
            }
            Err(error) => return Err(error.error.into()),
        }
    }
    anyhow::bail!(tr("Too many screenshots with the same filename").to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn overlay_and_crop_share_one_immutable_source_buffer() {
        let source: clippy_platform::capture::FrozenPixels =
            RgbaImage::from_fn(4, 2, |x, y| Rgba([x as u8, y as u8, 32, 127])).into();
        let original = Arc::downgrade(&source.rgba);
        let pixels = overlay_pixels(source);
        assert!(original.upgrade().is_none());
        let display = slint::Image::from_rgba8(pixels.clone()).to_rgba8().unwrap();
        assert!(std::ptr::eq(display.as_bytes(), pixels.as_bytes()));
        let crop = capture::crop_rgba(
            pixels.as_bytes(),
            pixels.width(),
            pixels.height(),
            [0.5, 0.5, 0.75, 1.0],
        )
        .unwrap();
        assert_eq!(crop.dimensions(), (1, 1));
        assert_eq!(crop.get_pixel(0, 0).0, [2, 1, 32, 127]);
    }

    #[test]
    fn commits_complete_pngs_without_overwriting_or_leaving_staging_files() {
        let temporary = tempfile::tempdir().unwrap();
        let target = SaveTarget {
            directory: temporary.path().into(),
            template: "test".into(),
        };
        let original = RgbaImage::from_pixel(3, 2, Rgba([141, 54, 77, 105]));
        let replacement = RgbaImage::from_pixel(1, 2, Rgba([50, 53, 51, 255]));
        let first = save_png(&original, &target).unwrap();
        let second = save_png(&replacement, &target).unwrap();
        assert_eq!(first.file_name().unwrap(), "test.png");
        assert_eq!(second.file_name().unwrap(), "test-2.png");
        assert_eq!(image::open(first).unwrap().into_rgba8(), original);
        assert_eq!(image::open(second).unwrap().into_rgba8(), replacement);
        assert_eq!(fs::read_dir(temporary.path()).unwrap().count(), 2);
    }

    #[test]
    fn capture_pin_origin_maps_logical_and_physical_displays_accurately() {
        // Wayland / macOS：DesktopRect 已经是逻辑坐标，HiDPI 1.5x 下 1920x1200 显示器选择 25%..75% 应直接映射为逻辑宽高。
        let wayland_geo = DesktopRect {
            x: 1920,
            y: 0,
            width: 1920,
            height: 1200,
        };
        let reversed_bounds = [0.75, 0.5, 0.25, 0.25];
        let wayland_origin = capture_pin_origin_for_display(
            Some("DP-2".into()),
            wayland_geo,
            reversed_bounds,
            1.5,
            true,
        );
        assert_eq!(wayland_origin.logical_size, (960.0, 300.0));
        assert_eq!(wayland_origin.placement.x, 1920.0 + 480.0);
        assert_eq!(wayland_origin.placement.y, 300.0);
        assert_eq!(wayland_origin.placement.display_x, 1920.0);
        assert_eq!(wayland_origin.placement.display_width, 1920.0);
        assert_eq!(wayland_origin.placement.display_scale, 1.5);

        // X11 / Windows：DesktopRect 是物理像素，2.0x 下 3840x2160 屏应折算成 1920x1080 逻辑尺寸与位置。
        let win_geo = DesktopRect {
            x: 3840,
            y: 0,
            width: 3840,
            height: 2160,
        };
        let win_origin = capture_pin_origin_for_display(
            Some("DISPLAY2".into()),
            win_geo,
            [0.25, 0.25, 0.5, 0.75],
            2.0,
            false,
        );
        assert_eq!(win_origin.logical_size, (480.0, 540.0));
        assert_eq!(win_origin.placement.x, 1920.0 + 480.0);
        assert_eq!(win_origin.placement.y, 270.0);
        assert_eq!(win_origin.placement.display_x, 1920.0);
        assert_eq!(win_origin.placement.display_width, 1920.0);

        // 跨屏选区应保留完整跨越宽高及左上方锚定屏幕。
        let cross = DesktopSelection::between([1600.0, 200.0], [2300.0, 650.0]);
        let anchor_geo = DesktopRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let cross_origin =
            capture_pin_origin_for_desktop(cross, Some("eDP-1".into()), anchor_geo, 1.0, true);
        assert_eq!(cross_origin.logical_size, (700.0, 450.0));
        assert_eq!(
            (cross_origin.placement.x, cross_origin.placement.y),
            (1600.0, 200.0)
        );
    }
}
