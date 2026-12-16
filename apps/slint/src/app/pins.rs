use super::{capture, clipboard, editor, image_project, post, settings, use_app, App, Event};
use crate::{
    locale::{message, tr},
    CanvasBox, ClippyTheme, PinnedWindow,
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
        event::{ElementState, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent},
        keyboard::ModifiersState,
        window::WindowLevel,
    },
    EventResult, WinitWindowAccessor,
};
use slint::{CloseRequestResponse, ComponentHandle, LogicalSize, Timer};
#[cfg(target_os = "linux")]
use std::sync::Mutex;
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::PathBuf,
    sync::Arc,
    thread,
    time::Duration,
};

mod workspace;
use workspace::Workspace;

type Library = (Vec<PinWorkspaceGroup>, Vec<StoredPinWorkspaceSummary>);

const MIN_ZOOM: f64 = 0.25;
const MAX_ZOOM: f64 = 4.0;
const WHEEL_ZOOM_STEP: f64 = 0.05;
const MIN_OPACITY: f64 = 0.15;
const MAX_OPACITY: f64 = 1.0;
const WHEEL_OPACITY_STEP: f64 = 0.05;
const PIXEL_SCROLL_STEP: f64 = 24.0;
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
    Status(i64, Result<String>),
    Copied(i64, Result<()>),
    EditableSaved(i64, Arc<RgbaImage>, Result<PathBuf>, clipboard::Origin),
    ClearStatus(i64, u64),
    ClearCopied(i64, u64),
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
    StepZoom(i32),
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
}

impl InlineEditor {
    fn from_project(project: &ImageProject) -> Result<Self> {
        let document = Editor::from_project(project.clone()).map_err(anyhow::Error::msg)?;
        Ok(Self {
            canvas: editor::CanvasSession::new(document),
            busy: false,
            render_generation: 0,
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
        self.render_generation += 1;
        let generation = self.render_generation;
        self.busy = true;
        window.set_busy(true);
        self.sync(window);
        window.set_status(tr("Rendering…").into());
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
    start_editing: bool,
}

struct View {
    window: PinnedWindow,
    content: Content,
    viewport: (f64, f64),
    editor: Option<InlineEditor>,
}

impl Drop for View {
    fn drop(&mut self) {
        self.window.set_picture(slint::Image::default());
        let _ = self.window.hide();
    }
}

#[derive(Default)]
pub(super) struct Pins {
    workspace: Option<Workspace>,
    views: HashMap<i64, View>,
    writing: bool,
    thumbnail_pending: bool,
    // 修订代次放在 Pins 上而不是 View.editor，避免用户画完立刻关窗时丢失尚未写回 SQLite 的修订。
    revision_generations: HashMap<i64, u64>,
    status_generations: HashMap<i64, u64>,
    copy_generations: HashMap<i64, u64>,
    // 滚轮缩放/透明度和窗口拖拽按贴图 ID 合并去抖，避免打满 StorageClient 有界队列。
    presentation_in_flight: HashSet<i64>,
    pending_presentations: HashMap<i64, PinWorkspacePresentation>,
    presentation_flush_scheduled: HashSet<i64>,
    #[cfg(target_os = "linux")]
    placement_generations: Arc<Mutex<HashMap<i64, u64>>>,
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

fn normalize_zoom(scale: f64) -> f64 {
    if !scale.is_finite() {
        return 1.0;
    }
    ((scale.clamp(MIN_ZOOM, MAX_ZOOM)) * 100.0).round() / 100.0
}

fn normalize_opacity(opacity: f64) -> f64 {
    if !opacity.is_finite() {
        return MAX_OPACITY;
    }
    ((opacity.clamp(MIN_OPACITY, MAX_OPACITY)) * 100.0).round() / 100.0
}

fn wheel_steps(delta: MouseScrollDelta, scale_factor: f64, pixel_accum_y: &mut f64) -> i32 {
    match delta {
        MouseScrollDelta::LineDelta(_, y) => {
            *pixel_accum_y = 0.0;
            if y == 0.0 {
                0
            } else {
                let rounded = y.round() as i32;
                if rounded == 0 {
                    y.signum() as i32
                } else {
                    rounded
                }
            }
        }
        MouseScrollDelta::PixelDelta(position) => {
            *pixel_accum_y += position.y / scale_factor.max(1.0);
            let steps = (*pixel_accum_y / PIXEL_SCROLL_STEP).trunc() as i32;
            if steps != 0 {
                *pixel_accum_y -= f64::from(steps) * PIXEL_SCROLL_STEP;
            }
            steps
        }
    }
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
    });
}

fn connect_pin_events(id: i64, window: &PinnedWindow) {
    let mut modifiers = ModifiersState::empty();
    let mut cursor: Option<PhysicalPosition<f64>> = None;
    let mut pixel_accum_y = 0.0_f64;
    settings::connect_window_events(
        window,
        PinnedWindow::invoke_drag_contains,
        move |window, event| {
            match event {
                WindowEvent::ModifiersChanged(value) => modifiers = value.state(),
                WindowEvent::Focused(false) => {
                    modifiers = ModifiersState::empty();
                    pixel_accum_y = 0.0;
                }
                WindowEvent::CursorMoved { position, .. } => cursor = Some(*position),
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
                    let steps = wheel_steps(*delta, scale_factor, &mut pixel_accum_y);
                    if steps == 0 {
                        return if pixel_accum_y.abs() > f64::EPSILON {
                            EventResult::PreventDefault
                        } else {
                            EventResult::Propagate
                        };
                    }
                    let opacity_modifier = modifiers.control_key()
                        || (cfg!(target_os = "macos") && modifiers.super_key());
                    if opacity_modifier {
                        send(Message::View(id, Action::StepOpacity(steps)));
                        return EventResult::PreventDefault;
                    }
                    if !window.get_locked() {
                        send(Message::View(id, Action::StepZoom(steps)));
                        return EventResult::PreventDefault;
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
        }
    }

    pub(super) fn refresh_language(&self) {
        let labels = editor::tool_labels();
        for view in self.views.values() {
            view.window.set_tools(labels.clone());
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
        let generation = {
            let entry = self.copy_generations.entry(id).or_insert(0);
            *entry += 1;
            *entry
        };
        if let Some(view) = self.views.get(&id) {
            view.window.set_copied_feedback(true);
            Timer::single_shot(Duration::from_millis(1000), move || {
                send(Message::ClearCopied(id, generation))
            });
        }
    }

    pub(super) fn has_focused_window(&self) -> bool {
        let workspace_focused = self.workspace.as_ref().is_some_and(|workspace| {
            workspace
                .window
                .window()
                .with_winit_window(|native| native.has_focus())
                == Some(true)
        });
        let view_focused = self.views.values().any(|view| {
            view.window
                .window()
                .with_winit_window(|native| native.has_focus())
                == Some(true)
        });
        self.writing || workspace_focused || view_focused
    }

    pub(super) fn create(
        &mut self,
        request: PinRequest,
        project: ImageProject,
        rendered: Arc<RgbaImage>,
        storage: StorageClient,
    ) -> Result<()> {
        self.create_with_editing(request, project, rendered, storage, false)
    }

    pub(super) fn create_with_editing(
        &mut self,
        request: PinRequest,
        project: ImageProject,
        rendered: Arc<RgbaImage>,
        storage: StorageClient,
        start_editing: bool,
    ) -> Result<()> {
        anyhow::ensure!(!self.writing, tr("A pin is being saved").to_owned());
        thread::Builder::new()
            .name("clippy-pin-output".into())
            .spawn(move || {
                let encoded = image_project::EncodedRevision::encode(&project, &rendered);
                match encoded {
                    Ok((encoded, _)) => {
                        let presentation = new_presentation();
                        let viewport = (f64::from(rendered.width()), f64::from(rendered.height()));
                        let result = storage.execute(
                            move |db| store_pin(db, &encoded, &presentation, viewport),
                            move |result| {
                                send(Message::Created(
                                    request,
                                    result
                                        .map(|id| Prepared {
                                            id,
                                            content: Content::Image { project, rendered },
                                            presentation: new_presentation(),
                                            viewport,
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
        let mut map = self
            .placement_generations
            .lock()
            .expect("placement generation lock poisoned");
        let entry = map.entry(id).or_insert(0);
        *entry += 1;
        *entry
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
        #[allow(unused_variables)] id: i64,
        window: &PinnedWindow,
        #[allow(unused_variables)] position: Option<(i32, i32)>,
        #[allow(unused_variables)] on_show: bool,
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
            let generations = self.placement_generations.clone();
            let marker = pin_window_title(id);
            let pid = std::process::id();
            let is_current = move || {
                generations
                    .lock()
                    .ok()
                    .is_some_and(|map| map.get(&id).copied() == Some(generation))
            };
            let _ = thread::Builder::new()
                .name("clippy-pin-place".into())
                .spawn(move || {
                    let delays: &[u64] = if on_show {
                        &[0, 30, 60, 100, 160, 260, 420]
                    } else {
                        &[0, 40, 120]
                    };
                    let mut placed = false;
                    for &delay_ms in delays {
                        if delay_ms > 0 {
                            thread::sleep(std::time::Duration::from_millis(delay_ms));
                        }
                        if !is_current() {
                            return;
                        }
                        if matches!(
                            clippy_platform::gnome_extension::place_window(
                                pid, &marker, position, above
                            ),
                            Ok(true)
                        ) {
                            placed = true;
                            break;
                        }
                    }
                    // 初次映射后 Mutter 可能短暂重置层级，成功后再补确认一次。
                    if placed && on_show {
                        thread::sleep(std::time::Duration::from_millis(120));
                        if is_current() {
                            let _ = clippy_platform::gnome_extension::place_window(
                                pid, &marker, position, above,
                            );
                        }
                    }
                });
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
                    view.window.set_editing(true);
                    resize_for_window(&view.window, view.viewport);
                }
            }
            let window = view.window.clone_strong();
            window.show()?;
            self.apply_presentation(id, &window, None, false);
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
        let zoom = normalize_zoom(state.scale);
        let opacity = normalize_opacity(state.opacity);
        window.set_zoom(zoom as f32);
        window.set_opacity_value(opacity as f32);
        window.set_locked(state.locked);
        window.set_above(state.above);
        resize_for_window(&window, prepared.viewport);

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
            });
        });
        window.on_start_stroke(move |x, y, px, py, tool| {
            edit_inline_sync(id, |view, inline| {
                let tool = tool as usize;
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
                InlineEditor::clear_draft(&view.window);
                match inline.canvas.finish_stroke(
                    x,
                    y,
                    tool as usize,
                    color.max(0) as usize,
                    size,
                    text.as_str(),
                ) {
                    editor::FinishOutcome::Unchanged => {}
                    editor::FinishOutcome::SelectionChanged => {
                        view.window
                            .set_selected_object(inline.canvas.selected_box());
                    }
                    editor::FinishOutcome::Rendered => inline.start_render(id, &view.window),
                    editor::FinishOutcome::Sample(point) => {
                        send(Message::View(id, Action::Sample(point)))
                    }
                    editor::FinishOutcome::Error(error) => {
                        view.window.set_status(error.into());
                    }
                }
            });
        });
        window.on_submit_text(move |x, y, color, size, text, capsule| {
            edit_inline_sync(id, |view, inline| {
                InlineEditor::clear_draft(&view.window);
                match inline.canvas.submit_text(
                    x,
                    y,
                    color.max(0) as usize,
                    size,
                    text.as_str(),
                    capsule,
                ) {
                    editor::FinishOutcome::Unchanged => {}
                    editor::FinishOutcome::SelectionChanged => {
                        view.window
                            .set_selected_object(inline.canvas.selected_box());
                    }
                    editor::FinishOutcome::Rendered => inline.start_render(id, &view.window),
                    editor::FinishOutcome::Sample(point) => {
                        send(Message::View(id, Action::Sample(point)))
                    }
                    editor::FinishOutcome::Error(error) => {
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

        window.show()?;
        let layout = pin_layout(
            prepared.viewport,
            zoom,
            window.get_has_image(),
            window.get_editing(),
            window.get_show_adjustments(),
            current_monitor_logical_size(&window),
        );
        if !clippy_platform::session::is_wayland() {
            window.window().with_winit_window(|native| {
                if let Some(saved) = state.placement.as_ref() {
                    let monitors: Vec<MonitorGeometry> = native
                        .available_monitors()
                        .map(|item| {
                            let pos = item.position();
                            let size = item.size();
                            MonitorGeometry {
                                name: item.name(),
                                pos: (pos.x, pos.y),
                                size: (size.width, size.height),
                                scale_factor: item.scale_factor(),
                            }
                        })
                        .collect();
                    let primary = native.primary_monitor().and_then(|item| item.name());
                    if let Some((x, y)) = restore_physical_position(
                        saved,
                        &monitors,
                        primary.as_deref(),
                        (layout.width, layout.height),
                    ) {
                        native.set_outer_position(PhysicalPosition::new(x, y));
                    }
                }
            });
        }
        let wayland_pos = state
            .placement
            .as_ref()
            .map(|saved| (saved.x.round() as i32, saved.y.round() as i32));
        self.apply_presentation(id, &window, wayland_pos, true);
        self.views.insert(
            id,
            View {
                window,
                content: prepared.content,
                viewport: prepared.viewport,
                editor: inline_editor,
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
        placement: None,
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
        start_editing: false,
    })
}

#[derive(Clone, Debug, PartialEq)]
struct MonitorGeometry {
    name: Option<String>,
    pos: (i32, i32),
    size: (u32, u32),
    scale_factor: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct PinLayout {
    width: f64,
    height: f64,
    content_scale: f32,
    desired_width: f32,
}

fn image_has_alpha(image: &RgbaImage) -> bool {
    image.pixels().any(|pixel| pixel[3] < u8::MAX)
}

fn pin_layout(
    viewport: (f64, f64),
    scale: f64,
    has_image: bool,
    editing: bool,
    show_adjustments: bool,
    monitor_logical_size: Option<(f64, f64)>,
) -> PinLayout {
    let scale = normalize_zoom(scale);
    let base = (760.0 / viewport.0.max(1.0))
        .min(520.0 / viewport.1.max(1.0))
        .min(1.0);
    if !has_image {
        let min_w = 200.0;
        let min_h = 110.0;
        let max_w = monitor_logical_size
            .map(|(w, _)| (w - 16.0).max(min_w))
            .unwrap_or(2560.0);
        let max_h = monitor_logical_size
            .map(|(_, h)| (h - 16.0).max(min_h))
            .unwrap_or(1440.0);
        let width = (viewport.0 * base * scale + 28.0)
            .clamp(min_w, max_w)
            .round();
        let height = (viewport.1 * base * scale + 24.0)
            .clamp(min_h, max_h)
            .round();
        return PinLayout {
            width,
            height,
            content_scale: 1.0,
            desired_width: 0.0,
        };
    }

    let chrome_w = if editing { 16.0 } else { 0.0 };
    let chrome_h = if editing { 132.0 } else { 0.0 };
    let min_w = if editing { 540.0 } else { 156.0 };
    let min_h = if editing {
        if show_adjustments {
            390.0
        } else {
            224.0
        }
    } else {
        64.0
    };
    let max_w = monitor_logical_size
        .map(|(w, _)| (w - 16.0).max(min_w))
        .unwrap_or(2560.0);
    let max_h = monitor_logical_size
        .map(|(_, h)| (h - 16.0).max(min_h))
        .unwrap_or(1440.0);

    let target_img_w = (viewport.0 * base * scale).max(1.0);
    let target_img_h = (viewport.1 * base * scale).max(1.0);
    let avail_img_w = (max_w - chrome_w).max(156.0);
    let avail_img_h = (max_h - chrome_h).max(64.0);
    let fit_ratio = (avail_img_w / target_img_w)
        .min(avail_img_h / target_img_h)
        .min(1.0);
    let frame_img_w = (target_img_w * fit_ratio).max(1.0);
    let frame_img_h = (target_img_h * fit_ratio).max(1.0);
    let width = (frame_img_w + chrome_w).clamp(min_w, max_w).round();
    let height = (frame_img_h + chrome_h).clamp(min_h, max_h).round();
    let content_scale = (1.0 / fit_ratio).max(1.0) as f32;
    let desired_width = if (target_img_w + chrome_w) < min_w || (target_img_h + chrome_h) < min_h {
        frame_img_w as f32
    } else {
        0.0
    };
    PinLayout {
        width,
        height,
        content_scale,
        desired_width,
    }
}

fn current_monitor_logical_size(window: &PinnedWindow) -> Option<(f64, f64)> {
    window
        .window()
        .with_winit_window(|native| {
            #[cfg(target_os = "linux")]
            if clippy_platform::session::is_wayland() {
                // Wayland 下 wl_output 只暴露整数倍缩放，真实逻辑屏宽需用 Fractional Scale 计算。
                let monitor = native.current_monitor()?;
                let factor = f64::from(window.window().scale_factor()).max(0.5);
                let size = monitor.size();
                return Some((
                    f64::from(size.width) / factor,
                    f64::from(size.height) / factor,
                ));
            }
            native
                .current_monitor()
                .or_else(|| native.primary_monitor())
                .map(|monitor| {
                    let factor = monitor.scale_factor().max(0.5);
                    let size = monitor.size();
                    (
                        f64::from(size.width) / factor,
                        f64::from(size.height) / factor,
                    )
                })
        })
        .flatten()
}

fn restore_physical_position(
    saved: &StoredPinPlacement,
    monitors: &[MonitorGeometry],
    primary_name: Option<&str>,
    window_logical_size: (f64, f64),
) -> Option<(i32, i32)> {
    let target = saved
        .display_name
        .as_ref()
        .and_then(|name| {
            monitors
                .iter()
                .find(|item| item.name.as_deref() == Some(name.as_str()))
        })
        .or_else(|| {
            primary_name.and_then(|name| {
                monitors
                    .iter()
                    .find(|item| item.name.as_deref() == Some(name))
            })
        })
        .or_else(|| monitors.first())?;

    let factor = target.scale_factor.max(0.5);
    let mon_w = f64::from(target.size.0) / factor;
    let mon_h = f64::from(target.size.1) / factor;
    let mon_logical_x = f64::from(target.pos.0) / factor;
    let mon_logical_y = f64::from(target.pos.1) / factor;

    // 使用显示器相对逻辑偏移恢复位置，避免跨屏混合 DPI 或重排后窗口偏移到屏外。
    let (rel_x, rel_y) = if saved.display_width > 0.0 && saved.display_height > 0.0 {
        (saved.x - saved.display_x, saved.y - saved.display_y)
    } else {
        (saved.x - mon_logical_x, saved.y - mon_logical_y)
    };

    let max_rel_x = (mon_w - window_logical_size.0.max(0.0)).max(0.0);
    let max_rel_y = (mon_h - window_logical_size.1.max(0.0)).max(0.0);
    let clamped_rel_x = rel_x.clamp(0.0, max_rel_x);
    let clamped_rel_y = rel_y.clamp(0.0, max_rel_y);

    let phys_x = target.pos.0 + (clamped_rel_x * factor).round() as i32;
    let phys_y = target.pos.1 + (clamped_rel_y * factor).round() as i32;

    let win_phys_w = (window_logical_size.0.max(0.0) * factor).round() as i32;
    let win_phys_h = (window_logical_size.1.max(0.0) * factor).round() as i32;
    let max_phys_x = target.pos.0 + i32::try_from(target.size.0).unwrap_or(i32::MAX) - win_phys_w;
    let max_phys_y = target.pos.1 + i32::try_from(target.size.1).unwrap_or(i32::MAX) - win_phys_h;

    Some((
        phys_x.clamp(target.pos.0, max_phys_x.max(target.pos.0)),
        phys_y.clamp(target.pos.1, max_phys_y.max(target.pos.1)),
    ))
}

fn resize(window: &PinnedWindow, viewport: (f64, f64), scale: f64) {
    let editing = window.get_editing();
    let layout = pin_layout(
        viewport,
        scale,
        window.get_has_image(),
        editing,
        window.get_show_adjustments(),
        current_monitor_logical_size(window),
    );
    window.set_content_scale(layout.content_scale);
    window.set_desired_width(layout.desired_width);
    window
        .window()
        .set_size(LogicalSize::new(layout.width as f32, layout.height as f32));
}

fn resize_for_window(window: &PinnedWindow, viewport: (f64, f64)) {
    resize(window, viewport, f64::from(window.get_zoom()));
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
            Some(StoredPinPlacement {
                x: position.x,
                y: position.y,
                display_name: monitor.name(),
                display_x: origin.x,
                display_y: origin.y,
                display_width: size.width,
                display_height: size.height,
                display_scale: scale,
            })
        })
        .flatten();
    PinWorkspacePresentation {
        scale: normalize_zoom(f64::from(window.get_zoom())),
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
                self.pins.revision_generations.remove(&id);
                self.pins.status_generations.remove(&id);
                self.pins.copy_generations.remove(&id);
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
            Message::Status(id, result) => match result {
                Ok(text) => self.pins.show_status_toast(id, text, false),
                Err(error) => self.pins.show_status_toast(id, error.to_string(), true),
            },
            Message::Copied(id, result) => match result {
                Ok(()) => {
                    self.pins.show_copied_feedback(id);
                    self.pins
                        .show_status_toast(id, tr("Copied").to_owned(), false);
                }
                Err(error) => self.pins.show_status_toast(id, error.to_string(), true),
            },
            Message::EditableSaved(id, image, result, origin) => match result {
                Ok(path) => {
                    let copied_path = path.clone();
                    let clipboard_result = self.clipboard.submit_origin(
                        clipboard::Request::WriteImage {
                            image,
                            finish: Box::new(move |result| {
                                send(Message::Status(
                                    id,
                                    Ok(super::editor::editable_save_status(&copied_path, result)),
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
            },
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
        view.window.set_busy(false);
        match result {
            Ok(image) => {
                let image = Arc::new(image);
                let new_viewport = (f64::from(image.width()), f64::from(image.height()));
                let size_changed = (new_viewport.0 - view.viewport.0).abs() > 0.5
                    || (new_viewport.1 - view.viewport.1).abs() > 0.5;
                view.window.set_picture(editor::to_slint(&image));
                view.window.set_image_has_alpha(image_has_alpha(&image));
                view.window.set_status(Default::default());
                let project = inline.canvas.document.snapshot();
                inline.sync(&view.window);
                view.content = Content::Image {
                    project: project.clone(),
                    rendered: image.clone(),
                };
                view.viewport = new_viewport;
                if size_changed {
                    resize_for_window(&view.window, view.viewport);
                    let window = view.window.clone_strong();
                    self.pins.apply_presentation(id, &window, None, false);
                }
                self.pins.bump_status_generation(id);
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
                inline.sync(&view.window);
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
        let Some(view) = self.pins.views.get_mut(&id) else {
            return Ok(());
        };
        match action {
            Action::ToggleEdit => {
                if let Content::Image { project, .. } = &view.content {
                    let next_editing = !view.window.get_editing();
                    if next_editing {
                        if view.editor.is_none() {
                            view.editor = Some(InlineEditor::from_project(project)?);
                        }
                        if let Some(inline) = view.editor.as_mut() {
                            inline.sync(&view.window);
                        }
                        view.window.set_editing(true);
                    } else {
                        if let Some(inline) = view.editor.as_mut() {
                            if inline.busy {
                                return Ok(());
                            }
                            inline.canvas.cancel_gesture();
                            inline.canvas.clear_selection();
                        }
                        InlineEditor::clear_draft(&view.window);
                        view.window.set_selected_object(CanvasBox::default());
                        view.window.set_show_adjustments(false);
                        view.window.set_editing(false);
                    }
                    resize_for_window(&view.window, view.viewport);
                    let window = view.window.clone_strong();
                    self.pins.apply_presentation(id, &window, None, false);
                }
            }
            Action::ToggleAdjustments => {
                resize_for_window(&view.window, view.viewport);
                let window = view.window.clone_strong();
                self.pins.apply_presentation(id, &window, None, false);
            }
            Action::Undo | Action::Redo | Action::DeleteSelected | Action::Adjust(_) => {
                if let Some(inline) = view.editor.as_mut().filter(|inline| !inline.busy) {
                    let changed = match action {
                        Action::Undo => inline.canvas.undo(),
                        Action::Redo => inline.canvas.redo(),
                        Action::DeleteSelected => inline.canvas.delete_selected(),
                        Action::Adjust(adjustments) => inline.canvas.set_adjustments(adjustments),
                        _ => unreachable!(),
                    };
                    if changed {
                        inline.start_render(id, &view.window);
                    } else {
                        inline.sync(&view.window);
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
                let finish = Box::new(move |result: Result<()>| send(Message::Copied(id, result)));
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
                        send(Message::EditableSaved(id, image, result, origin));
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
            Action::Resize(_) | Action::StepZoom(_) => {
                if view.window.get_locked() {
                    return Ok(());
                }
                let is_step_zoom = matches!(action, Action::StepZoom(_));
                let raw = match action {
                    Action::Resize(scale) => f64::from(scale),
                    Action::StepZoom(steps) => {
                        f64::from(view.window.get_zoom()) + f64::from(steps) * WHEEL_ZOOM_STEP
                    }
                    _ => unreachable!(),
                };
                let next = normalize_zoom(raw);
                if (next - f64::from(view.window.get_zoom())).abs() < 1e-4 {
                    return Ok(());
                }
                view.window.set_zoom(next as f32);
                resize_for_window(&view.window, view.viewport);
                let window = view.window.clone_strong();
                let state = presentation(&window);
                self.pins.apply_presentation(id, &window, None, false);
                if is_step_zoom {
                    self.queue_pin_state(id, state);
                } else {
                    self.save_pin_state_now(id, state)?;
                }
            }
            Action::Update => {
                let window = view.window.clone_strong();
                let state = presentation(&window);
                self.pins.apply_presentation(id, &window, None, false);
                self.queue_pin_state(id, state);
            }
            Action::Close => {
                let state = presentation(&view.window);
                let pending_snapshot = view
                    .editor
                    .as_ref()
                    .filter(|inline| inline.busy)
                    .map(|inline| inline.canvas.document.snapshot());
                self.pins.clear_placement_generation(id);
                self.pins.status_generations.remove(&id);
                self.pins.copy_generations.remove(&id);
                if let Some(project) = pending_snapshot {
                    let rev_gen = self.pins.next_revision_generation(id);
                    let viewport = (
                        f64::from(project.source.width().max(1)),
                        f64::from(project.source.height().max(1)),
                    );
                    let _ =
                        thread::Builder::new()
                            .name("clippy-pin-close-flush".into())
                            .spawn(move || {
                                let result = project.render().map_err(anyhow::Error::msg).and_then(
                                    |rendered| {
                                        image_project::EncodedRevision::encode(&project, &rendered)
                                            .map(|(encoded, _)| encoded)
                                    },
                                );
                                crate::memory::reclaim_unused();
                                send(Message::RevisionEncoded(id, rev_gen, viewport, result));
                            });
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
    fn zoom_and_opacity_normalization_clamp_and_remove_float_drift() {
        assert_eq!(normalize_zoom(1.50000011920929), 1.5);
        assert_eq!(normalize_zoom(4.5), 4.0);
        assert_eq!(normalize_zoom(0.1), 0.25);
        assert_eq!(normalize_zoom(f64::NAN), 1.0);

        assert_eq!(normalize_opacity(0.65000004), 0.65);
        assert_eq!(normalize_opacity(0.05), 0.15);
        assert_eq!(normalize_opacity(1.2), 1.0);
        assert_eq!(normalize_opacity(f64::NAN), 1.0);
    }

    #[test]
    fn wheel_steps_handle_line_and_hidpi_pixel_deltas() {
        let mut accum = 0.0;
        assert_eq!(
            wheel_steps(MouseScrollDelta::LineDelta(0.0, 1.0), 1.0, &mut accum),
            1
        );
        assert_eq!(
            wheel_steps(MouseScrollDelta::LineDelta(0.0, -0.4), 1.0, &mut accum),
            -1
        );

        assert_eq!(
            wheel_steps(
                MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, 24.0)),
                2.0,
                &mut accum
            ),
            0
        );
        assert_eq!(
            wheel_steps(
                MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, 24.0)),
                2.0,
                &mut accum
            ),
            1
        );
        assert_eq!(accum, 0.0);
    }

    #[test]
    fn pin_layout_scales_past_150_percent_and_accounts_for_editing_and_monitor_bounds() {
        let normal = pin_layout(
            (320.0, 200.0),
            1.0,
            true,
            false,
            false,
            Some((1920.0, 1200.0)),
        );
        assert_eq!((normal.width, normal.height), (320.0, 200.0));
        assert_eq!(normal.content_scale, 1.0);
        assert_eq!(normal.desired_width, 0.0);

        let zoomed_200 = pin_layout(
            (320.0, 200.0),
            2.0,
            true,
            false,
            false,
            Some((1920.0, 1200.0)),
        );
        assert_eq!((zoomed_200.width, zoomed_200.height), (640.0, 400.0));
        assert_eq!(zoomed_200.content_scale, 1.0);

        let shrunk = pin_layout(
            (320.0, 200.0),
            0.25,
            true,
            false,
            false,
            Some((1920.0, 1200.0)),
        );
        assert_eq!((shrunk.width, shrunk.height), (156.0, 64.0));
        assert_eq!(shrunk.desired_width, 80.0);

        let text = pin_layout(
            (200.0, 100.0),
            1.0,
            false,
            false,
            false,
            Some((1920.0, 1200.0)),
        );
        assert_eq!((text.width, text.height), (228.0, 124.0));

        // 超过显示器尺寸时窗口按比例限幅，同时提高 content_scale 确保 400% 持续清晰放大。
        let large_400 = pin_layout(
            (1920.0, 1080.0),
            4.0,
            true,
            false,
            false,
            Some((1920.0, 1200.0)),
        );
        assert!(large_400.width <= 1904.0 && large_400.height <= 1184.0);
        assert!(large_400.content_scale > 1.5);

        let editing = pin_layout(
            (320.0, 200.0),
            1.0,
            true,
            true,
            false,
            Some((1920.0, 1200.0)),
        );
        assert_eq!(editing.width, 540.0);
        assert_eq!(editing.height, 332.0);
        assert_eq!(editing.desired_width, 320.0);
        let adjusting = pin_layout(
            (320.0, 200.0),
            1.0,
            true,
            true,
            true,
            Some((1920.0, 1200.0)),
        );
        assert_eq!(adjusting.width, 540.0);
        assert_eq!(adjusting.height, 390.0);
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
    fn restore_physical_position_handles_mixed_dpi_monitors_and_fallback() {
        let edp = MonitorGeometry {
            name: Some("eDP-1".into()),
            pos: (0, 966),
            size: (2560, 1600),
            scale_factor: 2560.0 / 1920.0,
        };
        let hdmi = MonitorGeometry {
            name: Some("HDMI-1".into()),
            pos: (1920, 0),
            size: (2560, 1440),
            scale_factor: 1.0,
        };
        let monitors = vec![edp.clone(), hdmi.clone()];

        let on_hdmi = StoredPinPlacement {
            x: 2120.0,
            y: 120.0,
            display_name: Some("HDMI-1".into()),
            display_x: 1920.0,
            display_y: 0.0,
            display_width: 2560.0,
            display_height: 1440.0,
            display_scale: 1.0,
        };
        assert_eq!(
            restore_physical_position(&on_hdmi, &monitors, Some("eDP-1"), (460.0, 410.0)),
            Some((2120, 120))
        );

        let on_edp = StoredPinPlacement {
            x: 180.0,
            y: 825.0,
            display_name: Some("eDP-1".into()),
            display_x: 0.0,
            display_y: 724.5,
            display_width: 1920.0,
            display_height: 1200.0,
            display_scale: edp.scale_factor,
        };
        assert_eq!(
            restore_physical_position(&on_edp, &monitors, Some("eDP-1"), (460.0, 410.0)),
            Some((240, 1100))
        );

        let missing_display = StoredPinPlacement {
            x: 4200.0,
            y: 1200.0,
            display_name: Some("DP-9".into()),
            display_x: 1920.0,
            display_y: 0.0,
            display_width: 2560.0,
            display_height: 1440.0,
            display_scale: 1.0,
        };
        assert_eq!(
            restore_physical_position(&missing_display, &monitors, Some("eDP-1"), (460.0, 410.0)),
            Some((1947, 2019))
        );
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
