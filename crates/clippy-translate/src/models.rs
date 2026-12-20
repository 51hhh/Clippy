//! 离线 OCR（PP-OCRv6）与离线翻译（Argos / CTranslate2）模型管理：
//! 下载、流式进度回调、取消、SHA-256 校验、安全解压与本地导入/清理。

use clippy_ocr_protocol::bundle::{
    self, model_pins as raw_ocr_model_pins, verify_model, verify_models, OcrModelPin,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::LazyLock;
use std::time::Duration;
use thiserror::Error;
use url::{Host, Url};
use zip::ZipArchive;

const DOWNLOAD_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_RECV_TIMEOUT: Duration = Duration::from_secs(60);
const DOWNLOAD_CHUNK_BYTES: usize = 64 * 1024;
const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;
const MAX_ARGOS_ENTRIES: usize = 1024;
const MAX_ARGOS_UNCOMPRESSED_BYTES: u64 = 512 * 1024 * 1024;
const MAX_REDIRECTS: u32 = 5;

static STAGING_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TranslateModelPin {
    pub id: String,
    pub from: String,
    pub to: String,
    pub version: String,
    pub url: String,
    pub sha256: String,
    pub size_bytes: u64,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ModelDownloadError {
    #[error("Model download was cancelled")]
    Cancelled,
    #[error("Network request failed: {0}")]
    Network(String),
    #[error("Model server returned HTTP {0}")]
    HttpStatus(u16),
    #[error("Model checksum mismatch for {file}")]
    ChecksumMismatch { file: String },
    #[error("Invalid model URL or unsupported scheme")]
    InvalidUrl,
    #[error("Invalid model archive: {0}")]
    InvalidArchive(String),
    #[error("Unknown translation model pair: {0}")]
    UnknownModel(String),
    #[error("Filesystem error: {0}")]
    Io(String),
}

impl From<io::Error> for ModelDownloadError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

/// 进程内共享的下载 Agent：非回环 URL 强制 `https_only(true)`（含重定向链），
/// 仅本地回环 HTTP 测试/服务使用独立 agent。
fn download_agent_for_url(url: &str) -> &'static ureq::Agent {
    static HTTPS_AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
        let config = ureq::config::Config::builder()
            .https_only(true)
            .timeout_connect(Some(DOWNLOAD_CONNECT_TIMEOUT))
            .timeout_recv_body(Some(DOWNLOAD_RECV_TIMEOUT))
            .max_redirects(MAX_REDIRECTS)
            .http_status_as_error(false)
            .build();
        ureq::Agent::new_with_config(config)
    });
    static LOOPBACK_AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
        let config = ureq::config::Config::builder()
            .timeout_connect(Some(DOWNLOAD_CONNECT_TIMEOUT))
            .timeout_recv_body(Some(DOWNLOAD_RECV_TIMEOUT))
            .max_redirects(MAX_REDIRECTS)
            .http_status_as_error(false)
            .build();
        ureq::Agent::new_with_config(config)
    });
    if crate::service::is_loopback_http(url) {
        &LOOPBACK_AGENT
    } else {
        &HTTPS_AGENT
    }
}

pub fn translate_model_pins() -> Vec<TranslateModelPin> {
    serde_json::from_str(include_str!("../models.json")).expect("翻译模型清单随程序构建")
}

pub fn translate_model_pin(pair: &str) -> Result<TranslateModelPin, ModelDownloadError> {
    let normalized = pair.trim().to_ascii_lowercase();
    translate_model_pins()
        .into_iter()
        .find(|pin| pin.id == normalized)
        .ok_or_else(|| ModelDownloadError::UnknownModel(pair.to_string()))
}

pub fn ocr_model_pins() -> Vec<OcrModelPin> {
    raw_ocr_model_pins()
}

pub fn ocr_models_installed(ocr_dir: &Path) -> bool {
    bundle::models_installed(ocr_dir)
}

pub fn translate_model_dir(models_dir: &Path, pair: &str) -> PathBuf {
    models_dir.join(pair)
}

/// 从已安装语言对目录中解析 CTranslate2 模型目录与 SentencePiece 分词器文件。
pub fn resolve_translate_model_paths(pair_dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let ct2_dir = if pair_dir.join("model").join("model.bin").is_file() {
        pair_dir.join("model")
    } else if pair_dir.join("model.bin").is_file() {
        pair_dir.to_path_buf()
    } else {
        return None;
    };

    let sp_candidates = [
        pair_dir.join("sentencepiece.model"),
        ct2_dir.join("sentencepiece.model"),
    ];
    let sp_path = sp_candidates.into_iter().find(|path| path.is_file())?;
    Some((ct2_dir, sp_path))
}

pub fn translate_model_installed(models_dir: &Path, pair: &str) -> bool {
    resolve_translate_model_paths(&translate_model_dir(models_dir, pair)).is_some()
}

/// 下载单个文件到 `dest_path`，流式写入同目录 `.part` 临时文件并校验 SHA-256，
/// 校验通过后再原子替换目标文件。
pub fn download_file_verified(
    url: &str,
    dest_path: &Path,
    expected_sha256: &str,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<(), ModelDownloadError> {
    validate_download_url(url)?;
    let expected = expected_sha256.trim().to_ascii_lowercase();
    if expected.len() != 64 || !expected.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ModelDownloadError::ChecksumMismatch {
            file: dest_path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("model")
                .to_string(),
        });
    }

    if cancel.load(Ordering::Acquire) {
        return Err(ModelDownloadError::Cancelled);
    }

    let parent = dest_path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .ok_or_else(|| ModelDownloadError::Io("Missing destination parent directory".into()))?;
    fs::create_dir_all(parent)?;

    let part_path = temp_part_path(dest_path);
    let _cleanup = PartFileGuard(&part_path);

    let response = download_agent_for_url(url)
        .get(url)
        .call()
        .map_err(map_download_error)?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(ModelDownloadError::HttpStatus(status));
    }

    let total_bytes = response
        .headers()
        .get("content-length")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|size| *size > 0);
    if let Some(total) = total_bytes {
        if total > MAX_DOWNLOAD_BYTES {
            return Err(ModelDownloadError::InvalidArchive(
                "Model exceeds maximum download size".into(),
            ));
        }
    }

    let mut body = response.into_body();
    let mut reader = body.with_config().limit(MAX_DOWNLOAD_BYTES + 1).reader();
    let mut part_file = File::create(&part_path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; DOWNLOAD_CHUNK_BYTES];
    let mut downloaded = 0_u64;

    on_progress(0, total_bytes);
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(ModelDownloadError::Cancelled);
        }
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(ModelDownloadError::Network(error.to_string())),
        };
        downloaded = downloaded.saturating_add(read as u64);
        if downloaded > MAX_DOWNLOAD_BYTES {
            return Err(ModelDownloadError::InvalidArchive(
                "Model exceeds maximum download size".into(),
            ));
        }
        part_file.write_all(&buffer[..read])?;
        digest.update(&buffer[..read]);
        on_progress(downloaded, total_bytes);
    }
    part_file.flush()?;
    drop(part_file);

    let actual_hash = format!("{:x}", digest.finalize());
    if actual_hash != expected {
        return Err(ModelDownloadError::ChecksumMismatch {
            file: dest_path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("model")
                .to_string(),
        });
    }

    replace_file(&part_path, dest_path)?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrDownloadProgress<'a> {
    pub file_index: usize,
    pub total_files: usize,
    pub file_name: &'a str,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
}

/// 下载并校验全部 PP-OCRv6 模型到 `ocr_dir`。
pub fn download_ocr_models(
    ocr_dir: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(OcrDownloadProgress<'_>),
) -> Result<(), ModelDownloadError> {
    let pins = ocr_model_pins();
    download_ocr_models_with_pins(&pins, ocr_dir, cancel, on_progress)
}

fn download_ocr_models_with_pins(
    pins: &[OcrModelPin],
    ocr_dir: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(OcrDownloadProgress<'_>),
) -> Result<(), ModelDownloadError> {
    let staging = create_sibling_staging(ocr_dir, "ocr")?;
    let _staging_guard = TempDirGuard(&staging);
    let total_files = pins.len();

    for (index, pin) in pins.iter().enumerate() {
        if cancel.load(Ordering::Acquire) {
            return Err(ModelDownloadError::Cancelled);
        }
        let staged_file = staging.join(pin.name);
        let existing_file = ocr_dir.join(pin.name);
        if existing_file.is_file() && verify_file_sha256(&existing_file, pin.sha256) {
            fs::copy(&existing_file, &staged_file)?;
            let size = fs::metadata(&staged_file)?.len();
            on_progress(OcrDownloadProgress {
                file_index: index + 1,
                total_files,
                file_name: pin.name,
                downloaded_bytes: size,
                total_bytes: Some(size),
            });
            continue;
        }
        let file_index = index + 1;
        download_file_verified(
            pin.url,
            &staged_file,
            pin.sha256,
            cancel,
            &mut |downloaded_bytes, total_bytes| {
                on_progress(OcrDownloadProgress {
                    file_index,
                    total_files,
                    file_name: pin.name,
                    downloaded_bytes,
                    total_bytes,
                });
            },
        )?;
    }

    for pin in pins {
        if !verify_file_sha256(&staging.join(pin.name), pin.sha256) {
            return Err(ModelDownloadError::ChecksumMismatch {
                file: pin.name.to_string(),
            });
        }
    }

    let backup = swap_directory(&staging, ocr_dir)?;
    for pin in pins {
        if !verify_file_sha256(&ocr_dir.join(pin.name), pin.sha256) {
            return Err(ModelDownloadError::ChecksumMismatch {
                file: pin.name.to_string(),
            });
        }
    }
    if let Some(backup) = backup {
        backup.commit();
    }
    Ok(())
}

/// 从本地目录导入离线 PP-OCRv6 模型，导入前严格校验 5 个文件的 SHA-256。
pub fn import_ocr_models_dir(source_dir: &Path, ocr_dir: &Path) -> Result<(), ModelDownloadError> {
    verify_models(source_dir).map_err(ModelDownloadError::InvalidArchive)?;
    let staging = create_sibling_staging(ocr_dir, "ocr-import")?;
    let _staging_guard = TempDirGuard(&staging);

    for pin in ocr_model_pins() {
        let src = source_dir.join(pin.name);
        let dst = staging.join(pin.name);
        fs::copy(&src, &dst)?;
        verify_model(&staging, pin.name).map_err(ModelDownloadError::InvalidArchive)?;
    }

    if let Some(backup) = swap_directory(&staging, ocr_dir)? {
        backup.commit();
    }
    Ok(())
}

pub fn delete_ocr_models(ocr_dir: &Path) -> Result<(), ModelDownloadError> {
    if ocr_dir.as_os_str().is_empty() {
        return Ok(());
    }
    match fs::remove_dir_all(ocr_dir) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(ModelDownloadError::Io(error.to_string())),
    }
}

/// 下载并校验指定的 Argos Translate 语言对 `.argosmodel` 包，解压到 `<models_dir>/<pair>/`。
pub fn download_translate_model(
    pair: &str,
    models_dir: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<(), ModelDownloadError> {
    let pin = translate_model_pin(pair)?;
    download_translate_model_with_pin(&pin, models_dir, cancel, on_progress)
}

fn download_translate_model_with_pin(
    pin: &TranslateModelPin,
    models_dir: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<(), ModelDownloadError> {
    fs::create_dir_all(models_dir)?;
    let archive_path = models_dir.join(format!(".{}-{}.argosmodel", pin.id, next_seq()));
    let _archive_guard = PartFileGuard(&archive_path);
    download_file_verified(&pin.url, &archive_path, &pin.sha256, cancel, on_progress)?;
    if cancel.load(Ordering::Acquire) {
        return Err(ModelDownloadError::Cancelled);
    }
    let dest_dir = translate_model_dir(models_dir, &pin.id);
    extract_argos_zip_for_pair(&archive_path, Some(&pin.id), &dest_dir)
}

/// 从本地 `.argosmodel` 文件导入离线翻译模型，解压前强制校验 SHA-256 摘要。
pub fn import_translate_model_zip(
    zip_path: &Path,
    pair: &str,
    models_dir: &Path,
) -> Result<(), ModelDownloadError> {
    let pin = translate_model_pin(pair)?;
    if !verify_file_sha256(zip_path, &pin.sha256) {
        return Err(ModelDownloadError::ChecksumMismatch {
            file: zip_path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(&pin.id)
                .to_string(),
        });
    }
    fs::create_dir_all(models_dir)?;
    extract_argos_zip_for_pair(
        zip_path,
        Some(&pin.id),
        &translate_model_dir(models_dir, &pin.id),
    )
}

pub fn delete_translate_model(pair: &str, models_dir: &Path) -> Result<(), ModelDownloadError> {
    let _ = translate_model_pin(pair)?;
    let target = translate_model_dir(models_dir, &pair.trim().to_ascii_lowercase());
    match fs::remove_dir_all(target) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(ModelDownloadError::Io(error.to_string())),
    }
}

/// 安全解压 `.argosmodel` ZIP 归档到 `dest_dir`：
/// - 使用 `enclosed_name()` 拒绝路径穿越（zip-slip）
/// - 拒绝符号链接
/// - 限制最大条目数（1024）与最大解压总字节数（512 MiB）
/// - 若所有条目共用同一个顶层目录名则剥离该前缀
/// - 先落入同文件系统临时目录校验完整性，再原子替换 `dest_dir`
pub fn extract_argos_zip(zip_path: &Path, dest_dir: &Path) -> Result<(), ModelDownloadError> {
    extract_argos_zip_for_pair(zip_path, None, dest_dir)
}

#[derive(Deserialize)]
struct ArgosMetadata {
    from_code: Option<String>,
    to_code: Option<String>,
}

fn extract_argos_zip_for_pair(
    zip_path: &Path,
    expected_pair: Option<&str>,
    dest_dir: &Path,
) -> Result<(), ModelDownloadError> {
    let file = File::open(zip_path)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|error| ModelDownloadError::InvalidArchive(error.to_string()))?;

    if archive.len() > MAX_ARGOS_ENTRIES {
        return Err(ModelDownloadError::InvalidArchive(
            "Archive contains too many entries".into(),
        ));
    }

    let mut entry_paths = Vec::with_capacity(archive.len());
    let mut declared_total = 0_u64;
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|error| ModelDownloadError::InvalidArchive(error.to_string()))?;
        let enclosed = entry
            .enclosed_name()
            .ok_or_else(|| ModelDownloadError::InvalidArchive("Unsafe archive path".into()))?;
        if is_zip_symlink(entry.unix_mode()) {
            return Err(ModelDownloadError::InvalidArchive(
                "Symlinks are not allowed in model archives".into(),
            ));
        }
        declared_total = declared_total.saturating_add(entry.size());
        if declared_total > MAX_ARGOS_UNCOMPRESSED_BYTES {
            return Err(ModelDownloadError::InvalidArchive(
                "Archive exceeds uncompressed size budget".into(),
            ));
        }
        entry_paths.push(enclosed);
    }

    let strip_prefix = common_top_dir(&entry_paths);
    let staging = create_sibling_staging(dest_dir, "translate")?;
    let _staging_guard = TempDirGuard(&staging);

    let mut actual_total = 0_u64;
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|error| ModelDownloadError::InvalidArchive(error.to_string()))?;
        let enclosed = entry
            .enclosed_name()
            .ok_or_else(|| ModelDownloadError::InvalidArchive("Unsafe archive path".into()))?;
        let relative = match &strip_prefix {
            Some(prefix) => enclosed.strip_prefix(prefix).unwrap_or(&enclosed),
            None => &enclosed,
        };
        if relative.as_os_str().is_empty() {
            continue;
        }
        // 确保剥离前缀后路径仍然纯相对。
        if relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
        {
            return Err(ModelDownloadError::InvalidArchive(
                "Unexpected path component in archive".into(),
            ));
        }

        let target = staging.join(relative);
        if entry.is_dir() {
            fs::create_dir_all(&target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }

        let remaining = MAX_ARGOS_UNCOMPRESSED_BYTES.saturating_sub(actual_total);
        let mut out = File::create(&target)?;
        let copied = io::copy(&mut entry.take(remaining + 1), &mut out)?;
        actual_total = actual_total.saturating_add(copied);
        if actual_total > MAX_ARGOS_UNCOMPRESSED_BYTES {
            return Err(ModelDownloadError::InvalidArchive(
                "Archive exceeds uncompressed size budget".into(),
            ));
        }
    }

    if let Some(expected_pair) = expected_pair {
        verify_expected_pair_metadata(&staging, expected_pair)?;
    }

    if resolve_translate_model_paths(&staging).is_none() {
        return Err(ModelDownloadError::InvalidArchive(
            "Archive is missing model.bin or sentencepiece.model".into(),
        ));
    }

    if let Some(backup) = swap_directory(&staging, dest_dir)? {
        backup.commit();
    }
    Ok(())
}

fn verify_expected_pair_metadata(
    staging: &Path,
    expected_pair: &str,
) -> Result<(), ModelDownloadError> {
    let metadata_path = staging.join("metadata.json");
    if !metadata_path.is_file() {
        return Err(ModelDownloadError::InvalidArchive(
            "Archive is missing metadata.json".into(),
        ));
    }
    let content = fs::read_to_string(&metadata_path)?;
    let metadata: ArgosMetadata = serde_json::from_str(&content)
        .map_err(|error| ModelDownloadError::InvalidArchive(error.to_string()))?;
    let from = metadata
        .from_code
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            ModelDownloadError::InvalidArchive("Archive metadata.json is missing from_code".into())
        })?;
    let to = metadata
        .to_code
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            ModelDownloadError::InvalidArchive("Archive metadata.json is missing to_code".into())
        })?;
    let actual_pair = format!("{}-{}", from.to_ascii_lowercase(), to.to_ascii_lowercase());
    if actual_pair != expected_pair {
        return Err(ModelDownloadError::InvalidArchive(format!(
            "Archive language pair {actual_pair} does not match {expected_pair}"
        )));
    }
    Ok(())
}

fn common_top_dir(paths: &[PathBuf]) -> Option<PathBuf> {
    let mut first_components = HashSet::new();
    let mut has_files = false;
    for path in paths {
        let mut components = path.components();
        let Some(Component::Normal(first)) = components.next() else {
            return None;
        };
        if components.next().is_some() {
            has_files = true;
        }
        first_components.insert(first.to_os_string());
        if first_components.len() > 1 {
            return None;
        }
    }
    if !has_files {
        return None;
    }
    first_components.into_iter().next().map(PathBuf::from)
}

fn is_zip_symlink(unix_mode: Option<u32>) -> bool {
    unix_mode.is_some_and(|mode| (mode & 0o170000) == 0o120000)
}

fn verify_file_sha256(path: &Path, expected_sha256: &str) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut digest = Sha256::new();
    if io::copy(&mut file, &mut digest).is_err() {
        return false;
    }
    format!("{:x}", digest.finalize()) == expected_sha256.trim().to_ascii_lowercase()
}

fn validate_download_url(url: &str) -> Result<(), ModelDownloadError> {
    let parsed = Url::parse(url.trim()).map_err(|_| ModelDownloadError::InvalidUrl)?;
    match (parsed.scheme(), parsed.host()) {
        ("https", Some(_)) => Ok(()),
        ("http", Some(Host::Domain(host))) if host.eq_ignore_ascii_case("localhost") => Ok(()),
        ("http", Some(Host::Ipv4(addr))) if addr.is_loopback() => Ok(()),
        ("http", Some(Host::Ipv6(addr))) if addr.is_loopback() => Ok(()),
        _ => Err(ModelDownloadError::InvalidUrl),
    }
}

fn map_download_error(error: ureq::Error) -> ModelDownloadError {
    match error {
        ureq::Error::StatusCode(status) => ModelDownloadError::HttpStatus(status),
        other => ModelDownloadError::Network(other.to_string()),
    }
}

fn next_seq() -> u64 {
    STAGING_SEQ.fetch_add(1, Ordering::Relaxed)
}

fn temp_part_path(dest_path: &Path) -> PathBuf {
    let file_name = dest_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("model");
    dest_path.with_file_name(format!(
        ".{file_name}.{}.{}.part",
        std::process::id(),
        next_seq()
    ))
}

fn create_sibling_staging(dest_dir: &Path, label: &str) -> Result<PathBuf, ModelDownloadError> {
    let parent = dest_dir
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .ok_or_else(|| ModelDownloadError::Io("Missing destination parent directory".into()))?;
    fs::create_dir_all(parent)?;
    let staging = parent.join(format!(
        ".{label}-staging-{}-{}",
        std::process::id(),
        next_seq()
    ));
    fs::create_dir_all(&staging)?;
    Ok(staging)
}

fn replace_file(src: &Path, dest: &Path) -> io::Result<()> {
    match fs::rename(src, dest) {
        Ok(()) => Ok(()),
        Err(error) if dest.exists() => {
            let _ = fs::remove_file(dest);
            fs::rename(src, dest).map_err(|_| error)
        }
        Err(error) => Err(error),
    }
}

struct BackupDirGuard {
    backup_path: PathBuf,
    dest_dir: PathBuf,
    committed: bool,
}

impl BackupDirGuard {
    fn commit(mut self) {
        self.committed = true;
        let _ = fs::remove_dir_all(&self.backup_path);
    }
}

impl Drop for BackupDirGuard {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        if self.dest_dir.exists() {
            let _ = fs::remove_dir_all(&self.dest_dir);
        }
        let _ = fs::rename(&self.backup_path, &self.dest_dir);
    }
}

/// 将 `staging` 原子切换到 `dest_dir`，返回备份恢复句柄；调用方在最终校验通过后须调用 `commit()`，
/// 否则句柄析构时自动将旧目录恢复原位。
fn swap_directory(
    staging: &Path,
    dest_dir: &Path,
) -> Result<Option<BackupDirGuard>, ModelDownloadError> {
    let backup = if dest_dir.exists() {
        let backup_path = create_sibling_staging(dest_dir, "backup")?;
        let _ = fs::remove_dir(&backup_path);
        fs::rename(dest_dir, &backup_path)?;
        Some(backup_path)
    } else {
        None
    };

    if let Err(error) = fs::rename(staging, dest_dir) {
        if let Some(backup_path) = backup {
            let _ = fs::rename(backup_path, dest_dir);
        }
        return Err(ModelDownloadError::Io(error.to_string()));
    }

    Ok(backup.map(|backup_path| BackupDirGuard {
        backup_path,
        dest_dir: dest_dir.to_path_buf(),
        committed: false,
    }))
}

struct PartFileGuard<'a>(&'a Path);

impl Drop for PartFileGuard<'_> {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0);
    }
}

struct TempDirGuard<'a>(&'a Path);

impl Drop for TempDirGuard<'_> {
    fn drop(&mut self) {
        if self.0.exists() {
            let _ = fs::remove_dir_all(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{MockResponse, MockServer};
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "clippy-models-test-{label}-{}-{}",
                std::process::id(),
                next_seq()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    fn build_zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cursor = io::Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut cursor);
            let options =
                SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            for (name, content) in entries {
                if name.ends_with('/') {
                    writer.add_directory(*name, options).unwrap();
                } else {
                    writer.start_file(*name, options).unwrap();
                    writer.write_all(content).unwrap();
                }
            }
            writer.finish().unwrap();
        }
        cursor.into_inner()
    }

    #[test]
    fn model_manifest_pins_en_zh_and_zh_en() {
        let pins = translate_model_pins();
        assert_eq!(pins.len(), 2);
        assert_eq!(pins[0].id, "en-zh");
        assert_eq!(pins[1].id, "zh-en");
        for pin in &pins {
            assert!(pin.url.starts_with("https://"));
            assert_eq!(pin.sha256.len(), 64);
            assert!(pin.size_bytes > 0);
        }
    }

    #[test]
    fn download_file_verified_streams_reports_progress_and_checks_sha256() {
        let dir = TestDir::new("download-ok");
        let dest = dir.0.join("sample.bin");
        let payload = "clippy-offline-model-bytes".repeat(256);
        let expected_hash = sha256_hex(payload.as_bytes());
        let server = MockServer::new(vec![MockResponse::text(payload.clone())]);
        let cancel = AtomicBool::new(false);
        let mut updates = Vec::new();

        download_file_verified(
            &format!("{}/sample.bin", server.base_url),
            &dest,
            &expected_hash,
            &cancel,
            &mut |downloaded, total| updates.push((downloaded, total)),
        )
        .unwrap();
        server.recv();
        server.finish();

        assert_eq!(fs::read_to_string(&dest).unwrap(), payload);
        assert_eq!(updates.first().unwrap().0, 0);
        assert_eq!(updates.last().unwrap().0, payload.len() as u64);
        assert_eq!(updates.last().unwrap().1, Some(payload.len() as u64));
    }

    #[test]
    fn download_rejects_checksum_mismatch_and_leaves_no_partial_file() {
        let dir = TestDir::new("bad-hash");
        let dest = dir.0.join("sample.bin");
        let server = MockServer::new(vec![MockResponse::text("corrupt-bytes")]);
        let cancel = AtomicBool::new(false);

        let error = download_file_verified(
            &format!("{}/sample.bin", server.base_url),
            &dest,
            &"0".repeat(64),
            &cancel,
            &mut |_, _| {},
        )
        .unwrap_err();
        server.recv();
        server.finish();

        assert!(matches!(error, ModelDownloadError::ChecksumMismatch { .. }));
        assert!(!dest.exists());
        let leftover_parts: Vec<_> = fs::read_dir(&dir.0)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".part"))
            .collect();
        assert!(leftover_parts.is_empty());
    }

    #[test]
    fn cancelled_download_aborts_cleanly_without_leaving_output() {
        let dir = TestDir::new("cancelled");
        let dest = dir.0.join("sample.bin");
        let cancel = AtomicBool::new(true);

        let error = download_file_verified(
            "https://example.invalid/sample.bin",
            &dest,
            &"a".repeat(64),
            &cancel,
            &mut |_, _| {},
        )
        .unwrap_err();

        assert_eq!(error, ModelDownloadError::Cancelled);
        assert!(!dest.exists());
    }

    #[test]
    fn argos_zip_extraction_strips_single_root_dir_and_installs_atomically() {
        let dir = TestDir::new("extract-argos");
        let zip_path = dir.0.join("en-zh.argosmodel");
        let models_dir = dir.0.join("models");
        let zip_bytes = build_zip_bytes(&[
            ("translate-en_zh-1_9/", b""),
            (
                "translate-en_zh-1_9/metadata.json",
                br#"{"from_code":"en","to_code":"zh"}"#,
            ),
            ("translate-en_zh-1_9/sentencepiece.model", b"sp-bytes"),
            ("translate-en_zh-1_9/model/", b""),
            ("translate-en_zh-1_9/model/model.bin", b"ct2-bytes"),
        ]);
        fs::write(&zip_path, &zip_bytes).unwrap();

        extract_argos_zip_for_pair(
            &zip_path,
            Some("en-zh"),
            &translate_model_dir(&models_dir, "en-zh"),
        )
        .unwrap();

        assert!(translate_model_installed(&models_dir, "en-zh"));
        let pair_dir = translate_model_dir(&models_dir, "en-zh");
        assert!(pair_dir.join("sentencepiece.model").is_file());
        assert!(pair_dir.join("model/model.bin").is_file());

        // 卸载/删除只移除该语言对目录
        delete_translate_model("en-zh", &models_dir).unwrap();
        assert!(!translate_model_installed(&models_dir, "en-zh"));
    }

    #[test]
    fn import_translate_model_zip_rejects_unpinned_checksum() {
        let dir = TestDir::new("import-unpinned");
        let zip_path = dir.0.join("fake-en-zh.argosmodel");
        let models_dir = dir.0.join("models");
        let zip_bytes = build_zip_bytes(&[
            (
                "translate-en_zh-1_9/metadata.json",
                br#"{"from_code":"en","to_code":"zh"}"#,
            ),
            ("translate-en_zh-1_9/sentencepiece.model", b"sp-bytes"),
            ("translate-en_zh-1_9/model/model.bin", b"ct2-bytes"),
        ]);
        fs::write(&zip_path, &zip_bytes).unwrap();

        let err = import_translate_model_zip(&zip_path, "en-zh", &models_dir).unwrap_err();
        assert!(matches!(err, ModelDownloadError::ChecksumMismatch { .. }));
        assert!(!translate_model_installed(&models_dir, "en-zh"));
    }

    #[test]
    fn argos_zip_extraction_rejects_zip_slip_and_wrong_pair_metadata() {
        let dir = TestDir::new("zip-slip");
        let bad_zip = dir.0.join("evil.argosmodel");
        let models_dir = dir.0.join("models");

        let zip_bytes = build_zip_bytes(&[
            ("../escape.txt", b"boom"),
            ("model/model.bin", b"ct2"),
            ("sentencepiece.model", b"sp"),
        ]);
        fs::write(&bad_zip, zip_bytes).unwrap();
        let error = extract_argos_zip(&bad_zip, &models_dir.join("en-zh")).unwrap_err();
        assert!(matches!(error, ModelDownloadError::InvalidArchive(_)));
        assert!(!dir.0.join("escape.txt").exists());

        let wrong_pair_zip = dir.0.join("zh-en.argosmodel");
        let wrong_bytes = build_zip_bytes(&[
            (
                "translate-zh_en-1_9/metadata.json",
                br#"{"from_code":"zh","to_code":"en"}"#,
            ),
            ("translate-zh_en-1_9/sentencepiece.model", b"sp"),
            ("translate-zh_en-1_9/model/model.bin", b"ct2"),
        ]);
        fs::write(&wrong_pair_zip, wrong_bytes).unwrap();
        let mismatch = extract_argos_zip_for_pair(
            &wrong_pair_zip,
            Some("en-zh"),
            &translate_model_dir(&models_dir, "en-zh"),
        )
        .unwrap_err();
        assert!(matches!(mismatch, ModelDownloadError::InvalidArchive(_)));

        let missing_meta_zip = dir.0.join("no-meta.argosmodel");
        let missing_meta_bytes = build_zip_bytes(&[
            ("translate-en_zh-1_9/sentencepiece.model", b"sp"),
            ("translate-en_zh-1_9/model/model.bin", b"ct2"),
        ]);
        fs::write(&missing_meta_zip, missing_meta_bytes).unwrap();
        let missing_meta = extract_argos_zip_for_pair(
            &missing_meta_zip,
            Some("en-zh"),
            &translate_model_dir(&models_dir, "en-zh"),
        )
        .unwrap_err();
        assert!(matches!(
            missing_meta,
            ModelDownloadError::InvalidArchive(_)
        ));
    }

    #[test]
    fn ocr_mock_download_reuses_verified_files_and_cleans_up() {
        let dir = TestDir::new("ocr-mock");
        let ocr_dir = dir.0.join("ocr");
        let det_bytes = b"mock-det-onnx";
        let rec_bytes = b"mock-rec-onnx";
        let server = MockServer::new(vec![
            MockResponse::text("mock-det-onnx"),
            MockResponse::text("mock-rec-onnx"),
        ]);
        let pins = vec![
            OcrModelPin {
                name: "det.onnx",
                url: Box::leak(format!("{}/det.onnx", server.base_url).into_boxed_str()),
                sha256: Box::leak(sha256_hex(det_bytes).into_boxed_str()),
            },
            OcrModelPin {
                name: "rec.onnx",
                url: Box::leak(format!("{}/rec.onnx", server.base_url).into_boxed_str()),
                sha256: Box::leak(sha256_hex(rec_bytes).into_boxed_str()),
            },
        ];
        let cancel = AtomicBool::new(false);
        let mut seen_steps = Vec::new();

        download_ocr_models_with_pins(&pins, &ocr_dir, &cancel, &mut |progress| {
            seen_steps.push((
                progress.file_index,
                progress.total_files,
                progress.file_name.to_string(),
            ));
        })
        .unwrap();
        server.recv();
        server.recv();
        server.finish();

        assert_eq!(fs::read(ocr_dir.join("det.onnx")).unwrap(), det_bytes);
        assert_eq!(fs::read(ocr_dir.join("rec.onnx")).unwrap(), rec_bytes);
        assert!(seen_steps
            .iter()
            .any(|(i, t, n)| *i == 1 && *t == 2 && n == "det.onnx"));
        assert!(seen_steps
            .iter()
            .any(|(i, t, n)| *i == 2 && *t == 2 && n == "rec.onnx"));

        delete_ocr_models(&ocr_dir).unwrap();
        assert!(!ocr_dir.exists());
    }
}
