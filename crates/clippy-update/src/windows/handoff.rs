use super::{
    normalize_windows_installer_path, signed_version, validate_package, wide, CurrentWindows,
    InstallError, InstallOutcome, Kind, WindowsVersion, APP, MAX_PATH_UNITS,
};
use crate::{decode_envelope, VerifiedInstaller, Version, MAX_INSTALLER_BYTES, RELEASE_PUBLIC_KEY};
use minisign_verify::{PublicKey, Signature};
use serde::{Deserialize, Serialize};
use std::{
    env,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{self, Command, Stdio},
    ptr::null_mut,
    time::{Duration, SystemTime},
};
use tempfile::TempPath;
use windows_sys::{
    w,
    Win32::{
        Foundation::{ERROR_INVALID_PARAMETER, FILETIME, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Storage::FileSystem::FILE_SHARE_READ,
        System::Threading::{
            GetCurrentProcess, GetProcessTimes, OpenProcess, WaitForSingleObject, CREATE_NO_WINDOW,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        },
        UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK},
    },
};

const HELPER_ARG: &str = "--apply-windows-update";
const RESTART_STATUS: &str = "CLIPPY_WINDOWS_UPDATE_RESULT";
const HANDOFF_STATE: &str = "handoff-process.json";
const MAX_JOB_BYTES: u64 = 256 * 1024;
const ORPHAN_STAGING_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

pub fn download_root() -> io::Result<PathBuf> {
    let root = staging_root()?;
    // 包含签名公开包和临时程序。用 LocalAppData 的继承权限让 Windows Installer 服务读取包。
    fs::create_dir_all(&root)?;
    Ok(root)
}

fn staging_root() -> io::Result<PathBuf> {
    dirs::data_local_dir()
        .map(|path| path.join("com.clippy.app").join("updates"))
        .ok_or_else(|| io::Error::other("Windows LocalAppData is unavailable"))
}

pub struct Prepared {
    current: CurrentWindows,
    helper: TempPath,
}

impl CurrentWindows {
    pub fn prepare(&self, package: &VerifiedInstaller) -> Result<Prepared, InstallError> {
        if self.installer() != package.installer() {
            return Err(InstallError::Package);
        }
        let expected = signed_version(package.version())?;
        self.validate_upgrade(expected)?;
        validate_package(self.kind, package.path(), expected)?;

        let mut helper = tempfile::Builder::new()
            .prefix("handoff-")
            .suffix(".exe")
            .tempfile_in(package._directory.path())?;
        // Windows 会锁定运行中的 exe，临时副本让安装器能替换原路径的文件。
        io::copy(&mut File::open(&self.executable)?, helper.as_file_mut())?;
        helper.as_file().sync_all()?;
        Ok(Prepared {
            current: self.clone(),
            helper: helper.into_temp_path(),
        })
    }
}

impl Prepared {
    pub fn start(self, mut package: VerifiedInstaller) -> Result<(), InstallError> {
        let job = Job {
            parent: ProcessStamp::current()?,
            executable: self.current.executable.as_os_str().encode_wide().collect(),
            installed: self.current.version,
            kind: self.current.kind,
            version: package.version().to_string(),
            signature: package.signature_envelope.clone(),
        };
        let payload = serde_json::to_vec(&job).map_err(io::Error::other)?;
        let result = spawn_helper(self.helper, &mut package, &payload);
        if let Err(error) = result {
            if self.current.confirms_version(self.current.version) {
                restart(&self.current.executable, "failed")?;
            }
            return Err(error.into());
        }
        Ok(())
    }
}

fn spawn_helper(
    helper: TempPath,
    package: &mut VerifiedInstaller,
    payload: &[u8],
) -> io::Result<()> {
    if payload.len() as u64 > MAX_JOB_BYTES {
        return Err(io::Error::other("Windows update handoff is too large"));
    }
    let helper = helper.keep().map_err(|error| error.error)?;
    let mut child = Command::new(helper)
        .arg(HELPER_ARG)
        .stdin(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    let dispatch = (|| {
        // 即使更新进程崩溃，下次启动也能用这条记录判定暂存目录已无使用者。
        let stamp = ProcessStamp::of(child.id(), child.as_raw_handle().cast())?;
        let state = serde_json::to_vec(&stamp).map_err(io::Error::other)?;
        fs::write(package._directory.path().join(HANDOFF_STATE), state)?;
        child
            .stdin
            .take()
            .expect("安装交接通过 stdin 接收")
            .write_all(payload)
    })();
    if let Err(error) = dispatch {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    package._directory.disable_cleanup(true);
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Job {
    parent: ProcessStamp,
    executable: Vec<u16>,
    installed: WindowsVersion,
    kind: Kind,
    version: String,
    signature: String,
}

pub struct UpdateHandoff {
    directory: PathBuf,
    job: Job,
    current: CurrentWindows,
    version: Version,
}

impl UpdateHandoff {
    pub fn receive() -> Result<Option<Self>, InstallError> {
        if !env::args_os().nth(1).is_some_and(|arg| arg == HELPER_ARG) {
            return Ok(None);
        }
        let helper = fs::canonicalize(env::current_exe()?)?;
        let directory = helper.parent().ok_or(InstallError::Package)?;
        if !is_staging_directory(directory)?
            || !helper
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("handoff-") && name.ends_with(".exe"))
        {
            return Err(InstallError::Package);
        }

        let mut payload = Vec::new();
        io::stdin()
            .lock()
            .take(MAX_JOB_BYTES + 1)
            .read_to_end(&mut payload)?;
        if payload.len() as u64 > MAX_JOB_BYTES {
            return Err(InstallError::Package);
        }
        let job: Job = serde_json::from_slice(&payload).map_err(io::Error::other)?;
        if job.executable.len() >= MAX_PATH_UNITS || job.executable.contains(&0) {
            return Err(InstallError::Package);
        }
        let executable = PathBuf::from(OsString::from_wide(&job.executable));
        if !executable.is_absolute() || !executable.file_name().is_some_and(|name| name == APP) {
            return Err(InstallError::Package);
        }
        let version = Version::parse(&job.version).map_err(|_| InstallError::Package)?;
        let current = CurrentWindows {
            executable,
            kind: job.kind,
            version: job.installed,
        };
        Ok(Some(Self {
            directory: directory.to_path_buf(),
            job,
            current,
            version,
        }))
    }

    pub fn wait_for_app(&self) -> Result<(), InstallError> {
        if self.job.parent.wait(15_000)? {
            Ok(())
        } else {
            Err(InstallError::Io(io::Error::new(
                io::ErrorKind::TimedOut,
                "Clippy did not exit",
            )))
        }
    }

    pub fn install(&self) -> Result<InstallOutcome, InstallError> {
        let expected = signed_version(&self.version)?;
        self.current.validate_upgrade(expected)?;
        let name = self.current.installer().file_name(&self.version);
        let path = self.directory.join(&name);
        // 锁定验签使用的文件，直到安装器退出前都不能覆盖或删除。
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)?;
        verify_payload(&file, &name, &self.job.signature)?;
        let installer_path = normalize_windows_installer_path(&path);
        validate_package(self.current.kind, &installer_path, expected)?;
        self.current.install(&installer_path, expected)
    }

    pub fn finish(self, result: Result<InstallOutcome, InstallError>) -> io::Result<()> {
        let installer = self.current.installer().file_name(&self.version);
        let _ = fs::remove_file(self.directory.join(installer));
        cleanup_staging_leftovers(&self.directory);
        match result {
            Ok(InstallOutcome::Installed) => restart(&self.current.executable, "installed"),
            Ok(InstallOutcome::RestartWindows) => {
                notify("Restart Windows to finish installing Clippy.");
                Ok(())
            }
            Err(error) => {
                eprintln!("Clippy Windows update failed: {error:#}");
                let current = CurrentWindows::at(&self.current.executable)
                    .ok()
                    .flatten()
                    .filter(|install| {
                        install.kind == self.current.kind
                            && (matches!(error, InstallError::NoUpgrade)
                                || install.version == self.current.version)
                    });
                match (error, current) {
                    (InstallError::Running, _) => notify("Close Clippy before installing the update."),
                    (InstallError::NoUpgrade, Some(registered)) => return restart(&registered.executable, "installed"),
                    (InstallError::Cancelled, Some(registered)) => return restart(&registered.executable, "cancelled"),
                    (_, Some(registered)) => return restart(&registered.executable, "failed"),
                    _ => notify("Clippy could not finish installing the update. Check Windows Installed apps."),
                }
                Ok(())
            }
        }
    }
}

fn verify_payload(mut file: &File, name: &str, encoded: &str) -> Result<(), InstallError> {
    let key = decode_envelope(RELEASE_PUBLIC_KEY, PublicKey::decode)
        .expect("打包时固定的稳定频道公钥是有效的");
    let signature = decode_envelope(encoded, Signature::decode).ok_or(InstallError::Package)?;
    if signature
        .trusted_comment()
        .split_once("\tfile:")
        .map(|(_, value)| value)
        != Some(name)
        || file.metadata()?.len() > MAX_INSTALLER_BYTES
    {
        return Err(InstallError::Package);
    }
    let mut verifier = key
        .verify_stream(&signature)
        .map_err(|_| InstallError::Package)?;
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        verifier.update(&buffer[..count]);
    }
    verifier.finalize().map_err(|_| InstallError::Package)
}

fn restart(executable: &Path, status: &str) -> io::Result<()> {
    let mut command = Command::new(executable);
    command.env(RESTART_STATUS, status);
    if status != "installed" {
        command.arg("--open");
    }
    match command.spawn() {
        Ok(_) => Ok(()),
        Err(error) => {
            notify("Clippy could not restart. Open Clippy from the Start menu.");
            Err(error)
        }
    }
}

fn notify(message: &str) {
    // 这时主应用已退出，由更新进程显示需要用户处理的结果。
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(message).as_ptr(),
            w!("Clippy"),
            MB_OK | MB_ICONINFORMATION,
        )
    };
}

pub fn restart_status() -> &'static str {
    match env::var(RESTART_STATUS).as_deref() {
        Ok("cancelled") => "Update installation cancelled",
        Ok("failed") => "Could not install the Windows update",
        _ => "",
    }
}

fn is_staging_directory(path: &Path) -> io::Result<bool> {
    let root = fs::canonicalize(staging_root()?)?;
    Ok(path.parent() == Some(root.as_path())
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(".clippy-update-")))
}

fn cleanup_staging_leftovers(directory: &Path) {
    let current_helper = env::current_exe()
        .ok()
        .and_then(|path| fs::canonicalize(path).ok());
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name == HANDOFF_STATE {
            continue;
        }
        let path = entry.path();
        if current_helper
            .as_ref()
            .is_some_and(|helper| fs::canonicalize(&path).ok().as_ref() == Some(helper))
        {
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(&path) {
            if meta.is_file() && !meta.file_type().is_symlink() {
                let _ = fs::remove_file(&path);
            }
        }
    }
}

fn is_expired_orphan(path: &Path, max_age: Duration) -> bool {
    fs::symlink_metadata(path)
        .ok()
        .filter(|meta| meta.is_dir() && !meta.file_type().is_symlink())
        .and_then(|meta| meta.modified().ok())
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .is_some_and(|age| age >= max_age)
}

pub fn cleanup_finished() {
    let Ok(root) = staging_root().and_then(fs::canonicalize) else {
        return;
    };
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let wait = if env::var_os(RESTART_STATUS).is_some() {
        1_000
    } else {
        0
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() || file_type.is_symlink() {
            continue;
        }
        let Ok(path) = fs::canonicalize(entry.path()) else {
            continue;
        };
        if !is_staging_directory(&path).unwrap_or(false) {
            continue;
        }
        let Ok(marker) = File::open(path.join(HANDOFF_STATE)) else {
            if is_expired_orphan(&path, ORPHAN_STAGING_MAX_AGE) {
                let _ = fs::remove_dir_all(&path);
            }
            continue;
        };
        let Ok(process) = serde_json::from_reader::<_, ProcessStamp>(marker.take(256)) else {
            if is_expired_orphan(&path, ORPHAN_STAGING_MAX_AGE) {
                let _ = fs::remove_dir_all(&path);
            }
            continue;
        };
        if process.wait(wait).unwrap_or(false) {
            let _ = fs::remove_dir_all(path);
        }
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct ProcessStamp {
    id: u32,
    created: u64,
}

impl ProcessStamp {
    fn current() -> io::Result<Self> {
        Self::of(process::id(), unsafe { GetCurrentProcess() })
    }

    fn of(id: u32, process: HANDLE) -> io::Result<Self> {
        Ok(Self {
            id,
            created: creation_time(process)?,
        })
    }

    fn wait(self, milliseconds: u32) -> io::Result<bool> {
        let raw = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                self.id,
            )
        };
        if raw.is_null() {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
                Ok(true)
            } else {
                Err(error)
            };
        }
        // 持有原进程句柄并核对创建时刻，避免 PID 重用后等错进程。
        let _process = unsafe { OwnedHandle::from_raw_handle(raw.cast()) };
        if creation_time(raw)? != self.created {
            return Ok(true);
        }
        match unsafe { WaitForSingleObject(raw, milliseconds) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

fn creation_time(process: HANDLE) -> io::Result<u64> {
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    if unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}
