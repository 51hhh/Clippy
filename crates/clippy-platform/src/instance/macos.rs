use super::signal_activation;
use crate::private_files::restrict_file;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::{
    fs::{FileTypeExt, MetadataExt},
    net::{UnixListener, UnixStream},
};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub(super) struct Lease {
    _socket: OwnedSocket,
    stop: mpsc::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Lease {
    pub(super) fn acquire(id: &str, activation: PathBuf) -> io::Result<Option<Self>> {
        let id = id.replace(['.', '-'], "_");
        // 已发布的 Tauri 客户端使用固定短路径，不能从 TMPDIR 派生。
        Self::bind(PathBuf::from(format!("/tmp/{id}_si.sock")), activation)
    }

    fn bind(path: PathBuf, activation: PathBuf) -> io::Result<Option<Self>> {
        let listener = match bind_private_socket(&path) {
            Ok(listener) => listener,
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
                let previous = SocketPath::inspect(&path)?;
                match UnixStream::connect(&path) {
                    Ok(mut existing) => {
                        // v0.1.x 读取到 EOF 后按两个 NUL 拆分工作目录和参数。
                        existing.set_write_timeout(Some(Duration::from_millis(500)))?;
                        let _ = existing.write_all(b"\0\0Clippy");
                        return Ok(None);
                    }
                    Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
                        previous.remove_if_current()?;
                        bind_private_socket(&path)?
                    }
                    Err(error) => return Err(error),
                }
            }
            Err(error) => return Err(error),
        };
        let socket = OwnedSocket(SocketPath::inspect(&path)?);
        listener.set_nonblocking(true)?;
        let (stop, shutdown) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("clippy-legacy-activation".into())
            .spawn(move || loop {
                while let Ok((stream, _)) = listener.accept() {
                    if peer_matches_current_user(&stream) && drain_activation(stream) {
                        let _ = signal_activation(&activation);
                    }
                }
                if !matches!(
                    shutdown.recv_timeout(Duration::from_millis(50)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    break;
                }
            })?;
        Ok(Some(Self {
            _socket: socket,
            stop,
            thread: Some(thread),
        }))
    }
}

fn bind_private_socket(path: &Path) -> io::Result<UnixListener> {
    use std::sync::{Mutex, PoisonError};

    static UMASK_LOCK: Mutex<()> = Mutex::new(());

    struct UmaskGuard(libc::mode_t);
    impl Drop for UmaskGuard {
        fn drop(&mut self) {
            unsafe {
                libc::umask(self.0);
            }
        }
    }

    let _lock = UMASK_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let previous = unsafe { libc::umask(0o177) };
    let _guard = UmaskGuard(previous);
    let listener = UnixListener::bind(path)?;
    drop(_guard);
    drop(_lock);
    restrict_file(path)?;
    Ok(listener)
}

fn peer_matches_current_user(stream: &UnixStream) -> bool {
    use std::os::unix::io::AsRawFd;

    let mut uid: libc::uid_t = 0;
    let mut gid: libc::gid_t = 0;
    let rc = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
    rc == 0 && uid == unsafe { libc::geteuid() }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// 只清理原先检查过的 socket。旧进程退出或其他进程重建路径后应保留新端点。
struct SocketPath {
    path: PathBuf,
    device: u64,
    inode: u64,
}

impl SocketPath {
    fn inspect(path: &Path) -> io::Result<Self> {
        let meta = fs::symlink_metadata(path)?;
        if !meta.file_type().is_socket() {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                "Legacy activation path is not a socket",
            ));
        }
        let current_uid = unsafe { libc::geteuid() };
        if meta.uid() != current_uid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Legacy activation socket is owned by another user",
            ));
        }
        Ok(Self {
            path: path.to_owned(),
            device: meta.dev(),
            inode: meta.ino(),
        })
    }

    fn remove_if_current(&self) -> io::Result<()> {
        let meta = fs::symlink_metadata(&self.path)?;
        let current_uid = unsafe { libc::geteuid() };
        if meta.file_type().is_socket()
            && meta.uid() == current_uid
            && (meta.dev(), meta.ino()) == (self.device, self.inode)
        {
            fs::remove_file(&self.path)?;
        }
        Ok(())
    }
}

struct OwnedSocket(SocketPath);

impl Drop for OwnedSocket {
    fn drop(&mut self) {
        let _ = self.0.remove_if_current();
    }
}

fn drain_activation(mut stream: UnixStream) -> bool {
    // 对端在 accept() 前写完并关闭时，macOS 上设置 socket 选项可能返回 EINVAL，
    // 但内核接收缓冲仍保留已发送字节；保持非阻塞并忽略配置错误，直接排空可读数据。
    let _ = stream.set_nonblocking(true);
    let deadline = Instant::now() + Duration::from_millis(500);
    let mut buffer = [0; 4096];
    let mut bytes = 0;
    // 不解释外部进程的参数，也不让半开的连接拖住退出。
    while bytes < 1024 * 1024 && Instant::now() < deadline {
        match stream.read(&mut buffer) {
            Ok(0) => return bytes > 0,
            Ok(read) => bytes += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::ConnectionReset
                        | io::ErrorKind::NotConnected
                        | io::ErrorKind::BrokenPipe
                ) =>
            {
                return bytes > 0;
            }
            Err(_) => break,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_tauri_socket_forwards_activation_in_both_startup_orders() {
        let folder = tempfile::tempdir_in("/tmp").unwrap();
        let path = folder.path().join("clippy_si.sock");
        let marker = folder.path().join("open-panel");
        let legacy = UnixListener::bind(&path).unwrap();
        assert!(Lease::bind(path.clone(), marker.clone()).unwrap().is_none());
        let (mut stream, _) = legacy.accept().unwrap();
        let mut data = Vec::new();
        stream.read_to_end(&mut data).unwrap();
        assert_eq!(data, b"\0\0Clippy");
        drop(legacy); // 模拟旧进程异常退出留下的 socket。

        let slint = Lease::bind(path.clone(), marker.clone()).unwrap().unwrap();
        UnixStream::connect(&path)
            .unwrap()
            .write_all(b"/tmp\0\0old")
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !marker.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(marker.exists());
        drop(slint);
        assert!(!path.exists());
    }

    #[test]
    fn delayed_client_write_still_forwards_activation() {
        let folder = tempfile::tempdir_in("/tmp").unwrap();
        let path = folder.path().join("clippy_delayed_si.sock");
        let marker = folder.path().join("open-panel-delayed");

        let slint = Lease::bind(path.clone(), marker.clone()).unwrap().unwrap();
        let mut client = UnixStream::connect(&path).unwrap();
        // 让服务端 accept() 先于客户端写入到达，验证清除 O_NONBLOCK 后的等待行为。
        thread::sleep(Duration::from_millis(20));
        client.write_all(b"/tmp\0\0delayed").unwrap();
        drop(client);

        let deadline = Instant::now() + Duration::from_secs(2);
        while !marker.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(marker.exists());
        drop(slint);
        assert!(!path.exists());
    }
}
