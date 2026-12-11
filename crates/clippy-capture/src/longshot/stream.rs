//! 被动实时流式长截图跟踪器。
//!
//! 将连续屏幕帧按四阶段流水线（极速差分初筛 → 缓存锚点位移追踪 → 停稳尾帧补齐 →
//! 停稳原地懒加载刷新）递增接入 [`LongshotSession`]，支持滚动过快滑脱后的无损回滚自愈。

use super::canvas::SeamMargins;
use super::overlap::{
    self, CachedGrayFrame, OverlapEstimate, ScrollAxis, ScrollDirection, StaticBorderMeasure,
};
use super::{LongshotAppendOutcome, LongshotSession, LongshotSnapshot};
use crate::CaptureError;
use image::RgbaImage;
use std::sync::Arc;
use std::time::{Duration, Instant};

const STAGE1_MIN_CHANGED_RATIO: f32 = 0.003;
const STAGE1_MIN_BBOX_RATIO: f32 = 0.06;
const TAIL_SETTLE_DELAY: Duration = Duration::from_millis(120);
const MIN_TAIL_FLUSH_DISPLACEMENT: u32 = 8;
const LAZY_REFRESH_MIN_DELAY: Duration = Duration::from_millis(150);
const LAZY_REFRESH_MAX_DELAY: Duration = Duration::from_millis(1200);
const LAZY_REFRESH_MIN_CHANGED: f32 = 0.01;
const LAZY_REFRESH_MIN_GRADIENT_DELTA: f32 = 0.005;
const LAZY_REFRESH_MIN_STATIONARY_ROWS: f32 = 0.35;
const STATIC_EDGE_CONFIRM_STREAK: u8 = 3;
const MAX_RECOVERY_ANCHORS: usize = 6;

/// 流式长截图当前跟踪状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackingState {
    Active,
    TrackingLost,
    LimitReached,
}

/// 流式长截图处理单帧或定时检查后产生的事件。
#[derive(Debug, Clone)]
pub enum StreamEvent {
    Ignored,
    Pending {
        displacement: i32,
        direction: ScrollDirection,
    },
    Committed(LongshotAppendOutcome),
    Refreshed(LongshotSnapshot),
    Revisited(LongshotSnapshot),
    TrackingLost,
    Recovered(LongshotAppendOutcome),
    LimitReached,
}

#[derive(Default)]
struct AxisEdgeDetector {
    start_streak: u8,
    pending_start: u32,
    confirmed_start: u32,
    end_streak: u8,
    pending_end: u32,
    confirmed_end: u32,
}

impl AxisEdgeDetector {
    fn observe(&mut self, start_px: u32, end_px: u32) {
        update_edge_band(
            &mut self.start_streak,
            &mut self.pending_start,
            &mut self.confirmed_start,
            start_px,
        );
        update_edge_band(
            &mut self.end_streak,
            &mut self.pending_end,
            &mut self.confirmed_end,
            end_px,
        );
    }
}

fn update_edge_band(streak: &mut u8, pending: &mut u32, confirmed: &mut u32, measured: u32) {
    if measured >= 8 {
        *streak = streak.saturating_add(1);
        *pending = if *streak == 1 {
            measured
        } else {
            (*pending).min(measured)
        };
        if *streak >= STATIC_EDGE_CONFIRM_STREAK {
            *confirmed = *pending;
        }
    } else {
        *streak = 0;
        *pending = 0;
        *confirmed = 0;
    }
}

#[derive(Default)]
struct StaticEdgeDetector {
    vertical: AxisEdgeDetector,
    horizontal: AxisEdgeDetector,
}

#[derive(Clone)]
struct RecoveryAnchor {
    x: i64,
    y: i64,
    cached: Arc<CachedGrayFrame>,
}

/// 被动实时流式长截图跟踪器，封装 [`LongshotSession`] 及缓存锚点状态。
pub struct LongshotStreamTracker {
    session: LongshotSession,
    anchor_cached: Arc<CachedGrayFrame>,
    recovery_anchors: Vec<RecoveryAnchor>,
    last_observed: Arc<RgbaImage>,
    last_motion_at: Instant,
    last_commit_at: Instant,
    pending_tail: Option<(Arc<RgbaImage>, Arc<CachedGrayFrame>, OverlapEstimate)>,
    refreshed_in_place: bool,
    static_edges: StaticEdgeDetector,
    state: TrackingState,
}

impl LongshotStreamTracker {
    pub fn start(first_frame: RgbaImage, now: Instant) -> Result<Self, CaptureError> {
        let session = LongshotSession::start(first_frame)?;
        let anchor_cached = Arc::new(session.cached_current_frame()?);
        let last_observed = Arc::new(session.current_frame().clone());
        let recovery_anchors = vec![RecoveryAnchor {
            x: 0,
            y: 0,
            cached: Arc::clone(&anchor_cached),
        }];
        Ok(Self {
            session,
            anchor_cached,
            recovery_anchors,
            last_observed,
            last_motion_at: now,
            last_commit_at: now,
            pending_tail: None,
            refreshed_in_place: false,
            static_edges: StaticEdgeDetector::default(),
            state: TrackingState::Active,
        })
    }

    pub fn session(&self) -> &LongshotSession {
        &self.session
    }

    pub fn session_mut(&mut self) -> &mut LongshotSession {
        &mut self.session
    }

    pub fn state(&self) -> TrackingState {
        self.state
    }

    pub fn snapshot(&self) -> LongshotSnapshot {
        self.session.snapshot()
    }

    pub fn can_undo(&self) -> bool {
        self.session.can_undo()
    }

    /// 外部操作直接修改 `session` 后重建流跟踪锚点与有效恢复点池。
    pub fn sync_from_session(&mut self, now: Instant) -> Result<(), CaptureError> {
        let cached = Arc::new(self.session.cached_current_frame()?);
        self.anchor_cached = Arc::clone(&cached);
        self.last_observed = Arc::new(self.session.current_frame().clone());
        self.recovery_anchors
            .retain(|anchor| self.session.contains_frame_origin(anchor.x, anchor.y));
        let (vx, vy) = self.session.viewport_origin();
        self.record_anchor(vx, vy, cached);
        self.pending_tail.take();
        self.last_motion_at = now;
        self.last_commit_at = now;
        self.refreshed_in_place = false;
        if self.state == TrackingState::TrackingLost {
            self.state = TrackingState::Active;
        }
        Ok(())
    }

    pub fn undo(&mut self, now: Instant) -> Result<LongshotSnapshot, CaptureError> {
        let undone = Arc::new(self.session.current_frame().clone());
        let snapshot = self.session.undo()?;
        self.sync_from_session(now)?;
        self.last_observed = undone;
        Ok(snapshot)
    }

    fn record_anchor(&mut self, x: i64, y: i64, cached: Arc<CachedGrayFrame>) {
        if let Some(existing) = self
            .recovery_anchors
            .iter_mut()
            .find(|anchor| anchor.x == x && anchor.y == y)
        {
            existing.cached = cached;
            return;
        }
        self.recovery_anchors.push(RecoveryAnchor { x, y, cached });
        while self.recovery_anchors.len() > MAX_RECOVERY_ANCHORS {
            // 始终保留首帧 (0, 0) 作为回退锚点，淘汰最早的非首帧中间检查点。
            let remove_idx = if self.recovery_anchors[0].x == 0
                && self.recovery_anchors[0].y == 0
                && self.recovery_anchors.len() > 1
            {
                1
            } else {
                0
            };
            self.recovery_anchors.remove(remove_idx);
        }
    }

    /// 喂入最新捕获帧并执行四阶段+二维回退流式拼接决策。
    pub fn observe_frame(&mut self, incoming: RgbaImage, now: Instant) -> StreamEvent {
        if self.state == TrackingState::LimitReached {
            return StreamEvent::LimitReached;
        }
        if incoming.dimensions() != self.session.current_frame().dimensions()
            || overlap::validate_frame_nonempty_and_global(&incoming).is_err()
        {
            return StreamEvent::Ignored;
        }

        let incoming = Arc::new(incoming);
        // Stage 1: 极速变化初筛（过滤静止画面与闪烁光标/小圈加载动画）
        let observed_diff = overlap::quick_diff(&self.last_observed, &incoming);
        if observed_diff.changed_ratio < STAGE1_MIN_CHANGED_RATIO
            && observed_diff.bbox_area_ratio < STAGE1_MIN_BBOX_RATIO
        {
            return self.flush_settled(now);
        }
        self.last_observed = Arc::clone(&incoming);

        let Ok(incoming_cached) = CachedGrayFrame::from_arc(Arc::clone(&incoming)) else {
            return StreamEvent::Ignored;
        };
        let incoming_cached = Arc::new(incoming_cached);
        let fast_axis_shortcut = self.state == TrackingState::Active;

        let estimate = overlap::estimate_translation_1d_cached(
            &self.anchor_cached,
            &incoming_cached,
            self.session.preferred_axis(),
            fast_axis_shortcut,
        );
        self.handle_estimate(incoming, incoming_cached, estimate, now)
    }

    /// 立即提交挂起的小步尾帧（用于用户点击完成/导出时直接收敛，不等待静止防抖）。
    pub fn flush_pending(&mut self, now: Instant) -> StreamEvent {
        if self.state == TrackingState::LimitReached {
            return StreamEvent::Ignored;
        }
        let Some((tail_img, tail_cached, tail_estimate)) = self.pending_tail.take() else {
            return StreamEvent::Ignored;
        };
        if tail_estimate.displacement_rows < MIN_TAIL_FLUSH_DISPLACEMENT {
            return StreamEvent::Ignored;
        }
        let (vx, vy) = self.session.viewport_origin();
        self.commit_resolved_from(
            vx,
            vy,
            Arc::clone(&self.anchor_cached),
            tail_img,
            tail_cached,
            tail_estimate,
            now,
            false,
        )
    }

    /// 画面静止超过阈值时补提交积攒的小步尾帧，避免滑停丢失末尾半屏。
    pub fn flush_settled(&mut self, now: Instant) -> StreamEvent {
        if self.state == TrackingState::LimitReached
            || now.duration_since(self.last_motion_at) < TAIL_SETTLE_DELAY
        {
            return StreamEvent::Ignored;
        }
        self.flush_pending(now)
    }

    fn handle_estimate(
        &mut self,
        incoming: Arc<RgbaImage>,
        incoming_cached: Arc<CachedGrayFrame>,
        estimate: Result<OverlapEstimate, CaptureError>,
        now: Instant,
    ) -> StreamEvent {
        match estimate {
            Ok(mut estimate) => {
                if overlap::should_check_weak_1d_2d_upgrade(estimate) {
                    if let Ok(est2d) = overlap::estimate_translation_2d_cached(
                        &self.anchor_cached,
                        &incoming_cached,
                    ) {
                        if overlap::should_adopt_2d_upgrade(estimate, est2d) {
                            estimate = est2d;
                        }
                    }
                }
                self.last_motion_at = now;
                let recovering = self.state == TrackingState::TrackingLost;
                let axis_len = match estimate.direction.axis() {
                    ScrollAxis::Vertical => incoming.height(),
                    ScrollAxis::Horizontal => incoming.width(),
                };
                let commit_min = (axis_len / 5).clamp(16, 120).min((axis_len * 2) / 3);
                let has_diagonal = estimate.delta_x != 0 && estimate.delta_y != 0;
                if recovering || has_diagonal || estimate.displacement_rows >= commit_min {
                    self.pending_tail.take();
                    let (vx, vy) = self.session.viewport_origin();
                    return self.commit_resolved_from(
                        vx,
                        vy,
                        Arc::clone(&self.anchor_cached),
                        incoming,
                        incoming_cached,
                        estimate,
                        now,
                        recovering,
                    );
                }
                self.pending_tail = Some((incoming, incoming_cached, estimate));
                let displacement = match estimate.direction {
                    ScrollDirection::Down | ScrollDirection::Right => {
                        estimate.displacement_rows as i32
                    }
                    ScrollDirection::Up | ScrollDirection::Left => {
                        -(estimate.displacement_rows as i32)
                    }
                };
                StreamEvent::Pending {
                    displacement,
                    direction: estimate.direction,
                }
            }
            Err(CaptureError::LongshotEstimateNoExtension) => {
                if self.state == TrackingState::TrackingLost {
                    self.state = TrackingState::Active;
                    self.last_motion_at = now;
                    self.pending_tail.take();
                    return StreamEvent::Revisited(self.session.snapshot());
                }
                if let Some(event) = self.try_lazy_refresh(
                    Arc::clone(&incoming),
                    Arc::clone(&incoming_cached),
                    now,
                    true,
                ) {
                    self.pending_tail.take();
                    return event;
                }
                if overlap::quick_diff(self.session.current_frame(), &incoming).changed_ratio < 0.01
                {
                    self.pending_tail.take();
                }
                StreamEvent::Ignored
            }
            Err(
                err @ (CaptureError::LongshotEstimateLowSimilarity
                | CaptureError::LongshotEstimateDisplacementTooLarge
                | CaptureError::LongshotEstimateAmbiguous),
            ) => {
                // Stage 3.5：若上下文未移动而是骨架屏变高清图，优先原地刷新最新提交帧。
                if let Some(event) = self.try_lazy_refresh(
                    Arc::clone(&incoming),
                    Arc::clone(&incoming_cached),
                    now,
                    false,
                ) {
                    return event;
                }

                // 快滑跃出或转向触发前，若刚缓存了 pending_tail，先推进锚点再取消快捷键放开全四向+二维重试。
                if let Some((tail_img, tail_cached, tail_estimate)) = self.pending_tail.take() {
                    if tail_estimate.displacement_rows >= MIN_TAIL_FLUSH_DISPLACEMENT {
                        let (vx, vy) = self.session.viewport_origin();
                        let committed = self.commit_resolved_from(
                            vx,
                            vy,
                            Arc::clone(&self.anchor_cached),
                            tail_img,
                            tail_cached,
                            tail_estimate,
                            now,
                            false,
                        );
                        if !matches!(committed, StreamEvent::LimitReached) {
                            let retry = overlap::estimate_translation_1d_cached(
                                &self.anchor_cached,
                                &incoming_cached,
                                self.session.preferred_axis(),
                                false,
                            );
                            match retry {
                                Ok(next_estimate) => {
                                    return self.handle_estimate(
                                        incoming,
                                        incoming_cached,
                                        Ok(next_estimate),
                                        now,
                                    );
                                }
                                Err(
                                    CaptureError::LongshotEstimateLowSimilarity
                                    | CaptureError::LongshotEstimateAmbiguous,
                                ) => {
                                    if let Ok(est2d) = overlap::estimate_translation_2d_cached(
                                        &self.anchor_cached,
                                        &incoming_cached,
                                    ) {
                                        return self.handle_estimate(
                                            incoming,
                                            incoming_cached,
                                            Ok(est2d),
                                            now,
                                        );
                                    }
                                }
                                _ => {}
                            }
                            return committed;
                        }
                        return committed;
                    }
                }

                // C3：任意二维斜向滚动（含微小副轴漂移）粗到精搜索。
                if !matches!(err, CaptureError::LongshotEstimateDisplacementTooLarge) {
                    if let Ok(est2d) = overlap::estimate_translation_2d_cached(
                        &self.anchor_cached,
                        &incoming_cached,
                    ) {
                        return self.handle_estimate(incoming, incoming_cached, Ok(est2d), now);
                    }
                }

                // C4：从近期及首帧检查点中恢复跟踪（解决快速滚回原点或跨越失配）。
                if let Some(event) = self.try_recover_from_anchors(&incoming, &incoming_cached, now)
                {
                    return event;
                }

                self.last_motion_at = now;
                self.state = TrackingState::TrackingLost;
                StreamEvent::TrackingLost
            }
            Err(CaptureError::LongshotFrameLimit | CaptureError::LongshotResourceLimit) => {
                self.state = TrackingState::LimitReached;
                StreamEvent::LimitReached
            }
            Err(_) => StreamEvent::Ignored,
        }
    }

    fn try_recover_from_anchors(
        &mut self,
        incoming: &Arc<RgbaImage>,
        incoming_cached: &Arc<CachedGrayFrame>,
        now: Instant,
    ) -> Option<StreamEvent> {
        let current_origin = self.session.viewport_origin();
        let candidates: Vec<RecoveryAnchor> = self
            .recovery_anchors
            .iter()
            .filter(|anchor| (anchor.x, anchor.y) != current_origin)
            .cloned()
            .collect();
        for anchor in candidates.into_iter().rev() {
            match overlap::estimate_translation_1d_cached(
                &anchor.cached,
                incoming_cached,
                None,
                false,
            ) {
                Err(CaptureError::LongshotEstimateNoExtension) => {
                    if let Ok(snapshot) =
                        self.session
                            .revisit_at(anchor.x, anchor.y, Arc::clone(incoming))
                    {
                        self.anchor_cached = Arc::clone(incoming_cached);
                        self.last_motion_at = now;
                        self.state = TrackingState::Active;
                        self.pending_tail.take();
                        return Some(StreamEvent::Revisited(snapshot));
                    }
                }
                Ok(est) if est.score <= 0.025 && est.confidence >= 0.65 => {
                    return Some(self.commit_resolved_from(
                        anchor.x,
                        anchor.y,
                        anchor.cached,
                        Arc::clone(incoming),
                        Arc::clone(incoming_cached),
                        est,
                        now,
                        true,
                    ));
                }
                _ => {}
            }
        }
        None
    }

    fn try_lazy_refresh(
        &mut self,
        incoming: Arc<RgbaImage>,
        incoming_cached: Arc<CachedGrayFrame>,
        now: Instant,
        zero_displacement_confirmed: bool,
    ) -> Option<StreamEvent> {
        if self.refreshed_in_place
            || self.state != TrackingState::Active
            || self.session.committed_view().is_none()
        {
            return None;
        }
        let elapsed = now.duration_since(self.last_commit_at);
        if elapsed < LAZY_REFRESH_MIN_DELAY || elapsed > LAZY_REFRESH_MAX_DELAY {
            return None;
        }
        let anchor_diff = overlap::quick_diff(self.session.current_frame(), &incoming);
        if anchor_diff.changed_ratio < LAZY_REFRESH_MIN_CHANGED
            || anchor_diff.gradient_delta <= LAZY_REFRESH_MIN_GRADIENT_DELTA
        {
            return None;
        }
        if !zero_displacement_confirmed {
            let stationary_rows = overlap::zero_displacement_stationary_row_ratio(
                self.anchor_cached.vertical_view(),
                incoming_cached.vertical_view(),
            );
            let stationary_cols = match (
                self.anchor_cached.horizontal_view(),
                incoming_cached.horizontal_view(),
            ) {
                (Ok(prev_h), Ok(inc_h)) => {
                    overlap::zero_displacement_stationary_row_ratio(prev_h, inc_h)
                }
                _ => 1.0,
            };
            if stationary_rows < LAZY_REFRESH_MIN_STATIONARY_ROWS || stationary_cols < 0.15 {
                return None;
            }
        }
        let Ok(snapshot) = self.session.replace_last_commit(incoming) else {
            return None;
        };
        let (vx, vy) = self.session.viewport_origin();
        self.record_anchor(vx, vy, Arc::clone(&incoming_cached));
        self.anchor_cached = incoming_cached;
        self.refreshed_in_place = true;
        Some(StreamEvent::Refreshed(snapshot))
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_resolved_from(
        &mut self,
        anchor_x: i64,
        anchor_y: i64,
        anchor_cached: Arc<CachedGrayFrame>,
        incoming: Arc<RgbaImage>,
        incoming_cached: Arc<CachedGrayFrame>,
        estimate: OverlapEstimate,
        now: Instant,
        recovered: bool,
    ) -> StreamEvent {
        let overlap_half = usize::try_from(estimate.overlap_rows).unwrap_or(0) / 2;
        if estimate.delta_x == 0 && estimate.delta_y != 0 {
            let measure = overlap::measure_static_borders(
                anchor_cached.vertical_view(),
                incoming_cached.vertical_view(),
                overlap_half,
            );
            self.static_edges
                .vertical
                .observe(measure.top_rows, measure.bottom_rows);
        } else if estimate.delta_y == 0 && estimate.delta_x != 0 {
            let measure: StaticBorderMeasure =
                anchor_cached.measure_horizontal_static_borders(&incoming_cached, overlap_half);
            self.static_edges
                .horizontal
                .observe(measure.top_rows, measure.bottom_rows);
        }
        let margins = if estimate.delta_x == 0 || estimate.delta_y == 0 {
            SeamMargins {
                top: self.static_edges.vertical.confirmed_start,
                bottom: self.static_edges.vertical.confirmed_end,
                left: self.static_edges.horizontal.confirmed_start,
                right: self.static_edges.horizontal.confirmed_end,
            }
        } else {
            SeamMargins::default()
        };

        match self
            .session
            .append_resolved_from(anchor_x, anchor_y, incoming, estimate, margins)
        {
            Ok(outcome) => {
                self.anchor_cached = Arc::clone(&incoming_cached);
                self.last_motion_at = now;
                self.state = TrackingState::Active;
                if outcome.committed {
                    let (vx, vy) = self.session.viewport_origin();
                    self.record_anchor(vx, vy, incoming_cached);
                    self.last_commit_at = now;
                    self.refreshed_in_place = false;
                    if recovered {
                        StreamEvent::Recovered(outcome)
                    } else {
                        StreamEvent::Committed(outcome)
                    }
                } else {
                    StreamEvent::Revisited(outcome.snapshot)
                }
            }
            Err(CaptureError::LongshotFrameLimit | CaptureError::LongshotResourceLimit) => {
                self.state = TrackingState::LimitReached;
                StreamEvent::LimitReached
            }
            Err(_) => {
                self.state = TrackingState::TrackingLost;
                StreamEvent::TrackingLost
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{imageops, Rgba};

    fn row_encoded_page(width: u32, height: u32, header: u32, footer: u32) -> RgbaImage {
        let mut raw = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let b0 = ((y >> 8) & 0xff) as u8;
                let b1 = (y & 0xff) as u8;
                let mut mix = x.wrapping_mul(0x9e37_79b9) ^ y.wrapping_mul(0x85eb_ca6b);
                mix ^= mix >> 16;
                mix = mix.wrapping_mul(0x7feb_352d);
                mix ^= mix >> 15;
                raw.extend_from_slice(&[b0, b1, (mix & 0xff) as u8, 255]);
            }
        }
        let _ = (header, footer);
        RgbaImage::from_raw(width, height, raw).unwrap()
    }

    fn viewport_with_sticky(
        source: &RgbaImage,
        scroll_y: u32,
        height: u32,
        header: u32,
        footer: u32,
    ) -> RgbaImage {
        let width = source.width();
        RgbaImage::from_fn(width, height, |x, y| {
            if y < header {
                let txt = if (x + y) % 7 == 0 { 220 } else { 40 };
                Rgba([240, txt, 60, 255])
            } else if y >= height - footer {
                let txt = if (x + y) % 5 == 0 { 230 } else { 50 };
                Rgba([50, txt, 240, 255])
            } else {
                *source.get_pixel(x, scroll_y + y)
            }
        })
    }

    #[test]
    fn variable_speed_scroll_commits_lossless_rows_and_flushes_tail_without_ghosting() {
        let source = row_encoded_page(240, 2400, 24, 24);
        let t0 = Instant::now();
        let mut tracker =
            LongshotStreamTracker::start(viewport_with_sticky(&source, 0, 200, 24, 24), t0)
                .unwrap();

        // 模拟真实手动变速滚动（含多段小微动与停顿尾帧）
        let mut scroll_y = 0_u32;
        let steps = [12, 14, 16, 18, 48, 56, 60, 20, 64, 52, 48, 60, 18, 22];
        let mut now = t0;
        for step in steps {
            scroll_y += step;
            now += Duration::from_millis(40);
            let frame = viewport_with_sticky(&source, scroll_y, 200, 24, 24);
            let _ = tracker.observe_frame(frame, now);
        }
        // 再送一帧尾部短滚动并在 150ms 后由 flush_settled 自动补尾
        scroll_y += 24;
        now += Duration::from_millis(40);
        let tail = viewport_with_sticky(&source, scroll_y, 200, 24, 24);
        let ev = tracker.observe_frame(tail.clone(), now);
        assert!(matches!(ev, StreamEvent::Pending { .. }));
        now += Duration::from_millis(150);
        let flushed = tracker.flush_settled(now);
        assert!(matches!(flushed, StreamEvent::Committed(_)));

        let stitched = tracker.session().finish_pixels().unwrap();
        assert_eq!(stitched.dimensions(), (240, 200 + scroll_y));
        // 正文区逐行校验行号严格连续无漏行、无重复行、无顶底栏重影
        for y in 24..(stitched.height() - 24) {
            assert_eq!(
                stitched.get_pixel(100, y).0,
                source.get_pixel(100, y).0,
                "第 {y} 行像素或行号不连续"
            );
        }
        assert_eq!(tracker.state(), TrackingState::Active);
    }

    #[test]
    fn blinking_cursor_is_ignored_and_fast_jump_recovers_on_scroll_back() {
        let source = row_encoded_page(320, 1200, 0, 0);
        let t0 = Instant::now();
        let first = imageops::crop_imm(&source, 0, 0, 320, 240).to_image();
        let mut tracker = LongshotStreamTracker::start(first.clone(), t0).unwrap();

        // 闪烁光标（仅 4×16 改变）被 Stage 1 忽略
        let mut cursor = first.clone();
        for y in 30..46 {
            for x in 100..104 {
                cursor.put_pixel(x, y, Rgba([255, 255, 255, 255]));
            }
        }
        assert!(matches!(
            tracker.observe_frame(cursor, t0 + Duration::from_millis(50)),
            StreamEvent::Ignored
        ));

        // 快滑跳屏超过 2/3*H（220 > 160）触发 TrackingLost，但不销毁会话
        let too_fast = imageops::crop_imm(&source, 0, 220, 320, 240).to_image();
        assert!(matches!(
            tracker.observe_frame(too_fast, t0 + Duration::from_millis(100)),
            StreamEvent::TrackingLost
        ));
        assert_eq!(tracker.state(), TrackingState::TrackingLost);

        // 用户微回滚进入锚点重叠区，自动 Recovered 并无缝继续延伸
        let recover = imageops::crop_imm(&source, 0, 96, 320, 240).to_image();
        assert!(matches!(
            tracker.observe_frame(recover, t0 + Duration::from_millis(140)),
            StreamEvent::Recovered(_)
        ));
        assert_eq!(tracker.state(), TrackingState::Active);
        assert_eq!(tracker.snapshot().total_height, 336);
    }

    #[test]
    fn lazy_loaded_skeleton_refreshes_latest_commit_in_place() {
        let source = row_encoded_page(320, 800, 0, 0);
        let t0 = Instant::now();
        let first = imageops::crop_imm(&source, 0, 0, 320, 240).to_image();
        let mut tracker = LongshotStreamTracker::start(first, t0).unwrap();

        // 提交第 2 帧，其下部新滚入区（含底部边界附近）先呈灰色骨架屏
        let crisp = imageops::crop_imm(&source, 0, 80, 320, 240).to_image();
        let mut skeleton = crisp.clone();
        for y in 145..230 {
            for x in 40..280 {
                skeleton.put_pixel(x, y, Rgba([200, 200, 200, 255]));
            }
        }
        let commit_ev = tracker.observe_frame(skeleton, t0 + Duration::from_millis(50));
        assert!(
            matches!(commit_ev, StreamEvent::Committed(_)),
            "expected Committed, got {commit_ev:?}"
        );
        // 停顿 300ms 后懒加载完成，原地刷新最新关键帧像素
        let ev = tracker.observe_frame(crisp.clone(), t0 + Duration::from_millis(350));
        assert!(matches!(ev, StreamEvent::Refreshed(_)), "got {ev:?}");
        let stitched = tracker.session().finish_pixels().unwrap();
        assert_eq!(stitched.height(), 320);
        assert_eq!(stitched.get_pixel(150, 200).0, crisp.get_pixel(150, 120).0);
    }

    #[test]
    fn undo_does_not_recommit_unchanged_screen_frame() {
        let source = row_encoded_page(320, 600, 0, 0);
        let t0 = Instant::now();
        let first = imageops::crop_imm(&source, 0, 0, 320, 240).to_image();
        let mut tracker = LongshotStreamTracker::start(first, t0).unwrap();
        let second = imageops::crop_imm(&source, 0, 80, 320, 240).to_image();
        assert!(matches!(
            tracker.observe_frame(second.clone(), t0 + Duration::from_millis(50)),
            StreamEvent::Committed(_)
        ));
        assert_eq!(tracker.snapshot().frame_count, 2);

        let after_undo = tracker.undo(t0 + Duration::from_millis(100)).unwrap();
        assert_eq!(after_undo.frame_count, 1);
        assert_eq!(after_undo.total_height, 240);

        // 页面仍停在被撤销的画面时，被动采集不能立刻重拼回去
        let poll = tracker.observe_frame(second, t0 + Duration::from_millis(220));
        assert!(matches!(poll, StreamEvent::Ignored), "got {poll:?}");
        assert_eq!(tracker.snapshot().frame_count, 1);

        // 用户滑向新位置后立即恢复续拼
        let third = imageops::crop_imm(&source, 0, 120, 320, 240).to_image();
        let next = tracker.observe_frame(third, t0 + Duration::from_millis(320));
        assert!(matches!(next, StreamEvent::Committed(_)), "got {next:?}");
        assert_eq!(tracker.snapshot().frame_count, 2);
        assert_eq!(tracker.snapshot().total_height, 360);
    }

    fn textured_2d_page(width: u32, height: u32) -> RgbaImage {
        let mut raw = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let b0 = ((x >> 4) & 0xff) as u8;
                let b1 = ((y >> 4) & 0xff) as u8;
                let mut mix = x.wrapping_mul(0x9e37_79b9) ^ y.wrapping_mul(0x85eb_ca6b);
                mix ^= mix >> 16;
                mix = mix.wrapping_mul(0x7feb_352d);
                mix ^= mix >> 15;
                raw.extend_from_slice(&[b0, b1, (mix & 0xff) as u8, 255]);
            }
        }
        RgbaImage::from_raw(width, height, raw).unwrap()
    }

    #[test]
    fn horizontal_static_sidebar_and_scrollbar_are_clipped_without_wiping_vertical_edges() {
        let source = textured_2d_page(600, 600);
        let frame_with_4_bars = |ox: u32, oy: u32| -> RgbaImage {
            RgbaImage::from_fn(240, 200, |x, y| {
                if y < 12 {
                    let txt = if (x + y) % 7 == 0 { 220 } else { 40 };
                    Rgba([220, txt, 20, 255])
                } else if y >= 188 {
                    let txt = if (x + y) % 5 == 0 { 230 } else { 40 };
                    Rgba([20, txt, 220, 255])
                } else if x < 16 {
                    let t = ((x + y) % 5) as u8 * 40;
                    Rgba([230, t, 30, 255])
                } else if x >= 228 {
                    let t = ((x + y) % 4) as u8 * 50;
                    Rgba([180, t, 180, 255])
                } else {
                    *source.get_pixel(ox + x, oy + y)
                }
            })
        };

        let mut now = Instant::now();
        let mut tracker = LongshotStreamTracker::start(frame_with_4_bars(0, 0), now).unwrap();
        // 先纵向向下连续滚动 4 步，确认顶/底固定栏
        for sy in [60_u32, 120, 180, 240] {
            now += Duration::from_millis(40);
            assert!(matches!(
                tracker.observe_frame(frame_with_4_bars(0, sy), now),
                StreamEvent::Committed(_)
            ));
        }
        // 转右连续水平滚动 4 步，确认左/右固定栏（且不清空纵轴状态）
        for sx in [60_u32, 120, 180, 240] {
            now += Duration::from_millis(40);
            assert!(matches!(
                tracker.observe_frame(frame_with_4_bars(sx, 240), now),
                StreamEvent::Committed(_)
            ));
        }
        // 再次纵向向下，纵轴静态边缘仍生效
        now += Duration::from_millis(40);
        assert!(matches!(
            tracker.observe_frame(frame_with_4_bars(240, 300), now),
            StreamEvent::Committed(_)
        ));

        let stitched = tracker.session().finish_pixels().unwrap();
        assert_eq!(stitched.dimensions(), (480, 500));
        // 验证全部已被滚离覆盖的纵横与转角正文区与真值逐像素一致（零顶/底/左/右固定栏重影）
        for y in 16..428 {
            for x in 20..224 {
                assert_eq!(
                    stitched.get_pixel(x, y).0,
                    source.get_pixel(x, y).0,
                    "纵向区固定边栏重影或错位 @ ({x}, {y})"
                );
            }
        }
        for y in 256..428 {
            for x in 20..468 {
                assert_eq!(
                    stitched.get_pixel(x, y).0,
                    source.get_pixel(x, y).0,
                    "横向转角区固定边栏重影或错位 @ ({x}, {y})"
                );
            }
        }
        for y in 428..488 {
            for x in 256..468 {
                assert_eq!(
                    stitched.get_pixel(x, y).0,
                    source.get_pixel(x, y).0,
                    "右转后续向下正文区固定边栏重影或错位 @ ({x}, {y})"
                );
            }
        }
    }

    #[test]
    fn tracking_lost_recovers_on_exact_anchor_return_and_origin_flick() {
        let source = textured_2d_page(600, 900);
        let mut now = Instant::now();
        let origin_frame = imageops::crop_imm(&source, 160, 0, 320, 240).to_image();
        let mut tracker = LongshotStreamTracker::start(origin_frame.clone(), now).unwrap();

        for sy in [80_u32, 160] {
            now += Duration::from_millis(40);
            assert!(matches!(
                tracker.observe_frame(
                    imageops::crop_imm(&source, 160, sy, 320, 240).to_image(),
                    now,
                ),
                StreamEvent::Committed(_)
            ));
        }

        // 快滑跃出重叠区 -> TrackingLost
        now += Duration::from_millis(40);
        assert!(matches!(
            tracker.observe_frame(
                imageops::crop_imm(&source, 160, 500, 320, 240).to_image(),
                now,
            ),
            StreamEvent::TrackingLost
        ));

        // 直接切回当前活跃锚点 (160, 160) -> 立即恢复 Active
        now += Duration::from_millis(40);
        assert!(matches!(
            tracker.observe_frame(
                imageops::crop_imm(&source, 160, 160, 320, 240).to_image(),
                now,
            ),
            StreamEvent::Revisited(_)
        ));
        assert_eq!(tracker.state(), TrackingState::Active);

        // 再次失配，然后直接快速甩回首帧原点 (0, 0) -> 命中原点恢复锚点并立刻向左续拼
        now += Duration::from_millis(40);
        assert!(matches!(
            tracker.observe_frame(
                imageops::crop_imm(&source, 160, 520, 320, 240).to_image(),
                now,
            ),
            StreamEvent::TrackingLost
        ));
        now += Duration::from_millis(40);
        assert!(matches!(
            tracker.observe_frame(origin_frame, now),
            StreamEvent::Revisited(_)
        ));
        assert_eq!(tracker.state(), TrackingState::Active);

        now += Duration::from_millis(40);
        let left_frame = imageops::crop_imm(&source, 80, 0, 320, 240).to_image();
        let left_ev = tracker.observe_frame(left_frame, now);
        assert!(
            matches!(left_ev, StreamEvent::Committed(_)),
            "got {left_ev:?}"
        );
        assert_eq!(tracker.snapshot().width, 400);
        assert_eq!(tracker.snapshot().total_height, 400);
    }

    #[test]
    fn lazy_refresh_does_not_overwrite_last_commit_after_revisit() {
        let source = row_encoded_page(320, 600, 0, 0);
        let t0 = Instant::now();
        let mut skeleton_origin = imageops::crop_imm(&source, 0, 0, 320, 240).to_image();
        // 骨架屏区位于 y=15..65（高于第 2 帧 y=80 起重叠区），确保与第 2 帧顺利对齐提交
        for y in 15..65 {
            for x in 40..280 {
                skeleton_origin.put_pixel(x, y, Rgba([200, 200, 200, 255]));
            }
        }
        let mut tracker = LongshotStreamTracker::start(skeleton_origin.clone(), t0).unwrap();
        let second = imageops::crop_imm(&source, 0, 80, 320, 240).to_image();
        assert!(matches!(
            tracker.observe_frame(second.clone(), t0 + Duration::from_millis(50)),
            StreamEvent::Committed(_)
        ));
        // 回滚访问首帧位置，此时会话活跃视口位于 (0,0)，并非最新提交帧 (0,80)
        assert!(matches!(
            tracker.observe_frame(skeleton_origin, t0 + Duration::from_millis(120)),
            StreamEvent::Revisited(_)
        ));
        // 延迟后首帧位置的骨架屏变清晰图 -> 绝不能原地覆盖误写第 2 帧 (0,80)
        let crisp_origin = imageops::crop_imm(&source, 0, 0, 320, 240).to_image();
        let late_ev = tracker.observe_frame(crisp_origin, t0 + Duration::from_millis(350));
        assert!(!matches!(late_ev, StreamEvent::Refreshed(_)));
        let stitched = tracker.session().finish_pixels().unwrap();
        assert_eq!(
            stitched.get_pixel(150, 280).0,
            second.get_pixel(150, 200).0,
            "回访后怠加载刷新不得污染最新提交帧底部像素"
        );
    }

    fn coherent_2d_page(width: u32, height: u32) -> RgbaImage {
        let raw = RgbaImage::from_fn(width, height, |x, y| {
            let cx = x / 16;
            let cy = y / 16;
            let tint = ((cx.wrapping_mul(53) ^ cy.wrapping_mul(97)) % 140) as u8;
            let border = (x % 16 == 0) || (y % 16 == 0);
            let inner = ((x / 4 + cy * 7) % 5 == 0) && ((y / 4 + cx * 3) % 4 != 0);
            let r = if border {
                40
            } else if inner {
                235_u8.saturating_sub(tint)
            } else {
                80_u8.saturating_add(tint / 2)
            };
            let g = ((x / 8).wrapping_mul(31) ^ (y / 8).wrapping_mul(17)) as u8;
            let b = ((cx * 41 + cy * 73) & 0xff) as u8;
            Rgba([r, g, b, 255])
        });
        imageops::blur(&raw, 0.8)
    }

    #[test]
    fn free_2d_diagonal_panning_and_immediate_flush_pending() {
        let source = coherent_2d_page(600, 600);
        let t0 = Instant::now();
        let first = imageops::crop_imm(&source, 40, 40, 200, 160).to_image();
        let mut tracker = LongshotStreamTracker::start(first, t0).unwrap();

        let diag = imageops::crop_imm(&source, 64, 52, 200, 160).to_image();
        let diag_ev = tracker.observe_frame(diag, t0 + Duration::from_millis(30));
        assert!(
            matches!(diag_ev, StreamEvent::Committed(_)),
            "got {diag_ev:?}"
        );
        assert_eq!(tracker.snapshot().width, 224);
        assert_eq!(tracker.snapshot().total_height, 172);

        // 小步短滚 (< commit_min) 后立即触发 flush_pending（仅隔 10ms < 120ms 防抖）仍应立即落盘
        let tiny_tail = imageops::crop_imm(&source, 64, 66, 200, 160).to_image();
        let pending_ev = tracker.observe_frame(tiny_tail, t0 + Duration::from_millis(60));
        assert!(matches!(pending_ev, StreamEvent::Pending { .. }));
        let flushed = tracker.flush_pending(t0 + Duration::from_millis(70));
        assert!(matches!(flushed, StreamEvent::Committed(_)));
        assert_eq!(tracker.snapshot().total_height, 186);
    }

    #[test]
    fn vertical_then_pause_then_small_horizontal_steps_commit_without_lazy_swallow() {
        // 真实宽屏界面仿真：220px 固定左栏 + 48px 固定顶栏 + 稀疏文本与大量纯白留白
        let canvas = RgbaImage::from_fn(1500, 1100, |x, y| {
            let line = y / 22;
            let ry = y % 22;
            let len = 360 + (line.wrapping_mul(131) % 780);
            if !(6..=15).contains(&ry) || x >= len {
                return Rgba([255, 255, 255, 255]);
            }
            let hash = (x / 5).wrapping_mul(41) ^ line.wrapping_mul(67) ^ (y * 19);
            if hash % 5 != 0 && (x % 3 != 0) {
                Rgba([35, 42, 52, 255])
            } else {
                Rgba([255, 255, 255, 255])
            }
        });
        let render_ui = |scroll_x: u32, scroll_y: u32| -> RgbaImage {
            RgbaImage::from_fn(1100, 560, |x, y| {
                if y < 48 {
                    let ink = (16..=30).contains(&y) && (x % 11 < 6);
                    Rgba(if ink {
                        [50, 55, 65, 255]
                    } else {
                        [242, 245, 248, 255]
                    })
                } else if x < 220 {
                    let ink =
                        (8..=18).contains(&(y % 28)) && (20..=140).contains(&x) && (x % 5 != 0);
                    Rgba(if ink {
                        [65, 70, 80, 255]
                    } else {
                        [246, 247, 249, 255]
                    })
                } else {
                    *canvas.get_pixel(scroll_x + (x - 220), scroll_y + (y - 48))
                }
            })
        };

        let mut now = Instant::now();
        let mut tracker = LongshotStreamTracker::start(render_ui(0, 0), now).unwrap();

        // 1. 先纵向下滑两步（提交后进入 LAZY_REFRESH 延迟窗口）
        for sy in [140_u32, 280] {
            now += Duration::from_millis(50);
            assert!(matches!(
                tracker.observe_frame(render_ui(0, sy), now),
                StreamEvent::Committed(_)
            ));
        }
        assert_eq!(tracker.snapshot().total_height, 840);
        assert_eq!(tracker.snapshot().width, 1100);

        // 2. 停顿 300ms（正好落在 try_lazy_refresh 150..1200ms 窗口内）后开始小步右滚 60px (< commit_min=120)
        now += Duration::from_millis(300);
        let h_step1 = tracker.observe_frame(render_ui(60, 280), now);
        assert!(
            matches!(
                h_step1,
                StreamEvent::Pending {
                    direction: ScrollDirection::Right,
                    ..
                }
            ),
            "停顿后 60px 横滚不应被 lazy_refresh 吞噬或误判为 dy=0，实际为 {h_step1:?}"
        );

        // 3. 再右滚 60px（相对锚点共 +120px，恰好命中 120px 封顶阈值立即提交）
        now += Duration::from_millis(50);
        let h_step2 = tracker.observe_frame(render_ui(120, 280), now);
        assert!(
            matches!(h_step2, StreamEvent::Committed(_)),
            "1100px 宽选区累计移动 120px 应立即提交扩展宽度，实际为 {h_step2:?}"
        );
        assert_eq!(tracker.snapshot().width, 1220);

        // 4. 再右滚 50px 后静止 150ms 自动补尾提交
        now += Duration::from_millis(50);
        let h_step3 = tracker.observe_frame(render_ui(170, 280), now);
        assert!(matches!(
            h_step3,
            StreamEvent::Pending {
                direction: ScrollDirection::Right,
                ..
            }
        ));
        now += Duration::from_millis(150);
        let tail = tracker.flush_settled(now);
        assert!(matches!(tail, StreamEvent::Committed(_)));
        assert_eq!(tracker.snapshot().width, 1270);

        // 5. 大幅向左回滚回到横滚起点，再验证小步回退停稳回访（不误扩展也不丢失偏移）
        now += Duration::from_millis(50);
        let revisit = tracker.observe_frame(render_ui(50, 280), now);
        assert!(
            matches!(revisit, StreamEvent::Revisited(_)),
            "got {revisit:?}"
        );

        now += Duration::from_millis(50);
        let revisit_zero = tracker.observe_frame(render_ui(0, 280), now);
        assert!(
            matches!(
                revisit_zero,
                StreamEvent::Pending {
                    displacement: -50,
                    direction: ScrollDirection::Left
                }
            ),
            "got {revisit_zero:?}"
        );
        now += Duration::from_millis(150);
        let zero_flushed = tracker.flush_settled(now);
        assert!(
            matches!(zero_flushed, StreamEvent::Revisited(_)),
            "got {zero_flushed:?}"
        );
        assert_eq!(tracker.snapshot().width, 1270);
    }
}
