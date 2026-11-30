use crate::{Installer, VerifiedInstaller};
use std::{
    env,
    fs::{self, File, Metadata, Permissions},
    io::{self, Read, Seek},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

const TRANSACTION_PREFIX: &str = ".clippy-appimage-";
const READY_DIR: &str = "CLIPPY_APPIMAGE_READY_DIR";
const READY_VERSION: &str = "CLIPPY_APPIMAGE_READY_VERSION";
const RESTORED: &str = "CLIPPY_APPIMAGE_RESTORED";
const READY: &str = "ready";
const STARTUP_LIMIT: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub struct CurrentAppImage {
    file: PathBuf,
    app_dir: PathBuf,
    original: Metadata,
}

#[derive(thiserror::Error, Debug)]
pub enum InstallError {
    #[error("The signed download is not an executable AppImage")]
    InvalidInstaller,
    #[error("The original AppImage changed during preparation")]
    OriginalChanged,
    #[error("Could not prepare or replace the AppImage")]
    Io(#[from] io::Error),
    #[error("The update did not start ({reason}); the previous AppImage is at {}", backup.display())]
    Restore {
        backup: PathBuf,
        reason: StartError,
        #[source]
        source: io::Error,
    },
    #[error("Could not restart the previous AppImage after the update failed ({reason})")]
    Relaunch {
        reason: StartError,
        #[source]
        source: io::Error,
    },
}

#[derive(thiserror::Error, Debug)]
pub enum StartError {
    #[error("Could not start the replacement AppImage or sync its directory")]
    Io(#[from] io::Error),
    #[error("The replacement AppImage exited before confirming startup ({0})")]
    Exited(ExitStatus),
    #[error("The replacement AppImage did not confirm startup in time")]
    Timeout,
}

pub enum InstallOutcome {
    Updated,
    PreviousVersion(StartError),
}

pub struct PreparedAppImage {
    current: CurrentAppImage,
    directory: TempDir,
    version: String,
}

impl CurrentAppImage {
    pub fn detect() -> Option<Self> {
        let app_dir = fs::canonicalize(env::var_os("APPDIR")?).ok()?;
        let executable = fs::canonicalize(env::current_exe().ok()?).ok()?;
        if executable != app_dir.join("usr/bin/clippy-app") {
            return None;
        }
        let file = fs::canonicalize(env::var_os("APPIMAGE")?).ok()?;
        let mut original = File::open(&file).ok()?;
        let metadata = original.metadata().ok()?;
        if !metadata.is_file()
            || metadata.mode() & 0o111 == 0
            || !has_appimage_header(&mut original).ok()?
        {
            return None;
        }
        Some(Self {
            file,
            app_dir,
            original: metadata,
        })
    }

    pub fn prepare(&self, installer: &VerifiedInstaller) -> Result<PreparedAppImage, InstallError> {
        if installer.installer() != Installer::AppImage {
            return Err(InstallError::InvalidInstaller);
        }
        let mut incoming = File::open(installer.path())?;
        if !has_appimage_header(&mut incoming)? {
            return Err(InstallError::InvalidInstaller);
        }
        let mut existing = File::open(&self.file)?;
        let original = existing.metadata()?;
        if !same_file(&original, &self.original) {
            return Err(InstallError::OriginalChanged);
        }
        let directory = tempfile::Builder::new()
            .prefix(TRANSACTION_PREFIX)
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(self.parent())?;
        validate_transaction(directory.path(), self.parent())?;
        let mode = original.mode() & 0o777;
        stage_file(&mut incoming, &directory.path().join("next"), mode)?;
        stage_file(&mut existing, &directory.path().join("previous"), mode)?;
        sync_directory(directory.path())?;
        sync_directory(self.parent())?;
        Ok(PreparedAppImage {
            current: self.clone(),
            directory,
            version: installer.version().to_string(),
        })
    }

    fn parent(&self) -> &Path {
        self.file.parent().expect("AppImage 的规范路径有父目录")
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.file);
        command
            .current_dir(self.parent())
            .process_group(0)
            .stdin(Stdio::null());
        // 显式 --appimage-extract-and-run 不会把原参数传给包内程序。
        if self
            .app_dir
            .file_name()
            .is_some_and(|dir| dir.as_encoded_bytes().starts_with(b"appimage_extracted_"))
        {
            command.env("APPIMAGE_EXTRACT_AND_RUN", "1");
        }
        for key in [
            "APPIMAGE",
            "APPDIR",
            "OWD",
            "ARGV0",
            READY_DIR,
            READY_VERSION,
            RESTORED,
        ] {
            command.env_remove(key);
        }
        // AppRun 会给新包设置自己的依赖路径，不能把旧挂载目录带入新进程。
        for key in [
            "PATH",
            "LD_LIBRARY_PATH",
            "XDG_DATA_DIRS",
            "PYTHONHOME",
            "PYTHONPATH",
            "PERLLIB",
            "GSETTINGS_SCHEMA_DIR",
            "QT_PLUGIN_PATH",
            "GST_PLUGIN_SYSTEM_PATH",
            "GST_PLUGIN_SYSTEM_PATH_1_0",
        ] {
            if let Some(value) = env::var_os(key) {
                let clean = env::join_paths(
                    env::split_paths(&value).filter(|path| !path.starts_with(&self.app_dir)),
                )
                .expect("切分后的路径段不含分隔符");
                if clean.is_empty() {
                    command.env_remove(key);
                } else {
                    command.env(key, clean);
                }
            }
        }
        command
    }

    fn relaunch_previous(&self, reason: StartError) -> Result<InstallOutcome, InstallError> {
        match self.command().env(RESTORED, "1").arg("--open").spawn() {
            Ok(_) => Ok(InstallOutcome::PreviousVersion(reason)),
            Err(source) => Err(InstallError::Relaunch { reason, source }),
        }
    }
}

impl PreparedAppImage {
    pub fn install(self) -> Result<InstallOutcome, InstallError> {
        self.install_with_timeout(STARTUP_LIMIT)
    }

    fn install_with_timeout(self, timeout: Duration) -> Result<InstallOutcome, InstallError> {
        let original = &self.current.file;
        self.ensure_original()?;
        if let Err(error) = fs::rename(self.directory.path().join("next"), original) {
            self.ensure_original()?;
            return self.current.relaunch_previous(error.into());
        }
        let restarted = (|| {
            sync_directory(self.current.parent())?;
            let mut child = self
                .current
                .command()
                .env(READY_DIR, self.directory.path())
                .env(READY_VERSION, &self.version)
                .spawn()?;
            wait_for_startup(&mut child, &self.directory.path().join(READY), timeout)
        })();
        let Err(reason) = restarted else {
            return Ok(InstallOutcome::Updated);
        };

        let backup = self.directory.path().join("previous");
        if let Err(source) = fs::rename(&backup, original) {
            let backup = self.directory.keep().join("previous");
            return Err(InstallError::Restore {
                backup,
                reason,
                source,
            });
        }
        if let Err(error) = sync_directory(self.current.parent()) {
            eprintln!("Could not sync the restored AppImage directory: {error}");
        }
        self.current.relaunch_previous(reason)
    }

    fn ensure_original(&self) -> Result<(), InstallError> {
        let metadata = self.current.file.symlink_metadata()?;
        if same_file(&metadata, &self.current.original) {
            Ok(())
        } else {
            Err(InstallError::OriginalChanged)
        }
    }
}

pub fn startup_acknowledgement_pending() -> bool {
    env::var_os(READY_DIR).is_some()
}

pub fn acknowledge_startup(version: &str) -> io::Result<()> {
    let Some(directory) = env::var_os(READY_DIR).map(PathBuf::from) else {
        return Ok(());
    };
    if env::var_os(READY_VERSION).as_deref() != Some(version.as_ref()) {
        return Err(io::Error::other(
            "The started AppImage version differs from the signed update",
        ));
    }
    let current = CurrentAppImage::detect()
        .ok_or_else(|| io::Error::other("Cannot identify the restarted AppImage"))?;
    validate_transaction(&directory, current.parent())?;
    File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(directory.join(READY))?;
    Ok(())
}

fn validate_transaction(directory: &Path, parent: &Path) -> io::Result<()> {
    let metadata = directory.symlink_metadata()?;
    // SAFETY: geteuid 只读取本进程的有效用户 ID。
    let uid = unsafe { libc::geteuid() };
    if directory.parent() != Some(parent)
        || !directory.file_name().is_some_and(|name| {
            name.as_encoded_bytes()
                .starts_with(TRANSACTION_PREFIX.as_bytes())
        })
        || !metadata.is_dir()
        || metadata.uid() != uid
        || metadata.mode() & 0o022 != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Invalid private AppImage transaction directory",
        ));
    }
    Ok(())
}

pub fn previous_version_restarted() -> bool {
    env::var_os(RESTORED).as_deref() == Some("1".as_ref())
}

fn has_appimage_header(file: &mut File) -> io::Result<bool> {
    let mut bytes = [0; 11];
    match file.read_exact(&mut bytes) {
        Ok(()) => {
            file.rewind()?;
            Ok(bytes[..4] == *b"\x7fELF" && bytes[8..] == *b"AI\x02")
        }
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error),
    }
}

fn same_file(file: &Metadata, original: &Metadata) -> bool {
    file.is_file()
        && file.dev() == original.dev()
        && file.ino() == original.ino()
        && file.len() == original.len()
        && file.mtime() == original.mtime()
        && file.mtime_nsec() == original.mtime_nsec()
        && file.ctime() == original.ctime()
        && file.ctime_nsec() == original.ctime_nsec()
}

fn stage_file(source: &mut File, to: &Path, mode: u32) -> io::Result<()> {
    let mut output = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(to)?;
    io::copy(source, &mut output)?;
    output.set_permissions(Permissions::from_mode(mode))?;
    output.sync_all()
}

fn sync_directory(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

fn wait_for_startup(child: &mut Child, ready: &Path, timeout: Duration) -> Result<(), StartError> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Err(StartError::Exited(status)),
            Ok(None) => {}
            Err(error) => {
                stop_launch(child);
                return Err(error.into());
            }
        }
        if ready.is_file() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            stop_launch(child);
            return Err(StartError::Timeout);
        }
        thread::sleep(Duration::from_millis(25));
    }
}

fn stop_launch(child: &mut Child) {
    // SAFETY: 进程组由 command() 为本次启动创建，子进程尚未被 wait 回收。
    if unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) } != 0 {
        let _ = child.kill();
    }
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Version;

    const ORIGINAL: &[u8] = b"\x7fELF\x02\x01\x01\x00AI\x02old";
    const UPDATE: &[u8] = b"\x7fELF\x02\x01\x01\x00AI\x02new";

    fn current_image(parent: &Path) -> CurrentAppImage {
        let file = parent.join("Clippy.AppImage");
        fs::write(&file, ORIGINAL).unwrap();
        fs::set_permissions(&file, Permissions::from_mode(0o751)).unwrap();
        let original = file.metadata().unwrap();
        CurrentAppImage {
            file,
            original,
            app_dir: parent.join("appdir"),
        }
    }

    fn verified_test_image(parent: &Path, bytes: &[u8]) -> VerifiedInstaller {
        let directory = TempDir::new_in(parent).unwrap();
        let path = directory.path().join("verified.AppImage");
        fs::write(&path, bytes).unwrap();
        VerifiedInstaller {
            _directory: directory,
            path,
            installer: Installer::AppImage,
            version: Version::new(0, 2, 1),
        }
    }

    #[test]
    fn preparation_preserves_permissions_and_cannot_overwrite_a_changed_original() {
        let location = TempDir::new().unwrap();
        let image = current_image(location.path());
        let bundle = verified_test_image(location.path(), UPDATE);
        let prepared = image.prepare(&bundle).unwrap();
        let staging = prepared.directory.path().to_path_buf();
        for (filename, bytes) in [("previous", ORIGINAL), ("next", UPDATE)] {
            let staged = staging.join(filename);
            assert_eq!(fs::read(&staged).unwrap(), bytes);
            assert_eq!(staged.metadata().unwrap().mode() & 0o777, 0o751);
        }
        assert_eq!(fs::read(&image.file).unwrap(), ORIGINAL);
        let other = location.path().join("other.AppImage");
        fs::write(&other, UPDATE).unwrap();
        fs::rename(other, &image.file).unwrap();
        assert!(matches!(
            prepared.install(),
            Err(InstallError::OriginalChanged)
        ));
        assert_eq!(fs::read(&image.file).unwrap(), UPDATE);
        assert!(!staging.exists());
    }

    #[test]
    fn a_signed_asset_with_a_different_file_format_is_rejected_before_staging() {
        let location = TempDir::new().unwrap();
        let image = current_image(location.path());
        let bundle = verified_test_image(location.path(), b"bad header");
        assert!(matches!(
            image.prepare(&bundle),
            Err(InstallError::InvalidInstaller)
        ));
        assert_eq!(fs::read(&image.file).unwrap(), ORIGINAL);
    }

    #[test]
    fn restart_keeps_the_extracted_runtime_mode() {
        let location = TempDir::new().unwrap();
        let mut image = current_image(location.path());
        image.app_dir = location.path().join("appimage_extracted_fixture");
        assert!(image.command().get_envs().any(|(key, value)| {
            key == "APPIMAGE_EXTRACT_AND_RUN" && value == Some("1".as_ref())
        }));
    }

    #[test]
    fn startup_requires_acknowledgement_from_a_running_child() {
        let location = TempDir::new().unwrap();
        let marker = location.path().join(READY);
        let start = |script: &str| {
            Command::new("/bin/sh")
                .args(["-c", script, "start", marker.to_str().unwrap()])
                .process_group(0)
                .spawn()
                .unwrap()
        };
        let timeout = Duration::from_millis(200);
        assert!(matches!(
            wait_for_startup(&mut start("exit 23"), &marker, timeout),
            Err(StartError::Exited(status)) if status.code() == Some(23)
        ));
        assert!(matches!(
            wait_for_startup(&mut start("exec /bin/sleep 10"), &marker, timeout),
            Err(StartError::Timeout)
        ));
        let mut child = start(": > \"$1\"; exec /bin/sleep 10");
        let result = wait_for_startup(&mut child, &marker, timeout);
        if result.is_ok() {
            stop_launch(&mut child);
        }
        assert!(result.is_ok());
    }
}
