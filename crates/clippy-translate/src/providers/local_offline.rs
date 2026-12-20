//! 离线 CTranslate2 翻译引擎（通过独立 `clippy-translate-worker` 子进程运行）。
//!
//! 仅当请求涉及受支持语言对（当前为 `en↔zh`）且对应模型已下载到 `models_dir` 时可用。

use super::super::models::translate_model_installed;
use super::super::service::ProviderClient;
use super::super::types::{
    ProviderCredentials, ProviderTranslation, TranslationError, TranslationRequest,
};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

const MAX_WORKER_REPLY_BYTES: u64 = 4 * 1024 * 1024;
const WORKER_TRANSLATE_TIMEOUT: Duration = Duration::from_secs(30);
const WORKER_SHUTDOWN_GRACE: Duration = Duration::from_millis(500);
const WORKER_SHUTDOWN_POLL_INTERVAL: Duration = Duration::from_millis(10);
const WORKER_BINARY: &str = if cfg!(windows) {
    "clippy-translate-worker.exe"
} else {
    "clippy-translate-worker"
};

static ALLOW_DEV_ENV_OVERRIDES: AtomicBool = AtomicBool::new(cfg!(debug_assertions));
static NEXT_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);

pub fn set_allow_dev_env_overrides(allow: bool) {
    ALLOW_DEV_ENV_OVERRIDES.store(allow, Ordering::Release);
}

fn allow_dev_env_overrides() -> bool {
    ALLOW_DEV_ENV_OVERRIDES.load(Ordering::Acquire)
}

pub(crate) struct LocalOfflineProvider;

struct WorkerProcess {
    instance_id: u64,
    worker_path: PathBuf,
    models_dir: PathBuf,
    child: Arc<Mutex<Child>>,
    stdin: BufWriter<ChildStdin>,
    stdout_rx: Receiver<std::io::Result<String>>,
    next_id: u64,
}

#[derive(Default)]
struct WorkerPool {
    idle: Option<WorkerProcess>,
    active: Vec<(u64, Arc<Mutex<Child>>)>,
    generation: u64,
}

static WORKER: LazyLock<Mutex<WorkerPool>> = LazyLock::new(|| Mutex::new(WorkerPool::default()));

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WorkerRequest<'a> {
    Translate {
        id: u64,
        source: &'a str,
        target: &'a str,
        text: &'a str,
    },
    Shutdown,
}

#[derive(Deserialize)]
struct WorkerReply {
    id: u64,
    ok: bool,
    translated_text: Option<String>,
    code: Option<String>,
}

impl WorkerProcess {
    fn spawn(worker_path: PathBuf, models_dir: PathBuf) -> Result<Self, TranslationError> {
        let mut command = Command::new(&worker_path);
        command
            .arg("--models-dir")
            .arg(&models_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = command.spawn().map_err(|_| TranslationError::Internal)?;
        let stdin = child.stdin.take().ok_or_else(|| {
            let _ = child.kill();
            let _ = child.wait();
            TranslationError::Internal
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            let _ = child.kill();
            let _ = child.wait();
            TranslationError::Internal
        })?;
        let (stdout_tx, stdout_rx) = mpsc::sync_channel(1);
        if std::thread::Builder::new()
            .name("clippy-translate-stdout".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                loop {
                    let mut line = String::new();
                    match (&mut reader)
                        .take(MAX_WORKER_REPLY_BYTES + 1)
                        .read_line(&mut line)
                    {
                        Ok(0) => break,
                        Ok(read) if (read as u64) > MAX_WORKER_REPLY_BYTES => {
                            let _ = stdout_tx.send(Err(std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                "worker reply exceeded size limit",
                            )));
                            break;
                        }
                        Ok(_) => {
                            if stdout_tx.send(Ok(line)).is_err() {
                                break;
                            }
                        }
                        Err(error) => {
                            let _ = stdout_tx.send(Err(error));
                            break;
                        }
                    }
                }
            })
            .is_err()
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err(TranslationError::Internal);
        }
        Ok(Self {
            instance_id: NEXT_INSTANCE_ID.fetch_add(1, Ordering::Relaxed),
            worker_path,
            models_dir,
            child: Arc::new(Mutex::new(child)),
            stdin: BufWriter::new(stdin),
            stdout_rx,
            next_id: 1,
        })
    }

    fn matches(&self, worker_path: &Path, models_dir: &Path) -> bool {
        self.worker_path == worker_path && self.models_dir == models_dir
    }

    fn has_exited(&self) -> bool {
        self.child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .try_wait()
            .ok()
            .flatten()
            .is_some()
    }

    fn translate(
        &mut self,
        source: &str,
        target: &str,
        text: &str,
    ) -> Result<ProviderTranslation, TranslationError> {
        self.translate_with_timeout(source, target, text, WORKER_TRANSLATE_TIMEOUT)
    }

    fn translate_with_timeout(
        &mut self,
        source: &str,
        target: &str,
        text: &str,
        timeout: Duration,
    ) -> Result<ProviderTranslation, TranslationError> {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let payload = serde_json::to_string(&WorkerRequest::Translate {
            id,
            source,
            target,
            text,
        })
        .map_err(|_| TranslationError::Internal)?;
        self.stdin
            .write_all(payload.as_bytes())
            .and_then(|()| self.stdin.write_all(b"\n"))
            .and_then(|()| self.stdin.flush())
            .map_err(|_| TranslationError::Network)?;

        let line = match self.stdout_rx.recv_timeout(timeout) {
            Ok(Ok(line)) => line,
            Ok(Err(error)) if error.kind() == std::io::ErrorKind::InvalidData => {
                return Err(TranslationError::InvalidResponse);
            }
            Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) => {
                return Err(TranslationError::Network);
            }
            Err(RecvTimeoutError::Timeout) => return Err(TranslationError::Timeout),
        };
        let reply: WorkerReply =
            serde_json::from_str(&line).map_err(|_| TranslationError::InvalidResponse)?;
        if reply.id != id {
            return Err(TranslationError::InvalidResponse);
        }
        if !reply.ok {
            return Err(match reply.code.as_deref() {
                Some("model_not_installed") => TranslationError::ModelNotInstalled,
                Some("unsupported_language_pair") => TranslationError::UnsupportedLanguagePair,
                Some("empty_input") => TranslationError::EmptyInput,
                _ => TranslationError::Internal,
            });
        }
        let translated_text = reply
            .translated_text
            .filter(|value| !value.trim().is_empty())
            .ok_or(TranslationError::InvalidResponse)?;
        Ok(ProviderTranslation {
            translated_text,
            detected_source_language: Some(source.to_string()),
        })
    }

    fn shutdown(self) {
        let mut stdin = self.stdin;
        if let Ok(payload) = serde_json::to_string(&WorkerRequest::Shutdown) {
            let _ = stdin.write_all(payload.as_bytes());
            let _ = stdin.write_all(b"\n");
            let _ = stdin.flush();
        }
        drop(stdin);

        let deadline = Instant::now() + WORKER_SHUTDOWN_GRACE;
        let mut child = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if child.try_wait().ok().flatten().is_some() {
                return;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            std::thread::sleep(remaining.min(WORKER_SHUTDOWN_POLL_INTERVAL));
        }
        if child.try_wait().ok().flatten().is_none() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub fn shutdown_worker() {
    let (idle, active) = {
        let mut pool = WORKER.lock().unwrap_or_else(PoisonError::into_inner);
        pool.generation = pool.generation.wrapping_add(1);
        let idle = pool.idle.take();
        let active: Vec<Arc<Mutex<Child>>> = pool
            .active
            .iter()
            .map(|(_, child)| Arc::clone(child))
            .collect();
        (idle, active)
    };

    if let Some(worker) = idle {
        worker.shutdown();
    }
    for child in active {
        let mut guard = child.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.try_wait().ok().flatten().is_none() {
            let _ = guard.kill();
        }
    }
}

fn checkout_worker(
    worker_path: &Path,
    models_dir: &Path,
) -> Result<(u64, WorkerProcess), TranslationError> {
    let (generation, existing) = {
        let mut pool = WORKER.lock().unwrap_or_else(PoisonError::into_inner);
        (pool.generation, pool.idle.take())
    };
    let worker = match existing {
        Some(existing) if existing.matches(worker_path, models_dir) && !existing.has_exited() => {
            existing
        }
        Some(stale) => {
            stale.shutdown();
            WorkerProcess::spawn(worker_path.to_path_buf(), models_dir.to_path_buf())?
        }
        None => WorkerProcess::spawn(worker_path.to_path_buf(), models_dir.to_path_buf())?,
    };
    {
        let mut pool = WORKER.lock().unwrap_or_else(PoisonError::into_inner);
        if pool.generation != generation {
            drop(pool);
            worker.shutdown();
            return Err(TranslationError::Network);
        }
        pool.active
            .push((worker.instance_id, Arc::clone(&worker.child)));
    }
    Ok((generation, worker))
}

fn release_active_worker(instance_id: u64, generation: u64, worker: WorkerProcess, reusable: bool) {
    let displaced = {
        let mut pool = WORKER.lock().unwrap_or_else(PoisonError::into_inner);
        pool.active.retain(|(id, _)| *id != instance_id);
        if reusable && pool.generation == generation && pool.idle.is_none() {
            pool.idle = Some(worker);
            None
        } else {
            Some(worker)
        }
    };
    if let Some(worker) = displaced {
        worker.shutdown();
    }
}

impl ProviderClient for LocalOfflineProvider {
    fn translate(
        &self,
        request: &TranslationRequest,
        _credentials: &ProviderCredentials,
    ) -> Result<ProviderTranslation, TranslationError> {
        let (source, target) = resolve_pair(request)?;
        let pair = format!("{source}-{target}");
        let models_dir = request
            .options
            .models_dir
            .as_deref()
            .filter(|dir| !dir.as_os_str().is_empty())
            .ok_or(TranslationError::ModelNotInstalled)?;
        if !translate_model_installed(models_dir, &pair) {
            return Err(TranslationError::ModelNotInstalled);
        }
        let worker_path = resolve_worker_path(request.options.worker_path.as_deref())
            .ok_or(TranslationError::Internal)?;

        for attempt in 0..2 {
            let (generation, mut worker) = checkout_worker(&worker_path, models_dir)?;
            let instance_id = worker.instance_id;
            match worker.translate(source, target, &request.text) {
                Ok(result) => {
                    release_active_worker(instance_id, generation, worker, true);
                    return Ok(result);
                }
                Err(TranslationError::Network) if attempt == 0 => {
                    release_active_worker(instance_id, generation, worker, false);
                }
                Err(
                    error @ (TranslationError::Network
                    | TranslationError::Timeout
                    | TranslationError::InvalidResponse),
                ) => {
                    release_active_worker(instance_id, generation, worker, false);
                    return Err(error);
                }
                Err(error) => {
                    release_active_worker(instance_id, generation, worker, true);
                    return Err(error);
                }
            }
        }
        Err(TranslationError::Internal)
    }
}

fn resolve_pair(
    request: &TranslationRequest,
) -> Result<(&'static str, &'static str), TranslationError> {
    let target = normalize_supported_language(&request.target_language)
        .ok_or(TranslationError::UnsupportedLanguagePair)?;
    let source = match request.source() {
        Some(explicit) => normalize_supported_language(explicit)
            .ok_or(TranslationError::UnsupportedLanguagePair)?,
        None => match crate::direction::detect_text_language(&request.text) {
            Some("zh") => "zh",
            Some("en") => "en",
            // 明确检测到非中英脚本或非英文拉丁语（如日/韩/法/德/西/俄/阿）时返回不支持，便于回退云端引擎。
            Some(_) => return Err(TranslationError::UnsupportedLanguagePair),
            None => infer_source_language(target),
        },
    };
    if source == target {
        return Err(TranslationError::UnsupportedLanguagePair);
    }
    match (source, target) {
        ("en", "zh") | ("zh", "en") => Ok((source, target)),
        _ => Err(TranslationError::UnsupportedLanguagePair),
    }
}

fn normalize_supported_language(language: &str) -> Option<&'static str> {
    let normalized = language.trim().replace('_', "-").to_ascii_lowercase();
    if normalized == "en" || normalized.starts_with("en-") {
        Some("en")
    } else if normalized == "zh" || normalized.starts_with("zh-") {
        Some("zh")
    } else {
        None
    }
}

fn infer_source_language(target: &'static str) -> &'static str {
    if target == "zh" {
        "en"
    } else {
        "zh"
    }
}

fn resolve_worker_path(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = explicit {
        return path.is_file().then(|| path.to_path_buf());
    }
    if allow_dev_env_overrides() {
        if let Ok(env_path) = std::env::var("CLIPPY_TRANSLATE_WORKER_PATH") {
            let candidate = PathBuf::from(env_path.trim());
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    let exe = std::env::current_exe().ok()?;
    let bin_dir = exe.parent()?;
    let mut candidates = vec![
        bin_dir.join(WORKER_BINARY),
        bin_dir.join("translate").join(WORKER_BINARY),
    ];
    if bin_dir.file_name().is_some_and(|name| name == "deps") {
        if let Some(target_profile_dir) = bin_dir.parent() {
            candidates.push(target_profile_dir.join(WORKER_BINARY));
        }
    }
    #[cfg(target_os = "linux")]
    if let (Some(prefix), Some(name)) = (bin_dir.parent(), exe.file_name()) {
        candidates.push(prefix.join("lib").join(name).join(WORKER_BINARY));
        candidates.push(
            prefix
                .join("lib")
                .join(name)
                .join("translate")
                .join(WORKER_BINARY),
        );
    }
    #[cfg(target_os = "macos")]
    if let Some(contents) = bin_dir.parent() {
        candidates.push(contents.join("Resources").join(WORKER_BINARY));
        candidates.push(
            contents
                .join("Resources")
                .join("translate")
                .join(WORKER_BINARY),
        );
    }

    candidates.into_iter().find(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{ProviderOptions, TranslationProvider};

    #[test]
    fn resolves_supported_en_zh_pairs_and_rejects_other_languages() {
        let req = TranslationRequest::with_options(
            "Hello".into(),
            "auto".into(),
            "zh-CN".into(),
            TranslationProvider::LocalOffline,
            ProviderOptions::default(),
            1,
        );
        assert_eq!(resolve_pair(&req), Ok(("en", "zh")));

        let zh_to_en = TranslationRequest::with_options(
            "你好".into(),
            "zh-Hans".into(),
            "en_US".into(),
            TranslationProvider::LocalOffline,
            ProviderOptions::default(),
            2,
        );
        assert_eq!(resolve_pair(&zh_to_en), Ok(("zh", "en")));

        let same = TranslationRequest::with_options(
            "Hello".into(),
            "en".into(),
            "en-GB".into(),
            TranslationProvider::LocalOffline,
            ProviderOptions::default(),
            3,
        );
        assert_eq!(
            resolve_pair(&same),
            Err(TranslationError::UnsupportedLanguagePair)
        );

        let french = TranslationRequest::with_options(
            "Bonjour".into(),
            "fr".into(),
            "zh".into(),
            TranslationProvider::LocalOffline,
            ProviderOptions::default(),
            4,
        );
        assert_eq!(
            resolve_pair(&french),
            Err(TranslationError::UnsupportedLanguagePair)
        );

        let japanese = TranslationRequest::with_options(
            "こんにちは世界".into(),
            "auto".into(),
            "zh".into(),
            TranslationProvider::LocalOffline,
            ProviderOptions::default(),
            5,
        );
        assert_eq!(
            resolve_pair(&japanese),
            Err(TranslationError::UnsupportedLanguagePair)
        );

        let zh_to_same = TranslationRequest::with_options(
            "你好，世界".into(),
            "auto".into(),
            "zh-CN".into(),
            TranslationProvider::LocalOffline,
            ProviderOptions::default(),
            6,
        );
        assert_eq!(
            resolve_pair(&zh_to_same),
            Err(TranslationError::UnsupportedLanguagePair)
        );

        let auto_french_to_zh = TranslationRequest::with_options(
            "Bonjour le monde, merci pour votre aide.".into(),
            "auto".into(),
            "zh-CN".into(),
            TranslationProvider::LocalOffline,
            ProviderOptions::default(),
            7,
        );
        assert_eq!(
            resolve_pair(&auto_french_to_zh),
            Err(TranslationError::UnsupportedLanguagePair)
        );

        let mixed_sdk_to_en = TranslationRequest::with_options(
            "1. SDK数据生产与开机提升层(argos-sdk!451)\neis_capture_promote_pending.sh (开机严格 Schema v3 校验)".into(),
            "auto".into(),
            "en".into(),
            TranslationProvider::LocalOffline,
            ProviderOptions::default(),
            8,
        );
        assert_eq!(resolve_pair(&mixed_sdk_to_en), Ok(("zh", "en")));
    }

    #[test]
    fn missing_model_directory_fails_with_model_not_installed() {
        let request = TranslationRequest::with_options(
            "Hello".into(),
            "en".into(),
            "zh".into(),
            TranslationProvider::LocalOffline,
            ProviderOptions::default(),
            1,
        );
        assert_eq!(
            LocalOfflineProvider.translate(&request, &ProviderCredentials::default()),
            Err(TranslationError::ModelNotInstalled)
        );
    }

    #[cfg(unix)]
    #[test]
    fn hung_worker_stdout_times_out_and_shuts_down_cleanly() {
        use std::os::unix::fs::PermissionsExt;

        struct ScriptGuard(PathBuf);
        impl Drop for ScriptGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }

        let script_path = std::env::temp_dir().join(format!(
            "clippy-translate-hung-worker-{}.sh",
            std::process::id()
        ));
        let _guard = ScriptGuard(script_path.clone());
        std::fs::write(&script_path, "#!/bin/sh\nsleep 5\n").unwrap();
        std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut worker =
            WorkerProcess::spawn(script_path.clone(), PathBuf::from("/nonexistent")).unwrap();
        let result = worker.translate_with_timeout("en", "zh", "Hello", Duration::from_millis(100));
        assert_eq!(result, Err(TranslationError::Timeout));
        worker.shutdown();
    }
}
