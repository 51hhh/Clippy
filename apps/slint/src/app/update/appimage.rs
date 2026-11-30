use super::{post, use_app, App, AppWindow, Check, Event, UpdateView};
use crate::locale::{message, tr};
use clippy_update::{
    appimage::{CurrentAppImage, InstallError, PreparedAppImage},
    Error, Installer, VerifiedInstaller,
};
use std::{
    mem,
    ops::ControlFlow,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

pub(in crate::app) enum Message {
    Progress(u64, Option<u64>),
    Downloaded(Result<VerifiedInstaller, Error>),
    Prepared(Box<(VerifiedInstaller, Result<PreparedAppImage, InstallError>)>),
}

#[derive(Default)]
pub(super) struct Install {
    image: Option<CurrentAppImage>,
    stage: Stage,
    notice: &'static str,
}

#[derive(Default)]
enum Stage {
    #[default]
    Idle,
    Downloading {
        cancel: Arc<AtomicBool>,
        received: u64,
        size: Option<u64>,
    },
    Ready(VerifiedInstaller),
    Preparing,
    Restart(PreparedAppImage),
}

impl Install {
    pub(super) fn detect(&mut self) {
        self.image = CurrentAppImage::detect();
    }

    pub(super) fn in_progress(&self) -> bool {
        !matches!(self.stage, Stage::Idle | Stage::Ready(_))
    }

    pub(super) fn show(&self, view: &mut UpdateView) {
        view.operation_pending = self.in_progress();
        view.can_download = self.image.is_some() && matches!(self.stage, Stage::Idle);
        view.can_install = matches!(self.stage, Stage::Ready(_));
        view.install_status = if !self.notice.is_empty() {
            tr(self.notice).into()
        } else {
            match &self.stage {
                Stage::Downloading {
                    cancel,
                    received,
                    size,
                } => {
                    view.can_cancel = !cancel.load(Ordering::Relaxed);
                    if !view.can_cancel {
                        tr("Cancelling update download…").into()
                    } else if let Some(size) = size.filter(|size| *size != 0) {
                        message(
                            "Downloading update · {0}%",
                            &[&(received * 100 / size).min(100)],
                        )
                        .into()
                    } else {
                        const MIB: u64 = 1024 * 1024;
                        message("Downloading update · {0} MiB", &[&(received / MIB)]).into()
                    }
                }
                Stage::Ready(_) => tr("Update verified and ready to install").into(),
                Stage::Preparing => tr("Preparing the update…").into(),
                Stage::Restart(_) => tr("Restarting Clippy…").into(),
                Stage::Idle => Default::default(),
            }
        };
    }

    pub(super) fn take_restart(&mut self) -> Option<PreparedAppImage> {
        match mem::take(&mut self.stage) {
            Stage::Restart(prepared) => Some(prepared),
            Stage::Downloading { cancel, .. } => {
                cancel.store(true, Ordering::Relaxed);
                None
            }
            _ => None,
        }
    }
}

pub(super) fn connect(window: &AppWindow) {
    window.on_download_update(|| use_app(App::download_appimage));
    window.on_cancel_update_download(|| use_app(App::cancel_appimage_download));
    window.on_install_update(|| use_app(App::prepare_appimage_install));
}

fn send(message: Message) {
    post(Event::Update(super::Message::AppImage(message)));
}

impl App {
    fn download_appimage(&mut self) {
        let Check::Available(release) = &self.update.check else {
            return;
        };
        let update = &mut self.update.appimage;
        if update.image.is_none() || !matches!(update.stage, Stage::Idle) {
            return;
        }
        update.notice = "";
        let offer = match release.offer(Installer::AppImage) {
            Ok(offer) => offer,
            Err(error) => {
                eprintln!("AppImage update asset unavailable: {error}");
                update.notice = "AppImage update is unavailable";
                self.show_update();
                return;
            }
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let parent = self.paths.data_dir.clone();
        let worker = thread::Builder::new()
            .name("clippy-update-download".into())
            .spawn(move || {
                let mut previous = Instant::now();
                let result = clippy_update::download(&offer, &parent, |received, total| {
                    if worker_cancel.load(Ordering::Relaxed) {
                        return ControlFlow::Break(());
                    }
                    if received == 0 || previous.elapsed() >= Duration::from_millis(250) {
                        send(Message::Progress(received, total));
                        previous = Instant::now();
                    }
                    ControlFlow::Continue(())
                });
                send(Message::Downloaded(result));
            });
        match worker {
            Ok(_) => {
                update.stage = Stage::Downloading {
                    cancel,
                    received: 0,
                    size: None,
                }
            }
            Err(error) => {
                eprintln!("Could not start the AppImage download: {error}");
                update.notice = "Could not download or verify the update";
            }
        }
        self.show_update();
    }

    fn cancel_appimage_download(&mut self) {
        if let Stage::Downloading { cancel, .. } = &self.update.appimage.stage {
            cancel.store(true, Ordering::Relaxed);
            self.show_update();
        }
    }

    fn prepare_appimage_install(&mut self) {
        if !matches!(self.update.appimage.stage, Stage::Ready(_)) {
            return;
        }
        if self.restart_is_busy() {
            self.update.appimage.notice = "Finish the current task before restarting to update";
            self.show_update();
            return;
        }
        let update = &mut self.update.appimage;
        let Stage::Ready(installer) = mem::replace(&mut update.stage, Stage::Preparing) else {
            unreachable!("只有验签后的安装动作可以准备替换");
        };
        let image = update
            .image
            .as_ref()
            .expect("运行中的 AppImage 已识别")
            .clone();
        update.notice = "";
        let worker = thread::Builder::new()
            .name("clippy-appimage-prepare".into())
            .spawn(move || {
                let prepared = image.prepare(&installer);
                send(Message::Prepared(Box::new((installer, prepared))));
            });
        if let Err(error) = worker {
            eprintln!("Could not prepare the update: {error}");
            update.stage = Stage::Idle;
            update.notice = "Could not prepare the AppImage update";
        }
        self.show_update();
    }

    pub(super) fn appimage_message(&mut self, message: Message) {
        let restart_is_busy = matches!(message, Message::Prepared(_)) && self.restart_is_busy();
        let update = &mut self.update.appimage;
        match message {
            Message::Progress(bytes, total) => {
                if let Stage::Downloading { received, size, .. } = &mut update.stage {
                    *received = bytes;
                    *size = total;
                }
            }
            Message::Downloaded(result) => {
                let cancelled = matches!(&update.stage, Stage::Downloading { cancel, .. } if cancel.load(Ordering::Relaxed));
                update.stage = Stage::Idle;
                if cancelled {
                    update.notice = "Update download cancelled";
                    return;
                }
                match result {
                    Ok(installer) => update.stage = Stage::Ready(installer),
                    Err(error) => {
                        eprintln!("AppImage download or signature check failed: {error}");
                        update.notice = "Could not download or verify the update";
                    }
                }
            }
            Message::Prepared(result) => {
                let (installer, prepared) = *result;
                update.stage = Stage::Ready(installer);
                match prepared {
                    Ok(_) if restart_is_busy => {
                        update.notice = "Finish the current task before restarting to update";
                    }
                    Ok(prepared) => match slint::quit_event_loop() {
                        Ok(()) => update.stage = Stage::Restart(prepared),
                        Err(error) => {
                            eprintln!("Could not quit before the update: {error}");
                            update.notice = "Could not prepare the AppImage update";
                        }
                    },
                    Err(error) => {
                        eprintln!("Could not stage the AppImage update: {error}");
                        update.notice = "Could not prepare the AppImage update";
                    }
                }
            }
        }
    }

    fn restart_is_busy(&self) -> bool {
        self.busy
            || self.file_dialog_pending
            || self.delayed_capture.running()
            || self.capture_selection.is_some()
            || self.capture_after_close.is_some()
            || self.longshot.is_some()
            || self.recordings.blocks_restart()
            || self.gnome_helper_busy
            || self.gnome_settings_pending.is_some()
            || self
                .archive_export
                .as_ref()
                .is_some_and(|worker| !worker.is_finished())
    }
}
