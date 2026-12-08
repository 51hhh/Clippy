use crate::audio_output::{open_device, AudioOutput, PcmQueue};
use std::{
    io::Cursor,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use symphonia_bundle_mp3::{MpaDecoder, MpaReader};
use symphonia_core::{
    audio::{Audio, GenericAudioBufferRef},
    codecs::audio::AudioDecoder,
    formats::FormatReader,
    io::MediaSourceStream,
};

const MAX_MP3_PACKET_FRAMES: usize = 1152;

struct Mp3 {
    packets: MpaReader<'static>,
    decoder: MpaDecoder,
    sample_rate_hz: u32,
}

impl Mp3 {
    fn open(bytes: Vec<u8>) -> Result<Self, String> {
        let source = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
        let packets = MpaReader::try_new(source, Default::default())
            .map_err(|error| format!("Could not read speech MP3: {error}"))?;
        let params = packets
            .tracks()
            .first()
            .and_then(|track| track.codec_params.as_ref())
            .and_then(|params| params.audio())
            .ok_or_else(|| "Could not read speech MP3 audio parameters".to_string())?;
        let sample_rate_hz = params
            .sample_rate
            .filter(|&rate| rate > 0)
            .ok_or_else(|| "Could not read speech MP3 sample rate".to_string())?;
        let decoder = MpaDecoder::try_new(params, &Default::default())
            .map_err(|error| format!("Could not open speech MP3 decoder: {error}"))?;
        Ok(Self {
            packets,
            decoder,
            sample_rate_hz,
        })
    }

    fn next_stereo(
        &mut self,
        frames: &mut [[f32; 2]; MAX_MP3_PACKET_FRAMES],
    ) -> Result<Option<usize>, String> {
        let Some(packet) = self
            .packets
            .next_packet()
            .map_err(|error| format!("Could not read speech MP3 packet: {error}"))?
        else {
            return Ok(None);
        };
        let GenericAudioBufferRef::F32(decoded) = self
            .decoder
            .decode(&packet)
            .map_err(|error| format!("Could not decode speech MP3: {error}"))?
        else {
            return Err("Speech MP3 decoded to unsupported sample format".to_string());
        };
        let channel_count = decoded.spec().channels().count();
        if channel_count == 0 {
            return Err("Speech MP3 contained no audio channels".to_string());
        }
        let left = decoded
            .plane(0)
            .ok_or_else(|| "Speech MP3 missing primary audio channel".to_string())?;
        let right = decoded
            .plane(channel_count - 1)
            .ok_or_else(|| "Speech MP3 missing secondary audio channel".to_string())?;
        let frame_count = decoded.frames();
        if frame_count > frames.len() || frame_count > left.len() || frame_count > right.len() {
            return Err("Speech MP3 packet exceeded expected frame size".to_string());
        }
        for (frame, (&left, &right)) in frames[..frame_count]
            .iter_mut()
            .zip(left[..frame_count].iter().zip(&right[..frame_count]))
        {
            *frame = [left, right];
        }
        Ok(Some(frame_count))
    }

    fn fill(
        &mut self,
        queue: &mut PcmQueue,
        checkpoint: &impl Fn() -> Result<(), String>,
    ) -> Result<(), String> {
        if queue.input_ended() {
            return Ok(());
        }
        let mut frames = [[0.0; 2]; MAX_MP3_PACKET_FRAMES];
        while queue.slots() >= frames.len() {
            checkpoint()?;
            let Some(count) = self.next_stereo(&mut frames)? else {
                queue.finish();
                break;
            };
            queue.push(&frames[..count])?;
        }
        Ok(())
    }
}

pub fn play_mp3(bytes: Vec<u8>, cancel: &AtomicBool) -> Result<(), String> {
    let mut checkpoint = || {
        if cancel.load(Ordering::Acquire) {
            Err("Speech playback cancelled".to_string())
        } else {
            Ok(())
        }
    };
    checkpoint()?;
    let mut speech = Mp3::open(bytes)?;
    let (mut queue, callback) = PcmQueue::new(speech.sample_rate_hz, 0);
    speech.fill(&mut queue, &checkpoint)?;
    if queue.queued_until() == 0 {
        return Err("Speech MP3 contained no audio".into());
    }
    let device = open_device(None)?;
    let mut output = AudioOutput::start(
        &device,
        c"Clippy speech",
        (queue, callback),
        &mut checkpoint,
    )?;
    while !cancel.load(Ordering::Acquire) {
        speech.fill(output.queue(), &checkpoint)?;
        if output.progress(0, Instant::now())?.1 {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONO_MP3: &[u8] = include_bytes!("../tests/fixtures/speech-mono-24khz.mp3");
    const STEREO_MP3: &[u8] = include_bytes!("../tests/fixtures/speech-stereo-44khz.mp3");

    fn decode_fixture(bytes: &[u8], expected_rate: u32) -> Vec<[f32; 2]> {
        let mut speech = Mp3::open(bytes.to_vec()).unwrap();
        assert_eq!(speech.sample_rate_hz, expected_rate);
        let mut frames = [[0.0; 2]; MAX_MP3_PACKET_FRAMES];
        let mut samples = Vec::new();
        while let Some(count) = speech.next_stereo(&mut frames).unwrap() {
            samples.extend_from_slice(&frames[..count]);
        }
        samples
    }

    fn positive_zero_crossings(frames: &[[f32; 2]], channel: usize) -> usize {
        frames
            .windows(2)
            .filter(|pair| pair[0][channel] <= 0.0 && pair[1][channel] > 0.0)
            .count()
    }

    #[test]
    fn mono_mp3_keeps_its_rate_and_reaches_both_output_channels() {
        let frames = decode_fixture(MONO_MP3, 24_000);
        assert_eq!(frames.len(), 24_000);
        assert!(frames.iter().all(|[left, right]| left == right));
        assert!((435..=445).contains(&positive_zero_crossings(&frames, 0)));
    }

    #[test]
    fn stereo_mp3_preserves_each_channel_and_the_gapless_tail() {
        let frames = decode_fixture(STEREO_MP3, 44_100);
        assert_eq!(frames.len(), 22_050);
        assert!((215..=225).contains(&positive_zero_crossings(&frames, 0)));
        assert!((435..=445).contains(&positive_zero_crossings(&frames, 1)));
    }

    #[test]
    fn damaged_response_is_rejected_before_opening_an_output_device() {
        let result = play_mp3(
            b"ID3\x03missing-mp3-frames".to_vec(),
            &AtomicBool::new(false),
        );
        assert!(result.unwrap_err().starts_with("Could not read speech MP3"));
    }

    #[test]
    fn malformed_or_truncated_mp3_bytes_fail_without_panicking() {
        for invalid in [
            Vec::new(),
            b"not an mp3 payload at all".to_vec(),
            MONO_MP3[..12.min(MONO_MP3.len())].to_vec(),
        ] {
            let result = play_mp3(invalid, &AtomicBool::new(false));
            assert!(result.is_err());
        }
    }
}
