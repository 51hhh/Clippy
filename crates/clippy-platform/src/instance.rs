use crate::identity::{DeploymentIdentity, DistributionChannel};
use crate::private_files::ensure_private_file;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

#[cfg_attr(target_os = "linux", path = "instance/linux.rs")]
#[cfg_attr(target_os = "macos", path = "instance/macos.rs")]
#[cfg_attr(target_os = "windows", path = "instance/windows.rs")]
mod legacy;

pub enum Instance {
    Primary(PrimaryInstance),
    Forwarded,
}

pub struct PrimaryInstance {
    _legacy: Option<legacy::Lease>,
    _lock: File,
    activation: PathBuf,
}

impl Drop for PrimaryInstance {
    fn drop(&mut self) {
        // 显式释放内核锁，避免并发 fork 子进程在 execve 前短暂持有共享 open file description 导致仅 close 不解锁。
        let _ = self._lock.unlock();
    }
}

impl Instance {
    /// 正式版同时使用数据目录锁和已发行 Tauri 版本的系统端点。无会话总线的 X11 使用文件锁。
    pub fn acquire_for(directory: &Path, identity: &DeploymentIdentity) -> io::Result<Self> {
        let platform = identity.current_platform();
        let activation = directory.join("open-panel");
        let legacy = if identity.channel == DistributionChannel::Production {
            // 两套宿主以相同顺序获取原生端点和文件锁，已有旧版可处理打开面板。
            match legacy::Lease::acquire(platform.application_id, activation.clone()) {
                Ok(Some(lease)) => Some(lease),
                Ok(None) => return Ok(Self::Forwarded),
                #[cfg(target_os = "linux")]
                Err(error) if legacy::can_use_file_lock(&error) => None,
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        #[cfg(target_os = "linux")]
        let needs_initial_panel = identity.channel == DistributionChannel::Production
            && legacy.as_ref().is_none_or(legacy::Lease::uses_standard_bus);
        let instance =
            Self::acquire_data_lock(directory, platform.single_instance_key, activation, legacy)?;
        #[cfg(target_os = "linux")]
        if let (true, Self::Primary(owner)) = (needs_initial_panel, &instance) {
            // 托盘仍用原会话地址，主实例通过现有唤醒入口显示面板。
            signal_activation(&owner.activation)?;
        }
        Ok(instance)
    }

    /// 当前 Tauri 宿主已通过单实例插件持有原生端点，只需补齐同一份数据锁。
    pub fn acquire(directory: &Path, key: &str) -> io::Result<Self> {
        Self::acquire_data_lock(directory, key, directory.join("open-panel"), None)
    }

    fn acquire_data_lock(
        directory: &Path,
        key: &str,
        activation: PathBuf,
        legacy: Option<legacy::Lease>,
    ) -> io::Result<Self> {
        let path = directory.join(format!("{key}.lock"));
        ensure_private_file(&path)?;
        let lock = OpenOptions::new().read(true).write(true).open(path)?;
        match lock.try_lock() {
            Ok(()) => Ok(Self::Primary(PrimaryInstance {
                _legacy: legacy,
                _lock: lock,
                activation,
            })),
            Err(TryLockError::WouldBlock) => {
                // 这个文件只负责唤醒面板，重复启动合并成一次打开。
                signal_activation(&activation)?;
                Ok(Self::Forwarded)
            }
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    pub fn take_activation(&self) -> io::Result<bool> {
        let Self::Primary(PrimaryInstance { activation, .. }) = self else {
            unreachable!("只有持锁实例消费打开请求");
        };
        match fs::remove_file(activation) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }
}

fn signal_activation(path: &Path) -> io::Result<()> {
    // 不持有文件描述符，避免 Windows 上同时发送/消费时遇到共享冲突。
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_forwards_once_and_lock_can_be_reacquired() {
        let directory = tempfile::tempdir().unwrap();
        let owner = Instance::acquire(directory.path(), "test-clippy").unwrap();
        assert!(matches!(
            Instance::acquire(directory.path(), "test-clippy").unwrap(),
            Instance::Forwarded
        ));
        assert!(owner.take_activation().unwrap());
        assert!(!owner.take_activation().unwrap());
        drop(owner);
        assert!(matches!(
            Instance::acquire(directory.path(), "test-clippy").unwrap(),
            Instance::Primary(_)
        ));
    }
}
