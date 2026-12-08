use super::{send, App, AppWindow, FileChoice, Message};
use crate::app::host;
use crate::locale::tr;
use anyhow::{ensure, Context, Result};
use clippy_core::image_output::expand_user_path;
use clippy_platform::file_dialog::{Mode, Request};
use slint::{ComponentHandle, Weak};
use std::path::PathBuf;

const ARCHIVE_SUFFIX: &str = ".clippy.zip";

pub(super) fn start(app: &mut App, kind: FileChoice, path: &str) -> Result<()> {
    ensure!(
        !app.file_dialog_pending,
        tr("Close the current file chooser first").to_owned()
    );
    if kind == FileChoice::OpenImage {
        ensure!(
            app.editor.is_none(),
            tr("Close the current image before opening another one").to_owned()
        );
        ensure!(
            !app.editor_import_pending,
            tr("An image is already opening").to_owned()
        );
    }
    let window = app.window.as_ref().expect("文件选择器的父窗口已打开");
    let requester = window.as_weak();
    let path = expand_user_path(path.trim());
    let request = match kind {
        FileChoice::ScreenshotDirectory => Request {
            mode: Mode::Directory,
            title: tr("Choose screenshot directory"),
            directory: Some(if path.is_absolute() {
                path
            } else {
                app.paths.screenshot_default(app.identity)
            }),
        },
        FileChoice::ExportArchive => Request {
            mode: Mode::Save {
                suggested_name: "Clippy-backup.clippy.zip",
            },
            title: tr("Export Clippy archive"),
            directory: None,
        },
        FileChoice::ImportArchive => Request {
            mode: Mode::Open {
                label: tr("Clippy archives"),
                extension: "zip",
            },
            title: tr("Import Clippy archive"),
            directory: None,
        },
        FileChoice::OpenImage => Request {
            mode: Mode::Open {
                label: tr("PNG images"),
                extension: "png",
            },
            title: tr("Open PNG"),
            directory: None,
        },
    };
    slint::spawn_local(async move {
        let result = choose(&requester, request)
            .await
            .context(tr("Could not open the file chooser"));
        send(Message::FileChosen(kind, requester, result));
    })?;
    app.file_dialog_pending = true;
    window.set_file_dialog_pending(true);
    Ok(())
}

async fn choose(requester: &Weak<AppWindow>, request: Request) -> Result<Option<PathBuf>> {
    let window = requester.upgrade().context("Window closed")?;
    host::choose_file(window, request).await
}

pub(super) fn completed(
    app: &mut App,
    kind: FileChoice,
    requester: Weak<AppWindow>,
    result: Result<Option<PathBuf>>,
) {
    app.file_dialog_pending = false;
    let Some(window) = app.window.as_ref() else {
        return;
    };
    window.set_file_dialog_pending(false);
    if !requester
        .upgrade()
        .is_some_and(|owner| std::ptr::eq(owner.window(), window.window()))
    {
        return;
    }
    let path = match result {
        Ok(Some(path)) if kind == FileChoice::OpenImage => {
            app.open_editor_file(requester, path);
            return;
        }
        other => other.and_then(|path| path.map(|path| selected_path(kind, path)).transpose()),
    };
    let result = match path {
        Ok(Some(path)) => match kind {
            FileChoice::ScreenshotDirectory => {
                window.set_save_directory_draft(path.into());
                Ok(())
            }
            FileChoice::ExportArchive => app.data_action(1, &path),
            FileChoice::ImportArchive => app.data_action(2, &path),
            FileChoice::OpenImage => unreachable!("图片路径无需转成 UTF-8"),
        },
        Ok(None) => Ok(()),
        Err(error) => Err(error),
    };
    if let Err(error) = result {
        app.set_settings_error(format!("{error:#}"));
    }
}

fn selected_path(kind: FileChoice, mut path: PathBuf) -> Result<String> {
    ensure!(
        path.is_absolute(),
        tr("Choose an absolute local path").to_owned()
    );
    if kind == FileChoice::ExportArchive {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .context(tr("Choose an archive filename").to_owned())?;
        if !name.ends_with(ARCHIVE_SUFFIX) {
            let stem = name.strip_suffix(".zip").unwrap_or(name);
            path.set_file_name(format!("{stem}{ARCHIVE_SUFFIX}"));
        }
    }
    let value = path
        .to_str()
        .context(tr("The selected path is not valid UTF-8").to_owned())?;
    match kind {
        FileChoice::ScreenshotDirectory => ensure!(
            value == value.trim_end(),
            tr("Choose a directory without trailing whitespace").to_owned()
        ),
        FileChoice::ImportArchive => ensure!(
            value.ends_with(ARCHIVE_SUFFIX),
            tr("Choose a .clippy.zip archive").to_owned()
        ),
        FileChoice::ExportArchive | FileChoice::OpenImage => {}
    }
    Ok(value.to_owned())
}
