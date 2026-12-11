//! 单所有者的长截图像素聚合会话。
//!
//! 这里不承担捕获、会话管理或 IPC 生命周期；它只把已交给它的相邻 RGBA 帧按固定
//! 事务顺序估计并拼接。失败时最后一帧和拼接缓冲都保持可重试状态。

use super::canvas::{CanvasAppend, LongshotCanvas, SeamMargins};
use super::overlap::{CachedGrayFrame, OverlapEstimate, ScrollAxis, ScrollDirection};
use super::{checked_pixel_count, overlap, CaptureError, RGBA_BYTES_PER_PIXEL};
use image::RgbaImage;
use std::sync::Arc;

const MAX_SESSION_FRAME_PIXELS: u64 = 8 * 1024 * 1024;
const MAX_SESSION_FRAME_RAW_BYTES: u64 = 32 * 1024 * 1024;
#[cfg(test)]
const MAX_ESTIMATOR_WORK_BYTES: u64 = 48 * 1024 * 1024;
#[cfg(test)]
const MAX_SCORING_WORK_BYTES: u64 = 1024 * 1024;
#[cfg(test)]
const MAX_APPEND_LOGICAL_WORK_BYTES: u64 = super::MAX_RAW_BYTES
    + MAX_SESSION_FRAME_RAW_BYTES
    + MAX_SESSION_FRAME_RAW_BYTES
    + MAX_ESTIMATOR_WORK_BYTES
    + MAX_SCORING_WORK_BYTES;

/// 当前已提交长截图的只读几何状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LongshotSnapshot {
    pub frame_count: usize,
    pub width: u32,
    pub frame_height: u32,
    pub total_height: u32,
}

/// 一次成功追加的估计结果及提交后状态。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LongshotAppendOutcome {
    pub snapshot: LongshotSnapshot,
    pub estimate: OverlapEstimate,
    pub committed: bool,
}

/// 已至少含一帧的、非并发长截图聚合值。
pub struct LongshotSession {
    canvas: LongshotCanvas,
    last_frame: Arc<RgbaImage>,
    viewport_x: i64,
    viewport_y: i64,
    preferred_axis: Option<ScrollAxis>,
}

impl LongshotSession {
    /// 从第一张已裁好的帧创建会话。
    pub fn start(first_frame: RgbaImage) -> Result<Self, CaptureError> {
        overlap::validate_single_frame(&first_frame)?;
        validate_session_frame_budget(&first_frame)?;

        let first_frame = Arc::new(first_frame);
        let canvas = LongshotCanvas::start(Arc::clone(&first_frame))?;
        Ok(Self {
            canvas,
            last_frame: first_frame,
            viewport_x: 0,
            viewport_y: 0,
            preferred_axis: None,
        })
    }

    /// 原子地估计相邻帧的四向位移，并提交新增区域或只移动 viewport anchor。
    pub fn append(&mut self, incoming: RgbaImage) -> Result<LongshotAppendOutcome, CaptureError> {
        self.append_frame(incoming, None)
    }

    pub fn append_after_scroll(
        &mut self,
        incoming: RgbaImage,
        direction: ScrollDirection,
    ) -> Result<LongshotAppendOutcome, CaptureError> {
        self.append_frame(incoming, Some(direction))
    }

    pub fn current_frame(&self) -> &RgbaImage {
        &self.last_frame
    }

    pub fn committed_view(&self) -> Option<&RgbaImage> {
        self.canvas
            .is_last_commit(&self.last_frame)
            .then_some(self.current_frame())
    }

    fn append_frame(
        &mut self,
        incoming: RgbaImage,
        direction: Option<ScrollDirection>,
    ) -> Result<LongshotAppendOutcome, CaptureError> {
        // 这两步在成对估计之前执行，既避免在会话预算外分配灰度图，也不改变估计器
        // 自身对尺寸不一致/质量门禁的优先级。
        overlap::validate_frame_nonempty_and_global(&incoming)?;
        validate_session_frame_budget(&incoming)?;

        let estimate = overlap::estimate_translation(
            self.last_frame.as_ref(),
            &incoming,
            self.preferred_axis,
        )?;
        if direction.is_some_and(|expected| expected != estimate.direction) {
            return Err(CaptureError::LongshotEstimateUnexpectedDirection);
        }
        let next_x = self
            .viewport_x
            .checked_add(i64::from(estimate.delta_x))
            .ok_or(CaptureError::LongshotResourceLimit)?;
        let next_y = self
            .viewport_y
            .checked_add(i64::from(estimate.delta_y))
            .ok_or(CaptureError::LongshotResourceLimit)?;
        let incoming = Arc::new(incoming);
        let append = self.canvas.append_with_margins(
            Arc::clone(&incoming),
            next_x,
            next_y,
            SeamMargins::default(),
        )?;
        self.last_frame = incoming;
        self.viewport_x = next_x;
        self.viewport_y = next_y;
        self.preferred_axis = Some(estimate.direction.axis());
        Ok(LongshotAppendOutcome {
            snapshot: self.snapshot(),
            estimate,
            committed: append == CanvasAppend::Committed,
        })
    }

    pub(super) fn append_resolved_from(
        &mut self,
        anchor_x: i64,
        anchor_y: i64,
        incoming: Arc<RgbaImage>,
        estimate: OverlapEstimate,
        margins: SeamMargins,
    ) -> Result<LongshotAppendOutcome, CaptureError> {
        let next_x = anchor_x
            .checked_add(i64::from(estimate.delta_x))
            .ok_or(CaptureError::LongshotResourceLimit)?;
        let next_y = anchor_y
            .checked_add(i64::from(estimate.delta_y))
            .ok_or(CaptureError::LongshotResourceLimit)?;
        let append =
            self.canvas
                .append_with_margins(Arc::clone(&incoming), next_x, next_y, margins)?;
        self.last_frame = incoming;
        self.viewport_x = next_x;
        self.viewport_y = next_y;
        self.preferred_axis =
            (estimate.delta_x == 0 || estimate.delta_y == 0).then_some(estimate.direction.axis());
        Ok(LongshotAppendOutcome {
            snapshot: self.snapshot(),
            estimate,
            committed: append == CanvasAppend::Committed,
        })
    }

    pub(super) fn revisit_at(
        &mut self,
        x: i64,
        y: i64,
        incoming: Arc<RgbaImage>,
    ) -> Result<LongshotSnapshot, CaptureError> {
        if incoming.dimensions() != self.last_frame.dimensions() {
            return Err(CaptureError::LongshotEstimateSizeMismatch);
        }
        if !self.canvas.contains_frame_origin(x, y) {
            return Err(CaptureError::LongshotEstimateLowSimilarity);
        }
        self.last_frame = incoming;
        self.viewport_x = x;
        self.viewport_y = y;
        self.preferred_axis = None;
        Ok(self.snapshot())
    }

    pub(super) fn replace_last_commit(
        &mut self,
        incoming: Arc<RgbaImage>,
    ) -> Result<LongshotSnapshot, CaptureError> {
        if self.committed_view().is_none() {
            return Err(CaptureError::LongshotEstimateNoExtension);
        }
        self.canvas.replace_last_commit(Arc::clone(&incoming))?;
        self.last_frame = incoming;
        Ok(self.snapshot())
    }

    pub(super) fn viewport_origin(&self) -> (i64, i64) {
        (self.viewport_x, self.viewport_y)
    }

    pub(super) fn contains_frame_origin(&self, x: i64, y: i64) -> bool {
        self.canvas.contains_frame_origin(x, y)
    }

    pub(super) fn cached_current_frame(&self) -> Result<CachedGrayFrame, CaptureError> {
        CachedGrayFrame::from_arc(Arc::clone(&self.last_frame))
    }

    pub fn can_undo(&self) -> bool {
        self.canvas.can_undo()
    }

    pub(super) fn preferred_axis(&self) -> Option<ScrollAxis> {
        self.preferred_axis
    }

    /// 显式撤销最后一次提交；回访帧不是提交，因此不会被当作可撤销历史。
    pub fn undo(&mut self) -> Result<LongshotSnapshot, CaptureError> {
        if let Some((frame, x, y)) = self.canvas.undo()? {
            self.last_frame = frame;
            self.viewport_x = x;
            self.viewport_y = y;
            self.preferred_axis = None;
        }
        Ok(self.snapshot())
    }

    /// 返回当前已提交状态，不编码或复制像素。
    pub fn snapshot(&self) -> LongshotSnapshot {
        let (width, total_height) = self
            .canvas
            .dimensions()
            .unwrap_or_else(|_| self.canvas.frame_dimensions());
        let (_, frame_height) = self.canvas.frame_dimensions();
        LongshotSnapshot {
            frame_count: self.canvas.frame_count(),
            width,
            frame_height,
            total_height,
        }
    }

    /// 最终 union 画布尺寸和相对首帧的有符号偏移。
    pub fn output_geometry(&self) -> Result<(u32, u32, i64, i64), CaptureError> {
        let (width, height) = self.canvas.dimensions()?;
        let (offset_x, offset_y) = self.canvas.offset();
        Ok((width, height, offset_x, offset_y))
    }

    /// 以 PNG 物化当前结果；调用不会消费或终结会话。
    pub fn finish_png(&self) -> Result<Vec<u8>, CaptureError> {
        self.canvas.finish_png()
    }

    pub fn finish_pixels(&self) -> Result<RgbaImage, CaptureError> {
        self.canvas.materialize()
    }

    /// 以固定资源上限物化已提交画布预览，不消费会话。
    pub fn preview_tail_png(&self) -> Result<Vec<u8>, CaptureError> {
        self.canvas.preview_png()
    }

    pub fn preview_pixels(&self) -> Result<RgbaImage, CaptureError> {
        self.canvas.preview_pixels()
    }

    /// 生成恒定有界的实时 2D 视口预览像素，始终锚定当前视口而不物化完整全景缓冲。
    pub fn preview_viewport_pixels(
        &self,
        max_width: u32,
        max_height: u32,
    ) -> Result<RgbaImage, CaptureError> {
        self.canvas.preview_viewport_pixels(
            (self.viewport_x, self.viewport_y),
            max_width,
            max_height,
        )
    }

    /// 消费会话并丢弃其内存；上层 manager 负责外部清理与幂等语义。
    pub fn cancel(self) {}
}

fn validate_session_frame_budget(image: &RgbaImage) -> Result<(), CaptureError> {
    validate_session_frame_budget_for_dimensions(image.width(), image.height())
}

pub fn validate_session_frame_budget_for_dimensions(
    width: u32,
    height: u32,
) -> Result<(), CaptureError> {
    let pixels = checked_pixel_count(width, height)?;
    let raw_bytes = pixels
        .checked_mul(RGBA_BYTES_PER_PIXEL)
        .ok_or(CaptureError::LongshotResourceLimit)?;
    if pixels > MAX_SESSION_FRAME_PIXELS || raw_bytes > MAX_SESSION_FRAME_RAW_BYTES {
        return Err(CaptureError::LongshotResourceLimit);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::imageops;

    fn panorama(width: u32, height: u32, seed: u32) -> RgbaImage {
        let mut bytes = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let mut value = seed
                    ^ x.wrapping_mul(0x9e37_79b9)
                    ^ y.wrapping_mul(0x85eb_ca6b)
                    ^ (x ^ y).wrapping_mul(0xc2b2_ae35);
                value ^= value >> 16;
                value = value.wrapping_mul(0x7feb_352d);
                value ^= value >> 15;
                value = value.wrapping_mul(0x846c_a68b);
                value ^= value >> 16;
                bytes.extend_from_slice(&[
                    value as u8,
                    (value >> 8) as u8,
                    (value >> 16) as u8,
                    (value >> 24) as u8,
                ]);
            }
        }
        RgbaImage::from_raw(width, height, bytes).expect("测试图像尺寸固定")
    }

    fn frame(panorama: &RgbaImage, top: u32, height: u32) -> RgbaImage {
        imageops::crop_imm(panorama, 0, top, panorama.width(), height).to_image()
    }

    fn viewport(panorama: &RgbaImage, left: u32, top: u32, width: u32, height: u32) -> RgbaImage {
        imageops::crop_imm(panorama, left, top, width, height).to_image()
    }

    fn pair(displacement: u32) -> (RgbaImage, RgbaImage, RgbaImage) {
        let source = panorama(64, 128, 0x1234_5678);
        (
            frame(&source, 0, 72),
            frame(&source, displacement, 72),
            source,
        )
    }

    fn png_rgba(png: &[u8]) -> Vec<u8> {
        image::load_from_memory(png)
            .expect("PNG 应可解码")
            .into_rgba8()
            .into_raw()
    }

    fn assert_unchanged_after_error(
        session: &mut LongshotSession,
        incoming: RgbaImage,
        expected: fn(&CaptureError) -> bool,
    ) {
        let before_snapshot = session.snapshot();
        let before_png = session.finish_png().expect("失败前应可导出");
        let error = session.append(incoming).expect_err("夹具应被拒绝");
        assert!(expected(&error), "实际错误: {error:?}");
        assert_eq!(session.snapshot(), before_snapshot);
        assert_eq!(session.finish_png().expect("失败后仍应可导出"), before_png);
    }

    #[test]
    fn starts_with_a_valid_frame_and_repeats_exact_png() {
        let source = panorama(64, 72, 7);
        let session = LongshotSession::start(frame(&source, 0, 72)).expect("有效首帧应可创建");

        assert_eq!(
            session.snapshot(),
            LongshotSnapshot {
                frame_count: 1,
                width: 64,
                frame_height: 72,
                total_height: 72,
            }
        );
        let first = session.finish_png().expect("首帧应可导出");
        assert_eq!(session.finish_png().expect("重复导出应成功"), first);
        assert_eq!(png_rgba(&first), source.into_raw());
        session.cancel();
    }

    #[test]
    fn start_rejects_single_frame_contract_and_session_budget() {
        assert!(matches!(
            LongshotSession::start(RgbaImage::new(0, 24)),
            Err(CaptureError::LongshotFrameEmpty)
        ));
        assert!(matches!(
            LongshotSession::start(panorama(7, 24, 1)),
            Err(CaptureError::LongshotEstimateTooSmall)
        ));
        assert!(matches!(
            LongshotSession::start(panorama(8, 23, 1)),
            Err(CaptureError::LongshotEstimateTooSmall)
        ));
        assert!(matches!(
            LongshotSession::start(panorama(8, 16_385, 1)),
            Err(CaptureError::LongshotResourceLimit)
        ));

        assert!(validate_session_frame_budget_for_dimensions(8_192, 1_024).is_ok());
        assert!(matches!(
            validate_session_frame_budget_for_dimensions(8_193, 1_024),
            Err(CaptureError::LongshotResourceLimit)
        ));
        assert_eq!(
            MAX_SESSION_FRAME_PIXELS * RGBA_BYTES_PER_PIXEL,
            MAX_SESSION_FRAME_RAW_BYTES
        );
        assert_eq!(MAX_APPEND_LOGICAL_WORK_BYTES, 369 * 1024 * 1024);
    }

    #[test]
    fn appends_exact_estimate_and_preserves_rgba_alpha() {
        let (previous, incoming, source) = pair(24);
        let mut session = LongshotSession::start(previous).expect("首帧应可创建");
        let outcome = session.append(incoming).expect("精确平移应可追加");

        assert_eq!(outcome.estimate.displacement_rows, 24);
        assert_eq!(outcome.estimate.overlap_rows, 48);
        assert_eq!(
            outcome.snapshot,
            LongshotSnapshot {
                frame_count: 2,
                width: 64,
                frame_height: 72,
                total_height: 96,
            }
        );
        assert_eq!(
            png_rgba(&session.finish_png().expect("结果应可导出")),
            frame(&source, 0, 96).into_raw()
        );
    }

    #[test]
    fn an_opposite_scroll_leaves_the_canvas_and_viewport_unchanged() {
        let (previous, incoming, source) = pair(24);
        let mut session = LongshotSession::start(previous.clone()).unwrap();
        let snapshot = session.snapshot();
        assert!(matches!(
            session.append_after_scroll(incoming.clone(), ScrollDirection::Up),
            Err(CaptureError::LongshotEstimateUnexpectedDirection)
        ));
        assert_eq!(session.snapshot(), snapshot);
        assert_eq!(session.current_frame(), &previous);
        assert_eq!(session.finish_pixels().unwrap(), previous);
        assert!(
            session
                .append_after_scroll(incoming, ScrollDirection::Down)
                .unwrap()
                .committed
        );
        assert_eq!(session.finish_pixels().unwrap(), frame(&source, 0, 96));
    }

    #[test]
    fn revisiting_covered_viewport_keeps_committed_pixels_and_can_continue() {
        let source = panorama(160, 180, 0x9911_3377);
        let mut session = LongshotSession::start(viewport(&source, 40, 40, 64, 72)).unwrap();
        let down = session.append(viewport(&source, 40, 64, 64, 72)).unwrap();
        assert!(down.committed);
        assert_eq!(down.estimate.direction, overlap::ScrollDirection::Down);
        let revisit = session.append(viewport(&source, 40, 40, 64, 72)).unwrap();
        assert!(!revisit.committed);
        assert!(session.committed_view().is_none());
        assert_eq!(revisit.snapshot.frame_count, 2);
        assert_eq!(revisit.snapshot.total_height, 96);
        let continued = session.append(viewport(&source, 40, 88, 64, 72)).unwrap();
        assert!(continued.committed);
        assert_eq!(session.committed_view(), Some(session.current_frame()));
        assert_eq!(continued.snapshot.frame_count, 3);
        assert_eq!(continued.snapshot.total_height, 120);
        assert_eq!(session.output_geometry().unwrap(), (64, 120, 0, 0));
    }

    #[test]
    fn prepends_above_extends_left_and_turns_between_axes() {
        let source = panorama(180, 180, 0x2244_6688);
        let mut session = LongshotSession::start(viewport(&source, 40, 40, 64, 72)).unwrap();
        let up = session.append(viewport(&source, 40, 16, 64, 72)).unwrap();
        assert_eq!(up.estimate.direction, overlap::ScrollDirection::Up);
        assert_eq!(session.output_geometry().unwrap(), (64, 96, 0, -24));

        let back = session.append(viewport(&source, 40, 40, 64, 72)).unwrap();
        assert!(!back.committed);
        let left = session.append(viewport(&source, 16, 40, 64, 72)).unwrap();
        assert_eq!(left.estimate.direction, overlap::ScrollDirection::Left);
        assert_eq!(session.output_geometry().unwrap(), (88, 96, -24, -24));

        let center = session.append(viewport(&source, 40, 40, 64, 72)).unwrap();
        assert!(!center.committed);
        let right = session.append(viewport(&source, 64, 40, 64, 72)).unwrap();
        assert_eq!(right.estimate.direction, overlap::ScrollDirection::Right);
        assert_eq!(session.output_geometry().unwrap(), (112, 96, -24, -24));
        assert_eq!(session.snapshot().frame_count, 4);
    }

    #[test]
    fn undo_removes_only_latest_commit_and_restores_anchor() {
        let source = panorama(160, 180, 0xaabb_ccdd);
        let mut session = LongshotSession::start(viewport(&source, 40, 40, 64, 72)).unwrap();
        session.append(viewport(&source, 40, 64, 64, 72)).unwrap();
        session.append(viewport(&source, 64, 64, 64, 72)).unwrap();
        assert_eq!(session.snapshot().frame_count, 3);
        assert_eq!(session.undo().unwrap().frame_count, 2);
        assert_eq!(session.output_geometry().unwrap(), (64, 96, 0, 0));
        let next = session.append(viewport(&source, 16, 64, 64, 72)).unwrap();
        assert_eq!(next.estimate.direction, overlap::ScrollDirection::Left);
        assert_eq!(session.output_geometry().unwrap(), (88, 96, -24, 0));
    }

    #[test]
    fn append_failures_are_atomic_and_normal_frames_can_retry() {
        let (previous, valid, _) = pair(24);
        let mut session = LongshotSession::start(previous).expect("首帧应可创建");
        assert_unchanged_after_error(
            &mut session,
            RgbaImage::from_pixel(64, 72, image::Rgba([7, 7, 7, 255])),
            |error| matches!(error, CaptureError::LongshotEstimateLowTexture),
        );
        session.append(valid).expect("低纹理失败后可重试");

        let (previous, valid, _) = pair(24);
        let mut session = LongshotSession::start(previous).expect("首帧应可创建");
        assert_unchanged_after_error(
            &mut session,
            frame(&panorama(64, 128, 99), 0, 72),
            |error| matches!(error, CaptureError::LongshotEstimateLowSimilarity),
        );
        session.append(valid).expect("低相似失败后可重试");

        let (previous, valid, _) = pair(24);
        let mut session = LongshotSession::start(previous).expect("首帧应可创建");
        assert_unchanged_after_error(
            &mut session,
            frame(&panorama(64, 128, 0x1234_5678), 0, 72),
            |error| matches!(error, CaptureError::LongshotEstimateNoExtension),
        );
        session.append(valid).expect("无新增失败后可重试");

        let (previous, valid, _) = pair(24);
        let mut session = LongshotSession::start(previous).expect("首帧应可创建");
        let too_large = frame(&panorama(64, 128, 0x1234_5678), 49, 72);
        assert_unchanged_after_error(&mut session, too_large, |error| {
            matches!(error, CaptureError::LongshotEstimateDisplacementTooLarge)
        });
        session.append(valid).expect("过大位移失败后可重试");

        let (previous, valid, _) = pair(24);
        let mut session = LongshotSession::start(previous).expect("首帧应可创建");
        assert_unchanged_after_error(&mut session, panorama(63, 72, 3), |error| {
            matches!(error, CaptureError::LongshotEstimateSizeMismatch)
        });
        session.append(valid).expect("宽度不一致失败后可重试");

        let (previous, valid, _) = pair(24);
        let mut session = LongshotSession::start(previous).expect("首帧应可创建");
        assert_unchanged_after_error(&mut session, panorama(64, 71, 3), |error| {
            matches!(error, CaptureError::LongshotEstimateSizeMismatch)
        });
        session.append(valid).expect("高度不一致失败后可重试");
    }

    #[test]
    fn periodic_failure_keeps_the_session_exportable() {
        let mut periodic = RgbaImage::new(64, 72);
        for y in 0..72 {
            for x in 0..64 {
                let value = ((y % 4) * 60 + (x % 2) * 20) as u8;
                periodic.put_pixel(x, y, image::Rgba([value, 255 - value, value / 2, 255]));
            }
        }
        let mut session = LongshotSession::start(periodic).expect("周期首帧可被保存");
        let mut incoming = RgbaImage::new(64, 72);
        for y in 0..72 {
            for x in 0..64 {
                let value = ((y % 4) * 60 + (x % 2) * 20) as u8;
                incoming.put_pixel(x, y, image::Rgba([value, 255 - value, value / 2, 255]));
            }
        }
        assert_unchanged_after_error(&mut session, incoming, |error| {
            matches!(error, CaptureError::LongshotEstimateAmbiguous)
        });
        session.cancel();
    }

    #[test]
    fn allows_64_frames_and_rejects_the_65th_without_mutation() {
        let source = panorama(64, 536, 0x4444_5555);
        let mut session = LongshotSession::start(frame(&source, 0, 24)).expect("首帧应可创建");
        for index in 1..64 {
            session
                .append(frame(&source, index * 8, 24))
                .expect("第 64 帧前应可追加");
        }
        assert_eq!(session.snapshot().frame_count, 64);
        assert_eq!(session.snapshot().total_height, 528);
        let before = session.finish_png().expect("第 64 帧结果应可导出");
        assert!(matches!(
            session.append(frame(&source, 512, 24)),
            Err(CaptureError::LongshotFrameLimit)
        ));
        assert_eq!(session.snapshot().frame_count, 64);
        assert_eq!(session.finish_png().expect("失败后仍可导出"), before);
        assert_eq!(png_rgba(&before), frame(&source, 0, 528).into_raw());
    }

    #[test]
    fn identical_sequences_have_identical_outcomes_snapshots_and_png() {
        let source = panorama(64, 128, 0x99aa_bbcc);
        let mut left = LongshotSession::start(frame(&source, 0, 72)).expect("左会话应可创建");
        let mut right = LongshotSession::start(frame(&source, 0, 72)).expect("右会话应可创建");
        for top in [24, 48] {
            let left_outcome = left
                .append(frame(&source, top, 72))
                .expect("左会话应可追加");
            let right_outcome = right
                .append(frame(&source, top, 72))
                .expect("右会话应可追加");
            assert_eq!(left_outcome, right_outcome);
            assert_eq!(left.snapshot(), right.snapshot());
        }
        assert_eq!(
            left.finish_png().expect("左会话应可导出"),
            right.finish_png().expect("右会话应可导出")
        );
    }
}
