#[cfg(target_os = "linux")]
use super::pins;
use super::{clipboard, post, preview_document, settings, vision, App, Event};
use crate::{locale::tr, ClippyTheme, CodecFieldRow, ToolsWindow, TranslationRow};
use anyhow::{ensure, Context, Result};
#[cfg(target_os = "linux")]
use clippy_capture::editor::Editor;
use clippy_core::{
    clipboard::{is_sensitive_text, MAX_CLIPBOARD_TEXT_BYTES},
    codec::{smart_suggest, CodecField, CodecOp},
    models::{ClipItem, TranslationHistoryEntry},
};
use clippy_storage::NewTranslation;
use clippy_translate::types::TranslationProvider;
use pulldown_cmark::{Event as Markdown, Parser, TagEnd};
use slint::{CloseRequestResponse, ComponentHandle, ModelRc, VecModel};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
};

pub(super) enum Message {
    Show,
    ShowWithSource {
        source: String,
        op_index: Option<i32>,
    },
    Close,
    #[cfg(target_os = "linux")]
    SystemScreenshot,
    #[cfg(target_os = "linux")]
    SystemScreenshotReady(u64, Result<Option<image::RgbaImage>>),
    Preview(i64),
    PreviewReady(u64, Result<ClipItem>),
    Run(i32, String),
    TranslateCloud(String),
    SourceChanged(String),
    ActionChanged(i32),
    Copy(String),
    Speak(String),
    LoadHistory,
    ClearHistory,
    History(u64, Result<Vec<TranslationHistoryEntry>>),
    Completed(u64, Result<Option<TextOutput>>),
    Note(u64, Result<String>),
}

pub(super) struct TextOutput {
    pub(super) plain: String,
    pub(super) document: Option<preview_document::Document>,
    pub(super) fields: Vec<CodecField>,
    pub(super) translation_provider: Option<TranslationProvider>,
    pub(super) translation_source: Option<String>,
}

#[derive(Default)]
pub(super) struct Tools {
    window: Option<ToolsWindow>,
    serial: u64,
    running: bool,
    cancel: Option<Arc<AtomicBool>>,
    #[cfg(target_os = "linux")]
    system_capture: Option<Arc<AtomicBool>>,
    clip_id: Option<i64>,
    translation_memory: vision::CloudRetranslateMemory,
}

impl Drop for Tools {
    fn drop(&mut self) {
        self.close();
    }
}

fn send(message: Message) {
    post(Event::Tools(message));
}

impl Tools {
    pub(super) fn is_open(&self) -> bool {
        self.window.is_some() || self.running
    }

    pub(super) fn set_theme(&self, theme: i32) {
        if let Some(window) = &self.window {
            window.global::<ClippyTheme>().set_index(theme);
        }
    }

    pub(super) fn refresh_language(&self) {
        if let Some(window) = &self.window {
            sync_suggested_action(window, window.get_source().as_str());
        }
    }

    fn show(&mut self, theme: i32, has_cloud: bool) -> Result<()> {
        if let Some(window) = &self.window {
            window.global::<ClippyTheme>().set_index(theme);
            window.set_cloud_translation_available(has_cloud);
            return Ok(window.show()?);
        }
        self.serial += 1;
        let window = ToolsWindow::new()?;
        window.global::<ClippyTheme>().set_index(theme);
        window.set_busy(self.running);
        window.set_cloud_translation_available(has_cloud);
        window.on_dismiss(|| send(Message::Close));
        window.on_run_action(|action, text| send(Message::Run(action, text.to_string())));
        window.on_translate_cloud(|text| send(Message::TranslateCloud(text.to_string())));
        window.on_copy_text(|text| send(Message::Copy(text.to_string())));
        window.on_speak(|text| send(Message::Speak(text.to_string())));
        window.on_source_changed(|source| send(Message::SourceChanged(source.to_string())));
        window.on_action_changed(|action| send(Message::ActionChanged(action)));
        window.on_reload_history(|| send(Message::LoadHistory));
        window.on_clear_history(|| send(Message::ClearHistory));
        settings::connect_window_frame(&window, window.global::<ClippyTheme>());
        window.window().on_close_requested(|| {
            send(Message::Close);
            CloseRequestResponse::KeepWindowShown
        });
        sync_suggested_action(&window, "");
        sync_reverse_action(&window, 0);
        window.show()?;
        self.window = Some(window);
        Ok(())
    }

    fn close(&mut self) {
        self.serial += 1;
        self.clip_id = None;
        self.translation_memory.clear();
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        #[cfg(target_os = "linux")]
        if let Some(cancel) = &self.system_capture {
            cancel.store(true, Ordering::Release);
        }
        if let Some(window) = self.window.take() {
            window.set_result_document(ModelRc::default());
            window.set_result_document_plain(Default::default());
            window.set_result_document_prose_count(0);
            window.set_result_fields(ModelRc::default());
            window.set_history(ModelRc::default());
            window.set_source(Default::default());
            window.set_result(Default::default());
            window.set_action_index(0);
            window.set_suggested_action(-1);
            window.set_suggested_label(Default::default());
            window.set_reverse_action(-1);
            window.set_can_cloud_retranslate(false);
            window.set_translation_provider(Default::default());
            let _ = window.hide();
        }
    }

    fn reset_translation_state(&mut self) {
        self.translation_memory.clear();
        if let Some(window) = &self.window {
            window.set_can_cloud_retranslate(false);
            window.set_translation_provider(Default::default());
        }
    }

    pub(super) fn sync_translation_config(
        &mut self,
        config: &clippy_core::config::AppConfig,
        languages_changed: bool,
    ) {
        if languages_changed {
            self.translation_memory.clear();
        }
        let has_cloud = vision::has_cloud_translation(config);
        let can_cloud = self.translation_memory.can_retranslate(has_cloud);
        if let Some(window) = &self.window {
            window.set_cloud_translation_available(has_cloud);
            window.set_can_cloud_retranslate(can_cloud);
        }
    }

    fn busy(&mut self, busy: bool) {
        self.running = busy;
        if let Some(window) = &self.window {
            window.set_busy(busy);
        }
    }

    fn note(&self, note: impl Into<slint::SharedString>) {
        if let Some(window) = &self.window {
            window.set_note(tr(note.into().as_str()).into());
        }
    }
}

fn markdown_text(source: &str) -> String {
    let mut plain = String::new();
    for event in Parser::new(source) {
        match event {
            Markdown::Text(value) | Markdown::Code(value) => plain.push_str(&value),
            Markdown::SoftBreak | Markdown::HardBreak => plain.push('\n'),
            Markdown::Start(pulldown_cmark::Tag::Item) => plain.push_str("• "),
            Markdown::End(
                TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item | TagEnd::CodeBlock,
            ) if !plain.ends_with('\n') => plain.push('\n'),
            _ => {}
        }
    }
    plain
}

fn sync_suggested_action(window: &ToolsWindow, source: &str) {
    if let Some(op) = smart_suggest(source) {
        window.set_suggested_action(op.tools_index());
        window.set_suggested_label(tr(op.label()).into());
    } else {
        window.set_suggested_action(-1);
        window.set_suggested_label(Default::default());
    }
}

fn sync_reverse_action(window: &ToolsWindow, action: i32) {
    let reverse = CodecOp::from_tools_index(action)
        .and_then(CodecOp::reverse)
        .map(CodecOp::tools_index)
        .unwrap_or(-1);
    window.set_reverse_action(reverse);
}

pub(super) fn field_label(label: &str) -> String {
    if let Some(key) = label.strip_prefix("Query: ") {
        format!("{}: {key}", tr("Query"))
    } else {
        tr(label).to_owned()
    }
}

pub(super) fn field_rows(fields: &[CodecField]) -> Vec<CodecFieldRow> {
    fields
        .iter()
        .map(|field| CodecFieldRow {
            label: field_label(&field.label).into(),
            value: field.value.as_str().into(),
        })
        .collect()
}

pub(super) fn run_codec_op(op: CodecOp, text: &str) -> Result<TextOutput> {
    let output = op.run(text).map_err(anyhow::Error::msg)?;
    let document = match op {
        CodecOp::FormatJson => preview_document::code_document(&output.primary, "json"),
        _ => None,
    };
    Ok(TextOutput {
        plain: output.primary,
        document,
        fields: output.fields,
        translation_provider: None,
        translation_source: None,
    })
}

fn run_local_action(action: i32, text: &str) -> Result<TextOutput> {
    if action == 1 {
        return Ok(TextOutput {
            plain: markdown_text(text),
            document: preview_document::markdown(text),
            fields: Vec::new(),
            translation_provider: None,
            translation_source: None,
        });
    }
    let op = CodecOp::from_tools_index(action).context(tr("Select a text action").to_owned())?;
    run_codec_op(op, text)
}

fn play_spoken(text: &str, language: &str, cancel: &AtomicBool) -> Result<()> {
    ensure!(
        !is_sensitive_text(text),
        tr("Sensitive text cannot be sent for speech").to_owned()
    );
    if cancel.load(Ordering::Acquire) {
        return Ok(());
    }
    let mp3 = clippy_translate::tts::fetch_mp3(text, Some(language))?;
    clippy_media::speech::play_mp3(mp3, cancel).map_err(anyhow::Error::msg)
}

impl App {
    pub(super) fn tools_message(&mut self, message: Message) {
        if let Err(error) = self.handle_tools(message) {
            self.tools.note(error.to_string());
        }
    }

    fn handle_tools(&mut self, message: Message) -> Result<()> {
        let theme = settings::theme_index(&self.config.theme);
        match message {
            Message::Close => {
                self.tools.close();
                self.schedule_idle_reclaim();
            }
            Message::Show => self
                .tools
                .show(theme, vision::has_cloud_translation(&self.config))?,
            Message::ShowWithSource { source, op_index } => {
                self.tools.close();
                self.tools
                    .show(theme, vision::has_cloud_translation(&self.config))?;
                if let Some(window) = &self.tools.window {
                    let index = op_index.unwrap_or(0);
                    window.set_action_index(index);
                    window.set_source(source.as_str().into());
                    window.set_result(Default::default());
                    window.set_result_document(ModelRc::default());
                    window.set_result_document_plain(Default::default());
                    window.set_result_document_prose_count(0);
                    window.set_result_fields(ModelRc::default());
                    sync_suggested_action(window, &source);
                    sync_reverse_action(window, index);
                }
            }
            #[cfg(target_os = "linux")]
            Message::SystemScreenshot => {
                ensure!(
                    !self.tools.running && self.tools.system_capture.is_none(),
                    "Wait for the current action"
                );
                let id = self.tools.serial;
                let cancel = Arc::new(AtomicBool::new(false));
                let cancelled = cancel.clone();
                thread::Builder::new()
                    .name("clippy-system-screenshot".into())
                    .spawn(move || {
                        send(Message::SystemScreenshotReady(
                            id,
                            super::capture::system_screenshot(&cancelled),
                        ));
                    })?;
                self.tools.system_capture = Some(cancel);
            }
            #[cfg(target_os = "linux")]
            Message::SystemScreenshotReady(id, result) => {
                self.tools.system_capture.take();
                // 系统界面留给桌面回收。操作窗口关闭后，旧请求的结果随代次丢弃。
                if id == self.tools.serial {
                    if let Some(image) = result? {
                        let image = Arc::new(image);
                        self.pins.create_with_editing(
                            pins::PinRequest::SystemScreenshot,
                            Editor::new(image.clone()).snapshot(),
                            image,
                            self.storage.client(),
                            true,
                        )?;
                        self.tools.close();
                    } else {
                        self.tools.note("System screenshot cancelled");
                    }
                }
            }
            Message::Preview(id) => {
                self.tools.close();
                self.tools
                    .show(theme, vision::has_cloud_translation(&self.config))?;
                let current = self.tools.serial;
                self.storage.client().execute(
                    move |storage| storage.get_clip_detail_by_id(id),
                    move |result| send(Message::PreviewReady(current, result.map_err(Into::into))),
                )?;
            }
            Message::PreviewReady(id, result) if id == self.tools.serial => {
                let clip = result?;
                let window = self.tools.window.as_ref().expect("预览窗口已打开");
                self.tools.clip_id = Some(clip.id);
                if clip.is_sensitive {
                    self.tools.note("Protected clipboard item");
                } else {
                    let source = clip.text_content.unwrap_or_default();
                    window.set_source(source.as_str().into());
                    sync_suggested_action(window, &source);
                    sync_reverse_action(window, window.get_action_index());
                    self.tools.note(format!(
                        "{} · {} bytes",
                        clip.content_type.as_str(),
                        clip.byte_size
                    ));
                }
            }
            Message::Run(action, source) => {
                let attempt = if action == 0 {
                    self.tools
                        .translation_memory
                        .attempt_for(&source, vision::has_cloud_translation(&self.config))
                } else {
                    vision::TranslationAttempt::Default
                };
                self.run_text_action(action, source, attempt)?
            }
            Message::TranslateCloud(source) => {
                self.run_text_action(0, source, vision::TranslationAttempt::CloudOnly)?
            }
            Message::SourceChanged(source) => {
                self.tools.reset_translation_state();
                if let Some(window) = &self.tools.window {
                    sync_suggested_action(window, &source);
                }
            }
            Message::ActionChanged(action) => {
                self.tools.reset_translation_state();
                if let Some(window) = &self.tools.window {
                    sync_reverse_action(window, action);
                }
            }
            Message::Copy(text) => {
                let id = self.tools.serial;
                self.clipboard.submit(clipboard::Request::WriteText {
                    text,
                    finish: Box::new(move |result| {
                        send(Message::Note(id, result.map(|()| "Copied".into())));
                    }),
                })?;
            }
            Message::Speak(text) => {
                ensure!(
                    !self.tools.running,
                    tr("Wait for the current action").to_owned()
                );
                let language = self.config.translation_target_language.clone();
                let id = self.tools.serial;
                let cancel = Arc::new(AtomicBool::new(false));
                let worker_cancel = cancel.clone();
                thread::Builder::new()
                    .name("clippy-speech".into())
                    .spawn(move || {
                        send(Message::Completed(
                            id,
                            play_spoken(&text, &language, &worker_cancel).map(|()| None),
                        ));
                    })?;
                self.tools.cancel = Some(cancel);
                self.tools.note("Fetching speech…");
                self.tools.busy(true);
            }
            Message::LoadHistory | Message::ClearHistory => {
                let id = self.tools.serial;
                let clear = matches!(message, Message::ClearHistory);
                self.storage.client().execute(
                    move |storage| {
                        if clear {
                            storage.clear_translation_history()?;
                        }
                        storage.translation_history(None, 50)
                    },
                    move |result| send(Message::History(id, result.map_err(Into::into))),
                )?;
            }
            Message::History(id, result) if id == self.tools.serial => {
                let rows = result?
                    .into_iter()
                    .map(|row| TranslationRow {
                        title: format!(
                            "{} · {} → {}",
                            row.provider, row.source_language, row.target_language
                        )
                        .into(),
                        source: row.source_text.into(),
                        result: row.translated_text.into(),
                    })
                    .collect::<Vec<_>>();
                if let Some(window) = &self.tools.window {
                    window.set_history(ModelRc::new(VecModel::from(rows)));
                }
            }
            Message::Completed(id, result) => {
                self.tools.cancel.take();
                self.tools.busy(false);
                if id == self.tools.serial {
                    let mut status_override = None;
                    if let Some(output) = result? {
                        if let Some(provider) = output.translation_provider {
                            let has_cloud = vision::has_cloud_translation(&self.config);
                            let can_cloud =
                                has_cloud && provider == TranslationProvider::LocalOffline;
                            let provider_label =
                                vision::translation_provider_label(provider, &self.config);
                            if let Some(source) = output.translation_source {
                                self.tools.translation_memory.record(source, provider);
                            }
                            if let Some(window) = &self.tools.window {
                                window.set_can_cloud_retranslate(can_cloud);
                                window.set_translation_provider(provider_label.as_str().into());
                            }
                            status_override = Some(if can_cloud {
                                tr("Translated locally. Click Use Cloud (or Ctrl+Enter) for Cloud AI.")
                                    .to_string()
                            } else {
                                crate::locale::message("Translated with {0}", &[&provider_label])
                            });
                        }
                        if let Some(window) = &self.tools.window {
                            let fields = field_rows(&output.fields);
                            let (doc_model, doc_plain, doc_count) = match output.document {
                                Some(doc) => {
                                    let plain = doc.plain_text().into();
                                    let count = doc.prose_block_count();
                                    (doc.into_model(), plain, count)
                                }
                                None => Default::default(),
                            };
                            window.set_result(output.plain.into());
                            window.set_result_document(doc_model);
                            window.set_result_document_plain(doc_plain);
                            window.set_result_document_prose_count(doc_count);
                            window.set_result_fields(ModelRc::new(VecModel::from(fields)));
                        }
                    }
                    self.tools
                        .note(status_override.unwrap_or_else(|| tr("Done").to_string()));
                }
            }
            Message::Note(id, result) if id == self.tools.serial => self.tools.note(result?),
            _ => {}
        }
        Ok(())
    }

    fn run_text_action(
        &mut self,
        action: i32,
        source: String,
        attempt: vision::TranslationAttempt,
    ) -> Result<()> {
        ensure!(
            !self.tools.running,
            tr("Wait for the current action").to_owned()
        );
        ensure!(
            source.len() <= MAX_CLIPBOARD_TEXT_BYTES,
            tr("Text exceeds the clipboard limit").to_owned()
        );
        let id = self.tools.serial;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        if action == 0 {
            let requests = vision::translation_requests(
                &self.config,
                self.identity.channel,
                &self.paths.translate_models_dir,
                source.clone(),
                attempt,
            )?;
            let namespace = settings::namespace(self.identity);
            let database = self.storage.client();
            let clip_id = self.tools.clip_id;
            thread::Builder::new()
                .name("clippy-text-translation".into())
                .spawn(move || {
                    let result =
                        vision::translate(requests, &namespace, &worker_cancel).map(|result| {
                            let text = result.translated_text.clone();
                            let translated_source = source.clone();
                            let provider = result.provider;
                            if !worker_cancel.load(Ordering::Acquire) {
                                let _ = database.execute(
                                    move |storage| {
                                        storage.record_translation(&NewTranslation {
                                            clip_id,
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
                                    move |logged| {
                                        if let Err(error) = logged {
                                            send(Message::Note(id, Err(error.into())));
                                        }
                                    },
                                );
                            }
                            TextOutput {
                                plain: text,
                                document: None,
                                fields: Vec::new(),
                                translation_provider: Some(provider),
                                translation_source: Some(translated_source),
                            }
                        });
                    send(Message::Completed(id, result.map(Some)));
                })?;
        } else {
            thread::Builder::new()
                .name("clippy-transform-text".into())
                .spawn(move || {
                    let output = run_local_action(action, &source);
                    send(Message::Completed(id, output.map(Some)));
                })?;
        }
        self.tools.cancel = Some(cancel);
        self.tools.busy(true);
        self.tools.note("Working…");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codecs_round_trip_and_markdown_keeps_links_inert() {
        for (encode, decode) in [(3, 4), (5, 6), (7, 8), (11, 12), (13, 14), (15, 15)] {
            let input = "剪贴板 /+? 🦀";
            let encoded = run_local_action(encode, input).unwrap().plain;
            let decoded = run_local_action(decode, &encoded).unwrap().plain;
            assert_eq!(decoded, input);
        }
        let jwt = run_local_action(
            20,
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiI0MiJ9.sig",
        )
        .unwrap();
        assert!(!jwt.fields.is_empty());
        let preview = markdown_text(
            "# Title\n\n<script>alert(1)</script>\n\n[local](http://127.0.0.1:42959/)",
        );
        assert_eq!(preview, "Title\nlocal\n");
    }

    #[test]
    fn tools_second_click_uses_cloud_only_for_same_local_source() {
        let mut tools = Tools::default();
        assert_eq!(
            tools.translation_memory.attempt_for("hello", true),
            vision::TranslationAttempt::Default
        );

        tools
            .translation_memory
            .record("hello".into(), TranslationProvider::LocalOffline);
        assert_eq!(
            tools.translation_memory.attempt_for("hello", true),
            vision::TranslationAttempt::CloudOnly
        );
        assert_eq!(
            tools.translation_memory.attempt_for("hello", false),
            vision::TranslationAttempt::Default
        );
        assert_eq!(
            tools.translation_memory.attempt_for("edited", true),
            vision::TranslationAttempt::Default
        );

        tools.reset_translation_state();
        assert_eq!(
            tools.translation_memory.attempt_for("hello", true),
            vision::TranslationAttempt::Default
        );

        tools
            .translation_memory
            .record("hello".into(), TranslationProvider::LocalOffline);
        let config = clippy_core::config::AppConfig::default();
        tools.sync_translation_config(&config, false);
        assert_eq!(
            tools.translation_memory.attempt_for("hello", true),
            vision::TranslationAttempt::CloudOnly
        );
        tools.sync_translation_config(&config, true);
        assert_eq!(
            tools.translation_memory.attempt_for("hello", true),
            vision::TranslationAttempt::Default
        );
    }
}
