use super::{
    clipboard, post, preview, preview_document, raise_existing_window, settings, tools, App, Event,
};
use crate::{
    locale::{message, tr},
    truncate_preview, ClippyTheme, CodecOpItem, CodecWindow,
};
use anyhow::Result;
use clippy_core::{
    clipboard::MAX_CLIPBOARD_TEXT_BYTES,
    codec::{smart_suggest, CodecOp},
    models::ClipItem,
};
use slint::{CloseRequestResponse, ComponentHandle, Model, ModelRc, VecModel};

const AUTO_EVAL_LIMIT: usize = 100 * 1024;
const SYNC_EVAL_LIMIT: usize = 16 * 1024;

struct DocState {
    serial: u64,
    eval_generation: u64,
    clip_id: Option<i64>,
    op_index: i32,
    category: i32,
    filter: String,
    source: String,
    result: String,
    has_error: bool,
}

impl Default for DocState {
    fn default() -> Self {
        Self {
            serial: 0,
            eval_generation: 0,
            clip_id: None,
            op_index: codec_index(CodecOp::Base64Encode),
            category: 0,
            filter: String::new(),
            source: String::new(),
            result: String::new(),
            has_error: false,
        }
    }
}

#[derive(Default)]
pub(super) struct CodecState {
    window: Option<CodecWindow>,
    doc: DocState,
}

pub(super) enum Message {
    Toggle,
    Dismiss,
    PreloadReady(u64, Result<ClipItem>),
    SelectOp(i32),
    FilterChanged(String),
    CategoryChanged(i32),
    SourceChanged(String),
    Run(i32, String),
    Evaluated(u64, u64, Result<tools::TextOutput>),
    CopyText(String),
    Copied(u64, Result<()>),
    OpenFullTools,
}

fn send(message: Message) {
    post(Event::Codec(message));
}

impl CodecState {
    pub(super) fn is_open(&self) -> bool {
        self.window.is_some()
    }

    pub(super) fn set_theme(&self, theme: i32) {
        if let Some(window) = &self.window {
            window.global::<ClippyTheme>().set_index(theme);
        }
    }

    pub(super) fn refresh_language(&mut self) {
        let Some(window) = self.window.as_ref() else {
            return;
        };
        window.set_source_meta(source_meta_text(&self.doc.source).into());
        sync_filtered_ops(&self.doc, window);
        sync_selected_op(&self.doc, window);
        sync_hints(&self.doc, window);
        if self.doc.source.is_empty() {
            window.set_note(Default::default());
        } else if self.doc.source.len() <= AUTO_EVAL_LIMIT
            || !self.doc.result.is_empty()
            || self.doc.has_error
        {
            evaluate(&mut self.doc, window);
        } else {
            window.set_note(tr("Large input — press Run or Ctrl+Enter.").into());
        }
    }

    pub(super) fn close(&mut self) {
        self.doc.serial += 1;
        self.doc.clip_id = None;
        self.doc.op_index = codec_index(CodecOp::Base64Encode);
        self.doc.source.clear();
        self.doc.result.clear();
        self.doc.has_error = false;
        if let Some(window) = self.window.take() {
            window.set_result_document(ModelRc::default());
            window.set_result_document_plain(Default::default());
            window.set_result_document_prose_count(0);
            window.set_result_fields(ModelRc::default());
            window.set_filtered_ops(ModelRc::default());
            window.set_source(Default::default());
            window.set_result(Default::default());
            window.set_result_styled(Default::default());
            window.set_has_error(false);
            window.set_error_message(Default::default());
            window.set_note(Default::default());
            let _ = window.hide();
        }
    }
}

fn op_from_index(index: i32) -> Option<CodecOp> {
    let idx = usize::try_from(index).ok()?;
    CodecOp::ALL.get(idx).copied()
}

fn codec_index(op: CodecOp) -> i32 {
    CodecOp::ALL
        .iter()
        .position(|candidate| *candidate == op)
        .unwrap_or(0) as i32
}

fn category_of(op: CodecOp) -> (i32, &'static str) {
    match op {
        CodecOp::Base64Encode
        | CodecOp::Base64Decode
        | CodecOp::UrlEncode
        | CodecOp::UrlDecode
        | CodecOp::HexEncode
        | CodecOp::HexDecode
        | CodecOp::HtmlEncode
        | CodecOp::HtmlDecode
        | CodecOp::UnicodeEscape
        | CodecOp::UnicodeUnescape
        | CodecOp::Rot13 => (1, "Encode"),
        CodecOp::FormatJson | CodecOp::MinifyJson | CodecOp::UrlParse | CodecOp::JwtDecode => {
            (2, "Format")
        }
        CodecOp::Md5 | CodecOp::Sha1 | CodecOp::Sha256 | CodecOp::Sha512 => (3, "Hash"),
        CodecOp::TimestampConvert | CodecOp::NumberBase => (4, "Convert"),
    }
}

fn format_bytes(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    }
}

fn source_meta_text(source: &str) -> String {
    if source.is_empty() {
        return String::new();
    }
    let chars = source.chars().count();
    let size = format_bytes(source.len());
    message("{0} chars · {1}", &[&chars, &size])
}

fn sync_filtered_ops(doc: &DocState, window: &CodecWindow) {
    let query = doc.filter.trim().to_lowercase();
    let items: Vec<CodecOpItem> = CodecOp::ALL
        .iter()
        .enumerate()
        .filter_map(|(index, &op)| {
            let (cat_id, cat_name) = category_of(op);
            if doc.category != 0 && doc.category != cat_id {
                return None;
            }
            let english = op.label();
            let localized = tr(english);
            let cat_localized = tr(cat_name);
            if !query.is_empty()
                && !english.to_lowercase().contains(&query)
                && !localized.to_lowercase().contains(&query)
                && !cat_name.to_lowercase().contains(&query)
                && !cat_localized.to_lowercase().contains(&query)
            {
                return None;
            }
            Some(CodecOpItem {
                index: index as i32,
                label: localized.into(),
                category: cat_localized.into(),
                reversible: op.reverse().is_some(),
            })
        })
        .collect();
    window.set_filtered_ops(ModelRc::new(VecModel::from(items)));
}

fn sync_selected_op(doc: &DocState, window: &CodecWindow) {
    window.set_op_index(doc.op_index);
    if let Some(op) = op_from_index(doc.op_index) {
        let (_, cat_name) = category_of(op);
        window.set_current_op_label(tr(op.label()).into());
        window.set_current_op_category(tr(cat_name).into());
        window.set_reverse_op(op.reverse().map(codec_index).unwrap_or(-1));
    } else {
        window.set_current_op_label(Default::default());
        window.set_current_op_category(Default::default());
        window.set_reverse_op(-1);
    }
}

fn sync_hints(doc: &DocState, window: &CodecWindow) {
    if let Some(suggested) = smart_suggest(&doc.source) {
        window.set_suggested_op(codec_index(suggested));
        window.set_suggested_label(tr(suggested.label()).into());
    } else {
        window.set_suggested_op(-1);
        window.set_suggested_label(Default::default());
    }
}

fn clear_output(doc: &mut DocState, window: &CodecWindow) {
    doc.eval_generation = doc.eval_generation.wrapping_add(1);
    doc.result.clear();
    doc.has_error = false;
    window.set_result(Default::default());
    window.set_result_styled(Default::default());
    window.set_result_document(ModelRc::default());
    window.set_result_document_plain(Default::default());
    window.set_result_document_prose_count(0);
    window.set_result_fields(ModelRc::default());
    window.set_has_error(false);
    window.set_error_message(Default::default());
}

fn apply_eval_result(doc: &mut DocState, window: &CodecWindow, outcome: Result<tools::TextOutput>) {
    match outcome {
        Ok(output) => {
            doc.has_error = false;
            window.set_has_error(false);
            window.set_error_message(Default::default());
            doc.result = output.plain.clone();
            let display = truncate_preview(&output.plain, preview::MAX_TEXT_CHARS);
            let styled = if output.document.is_none() && output.fields.is_empty() {
                preview_document::plain_styled(&display).unwrap_or_default()
            } else {
                Default::default()
            };
            let (doc_model, doc_plain, doc_count) = match output.document {
                Some(doc) => {
                    let plain = doc.plain_text().into();
                    let count = doc.prose_block_count();
                    (doc.into_model(), plain, count)
                }
                None => Default::default(),
            };
            window.set_result(output.plain.into());
            window.set_result_styled(styled);
            window.set_result_document(doc_model);
            window.set_result_document_plain(doc_plain);
            window.set_result_document_prose_count(doc_count);
            let fields = tools::field_rows(&output.fields);
            window.set_result_fields(ModelRc::new(VecModel::from(fields)));
            let result_size = format_bytes(doc.result.len());
            window.set_note(format!("{} · {result_size}", tr("Done")).into());
        }
        Err(error) => {
            clear_output(doc, window);
            doc.has_error = true;
            window.set_has_error(true);
            let text = tr(&error.to_string()).to_owned();
            window.set_error_message(text.as_str().into());
            window.set_note(text.as_str().into());
        }
    }
}

fn evaluate(doc: &mut DocState, window: &CodecWindow) {
    let Some(op) = op_from_index(doc.op_index) else {
        window.set_note(tr("Select a text action").into());
        return;
    };
    doc.eval_generation = doc.eval_generation.wrapping_add(1);
    if doc.source.is_empty() {
        clear_output(doc, window);
        window.set_note(Default::default());
        return;
    }
    if doc.source.len() > MAX_CLIPBOARD_TEXT_BYTES {
        clear_output(doc, window);
        doc.has_error = true;
        window.set_has_error(true);
        let msg = tr("Text exceeds the clipboard limit").to_owned();
        window.set_error_message(msg.as_str().into());
        window.set_note(msg.as_str().into());
        return;
    }
    if doc.source.len() <= SYNC_EVAL_LIMIT {
        let outcome = tools::run_codec_op(op, &doc.source);
        apply_eval_result(doc, window, outcome);
        return;
    }
    // 较大输入（包含语法高亮/JSON 格式化）转后台线程执行，避免阻塞 Slint 主线程。
    let serial = doc.serial;
    let eval_gen = doc.eval_generation;
    let source = doc.source.clone();
    window.set_note(tr("Processing…").into());
    if let Err(error) = std::thread::Builder::new()
        .name("clippy-codec-eval".into())
        .spawn(move || {
            let outcome = tools::run_codec_op(op, &source);
            send(Message::Evaluated(serial, eval_gen, outcome));
        })
    {
        apply_eval_result(doc, window, Err(error.into()));
    }
}

fn evaluate_if_within_limit(doc: &mut DocState, window: &CodecWindow) {
    if doc.source.is_empty() {
        clear_output(doc, window);
        window.set_note(Default::default());
    } else if doc.source.len() <= AUTO_EVAL_LIMIT {
        evaluate(doc, window);
    } else {
        clear_output(doc, window);
        window.set_note(tr("Large input — press Run or Ctrl+Enter.").into());
    }
}

fn build_window(doc: &DocState, theme: i32) -> Result<CodecWindow> {
    let window = CodecWindow::new()?;
    window.global::<ClippyTheme>().set_index(theme);
    window.set_code_font(preview_document::code_font().into());
    window.set_active_category(doc.category);
    window.set_filter_text(doc.filter.as_str().into());
    window.set_source(doc.source.as_str().into());
    window.set_source_meta(source_meta_text(&doc.source).into());
    sync_filtered_ops(doc, &window);
    sync_selected_op(doc, &window);
    sync_hints(doc, &window);

    window.on_dismiss(|| send(Message::Dismiss));
    window.on_select_op(|index| send(Message::SelectOp(index)));
    window.on_run_op(|index, source| send(Message::Run(index, source.to_string())));
    window.on_source_changed(|source| send(Message::SourceChanged(source.to_string())));
    window.on_filter_changed(|filter| send(Message::FilterChanged(filter.to_string())));
    window.on_category_changed(|category| send(Message::CategoryChanged(category)));
    window.on_copy_text(|text| send(Message::CopyText(text.to_string())));
    window.on_open_full_tools(|| send(Message::OpenFullTools));
    settings::connect_window_frame(&window, window.global::<ClippyTheme>());
    window.window().on_close_requested(|| {
        send(Message::Dismiss);
        CloseRequestResponse::KeepWindowShown
    });
    window.show()?;
    Ok(window)
}

impl App {
    pub(super) fn codec_message(&mut self, message: Message) {
        if let Err(error) = self.handle_codec(message) {
            if let Some(window) = &self.codec.window {
                window.set_note(tr(&error.to_string()).into());
            }
        }
    }

    fn selected_preload_clip_id(&self) -> Option<i64> {
        let window = self
            .window
            .as_ref()
            .filter(|window| !window.get_show_settings())?;
        if window.get_selected_sensitive() {
            return None;
        }
        let selected = window.get_selected_id();
        let id = selected.as_str().parse::<i64>().ok()?;
        let clips = window.get_clips();
        let index = window.get_selected_index();
        let is_image = index >= 0
            && (index as usize) < clips.row_count()
            && clips
                .row_data(index as usize)
                .is_some_and(|row| row.id == selected && row.kind == "Image");
        (!is_image).then_some(id)
    }

    fn handle_codec(&mut self, message: Message) -> Result<()> {
        match message {
            Message::Toggle => {
                if self.codec.is_open() {
                    return self.handle_codec(Message::Dismiss);
                }
                self.codec.doc.serial += 1;
                self.codec.doc.category = 0;
                self.codec.doc.filter.clear();
                let theme = settings::theme_index(&self.config.theme);
                let preload_id = self.selected_preload_clip_id();
                let window = build_window(&self.codec.doc, theme)?;
                self.codec.window = Some(window);
                if let Some(id) = preload_id {
                    self.codec.doc.clip_id = Some(id);
                    let serial = self.codec.doc.serial;
                    self.storage.client().execute(
                        move |storage| storage.get_clip_detail_by_id(id),
                        move |result| {
                            send(Message::PreloadReady(serial, result.map_err(Into::into)));
                        },
                    )?;
                }
            }
            Message::Dismiss => {
                self.codec.close();
                if let Some(main_window) = self
                    .window
                    .as_ref()
                    .filter(|window| !window.get_show_settings())
                {
                    raise_existing_window(main_window, true);
                }
                self.schedule_idle_reclaim();
            }
            Message::PreloadReady(serial, result) if serial == self.codec.doc.serial => {
                let clip = result?;
                let Some(window) = &self.codec.window else {
                    return Ok(());
                };
                if clip.is_sensitive {
                    window.set_note(tr("Protected clipboard item").into());
                    return Ok(());
                }
                let source = clip.text_content.unwrap_or_default();
                self.codec.doc.source = source.clone();
                if let Some(suggested) = smart_suggest(&source) {
                    self.codec.doc.op_index = codec_index(suggested);
                }
                window.set_source(source.as_str().into());
                window.set_source_meta(source_meta_text(&source).into());
                sync_selected_op(&self.codec.doc, window);
                sync_hints(&self.codec.doc, window);
                evaluate_if_within_limit(&mut self.codec.doc, window);
            }
            Message::SelectOp(index) => {
                let max_idx = (CodecOp::ALL.len().saturating_sub(1)) as i32;
                self.codec.doc.op_index = index.clamp(0, max_idx);
                let Some(window) = &self.codec.window else {
                    return Ok(());
                };
                sync_selected_op(&self.codec.doc, window);
                sync_hints(&self.codec.doc, window);
                evaluate_if_within_limit(&mut self.codec.doc, window);
            }
            Message::FilterChanged(filter) => {
                self.codec.doc.filter = filter;
                if let Some(window) = &self.codec.window {
                    sync_filtered_ops(&self.codec.doc, window);
                }
            }
            Message::CategoryChanged(category) => {
                self.codec.doc.category = category.clamp(0, 4);
                if let Some(window) = &self.codec.window {
                    window.set_active_category(self.codec.doc.category);
                    sync_filtered_ops(&self.codec.doc, window);
                }
            }
            Message::SourceChanged(source) => {
                self.codec.doc.source = source;
                let Some(window) = &self.codec.window else {
                    return Ok(());
                };
                window.set_source_meta(source_meta_text(&self.codec.doc.source).into());
                sync_hints(&self.codec.doc, window);
                evaluate_if_within_limit(&mut self.codec.doc, window);
            }
            Message::Run(index, source) => {
                let max_idx = (CodecOp::ALL.len().saturating_sub(1)) as i32;
                self.codec.doc.op_index = index.clamp(0, max_idx);
                self.codec.doc.source = source;
                let Some(window) = &self.codec.window else {
                    return Ok(());
                };
                window.set_source_meta(source_meta_text(&self.codec.doc.source).into());
                sync_selected_op(&self.codec.doc, window);
                sync_hints(&self.codec.doc, window);
                evaluate(&mut self.codec.doc, window);
            }
            Message::Evaluated(serial, eval_gen, outcome)
                if serial == self.codec.doc.serial
                    && eval_gen == self.codec.doc.eval_generation =>
            {
                if let Some(window) = &self.codec.window {
                    apply_eval_result(&mut self.codec.doc, window, outcome);
                }
            }
            Message::CopyText(text) => {
                let serial = self.codec.doc.serial;
                self.clipboard.submit(clipboard::Request::WriteText {
                    text,
                    finish: Box::new(move |result| send(Message::Copied(serial, result))),
                })?;
            }
            Message::Copied(serial, result) if serial == self.codec.doc.serial => {
                result?;
                if let Some(window) = &self.codec.window {
                    window.set_note(tr("Copied to clipboard").into());
                }
            }
            Message::OpenFullTools => {
                let source = self.codec.doc.source.clone();
                let op_index = op_from_index(self.codec.doc.op_index).map(CodecOp::tools_index);
                self.codec.close();
                self.tools_message(tools::Message::ShowWithSource { source, op_index });
            }
            Message::PreloadReady(..) | Message::Evaluated(..) | Message::Copied(..) => {}
        }
        Ok(())
    }
}
