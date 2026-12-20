use super::{
    enhanced::{cached, remember},
    native_layout::group_lines_structured_with_image,
    runtime::{ocr_runtime, prepare_permit},
    tesseract::RECOGNITION_TIMEOUT,
    OcrLine, OcrParagraph, OcrPipeline, StructuredOcr, StructuredResult,
};
use clippy_ocr_protocol::{
    bundle, rgba_bytes, validate_recognition, Recognition, Reply, Request, Rotation, ENGINE_ID,
    MAX_REPLY_BYTES, WORKER_NAME,
};
use image::RgbaImage;
use sha2::{Digest, Sha256};
use std::{
    io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, PoisonError,
    },
    thread,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::{mpsc, oneshot},
};

const IDLE_TIMEOUT: Duration = Duration::from_secs(10);
const CANCELLATION_POLL: Duration = Duration::from_millis(20);
pub const MISSING_MODELS_MESSAGE: &str =
    "Offline OCR models are not installed. Download them in Settings.";

pub struct NativeOcr {
    bundle: PathBuf,
    models_dir: PathBuf,
    instance: u64,
    state: Mutex<State>,
}

enum State {
    Idle,
    Running(Supervisor),
    Stopped,
}

struct Supervisor {
    requests: mpsc::Sender<Job>,
    stop: oneshot::Sender<()>,
    thread: thread::JoinHandle<()>,
}

struct Job {
    key: String,
    image: Arc<RgbaImage>,
    complete: oneshot::Sender<StructuredResult>,
}

impl NativeOcr {
    pub fn new(bundle: PathBuf, models_dir: PathBuf) -> Self {
        static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(0);
        Self {
            bundle,
            models_dir,
            instance: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
            state: Mutex::new(State::Idle),
        }
    }

    pub fn models_dir(&self) -> &Path {
        &self.models_dir
    }

    pub fn check_runtime(&self) -> Result<(), String> {
        if !self.bundle.is_absolute() {
            return Err("OCR bundle directory must be absolute".into());
        }
        for name in [WORKER_NAME, bundle::RUNTIME] {
            let metadata = std::fs::metadata(self.bundle.join(name))
                .map_err(|error| format!("Cannot access OCR file {name}: {error}"))?;
            if !metadata.is_file() || metadata.len() == 0 {
                return Err(format!("Expected a non-empty OCR file: {name}"));
            }
        }
        Ok(())
    }

    pub fn check_models(&self) -> Result<(), String> {
        if !self.models_dir.is_absolute() {
            return Err("OCR models directory must be absolute".into());
        }
        if !model_files_present(&self.models_dir) {
            return Err(MISSING_MODELS_MESSAGE.into());
        }
        bundle::verify_models(&self.models_dir)
    }

    pub fn check_assets(&self) -> Result<(), String> {
        self.check_runtime()?;
        self.check_models()
    }

    pub async fn recognize(
        self: Arc<Self>,
        image: Arc<RgbaImage>,
        cancelled: Arc<AtomicBool>,
    ) -> StructuredResult {
        rgba_bytes(image.width(), image.height())?;
        if cancelled.load(Ordering::Acquire) {
            return Err("OCR 请求已取消".into());
        }
        let preparation = prepare_permit()?;
        let input = Arc::clone(&image);
        let models_dir = self.models_dir.clone();
        let instance = self.instance;
        let key = tokio::task::spawn_blocking(move || {
            let _preparation = preparation;
            if !model_files_present(&models_dir) {
                return Err(MISSING_MODELS_MESSAGE.to_owned());
            }
            let models_tag = models_cache_tag(&models_dir);
            Ok::<_, String>(format!(
                "{ENGINE_ID}:{instance}:{}x{}:{:x}:models={models_tag}",
                input.width(),
                input.height(),
                Sha256::digest(input.as_raw()),
            ))
        })
        .await
        .map_err(|_| "OCR 图像身份计算失败".to_string())??;
        ocr_runtime()
            .run_structured_cancellable(key.clone(), Some(cancelled), move || async move {
                if let Some(result) = cached(&key) {
                    return Ok(result);
                }
                let (complete, result) = oneshot::channel();
                self.sender()?
                    .send(Job {
                        key: key.clone(),
                        image,
                        complete,
                    })
                    .await
                    .map_err(|_| "OCR 监督线程已退出".to_string())?;
                let result = result
                    .await
                    .map_err(|_| "OCR 监督线程已退出".to_string())??;
                remember(key, &result);
                Ok(result)
            })
            .await
    }

    fn sender(&self) -> Result<mpsc::Sender<Job>, String> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        match &*state {
            State::Running(supervisor) => return Ok(supervisor.requests.clone()),
            State::Stopped => return Err("OCR 监督线程已关闭".into()),
            State::Idle => {}
        }
        if !self.bundle.is_absolute() {
            return Err("OCR bundle directory must be absolute".into());
        }
        if !self.models_dir.is_absolute() {
            return Err("OCR models directory must be absolute".into());
        }
        if !model_files_present(&self.models_dir) {
            return Err(MISSING_MODELS_MESSAGE.into());
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| format!("启动 OCR 监督运行时失败: {error}"))?;
        let (requests, receiver) = mpsc::channel(1);
        let (stop, stopped) = oneshot::channel();
        let bundle = self.bundle.clone();
        let models_dir = self.models_dir.clone();
        let thread = thread::Builder::new()
            .name("clippy-ocr-supervisor".into())
            .spawn(move || runtime.block_on(supervise(&bundle, &models_dir, receiver, stopped)))
            .map_err(|error| format!("启动 OCR 监督线程失败: {error}"))?;
        *state = State::Running(Supervisor {
            requests: requests.clone(),
            stop,
            thread,
        });
        Ok(requests)
    }

    /// 停止当前运行中的 OCR 监督线程与子进程，同时保留状态为 `Idle` 以便后续再次按需拉起。
    pub fn reset_worker(&self) {
        let supervisor = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if matches!(&*guard, State::Running(_)) {
                match std::mem::replace(&mut *guard, State::Idle) {
                    State::Running(supervisor) => Some(supervisor),
                    _ => unreachable!(),
                }
            } else {
                None
            }
        };
        if let Some(supervisor) = supervisor {
            let _ = supervisor.stop.send(());
            let _ = supervisor.thread.join();
        }
    }

    pub fn shutdown(&self) {
        let state = std::mem::replace(
            &mut *self.state.lock().unwrap_or_else(PoisonError::into_inner),
            State::Stopped,
        );
        if let State::Running(supervisor) = state {
            let _ = supervisor.stop.send(());
            let _ = supervisor.thread.join();
        }
    }
}

impl Drop for NativeOcr {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn model_files_present(models_dir: &Path) -> bool {
    bundle::model_pins().into_iter().all(|pin| {
        std::fs::metadata(models_dir.join(pin.name))
            .is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
    })
}

fn models_cache_tag(models_dir: &Path) -> String {
    let mut hasher = Sha256::new();
    for pin in bundle::model_pins() {
        let Ok(metadata) = std::fs::metadata(models_dir.join(pin.name)) else {
            return "missing".into();
        };
        if !metadata.is_file() {
            return "missing".into();
        }
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |duration| duration.as_nanos());
        hasher.update(pin.name.as_bytes());
        hasher.update(metadata.len().to_le_bytes());
        hasher.update(modified.to_le_bytes());
    }
    format!("{:x}", hasher.finalize())
}

async fn supervise(
    bundle: &Path,
    models_dir: &Path,
    mut requests: mpsc::Receiver<Job>,
    mut stopped: oneshot::Receiver<()>,
) {
    let mut worker = None;
    let mut id = 0;
    loop {
        let job = tokio::select! {
            biased;
            _ = &mut stopped => break,
            job = requests.recv() => match job {
                Some(job) => job,
                None => break,
            },
            _ = tokio::time::sleep(IDLE_TIMEOUT), if worker.is_some() => {
                reap(&mut worker).await;
                continue;
            }
        };
        id += 1;
        let result = tokio::select! {
            biased;
            _ = &mut stopped => {
                reap(&mut worker).await;
                let _ = job.complete.send(Err("OCR 监督线程已关闭".into()));
                return;
            }
            _ = no_consumers(&job.key) => Err("OCR 请求已取消".into()),
            result = tokio::time::timeout(
                RECOGNITION_TIMEOUT,
                recognize_in_worker(bundle, models_dir, &mut worker, id, &job.image),
            ) => result.unwrap_or_else(|_| Err("OCR 识别超时".into())),
        };
        if result.is_err() {
            reap(&mut worker).await;
        }
        let _ = job.complete.send(result);
    }
    reap(&mut worker).await;
}

async fn no_consumers(key: &str) {
    while !ocr_runtime().retire_abandoned_snapshot(key) {
        tokio::time::sleep(CANCELLATION_POLL).await;
    }
}

async fn reap(worker: &mut Option<Session>) {
    if let Some(mut worker) = worker.take() {
        // 回收完成后才通知共享调度器，让排队任务取得执行许可。
        let _ = worker.child.kill().await;
        let _ = worker.child.wait().await;
    }
}

async fn recognize_in_worker(
    bundle: &Path,
    models_dir: &Path,
    worker: &mut Option<Session>,
    id: u64,
    image: &RgbaImage,
) -> StructuredResult {
    if worker.is_none() {
        *worker = Some(Session::spawn(bundle, models_dir)?);
    }
    let request = Request {
        id,
        width: image.width(),
        height: image.height(),
    };
    let result = worker
        .as_mut()
        .expect("OCR worker 已启动")
        .recognize(request, image.as_raw())
        .await?;
    Ok(structured(request, result, Some(image)))
}

struct Session {
    child: Child,
    input: ChildStdin,
    output: ChildStdout,
}

impl Session {
    fn spawn(bundle: &Path, models_dir: &Path) -> Result<Self, String> {
        let mut command = Command::new(bundle.join(WORKER_NAME));
        command.arg(bundle).arg("--models-dir").arg(models_dir);
        command
            .env("ORT_DISABLE_TELEMETRY", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let mut child = command
            .spawn()
            .map_err(|error| format!("Cannot start offline OCR worker: {error}"))?;
        let input = child.stdin.take().expect("OCR stdin 已配置");
        let output = child.stdout.take().expect("OCR stdout 已配置");
        Ok(Self {
            child,
            input,
            output,
        })
    }

    async fn recognize(&mut self, request: Request, pixels: &[u8]) -> Result<Recognition, String> {
        let (_, reply) = tokio::try_join!(
            async {
                self.input.write_all(&request.encode()).await?;
                self.input.write_all(pixels).await?;
                self.input.flush().await
            },
            read_reply(&mut self.output),
        )
        .map_err(|error| format!("Offline OCR worker communication failed: {error}"))?;
        if reply.id != request.id {
            return Err("Offline OCR reply did not match its request".into());
        }
        let result = reply.result?;
        validate_recognition(&result, request)?;
        Ok(result)
    }
}

async fn read_reply(output: &mut ChildStdout) -> io::Result<Reply> {
    let bytes = output.read_u32_le().await? as usize;
    if bytes == 0 || bytes > MAX_REPLY_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "OCR reply exceeds the pipe budget",
        ));
    }
    let mut reply = vec![0; bytes];
    output.read_exact(&mut reply).await?;
    serde_json::from_slice(&reply)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn structured(
    request: Request,
    result: Recognition,
    upright_image: Option<&RgbaImage>,
) -> StructuredOcr {
    let rotation = result.document_orientation.unwrap_or(Rotation::Upright);
    let visual_image = (rotation == Rotation::Upright)
        .then_some(upright_image)
        .flatten();
    let blocks = group_lines_structured_with_image(visual_image, &result.lines);
    let count = result.lines.len();
    let mut source: Vec<_> = result.lines.into_iter().map(Some).collect();
    let mut text = String::new();
    let mut lines = Vec::with_capacity(count);
    let mut paragraphs = Vec::with_capacity(blocks.len());
    for (index, block) in blocks.into_iter().enumerate() {
        let paragraph_id = index as u32;
        if index > 0 && !text.is_empty() && !block.text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(&block.text);
        let mut line_ids = Vec::with_capacity(block.box_ids.len());
        for raw_idx in block.box_ids {
            let line = source[raw_idx as usize]
                .take()
                .expect("排版为每行分配唯一段落");
            let id = lines.len() as u32;
            line_ids.push(id);
            lines.push(OcrLine {
                id,
                quad: line
                    .quad
                    .map(|point| rotation.to_source(point, request))
                    .to_vec(),
                text: line.text,
                accepted: true,
                confidence: line.confidence,
                char_confidences: Vec::new(),
                paragraph_id,
                reading_order: id,
            });
        }
        paragraphs.push(OcrParagraph {
            id: paragraph_id,
            line_ids,
            reading_order: paragraph_id,
        });
    }
    StructuredOcr {
        width: request.width,
        height: request.height,
        text,
        lines,
        paragraphs,
        pipeline: OcrPipeline {
            id: ENGINE_ID.into(),
            engine: ENGINE_ID.into(),
            feature_schema: None,
            layout_executed: count > 1,
            layout_reason: match count {
                0 => Some("no_text".into()),
                1 => Some("single_line".into()),
                _ => None,
            },
        },
        fallback_reason: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::imageops;
    use std::time::Instant;

    fn test_bundle() -> PathBuf {
        PathBuf::from(std::env::var_os("CLIPPY_NATIVE_OCR_TEST_BUNDLE").unwrap())
    }

    fn test_models_dir() -> PathBuf {
        std::env::var_os("CLIPPY_NATIVE_OCR_TEST_MODELS")
            .map(PathBuf::from)
            .unwrap_or_else(|| test_bundle().join("models"))
    }

    fn fixture(name: &str) -> RgbaImage {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        image::open(
            root.join("../../apps/legacy-tauri/native/ocr-sidecar/quality-fixtures")
                .join(name),
        )
        .unwrap()
        .into_rgba8()
    }

    #[tokio::test]
    async fn missing_models_report_actionable_error_before_spawning_worker() {
        let bundle = tempfile::tempdir().unwrap();
        let models = tempfile::tempdir().unwrap();
        let engine = Arc::new(NativeOcr::new(
            bundle.path().to_path_buf(),
            models.path().to_path_buf(),
        ));
        assert_eq!(engine.check_models().unwrap_err(), MISSING_MODELS_MESSAGE);
        let image = Arc::new(RgbaImage::from_pixel(64, 32, image::Rgba([255; 4])));
        let result = engine
            .recognize(image, Arc::new(AtomicBool::new(false)))
            .await;
        assert_eq!(result.unwrap_err(), MISSING_MODELS_MESSAGE);
    }

    #[test]
    fn reset_worker_leaves_engine_recoverable_unlike_shutdown() {
        let bundle = tempfile::tempdir().unwrap();
        let models = tempfile::tempdir().unwrap();
        let engine = NativeOcr::new(bundle.path().to_path_buf(), models.path().to_path_buf());
        engine.reset_worker();
        assert!(matches!(*engine.state.lock().unwrap(), State::Idle));

        // 已有缺失模型的错误路径应按模型缺失返回，而非变成永久 Stopped。
        assert_eq!(
            engine.sender().err().as_deref(),
            Some(MISSING_MODELS_MESSAGE)
        );

        engine.shutdown();
        assert!(matches!(*engine.state.lock().unwrap(), State::Stopped));
        assert_eq!(engine.sender().err().as_deref(), Some("OCR 监督线程已关闭"));
    }

    #[tokio::test]
    #[ignore = "需要真实 OCR 资源包，设置 CLIPPY_NATIVE_OCR_TEST_BUNDLE"]
    async fn packaged_paddle_corrects_document_orientation_and_keeps_source_boxes() {
        let mut worker = Session::spawn(&test_bundle(), &test_models_dir()).unwrap();
        let upright = fixture("ui-stress-v1/images/dark-settings.png");
        let (w, h) = (f64::from(upright.width()), f64::from(upright.height()));
        let mut baseline = None::<StructuredOcr>;
        let inputs = [
            (upright.clone(), None),
            (imageops::rotate90(&upright), Some(Rotation::Ccw90)),
            (imageops::rotate180(&upright), Some(Rotation::Ccw180)),
            (imageops::rotate270(&upright), Some(Rotation::Ccw270)),
        ];
        for (i, (image, orientation)) in inputs.into_iter().enumerate() {
            let request = Request {
                id: i as u64 + 1,
                width: image.width(),
                height: image.height(),
            };
            let start = Instant::now();
            let recognized = worker.recognize(request, image.as_raw()).await.unwrap();
            println!(
                "{}°: {:?}, {} ms",
                90 * i,
                recognized.document_orientation,
                start.elapsed().as_millis()
            );
            assert_eq!(recognized.document_orientation, orientation);
            let result = structured(request, recognized, None);
            assert_eq!(result.pipeline.engine, ENGINE_ID);
            assert!(result.fallback_reason.is_none());
            if let Some(base) = &baseline {
                assert_eq!(result.text, base.text);
                for (a, b) in result.lines.iter().zip(&base.lines) {
                    let expected: Vec<_> = b
                        .quad
                        .iter()
                        .map(|&[x, y]| match i {
                            1 => [h - y, x],
                            2 => [w - x, h - y],
                            3 => [y, w - x],
                            _ => unreachable!(),
                        })
                        .collect();
                    assert_eq!(a.quad, expected);
                }
            } else {
                assert!(result.lines.len() >= 3, "{}", result.text);
                assert!(
                    result.text.contains("OCR") && result.text.contains("English"),
                    "{}",
                    result.text
                );
                println!("{}", result.text);
                baseline = Some(result);
            }
        }
    }

    #[tokio::test]
    #[ignore = "需要真实 OCR 资源包，设置 CLIPPY_NATIVE_OCR_TEST_BUNDLE"]
    async fn packaged_paddle_rejects_models_changed_before_lazy_loading() {
        use std::fs;

        let original = test_bundle();
        let original_models = test_models_dir();
        let data = tempfile::tempdir().unwrap();
        let models = data.path().join("models");
        fs::create_dir(&models).unwrap();
        for (source, target) in [
            (original.clone(), data.path().to_path_buf()),
            (original_models.clone(), models.clone()),
        ] {
            for file in fs::read_dir(source).unwrap() {
                let file = file.unwrap();
                if file.path().is_file() {
                    fs::copy(file.path(), target.join(file.file_name())).unwrap();
                }
            }
        }
        let model = models.join(bundle::DOCUMENT_ORIENTATION);
        let mut worker = Session::spawn(data.path(), &models).unwrap();
        let line = fixture("orientation-v1/images/line-90.png");
        let page = fixture("ui-stress-v1/images/dark-settings.png");
        let rotated = imageops::rotate90(&page);
        let input = |id, image: &RgbaImage| Request {
            id,
            width: image.width(),
            height: image.height(),
        };
        let first = worker
            .recognize(input(1, &line), line.as_raw())
            .await
            .unwrap();
        assert_eq!(first.lines.len(), 1);
        let other = models.join(bundle::LINE_ORIENTATION);
        fs::copy(other, &model).unwrap();

        let result = worker
            .recognize(input(2, &page), page.as_raw())
            .await
            .unwrap();
        assert!(result.lines.len() >= 3);
        let changed = worker.recognize(input(3, &rotated), rotated.as_raw()).await;
        assert_eq!(
            changed.err().as_deref(),
            Some("OCR model checksum mismatch: document-orientation.onnx")
        );

        fs::copy(original_models.join(bundle::DOCUMENT_ORIENTATION), model).unwrap();
        let recovered = worker
            .recognize(input(4, &rotated), rotated.as_raw())
            .await
            .unwrap();
        assert_eq!(recovered.document_orientation, Some(Rotation::Ccw90));
        reap(&mut Some(worker)).await;
    }

    #[test]
    fn models_cache_tag_tracks_all_pinned_model_files() {
        let dir = tempfile::tempdir().unwrap();
        for pin in bundle::model_pins() {
            std::fs::write(dir.path().join(pin.name), b"model-v1").unwrap();
        }
        let baseline = models_cache_tag(dir.path());
        assert_ne!(baseline, "missing");

        // 修改非方向模型（Recognizer）也必须失效缓存标记。
        let rec_path = dir.path().join(bundle::RECOGNIZER);
        std::fs::remove_file(&rec_path).unwrap();
        assert_eq!(models_cache_tag(dir.path()), "missing");

        std::fs::write(&rec_path, b"model-v2-updated").unwrap();
        let updated = models_cache_tag(dir.path());
        assert_ne!(updated, "missing");
        assert_ne!(updated, baseline);
    }

    #[test]
    fn poisoned_state_lock_does_not_panic_in_sender_reset_shutdown_or_drop() {
        let bundle = tempfile::tempdir().unwrap();
        let models = tempfile::tempdir().unwrap();
        let engine = Arc::new(NativeOcr::new(
            bundle.path().to_path_buf(),
            models.path().to_path_buf(),
        ));
        let poisoned = Arc::clone(&engine);
        let _ = std::thread::spawn(move || {
            let _guard = poisoned.state.lock().unwrap();
            panic!("poison state mutex");
        })
        .join();
        assert!(engine.state.is_poisoned());
        engine.reset_worker();
        assert_eq!(
            engine.sender().err().as_deref(),
            Some(MISSING_MODELS_MESSAGE)
        );
        engine.shutdown();
        drop(engine);
    }
}
