use super::{post, App, Event};
use crate::{locale::message, AppWindow, UpdateView};
use clippy_platform::identity::{DeploymentIdentity, DistributionChannel};
use clippy_update::{Error, Release, Version};
use std::thread;

#[derive(Default)]
pub(super) enum State {
    #[default]
    Idle,
    Checking,
    Current,
    Available(Release),
    Failed,
}

impl State {
    pub(super) fn show(&self, window: &AppWindow, identity: &DeploymentIdentity) {
        let mut view = UpdateView {
            enabled: identity.channel == DistributionChannel::Production,
            checking: matches!(self, Self::Checking),
            current: matches!(self, Self::Current),
            failed: matches!(self, Self::Failed),
            ..Default::default()
        };
        if let Self::Available(release) = self {
            view.available = message("Clippy {0} is available", &[release.version()]).into();
            view.notes = release
                .notes()
                .chars()
                .take(1600)
                .collect::<String>()
                .into();
        }
        window.set_update_view(view);
    }
}

impl App {
    pub(super) fn check_for_updates(&mut self) {
        if self.identity.channel != DistributionChannel::Production
            || matches!(self.update, State::Checking)
        {
            return;
        }
        let started = thread::Builder::new()
            .name("clippy-update-check".into())
            .spawn(|| {
                let current =
                    Version::parse(env!("CARGO_PKG_VERSION")).expect("应用版本是合法 SemVer");
                post(Event::UpdateChecked(clippy_update::check(&current)));
            });
        self.update = match started {
            Ok(_) => State::Checking,
            Err(error) => {
                eprintln!("Could not start the update check: {error}");
                State::Failed
            }
        };
        if let Some(window) = &self.window {
            self.update.show(window, self.identity);
        }
    }

    pub(super) fn update_checked(&mut self, result: Result<Option<Release>, Error>) {
        self.update = match result {
            Ok(None) => State::Current,
            Ok(Some(release)) => State::Available(release),
            Err(error) => {
                eprintln!("Update check failed: {error}");
                State::Failed
            }
        };
        if let Some(window) = &self.window {
            self.update.show(window, self.identity);
        }
    }
}
