use super::{clipboard, editor, post, settings, App, Event};
use crate::{
    locale::tr, ClippyTheme, CodeMarker, CodeMatch, ImageTextWindow, TextBox, TextParagraph,
};
use anyhow::{anyhow, Context, Result};
use clippy_capture::png_io::encode_png;
use clippy_core::{clipboard::is_sensitive_text, config::AppConfig};
use clippy_platform::identity::DistributionChannel;
use clippy_storage::NewTranslation;
use clippy_translate::{
    direction::resolve_direction,
    secrets,
    service::{endpoint_allows_anonymous_auth, is_embedded_token_endpoint},
    shutdown_offline_worker,
    types::{
        ProviderCredentials, ProviderOptions, TranslationError, TranslationProvider,
        TranslationRequest, TranslationResult,
    },
    TranslationService,
};
use clippy_vision::{
    code_detection, format_selection, DetectedFormat, LayoutBox, NativeOcr, SelectionOrder,
    StructuredOcr,
};
use image::RgbaImage;
use slint::{
    winit_030::{
        winit::{event::WindowEvent, keyboard::ModifiersState},
        EventResult,
    },
    CloseRequestResponse, ComponentHandle, Model, ModelRc, VecModel,
};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
};

#[derive(Clone, Copy)]
pub(super) enum Mode {
    Recognize,
    Scan,
}

pub(super) enum Message {
    Recognized(u64, Result<Recognition>),
    ClickImage(f32, f32, bool),
    PreviewMarquee([f32; 4], bool),
    FinishMarquee([f32; 4], bool),
    CancelMarquee,
    SelectParagraph(i32, bool),
    ClearSelection,
    SelectAllBoxes,
    ToggleSelectionOrder,
    SelectCode(u64, i32),
    Copy(u64, Option<i32>),
    Translate,
    TranslateCloud,
    Translated(u64, Selection, String, Result<TranslationResult>),
    Status(u64, String),
    Close,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(super) enum Selection {
    Line(i32),
    Paragraph(i32),
    Multi {
        lines: Vec<i32>,
        order: SelectionOrder,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TranslationAttempt {
    Default,
    CloudOnly,
}

#[derive(Default)]
pub(super) struct CloudRetranslateMemory {
    last_source: Option<String>,
    last_provider: Option<TranslationProvider>,
}

impl CloudRetranslateMemory {
    pub(super) fn clear(&mut self) {
        self.last_source = None;
        self.last_provider = None;
    }

    pub(super) fn record(&mut self, source: String, provider: TranslationProvider) {
        self.last_source = Some(source);
        self.last_provider = Some(provider);
    }

    pub(super) fn attempt_for(&self, source: &str, has_cloud: bool) -> TranslationAttempt {
        if has_cloud
            && self.last_provider == Some(TranslationProvider::LocalOffline)
            && self.last_source.as_deref() == Some(source)
        {
            TranslationAttempt::CloudOnly
        } else {
            TranslationAttempt::Default
        }
    }

    pub(super) fn can_retranslate(&self, has_cloud: bool) -> bool {
        has_cloud
            && self.last_provider == Some(TranslationProvider::LocalOffline)
            && self.last_source.is_some()
    }
}

impl Selection {
    fn name(&self) -> &'static str {
        match self {
            Self::Line(_) => "line",
            Self::Paragraph(_) => "paragraph",
            Self::Multi { .. } => "selection",
        }
    }
}

fn ctrl_modifier_pressed(state: ModifiersState) -> bool {
    state.control_key() || (cfg!(target_os = "macos") && state.super_key())
}

fn format_tag_label(format: DetectedFormat) -> String {
    match format {
        DetectedFormat::MarkdownTable { .. } => tr("Table").to_owned(),
        DetectedFormat::CodeBlock => tr("Code").to_owned(),
        DetectedFormat::List => tr("List").to_owned(),
        DetectedFormat::KeyValue => tr("Key-Value").to_owned(),
        DetectedFormat::SingleLine
        | DetectedFormat::Paragraph
        | DetectedFormat::MultiParagraph
        | DetectedFormat::ClickSequence => String::new(),
    }
}

fn format_summary_label(format: DetectedFormat) -> String {
    match format {
        DetectedFormat::MarkdownTable { rows, cols } => {
            crate::locale::message("Table ({0}×{1})", &[&rows.to_string(), &cols.to_string()])
        }
        DetectedFormat::CodeBlock => tr("Code").to_owned(),
        DetectedFormat::List => tr("List").to_owned(),
        DetectedFormat::KeyValue => tr("Key-Value").to_owned(),
        DetectedFormat::SingleLine => tr("Single Line").to_owned(),
        DetectedFormat::Paragraph | DetectedFormat::MultiParagraph => tr("Paragraph").to_owned(),
        DetectedFormat::ClickSequence => tr("Click Order").to_owned(),
    }
}

fn is_click_order_action_active(selection: Option<&Selection>) -> bool {
    matches!(
        selection,
        Some(Selection::Multi {
            lines,
            order: SelectionOrder::ClickOrder,
        }) if lines.len() >= 2
    )
}

fn selection_summary_text(
    selection: Option<&Selection>,
    detected_format: Option<DetectedFormat>,
    has_boxes: bool,
) -> String {
    match selection {
        Some(Selection::Multi {
            lines,
            order: SelectionOrder::Spatial,
        }) => {
            let format_label = detected_format
                .map(format_summary_label)
                .unwrap_or_else(|| tr("Paragraph").to_owned());
            if lines.len() == 1 {
                crate::locale::message("1 box · Spatial · {0}", &[&format_label])
            } else {
                crate::locale::message(
                    "{0} boxes · Spatial · {1}",
                    &[&lines.len().to_string(), &format_label],
                )
            }
        }
        Some(Selection::Multi {
            lines,
            order: SelectionOrder::ClickOrder,
        }) => {
            if lines.len() == 1 {
                tr("1 box · Click Order").to_owned()
            } else {
                crate::locale::message("{0} boxes · Click Order", &[&lines.len().to_string()])
            }
        }
        _ if has_boxes => tr("Ctrl+Click multi-select · Drag box-select").to_owned(),
        _ => String::new(),
    }
}

/// 在归一化坐标 `[0.0..=1.0]` 中查找鼠标点击命中的识别框；重叠时优先命中面积最小者。
fn hit_test_box(boxes: &[TextBox], x: f32, y: f32) -> Option<i32> {
    boxes
        .iter()
        .filter(|b| x >= b.left && x <= b.left + b.width && y >= b.top && y <= b.top + b.height)
        .min_by(|a, b| {
            let area_a = a.width * a.height;
            let area_b = b.width * b.height;
            area_a.total_cmp(&area_b).then_with(|| a.line.cmp(&b.line))
        })
        .map(|b| b.line)
}

/// 返回与归一化框选矩形 `[left, top, right, bottom]` 相交的全部识别框 ID。
fn intersect_marquee_boxes(boxes: &[TextBox], rect: [f32; 4]) -> Vec<i32> {
    let min_x = rect[0].min(rect[2]);
    let min_y = rect[1].min(rect[3]);
    let max_x = rect[0].max(rect[2]);
    let max_y = rect[1].max(rect[3]);
    boxes
        .iter()
        .filter(|b| {
            let bx_right = b.left + b.width;
            let bx_bottom = b.top + b.height;
            bx_right >= min_x && b.left <= max_x && bx_bottom >= min_y && b.top <= max_y
        })
        .map(|b| b.line)
        .collect()
}

#[derive(Default, Debug, Clone)]
struct SelectionState {
    selection: Option<Selection>,
    selection_explicit: bool,
    ordered_ids: Vec<i32>,
    formatted_text: String,
    detected_format: Option<DetectedFormat>,
}

impl SelectionState {
    fn set_initial_paragraph(&mut self, paragraph_id: i32) {
        self.selection = Some(Selection::Paragraph(paragraph_id));
        self.selection_explicit = false;
        self.ordered_ids.clear();
        self.formatted_text.clear();
        self.detected_format = None;
    }

    fn clear(&mut self) {
        self.selection = None;
        self.selection_explicit = false;
        self.ordered_ids.clear();
        self.formatted_text.clear();
        self.detected_format = None;
    }

    fn has_multi(&self) -> bool {
        matches!(self.selection, Some(Selection::Multi { .. }))
    }

    fn explicit_line_ids(&self, paragraph_lines: &HashMap<i32, Vec<i32>>) -> Vec<i32> {
        if !self.selection_explicit {
            return Vec::new();
        }
        match &self.selection {
            Some(Selection::Line(id)) => vec![*id],
            Some(Selection::Paragraph(pid)) => {
                paragraph_lines.get(pid).cloned().unwrap_or_default()
            }
            Some(Selection::Multi { lines, .. }) => lines.clone(),
            None => Vec::new(),
        }
    }

    fn apply_multi(
        &mut self,
        raw_ids: Vec<i32>,
        order: SelectionOrder,
        layout_boxes: &HashMap<i32, LayoutBox>,
    ) {
        let mut seen = HashSet::new();
        let mut selected = Vec::new();
        for id in raw_ids {
            if seen.insert(id) {
                if let Some(lb) = layout_boxes.get(&id) {
                    selected.push(lb.clone());
                }
            }
        }
        if selected.is_empty() {
            self.clear();
            return;
        }
        let formatted = format_selection(&selected, order);
        let ordered: Vec<i32> = formatted
            .ordered_ids
            .into_iter()
            .map(|id| id as i32)
            .collect();
        self.ordered_ids = ordered.clone();
        self.formatted_text = formatted.text;
        self.detected_format = Some(formatted.format);
        self.selection = Some(Selection::Multi {
            lines: ordered,
            order,
        });
        self.selection_explicit = true;
    }

    fn click_box(
        &mut self,
        hit: Option<i32>,
        ctrl: bool,
        layout_boxes: &HashMap<i32, LayoutBox>,
        paragraph_lines: &HashMap<i32, Vec<i32>>,
    ) -> bool {
        if !ctrl {
            match hit {
                Some(line_id) => {
                    self.selection = Some(Selection::Line(line_id));
                    self.selection_explicit = true;
                    self.ordered_ids = vec![line_id];
                    self.formatted_text.clear();
                    self.detected_format = Some(DetectedFormat::SingleLine);
                }
                None => self.clear(),
            }
            return true;
        }

        let Some(line_id) = hit else {
            return false;
        };
        let mut ids = self.explicit_line_ids(paragraph_lines);
        if let Some(pos) = ids.iter().position(|&id| id == line_id) {
            ids.remove(pos);
        } else {
            ids.push(line_id);
        }
        if ids.is_empty() {
            self.clear();
        } else {
            self.apply_multi(ids, SelectionOrder::ClickOrder, layout_boxes);
        }
        true
    }

    fn select_paragraph(
        &mut self,
        paragraph_id: i32,
        ctrl: bool,
        layout_boxes: &HashMap<i32, LayoutBox>,
        paragraph_lines: &HashMap<i32, Vec<i32>>,
    ) -> bool {
        if !ctrl {
            self.selection = Some(Selection::Paragraph(paragraph_id));
            self.selection_explicit = true;
            self.ordered_ids.clear();
            self.formatted_text.clear();
            self.detected_format = None;
            return true;
        }
        let Some(p_ids) = paragraph_lines.get(&paragraph_id) else {
            return false;
        };
        let mut ids = self.explicit_line_ids(paragraph_lines);
        if !p_ids.is_empty() && p_ids.iter().all(|id| ids.contains(id)) {
            ids.retain(|id| !p_ids.contains(id));
        } else {
            for &id in p_ids {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
        if ids.is_empty() {
            self.clear();
        } else {
            self.apply_multi(ids, SelectionOrder::ClickOrder, layout_boxes);
        }
        true
    }

    fn finish_marquee(
        &mut self,
        hit_ids: Vec<i32>,
        ctrl: bool,
        layout_boxes: &HashMap<i32, LayoutBox>,
        paragraph_lines: &HashMap<i32, Vec<i32>>,
    ) -> bool {
        if !ctrl {
            if hit_ids.is_empty() {
                self.clear();
            } else {
                self.apply_multi(hit_ids, SelectionOrder::Spatial, layout_boxes);
            }
            return true;
        }

        if hit_ids.is_empty() {
            return false;
        }
        let base_ids = self.explicit_line_ids(paragraph_lines);
        let base_order = match &self.selection {
            Some(Selection::Multi {
                order: SelectionOrder::ClickOrder,
                ..
            }) if self.selection_explicit => SelectionOrder::ClickOrder,
            _ => SelectionOrder::Spatial,
        };

        if base_order == SelectionOrder::ClickOrder {
            // 保留已点选序列，把新框住的框按空间阅读序依次追加在末尾。
            let spatial_new: Vec<LayoutBox> = hit_ids
                .iter()
                .filter_map(|id| layout_boxes.get(id).cloned())
                .collect();
            let new_sorted = format_selection(&spatial_new, SelectionOrder::Spatial);
            let mut merged = base_ids;
            for id in new_sorted.ordered_ids {
                let id = id as i32;
                if !merged.contains(&id) {
                    merged.push(id);
                }
            }
            self.apply_multi(merged, SelectionOrder::ClickOrder, layout_boxes);
        } else {
            let mut merged = base_ids;
            merged.extend(hit_ids);
            self.apply_multi(merged, SelectionOrder::Spatial, layout_boxes);
        }
        true
    }

    fn toggle_to_spatial(&mut self, layout_boxes: &HashMap<i32, LayoutBox>) -> bool {
        let Some(Selection::Multi {
            lines,
            order: SelectionOrder::ClickOrder,
        }) = self.selection.clone()
        else {
            return false;
        };
        self.apply_multi(lines, SelectionOrder::Spatial, layout_boxes);
        true
    }

    fn preview_highlighted_set(
        &self,
        marquee_hits: &[i32],
        ctrl: bool,
        paragraph_lines: &HashMap<i32, Vec<i32>>,
    ) -> HashSet<i32> {
        let mut highlighted: HashSet<i32> = marquee_hits.iter().copied().collect();
        if ctrl {
            highlighted.extend(self.explicit_line_ids(paragraph_lines));
        }
        highlighted
    }
}

pub(super) enum Recognition {
    Ocr(StructuredOcr),
    Codes(code_detection::CodeScanResponse),
}

#[derive(Default)]
pub(super) struct Vision {
    pub(super) native: Option<Arc<NativeOcr>>,
    serial: u64,
    recognition_running: bool,
    translation_running: bool,
    window: Option<View>,
}

impl Vision {
    pub(super) fn new(channel: DistributionChannel, ocr_models_dir: &Path) -> Self {
        let explicit = if channel == DistributionChannel::Qa {
            std::env::var_os("CLIPPY_QA_OCR_DIR")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        } else {
            None
        };
        let models_dir = if channel == DistributionChannel::Qa {
            std::env::var_os("CLIPPY_QA_OCR_MODELS_DIR")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    explicit
                        .as_ref()
                        .map(|bundle| bundle.join("models"))
                        .filter(|dir| dir.is_dir())
                })
                .unwrap_or_else(|| ocr_models_dir.to_path_buf())
        } else {
            ocr_models_dir.to_path_buf()
        };
        let native = explicit
            .or_else(|| bundled_ocr_dir(&std::env::current_exe().ok()?))
            .map(|bundle| Arc::new(NativeOcr::new(bundle, models_dir)));
        Self {
            native,
            ..Self::default()
        }
    }

    pub(super) fn native_engine(&self) -> Option<Arc<NativeOcr>> {
        self.native.clone()
    }

    pub(super) fn start_recognition(
        &mut self,
        start: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        anyhow::ensure!(
            !self.recognition_running,
            "{}",
            tr("An image is already being analyzed")
        );
        start(self)?;
        self.recognition_running = true;
        Ok(())
    }

    pub(super) fn recognition_finished(&mut self) {
        self.recognition_running = false;
    }

    pub(super) fn has_active_work(&self) -> bool {
        self.window.is_some() || self.recognition_running || self.translation_running
    }

    pub(super) fn set_theme(&self, theme: i32) {
        if let Some(view) = &self.window {
            view.window.global::<ClippyTheme>().set_index(theme);
        }
    }

    pub(super) fn sync_translation_config(&mut self, config: &AppConfig, languages_changed: bool) {
        if let Some(view) = &mut self.window {
            if languages_changed {
                view.translated_providers.clear();
                view.multi_translations.clear();
                for b in &mut view.boxes {
                    b.translated = Default::default();
                }
                for p in &mut view.paragraphs {
                    p.translated = Default::default();
                }
                view.sync_selection_ui();
            }
            view.window
                .set_service(settings::format_translation_destination(config).into());
            let has_cloud = has_cloud_translation(config);
            view.window.set_cloud_translation_available(has_cloud);
            view.sync_cloud_retranslate(has_cloud);
        }
    }

    pub(super) fn reset_ocr_worker(&self) {
        if let Some(native) = &self.native {
            native.reset_worker();
        }
    }

    pub(super) fn shutdown(&self) {
        if let Some(native) = &self.native {
            native.shutdown();
        }
        shutdown_offline_worker();
    }
}

pub(super) fn code_match(index: usize, code: code_detection::CodeScanResult) -> CodeMatch {
    let format = match code.format.as_str() {
        "qr_code" => "QR Code",
        "code_39" => "Code 39",
        "code_128" => "Code 128",
        "ean_13" => "EAN-13",
        format => format,
    };
    CodeMatch {
        id: index as i32,
        format: format.into(),
        text: code.text.into(),
    }
}

fn bundled_ocr_dir(executable: &Path) -> Option<PathBuf> {
    let bin = executable.parent()?;
    #[cfg(target_os = "linux")]
    let resources = bin.parent()?.join("lib").join(executable.file_name()?);
    #[cfg(target_os = "macos")]
    let resources = bin.parent()?.join("Resources");
    #[cfg(target_os = "windows")]
    let resources = bin;
    let bundle = resources.join("ocr");
    bundle.is_dir().then_some(bundle)
}

struct View {
    id: u64,
    window: ImageTextWindow,
    lines: HashMap<i32, (i32, String)>,
    layout_boxes: HashMap<i32, LayoutBox>,
    paragraph_lines: HashMap<i32, Vec<i32>>,
    boxes: Vec<TextBox>,
    paragraphs: Vec<TextParagraph>,
    selection: SelectionState,
    multi_translations: HashMap<Selection, String>,
    translated_providers: HashMap<Selection, TranslationProvider>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for View {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        self.multi_translations.clear();
        self.translated_providers.clear();
        self.window.set_has_multi_selection(false);
        self.window.set_click_order_active(false);
        self.window.set_can_cloud_retranslate(false);
        self.window.set_picture(slint::Image::default());
        self.window.set_boxes(ModelRc::default());
        self.window.set_paragraphs(ModelRc::default());
        self.window.set_code_matches(ModelRc::default());
        self.window.set_code_markers(ModelRc::default());
        let _ = self.window.hide();
    }
}

fn send(message: Message) {
    post(Event::Vision(message));
}

impl View {
    fn open(id: u64, image: &RgbaImage, config: &AppConfig, mode: Mode) -> Result<Self> {
        let window = ImageTextWindow::new()?;
        let appearance = window.global::<ClippyTheme>();
        appearance.set_index(settings::theme_index(&config.theme));
        let ctrl_held = Arc::new(AtomicBool::new(false));
        let ctrl_events = Arc::clone(&ctrl_held);
        settings::connect_window_frame_events(&window, appearance, move |_, event| {
            match event {
                WindowEvent::ModifiersChanged(value) => {
                    ctrl_events.store(ctrl_modifier_pressed(value.state()), Ordering::Release);
                }
                WindowEvent::Focused(false) => {
                    ctrl_events.store(false, Ordering::Release);
                }
                _ => {}
            }
            EventResult::Propagate
        });
        window.set_picture(editor::to_slint(image));
        window.set_image_width(image.width() as f32);
        window.set_image_height(image.height() as f32);
        window.set_scan_mode(matches!(mode, Mode::Scan));
        window.set_busy(true);
        window.set_status(tr("Reading image…").into());
        window.set_service(settings::format_translation_destination(config).into());
        window.set_cloud_translation_available(has_cloud_translation(config));

        let ctrl_click = Arc::clone(&ctrl_held);
        window.on_click_image(move |x, y| {
            send(Message::ClickImage(
                x,
                y,
                ctrl_click.load(Ordering::Acquire),
            ))
        });
        let ctrl_preview = Arc::clone(&ctrl_held);
        window.on_preview_marquee(move |left, top, right, bottom| {
            send(Message::PreviewMarquee(
                [left, top, right, bottom],
                ctrl_preview.load(Ordering::Acquire),
            ))
        });
        let ctrl_finish = Arc::clone(&ctrl_held);
        window.on_finish_marquee(move |left, top, right, bottom| {
            send(Message::FinishMarquee(
                [left, top, right, bottom],
                ctrl_finish.load(Ordering::Acquire),
            ))
        });
        window.on_cancel_marquee(|| send(Message::CancelMarquee));
        let ctrl_paragraph = Arc::clone(&ctrl_held);
        window.on_select_paragraph(move |paragraph| {
            send(Message::SelectParagraph(
                paragraph,
                ctrl_paragraph.load(Ordering::Acquire),
            ))
        });
        window.on_clear_selection(|| send(Message::ClearSelection));
        window.on_select_all_boxes(|| send(Message::SelectAllBoxes));
        window.on_toggle_selection_order(|| send(Message::ToggleSelectionOrder));
        window.on_select_code(move |code| send(Message::SelectCode(id, code)));
        window.on_copy_code(move |code| send(Message::Copy(id, Some(code))));
        window.on_copy_result(move || send(Message::Copy(id, None)));
        window.on_translate(|| send(Message::Translate));
        window.on_translate_cloud(|| send(Message::TranslateCloud));
        window.on_dismiss(|| send(Message::Close));
        window.window().on_close_requested(|| {
            send(Message::Close);
            CloseRequestResponse::KeepWindowShown
        });
        window.show()?;
        Ok(Self {
            id,
            window,
            lines: HashMap::new(),
            layout_boxes: HashMap::new(),
            paragraph_lines: HashMap::new(),
            boxes: Vec::new(),
            paragraphs: Vec::new(),
            selection: SelectionState::default(),
            multi_translations: HashMap::new(),
            translated_providers: HashMap::new(),
            cancelled: Arc::new(AtomicBool::new(false)),
        })
    }

    fn sync_cloud_retranslate(&self, has_cloud: bool) {
        let can_cloud = has_cloud
            && self.selection().is_some_and(|selection| {
                self.translated_providers.get(&selection)
                    == Some(&TranslationProvider::LocalOffline)
            });
        self.window.set_can_cloud_retranslate(can_cloud);
    }

    fn display(&mut self, result: Recognition) {
        match result {
            Recognition::Codes(result) => self.display_codes(result),
            Recognition::Ocr(result) => self.layout(result),
        }
    }

    fn display_codes(&self, result: code_detection::CodeScanResponse) {
        let width = self.window.get_image_width();
        let height = self.window.get_image_height();
        let mut markers = Vec::new();
        let mut matches = Vec::with_capacity(result.results.len());
        for (index, code) in result.results.into_iter().enumerate() {
            let id = index as i32;
            markers.extend(code.points.iter().map(|point| CodeMarker {
                id,
                x: point.x / width,
                y: point.y / height,
            }));
            matches.push(code_match(index, code));
        }
        let original = matches
            .iter()
            .map(|code| code.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        self.window.set_status(if matches.is_empty() {
            tr("No barcode found").into()
        } else {
            Default::default()
        });
        self.window.set_original(original.into());
        self.window.set_scan_limited(result.limited);
        self.window
            .set_code_matches(ModelRc::new(VecModel::from(matches)));
        self.window
            .set_code_markers(ModelRc::new(VecModel::from(markers)));
    }

    fn select_code(&self, id: i32) -> slint::SharedString {
        let code = self
            .window
            .get_code_matches()
            .row_data(id as usize)
            .expect("扫码操作来自当前结果列表");
        self.window.set_selected_code(id);
        self.window.set_current_text(code.text.clone());
        code.text
    }

    fn layout(&mut self, mut result: StructuredOcr) {
        let (width, height) = (f64::from(result.width), f64::from(result.height));
        result.lines.sort_by_key(|line| line.reading_order);
        result
            .paragraphs
            .sort_by_key(|paragraph| paragraph.reading_order);
        self.lines.clear();
        self.layout_boxes.clear();
        self.paragraph_lines.clear();
        self.boxes.clear();

        let mut paragraph_bounds = HashMap::<u32, [f64; 4]>::new();
        for line in result.lines.into_iter().filter(|line| line.accepted) {
            let [first, second, third, fourth] = line.quad.as_slice() else {
                continue;
            };
            let [left, top, right, bottom] = line.quad.iter().fold(
                [width, height, 0.0, 0.0],
                |[left, top, right, bottom], [x, y]| {
                    [left.min(*x), top.min(*y), right.max(*x), bottom.max(*y)]
                },
            );
            let bounds = paragraph_bounds
                .entry(line.paragraph_id)
                .or_insert([left, top, right, bottom]);
            *bounds = [
                bounds[0].min(left),
                bounds[1].min(top),
                bounds[2].max(right),
                bounds[3].max(bottom),
            ];
            let line_id = line.id as i32;
            let paragraph_id = line.paragraph_id as i32;
            self.boxes.push(TextBox {
                line: line_id,
                paragraph: paragraph_id,
                outline: format!(
                    "M {},{} L {},{} L {},{} L {},{} Z",
                    first[0],
                    first[1],
                    second[0],
                    second[1],
                    third[0],
                    third[1],
                    fourth[0],
                    fourth[1],
                )
                .into(),
                left: (left / width) as f32,
                top: (top / height) as f32,
                width: ((right - left) / width) as f32,
                height: ((bottom - top) / height) as f32,
                translated: Default::default(),
                selected: false,
                order_label: Default::default(),
            });
            self.layout_boxes.insert(
                line_id,
                LayoutBox {
                    id: line.id,
                    text: line.text.clone(),
                    left,
                    top,
                    right: right.max(left + 1.0),
                    bottom: bottom.max(top + 1.0),
                },
            );
            self.lines.insert(line_id, (paragraph_id, line.text));
        }

        let is_native_pipeline = result.pipeline.id == clippy_vision::NATIVE_OCR_ENGINE_ID;
        let native_blocks: Vec<&str> = if is_native_pipeline && !result.text.is_empty() {
            result.text.split("\n\n").collect()
        } else {
            Vec::new()
        };
        let valid_para_count = result
            .paragraphs
            .iter()
            .filter(|paragraph| paragraph_bounds.contains_key(&paragraph.id))
            .count();
        let use_native_text =
            is_native_pipeline && native_blocks.len() == valid_para_count && valid_para_count > 0;

        let mut built_paragraphs = Vec::with_capacity(result.paragraphs.len());
        let mut native_idx = 0usize;
        for paragraph in result.paragraphs {
            let Some(&[left, top, right, bottom]) = paragraph_bounds.get(&paragraph.id) else {
                continue;
            };
            let para_id = paragraph.id as i32;
            let mut line_ids = Vec::with_capacity(paragraph.line_ids.len());
            let mut para_boxes = Vec::with_capacity(paragraph.line_ids.len());
            for raw_id in paragraph.line_ids {
                let lid = raw_id as i32;
                if self.lines.contains_key(&lid) {
                    line_ids.push(lid);
                }
                if let Some(lb) = self.layout_boxes.get(&lid) {
                    para_boxes.push(lb.clone());
                }
            }
            let formatted = format_selection(&para_boxes, SelectionOrder::Spatial);
            let source = if use_native_text {
                let text = native_blocks[native_idx].to_string();
                native_idx += 1;
                text
            } else {
                formatted.text
            };
            self.paragraph_lines.insert(para_id, line_ids);
            built_paragraphs.push(TextParagraph {
                id: para_id,
                source: source.into(),
                translated: Default::default(),
                format_tag: format_tag_label(formatted.format).into(),
                left: (left / width) as f32,
                top: (top / height) as f32,
                width: ((right - left) / width) as f32,
                height: ((bottom - top) / height) as f32,
                selected: false,
            });
        }
        self.paragraphs = built_paragraphs;

        self.window.set_original(result.text.into());
        let id = &result.pipeline.id;
        let status = crate::locale::message("OCR · {0}", &[id]);
        self.window.set_status(status.into());
        if let Some(paragraph) = self.paragraphs.first() {
            self.selection.set_initial_paragraph(paragraph.id);
        } else {
            self.selection.clear();
        }
        self.sync_selection_ui();
    }

    fn update_paragraphs(&self) {
        self.window
            .set_paragraphs(ModelRc::new(VecModel::from(self.paragraphs.clone())));
    }

    fn update_boxes(&self) {
        self.window
            .set_boxes(ModelRc::new(VecModel::from(self.boxes.clone())));
    }

    fn selection(&self) -> Option<Selection> {
        self.selection.selection.clone()
    }

    fn click_order_badges(&self) -> HashMap<i32, usize> {
        match &self.selection.selection {
            Some(Selection::Multi {
                lines,
                order: SelectionOrder::ClickOrder,
            }) => lines
                .iter()
                .enumerate()
                .map(|(index, &id)| (id, index + 1))
                .collect(),
            _ => HashMap::new(),
        }
    }

    fn preview_marquee(&mut self, rect: [f32; 4], ctrl: bool) {
        let hits = intersect_marquee_boxes(&self.boxes, rect);
        let highlighted =
            self.selection
                .preview_highlighted_set(&hits, ctrl, &self.paragraph_lines);
        let order_badges = if ctrl {
            self.click_order_badges()
        } else {
            HashMap::new()
        };
        let mut changed = false;
        for b in &mut self.boxes {
            let should_select = highlighted.contains(&b.line);
            let next_badge = order_badges
                .get(&b.line)
                .map(|rank| rank.to_string())
                .unwrap_or_default();
            if b.selected != should_select || b.order_label.as_str() != next_badge {
                b.selected = should_select;
                b.order_label = next_badge.into();
                changed = true;
            }
        }
        if changed {
            self.update_boxes();
        }
    }

    fn sync_selection_ui(&mut self) {
        let order_badges = self.click_order_badges();

        for b in &mut self.boxes {
            b.selected = if !self.selection.selection_explicit {
                false
            } else {
                match &self.selection.selection {
                    Some(Selection::Line(id)) => b.line == *id,
                    Some(Selection::Paragraph(pid)) => b.paragraph == *pid,
                    Some(Selection::Multi { lines, .. }) => lines.contains(&b.line),
                    None => false,
                }
            };
            b.order_label = order_badges
                .get(&b.line)
                .map(|rank| rank.to_string())
                .unwrap_or_default()
                .into();
        }

        for p in &mut self.paragraphs {
            p.selected = match &self.selection.selection {
                Some(Selection::Paragraph(pid)) => p.id == *pid,
                Some(Selection::Multi { lines, .. }) => {
                    self.paragraph_lines.get(&p.id).is_some_and(|p_lines| {
                        !p_lines.is_empty() && p_lines.iter().all(|id| lines.contains(id))
                    })
                }
                Some(Selection::Line(_)) | None => false,
            };
        }

        match &self.selection.selection {
            Some(Selection::Line(id)) => {
                if let Some((paragraph, text)) = self.lines.get(id) {
                    let translated = self
                        .boxes
                        .iter()
                        .find(|b| b.line == *id)
                        .map(|b| b.translated.clone())
                        .unwrap_or_default();
                    self.window.set_selected_line(*id);
                    self.window.set_selected_paragraph(*paragraph);
                    self.window.set_current_text(if translated.is_empty() {
                        text.clone().into()
                    } else {
                        translated
                    });
                }
            }
            Some(Selection::Paragraph(pid)) => {
                self.window.set_selected_line(-1);
                self.window.set_selected_paragraph(*pid);
                if !self.selection.selection_explicit {
                    // 初次加载未显式选择单段前保持全文显示与复制完整全文。
                    self.window.set_current_text(Default::default());
                } else if let Some(paragraph) = self.paragraphs.iter().find(|p| p.id == *pid) {
                    self.window
                        .set_current_text(if paragraph.translated.is_empty() {
                            paragraph.source.clone()
                        } else {
                            paragraph.translated.clone()
                        });
                }
            }
            Some(Selection::Multi { .. }) => {
                self.window.set_selected_line(-1);
                self.window.set_selected_paragraph(-1);
                let display = self
                    .selection
                    .selection
                    .as_ref()
                    .and_then(|sel| self.multi_translations.get(sel))
                    .map(|t| t.as_str())
                    .unwrap_or(self.selection.formatted_text.as_str());
                self.window.set_current_text(display.into());
            }
            None => {
                self.window.set_selected_line(-1);
                self.window.set_selected_paragraph(-1);
                self.window.set_current_text(Default::default());
            }
        }

        self.window
            .set_has_multi_selection(self.selection.has_multi());
        self.window
            .set_click_order_active(is_click_order_action_active(
                self.selection.selection.as_ref(),
            ));
        let summary = selection_summary_text(
            self.selection.selection.as_ref(),
            self.selection.detected_format,
            !self.boxes.is_empty(),
        );
        self.window.set_selection_summary(summary.into());
        self.update_boxes();
        self.update_paragraphs();
    }

    fn selection_source_text(&self, selection: &Selection) -> Option<String> {
        match selection {
            Selection::Line(id) => self.lines.get(id).map(|(_, text)| text.clone()),
            Selection::Paragraph(id) => self
                .paragraphs
                .iter()
                .find(|region| region.id == *id)
                .map(|region| region.source.to_string()),
            Selection::Multi { lines, order } => {
                let selected: Vec<LayoutBox> = lines
                    .iter()
                    .filter_map(|id| self.layout_boxes.get(id).cloned())
                    .collect();
                if selected.is_empty() {
                    None
                } else {
                    Some(format_selection(&selected, *order).text)
                }
            }
        }
    }

    fn remember_translation(&mut self, selection: Selection, translated: &str) {
        match &selection {
            Selection::Line(id) => {
                if let Some(region) = self.boxes.iter_mut().find(|region| region.line == *id) {
                    region.translated = translated.into();
                    self.update_boxes();
                }
            }
            Selection::Paragraph(id) => {
                if let Some(region) = self.paragraphs.iter_mut().find(|region| region.id == *id) {
                    region.translated = translated.into();
                    self.update_paragraphs();
                }
            }
            Selection::Multi { .. } => {
                self.multi_translations
                    .insert(selection.clone(), translated.to_string());
            }
        }
        if self.selection().as_ref() == Some(&selection) {
            self.selection.selection_explicit = true;
            self.sync_selection_ui();
        }
    }
}

impl App {
    pub(super) fn analyze_image(&mut self, image: Arc<RgbaImage>, mode: Mode) -> Result<()> {
        let config = &self.config;
        self.vision.start_recognition(|vision| {
            if matches!(mode, Mode::Recognize) && !config.ocr_enabled {
                anyhow::bail!(tr("OCR is disabled in Settings").to_owned());
            }
            vision.serial += 1;
            let id = vision.serial;
            let new_view = View::open(id, &image, config, mode)?;
            let native = vision.native_engine();
            let cancelled = new_view.cancelled.clone();
            thread::Builder::new()
                .name("clippy-image-analysis".into())
                .spawn(move || {
                    let result = match mode {
                        Mode::Scan => code_detection::scan_rgba(
                            image.as_raw().clone(),
                            image.width(),
                            image.height(),
                        )
                        .map(Recognition::Codes)
                        .map_err(Into::into),
                        Mode::Recognize => {
                            recognize(image, native, cancelled).map(Recognition::Ocr)
                        }
                    };
                    send(Message::Recognized(id, result));
                })?;
            vision.window = Some(new_view);
            Ok(())
        })
    }

    pub(super) fn vision_message(&mut self, message: Message) {
        if let Err(error) = self.handle_vision(message) {
            if let Some(view) = self.vision.window.as_ref() {
                view.window.set_status(error.to_string().into());
            }
        }
    }

    fn handle_vision(&mut self, message: Message) -> Result<()> {
        match &message {
            Message::Recognized(..) => self.vision.recognition_finished(),
            Message::Translated(..) => self.vision.translation_running = false,
            _ => {}
        }
        let Some(view) = self.vision.window.as_mut() else {
            return Ok(());
        };
        match message {
            Message::Close => {
                self.vision.window.take();
                self.schedule_idle_reclaim();
            }
            Message::Recognized(id, result) if view.id == id => {
                view.window.set_busy(false);
                view.display(result?);
                view.sync_cloud_retranslate(has_cloud_translation(&self.config));
                crate::memory::reclaim_unused();
            }
            Message::ClickImage(x, y, ctrl) => {
                let hit = hit_test_box(&view.boxes, x, y);
                if view
                    .selection
                    .click_box(hit, ctrl, &view.layout_boxes, &view.paragraph_lines)
                {
                    view.sync_selection_ui();
                    view.sync_cloud_retranslate(has_cloud_translation(&self.config));
                }
            }
            Message::PreviewMarquee(rect, ctrl) => {
                view.preview_marquee(rect, ctrl);
            }
            Message::FinishMarquee(rect, ctrl) => {
                let hits = intersect_marquee_boxes(&view.boxes, rect);
                if view.selection.finish_marquee(
                    hits,
                    ctrl,
                    &view.layout_boxes,
                    &view.paragraph_lines,
                ) {
                    view.sync_selection_ui();
                    view.sync_cloud_retranslate(has_cloud_translation(&self.config));
                } else {
                    view.sync_selection_ui();
                }
            }
            Message::CancelMarquee => {
                view.sync_selection_ui();
            }
            Message::SelectParagraph(id, ctrl) => {
                if view.selection.select_paragraph(
                    id,
                    ctrl,
                    &view.layout_boxes,
                    &view.paragraph_lines,
                ) {
                    view.sync_selection_ui();
                    view.sync_cloud_retranslate(has_cloud_translation(&self.config));
                }
            }
            Message::ClearSelection => {
                view.selection.clear();
                view.sync_selection_ui();
                view.sync_cloud_retranslate(has_cloud_translation(&self.config));
            }
            Message::SelectAllBoxes => {
                let all_ids: Vec<i32> = view.boxes.iter().map(|b| b.line).collect();
                view.selection
                    .apply_multi(all_ids, SelectionOrder::Spatial, &view.layout_boxes);
                view.sync_selection_ui();
                view.sync_cloud_retranslate(has_cloud_translation(&self.config));
            }
            Message::ToggleSelectionOrder => {
                if view.selection.toggle_to_spatial(&view.layout_boxes) {
                    view.sync_selection_ui();
                    view.sync_cloud_retranslate(has_cloud_translation(&self.config));
                }
            }
            Message::SelectCode(id, code) if view.id == id => {
                view.select_code(code);
            }
            Message::Copy(id, code) if view.id == id => {
                let text = match code {
                    Some(code) => view.select_code(code),
                    None if view.window.get_scan_mode() => view.window.get_original(),
                    None => {
                        let selected = view.window.get_current_text();
                        if selected.is_empty() {
                            view.window.get_original()
                        } else {
                            selected
                        }
                    }
                };
                self.clipboard.submit(clipboard::Request::WriteText {
                    text: text.to_string(),
                    finish: Box::new(move |result| {
                        send(Message::Status(
                            id,
                            result
                                .map(|()| tr("Copied to clipboard").to_owned())
                                .unwrap_or_else(|error| error.to_string()),
                        ))
                    }),
                })?;
            }
            Message::Translate | Message::TranslateCloud if !self.vision.translation_running => {
                let selection = view
                    .selection()
                    .context(tr("Select a line, paragraph, or region").to_owned())?;
                let text = view
                    .selection_source_text(&selection)
                    .context(tr("Select a line, paragraph, or region").to_owned())?;
                let attempt = if matches!(message, Message::TranslateCloud) {
                    TranslationAttempt::CloudOnly
                } else {
                    TranslationAttempt::Default
                };
                let requests = translation_requests(
                    &self.config,
                    self.identity.channel,
                    &self.paths.translate_models_dir,
                    text.clone(),
                    attempt,
                )?;
                let id = view.id;
                let cancel = view.cancelled.clone();
                let namespace = super::settings::namespace(self.identity);
                let selection_for_worker = selection.clone();
                thread::Builder::new()
                    .name("clippy-image-translation".into())
                    .spawn(move || {
                        let result = translate(requests, &namespace, &cancel);
                        send(Message::Translated(id, selection_for_worker, text, result));
                    })?;
                self.vision.translation_running = true;
                view.window.set_busy(true);
                let status_template = if attempt == TranslationAttempt::CloudOnly {
                    "Cloud translating the selected {0}…"
                } else {
                    "Translating the selected {0}…"
                };
                view.window.set_status(
                    crate::locale::message(status_template, &[&tr(selection.name())]).into(),
                );
            }
            Message::Translated(id, selection, source, result) if view.id == id => {
                view.window.set_busy(false);
                let result = result?;
                let has_cloud = has_cloud_translation(&self.config);
                let selection_name = tr(selection.name());
                view.translated_providers
                    .insert(selection.clone(), result.provider);
                view.remember_translation(selection, &result.translated_text);
                view.sync_cloud_retranslate(has_cloud);
                let status = if result.provider == TranslationProvider::LocalOffline && has_cloud {
                    crate::locale::message(
                        "Translated {0} (Local) · Click again for Cloud",
                        &[&selection_name],
                    )
                } else {
                    let provider_label = translation_provider_label(result.provider, &self.config);
                    crate::locale::message(
                        "Translated {0} ({1})",
                        &[&selection_name, &provider_label],
                    )
                };
                view.window.set_status(status.into());
                self.storage.client().execute(
                    move |db| {
                        db.record_translation(&NewTranslation {
                            clip_id: None,
                            provider: result.provider.as_str(),
                            source_language: result
                                .detected_source_language
                                .as_deref()
                                .unwrap_or("auto"),
                            target_language: &result.target_language,
                            source_text: &source,
                            translated_text: &result.translated_text,
                        })
                    },
                    move |result| {
                        if let Err(error) = result {
                            send(Message::Status(
                                id,
                                crate::locale::message(
                                    "Translation could not be added to history: {0}",
                                    &[&error],
                                ),
                            ));
                        }
                    },
                )?;
            }
            Message::Status(id, status) if view.id == id => view.window.set_status(status.into()),
            _ => {}
        }
        Ok(())
    }
}

pub(super) fn recognize(
    image: Arc<RgbaImage>,
    native: Option<Arc<NativeOcr>>,
    cancelled: Arc<AtomicBool>,
) -> Result<StructuredOcr> {
    if cancelled.load(Ordering::Acquire) {
        anyhow::bail!(tr("OCR cancelled").to_owned());
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    if let Some(native) = native {
        return runtime
            .block_on(native.recognize(image, cancelled))
            .map_err(anyhow::Error::msg);
    }
    let png = encode_png(image.as_raw(), image.width(), image.height())?;
    runtime
        .block_on(clippy_vision::recognize_layout(Arc::new(png)))
        .map_err(anyhow::Error::msg)
}

pub(super) fn has_cloud_translation(config: &AppConfig) -> bool {
    config.translation_services.iter().any(|service| {
        service.enabled
            && service.provider == TranslationProvider::OpenAiCompatible.as_str()
            && !service.endpoint.trim().is_empty()
    })
}

pub(super) fn active_cloud_model(config: &AppConfig) -> String {
    config
        .translation_services
        .iter()
        .find(|service| {
            service.enabled
                && service.provider == TranslationProvider::OpenAiCompatible.as_str()
                && !service.endpoint.trim().is_empty()
        })
        .map(|service| {
            let model = service.model.trim();
            if !model.is_empty() {
                model.to_string()
            } else if is_embedded_token_endpoint(&service.endpoint) {
                "gemma4".to_string()
            } else {
                String::new()
            }
        })
        .unwrap_or_default()
}

pub(super) fn translation_provider_label(
    provider: TranslationProvider,
    config: &AppConfig,
) -> String {
    match provider {
        TranslationProvider::LocalOffline => tr("Local Offline").to_string(),
        TranslationProvider::OpenAiCompatible => {
            let model = active_cloud_model(config);
            if model.is_empty() {
                tr("Cloud").to_string()
            } else {
                crate::locale::message("Cloud ({0})", &[&model])
            }
        }
    }
}

pub(super) fn translation_requests(
    config: &AppConfig,
    channel: DistributionChannel,
    translate_models_dir: &Path,
    text: String,
    attempt: TranslationAttempt,
) -> Result<Vec<TranslationRequest>> {
    if is_sensitive_text(&text) {
        anyhow::bail!(tr("Sensitive text cannot be sent to a translation provider").to_owned());
    }
    let mut services = config.enabled_translation_services();
    // 保证无论旧配置数组顺序如何，常规翻译总是本地离线优先、云端兜底。
    services.sort_by_key(|service| {
        usize::from(service.provider != TranslationProvider::LocalOffline.as_str())
    });

    if attempt == TranslationAttempt::CloudOnly {
        services.retain(|service| {
            service.provider == TranslationProvider::OpenAiCompatible.as_str()
                && !service.endpoint.trim().is_empty()
        });
        anyhow::ensure!(
            !services.is_empty(),
            "{}",
            tr("Configure and enable OpenAI-compatible in Settings to use cloud translation")
        );
    } else {
        anyhow::ensure!(
            !services.is_empty(),
            "{}",
            tr("Enable a translation provider in Settings")
        );
    }
    let languages = resolve_direction(config, &text, None, None);
    let qa_override = (channel == DistributionChannel::Qa)
        .then(|| {
            std::env::var_os("CLIPPY_QA_TRANSLATE_MODELS_DIR")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        })
        .flatten();
    let models_dir = resolve_translate_models_dir(channel, translate_models_dir, qa_override);

    let mut requests = Vec::with_capacity(services.len());
    for service in services {
        let provider = service.provider.parse::<TranslationProvider>()?;
        requests.push(TranslationRequest::with_options(
            text.clone(),
            languages.source.clone(),
            languages.target.clone(),
            provider,
            ProviderOptions {
                endpoint: service.endpoint.clone(),
                model: Some(service.model.clone()),
                models_dir: Some(models_dir.clone()),
                worker_path: None,
            },
            0,
        ));
    }
    Ok(requests)
}

fn resolve_translate_models_dir(
    channel: DistributionChannel,
    translate_models_dir: &Path,
    qa_override: Option<PathBuf>,
) -> PathBuf {
    if channel == DistributionChannel::Qa {
        qa_override.unwrap_or_else(|| translate_models_dir.to_path_buf())
    } else {
        translate_models_dir.to_path_buf()
    }
}

pub(super) fn translate(
    requests: Vec<TranslationRequest>,
    namespace: &str,
    cancelled: &AtomicBool,
) -> Result<TranslationResult> {
    let service = TranslationService::new();
    translate_with_runner(requests, cancelled, |request| {
        let credentials = credentials_for_request(&request, || {
            secrets::get_credentials_in(namespace, request.provider)
        })?;
        service.translate(request, credentials)
    })
}

fn credentials_for_request<F>(
    request: &TranslationRequest,
    read_keyring: F,
) -> std::result::Result<ProviderCredentials, TranslationError>
where
    F: FnOnce() -> std::result::Result<ProviderCredentials, TranslationError>,
{
    if request.provider == TranslationProvider::LocalOffline {
        return Ok(ProviderCredentials::default());
    }
    match read_keyring() {
        Ok(credentials) => Ok(credentials),
        Err(TranslationError::KeyringUnavailable)
            if endpoint_allows_anonymous_auth(request.endpoint()) =>
        {
            Ok(ProviderCredentials::default())
        }
        Err(error) => Err(error),
    }
}

fn translate_with_runner<F>(
    requests: Vec<TranslationRequest>,
    cancelled: &AtomicBool,
    mut run: F,
) -> Result<TranslationResult>
where
    F: FnMut(TranslationRequest) -> std::result::Result<TranslationResult, TranslationError>,
{
    let total = requests.len();
    let mut last_error: Option<anyhow::Error> = None;
    for (index, request) in requests.into_iter().enumerate() {
        if cancelled.load(Ordering::Acquire) {
            return Err(anyhow!(tr("Translation cancelled").to_owned()));
        }
        match run(request) {
            Ok(result) => return Ok(result),
            Err(error) => {
                let stop_immediately = matches!(
                    error,
                    TranslationError::EmptyInput
                        | TranslationError::InputTooLarge
                        | TranslationError::SensitiveContent
                        | TranslationError::StaleRequest { .. }
                );
                let formatted = anyhow::Error::new(error);
                if stop_immediately || index + 1 == total {
                    return Err(formatted);
                }
                last_error = Some(formatted);
            }
        }
    }
    Err(last_error
        .unwrap_or_else(|| anyhow!(tr("Enable a translation provider in Settings").to_owned())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packaged_ocr_directory_is_relative_to_the_installed_executable() {
        let install = tempfile::tempdir().unwrap();
        #[cfg(target_os = "linux")]
        let (binary, resource) = ("usr/bin/clippy-app", "usr/lib/clippy-app/ocr");
        #[cfg(target_os = "macos")]
        let (binary, resource) = (
            "Clippy.app/Contents/MacOS/clippy-app",
            "Clippy.app/Contents/Resources/ocr",
        );
        #[cfg(target_os = "windows")]
        let (binary, resource) = ("Clippy/clippy-app.exe", "Clippy/ocr");
        let executable = install.path().join(binary);
        let bundle = install.path().join(resource);
        assert_eq!(bundled_ocr_dir(&executable), None);
        std::fs::create_dir_all(&bundle).unwrap();
        assert_eq!(bundled_ocr_dir(&executable), Some(bundle));
    }

    #[test]
    fn sensitive_image_text_is_rejected_before_credentials_or_http() {
        let result = translation_requests(
            &AppConfig::default(),
            DistributionChannel::Production,
            Path::new("/tmp"),
            "password: hunter2".into(),
            TranslationAttempt::Default,
        );
        assert!(matches!(result, Err(error) if error.to_string().contains("Sensitive")));
    }

    #[test]
    fn two_engine_fallback_tries_secondary_after_offline_gap_only() {
        let mut config = AppConfig::default();
        // 刻意将 openai_compatible 放前，验证依然保持本地离线优先、再次点击云端。
        config.translation_services.reverse();
        for service in &mut config.translation_services {
            service.enabled = true;
            if service.provider == "openai_compatible" {
                service.endpoint = "https://api.example.test/v1".into();
            }
        }
        let requests = translation_requests(
            &config,
            DistributionChannel::Production,
            Path::new("/tmp"),
            "Bonjour le monde".into(),
            TranslationAttempt::Default,
        )
        .unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].provider, TranslationProvider::LocalOffline);
        assert_eq!(requests[1].provider, TranslationProvider::OpenAiCompatible);

        let cloud_only = translation_requests(
            &config,
            DistributionChannel::Production,
            Path::new("/tmp"),
            "Hello".into(),
            TranslationAttempt::CloudOnly,
        )
        .unwrap();
        assert_eq!(cloud_only.len(), 1);
        assert_eq!(
            cloud_only[0].provider,
            TranslationProvider::OpenAiCompatible
        );

        let cancel = AtomicBool::new(false);
        let result = translate_with_runner(requests.clone(), &cancel, |req| match req.provider {
            TranslationProvider::LocalOffline => Err(TranslationError::UnsupportedLanguagePair),
            TranslationProvider::OpenAiCompatible => Ok(TranslationResult {
                request_id: 1,
                provider: TranslationProvider::OpenAiCompatible,
                translated_text: "你好世界".into(),
                detected_source_language: Some("fr".into()),
                target_language: "zh".into(),
            }),
        })
        .unwrap();
        assert_eq!(result.provider, TranslationProvider::OpenAiCompatible);
        assert_eq!(result.translated_text, "你好世界");

        // 输入本身的致命错误直接返回，不再重试第二引擎。
        let mut calls = 0;
        let error = translate_with_runner(requests, &cancel, |_| {
            calls += 1;
            Err(TranslationError::InputTooLarge)
        })
        .unwrap_err();
        assert_eq!(calls, 1);
        assert!(error.to_string().contains("too large"));
    }

    #[test]
    fn qa_translate_override_and_loopback_keyring_fallback_behave_safely() {
        let prod = resolve_translate_models_dir(
            DistributionChannel::Production,
            Path::new("/prod/models"),
            Some(PathBuf::from("/qa/override")),
        );
        assert_eq!(prod, PathBuf::from("/prod/models"));
        let qa = resolve_translate_models_dir(
            DistributionChannel::Qa,
            Path::new("/qa/models"),
            Some(PathBuf::from("/qa/override")),
        );
        assert_eq!(qa, PathBuf::from("/qa/override"));

        let loopback_req = TranslationRequest::with_options(
            "Hello".into(),
            "en".into(),
            "zh".into(),
            TranslationProvider::OpenAiCompatible,
            ProviderOptions {
                endpoint: "http://127.0.0.1:11434/v1".into(),
                ..Default::default()
            },
            1,
        );
        let creds =
            credentials_for_request(&loopback_req, || Err(TranslationError::KeyringUnavailable))
                .unwrap();
        assert!(creds.is_empty());

        let embedded_token_req = TranslationRequest::with_options(
            "Hello".into(),
            "en".into(),
            "zh".into(),
            TranslationProvider::OpenAiCompatible,
            ProviderOptions {
                endpoint: "https://clippy-translate.example.workers.dev/s/clippy_0123456789abcdef0123456789abcdef/v1".into(),
                ..Default::default()
            },
            2,
        );
        let embedded_creds = credentials_for_request(&embedded_token_req, || {
            Err(TranslationError::KeyringUnavailable)
        })
        .unwrap();
        assert!(embedded_creds.is_empty());

        let remote_req = TranslationRequest::with_options(
            "Hello".into(),
            "en".into(),
            "zh".into(),
            TranslationProvider::OpenAiCompatible,
            ProviderOptions {
                endpoint: "https://api.example.com/v1".into(),
                ..Default::default()
            },
            3,
        );
        assert_eq!(
            credentials_for_request(&remote_req, || Err(TranslationError::KeyringUnavailable))
                .err(),
            Some(TranslationError::KeyringUnavailable)
        );
    }

    #[test]
    #[ignore = "需要系统 Tesseract 及英中语言包"]
    fn native_ocr_returns_readable_text_and_source_coordinates() {
        let fixture = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../legacy-tauri/native/ocr-sidecar/quality-fixtures/orientation-v1/images/line-0.png"
        ));
        let image = image::load_from_memory(fixture).unwrap().into_rgba8();
        let result = recognize(Arc::new(image), None, Arc::new(AtomicBool::new(false))).unwrap();
        assert!(result.text.contains("OCR"), "{}", result.text);
        assert!(result.text.contains("SN-A1"), "{}", result.text);
        assert!(!result.paragraphs.is_empty());
        let quad = &result.lines[0].quad;
        assert_eq!(quad.len(), 4);
        assert!((20. ..55.).contains(&quad[0][0]), "{quad:?}");
        assert!((40. ..60.).contains(&quad[0][1]), "{quad:?}");
        assert!((400. ..450.).contains(&quad[2][0]), "{quad:?}");
        assert_eq!((result.width, result.height), (720, 150));
    }

    fn text_box(
        line: i32,
        paragraph: i32,
        left: f32,
        top: f32,
        width: f32,
        height: f32,
    ) -> TextBox {
        TextBox {
            line,
            paragraph,
            outline: Default::default(),
            left,
            top,
            width,
            height,
            translated: Default::default(),
            selected: false,
            order_label: Default::default(),
        }
    }

    fn sample_layout_map() -> (HashMap<i32, LayoutBox>, HashMap<i32, Vec<i32>>) {
        let specs = [
            (0, "Key", 20.0, 20.0, 60.0, 20.0),
            (1, "Value", 220.0, 21.0, 70.0, 20.0),
            (2, "Engine", 20.0, 56.0, 72.0, 20.0),
            (3, "PP-OCRv6", 221.0, 57.0, 100.0, 20.0),
        ];
        let mut boxes = HashMap::new();
        for (id, text, l, t, w, h) in specs {
            boxes.insert(
                id,
                LayoutBox {
                    id: id as u32,
                    text: text.into(),
                    left: l,
                    top: t,
                    right: l + w,
                    bottom: t + h,
                },
            );
        }
        let mut para_lines = HashMap::new();
        para_lines.insert(0, vec![0, 1, 2, 3]);
        (boxes, para_lines)
    }

    #[test]
    fn hit_test_and_marquee_intersection_handle_overlap_and_bounds() {
        let boxes = vec![
            text_box(0, 0, 0.1, 0.1, 0.5, 0.4),
            text_box(1, 0, 0.2, 0.2, 0.1, 0.1),
            text_box(2, 1, 0.7, 0.7, 0.2, 0.1),
        ];
        // 重叠区优先命中面积更小的框 1，外围仅命中框 0，空白处返回 None
        assert_eq!(hit_test_box(&boxes, 0.25, 0.25), Some(1));
        assert_eq!(hit_test_box(&boxes, 0.45, 0.35), Some(0));
        assert_eq!(hit_test_box(&boxes, 0.95, 0.95), None);

        // 反向拖拉矩形（右下 -> 左上）同样正确相交所有接触框
        assert_eq!(
            intersect_marquee_boxes(&boxes, [0.55, 0.45, 0.15, 0.15]),
            vec![0, 1]
        );
        assert_eq!(
            intersect_marquee_boxes(&boxes, [0.0, 0.0, 1.0, 1.0]),
            vec![0, 1, 2]
        );
    }

    #[test]
    fn ctrl_click_and_marquee_preserve_click_order_and_spatial_table_formatting() {
        let (layout_boxes, para_lines) = sample_layout_map();
        let mut state = SelectionState::default();
        // 初始隐式选中首段，首次 Ctrl+click 应仅从点击框起步，而非拖带隐式首段。
        state.set_initial_paragraph(0);
        assert!(!state.selection_explicit);
        assert!(state.click_box(Some(3), true, &layout_boxes, &para_lines));
        assert_eq!(
            state.selection,
            Some(Selection::Multi {
                lines: vec![3],
                order: SelectionOrder::ClickOrder
            })
        );
        // 仅选中 1 个框时不展示无意义的「Auto-layout」切换按钮，并使用单数文案。
        assert!(!is_click_order_action_active(state.selection.as_ref()));
        assert_eq!(
            selection_summary_text(state.selection.as_ref(), state.detected_format, true),
            "1 box · Click Order"
        );

        // 继续 Ctrl+click 0、2，严格保留 [3, 0, 2] 点击先后顺序；再次 Ctrl+click 0 则移除 0。
        assert!(state.click_box(Some(0), true, &layout_boxes, &para_lines));
        assert!(is_click_order_action_active(state.selection.as_ref()));
        assert!(state.click_box(Some(2), true, &layout_boxes, &para_lines));
        assert_eq!(state.ordered_ids, vec![3, 0, 2]);
        assert!(state.click_box(Some(0), true, &layout_boxes, &para_lines));
        assert_eq!(state.ordered_ids, vec![3, 2]);
        assert_eq!(state.formatted_text, "PP-OCRv6\n\nEngine");

        // 点击「Auto-layout」切回空间排序
        assert!(state.toggle_to_spatial(&layout_boxes));
        assert_eq!(state.ordered_ids, vec![2, 3]);
        assert!(!is_click_order_action_active(state.selection.as_ref()));

        // 单框空间选中同样显示单数文案
        assert!(state.finish_marquee(vec![1], false, &layout_boxes, &para_lines));
        assert_eq!(
            selection_summary_text(state.selection.as_ref(), state.detected_format, true),
            "1 box · Spatial · Single Line"
        );

        // 拖拉框选 4 个表格单元，自动排序并格式化为 Markdown 表格
        assert!(state.finish_marquee(vec![3, 1, 2, 0], false, &layout_boxes, &para_lines));
        assert_eq!(
            state.detected_format,
            Some(DetectedFormat::MarkdownTable { rows: 2, cols: 2 })
        );
        assert_eq!(
            state.formatted_text,
            "| Key | Value |\n| --- | --- |\n| Engine | PP-OCRv6 |"
        );

        // 不同选择顺序拥有独立的云端重译状态键
        let spatial_key = state.selection.clone().unwrap();
        let click_key = Selection::Multi {
            lines: vec![0, 1, 2, 3],
            order: SelectionOrder::ClickOrder,
        };
        assert_ne!(spatial_key, click_key);

        state.clear();
        assert_eq!(state.selection, None);
    }

    #[test]
    fn ctrl_paragraph_and_ctrl_marquee_accumulate_boxes_cleanly() {
        let (layout_boxes, mut para_lines) = sample_layout_map();
        para_lines.insert(0, vec![0, 1]);
        para_lines.insert(1, vec![2, 3]);

        let mut state = SelectionState::default();
        assert!(state.select_paragraph(1, true, &layout_boxes, &para_lines));
        assert_eq!(state.ordered_ids, vec![2, 3]);
        assert!(state.select_paragraph(0, true, &layout_boxes, &para_lines));
        assert_eq!(state.ordered_ids, vec![2, 3, 0, 1]);

        // 再 Ctrl+click 已全包含的段落 1，将其整段移出
        assert!(state.select_paragraph(1, true, &layout_boxes, &para_lines));
        assert_eq!(state.ordered_ids, vec![0, 1]);

        // Ctrl+框选补充 [2, 3]
        assert!(state.finish_marquee(vec![3, 2], true, &layout_boxes, &para_lines));
        assert_eq!(state.ordered_ids, vec![0, 1, 2, 3]);
    }
}
