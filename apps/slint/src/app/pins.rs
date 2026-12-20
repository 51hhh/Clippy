use super::{capture, clipboard, editor, image_project, post, settings, use_app, App, Event};
use crate::{
    locale::{message, tr},
    CanvasBox, ClippyTheme, PinAdjustmentsWindow, PinEditBarWindow, PinnedWindow,
};
use anyhow::{anyhow, Context, Result};
use clippy_capture::{
    editor::{Adjustments, Editor, ImageProject},
    project,
};
use clippy_core::{clipboard::strip_html_tags, image_output::SaveTarget, models::ContentType};
use clippy_storage::{
    BoundedImageData, PinWorkspaceGroup, PinWorkspaceItemWrite, PinWorkspacePresentation,
    StorageClient, StorageDispatchError, StorageEngine, StorageError, StoredImageRevision,
    StoredPinPlacement, StoredPinWorkspaceContent, StoredPinWorkspaceItem,
    StoredPinWorkspaceSummary,
};
use image::RgbaImage;
use slint::winit_030::{
    winit::{
        dpi::PhysicalPosition,
        event::{ElementState, MouseButton, TouchPhase, WindowEvent},
        keyboard::ModifiersState,
        window::WindowLevel,
    },
    EventResult, WinitWindowAccessor,
};
#[cfg(target_os = "macos")]
use slint::LogicalPosition as SlintLogicalPosition;
use slint::{
    CloseRequestResponse, ComponentHandle, LogicalSize, PhysicalPosition as SlintPhysicalPosition,
    Timer,
};
#[cfg(target_os = "linux")]
use std::sync::Mutex;
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

mod detached;
mod layout;
mod workspace;
#[cfg(target_os = "macos")]
use layout::clamped_logical_position;
#[cfg(not(target_os = "macos"))]
use layout::fallback_physical_position;
pub(super) use layout::PinOrigin;
use layout::{
    clamp_wayland_position, edit_toggle_window_delta, fit_initial_viewport, max_zoom_for,
    normalize_opacity, normalize_zoom_for, persist_zoom, pin_layout, placement_for_capture_origin,
    restore_physical_position, sanitize_display_name, saved_monitor_logical_size, scaled_viewport,
    wheel_steps, wheel_zoom_multiplier, MonitorGeometry, PinLayout, PinOriginRegistry,
    EDIT_CHROME_H, WHEEL_OPACITY_STEP, ZOOM_CHANGE_EPSILON,
};
use workspace::Workspace;

type Library = (Vec<PinWorkspaceGroup>, Vec<StoredPinWorkspaceSummary>);

const PRESENTATION_DEBOUNCE: Duration = Duration::from_millis(40);
const PRESENTATION_RETRY_DELAY: Duration = Duration::from_millis(25);

pub(super) enum Message {
    Workspace,
    CloseWorkspace,
    Library(Result<Library, StorageError>),
    Filter(String),
    CreateGroup(String),
    RenameGroup(i64, String),
    DeleteGroup(i64),
    Viewport(Range<usize>),
    Thumbnail(i64, Result<Option<RgbaImage>>),
    Move(i64, Option<i64>),
    Remove(i64),
    Updated(Result<(), StorageError>),
    FlushPresentation(i64),
    PresentationSaved(i64, Result<(), StorageError>),
    Open(i64),
    Ready(Result<Prepared>),
    Created(PinRequest, Result<Prepared>),
    PinClip(i64),
    PinLatest,
    LatestPinReady(Result<Option<i64>, StorageError>),
    ClipReady(i64, Result<PinInput, StorageError>),
    History(i64, ImageDestination),
    HistoryReady(ImageDestination, Result<(Arc<RgbaImage>, ImageProject)>),
    View(i64, Action),
    Status(i64, u64, Result<String>),
    Copied(i64, u64, Result<()>),
    EditableSaved(i64, u64, Arc<RgbaImage>, Result<PathBuf>, clipboard::Origin),
    ClearStatus(i64, u64),
    ClearCopied(i64, u64),
    EditRenderSlow(i64, u64),
    EditRendered(i64, u64, Result<RgbaImage>),
    RevisionEncoded(i64, u64, (f64, f64), Result<image_project::EncodedRevision>),
}

#[derive(Clone, Copy)]
pub(super) enum PinRequest {
    Editor(u64),
    Launcher(u64),
    Longshot(u64),
    Formula(u64),
    Capture,
    CaptureEdit,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    SystemScreenshot,
    History,
}

#[derive(Clone, Copy)]
pub(super) enum ImageDestination {
    Viewer,
    Pin,
}

pub(super) enum PinInput {
    Image,
    Text(Box<Prepared>),
}

pub(super) enum Action {
    ToggleEdit,
    ToggleAdjustments,
    DeleteSelected,
    Adjust(Adjustments),
    Undo,
    Redo,
    Sample([f32; 2]),
    Recognize,
    Scan,
    Copy,
    Save,
    SaveEditable,
    Update,
    StepOpacity(i32),
    Resize(f32),
    ZoomBy(f64),
    SyncScale,
    RepositionEditBar,
    RepositionEditBarDeferred(u64),
    EnsureEditBar(u64, usize),
    FinishResizeTransition(u64),
    Close,
}

enum Content {
    Image {
        project: ImageProject,
        rendered: Arc<RgbaImage>,
    },
    Text(String),
}

struct InlineEditor {
    canvas: editor::CanvasSession,
    busy: bool,
    render_generation: u64,
    pending_adjustments: Option<Adjustments>,
}

impl InlineEditor {
    fn from_project(project: &ImageProject) -> Result<Self> {
        let document = Editor::from_project(project.clone()).map_err(anyhow::Error::msg)?;
        Ok(Self {
            canvas: editor::CanvasSession::new(document),
            busy: false,
            render_generation: 0,
            pending_adjustments: None,
        })
    }

    fn sync(&self, window: &PinnedWindow) {
        let (width, height) = self.canvas.document.source_dimensions();
        let adj = self.canvas.document.adjustments();
        window.set_source_width(width.max(1) as f32);
        window.set_source_height(height.max(1) as f32);
        window.set_grayscale_value(adj.grayscale);
        window.set_brightness_value(adj.brightness);
        window.set_contrast_value(adj.contrast);
        window.set_saturation_value(adj.saturation);
        window.set_corner_value(adj.corner_radius);
        window.set_watermark_mode(editor::watermark_mode_index(&adj.watermark));
        window.set_watermark_text(adj.watermark.text.clone().into());
        window.set_watermark_include_date(adj.watermark.include_date);
        window.set_watermark_opacity(adj.watermark.opacity);
        window.set_next_step_number(self.canvas.next_step_number());
        window.set_can_undo(self.canvas.document.can_undo());
        window.set_can_redo(self.canvas.document.has_redo());
        window.set_selected_object(self.canvas.selected_box());
    }

    fn clear_draft(window: &PinnedWindow) {
        window.set_draft_active(false);
        window.set_draft_path(Default::default());
        window.set_draft_label(Default::default());
    }

    fn apply_draft(&self, window: &PinnedWindow, tool: usize) {
        let preview = self.canvas.draft_preview(
            tool,
            window.get_selected_color().max(0) as usize,
            window.get_stroke_value(),
            window.get_annotation_text().as_str(),
        );
        window.set_draft_color(preview.color);
        window.set_draft_box(preview.bounds);
        window.set_draft_path(preview.path.into());
        window.set_draft_label(preview.label.into());
        window.set_draft_kind(preview.kind);
        window.set_draft_active(preview.active);
    }

    fn start_render(&mut self, id: i64, window: &PinnedWindow) {
        static NEXT_RENDER_GENERATION: AtomicU64 = AtomicU64::new(1);
        let generation = NEXT_RENDER_GENERATION.fetch_add(1, Ordering::Relaxed);
        self.render_generation = generation;
        self.busy = true;
        // 常规渲染在 10~35ms 内完成；仅在耗时超过 120ms 时显示忙态与提示，避免工具栏和状态框闪灰。
        Timer::single_shot(Duration::from_millis(120), move || {
            send(Message::EditRenderSlow(id, generation));
        });
        let project = self.canvas.document.snapshot();
        if let Err(error) = thread::Builder::new()
            .name("clippy-pin-render".into())
            .spawn(move || {
                let result = project.render().map_err(anyhow::Error::msg);
                drop(project);
                crate::memory::reclaim_unused();
                send(Message::EditRendered(id, generation, result));
            })
        {
            self.busy = false;
            InlineEditor::clear_draft(window);
            window.set_busy(false);
            window.set_status(message("Could not render image: {0}", &[&error]).into());
        }
    }
}

pub(super) struct Prepared {
    id: i64,
    content: Content,
    presentation: PinWorkspacePresentation,
    viewport: (f64, f64),
    initial_image_offset_x: f64,
    start_editing: bool,
}

struct View {
    window: PinnedWindow,
    content: Content,
    viewport: (f64, f64),
    editor: Option<InlineEditor>,
    edit_bar: Option<PinEditBarWindow>,
    adjustments_window: Option<PinAdjustmentsWindow>,
}

impl Drop for View {
    fn drop(&mut self) {
        if let Some(adj) = self.adjustments_window.take() {
            let _ = adj.hide();
        }
        if let Some(bar) = self.edit_bar.take() {
            let _ = bar.hide();
        }
        self.window.set_picture(slint::Image::default());
        let _ = self.window.hide();
    }
}

struct ClosingFlush {
    rev_gen: u64,
    project: ImageProject,
    old_viewport: (f64, f64),
    old_pixels: (u32, u32),
}

#[derive(Default)]
pub(super) struct Pins {
    workspace: Option<Workspace>,
    views: HashMap<i64, View>,
    next_instance_id: u64,
    view_instances: HashMap<i64, u64>,
    closing_flushes: HashMap<(i64, u64), ClosingFlush>,
    writing: bool,
    thumbnail_pending: bool,
    // 修订代次放在 Pins 上而不是 View.editor，避免用户画完立刻关窗时丢失尚未写回 SQLite 的修订。
    revision_generations: HashMap<i64, u64>,
    status_generations: HashMap<i64, u64>,
    copy_generations: HashMap<i64, u64>,
    resize_generations: HashMap<i64, u64>,
    ensure_bar_generations: HashMap<i64, u64>,
    reposition_generations: HashMap<i64, u64>,
    // 滚轮缩放/透明度和窗口拖拽按贴图 ID 合并去抖，避免打满 StorageClient 有界队列。
    presentation_in_flight: HashSet<i64>,
    pending_presentations: HashMap<i64, PinWorkspacePresentation>,
    presentation_flush_scheduled: HashSet<i64>,
    origins: PinOriginRegistry,
    #[cfg(target_os = "linux")]
    placement_generations: Arc<Mutex<HashMap<i64, u64>>>,
    aux_placement: detached::AuxPlacementTrackers,
}

fn send(message: Message) {
    post(Event::Pins(message));
}

fn parse_id(id: &slint::SharedString) -> i64 {
    id.parse().expect("工作区模型持有数据库 ID")
}

fn pin_window_title(id: i64) -> String {
    format!("Clippy Pin #{id}")
}

fn inline_edit_chrome(window: &PinnedWindow) -> (bool, bool) {
    let detached = window.get_edit_dock_detached();
    (
        window.get_editing() && !detached,
        window.get_show_adjustments() && !detached,
    )
}

fn bump_pin_generation(generations: &mut HashMap<i64, u64>, id: i64) -> u64 {
    let entry = generations.entry(id).or_insert(0);
    *entry += 1;
    *entry
}

fn edit_inline_sync(id: i64, edit: impl FnOnce(&mut View, &mut InlineEditor)) {
    use_app(|app| {
        let Some(view) = app.pins.views.get_mut(&id) else {
            return;
        };
        if !view.window.get_editing() {
            return;
        }
        if view.editor.is_none() {
            if let Content::Image { project, .. } = &view.content {
                match InlineEditor::from_project(project) {
                    Ok(inline) => {
                        inline.sync(&view.window);
                        view.editor = Some(inline);
                    }
                    Err(error) => {
                        view.window.set_status(error.to_string().into());
                        return;
                    }
                }
            }
        }
        let mut editor_opt = view.editor.take();
        if let Some(inline) = editor_opt.as_mut() {
            if !inline.busy {
                edit(view, inline);
            }
        }
        view.editor = editor_opt;
        detached::sync_view_aux_windows(view);
    });
}

fn connect_pin_events(id: i64, window: &PinnedWindow) {
    let mut modifiers = ModifiersState::empty();
    let mut cursor: Option<PhysicalPosition<f64>> = None;
    let mut pixel_accum_y = 0.0_f64;
    let mut last_scale: Option<f64> = None;
    settings::connect_window_events(
        window,
        PinnedWindow::invoke_drag_contains,
        move |window, event| {
            match event {
                WindowEvent::ModifiersChanged(value) => {
                    modifiers = value.state();
                }
                WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                    if scale_factor.is_finite()
                        && *scale_factor > 0.0
                        && last_scale.is_none_or(|prev| (prev - *scale_factor).abs() > 1e-4)
                    {
                        last_scale = Some(*scale_factor);
                        send(Message::View(id, Action::SyncScale));
                    }
                }
                WindowEvent::Resized(physical_size) => {
                    if window.get_resize_transition() {
                        let scale_factor = f64::from(window.window().scale_factor()).max(0.5);
                        let logical = physical_size.to_logical::<f32>(scale_factor);
                        let expected_w = window.get_expected_window_width();
                        let expected_h = window.get_expected_window_height();
                        if (logical.width - expected_w).abs() <= 2.5
                            && (logical.height - expected_h).abs() <= 2.5
                        {
                            window.set_resize_transition(false);
                        }
                    } else if !clippy_platform::session::is_wayland()
                        && window.get_editing()
                        && window.get_edit_dock_detached()
                    {
                        send(Message::View(id, Action::RepositionEditBar));
                    }
                }
                WindowEvent::Moved(_) => {
                    if !clippy_platform::session::is_wayland()
                        && window.get_editing()
                        && window.get_edit_dock_detached()
                    {
                        send(Message::View(id, Action::RepositionEditBar));
                    }
                }
                WindowEvent::Focused(false) => {
                    modifiers = ModifiersState::empty();
                    pixel_accum_y = 0.0;
                }
                WindowEvent::CursorMoved { position, .. } => {
                    cursor = Some(*position);
                }
                WindowEvent::CursorLeft { .. } => {
                    cursor = None;
                    pixel_accum_y = 0.0;
                }
                WindowEvent::MouseInput {
                    state: ElementState::Pressed,
                    button: MouseButton::Right,
                    ..
                } => {
                    let scale_factor = f64::from(window.window().scale_factor()).max(0.5);
                    if let Some(position) = cursor {
                        let logical = position.to_logical::<f32>(scale_factor);
                        if window.invoke_context_menu_contains(logical.x, logical.y) {
                            window.invoke_open_context_menu(logical.x, logical.y);
                            return EventResult::PreventDefault;
                        }
                    }
                }
                WindowEvent::MouseWheel { delta, phase, .. } => {
                    if window.get_context_menu_open() {
                        window.invoke_dismiss_context_menu();
                    }
                    if matches!(phase, TouchPhase::Started) {
                        pixel_accum_y = 0.0;
                    }
                    let scale_factor = f64::from(window.window().scale_factor()).max(0.5);
                    let allowed = cursor.is_none_or(|position| {
                        let logical = position.to_logical::<f32>(scale_factor);
                        window.invoke_wheel_contains(logical.x, logical.y)
                    });
                    if !allowed {
                        return EventResult::Propagate;
                    }
                    let opacity_modifier = modifiers.control_key()
                        || (cfg!(target_os = "macos") && modifiers.super_key());
                    if opacity_modifier {
                        let steps = wheel_steps(*delta, scale_factor, &mut pixel_accum_y);
                        if steps == 0 {
                            return if pixel_accum_y.abs() > f64::EPSILON {
                                EventResult::PreventDefault
                            } else {
                                EventResult::Propagate
                            };
                        }
                        send(Message::View(id, Action::StepOpacity(steps)));
                        return EventResult::PreventDefault;
                    }
                    if !window.get_locked() {
                        pixel_accum_y = 0.0;
                        if let Some(factor) = wheel_zoom_multiplier(*delta, scale_factor) {
                            send(Message::View(id, Action::ZoomBy(factor)));
                            return EventResult::PreventDefault;
                        }
                    }
                }
                _ => {}
            }
            EventResult::Propagate
        },
    );
}

impl Pins {
    pub(super) fn has_active_ui(&self) -> bool {
        self.workspace.is_some() || !self.views.is_empty() || self.writing
    }

    pub(super) fn set_theme(&self, theme: i32) {
        if let Some(workspace) = &self.workspace {
            workspace.window.global::<ClippyTheme>().set_index(theme);
        }
        for view in self.views.values() {
            view.window.global::<ClippyTheme>().set_index(theme);
            if let Some(bar) = &view.edit_bar {
                bar.global::<ClippyTheme>().set_index(theme);
            }
            if let Some(adj) = &view.adjustments_window {
                adj.global::<ClippyTheme>().set_index(theme);
            }
        }
    }

    pub(super) fn refresh_language(&self) {
        let labels = editor::tool_labels();
        for view in self.views.values() {
            view.window.set_tools(labels.clone());
            if let Some(bar) = &view.edit_bar {
                bar.set_tools(labels.clone());
            }
        }
    }

    pub(super) fn set_editable_save_available(&self, available: bool) {
        for view in self.views.values() {
            view.window.set_editable_save_available(available);
        }
    }

    pub(super) fn set_ocr_enabled(&self, enabled: bool) {
        for view in self.views.values() {
            view.window.set_ocr_enabled(enabled);
        }
    }

    fn next_revision_generation(&mut self, id: i64) -> u64 {
        let entry = self.revision_generations.entry(id).or_insert(0);
        *entry += 1;
        *entry
    }

    fn is_current_revision(&self, id: i64, generation: u64) -> bool {
        self.revision_generations.get(&id).copied() == Some(generation)
    }

    fn next_view_instance(&mut self, id: i64) -> u64 {
        self.next_instance_id += 1;
        let instance = self.next_instance_id;
        self.view_instances.insert(id, instance);
        instance
    }

    fn view_instance(&self, id: i64) -> u64 {
        self.view_instances.get(&id).copied().unwrap_or(0)
    }

    fn is_current_instance(&self, id: i64, instance: u64) -> bool {
        self.view_instances.get(&id).copied() == Some(instance)
    }

    fn queue_presentation(&mut self, id: i64, state: PinWorkspacePresentation) -> bool {
        self.pending_presentations.insert(id, state);
        !self.presentation_in_flight.contains(&id) && self.presentation_flush_scheduled.insert(id)
    }

    fn take_presentation_for_dispatch(&mut self, id: i64) -> Option<PinWorkspacePresentation> {
        if self.presentation_in_flight.contains(&id) {
            return None;
        }
        let state = self.pending_presentations.remove(&id)?;
        self.presentation_in_flight.insert(id);
        Some(state)
    }

    fn requeue_after_queue_full(&mut self, id: i64, state: PinWorkspacePresentation) -> bool {
        self.presentation_in_flight.remove(&id);
        self.pending_presentations.entry(id).or_insert(state);
        self.presentation_flush_scheduled.insert(id)
    }

    fn finish_presentation_write(&mut self, id: i64) -> bool {
        self.presentation_in_flight.remove(&id);
        self.pending_presentations.contains_key(&id)
    }

    fn cancel_pending_presentation(&mut self, id: i64) {
        self.pending_presentations.remove(&id);
        self.presentation_flush_scheduled.remove(&id);
    }

    fn bump_status_generation(&mut self, id: i64) -> u64 {
        let entry = self.status_generations.entry(id).or_insert(0);
        *entry += 1;
        *entry
    }

    fn show_status_toast(&mut self, id: i64, text: String, error: bool) {
        let generation = self.bump_status_generation(id);
        let Some(view) = self.views.get(&id) else {
            return;
        };
        view.window.set_status(text.clone().into());
        if !text.is_empty() {
            let delay = Duration::from_millis(if error { 4000 } else { 2200 });
            Timer::single_shot(delay, move || send(Message::ClearStatus(id, generation)));
        }
    }

    fn show_copied_feedback(&mut self, id: i64) {
        let generation = bump_pin_generation(&mut self.copy_generations, id);
        if let Some(view) = self.views.get(&id) {
            view.window.set_copied_feedback(true);
            detached::sync_view_aux_windows(view);
            Timer::single_shot(Duration::from_millis(1000), move || {
                send(Message::ClearCopied(id, generation))
            });
        }
    }

    pub(super) fn has_focused_window(&self) -> bool {
        let has_native_focus = |window: &slint::Window| {
            window.with_winit_window(|native| native.has_focus()) == Some(true)
        };
        let workspace_focused = self
            .workspace
            .as_ref()
            .is_some_and(|workspace| has_native_focus(workspace.window.window()));
        let view_focused = self.views.values().any(|view| {
            has_native_focus(view.window.window())
                || view
                    .edit_bar
                    .as_ref()
                    .is_some_and(|bar| has_native_focus(bar.window()))
                || view
                    .adjustments_window
                    .as_ref()
                    .is_some_and(|adj| has_native_focus(adj.window()))
        });
        self.writing || workspace_focused || view_focused
    }

    pub(super) fn remember_origin(&mut self, image: &RgbaImage, origin: PinOrigin) {
        self.origins.remember(image, origin);
    }

    pub(super) fn create(
        &mut self,
        request: PinRequest,
        project: ImageProject,
        rendered: Arc<RgbaImage>,
        storage: StorageClient,
    ) -> Result<()> {
        self.create_with_origin(request, project, rendered, storage, false, None)
    }

    pub(super) fn create_with_editing(
        &mut self,
        request: PinRequest,
        project: ImageProject,
        rendered: Arc<RgbaImage>,
        storage: StorageClient,
        start_editing: bool,
    ) -> Result<()> {
        self.create_with_origin(request, project, rendered, storage, start_editing, None)
    }

    pub(super) fn create_with_origin(
        &mut self,
        request: PinRequest,
        project: ImageProject,
        rendered: Arc<RgbaImage>,
        storage: StorageClient,
        start_editing: bool,
        origin: Option<PinOrigin>,
    ) -> Result<()> {
        anyhow::ensure!(!self.writing, tr("A pin is being saved").to_owned());
        let origin = origin.or_else(|| {
            matches!(request, PinRequest::History | PinRequest::Launcher(_))
                .then(|| self.origins.lookup(&rendered))
                .flatten()
        });
        thread::Builder::new()
            .name("clippy-pin-output".into())
            .spawn(move || {
                let encoded = image_project::EncodedRevision::encode(&project, &rendered);
                match encoded {
                    Ok((encoded, _)) => {
                        let (viewport, presentation, initial_image_offset_x) = if let Some(origin) =
                            origin
                        {
                            let layout_editing =
                                start_editing && !detached::detached_mode_supported();
                            let captured = placement_for_capture_origin(&origin, layout_editing);
                            (
                                (
                                    origin.logical_size.0.max(1.0),
                                    origin.logical_size.1.max(1.0),
                                ),
                                PinWorkspacePresentation {
                                    placement: Some(captured.placement),
                                    ..new_presentation()
                                },
                                captured.image_offset_x,
                            )
                        } else {
                            (
                                fit_initial_viewport(rendered.width(), rendered.height()),
                                new_presentation(),
                                0.0,
                            )
                        };
                        let prepared_presentation = presentation.clone();
                        let result = storage.execute(
                            move |db| store_pin(db, &encoded, &presentation, viewport),
                            move |result| {
                                send(Message::Created(
                                    request,
                                    result
                                        .map(|id| Prepared {
                                            id,
                                            content: Content::Image { project, rendered },
                                            presentation: prepared_presentation,
                                            viewport,
                                            initial_image_offset_x,
                                            start_editing,
                                        })
                                        .map_err(Into::into),
                                ))
                            },
                        );
                        if let Err(error) = result {
                            send(Message::Created(request, Err(error.into())));
                        }
                    }
                    Err(error) => send(Message::Created(request, Err(error))),
                }
            })?;
        self.writing = true;
        Ok(())
    }

    fn workspace(&mut self, theme: i32) -> Result<()> {
        if let Some(workspace) = self.workspace.as_ref() {
            workspace.window.global::<ClippyTheme>().set_index(theme);
            return Ok(workspace.window.show()?);
        }
        self.workspace = Some(Workspace::open(theme)?);
        Ok(())
    }

    fn report(&self, error: impl std::fmt::Display) {
        if let Some(workspace) = self.workspace.as_ref() {
            workspace.window.set_status(error.to_string().into());
        } else {
            eprintln!("{error}");
        }
    }

    #[cfg(target_os = "linux")]
    fn bump_placement_generation(&self, id: i64) -> u64 {
        detached::bump_generation_map(&self.placement_generations, id)
    }

    #[cfg(target_os = "linux")]
    fn clear_placement_generation(&self, id: i64) {
        if let Ok(mut map) = self.placement_generations.lock() {
            map.remove(&id);
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn clear_placement_generation(&self, _id: i64) {}

    fn apply_presentation(
        &self,
        id: i64,
        window: &PinnedWindow,
        position: Option<(i32, i32)>,
        on_show: bool,
    ) {
        let movement = match position {
            Some(pos) => detached::WaylandMove::Absolute(pos),
            None => detached::WaylandMove::Keep,
        };
        let timing = if on_show {
            detached::WaylandPlaceTiming::Immediate
        } else {
            detached::WaylandPlaceTiming::Update
        };
        self.apply_presentation_with_timing(id, window, movement, timing);
    }

    fn apply_presentation_with_move(
        &self,
        id: i64,
        window: &PinnedWindow,
        movement: detached::WaylandMove,
        on_show: bool,
    ) {
        let timing = if on_show {
            detached::WaylandPlaceTiming::Immediate
        } else {
            detached::WaylandPlaceTiming::Update
        };
        self.apply_presentation_with_timing(id, window, movement, timing);
    }

    fn apply_presentation_with_timing(
        &self,
        #[allow(unused_variables)] id: i64,
        window: &PinnedWindow,
        #[allow(unused_variables)] movement: detached::WaylandMove,
        #[allow(unused_variables)] timing: detached::WaylandPlaceTiming,
    ) {
        let above = window.get_above();
        let locked = window.get_locked();
        window.window().with_winit_window(|native| {
            native.set_window_level(if above {
                WindowLevel::AlwaysOnTop
            } else {
                WindowLevel::Normal
            });
            native.set_resizable(!locked);
        });

        #[cfg(target_os = "linux")]
        if clippy_platform::session::is_gnome() && clippy_platform::session::is_wayland() {
            let generation = self.bump_placement_generation(id);
            let marker = pin_window_title(id);
            let pid = std::process::id();
            detached::spawn_gnome_placement_worker(
                &self.placement_generations,
                id,
                generation,
                marker.clone(),
                above,
                timing,
                move || match movement {
                    detached::WaylandMove::Keep => None,
                    detached::WaylandMove::Absolute(pos) => Some(pos),
                    detached::WaylandMove::Delta((dx, dy)) => {
                        clippy_platform::gnome_extension::window_origin(pid, &marker)
                            .ok()
                            .flatten()
                            .map(|(cx, cy)| (cx + dx, cy + dy))
                    }
                },
            );
        }
    }

    fn show(
        &mut self,
        prepared: Prepared,
        theme: i32,
        editable_save_available: bool,
        ocr_enabled: bool,
    ) -> Result<()> {
        let id = prepared.id;
        let use_detached = prepared.start_editing && detached::detached_mode_supported();
        let aux_trackers = self.aux_placement.clone();
        if let Some(view) = self.views.get_mut(&id) {
            view.window.global::<ClippyTheme>().set_index(theme);
            view.window
                .set_editable_save_available(editable_save_available);
            view.window.set_ocr_enabled(ocr_enabled);
            if prepared.start_editing {
                if let Content::Image { project, .. } = &view.content {
                    if view.editor.is_none() {
                        view.editor = Some(InlineEditor::from_project(project)?);
                    }
                    if let Some(inline) = view.editor.as_mut() {
                        inline.sync(&view.window);
                    }
                    view.window.set_edit_dock_detached(use_detached);
                    view.window.set_editing(true);
                    resize_for_window(&view.window, view.viewport);
                }
            }
            let window = view.window.clone_strong();
            window.show()?;
            self.apply_presentation(id, &window, None, false);
            if prepared.start_editing && use_detached {
                let mut need_schedule = false;
                if let Some(view) = self.views.get_mut(&id) {
                    let monitor = current_monitor_logical_size(&view.window);
                    let layout = pin_layout(
                        view.viewport,
                        f64::from(view.window.get_zoom()),
                        true,
                        false,
                        false,
                        monitor,
                    );
                    if let Some(anchor) = detached::resolve_detached_anchor(
                        id,
                        &view.window,
                        None,
                        Some((layout.width, layout.height)),
                    ) {
                        let above = view.window.get_above();
                        let bar = match view.edit_bar.take() {
                            Some(existing) => {
                                existing.global::<ClippyTheme>().set_index(theme);
                                detached::sync_edit_bar(&view.window, &existing);
                                let bar_rect =
                                    layout::detached_edit_bar_rect(anchor.pin(), anchor.monitor());
                                detached::place_aux_window(
                                    &aux_trackers,
                                    id,
                                    detached::AUX_SLOT_EDIT_BAR,
                                    detached::pin_edit_bar_title(id),
                                    existing.window(),
                                    bar_rect,
                                    &anchor,
                                    above,
                                    false,
                                )?;
                                existing
                            }
                            None => detached::open_edit_bar_at(
                                &aux_trackers,
                                id,
                                &view.window,
                                theme,
                                &anchor,
                            )?,
                        };
                        view.edit_bar = Some(bar);
                        detached::sync_view_aux_windows(view);
                    } else {
                        need_schedule = true;
                    }
                }
                if need_schedule {
                    let generation = bump_pin_generation(&mut self.ensure_bar_generations, id);
                    detached::schedule_ensure_edit_bar(id, generation, 0);
                }
            }
            return Ok(());
        }

        let window = PinnedWindow::new()?;
        window.global::<ClippyTheme>().set_index(theme);
        window.set_window_title(pin_window_title(id).into());
        window.set_editable_save_available(editable_save_available);
        window.set_ocr_enabled(ocr_enabled);
        window.set_tools(editor::tool_labels());
        window.set_text_tool_index(editor::text_tool_index() as i32);
        window.set_step_tool_index(editor::step_tool_index() as i32);
        window.set_object_tool_index(editor::OBJECT_TOOL as i32);
        window.set_eraser_tool_index(editor::ERASER_TOOL as i32);
        window.set_crop_tool_index(editor::CROP_TOOL as i32);
        window.set_pick_tool_index(editor::PICK_TOOL as i32);
        window.set_edit_dock_detached(use_detached);

        let mut inline_editor = None;
        match &prepared.content {
            Content::Image { project, rendered } => {
                window.set_picture(editor::to_slint(rendered));
                window.set_has_image(true);
                window.set_image_has_alpha(image_has_alpha(rendered));
                if prepared.start_editing {
                    let inline = InlineEditor::from_project(project)?;
                    inline.sync(&window);
                    window.set_editing(true);
                    inline_editor = Some(inline);
                }
            }
            Content::Text(text) => window.set_body(text.clone().into()),
        }

        let state = prepared.presentation;
        let zoom = normalize_zoom_for(state.scale, window.get_has_image());
        let opacity = normalize_opacity(state.opacity);
        window.set_zoom(zoom as f32);
        window.set_opacity_value(opacity as f32);
        window.set_locked(state.locked);
        window.set_above(state.above);
        window.set_image_offset_x(prepared.initial_image_offset_x as f32);
        let initial_monitor = saved_monitor_logical_size(state.placement.as_ref());
        resize_with_monitor(&window, prepared.viewport, zoom, true, initial_monitor);

        window.on_update_pin(move || send(Message::View(id, Action::Update)));
        window.on_resize_pin(move |scale| send(Message::View(id, Action::Resize(scale))));
        window.on_edit_pin(move || send(Message::View(id, Action::ToggleEdit)));
        window.on_toggle_adjustments(move || send(Message::View(id, Action::ToggleAdjustments)));
        window.on_recognize_pin(move || send(Message::View(id, Action::Recognize)));
        window.on_scan_pin(move || send(Message::View(id, Action::Scan)));
        window.on_copy_pin(move || send(Message::View(id, Action::Copy)));
        window.on_save_pin(move || send(Message::View(id, Action::Save)));
        window.on_save_editable_pin(move || send(Message::View(id, Action::SaveEditable)));
        window.on_workspace(|| send(Message::Workspace));
        window.on_close_pin(move || send(Message::View(id, Action::Close)));
        window.on_tool_changed(move |tool| {
            use_app(|app| {
                let Some(view) = app.pins.views.get_mut(&id) else {
                    return;
                };
                if !view.window.get_editing() {
                    return;
                }
                if let Some(inline) = view.editor.as_mut() {
                    if inline.canvas.tool_changed(tool as usize) {
                        view.window.set_selected_object(CanvasBox::default());
                    }
                }
                detached::sync_view_aux_windows(view);
            });
        });
        window.on_start_stroke(move |x, y, px, py, tool| {
            edit_inline_sync(id, |view, inline| {
                let tool = tool as usize;
                inline.pending_adjustments = None;
                InlineEditor::clear_draft(&view.window);
                match inline.canvas.start_stroke(x, y, px, py, tool) {
                    editor::StartOutcome::Unchanged => {}
                    editor::StartOutcome::SelectionChanged => {
                        view.window
                            .set_selected_object(inline.canvas.selected_box());
                    }
                    editor::StartOutcome::Draft => {
                        view.window.set_selected_object(CanvasBox::default());
                        inline.apply_draft(&view.window, tool);
                    }
                    editor::StartOutcome::Rendered => {
                        view.window.set_selected_object(CanvasBox::default());
                        inline.start_render(id, &view.window);
                    }
                }
            });
        });
        window.on_move_stroke(move |x, y, tool| {
            edit_inline_sync(id, |view, inline| {
                let tool = tool as usize;
                if inline.canvas.move_stroke(x, y, tool) {
                    inline.apply_draft(&view.window, tool);
                }
            });
        });
        window.on_finish_stroke(move |x, y, tool, color, size, text| {
            edit_inline_sync(id, |view, inline| {
                inline.pending_adjustments = None;
                match inline.canvas.finish_stroke(
                    x,
                    y,
                    tool as usize,
                    color.max(0) as usize,
                    size,
                    text.as_str(),
                ) {
                    editor::FinishOutcome::Unchanged => InlineEditor::clear_draft(&view.window),
                    editor::FinishOutcome::SelectionChanged => {
                        InlineEditor::clear_draft(&view.window);
                        view.window
                            .set_selected_object(inline.canvas.selected_box());
                    }
                    editor::FinishOutcome::Rendered => inline.start_render(id, &view.window),
                    editor::FinishOutcome::Sample(point) => {
                        InlineEditor::clear_draft(&view.window);
                        send(Message::View(id, Action::Sample(point)));
                    }
                    editor::FinishOutcome::Error(error) => {
                        InlineEditor::clear_draft(&view.window);
                        view.window.set_status(error.into());
                    }
                }
            });
        });
        window.on_submit_text(move |x, y, color, size, text, capsule| {
            edit_inline_sync(id, |view, inline| {
                inline.pending_adjustments = None;
                match inline.canvas.submit_text(
                    x,
                    y,
                    color.max(0) as usize,
                    size,
                    text.as_str(),
                    capsule,
                ) {
                    editor::FinishOutcome::Unchanged => InlineEditor::clear_draft(&view.window),
                    editor::FinishOutcome::SelectionChanged => {
                        InlineEditor::clear_draft(&view.window);
                        view.window
                            .set_selected_object(inline.canvas.selected_box());
                    }
                    editor::FinishOutcome::Rendered => inline.start_render(id, &view.window),
                    editor::FinishOutcome::Sample(point) => {
                        InlineEditor::clear_draft(&view.window);
                        send(Message::View(id, Action::Sample(point)));
                    }
                    editor::FinishOutcome::Error(error) => {
                        InlineEditor::clear_draft(&view.window);
                        view.window.set_status(error.into());
                    }
                }
            });
        });
        window.on_reset_step(move || {
            edit_inline_sync(id, |view, inline| {
                inline.canvas.reset_step_counter();
                view.window
                    .set_next_step_number(inline.canvas.next_step_number());
            });
        });
        window.on_cancel_gesture(move || {
            edit_inline_sync(id, |view, inline| {
                inline.pending_adjustments = None;
                inline.canvas.cancel_gesture();
                InlineEditor::clear_draft(&view.window);
            });
        });
        window.on_delete_selected(move || send(Message::View(id, Action::DeleteSelected)));
        window.on_undo(move || send(Message::View(id, Action::Undo)));
        window.on_redo(move || send(Message::View(id, Action::Redo)));
        window.on_adjustments(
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

        connect_pin_events(id, &window);
        window.window().on_close_requested(move || {
            send(Message::View(id, Action::Close));
            CloseRequestResponse::KeepWindowShown
        });

        let (pre_editing, pre_adjustments) = inline_edit_chrome(&window);
        let pre_layout = pin_layout(
            prepared.viewport,
            zoom,
            window.get_has_image(),
            pre_editing,
            pre_adjustments,
            initial_monitor.or_else(|| current_monitor_logical_size(&window)),
        );
        position_window_non_wayland(&window, state.placement.as_ref(), pre_layout);
        let pre_wayland_pos = state
            .placement
            .as_ref()
            .map(|saved| clamp_wayland_position(saved, (pre_layout.width, pre_layout.height)));
        #[cfg(target_os = "linux")]
        let pre_registered = clippy_platform::gnome_extension::prepare_window_placement(
            std::process::id(),
            &pin_window_title(id),
            pre_wayland_pos,
            window.get_above(),
        )
        .unwrap_or(false);
        #[cfg(not(target_os = "linux"))]
        let pre_registered = false;
        window.show()?;
        let (layout_editing, layout_adjustments) = inline_edit_chrome(&window);
        let layout = pin_layout(
            prepared.viewport,
            zoom,
            window.get_has_image(),
            layout_editing,
            layout_adjustments,
            initial_monitor.or_else(|| current_monitor_logical_size(&window)),
        );
        position_window_non_wayland(&window, state.placement.as_ref(), layout);
        let wayland_pos = state
            .placement
            .as_ref()
            .map(|saved| clamp_wayland_position(saved, (layout.width, layout.height)));
        let movement = match wayland_pos {
            Some(pos) => detached::WaylandMove::Absolute(pos),
            None => detached::WaylandMove::Keep,
        };
        let timing = if pre_registered && wayland_pos == pre_wayland_pos {
            detached::WaylandPlaceTiming::PreRegistered
        } else {
            detached::WaylandPlaceTiming::Immediate
        };
        self.apply_presentation_with_timing(id, &window, movement, timing);

        let mut edit_bar = None;
        if prepared.start_editing && use_detached {
            let known_wayland = pre_registered
                .then_some(wayland_pos)
                .flatten()
                .map(|(x, y)| (x, y, layout.width, layout.height));
            if let Some(anchor) = detached::resolve_detached_anchor(
                id,
                &window,
                known_wayland,
                Some((layout.width, layout.height)),
            ) {
                edit_bar = Some(detached::open_edit_bar_at(
                    &aux_trackers,
                    id,
                    &window,
                    theme,
                    &anchor,
                )?);
            } else {
                let generation = bump_pin_generation(&mut self.ensure_bar_generations, id);
                detached::schedule_ensure_edit_bar(id, generation, 0);
            }
        }

        self.next_view_instance(id);
        self.views.insert(
            id,
            View {
                window,
                content: prepared.content,
                viewport: prepared.viewport,
                editor: inline_editor,
                edit_bar,
                adjustments_window: None,
            },
        );
        Ok(())
    }
}

fn new_presentation() -> PinWorkspacePresentation {
    PinWorkspacePresentation {
        scale: 1.0,
        opacity: 1.0,
        locked: false,
        above: true,
        placement: None,
    }
}

fn store_clip_pin(db: &StorageEngine, id: i64) -> Result<PinInput, StorageError> {
    let clip = db.get_clip_detail_by_id(id)?;
    if clip.is_sensitive {
        return Err(StorageError::PinWorkspaceInvariant(
            tr("Sensitive clipboard items cannot be pinned").into(),
        ));
    }
    if clip.content_type == ContentType::Image {
        return Ok(PinInput::Image);
    }
    let presentation = new_presentation();
    let viewport = (370.0, 240.0);
    let pin = db.upsert_pin_workspace_item(PinWorkspaceItemWrite {
        id: None,
        group_id: None,
        revision_id: None,
        content_type: clip.content_type,
        text_content: clip.text_content.as_deref(),
        html_content: clip.html_content.as_deref(),
        content_hash: &clip.content_hash,
        content_width: viewport.0,
        content_height: viewport.1,
        scale: presentation.scale,
        opacity: presentation.opacity,
        locked: presentation.locked,
        above: presentation.above,
        placement: None,
    })?;
    let text = clip
        .text_content
        .unwrap_or_else(|| strip_html_tags(clip.html_content.as_deref().unwrap_or_default()));
    Ok(PinInput::Text(Box::new(Prepared {
        id: pin,
        content: Content::Text(text),
        presentation,
        viewport,
        initial_image_offset_x: 0.0,
        start_editing: false,
    })))
}

fn store_pin(
    db: &StorageEngine,
    data: &image_project::EncodedRevision,
    state: &PinWorkspacePresentation,
    size: (f64, f64),
) -> Result<i64, StorageError> {
    let revision = data.register(db)?;
    db.upsert_pin_workspace_item(PinWorkspaceItemWrite {
        id: None,
        group_id: None,
        revision_id: Some(revision),
        content_type: ContentType::Image,
        text_content: None,
        html_content: None,
        content_hash: &data.rendered_hash,
        content_width: size.0,
        content_height: size.1,
        scale: state.scale,
        opacity: state.opacity,
        locked: state.locked,
        above: state.above,
        placement: state.placement.as_ref(),
    })
}

fn decode_revision(revision: StoredImageRevision) -> Result<(Arc<RgbaImage>, ImageProject)> {
    let project = image_project::decode_revision(revision)?;
    let image = Arc::new(project.render().map_err(anyhow::Error::msg)?);
    Ok((image, project))
}

fn prepare(item: StoredPinWorkspaceItem) -> Result<Prepared> {
    let content = match item.content {
        StoredPinWorkspaceContent::Image { revision, .. } => {
            let (rendered, project) = decode_revision(revision)?;
            Content::Image { project, rendered }
        }
        StoredPinWorkspaceContent::Snapshot {
            text_content,
            html_content,
            ..
        } => Content::Text(
            text_content
                .unwrap_or_else(|| strip_html_tags(html_content.as_deref().unwrap_or_default())),
        ),
    };
    Ok(Prepared {
        id: item.id,
        content,
        viewport: (item.content_width, item.content_height),
        presentation: PinWorkspacePresentation {
            scale: item.scale,
            opacity: item.opacity,
            locked: item.locked,
            above: item.above,
            placement: item.placement,
        },
        initial_image_offset_x: 0.0,
        start_editing: false,
    })
}

fn image_has_alpha(image: &RgbaImage) -> bool {
    image.pixels().any(|pixel| pixel[3] < u8::MAX)
}

fn current_monitor_logical_size(window: &PinnedWindow) -> Option<(f64, f64)> {
    window
        .window()
        .with_winit_window(|native| {
            let monitor = native
                .current_monitor()
                .or_else(|| native.primary_monitor())
                .or_else(|| native.available_monitors().next())?;
            let size = monitor.size();
            #[cfg(target_os = "linux")]
            if clippy_platform::session::is_wayland() {
                // Wayland 下 wl_output 只暴露整数倍缩放，真实逻辑屏宽需用 Fractional Scale 计算。
                let factor = f64::from(window.window().scale_factor()).max(0.5);
                return Some((
                    f64::from(size.width) / factor,
                    f64::from(size.height) / factor,
                ));
            }
            let factor = monitor.scale_factor().max(0.5);
            Some((
                f64::from(size.width) / factor,
                f64::from(size.height) / factor,
            ))
        })
        .flatten()
}

fn position_window_non_wayland(
    window: &PinnedWindow,
    placement: Option<&StoredPinPlacement>,
    layout: PinLayout,
) {
    if clippy_platform::session::is_wayland() {
        return;
    }
    let Some(saved) = placement else {
        return;
    };
    let resolved = window
        .window()
        .with_winit_window(|native| {
            let monitors: Vec<MonitorGeometry> = native
                .available_monitors()
                .filter_map(|item| {
                    let size = item.size();
                    if size.width == 0 || size.height == 0 {
                        return None;
                    }
                    let pos = item.position();
                    Some(MonitorGeometry {
                        name: item.name(),
                        pos: (pos.x, pos.y),
                        size: (size.width, size.height),
                        scale_factor: item.scale_factor(),
                    })
                })
                .collect();
            let primary = native.primary_monitor().and_then(|item| item.name());
            restore_physical_position(
                saved,
                &monitors,
                primary.as_deref(),
                (layout.width, layout.height),
            )
        })
        .flatten();
    if let Some((x, y)) = resolved {
        window
            .window()
            .set_position(SlintPhysicalPosition::new(x, y));
    } else {
        #[cfg(target_os = "macos")]
        {
            let (lx, ly) = clamped_logical_position(saved, (layout.width, layout.height));
            window
                .window()
                .set_position(SlintLogicalPosition::new(lx as f32, ly as f32));
        }
        #[cfg(not(target_os = "macos"))]
        {
            let (px, py) = fallback_physical_position(saved, (layout.width, layout.height));
            window
                .window()
                .set_position(SlintPhysicalPosition::new(px, py));
        }
    }
}

fn shift_window_position_non_wayland(
    window: &PinnedWindow,
    dx: f64,
    dy: f64,
    new_layout: PinLayout,
) {
    if clippy_platform::session::is_wayland() || (dx.abs() < 0.5 && dy.abs() < 0.5) {
        return;
    }
    #[cfg(target_os = "macos")]
    let target = window
        .window()
        .with_winit_window(|native| {
            let pos = native.outer_position().ok()?;
            let monitor = native
                .current_monitor()
                .or_else(|| native.primary_monitor())
                .or_else(|| native.available_monitors().next());
            let factor = monitor
                .as_ref()
                .map(|m| m.scale_factor().max(0.5))
                .unwrap_or(1.0);
            let logical = pos.to_logical::<f64>(factor);
            let mut nx = logical.x + dx;
            let mut ny = logical.y + dy;
            if let Some(monitor) = monitor {
                let m_pos = monitor.position().to_logical::<f64>(factor);
                let m_size = monitor.size().to_logical::<f64>(factor);
                if m_size.width >= new_layout.width {
                    nx = nx.clamp(m_pos.x, m_pos.x + m_size.width - new_layout.width);
                }
                if m_size.height >= new_layout.height {
                    ny = ny.clamp(m_pos.y, m_pos.y + m_size.height - new_layout.height);
                }
            }
            Some((nx, ny))
        })
        .flatten();
    #[cfg(target_os = "macos")]
    if let Some((nx, ny)) = target {
        window
            .window()
            .set_position(SlintLogicalPosition::new(nx as f32, ny as f32));
    }

    #[cfg(not(target_os = "macos"))]
    let target = window
        .window()
        .with_winit_window(|native| {
            let pos = native.outer_position().ok()?;
            let monitor = native
                .current_monitor()
                .or_else(|| native.primary_monitor())
                .or_else(|| native.available_monitors().next());
            let factor = monitor
                .as_ref()
                .map(|m| m.scale_factor().max(0.5))
                .unwrap_or(1.0);
            let mut nx = pos.x + (dx * factor).round() as i32;
            let mut ny = pos.y + (dy * factor).round() as i32;
            if let Some(monitor) = monitor {
                let m_pos = monitor.position();
                let m_size = monitor.size();
                let win_w = (new_layout.width * factor).round() as i32;
                let win_h = (new_layout.height * factor).round() as i32;
                let mon_w = i32::try_from(m_size.width).unwrap_or(i32::MAX);
                let mon_h = i32::try_from(m_size.height).unwrap_or(i32::MAX);
                if mon_w >= win_w {
                    nx = nx.clamp(m_pos.x, m_pos.x + mon_w - win_w);
                }
                if mon_h >= win_h {
                    ny = ny.clamp(m_pos.y, m_pos.y + mon_h - win_h);
                }
            }
            Some((nx, ny))
        })
        .flatten();
    #[cfg(not(target_os = "macos"))]
    if let Some((nx, ny)) = target {
        window
            .window()
            .set_position(SlintPhysicalPosition::new(nx, ny));
    }
}

fn window_logical_size(window: &PinnedWindow) -> Option<(f64, f64)> {
    window
        .window()
        .with_winit_window(|native| {
            let physical = native.inner_size();
            if physical.width == 0 || physical.height == 0 {
                return None;
            }
            let factor = f64::from(window.window().scale_factor()).max(0.5);
            let size = physical.to_logical::<f64>(factor);
            (size.width > 0.5 && size.height > 0.5).then_some((size.width, size.height))
        })
        .flatten()
}

fn clamp_expand_left_shift_non_wayland(window: &PinnedWindow, target_width: f64) -> f64 {
    if clippy_platform::session::is_wayland() {
        return 0.0;
    }
    window
        .window()
        .with_winit_window(|native| {
            let Ok(pos) = native.outer_position() else {
                return 0.0;
            };
            let Some(monitor) = native
                .current_monitor()
                .or_else(|| native.primary_monitor())
                .or_else(|| native.available_monitors().next())
            else {
                return 0.0;
            };
            let factor = monitor.scale_factor().max(0.5);
            let mon_pos = monitor.position().to_logical::<f64>(factor);
            let mon_size = monitor.size().to_logical::<f64>(factor);
            if mon_size.width < target_width {
                return 0.0;
            }
            let cur_x = pos.to_logical::<f64>(factor).x;
            let max_x = mon_pos.x + mon_size.width - target_width;
            if cur_x > max_x {
                (max_x - cur_x).round()
            } else {
                0.0
            }
        })
        .unwrap_or(0.0)
}

fn apply_pin_layout(window: &PinnedWindow, layout: PinLayout, resize_window: bool) {
    window.set_desired_width(layout.desired_width);
    window.set_edit_dock_overlay(layout.dock_overlay);
    if resize_window {
        window
            .window()
            .set_size(LogicalSize::new(layout.width as f32, layout.height as f32));
    }
}

fn begin_resize_transition(
    window: &PinnedWindow,
    layout: PinLayout,
    target_editing: bool,
    old_size: (f64, f64),
) -> bool {
    let size_will_change =
        (old_size.0 - layout.width).abs() >= 1.5 || (old_size.1 - layout.height).abs() >= 1.5;
    if size_will_change {
        let locked_canvas_h = if target_editing && !layout.dock_overlay {
            (layout.height - EDIT_CHROME_H).max(1.0)
        } else {
            layout.height.max(1.0)
        };
        window.set_locked_image_width(layout.image_width as f32);
        window.set_locked_image_height(locked_canvas_h as f32);
        window.set_expected_window_width(layout.width as f32);
        window.set_expected_window_height(layout.height as f32);
        window.set_resize_transition(true);
    } else {
        window.set_resize_transition(false);
    }
    size_will_change
}

fn settle_or_schedule_resize_transition(
    resize_generations: &mut HashMap<i64, u64>,
    id: i64,
    window: &PinnedWindow,
    layout: PinLayout,
    size_will_change: bool,
) {
    if !size_will_change {
        return;
    }
    let settled = window_logical_size(window)
        .is_some_and(|(w, h)| (w - layout.width).abs() <= 2.5 && (h - layout.height).abs() <= 2.5);
    if settled {
        window.set_resize_transition(false);
    } else {
        let entry = resize_generations.entry(id).or_insert(0);
        *entry += 1;
        let resize_gen = *entry;
        Timer::single_shot(Duration::from_millis(180), move || {
            send(Message::View(
                id,
                Action::FinishResizeTransition(resize_gen),
            ));
        });
    }
}

fn resize_with_monitor(
    window: &PinnedWindow,
    viewport: (f64, f64),
    scale: f64,
    force_size: bool,
    monitor: Option<(f64, f64)>,
) {
    let (layout_editing, layout_adjustments) = inline_edit_chrome(window);
    let layout = pin_layout(
        viewport,
        scale,
        window.get_has_image(),
        layout_editing,
        layout_adjustments,
        monitor.or_else(|| current_monitor_logical_size(window)),
    );
    let resize_window = force_size
        || window
            .window()
            .with_winit_window(|native| {
                let factor = f64::from(window.window().scale_factor()).max(0.5);
                let current = native.inner_size().to_logical::<f64>(factor);
                (current.width - layout.width).abs() >= 1.5
                    || (current.height - layout.height).abs() >= 1.5
            })
            .unwrap_or(true);
    apply_pin_layout(window, layout, resize_window);
}

fn resize_for_window(window: &PinnedWindow, viewport: (f64, f64)) {
    resize_with_monitor(window, viewport, f64::from(window.get_zoom()), false, None);
}

fn presentation(window: &PinnedWindow) -> PinWorkspacePresentation {
    let placement = window
        .window()
        .with_winit_window(|native| {
            let monitor = native.current_monitor()?;
            let scale = if cfg!(target_os = "linux") && clippy_platform::session::is_wayland() {
                f64::from(window.window().scale_factor()).max(0.5)
            } else {
                monitor.scale_factor().max(0.5)
            };
            let position = native.outer_position().ok()?.to_logical::<f64>(scale);
            let origin = monitor.position().to_logical::<f64>(scale);
            let size = monitor.size().to_logical::<f64>(scale);
            if size.width <= 0.0 || size.height <= 0.0 {
                return None;
            }
            Some(StoredPinPlacement {
                x: position.x,
                y: position.y,
                display_name: sanitize_display_name(monitor.name()),
                display_x: origin.x,
                display_y: origin.y,
                display_width: size.width,
                display_height: size.height,
                display_scale: scale,
            })
        })
        .flatten();
    PinWorkspacePresentation {
        scale: persist_zoom(f64::from(window.get_zoom())),
        opacity: normalize_opacity(f64::from(window.get_opacity_value())),
        above: window.get_above(),
        locked: window.get_locked(),
        placement,
    }
}

fn view_is_busy(view: &View) -> bool {
    view.editor.as_ref().is_some_and(|inline| inline.busy)
}

impl App {
    fn refresh_pins(&self) {
        if self.pins.workspace.is_some() {
            if let Err(error) = self.storage.client().execute(
                |db| Ok((db.list_pin_groups()?, db.list_pin_workspace_summaries()?)),
                |result| send(Message::Library(result)),
            ) {
                self.pins.report(error);
            }
        }
    }

    pub(super) fn pin_message(&mut self, message: Message) {
        let result = self.handle_pins(message);
        if let Err(error) = result {
            self.status(error.to_string());
            self.pins.report(error);
        }
    }

    fn handle_pins(&mut self, message: Message) -> Result<()> {
        let theme = settings::theme_index(&self.config.theme);
        match message {
            Message::Workspace => {
                self.pins.workspace(theme)?;
                self.refresh_pins();
            }
            Message::CloseWorkspace => {
                if let Some(workspace) = self.pins.workspace.take() {
                    workspace.window.hide()?;
                }
                self.schedule_idle_reclaim();
            }
            Message::Library(result) => {
                if let Some(workspace) = &mut self.pins.workspace {
                    workspace.update(result?, &self.pins.views);
                }
                self.request_pin_thumbnail()?;
            }
            Message::Filter(group) => {
                if let Some(workspace) = &mut self.pins.workspace {
                    workspace.filter(group.into());
                }
                self.request_pin_thumbnail()?;
            }
            Message::CreateGroup(name) => self.storage.client().execute(
                move |db| db.create_pin_group(&name).map(|_| ()),
                |result| send(Message::Updated(result)),
            )?,
            Message::RenameGroup(id, name) => self.storage.client().execute(
                move |db| db.rename_pin_group(id, &name).map(|_| ()),
                |result| send(Message::Updated(result)),
            )?,
            Message::DeleteGroup(id) => self.storage.client().execute(
                move |db| db.delete_pin_group(id).map(|_| ()),
                |result| send(Message::Updated(result)),
            )?,
            Message::Viewport(range) => {
                if let Some(workspace) = &mut self.pins.workspace {
                    workspace.viewport(range);
                }
                self.request_pin_thumbnail()?;
            }
            Message::Thumbnail(id, result) => {
                self.pins.thumbnail_pending = false;
                if let Some(workspace) = &mut self.pins.workspace {
                    let image = result.unwrap_or_else(|error| {
                        eprintln!("Pin thumbnail {}: {error}", id);
                        None
                    });
                    workspace.thumbnail_ready(id, image);
                }
                self.request_pin_thumbnail()?;
            }
            Message::Move(id, group) => self.storage.client().execute(
                move |db| db.set_pin_workspace_group(id, group).map(|_| ()),
                |result| send(Message::Updated(result)),
            )?,
            Message::Remove(id) => {
                self.pins.clear_placement_generation(id);
                self.pins.aux_placement.clear_pin(id);
                self.pins.revision_generations.remove(&id);
                self.pins.view_instances.remove(&id);
                self.pins
                    .closing_flushes
                    .retain(|(pin_id, _), _| *pin_id != id);
                self.pins.status_generations.remove(&id);
                self.pins.copy_generations.remove(&id);
                self.pins.resize_generations.remove(&id);
                self.pins.ensure_bar_generations.remove(&id);
                self.pins.reposition_generations.remove(&id);
                self.pins.cancel_pending_presentation(id);
                self.storage.client().execute(
                    move |db| db.delete_pin_workspace_item(id).map(|_| ()),
                    |result| send(Message::Updated(result)),
                )?;
                self.pins.views.remove(&id);
            }
            Message::Updated(result) => {
                result?;
                self.refresh_pins();
            }
            Message::FlushPresentation(id) => {
                self.pins.presentation_flush_scheduled.remove(&id);
                self.flush_pin_state(id)?;
            }
            Message::PresentationSaved(id, result) => {
                let has_more = self.pins.finish_presentation_write(id);
                if has_more {
                    self.flush_pin_state(id)?;
                }
                result?;
                if !has_more {
                    self.refresh_pins();
                }
            }
            Message::Open(id) => {
                if let Some(view) = self.pins.views.get(&id) {
                    let window = view.window.clone_strong();
                    window.show()?;
                    self.pins.apply_presentation(id, &window, None, false);
                    if view.edit_bar.is_some() || view.adjustments_window.is_some() {
                        detached::raise_or_reposition_aux_windows(
                            &self.pins.aux_placement,
                            id,
                            view,
                        );
                    }
                    return Ok(());
                }
                self.storage.client().execute(
                    move |db| db.load_pin_workspace_item(id),
                    |result| {
                        if let Err(error) = thread::Builder::new()
                            .name("clippy-pin-restore".into())
                            .spawn(move || {
                                let result = result.map_err(anyhow::Error::from).and_then(|item| {
                                    prepare(item.context(tr("Pin no longer exists").to_owned())?)
                                });
                                send(Message::Ready(result));
                            })
                        {
                            send(Message::Ready(Err(error.into())));
                        }
                    },
                )?;
            }
            Message::Created(request, result) => {
                self.pins.writing = false;
                let editable = self.config.storage_mode != "memory";
                let ocr = self.config.ocr_enabled;
                let result =
                    result.and_then(|prepared| self.pins.show(prepared, theme, editable, ocr));
                match request {
                    PinRequest::Editor(id) => self.editor_output(
                        id,
                        result.map(|()| "Pinned image added to workspace".to_owned()),
                    ),
                    PinRequest::Longshot(id) => {
                        self.longshot_message(super::longshot::Message::Exported(
                            id,
                            result.map(|()| "Pinned image added to workspace".to_owned()),
                        ))
                    }
                    PinRequest::Launcher(generation) => {
                        self.launcher_pin_created(generation, result)
                    }
                    PinRequest::Formula(id) => {
                        self.vision_message(super::vision::Message::FormulaPinCreated(
                            id,
                            result.map(|()| "Pinned image added to workspace".to_owned()),
                        ))
                    }
                    PinRequest::Capture | PinRequest::CaptureEdit => match result {
                        Ok(()) => self.complete("Pinned image added to workspace"),
                        Err(error) => self.capture_error(error),
                    },
                    PinRequest::SystemScreenshot | PinRequest::History => result?,
                }
                self.refresh_pins();
            }
            Message::Ready(result) => {
                let editable = self.config.storage_mode != "memory";
                self.pins
                    .show(result?, theme, editable, self.config.ocr_enabled)?;
                self.refresh_pins();
            }
            Message::PinClip(id) => self.storage.client().execute(
                move |db| store_clip_pin(db, id),
                move |result| send(Message::ClipReady(id, result)),
            )?,
            Message::PinLatest => self.storage.client().execute(
                |db| db.get_latest_pinnable_clip_id(),
                |result| send(Message::LatestPinReady(result)),
            )?,
            Message::LatestPinReady(result) => match result? {
                Some(id) => self.handle_pins(Message::PinClip(id))?,
                None => {
                    if self.window.is_some() {
                        self.status("No pinnable clipboard item available");
                    } else {
                        self.pins
                            .report(crate::locale::tr("No pinnable clipboard item available"));
                    }
                }
            },
            Message::ClipReady(id, result) => match result? {
                PinInput::Text(pin) => {
                    let editable = self.config.storage_mode != "memory";
                    self.pins
                        .show(*pin, theme, editable, self.config.ocr_enabled)?;
                    self.refresh_pins();
                }
                PinInput::Image => self.handle_pins(Message::History(id, ImageDestination::Pin))?,
            },
            Message::History(id, destination) => {
                enum HistoryLookup {
                    Sensitive,
                    Missing,
                    Revision(StoredImageRevision),
                    Snapshot(clippy_storage::BoundedImageSnapshot),
                }
                self.storage.client().execute(
                    move |db| {
                        let detail = match db.get_clip_detail_by_id(id) {
                            Ok(item) => item,
                            Err(error) if error.is_not_found() => {
                                return Ok(HistoryLookup::Missing);
                            }
                            Err(error) => return Err(error),
                        };
                        if detail.is_sensitive {
                            return Ok(HistoryLookup::Sensitive);
                        }
                        if let Some(revision) = db.get_image_revision_for_clip(id)? {
                            return Ok(HistoryLookup::Revision(revision));
                        }
                        Ok(
                            match db
                                .get_bounded_image_snapshot(id, project::MAX_SOURCE_PNG_BYTES)?
                            {
                                Some(snapshot) if snapshot.is_sensitive => HistoryLookup::Sensitive,
                                Some(snapshot) => HistoryLookup::Snapshot(snapshot),
                                None => HistoryLookup::Missing,
                            },
                        )
                    },
                    move |result| {
                        if let Err(error) = thread::Builder::new()
                            .name("clippy-editor-import".into())
                            .spawn(move || {
                                let result =
                                    result.map_err(anyhow::Error::from).and_then(|snapshot| {
                                        match snapshot {
                                            HistoryLookup::Sensitive => Err(anyhow!(tr(
                                                "Protected clipboard item"
                                            )
                                            .to_owned())),
                                            HistoryLookup::Revision(revision) => {
                                                decode_revision(revision)
                                            }
                                            HistoryLookup::Snapshot(snapshot) => {
                                                let BoundedImageData::Bytes(bytes) = snapshot.image
                                                else {
                                                    return Err(anyhow!(tr(
                                                    "Clipboard image is unavailable or too large"
                                                )
                                                .to_owned()));
                                                };
                                                let source = Arc::new(
                                                    project::decode_png(
                                                        &bytes,
                                                        project::MAX_SOURCE_PNG_BYTES,
                                                        "Clipboard image",
                                                    )
                                                    .map_err(anyhow::Error::msg)?,
                                                );
                                                Ok((source.clone(), Editor::new(source).snapshot()))
                                            }
                                            HistoryLookup::Missing => {
                                                Err(anyhow!(tr("Clipboard image no longer exists")
                                                    .to_owned()))
                                            }
                                        }
                                    });
                                send(Message::HistoryReady(destination, result));
                            })
                        {
                            send(Message::HistoryReady(destination, Err(error.into())));
                        }
                    },
                )?;
            }
            Message::HistoryReady(destination, result) => {
                let (image, project) = result?;
                match destination {
                    ImageDestination::Viewer => {
                        self.open_viewer_project(image, project)?;
                        self.hide();
                    }
                    ImageDestination::Pin => self.pins.create(
                        PinRequest::History,
                        project,
                        image,
                        self.storage.client(),
                    )?,
                }
            }
            Message::View(id, action) => self.pin_action(id, action)?,
            Message::Status(id, instance, result) => {
                if !self.pins.is_current_instance(id, instance) {
                    return Ok(());
                }
                match result {
                    Ok(text) => self.pins.show_status_toast(id, text, false),
                    Err(error) => self.pins.show_status_toast(id, error.to_string(), true),
                }
            }
            Message::Copied(id, instance, result) => {
                if !self.pins.is_current_instance(id, instance) {
                    return Ok(());
                }
                match result {
                    Ok(()) => {
                        self.pins.show_copied_feedback(id);
                        self.pins
                            .show_status_toast(id, tr("Copied").to_owned(), false);
                    }
                    Err(error) => self.pins.show_status_toast(id, error.to_string(), true),
                }
            }
            Message::EditableSaved(id, instance, image, result, origin) => {
                if !self.pins.is_current_instance(id, instance) {
                    return Ok(());
                }
                match result {
                    Ok(path) => {
                        let copied_path = path.clone();
                        let clipboard_result = self.clipboard.submit_origin(
                            clipboard::Request::WriteImage {
                                image,
                                finish: Box::new(move |result| {
                                    send(Message::Status(
                                        id,
                                        instance,
                                        Ok(super::editor::editable_save_status(
                                            &copied_path,
                                            result,
                                        )),
                                    ))
                                }),
                            },
                            origin,
                        );
                        if let Err(error) = clipboard_result {
                            self.pins.show_status_toast(
                                id,
                                super::editor::editable_save_status(&path, Err(error)),
                                false,
                            );
                        }
                    }
                    Err(error) => self.pins.show_status_toast(id, error.to_string(), true),
                }
            }
            Message::ClearStatus(id, generation) => {
                if self.pins.status_generations.get(&id).copied() == Some(generation) {
                    if let Some(view) = self.pins.views.get(&id).filter(|view| !view_is_busy(view))
                    {
                        view.window.set_status(Default::default());
                    }
                }
            }
            Message::ClearCopied(id, generation) => {
                if self.pins.copy_generations.get(&id).copied() == Some(generation) {
                    if let Some(view) = self.pins.views.get(&id) {
                        view.window.set_copied_feedback(false);
                        detached::sync_view_aux_windows(view);
                    }
                }
            }
            Message::EditRenderSlow(id, generation) => {
                if let Some(view) = self.pins.views.get(&id) {
                    if view
                        .editor
                        .as_ref()
                        .is_some_and(|inline| inline.busy && inline.render_generation == generation)
                    {
                        view.window.set_busy(true);
                        view.window.set_status(tr("Rendering…").into());
                        detached::sync_view_aux_windows(view);
                    }
                }
            }
            Message::EditRendered(id, generation, result) => {
                self.pin_edit_rendered(id, generation, result)?;
            }
            Message::RevisionEncoded(id, generation, viewport, result) => {
                self.pin_revision_encoded(id, generation, viewport, result)?;
            }
        }
        Ok(())
    }

    fn pin_edit_rendered(
        &mut self,
        id: i64,
        generation: u64,
        result: Result<RgbaImage>,
    ) -> Result<()> {
        if let Some(ClosingFlush {
            rev_gen,
            project,
            old_viewport,
            old_pixels,
        }) = self.pins.closing_flushes.remove(&(id, generation))
        {
            if self.pins.is_current_revision(id, rev_gen) {
                let _ = thread::Builder::new()
                    .name("clippy-pin-close-encode".into())
                    .spawn(move || {
                        let (viewport, encoded) = match result {
                            Ok(rendered) => {
                                let viewport = scaled_viewport(
                                    old_viewport,
                                    old_pixels,
                                    rendered.dimensions(),
                                );
                                let encoded =
                                    image_project::EncodedRevision::encode(&project, &rendered)
                                        .map(|(encoded, _)| encoded);
                                (viewport, encoded)
                            }
                            Err(error) => (old_viewport, Err(error)),
                        };
                        crate::memory::reclaim_unused();
                        send(Message::RevisionEncoded(id, rev_gen, viewport, encoded));
                    });
            } else {
                drop(result);
                crate::memory::reclaim_unused();
                self.schedule_idle_reclaim();
            }
            return Ok(());
        }
        let Some(view) = self.pins.views.get_mut(&id) else {
            drop(result);
            crate::memory::reclaim_unused();
            self.schedule_idle_reclaim();
            return Ok(());
        };
        let Some(inline) = view.editor.as_mut() else {
            return Ok(());
        };
        if inline.render_generation != generation {
            return Ok(());
        }
        inline.busy = false;
        InlineEditor::clear_draft(&view.window);
        view.window.set_busy(false);
        let clearing_render_status = view.window.get_status().as_str() == tr("Rendering…");
        match result {
            Ok(image) => {
                let image = Arc::new(image);
                let old_pixels = match &view.content {
                    Content::Image { rendered, .. } => rendered.dimensions(),
                    Content::Text(_) => image.dimensions(),
                };
                let new_viewport = scaled_viewport(view.viewport, old_pixels, image.dimensions());
                let size_changed = (new_viewport.0 - view.viewport.0).abs() > 0.5
                    || (new_viewport.1 - view.viewport.1).abs() > 0.5;
                view.window.set_picture(editor::to_slint(&image));
                view.window.set_image_has_alpha(image_has_alpha(&image));
                if clearing_render_status {
                    view.window.set_status(Default::default());
                }
                let project = inline.canvas.document.snapshot();
                inline.sync(&view.window);
                let prev_watermark = view.window.get_watermark_mode() > 0;
                if let Some(pending) = inline.pending_adjustments.take() {
                    if inline.canvas.set_adjustments(pending) {
                        inline.sync(&view.window);
                        inline.start_render(id, &view.window);
                    }
                }
                let watermark_toggled = prev_watermark != (view.window.get_watermark_mode() > 0);
                view.content = Content::Image {
                    project: project.clone(),
                    rendered: image.clone(),
                };
                view.viewport = new_viewport;
                if size_changed {
                    resize_for_window(&view.window, view.viewport);
                    if view.edit_bar.is_some() {
                        let (layout_editing, layout_adjustments) = inline_edit_chrome(&view.window);
                        let new_layout = pin_layout(
                            view.viewport,
                            f64::from(view.window.get_zoom()),
                            view.window.get_has_image(),
                            layout_editing,
                            layout_adjustments,
                            current_monitor_logical_size(&view.window),
                        );
                        detached::reposition_aux_windows(
                            &self.pins.aux_placement,
                            id,
                            view,
                            None,
                            Some((new_layout.width, new_layout.height)),
                        );
                    }
                } else if watermark_toggled && view.adjustments_window.is_some() {
                    detached::reposition_aux_windows(
                        &self.pins.aux_placement,
                        id,
                        view,
                        None,
                        None,
                    );
                }
                detached::sync_view_aux_windows(view);
                if clearing_render_status {
                    self.pins.bump_status_generation(id);
                }
                let rev_gen = self.pins.next_revision_generation(id);
                if let Err(error) = thread::Builder::new()
                    .name("clippy-pin-revision".into())
                    .spawn(move || {
                        let encoded = image_project::EncodedRevision::encode(&project, &image)
                            .map(|(encoded, _)| encoded);
                        send(Message::RevisionEncoded(id, rev_gen, new_viewport, encoded));
                    })
                {
                    self.pins.show_status_toast(id, error.to_string(), true);
                }
            }
            Err(error) => {
                inline.pending_adjustments = None;
                inline.sync(&view.window);
                detached::sync_view_aux_windows(view);
                self.pins.show_status_toast(
                    id,
                    message("Could not render image: {0}", &[&error]),
                    true,
                );
            }
        }
        Ok(())
    }

    fn pin_revision_encoded(
        &mut self,
        id: i64,
        generation: u64,
        viewport: (f64, f64),
        result: Result<image_project::EncodedRevision>,
    ) -> Result<()> {
        if !self.pins.is_current_revision(id, generation) {
            return Ok(());
        }
        match result {
            Ok(encoded) => {
                if let Some(workspace) = self.pins.workspace.as_mut() {
                    workspace.invalidate_thumbnail(id);
                }
                self.storage.client().execute(
                    move |db| {
                        let revision_id = encoded.register(db)?;
                        db.update_pin_workspace_revision(
                            id,
                            revision_id,
                            &encoded.rendered_hash,
                            viewport.0,
                            viewport.1,
                        )?;
                        Ok(())
                    },
                    |result| send(Message::Updated(result)),
                )?;
            }
            Err(error) => {
                if self.pins.views.contains_key(&id) {
                    self.pins.show_status_toast(id, error.to_string(), true);
                } else {
                    self.pins.report(error);
                }
            }
        }
        Ok(())
    }

    fn request_pin_thumbnail(&mut self) -> Result<()> {
        if !self.pins.thumbnail_pending {
            if let Some(workspace) = &mut self.pins.workspace {
                self.pins.thumbnail_pending = workspace.request_thumbnail(self.storage.client())?;
            }
        }
        Ok(())
    }

    fn pin_action(&mut self, id: i64, action: Action) -> Result<()> {
        let theme = settings::theme_index(&self.config.theme);
        let aux_trackers = self.pins.aux_placement.clone();
        let instance = self.pins.view_instance(id);
        let Some(view) = self.pins.views.get_mut(&id) else {
            return Ok(());
        };
        match action {
            Action::ToggleEdit => {
                if let Content::Image { project, .. } = &view.content {
                    let was_editing = view.window.get_editing();
                    let next_editing = !was_editing;
                    if !next_editing && view.editor.as_ref().is_some_and(|inline| inline.busy) {
                        return Ok(());
                    }
                    let monitor = current_monitor_logical_size(&view.window);
                    let zoom = f64::from(view.window.get_zoom());
                    if next_editing {
                        self.pins.ensure_bar_generations.remove(&id);
                        self.pins.reposition_generations.remove(&id);
                        if view.editor.is_none() {
                            view.editor = Some(InlineEditor::from_project(project)?);
                        }
                        if detached::detached_mode_supported() {
                            let size_hint = window_logical_size(&view.window).or_else(|| {
                                let layout =
                                    pin_layout(view.viewport, zoom, true, false, false, monitor);
                                Some((layout.width, layout.height))
                            });
                            if let Some(anchor) =
                                detached::resolve_detached_anchor(id, &view.window, None, size_hint)
                            {
                                if let Some(inline) = view.editor.as_mut() {
                                    inline.sync(&view.window);
                                }
                                if let Some(existing) = view.edit_bar.as_ref() {
                                    existing.global::<ClippyTheme>().set_index(theme);
                                    detached::sync_edit_bar(&view.window, existing);
                                    let bar_rect = layout::detached_edit_bar_rect(
                                        anchor.pin(),
                                        anchor.monitor(),
                                    );
                                    detached::place_aux_window(
                                        &aux_trackers,
                                        id,
                                        detached::AUX_SLOT_EDIT_BAR,
                                        detached::pin_edit_bar_title(id),
                                        existing.window(),
                                        bar_rect,
                                        &anchor,
                                        view.window.get_above(),
                                        false,
                                    )?;
                                } else {
                                    let bar = detached::open_edit_bar_at(
                                        &aux_trackers,
                                        id,
                                        &view.window,
                                        theme,
                                        &anchor,
                                    )?;
                                    view.edit_bar = Some(bar);
                                }
                                view.window.set_resize_transition(false);
                                view.window.set_edit_dock_detached(true);
                                view.window.set_editing(true);
                                detached::sync_view_aux_windows(view);
                                return Ok(());
                            }
                        }
                    } else {
                        let was_detached =
                            view.window.get_edit_dock_detached() || view.edit_bar.is_some();
                        self.pins.ensure_bar_generations.remove(&id);
                        self.pins.reposition_generations.remove(&id);
                        aux_trackers.clear_pin(id);
                        if let Some(adj) = view.adjustments_window.take() {
                            let _ = adj.hide();
                        }
                        if let Some(bar) = view.edit_bar.take() {
                            let _ = bar.hide();
                        }
                        if let Some(inline) = view.editor.as_mut() {
                            inline.pending_adjustments = None;
                            inline.canvas.cancel_gesture();
                            inline.canvas.clear_selection();
                        }
                        InlineEditor::clear_draft(&view.window);
                        view.window.set_selected_object(CanvasBox::default());
                        if was_detached {
                            view.window.set_show_adjustments(false);
                            view.window.set_editing(false);
                            view.window.set_resize_transition(false);
                            view.window.set_edit_dock_detached(false);
                            return Ok(());
                        }
                    }

                    let (old_editing, old_adjustments) = inline_edit_chrome(&view.window);
                    let old_layout = pin_layout(
                        view.viewport,
                        zoom,
                        true,
                        old_editing,
                        old_adjustments,
                        monitor,
                    );
                    if next_editing {
                        view.window.set_edit_dock_detached(false);
                        if let Some(inline) = view.editor.as_mut() {
                            inline.sync(&view.window);
                        }
                    }
                    let new_layout =
                        pin_layout(view.viewport, zoom, true, next_editing, false, monitor);
                    let (cur_w, cur_h) = window_logical_size(&view.window)
                        .unwrap_or((old_layout.width, old_layout.height));
                    let old_offset_x = f64::from(view.window.get_image_offset_x()).max(0.0);
                    let new_offset_x = if next_editing {
                        if new_layout.width > cur_w + 0.5 {
                            let shift_x =
                                clamp_expand_left_shift_non_wayland(&view.window, new_layout.width);
                            if shift_x < -0.5 {
                                (old_offset_x - shift_x)
                                    .clamp(
                                        0.0,
                                        (new_layout.width - new_layout.image_width).max(0.0),
                                    )
                                    .round()
                            } else {
                                old_offset_x
                            }
                        } else {
                            old_offset_x
                        }
                    } else {
                        0.0
                    };
                    let (dx, dy) = edit_toggle_window_delta(old_offset_x, new_offset_x);
                    let size_will_change = begin_resize_transition(
                        &view.window,
                        new_layout,
                        next_editing,
                        (cur_w, cur_h),
                    );
                    let has_move = dx.abs() >= 0.5 || dy.abs() >= 0.5;
                    if has_move && dx < 0.0 {
                        shift_window_position_non_wayland(&view.window, dx, dy, new_layout);
                    }
                    view.window.set_image_offset_x(new_offset_x as f32);
                    if !next_editing {
                        view.window.set_show_adjustments(false);
                    }
                    view.window.set_editing(next_editing);
                    apply_pin_layout(&view.window, new_layout, size_will_change);
                    if has_move && dx >= 0.0 {
                        shift_window_position_non_wayland(&view.window, dx, dy, new_layout);
                    }
                    let window = view.window.clone_strong();
                    settle_or_schedule_resize_transition(
                        &mut self.pins.resize_generations,
                        id,
                        &window,
                        new_layout,
                        size_will_change,
                    );
                    if has_move {
                        self.pins.apply_presentation_with_move(
                            id,
                            &window,
                            detached::WaylandMove::Delta((dx.round() as i32, dy.round() as i32)),
                            false,
                        );
                    }
                }
            }
            Action::ToggleAdjustments => {
                let next_show = !view.window.get_show_adjustments();
                if !view.window.get_editing() || (next_show && view_is_busy(view)) {
                    return Ok(());
                }
                if let Some(bar) = view.edit_bar.as_ref() {
                    if next_show {
                        let monitor = current_monitor_logical_size(&view.window);
                        let layout = pin_layout(
                            view.viewport,
                            f64::from(view.window.get_zoom()),
                            true,
                            false,
                            false,
                            monitor,
                        );
                        if let Some(anchor) = detached::resolve_detached_anchor(
                            id,
                            &view.window,
                            None,
                            Some((layout.width, layout.height)),
                        ) {
                            let adj = detached::open_adjustments_at(
                                &aux_trackers,
                                id,
                                &view.window,
                                bar,
                                theme,
                                &anchor,
                            )?;
                            view.window.set_show_adjustments(true);
                            view.adjustments_window = Some(adj);
                            detached::sync_view_aux_windows(view);
                        }
                    } else {
                        aux_trackers.clear_slot(id, detached::AUX_SLOT_ADJUSTMENTS);
                        view.window.set_show_adjustments(false);
                        if let Some(adj) = view.adjustments_window.take() {
                            let _ = adj.hide();
                        }
                        detached::sync_view_aux_windows(view);
                    }
                    return Ok(());
                }
                let monitor = current_monitor_logical_size(&view.window);
                let zoom = f64::from(view.window.get_zoom());
                let cur_size = window_logical_size(&view.window).unwrap_or_else(|| {
                    let prev = pin_layout(view.viewport, zoom, true, true, !next_show, monitor);
                    (prev.width, prev.height)
                });
                let new_layout = pin_layout(view.viewport, zoom, true, true, next_show, monitor);
                let size_will_change =
                    begin_resize_transition(&view.window, new_layout, true, cur_size);
                view.window.set_show_adjustments(next_show);
                apply_pin_layout(&view.window, new_layout, size_will_change);
                let window = view.window.clone_strong();
                settle_or_schedule_resize_transition(
                    &mut self.pins.resize_generations,
                    id,
                    &window,
                    new_layout,
                    size_will_change,
                );
            }
            Action::Undo | Action::Redo | Action::DeleteSelected | Action::Adjust(_) => {
                if let Some(inline) = view.editor.as_mut() {
                    if inline.busy {
                        if let Action::Adjust(adjustments) = action {
                            inline.pending_adjustments = Some(adjustments);
                        }
                        return Ok(());
                    }
                    let prev_watermark = view.window.get_watermark_mode() > 0;
                    let changed = match action {
                        Action::Undo => {
                            inline.pending_adjustments = None;
                            inline.canvas.undo()
                        }
                        Action::Redo => {
                            inline.pending_adjustments = None;
                            inline.canvas.redo()
                        }
                        Action::DeleteSelected => {
                            inline.pending_adjustments = None;
                            inline.canvas.delete_selected()
                        }
                        Action::Adjust(adjustments) => inline.canvas.set_adjustments(adjustments),
                        _ => unreachable!(),
                    };
                    inline.sync(&view.window);
                    if changed {
                        inline.start_render(id, &view.window);
                    }
                    detached::sync_view_aux_windows(view);
                    let next_watermark = view.window.get_watermark_mode() > 0;
                    if prev_watermark != next_watermark && view.adjustments_window.is_some() {
                        detached::reposition_aux_windows(&aux_trackers, id, view, None, None);
                    }
                }
            }
            Action::Sample(point) => {
                if view_is_busy(view) {
                    return Ok(());
                }
                if let Content::Image { rendered, .. } = &view.content {
                    let color = editor::sample_hex_color(rendered, point);
                    self.clipboard.submit_from(
                        clipboard::Request::WriteText {
                            text: color.clone(),
                            finish: Box::new(move |result| {
                                send(Message::Status(
                                    id,
                                    instance,
                                    result.map(|()| message("Copied {0}", &[&color])),
                                ))
                            }),
                        },
                        view.window.window(),
                    )?;
                }
            }
            Action::Recognize | Action::Scan => {
                if view_is_busy(view) {
                    return Ok(());
                }
                let image = match &view.content {
                    Content::Image { rendered, .. } => Some(rendered.clone()),
                    Content::Text(_) => None,
                };
                if let Some(rendered) = image {
                    let mode = if matches!(action, Action::Recognize) {
                        super::vision::Mode::Recognize
                    } else {
                        super::vision::Mode::Scan
                    };
                    self.analyze_image(rendered, mode)?;
                }
            }
            Action::Copy => {
                if view_is_busy(view) {
                    return Ok(());
                }
                let finish =
                    Box::new(move |result: Result<()>| send(Message::Copied(id, instance, result)));
                self.clipboard.submit(match &view.content {
                    Content::Image { rendered, .. } => clipboard::Request::WriteImage {
                        image: rendered.clone(),
                        finish,
                    },
                    Content::Text(text) => clipboard::Request::WriteText {
                        text: text.clone(),
                        finish,
                    },
                })?;
            }
            Action::Save => {
                if view_is_busy(view) {
                    return Ok(());
                }
                if let Content::Image { rendered, .. } = &view.content {
                    let rendered = rendered.clone();
                    let target = SaveTarget::from_config(
                        &self.config,
                        &self.paths.screenshot_default(self.identity),
                    );
                    thread::Builder::new()
                        .name("clippy-pin-save".into())
                        .spawn(move || {
                            send(Message::Status(
                                id,
                                instance,
                                capture::save_png(&rendered, &target)
                                    .map(|path| message("Saved to {0}", &[&path.display()])),
                            ));
                        })?;
                }
            }
            Action::SaveEditable => {
                if view_is_busy(view) {
                    return Ok(());
                }
                let Some((project, image, origin)) = (match &view.content {
                    Content::Image { project, rendered } => Some((
                        project.clone(),
                        rendered.clone(),
                        self.clipboard.origin(view.window.window()),
                    )),
                    Content::Text(_) => None,
                }) else {
                    return Ok(());
                };
                anyhow::ensure!(
                    self.config.storage_mode != "memory",
                    tr("Editable saving requires disk storage").to_owned()
                );
                let target = SaveTarget::from_config(
                    &self.config,
                    &self.paths.screenshot_default(self.identity),
                );
                let storage = self.storage.client();
                self.pins
                    .show_status_toast(id, tr("Saving…").to_owned(), false);
                thread::Builder::new()
                    .name("clippy-pin-save-editable".into())
                    .spawn(move || {
                        let result =
                            image_project::save_editable(&project, &image, &target, &storage);
                        send(Message::EditableSaved(id, instance, image, result, origin));
                    })?;
            }
            Action::StepOpacity(steps) => {
                let next = normalize_opacity(
                    f64::from(view.window.get_opacity_value())
                        + f64::from(steps) * WHEEL_OPACITY_STEP,
                );
                if (next - f64::from(view.window.get_opacity_value())).abs() < 1e-4 {
                    return Ok(());
                }
                view.window.set_opacity_value(next as f32);
                let state = presentation(&view.window);
                self.queue_pin_state(id, state);
            }
            Action::Resize(_) | Action::ZoomBy(_) => {
                if view.window.get_locked() {
                    return Ok(());
                }
                view.window.set_resize_transition(false);
                let is_wheel_zoom = matches!(action, Action::ZoomBy(_));
                let has_image = view.window.get_has_image();
                let (editing, show_adjustments) = inline_edit_chrome(&view.window);
                let monitor = current_monitor_logical_size(&view.window);
                let old_scale = f64::from(view.window.get_zoom());
                let max_zoom =
                    max_zoom_for(view.viewport, has_image, editing, show_adjustments, monitor);
                let raw = match action {
                    Action::Resize(scale) => f64::from(scale),
                    Action::ZoomBy(factor) => old_scale * factor,
                    _ => unreachable!(),
                };
                let next = normalize_zoom_for(raw, has_image).min(max_zoom);
                if (next - old_scale).abs() < ZOOM_CHANGE_EPSILON {
                    return Ok(());
                }
                let old_layout = pin_layout(
                    view.viewport,
                    old_scale,
                    has_image,
                    editing,
                    show_adjustments,
                    monitor,
                );
                let new_layout = pin_layout(
                    view.viewport,
                    next,
                    has_image,
                    editing,
                    show_adjustments,
                    monitor,
                );
                let layout_size_changed = (new_layout.width - old_layout.width).abs() >= 0.5
                    || (new_layout.height - old_layout.height).abs() >= 0.5;
                if view.window.get_image_offset_x() != 0.0 {
                    view.window.set_image_offset_x(0.0);
                }
                view.window.set_zoom(next as f32);
                apply_pin_layout(&view.window, new_layout, layout_size_changed);
                if layout_size_changed && view.edit_bar.is_some() {
                    if is_wheel_zoom
                        && cfg!(target_os = "linux")
                        && clippy_platform::session::is_wayland()
                    {
                        let generation =
                            bump_pin_generation(&mut self.pins.reposition_generations, id);
                        Timer::single_shot(detached::WAYLAND_REPOSITION_DEBOUNCE, move || {
                            send(Message::View(
                                id,
                                Action::RepositionEditBarDeferred(generation),
                            ));
                        });
                    } else {
                        self.pins.reposition_generations.remove(&id);
                        detached::reposition_aux_windows(
                            &aux_trackers,
                            id,
                            view,
                            None,
                            Some((new_layout.width, new_layout.height)),
                        );
                    }
                }
                let window = view.window.clone_strong();
                let state = presentation(&window);
                if is_wheel_zoom {
                    self.queue_pin_state(id, state);
                } else {
                    self.save_pin_state_now(id, state)?;
                }
            }
            Action::SyncScale => {
                view.window.set_resize_transition(false);
                let monitor = current_monitor_logical_size(&view.window);
                let zoom = f64::from(view.window.get_zoom());
                let (layout_editing, layout_adjustments) = inline_edit_chrome(&view.window);
                let layout = pin_layout(
                    view.viewport,
                    zoom,
                    view.window.get_has_image(),
                    layout_editing,
                    layout_adjustments,
                    monitor,
                );
                let factor = view.window.window().scale_factor().max(0.5);
                let target_phys =
                    LogicalSize::new(layout.width as f32, layout.height as f32).to_physical(factor);
                let cur_phys = view.window.window().size();
                let need_resize = cur_phys.width.abs_diff(target_phys.width) > 1
                    || cur_phys.height.abs_diff(target_phys.height) > 1;
                apply_pin_layout(&view.window, layout, need_resize);
                if view.edit_bar.is_some() {
                    self.pins.reposition_generations.remove(&id);
                    detached::reposition_aux_windows(
                        &aux_trackers,
                        id,
                        view,
                        None,
                        Some((layout.width, layout.height)),
                    );
                }
            }
            Action::RepositionEditBar => {
                if view.edit_bar.is_some() {
                    detached::reposition_aux_windows(&aux_trackers, id, view, None, None);
                }
            }
            Action::RepositionEditBarDeferred(generation) => {
                if self.pins.reposition_generations.get(&id).copied() == Some(generation)
                    && view.edit_bar.is_some()
                {
                    let monitor = current_monitor_logical_size(&view.window);
                    let layout = pin_layout(
                        view.viewport,
                        f64::from(view.window.get_zoom()),
                        view.window.get_has_image(),
                        false,
                        false,
                        monitor,
                    );
                    detached::reposition_aux_windows(
                        &aux_trackers,
                        id,
                        view,
                        None,
                        Some((layout.width, layout.height)),
                    );
                }
            }
            Action::EnsureEditBar(generation, attempt) => {
                if self.pins.ensure_bar_generations.get(&id).copied() != Some(generation)
                    || !view.window.get_editing()
                    || !view.window.get_edit_dock_detached()
                    || view.edit_bar.is_some()
                {
                    return Ok(());
                }
                let monitor = current_monitor_logical_size(&view.window);
                let zoom = f64::from(view.window.get_zoom());
                let size_hint = window_logical_size(&view.window).or_else(|| {
                    let layout = pin_layout(view.viewport, zoom, true, false, false, monitor);
                    Some((layout.width, layout.height))
                });
                if let Some(anchor) =
                    detached::resolve_detached_anchor(id, &view.window, None, size_hint)
                {
                    let bar = detached::open_edit_bar_at(
                        &aux_trackers,
                        id,
                        &view.window,
                        theme,
                        &anchor,
                    )?;
                    self.pins.ensure_bar_generations.remove(&id);
                    view.edit_bar = Some(bar);
                    detached::sync_view_aux_windows(view);
                } else if attempt + 1 < detached::ENSURE_EDIT_BAR_DELAYS_MS.len() {
                    detached::schedule_ensure_edit_bar(id, generation, attempt + 1);
                } else {
                    self.pins.ensure_bar_generations.remove(&id);
                    view.window.set_edit_dock_detached(false);
                    resize_for_window(&view.window, view.viewport);
                }
            }
            Action::FinishResizeTransition(generation) => {
                if self.pins.resize_generations.get(&id).copied() == Some(generation) {
                    view.window.set_resize_transition(false);
                }
            }
            Action::Update => {
                let window = view.window.clone_strong();
                let state = presentation(&window);
                if view.edit_bar.is_some() || view.adjustments_window.is_some() {
                    detached::apply_aux_above_level(&aux_trackers, id, view);
                }
                self.pins.apply_presentation(id, &window, None, false);
                self.queue_pin_state(id, state);
            }
            Action::Close => {
                let state = presentation(&view.window);
                let pending_flush =
                    view.editor
                        .as_ref()
                        .filter(|inline| inline.busy)
                        .map(|inline| {
                            let project = inline.canvas.document.snapshot();
                            let old_pixels = match &view.content {
                                Content::Image { rendered, .. } => rendered.dimensions(),
                                Content::Text(_) => (
                                    project.source.width().max(1),
                                    project.source.height().max(1),
                                ),
                            };
                            let needs_rerender = inline.pending_adjustments.is_some();
                            (
                                inline.render_generation,
                                project,
                                view.viewport,
                                old_pixels,
                                needs_rerender,
                            )
                        });
                self.pins.clear_placement_generation(id);
                self.pins.aux_placement.clear_pin(id);
                self.pins.view_instances.remove(&id);
                self.pins.status_generations.remove(&id);
                self.pins.copy_generations.remove(&id);
                self.pins.resize_generations.remove(&id);
                self.pins.ensure_bar_generations.remove(&id);
                self.pins.reposition_generations.remove(&id);
                self.pins.cancel_pending_presentation(id);
                if let Some((render_gen, project, old_viewport, old_pixels, needs_rerender)) =
                    pending_flush
                {
                    let rev_gen = self.pins.next_revision_generation(id);
                    if needs_rerender {
                        // 在途渲染已落后于最新的 pending_adjustments，仅此时补一次最终渲染。
                        let _ = thread::Builder::new()
                            .name("clippy-pin-close-flush".into())
                            .spawn(move || {
                                let (viewport, encoded) =
                                    match project.render().map_err(anyhow::Error::msg) {
                                        Ok(rendered) => {
                                            let viewport = scaled_viewport(
                                                old_viewport,
                                                old_pixels,
                                                rendered.dimensions(),
                                            );
                                            let encoded = image_project::EncodedRevision::encode(
                                                &project, &rendered,
                                            )
                                            .map(|(encoded, _)| encoded);
                                            (viewport, encoded)
                                        }
                                        Err(error) => (old_viewport, Err(error)),
                                    };
                                crate::memory::reclaim_unused();
                                send(Message::RevisionEncoded(id, rev_gen, viewport, encoded));
                            });
                    } else {
                        // 复用在途渲染线程产出的像素，避免关闭时重复执行全图 project.render()。
                        self.pins.closing_flushes.insert(
                            (id, render_gen),
                            ClosingFlush {
                                rev_gen,
                                project,
                                old_viewport,
                                old_pixels,
                            },
                        );
                    }
                } else {
                    self.pins.revision_generations.remove(&id);
                }
                self.save_pin_state_now(id, state)?;
                self.pins.views.remove(&id);
                self.refresh_pins();
                self.schedule_idle_reclaim();
            }
        }
        Ok(())
    }

    fn queue_pin_state(&mut self, id: i64, state: PinWorkspacePresentation) {
        if self.pins.queue_presentation(id, state) {
            Timer::single_shot(PRESENTATION_DEBOUNCE, move || {
                send(Message::FlushPresentation(id))
            });
        }
    }

    fn save_pin_state_now(&mut self, id: i64, state: PinWorkspacePresentation) -> Result<()> {
        self.pins.pending_presentations.insert(id, state);
        self.pins.presentation_flush_scheduled.remove(&id);
        self.flush_pin_state(id)
    }

    fn flush_pin_state(&mut self, id: i64) -> Result<()> {
        let Some(state) = self.pins.take_presentation_for_dispatch(id) else {
            return Ok(());
        };
        let fallback = state.clone();
        match self.storage.client().execute(
            move |db| db.update_pin_workspace_presentation(id, &state).map(|_| ()),
            move |result| send(Message::PresentationSaved(id, result)),
        ) {
            Ok(()) => Ok(()),
            Err(StorageDispatchError::QueueFull) => {
                if self.pins.requeue_after_queue_full(id, fallback) {
                    Timer::single_shot(PRESENTATION_RETRY_DELAY, move || {
                        send(Message::FlushPresentation(id))
                    });
                }
                Ok(())
            }
            Err(error) => {
                self.pins.presentation_in_flight.remove(&id);
                Err(error.into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn image_has_alpha_detects_translucent_and_opaque_images() {
        let opaque = RgbaImage::from_pixel(4, 4, Rgba([12, 34, 56, 255]));
        assert!(!image_has_alpha(&opaque));

        let mut translucent = opaque.clone();
        translucent.put_pixel(2, 1, Rgba([12, 34, 56, 180]));
        assert!(image_has_alpha(&translucent));
    }

    #[test]
    fn pins_track_revision_generations_across_close() {
        let mut pins = Pins::default();
        assert_eq!(pins.next_revision_generation(7), 1);
        assert!(pins.is_current_revision(7, 1));
        assert_eq!(pins.next_revision_generation(7), 2);
        assert!(!pins.is_current_revision(7, 1));
        assert!(pins.is_current_revision(7, 2));
        pins.revision_generations.remove(&7);
        assert!(!pins.is_current_revision(7, 2));
    }

    #[test]
    fn pins_coalesce_presentation_saves_across_burst_queue_full_and_remove() {
        let mut pins = Pins::default();
        let make_state = |scale: f64| PinWorkspacePresentation {
            scale,
            ..new_presentation()
        };

        // 连续 20 次缩放只触发一次防抖定时，待写队列保留最终缩放倍率。
        for step in 1..=20 {
            let scheduled = pins.queue_presentation(11, make_state(1.0 + f64::from(step) * 0.05));
            assert_eq!(scheduled, step == 1);
        }
        pins.presentation_flush_scheduled.remove(&11);
        let first = pins
            .take_presentation_for_dispatch(11)
            .expect("latest scale should flush");
        assert!((first.scale - 2.0).abs() < 1e-9);
        assert!(pins.take_presentation_for_dispatch(11).is_none());

        // 在途期间到来的更新不重复入队，完成后自动续写最新状态。
        assert!(!pins.queue_presentation(11, make_state(2.5)));
        assert!(pins.finish_presentation_write(11));
        let second = pins
            .take_presentation_for_dispatch(11)
            .expect("queued update should dispatch after in-flight completion");
        assert!((second.scale - 2.5).abs() < 1e-9);

        // 遇到 QueueFull 时回退保留最新值并重新安排冲洗；若已有更新值到达则不被旧值覆盖。
        pins.pending_presentations.insert(11, make_state(2.75));
        assert!(pins.requeue_after_queue_full(11, second));
        assert!((pins.pending_presentations.get(&11).expect("kept").scale - 2.75).abs() < 1e-9);
        pins.presentation_flush_scheduled.remove(&11);
        let retried = pins
            .take_presentation_for_dispatch(11)
            .expect("retried state should keep newer update");
        assert!((retried.scale - 2.75).abs() < 1e-9);
        assert!(!pins.finish_presentation_write(11));

        // 无待写时遇到 QueueFull 会保留当前失败状态待重试，Remove 会取消待写。
        assert!(pins.requeue_after_queue_full(11, make_state(3.0)));
        pins.cancel_pending_presentation(11);
        assert!(pins.take_presentation_for_dispatch(11).is_none());
    }
}
