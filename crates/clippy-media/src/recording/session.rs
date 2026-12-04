//! 诊断录屏会话的单一资源 owner。
//!
//! 会话同时持有 journal、临时分段、采集线程、三槽 pipeline 和编码线程。正常停止只由这一个 owner
//! 提交分段与 complete；任一错误或 `Drop` 都中止两条线程、清理未提交临时文件并把 journal 标为
//! interrupted，避免各层分别猜测资源是否已经释放。

use super::clock::RecordingSessionClock;
use super::encoder_worker::{EncoderReport, EncoderWorker, EncoderWorkerError};
use super::manifest::{discard_unstarted_session, RecordingJournal, RecordingJournalConfig};
use super::pipeline::{PipelineError, RecordingPipeline};
use super::segmenting::{
    PendingRecordingCompletion, RecordingEncoder, SegmentedRecordingError, SegmentedRecordingWriter,
};
use super::worker::{CaptureWorker, CaptureWorkerError, CaptureWorkerReport, RecordingFrameSource};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;

#[derive(Debug, Clone)]
pub struct DiagnosticRecordingConfig {
    pub session_id: String,
    pub source_id: String,
    pub physical_x: i32,
    pub physical_y: i32,
    pub width: u32,
    pub height: u32,
    pub frames_per_second: u32,
    pub include_cursor: bool,
    pub encoder: RecordingEncoder,
    pub segment_duration_ns: u64,
}

#[derive(Debug, Error)]
pub enum DiagnosticRecordingError {
    #[error("诊断录屏配置无效")]
    InvalidConfiguration,
    #[error("录屏 journal 失败: {0}")]
    Journal(String),
    #[error(transparent)]
    Capture(#[from] CaptureWorkerError),
    #[error(transparent)]
    Segment(#[from] SegmentedRecordingError),
    #[error(transparent)]
    Encoder(#[from] EncoderWorkerError<SegmentedRecordingError>),
    #[error(transparent)]
    Pipeline(#[from] PipelineError),
    #[error("采集线程与编码线程的最终时长不一致")]
    DurationMismatch,
    #[error("采集线程与 pipeline 的背压计数不一致")]
    BackpressureMismatch,
    #[error("录屏会话资源已经被消费")]
    AlreadySettled,
}

#[derive(Debug)]
pub struct DiagnosticRecordingReport {
    pub segment_paths: Vec<PathBuf>,
    pub final_output_path: Option<PathBuf>,
    pub duration_ns: u64,
    pub captured_frames: u64,
    pub accepted_frames: u64,
    pub encoder_input_frames: u64,
    pub encoded_frames: u64,
    pub dropped_by_backpressure: u64,
}

pub struct DiagnosticRecordingSession {
    pipeline: Arc<RecordingPipeline>,
    capture: Option<CaptureWorker>,
    encoder: Option<EncoderWorker<SegmentedRecordingWriter>>,
    session_directory: PathBuf,
    settled: bool,
}

impl DiagnosticRecordingSession {
    pub fn start<S>(
        app_data_dir: &Path,
        config: DiagnosticRecordingConfig,
        source: S,
    ) -> Result<Self, DiagnosticRecordingError>
    where
        S: RecordingFrameSource + Send,
    {
        Self::start_with_factory(app_data_dir, config, move |_| Ok(source))
    }

    pub fn start_with_factory<F, S>(
        app_data_dir: &Path,
        config: DiagnosticRecordingConfig,
        source_factory: F,
    ) -> Result<Self, DiagnosticRecordingError>
    where
        F: FnOnce(RecordingSessionClock) -> Result<S, String> + Send + 'static,
        S: RecordingFrameSource,
    {
        if !(1..=120).contains(&config.frames_per_second) || !config.encoder.is_valid() {
            return Err(DiagnosticRecordingError::InvalidConfiguration);
        }
        let session_id = config.session_id.clone();
        let session_clock = RecordingSessionClock::new();
        let (encoder_name, container) = config.encoder.manifest_descriptor();
        let journal = RecordingJournal::create(
            app_data_dir,
            RecordingJournalConfig {
                session_id: config.session_id.clone(),
                source_id: config.source_id.clone(),
                physical_x: config.physical_x,
                physical_y: config.physical_y,
                width: config.width,
                height: config.height,
                target_fps_numerator: config.frames_per_second,
                target_fps_denominator: 1,
                encoder: encoder_name.to_string(),
                container: container.to_string(),
                include_cursor: config.include_cursor,
                audio: None,
            },
        )
        .map_err(DiagnosticRecordingError::Journal)?;
        let session_directory = journal.session_directory().to_path_buf();
        let pipeline = Arc::new(RecordingPipeline::default());
        let segmented = match SegmentedRecordingWriter::new(
            journal,
            Arc::clone(&pipeline),
            config.encoder,
            config.width,
            config.height,
            config.frames_per_second,
            config.segment_duration_ns,
        ) {
            Ok(segmented) => segmented,
            Err(error) => {
                discard_failed_start(app_data_dir, &session_id);
                return Err(error.into());
            }
        };
        let encoder = match EncoderWorker::spawn(segmented, Arc::clone(&pipeline)) {
            Ok(encoder) => encoder,
            Err(error) => {
                discard_failed_start(app_data_dir, &session_id);
                return Err(error.into());
            }
        };
        let capture = match CaptureWorker::spawn_with_factory(
            move || source_factory(session_clock),
            Arc::clone(&pipeline),
            config.frames_per_second,
        ) {
            Ok(capture) => capture,
            Err(error) => {
                drop(encoder);
                discard_failed_start(app_data_dir, &session_id);
                return Err(error.into());
            }
        };
        Ok(Self {
            pipeline,
            capture: Some(capture),
            encoder: Some(encoder),
            session_directory,
            settled: false,
        })
    }

    pub fn pause(&self) -> Result<(), DiagnosticRecordingError> {
        self.capture
            .as_ref()
            .ok_or(DiagnosticRecordingError::AlreadySettled)?
            .pause()?;
        Ok(())
    }

    pub fn resume(&self) -> Result<(), DiagnosticRecordingError> {
        self.capture
            .as_ref()
            .ok_or(DiagnosticRecordingError::AlreadySettled)?
            .resume()?;
        Ok(())
    }

    pub fn stop(mut self) -> Result<DiagnosticRecordingReport, DiagnosticRecordingError> {
        let capture = self
            .capture
            .take()
            .ok_or(DiagnosticRecordingError::AlreadySettled)?;
        let encoder = self
            .encoder
            .take()
            .ok_or(DiagnosticRecordingError::AlreadySettled)?;
        // 两条线程都要 join 后再选根因。编码失败会把 capture 推入 Pipeline::Aborted；采集失败则会
        // 把 encoder 推入同名终态，不能让这个联动错误遮住最先发生的具体错误。
        let capture_result = capture.stop();
        let encoder_result = encoder.wait().map_err(DiagnosticRecordingError::Encoder);
        let (capture_report, encoder_report) = match (capture_result, encoder_result) {
            (Ok(capture_report), Ok(encoder_report)) => (capture_report, encoder_report),
            (Err(CaptureWorkerError::Pipeline(PipelineError::Aborted)), Err(encoder_error)) => {
                return self.fail(encoder_error);
            }
            (Err(capture_error), _) => return self.fail(capture_error.into()),
            (Ok(_), Err(encoder_error)) => return self.fail(encoder_error),
        };
        let result = self.commit_reports(capture_report, encoder_report);
        match result {
            Ok(report) => {
                self.settled = true;
                Ok(report)
            }
            Err(error) => self.fail(error),
        }
    }

    pub fn session_directory(&self) -> &Path {
        &self.session_directory
    }

    pub fn is_running(&self) -> Result<bool, DiagnosticRecordingError> {
        Ok(self.pipeline.is_open()?)
    }

    /// 正常运行的 worker 只会在 owner 发出 Stop 后退出；仍处于 manager Recording slot 时提前退出
    /// 表示平台源、pipeline 或编码器已经失败。
    pub fn has_terminated_worker(&self) -> bool {
        self.capture
            .as_ref()
            .is_some_and(CaptureWorker::is_finished)
            || self
                .encoder
                .as_ref()
                .is_some_and(EncoderWorker::is_finished)
    }

    fn commit_reports(
        &mut self,
        capture: CaptureWorkerReport,
        encoder: EncoderReport<PendingRecordingCompletion>,
    ) -> Result<DiagnosticRecordingReport, DiagnosticRecordingError> {
        let duration_ns = capture
            .duration_ns
            .ok_or(DiagnosticRecordingError::DurationMismatch)?;
        if encoder.duration_ns != duration_ns {
            return Err(DiagnosticRecordingError::DurationMismatch);
        }
        let stats = self.pipeline.stats()?;
        if capture.dropped_by_backpressure != stats.dropped_by_backpressure {
            return Err(DiagnosticRecordingError::BackpressureMismatch);
        }
        let outputs = encoder
            .writer
            .complete()
            .map_err(DiagnosticRecordingError::Journal)?;
        Ok(DiagnosticRecordingReport {
            segment_paths: outputs.segment_paths,
            final_output_path: outputs.final_output_path,
            duration_ns,
            captured_frames: capture.captured_frames,
            accepted_frames: stats.accepted_frames,
            encoder_input_frames: encoder.input_frames,
            encoded_frames: encoder.encoded_frames,
            dropped_by_backpressure: stats.dropped_by_backpressure,
        })
    }

    fn fail<T>(&mut self, error: DiagnosticRecordingError) -> Result<T, DiagnosticRecordingError> {
        let _ = self.pipeline.abort();
        drop(self.capture.take());
        drop(self.encoder.take());
        self.settled = true;
        Err(error)
    }
}

fn discard_failed_start(app_data_dir: &Path, session_id: &str) {
    if let Err(error) = discard_unstarted_session(app_data_dir, session_id) {
        log::error!("录屏启动失败后无法删除空会话 {session_id}: {error}");
    }
}

impl Drop for DiagnosticRecordingSession {
    fn drop(&mut self) {
        if self.settled {
            return;
        }
        let _ = self.pipeline.abort();
        drop(self.capture.take());
        drop(self.encoder.take());
        self.settled = true;
    }
}

#[cfg(test)]
mod tests {
    use crate::recording::test_artifacts as tempfile;

    mod failure_artifact_tests {
        include!("session/failure_artifact_tests.rs");
    }

    #[cfg(target_os = "windows")]
    mod artifact_sharing_tests {
        include!("session/artifact_sharing_tests.rs");
    }

    #[cfg(target_os = "windows")]
    mod manifest_sharing_tests {
        include!("session/manifest_sharing_tests.rs");
    }

    use super::*;
    use crate::recording::frame::CapturedFrame;
    use crate::recording::mux::avi_mjpeg::AviMjpegError;
    use crate::recording::segmenting::DEFAULT_SEGMENT_DURATION_NS;
    use std::convert::Infallible;
    use std::fmt;
    use std::process::Command;

    // Windows CI 的 Defender/文件索引会让“写 partial → fsync → rename → 重写 manifest”偶尔超过
    // 10 秒。这里等待的是测试证据，不是产品超时；成功路径仍会在条件满足后立即返回。
    #[cfg(target_os = "windows")]
    const ASYNC_TEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
    #[cfg(not(target_os = "windows"))]
    const ASYNC_TEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

    struct FixtureSource {
        sequence: u64,
        timestamp_ns: u64,
    }

    impl RecordingFrameSource for FixtureSource {
        type Error = Infallible;

        fn capture_next(&mut self) -> Result<CapturedFrame, Self::Error> {
            let sequence = self.sequence;
            let captured_at_ns = self.timestamp_ns;
            self.sequence += 1;
            self.timestamp_ns += 100_000_000;
            Ok(CapturedFrame {
                sequence,
                captured_at_ns,
                width: 2,
                height: 2,
                stride: 8,
                rgba: vec![sequence as u8; 16].into_boxed_slice(),
            })
        }

        fn control_timestamp_ns(&mut self) -> Result<u64, Self::Error> {
            let timestamp_ns = self.timestamp_ns;
            self.timestamp_ns += 1;
            Ok(timestamp_ns)
        }
    }

    #[cfg(target_os = "windows")]
    struct SharingSource {
        inner: FixtureSource,
        start: Option<std::sync::mpsc::Receiver<()>>,
        progress: std::sync::mpsc::Sender<u64>,
        committed: Arc<std::sync::atomic::AtomicBool>,
    }

    #[cfg(target_os = "windows")]
    impl RecordingFrameSource for SharingSource {
        type Error = FixtureSourceError;
        fn capture_next(&mut self) -> Result<CapturedFrame, Self::Error> {
            if let Some(start) = self.start.take() {
                start
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .map_err(|_| FixtureSourceError)?;
            }
            let frame = self.inner.capture_next().unwrap();
            let _ = self.progress.send(frame.sequence);
            Ok(frame)
        }

        fn capture_next_available(&mut self) -> Result<Option<CapturedFrame>, Self::Error> {
            // 第三帧切出首段。等清单写完再送下一帧，避免把磁盘调度抖动混入共享句柄验证。
            match self.inner.sequence {
                0..=2 => self.capture_next().map(Some),
                3 if self.committed.load(std::sync::atomic::Ordering::Acquire) => {
                    self.capture_next().map(Some)
                }
                _ => Ok(None),
            }
        }

        fn control_timestamp_ns(&mut self) -> Result<u64, Self::Error> {
            Ok(self.inner.control_timestamp_ns().unwrap())
        }
    }

    #[derive(Debug, Clone, Copy)]
    struct FixtureSourceError;

    impl fmt::Display for FixtureSourceError {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("fixture capture failed")
        }
    }

    impl std::error::Error for FixtureSourceError {}

    struct FailingSource;

    impl RecordingFrameSource for FailingSource {
        type Error = FixtureSourceError;

        fn capture_next(&mut self) -> Result<CapturedFrame, Self::Error> {
            Err(FixtureSourceError)
        }

        fn control_timestamp_ns(&mut self) -> Result<u64, Self::Error> {
            Err(FixtureSourceError)
        }
    }

    struct MismatchedSource {
        sequence: u64,
        timestamp_ns: u64,
    }

    #[cfg(feature = "recording-vp9-prototype")]
    struct Vp9FixtureSource {
        sequence: u64,
        timestamp_ns: u64,
    }

    #[cfg(feature = "recording-vp9-prototype")]
    impl RecordingFrameSource for Vp9FixtureSource {
        type Error = Infallible;

        fn capture_next(&mut self) -> Result<CapturedFrame, Self::Error> {
            let sequence = self.sequence;
            let captured_at_ns = self.timestamp_ns;
            self.sequence += 1;
            self.timestamp_ns += 100_000_000;
            let marker = sequence as u8;
            let rgba = (0..64 * 48)
                .flat_map(|pixel| {
                    let value = marker.wrapping_add(pixel as u8);
                    [
                        value,
                        value.wrapping_mul(3),
                        255_u8.wrapping_sub(value),
                        255,
                    ]
                })
                .collect::<Vec<_>>();
            Ok(CapturedFrame {
                sequence,
                captured_at_ns,
                width: 64,
                height: 48,
                stride: 64 * 4,
                rgba: rgba.into_boxed_slice(),
            })
        }

        fn control_timestamp_ns(&mut self) -> Result<u64, Self::Error> {
            let timestamp_ns = self.timestamp_ns;
            self.timestamp_ns += 1;
            Ok(timestamp_ns)
        }
    }

    impl RecordingFrameSource for MismatchedSource {
        type Error = Infallible;

        fn capture_next(&mut self) -> Result<CapturedFrame, Self::Error> {
            let sequence = self.sequence;
            let captured_at_ns = self.timestamp_ns;
            self.sequence += 1;
            self.timestamp_ns += 100_000_000;
            Ok(CapturedFrame {
                sequence,
                captured_at_ns,
                width: 1,
                height: 1,
                stride: 4,
                rgba: vec![0; 4].into_boxed_slice(),
            })
        }

        fn control_timestamp_ns(&mut self) -> Result<u64, Self::Error> {
            let timestamp_ns = self.timestamp_ns;
            self.timestamp_ns += 1;
            Ok(timestamp_ns)
        }
    }

    fn config(session_id: &str) -> DiagnosticRecordingConfig {
        DiagnosticRecordingConfig {
            session_id: session_id.to_string(),
            source_id: "fixture-monitor".to_string(),
            physical_x: 0,
            physical_y: 0,
            width: 2,
            height: 2,
            frames_per_second: 10,
            include_cursor: true,
            encoder: RecordingEncoder::MjpegDiagnostic { jpeg_quality: 85 },
            segment_duration_ns: DEFAULT_SEGMENT_DURATION_NS,
        }
    }

    fn manifest_state(directory: &Path) -> String {
        let value = manifest_value(directory);
        value["state"].as_str().unwrap().to_string()
    }

    fn manifest_value(directory: &Path) -> serde_json::Value {
        let path = directory.join("manifest.json");
        serde_json::from_slice(&crate::recording::manifest::read_manifest_bytes(&path).unwrap())
            .unwrap()
    }

    fn wait_for_committed_segment(
        directory: &Path,
        segment_index: usize,
        container: &str,
        required_open_paths: &[&Path],
        timeout: std::time::Duration,
    ) {
        let deadline = std::time::Instant::now() + timeout;
        let segment_path = directory.join(format!("segment-{segment_index:06}.{container}"));
        loop {
            let manifest = manifest_value(directory);
            let segment_is_declared = manifest["segments"]
                .as_array()
                .is_some_and(|segments| segments.len() > segment_index);
            let required_paths_exist = required_open_paths.iter().all(|path| path.exists());
            if segment_is_declared && segment_path.exists() && required_paths_exist {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "录屏分段未在期限内完成清单提交、文件提升与下一分段创建"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[cfg(feature = "recording-vp9-prototype")]
    fn assert_vp9_probe_when_available(path: &Path, frame_count: u64, duration_ns: u64) {
        let available = Command::new("ffprobe")
            .arg("-version")
            .output()
            .is_ok_and(|output| output.status.success());
        if !available {
            return;
        }
        let output = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-count_frames",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=codec_name,nb_read_frames:format=duration",
                "-of",
                "json",
            ])
            .arg(path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let payload: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(payload["streams"][0]["codec_name"], "vp9");
        assert_eq!(
            payload["streams"][0]["nb_read_frames"],
            frame_count.to_string()
        );
        let actual_duration = payload["format"]["duration"]
            .as_str()
            .unwrap()
            .parse::<f64>()
            .unwrap();
        let expected_duration = duration_ns as f64 / 1_000_000_000.0;
        assert!((actual_duration - expected_duration).abs() <= 0.002);
    }

    #[test]
    fn normal_stop_commits_segment_and_complete_manifest() {
        let temporary = tempfile::tempdir().unwrap();
        let session = DiagnosticRecordingSession::start(
            temporary.path(),
            config("session-complete"),
            FixtureSource {
                sequence: 0,
                timestamp_ns: 100,
            },
        )
        .unwrap();
        let directory = session.session_directory().to_path_buf();
        let report = session.stop().unwrap();

        assert_eq!(manifest_state(&directory), "complete");
        assert_eq!(report.duration_ns, 100_000_000);
        assert!(report.captured_frames >= 1);
        assert!(report.accepted_frames >= 1);
        assert!(report.encoder_input_frames >= 1);
        assert!(report.encoded_frames >= 1);
        assert_eq!(report.dropped_by_backpressure, 0);
        assert_eq!(report.segment_paths.len(), 1);
        assert!(report.final_output_path.is_none());
        assert_eq!(
            &std::fs::read(&report.segment_paths[0]).unwrap()[0..4],
            b"RIFF"
        );
        assert!(!directory.join(".segment-000000.avi.partial").exists());
    }

    #[test]
    fn periodic_segment_is_committed_before_stop_and_preserved_in_final_manifest() {
        let temporary = tempfile::tempdir().unwrap();
        let mut configuration = config("session-periodic");
        configuration.segment_duration_ns = 200_000_000;
        let session = DiagnosticRecordingSession::start(
            temporary.path(),
            configuration,
            FixtureSource {
                sequence: 0,
                timestamp_ns: 100,
            },
        )
        .unwrap();
        let directory = session.session_directory().to_path_buf();
        wait_for_committed_segment(&directory, 0, "avi", &[], ASYNC_TEST_TIMEOUT);
        assert_eq!(manifest_value(&directory)["state"], "recording");

        let report = session.stop().unwrap();
        let manifest = manifest_value(&directory);
        let segments = manifest["segments"].as_array().unwrap();
        assert_eq!(manifest["state"], "complete");
        assert!(report.segment_paths.len() >= 2);
        assert_eq!(segments.len(), report.segment_paths.len());
        assert_eq!(
            segments
                .iter()
                .map(|segment| segment["durationNs"].as_u64().unwrap())
                .sum::<u64>(),
            report.duration_ns
        );
        assert_eq!(
            segments
                .iter()
                .map(|segment| segment["frameCount"].as_u64().unwrap())
                .sum::<u64>(),
            report.encoded_frames
        );
        for path in report.segment_paths {
            assert_eq!(&std::fs::read(path).unwrap()[0..4], b"RIFF");
        }
    }

    #[test]
    fn strong_kill_recovers_committed_prefix_and_discards_open_tail() {
        const CHILD_ENV: &str = "CLIPPY_RECORDING_CRASH_FIXTURE_CHILD";
        const DIRECTORY_ENV: &str = "CLIPPY_RECORDING_CRASH_FIXTURE_DIRECTORY";
        if std::env::var_os(CHILD_ENV).is_some() {
            let directory = PathBuf::from(std::env::var_os(DIRECTORY_ENV).unwrap());
            let mut configuration = config("session-crash");
            configuration.segment_duration_ns = 200_000_000;
            let session = DiagnosticRecordingSession::start(
                &directory,
                configuration,
                FixtureSource {
                    sequence: 0,
                    timestamp_ns: 100,
                },
            )
            .unwrap();
            let session_directory = session.session_directory().to_path_buf();
            let open_tail = session_directory.join(".segment-000001.avi.partial");
            wait_for_committed_segment(
                &session_directory,
                0,
                "avi",
                &[open_tail.as_path()],
                ASYNC_TEST_TIMEOUT,
            );
            std::process::exit(91);
        }

        let temporary = tempfile::tempdir().unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "recording::session::tests::strong_kill_recovers_committed_prefix_and_discards_open_tail",
                "--nocapture",
            ])
            .env(CHILD_ENV, "1")
            .env(DIRECTORY_ENV, temporary.path())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(91));

        let summary = crate::recording::recover_interrupted_sessions(temporary.path()).unwrap();
        let directory = temporary.path().join("recordings/session-crash");
        let manifest = manifest_value(&directory);
        assert_eq!(summary.interrupted_sessions, 1);
        assert_eq!(summary.recoverable_segments, 1);
        assert_eq!(manifest["state"], "interrupted");
        assert_eq!(manifest["segments"].as_array().unwrap().len(), 1);
        assert!(directory.join("segment-000000.avi").exists());
        assert!(!directory.join(".segment-000001.avi.partial").exists());
        assert_eq!(
            &std::fs::read(directory.join("segment-000000.avi")).unwrap()[0..4],
            b"RIFF"
        );
    }

    #[test]
    fn capture_failure_interrupts_manifest_and_removes_partial() {
        let temporary = tempfile::tempdir().unwrap();
        let session = DiagnosticRecordingSession::start(
            temporary.path(),
            config("session-failed"),
            FailingSource,
        )
        .unwrap();
        let directory = session.session_directory().to_path_buf();
        assert!(matches!(
            session.stop(),
            Err(DiagnosticRecordingError::Capture(
                CaptureWorkerError::Source(_)
            ))
        ));
        assert_eq!(manifest_state(&directory), "interrupted");
        assert!(!directory.join(".segment-000000.avi.partial").exists());
    }

    #[test]
    fn dropping_active_session_interrupts_and_joins_both_workers() {
        let temporary = tempfile::tempdir().unwrap();
        let session = DiagnosticRecordingSession::start(
            temporary.path(),
            config("session-dropped"),
            FixtureSource {
                sequence: 0,
                timestamp_ns: 100,
            },
        )
        .unwrap();
        let directory = session.session_directory().to_path_buf();
        drop(session);
        assert_eq!(manifest_state(&directory), "interrupted");
        assert!(!directory.join(".segment-000000.avi.partial").exists());
    }

    #[test]
    fn encoder_root_cause_outranks_capture_abort_cascade() {
        let temporary = tempfile::tempdir().unwrap();
        let session = DiagnosticRecordingSession::start(
            temporary.path(),
            config("session-encoder-failed"),
            MismatchedSource {
                sequence: 0,
                timestamp_ns: 100,
            },
        )
        .unwrap();
        let directory = session.session_directory().to_path_buf();
        assert!(matches!(
            session.stop(),
            Err(DiagnosticRecordingError::Encoder(EncoderWorkerError::Mux(
                SegmentedRecordingError::Avi(AviMjpegError::InvalidFrame)
            )))
        ));
        assert_eq!(manifest_state(&directory), "interrupted");
        assert!(!directory.join(".segment-000000.avi.partial").exists());
    }

    #[test]
    fn invalid_runtime_config_creates_no_recording_directory() {
        let temporary = tempfile::tempdir().unwrap();
        let mut invalid = config("invalid");
        invalid.frames_per_second = 0;
        assert!(matches!(
            DiagnosticRecordingSession::start(temporary.path(), invalid, FailingSource),
            Err(DiagnosticRecordingError::InvalidConfiguration)
        ));
        assert!(!temporary.path().join("recordings").exists());
    }

    #[test]
    fn source_initialization_failure_discards_unstarted_session() {
        let temporary = tempfile::tempdir().unwrap();
        let result = DiagnosticRecordingSession::start_with_factory(
            temporary.path(),
            config("source-start-failed"),
            |_| Err::<FixtureSource, _>("portal authorization cancelled".to_string()),
        );

        assert!(matches!(
            result,
            Err(DiagnosticRecordingError::Capture(
                CaptureWorkerError::SourceInitialization(message)
            )) if message == "portal authorization cancelled"
        ));
        assert!(!temporary
            .path()
            .join("recordings/source-start-failed")
            .exists());
        assert!(crate::recording::manifest::list_library(temporary.path())
            .unwrap()
            .is_empty());
    }

    #[test]
    fn session_owner_creates_clock_before_source_factory_runs() {
        let temporary = tempfile::tempdir().unwrap();
        let factory_called = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let observed = Arc::clone(&factory_called);
        let session = DiagnosticRecordingSession::start_with_factory(
            temporary.path(),
            config("session-shared-clock"),
            move |clock| {
                observed.store(true, std::sync::atomic::Ordering::Release);
                Ok(FixtureSource {
                    sequence: 0,
                    timestamp_ns: clock.now_ns(),
                })
            },
        )
        .unwrap();

        assert!(factory_called.load(std::sync::atomic::Ordering::Acquire));
        session.stop().unwrap();
    }

    #[cfg(feature = "recording-vp9-prototype")]
    #[test]
    fn vp9_session_commits_webm_and_matching_manifest_descriptor() {
        let temporary = tempfile::tempdir().unwrap();
        let mut configuration = config("session-vp9");
        configuration.width = 64;
        configuration.height = 48;
        configuration.encoder = RecordingEncoder::Vp9Prototype;
        configuration.segment_duration_ns = 200_000_000;
        let session = DiagnosticRecordingSession::start(
            temporary.path(),
            configuration,
            Vp9FixtureSource {
                sequence: 0,
                timestamp_ns: 100,
            },
        )
        .unwrap();
        let directory = session.session_directory().to_path_buf();
        let deadline = std::time::Instant::now() + ASYNC_TEST_TIMEOUT;
        while session.pipeline.stats().unwrap().accepted_frames < 3
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(session.pipeline.stats().unwrap().accepted_frames >= 3);

        let report = session.stop().unwrap();
        let manifest = manifest_value(&directory);
        assert!(report.segment_paths.len() >= 2);
        for path in &report.segment_paths {
            assert_eq!(
                &std::fs::read(path).unwrap()[0..4],
                [0x1a, 0x45, 0xdf, 0xa3]
            );
            assert_eq!(path.extension().unwrap(), "webm");
            assert!(crate::private_files::is_private(path));
        }
        let final_output = report.final_output_path.as_ref().unwrap();
        assert_eq!(final_output.file_name().unwrap(), "recording.webm");
        assert_eq!(
            &std::fs::read(final_output).unwrap()[0..4],
            [0x1a, 0x45, 0xdf, 0xa3]
        );
        assert!(crate::private_files::is_private(final_output));
        assert_eq!(manifest["state"], "complete");
        assert_eq!(manifest["video"]["encoder"], "vp9-prototype");
        assert_eq!(manifest["video"]["container"], "webm");
        assert_eq!(manifest["segments"][0]["fileName"], "segment-000000.webm");
        assert_eq!(manifest["segments"][1]["fileName"], "segment-000001.webm");
        assert_eq!(manifest["finalOutput"]["fileName"], "recording.webm");
        assert_eq!(manifest["finalOutput"]["durationNs"], report.duration_ns);
        assert_eq!(manifest["finalOutput"]["frameCount"], report.encoded_frames);
        let segments = manifest["segments"].as_array().unwrap();
        let manifest_duration: u64 = segments
            .iter()
            .map(|segment| segment["durationNs"].as_u64().unwrap())
            .sum();
        let manifest_frames: u64 = segments
            .iter()
            .map(|segment| segment["frameCount"].as_u64().unwrap())
            .sum();
        assert_eq!(manifest_duration, report.duration_ns);
        assert_eq!(manifest_frames, report.encoded_frames);
        for (path, segment) in report.segment_paths.iter().zip(segments) {
            assert_vp9_probe_when_available(
                path,
                segment["frameCount"].as_u64().unwrap(),
                segment["durationNs"].as_u64().unwrap(),
            );
        }
        assert_vp9_probe_when_available(final_output, report.encoded_frames, report.duration_ns);
        assert!(!directory.join(".segment-000000.webm.partial").exists());
        assert!(!directory.join(".segment-000001.webm.partial").exists());
    }

    #[cfg(feature = "recording-vp9-prototype")]
    #[test]
    fn vp9_session_commits_static_segments_before_the_next_capture() {
        use std::sync::atomic::{AtomicBool, Ordering};

        struct StaticGap {
            frames: Vp9FixtureSource,
            changed: Arc<AtomicBool>,
        }

        impl RecordingFrameSource for StaticGap {
            type Error = Infallible;

            fn capture_next(&mut self) -> Result<CapturedFrame, Self::Error> {
                self.frames.capture_next()
            }

            fn capture_next_available(&mut self) -> Result<Option<CapturedFrame>, Self::Error> {
                match self.frames.sequence {
                    0 => self.capture_next().map(Some),
                    1 if self.changed.load(Ordering::Acquire) => {
                        self.frames.timestamp_ns = 710_000_000;
                        self.capture_next().map(Some)
                    }
                    _ => Ok(None),
                }
            }

            fn capture_lower_bound_ns(&mut self) -> Result<Option<u64>, Self::Error> {
                Ok(Some(if self.frames.sequence == 2 {
                    920_000_000
                } else {
                    670_000_000
                }))
            }

            fn control_timestamp_ns(&mut self) -> Result<u64, Self::Error> {
                Ok(1_000_000_000)
            }
        }

        let temporary = tempfile::tempdir().unwrap();
        let mut configuration = config("session-vp9-static");
        configuration.width = 64;
        configuration.height = 48;
        configuration.encoder = RecordingEncoder::Vp9Prototype;
        configuration.segment_duration_ns = 200_000_000;
        let changed = Arc::new(AtomicBool::new(false));
        let session = DiagnosticRecordingSession::start(
            temporary.path(),
            configuration,
            StaticGap {
                frames: Vp9FixtureSource {
                    sequence: 0,
                    timestamp_ns: 0,
                },
                changed: Arc::clone(&changed),
            },
        )
        .unwrap();
        let directory = session.session_directory().to_path_buf();
        wait_for_committed_segment(&directory, 1, "webm", &[], ASYNC_TEST_TIMEOUT);
        assert_eq!(session.pipeline.stats().unwrap().accepted_frames, 1);
        assert_vp9_probe_when_available(&directory.join("segment-000001.webm"), 2, 200_000_000);
        changed.store(true, Ordering::Release);
        wait_for_committed_segment(&directory, 2, "webm", &[], ASYNC_TEST_TIMEOUT);
        assert_eq!(session.pipeline.stats().unwrap().accepted_frames, 2);
        let report = session.stop().unwrap();
        assert_eq!(report.captured_frames, 2);
        assert_eq!(report.encoded_frames, 10);
        assert_vp9_probe_when_available(
            report.final_output_path.as_ref().unwrap(),
            10,
            1_000_000_000,
        );
    }

    #[cfg(feature = "recording-vp9-prototype")]
    #[test]
    fn vp9_strong_kill_recovers_committed_prefix_and_discards_open_tail() {
        const CHILD_ENV: &str = "CLIPPY_RECORDING_VP9_CRASH_FIXTURE_CHILD";
        const DIRECTORY_ENV: &str = "CLIPPY_RECORDING_VP9_CRASH_FIXTURE_DIRECTORY";
        if std::env::var_os(CHILD_ENV).is_some() {
            let directory = PathBuf::from(std::env::var_os(DIRECTORY_ENV).unwrap());
            let mut configuration = config("session-vp9-crash");
            configuration.width = 64;
            configuration.height = 48;
            configuration.encoder = RecordingEncoder::Vp9Prototype;
            configuration.segment_duration_ns = 200_000_000;
            let session = DiagnosticRecordingSession::start(
                &directory,
                configuration,
                Vp9FixtureSource {
                    sequence: 0,
                    timestamp_ns: 100,
                },
            )
            .unwrap();
            let session_directory = session.session_directory().to_path_buf();
            let open_tail = session_directory.join(".segment-000001.webm.partial");
            let open_final = session_directory.join(".recording.webm.partial");
            wait_for_committed_segment(
                &session_directory,
                0,
                "webm",
                &[open_tail.as_path(), open_final.as_path()],
                ASYNC_TEST_TIMEOUT,
            );
            std::process::exit(91);
        }

        let temporary = tempfile::tempdir().unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "recording::session::tests::vp9_strong_kill_recovers_committed_prefix_and_discards_open_tail",
                "--nocapture",
            ])
            .env(CHILD_ENV, "1")
            .env(DIRECTORY_ENV, temporary.path())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(91));

        let summary = crate::recording::recover_interrupted_sessions(temporary.path()).unwrap();
        let directory = temporary.path().join("recordings/session-vp9-crash");
        let manifest = manifest_value(&directory);
        assert_eq!(summary.interrupted_sessions, 1);
        assert_eq!(summary.recoverable_segments, 1);
        assert_eq!(manifest["state"], "interrupted");
        assert_eq!(manifest["segments"].as_array().unwrap().len(), 1);
        assert!(directory.join("segment-000000.webm").exists());
        assert!(!directory.join(".segment-000001.webm.partial").exists());
        assert!(!directory.join(".recording.webm.partial").exists());
        assert!(!directory.join("recording.webm").exists());
        assert!(manifest["finalOutput"].is_null());
        assert_eq!(
            &std::fs::read(directory.join("segment-000000.webm")).unwrap()[0..4],
            [0x1a, 0x45, 0xdf, 0xa3]
        );
    }
}
