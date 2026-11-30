use super::{post, use_app, App, AppWindow, Check, Event, UpdateView};
use crate::locale::{message, tr};
use clippy_update::{
    appimage::{CurrentAppImage, InstallError as AppImageError, InstallOutcome, PreparedAppImage},
    deb::{CurrentDeb, InstallError as DebError, InstalledDeb},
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

#[derive(Clone)]
pub(super) enum Target {
    AppImage(CurrentAppImage),
    Deb(CurrentDeb),
}

impl Target {
    pub(super) fn detect() -> Option<Self> {
        CurrentAppImage::detect()
            .map(Self::AppImage)
            .or_else(|| CurrentDeb::detect().map(Self::Deb))
    }

    fn installer(&self) -> Installer {
        match self {
            Self::AppImage(_) => Installer::AppImage,
            Self::Deb(_) => Installer::Deb,
        }
    }
}

pub(in crate::app) enum Restart {
    AppImage(Box<PreparedAppImage>),
    Deb(InstalledDeb),
}

impl Restart {
    pub(in crate::app) fn finish(self) -> anyhow::Result<()> {
        match self {
            Self::AppImage(prepared) => {
                if let InstallOutcome::PreviousVersion(reason) = prepared.install()? {
                    eprintln!("The previous AppImage restarted after the update failed: {reason}");
                }
            }
            Self::Deb(installed) => installed.restart()?,
        }
        Ok(())
    }
}

pub(in crate::app) enum Message {
    Progress(u64, Option<u64>),
    Downloaded(Result<VerifiedInstaller, Error>),
    AppImagePrepared(Box<(VerifiedInstaller, Result<PreparedAppImage, AppImageError>)>),
    DebInstalled(Box<(VerifiedInstaller, Result<InstalledDeb, DebError>)>),
}

#[derive(Default)]
pub(super) struct Install {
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
    Applying(Installer),
    AwaitingRestart(InstalledDeb),
    Restart(Restart),
}

impl Install {
    pub(super) fn in_progress(&self) -> bool {
        !matches!(self.stage, Stage::Idle | Stage::Ready(_))
    }

    pub(super) fn system_installing(&self) -> bool {
        matches!(self.stage, Stage::Applying(Installer::Deb))
    }

    pub(super) fn show(&self, view: &mut UpdateView, has_target: bool) {
        view.operation_pending = self.in_progress();
        view.can_download = has_target && matches!(self.stage, Stage::Idle);
        view.restart_only = matches!(self.stage, Stage::AwaitingRestart(_));
        view.can_install = matches!(self.stage, Stage::Ready(_)) || view.restart_only;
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
                Stage::Applying(Installer::Deb) => {
                    tr("Installing with the system package manager…").into()
                }
                Stage::Applying(_) => tr("Preparing the update…").into(),
                Stage::AwaitingRestart(_) => {
                    tr("Update installed. Restart Clippy to finish.").into()
                }
                Stage::Restart(_) => tr("Restarting Clippy…").into(),
                Stage::Idle => Default::default(),
            }
        };
    }

    pub(super) fn take_restart(&mut self) -> Option<Restart> {
        match mem::take(&mut self.stage) {
            Stage::Restart(restart) => Some(restart),
            Stage::Downloading { cancel, .. } => {
                cancel.store(true, Ordering::Relaxed);
                None
            }
            _ => None,
        }
    }

    fn request_restart(&mut self, restart: Restart, busy: bool) {
        self.notice = if busy {
            "Finish the current task before restarting to update"
        } else {
            match slint::quit_event_loop() {
                Ok(()) => {
                    self.stage = Stage::Restart(restart);
                    return;
                }
                Err(error) => {
                    eprintln!("Could not quit before restarting to update: {error}");
                    "Could not restart Clippy to finish updating"
                }
            }
        };
        if let Restart::Deb(installed) = restart {
            self.stage = Stage::AwaitingRestart(installed);
        }
    }
}

pub(super) fn connect(window: &AppWindow) {
    window.on_download_update(|| use_app(App::download_update));
    window.on_cancel_update_download(|| use_app(App::cancel_update_download));
    window.on_install_update(|| use_app(App::install_update));
}

fn send(message: Message) {
    post(Event::Update(super::Message::Install(message)));
}

impl App {
    fn download_update(&mut self) {
        let Check::Available(available) = &self.update.check else {
            return;
        };
        let Some(target) = &available.target else {
            return;
        };
        let update = &mut self.update.install;
        if !matches!(update.stage, Stage::Idle) {
            return;
        }
        update.notice = "";
        let offer = match available.release.offer(target.installer()) {
            Ok(offer) => offer,
            Err(error) => {
                eprintln!("Update asset unavailable: {error}");
                update.notice = "No update package is available for this installation";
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
                eprintln!("Could not start the update download: {error}");
                update.notice = "Could not download or verify the update";
            }
        }
        self.show_update();
    }

    fn cancel_update_download(&mut self) {
        if let Stage::Downloading { cancel, .. } = &self.update.install.stage {
            cancel.store(true, Ordering::Relaxed);
            self.show_update();
        }
    }

    fn install_update(&mut self) {
        if !matches!(
            self.update.install.stage,
            Stage::Ready(_) | Stage::AwaitingRestart(_)
        ) {
            return;
        }
        if self.restart_is_busy() {
            self.update.install.notice = "Finish the current task before restarting to update";
            self.show_update();
            return;
        }
        let update = &mut self.update.install;
        update.notice = "";
        let installer = match mem::take(&mut update.stage) {
            Stage::Ready(installer) => installer,
            Stage::AwaitingRestart(installed) => {
                update.request_restart(Restart::Deb(installed), false);
                self.show_update();
                return;
            }
            _ => unreachable!("只有已安装或已验签的更新可以应用"),
        };
        let Check::Available(available) = &self.update.check else {
            unreachable!("仅可安装已检查的发行包");
        };
        let target = available.target.as_ref().expect("安装格式已识别").clone();
        let kind = target.installer();
        let worker = thread::Builder::new()
            .name("clippy-update-install".into())
            .spawn(move || match target {
                Target::AppImage(image) => {
                    let prepared = image.prepare(&installer);
                    send(Message::AppImagePrepared(Box::new((installer, prepared))));
                }
                Target::Deb(deb) => {
                    let installed = deb.install(&installer);
                    send(Message::DebInstalled(Box::new((installer, installed))));
                }
            });
        match worker {
            Ok(_) => update.stage = Stage::Applying(kind),
            Err(error) => {
                eprintln!("Could not start the installer: {error}");
                update.notice = "Could not start the update installer";
            }
        }
        self.show_update();
    }

    pub(super) fn install_message(&mut self, message: Message) {
        let restart_is_busy = matches!(
            message,
            Message::AppImagePrepared(_) | Message::DebInstalled(_)
        ) && self.restart_is_busy();
        let update = &mut self.update.install;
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
                        eprintln!("Update download or signature check failed: {error}");
                        update.notice = "Could not download or verify the update";
                    }
                }
            }
            Message::AppImagePrepared(result) => {
                let (installer, prepared) = *result;
                update.stage = Stage::Ready(installer);
                match prepared {
                    Ok(prepared) => update
                        .request_restart(Restart::AppImage(Box::new(prepared)), restart_is_busy),
                    Err(error) => {
                        eprintln!("Could not stage the AppImage update: {error}");
                        update.notice = "Could not prepare the AppImage update";
                    }
                }
            }
            Message::DebInstalled(result) => {
                let (installer, installed) = *result;
                match installed {
                    Ok(installed) => {
                        update.request_restart(Restart::Deb(installed), restart_is_busy)
                    }
                    Err(error) => {
                        eprintln!("Could not install the deb update: {error:#}");
                        update.stage = Stage::Ready(installer);
                        update.notice = match error {
                            DebError::Denied => "System package installation was denied",
                            DebError::NoUpgrade => {
                                "The system package is already at or above the downloaded version"
                            }
                            DebError::InvalidPackage => "The deb package does not match the update",
                            _ => "Could not install the deb update",
                        };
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
