//! 仅录屏清单与已提交产物提升容忍短暂共享冲突，保留原权限与错误合同。

use std::hash::{DefaultHasher, Hasher};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, DELETE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING,
};

const RETRY_BUDGET: Duration = Duration::from_millis(500);
const RETRY_INTERVAL: Duration = Duration::from_millis(25);
const MAX_ATTEMPTS: usize = 21;

pub(super) fn lock_manifest(path: &Path) -> MutexGuard<'static, ()> {
    // 按会话目录名协调读写，避免绝对路径的不同写法分散同一会话的锁，也无需保留历史会话的锁。
    static LOCKS: [Mutex<()>; 64] = [const { Mutex::new(()) }; 64];
    let session = path
        .parent()
        .and_then(Path::file_name)
        .expect("录屏清单路径包含会话目录");
    let mut key = DefaultHasher::new();
    for byte in session.as_encoded_bytes() {
        key.write_u8(byte.to_ascii_lowercase());
    }
    LOCKS[key.finish() as usize % LOCKS.len()]
        .lock()
        .expect("录屏清单读写锁被污染")
}

pub fn replace(source: &Path, destination: &Path) -> io::Result<()> {
    retry(
        || super::replace_private_file(source, destination),
        || source.exists(),
        || {
            delete_open_has_sharing_violation(source)
                || delete_open_has_sharing_violation(destination)
        },
        #[cfg(test)]
        || test_sync::release(destination),
    )
}

pub fn retry(
    mut operation: impl FnMut() -> io::Result<()>,
    mut source_exists: impl FnMut() -> bool,
    mut confirmed_sharing: impl FnMut() -> bool,
    #[cfg(test)] mut before_retry: impl FnMut(),
) -> io::Result<()> {
    let deadline = Instant::now() + RETRY_BUDGET;
    let mut attempts = 0;
    loop {
        attempts += 1;
        let error = match operation() {
            Ok(()) => return Ok(()),
            Err(error) => error,
        };
        let code = error.raw_os_error();
        if attempts >= MAX_ATTEMPTS
            || Instant::now() >= deadline
            || !matches!(code, Some(5 | 32 | 33))
            || !source_exists()
            || (code == Some(5) && !confirmed_sharing())
        {
            return Err(error);
        }
        #[cfg(test)]
        before_retry();
        std::thread::sleep(RETRY_INTERVAL.min(deadline.saturating_duration_since(Instant::now())));
        // 不在预算已经耗尽后再发起一次调用；原生单次调用本身仍沿用原阻塞合同。
        if Instant::now() >= deadline {
            return Err(error);
        }
    }
}

pub fn delete_open_has_sharing_violation(path: &Path) -> bool {
    let mut path: Vec<u16> = path.as_os_str().encode_wide().collect();
    if path.contains(&0) {
        return false;
    }
    path.push(0);
    // SAFETY: 路径为有效 NUL 结尾 UTF-16。只打开现有对象，不创建/删除，也不跟随 reparse；
    // 全部共享避免本探针阻塞其它读写。没有 DELETE_ON_CLOSE，成功句柄只在下方关闭一次。
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            DELETE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return io::Error::last_os_error().raw_os_error() == Some(32);
    }
    // SAFETY: CreateFileW 成功返回的句柄由本函数独占，未向任何其它线程或 API 转移。
    unsafe { CloseHandle(handle) };
    false
}

#[cfg(test)]
pub(in crate::recording) mod test_sync {
    use super::*;
    use std::fs::File;
    use std::path::PathBuf;

    static HELD: Mutex<Option<(PathBuf, File)>> = Mutex::new(None);

    pub(in crate::recording) struct HeldManifest(PathBuf);

    impl HeldManifest {
        pub(in crate::recording) fn new(path: PathBuf, file: File) -> Self {
            let mut slot = HELD.lock().unwrap();
            assert!(slot.is_none());
            *slot = Some((path.clone(), file));
            Self(path)
        }

        pub(in crate::recording) fn released(&self) -> bool {
            HELD.lock().unwrap().is_none()
        }
    }

    impl Drop for HeldManifest {
        fn drop(&mut self) {
            release(&self.0);
        }
    }

    pub(super) fn release(path: &Path) {
        let mut slot = HELD.lock().unwrap();
        if slot.as_ref().is_some_and(|(target, _)| target == path) {
            slot.take();
        }
    }
}
