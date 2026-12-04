use super::{
    enhanced::{cached, remember},
    native_layout::group_lines,
    runtime::{ocr_runtime, prepare_permit},
    tesseract::RECOGNITION_TIMEOUT,
    OcrLine, OcrParagraph, OcrPipeline, StructuredOcr, StructuredResult,
};
use clippy_ocr_protocol::{
    bundle, rgba_bytes, validate_recognition, Recognition, Reply, Request, Rotation,
    EDGE_FEATURE_SCHEMA, ENGINE_ID, MAX_REPLY_BYTES, WORKER_NAME,
};
use image::RgbaImage;
use sha2::{Digest, Sha256};
use std::{
    io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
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

pub struct NativeOcr {
    bundle: PathBuf,
    edge_manifest: Option<PathBuf>,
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
    pub fn new(bundle: PathBuf) -> Self {
        static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(0);
        Self {
            bundle,
            edge_manifest: None,
            instance: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
            state: Mutex::new(State::Idle),
        }
    }

    pub fn with_local_edge(mut self, data_dir: &Path) -> Self {
        self.edge_manifest = Some(data_dir.join(bundle::EDGE_MANIFEST));
        self
    }

    pub fn check_assets(&self) -> Result<(), String> {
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
        bundle::verify_models(&self.bundle.join("models"))
    }

    pub fn check_edge_assets(&self) -> Result<bool, String> {
        match &self.edge_manifest {
            Some(manifest) => bundle::verify_edge_model(manifest),
            None => Ok(false),
        }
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
        let instance = self.instance;
        let edge_manifest = self.edge_manifest.clone();
        let key = tokio::task::spawn_blocking(move || {
            let _preparation = preparation;
            let edge_tag = edge_cache_tag(edge_manifest.as_deref());
            format!(
                "{ENGINE_ID}:{instance}:{}x{}:{:x}:edge={edge_tag}",
                input.width(),
                input.height(),
                Sha256::digest(input.as_raw()),
            )
        })
        .await
        .map_err(|_| "OCR 图像身份计算失败".to_string())?;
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
        let mut state = self.state.lock().expect("OCR 监督状态锁被污染");
        match &*state {
            State::Running(supervisor) => return Ok(supervisor.requests.clone()),
            State::Stopped => return Err("OCR 监督线程已关闭".into()),
            State::Idle => {}
        }
        if !self.bundle.is_absolute() {
            return Err("OCR bundle directory must be absolute".into());
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| format!("启动 OCR 监督运行时失败: {error}"))?;
        let (requests, receiver) = mpsc::channel(1);
        let (stop, stopped) = oneshot::channel();
        let bundle = self.bundle.clone();
        let edge_manifest = self.edge_manifest.clone();
        let thread = thread::Builder::new()
            .name("clippy-ocr-supervisor".into())
            .spawn(move || {
                runtime.block_on(supervise(
                    &bundle,
                    edge_manifest.as_deref(),
                    receiver,
                    stopped,
                ))
            })
            .map_err(|error| format!("启动 OCR 监督线程失败: {error}"))?;
        *state = State::Running(Supervisor {
            requests: requests.clone(),
            stop,
            thread,
        });
        Ok(requests)
    }

    pub fn shutdown(&self) {
        let state = std::mem::replace(
            &mut *self.state.lock().expect("OCR 监督状态锁被污染"),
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

async fn supervise(
    bundle: &Path,
    edge_manifest: Option<&Path>,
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
                recognize_in_worker(bundle, edge_manifest, &mut worker, id, &job.image),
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
    edge_manifest: Option<&Path>,
    worker: &mut Option<Session>,
    id: u64,
    image: &RgbaImage,
) -> StructuredResult {
    if worker.is_none() {
        *worker = Some(Session::spawn(bundle, edge_manifest)?);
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
    Ok(structured(request, result))
}

struct Session {
    child: Child,
    input: ChildStdin,
    output: ChildStdout,
}

impl Session {
    fn spawn(bundle: &Path, edge_manifest: Option<&Path>) -> Result<Self, String> {
        let mut command = Command::new(bundle.join(WORKER_NAME));
        command.arg(bundle);
        if let Some(manifest) = edge_manifest {
            command.arg(manifest);
        }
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

fn structured(request: Request, result: Recognition) -> StructuredOcr {
    let groups = group_lines(&result.lines, result.edge_labels.as_deref());
    let rotation = result.document_orientation.unwrap_or(Rotation::Upright);
    let count = result.lines.len();
    let mut source: Vec<_> = result.lines.into_iter().map(Some).collect();
    let mut text = String::new();
    let mut lines = Vec::with_capacity(count);
    let mut paragraphs = Vec::with_capacity(groups.len());
    for (index, group) in groups.into_iter().enumerate() {
        let paragraph_id = index as u32;
        if index > 0 {
            text.push_str("\n\n");
        }
        let mut line_ids = Vec::with_capacity(group.len());
        for (offset, index) in group.into_iter().enumerate() {
            let line = source[index].take().expect("排版为每行分配唯一段落");
            if offset > 0 {
                text.push('\n');
            }
            text.push_str(&line.text);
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
    let edge_executed = result.edge_labels.is_some();
    StructuredOcr {
        width: request.width,
        height: request.height,
        text,
        lines,
        paragraphs,
        pipeline: OcrPipeline {
            id: if edge_executed {
                format!("{ENGINE_ID}+edgegnn")
            } else {
                ENGINE_ID.into()
            },
            engine: ENGINE_ID.into(),
            feature_schema: edge_executed.then(|| EDGE_FEATURE_SCHEMA.into()),
            layout_executed: count > 1,
            layout_reason: match count {
                0 => Some("no_text".into()),
                1 => Some("single_line".into()),
                _ => None,
            },
        },
        fallback_reason: result.edge_warning,
    }
}

fn edge_cache_tag(manifest: Option<&Path>) -> String {
    let Some(path) = manifest else {
        return "none".into();
    };
    match std::fs::metadata(path) {
        Ok(metadata) => {
            let modified = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |duration| duration.as_nanos());
            format!("{}:{modified}", metadata.len())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => "none".into(),
        Err(_) => "err".into(),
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
    #[ignore = "需要真实 OCR 资源包，设置 CLIPPY_NATIVE_OCR_TEST_BUNDLE"]
    async fn packaged_paddle_corrects_document_orientation_and_keeps_source_boxes() {
        let mut worker = Session::spawn(&test_bundle(), None).unwrap();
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
            assert!(recognized.edge_labels.is_none());
            let result = structured(request, recognized);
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
    #[ignore = "需要真实 OCR 资源包及本机 EdgeGNN 清单，设置 CLIPPY_NATIVE_OCR_TEST_BUNDLE 和 CLIPPY_NATIVE_OCR_TEST_EDGE_DATA"]
    async fn packaged_paddle_reports_edge_only_after_inference() {
        let bundle = test_bundle();
        let local = PathBuf::from(std::env::var_os("CLIPPY_NATIVE_OCR_TEST_EDGE_DATA").unwrap());
        let no_edge = tempfile::tempdir().unwrap();
        let base = Arc::new(NativeOcr::new(bundle.clone()).with_local_edge(no_edge.path()));
        let edge = Arc::new(NativeOcr::new(bundle).with_local_edge(&local));
        edge.check_assets().unwrap();
        assert!(edge.check_edge_assets().unwrap());
        assert!(!base.check_edge_assets().unwrap());
        let recognize = |engine: &Arc<NativeOcr>, image: Arc<_>| {
            Arc::clone(engine).recognize(image, Arc::new(AtomicBool::new(false)))
        };
        for name in ["settings-dark", "long-document", "invoice-table"] {
            let fixture = Arc::new(fixture(&format!("browser-ui-v1/images/{name}.png")));
            let plain = recognize(&base, Arc::clone(&fixture)).await.unwrap();
            let enhanced = recognize(&edge, fixture).await.unwrap();
            assert_eq!(plain.pipeline.feature_schema, None);
            assert_eq!(
                enhanced.pipeline.feature_schema.as_deref(),
                Some(EDGE_FEATURE_SCHEMA)
            );
            assert_eq!(enhanced.pipeline.id, format!("{ENGINE_ID}+edgegnn"));
            assert_eq!(enhanced.pipeline.engine, ENGINE_ID);
            assert!(enhanced.fallback_reason.is_none());
            assert!(plain
                .lines
                .iter()
                .map(|line| (&line.text, &line.quad))
                .eq(enhanced.lines.iter().map(|line| (&line.text, &line.quad))));
            println!(
                "{name}: {} lines, {} → {} paragraphs",
                plain.lines.len(),
                plain.paragraphs.len(),
                enhanced.paragraphs.len()
            );
        }
        let blank = Arc::new(RgbaImage::from_pixel(192, 64, image::Rgba([255; 4])));
        let line = Arc::new(fixture("orientation-v1/images/line-90.png"));
        for (image, count) in [(blank, 0), (line, 1)] {
            let result = recognize(&edge, image).await.unwrap();
            assert_eq!(result.lines.len(), count);
            assert_eq!(result.pipeline.id, ENGINE_ID);
            assert_eq!(result.pipeline.feature_schema, None);
        }
    }

    #[tokio::test]
    #[ignore = "需要真实 OCR 资源包，设置 CLIPPY_NATIVE_OCR_TEST_BUNDLE"]
    async fn packaged_paddle_preserves_text_when_edge_fails() {
        use std::fs;

        let bundle = test_bundle();
        let data = tempfile::tempdir().unwrap();
        let manifest = data.path().join(bundle::EDGE_MANIFEST);
        let other_model = bundle.join("models").join(bundle::LINE_ORIENTATION);
        let digest = format!("{:x}", Sha256::digest(fs::read(&other_model).unwrap()));
        let page = Arc::new(fixture("ui-stress-v1/images/dark-settings.png"));
        let cancel = Arc::new(AtomicBool::new(false));
        let base = Arc::new(NativeOcr::new(bundle.clone()).with_local_edge(data.path()))
            .recognize(Arc::clone(&page), Arc::clone(&cancel))
            .await
            .unwrap();
        assert!(base.lines.len() >= 3);

        for (config, reason) in [
            ("{".into(), "Invalid EdgeGNN manifest"),
            (
                serde_json::json!({"path": data.path().join("moved.onnx"), "sha256": digest})
                    .to_string(),
                "Cannot read the EdgeGNN model",
            ),
            (
                serde_json::json!({"path": other_model, "sha256": "0".repeat(64)}).to_string(),
                "EdgeGNN model checksum mismatch",
            ),
            (
                serde_json::json!({"path": other_model, "sha256": digest}).to_string(),
                "Invalid input name",
            ),
        ] {
            fs::write(&manifest, config).unwrap();
            let engine = Arc::new(NativeOcr::new(bundle.clone()).with_local_edge(data.path()));
            engine.check_assets().unwrap();
            let result = engine
                .recognize(Arc::clone(&page), Arc::clone(&cancel))
                .await
                .unwrap();
            assert_eq!(result.text, base.text);
            assert_eq!(result.pipeline.id, ENGINE_ID);
            assert_eq!(result.pipeline.feature_schema, None);
            assert!(result.fallback_reason.unwrap().contains(reason));
            assert!(result
                .lines
                .iter()
                .map(|line| (&line.text, &line.quad))
                .eq(base.lines.iter().map(|line| (&line.text, &line.quad))));
        }
    }

    #[tokio::test]
    #[ignore = "需要真实 OCR 资源包，设置 CLIPPY_NATIVE_OCR_TEST_BUNDLE"]
    async fn packaged_paddle_rejects_models_changed_before_lazy_loading() {
        use std::fs;

        let original = test_bundle();
        let data = tempfile::tempdir().unwrap();
        let models = data.path().join("models");
        fs::create_dir(&models).unwrap();
        for (source, target) in [
            (original.clone(), data.path().to_path_buf()),
            (original.join("models"), models.clone()),
        ] {
            for file in fs::read_dir(source).unwrap() {
                let file = file.unwrap();
                if file.path().is_file() {
                    fs::copy(file.path(), target.join(file.file_name())).unwrap();
                }
            }
        }
        let model = models.join(bundle::DOCUMENT_ORIENTATION);
        let edge = data.path().join("edge.onnx");
        fs::copy(&model, &edge).unwrap();
        let digest = format!("{:x}", Sha256::digest(fs::read(&edge).unwrap()));
        let manifest = data.path().join(bundle::EDGE_MANIFEST);
        fs::write(
            &manifest,
            serde_json::json!({"path": edge, "sha256": digest}).to_string(),
        )
        .unwrap();
        let mut worker = Session::spawn(data.path(), Some(&manifest)).unwrap();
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
        assert!(first.edge_warning.is_none());
        let other = models.join(bundle::LINE_ORIENTATION);
        fs::copy(&other, &edge).unwrap();
        fs::copy(other, &model).unwrap();

        let result = worker
            .recognize(input(2, &page), page.as_raw())
            .await
            .unwrap();
        assert!(result.lines.len() >= 3);
        assert!(result.edge_labels.is_none());
        assert_eq!(
            result.edge_warning.as_deref(),
            Some("EdgeGNN model checksum mismatch")
        );
        let changed = worker.recognize(input(3, &rotated), rotated.as_raw()).await;
        assert_eq!(
            changed.err().as_deref(),
            Some("OCR model checksum mismatch: document-orientation.onnx")
        );

        fs::copy(
            original.join("models").join(bundle::DOCUMENT_ORIENTATION),
            model,
        )
        .unwrap();
        let recovered = worker
            .recognize(input(4, &rotated), rotated.as_raw())
            .await
            .unwrap();
        assert_eq!(recovered.document_orientation, Some(Rotation::Ccw90));
        reap(&mut Some(worker)).await;
    }
}
