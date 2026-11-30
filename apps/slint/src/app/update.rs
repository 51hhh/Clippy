use super::{post, use_app, App, Event};
use crate::{locale::message, AppWindow, UpdateView};
use clippy_platform::identity::{DeploymentIdentity, DistributionChannel};
use clippy_update::{Error, Release, Version};
use std::thread;

#[cfg(target_os = "linux")]
mod install;

pub(super) fn startup_status(_identity: &DeploymentIdentity) -> &'static str {
    #[cfg(target_os = "linux")]
    if _identity.channel == DistributionChannel::Production
        && clippy_update::appimage::previous_version_restarted()
        && clippy_update::appimage::CurrentAppImage::detect().is_some()
    {
        return "Update failed. The previous version is running.";
    }
    ""
}

pub(super) fn acknowledge_startup_in_event_loop(_identity: &DeploymentIdentity) {
    #[cfg(target_os = "linux")]
    if _identity.channel == DistributionChannel::Production
        && clippy_update::appimage::startup_acknowledgement_pending()
    {
        slint::Timer::single_shot(std::time::Duration::ZERO, || {
            if let Err(error) =
                clippy_update::appimage::acknowledge_startup(env!("CARGO_PKG_VERSION"))
            {
                eprintln!("Could not confirm AppImage startup: {error}");
            }
        });
    }
}

pub(super) enum Message {
    Checked(Result<Option<Box<Available>>, Error>),
    #[cfg(target_os = "linux")]
    Install(install::Message),
}

pub(super) struct Available {
    release: Release,
    #[cfg(target_os = "linux")]
    target: Option<install::Target>,
}

#[derive(Default)]
enum Check {
    #[default]
    Idle,
    Checking,
    Current,
    Available(Box<Available>),
    Failed,
}

#[derive(Default)]
pub(super) struct State {
    check: Check,
    #[cfg(target_os = "linux")]
    install: install::Install,
}

impl State {
    pub(super) fn show(&self, window: &AppWindow, identity: &DeploymentIdentity) {
        let mut view = UpdateView {
            enabled: identity.channel == DistributionChannel::Production,
            checking: matches!(self.check, Check::Checking),
            current: matches!(self.check, Check::Current),
            failed: matches!(self.check, Check::Failed),
            ..Default::default()
        };
        if let Check::Available(available) = &self.check {
            let release = &available.release;
            view.available = message("Clippy {0} is available", &[release.version()]).into();
            view.notes = release
                .notes()
                .chars()
                .take(1600)
                .collect::<String>()
                .into();
        }
        #[cfg(target_os = "linux")]
        self.install.show(
            &mut view,
            matches!(&self.check, Check::Available(available) if available.target.is_some()),
        );
        window.set_update_view(view);
    }

    #[cfg(target_os = "linux")]
    pub(super) fn take_restart(&mut self) -> Option<install::Restart> {
        self.install.take_restart()
    }

    #[cfg(target_os = "linux")]
    pub(super) fn system_installing(&self) -> bool {
        self.install.system_installing()
    }
}

pub(super) fn connect(window: &AppWindow) {
    window.on_check_for_updates(|| use_app(App::check_for_updates));
    #[cfg(target_os = "linux")]
    install::connect(window);
}

impl App {
    fn check_for_updates(&mut self) {
        if self.identity.channel != DistributionChannel::Production
            || matches!(self.update.check, Check::Checking)
        {
            return;
        }
        #[cfg(target_os = "linux")]
        {
            if self.update.install.in_progress() {
                return;
            }
            self.update.install = install::Install::default();
        }
        let started = thread::Builder::new()
            .name("clippy-update-check".into())
            .spawn(|| {
                let current =
                    Version::parse(env!("CARGO_PKG_VERSION")).expect("应用版本是合法 SemVer");
                let result = clippy_update::check(&current).map(|release| {
                    release.map(|release| {
                        Box::new(Available {
                            release,
                            #[cfg(target_os = "linux")]
                            target: install::Target::detect(),
                        })
                    })
                });
                post(Event::Update(Message::Checked(result)));
            });
        self.update.check = match started {
            Ok(_) => Check::Checking,
            Err(error) => {
                eprintln!("Could not start the update check: {error}");
                Check::Failed
            }
        };
        self.show_update();
    }

    pub(super) fn update_message(&mut self, message: Message) {
        match message {
            Message::Checked(result) => {
                self.update.check = match result {
                    Ok(None) => Check::Current,
                    Ok(Some(available)) => Check::Available(available),
                    Err(error) => {
                        eprintln!("Update check failed: {error}");
                        Check::Failed
                    }
                };
            }
            #[cfg(target_os = "linux")]
            Message::Install(message) => self.install_message(message),
        }
        self.show_update();
    }

    fn show_update(&self) {
        if let Some(window) = &self.window {
            self.update.show(window, self.identity);
        }
    }
}
