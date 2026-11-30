use crate::{
    decode_envelope,
    macos_bundle::{self as bundle, EXECUTABLE, NAME},
    unix_launch::{wait_for_startup, STARTUP_LIMIT},
    Error, Installer, VerifiedInstaller, Version, RELEASE_PUBLIC_KEY,
};
use minisign_verify::PublicKey;
use std::{
    env,
    ffi::CString,
    fs::{self, File, Metadata, Permissions},
    io,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use tempfile::TempDir;

pub use crate::unix_launch::StartError;

const TRANSACTION_PREFIX: &str = ".clippy-macos-";
const LAUNCH_LOCK: &str = ".macos-update-launch.lock";
const READY_DIR: &str = "CLIPPY_MACOS_UPDATE_READY_DIR";
const READY_VERSION: &str = "CLIPPY_MACOS_UPDATE_READY_VERSION";
const RESTORED: &str = "CLIPPY_MACOS_UPDATE_RESTORED";

#[cfg(target_arch = "aarch64")]
const HOST_INSTALLER: Installer = Installer::MacArm64;
#[cfg(target_arch = "x86_64")]
const HOST_INSTALLER: Installer = Installer::MacX64;

#[derive(thiserror::Error, Debug)]
pub enum InstallError {
    #[error("The signed package does not match this application")]
    Package,
    #[error("The application bundle could not be validated")]
    Bundle(#[source] io::Error),
    #[error("The application location could not be staged")]
    Location(#[source] io::Error),
    #[error("The installed application changed while preparing the update")]
    OriginalChanged,
    #[error(transparent)]
    Archive(#[from] Error),
    #[error("Could not prepare or replace the application")]
    Io(#[from] io::Error),
    #[error("The update did not start ({reason}); the previous app is at {}", backup.display())]
    Restore {
        backup: PathBuf,
        reason: StartError,
        #[source]
        source: io::Error,
    },
    #[error("Could not restart the previous application after the update failed ({reason})")]
    Relaunch {
        reason: StartError,
        #[source]
        source: StartError,
    },
}

#[derive(Clone)]
pub struct CurrentMacApp {
    path: PathBuf,
    id: &'static str,
    version: Version,
    original: Metadata,
    executable: Metadata,
}

impl CurrentMacApp {
    pub fn detect(id: &'static str, version: &str) -> Option<Self> {
        Self::identify(&env::current_exe().ok()?, id, Version::parse(version).ok()?).ok()
    }

    fn identify(executable: &Path, id: &'static str, version: Version) -> io::Result<Self> {
        let executable = fs::canonicalize(executable)?;
        let path = executable
            .ancestors()
            .nth(3)
            .filter(|path| path.extension().is_some_and(|extension| extension == "app"))
            .filter(|path| path.join(EXECUTABLE) == executable)
            .ok_or_else(|| bundle::invalid("Clippy is not running from an installed .app"))?;
        bundle::inspect(path, id, &version, HOST_INSTALLER)?;
        Ok(Self {
            path: path.to_owned(),
            id,
            version,
            original: path.symlink_metadata()?,
            executable: executable.symlink_metadata()?,
        })
    }

    pub fn installer(&self) -> Installer {
        HOST_INSTALLER
    }

    pub fn prepare(
        &self,
        package: &VerifiedInstaller,
        data_dir: &Path,
    ) -> Result<PreparedMacApp, InstallError> {
        let key = decode_envelope(RELEASE_PUBLIC_KEY, PublicKey::decode)
            .expect("打包时固定的稳定频道公钥是有效的");
        self.prepare_with_key(package, data_dir, &key)
    }

    fn prepare_with_key(
        &self,
        package: &VerifiedInstaller,
        data_dir: &Path,
        key: &PublicKey,
    ) -> Result<PreparedMacApp, InstallError> {
        let version = package.version();
        if package.installer() != self.installer() || !version.cmp_precedence(&self.version).is_gt()
        {
            return Err(InstallError::Package);
        }
        self.ensure_original()?;
        let directory = tempfile::Builder::new()
            .prefix(TRANSACTION_PREFIX)
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(self.parent())
            .map_err(InstallError::Location)?;
        bundle::unpack_signed(
            File::open(package.path())?,
            directory.path(),
            key,
            &package.signature,
        )?;
        let candidate = directory.path().join(NAME);
        bundle::inspect(&candidate, self.id, version, HOST_INSTALLER)
            .and_then(|()| verify_code_signature(&candidate))
            .map_err(InstallError::Bundle)?;
        sync_directories(directory.path(), self.parent())?;

        // 原实例仍持有单实例锁。先占住启动交接，再让应用退出。
        let launch_lock = lock_launch(data_dir)?;
        self.ensure_original()?;
        Ok(PreparedMacApp {
            current: self.clone(),
            directory,
            version: version.clone(),
            _launch_lock: launch_lock,
        })
    }

    fn parent(&self) -> &Path {
        self.path.parent().expect("应用包的规范路径有父目录")
    }

    fn ensure_original(&self) -> Result<(), InstallError> {
        let original = self.path.symlink_metadata()?;
        let executable = self.path.join(EXECUTABLE).symlink_metadata()?;
        if !original.is_dir()
            || !same_object(&original, &self.original)
            || !executable.is_file()
            || !same_object(&executable, &self.executable)
            || executable.modified()? != self.executable.modified()?
            || executable.len() != self.executable.len()
        {
            return Err(InstallError::OriginalChanged);
        }
        Ok(())
    }
}

pub struct PreparedMacApp {
    current: CurrentMacApp,
    directory: TempDir,
    version: Version,
    _launch_lock: File,
}

pub enum InstallOutcome {
    Updated,
    PreviousVersion(StartError),
}

impl PreparedMacApp {
    pub fn install(self) -> Result<InstallOutcome, InstallError> {
        self.install_with_timeout(STARTUP_LIMIT)
    }

    fn install_with_timeout(self, timeout: Duration) -> Result<InstallOutcome, InstallError> {
        self.current.ensure_original()?;
        let original = &self.current.path;
        let staged = self.directory.path().join(NAME);
        let incoming = staged.symlink_metadata()?;
        if let Err(error) = swap_bundles(&staged, original) {
            self.current.ensure_original()?;
            return self.restart_previous(error.into(), timeout);
        }
        let startup = (|| {
            sync_directories(self.directory.path(), self.current.parent())?;
            self.start(&self.version, false, timeout)
        })();
        let Err(reason) = startup else {
            return Ok(InstallOutcome::Updated);
        };

        let restored = (|| {
            if !same_object(&original.symlink_metadata()?, &incoming)
                || !same_object(&staged.symlink_metadata()?, &self.current.original)
            {
                return Err(bundle::invalid(
                    "The application changed after the exchange",
                ));
            }
            swap_bundles(&staged, original)
        })();
        if let Err(source) = restored {
            return Err(InstallError::Restore {
                backup: self.directory.keep().join(NAME),
                reason,
                source,
            });
        }
        if let Err(error) = sync_directories(self.directory.path(), self.current.parent()) {
            eprintln!("Could not sync the restored application directory: {error}");
        }
        self.restart_previous(reason, timeout)
    }

    fn restart_previous(
        &self,
        reason: StartError,
        timeout: Duration,
    ) -> Result<InstallOutcome, InstallError> {
        match self.start(&self.current.version, true, timeout) {
            Ok(()) => Ok(InstallOutcome::PreviousVersion(reason)),
            Err(source) => Err(InstallError::Relaunch { reason, source }),
        }
    }

    fn start(
        &self,
        version: &Version,
        restored: bool,
        timeout: Duration,
    ) -> Result<(), StartError> {
        let mut child = Command::new(self.current.path.join(EXECUTABLE))
            .current_dir(self.current.parent())
            .process_group(0)
            .stdin(Stdio::null())
            .env(READY_DIR, self.directory.path())
            .env(READY_VERSION, version.to_string())
            .env(RESTORED, if restored { "1" } else { "0" })
            .arg("--open")
            .spawn()?;
        wait_for_startup(
            &mut child,
            &self.directory.path().join(receipt(restored)),
            timeout,
        )
    }
}

fn verify_code_signature(path: &Path) -> io::Result<()> {
    let check = Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict", "--all-architectures"])
        .arg(path)
        .output()?;
    if check.status.success() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            String::from_utf8_lossy(&check.stderr).trim().to_owned(),
        ))
    }
}

fn same_object(left: &Metadata, right: &Metadata) -> bool {
    left.dev() == right.dev() && left.ino() == right.ino()
}

fn swap_bundles(staged: &Path, installed: &Path) -> io::Result<()> {
    let staged = CString::new(staged.as_os_str().as_bytes())?;
    let installed = CString::new(installed.as_os_str().as_bytes())?;
    // SAFETY: 路径在调用期间有效。内核交换同盘的两个目录，保留原包供启动失败时恢复。
    if unsafe { libc::renamex_np(staged.as_ptr(), installed.as_ptr(), libc::RENAME_SWAP) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn sync_directories(transaction: &Path, parent: &Path) -> io::Result<()> {
    File::open(transaction)?.sync_all()?;
    File::open(parent)?.sync_all()
}

fn lock_launch(data_dir: &Path) -> io::Result<File> {
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(data_dir.join(LAUNCH_LOCK))?;
    lock.lock()?;
    Ok(lock)
}

pub enum Startup {
    Ordinary(File),
    Restart(StartupAcknowledgement),
}

impl Startup {
    pub fn begin(data_dir: &Path, id: &'static str, version: &str) -> io::Result<Self> {
        let Some(directory) = env::var_os(READY_DIR).map(PathBuf::from) else {
            return lock_launch(data_dir).map(Self::Ordinary);
        };
        if env::var_os(READY_VERSION).as_deref() != Some(version.as_ref()) {
            return Err(bundle::invalid(
                "The launched application version does not match the update",
            ));
        }
        let installed = CurrentMacApp::detect(id, version)
            .ok_or_else(|| bundle::invalid("The update did not launch the expected .app"))?;
        let metadata = directory.symlink_metadata()?;
        // SAFETY: geteuid 只读取本进程的有效用户 ID。
        let user = unsafe { libc::geteuid() };
        if directory.parent() != Some(installed.parent())
            || !directory
                .file_name()
                .is_some_and(|name| name.as_bytes().starts_with(TRANSACTION_PREFIX.as_bytes()))
            || !metadata.is_dir()
            || metadata.uid() != user
            || metadata.mode() & 0o077 != 0
        {
            return Err(bundle::invalid("The update directory is not private"));
        }
        let restored = env::var_os(RESTORED).as_deref() == Some("1".as_ref());
        Ok(Self::Restart(StartupAcknowledgement {
            receipt: directory.join(receipt(restored)),
            restored,
        }))
    }

    pub fn after_instance(self) -> Option<StartupAcknowledgement> {
        match self {
            Self::Ordinary(_) => None,
            Self::Restart(acknowledgement) => Some(acknowledgement),
        }
    }
}

fn receipt(restored: bool) -> &'static str {
    if restored {
        "restored-ready"
    } else {
        "ready"
    }
}

pub struct StartupAcknowledgement {
    receipt: PathBuf,
    restored: bool,
}

impl StartupAcknowledgement {
    pub fn restored(&self) -> bool {
        self.restored
    }

    pub fn confirm(self) -> io::Result<()> {
        File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(self.receipt)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
