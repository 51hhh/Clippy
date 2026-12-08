use super::{post, preview_document, use_app, App, Event};
use crate::{locale::message, AppWindow, UpdateView};
use clippy_platform::identity::{DeploymentIdentity, DistributionChannel};
use clippy_update::{Error, Release, Version};
use std::thread;

mod install;

#[cfg(not(target_os = "macos"))]
pub(super) fn startup_status(identity: &DeploymentIdentity) -> &'static str {
    #[cfg(windows)]
    if identity.channel == DistributionChannel::Production {
        return clippy_update::windows::restart_status();
    }
    #[cfg(target_os = "linux")]
    if identity.channel == DistributionChannel::Production
        && clippy_update::appimage::previous_version_restarted()
        && clippy_update::appimage::CurrentAppImage::detect().is_some()
    {
        return "Update failed. The previous version is running.";
    }
    ""
}

#[cfg(windows)]
pub(super) fn handle_windows_update(
    identity: &DeploymentIdentity,
    paths: &clippy_platform::paths::AppPaths,
) -> anyhow::Result<bool> {
    use clippy_platform::instance::Instance;
    use clippy_update::windows::{self, InstallError, UpdateHandoff};

    if identity.channel != DistributionChannel::Production {
        return Ok(false);
    }
    let Some(handoff) = UpdateHandoff::receive()? else {
        windows::cleanup_finished();
        return Ok(false);
    };
    let result = (|| {
        handoff.wait_for_app()?;
        let instance = Instance::acquire_for(&paths.data_dir, identity)?;
        if matches!(instance, Instance::Forwarded) {
            return Err(InstallError::Running);
        }
        handoff.install()
    })();
    handoff.finish(result)?;
    Ok(true)
}

#[cfg(target_os = "linux")]
pub(super) fn acknowledge_startup_in_event_loop(identity: &DeploymentIdentity) {
    if identity.channel == DistributionChannel::Production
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

#[cfg(target_os = "macos")]
pub(super) fn begin_macos_startup(
    identity: &'static DeploymentIdentity,
    paths: &clippy_platform::paths::AppPaths,
) -> std::io::Result<Option<clippy_update::macos::Startup>> {
    (identity.channel == DistributionChannel::Production)
        .then(|| {
            clippy_update::macos::Startup::begin(
                &paths.data_dir,
                identity.current_platform().application_id,
                env!("CARGO_PKG_VERSION"),
            )
        })
        .transpose()
}

#[cfg(target_os = "macos")]
pub(super) fn acknowledge_macos_startup_in_event_loop(
    acknowledgement: clippy_update::macos::StartupAcknowledgement,
) {
    slint::Timer::single_shot(std::time::Duration::ZERO, || {
        if let Err(error) = acknowledgement.confirm() {
            eprintln!("Could not confirm macOS startup: {error}");
        }
    });
}

pub(super) enum Message {
    Checked(Result<Option<Box<Available>>, Error>),
    Install(install::Message),
}

pub(super) struct Available {
    release: Release,
    target: Option<install::Target>,
    notes_document: Option<preview_document::Document>,
}

fn prepare_release_notes(notes: &str) -> (String, Option<preview_document::Document>) {
    (
        crate::truncate_preview(notes, preview_document::MAX_MARKUP_BYTES),
        preview_document::markdown_with_links(notes),
    )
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
    install: install::Install,
}

impl State {
    pub(super) fn show(&self, window: &AppWindow, identity: &DeploymentIdentity) {
        let mut view = window.get_update_view();
        view.enabled = identity.channel == DistributionChannel::Production;
        view.checking = matches!(self.check, Check::Checking);
        view.current = matches!(self.check, Check::Current);
        view.failed = matches!(self.check, Check::Failed);
        view.available = Default::default();
        view.notes = Default::default();
        view.notes_document = Default::default();
        view.notes_plain = Default::default();
        view.notes_prose_count = 0;
        view.install_status = Default::default();
        view.can_download = false;
        view.can_cancel = false;
        view.can_install = false;
        view.restart_only = false;
        view.release_url = "https://github.com/51hhh/Clippy/releases/latest".into();
        if let Check::Available(available) = &self.check {
            let release = &available.release;
            let (notes_text, _) = prepare_release_notes(release.notes());
            view.available = message("Clippy {0} is available", &[release.version()]).into();
            view.notes = notes_text.into();
            if let Some(doc) = &available.notes_document {
                view.notes_plain = doc.plain_text().into();
                view.notes_prose_count = doc.prose_block_count();
                view.notes_document = doc.clone().into_model();
            }
        }
        self.install.show(
            &mut view,
            matches!(&self.check, Check::Available(available) if available.target.is_some()),
        );
        window.set_update_view(view);
    }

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
    install::connect(window);
}

impl App {
    fn check_for_updates(&mut self) {
        if self.identity.channel != DistributionChannel::Production
            || matches!(self.update.check, Check::Checking)
        {
            return;
        }
        if self.update.install.in_progress() {
            return;
        }
        self.update.install = install::Install::default();
        let identity = self.identity;
        let started = thread::Builder::new()
            .name("clippy-update-check".into())
            .spawn(move || {
                let current =
                    Version::parse(env!("CARGO_PKG_VERSION")).expect("应用版本是合法 SemVer");
                let result = clippy_update::check(&current).map(|release| {
                    release.map(|release| {
                        let notes_document = preview_document::markdown_with_links(release.notes());
                        Box::new(Available {
                            release,
                            target: install::Target::detect(identity),
                            notes_document,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_changelog_renders_without_1600_char_truncation() {
        let mut long_notes = String::from("# Clippy v2.1.0\n\n> [!NOTE]\n> Streaming notes.\n\n");
        for idx in 1..=60 {
            long_notes.push_str(&format!(
                "- Item **{idx}**: release entry with [docs](https://github.com/51hhh/Clippy) and [unsafe](javascript:alert(1))\n"
            ));
        }
        assert!(long_notes.chars().count() > 3000);

        let (plain_fallback, doc) = prepare_release_notes(&long_notes);
        assert!(plain_fallback.contains("Item **60**"));
        let doc = doc.expect("changelog markdown should parse into rich document");
        assert!(doc.plain_text().contains("Item 60:"));
        assert!(!doc.plain_text().contains("javascript:"));
        assert!(doc.prose_block_count() > 50);
    }
}
