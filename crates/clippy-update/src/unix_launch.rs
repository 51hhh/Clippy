use std::{
    io,
    path::Path,
    process::{Child, ExitStatus},
    thread,
    time::{Duration, Instant},
};

pub(super) const STARTUP_LIMIT: Duration = Duration::from_secs(30);

#[derive(thiserror::Error, Debug)]
pub enum StartError {
    #[error("Could not start the replacement application or sync its directory")]
    Io(#[from] io::Error),
    #[error("The replacement application exited before confirming startup ({0})")]
    Exited(ExitStatus),
    #[error("The replacement application did not confirm startup in time")]
    Timeout,
}

pub(super) fn wait_for_startup(
    child: &mut Child,
    ready: &Path,
    timeout: Duration,
) -> Result<(), StartError> {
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

pub(super) fn stop_launch(child: &mut Child) {
    // SAFETY: 调用方为本次启动创建了进程组，且子进程尚未被 wait 回收。
    if unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) } != 0 {
        let _ = child.kill();
    }
    let _ = child.wait();
}
