pub use crate::project::{DocumentWatermark, WatermarkMode};
use crate::{
    annotation::{Bounds, ObjectDrag, Point, Shape},
    project::ProjectDocument,
    render_v2,
};
use image::RgbaImage;
use serde_json::{json, Value};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Pen,
    Marker,
    Rectangle,
    Ellipse,
    Highlight,
    Line,
    Arrow,
    Measure,
    Text,
    Step,
    Blur,
    Mosaic,
    Spotlight,
    Magnifier,
}

impl Tool {
    pub const ALL: [Self; 14] = [
        Self::Pen,
        Self::Marker,
        Self::Rectangle,
        Self::Ellipse,
        Self::Highlight,
        Self::Line,
        Self::Arrow,
        Self::Measure,
        Self::Text,
        Self::Step,
        Self::Blur,
        Self::Mosaic,
        Self::Spotlight,
        Self::Magnifier,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Pen => "Pen",
            Self::Marker => "Marker",
            Self::Rectangle => "Rectangle",
            Self::Ellipse => "Ellipse",
            Self::Highlight => "Highlight",
            Self::Line => "Line",
            Self::Arrow => "Arrow",
            Self::Measure => "Measure",
            Self::Text => "Text",
            Self::Step => "Step",
            Self::Blur => "Blur",
            Self::Mosaic => "Mosaic",
            Self::Spotlight => "Spotlight",
            Self::Magnifier => "Magnifier",
        }
    }

    fn document_name(self) -> &'static str {
        match self {
            Self::Rectangle => "rect",
            Self::Ellipse => "ellipse",
            Self::Pen => "pen",
            Self::Marker => "marker",
            Self::Highlight => "highlight",
            Self::Line => "line",
            Self::Arrow => "arrow",
            Self::Measure => "measure",
            Self::Text => "text",
            Self::Step => "step",
            Self::Blur => "blur",
            Self::Mosaic => "mosaic",
            Self::Spotlight => "spotlight",
            Self::Magnifier => "magnifier",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Adjustments {
    pub grayscale: bool,
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub corner_radius: f32,
    pub watermark: DocumentWatermark,
}

impl Adjustments {
    pub fn normalized(&self) -> Self {
        Self {
            grayscale: self.grayscale,
            brightness: clamp_finite(self.brightness, -100.0, 100.0),
            contrast: clamp_finite(self.contrast, -100.0, 100.0),
            saturation: clamp_finite(self.saturation, -100.0, 100.0),
            corner_radius: clamp_finite(self.corner_radius, 0.0, 120.0),
            watermark: self.watermark.normalized(),
        }
    }

    pub fn from_value(value: &Value) -> Self {
        let watermark = value
            .get("watermark")
            .and_then(|raw| serde_json::from_value::<DocumentWatermark>(raw.clone()).ok())
            .unwrap_or_default();
        Self {
            grayscale: value["grayscale"].as_bool().unwrap_or(false),
            brightness: value["brightness"].as_f64().unwrap_or(0.0) as f32,
            contrast: value["contrast"].as_f64().unwrap_or(0.0) as f32,
            saturation: value["saturation"].as_f64().unwrap_or(0.0) as f32,
            corner_radius: value["cornerRadius"].as_f64().unwrap_or(0.0) as f32,
            watermark,
        }
        .normalized()
    }

    fn document(&self) -> Value {
        let clamped = self.normalized();
        let mut obj = json!({
            "grayscale": clamped.grayscale,
            "brightness": clamped.brightness,
            "contrast": clamped.contrast,
            "saturation": clamped.saturation,
            "cornerRadius": clamped.corner_radius,
        });
        if !clamped.watermark.is_default() {
            if let Ok(wm) = serde_json::to_value(&clamped.watermark) {
                obj["watermark"] = wm;
            }
        }
        obj
    }
}

fn clamp_finite(value: f32, min: f32, max: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        0.0f32.clamp(min, max)
    }
}

#[derive(Clone)]
pub struct ImageProject {
    pub source: Arc<RgbaImage>,
    pub document: ProjectDocument,
}

impl ImageProject {
    pub fn render(&self) -> Result<RgbaImage, String> {
        render_v2::render_pixels(
            &self.source,
            (0, 0, self.source.width(), self.source.height()),
            &self.document.annotations,
            &self.document.adjustments,
        )
    }
}

enum EditorAction {
    Insert(usize, Value),
    Remove(usize),
    Replace(usize, Value),
    Adjust(Value),
    Crop {
        source: Arc<RgbaImage>,
        annotations: Vec<Value>,
    },
}

impl EditorAction {
    fn apply(
        self,
        source: &mut Arc<RgbaImage>,
        annotations: &mut Vec<Value>,
        adjustments: &mut Value,
    ) -> Self {
        match self {
            Self::Insert(index, value) => {
                annotations.insert(index, value);
                Self::Remove(index)
            }
            Self::Remove(index) => Self::Insert(index, annotations.remove(index)),
            Self::Replace(index, value) => {
                Self::Replace(index, std::mem::replace(&mut annotations[index], value))
            }
            Self::Adjust(value) => Self::Adjust(std::mem::replace(adjustments, value)),
            Self::Crop {
                source: next_source,
                annotations: next_annotations,
            } => Self::Crop {
                source: std::mem::replace(source, next_source),
                annotations: std::mem::replace(annotations, next_annotations),
            },
        }
    }
}

pub struct Editor {
    source: Arc<RgbaImage>,
    annotations: Vec<Value>,
    adjustments: Value,
    undo_stack: Vec<EditorAction>,
    redo_stack: Vec<EditorAction>,
    next_id: u64,
}

impl Editor {
    pub fn new(source: Arc<RgbaImage>) -> Self {
        Self {
            source,
            annotations: Vec::new(),
            adjustments: Adjustments::default().document(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            next_id: 0,
        }
    }

    pub fn from_project(project: ImageProject) -> Result<Self, String> {
        crate::project::validate_canvas_document(
            &project.document.annotations,
            &project.document.adjustments,
            project.source.width(),
            project.source.height(),
        )?;
        let annotations: Vec<Value> =
            serde_json::from_value(project.document.annotations).expect("已经校验过工程标注数组");
        let undo_stack = (0..annotations.len()).map(EditorAction::Remove).collect();
        Ok(Self {
            source: project.source,
            annotations,
            adjustments: project.document.adjustments,
            undo_stack,
            redo_stack: Vec::new(),
            next_id: 0,
        })
    }

    pub fn snapshot(&self) -> ImageProject {
        ImageProject {
            source: self.source.clone(),
            document: ProjectDocument {
                annotations: Value::Array(self.annotations.clone()),
                adjustments: self.adjustments.clone(),
            },
        }
    }

    pub fn source_dimensions(&self) -> (u32, u32) {
        self.source.dimensions()
    }

    pub fn annotation_count(&self) -> usize {
        self.annotations.len()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn has_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    fn commit(&mut self, action: EditorAction) {
        let inverse = action.apply(
            &mut self.source,
            &mut self.annotations,
            &mut self.adjustments,
        );
        self.undo_stack.push(inverse);
        self.redo_stack.clear();
    }

    pub fn undo(&mut self) -> bool {
        let Some(action) = self.undo_stack.pop() else {
            return false;
        };
        let inverse = action.apply(
            &mut self.source,
            &mut self.annotations,
            &mut self.adjustments,
        );
        self.redo_stack.push(inverse);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(action) = self.redo_stack.pop() else {
            return false;
        };
        let inverse = action.apply(
            &mut self.source,
            &mut self.annotations,
            &mut self.adjustments,
        );
        self.undo_stack.push(inverse);
        true
    }

    fn extent(&self) -> Point {
        [
            f64::from(self.source.width()),
            f64::from(self.source.height()),
        ]
    }

    pub fn object_bounds(&self, index: usize) -> Option<Bounds> {
        let value = self.annotations.get(index)?;
        let (shape, _) = object_shape(value);
        Some(shape.bounds().normalized(self.extent()))
    }

    pub fn hit_object(&self, normalized: Point, padding: Point) -> Option<ObjectDrag> {
        let [width, height] = self.extent();
        let point = [
            normalized[0].clamp(0.0, 1.0) * width,
            normalized[1].clamp(0.0, 1.0) * height,
        ];
        let reach = (padding[0] * width).max(padding[1] * height).max(4.0);
        let annotations = self.annotations.iter().enumerate().rev();
        let is_vector = |value: &Value| {
            !matches!(
                value["type"].as_str(),
                Some("blur" | "mosaic" | "spotlight")
            )
        };
        // 位图效果先合成，矢量与放大镜描边后绘制，按逆渲染序命中上层对象。
        annotations
            .clone()
            .filter(|(_, value)| is_vector(value))
            .chain(annotations.filter(|(_, value)| !is_vector(value)))
            .find_map(|(index, value)| {
                let (shape, radius) = object_shape(value);
                shape.hit(point, reach.max(radius)).then(|| {
                    ObjectDrag::new(
                        index,
                        shape.bounds().normalized([width, height]),
                        normalized,
                    )
                })
            })
    }

    pub fn move_object(&mut self, drag: ObjectDrag, position: Point) -> bool {
        let Some(current) = self.annotations.get(drag.index) else {
            return false;
        };
        let shift = drag.offset([position[0].clamp(0.0, 1.0), position[1].clamp(0.0, 1.0)]);
        if shift == [0.0, 0.0] {
            return false;
        }
        let extent = self.extent();
        let offset = [shift[0] * extent[0], shift[1] * extent[1]];
        let mut value = current.clone();
        match value["type"].as_str().expect("标注类型已校验") {
            "pen" | "marker" => {
                for pt in value["points"].as_array_mut().expect("笔画点已校验") {
                    move_point(pt, offset, extent);
                }
            }
            "line" | "arrow" | "measure" => {
                move_point(&mut value["from"], offset, extent);
                move_point(&mut value["to"], offset, extent);
            }
            "text" => move_point(&mut value["at"], offset, extent),
            "step" => {
                move_point(&mut value["at"], offset, extent);
                if let Some(tail) = value.get_mut("tail") {
                    move_point(tail, offset, extent);
                }
            }
            _ => {
                let rect = &mut value["rect"];
                let limit = [
                    (extent[0] - number(rect, "width")).max(0.0),
                    (extent[1] - number(rect, "height")).max(0.0),
                ];
                move_point(rect, offset, limit);
            }
        }
        self.commit(EditorAction::Replace(drag.index, value));
        true
    }

    pub fn remove_object(&mut self, index: usize) -> bool {
        if index >= self.annotations.len() {
            return false;
        }
        self.commit(EditorAction::Remove(index));
        true
    }

    pub fn erase_at(&mut self, normalized: Point, padding: Point) -> bool {
        if let Some(hit) = self.hit_object(normalized, padding) {
            self.remove_object(hit.index)
        } else {
            false
        }
    }

    pub fn crop(&mut self, normalized_rect: [f32; 4]) -> Result<bool, String> {
        let (src_w, src_h) = self.source.dimensions();
        let [l, t, r, b] = normalized_rect.map(|v| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        });
        let px0 = ((l.min(r) * src_w as f32).round() as u32).min(src_w);
        let py0 = ((t.min(b) * src_h as f32).round() as u32).min(src_h);
        let px1 = ((l.max(r) * src_w as f32).round() as u32).min(src_w);
        let py1 = ((t.max(b) * src_h as f32).round() as u32).min(src_h);
        if px1 <= px0 || py1 <= py0 {
            return Ok(false);
        }
        let new_w = px1 - px0;
        let new_h = py1 - py0;
        if new_w < 4 || new_h < 4 {
            return Err("Select at least 4 × 4 px to crop".to_string());
        }
        if new_w == src_w && new_h == src_h {
            return Ok(false);
        }

        let cropped =
            Arc::new(image::imageops::crop_imm(&*self.source, px0, py0, new_w, new_h).to_image());
        let ox = f64::from(px0);
        let oy = f64::from(py0);
        let nw = f64::from(new_w);
        let nh = f64::from(new_h);
        let canvas = Bounds::between([0.0, 0.0], [nw, nh]);
        let next_annotations: Vec<Value> = self
            .annotations
            .iter()
            .filter_map(|ann| crop_annotation(ann, [ox, oy], canvas))
            .collect();

        crate::project::validate_canvas_document(
            &Value::Array(next_annotations.clone()),
            &self.adjustments,
            new_w,
            new_h,
        )?;
        self.commit(EditorAction::Crop {
            source: cropped,
            annotations: next_annotations,
        });
        Ok(true)
    }

    pub fn set_adjustments(&mut self, adjustments: Adjustments) -> bool {
        let next = adjustments.document();
        if next == self.adjustments {
            return false;
        }
        self.commit(EditorAction::Adjust(next));
        true
    }

    pub fn adjustments(&self) -> Adjustments {
        Adjustments::from_value(&self.adjustments)
    }

    pub fn next_step_number(&self) -> u32 {
        let max_step = self
            .annotations
            .iter()
            .filter(|value| value["type"] == "step")
            .filter_map(|value| value["step"].as_u64())
            .max()
            .unwrap_or(0);
        (max_step + 1).clamp(1, 999) as u32
    }

    pub fn annotate_text(
        &mut self,
        at: [f32; 2],
        color: &str,
        size: f32,
        text: &str,
        capsule: bool,
    ) -> Result<bool, String> {
        self.annotate_inner(
            Tool::Text,
            &[at],
            color,
            size,
            AnnotateExtra {
                text,
                capsule,
                explicit_step: None,
            },
        )
    }

    pub fn annotate_step(
        &mut self,
        points: &[[f32; 2]],
        color: &str,
        size: f32,
        step: Option<u32>,
    ) -> Result<bool, String> {
        self.annotate_inner(
            Tool::Step,
            points,
            color,
            size,
            AnnotateExtra {
                text: "",
                capsule: false,
                explicit_step: step,
            },
        )
    }

    pub fn annotate(
        &mut self,
        tool: Tool,
        points: &[[f32; 2]],
        color: &str,
        size: f32,
        text: &str,
    ) -> Result<bool, String> {
        self.annotate_inner(
            tool,
            points,
            color,
            size,
            AnnotateExtra {
                text,
                capsule: false,
                explicit_step: None,
            },
        )
    }

    fn annotate_inner(
        &mut self,
        tool: Tool,
        points: &[[f32; 2]],
        color: &str,
        size: f32,
        extra: AnnotateExtra<'_>,
    ) -> Result<bool, String> {
        let AnnotateExtra {
            text,
            capsule,
            explicit_step,
        } = extra;
        let mut points = points.iter().map(|[x, y]| {
            [
                f64::from(x.clamp(0.0, 1.0)) * f64::from(self.source.width()),
                f64::from(y.clamp(0.0, 1.0)) * f64::from(self.source.height()),
            ]
        });
        let Some(first) = points.next() else {
            return Ok(false);
        };
        let noninitial = points.collect::<Vec<_>>();
        let last = *noninitial.last().unwrap_or(&first);
        // 与 legacy `isValidDraft` 对齐：矩形/效果至少 2×2 px，线段至少 2 px，避免误触点击落入隐形标注或全图压暗。
        match tool {
            Tool::Pen | Tool::Marker => {
                if noninitial.iter().all(|pt| *pt == first) {
                    return Ok(false);
                }
            }
            Tool::Text | Tool::Step => {}
            Tool::Line | Tool::Arrow | Tool::Measure => {
                if (last[0] - first[0]).hypot(last[1] - first[1]) < 2.0 {
                    return Ok(false);
                }
            }
            Tool::Rectangle
            | Tool::Ellipse
            | Tool::Highlight
            | Tool::Blur
            | Tool::Mosaic
            | Tool::Spotlight
            | Tool::Magnifier => {
                if (last[0] - first[0]).abs() < 2.0 || (last[1] - first[1]).abs() < 2.0 {
                    return Ok(false);
                }
            }
        }
        let id = loop {
            self.next_id += 1;
            let id = format!("slint-{}", self.next_id);
            if !self.annotations.iter().any(|value| value["id"] == id) {
                break id;
            }
        };
        let pt = |[x, y]: [f64; 2]| json!({ "x": x, "y": y });
        let rect = json!({
            "x": first[0].min(last[0]), "y": first[1].min(last[1]),
            "width": (last[0] - first[0]).abs(), "height": (last[1] - first[1]).abs(),
        });
        let mut annotation = json!({ "id": id, "type": tool.document_name() });
        match tool {
            Tool::Blur | Tool::Mosaic | Tool::Spotlight | Tool::Magnifier => {
                annotation["rect"] = rect;
                annotation["effect"] = json!({
                    "blurRadius": 12, "mosaicCell": render_v2::DEFAULT_MOSAIC_CELL,
                    "spotlightDim": 0.65, "magnifierZoom": 2,
                });
            }
            _ => {
                annotation["color"] = json!(color);
                annotation["size"] = json!(size);
                match tool {
                    Tool::Pen | Tool::Marker => {
                        annotation["points"] = Value::Array(
                            std::iter::once(first).chain(noninitial).map(pt).collect(),
                        );
                    }
                    Tool::Line | Tool::Arrow | Tool::Measure => {
                        annotation["from"] = pt(first);
                        annotation["to"] = pt(last);
                    }
                    Tool::Text => {
                        let trimmed = text.trim();
                        if trimmed.is_empty() {
                            return Err("Enter text before placing it on the image".to_string());
                        }
                        if trimmed.len() > crate::project::MAX_TEXT_BYTES {
                            return Err("Text annotation is too long".to_string());
                        }
                        annotation["at"] = pt(last);
                        annotation["text"] = json!(trimmed);
                        annotation["fontFamily"] = json!("system-ui");
                        if capsule {
                            annotation["capsule"] = json!(true);
                        }
                    }
                    Tool::Step => {
                        let step_num = explicit_step
                            .or_else(|| text.trim().parse::<u32>().ok())
                            .unwrap_or_else(|| self.next_step_number())
                            .clamp(1, 999);
                        annotation["step"] = json!(step_num);
                        annotation["at"] = pt(first);
                        if (last[0] - first[0]).hypot(last[1] - first[1]) >= 8.0 {
                            annotation["tail"] = pt(last);
                        }
                    }
                    _ => annotation["rect"] = rect,
                }
            }
        }
        if self.annotations.len() >= 10_000 {
            return Err("Too many annotations".to_string());
        }
        self.commit(EditorAction::Insert(self.annotations.len(), annotation));
        Ok(true)
    }
}

struct AnnotateExtra<'a> {
    text: &'a str,
    capsule: bool,
    explicit_step: Option<u32>,
}

fn number(value: &Value, key: &str) -> f64 {
    value[key].as_f64().expect("标注坐标已校验")
}

fn point(value: &Value) -> Point {
    [number(value, "x"), number(value, "y")]
}

fn object_shape(value: &Value) -> (Shape, f64) {
    let size = value["size"].as_f64().unwrap_or(0.0);
    let shape = match value["type"].as_str().expect("标注类型已校验") {
        "pen" | "marker" => Shape::Stroke(
            value["points"]
                .as_array()
                .expect("笔画点已校验")
                .iter()
                .map(point)
                .collect(),
        ),
        "line" | "measure" => Shape::Line([point(&value["from"]), point(&value["to"])]),
        "arrow" => Shape::Arrow([point(&value["from"]), point(&value["to"])], size),
        "text" => Shape::text(
            point(&value["at"]),
            size,
            value["text"].as_str().expect("标注文字已校验"),
        ),
        "step" => {
            let at = point(&value["at"]);
            let radius = (11.0 + size * 2.2).clamp(12.0, 42.0);
            let mut bounds = Bounds::between(
                [at[0] - radius, at[1] - radius],
                [at[0] + radius, at[1] + radius],
            );
            if value.get("tail").is_some_and(Value::is_object) {
                let tail = point(&value["tail"]);
                bounds = Bounds::between(
                    [bounds.left.min(tail[0]), bounds.top.min(tail[1])],
                    [bounds.right.max(tail[0]), bounds.bottom.max(tail[1])],
                );
            }
            Shape::Area(bounds)
        }
        kind => {
            let rect = &value["rect"];
            let [x, y] = point(rect);
            let bounds = Bounds::between(
                [x, y],
                [x + number(rect, "width"), y + number(rect, "height")],
            );
            match kind {
                "rect" => Shape::Rectangle(bounds),
                "ellipse" => Shape::Ellipse(bounds),
                _ => Shape::Area(bounds),
            }
        }
    };
    let radius = if value["type"] == "marker" {
        (size * 1.3).max(1.0)
    } else {
        size / 2.0
    };
    (shape, radius)
}

fn move_point(value: &mut Value, [dx, dy]: Point, [width, height]: Point) {
    let [x, y] = point(value);
    value["x"] = json!((x + dx).clamp(0.0, width));
    value["y"] = json!((y + dy).clamp(0.0, height));
}

fn bounds_intersect(a: Bounds, b: Bounds) -> bool {
    a.right >= b.left && a.left <= b.right && a.bottom >= b.top && a.top <= b.bottom
}

fn crop_annotation(value: &Value, [ox, oy]: Point, canvas: Bounds) -> Option<Value> {
    let mut next = value.clone();
    match next["type"].as_str()? {
        "pen" | "marker" => {
            for pt in next["points"].as_array_mut()? {
                let [x, y] = point(pt);
                pt["x"] = json!(x - ox);
                pt["y"] = json!(y - oy);
            }
            let (shape, _) = object_shape(&next);
            if !bounds_intersect(shape.bounds(), canvas) {
                return None;
            }
            for pt in next["points"].as_array_mut()? {
                let [x, y] = point(pt);
                pt["x"] = json!(x.clamp(canvas.left, canvas.right));
                pt["y"] = json!(y.clamp(canvas.top, canvas.bottom));
            }
        }
        "line" | "arrow" | "measure" => {
            for key in ["from", "to"] {
                let [x, y] = point(&next[key]);
                next[key]["x"] = json!(x - ox);
                next[key]["y"] = json!(y - oy);
            }
            let b = Bounds::between(point(&next["from"]), point(&next["to"]));
            if !bounds_intersect(b, canvas) {
                return None;
            }
            for key in ["from", "to"] {
                let [x, y] = point(&next[key]);
                next[key]["x"] = json!(x.clamp(canvas.left, canvas.right));
                next[key]["y"] = json!(y.clamp(canvas.top, canvas.bottom));
            }
        }
        "text" => {
            let [x, y] = point(&next["at"]);
            next["at"]["x"] = json!(x - ox);
            next["at"]["y"] = json!(y - oy);
            let (shape, _) = object_shape(&next);
            if !bounds_intersect(shape.bounds(), canvas) {
                return None;
            }
            let [cx, cy] = point(&next["at"]);
            next["at"]["x"] = json!(cx.clamp(canvas.left, canvas.right));
            next["at"]["y"] = json!(cy.clamp(canvas.top, canvas.bottom));
        }
        "step" => {
            let [x, y] = point(&next["at"]);
            next["at"]["x"] = json!(x - ox);
            next["at"]["y"] = json!(y - oy);
            if next.get("tail").is_some_and(Value::is_object) {
                let [tx, ty] = point(&next["tail"]);
                next["tail"]["x"] = json!(tx - ox);
                next["tail"]["y"] = json!(ty - oy);
            }
            let (shape, _) = object_shape(&next);
            if !bounds_intersect(shape.bounds(), canvas) {
                return None;
            }
            let [cx, cy] = point(&next["at"]);
            next["at"]["x"] = json!(cx.clamp(canvas.left, canvas.right));
            next["at"]["y"] = json!(cy.clamp(canvas.top, canvas.bottom));
            if next.get("tail").is_some_and(Value::is_object) {
                let [tx, ty] = point(&next["tail"]);
                next["tail"]["x"] = json!(tx.clamp(canvas.left, canvas.right));
                next["tail"]["y"] = json!(ty.clamp(canvas.top, canvas.bottom));
            }
        }
        _ => {
            let rect = &mut next["rect"];
            let x0 = (number(rect, "x") - ox).clamp(canvas.left, canvas.right);
            let y0 = (number(rect, "y") - oy).clamp(canvas.top, canvas.bottom);
            let x1 =
                (number(rect, "x") + number(rect, "width") - ox).clamp(canvas.left, canvas.right);
            let y1 =
                (number(rect, "y") + number(rect, "height") - oy).clamp(canvas.top, canvas.bottom);
            if x1 - x0 < 1.0 || y1 - y0 < 1.0 {
                return None;
            }
            rect["x"] = json!(x0);
            rect["y"] = json!(y0);
            rect["width"] = json!(x1 - x0);
            rect["height"] = json!(y1 - y0);
        }
    }
    Some(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn editable_document_survives_render_undo_redo_and_reopen() {
        let image = Arc::new(RgbaImage::from_pixel(48, 32, Rgba([24, 77, 99, 255])));
        let mut editor = Editor::new(image.clone());
        assert!(editor
            .annotate(
                Tool::Rectangle,
                &[[0.2, 0.2], [0.8, 0.8]],
                "#ff3b30",
                3.0,
                ""
            )
            .unwrap());
        let rendered = editor.snapshot().render().unwrap();
        assert_ne!(rendered, *image);
        assert!(editor.undo());
        assert_eq!(editor.snapshot().render().unwrap(), *image);
        assert!(editor.redo());
        let reopened = Editor::from_project(editor.snapshot()).unwrap();
        assert_eq!(reopened.snapshot().render().unwrap(), rendered);
    }

    #[test]
    fn object_hit_move_erase_and_undo_redo_follow_stack_order() {
        let image = Arc::new(RgbaImage::from_pixel(100, 100, Rgba([10, 20, 30, 255])));
        let mut editor = Editor::new(image);
        // 底层矩形 [0.1..0.9, 0.1..0.9]，上层实心圆/空心圆覆盖其边缘，中心空洞可命中底层若为 Area
        assert!(editor
            .annotate(Tool::Mosaic, &[[0.1, 0.1], [0.9, 0.9]], "#ffffff", 4.0, "")
            .unwrap());
        assert!(editor
            .annotate(
                Tool::Rectangle,
                &[[0.2, 0.2], [0.8, 0.8]],
                "#ff3b30",
                4.0,
                ""
            )
            .unwrap());
        // 空心矩形中心只命中下层 Mosaic，而不是上层 Rectangle 边框
        let hit_center = editor.hit_object([0.5, 0.5], [0.02, 0.02]).unwrap();
        assert_eq!(hit_center.index, 0);
        // 矩形左边缘优先命中上层 Rectangle
        let hit_edge = editor.hit_object([0.2, 0.5], [0.03, 0.03]).unwrap();
        assert_eq!(hit_edge.index, 1);
        assert!(editor.move_object(hit_edge, [0.3, 0.5]));
        let moved_bounds = editor.object_bounds(1).unwrap();
        assert!((moved_bounds.left - 0.3).abs() < 1e-6);

        // 橡皮在重叠边缘只删最上层 Rectangle，保留底层 Mosaic
        assert!(editor.erase_at([0.3, 0.5], [0.03, 0.03]));
        assert_eq!(
            editor
                .snapshot()
                .document
                .annotations
                .as_array()
                .unwrap()
                .len(),
            1
        );
        // 撤销橡皮恢复被移动后的 Rectangle，再撤销移动恢复原始位置
        assert!(editor.undo());
        assert!((editor.object_bounds(1).unwrap().left - 0.3).abs() < 1e-6);
        assert!(editor.undo());
        assert!((editor.object_bounds(1).unwrap().left - 0.2).abs() < 1e-6);
        assert!(editor.redo());
        assert!((editor.object_bounds(1).unwrap().left - 0.3).abs() < 1e-6);
    }

    #[test]
    fn adjustments_and_crop_support_full_undo_redo_and_clip_annotations() {
        let image = Arc::new(RgbaImage::from_pixel(100, 80, Rgba([80, 120, 160, 255])));
        let mut editor = Editor::new(image);
        assert!(editor
            .annotate(Tool::Line, &[[0.1, 0.1], [0.5, 0.5]], "#0a84ff", 3.0, "")
            .unwrap());
        assert!(editor
            .annotate(
                Tool::Rectangle,
                &[[0.8, 0.8], [0.95, 0.95]],
                "#ff3b30",
                3.0,
                ""
            )
            .unwrap());

        assert!(editor.set_adjustments(Adjustments {
            grayscale: true,
            brightness: 25.0,
            contrast: -15.0,
            saturation: 40.0,
            corner_radius: 12.0,
            ..Adjustments::default()
        }));
        assert_eq!(editor.adjustments().brightness, 25.0);
        assert!(editor.undo());
        assert_eq!(editor.adjustments(), Adjustments::default());
        assert!(editor.redo());
        assert!(editor.adjustments().grayscale);

        // 裁剪左半部分 [0..0.6, 0..0.75] -> 60x60，右下角矩形完全落在区域外应被裁剪掉
        assert!(editor.crop([0.0, 0.0, 0.6, 0.75]).unwrap());
        assert_eq!(editor.source_dimensions(), (60, 60));
        assert_eq!(
            editor
                .snapshot()
                .document
                .annotations
                .as_array()
                .unwrap()
                .len(),
            1
        );
        // 撤销裁剪应无损还原 100x80 原图与两条标注
        assert!(editor.undo());
        assert_eq!(editor.source_dimensions(), (100, 80));
        assert_eq!(
            editor
                .snapshot()
                .document
                .annotations
                .as_array()
                .unwrap()
                .len(),
            2
        );
        // 重做裁剪应再次变成 60x60 并只保留 1 条标注
        assert!(editor.redo());
        assert_eq!(editor.source_dimensions(), (60, 60));
        assert_eq!(
            editor
                .snapshot()
                .document
                .annotations
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn annotate_ignores_tiny_clicks_and_trims_text_at_release_point() {
        let image = Arc::new(RgbaImage::from_pixel(100, 100, Rgba([20, 40, 60, 255])));
        let mut editor = Editor::new(image);
        assert!(!editor
            .annotate(
                Tool::Rectangle,
                &[[0.5, 0.5], [0.51, 0.51]],
                "#ff3b30",
                3.0,
                ""
            )
            .unwrap());
        assert!(!editor
            .annotate(
                Tool::Spotlight,
                &[[0.2, 0.2], [0.21, 0.9]],
                "#ff3b30",
                3.0,
                ""
            )
            .unwrap());
        assert!(!editor
            .annotate(Tool::Line, &[[0.2, 0.2], [0.21, 0.21]], "#ff3b30", 3.0, "")
            .unwrap());
        assert!(!editor
            .annotate(Tool::Marker, &[[0.3, 0.3], [0.3, 0.3]], "#ffcc00", 4.0, "")
            .unwrap());
        assert!(editor
            .annotate(Tool::Text, &[[0.1, 0.2]], "#ff3b30", 4.0, "   ")
            .is_err());

        assert!(editor
            .annotate(
                Tool::Text,
                &[[0.1, 0.2], [0.4, 0.5]],
                "#ffcc00",
                4.0,
                "  Pin Note  "
            )
            .unwrap());
        assert_eq!(editor.annotation_count(), 1);
        let ann = &editor.snapshot().document.annotations[0];
        assert_eq!(ann["text"], "Pin Note");
        assert!((ann["at"]["x"].as_f64().unwrap() - 40.0).abs() < 1e-4);
        assert!((ann["at"]["y"].as_f64().unwrap() - 50.0).abs() < 1e-4);
    }

    #[test]
    fn step_badge_and_text_capsule_render_and_roundtrip() {
        let image = Arc::new(RgbaImage::from_pixel(200, 120, Rgba([24, 32, 46, 255])));
        let mut editor = Editor::new(image.clone());
        assert_eq!(editor.next_step_number(), 1);
        assert!(editor
            .annotate_step(&[[0.25, 0.3], [0.55, 0.5]], "#2563eb", 3.5, None)
            .unwrap());
        assert_eq!(editor.next_step_number(), 2);
        assert!(editor
            .annotate_step(&[[0.7, 0.3]], "#2563eb", 3.5, None)
            .unwrap());
        assert!(editor
            .annotate_text([0.1, 0.65], "#ef4444", 3.5, "Step Info", true)
            .unwrap());

        let snapshot = editor.snapshot();
        let reopened = Editor::from_project(snapshot.clone()).unwrap();
        let rendered = reopened.snapshot().render().unwrap();
        assert_ne!(rendered, *image);

        assert!(editor.erase_at([0.7, 0.3], [0.05, 0.05]));
        assert_eq!(editor.annotation_count(), 2);
    }

    #[test]
    fn watermark_renders_and_clips_to_rounded_corners() {
        let image = Arc::new(RgbaImage::from_pixel(240, 160, Rgba([30, 41, 59, 255])));
        let mut editor = Editor::new(image.clone());
        assert!(editor.set_adjustments(Adjustments {
            corner_radius: 16.0,
            watermark: DocumentWatermark {
                mode: WatermarkMode::Tiled,
                text: "CONFIDENTIAL".to_string(),
                include_date: false,
                opacity: 0.45,
            },
            ..Adjustments::default()
        }));

        let rendered = editor.snapshot().render().unwrap();
        assert_eq!(rendered.get_pixel(0, 0)[3], 0);
        assert!(rendered.get_pixel(120, 80)[3] > 200);
        let diff_count = rendered
            .pixels()
            .zip(image.pixels())
            .filter(|(a, b)| a != b)
            .count();
        assert!(diff_count > 100);
    }
}
