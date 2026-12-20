//! 需要保存用户剪贴板内容或凭据的本地文件工具。

use std::fs;
use std::io;
use std::path::Path;

#[cfg(target_os = "windows")]
mod windows;

/// 将文件权限收紧为仅当前用户可读写。
pub fn restrict_file(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(target_os = "windows")]
    {
        windows::restrict(path, false)?;
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    let _ = path;
    Ok(())
}

/// 将目录权限收紧为仅当前用户可访问。
pub fn restrict_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(target_os = "windows")]
    {
        windows::restrict(path, true)?;
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    let _ = path;
    Ok(())
}

/// 确保文件存在，并在调用方打开前就具有私有权限。
pub fn ensure_private_file(path: &Path) -> io::Result<()> {
    reject_symlink_if_present(path)?;
    if path.symlink_metadata().is_ok() {
        restrict_file(path)?;
    }
    let mut options = fs::OpenOptions::new();
    options.create(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)?;
    restrict_file(path)
}

pub fn create_private_new_file(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.create_new(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    restrict_file(path)?;
    Ok(file)
}

fn reject_symlink_if_present(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Refusing to operate on a symbolic link",
        )),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// 原子写入私有临时文件后再替换目标，并确保写入前后权限始终受限。
pub fn write_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    write_private_with_permissions(path, contents, restrict_file)
}

struct TempFileGuard(Option<std::path::PathBuf>);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}

/// 权限副作用作为参数传入，确保失败合同与生产写入路径执行同一组文件操作。
fn write_private_with_permissions(
    path: &Path,
    contents: &[u8],
    mut prepare_permissions: impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    let target_exists = match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Refusing to overwrite a symbolic link",
                ));
            }
            true
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    if target_exists {
        prepare_permissions(path)?;
    }

    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let pid = std::process::id();
    let (temp_path, mut file) = loop {
        let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".clippy-private-{pid}-{id}.tmp"));
        let mut options = fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        match options.open(&candidate) {
            Ok(file) => break (candidate, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let mut guard = TempFileGuard(Some(temp_path.clone()));

    // 临时文件必须在写入任何字节之前完成权限准备，避免敏感内容以宽松权限落盘。
    prepare_permissions(&temp_path)?;
    file.write_all(contents)?;
    file.sync_all()?;
    drop(file);
    commit_private_replacement(&temp_path, path)?;
    guard.0 = None;
    prepare_permissions(path)
}

/// 用已经完整写入的私有临时文件原子替换目标，并再次校正最终路径权限。
///
/// Unix `rename` 可以覆盖目标；Windows 必须显式传 `MOVEFILE_REPLACE_EXISTING`，否则配置和
/// Portal restore token 从第二次保存开始就会失败。
pub fn replace_private_file(source: &Path, destination: &Path) -> io::Result<()> {
    commit_private_replacement(source, destination)?;
    restrict_file(destination)
}

/// 提交同目录且已收紧权限的暂存文件，确保报告写入失败时旧配置还在。
pub fn commit_private_replacement(source: &Path, destination: &Path) -> io::Result<()> {
    #[cfg(target_os = "windows")]
    return windows::replace(source, destination);
    #[cfg(not(target_os = "windows"))]
    fs::rename(source, destination)
}

pub fn commit_new_file(source: &Path, destination: &Path) -> io::Result<()> {
    std::fs::hard_link(source, destination)?;
    let _ = std::fs::remove_file(source);
    Ok(())
}

/// 判断文件是否没有向组或其他用户授予权限。
pub fn is_private(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path)
            .map(|metadata| metadata.permissions().mode() & 0o077 == 0)
            .unwrap_or(false)
    }
    #[cfg(target_os = "windows")]
    {
        windows::is_private(path)
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        let _ = path;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_private_creates_a_private_file() {
        let directory = tempfile::tempdir().expect("创建临时目录失败");
        let path = directory.path().join("private");
        write_private(&path, b"secret").expect("写入私有文件失败");
        assert_eq!(fs::read(&path).expect("读取私有文件失败"), b"secret");
        write_private(&path, b"new").expect("覆盖私有文件失败");
        assert_eq!(fs::read(&path).expect("读取覆盖后的文件失败"), b"new");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        #[cfg(target_os = "windows")]
        assert!(is_private(&path));
    }

    #[test]
    fn failed_permission_preparation_never_writes_new_private_content() {
        let directory = tempfile::tempdir().expect("创建临时目录失败");
        let path = directory.path().join("new-private-file");
        let error = write_private_with_permissions(&path, b"must-not-be-written", |_| {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "模拟私有权限准备失败",
            ))
        })
        .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(!path.exists());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
    }

    #[test]
    fn failed_permission_preparation_preserves_existing_content() {
        let directory = tempfile::tempdir().expect("创建临时目录失败");
        // 打开前旧 ACL 修复失败，以及打开后本次权限准备失败，都不能损坏原文。
        for failure_on in [1, 2] {
            let path = directory
                .path()
                .join(format!("existing-private-{failure_on}"));
            fs::write(&path, b"original-content").unwrap();
            let mut attempts = 0;
            let error = write_private_with_permissions(&path, b"replacement", |_| {
                attempts += 1;
                if attempts == failure_on {
                    Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "模拟私有权限准备失败",
                    ))
                } else {
                    Ok(())
                }
            })
            .unwrap_err();

            assert_eq!(attempts, failure_on);
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
            assert_eq!(fs::read(&path).unwrap(), b"original-content");
        }
    }

    #[test]
    fn private_replace_overwrites_without_losing_permissions() {
        let directory = tempfile::tempdir().expect("创建临时目录失败");
        let source = directory.path().join("source.tmp");
        let destination = directory.path().join("destination");
        write_private(&source, b"new").expect("写入临时文件失败");
        write_private(&destination, b"old").expect("写入旧文件失败");

        replace_private_file(&source, &destination).expect("替换私有文件失败");
        assert_eq!(fs::read(&destination).unwrap(), b"new");
        assert!(!source.exists());
        assert!(is_private(&destination));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_file_acl_is_repaired_and_verified() {
        let directory = tempfile::tempdir().expect("创建临时目录失败");
        let path = directory.path().join("existing");
        fs::write(&path, b"secret").expect("创建文件失败");

        restrict_file(&path).expect("收紧 Windows 文件 ACL 失败");
        assert!(is_private(&path));
        assert_eq!(fs::read(path).unwrap(), b"secret");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_directory_acl_is_repaired_and_verified() {
        let directory = tempfile::tempdir().expect("创建临时目录失败");
        restrict_directory(directory.path()).expect("收紧 Windows 目录 ACL 失败");
        assert!(is_private(directory.path()));
    }

    #[cfg(unix)]
    #[test]
    fn restrict_file_repairs_existing_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().expect("创建临时目录失败");
        let path = directory.path().join("existing");
        fs::write(&path, b"secret").expect("创建文件失败");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        restrict_file(&path).expect("收紧文件权限失败");
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[cfg(unix)]
    #[test]
    fn restrict_directory_repairs_existing_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().expect("创建临时目录失败");
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o755)).unwrap();
        restrict_directory(directory.path()).expect("收紧目录权限失败");
        assert_eq!(
            fs::metadata(directory.path()).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }

    #[cfg(unix)]
    #[test]
    fn ensure_private_file_does_not_truncate_existing_content() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().expect("创建临时目录失败");
        let path = directory.path().join("existing");
        fs::write(&path, b"clipboard").expect("创建文件失败");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();

        ensure_private_file(&path).expect("准备私有文件失败");
        assert_eq!(fs::read(&path).unwrap(), b"clipboard");
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[cfg(unix)]
    #[test]
    fn private_operations_reject_symlinks() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().expect("创建临时目录失败");
        let target = directory.path().join("target");
        let link = directory.path().join("link");
        fs::write(&target, b"keep").unwrap();
        symlink(&target, &link).unwrap();

        assert!(ensure_private_file(&link).is_err());
        assert!(write_private(&link, b"overwrite").is_err());
        assert_eq!(fs::read(&target).unwrap(), b"keep");
    }
}
