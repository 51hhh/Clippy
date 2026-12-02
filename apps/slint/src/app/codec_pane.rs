use super::{clipboard, post, preview_document, tools, App, Event};
use crate::{locale::tr, AppWindow};
use anyhow::Result;
use clippy_core::{
    codec::{smart_suggest, CodecOp},
    models::ClipItem,
};
use slint::{ComponentHandle, LogicalSize, Model, ModelRc, VecModel};

#[derive(Default)]
pub(super) struct CodecState {
    serial: u64,
    clip_id: Option<i64>,
}

pub(super) enum Message {
    Toggle,
    Show(bool),
    PreloadReady(u64, Result<ClipItem>),
    SourceChanged(String),
    OpChanged(i32),
    Run(i32, String),
    CopyText(String),
    Copied(u64, Result<()>),
    OpenFullTools,
}

fn send(message: Message) {
    post(Event::Codec(message));
}

fn op_from_index(index: i32) -> Option<CodecOp> {
    let idx = usize::try_from(index).ok()?;
    CodecOp::ALL.get(idx).copied()
}

fn codec_index(op: CodecOp) -> i32 {
    op.tools_index() - 2
}

fn sync_hints(window: &AppWindow, source: &str, op_index: i32) {
    if let Some(suggested) = smart_suggest(source) {
        window.set_codec_suggested_op(codec_index(suggested));
        window.set_codec_suggested_label(tr(suggested.label()).into());
    } else {
        window.set_codec_suggested_op(-1);
        window.set_codec_suggested_label(Default::default());
    }
    let reverse = op_from_index(op_index)
        .and_then(CodecOp::reverse)
        .map(codec_index)
        .unwrap_or(-1);
    window.set_codec_reverse_op(reverse);
}

fn clear_output(window: &AppWindow) {
    window.set_codec_result(Default::default());
    window.set_codec_result_document(ModelRc::default());
    window.set_codec_result_fields(ModelRc::default());
}

fn apply_op(window: &AppWindow, op_index: i32, source: &str) {
    let Some(op) = op_from_index(op_index) else {
        window.set_codec_note(tr("Select a text action").into());
        return;
    };
    if source.is_empty() {
        clear_output(window);
        window.set_codec_note(Default::default());
        return;
    }
    match tools::run_codec_op(op, source) {
        Ok(output) => {
            window.set_codec_result(output.plain.into());
            window.set_codec_result_document(
                output
                    .document
                    .map(preview_document::Document::into_model)
                    .unwrap_or_default(),
            );
            let fields = tools::field_rows(&output.fields);
            window.set_codec_result_fields(ModelRc::new(VecModel::from(fields)));
            window.set_codec_note(tr("Done").into());
        }
        Err(error) => {
            clear_output(window);
            window.set_codec_note(tr(&error.to_string()).into());
        }
    }
}

pub(super) fn reset_window_state(window: &AppWindow) {
    window.set_codec_open(false);
    window.set_codec_source(Default::default());
    clear_output(window);
    window.set_codec_note(Default::default());
    window.set_codec_op_index(0);
    window.set_codec_suggested_op(-1);
    window.set_codec_suggested_label(Default::default());
    window.set_codec_reverse_op(-1);
}

impl App {
    pub(super) fn codec_message(&mut self, message: Message) {
        if let Err(error) = self.handle_codec(message) {
            if let Some(window) = &self.window {
                window.set_codec_note(tr(&error.to_string()).into());
            }
        }
    }

    fn handle_codec(&mut self, message: Message) -> Result<()> {
        match message {
            Message::Toggle => {
                let open = self
                    .window
                    .as_ref()
                    .filter(|window| !window.get_show_settings())
                    .is_some_and(|window| !window.get_codec_open());
                return self.handle_codec(Message::Show(open));
            }
            Message::Show(open) => {
                let Some(window) = self
                    .window
                    .as_ref()
                    .filter(|window| !window.get_show_settings())
                else {
                    return Ok(());
                };
                self.codec.serial += 1;
                if window.get_codec_open() != open {
                    window.set_codec_open(open);
                    let native = window.window();
                    let height = native.size().to_logical(native.scale_factor()).height;
                    native.set_size(LogicalSize::new(window.get_panel_width(), height));
                }
                if !open {
                    self.codec.clip_id = None;
                    clear_output(window);
                    window.set_codec_note(Default::default());
                    window.set_history_focus_request(window.get_history_focus_request() + 1);
                    return Ok(());
                }

                window.set_codec_focus_request(window.get_codec_focus_request() + 1);
                let mut preload_id = None;
                if !window.get_selected_sensitive() {
                    let selected = window.get_selected_id();
                    if let Ok(id) = selected.as_str().parse::<i64>() {
                        let clips = window.get_clips();
                        let index = window.get_selected_index();
                        let is_image = index >= 0
                            && (index as usize) < clips.row_count()
                            && clips
                                .row_data(index as usize)
                                .is_some_and(|row| row.id == selected && row.kind == "Image");
                        if !is_image {
                            preload_id = Some(id);
                        }
                    }
                }
                if let Some(id) = preload_id {
                    self.codec.clip_id = Some(id);
                    let serial = self.codec.serial;
                    self.storage.client().execute(
                        move |storage| storage.get_clip_detail_by_id(id),
                        move |result| {
                            send(Message::PreloadReady(serial, result.map_err(Into::into)));
                        },
                    )?;
                } else {
                    self.codec.clip_id = None;
                    let source = window.get_codec_source().to_string();
                    sync_hints(window, &source, window.get_codec_op_index());
                }
            }
            Message::PreloadReady(serial, result) if serial == self.codec.serial => {
                let clip = result?;
                let Some(window) = self.window.as_ref().filter(|w| w.get_codec_open()) else {
                    return Ok(());
                };
                if clip.is_sensitive {
                    window.set_codec_note(tr("Protected clipboard item").into());
                    return Ok(());
                }
                let source = clip.text_content.unwrap_or_default();
                window.set_codec_source(source.as_str().into());
                let op_index = smart_suggest(&source)
                    .map(codec_index)
                    .unwrap_or_else(|| window.get_codec_op_index());
                window.set_codec_op_index(op_index);
                sync_hints(window, &source, op_index);
                if smart_suggest(&source).is_some() {
                    apply_op(window, op_index, &source);
                } else {
                    clear_output(window);
                    window.set_codec_note(
                        format!("{} · {} bytes", clip.content_type.as_str(), clip.byte_size).into(),
                    );
                }
            }
            Message::SourceChanged(source) => {
                if let Some(window) = &self.window {
                    if source.is_empty() {
                        clear_output(window);
                        window.set_codec_note(Default::default());
                    }
                    sync_hints(window, &source, window.get_codec_op_index());
                }
            }
            Message::OpChanged(op_index) => {
                if let Some(window) = &self.window {
                    let source = window.get_codec_source().to_string();
                    clear_output(window);
                    sync_hints(window, &source, op_index);
                }
            }
            Message::Run(op_index, source) => {
                if let Some(window) = &self.window {
                    sync_hints(window, &source, op_index);
                    apply_op(window, op_index, &source);
                }
            }
            Message::CopyText(text) => {
                let serial = self.codec.serial;
                self.clipboard.submit(clipboard::Request::WriteText {
                    text,
                    finish: Box::new(move |result| send(Message::Copied(serial, result))),
                })?;
            }
            Message::Copied(serial, result) if serial == self.codec.serial => {
                result?;
                if let Some(window) = &self.window {
                    window.set_codec_note(tr("Copied").into());
                }
            }
            Message::OpenFullTools => {
                let Some(window) = &self.window else {
                    return Ok(());
                };
                let source = window.get_codec_source().to_string();
                let op_index = op_from_index(window.get_codec_op_index()).map(CodecOp::tools_index);
                self.tools_message(tools::Message::ShowWithSource { source, op_index });
            }
            Message::PreloadReady(..) | Message::Copied(..) => {}
        }
        Ok(())
    }
}
