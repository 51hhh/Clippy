use crate::{Installer, VerifiedInstaller};
use futures_lite::{future, StreamExt};
use std::{
    env, io,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::Duration,
};
use zbus::{zvariant::OwnedObjectPath, Connection, Proxy};

const EXECUTABLE: &str = "/usr/bin/clippy-app";
const DPKG: &str = "/usr/bin/dpkg";
const DPKG_QUERY: &str = "/usr/bin/dpkg-query";
const DPKG_DEB: &str = "/usr/bin/dpkg-deb";
const PACKAGE: &str = "clippy";
const ARCHITECTURE: &str = "amd64";
const SERVICE: &str = "org.freedesktop.PackageKit";
const MANAGER: &str = "/org/freedesktop/PackageKit";
const EXIT_SUCCESS: u32 = 1;
const ERROR_NOT_AUTHORIZED: u32 = 48;
const PACKAGEKIT_TIMEOUT: Duration = Duration::from_secs(300);

#[zbus::proxy(
    interface = "org.freedesktop.PackageKit.Transaction",
    default_service = "org.freedesktop.PackageKit",
    gen_blocking = false
)]
trait PackageKitTransaction {
    fn set_hints(&self, hints: &[&str]) -> zbus::Result<()>;

    #[zbus(allow_interactive_auth)]
    fn install_files(&self, transaction_flags: u64, full_paths: &[&str]) -> zbus::Result<()>;
}

#[derive(thiserror::Error, Debug)]
pub enum InstallError {
    #[error("The downloaded deb package name, version or architecture does not match the update")]
    InvalidPackage,
    #[error("Clippy is not installed as a configured deb package")]
    NotInstalled,
    #[error("The system package is already at or above the downloaded version")]
    NoUpgrade,
    #[error("The system did not authorize the package installation")]
    Denied,
    #[error("PackageKit disconnected before completing the installation")]
    Disconnected,
    #[error("PackageKit transaction ended with status {exit}: {details:?}")]
    Transaction {
        exit: u32,
        details: Option<(u32, String)>,
    },
    #[error("The package manager did not configure the requested Clippy version")]
    NotConfigured,
    #[error("Could not read or restart the installed Clippy package")]
    Io(#[from] io::Error),
    #[error("Could not communicate with the system package manager: {0}")]
    PackageKit(#[from] zbus::Error),
}

#[derive(Clone)]
pub struct CurrentDeb {
    executable: PathBuf,
}

pub struct InstalledDeb {
    executable: PathBuf,
    version: String,
}

impl CurrentDeb {
    pub fn detect() -> Option<Self> {
        let executable = env::current_exe().ok()?;
        if executable != Path::new(EXECUTABLE) || installed_version(&executable).is_err() {
            return None;
        }
        Some(Self { executable })
    }

    pub fn install(&self, candidate: &VerifiedInstaller) -> Result<InstalledDeb, InstallError> {
        if candidate.installer() != Installer::Deb {
            return Err(InstallError::InvalidPackage);
        }
        let version = candidate.version().to_string();
        let package = Command::new(DPKG_DEB)
            .arg("--show")
            .arg("--showformat=${Package}\t${Version}\t${Architecture}\n")
            .arg(candidate.path())
            .output()?;
        if !package.status.success() || !matching_package(&package.stdout, &version, ARCHITECTURE) {
            return Err(InstallError::InvalidPackage);
        }

        let current = installed_version(&self.executable)?;
        let ordering = Command::new(DPKG)
            .args(["--compare-versions", &current, "lt", &version])
            .output()?;
        match ordering.status.code() {
            Some(0) => {}
            Some(1) => return Err(InstallError::NoUpgrade),
            _ => return Err(command_error(ordering).into()),
        }

        let path = candidate.path().to_str().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "PackageKit paths must be UTF-8",
            )
        })?;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(install_with_packagekit(path))?;

        if installed_version(&self.executable).ok().as_deref() != Some(version.as_str()) {
            return Err(InstallError::NotConfigured);
        }
        Ok(InstalledDeb {
            executable: self.executable.clone(),
            version,
        })
    }
}

impl InstalledDeb {
    pub fn restart(self) -> Result<(), InstallError> {
        if installed_version(&self.executable)? != self.version {
            return Err(InstallError::NotConfigured);
        }
        Command::new(self.executable).spawn()?;
        Ok(())
    }
}

fn matching_package(bytes: &[u8], version: &str, architecture: &str) -> bool {
    let Ok(row) = std::str::from_utf8(bytes) else {
        return false;
    };
    row.strip_suffix('\n')
        .and_then(parse_fields)
        .is_some_and(|(name, actual, arch)| {
            (name, actual, arch) == (PACKAGE, version, architecture)
        })
}

fn installed_version(executable: &Path) -> Result<String, InstallError> {
    let owner = Command::new(DPKG_QUERY)
        .arg("--search")
        .arg(executable)
        .output()?;
    if !owner.status.success() {
        return Err(InstallError::NotInstalled);
    }
    let owner = String::from_utf8_lossy(&owner.stdout);
    let path = executable.to_str().expect("Clippy deb 使用固定 UTF-8 入口");
    if !owner.lines().any(|line| {
        line.split_once(": ")
            .is_some_and(|(name, file)| matches!(name, "clippy" | "clippy:amd64") && file == path)
    }) {
        return Err(InstallError::NotInstalled);
    }
    let package = Command::new(DPKG_QUERY)
        .arg("--show")
        .arg("--showformat=${Status}\t${Version}\t${Architecture}\n")
        .arg(PACKAGE)
        .output()?;
    if !package.status.success() {
        return Err(InstallError::NotInstalled);
    }
    let status = std::str::from_utf8(&package.stdout)
        .ok()
        .and_then(|row| row.strip_suffix('\n'))
        .and_then(parse_fields);
    let Some(("install ok installed", version, ARCHITECTURE)) = status else {
        return Err(InstallError::NotInstalled);
    };
    Ok(version.into())
}

fn parse_fields(row: &str) -> Option<(&str, &str, &str)> {
    let (name, rest) = row.split_once('\t')?;
    let (version, arch) = rest.split_once('\t')?;
    Some((name, version, arch))
}

fn command_error(output: Output) -> io::Error {
    io::Error::other(format!(
        "dpkg version comparison failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim_end()
    ))
}

async fn install_with_packagekit(path: &str) -> Result<(), InstallError> {
    tokio::time::timeout(PACKAGEKIT_TIMEOUT, run_packagekit_transaction(path))
        .await
        .map_err(|_| {
            InstallError::Io(io::Error::new(
                io::ErrorKind::TimedOut,
                "PackageKit transaction timed out",
            ))
        })?
}

async fn run_packagekit_transaction(path: &str) -> Result<(), InstallError> {
    let bus = Connection::system().await?;
    let manager = Proxy::new(&bus, SERVICE, MANAGER, SERVICE).await?;
    let mut owners = manager.receive_owner_changed().await?;
    let reply = manager.call_method("CreateTransaction", &()).await?;
    let owner = reply
        .header()
        .sender()
        .ok_or(InstallError::Disconnected)?
        .to_owned();
    let transaction: OwnedObjectPath = reply.body().deserialize()?;
    let proxy = PackageKitTransactionProxy::builder(&bus)
        .destination(owner.clone())?
        .path(transaction)?
        .build()
        .await?;
    let mut signals = proxy.inner().receive_all_signals().await?;
    proxy.set_hints(&["interactive=true"]).await?;
    // 本地 deb 的 Minisign 已由 Clippy 校验，系统仍会按本地包安装策略要求授权。
    proxy.install_files(0, &[path]).await?;

    enum Reply {
        Signal(Option<zbus::Message>),
        OwnerChanged(bool),
    }
    let mut details = None;
    loop {
        let reply = future::race(async { Reply::Signal(signals.next().await) }, async {
            Reply::OwnerChanged(owners.next().await.flatten().as_ref() == Some(&owner))
        })
        .await;
        match reply {
            Reply::OwnerChanged(true) => continue,
            Reply::OwnerChanged(false) | Reply::Signal(None) => {
                return Err(InstallError::Disconnected);
            }
            Reply::Signal(Some(signal)) => match signal.header().member().map(|name| name.as_str())
            {
                Some("ErrorCode") => details = Some(signal.body().deserialize::<(u32, String)>()?),
                Some("Finished") => {
                    let (exit, _runtime): (u32, u32) = signal.body().deserialize()?;
                    return match details {
                        Some((ERROR_NOT_AUTHORIZED, _)) => Err(InstallError::Denied),
                        None if exit == EXIT_SUCCESS => Ok(()),
                        _ => Err(InstallError::Transaction { exit, details }),
                    };
                }
                _ => {}
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_signed_release_must_match_all_debian_control_fields() {
        let matches = |fields| matching_package(fields, "0.2.1+build.4", ARCHITECTURE);
        assert!(matches(b"clippy\t0.2.1+build.4\tamd64\n"));
        assert!(!matches(b"another-app\t0.2.1+build.4\tamd64\n"));
        assert!(!matches(b"clippy\t0.2.1\tamd64\n"));
        assert!(!matches(b"clippy\t0.2.1+build.4\tarm64\n"));
        assert!(!matches(b"clippy\t0.2.1+build.4\tamd64\nother\n"));
    }
}
