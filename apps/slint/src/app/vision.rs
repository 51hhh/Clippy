use super::{clipboard, editor, post, settings, use_app, App, Event};
use crate::{
    locale::tr, ClippyTheme, CodeMarker, CodeMatch, FormulaWindow, ImageTextWindow, TextBox,
    TextParagraph,
};
use anyhow::{anyhow, Context, Result};
use clippy_capture::{
    editor::Editor,
    latex_preview::{
        inspect_latex_syntax, render_latex_preview_image_with_db, LatexPreviewFontDb,
        LatexSyntaxError,
    },
    png_io::encode_png,
};
use clippy_core::{clipboard::is_sensitive_text, config::AppConfig};
use clippy_platform::identity::DistributionChannel;
use clippy_storage::NewTranslation;
use clippy_translate::{
    direction::resolve_direction,
    recognize_formula_vision, secrets,
    service::{
        endpoint_allows_anonymous_auth, is_workers_dev_endpoint, parse_legacy_token_endpoint,
    },
    shutdown_offline_worker,
    types::{
        ProviderCredentials, ProviderOptions, TranslationError, TranslationProvider,
        TranslationRequest, TranslationResult,
    },
    FormulaVisionResult, TranslationService,
};
use clippy_vision::{
    code_detection, detect_visual_table_grids, extract_table_grid_with_image,
    find_ink_bearing_empty_cells, format_selection_with_visual_grids,
    group_document_with_visual_grids, merge_recovered_cells_with_image, offline_formula_from_ocr,
    preprocess_formula_image, relayout_structured_ocr_with_image, strip_latex_fences, wrap_latex,
    DetectedFormat, LatexWrap, LayoutBox, NativeOcr, SelectionOrder, StructuredOcr,
    VisualTableGrid,
};
use image::RgbaImage;
use slint::{
    winit_030::{
        winit::{event::WindowEvent, keyboard::ModifiersState},
        EventResult,
    },
    CloseRequestResponse, ComponentHandle, Model, ModelRc, Timer, TimerMode, VecModel,
};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, OnceLock,
    },
    thread,
    time::{Duration, Instant},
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
    HoverImage(f32, f32),
    HoverLeave,
    SelectCode(u64, i32),
    Copy(u64, Option<i32>),
    CopyTableMarkdown(u64),
    CopyTableTsv(u64),
    OpenFormula(u64),
    Translate,
    TranslateCloud,
    Translated(u64, Selection, String, Result<TranslationResult>),
    Status(u64, String),
    Close,
    FormulaReady(u64, Result<FormulaOutput>),
    FormulaEdited(u64, String),
    FormulaResetLatex(u64),
    FormulaCopyLatex(u64, i32),
    FormulaCopyImage(u64),
    FormulaPinPreview(u64),
    FormulaPinCreated(u64, Result<String>),
    FormulaRerunVision(u64),
    FormulaSelectModel(u64, String),
    FormulaChangeScale(u64, i32),
    FormulaStatus(u64, String),
    FormulaClose(u64),
}

pub(super) struct FormulaOutput {
    latex: String,
    engine_badge: String,
    preview: Option<RgbaImage>,
    fallback_notice: Option<String>,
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
    visual_tables: Vec<VisualTableGrid>,
}

impl SelectionState {
    fn set_visual_tables(&mut self, tables: Vec<VisualTableGrid>) {
        self.visual_tables = tables;
    }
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
        let formatted = format_selection_with_visual_grids(&selected, order, &self.visual_tables);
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
            let new_sorted = format_selection_with_visual_grids(
                &spatial_new,
                SelectionOrder::Spatial,
                &self.visual_tables,
            );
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

static LATEX_FONT_DB: OnceLock<Arc<LatexPreviewFontDb>> = OnceLock::new();

fn shared_latex_fontdb() -> Arc<LatexPreviewFontDb> {
    LATEX_FONT_DB
        .get_or_init(|| Arc::new(LatexPreviewFontDb::load()))
        .clone()
}

fn peek_latex_fontdb() -> Option<Arc<LatexPreviewFontDb>> {
    LATEX_FONT_DB.get().cloned()
}

pub(super) enum Recognition {
    Ocr(StructuredOcr, Vec<VisualTableGrid>),
    Codes(code_detection::CodeScanResponse),
}

#[derive(Default)]
pub(super) struct Vision {
    pub(super) native: Option<Arc<NativeOcr>>,
    serial: u64,
    recognition_running: bool,
    translation_running: bool,
    window: Option<View>,
    active_formula_id: Option<u64>,
    formula: Option<FormulaView>,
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

    pub(super) fn formula_finished(&mut self, id: u64) {
        if self.active_formula_id == Some(id) {
            self.active_formula_id = None;
        }
    }

    pub(super) fn has_active_work(&self) -> bool {
        self.window.is_some()
            || self.formula.is_some()
            || self.recognition_running
            || self.translation_running
            || self.active_formula_id.is_some()
    }

    pub(super) fn set_theme(&self, theme: i32) {
        if let Some(view) = &self.window {
            view.window.global::<ClippyTheme>().set_index(theme);
        }
        if let Some(formula) = &self.formula {
            formula.window.global::<ClippyTheme>().set_index(theme);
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
                view.window.set_has_any_translation(false);
                view.window.set_translated_source(Default::default());
                view.window.set_translated_text(Default::default());
                view.window
                    .set_translation_provider_label(Default::default());
                if view.window.get_active_tab() == 2 {
                    view.window.set_active_tab(0);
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
    source_image: Arc<RgbaImage>,
    table_markdown: Option<String>,
    table_tsv: Option<String>,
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
        self.window.set_has_table(false);
        self.window.set_table_document(ModelRc::default());
        self.window.set_has_any_translation(false);
        self.window.set_translated_source(Default::default());
        self.window.set_translated_text(Default::default());
        self.window
            .set_translation_provider_label(Default::default());
        self.window.set_editable_text(Default::default());
        self.window.set_has_selection(false);
        self.window.set_hovered_line(-1);
        self.window.set_active_tab(0);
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

const FORMULA_SCALE_STEPS: [(i32, f32); 4] = [(75, 20.0), (100, 28.0), (130, 36.0), (160, 44.0)];

struct FormulaView {
    id: u64,
    window: FormulaWindow,
    source_image: Arc<RgbaImage>,
    preview_image: Option<Arc<RgbaImage>>,
    original_latex: String,
    active_model_override: Option<String>,
    preview_scale_idx: usize,
    debounce_timer: Timer,
    pending_latex: Rc<RefCell<Option<String>>>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for FormulaView {
    fn drop(&mut self) {
        self.debounce_timer.stop();
        *self.pending_latex.borrow_mut() = None;
        self.cancelled.store(true, Ordering::Release);
        self.preview_image = None;
        self.window.set_preview_ready(false);
        self.window.set_source_image(slint::Image::default());
        self.window.set_preview_image(slint::Image::default());
        let _ = self.window.hide();
    }
}

fn normalize_cf_vision_model(raw: Option<&str>) -> String {
    let trimmed = raw.unwrap_or("").trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "" | "auto" | "glm" | "eco" | "sealion" | "gemma" | "fast" | "llama" | "llama70b"
        | "m2m100" => "gemma4".to_string(),
        "pro" => "qwen".to_string(),
        "eu" => "mistral".to_string(),
        "literary" | "quality" => "gemma4-deep".to_string(),
        "scout" | "vision" => "llama4-scout".to_string(),
        _ => trimmed.to_string(),
    }
}

fn format_syntax_diagnostics(latex: &str) -> (bool, String) {
    let diag = inspect_latex_syntax(latex);
    let issue = match diag.error {
        None => String::new(),
        Some(LatexSyntaxError::UnexpectedCloseBrace) => tr("Unexpected '}'").to_owned(),
        Some(LatexSyntaxError::UnclosedOpenBrace) => tr("Unclosed '{'").to_owned(),
        Some(LatexSyntaxError::UnmatchedRightDelim) => tr(r"Unmatched \right").to_owned(),
        Some(LatexSyntaxError::MissingRightDelim) => tr(r"Missing \right").to_owned(),
        Some(LatexSyntaxError::IncompleteBeginEnv) => tr(r"Incomplete \begin{...}").to_owned(),
        Some(LatexSyntaxError::UnexpectedEndEnv(env)) => {
            tr(r"Unexpected \end {0}").replace("{0}", &env)
        }
        Some(LatexSyntaxError::MismatchedEndEnv { expected, found }) => {
            tr(r"Expected \end {0}, found \end {1}")
                .replace("{0}", &expected)
                .replace("{1}", &found)
        }
        Some(LatexSyntaxError::UnclosedBeginEnv(env)) => {
            tr(r"Unclosed \begin {0}").replace("{0}", &env)
        }
    };
    (diag.valid, issue)
}

impl FormulaView {
    fn preview_font_px(&self) -> f32 {
        FORMULA_SCALE_STEPS
            .get(self.preview_scale_idx)
            .map_or(28.0, |(_, px)| *px)
    }

    fn open(id: u64, image: Arc<RgbaImage>, config: &AppConfig) -> Result<Self> {
        let window = FormulaWindow::new()?;
        let appearance = window.global::<ClippyTheme>();
        appearance.set_index(settings::theme_index(&config.theme));
        settings::connect_window_frame(&window, appearance);
        let vision_cfg = active_vision_service(config);
        let is_cf_gateway = vision_cfg.as_ref().is_some_and(|(ep, _)| {
            is_workers_dev_endpoint(ep) || parse_legacy_token_endpoint(ep).is_some()
        });
        let selected_model = vision_cfg
            .as_ref()
            .map(|(_, model)| {
                if is_cf_gateway {
                    normalize_cf_vision_model(model.as_deref())
                } else {
                    model.clone().unwrap_or_default()
                }
            })
            .unwrap_or_default();
        let stacked_default = image.width().saturating_mul(10) >= image.height().saturating_mul(14);

        window.set_source_image(editor::to_slint(&image));
        window.set_source_dimensions(format!("{} × {} px", image.width(), image.height()).into());
        window.set_stacked_layout(stacked_default);
        window.set_preview_ready(false);
        window.set_preview_scale(100);
        window.set_latex_dirty(false);
        window.set_syntax_valid(true);
        window.set_syntax_issue(Default::default());
        window.set_busy(true);
        window.set_has_vision_llm(vision_cfg.is_some());
        window.set_is_cf_gateway(is_cf_gateway);
        window.set_selected_vision_model(selected_model.into());
        window.set_status_danger(false);
        window.set_status(tr("Recognizing formula…").into());

        window.on_latex_edited(|text| {
            use_app(|app| {
                if let Some(id) = app.vision.formula.as_ref().map(|view| view.id) {
                    send(Message::FormulaEdited(id, text.to_string()));
                }
            });
        });
        window.on_reset_latex(|| {
            use_app(|app| {
                if let Some(id) = app.vision.formula.as_ref().map(|view| view.id) {
                    send(Message::FormulaResetLatex(id));
                }
            });
        });
        window.on_copy_latex(|wrap_mode| {
            use_app(|app| {
                if let Some(id) = app.vision.formula.as_ref().map(|view| view.id) {
                    send(Message::FormulaCopyLatex(id, wrap_mode));
                }
            });
        });
        window.on_copy_image(|| {
            use_app(|app| {
                if let Some(id) = app.vision.formula.as_ref().map(|view| view.id) {
                    send(Message::FormulaCopyImage(id));
                }
            });
        });
        window.on_pin_preview(|| {
            use_app(|app| {
                if let Some(id) = app.vision.formula.as_ref().map(|view| view.id) {
                    send(Message::FormulaPinPreview(id));
                }
            });
        });
        window.on_rerun_vision(|| {
            use_app(|app| {
                if let Some(id) = app.vision.formula.as_ref().map(|view| view.id) {
                    send(Message::FormulaRerunVision(id));
                }
            });
        });
        window.on_select_vision_model(|model| {
            use_app(|app| {
                if let Some(id) = app.vision.formula.as_ref().map(|view| view.id) {
                    send(Message::FormulaSelectModel(id, model.to_string()));
                }
            });
        });
        window.on_change_preview_scale(|delta| {
            use_app(|app| {
                if let Some(id) = app.vision.formula.as_ref().map(|view| view.id) {
                    send(Message::FormulaChangeScale(id, delta));
                }
            });
        });
        window.on_dismiss(|| {
            use_app(|app| {
                if let Some(id) = app.vision.formula.as_ref().map(|view| view.id) {
                    send(Message::FormulaClose(id));
                }
            });
        });
        window.window().on_close_requested(|| {
            use_app(|app| {
                if let Some(id) = app.vision.formula.as_ref().map(|view| view.id) {
                    send(Message::FormulaClose(id));
                }
            });
            CloseRequestResponse::KeepWindowShown
        });

        window.show()?;
        Ok(Self {
            id,
            window,
            source_image: image,
            preview_image: None,
            original_latex: String::new(),
            active_model_override: None,
            preview_scale_idx: 1,
            debounce_timer: Timer::default(),
            pending_latex: Rc::new(RefCell::new(None)),
            cancelled: Arc::new(AtomicBool::new(false)),
        })
    }

    fn apply_output(&mut self, output: FormulaOutput) {
        self.debounce_timer.stop();
        *self.pending_latex.borrow_mut() = None;
        self.original_latex = output.latex.clone();
        self.window.set_latex_source(output.latex.clone().into());
        self.window.set_latex_dirty(false);
        self.window.set_engine_badge(output.engine_badge.into());
        let (syntax_valid, syntax_issue) = format_syntax_diagnostics(&output.latex);
        self.window.set_syntax_valid(syntax_valid);
        self.window.set_syntax_issue(syntax_issue.into());

        if let Some(preview) = output.preview {
            let preview = Arc::new(preview);
            self.window.set_preview_image(editor::to_slint(&preview));
            self.window.set_preview_ready(true);
            self.preview_image = Some(preview);
        } else {
            self.preview_image = None;
            self.window.set_preview_image(slint::Image::default());
            self.window.set_preview_ready(false);
        }

        if let Some(notice) = output.fallback_notice {
            self.window.set_status_danger(true);
            self.window.set_status(
                format!(
                    "{}: {notice}",
                    tr("Vision failed, fell back to offline OCR")
                )
                .into(),
            );
        } else {
            self.window.set_status_danger(false);
            self.window.set_status(Default::default());
        }
    }

    fn update_syntax_state(&self, latex: &str) {
        self.window.set_latex_dirty(latex != self.original_latex);
        let (syntax_valid, syntax_issue) = format_syntax_diagnostics(latex);
        self.window.set_syntax_valid(syntax_valid);
        self.window.set_syntax_issue(syntax_issue.into());
    }

    fn render_live_preview_now(&mut self, latex: &str) {
        self.debounce_timer.stop();
        *self.pending_latex.borrow_mut() = None;
        self.update_syntax_state(latex);

        if latex.trim().is_empty() {
            self.preview_image = None;
            self.window.set_preview_image(slint::Image::default());
            self.window.set_preview_ready(false);
            self.window.set_status_danger(false);
            self.window.set_status(Default::default());
            return;
        }
        let Some(fontdb) = peek_latex_fontdb() else {
            self.window.set_status_danger(false);
            self.window.set_status(tr("Rendering preview…").into());
            return;
        };
        match render_latex_preview_image_with_db(latex, self.preview_font_px(), &fontdb) {
            Ok(preview) => {
                let preview = Arc::new(preview);
                self.window.set_preview_image(editor::to_slint(&preview));
                self.window.set_preview_ready(true);
                self.preview_image = Some(preview);
                self.window.set_status_danger(false);
                self.window.set_status(Default::default());
            }
            Err(error) => {
                self.preview_image = None;
                self.window.set_preview_image(slint::Image::default());
                self.window.set_preview_ready(false);
                self.window.set_status_danger(true);
                self.window.set_status(error.into());
            }
        }
    }

    fn schedule_debounced_preview(&mut self, latex: &str) {
        self.update_syntax_state(latex);
        if latex.trim().is_empty() {
            self.render_live_preview_now(latex);
            return;
        }
        *self.pending_latex.borrow_mut() = Some(latex.to_string());
        self.debounce_timer
            .start(TimerMode::SingleShot, Duration::from_millis(120), || {
                use_app(|app| {
                    if let Some(formula) = app.vision.formula.as_mut() {
                        formula.flush_pending_preview();
                    }
                });
            });
    }

    fn flush_pending_preview(&mut self) {
        let pending = self.pending_latex.borrow_mut().take();
        if let Some(latex) = pending {
            self.render_live_preview_now(&latex);
        }
    }
}

fn send(message: Message) {
    post(Event::Vision(message));
}

fn line_bounds(quad: &[[f64; 2]]) -> Option<[f64; 4]> {
    if quad.len() != 4 {
        return None;
    }
    let bounds = quad.iter().fold(
        [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ],
        |[left, top, right, bottom], [x, y]| {
            [left.min(*x), top.min(*y), right.max(*x), bottom.max(*y)]
        },
    );
    Some([
        bounds[0],
        bounds[1],
        bounds[2].max(bounds[0] + 1.0),
        bounds[3].max(bounds[1] + 1.0),
    ])
}

fn ocr_layout_boxes(ocr: &StructuredOcr) -> Vec<LayoutBox> {
    ocr.lines
        .iter()
        .filter(|line| line.accepted)
        .filter_map(|line| {
            let [left, top, right, bottom] = line_bounds(&line.quad)?;
            Some(LayoutBox {
                id: line.id,
                text: line.text.clone(),
                left,
                top,
                right,
                bottom,
            })
        })
        .collect()
}

#[cfg(test)]
fn extract_table_exports(boxes: &[LayoutBox]) -> (Option<String>, Option<String>) {
    extract_table_exports_from_blocks(&group_document_with_visual_grids(boxes, &[]))
}

fn extract_table_exports_from_blocks(
    blocks: &[clippy_vision::FormattedBlock],
) -> (Option<String>, Option<String>) {
    let (md_parts, tsv_parts): (Vec<String>, Vec<String>) = blocks
        .iter()
        .filter_map(|block| {
            block
                .table_tsv
                .as_deref()
                .map(|tsv| (block.text.clone(), tsv.to_string()))
        })
        .unzip();
    let md = (!md_parts.is_empty()).then(|| md_parts.join("\n\n"));
    let tsv = (!tsv_parts.is_empty()).then(|| tsv_parts.join("\n\n"));
    (md, tsv)
}

impl View {
    fn open(id: u64, image: Arc<RgbaImage>, config: &AppConfig, mode: Mode) -> Result<Self> {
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
        window.set_picture(editor::to_slint(&image));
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
        window.on_hover_image(|x, y| send(Message::HoverImage(x, y)));
        window.on_hover_leave(|| send(Message::HoverLeave));
        window.on_select_code(move |code| send(Message::SelectCode(id, code)));
        window.on_copy_code(move |code| send(Message::Copy(id, Some(code))));
        window.on_copy_result(move || send(Message::Copy(id, None)));
        window.on_copy_table_markdown(move || send(Message::CopyTableMarkdown(id)));
        window.on_copy_table_tsv(move || send(Message::CopyTableTsv(id)));
        window.on_open_formula(move || send(Message::OpenFormula(id)));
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
            source_image: image,
            table_markdown: None,
            table_tsv: None,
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

    fn effective_translation_selection(&self) -> Option<Selection> {
        if self.selection.selection_explicit || self.paragraphs.len() <= 1 {
            self.selection()
        } else if !self.boxes.is_empty() {
            Some(Selection::Multi {
                lines: self.boxes.iter().map(|b| b.line).collect(),
                order: SelectionOrder::Spatial,
            })
        } else {
            None
        }
    }

    fn sync_cloud_retranslate(&self, has_cloud: bool) {
        let can_cloud = has_cloud
            && self
                .effective_translation_selection()
                .is_some_and(|selection| {
                    self.translated_providers.get(&selection)
                        == Some(&TranslationProvider::LocalOffline)
                });
        self.window.set_can_cloud_retranslate(can_cloud);
    }

    fn display(&mut self, result: Recognition) {
        match result {
            Recognition::Codes(result) => self.display_codes(result),
            Recognition::Ocr(result, visual_tables) => self.layout(result, visual_tables),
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

    fn layout(&mut self, mut result: StructuredOcr, visual_tables: Vec<VisualTableGrid>) {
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

        let mut all_boxes: Vec<LayoutBox> = self.layout_boxes.values().cloned().collect();
        all_boxes.sort_by_key(|b| b.id);
        self.selection.set_visual_tables(visual_tables);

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
            let formatted = format_selection_with_visual_grids(
                &para_boxes,
                SelectionOrder::Spatial,
                &self.selection.visual_tables,
            );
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

        let doc_blocks =
            group_document_with_visual_grids(&all_boxes, &self.selection.visual_tables);
        let (table_markdown, table_tsv) = extract_table_exports_from_blocks(&doc_blocks);
        let table_doc = table_markdown
            .as_deref()
            .and_then(super::preview_document::markdown)
            .map(super::preview_document::Document::into_model)
            .unwrap_or_default();
        self.table_markdown = table_markdown;
        self.table_tsv = table_tsv;
        let has_table = self.table_tsv.is_some();
        self.window.set_has_table(has_table);
        self.window.set_table_document(table_doc);

        let table_badge = doc_blocks
            .into_iter()
            .find_map(|block| match block.format {
                DetectedFormat::MarkdownTable { rows, cols } => Some(crate::locale::message(
                    "Table ({0}×{1})",
                    &[&rows.to_string(), &cols.to_string()],
                )),
                _ => None,
            })
            .unwrap_or_default();
        self.window.set_status(table_badge.into());

        self.window.set_original(result.text.into());
        self.window.set_active_tab(if has_table { 1 } else { 0 });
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

        let original = self.window.get_original();
        let selected_source = if self.selection.selection_explicit {
            self.selection
                .selection
                .as_ref()
                .and_then(|sel| self.selection_source_text(sel))
        } else {
            None
        };
        let shown = editable_source_text(
            self.selection.selection_explicit,
            selected_source,
            original.as_str(),
        );
        self.window.set_editable_text(shown.into());
        self.window
            .set_has_selection(self.selection.selection_explicit);
        if self.selection.selection_explicit && self.window.get_active_tab() == 1 {
            self.window.set_active_tab(0);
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
                    Some(
                        format_selection_with_visual_grids(
                            &selected,
                            *order,
                            &self.selection.visual_tables,
                        )
                        .text,
                    )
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
        if self.effective_translation_selection().as_ref() == Some(&selection) {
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
            let new_view = View::open(id, image.clone(), config, mode)?;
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
                        Mode::Recognize => recognize_with_table_recovery(image, native, cancelled)
                            .map(|(ocr, visual_tables)| Recognition::Ocr(ocr, visual_tables)),
                    };
                    send(Message::Recognized(id, result));
                })?;
            vision.window = Some(new_view);
            Ok(())
        })
    }

    pub(super) fn recognize_formula(&mut self, image: Arc<RgbaImage>) -> Result<()> {
        anyhow::ensure!(
            self.vision.active_formula_id.is_none(),
            "{}",
            tr("A formula is already being recognized")
        );
        self.vision.serial += 1;
        let id = self.vision.serial;
        let formula_view = FormulaView::open(id, image.clone(), &self.config)?;
        self.spawn_formula_worker(
            id,
            image,
            FormulaTaskParams {
                native: self.vision.native_engine(),
                vision_cfg: active_vision_service(&self.config),
                namespace: super::settings::namespace(self.identity),
                force_vision: false,
                ocr_enabled: self.config.ocr_enabled,
                preview_font_px: formula_view.preview_font_px(),
                cancelled: formula_view.cancelled.clone(),
            },
        )?;
        self.vision.formula = Some(formula_view);
        self.vision.active_formula_id = Some(id);
        Ok(())
    }

    fn formula_task_params(
        &self,
        model_override: Option<String>,
        force_vision: bool,
        preview_font_px: f32,
        cancelled: Arc<AtomicBool>,
    ) -> FormulaTaskParams {
        let vision_cfg = active_vision_service(&self.config)
            .map(|(endpoint, default_model)| (endpoint, model_override.or(default_model)));
        FormulaTaskParams {
            native: self.vision.native_engine(),
            vision_cfg,
            namespace: super::settings::namespace(self.identity),
            force_vision,
            ocr_enabled: self.config.ocr_enabled,
            preview_font_px,
            cancelled,
        }
    }

    fn spawn_formula_worker(
        &self,
        id: u64,
        image: Arc<RgbaImage>,
        params: FormulaTaskParams,
    ) -> Result<()> {
        thread::Builder::new()
            .name("clippy-formula-analysis".into())
            .spawn(move || {
                let result = run_formula_recognition(image, params);
                send(Message::FormulaReady(id, result));
            })?;
        Ok(())
    }

    pub(super) fn vision_message(&mut self, message: Message) {
        let is_formula_msg = matches!(
            message,
            Message::FormulaReady(..)
                | Message::FormulaEdited(..)
                | Message::FormulaResetLatex(..)
                | Message::FormulaCopyLatex(..)
                | Message::FormulaCopyImage(..)
                | Message::FormulaPinPreview(..)
                | Message::FormulaPinCreated(..)
                | Message::FormulaRerunVision(..)
                | Message::FormulaSelectModel(..)
                | Message::FormulaChangeScale(..)
                | Message::FormulaStatus(..)
                | Message::FormulaClose(..)
        );
        if let Err(error) = self.handle_vision(message) {
            if is_formula_msg {
                if let Some(formula) = self.vision.formula.as_ref() {
                    formula.window.set_busy(false);
                    formula.window.set_status_danger(true);
                    formula.window.set_status(error.to_string().into());
                }
            } else if let Some(view) = self.vision.window.as_ref() {
                if view.window.get_active_tab() == 2 && !view.window.get_has_any_translation() {
                    view.window.set_active_tab(0);
                }
                view.window.set_status(error.to_string().into());
            }
        }
    }

    fn handle_vision(&mut self, message: Message) -> Result<()> {
        match &message {
            Message::Recognized(..) => self.vision.recognition_finished(),
            Message::Translated(..) => self.vision.translation_running = false,
            Message::FormulaReady(id, ..) => self.vision.formula_finished(*id),
            _ => {}
        }

        match message {
            Message::FormulaClose(id) => {
                if self
                    .vision
                    .formula
                    .as_ref()
                    .is_some_and(|view| view.id == id)
                {
                    self.vision.formula.take();
                    self.vision.formula_finished(id);
                    self.schedule_idle_reclaim();
                }
                Ok(())
            }
            Message::FormulaStatus(id, status) => {
                if let Some(formula) = self.vision.formula.as_ref().filter(|v| v.id == id) {
                    formula.window.set_status_danger(false);
                    formula.window.set_status(status.into());
                }
                Ok(())
            }
            Message::FormulaReady(id, result) => {
                if let Some(formula) = self.vision.formula.as_mut().filter(|v| v.id == id) {
                    formula.window.set_busy(false);
                    formula.apply_output(result?);
                    crate::memory::reclaim_unused();
                }
                Ok(())
            }
            Message::FormulaEdited(id, latex) => {
                if let Some(formula) = self.vision.formula.as_mut().filter(|v| v.id == id) {
                    formula.schedule_debounced_preview(&latex);
                }
                Ok(())
            }
            Message::FormulaResetLatex(id) => {
                if let Some(formula) = self.vision.formula.as_mut().filter(|v| v.id == id) {
                    let orig = formula.original_latex.clone();
                    formula.window.set_latex_source(orig.clone().into());
                    formula.render_live_preview_now(&orig);
                }
                Ok(())
            }
            Message::FormulaChangeScale(id, delta) => {
                if let Some(formula) = self.vision.formula.as_mut().filter(|v| v.id == id) {
                    let next_idx = if delta == 0 {
                        1
                    } else if delta < 0 {
                        formula.preview_scale_idx.saturating_sub(1)
                    } else {
                        (formula.preview_scale_idx + 1).min(FORMULA_SCALE_STEPS.len() - 1)
                    };
                    if next_idx != formula.preview_scale_idx {
                        formula.preview_scale_idx = next_idx;
                        formula
                            .window
                            .set_preview_scale(FORMULA_SCALE_STEPS[next_idx].0);
                        let latex = formula.window.get_latex_source().to_string();
                        if !latex.trim().is_empty() {
                            formula.render_live_preview_now(&latex);
                        }
                    }
                }
                Ok(())
            }
            Message::FormulaCopyLatex(id, wrap_mode) => {
                if let Some(formula) = self.vision.formula.as_ref().filter(|v| v.id == id) {
                    let mode = match wrap_mode {
                        1 => LatexWrap::InlineDollar,
                        2 => LatexWrap::DisplayDollar,
                        3 => LatexWrap::DisplayBracket,
                        _ => LatexWrap::Raw,
                    };
                    let formatted = wrap_latex(formula.window.get_latex_source().as_str(), mode);
                    self.clipboard.submit(clipboard::Request::WriteText {
                        text: formatted,
                        finish: Box::new(move |result| {
                            send(Message::FormulaStatus(
                                id,
                                result
                                    .map(|()| tr("Copied to clipboard").to_owned())
                                    .unwrap_or_else(|error| error.to_string()),
                            ))
                        }),
                    })?;
                }
                Ok(())
            }
            Message::FormulaCopyImage(id) => {
                if let Some(formula) = self.vision.formula.as_ref().filter(|v| v.id == id) {
                    let image = formula
                        .preview_image
                        .clone()
                        .context(tr("Formula preview unavailable").to_owned())?;
                    self.clipboard.submit(clipboard::Request::WriteImage {
                        image,
                        finish: Box::new(move |result| {
                            send(Message::FormulaStatus(
                                id,
                                result
                                    .map(|()| tr("Copied image").to_owned())
                                    .unwrap_or_else(|error| error.to_string()),
                            ))
                        }),
                    })?;
                }
                Ok(())
            }
            Message::FormulaPinPreview(id) => {
                if let Some(formula) = self.vision.formula.as_ref().filter(|v| v.id == id) {
                    let image = formula
                        .preview_image
                        .clone()
                        .context(tr("Formula preview unavailable").to_owned())?;
                    self.pins.create(
                        super::pins::PinRequest::Formula(id),
                        Editor::new(image.clone()).snapshot(),
                        image,
                        self.storage.client(),
                    )?;
                    formula.window.set_status_danger(false);
                    formula
                        .window
                        .set_status(tr("Adding to the pinned workspace…").into());
                }
                Ok(())
            }
            Message::FormulaPinCreated(id, result) => {
                if let Some(formula) = self.vision.formula.as_ref().filter(|v| v.id == id) {
                    match result {
                        Ok(msg) => {
                            formula.window.set_status_danger(false);
                            formula.window.set_status(tr(&msg).into());
                        }
                        Err(error) => {
                            formula.window.set_status_danger(true);
                            formula.window.set_status(error.to_string().into());
                        }
                    }
                }
                Ok(())
            }
            Message::FormulaRerunVision(id) => {
                if self.vision.active_formula_id.is_some() {
                    return Ok(());
                }
                let (new_id, image, cancelled, model_override, preview_font_px) = {
                    let Some(formula) = self.vision.formula.as_mut().filter(|v| v.id == id) else {
                        return Ok(());
                    };
                    self.vision.serial += 1;
                    let new_id = self.vision.serial;
                    formula.id = new_id;
                    formula.cancelled.store(true, Ordering::Release);
                    let cancelled = Arc::new(AtomicBool::new(false));
                    formula.cancelled = cancelled.clone();
                    formula.window.set_busy(true);
                    formula.window.set_status_danger(false);
                    let status_text = formula
                        .active_model_override
                        .as_deref()
                        .map(|m| tr("Recognizing with {0}…").replace("{0}", m))
                        .unwrap_or_else(|| tr("Re-running with Vision model…").to_owned());
                    formula.window.set_status(status_text.into());
                    (
                        new_id,
                        formula.source_image.clone(),
                        cancelled,
                        formula.active_model_override.clone(),
                        formula.preview_font_px(),
                    )
                };
                let params =
                    self.formula_task_params(model_override, true, preview_font_px, cancelled);
                self.spawn_formula_worker(new_id, image, params)?;
                self.vision.active_formula_id = Some(new_id);
                Ok(())
            }
            Message::FormulaSelectModel(id, model) => {
                if self.vision.active_formula_id.is_some() {
                    return Ok(());
                }
                let (new_id, selected_model, image, cancelled, preview_font_px) = {
                    let Some(formula) = self.vision.formula.as_mut().filter(|v| v.id == id) else {
                        return Ok(());
                    };
                    let selected_model = if formula.window.get_is_cf_gateway() {
                        normalize_cf_vision_model(Some(&model))
                    } else {
                        model.trim().to_string()
                    };
                    self.vision.serial += 1;
                    let new_id = self.vision.serial;
                    formula.id = new_id;
                    formula.active_model_override = Some(selected_model.clone());
                    formula.cancelled.store(true, Ordering::Release);
                    let cancelled = Arc::new(AtomicBool::new(false));
                    formula.cancelled = cancelled.clone();
                    formula
                        .window
                        .set_selected_vision_model(selected_model.clone().into());
                    formula.window.set_busy(true);
                    formula.window.set_status_danger(false);
                    formula.window.set_status(
                        tr("Recognizing with {0}…")
                            .replace("{0}", &selected_model)
                            .into(),
                    );
                    (
                        new_id,
                        selected_model,
                        formula.source_image.clone(),
                        cancelled,
                        formula.preview_font_px(),
                    )
                };
                let params = self.formula_task_params(
                    Some(selected_model),
                    true,
                    preview_font_px,
                    cancelled,
                );
                self.spawn_formula_worker(new_id, image, params)?;
                self.vision.active_formula_id = Some(new_id);
                Ok(())
            }
            other => self.handle_ocr_view_message(other),
        }
    }

    fn handle_ocr_view_message(&mut self, message: Message) -> Result<()> {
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
            Message::HoverImage(x, y) => {
                let hovered = hit_test_box(&view.boxes, x, y).unwrap_or(-1);
                if view.window.get_hovered_line() != hovered {
                    view.window.set_hovered_line(hovered);
                }
            }
            Message::HoverLeave => {
                if view.window.get_hovered_line() != -1 {
                    view.window.set_hovered_line(-1);
                }
            }
            Message::SelectCode(id, code) if view.id == id => {
                view.select_code(code);
            }
            Message::Copy(id, code) if view.id == id => {
                let text = match code {
                    Some(code) => view.select_code(code),
                    None if view.window.get_scan_mode() => view.window.get_original(),
                    None if view.window.get_active_tab() == 2
                        && !view.window.get_translated_text().is_empty() =>
                    {
                        view.window.get_translated_text()
                    }
                    None => {
                        let edited = view.window.get_editable_text();
                        if edited.is_empty() {
                            view.window.get_original()
                        } else {
                            edited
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
            Message::CopyTableMarkdown(id) if view.id == id => {
                if let Some(md) = &view.table_markdown {
                    let text = md.clone();
                    self.clipboard.submit(clipboard::Request::WriteText {
                        text,
                        finish: Box::new(move |result| {
                            send(Message::Status(
                                id,
                                result
                                    .map(|()| tr("Copied Markdown table").to_owned())
                                    .unwrap_or_else(|error| error.to_string()),
                            ))
                        }),
                    })?;
                }
            }
            Message::CopyTableTsv(id) if view.id == id => {
                if let Some(tsv) = &view.table_tsv {
                    let text = tsv.clone();
                    self.clipboard.submit(clipboard::Request::WriteText {
                        text,
                        finish: Box::new(move |result| {
                            send(Message::Status(
                                id,
                                result
                                    .map(|()| tr("Copied TSV table").to_owned())
                                    .unwrap_or_else(|error| error.to_string()),
                            ))
                        }),
                    })?;
                }
            }
            Message::OpenFormula(id) if view.id == id => {
                let image = view.source_image.clone();
                self.recognize_formula(image)?;
            }
            Message::Translate | Message::TranslateCloud if !self.vision.translation_running => {
                let selection = view
                    .effective_translation_selection()
                    .context(tr("Select a line, paragraph, or region").to_owned())?;
                let edited = view.window.get_editable_text().to_string();
                let text = if !edited.trim().is_empty() {
                    edited
                } else {
                    view.selection_source_text(&selection)
                        .context(tr("Select a line, paragraph, or region").to_owned())?
                };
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
                let provider_label = translation_provider_label(result.provider, &self.config);
                view.window.set_has_any_translation(true);
                view.window.set_translated_source(source.clone().into());
                view.window
                    .set_translated_text(result.translated_text.clone().into());
                view.window
                    .set_translation_provider_label(provider_label.clone().into());
                view.window.set_active_tab(2);
                let status = if result.provider == TranslationProvider::LocalOffline && has_cloud {
                    crate::locale::message(
                        "Translated {0} (Local) · Click again for Cloud",
                        &[&selection_name],
                    )
                } else {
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
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    recognize_with_runtime(image, native, cancelled, &runtime)
}

fn recognize_with_runtime(
    image: Arc<RgbaImage>,
    native: Option<Arc<NativeOcr>>,
    cancelled: Arc<AtomicBool>,
    runtime: &tokio::runtime::Runtime,
) -> Result<StructuredOcr> {
    if cancelled.load(Ordering::Acquire) {
        anyhow::bail!(tr("OCR cancelled").to_owned());
    }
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
            } else if is_workers_dev_endpoint(&service.endpoint)
                || parse_legacy_token_endpoint(&service.endpoint).is_some()
            {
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

fn editable_source_text(
    selection_explicit: bool,
    selected_source: Option<String>,
    original: &str,
) -> String {
    if !selection_explicit {
        original.to_string()
    } else {
        selected_source.unwrap_or_else(|| original.to_string())
    }
}

fn recognize_with_table_recovery(
    image: Arc<RgbaImage>,
    native: Option<Arc<NativeOcr>>,
    cancelled: Arc<AtomicBool>,
) -> Result<(StructuredOcr, Vec<VisualTableGrid>)> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut ocr =
        recognize_with_runtime(image.clone(), native.clone(), cancelled.clone(), &runtime)?;
    let boxes = ocr_layout_boxes(&ocr);
    if let Some(grid) = extract_table_grid_with_image(&image, &boxes) {
        let empty_cells = find_ink_bearing_empty_cells(&image, &grid, &boxes, 16);
        let mut recovered = Vec::with_capacity(empty_cells.len());
        for cell in empty_cells {
            if cancelled.load(Ordering::Acquire) {
                break;
            }
            let [x0, y0, x1, y1] = cell.rect;
            let w = x1.saturating_sub(x0);
            let h = y1.saturating_sub(y0);
            if w == 0 || h == 0 {
                continue;
            }
            let crop = Arc::new(image::imageops::crop_imm(&*image, x0, y0, w, h).to_image());
            if let Ok(cell_ocr) =
                recognize_with_runtime(crop, native.clone(), cancelled.clone(), &runtime)
            {
                let text = cell_ocr
                    .lines
                    .into_iter()
                    .filter(|line| line.accepted)
                    .map(|line| line.text.trim().to_string())
                    .filter(|line| !line.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                if !text.is_empty() {
                    recovered.push((cell, text));
                }
            }
        }
        if !recovered.is_empty() {
            merge_recovered_cells_with_image(&mut ocr, recovered, Some(&image));
        } else if ocr.pipeline.id != clippy_vision::NATIVE_OCR_ENGINE_ID {
            relayout_structured_ocr_with_image(Some(&image), &mut ocr);
        }
    } else if ocr.pipeline.id != clippy_vision::NATIVE_OCR_ENGINE_ID {
        relayout_structured_ocr_with_image(Some(&image), &mut ocr);
    }
    let mut final_boxes = ocr_layout_boxes(&ocr);
    final_boxes.sort_by_key(|b| b.id);
    let visual_tables = detect_visual_table_grids(&image, &final_boxes);
    Ok((ocr, visual_tables))
}

fn active_vision_service(config: &AppConfig) -> Option<(String, Option<String>)> {
    config
        .translation_services
        .iter()
        .find(|service| {
            service.enabled
                && service.provider == TranslationProvider::OpenAiCompatible.as_str()
                && !service.endpoint.trim().is_empty()
        })
        .map(|service| {
            let trimmed_ep = service.endpoint.trim().to_string();
            let trimmed = service.model.trim();
            let model = if !trimmed.is_empty() {
                Some(trimmed.to_string())
            } else if is_workers_dev_endpoint(&trimmed_ep)
                || parse_legacy_token_endpoint(&trimmed_ep).is_some()
            {
                Some("gemma4".to_string())
            } else {
                None
            };
            (trimmed_ep, model)
        })
}

struct FormulaTaskParams {
    native: Option<Arc<NativeOcr>>,
    vision_cfg: Option<(String, Option<String>)>,
    namespace: String,
    force_vision: bool,
    ocr_enabled: bool,
    preview_font_px: f32,
    cancelled: Arc<AtomicBool>,
}

fn format_vision_model_badge(
    vision_res: &FormulaVisionResult,
    requested_model: Option<String>,
) -> String {
    let base_label = vision_res
        .alias
        .clone()
        .or_else(|| vision_res.model.clone())
        .or(requested_model)
        .unwrap_or_else(|| tr("Vision LLM").to_string());
    let mut tags = Vec::new();
    if vision_res.vision_rerouted {
        tags.push(tr("rerouted"));
    }
    if vision_res.fallback_used {
        tags.push(tr("fallback"));
    }
    if tags.is_empty() {
        base_label
    } else {
        format!("{base_label} ({})", tags.join(", "))
    }
}

fn run_formula_recognition(
    image: Arc<RgbaImage>,
    params: FormulaTaskParams,
) -> Result<FormulaOutput> {
    if params.cancelled.load(Ordering::Acquire) {
        anyhow::bail!(tr("OCR cancelled").to_owned());
    }

    let started = Instant::now();
    let mut fallback_notice: Option<String> = None;
    let prepared = preprocess_formula_image(&image);
    if let Some((endpoint, model)) = params.vision_cfg {
        let creds = match secrets::get_credentials_in(
            &params.namespace,
            TranslationProvider::OpenAiCompatible,
        ) {
            Ok(creds) => Ok(creds),
            Err(TranslationError::KeyringUnavailable)
                if endpoint_allows_anonymous_auth(&endpoint) =>
            {
                Ok(ProviderCredentials::default())
            }
            Err(error) => Err(error),
        };
        match creds {
            Ok(credentials) => {
                let png = encode_png(prepared.as_raw(), prepared.width(), prepared.height())?;
                match recognize_formula_vision(&endpoint, model.as_deref(), &png, &credentials) {
                    Ok(vision_res) => {
                        let latex = strip_latex_fences(&vision_res.latex);
                        let preview = (!latex.is_empty())
                            .then(|| {
                                let fontdb = shared_latex_fontdb();
                                render_latex_preview_image_with_db(
                                    &latex,
                                    params.preview_font_px,
                                    &fontdb,
                                )
                                .ok()
                            })
                            .flatten();
                        let model_label = format_vision_model_badge(&vision_res, model);
                        let engine_badge =
                            format!("{model_label} · {:.1}s", started.elapsed().as_secs_f32());
                        return Ok(FormulaOutput {
                            latex,
                            engine_badge,
                            preview,
                            fallback_notice: None,
                        });
                    }
                    Err(error) if params.force_vision => return Err(anyhow::Error::new(error)),
                    Err(error) => {
                        fallback_notice = Some(error.to_string());
                    }
                }
            }
            Err(error) if params.force_vision => return Err(anyhow::Error::new(error)),
            Err(error) => {
                fallback_notice = Some(error.to_string());
            }
        }
    } else if params.force_vision {
        anyhow::bail!(tr(
            "Configure and enable OpenAI-compatible in Settings to use Vision formula recognition"
        )
        .to_owned());
    }

    anyhow::ensure!(
        params.ocr_enabled,
        "{}",
        tr("OCR is disabled in Settings").to_owned()
    );
    let ocr = recognize(Arc::new(prepared), params.native, params.cancelled)?;
    let latex = offline_formula_from_ocr(&ocr);
    let preview = (!latex.is_empty())
        .then(|| {
            let fontdb = shared_latex_fontdb();
            render_latex_preview_image_with_db(&latex, params.preview_font_px, &fontdb).ok()
        })
        .flatten();
    let engine_badge = format!(
        "{} · {:.1}s",
        tr("Offline OCR"),
        started.elapsed().as_secs_f32()
    );
    Ok(FormulaOutput {
        latex,
        engine_badge,
        preview,
        fallback_notice,
    })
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
        assert_eq!(
            credentials_for_request(&embedded_token_req, || {
                Err(TranslationError::KeyringUnavailable)
            })
            .err(),
            Some(TranslationError::KeyringUnavailable)
        );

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

    #[test]
    fn table_export_extracts_markdown_and_tsv_without_prose_pollution() {
        let (layout_boxes, _) = sample_layout_map();
        let mut all_boxes: Vec<LayoutBox> = layout_boxes.into_values().collect();
        all_boxes.sort_by_key(|b| b.id);
        let (md, tsv) = extract_table_exports(&all_boxes);
        assert_eq!(
            md.as_deref(),
            Some("| Key | Value |\n| --- | --- |\n| Engine | PP-OCRv6 |")
        );
        assert_eq!(tsv.as_deref(), Some("Key\tValue\nEngine\tPP-OCRv6"));
    }

    #[test]
    fn formula_model_alias_normalization_and_syntax_formatting_work() {
        assert_eq!(normalize_cf_vision_model(None), "gemma4");
        assert_eq!(normalize_cf_vision_model(Some("auto")), "gemma4");
        assert_eq!(normalize_cf_vision_model(Some("glm")), "gemma4");
        assert_eq!(normalize_cf_vision_model(Some("eco")), "gemma4");
        assert_eq!(normalize_cf_vision_model(Some("sealion")), "gemma4");
        assert_eq!(normalize_cf_vision_model(Some("gemma")), "gemma4");
        assert_eq!(normalize_cf_vision_model(Some("fast")), "gemma4");
        assert_eq!(normalize_cf_vision_model(Some("llama")), "gemma4");
        assert_eq!(normalize_cf_vision_model(Some("llama70b")), "gemma4");
        assert_eq!(normalize_cf_vision_model(Some("m2m100")), "gemma4");
        assert_eq!(normalize_cf_vision_model(Some("scout")), "llama4-scout");
        assert_eq!(normalize_cf_vision_model(Some("vision")), "llama4-scout");
        assert_eq!(normalize_cf_vision_model(Some("pro")), "qwen");
        assert_eq!(normalize_cf_vision_model(Some("eu")), "mistral");
        assert_eq!(normalize_cf_vision_model(Some("literary")), "gemma4-deep");
        assert_eq!(normalize_cf_vision_model(Some("quality")), "gemma4-deep");
        assert_eq!(normalize_cf_vision_model(Some("gpt-4o")), "gpt-4o");

        let (ok, ok_msg) = format_syntax_diagnostics(r"\frac{1}{2}");
        assert!(ok && ok_msg.is_empty());

        let (bad_brace, brace_msg) = format_syntax_diagnostics(r"\frac{1}{2");
        assert!(!bad_brace && !brace_msg.is_empty());

        let (bad_env, env_msg) = format_syntax_diagnostics(r"\begin{aligned} a \end{cases}");
        assert!(!bad_env);
        assert!(env_msg.contains("aligned") && env_msg.contains("cases"));
    }

    #[test]
    fn editable_source_text_never_leaks_translated_text_into_source_editor() {
        assert_eq!(
            editable_source_text(false, Some("ignored".into()), "Original full OCR"),
            "Original full OCR"
        );
        assert_eq!(
            editable_source_text(true, Some("Line source text".into()), "Original full OCR"),
            "Line source text"
        );
        assert_eq!(
            editable_source_text(true, None, "Original full OCR"),
            "Original full OCR"
        );
    }
}
