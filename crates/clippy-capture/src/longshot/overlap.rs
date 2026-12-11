//! 相邻长截图帧的快速变化初筛、灰度/固定边栏工具与配准入口。

use super::registration::{self, LumaPlane};
pub use super::registration::{OverlapEstimate, ScrollAxis, ScrollDirection};
use super::{validate_dimensions, CaptureError};
use image::RgbaImage;
use std::sync::{Arc, OnceLock};

const MAX_MATCH_WIDTH: usize = 512;
const MAX_ESTIMATE_HEIGHT: u32 = registration::MAX_ESTIMATE_HEIGHT;
const MIN_WIDTH: u32 = registration::MIN_WIDTH;
const MIN_HEIGHT: u32 = registration::MIN_HEIGHT;
const FINE_ROWS: usize = 48;
const WEAK_1D_UPGRADE_MIN_SCORE: f32 = 0.028;
const WEAK_1D_UPGRADE_MAX_CONFIDENCE: f32 = 0.75;
const QUICK_DIFF_COLUMNS: usize = 64;
const QUICK_DIFF_ROWS: usize = 48;
const QUICK_DIFF_PIXEL_THRESHOLD: u8 = 8;

#[cfg(test)]
const COARSE_COLUMNS: usize = 12;
#[cfg(test)]
const COARSE_ROWS: usize = 24;
#[cfg(test)]
const FINE_COLUMNS: usize = 96;
#[cfg(test)]
const TEXTURE_COLUMNS: usize = 96;
#[cfg(test)]
const TEXTURE_ROWS: usize = 64;
#[cfg(test)]
const MAX_FINE_CANDIDATES: usize = 64;
#[cfg(test)]
const COARSE_SEED_COUNT: usize = 48;
#[cfg(test)]
const NMS_EXCLUSION_RADIUS: usize = 3;
#[cfg(test)]
const COLUMN_BANDS: usize = 16;
#[cfg(test)]
const MIN_ACTIVE_BANDS: usize = 4;

#[cfg(test)]
#[derive(Clone, Copy)]
struct OverlapConfig {
    texture_threshold: f64,
    luma_threshold: f64,
    gradient_threshold: f64,
    ambiguity_margin: f64,
    retained_row_ratio: f64,
}

#[cfg(test)]
impl Default for OverlapConfig {
    fn default() -> Self {
        Self {
            texture_threshold: 4.0 / 255.0,
            luma_threshold: 18.0 / 255.0,
            gradient_threshold: 24.0 / 255.0,
            ambiguity_margin: 0.08,
            retained_row_ratio: 0.8,
        }
    }
}

/// 稀疏采样比对两帧亮度与局部纹理变化，用于静止过滤与懒加载原地刷新判断。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuickDiff {
    pub changed_ratio: f32,
    pub bbox_area_ratio: f32,
    pub gradient_delta: f32,
}

/// 连续滚动中检测到的固定页头/页尾行数。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct StaticBorderMeasure {
    pub top_rows: u32,
    pub bottom_rows: u32,
}

/// 复用单帧灰度平面与固定边栏检测视图的缓存容器，按需惰性构造旋转灰度视图。
pub(super) struct CachedGrayFrame {
    source: Arc<RgbaImage>,
    luma: OnceLock<Result<LumaPlane, CaptureError>>,
    vertical: GrayView,
    horizontal: OnceLock<Result<GrayView, CaptureError>>,
}

impl CachedGrayFrame {
    pub(super) fn from_arc(source: Arc<RgbaImage>) -> Result<Self, CaptureError> {
        validate_frame_nonempty_and_global(&source)?;
        validate_estimator_dimensions(&source)?;
        let vertical = GrayView::from_rgba(&source, false)?;
        let luma = LumaPlane::from_rgba(&source);
        let luma_cell = OnceLock::new();
        let _ = luma_cell.set(luma);
        Ok(Self {
            source,
            luma: luma_cell,
            vertical,
            horizontal: OnceLock::new(),
        })
    }

    pub(super) fn vertical_view(&self) -> &GrayView {
        &self.vertical
    }

    pub(super) fn horizontal_view(&self) -> Result<&GrayView, CaptureError> {
        if self.source.height() < MIN_WIDTH || self.source.width() < MIN_HEIGHT {
            return Err(CaptureError::LongshotEstimateTooSmall);
        }
        if self.source.width() > MAX_ESTIMATE_HEIGHT {
            return Err(CaptureError::LongshotResourceLimit);
        }
        self.horizontal
            .get_or_init(|| GrayView::from_rgba(&self.source, true))
            .as_ref()
            .map_err(clone_capture_error)
    }

    fn luma_plane(&self) -> Result<&LumaPlane, CaptureError> {
        self.luma
            .get_or_init(|| LumaPlane::from_rgba(&self.source))
            .as_ref()
            .map_err(clone_capture_error)
    }

    /// 测量同坐标下左/右固定边缘列数，供水平滚动接缝避让固定侧边栏与右侧滚动条。
    pub(super) fn measure_horizontal_static_borders(
        &self,
        incoming: &CachedGrayFrame,
        max_margin_cols: usize,
    ) -> StaticBorderMeasure {
        let Ok(prev_h) = self.horizontal_view() else {
            return StaticBorderMeasure::default();
        };
        let Ok(inc_h) = incoming.horizontal_view() else {
            return StaticBorderMeasure::default();
        };
        measure_static_borders(prev_h, inc_h, max_margin_cols)
    }
}

fn clone_capture_error(error: &CaptureError) -> CaptureError {
    match error {
        CaptureError::LongshotFrameEmpty => CaptureError::LongshotFrameEmpty,
        CaptureError::LongshotEstimateSizeMismatch => CaptureError::LongshotEstimateSizeMismatch,
        CaptureError::LongshotEstimateTooSmall => CaptureError::LongshotEstimateTooSmall,
        CaptureError::LongshotEstimateLowTexture => CaptureError::LongshotEstimateLowTexture,
        CaptureError::LongshotEstimateLowSimilarity => CaptureError::LongshotEstimateLowSimilarity,
        CaptureError::LongshotEstimateNoExtension => CaptureError::LongshotEstimateNoExtension,
        CaptureError::LongshotEstimateAmbiguous => CaptureError::LongshotEstimateAmbiguous,
        CaptureError::LongshotEstimateDisplacementTooLarge => {
            CaptureError::LongshotEstimateDisplacementTooLarge
        }
        CaptureError::LongshotEstimateUnexpectedDirection => {
            CaptureError::LongshotEstimateUnexpectedDirection
        }
        CaptureError::LongshotResourceLimit => CaptureError::LongshotResourceLimit,
        CaptureError::LongshotAllocationFailed => CaptureError::LongshotAllocationFailed,
        _ => CaptureError::LongshotResourceLimit,
    }
}

/// 稀疏采样比对两帧亮度与局部纹理变化，用于静止过滤与懒加载原地刷新判断。
pub fn quick_diff(previous: &RgbaImage, incoming: &RgbaImage) -> QuickDiff {
    if previous.is_empty() || incoming.is_empty() || previous.dimensions() != incoming.dimensions()
    {
        return QuickDiff {
            changed_ratio: 1.0,
            bbox_area_ratio: 1.0,
            gradient_delta: 0.0,
        };
    }
    let width = previous.width() as usize;
    let height = previous.height() as usize;
    let cols = width.min(QUICK_DIFF_COLUMNS);
    let rows = height.min(QUICK_DIFF_ROWS);
    let total = rows * cols;
    if total == 0 {
        return QuickDiff {
            changed_ratio: 0.0,
            bbox_area_ratio: 0.0,
            gradient_delta: 0.0,
        };
    }
    let prev_raw = previous.as_raw();
    let inc_raw = incoming.as_raw();
    let mut changed = 0_usize;
    let mut min_c = cols;
    let mut max_c = 0_usize;
    let mut min_r = rows;
    let mut max_r = 0_usize;
    let mut prev_grad = 0_i64;
    let mut inc_grad = 0_i64;

    for r in 0..rows {
        let y = sample_position(r, rows, height);
        let next_y = (y + 1).min(height - 1);
        for c in 0..cols {
            let x = sample_position(c, cols, width);
            let next_x = (x + 1).min(width - 1);
            let pl = rgba_luma_at(prev_raw, width, x, y);
            let il = rgba_luma_at(inc_raw, width, x, y);
            if pl.abs_diff(il) >= QUICK_DIFF_PIXEL_THRESHOLD {
                changed += 1;
                min_c = min_c.min(c);
                max_c = max_c.max(c);
                min_r = min_r.min(r);
                max_r = max_r.max(r);
            }
            let pl_r = rgba_luma_at(prev_raw, width, next_x, y);
            let pl_d = rgba_luma_at(prev_raw, width, x, next_y);
            let il_r = rgba_luma_at(inc_raw, width, next_x, y);
            let il_d = rgba_luma_at(inc_raw, width, x, next_y);
            prev_grad += i64::from(pl.abs_diff(pl_r)) + i64::from(pl.abs_diff(pl_d));
            inc_grad += i64::from(il.abs_diff(il_r)) + i64::from(il.abs_diff(il_d));
        }
    }

    let bbox_area_ratio = if changed == 0 {
        0.0
    } else {
        ((max_c - min_c + 1) * (max_r - min_r + 1)) as f32 / total as f32
    };
    QuickDiff {
        changed_ratio: changed as f32 / total as f32,
        bbox_area_ratio,
        gradient_delta: (inc_grad - prev_grad) as f32 / (total as f32 * 510.0),
    }
}

#[inline]
fn rgba_luma_at(raw: &[u8], width: usize, x: usize, y: usize) -> u8 {
    let offset = (y * width + x) * 4;
    let value = (u16::from(raw[offset]) * 77
        + u16::from(raw[offset + 1]) * 150
        + u16::from(raw[offset + 2]) * 29
        + 128)
        >> 8;
    value as u8
}

/// 衡量同坐标下顶/底固定边缘行数，并排除纯白空边距以避免误判。
pub(super) fn measure_static_borders(
    previous: &GrayView,
    incoming: &GrayView,
    max_margin_rows: usize,
) -> StaticBorderMeasure {
    if previous.width != incoming.width || previous.height != incoming.height {
        return StaticBorderMeasure::default();
    }
    let limit = max_margin_rows.min(previous.height / 4);
    StaticBorderMeasure {
        top_rows: static_edge_rows(previous, incoming, true, limit),
        bottom_rows: static_edge_rows(previous, incoming, false, limit),
    }
}

/// 统计零位移下上下文保持静止的行比例，用于区分“原地懒加载刷新”与“整屏大幅滚动”。
pub(super) fn zero_displacement_stationary_row_ratio(
    previous: &GrayView,
    incoming: &GrayView,
) -> f32 {
    if previous.width != incoming.width
        || previous.height != incoming.height
        || previous.height == 0
    {
        return 0.0;
    }
    let rows = previous.height.min(FINE_ROWS);
    let cols = previous.width.min(32);
    if rows == 0 || cols == 0 {
        return 0.0;
    }
    let mut stationary = 0_usize;
    for r in 0..rows {
        let y = sample_position(r, rows, previous.height);
        let row_start = y * previous.width;
        let mut diff_sum = 0_u64;
        for c in 0..cols {
            let x = sample_position(c, cols, previous.width);
            diff_sum +=
                u64::from(previous.luma[row_start + x].abs_diff(incoming.luma[row_start + x]));
        }
        if (diff_sum as f64) / (cols as f64) < 4.0 {
            stationary += 1;
        }
    }
    stationary as f32 / rows as f32
}

fn static_edge_rows(previous: &GrayView, incoming: &GrayView, from_top: bool, limit: usize) -> u32 {
    if limit < 8 || previous.width < 2 {
        return 0;
    }
    let cols = previous.width.min(32);
    let mut static_rows = 0_usize;
    let mut grad_sum = 0_u64;
    let mut grad_count = 0_u64;

    for step in 0..limit {
        let y = if from_top {
            step
        } else {
            previous.height - 1 - step
        };
        let row_start = y * previous.width;
        let mut row_diff = 0_u64;
        for c in 0..cols {
            let x = sample_position(c, cols, previous.width);
            let next_x = (x + 1).min(previous.width - 1);
            let p = previous.luma[row_start + x];
            let i = incoming.luma[row_start + x];
            row_diff += u64::from(p.abs_diff(i));
            grad_sum += u64::from(p.abs_diff(previous.luma[row_start + next_x]));
            grad_count += 1;
        }
        if (row_diff as f64) / (cols as f64) >= 3.0 {
            break;
        }
        static_rows += 1;
    }

    if static_rows < 8 || grad_count == 0 {
        return 0;
    }
    let mean_grad = (grad_sum as f64) / (grad_count as f64);
    if mean_grad < 2.5 {
        // 要求静止带具备文字/分割线结构纹理，防止纯白聊天留白被误裁。
        return 0;
    }
    u32::try_from(static_rows).unwrap_or(0)
}

/// 复用一维四向与二维相位相关+掩码精排回退，检查上、下、左、右及任意二维偏移。
///
/// `preferred_axis` 只在两个候选质量接近时提供滞回，不会覆盖明显更好的另一主轴。
pub(super) fn estimate_translation(
    previous: &RgbaImage,
    incoming: &RgbaImage,
    preferred_axis: Option<ScrollAxis>,
) -> Result<OverlapEstimate, CaptureError> {
    validate_input(previous, incoming)?;
    let prev_plane = LumaPlane::from_rgba(previous)?;
    let inc_plane = LumaPlane::from_rgba(incoming)?;
    estimate_planes_with_2d_fallback(&prev_plane, &inc_plane, preferred_axis)
}

/// 利用缓存灰度平面的四向一维位移估计（基于 Diff ROI + 1D 梯度投影 ZNCC + 掩码精排）。
pub(super) fn estimate_translation_1d_cached(
    previous: &CachedGrayFrame,
    incoming: &CachedGrayFrame,
    preferred_axis: Option<ScrollAxis>,
    _fast_axis_shortcut: bool,
) -> Result<OverlapEstimate, CaptureError> {
    if previous.source.dimensions() != incoming.source.dimensions() {
        return Err(CaptureError::LongshotEstimateSizeMismatch);
    }
    let prev_plane = previous.luma_plane()?;
    let inc_plane = incoming.luma_plane()?;
    registration::estimate_1d(prev_plane, inc_plane, preferred_axis)
}

/// 利用缓存灰度平面执行二维全向平移估计（基于 Diff ROI + 2D 相位相关 + 掩码精排）。
pub(super) fn estimate_translation_2d_cached(
    previous: &CachedGrayFrame,
    incoming: &CachedGrayFrame,
) -> Result<OverlapEstimate, CaptureError> {
    if previous.source.dimensions() != incoming.source.dimensions() {
        return Err(CaptureError::LongshotEstimateSizeMismatch);
    }
    let prev_plane = previous.luma_plane()?;
    let inc_plane = incoming.luma_plane()?;
    registration::estimate_2d(prev_plane, inc_plane)
}

/// 缓存版完整四向+二维回退估计，保持与 `estimate_translation` 完全一致的判定语义。
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn estimate_translation_cached(
    previous: &CachedGrayFrame,
    incoming: &CachedGrayFrame,
    preferred_axis: Option<ScrollAxis>,
    _fast_axis_shortcut: bool,
) -> Result<OverlapEstimate, CaptureError> {
    if previous.source.dimensions() != incoming.source.dimensions() {
        return Err(CaptureError::LongshotEstimateSizeMismatch);
    }
    let prev_plane = previous.luma_plane()?;
    let inc_plane = incoming.luma_plane()?;
    estimate_planes_with_2d_fallback(prev_plane, inc_plane, preferred_axis)
}

fn estimate_planes_with_2d_fallback(
    previous: &LumaPlane,
    incoming: &LumaPlane,
    preferred_axis: Option<ScrollAxis>,
) -> Result<OverlapEstimate, CaptureError> {
    match registration::estimate_1d(previous, incoming, preferred_axis) {
        Ok(refined) => {
            if should_check_weak_1d_2d_upgrade(refined) {
                if let Ok(cand2d) = registration::estimate_2d(previous, incoming) {
                    if should_adopt_2d_upgrade(refined, cand2d) {
                        return Ok(cand2d);
                    }
                }
            }
            Ok(refined)
        }
        Err(
            err @ (CaptureError::LongshotEstimateLowSimilarity
            | CaptureError::LongshotEstimateAmbiguous),
        ) => preserve_ambiguity_on_2d_fallback(err, registration::estimate_2d(previous, incoming)),
        Err(other) => Err(other),
    }
}

pub(super) fn should_check_weak_1d_2d_upgrade(est1d: OverlapEstimate) -> bool {
    est1d.score > WEAK_1D_UPGRADE_MIN_SCORE && est1d.confidence < WEAK_1D_UPGRADE_MAX_CONFIDENCE
}

pub(super) fn should_adopt_2d_upgrade(est1d: OverlapEstimate, est2d: OverlapEstimate) -> bool {
    est2d.score < est1d.score * 0.5 && (est1d.score - est2d.score) > 0.015
}

fn preserve_ambiguity_on_2d_fallback(
    first_err: CaptureError,
    fallback: Result<OverlapEstimate, CaptureError>,
) -> Result<OverlapEstimate, CaptureError> {
    match (first_err, fallback) {
        (
            CaptureError::LongshotEstimateAmbiguous,
            Err(CaptureError::LongshotEstimateLowSimilarity),
        ) => Err(CaptureError::LongshotEstimateAmbiguous),
        (_, other) => other,
    }
}

#[derive(Clone)]
pub(super) struct GrayView {
    width: usize,
    height: usize,
    luma: Vec<u8>,
}

#[cfg(test)]
#[derive(Clone, Copy)]
struct CoarseCandidate {
    displacement: usize,
    score: f64,
}

#[cfg(test)]
#[derive(Clone, Copy)]
struct FineCandidate {
    displacement: usize,
    luma_mae: f64,
    gradient_mae: f64,
    score: f64,
    sampled_rows: usize,
}

#[cfg(test)]
#[derive(Clone, Copy)]
struct RowScore {
    row: usize,
    luma_sum: u64,
    gradient_sum: u64,
    sample_count: usize,
    score: f64,
}

/// 估计 `previous` 与向下滚动后的 `incoming` 之间的垂直位移。
#[cfg(test)]
pub(super) fn estimate_vertical_overlap(
    previous: &RgbaImage,
    incoming: &RgbaImage,
) -> Result<OverlapEstimate, CaptureError> {
    validate_input(previous, incoming)?;
    let previous = GrayView::from_rgba(previous, false)?;
    let incoming = GrayView::from_rgba(incoming, false)?;
    let previous_texture = previous.texture()?;
    let incoming_texture = incoming.texture()?;
    estimate_gray_vertical_overlap(&previous, previous_texture, &incoming, incoming_texture)
}

#[cfg(test)]
fn estimate_gray_vertical_overlap(
    previous: &GrayView,
    previous_texture: f64,
    incoming: &GrayView,
    incoming_texture: f64,
) -> Result<OverlapEstimate, CaptureError> {
    let config = OverlapConfig::default();
    let min_texture = previous_texture.min(incoming_texture);
    if min_texture < config.texture_threshold {
        return Err(CaptureError::LongshotEstimateLowTexture);
    }

    let (coarse_cols, fine_cols) = active_column_grids(previous, incoming);
    let height = previous.height;
    let min_evidence_rows = min_evidence_rows(height);
    let max_displacement = height - min_evidence_rows;
    let mut candidates = Vec::new();
    candidates
        .try_reserve_exact(max_displacement + 1)
        .map_err(|_| CaptureError::LongshotAllocationFailed)?;
    for displacement in 0..=max_displacement {
        candidates.push(CoarseCandidate {
            displacement,
            score: coarse_score(previous, incoming, displacement, &coarse_cols),
        });
    }
    candidates.sort_unstable_by(|left, right| {
        left.score
            .total_cmp(&right.score)
            .then_with(|| left.displacement.cmp(&right.displacement))
    });

    // 在 Top 粗选候选基础上补充 ±1/±2 邻域以消除高屏降采样步幅抖动，总数仍受 MAX_FINE_CANDIDATES 约束。
    let mut fine_displacements = Vec::with_capacity(MAX_FINE_CANDIDATES);
    for candidate in candidates.iter().take(COARSE_SEED_COUNT) {
        if fine_displacements.len() >= MAX_FINE_CANDIDATES {
            break;
        }
        if !fine_displacements.contains(&candidate.displacement) {
            fine_displacements.push(candidate.displacement);
        }
    }
    for candidate in candidates.iter().take(4) {
        for offset in [-2_isize, -1, 1, 2] {
            if fine_displacements.len() >= MAX_FINE_CANDIDATES {
                break;
            }
            if let Ok(neighbor) = usize::try_from(candidate.displacement as isize + offset) {
                if neighbor <= max_displacement && !fine_displacements.contains(&neighbor) {
                    fine_displacements.push(neighbor);
                }
            }
        }
    }

    let mut fine_candidates = Vec::new();
    fine_candidates
        .try_reserve_exact(fine_displacements.len())
        .map_err(|_| CaptureError::LongshotAllocationFailed)?;
    for displacement in fine_displacements {
        fine_candidates.push(fine_score(
            previous,
            incoming,
            displacement,
            &fine_cols,
            config,
        )?);
    }
    fine_candidates.sort_unstable_by(|left, right| {
        left.score
            .total_cmp(&right.score)
            .then_with(|| left.displacement.cmp(&right.displacement))
    });
    let best = fine_candidates
        .first()
        .copied()
        .ok_or(CaptureError::LongshotEstimateLowSimilarity)?;
    if best.luma_mae > config.luma_threshold || best.gradient_mae > config.gradient_threshold {
        return Err(CaptureError::LongshotEstimateLowSimilarity);
    }

    // 邻域非极大值抑制（|d - best| > 3），避免抗锯齿与分数缩放下的邻近像素波谷误报歧义。
    let second = fine_candidates
        .iter()
        .copied()
        .find(|candidate| candidate.displacement.abs_diff(best.displacement) > NMS_EXCLUSION_RADIUS)
        .ok_or(CaptureError::LongshotEstimateAmbiguous)?;
    let margin = (second.score - best.score) / second.score.max(1e-12);
    if margin < config.ambiguity_margin {
        return Err(CaptureError::LongshotEstimateAmbiguous);
    }

    if best.displacement == 0 {
        return Err(CaptureError::LongshotEstimateNoExtension);
    }
    let allowed_displacement = (height * 2) / 3;
    if best.displacement > allowed_displacement {
        return Err(CaptureError::LongshotEstimateDisplacementTooLarge);
    }

    let absolute_quality = 1.0
        - (best.luma_mae / config.luma_threshold)
            .max(best.gradient_mae / config.gradient_threshold);
    let margin_quality = clamp_unit(margin / config.ambiguity_margin);
    let texture_quality = clamp_unit(min_texture / (32.0 / 255.0));
    let confidence =
        clamp_unit(0.5 * absolute_quality + 0.3 * margin_quality + 0.2 * texture_quality);
    let score = clamp_unit(0.7 * best.luma_mae + 0.3 * best.gradient_mae);
    Ok(OverlapEstimate {
        overlap_rows: u32::try_from(height - best.displacement)
            .map_err(|_| CaptureError::LongshotResourceLimit)?,
        displacement_rows: u32::try_from(best.displacement)
            .map_err(|_| CaptureError::LongshotResourceLimit)?,
        score: score as f32,
        confidence: confidence as f32,
        sampled_width: u32::try_from(previous.width)
            .map_err(|_| CaptureError::LongshotResourceLimit)?,
        sampled_rows: u32::try_from(best.sampled_rows)
            .map_err(|_| CaptureError::LongshotResourceLimit)?,
        delta_x: 0,
        delta_y: i32::try_from(best.displacement)
            .map_err(|_| CaptureError::LongshotResourceLimit)?,
        direction: ScrollDirection::Down,
    })
}

/// 基于 16 纵带同坐标差异能量识别并降权固定侧边栏、右侧滚动条与静态留白。
#[cfg(test)]
fn active_column_grids(previous: &GrayView, incoming: &GrayView) -> (Vec<usize>, Vec<usize>) {
    let width = previous.width;
    let height = previous.height;
    let default_coarse: Vec<usize> = {
        let count = width.min(COARSE_COLUMNS);
        (0..count)
            .map(|c| sample_position(c, count, width))
            .collect()
    };
    let default_fine: Vec<usize> = {
        let count = width.min(FINE_COLUMNS);
        (0..count)
            .map(|c| sample_position(c, count, width))
            .collect()
    };
    if width < COLUMN_BANDS {
        return (default_coarse, default_fine);
    }

    let probe_rows = height.min(COARSE_ROWS);
    let probe_cols = width.min(64);
    let mut band_diffs = [0_u64; COLUMN_BANDS];
    let mut band_counts = [0_u64; COLUMN_BANDS];
    for r in 0..probe_rows {
        let y = sample_position(r, probe_rows, height);
        let row_offset = y * width;
        for c in 0..probe_cols {
            let x = sample_position(c, probe_cols, width);
            let band = (x * COLUMN_BANDS) / width;
            band_diffs[band] +=
                u64::from(previous.luma[row_offset + x].abs_diff(incoming.luma[row_offset + x]));
            band_counts[band] += 1;
        }
    }

    let mut band_means = [0.0_f64; COLUMN_BANDS];
    let mut max_mean = 0.0_f64;
    for band in 0..COLUMN_BANDS {
        if band_counts[band] > 0 {
            let mean = (band_diffs[band] as f64) / (band_counts[band] as f64 * 255.0);
            band_means[band] = mean;
            max_mean = max_mean.max(mean);
        }
    }
    if max_mean < 4.0 / 255.0 {
        return (default_coarse, default_fine);
    }

    let static_limit = (max_mean * 0.12).max(2.0 / 255.0);
    let mut band_active = [false; COLUMN_BANDS];
    let mut active_band_count = 0_usize;
    for (band, &mean) in band_means.iter().enumerate() {
        if mean >= static_limit {
            band_active[band] = true;
            active_band_count += 1;
        }
    }
    if active_band_count == COLUMN_BANDS || active_band_count < MIN_ACTIVE_BANDS {
        return (default_coarse, default_fine);
    }

    let active_x: Vec<usize> = (0..width)
        .filter(|&x| band_active[(x * COLUMN_BANDS) / width])
        .collect();
    if active_x.len() < MIN_WIDTH as usize {
        return (default_coarse, default_fine);
    }

    let coarse_count = active_x.len().min(COARSE_COLUMNS);
    let fine_count = active_x.len().min(FINE_COLUMNS);
    let coarse = (0..coarse_count)
        .map(|i| active_x[sample_position(i, coarse_count, active_x.len())])
        .collect();
    let fine = (0..fine_count)
        .map(|i| active_x[sample_position(i, fine_count, active_x.len())])
        .collect();
    (coarse, fine)
}

fn validate_input(previous: &RgbaImage, incoming: &RgbaImage) -> Result<(), CaptureError> {
    if previous.width() == 0
        || previous.height() == 0
        || incoming.width() == 0
        || incoming.height() == 0
    {
        return Err(CaptureError::LongshotFrameEmpty);
    }
    validate_dimensions(previous.width(), previous.height())?;
    validate_dimensions(incoming.width(), incoming.height())?;
    if previous.dimensions() != incoming.dimensions() {
        return Err(CaptureError::LongshotEstimateSizeMismatch);
    }
    validate_estimator_dimensions(previous)
}

/// 验证可作为会话首帧保存的单张估计器输入。
pub(super) fn validate_single_frame(image: &RgbaImage) -> Result<(), CaptureError> {
    validate_frame_nonempty_and_global(image)?;
    validate_estimator_dimensions(image)
}

pub(super) fn validate_frame_nonempty_and_global(image: &RgbaImage) -> Result<(), CaptureError> {
    if image.width() == 0 || image.height() == 0 {
        return Err(CaptureError::LongshotFrameEmpty);
    }
    validate_dimensions(image.width(), image.height())
}

fn validate_estimator_dimensions(image: &RgbaImage) -> Result<(), CaptureError> {
    if image.width() < MIN_WIDTH
        || image.height() < MIN_HEIGHT
        || image.height() > MAX_ESTIMATE_HEIGHT
    {
        return if image.height() > MAX_ESTIMATE_HEIGHT {
            Err(CaptureError::LongshotResourceLimit)
        } else {
            Err(CaptureError::LongshotEstimateTooSmall)
        };
    }
    Ok(())
}

impl GrayView {
    fn from_rgba(image: &RgbaImage, rotate90: bool) -> Result<Self, CaptureError> {
        let orig_w =
            usize::try_from(image.width()).map_err(|_| CaptureError::LongshotResourceLimit)?;
        let orig_h =
            usize::try_from(image.height()).map_err(|_| CaptureError::LongshotResourceLimit)?;
        let (target_orig_w, target_orig_h) = if rotate90 {
            (orig_h, orig_w)
        } else {
            (orig_w, orig_h)
        };
        let width = target_orig_w.min(MAX_MATCH_WIDTH);
        let height = target_orig_h;
        let pixels = width
            .checked_mul(height)
            .ok_or(CaptureError::LongshotResourceLimit)?;
        let mut luma = Vec::new();
        luma.try_reserve_exact(pixels)
            .map_err(|_| CaptureError::LongshotAllocationFailed)?;

        let raw = image.as_raw();
        let sampled_cols: Vec<usize> = (0..width)
            .map(|sx| sample_position(sx, width, target_orig_w))
            .collect();

        if !rotate90 {
            for y in 0..height {
                let row_base = y
                    .checked_mul(orig_w)
                    .ok_or(CaptureError::LongshotResourceLimit)?;
                for &source_x in &sampled_cols {
                    let offset = (row_base + source_x)
                        .checked_mul(4)
                        .ok_or(CaptureError::LongshotResourceLimit)?;
                    let pixel = raw
                        .get(offset..offset + 3)
                        .ok_or(CaptureError::LongshotResourceLimit)?;
                    let value = (u16::from(pixel[0]) * 77
                        + u16::from(pixel[1]) * 150
                        + u16::from(pixel[2]) * 29
                        + 128)
                        >> 8;
                    luma.push(value as u8);
                }
            }
        } else {
            // 顺时针 90° 等价映射：旋转图坐标 (rx, ry) 对应原图 (ry, orig_h - 1 - rx)。
            for ry in 0..height {
                let source_x = ry;
                for &rx in &sampled_cols {
                    let source_y = orig_h - 1 - rx;
                    let offset = source_y
                        .checked_mul(orig_w)
                        .and_then(|idx| idx.checked_add(source_x))
                        .and_then(|idx| idx.checked_mul(4))
                        .ok_or(CaptureError::LongshotResourceLimit)?;
                    let pixel = raw
                        .get(offset..offset + 3)
                        .ok_or(CaptureError::LongshotResourceLimit)?;
                    let value = (u16::from(pixel[0]) * 77
                        + u16::from(pixel[1]) * 150
                        + u16::from(pixel[2]) * 29
                        + 128)
                        >> 8;
                    luma.push(value as u8);
                }
            }
        }
        Ok(Self {
            width,
            height,
            luma,
        })
    }

    #[cfg(test)]
    fn texture(&self) -> Result<f64, CaptureError> {
        let rows = self.height.min(TEXTURE_ROWS);
        let columns = self.width.min(TEXTURE_COLUMNS);
        let count = rows
            .checked_mul(columns)
            .ok_or(CaptureError::LongshotResourceLimit)?;
        let mut sum = 0_u64;
        for row in 0..rows {
            let y = sample_position(row, rows, self.height);
            for column in 0..columns {
                let x = sample_position(column, columns, self.width);
                sum += u64::from(self.comparison_gradient(x, y, true));
            }
        }
        Ok((sum as f64) / (count as f64 * 510.0))
    }

    /// 匹配窗口的末行没有可比较的下一行，纵向梯度必须归零，不能借到窗口外的新内容。
    #[cfg(test)]
    #[inline]
    fn comparison_gradient(&self, x: usize, y: usize, has_next_row: bool) -> u16 {
        let index = y * self.width + x;
        let right = if x + 1 < self.width {
            u16::from(self.luma[index].abs_diff(self.luma[index + 1]))
        } else {
            0
        };
        let down = if has_next_row && y + 1 < self.height {
            u16::from(self.luma[index].abs_diff(self.luma[index + self.width]))
        } else {
            0
        };
        right + down
    }
}

#[cfg(test)]
fn coarse_score(
    previous: &GrayView,
    incoming: &GrayView,
    displacement: usize,
    columns: &[usize],
) -> f64 {
    let evidence_rows = previous.height - displacement;
    let rows = evidence_rows.min(COARSE_ROWS);
    let mut luma_sum = 0_u64;
    let mut gradient_sum = 0_u64;
    for row in 0..rows {
        let source_y = sample_position(row, rows, evidence_rows);
        let has_next_row = source_y + 1 < evidence_rows;
        for &x in columns {
            let previous_index = (source_y + displacement) * previous.width + x;
            let incoming_index = source_y * incoming.width + x;
            luma_sum +=
                u64::from(previous.luma[previous_index].abs_diff(incoming.luma[incoming_index]));
            gradient_sum += u64::from(
                previous
                    .comparison_gradient(x, source_y + displacement, has_next_row)
                    .abs_diff(incoming.comparison_gradient(x, source_y, has_next_row)),
            );
        }
    }
    let samples = (rows * columns.len()) as f64;
    let luma = luma_sum as f64 / (samples * 255.0);
    let gradient = gradient_sum as f64 / (samples * 510.0);
    0.7 * luma + 0.3 * gradient
}

#[cfg(test)]
fn fine_score(
    previous: &GrayView,
    incoming: &GrayView,
    displacement: usize,
    columns: &[usize],
    config: OverlapConfig,
) -> Result<FineCandidate, CaptureError> {
    let evidence_rows = previous.height - displacement;
    let rows = evidence_rows.min(FINE_ROWS);
    let mut row_scores = Vec::new();
    row_scores
        .try_reserve_exact(rows)
        .map_err(|_| CaptureError::LongshotAllocationFailed)?;
    let col_count = columns.len();
    for row in 0..rows {
        let source_y = sample_position(row, rows, evidence_rows);
        let has_next_row = source_y + 1 < evidence_rows;
        let mut luma_sum = 0_u64;
        let mut gradient_sum = 0_u64;
        for &x in columns {
            let previous_index = (source_y + displacement) * previous.width + x;
            let incoming_index = source_y * incoming.width + x;
            luma_sum +=
                u64::from(previous.luma[previous_index].abs_diff(incoming.luma[incoming_index]));
            gradient_sum += u64::from(
                previous
                    .comparison_gradient(x, source_y + displacement, has_next_row)
                    .abs_diff(incoming.comparison_gradient(x, source_y, has_next_row)),
            );
        }
        let samples = col_count as f64;
        let luma = luma_sum as f64 / (samples * 255.0);
        let gradient = gradient_sum as f64 / (samples * 510.0);
        row_scores.push(RowScore {
            row,
            luma_sum,
            gradient_sum,
            sample_count: col_count,
            score: 0.7 * luma + 0.3 * gradient,
        });
    }
    row_scores.sort_unstable_by(|left, right| {
        left.score
            .total_cmp(&right.score)
            .then_with(|| left.row.cmp(&right.row))
    });
    let retained_rows = ((rows as f64) * config.retained_row_ratio).ceil() as usize;
    let retained_rows = retained_rows.max(1).min(row_scores.len());
    let mut luma_sum = 0_u64;
    let mut gradient_sum = 0_u64;
    let mut sample_count = 0_usize;
    for row in &row_scores[..retained_rows] {
        luma_sum = luma_sum
            .checked_add(row.luma_sum)
            .ok_or(CaptureError::LongshotResourceLimit)?;
        gradient_sum = gradient_sum
            .checked_add(row.gradient_sum)
            .ok_or(CaptureError::LongshotResourceLimit)?;
        sample_count = sample_count
            .checked_add(row.sample_count)
            .ok_or(CaptureError::LongshotResourceLimit)?;
    }
    let luma_mae = luma_sum as f64 / (sample_count as f64 * 255.0);
    let gradient_mae = gradient_sum as f64 / (sample_count as f64 * 510.0);
    Ok(FineCandidate {
        displacement,
        luma_mae,
        gradient_mae,
        score: 0.7 * luma_mae + 0.3 * gradient_mae,
        sampled_rows: retained_rows,
    })
}

#[cfg(test)]
fn min_evidence_rows(height: usize) -> usize {
    (height.div_ceil(8)).max(8)
}

/// 在两端保持不变的均匀整数网格中取位置。
#[inline]
fn sample_position(index: usize, count: usize, length: usize) -> usize {
    registration::sample_position(index, count, length)
}

#[cfg(test)]
fn clamp_unit(value: f64) -> f64 {
    registration::clamp_unit(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{imageops, Rgba};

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
        let panorama = panorama(64, 128, 0x1234_5678);
        (
            frame(&panorama, 0, 72),
            frame(&panorama, displacement, 72),
            panorama,
        )
    }

    #[test]
    fn rotated_gray_view_matches_rotate90_bit_for_bit() {
        let source = panorama(640, 180, 0x4242_1337);
        let expected = GrayView::from_rgba(&imageops::rotate90(&source), false).unwrap();
        let direct = GrayView::from_rgba(&source, true).unwrap();
        assert_eq!(
            (direct.width, direct.height),
            (expected.width, expected.height)
        );
        assert_eq!(direct.luma, expected.luma);
    }

    #[test]
    fn estimates_exact_translation_and_keeps_original_rows() {
        let (previous, incoming, _) = pair(24);
        let estimate = estimate_vertical_overlap(&previous, &incoming).expect("精确平移应可估计");

        assert_eq!(estimate.displacement_rows, 24);
        assert_eq!(estimate.overlap_rows, 48);
        assert_eq!(estimate.sampled_width, 64);
        assert_eq!(estimate.sampled_rows, 39);
        assert!(estimate.score.abs() <= f32::EPSILON);
        assert!((0.0..=1.0).contains(&estimate.confidence));
    }

    #[test]
    fn estimates_all_four_cardinal_directions() {
        let source = panorama(160, 160, 0x77aa_3311);
        let center = viewport(&source, 40, 40, 64, 72);
        for (incoming, expected_direction, expected_delta) in [
            (
                viewport(&source, 40, 64, 64, 72),
                ScrollDirection::Down,
                (0, 24),
            ),
            (
                viewport(&source, 40, 16, 64, 72),
                ScrollDirection::Up,
                (0, -24),
            ),
            (
                viewport(&source, 64, 40, 64, 72),
                ScrollDirection::Right,
                (24, 0),
            ),
            (
                viewport(&source, 16, 40, 64, 72),
                ScrollDirection::Left,
                (-24, 0),
            ),
        ] {
            let estimate = estimate_translation(&center, &incoming, None)
                .expect("四个正交方向都应得到确定位移");
            assert_eq!(estimate.direction, expected_direction);
            assert_eq!((estimate.delta_x, estimate.delta_y), expected_delta);
            assert_eq!(estimate.displacement_rows, 24);
        }
    }

    #[test]
    fn axis_hysteresis_does_not_override_a_clear_turn() {
        let source = panorama(160, 160, 0x1133_7799);
        let previous = viewport(&source, 40, 40, 64, 72);
        let incoming = viewport(&source, 64, 40, 64, 72);
        let estimate = estimate_translation(&previous, &incoming, Some(ScrollAxis::Vertical))
            .expect("明确的水平滚动应胜过纵向滞回");
        assert_eq!(estimate.direction, ScrollDirection::Right);
        assert_eq!((estimate.delta_x, estimate.delta_y), (24, 0));
    }

    #[test]
    fn ignores_bounded_dynamic_rows_and_small_rgb_noise() {
        let (previous, mut incoming, _) = pair(24);
        for (index, pixel) in incoming.pixels_mut().enumerate() {
            for channel in &mut pixel.0[..3] {
                let delta = if index % 2 == 0 { 2 } else { -2 };
                *channel = channel.saturating_add_signed(delta);
            }
        }
        for y in 0..6 {
            for x in 0..incoming.width() {
                let pixel = incoming.get_pixel_mut(x, y);
                pixel.0[..3].copy_from_slice(&[255, 0, 255]);
            }
        }

        let estimate =
            estimate_vertical_overlap(&previous, &incoming).expect("动态内容应被截尾聚合忽略");
        assert_eq!(estimate.displacement_rows, 24);
    }

    #[test]
    fn rejects_unrelated_identical_and_low_texture_inputs() {
        let previous = frame(&panorama(64, 128, 1), 0, 72);
        let unrelated = frame(&panorama(64, 128, 2), 0, 72);
        assert!(matches!(
            estimate_vertical_overlap(&previous, &unrelated),
            Err(CaptureError::LongshotEstimateLowSimilarity)
        ));
        assert!(matches!(
            estimate_vertical_overlap(&previous, &previous),
            Err(CaptureError::LongshotEstimateNoExtension)
        ));
        let solid = RgbaImage::from_pixel(64, 72, image::Rgba([8, 8, 8, 99]));
        assert!(matches!(
            estimate_vertical_overlap(&solid, &solid),
            Err(CaptureError::LongshotEstimateLowTexture)
        ));
    }

    #[test]
    fn rejects_periodic_pattern_as_ambiguous_before_no_extension() {
        let mut periodic = RgbaImage::new(64, 72);
        for y in 0..72 {
            for x in 0..64 {
                let value = ((y % 4) * 60 + (x % 2) * 20) as u8;
                periodic.put_pixel(x, y, image::Rgba([value, 255 - value, value / 2, 255]));
            }
        }
        assert!(matches!(
            estimate_vertical_overlap(&periodic, &periodic),
            Err(CaptureError::LongshotEstimateAmbiguous)
        ));
    }

    #[test]
    fn nms_tolerates_antialiased_neighbors_and_multi_band_ignores_static_sidebar() {
        // 构造真实排版的周期混合特征纹样（非纯白噪点），使得轻度高斯模糊模拟字体/图形抗锯齿。
        let coherent = RgbaImage::from_fn(320, 480, |x, y| {
            let block_y = y / 14;
            let stroke = ((x / 3 + block_y * 11) % 7 == 0) || ((y % 14) == 2 && (x % 5 != 0));
            let bg = 240_u8.saturating_sub(((block_y * 23) % 40) as u8);
            let fg = ((block_y * 53 + x) % 140) as u8;
            let c = if stroke { fg } else { bg };
            Rgba([c, c.wrapping_add(20), bg, 255])
        });
        let mut previous = imageops::blur(&frame(&coherent, 0, 200), 0.7);
        let mut incoming = imageops::blur(&frame(&coherent, 64, 200), 0.7);
        // 植入 20% 固定左侧边栏 + 右侧滚动条。
        for y in 0..200 {
            for x in 0..64 {
                let c = ((x ^ y) as u8).wrapping_mul(3);
                previous.put_pixel(x, y, Rgba([c, c / 2 + 40, 90, 255]));
                incoming.put_pixel(x, y, Rgba([c, c / 2 + 40, 90, 255]));
            }
            for x in 308..320 {
                let bar = if y < 60 { 160 } else { 230 };
                let bar_next = if (16..76).contains(&y) { 160 } else { 230 };
                previous.put_pixel(x, y, Rgba([bar, bar, bar, 255]));
                incoming.put_pixel(x, y, Rgba([bar_next, bar_next, bar_next, 255]));
            }
        }

        let estimate = estimate_vertical_overlap(&previous, &incoming)
            .expect("固定侧边栏、右侧滚动条与抗锯齿波谷不应阻断对齐");
        assert!(estimate.displacement_rows.abs_diff(64) <= 1);
    }

    #[test]
    fn quick_diff_ignores_blinking_cursor_and_detects_lazy_image_enrichment() {
        let base = panorama(320, 240, 0x3344_5566);
        let mut with_cursor = base.clone();
        // 4×16 闪烁光标（面积约 0.08%）
        for y in 40..56 {
            for x in 100..104 {
                with_cursor.put_pixel(x, y, Rgba([255, 255, 255, 255]));
            }
        }
        let cursor_diff = quick_diff(&base, &with_cursor);
        assert!(cursor_diff.changed_ratio < 0.005);
        assert!(cursor_diff.bbox_area_ratio < 0.01);

        // 模拟骨架屏由纯灰变成高清内容图
        let mut skeleton = base.clone();
        for y in 60..180 {
            for x in 60..260 {
                skeleton.put_pixel(x, y, Rgba([210, 210, 210, 255]));
            }
        }
        let lazy_diff = quick_diff(&skeleton, &base);
        assert!(lazy_diff.changed_ratio > 0.25);
        assert!(lazy_diff.gradient_delta > 0.02);
    }

    #[test]
    fn accepts_limit_and_classifies_larger_clear_displacement() {
        let (previous, incoming, _) = pair(48);
        assert_eq!(
            estimate_vertical_overlap(&previous, &incoming)
                .expect("位移上限应可接受")
                .displacement_rows,
            48
        );
        let (previous, incoming, _) = pair(49);
        assert!(matches!(
            estimate_vertical_overlap(&previous, &incoming),
            Err(CaptureError::LongshotEstimateDisplacementTooLarge)
        ));
    }

    #[test]
    fn samples_wide_images_horizontally_without_scaling_displacement() {
        let panorama = panorama(1024, 96, 0x9876_5432);
        let previous = frame(&panorama, 0, 72);
        let incoming = frame(&panorama, 24, 72);
        let estimate = estimate_vertical_overlap(&previous, &incoming).expect("宽图应可估计");
        assert_eq!(estimate.sampled_width, 512);
        assert_eq!(estimate.displacement_rows, 24);
    }

    #[test]
    fn validates_inputs_before_scoring_and_keeps_budgets_fixed() {
        let valid = panorama(8, 24, 9);
        assert!(matches!(
            estimate_vertical_overlap(&RgbaImage::new(0, 1), &valid),
            Err(CaptureError::LongshotFrameEmpty)
        ));
        let oversized = RgbaImage::new(super::super::MAX_WIDTH + 1, 1);
        assert!(matches!(
            estimate_vertical_overlap(&oversized, &RgbaImage::new(1, 0)),
            Err(CaptureError::LongshotFrameEmpty)
        ));
        assert!(matches!(
            estimate_vertical_overlap(&valid, &panorama(9, 24, 9)),
            Err(CaptureError::LongshotEstimateSizeMismatch)
        ));
        assert!(matches!(
            estimate_vertical_overlap(&valid, &panorama(8, 25, 9)),
            Err(CaptureError::LongshotEstimateSizeMismatch)
        ));
        assert!(matches!(
            estimate_vertical_overlap(&panorama(7, 24, 9), &panorama(7, 24, 9)),
            Err(CaptureError::LongshotEstimateTooSmall)
        ));
        assert!(matches!(
            estimate_vertical_overlap(&panorama(8, 23, 9), &panorama(8, 23, 9)),
            Err(CaptureError::LongshotEstimateTooSmall)
        ));
        let too_tall = panorama(8, MAX_ESTIMATE_HEIGHT + 1, 9);
        assert!(matches!(
            estimate_vertical_overlap(&too_tall, &too_tall),
            Err(CaptureError::LongshotResourceLimit)
        ));
        const {
            assert!(MAX_ESTIMATE_HEIGHT as usize * COARSE_COLUMNS * COARSE_ROWS <= 4_718_592);
        };
        const {
            assert!(MAX_FINE_CANDIDATES * FINE_COLUMNS * FINE_ROWS <= 294_912);
        };
    }

    #[test]
    fn cached_estimation_matches_uncached_and_drives_session() {
        let source = panorama(64, 128, 0x1234_5678);
        let previous = frame(&source, 0, 72);
        let incoming = frame(&source, 24, 72);
        let uncached = estimate_translation(&previous, &incoming, None).expect("应可估计");
        let prev_cached = CachedGrayFrame::from_arc(Arc::new(previous.clone())).unwrap();
        let inc_cached = CachedGrayFrame::from_arc(Arc::new(incoming.clone())).unwrap();
        let cached = estimate_translation_cached(&prev_cached, &inc_cached, None, true)
            .expect("缓存匹配应一致");
        assert_eq!(cached, uncached);

        let mut session = super::super::LongshotSession::start(previous).expect("首帧应可创建");
        session.append(incoming).expect("估计值应可直接拼接");
        assert_eq!(session.snapshot().width, 64);
        assert_eq!(session.snapshot().total_height, 96);
        assert_eq!(
            session.finish_pixels().unwrap().into_raw(),
            frame(&source, 0, 96).into_raw()
        );
    }

    fn coherent_2d_canvas(width: u32, height: u32) -> RgbaImage {
        let raw = RgbaImage::from_fn(width, height, |x, y| {
            let cx = x / 16;
            let cy = y / 16;
            let card_tint = ((cx.wrapping_mul(53) ^ cy.wrapping_mul(97)) % 140) as u8;
            let border = (x % 16 == 0) || (y % 16 == 0);
            let inner = ((x / 4 + cy * 7) % 5 == 0) && ((y / 4 + cx * 3) % 4 != 0);
            let r = if border {
                40
            } else if inner {
                235_u8.saturating_sub(card_tint)
            } else {
                80_u8.saturating_add(card_tint / 2)
            };
            let g = ((x / 8).wrapping_mul(31) ^ (y / 8).wrapping_mul(17)) as u8;
            let b = ((cx * 41 + cy * 73) & 0xff) as u8;
            Rgba([r, g, b, 255])
        });
        imageops::blur(&raw, 0.8)
    }

    #[test]
    fn estimates_2d_diagonal_and_cross_axis_drift_translation() {
        let source = coherent_2d_canvas(480, 360);
        let center = viewport(&source, 120, 100, 200, 160);
        for (dx, dy, expected_dir) in [
            (40, 6, ScrollDirection::Right),
            (-32, -18, ScrollDirection::Left),
            (28, -20, ScrollDirection::Right),
            (-16, 26, ScrollDirection::Down),
        ] {
            let shifted = viewport(&source, (120 + dx) as u32, (100 + dy) as u32, 200, 160);
            let prev_c = CachedGrayFrame::from_arc(Arc::new(center.clone())).unwrap();
            let inc_c = CachedGrayFrame::from_arc(Arc::new(shifted.clone())).unwrap();
            let cached =
                estimate_translation_cached(&prev_c, &inc_c, Some(ScrollAxis::Vertical), true)
                    .expect("二维或副轴微偏平移应被精确识别");
            let uncached = estimate_translation(&center, &shifted, Some(ScrollAxis::Vertical))
                .expect("非缓存 2D 估计应一致成功");
            assert!(
                cached.delta_x.abs_diff(dx) <= 1 && cached.delta_y.abs_diff(dy) <= 1,
                "expected ({dx}, {dy}), got ({}, {})",
                cached.delta_x,
                cached.delta_y
            );
            assert_eq!(
                (uncached.delta_x, uncached.delta_y),
                (cached.delta_x, cached.delta_y)
            );
            assert_eq!(cached.direction, expected_dir);
        }
    }

    #[test]
    fn symmetric_fast_axis_does_not_miss_90_degree_turn_on_grid() {
        // 构造横向重复条带 + 高纹理竖列差异，使大垂直方向在横向移动后仍有中等周期分但非精确匹配。
        let grid = RgbaImage::from_fn(240, 240, |x, y| {
            let row_band = ((y / 24) % 2) * 30;
            let fine_x = (x.wrapping_mul(37) ^ y.wrapping_mul(13)) & 0x7f;
            let val = ((row_band + fine_x) & 0xff) as u8;
            Rgba([val, val.wrapping_add(40), 255 - val, 255])
        });
        let prev = CachedGrayFrame::from_arc(Arc::new(viewport(&grid, 0, 20, 160, 160))).unwrap();
        let next = CachedGrayFrame::from_arc(Arc::new(viewport(&grid, 48, 20, 160, 160))).unwrap();
        let est = estimate_translation_1d_cached(&prev, &next, Some(ScrollAxis::Vertical), true)
            .expect("纵轴滞回与快速通道不应错过明确右移 90 度转向");
        assert_eq!(est.direction, ScrollDirection::Right);
        assert_eq!((est.delta_x, est.delta_y), (48, 0));

        // 水平主轴快速通道后突然垂直下移也应准确识别 Down。
        let next_down =
            CachedGrayFrame::from_arc(Arc::new(viewport(&grid, 0, 68, 160, 160))).unwrap();
        let est_down =
            estimate_translation_1d_cached(&prev, &next_down, Some(ScrollAxis::Horizontal), true)
                .expect("水平滞回与快速通道不应错过明确下移 90 度转向");
        assert_eq!(est_down.direction, ScrollDirection::Down);
        assert_eq!((est_down.delta_x, est_down.delta_y), (0, 48));
    }

    fn realistic_code_canvas(width: u32, height: u32, dark: bool) -> RgbaImage {
        let (bg, gutter_bg, text_fg, accent) = if dark {
            (
                [30, 30, 30, 255],
                [37, 37, 38, 255],
                [212, 212, 212, 255],
                [86, 156, 214, 255],
            )
        } else {
            (
                [255, 255, 255, 255],
                [243, 243, 243, 255],
                [36, 41, 47, 255],
                [9, 105, 218, 255],
            )
        };
        let raw = RgbaImage::from_fn(width, height, |x, y| {
            let line = y / 22;
            let row_in_line = y % 22;
            // 大片行间留白与右侧 45% 空白留白
            let line_len = 240 + (line.wrapping_mul(173) % 520);
            if !(5..=16).contains(&row_in_line) || x < 16 || x >= line_len {
                return Rgba(if x < 64 { gutter_bg } else { bg });
            }
            let word = x / 7;
            let glyph_h = (word.wrapping_mul(41) ^ line.wrapping_mul(83)) % 11;
            let is_space = glyph_h == 0 || (x % 7 == 0);
            let is_stroke = !is_space
                && ((row_in_line == 6 && x % 2 == 0)
                    || (row_in_line == 11 && glyph_h % 3 == 0)
                    || ((x % 7 == 2 || x % 7 == 4) && (6..=15).contains(&row_in_line))
                    || ((x + row_in_line + word) % 5 == 0 && glyph_h % 2 == 1));
            if is_stroke {
                Rgba(if word % 5 == 0 { accent } else { text_fg })
            } else {
                Rgba(bg)
            }
        });
        imageops::blur(&raw, 0.6)
    }

    #[test]
    fn horizontal_scroll_with_static_sidebar_whitespace_and_thin_text_lines() {
        for dark in [false, true] {
            let content = realistic_code_canvas(1600, 640, dark);
            let render_frame = |scroll_x: u32| -> RgbaImage {
                RgbaImage::from_fn(1200, 640, |x, y| {
                    // 左侧 260px（21.6%）固定资源管理器+行号栏，在横滚时保持完全静止
                    if x < 260 {
                        let c = if (y / 24 + x / 16) % 3 == 0
                            && (x % 9 < 5)
                            && (y % 24 >= 8 && y % 24 <= 15)
                        {
                            if dark {
                                180
                            } else {
                                70
                            }
                        } else if dark {
                            37
                        } else {
                            240
                        };
                        Rgba([c, c, c, 255])
                    } else {
                        *content.get_pixel(scroll_x + (x - 260), y)
                    }
                })
            };

            let prev = render_frame(0);
            for (scroll_x, expected_dir, expected_dx) in [
                (73_u32, ScrollDirection::Right, 73_i32),
                (140_u32, ScrollDirection::Right, 140_i32),
            ] {
                let inc = render_frame(scroll_x);
                let prev_c = CachedGrayFrame::from_arc(Arc::new(prev.clone())).unwrap();
                let inc_c = CachedGrayFrame::from_arc(Arc::new(inc.clone())).unwrap();
                let est = estimate_translation(&prev, &inc, Some(ScrollAxis::Vertical))
                    .expect("含固定左栏、大片空白与细文字行的横向滚动应准确识别");
                let cached =
                    estimate_translation_cached(&prev_c, &inc_c, Some(ScrollAxis::Vertical), true)
                        .unwrap();
                assert_eq!(est, cached);
                assert_eq!(est.direction, expected_dir);
                assert!(
                    est.delta_x.abs_diff(expected_dx) <= 1 && est.delta_y == 0,
                    "expected ({expected_dx}, 0), got ({}, {})",
                    est.delta_x,
                    est.delta_y
                );

                // 反向向左回滚
                let back = estimate_translation(&inc, &prev, Some(ScrollAxis::Horizontal))
                    .expect("向左回滚应同样准确识别");
                assert_eq!(back.direction, ScrollDirection::Left);
                assert!(back.delta_x.abs_diff(-expected_dx) <= 1 && back.delta_y == 0);
            }
        }
    }

    #[test]
    fn horizontal_scroll_on_wide_table_with_sticky_header_and_column_grid_avoids_ambiguity() {
        let table = RgbaImage::from_fn(1800, 540, |x, y| {
            let col = x / 100;
            let row = y / 30;
            let cx = x % 100;
            let ry = y % 30;
            // 周期为 100px 的列竖线与 30px 行横线
            if cx == 0 || ry == 0 {
                return Rgba([210, 214, 220, 255]);
            }
            if (10..=86).contains(&cx) && (8..=21).contains(&ry) {
                let cell_seed =
                    (col.wrapping_mul(97) ^ row.wrapping_mul(53) ^ (cx / 5).wrapping_mul(17)) % 13;
                let ink = cell_seed > 4 && ((cx + ry + cell_seed) % 3 != 0);
                if ink {
                    return Rgba([40, 45, 55, 255]);
                }
            }
            Rgba([255, 255, 255, 255])
        });
        let render_table_frame = |scroll_x: u32| -> RgbaImage {
            RgbaImage::from_fn(1000, 600, |x, y| {
                // 固定 60px 表头 + 固定 140px 首列
                if y < 60 {
                    let header_ink = (x % 100 < 2) || ((20..=36).contains(&y) && (x % 7 < 4));
                    Rgba(if header_ink {
                        [50, 55, 65, 255]
                    } else {
                        [242, 244, 248, 255]
                    })
                } else if x < 140 {
                    let col_ink = (y % 30 == 0)
                        || ((16..=90).contains(&x) && (9..=20).contains(&(y % 30)) && (x % 4 != 0));
                    Rgba(if col_ink {
                        [60, 65, 75, 255]
                    } else {
                        [247, 248, 250, 255]
                    })
                } else {
                    *table.get_pixel(scroll_x + (x - 140), y - 60)
                }
            })
        };

        let prev = render_table_frame(0);
        // 恰好滚动整整一列表宽（100px），测试不会因 100px 周期网格误报 Ambiguous
        let inc = render_table_frame(100);
        let est = estimate_translation(&prev, &inc, None)
            .expect("固定表头首列与重复 100px 列网格的横滚应精准匹配整列位移");
        assert_eq!(est.direction, ScrollDirection::Right);
        assert_eq!((est.delta_x, est.delta_y), (100, 0));
    }

    #[test]
    fn horizontal_scroll_on_partial_height_code_block_succeeds() {
        let wide_code = realistic_code_canvas(1600, 126, false);
        let render_article = |scroll_x: u32| -> RgbaImage {
            RgbaImage::from_fn(1000, 700, |x, y| {
                // 页面上下 82% 为静止文章区，仅中间 18%（y=260..386, x=80..920）横向滚动
                if (260..386).contains(&y) && (80..920).contains(&x) {
                    *wide_code.get_pixel(scroll_x + (x - 80), y - 260)
                } else {
                    let line = y / 28;
                    let ry = y % 28;
                    let text_band = (10..=18).contains(&ry) && (120..760).contains(&x);
                    let ink = text_band && ((x / 5 + line * 19) % 4 != 0) && (x % 3 != 0);
                    Rgba(if ink {
                        [55, 60, 68, 255]
                    } else {
                        [252, 252, 252, 255]
                    })
                }
            })
        };

        let prev = render_article(0);
        let inc = render_article(90);
        let est = estimate_translation(&prev, &inc, Some(ScrollAxis::Vertical))
            .expect("仅占选区高度 18% 的局部横向代码块滚动应准确识别");
        assert_eq!(est.direction, ScrollDirection::Right);
        assert!(
            est.delta_x.abs_diff(90) <= 1 && est.delta_y == 0,
            "expected (90, 0), got ({}, {})",
            est.delta_x,
            est.delta_y
        );
    }

    #[test]
    fn sparse_whitespace_horizontal_with_slight_vertical_drift_avoids_low_texture_and_aligns() {
        // 超过 92% 为纯白留白（全图平均梯度严格低于 4.0/255），仅少量稀疏浅灰文档行
        let page = RgbaImage::from_fn(1900, 900, |x, y| {
            let band = y / 130;
            let ry = y % 130;
            let in_text = (58..=68).contains(&ry) && (160..1480).contains(&x);
            let hash = (x / 6).wrapping_mul(43) ^ band.wrapping_mul(71) ^ (y * 11);
            let ink = in_text && (hash % 5 != 0) && (x % 3 != 0);
            Rgba(if ink {
                [110, 114, 120, 255]
            } else {
                [255, 255, 255, 255]
            })
        });
        let prev = viewport(&page, 60, 40, 1400, 700);
        // 确认旧式全图平均梯度确实低于 4/255（传统阈值会直接误拒 LowTexture）
        assert!(
            GrayView::from_rgba(&prev, false)
                .unwrap()
                .texture()
                .unwrap()
                < 4.0 / 255.0
        );

        let inc = viewport(&page, 60 + 84, 40 + 5, 1400, 700);
        let est = estimate_translation(&prev, &inc, None)
            .expect("高留白低平均梯度文档的带轻微竖漂横滑不应报 LowTexture 且应精确对齐");
        assert_eq!(est.direction, ScrollDirection::Right);
        assert!(
            est.delta_x.abs_diff(84) <= 1 && est.delta_y.abs_diff(5) <= 1,
            "expected (84, 5), got ({}, {})",
            est.delta_x,
            est.delta_y
        );
    }
}
