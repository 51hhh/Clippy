use super::{post, use_app, App, AppWindow, Check, Event, UpdateView};
use crate::locale::{message, tr};
use clippy_platform::identity::DeploymentIdentity;
#[cfg(target_os = "macos")]
use clippy_update::macos::{
    CurrentMacApp, InstallError as MacError, InstallOutcome as MacOutcome, PreparedMacApp,
};
#[cfg(windows)]
use clippy_update::windows::{self, CurrentWindows, InstallError as WindowsError, Prepared};
#[cfg(target_os = "linux")]
use clippy_update::{
    appimage::{CurrentAppImage, InstallError as AppImageError, InstallOutcome, PreparedAppImage},
    deb::{CurrentDeb, InstallError as DebError, InstalledDeb},
};
use clippy_update::{Error, Installer, VerifiedInstaller};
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
    #[cfg(target_os = "linux")]
    AppImage(CurrentAppImage),
    #[cfg(target_os = "linux")]
    Deb(CurrentDeb),
    #[cfg(windows)]
    Windows(CurrentWindows),
    #[cfg(target_os = "macos")]
    MacApp(CurrentMacApp),
}

impl Target {
    pub(super) fn detect(_identity: &DeploymentIdentity) -> Option<Self> {
        #[cfg(target_os = "linux")]
        {
            CurrentAppImage::detect()
                .map(Self::AppImage)
                .or_else(|| CurrentDeb::detect().map(Self::Deb))
        }
        #[cfg(windows)]
        {
            CurrentWindows::detect().map(Self::Windows)
        }
        #[cfg(target_os = "macos")]
        {
            CurrentMacApp::detect(
                _identity.current_platform().application_id,
                env!("CARGO_PKG_VERSION"),
            )
            .map(Self::MacApp)
        }
    }

    fn installer(&self) -> Installer {
        match self {
            #[cfg(target_os = "linux")]
            Self::AppImage(_) => Installer::AppImage,
            #[cfg(target_os = "linux")]
            Self::Deb(_) => Installer::Deb,
            #[cfg(windows)]
            Self::Windows(current) => current.installer(),
            #[cfg(target_os = "macos")]
            Self::MacApp(current) => current.installer(),
        }
    }
}

pub(in crate::app) enum Restart {
    #[cfg(target_os = "linux")]
    AppImage(Box<PreparedAppImage>),
    #[cfg(target_os = "linux")]
    Deb(InstalledDeb),
    #[cfg(windows)]
    Windows(Box<(Prepared, VerifiedInstaller)>),
    #[cfg(target_os = "macos")]
    MacApp(Box<(PreparedMacApp, VerifiedInstaller)>),
}

impl Restart {
    pub(in crate::app) fn finish(self) -> anyhow::Result<()> {
        match self {
            #[cfg(target_os = "linux")]
            Self::AppImage(prepared) => {
                if let InstallOutcome::PreviousVersion(reason) = prepared.install()? {
                    eprintln!("The previous AppImage restarted after the update failed: {reason}");
                }
            }
            #[cfg(target_os = "linux")]
            Self::Deb(installed) => installed.restart()?,
            #[cfg(windows)]
            Self::Windows(restart) => {
                let (prepared, package) = *restart;
                prepared.start(package)?;
            }
            #[cfg(target_os = "macos")]
            Self::MacApp(restart) => {
                let (prepared, _) = *restart;
                if let MacOutcome::PreviousVersion(reason) = prepared.install()? {
                    eprintln!("The previous macOS app restarted after the update failed: {reason}");
                }
            }
        }
        Ok(())
    }
}

pub(in crate::app) enum Message {
    Progress(u64, Option<u64>),
    Downloaded(Result<VerifiedInstaller, Error>),
    #[cfg(target_os = "linux")]
    AppImagePrepared(Box<(VerifiedInstaller, Result<PreparedAppImage, AppImageError>)>),
    #[cfg(target_os = "linux")]
    DebInstalled(Box<(VerifiedInstaller, Result<InstalledDeb, DebError>)>),
    #[cfg(windows)]
    WindowsPrepared(Box<(VerifiedInstaller, Result<Prepared, WindowsError>)>),
    #[cfg(target_os = "macos")]
    MacPrepared(Box<(VerifiedInstaller, Result<PreparedMacApp, MacError>)>),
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
    #[cfg(target_os = "linux")]
    AwaitingRestart(InstalledDeb),
    Restart(Restart),
}

impl Install {
    pub(super) fn in_progress(&self) -> bool {
        !matches!(self.stage, Stage::Idle | Stage::Ready(_))
    }

    #[cfg(target_os = "linux")]
    pub(super) fn system_installing(&self) -> bool {
        matches!(self.stage, Stage::Applying(Installer::Deb))
    }

    pub(super) fn show(&self, view: &mut UpdateView, has_target: bool) {
        view.operation_pending = self.in_progress();
        view.can_download = has_target && matches!(self.stage, Stage::Idle);
        #[cfg(target_os = "linux")]
        {
            view.restart_only = matches!(self.stage, Stage::AwaitingRestart(_));
        }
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
                #[cfg(target_os = "linux")]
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
        match restart {
            #[cfg(target_os = "linux")]
            Restart::Deb(installed) => self.stage = Stage::AwaitingRestart(installed),
            #[cfg(target_os = "linux")]
            Restart::AppImage(_) => {}
            #[cfg(windows)]
            Restart::Windows(restart) => self.stage = Stage::Ready(restart.1),
            #[cfg(target_os = "macos")]
            Restart::MacApp(restart) => self.stage = Stage::Ready(restart.1),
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
        #[cfg(not(windows))]
        let parent = self.paths.data_dir.clone();
        let worker = thread::Builder::new()
            .name("clippy-update-download".into())
            .spawn(move || {
                #[cfg(windows)]
                let parent = match windows::download_root() {
                    Ok(parent) => parent,
                    Err(error) => {
                        send(Message::Downloaded(Err(error.into())));
                        return;
                    }
                };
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
        let ready = match &self.update.install.stage {
            Stage::Ready(_) => true,
            #[cfg(target_os = "linux")]
            Stage::AwaitingRestart(_) => true,
            _ => false,
        };
        if !ready {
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
            #[cfg(target_os = "linux")]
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
        #[cfg(target_os = "macos")]
        let data_dir = self.paths.data_dir.clone();
        let worker = thread::Builder::new()
            .name("clippy-update-install".into())
            .spawn(move || match target {
                #[cfg(target_os = "linux")]
                Target::AppImage(image) => {
                    let prepared = image.prepare(&installer);
                    send(Message::AppImagePrepared(Box::new((installer, prepared))));
                }
                #[cfg(target_os = "linux")]
                Target::Deb(deb) => {
                    let installed = deb.install(&installer);
                    send(Message::DebInstalled(Box::new((installer, installed))));
                }
                #[cfg(windows)]
                Target::Windows(current) => {
                    let prepared = current.prepare(&installer);
                    send(Message::WindowsPrepared(Box::new((installer, prepared))));
                }
                #[cfg(target_os = "macos")]
                Target::MacApp(current) => {
                    let prepared = current.prepare(&installer, &data_dir);
                    send(Message::MacPrepared(Box::new((installer, prepared))));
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
        let restart_is_busy = match &message {
            #[cfg(target_os = "linux")]
            Message::AppImagePrepared(_) | Message::DebInstalled(_) => self.restart_is_busy(),
            #[cfg(windows)]
            Message::WindowsPrepared(_) => self.restart_is_busy(),
            #[cfg(target_os = "macos")]
            Message::MacPrepared(_) => self.restart_is_busy(),
            _ => false,
        };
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
                } else {
                    match result {
                        Ok(installer) => update.stage = Stage::Ready(installer),
                        Err(error) => {
                            eprintln!("Update download or signature check failed: {error}");
                            update.notice = "Could not download or verify the update";
                        }
                    }
                }
            }
            #[cfg(target_os = "linux")]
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
            #[cfg(target_os = "linux")]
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
            #[cfg(windows)]
            Message::WindowsPrepared(result) => {
                let (installer, prepared) = *result;
                match prepared {
                    Ok(prepared) => update.request_restart(
                        Restart::Windows(Box::new((prepared, installer))),
                        restart_is_busy,
                    ),
                    Err(error) => {
                        eprintln!("Could not prepare the Windows update: {error:#}");
                        update.stage = Stage::Ready(installer);
                        update.notice = match error {
                            WindowsError::NoUpgrade => {
                                "The system package is already at or above the downloaded version"
                            }
                            WindowsError::Package => {
                                "The Windows package does not match the update"
                            }
                            _ => "Could not prepare the Windows update",
                        };
                    }
                }
            }
            #[cfg(target_os = "macos")]
            Message::MacPrepared(result) => {
                let (installer, prepared) = *result;
                match prepared {
                    Ok(prepared) => update.request_restart(
                        Restart::MacApp(Box::new((prepared, installer))),
                        restart_is_busy,
                    ),
                    Err(error) => {
                        eprintln!("Could not prepare the macOS update: {error:#}");
                        update.stage = Stage::Ready(installer);
                        update.notice = match error {
                            MacError::Location(error)
                                if matches!(
                                    error.kind(),
                                    std::io::ErrorKind::PermissionDenied
                                        | std::io::ErrorKind::ReadOnlyFilesystem
                                ) =>
                            {
                                "Move Clippy to a writable folder to install updates"
                            }
                            _ => "Could not prepare the macOS update",
                        };
                    }
                }
            }
        }
    }

    fn restart_is_busy(&self) -> bool {
        #[cfg(target_os = "linux")]
        let helper_busy = self.gnome_helper_busy;
        #[cfg(not(target_os = "linux"))]
        let helper_busy = false;
        let desktop_busy = helper_busy || self.settings_save_pending.is_some();
        self.busy
            || self.file_dialog_pending
            || self.delayed_capture.running()
            || self.capture_selection.is_some()
            || self.capture_after_close.is_some()
            || self.longshot.is_some()
            || self.recordings.blocks_restart()
            || desktop_busy
            || self
                .archive_export
                .as_ref()
                .is_some_and(|worker| !worker.is_finished())
    }
}
