mod avi;

use super::PlaybackUpdate;
use crate::{
    audio_output::{open_device, AudioOutput, OutputDevice, PcmQueue},
    recording::{
        audio::AUDIO_SAMPLE_RATE_HZ,
        manifest::{resolve_library_playback_source, RecordingPlaybackFormat},
        mux::webm_remux::OPUS_PACKET_FRAMES,
        native_playback::{NativeWebmDecoder, PcmBlock},
    },
};
use avi::AviMjpegDecoder;
use std::{path::Path, time::Instant};

const NS_PER_MS: u64 = 1_000_000;

enum Timeline {
    Starting,
    Paused,
    Audio(Box<AudioOutput>),
    Silent {
        position_ns: u64,
        started_at: Instant,
    },
}

enum RecordingDecoder {
    Webm(Box<NativeWebmDecoder>),
    Avi(Box<AviMjpegDecoder>),
}

pub struct NativeRecordingPlayer {
    timeline: Timeline,
    decoder: RecordingDecoder,
    position_ns: u64,
    device: Option<OutputDevice>,
    device_target: Option<String>,
}

impl NativeRecordingPlayer {
    pub fn open(
        data_root: &Path,
        session: &str,
        artifact: &str,
        device_target: Option<String>,
        checkpoint: impl FnMut() -> Result<(), String>,
    ) -> Result<Self, String> {
        let (format, source) = resolve_library_playback_source(data_root, session, artifact)?;
        let decoder = match format {
            RecordingPlaybackFormat::Vp9Webm => {
                RecordingDecoder::Webm(Box::new(NativeWebmDecoder::open(source, checkpoint)?))
            }
            RecordingPlaybackFormat::MjpegAvi => {
                RecordingDecoder::Avi(Box::new(AviMjpegDecoder::open(source, checkpoint)?))
            }
        };
        Ok(Self {
            decoder,
            timeline: Timeline::Starting,
            position_ns: 0,
            device: None,
            device_target,
        })
    }

    pub fn apply_controls(
        &mut self,
        paused: bool,
        seek_ms: Option<u64>,
        mut checkpoint: impl FnMut() -> Result<(), String>,
    ) -> Result<(), String> {
        let target = match (seek_ms, paused, &self.timeline) {
            (Some(ms), _, _) => ms.saturating_mul(NS_PER_MS),
            (None, true, Timeline::Paused)
            | (None, false, Timeline::Starting | Timeline::Audio(_) | Timeline::Silent { .. }) => {
                return Ok(())
            }
            (None, true, _) => self.progress(Instant::now())?.0,
            (None, false, Timeline::Paused) => {
                self.timeline = Timeline::Starting;
                return Ok(());
            }
        };
        // 重置解码位置前结束旧流，让服务端丢弃尚未播出的旧样本。
        self.timeline = if paused {
            Timeline::Paused
        } else {
            Timeline::Starting
        };
        self.position_ns = match &mut self.decoder {
            RecordingDecoder::Webm(decoder) => decoder.seek(target, checkpoint)?,
            RecordingDecoder::Avi(decoder) => {
                checkpoint()?;
                decoder.seek(target)
            }
        };
        Ok(())
    }

    pub fn poll(
        &mut self,
        mut checkpoint: impl FnMut() -> Result<(), String>,
    ) -> Result<PlaybackUpdate, String> {
        if let (Timeline::Audio(output), RecordingDecoder::Webm(decoder)) =
            (&mut self.timeline, &mut self.decoder)
        {
            fill_audio(output.queue(), decoder, &mut checkpoint)?;
        }
        let now = Instant::now();
        let duration_ns = match &self.decoder {
            RecordingDecoder::Webm(decoder) => decoder.duration_ns(),
            RecordingDecoder::Avi(decoder) => decoder.duration_ns(),
        };
        let (position_ns, audio_drained) = self.progress(now)?;
        self.position_ns = position_ns.min(duration_ns);
        if audio_drained {
            self.timeline = Timeline::Silent {
                position_ns: self.position_ns,
                started_at: now,
            };
        }
        let frame = match &mut self.decoder {
            RecordingDecoder::Webm(decoder) => decoder
                .video_through(self.position_ns, &mut checkpoint)?
                .map(|frame| frame.image),
            RecordingDecoder::Avi(decoder) => {
                checkpoint()?;
                decoder.video_through(self.position_ns)?
            }
        };
        if matches!(self.timeline, Timeline::Starting) {
            // 跳转时先从关键帧解出目标画面，避免此时耗尽已经开始播放的 PCM。
            self.timeline = self.start(&mut checkpoint)?;
        }
        let ended = self.position_ns == duration_ns && !matches!(self.timeline, Timeline::Audio(_));
        let duration_ms = duration_ns.div_ceil(NS_PER_MS);
        let position_ms = if ended {
            duration_ms
        } else {
            self.position_ns / NS_PER_MS
        };
        Ok(PlaybackUpdate {
            duration_ms,
            position_ms,
            frame,
            ended,
        })
    }

    fn start(
        &mut self,
        checkpoint: &mut impl FnMut() -> Result<(), String>,
    ) -> Result<Timeline, String> {
        if let RecordingDecoder::Webm(decoder) = &mut self.decoder {
            if let Some(first) = decoder.next_pcm(&mut *checkpoint)? {
                if self.device.is_none() {
                    self.device = Some(open_device(self.device_target.as_deref())?);
                }
                checkpoint()?;
                let device = self.device.as_ref().expect("播放设备已打开");
                let (mut queue, callback) = PcmQueue::new(AUDIO_SAMPLE_RATE_HZ, first.first_frame);
                let channels = decoder.audio_channels().expect("有 PCM 的录像带音轨");
                push_audio(&mut queue, first, channels)?;
                fill_audio(&mut queue, decoder, checkpoint)?;
                let output = AudioOutput::start(
                    device,
                    c"Clippy recording playback",
                    (queue, callback),
                    checkpoint,
                )?;
                return Ok(Timeline::Audio(Box::new(output)));
            }
        }
        Ok(Timeline::Silent {
            position_ns: self.position_ns,
            started_at: Instant::now(),
        })
    }

    fn progress(&self, now: Instant) -> Result<(u64, bool), String> {
        match &self.timeline {
            Timeline::Audio(output) => output.progress(self.position_ns, now),
            Timeline::Silent {
                position_ns,
                started_at,
            } => {
                let elapsed = now
                    .saturating_duration_since(*started_at)
                    .as_nanos()
                    .min(u128::from(u64::MAX)) as u64;
                Ok((position_ns.saturating_add(elapsed), false))
            }
            Timeline::Paused | Timeline::Starting => Ok((self.position_ns, false)),
        }
    }
}

fn fill_audio(
    queue: &mut PcmQueue,
    decoder: &mut NativeWebmDecoder,
    checkpoint: &mut impl FnMut() -> Result<(), String>,
) -> Result<(), String> {
    if queue.input_ended() {
        return Ok(());
    }
    let channels = decoder.audio_channels().expect("有系统音频流的录像带音轨");
    while queue.slots() >= OPUS_PACKET_FRAMES {
        let Some(block) = decoder.next_pcm(&mut *checkpoint)? else {
            queue.finish();
            break;
        };
        push_audio(queue, block, channels)?;
    }
    Ok(())
}

fn push_audio(queue: &mut PcmQueue, block: PcmBlock, channels: u16) -> Result<(), String> {
    if block.first_frame != queue.queued_until() {
        return Err("待播 PCM 采样序号不连续".into());
    }
    let channels = usize::from(channels);
    let mut stereo = [[0.0; 2]; OPUS_PACKET_FRAMES];
    let count = block.samples.len() / channels;
    for (target, source) in stereo[..count]
        .iter_mut()
        .zip(block.samples.chunks_exact(channels))
    {
        *target = [source[0], source[channels - 1]];
    }
    queue.push(&stereo[..count])
}
