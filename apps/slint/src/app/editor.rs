use super::{capture, clipboard, image_project, post, settings, use_app, vision, App, Event};
use crate::{
    locale::{message, tr},
    AppWindow, CanvasBox, ClippyTheme, EditorWindow,
};
use anyhow::{anyhow, Result};
use clippy_capture::{
    annotation::{arrow_wings, Bounds, ObjectDrag},
    editor::{Adjustments, Editor, ImageProject, Tool},
    project::{DocumentWatermark, WatermarkMode},
};
use clippy_core::image_output::SaveTarget;
use image::RgbaImage;
use slint::{
    CloseRequestResponse, Color, ComponentHandle, ModelRc, Rgba8Pixel, SharedPixelBuffer, Timer,
    VecModel,
};
use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::Duration,
};

pub(super) const COLORS: [&str; 6] = [
    "#ff3b30", "#ffcc00", "#34c759", "#0a84ff", "#ffffff", "#111111",
];
pub(super) const RGB_COLORS: [[u8; 3]; 6] = [
    [0xff, 0x3b, 0x30],
    [0xff, 0xcc, 0x00],
    [0x34, 0xc7, 0x59],
    [0x0a, 0x84, 0xff],
    [0xff, 0xff, 0xff],
    [0x11, 0x11, 0x11],
];
pub(super) const OBJECT_TOOL: usize = Tool::ALL.len();
pub(super) const ERASER_TOOL: usize = Tool::ALL.len() + 1;
pub(super) const CROP_TOOL: usize = Tool::ALL.len() + 2;
pub(super) const PICK_TOOL: usize = Tool::ALL.len() + 3;
pub(super) const MAX_STROKE_POINTS: usize = 4_096;

pub(super) fn text_tool_index() -> usize {
    Tool::ALL
        .iter()
        .position(|tool| *tool == Tool::Text)
        .expect("文字工具可用")
}

pub(super) fn step_tool_index() -> usize {
    Tool::ALL
        .iter()
        .position(|tool| *tool == Tool::Step)
        .expect("序号工具可用")
}

pub(super) fn watermark_mode_index(wm: &DocumentWatermark) -> i32 {
    match wm.mode {
        WatermarkMode::Off => 0,
        WatermarkMode::Corner => 1,
        WatermarkMode::Tiled => 2,
    }
}

pub(super) fn watermark_from_ui(
    mode: i32,
    text: &str,
    include_date: bool,
    opacity: f32,
) -> DocumentWatermark {
    let mode = match mode {
        1 => WatermarkMode::Corner,
        2 => WatermarkMode::Tiled,
        _ => WatermarkMode::Off,
    };
    DocumentWatermark {
        mode,
        text: text.trim().to_string(),
        include_date,
        opacity: opacity.clamp(0.05, 0.85),
    }
}

pub(super) fn tool_labels() -> ModelRc<slint::SharedString> {
    ModelRc::new(VecModel::from(
        Tool::ALL
            .into_iter()
            .map(|tool| tr(tool.label()).into())
            .chain(["Object", "Eraser", "Crop", "Pick color"].map(|label| tr(label).into()))
            .collect::<Vec<_>>(),
    ))
}

pub(super) struct DraftPreview {
    pub(super) active: bool,
    pub(super) kind: i32,
    pub(super) bounds: CanvasBox,
    pub(super) path: String,
    pub(super) label: String,
    pub(super) color: Color,
}

impl Default for DraftPreview {
    fn default() -> Self {
        Self {
            active: false,
            kind: 0,
            bounds: CanvasBox::default(),
            path: String::new(),
            label: String::new(),
            color: Color::from_rgb_u8(RGB_COLORS[0][0], RGB_COLORS[0][1], RGB_COLORS[0][2]),
        }
    }
}

fn clamp_norm(x: f32, y: f32) -> [f32; 2] {
    [
        if x.is_finite() {
            x.clamp(0.0, 1.0)
        } else {
            0.0
        },
        if y.is_finite() {
            y.clamp(0.0, 1.0)
        } else {
            0.0
        },
    ]
}

pub(super) enum StartOutcome {
    Unchanged,
    SelectionChanged,
    Draft,
    Rendered,
}

pub(super) enum FinishOutcome {
    Unchanged,
    SelectionChanged,
    Rendered,
    Sample([f32; 2]),
    Error(String),
}

/// 查看器与贴图内联编辑共用的标注交互状态，统一对象命中、擦除、裁剪与草图预览。
pub(super) struct CanvasSession {
    pub(super) document: Editor,
    pub(super) stroke: Vec<[f32; 2]>,
    pub(super) drag: Option<ObjectDrag>,
    pub(super) selected_index: Option<usize>,
    pub(super) step_override: Option<u32>,
}

impl CanvasSession {
    pub(super) fn new(document: Editor) -> Self {
        Self {
            document,
            stroke: Vec::new(),
            drag: None,
            selected_index: None,
            step_override: None,
        }
    }

    pub(super) fn next_step_number(&self) -> i32 {
        self.step_override
            .unwrap_or_else(|| self.document.next_step_number())
            .clamp(1, 999) as i32
    }

    pub(super) fn reset_step_counter(&mut self) {
        self.step_override = Some(1);
    }

    pub(super) fn clear_selection(&mut self) {
        self.drag = None;
        self.selected_index = None;
    }

    pub(super) fn cancel_gesture(&mut self) {
        self.stroke.clear();
        self.drag = None;
    }

    pub(super) fn selected_box(&self) -> CanvasBox {
        self.selected_index
            .and_then(|idx| self.document.object_bounds(idx))
            .map(to_canvas_box)
            .unwrap_or_default()
    }

    pub(super) fn tool_changed(&mut self, tool: usize) -> bool {
        if tool != OBJECT_TOOL && (self.drag.is_some() || self.selected_index.is_some()) {
            self.clear_selection();
            true
        } else {
            false
        }
    }

    pub(super) fn draft_preview(
        &self,
        tool: usize,
        color_idx: usize,
        stroke_width: f32,
        text: &str,
    ) -> DraftPreview {
        let color_idx = color_idx.min(RGB_COLORS.len() - 1);
        let [r, g, b] = RGB_COLORS[color_idx];
        let color = Color::from_rgb_u8(r, g, b);

        if let Some(drag) = self.drag {
            if let Some(&current) = self.stroke.last() {
                let offset = drag.offset([f64::from(current[0]), f64::from(current[1])]);
                return DraftPreview {
                    active: true,
                    kind: 10,
                    bounds: to_canvas_box(drag.bounds.translated(offset)),
                    path: String::new(),
                    label: String::new(),
                    color,
                };
            }
            return DraftPreview {
                color,
                ..DraftPreview::default()
            };
        }

        let Some(&first) = self.stroke.first() else {
            return DraftPreview {
                color,
                ..DraftPreview::default()
            };
        };
        let last = *self.stroke.last().unwrap_or(&first);
        let (width, height) = self.document.source_dimensions();
        let w = f64::from(width.max(1));
        let h = f64::from(height.max(1));
        let box_bounds = CanvasBox {
            active: true,
            left: first[0],
            top: first[1],
            right: last[0],
            bottom: last[1],
        };

        if tool == CROP_TOOL {
            return DraftPreview {
                active: true,
                kind: 5,
                bounds: box_bounds,
                path: String::new(),
                label: String::new(),
                color,
            };
        }

        let Some(&editor_tool) = Tool::ALL.get(tool) else {
            return DraftPreview {
                color,
                ..DraftPreview::default()
            };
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
                DraftPreview {
                    active: true,
                    kind: if editor_tool == Tool::Marker { 4 } else { 3 },
                    bounds: CanvasBox::default(),
                    path,
                    label: String::new(),
                    color,
                }
            }
            Tool::Line => DraftPreview {
                active: true,
                kind: 3,
                bounds: CanvasBox::default(),
                path: format!(
                    "M{:.1} {:.1} L{:.1} {:.1}",
                    f64::from(first[0]) * w,
                    f64::from(first[1]) * h,
                    f64::from(last[0]) * w,
                    f64::from(last[1]) * h
                ),
                label: String::new(),
                color,
            },
            Tool::Measure => {
                let p0 = [f64::from(first[0]) * w, f64::from(first[1]) * h];
                let p1 = [f64::from(last[0]) * w, f64::from(last[1]) * h];
                let dx = p1[0] - p0[0];
                let dy = p1[1] - p0[1];
                let dist = dx.hypot(dy);
                let angle = dy.atan2(dx);
                let tick = (f64::from(stroke_width) * 2.5).max(6.0);
                let nx = -angle.sin() * tick;
                let ny = angle.cos() * tick;
                DraftPreview {
                    active: true,
                    kind: 3,
                    bounds: box_bounds,
                    path: format!(
                        "M{:.1} {:.1} L{:.1} {:.1} M{:.1} {:.1} L{:.1} {:.1} M{:.1} {:.1} L{:.1} {:.1}",
                        p0[0],
                        p0[1],
                        p1[0],
                        p1[1],
                        p0[0] - nx,
                        p0[1] - ny,
                        p0[0] + nx,
                        p0[1] + ny,
                        p1[0] - nx,
                        p1[1] - ny,
                        p1[0] + nx,
                        p1[1] + ny
                    ),
                    label: format!("{} px", dist.round() as i64),
                    color,
                }
            }
            Tool::Arrow => {
                let p0 = [f64::from(first[0]) * w, f64::from(first[1]) * h];
                let p1 = [f64::from(last[0]) * w, f64::from(last[1]) * h];
                let wings = arrow_wings(p0, p1, f64::from(stroke_width));
                DraftPreview {
                    active: true,
                    kind: 3,
                    bounds: CanvasBox::default(),
                    path: format!(
                        "M{:.1} {:.1} L{:.1} {:.1} M{:.1} {:.1} L{:.1} {:.1} M{:.1} {:.1} L{:.1} {:.1}",
                        p0[0], p0[1], p1[0], p1[1], p1[0], p1[1], wings[0][0], wings[0][1],
                        p1[0], p1[1], wings[1][0], wings[1][1]
                    ),
                    label: String::new(),
                    color,
                }
            }
            Tool::Ellipse => DraftPreview {
                active: true,
                kind: 2,
                bounds: box_bounds,
                path: String::new(),
                label: String::new(),
                color,
            },
            Tool::Rectangle => DraftPreview {
                active: true,
                kind: 1,
                bounds: box_bounds,
                path: String::new(),
                label: String::new(),
                color,
            },
            Tool::Highlight => DraftPreview {
                active: true,
                kind: 7,
                bounds: box_bounds,
                path: String::new(),
                label: String::new(),
                color,
            },
            Tool::Blur | Tool::Mosaic => DraftPreview {
                active: true,
                kind: 11,
                bounds: box_bounds,
                path: String::new(),
                label: String::new(),
                color,
            },
            Tool::Spotlight => DraftPreview {
                active: true,
                kind: 9,
                bounds: box_bounds,
                path: String::new(),
                label: String::new(),
                color,
            },
            Tool::Magnifier => DraftPreview {
                active: true,
                kind: 8,
                bounds: box_bounds,
                path: String::new(),
                label: String::new(),
                color,
            },
            Tool::Step => {
                let dx = f64::from(last[0] - first[0]) * w;
                let dy = f64::from(last[1] - first[1]) * h;
                let path = if dx.hypot(dy) >= 12.0 {
                    format!(
                        "M {} {} L {} {}",
                        f64::from(first[0]) * w,
                        f64::from(first[1]) * h,
                        f64::from(last[0]) * w,
                        f64::from(last[1]) * h
                    )
                } else {
                    String::new()
                };
                DraftPreview {
                    active: true,
                    kind: 12,
                    bounds: box_bounds,
                    path,
                    label: self.next_step_number().to_string(),
                    color,
                }
            }
            Tool::Text => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    DraftPreview {
                        color,
                        ..DraftPreview::default()
                    }
                } else {
                    DraftPreview {
                        active: true,
                        kind: 6,
                        bounds: CanvasBox {
                            active: true,
                            left: last[0],
                            top: last[1],
                            right: last[0],
                            bottom: last[1],
                        },
                        path: String::new(),
                        label: trimmed.to_owned(),
                        color,
                    }
                }
            }
        }
    }

    pub(super) fn start_stroke(
        &mut self,
        x: f32,
        y: f32,
        px: f32,
        py: f32,
        tool: usize,
    ) -> StartOutcome {
        let [x, y] = clamp_norm(x, y);
        self.stroke.clear();
        self.drag = None;
        if tool == OBJECT_TOOL {
            if let Some(hit) = self
                .document
                .hit_object([f64::from(x), f64::from(y)], [f64::from(px), f64::from(py)])
            {
                self.selected_index = Some(hit.index);
                self.drag = Some(hit);
                self.stroke.push([x, y]);
            } else {
                self.clear_selection();
            }
            return StartOutcome::SelectionChanged;
        }
        let had_selection = self.selected_index.take().is_some();
        if tool == ERASER_TOOL {
            if self
                .document
                .erase_at([f64::from(x), f64::from(y)], [f64::from(px), f64::from(py)])
            {
                return StartOutcome::Rendered;
            }
            return if had_selection {
                StartOutcome::SelectionChanged
            } else {
                StartOutcome::Unchanged
            };
        }
        self.stroke.push([x, y]);
        StartOutcome::Draft
    }

    pub(super) fn move_stroke(&mut self, x: f32, y: f32, tool: usize) -> bool {
        let pt = clamp_norm(x, y);
        if self.drag.is_some() {
            if self.stroke.len() <= 1 {
                self.stroke.push(pt);
            } else {
                self.stroke[1] = pt;
            }
            return true;
        }
        if self.stroke.is_empty() {
            return false;
        }
        if matches!(Tool::ALL.get(tool), Some(Tool::Pen | Tool::Marker)) {
            if self.stroke.len() < MAX_STROKE_POINTS && self.stroke.last() != Some(&pt) {
                self.stroke.push(pt);
            }
        } else if self.stroke.len() == 1 {
            self.stroke.push(pt);
        } else {
            self.stroke[1] = pt;
        }
        true
    }

    pub(super) fn finish_stroke(
        &mut self,
        x: f32,
        y: f32,
        tool: usize,
        color_idx: usize,
        size: f32,
        text: &str,
    ) -> FinishOutcome {
        let [x, y] = clamp_norm(x, y);
        if let Some(drag) = self.drag.take() {
            self.stroke.clear();
            return if self
                .document
                .move_object(drag, [f64::from(x), f64::from(y)])
            {
                self.selected_index = Some(drag.index);
                FinishOutcome::Rendered
            } else {
                FinishOutcome::SelectionChanged
            };
        }
        if self.stroke.is_empty() {
            return FinishOutcome::Unchanged;
        }
        let mut points = std::mem::take(&mut self.stroke);
        points.push([x, y]);
        if tool == PICK_TOOL {
            return FinishOutcome::Sample([x, y]);
        }
        if tool == CROP_TOOL {
            let [x0, y0] = points[0];
            return match self.document.crop([x0, y0, x, y]) {
                Ok(true) => FinishOutcome::Rendered,
                Ok(false) => FinishOutcome::Unchanged,
                Err(error) => FinishOutcome::Error(error),
            };
        }
        if tool == OBJECT_TOOL || tool == ERASER_TOOL {
            return FinishOutcome::Unchanged;
        }
        let Some(&editor_tool) = Tool::ALL.get(tool) else {
            return FinishOutcome::Unchanged;
        };
        let Some(&color) = COLORS.get(color_idx) else {
            return FinishOutcome::Unchanged;
        };
        let step_num = if editor_tool == Tool::Step {
            self.step_override.take()
        } else {
            None
        };
        let result = if editor_tool == Tool::Step {
            self.document.annotate_step(&points, color, size, step_num)
        } else {
            self.document
                .annotate(editor_tool, &points, color, size, text)
        };
        match result {
            Ok(true) => {
                if let Some(n) = step_num {
                    self.step_override = Some((n + 1).clamp(1, 999));
                }
                // 对齐 legacy：刚放下的标注立即处于选中态，可直接 Delete 或切对象拖动。
                self.selected_index = self.document.annotation_count().checked_sub(1);
                FinishOutcome::Rendered
            }
            Ok(false) => FinishOutcome::Unchanged,
            Err(error) => FinishOutcome::Error(error),
        }
    }

    pub(super) fn submit_text(
        &mut self,
        x: f32,
        y: f32,
        color_idx: usize,
        size: f32,
        text: &str,
        capsule: bool,
    ) -> FinishOutcome {
        let [x, y] = clamp_norm(x, y);
        let Some(&color) = COLORS.get(color_idx) else {
            return FinishOutcome::Unchanged;
        };
        match self
            .document
            .annotate_text([x, y], color, size, text, capsule)
        {
            Ok(true) => {
                self.selected_index = self.document.annotation_count().checked_sub(1);
                FinishOutcome::Rendered
            }
            Ok(false) => FinishOutcome::Unchanged,
            Err(error) => FinishOutcome::Error(error),
        }
    }

    pub(super) fn undo(&mut self) -> bool {
        self.clear_selection();
        self.step_override = None;
        self.document.undo()
    }

    pub(super) fn redo(&mut self) -> bool {
        self.clear_selection();
        self.step_override = None;
        self.document.redo()
    }

    pub(super) fn delete_selected(&mut self) -> bool {
        let Some(index) = self.selected_index.take() else {
            return false;
        };
        self.clear_selection();
        self.step_override = None;
        self.document.remove_object(index)
    }

    pub(super) fn set_adjustments(&mut self, adjustments: Adjustments) -> bool {
        self.document.set_adjustments(adjustments)
    }
}

pub(super) fn sample_hex_color(image: &RgbaImage, [x, y]: [f32; 2]) -> String {
    let (width, height) = image.dimensions();
    let px = ((x.clamp(0.0, 1.0) * width as f32) as u32).min(width.saturating_sub(1));
    let py = ((y.clamp(0.0, 1.0) * height as f32) as u32).min(height.saturating_sub(1));
    let pixel = image.get_pixel(px, py);
    format!("#{:02X}{:02X}{:02X}", pixel[0], pixel[1], pixel[2])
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
    canvas: CanvasSession,
    current: Arc<RgbaImage>,
    busy: bool,
    rendering: bool,
    render_generation: u64,
    pending_adjustments: Option<Adjustments>,
}

impl View {
    pub(super) fn set_theme(&self, theme: i32) {
        self.window.global::<ClippyTheme>().set_index(theme);
    }

    pub(super) fn set_ocr_enabled(&self, enabled: bool) {
        self.window.set_ocr_enabled(enabled);
    }

    pub(super) fn refresh_language(&self) {
        self.window.set_tools(tool_labels());
    }

    fn sync_document_state(&self) {
        let (width, height) = self.canvas.document.source_dimensions();
        let adj = self.canvas.document.adjustments();
        self.window.set_source_width(width.max(1) as f32);
        self.window.set_source_height(height.max(1) as f32);
        self.window.set_grayscale_value(adj.grayscale);
        self.window.set_brightness_value(adj.brightness);
        self.window.set_contrast_value(adj.contrast);
        self.window.set_saturation_value(adj.saturation);
        self.window.set_corner_value(adj.corner_radius);
        self.window
            .set_watermark_mode(watermark_mode_index(&adj.watermark));
        self.window
            .set_watermark_text(adj.watermark.text.clone().into());
        self.window
            .set_watermark_include_date(adj.watermark.include_date);
        self.window.set_watermark_opacity(adj.watermark.opacity);
        self.window
            .set_next_step_number(self.canvas.next_step_number());
        self.window.set_can_undo(self.canvas.document.can_undo());
        self.window.set_can_redo(self.canvas.document.has_redo());
        self.window.set_selected_object(self.canvas.selected_box());
    }

    fn apply_draft(&self, preview: DraftPreview) {
        self.window.set_draft_color(preview.color);
        self.window.set_draft_box(preview.bounds);
        self.window.set_draft_path(preview.path.into());
        self.window.set_draft_label(preview.label.into());
        self.window.set_draft_kind(preview.kind);
        self.window.set_draft_active(preview.active);
    }

    fn clear_draft(&self) {
        self.window.set_draft_active(false);
        self.window.set_draft_path(Default::default());
        self.window.set_draft_label(Default::default());
    }

    fn update_draft(&self, tool: usize) {
        let preview = self.canvas.draft_preview(
            tool,
            self.window.get_selected_color().max(0) as usize,
            self.window.get_stroke_value(),
            self.window.get_annotation_text().as_str(),
        );
        self.apply_draft(preview);
    }

    fn open(
        id: u64,
        image: Arc<RgbaImage>,
        document: Editor,
        theme: i32,
        editable_save_available: bool,
        ocr_enabled: bool,
    ) -> Result<Self> {
        let window = EditorWindow::new()?;
        window.set_editable_save_available(editable_save_available);
        window.set_ocr_enabled(ocr_enabled);
        let appearance = window.global::<ClippyTheme>();
        appearance.set_index(theme);
        settings::connect_window_frame(&window, appearance);
        window.set_tools(tool_labels());
        window.set_text_tool_index(text_tool_index() as i32);
        window.set_step_tool_index(step_tool_index() as i32);
        window.set_object_tool_index(OBJECT_TOOL as i32);
        window.set_eraser_tool_index(ERASER_TOOL as i32);
        window.set_crop_tool_index(CROP_TOOL as i32);
        window.set_pick_tool_index(PICK_TOOL as i32);
        window.set_picture(to_slint(&image));
        let view = Self {
            id,
            window,
            canvas: CanvasSession::new(document),
            current: image,
            busy: false,
            rendering: false,
            render_generation: 0,
            pending_adjustments: None,
        };
        view.sync_document_state();

        let window = &view.window;
        window.on_tool_changed(|tool| {
            use_app(|app| {
                if let Some(editor) = app.editor.as_mut() {
                    if editor.canvas.tool_changed(tool as usize) {
                        editor.window.set_selected_object(CanvasBox::default());
                    }
                }
            });
        });
        window.on_start_stroke(|x, y, px, py, tool| {
            edit_sync(|editor| {
                let tool = tool as usize;
                editor.pending_adjustments = None;
                editor.clear_draft();
                match editor.canvas.start_stroke(x, y, px, py, tool) {
                    StartOutcome::Unchanged => {}
                    StartOutcome::SelectionChanged => {
                        editor
                            .window
                            .set_selected_object(editor.canvas.selected_box());
                    }
                    StartOutcome::Draft => {
                        editor.window.set_selected_object(CanvasBox::default());
                        editor.update_draft(tool);
                    }
                    StartOutcome::Rendered => {
                        editor.window.set_selected_object(CanvasBox::default());
                        editor.render();
                    }
                }
            })
        });
        window.on_move_stroke(|x, y, tool| {
            edit_sync(|editor| {
                let tool = tool as usize;
                if editor.canvas.move_stroke(x, y, tool) {
                    editor.update_draft(tool);
                }
            })
        });
        window.on_finish_stroke(|x, y, tool, color, size, text| {
            edit_sync(|editor| {
                editor.pending_adjustments = None;
                match editor.canvas.finish_stroke(
                    x,
                    y,
                    tool as usize,
                    color.max(0) as usize,
                    size,
                    text.as_str(),
                ) {
                    FinishOutcome::Unchanged => editor.clear_draft(),
                    FinishOutcome::SelectionChanged => {
                        editor.clear_draft();
                        editor
                            .window
                            .set_selected_object(editor.canvas.selected_box());
                    }
                    FinishOutcome::Rendered => editor.render(),
                    FinishOutcome::Sample(point) => {
                        editor.clear_draft();
                        action(Action::Sample(point));
                    }
                    FinishOutcome::Error(error) => {
                        editor.clear_draft();
                        editor.set_status(error);
                    }
                }
            })
        });
        window.on_submit_text(|x, y, color, size, text, capsule| {
            edit_sync(|editor| {
                editor.pending_adjustments = None;
                match editor.canvas.submit_text(
                    x,
                    y,
                    color.max(0) as usize,
                    size,
                    text.as_str(),
                    capsule,
                ) {
                    FinishOutcome::Unchanged => editor.clear_draft(),
                    FinishOutcome::SelectionChanged => {
                        editor.clear_draft();
                        editor
                            .window
                            .set_selected_object(editor.canvas.selected_box());
                    }
                    FinishOutcome::Rendered => editor.render(),
                    FinishOutcome::Sample(point) => {
                        editor.clear_draft();
                        action(Action::Sample(point));
                    }
                    FinishOutcome::Error(error) => {
                        editor.clear_draft();
                        editor.set_status(error);
                    }
                }
            })
        });
        window.on_reset_step(|| {
            use_app(|app| {
                if let Some(editor) = app.editor.as_mut() {
                    editor.canvas.reset_step_counter();
                    editor
                        .window
                        .set_next_step_number(editor.canvas.next_step_number());
                }
            });
        });
        window.on_cancel_gesture(|| {
            edit_sync(|editor| {
                editor.canvas.cancel_gesture();
                editor.clear_draft();
            })
        });
        window.on_delete_selected(|| action(Action::DeleteSelected));
        window.on_undo(|| action(Action::Undo));
        window.on_redo(|| action(Action::Redo));
        window.on_adjustments(
            |grayscale,
             brightness,
             contrast,
             saturation,
             corner_radius,
             watermark_mode,
             watermark_text,
             watermark_include_date,
             watermark_opacity| {
                action(Action::Adjust(Adjustments {
                    grayscale,
                    brightness,
                    contrast,
                    saturation,
                    corner_radius,
                    watermark: watermark_from_ui(
                        watermark_mode,
                        watermark_text.as_str(),
                        watermark_include_date,
                        watermark_opacity,
                    ),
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

    fn set_status(&self, status: String) {
        self.window.set_status(status.into());
    }

    fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
        self.window.set_busy(busy);
        self.sync_document_state();
    }

    fn render(&mut self) {
        self.render_generation += 1;
        let generation = self.render_generation;
        self.busy = true;
        self.rendering = true;
        let project = self.canvas.document.snapshot();
        let id = self.id;
        // 常规渲染在 10~35ms 内完成；仅在超过 120ms 时切换忙态与状态提示，避免工具栏闪烁。
        Timer::single_shot(Duration::from_millis(120), move || {
            post(Event::EditorRenderSlow(id, generation));
        });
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

    fn render_slow(&self, generation: u64) {
        if self.rendering && self.render_generation == generation {
            self.window.set_busy(true);
            self.window.set_output_ready(false);
            self.set_status(tr("Rendering…").to_owned());
        }
    }

    fn rendered(&mut self, result: Result<RgbaImage>) {
        self.rendering = false;
        self.render_generation += 1;
        self.clear_draft();
        let clearing_render_status = self.window.get_status().as_str() == tr("Rendering…");
        match result {
            Ok(image) => {
                self.window.set_picture(to_slint(&image));
                self.current = Arc::new(image);
                if clearing_render_status {
                    self.set_status(String::new());
                }
                self.window.set_output_ready(true);
            }
            Err(error) => {
                self.set_status(message("Could not render image: {0}", &[&error]));
                self.window.set_output_ready(true);
            }
        }
        self.set_busy(false);
        if let Some(pending) = self.pending_adjustments.take() {
            if self.canvas.set_adjustments(pending) {
                self.sync_document_state();
                self.render();
            }
        }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        self.window.set_picture(slint::Image::default());
        let _ = self.window.hide();
    }
}

pub(super) fn to_canvas_box(bounds: Bounds) -> CanvasBox {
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

pub(super) fn editable_save_status(path: &Path, clipboard: Result<()>) -> String {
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

    pub(super) fn open_viewer(&mut self, image: RgbaImage) -> Result<()> {
        let image = Arc::new(image);
        self.show_viewer(image.clone(), Editor::new(image))
    }

    pub(super) fn open_viewer_project(
        &mut self,
        image: Arc<RgbaImage>,
        project: ImageProject,
    ) -> Result<()> {
        self.show_viewer(
            image,
            Editor::from_project(project).map_err(anyhow::Error::msg)?,
        )
    }

    fn show_viewer(&mut self, image: Arc<RgbaImage>, document: Editor) -> Result<()> {
        anyhow::ensure!(
            self.editor.is_none(),
            tr("Close the current image before opening another one").to_owned()
        );
        self.editor_id += 1;
        self.editor = Some(View::open(
            self.editor_id,
            image,
            document,
            settings::theme_index(&self.config.theme),
            self.config.storage_mode != "memory",
            self.config.ocr_enabled,
        )?);
        Ok(())
    }

    pub(super) fn editor_render_slow(&self, id: u64, generation: u64) {
        if let Some(editor) = self.editor.as_ref().filter(|editor| editor.id == id) {
            editor.render_slow(generation);
        }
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
        // 渲染进行中时仍允许随时关闭窗口，并合并保留最新参数调节，避免快速拖滑条/输入水印字被静默丢弃并回弹。
        if editor.busy {
            match action {
                Action::Close => {
                    self.editor.take();
                    self.schedule_idle_reclaim();
                }
                Action::Adjust(adjustments) => {
                    editor.pending_adjustments = Some(adjustments);
                }
                _ => {}
            }
            return;
        }
        match action {
            Action::Close => {
                self.editor.take();
                self.schedule_idle_reclaim();
            }
            Action::Undo => {
                editor.pending_adjustments = None;
                if editor.canvas.undo() {
                    editor.render();
                } else {
                    editor.sync_document_state();
                }
            }
            Action::Redo => {
                editor.pending_adjustments = None;
                if editor.canvas.redo() {
                    editor.render();
                } else {
                    editor.sync_document_state();
                }
            }
            Action::DeleteSelected => {
                editor.pending_adjustments = None;
                if editor.canvas.delete_selected() {
                    editor.render();
                } else {
                    editor.sync_document_state();
                }
            }
            Action::Adjust(adjustments) => {
                if editor.canvas.set_adjustments(adjustments) {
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
                        editor.canvas.document.snapshot(),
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
                    let snapshot = editor.canvas.document.snapshot();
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
            Action::Sample(point) => {
                if !editor.window.get_output_ready() {
                    return;
                }
                let color = sample_hex_color(&editor.current, point);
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

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn canvas_session_clamps_selects_new_annotations_and_builds_tool_drafts() {
        let image = Arc::new(RgbaImage::from_pixel(100, 80, Rgba([24, 48, 72, 255])));
        let mut session = CanvasSession::new(Editor::new(image));

        assert!(matches!(
            session.start_stroke(-0.2, 0.25, 0.02, 0.02, 1),
            StartOutcome::Draft
        ));
        assert!(session.move_stroke(1.4, 0.25, 1));
        let marker = session.draft_preview(1, 1, 4.0, "");
        assert!(marker.active);
        assert_eq!(marker.kind, 4);
        assert_eq!(marker.color, Color::from_rgb_u8(0xff, 0xcc, 0x00));
        assert!(matches!(
            session.finish_stroke(1.2, 0.25, 1, 1, 4.0, ""),
            FinishOutcome::Rendered
        ));
        assert_eq!(session.selected_index, Some(0));

        assert!(matches!(
            session.start_stroke(0.1, 0.5, 0.02, 0.02, 7),
            StartOutcome::Draft
        ));
        assert!(session.move_stroke(0.7, 0.5, 7));
        let measure = session.draft_preview(7, 0, 4.0, "");
        assert_eq!(measure.kind, 3);
        assert_eq!(measure.label, "60 px");
        assert!(measure.path.matches('M').count() >= 3);

        assert!(matches!(
            session.start_stroke(0.2, 0.2, 0.02, 0.02, 12),
            StartOutcome::Draft
        ));
        assert!(session.move_stroke(0.5, 0.6, 12));
        assert_eq!(session.draft_preview(12, 0, 4.0, "").kind, 9);
        assert_eq!(session.draft_preview(13, 0, 4.0, "").kind, 8);
        assert_eq!(
            session.draft_preview(step_tool_index(), 0, 4.0, "").kind,
            12
        );
        assert_eq!(
            session
                .draft_preview(text_tool_index(), 0, 4.0, " Hi ")
                .kind,
            6
        );
        assert_eq!(
            session
                .draft_preview(text_tool_index(), 0, 4.0, " Hi ")
                .label,
            "Hi"
        );
    }

    #[test]
    fn reset_step_counter_continues_sequentially_and_clears_on_undo() {
        let image = Arc::new(RgbaImage::from_pixel(160, 120, Rgba([24, 48, 72, 255])));
        let mut session = CanvasSession::new(Editor::new(image));
        let step_tool = step_tool_index();

        assert_eq!(session.next_step_number(), 1);
        assert!(matches!(
            session.start_stroke(0.2, 0.2, 0.02, 0.02, step_tool),
            StartOutcome::Draft
        ));
        assert!(matches!(
            session.finish_stroke(0.2, 0.2, step_tool, 0, 4.0, ""),
            FinishOutcome::Rendered
        ));
        assert_eq!(session.next_step_number(), 2);

        session.reset_step_counter();
        assert_eq!(session.next_step_number(), 1);

        assert!(matches!(
            session.start_stroke(0.4, 0.4, 0.02, 0.02, step_tool),
            StartOutcome::Draft
        ));
        assert!(matches!(
            session.finish_stroke(0.4, 0.4, step_tool, 0, 4.0, ""),
            FinishOutcome::Rendered
        ));
        assert_eq!(session.next_step_number(), 2);

        assert!(matches!(
            session.start_stroke(0.6, 0.6, 0.02, 0.02, step_tool),
            StartOutcome::Draft
        ));
        assert!(matches!(
            session.finish_stroke(0.6, 0.6, step_tool, 0, 4.0, ""),
            FinishOutcome::Rendered
        ));
        assert_eq!(session.next_step_number(), 3);

        assert!(session.undo());
        assert_eq!(session.step_override, None);
        assert_eq!(session.next_step_number(), 2);
    }
}
