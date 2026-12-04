#[cfg_attr(target_os = "linux", path = "audio_output/pulse.rs")]
#[cfg_attr(target_os = "macos", path = "audio_output/coreaudio.rs")]
#[cfg_attr(target_os = "windows", path = "audio_output/system_cpal.rs")]
mod system;

use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    ffi::CStr,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
pub(crate) use system::{open_device, OutputDevice};
use system::{prepare_stream, start_stream, OutputStream};

// 48 kHz 下保留 160 ms 的 PCM。较低采样率仍受同一个帧数上限约束。
const QUEUE_FRAMES: usize = 48_000 * 160 / 1_000;
const DEVICE_PROGRESS_TIMEOUT: Duration = Duration::from_secs(5);
type StereoFrame = [f32; 2];

pub(crate) struct AudioOutput {
    _stream: OutputStream,
    queue: PcmQueue,
    started_at: Instant,
    sample_rate_hz: u32,
}

pub(crate) struct PcmQueue {
    producer: Producer<StereoFrame>,
    shared: Arc<OutputStatus>,
    first_frame: u64,
    queued_until: u64,
}

#[derive(Default)]
struct OutputStatus {
    tail: Mutex<Option<PlayedTail>>,
    input_ended: AtomicBool,
    underrun: AtomicU64,
    invalid_clock: AtomicBool,
    error: Mutex<Option<String>>,
}

#[derive(Clone, Copy)]
struct PlayedTail {
    end_frame: u64,
    submitted_at: Instant,
    audible_end: Instant,
}

impl PlayedTail {
    fn after_start(mut self, started_at: Instant, first_frame: u64, sample_rate_hz: u32) -> Self {
        if self.submitted_at < started_at {
            let duration =
                Duration::from_nanos(frame_time_ns(self.end_frame - first_frame, sample_rate_hz));
            self.audible_end = self.audible_end.max(started_at + duration);
        }
        self
    }

    fn media_at(self, now: Instant, sample_rate_hz: u32) -> u64 {
        let remaining_ns = self.audible_end.saturating_duration_since(now).as_nanos();
        u128::from(frame_time_ns(self.end_frame, sample_rate_hz)).saturating_sub(remaining_ns)
            as u64
    }
}

pub(crate) struct OutputCallback {
    consumer: Consumer<StereoFrame>,
    shared: Arc<OutputStatus>,
    next_frame: u64,
    last_tail: Option<PlayedTail>,
    sample_rate_hz: u32,
}

impl OutputCallback {
    fn write(&mut self, output: &mut [f32], at: Instant, delay: Duration) {
        let (frames, remainder) = output.as_chunks_mut::<2>();
        remainder.fill(0.0);
        let requested = frames.len();
        let (submitted, silence) = self.consumer.pop_partial_slice(frames);
        if !silence.is_empty() {
            silence.fill([0.0; 2]);
            if !self.shared.input_ended.load(Ordering::Acquire) {
                // 一次原子写入保留首次缺帧的完整现场，避免阻塞设备回调。
                let shortage = ((requested as u64) << 32) | silence.len() as u64;
                let _ = self.shared.underrun.compare_exchange(
                    0,
                    shortage,
                    Ordering::Release,
                    Ordering::Relaxed,
                );
            }
        }
        if !submitted.is_empty() {
            self.next_frame += submitted.len() as u64;
            let duration =
                Duration::from_nanos(frame_time_ns(submitted.len() as u64, self.sample_rate_hz));
            let Some(audible_end) = at
                .checked_add(delay)
                .and_then(|start| start.checked_add(duration))
            else {
                self.shared.invalid_clock.store(true, Ordering::Release);
                return;
            };
            self.last_tail = Some(PlayedTail {
                end_frame: self.next_frame,
                submitted_at: at,
                audible_end,
            });
        }
        // 即使末次提交碰到读锁，后续回调仍会公布尾包时间。
        if let Ok(mut tail) = self.shared.tail.try_lock() {
            *tail = self.last_tail;
        }
    }
}

impl AudioOutput {
    pub(crate) fn start(
        device: &OutputDevice,
        label: &CStr,
        (queue, callback): (PcmQueue, OutputCallback),
        checkpoint: &mut impl FnMut() -> Result<(), String>,
    ) -> Result<Self, String> {
        // PulseAudio 在流仍处于暂停状态时就会请求首批样本。
        checkpoint()?;
        let sample_rate_hz = callback.sample_rate_hz;
        let stream = prepare_stream(device, callback, label)?;
        checkpoint()?;
        let started_at = Instant::now();
        let stream = start_stream(stream)?;
        Ok(Self {
            _stream: stream,
            queue,
            started_at,
            sample_rate_hz,
        })
    }

    pub(crate) fn queue(&mut self) -> &mut PcmQueue {
        &mut self.queue
    }

    pub(crate) fn progress(&self, floor_ns: u64, now: Instant) -> Result<(u64, bool), String> {
        let shared = &self.queue.shared;
        if let Some(error) = shared.error.lock().expect("播放设备错误锁被污染").take() {
            return Err(format!("播放音频设备出错: {error}"));
        }
        let shortage = shared.underrun.load(Ordering::Acquire);
        if shortage != 0 {
            let requested = shortage >> 32;
            let missing = u64::from(shortage as u32);
            return Err(format!(
                "播放音频队列供给不足，设备请求 {requested} 帧，缺少 {missing} 帧"
            ));
        }
        if shared.invalid_clock.load(Ordering::Acquire) {
            return Err("播放设备给出了无效时间".into());
        }
        let tail = *shared.tail.lock().expect("播放时钟锁被污染");
        let tail = tail.map(|tail| {
            tail.after_start(self.started_at, self.queue.first_frame, self.sample_rate_hz)
        });
        let last_progress = tail.map_or(self.started_at, |tail| tail.audible_end);
        if now.saturating_duration_since(last_progress) >= DEVICE_PROGRESS_TIMEOUT {
            return Err("播放设备长时间没有推进音频".into());
        }
        let Some(tail) = tail else {
            return Ok((floor_ns, false));
        };
        let drained = shared.input_ended.load(Ordering::Acquire)
            && tail.end_frame == self.queue.queued_until
            && now >= tail.audible_end;
        Ok((
            floor_ns.max(tail.media_at(now, self.sample_rate_hz)),
            drained,
        ))
    }
}

impl PcmQueue {
    pub(crate) fn new(sample_rate_hz: u32, first_frame: u64) -> (Self, OutputCallback) {
        let (producer, consumer) = RingBuffer::new(QUEUE_FRAMES);
        let shared = Arc::new(OutputStatus::default());
        let queue = Self {
            producer,
            shared: Arc::clone(&shared),
            first_frame,
            queued_until: first_frame,
        };
        let callback = OutputCallback {
            consumer,
            shared,
            next_frame: first_frame,
            last_tail: None,
            sample_rate_hz,
        };
        (queue, callback)
    }

    pub(crate) fn push(&mut self, samples: &[StereoFrame]) -> Result<(), String> {
        self.producer
            .push_entire_slice(samples)
            .map_err(|_| "播放 PCM 队列已满".to_string())?;
        self.queued_until += samples.len() as u64;
        Ok(())
    }

    pub(crate) fn slots(&self) -> usize {
        self.producer.slots()
    }

    pub(crate) fn queued_until(&self) -> u64 {
        self.queued_until
    }

    pub(crate) fn input_ended(&self) -> bool {
        self.shared.input_ended.load(Ordering::Acquire)
    }

    pub(crate) fn finish(&self) {
        self.shared.input_ended.store(true, Ordering::Release);
    }
}

fn frame_time_ns(frame: u64, sample_rate_hz: u32) -> u64 {
    (u128::from(frame) * 1_000_000_000 / u128::from(sample_rate_hz)) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_has_fixed_capacity_and_marks_only_unexpected_shortage() {
        let (mut producer, consumer) = RingBuffer::new(QUEUE_FRAMES);
        let shared = Arc::new(OutputStatus::default());
        let mut callback = OutputCallback {
            consumer,
            shared: Arc::clone(&shared),
            next_frame: 48_000,
            last_tail: None,
            sample_rate_hz: 48_000,
        };
        let frames = vec![[0.25, 0.5]; QUEUE_FRAMES];
        producer.push_entire_slice(&frames).unwrap();
        assert!(producer.push([0.5; 2]).is_err());
        let at = Instant::now();
        callback.write(&mut [0.0; 480 * 2], at, Duration::from_millis(12));
        assert_eq!(shared.underrun.load(Ordering::Acquire), 0);
        let tail = shared.tail.lock().unwrap().unwrap();
        assert_eq!(tail.end_frame, 48_480);
        assert_eq!(
            tail.media_at(at + Duration::from_millis(12), 48_000),
            1_000_000_000
        );
        assert_eq!(
            tail.media_at(at + Duration::from_millis(32), 48_000),
            1_010_000_000
        );
        let start = at + Duration::from_millis(50);
        let prefilled = tail.after_start(start, 48_000, 48_000);
        assert_eq!(prefilled.media_at(start, 48_000), 1_000_000_000);
        assert_eq!(prefilled.audible_end, start + Duration::from_millis(10));
        assert_eq!(
            tail.after_start(at, 48_000, 48_000).audible_end,
            tail.audible_end
        );

        shared.input_ended.store(true, Ordering::Release);
        let mut output = vec![1.0; QUEUE_FRAMES * 2];
        callback.write(&mut output, at, Duration::ZERO);
        assert_eq!(&output[..2], &[0.25, 0.5]);
        assert_eq!(&output[output.len() - 2..], &[0.0, 0.0]);
        assert_eq!(shared.underrun.load(Ordering::Acquire), 0);
        shared.input_ended.store(false, Ordering::Release);
        callback.write(&mut output, at, Duration::ZERO);
        let shortage = shared.underrun.load(Ordering::Acquire);
        assert_eq!(shortage >> 32, QUEUE_FRAMES as u64);
        assert_eq!(shortage as u32, QUEUE_FRAMES as u32);
    }

    #[test]
    fn output_uses_the_stream_rate_for_the_last_audible_frame() {
        let (mut queue, mut callback) = PcmQueue::new(24_000, 0);
        queue.push(&[[0.25; 2]; 240]).unwrap();
        queue.finish();
        let at = Instant::now();
        callback.write(&mut [0.0; 480 * 2], at, Duration::from_millis(15));
        let tail = queue.shared.tail.lock().unwrap().unwrap();
        assert_eq!(tail.end_frame, 240);
        assert_eq!(tail.audible_end, at + Duration::from_millis(25));
        assert_eq!(tail.media_at(tail.audible_end, 24_000), 10_000_000);
        assert_eq!(queue.shared.underrun.load(Ordering::Acquire), 0);
    }
}
