use super::{capture, clipboard, image_project, post, settings, use_app, vision, App, Event};
use crate::{
    locale::{message, tr},
    AppWindow, CanvasBox, ClippyTheme, EditorWindow,
};
use anyhow::{anyhow, Result};
use clippy_capture::{
    annotation::{arrow_wings, Bounds, ObjectDrag},
    editor::{Adjustments, Editor, ImageProject, Tool},
};
use clippy_core::image_output::SaveTarget;
use image::RgbaImage;
use slint::{
    CloseRequestResponse, Color, ComponentHandle, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel,
};
use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
};

const COLORS: [&str; 6] = [
    "#ff3b30", "#ff9500", "#34c759", "#0a84ff", "#ffffff", "#171717",
];
const RGB_COLORS: [[u8; 3]; 6] = [
    [0xff, 0x3b, 0x30],
    [0xff, 0x95, 0x00],
    [0x34, 0xc7, 0x59],
    [0x0a, 0x84, 0xff],
    [0xff, 0xff, 0xff],
    [0x17, 0x17, 0x17],
];
const OBJECT_TOOL: usize = Tool::ALL.len();
const ERASER_TOOL: usize = Tool::ALL.len() + 1;
const CROP_TOOL: usize = Tool::ALL.len() + 2;
const PICK_TOOL: usize = Tool::ALL.len() + 3;
pub(super) const MAX_STROKE_POINTS: usize = 4_096;

fn tool_labels() -> ModelRc<slint::SharedString> {
    ModelRc::new(VecModel::from(
        Tool::ALL
            .into_iter()
            .map(|tool| tr(tool.label()).into())
            .chain(["Object", "Eraser", "Crop", "Pick color"].map(|label| tr(label).into()))
            .collect::<Vec<_>>(),
    ))
}

pub(super) enum Action {
    Undo,
    Redo,
    DeleteSelected,
    Adjust(Adjustments),
    Copy,
    Save,
    SaveEditable,
    Close,
    Pin,
    Analyze(vision::Mode),
    Sample([f32; 2]),
}

pub(super) struct View {
    id: u64,
    window: EditorWindow,
    document: Editor,
    current: Arc<RgbaImage>,
    stroke: Vec<[f32; 2]>,
    drag: Option<ObjectDrag>,
    selected_index: Option<usize>,
    busy: bool,
}

impl View {
    pub(super) fn set_theme(&self, theme: i32) {
        self.window.global::<ClippyTheme>().set_index(theme);
    }

    pub(super) fn refresh_language(&self) {
        self.window.set_tools(tool_labels());
    }

    fn sync_document_state(&self) {
        let (width, height) = self.document.source_dimensions();
        let adj = self.document.adjustments();
        self.window.set_source_width(width.max(1) as f32);
        self.window.set_source_height(height.max(1) as f32);
        self.window
            .set_aspect(width.max(1) as f32 / height.max(1) as f32);
        self.window.set_grayscale_value(adj.grayscale);
        self.window.set_brightness_value(adj.brightness);
        self.window.set_contrast_value(adj.contrast);
        self.window.set_saturation_value(adj.saturation);
        self.window.set_corner_value(adj.corner_radius);
        self.window.set_can_undo(self.document.can_undo());
        self.window.set_can_redo(self.document.has_redo());
        let selected_box = self
            .selected_index
            .and_then(|idx| self.document.object_bounds(idx))
            .map(to_canvas_box)
            .unwrap_or_default();
        self.window.set_selected_object(selected_box);
    }

    fn clear_selection(&mut self) {
        self.drag = None;
        self.selected_index = None;
        self.window.set_selected_object(CanvasBox::default());
    }

    fn clear_draft(&self) {
        self.window.set_draft_active(false);
        self.window.set_draft_path(Default::default());
    }

    fn update_draft(&self, tool: usize) {
        let color_idx =
            (self.window.get_selected_color().max(0) as usize).min(RGB_COLORS.len() - 1);
        let [r, g, b] = RGB_COLORS[color_idx];
        self.window.set_draft_color(Color::from_rgb_u8(r, g, b));

        if let Some(drag) = self.drag {
            if let Some(&current) = self.stroke.last() {
                let offset = drag.offset([f64::from(current[0]), f64::from(current[1])]);
                self.window
                    .set_draft_box(to_canvas_box(drag.bounds.translated(offset)));
                self.window.set_draft_kind(1);
                self.window.set_draft_active(true);
            }
            return;
        }

        let Some(&first) = self.stroke.first() else {
            self.clear_draft();
            return;
        };
        let last = *self.stroke.last().unwrap_or(&first);
        let (width, height) = self.document.source_dimensions();
        let w = f64::from(width.max(1));
        let h = f64::from(height.max(1));

        if tool == CROP_TOOL {
            self.window.set_draft_box(CanvasBox {
                active: true,
                left: first[0],
                top: first[1],
                right: last[0],
                bottom: last[1],
            });
            self.window.set_draft_kind(5);
            self.window.set_draft_active(true);
            return;
        }

        let Some(&editor_tool) = Tool::ALL.get(tool) else {
            self.clear_draft();
            return;
        };

        match editor_tool {
            Tool::Pen | Tool::Marker => {
                let mut path = String::new();
                for (index, pt) in self.stroke.iter().enumerate() {
                    let cmd = if index == 0 { 'M' } else { 'L' };
                    let _ = write!(
                        path,
                        "{cmd}{:.1} {:.1} ",
                        f64::from(pt[0]) * w,
                        f64::from(pt[1]) * h
                    );
                }
                self.window.set_draft_path(path.into());
                self.window.set_draft_kind(3);
                self.window.set_draft_active(true);
            }
            Tool::Line | Tool::Measure => {
                let path = format!(
                    "M{:.1} {:.1} L{:.1} {:.1}",
                    f64::from(first[0]) * w,
                    f64::from(first[1]) * h,
                    f64::from(last[0]) * w,
                    f64::from(last[1]) * h
                );
                self.window.set_draft_path(path.into());
                self.window.set_draft_kind(3);
                self.window.set_draft_active(true);
            }
            Tool::Arrow => {
                let p0 = [f64::from(first[0]) * w, f64::from(first[1]) * h];
                let p1 = [f64::from(last[0]) * w, f64::from(last[1]) * h];
                let wings = arrow_wings(p0, p1, f64::from(self.window.get_stroke_value()));
                let path = format!(
                    "M{:.1} {:.1} L{:.1} {:.1} M{:.1} {:.1} L{:.1} {:.1} M{:.1} {:.1} L{:.1} {:.1}",
                    p0[0],
                    p0[1],
                    p1[0],
                    p1[1],
                    p1[0],
                    p1[1],
                    wings[0][0],
                    wings[0][1],
                    p1[0],
                    p1[1],
                    wings[1][0],
                    wings[1][1]
                );
                self.window.set_draft_path(path.into());
                self.window.set_draft_kind(3);
                self.window.set_draft_active(true);
            }
            Tool::Ellipse => {
                self.window.set_draft_box(CanvasBox {
                    active: true,
                    left: first[0],
                    top: first[1],
                    right: last[0],
                    bottom: last[1],
                });
                self.window.set_draft_kind(2);
                self.window.set_draft_active(true);
            }
            Tool::Rectangle => {
                self.window.set_draft_box(CanvasBox {
                    active: true,
                    left: first[0],
                    top: first[1],
                    right: last[0],
                    bottom: last[1],
                });
                self.window.set_draft_kind(1);
                self.window.set_draft_active(true);
            }
            Tool::Highlight | Tool::Blur | Tool::Mosaic | Tool::Spotlight | Tool::Magnifier => {
                self.window.set_draft_box(CanvasBox {
                    active: true,
                    left: first[0],
                    top: first[1],
                    right: last[0],
                    bottom: last[1],
                });
                self.window.set_draft_kind(7);
                self.window.set_draft_active(true);
            }
            Tool::Text => self.clear_draft(),
        }
    }

    fn open(
        id: u64,
        image: Arc<RgbaImage>,
        document: Editor,
        theme: i32,
        browse: bool,
        editable_save_available: bool,
    ) -> Result<Self> {
        let window = EditorWindow::new()?;
        window.set_browse(browse);
        window.set_editable_save_available(editable_save_available);
        let appearance = window.global::<ClippyTheme>();
        appearance.set_index(theme);
        settings::connect_window_frame(&window, appearance);
        window.set_tools(tool_labels());
        window.set_text_tool_index(
            Tool::ALL
                .iter()
                .position(|tool| *tool == Tool::Text)
                .expect("文字工具可用") as i32,
        );
        window.set_object_tool_index(OBJECT_TOOL as i32);
        window.set_eraser_tool_index(ERASER_TOOL as i32);
        window.set_crop_tool_index(CROP_TOOL as i32);
        window.set_pick_tool_index(PICK_TOOL as i32);
        window.set_picture(to_slint(&image));
        let view = Self {
            id,
            window,
            document,
            current: image,
            stroke: Vec::new(),
            drag: None,
            selected_index: None,
            busy: false,
        };
        view.sync_document_state();

        let window = &view.window;
        window.on_tool_changed(|tool| {
            edit_sync(|editor| {
                if tool as usize != OBJECT_TOOL {
                    editor.clear_selection();
                }
            })
        });
        window.on_start_stroke(|x, y, px, py, tool| {
            edit_sync(|editor| {
                let tool = tool as usize;
                editor.stroke.clear();
                editor.drag = None;
                editor.clear_draft();
                if tool == OBJECT_TOOL {
                    let hit = editor
                        .document
                        .hit_object([f64::from(x), f64::from(y)], [f64::from(px), f64::from(py)]);
                    if let Some(hit) = hit {
                        editor.selected_index = Some(hit.index);
                        editor.drag = Some(hit);
                        editor.window.set_selected_object(to_canvas_box(hit.bounds));
                        editor.stroke.push([x, y]);
                    } else {
                        editor.clear_selection();
                    }
                    return;
                }
                editor.clear_selection();
                if tool == ERASER_TOOL {
                    if editor
                        .document
                        .erase_at([f64::from(x), f64::from(y)], [f64::from(px), f64::from(py)])
                    {
                        editor.render();
                    }
                    return;
                }
                editor.stroke.push([x, y]);
                editor.update_draft(tool);
            })
        });
        window.on_move_stroke(|x, y, tool| {
            edit_sync(|editor| {
                let tool = tool as usize;
                if editor.drag.is_some() {
                    if editor.stroke.len() <= 1 {
                        editor.stroke.push([x, y]);
                    } else {
                        editor.stroke[1] = [x, y];
                    }
                    editor.update_draft(tool);
                    return;
                }
                if editor.stroke.is_empty() {
                    return;
                }
                if matches!(Tool::ALL.get(tool), Some(Tool::Pen | Tool::Marker)) {
                    if editor.stroke.len() < MAX_STROKE_POINTS {
                        editor.stroke.push([x, y]);
                    }
                } else if editor.stroke.len() == 1 {
                    editor.stroke.push([x, y]);
                } else {
                    editor.stroke[1] = [x, y];
                }
                editor.update_draft(tool);
            })
        });
        window.on_finish_stroke(|x, y, tool, color, size, text| {
            edit_sync(|editor| {
                editor.clear_draft();
                let tool = tool as usize;
                if let Some(drag) = editor.drag.take() {
                    editor.stroke.clear();
                    if editor
                        .document
                        .move_object(drag, [f64::from(x), f64::from(y)])
                    {
                        editor.selected_index = Some(drag.index);
                        editor.render();
                    }
                    return;
                }
                if editor.stroke.is_empty() {
                    return;
                }
                let mut points = std::mem::take(&mut editor.stroke);
                points.push([x, y]);
                if tool == PICK_TOOL {
                    action(Action::Sample([x, y]));
                    return;
                }
                if tool == CROP_TOOL {
                    let [x0, y0] = points[0];
                    match editor.document.crop([x0, y0, x, y]) {
                        Ok(true) => editor.render(),
                        Ok(false) => {}
                        Err(error) => editor.set_status(error),
                    }
                    return;
                }
                if tool == OBJECT_TOOL || tool == ERASER_TOOL {
                    return;
                }
                let Some(&editor_tool) = Tool::ALL.get(tool) else {
                    return;
                };
                let Some(&color) = COLORS.get(color as usize) else {
                    return;
                };
                match editor
                    .document
                    .annotate(editor_tool, &points, color, size, text.as_str())
                {
                    Ok(true) => editor.render(),
                    Ok(false) => {}
                    Err(error) => editor.set_status(error),
                }
            })
        });
        window.on_cancel_gesture(|| {
            edit_sync(|editor| {
                editor.stroke.clear();
                editor.drag = None;
                editor.clear_draft();
            })
        });
        window.on_delete_selected(|| action(Action::DeleteSelected));
        window.on_undo(|| action(Action::Undo));
        window.on_redo(|| action(Action::Redo));
        window.on_adjustments(
            |grayscale, brightness, contrast, saturation, corner_radius| {
                action(Action::Adjust(Adjustments {
                    grayscale,
                    brightness,
                    contrast,
                    saturation,
                    corner_radius,
                }))
            },
        );
        window.on_copy(|| action(Action::Copy));
        window.on_save(|| action(Action::Save));
        window.on_save_editable(|| action(Action::SaveEditable));
        window.on_pin(|| action(Action::Pin));
        window.on_recognize(|| action(Action::Analyze(vision::Mode::Recognize)));
        window.on_scan_code(|| action(Action::Analyze(vision::Mode::Scan)));
        window.on_close_editor(|| action(Action::Close));
        window.window().on_close_requested(|| {
            action(Action::Close);
            CloseRequestResponse::KeepWindowShown
        });
        window.show()?;
        Ok(view)
    }

    pub(super) fn show(&self) -> Result<()> {
        Ok(self.window.show()?)
    }

    fn set_status(&self, status: String) {
        self.window.set_status(status.into());
    }

    fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
        self.window.set_busy(busy);
        self.sync_document_state();
    }

    fn render(&mut self) {
        self.sync_document_state();
        let project = self.document.snapshot();
        let id = self.id;
        self.set_busy(true);
        self.window.set_output_ready(false);
        self.set_status(tr("Rendering…").to_owned());
        if let Err(error) = thread::Builder::new()
            .name("clippy-render".into())
            .spawn(move || {
                let result = project.render().map_err(anyhow::Error::msg);
                drop(project);
                crate::memory::reclaim_unused();
                post(Event::EditorRendered(id, result));
            })
        {
            self.rendered(Err(error.into()));
        }
    }

    fn rendered(&mut self, result: Result<RgbaImage>) {
        match result {
            Ok(image) => {
                self.window.set_picture(to_slint(&image));
                self.current = Arc::new(image);
                self.set_status(String::new());
                self.window.set_output_ready(true);
            }
            Err(error) => self.set_status(message("Could not render image: {0}", &[&error])),
        }
        self.set_busy(false);
    }
}

impl Drop for View {
    fn drop(&mut self) {
        self.window.set_picture(slint::Image::default());
        let _ = self.window.hide();
    }
}

fn to_canvas_box(bounds: Bounds) -> CanvasBox {
    CanvasBox {
        active: true,
        left: bounds.left as f32,
        top: bounds.top as f32,
        right: bounds.right as f32,
        bottom: bounds.bottom as f32,
    }
}

pub(super) fn to_slint(image: &RgbaImage) -> slint::Image {
    let pixels = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
        image.as_raw(),
        image.width(),
        image.height(),
    );
    slint::Image::from_rgba8(pixels)
}

fn action(action: Action) {
    post(Event::EditorAction(action));
}

fn edit_sync(edit: impl FnOnce(&mut View)) {
    use_app(|app| {
        if let Some(editor) = app.editor.as_mut().filter(|editor| !editor.busy) {
            edit(editor);
        }
    });
}

fn editable_save_status(path: &Path, clipboard: Result<()>) -> String {
    match clipboard {
        Ok(()) => message("Saved and copied {0}", &[&path.display()]),
        Err(error) => message(
            "Saved to {0}, but could not copy: {1}",
            &[&path.display(), &error],
        ),
    }
}

impl App {
    fn history_owner(&self, owner: &slint::Weak<AppWindow>) -> Option<AppWindow> {
        let current = self.window.as_ref()?;
        owner.upgrade().filter(|window| {
            !current.get_show_settings() && std::ptr::eq(window.window(), current.window())
        })
    }

    pub(super) fn open_editor_file(&mut self, owner: slint::Weak<AppWindow>, path: PathBuf) {
        let Some(window) = self.history_owner(&owner) else {
            return;
        };
        if self.editor.is_some() {
            self.status("Close the current image before opening another one");
            return;
        }
        if self.editor_import_pending {
            self.status("An image is already opening");
            return;
        }
        let storage = self.storage.client();
        match thread::Builder::new()
            .name("clippy-png-open".into())
            .spawn(move || {
                let result = image_project::open(&path, &storage);
                post(Event::EditorFileOpened(owner, result));
            }) {
            Ok(_) => {
                self.editor_import_pending = true;
                window.set_action_status(tr("Opening PNG…").into());
            }
            Err(error) => self.status(error.to_string()),
        }
    }

    pub(super) fn editor_file_opened(
        &mut self,
        owner: slint::Weak<AppWindow>,
        result: Result<image_project::Prepared>,
    ) {
        self.editor_import_pending = false;
        if self.history_owner(&owner).is_none() {
            return;
        }
        match result.and_then(|(image, project)| self.open_viewer_project(image, project)) {
            Ok(()) => {
                self.status("");
                self.hide();
            }
            Err(error) => self.status(message("Could not open PNG: {0}", &[&error])),
        }
    }

    pub(super) fn open_editor(&mut self, image: RgbaImage) -> Result<()> {
        let image = Arc::new(image);
        self.show_editor(image.clone(), Editor::new(image), false)
    }

    pub(super) fn open_editor_project(
        &mut self,
        image: Arc<RgbaImage>,
        project: ImageProject,
    ) -> Result<()> {
        self.show_editor(
            image,
            Editor::from_project(project).map_err(anyhow::Error::msg)?,
            false,
        )
    }

    pub(super) fn open_viewer_project(
        &mut self,
        image: Arc<RgbaImage>,
        project: ImageProject,
    ) -> Result<()> {
        anyhow::ensure!(
            self.editor.is_none(),
            "Close the current image before opening another one"
        );
        self.show_editor(
            image,
            Editor::from_project(project).map_err(anyhow::Error::msg)?,
            true,
        )
    }

    fn show_editor(&mut self, image: Arc<RgbaImage>, document: Editor, browse: bool) -> Result<()> {
        if let Some(view) = self.editor.as_ref() {
            return view.show();
        }
        self.editor_id += 1;
        self.editor = Some(View::open(
            self.editor_id,
            image,
            document,
            settings::theme_index(&self.config.theme),
            browse,
            self.config.storage_mode != "memory",
        )?);
        Ok(())
    }

    pub(super) fn editor_rendered(&mut self, id: u64, result: Result<RgbaImage>) {
        if let Some(editor) = self.editor.as_mut().filter(|editor| editor.id == id) {
            editor.rendered(result);
        } else {
            drop(result);
            crate::memory::reclaim_unused();
            self.schedule_idle_reclaim();
        }
    }

    pub(super) fn editor_output(&mut self, id: u64, result: Result<String>) {
        if let Some(editor) = self.editor.as_mut().filter(|editor| editor.id == id) {
            editor.set_status(
                result.unwrap_or_else(|error| message("Image output failed: {0}", &[&error])),
            );
            editor.set_busy(false);
        }
    }

    pub(super) fn editor_revision_saved(
        &mut self,
        id: u64,
        result: Result<PathBuf>,
        origin: clipboard::Origin,
    ) {
        let Some(editor) = self.editor.as_ref().filter(|editor| editor.id == id) else {
            return;
        };
        let path = match result {
            Ok(path) => path,
            Err(error) => return self.editor_output(id, Err(error)),
        };
        let copied_path = path.clone();
        let result = self.clipboard.submit_origin(
            clipboard::Request::WriteImage {
                image: editor.current.clone(),
                finish: Box::new(move |result| {
                    post(Event::EditorOutput(
                        id,
                        Ok(editable_save_status(&copied_path, result)),
                    ));
                }),
            },
            origin,
        );
        if let Err(error) = result {
            self.editor_output(id, Ok(editable_save_status(&path, Err(error))));
        }
    }

    pub(super) fn edit(&mut self, action: Action) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        // 保持每个编辑窗口至多一个工作任务，输出未提交时窗口继续承载它的反馈。
        if editor.busy {
            return;
        }
        match action {
            Action::Close => {
                self.editor.take();
                self.schedule_idle_reclaim();
            }
            Action::Undo => {
                editor.clear_selection();
                if editor.document.undo() {
                    editor.render();
                }
            }
            Action::Redo => {
                editor.clear_selection();
                if editor.document.redo() {
                    editor.render();
                }
            }
            Action::DeleteSelected => {
                if let Some(index) = editor.selected_index.take() {
                    editor.clear_selection();
                    if editor.document.remove_object(index) {
                        editor.render();
                    }
                }
            }
            Action::Adjust(adjustments) => {
                if editor.document.set_adjustments(adjustments) {
                    editor.render();
                }
            }
            Action::Copy => {
                if !editor.window.get_output_ready() {
                    return;
                }
                let id = editor.id;
                let result = self.clipboard.submit_from(
                    clipboard::Request::WriteImage {
                        image: editor.current.clone(),
                        finish: Box::new(move |result| {
                            post(Event::EditorOutput(
                                id,
                                result.map(|()| tr("Image copied").to_owned()),
                            ))
                        }),
                    },
                    editor.window.window(),
                );
                match result {
                    Ok(()) => editor.set_busy(true),
                    Err(error) => editor.set_status(error.to_string()),
                }
            }
            Action::Save | Action::SaveEditable => {
                if !editor.window.get_output_ready() {
                    return;
                }
                let target = SaveTarget::from_config(
                    &self.config,
                    &self.paths.screenshot_default(self.identity),
                );
                let id = editor.id;
                let image = editor.current.clone();
                let revision = matches!(action, Action::SaveEditable).then(|| {
                    (
                        editor.document.snapshot(),
                        self.storage.client(),
                        self.clipboard.origin(editor.window.window()),
                    )
                });
                editor.set_busy(true);
                editor.set_status(tr("Saving…").to_owned());
                if let Err(error) = thread::Builder::new()
                    .name("clippy-image-save".into())
                    .spawn(move || match revision {
                        Some((project, storage, origin)) => {
                            let result =
                                image_project::save_editable(&project, &image, &target, &storage);
                            post(Event::EditorRevisionSaved(id, result, origin));
                        }
                        None => {
                            let result = capture::save_png(&image, &target)
                                .map(|path| message("Saved to {0}", &[&path.display()]));
                            post(Event::EditorOutput(id, result));
                        }
                    })
                {
                    self.editor_output(id, Err(anyhow!(error)));
                }
            }
            Action::Pin => {
                if editor.window.get_output_ready() {
                    let snapshot = editor.document.snapshot();
                    let image = editor.current.clone();
                    let result = self.pins.create(
                        super::pins::PinRequest::Editor(editor.id),
                        snapshot,
                        image,
                        self.storage.client(),
                    );
                    editor.set_status(match result {
                        Ok(()) => tr("Adding to the pinned workspace…").to_owned(),
                        Err(error) => error.to_string(),
                    });
                }
            }
            Action::Analyze(mode) => {
                if editor.window.get_output_ready() {
                    let image = editor.current.clone();
                    let id = editor.id;
                    if let Err(error) = self.analyze_image(image, mode) {
                        self.editor_output(id, Err(error));
                    }
                }
            }
            Action::Sample([x, y]) => {
                if !editor.window.get_output_ready() {
                    return;
                }
                let (width, height) = editor.current.dimensions();
                let pixel = editor.current.get_pixel(
                    ((x * width as f32) as u32).min(width - 1),
                    ((y * height as f32) as u32).min(height - 1),
                );
                let color = format!("#{:02X}{:02X}{:02X}", pixel[0], pixel[1], pixel[2]);
                let id = editor.id;
                let result = self.clipboard.submit_from(
                    clipboard::Request::WriteText {
                        text: color.clone(),
                        finish: Box::new(move |result| {
                            post(Event::EditorOutput(
                                id,
                                result.map(|()| message("Copied {0}", &[&color])),
                            ));
                        }),
                    },
                    editor.window.window(),
                );
                match result {
                    Ok(()) => editor.set_busy(true),
                    Err(error) => editor.set_status(error.to_string()),
                }
            }
        }
    }
}
