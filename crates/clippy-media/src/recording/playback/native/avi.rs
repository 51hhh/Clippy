use crate::recording::{
    frame::MAX_FRAME_BYTES,
    manifest::{open_verified_library_artifact, RecordingThumbnailSource},
    mux::avi_mjpeg::MAX_AVI_FRAMES,
    thumbnail::MAX_DECODE_PIXELS,
};
use image::{codecs::jpeg::JpegDecoder, DynamicImage, ImageDecoder, RgbaImage};
use std::{
    fs::File,
    io::{BufReader, Cursor, Read, Seek, SeekFrom},
};

const INDEX_ENTRY_BYTES: u64 = 16;

pub(super) struct AviMjpegDecoder {
    source: RecordingThumbnailSource,
    reader: BufReader<File>,
    movi_base: u64,
    movi_end: u64,
    index_start: u64,
    displayed_frame: Option<u64>,
}

impl AviMjpegDecoder {
    pub(super) fn open(
        source: RecordingThumbnailSource,
        checkpoint: impl FnMut() -> Result<(), String>,
    ) -> Result<Self, String> {
        if u64::from(source.width) * u64::from(source.height) > MAX_DECODE_PIXELS {
            return Err("录像回放超过解码像素上限".into());
        }
        let mut reader = open_verified_library_artifact(&source.artifact, checkpoint)?;
        let file_size = source.artifact.byte_length;
        if chunk_size(&mut reader, b"RIFF")? + 8 != file_size
            || read_array::<4>(&mut reader)? != *b"AVI "
        {
            return Err("录屏 AVI 文件头无效".into());
        }

        // 旧版写入器固定按 hdrl、movi、idx1 排列。索引相对于 movi 的 FourCC。
        let (_, header_end) = list_range(&mut reader, b"hdrl")?;
        seek_to(&mut reader, header_end)?;
        let (movi_base, movi_end) = list_range(&mut reader, b"movi")?;
        seek_to(&mut reader, movi_end)?;
        let index_size = chunk_size(&mut reader, b"idx1")?;
        let index_start = movi_end + 8;
        if !(1..=MAX_AVI_FRAMES).contains(&source.frame_count)
            || index_size != source.frame_count * INDEX_ENTRY_BYTES
            || index_start + index_size != file_size
        {
            return Err("录屏 AVI 索引与恢复清单不一致".into());
        }
        Ok(Self {
            source,
            reader,
            movi_base,
            movi_end,
            index_start,
            displayed_frame: None,
        })
    }

    pub(super) fn duration_ns(&self) -> u64 {
        self.source.duration_ns
    }

    pub(super) fn seek(&mut self, position_ns: u64) -> u64 {
        self.displayed_frame = None;
        position_ns.min(self.duration_ns() - 1)
    }

    pub(super) fn video_through(&mut self, position_ns: u64) -> Result<Option<RgbaImage>, String> {
        let frame = u128::from(position_ns) * u128::from(self.source.target_fps_numerator)
            / (1_000_000_000 * u128::from(self.source.target_fps_denominator));
        let frame = frame.min(u128::from(self.source.frame_count - 1)) as u64;
        if self.displayed_frame == Some(frame) {
            return Ok(None);
        }
        seek_to(
            &mut self.reader,
            self.index_start + frame * INDEX_ENTRY_BYTES,
        )?;
        let entry = read_array::<16>(&mut self.reader)?;
        let offset = u64::from(u32::from_le_bytes(entry[8..12].try_into().unwrap()));
        let size = u64::from(u32::from_le_bytes(entry[12..16].try_into().unwrap()));
        let start = self.movi_base + offset;
        if entry[..4] != *b"00dc"
            || offset < 4
            || start + 8 + size > self.movi_end
            || size > MAX_FRAME_BYTES as u64
        {
            return Err("录屏 AVI 帧索引越界".into());
        }
        seek_to(&mut self.reader, start)?;
        if chunk_size(&mut self.reader, b"00dc")? != size {
            return Err("录屏 AVI 帧大小与索引不一致".into());
        }
        let mut jpeg = vec![0; size as usize];
        self.reader.read_exact(&mut jpeg).map_err(read_error)?;
        let decoder = JpegDecoder::new(Cursor::new(jpeg))
            .map_err(|error| format!("打开录屏 JPEG 失败: {error}"))?;
        if decoder.dimensions() != (self.source.width, self.source.height) {
            return Err("录屏 JPEG 尺寸与清单不一致".into());
        }
        let image = DynamicImage::from_decoder(decoder)
            .map_err(|error| format!("解码录屏 JPEG 失败: {error}"))?
            .into_rgba8();
        self.displayed_frame = Some(frame);
        Ok(Some(image))
    }
}

fn chunk_size(reader: &mut BufReader<File>, kind: &[u8; 4]) -> Result<u64, String> {
    let header = read_array::<8>(reader)?;
    if header[..4] != *kind {
        return Err("录屏 AVI 数据块类型无效".into());
    }
    Ok(u64::from(u32::from_le_bytes(
        header[4..].try_into().unwrap(),
    )))
}

fn list_range(reader: &mut BufReader<File>, kind: &[u8; 4]) -> Result<(u64, u64), String> {
    let size = chunk_size(reader, b"LIST")?;
    let fourcc = reader.stream_position().map_err(read_error)?;
    if size < 4 || read_array::<4>(reader)? != *kind {
        return Err("录屏 AVI 列表无效".into());
    }
    Ok((fourcc, fourcc + size + size % 2))
}

fn seek_to(reader: &mut BufReader<File>, position: u64) -> Result<(), String> {
    reader.seek(SeekFrom::Start(position)).map_err(read_error)?;
    Ok(())
}

fn read_array<const N: usize>(reader: &mut BufReader<File>) -> Result<[u8; N], String> {
    let mut bytes = [0; N];
    reader.read_exact(&mut bytes).map_err(read_error)?;
    Ok(bytes)
}

fn read_error(error: std::io::Error) -> String {
    format!("读取录屏 AVI 失败: {error}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::{
        manifest::{RecordingJournal, RecordingJournalConfig},
        mux::avi_mjpeg::AviMjpegWriter,
        playback::NativeRecordingPlayer,
    };
    use std::{io::Write, path::Path};

    const SESSION: &str = "legacy-avi";
    const WIDTH: u32 = 16;
    const HEIGHT: u32 = 16;
    const DURATION_NS: u64 = 1_000_000_000;

    fn legacy_video() -> Vec<u8> {
        let mut writer =
            AviMjpegWriter::new(Cursor::new(Vec::new()), WIDTH, HEIGHT, 2, 1, 90).unwrap();
        for (position_ns, color) in [(0, [188, 35, 24, 255]), (500_000_000, [19, 54, 199, 255])] {
            writer
                .push_rgba(&color.repeat((WIDTH * HEIGHT) as usize), position_ns)
                .unwrap();
        }
        let output = writer.finish_with_stats(DURATION_NS).unwrap();
        assert_eq!(output.frame_count, 2);
        output.writer.into_inner()
    }

    fn install_legacy_video(root: &Path, bytes: &[u8], complete: bool) -> std::path::PathBuf {
        let mut journal = RecordingJournal::create(
            root,
            RecordingJournalConfig {
                session_id: SESSION.into(),
                source_id: "legacy-display".into(),
                physical_x: 0,
                physical_y: 0,
                width: WIDTH,
                height: HEIGHT,
                target_fps_numerator: 2,
                target_fps_denominator: 1,
                encoder: "mjpeg-diagnostic".into(),
                container: "avi".into(),
                include_cursor: false,
                audio: None,
            },
        )
        .unwrap();
        let (mut file, segment) = journal.begin_segment().unwrap();
        file.write_all(bytes).unwrap();
        let segment = journal
            .commit_segment(segment, file, DURATION_NS, 2, 0)
            .unwrap();
        if complete {
            let (mut file, output) = journal.begin_final_output().unwrap();
            file.write_all(bytes).unwrap();
            let path = journal
                .commit_final_output(output, file, DURATION_NS, 2)
                .unwrap();
            journal.complete().unwrap();
            path
        } else {
            journal.interrupt().unwrap();
            segment
        }
    }

    #[test]
    fn native_player_reads_legacy_avi_original_and_interrupted_segment() {
        let bytes = legacy_video();
        for (complete, artifact) in [(true, "final"), (false, "segment-000000")] {
            let root = tempfile::tempdir().unwrap();
            install_legacy_video(root.path(), &bytes, complete);
            let mut player = NativeRecordingPlayer::open(
                root.path(),
                SESSION,
                artifact,
                Some("no-audio-device-for-silent-avi".into()),
                || Ok(()),
            )
            .unwrap();
            let initial = player.poll(|| Ok(())).unwrap();
            assert_eq!(initial.duration_ms, 1000);
            assert!(initial.frame.unwrap().get_pixel(8, 8)[0] > 170);
            player.apply_controls(true, Some(600), || Ok(())).unwrap();
            let at_second = player.poll(|| Ok(())).unwrap();
            assert_eq!(at_second.position_ms, 600);
            assert!(at_second.frame.unwrap().get_pixel(8, 8)[2] > 180);
            assert!(player.poll(|| Ok(())).unwrap().frame.is_none());
            player.apply_controls(true, Some(0), || Ok(())).unwrap();
            assert!(
                player
                    .poll(|| Ok(()))
                    .unwrap()
                    .frame
                    .unwrap()
                    .get_pixel(8, 8)[0]
                    > 170
            );
        }
    }

    #[test]
    fn native_avi_open_rejects_changed_data_and_honors_cancellation() {
        let mut bytes = legacy_video();
        let root = tempfile::tempdir().unwrap();
        let path = install_legacy_video(root.path(), &bytes, true);
        let result = NativeRecordingPlayer::open(root.path(), SESSION, "final", None, || {
            Err("cancelled before hashing finished".into())
        });
        assert_eq!(
            result.err().as_deref(),
            Some("cancelled before hashing finished")
        );
        bytes[0] ^= 1;
        std::fs::write(path, bytes).unwrap();
        let result = NativeRecordingPlayer::open(root.path(), SESSION, "final", None, || Ok(()));
        assert_eq!(result.err().as_deref(), Some("录屏产物与恢复清单不一致"));
    }

    #[test]
    fn native_avi_rejects_index_pointing_outside_frame_data() {
        let mut bytes = legacy_video();
        let first_offset = bytes.len() - 2 * INDEX_ENTRY_BYTES as usize + 8;
        bytes[first_offset..first_offset + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        let root = tempfile::tempdir().unwrap();
        install_legacy_video(root.path(), &bytes, true);
        let mut player =
            NativeRecordingPlayer::open(root.path(), SESSION, "final", None, || Ok(())).unwrap();
        assert_eq!(
            player.poll(|| Ok(())).err().as_deref(),
            Some("录屏 AVI 帧索引越界")
        );
    }
}
