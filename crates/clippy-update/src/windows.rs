use super::{Installer, Version};
use serde::{Deserialize, Serialize};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs, io,
    os::windows::{ffi::OsStrExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    ptr::{null, null_mut},
};
use windows_sys::{
    core::PCWSTR,
    w,
    Win32::{
        Foundation::{
            ERROR_CANCELLED, ERROR_INSTALL_USEREXIT, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS,
            ERROR_SUCCESS_REBOOT_INITIATED, ERROR_SUCCESS_REBOOT_REQUIRED,
        },
        Globalization::{CompareStringOrdinal, CSTR_EQUAL},
        Storage::FileSystem::{
            GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO,
        },
        System::{
            ApplicationInstallationAndServicing::{
                MsiCloseHandle, MsiDatabaseOpenViewW, MsiEnumRelatedProductsW, MsiGetProductInfoW,
                MsiInstallProductW, MsiOpenDatabaseW, MsiRecordGetStringW, MsiSetInternalUI,
                MsiViewExecute, MsiViewFetch, INSTALLUILEVEL_BASIC, MSIDBOPEN_READONLY, MSIHANDLE,
            },
            Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY},
        },
    },
};

mod handoff;
pub use handoff::{cleanup_finished, download_root, restart_status, Prepared, UpdateHandoff};

const APP: &str = "clippy-app.exe";
const MSI_FAMILY: &str = "{FD731BCF-0B99-5F17-9EEE-900E4DF2CB97}";
const NSIS_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Clippy");
const NSIS_DIRECTORY: PCWSTR = w!(r"Software\clippy\Clippy");
const MAX_PATH_UNITS: usize = 32_768;
type WindowsVersion = (u16, u16, u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Kind {
    Nsis,
    Msi,
}

impl Kind {
    fn installer(self) -> Installer {
        match self {
            Self::Nsis => Installer::Nsis,
            Self::Msi => Installer::Msi,
        }
    }
}

#[derive(Clone)]
pub struct CurrentWindows {
    executable: PathBuf,
    kind: Kind,
    version: WindowsVersion,
}

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error("The installed Clippy no longer matches the selected update")]
    Changed,
    #[error("The system installation is already at or above the downloaded version")]
    NoUpgrade,
    #[error("The Windows package does not match the update")]
    Package,
    #[error("The Windows installer cancelled the update")]
    Cancelled,
    #[error("The Windows installer returned {0}")]
    System(u32),
    #[error("The installer did not register the expected Clippy version")]
    NotInstalled,
    #[error("Clippy is already running")]
    Running,
    #[error("The Windows update handoff failed")]
    Io(#[from] io::Error),
}

#[derive(Debug)]
pub enum InstallOutcome {
    Installed,
    RestartWindows,
}

fn normalize_windows_installer_path(path: &Path) -> PathBuf {
    PathBuf::from(crate::strip_windows_verbatim_prefix(
        &path.to_string_lossy(),
    ))
}

impl CurrentWindows {
    pub fn detect() -> Option<Self> {
        Self::at(&env::current_exe().ok()?).ok().flatten()
    }

    pub fn installer(&self) -> Installer {
        self.kind.installer()
    }

    fn at(executable: &Path) -> io::Result<Option<Self>> {
        let path = fs::canonicalize(executable)?;
        match (nsis_at(&path), msi_at(&path)?) {
            (Some(install), None) | (None, Some(install)) => Ok(Some(install)),
            _ => Ok(None),
        }
    }

    fn validate_upgrade(&self, expected: WindowsVersion) -> Result<(), InstallError> {
        let current = Self::at(&self.executable)?.ok_or(InstallError::Changed)?;
        if current.kind != self.kind {
            return Err(InstallError::Changed);
        }
        if current.version >= expected {
            return Err(InstallError::NoUpgrade);
        }
        if current.version != self.version {
            return Err(InstallError::Changed);
        }
        Ok(())
    }

    fn confirms_version(&self, expected: WindowsVersion) -> bool {
        Self::at(&self.executable)
            .ok()
            .flatten()
            .is_some_and(|install| install.kind == self.kind && install.version == expected)
    }

    fn install(
        &self,
        package: &Path,
        expected: WindowsVersion,
    ) -> Result<InstallOutcome, InstallError> {
        let package = normalize_windows_installer_path(package);
        let directory = normalize_windows_installer_path(
            self.executable.parent().expect("登记的应用路径有父目录"),
        );
        let code = match self.kind {
            Kind::Nsis => {
                // NSIS 将 /D= 后的全部字符解释为目录，须在最后并保留路径中的空格。
                let mut location = OsString::from("/D=");
                location.push(&directory);
                Command::new(&package)
                    .args(["/P", "/NS"])
                    .raw_arg(location)
                    .status()?
                    .code()
                    .expect("Windows 安装器退出时总有退出码") as u32
            }
            Kind::Msi => {
                let mut properties = OsString::from("REBOOT=ReallySuppress INSTALLDIR=\"");
                properties.push(&directory);
                properties.push("\"");
                // 原程序已退出，安装器可用自己的进度、取消和系统授权窗口。
                unsafe {
                    MsiSetInternalUI(INSTALLUILEVEL_BASIC, null_mut());
                    MsiInstallProductW(wide(&package).as_ptr(), wide(properties).as_ptr())
                }
            }
        };
        match code {
            ERROR_SUCCESS if self.confirms_version(expected) => Ok(InstallOutcome::Installed),
            ERROR_SUCCESS => Err(InstallError::NotInstalled),
            ERROR_SUCCESS_REBOOT_REQUIRED | ERROR_SUCCESS_REBOOT_INITIATED => {
                Ok(InstallOutcome::RestartWindows)
            }
            ERROR_INSTALL_USEREXIT | ERROR_CANCELLED => Err(InstallError::Cancelled),
            1 if self.kind == Kind::Nsis => Err(InstallError::Cancelled),
            error => Err(InstallError::System(error)),
        }
    }
}

fn nsis_at(running: &Path) -> Option<CurrentWindows> {
    let actual = PathBuf::from(registry_text(NSIS_DIRECTORY, null())?);
    let recorded = registry_text(NSIS_KEY, w!("InstallLocation"))?;
    let executable = actual.join(APP);
    let icon = registry_text(NSIS_KEY, w!("DisplayIcon"))?;
    if registry_text(NSIS_KEY, w!("Publisher"))?.to_str()? != "clippy"
        || !same_path(Path::new(recorded.to_str()?.trim_matches('"')), &actual)
        || !same_path(Path::new(icon.to_str()?.trim_matches('"')), running)
        || !same_path(&executable, running)
    {
        return None;
    }
    let version = registry_text(NSIS_KEY, w!("DisplayVersion"))?;
    Some(CurrentWindows {
        executable,
        kind: Kind::Nsis,
        version: parse_numbered_version(version.to_str()?)?,
    })
}

fn registry_text(key: PCWSTR, value: PCWSTR) -> Option<OsString> {
    use std::os::windows::ffi::OsStringExt;

    let mut buffer = vec![0u16; MAX_PATH_UNITS];
    let mut bytes = (buffer.len() * size_of::<u16>()) as u32;
    // 数据来自 x64 安装器写入的视图，系统会把 REG_SZ 以 NUL 结尾填入缓冲区。
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            value,
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    (result == ERROR_SUCCESS).then(|| {
        let length = bytes as usize / size_of::<u16>();
        OsString::from_wide(&buffer[..length.saturating_sub(1)])
    })
}

fn msi_at(running: &Path) -> io::Result<Option<CurrentWindows>> {
    let mut found = None;
    let family = wide(MSI_FAMILY);
    for index in 0.. {
        let mut code = [0u16; 39];
        // Windows Installer 的产品 GUID 缓冲区包含 38 个字符与末尾的 NUL。
        let result =
            unsafe { MsiEnumRelatedProductsW(family.as_ptr(), 0, index, code.as_mut_ptr()) };
        if result == ERROR_NO_MORE_ITEMS {
            break;
        }
        msi_status(result)?;
        let Some(location) = product_value(&code, w!("InstallLocation")) else {
            continue;
        };
        let executable = PathBuf::from(location).join(APP);
        if !same_path(&executable, running) {
            continue;
        }
        let version = product_value(&code, w!("VersionString"))
            .and_then(|text| parse_numbered_version(text.to_str()?))
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "Invalid installed MSI version")
            })?;
        if found.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Multiple MSI products share this installation",
            ));
        }
        found = Some(CurrentWindows {
            executable,
            kind: Kind::Msi,
            version,
        });
    }
    Ok(found)
}

fn product_value(code: &[u16; 39], key: PCWSTR) -> Option<OsString> {
    use std::os::windows::ffi::OsStringExt;

    let mut buffer = vec![0u16; MAX_PATH_UNITS];
    let mut length = buffer.len() as u32;
    // 读已装产品的属性。未登记的值和超出路径上限的值不作为安装依据。
    let result =
        unsafe { MsiGetProductInfoW(code.as_ptr(), key, buffer.as_mut_ptr(), &mut length) };
    (result == ERROR_SUCCESS && length != 0)
        .then(|| OsString::from_wide(&buffer[..length as usize]))
}

fn parse_numbered_version(text: &str) -> Option<WindowsVersion> {
    let mut components = text.split('.');
    let version = (
        components.next()?.parse().ok()?,
        components.next()?.parse().ok()?,
        components.next()?.parse().ok()?,
    );
    components.next().is_none().then_some(version)
}

fn signed_version(version: &Version) -> Result<WindowsVersion, InstallError> {
    if !version.pre.is_empty() || version.major > 255 || version.minor > 255 {
        return Err(InstallError::Package);
    }
    // 正式发布用末位 99 区分同一 patch 的稳定包和预发布包。
    let patch = version
        .patch
        .checked_mul(100)
        .and_then(|part| part.checked_add(99))
        .and_then(|part| u16::try_from(part).ok())
        .ok_or(InstallError::Package)?;
    Ok((version.major as u16, version.minor as u16, patch))
}

fn validate_package(kind: Kind, path: &Path, expected: WindowsVersion) -> Result<(), InstallError> {
    let version = match kind {
        Kind::Nsis => exe_version(path),
        Kind::Msi => {
            let mut database = Msi(0);
            // 只读取包内属性，校验前不会执行 MSI 动作。
            msi_status(unsafe {
                MsiOpenDatabaseW(wide(path).as_ptr(), MSIDBOPEN_READONLY, &mut database.0)
            })
            .map_err(|_| InstallError::Package)?;
            if database.value("UpgradeCode").as_deref() != Some(MSI_FAMILY)
                || database.value("ALLUSERS").as_deref() != Some("1")
            {
                return Err(InstallError::Package);
            }
            database
                .value("ProductVersion")
                .as_deref()
                .and_then(parse_numbered_version)
        }
    };
    if version == Some(expected) {
        Ok(())
    } else {
        Err(InstallError::Package)
    }
}

fn exe_version(path: &Path) -> Option<WindowsVersion> {
    let path = wide(path);
    let count = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), null_mut()) };
    if count == 0 || count > 1024 * 1024 {
        return None;
    }
    let mut data = vec![0u8; count as usize];
    let mut value = null_mut();
    let mut length = 0;
    // 版本结构指向 data 内，读取时不假定资源的对齐方式。
    unsafe {
        if GetFileVersionInfoW(path.as_ptr(), 0, count, data.as_mut_ptr().cast()) == 0
            || VerQueryValueW(data.as_ptr().cast(), w!(r"\"), &mut value, &mut length) == 0
            || length as usize != size_of::<VS_FIXEDFILEINFO>()
            || value.is_null()
        {
            return None;
        }
        let info = value.cast::<VS_FIXEDFILEINFO>().read_unaligned();
        (info.dwSignature == 0xFEEF04BD && info.dwProductVersionLS & 0xffff == 0).then_some((
            (info.dwProductVersionMS >> 16) as u16,
            info.dwProductVersionMS as u16,
            (info.dwProductVersionLS >> 16) as u16,
        ))
    }
}

struct Msi(MSIHANDLE);

impl Msi {
    fn value(&self, key: &str) -> Option<String> {
        let query = wide(format!(
            "SELECT `Value` FROM `Property` WHERE `Property` = '{key}'"
        ));
        let mut view = Self(0);
        let mut row = Self(0);
        let mut result = [0u16; 256];
        let mut length = result.len() as u32;
        // 视图与记录由作用域释放，属性名来自本模块的常量。
        unsafe {
            msi_status(MsiDatabaseOpenViewW(self.0, query.as_ptr(), &mut view.0)).ok()?;
            msi_status(MsiViewExecute(view.0, 0)).ok()?;
            msi_status(MsiViewFetch(view.0, &mut row.0)).ok()?;
            msi_status(MsiRecordGetStringW(
                row.0,
                1,
                result.as_mut_ptr(),
                &mut length,
            ))
            .ok()?;
        }
        String::from_utf16(&result[..length as usize]).ok()
    }
}

impl Drop for Msi {
    fn drop(&mut self) {
        if self.0 != 0 {
            unsafe { MsiCloseHandle(self.0) };
        }
    }
}

fn msi_status(code: u32) -> io::Result<()> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code as i32))
    }
}

fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}

fn same_path(candidate: &Path, expected: &Path) -> bool {
    let Ok(candidate) = fs::canonicalize(candidate) else {
        return false;
    };
    let Ok(expected) = fs::canonicalize(expected) else {
        return false;
    };
    // Windows 的注册路径可能使用和当前进程不同的大小写。
    unsafe {
        CompareStringOrdinal(wide(candidate).as_ptr(), -1, wide(expected).as_ptr(), -1, 1)
            == CSTR_EQUAL
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_version_matches_the_windows_packaging_order() {
        assert_eq!(signed_version(&Version::new(0, 2, 0)).unwrap(), (0, 2, 99));
        assert_eq!(signed_version(&Version::new(0, 2, 1)).unwrap(), (0, 2, 199));
        assert!(signed_version(&Version::parse("0.2.1-rc.1").unwrap()).is_err());
        assert!(signed_version(&Version::new(0, 2, 655)).is_err());
        assert!(parse_numbered_version("0.2.99.1").is_none());
    }
}
