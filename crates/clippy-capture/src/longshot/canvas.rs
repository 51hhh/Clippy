//! 二维长截图的不可变帧画布与增量条带存储。
//!
//! 同轴连续滚动使用重叠区中点接缝（兼顾固定页头/页尾保护与去重影），并在保留近期完整帧支持
//! 多步撤销的前提下，自动压缩更早期的纯冗余重叠像素以突破 256 MiB 内存上限；预览图直接在
//! 目标缩略尺寸上采样生成，绝不在实时预览阶段物化完整全景缓冲。

use super::{
    checked_pixel_count, scaled_height, validate_dimensions, validate_preview_png_bytes,
    CaptureError, MAX_FRAMES, MAX_RAW_BYTES, PREVIEW_MAX_HEIGHT, PREVIEW_MAX_WIDTH,
    RGBA_BYTES_PER_PIXEL,
};
use image::{imageops, Rgba, RgbaImage};
use std::sync::Arc;

const UNDO_KEEP_FULL_FRAMES: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rect {
    left: i64,
    top: i64,
    right: i64,
    bottom: i64,
}

impl Rect {
    fn from_frame(x: i64, y: i64, image: &RgbaImage) -> Result<Self, CaptureError> {
        let right = x
            .checked_add(i64::from(image.width()))
            .ok_or(CaptureError::LongshotResourceLimit)?;
        let bottom = y
            .checked_add(i64::from(image.height()))
            .ok_or(CaptureError::LongshotResourceLimit)?;
        Ok(Self {
            left: x,
            top: y,
            right,
            bottom,
        })
    }

    fn union(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    fn intersection(self, other: Self) -> Option<Self> {
        let intersection = Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        };
        (intersection.left < intersection.right && intersection.top < intersection.bottom)
            .then_some(intersection)
    }

    fn width(self) -> Result<u32, CaptureError> {
        u32::try_from(self.right - self.left).map_err(|_| CaptureError::LongshotResourceLimit)
    }

    fn height(self) -> Result<u32, CaptureError> {
        u32::try_from(self.bottom - self.top).map_err(|_| CaptureError::LongshotResourceLimit)
    }

    fn contains_point(self, x: i64, y: i64) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

/// 邻接两帧接缝裁剪时要避开的固定边缘安全边距（如页头、页尾）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct SeamMargins {
    pub top: u32,
    pub bottom: u32,
    pub left: u32,
    pub right: u32,
}

#[derive(Clone)]
struct PlacedFrame {
    image: Arc<RgbaImage>,
    /// 该帧在逻辑画布中的原始完整覆盖区（用于 `is_covered` 回访去重）。
    coverage_rect: Rect,
    /// 当前持有的 `image` 缓冲在画布中的实际坐标矩形；压缩前与 `coverage_rect` 一致。
    image_rect: Rect,
    /// 合成与预览时本帧负责绘制的区域片区（始终不相交且为 `image_rect` 子集）。
    visible_pieces: Vec<Rect>,
    /// 本帧提交时曾裁剪的邻接帧 `(帧索引, 裁剪前 visible_pieces)`，用于任意转向/回滚撤销恢复。
    clipped_neighbors: Vec<(usize, Vec<Rect>)>,
}

impl PlacedFrame {
    fn is_compacted(&self) -> bool {
        self.image_rect != self.coverage_rect
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CanvasAppend {
    Committed,
    Revisited,
}

/// 有界二维画布。回访帧不会进入提交列表；历史早期帧在安全窗口外自动压缩为可见条带。
pub(super) struct LongshotCanvas {
    frames: Vec<PlacedFrame>,
    bounds: Rect,
    frame_width: u32,
    frame_height: u32,
    stored_raw_bytes: u64,
}

impl LongshotCanvas {
    pub(super) fn start(first: Arc<RgbaImage>) -> Result<Self, CaptureError> {
        validate_dimensions(first.width(), first.height())?;
        let rect = Rect::from_frame(0, 0, &first)?;
        let stored_raw_bytes = frame_raw_bytes(&first)?;
        Ok(Self {
            frame_width: first.width(),
            frame_height: first.height(),
            frames: vec![PlacedFrame {
                image: first,
                coverage_rect: rect,
                image_rect: rect,
                visible_pieces: vec![rect],
                clipped_neighbors: Vec::new(),
            }],
            bounds: rect,
            stored_raw_bytes,
        })
    }

    pub(super) fn is_last_commit(&self, image: &Arc<RgbaImage>) -> bool {
        Arc::ptr_eq(&self.frames.last().expect("画布保留首帧").image, image)
    }

    pub(super) fn contains_frame_origin(&self, x: i64, y: i64) -> bool {
        self.frames
            .iter()
            .any(|frame| frame.coverage_rect.left == x && frame.coverage_rect.top == y)
    }

    pub(super) fn can_undo(&self) -> bool {
        if self.frames.len() <= 1 || self.frames[self.frames.len() - 2].is_compacted() {
            return false;
        }
        let last = self.frames.last().expect("画布保留首帧");
        last.clipped_neighbors.iter().all(|(idx, restored_pieces)| {
            self.frames.get(*idx).is_some_and(|frame| {
                restored_pieces
                    .iter()
                    .all(|&piece| rect_contains_rect(frame.image_rect, piece))
            })
        })
    }

    #[cfg(test)]
    pub(super) fn append(
        &mut self,
        image: Arc<RgbaImage>,
        x: i64,
        y: i64,
    ) -> Result<CanvasAppend, CaptureError> {
        self.append_with_margins(image, x, y, SeamMargins::default())
    }

    pub(super) fn append_with_margins(
        &mut self,
        image: Arc<RgbaImage>,
        x: i64,
        y: i64,
        margins: SeamMargins,
    ) -> Result<CanvasAppend, CaptureError> {
        if image.dimensions() != (self.frame_width, self.frame_height) {
            return Err(CaptureError::LongshotEstimateSizeMismatch);
        }
        let rect = Rect::from_frame(x, y, &image)?;
        if self.is_covered(rect) {
            return Ok(CanvasAppend::Revisited);
        }

        let next_count = self
            .frames
            .len()
            .checked_add(1)
            .ok_or(CaptureError::LongshotResourceLimit)?;
        if next_count > MAX_FRAMES {
            return Err(CaptureError::LongshotFrameLimit);
        }
        let next_bounds = self.bounds.union(rect);
        let next_width = next_bounds.width()?;
        let next_height = next_bounds.height()?;
        validate_dimensions(next_width, next_height)?;

        let (new_visible_pieces, staged_clips) = self.plan_neighbor_seams(rect, margins);

        // 先尝试按安全窗口外可释放的早期条带估算真实增量字节，避免无谓阻塞长图。
        let incoming_bytes = frame_raw_bytes(&image)?;
        let projected_stored = self.projected_stored_after_append(&staged_clips, incoming_bytes)?;
        let next_canvas_bytes = checked_pixel_count(next_width, next_height)?
            .checked_mul(RGBA_BYTES_PER_PIXEL)
            .ok_or(CaptureError::LongshotResourceLimit)?;
        if projected_stored
            .checked_add(next_canvas_bytes)
            .filter(|bytes| *bytes <= MAX_RAW_BYTES)
            .is_none()
        {
            return Err(CaptureError::LongshotResourceLimit);
        }

        self.frames
            .try_reserve(1)
            .map_err(|_| CaptureError::LongshotAllocationFailed)?;

        let mut clipped_neighbors = Vec::with_capacity(staged_clips.len());
        for (idx, new_neighbor_pieces) in staged_clips {
            let neighbor = &mut self.frames[idx];
            let prev_pieces = std::mem::replace(&mut neighbor.visible_pieces, new_neighbor_pieces);
            clipped_neighbors.push((idx, prev_pieces));
        }

        self.frames.push(PlacedFrame {
            image,
            coverage_rect: rect,
            image_rect: rect,
            visible_pieces: new_visible_pieces,
            clipped_neighbors,
        });
        self.bounds = next_bounds;
        self.stored_raw_bytes = self
            .stored_raw_bytes
            .checked_add(incoming_bytes)
            .ok_or(CaptureError::LongshotResourceLimit)?;

        self.compact_history_if_needed()?;
        Ok(CanvasAppend::Committed)
    }

    fn is_compaction_blocked(&self, idx: usize) -> bool {
        let undo_start = self.frames.len().saturating_sub(UNDO_KEEP_FULL_FRAMES);
        self.frames[undo_start..].iter().any(|frame| {
            frame
                .clipped_neighbors
                .iter()
                .any(|(neighbor_idx, _)| *neighbor_idx == idx)
        })
    }

    fn projected_stored_after_append(
        &self,
        staged_clips: &[(usize, Vec<Rect>)],
        incoming_bytes: u64,
    ) -> Result<u64, CaptureError> {
        let mut stored = self
            .stored_raw_bytes
            .checked_add(incoming_bytes)
            .ok_or(CaptureError::LongshotResourceLimit)?;
        let next_len = self.frames.len() + 1;
        if next_len > UNDO_KEEP_FULL_FRAMES {
            let max_compact_idx = next_len - 1 - UNDO_KEEP_FULL_FRAMES;
            let next_undo_start = next_len.saturating_sub(UNDO_KEEP_FULL_FRAMES);
            for idx in 0..=max_compact_idx {
                let frame = &self.frames[idx];
                let staged_pieces = staged_clips
                    .iter()
                    .find_map(|(n_idx, pieces)| (*n_idx == idx).then_some(pieces.as_slice()))
                    .unwrap_or(&frame.visible_pieces);
                let Some(bbox) = bounding_rect(staged_pieces) else {
                    continue;
                };
                let blocked_by_existing = self.frames[next_undo_start..].iter().any(|tail| {
                    tail.clipped_neighbors
                        .iter()
                        .any(|(neighbor_idx, _)| *neighbor_idx == idx)
                });
                let blocked_by_next = staged_clips
                    .iter()
                    .any(|(neighbor_idx, _)| *neighbor_idx == idx);
                if frame.is_compacted()
                    || blocked_by_existing
                    || blocked_by_next
                    || bbox == frame.image_rect
                {
                    continue;
                }
                let vis_w = bbox.width()?;
                let vis_h = bbox.height()?;
                if vis_w == 0 || vis_h == 0 {
                    continue;
                }
                let current_bytes = frame_raw_bytes(&frame.image)?;
                let visible_bytes = checked_pixel_count(vis_w, vis_h)?
                    .checked_mul(RGBA_BYTES_PER_PIXEL)
                    .ok_or(CaptureError::LongshotResourceLimit)?;
                stored = stored.saturating_sub(current_bytes.saturating_sub(visible_bytes));
            }
        }
        Ok(stored)
    }

    fn compact_history_if_needed(&mut self) -> Result<(), CaptureError> {
        if self.frames.len() <= UNDO_KEEP_FULL_FRAMES {
            return Ok(());
        }
        let max_compact_idx = self.frames.len() - 1 - UNDO_KEEP_FULL_FRAMES;
        for compact_idx in 0..=max_compact_idx {
            if self.frames[compact_idx].is_compacted() || self.is_compaction_blocked(compact_idx) {
                continue;
            }
            let frame = &self.frames[compact_idx];
            let Some(bbox) = bounding_rect(&frame.visible_pieces) else {
                continue;
            };
            if bbox == frame.image_rect {
                continue;
            }
            let vis_w = bbox.width()?;
            let vis_h = bbox.height()?;
            if vis_w == 0 || vis_h == 0 {
                continue;
            }
            let src_x = u32::try_from(bbox.left - frame.image_rect.left)
                .map_err(|_| CaptureError::LongshotResourceLimit)?;
            let src_y = u32::try_from(bbox.top - frame.image_rect.top)
                .map_err(|_| CaptureError::LongshotResourceLimit)?;
            let cropped =
                imageops::crop_imm(frame.image.as_ref(), src_x, src_y, vis_w, vis_h).to_image();
            let old_bytes = frame_raw_bytes(&frame.image)?;
            let new_bytes = frame_raw_bytes(&cropped)?;
            let frame_mut = &mut self.frames[compact_idx];
            frame_mut.image = Arc::new(cropped);
            frame_mut.image_rect = bbox;
            self.stored_raw_bytes = self
                .stored_raw_bytes
                .saturating_sub(old_bytes.saturating_sub(new_bytes));
        }
        Ok(())
    }

    /// 原地替换最近一次已提交关键帧像素（用于懒加载骨架屏变清晰图的后补刷新）。
    pub(super) fn replace_last_commit(
        &mut self,
        image: Arc<RgbaImage>,
    ) -> Result<(), CaptureError> {
        let frame = self.frames.last_mut().ok_or(CaptureError::LongshotEmpty)?;
        if image.dimensions() != (self.frame_width, self.frame_height) || frame.is_compacted() {
            return Err(CaptureError::LongshotEstimateSizeMismatch);
        }
        frame.image = image;
        Ok(())
    }

    /// 只移除最后一次显式提交，首帧或依赖已压缩历史条带的检查点不能撤销。
    pub(super) fn undo(&mut self) -> Result<Option<(Arc<RgbaImage>, i64, i64)>, CaptureError> {
        if !self.can_undo() {
            return Ok(None);
        }
        let removed = self.frames.pop().ok_or(CaptureError::LongshotEmpty)?;
        self.stored_raw_bytes = self
            .stored_raw_bytes
            .checked_sub(frame_raw_bytes(&removed.image)?)
            .ok_or(CaptureError::LongshotResourceLimit)?;
        self.bounds = self
            .frames
            .iter()
            .map(|frame| frame.coverage_rect)
            .reduce(Rect::union)
            .ok_or(CaptureError::LongshotEmpty)?;
        for (idx, restored_pieces) in removed.clipped_neighbors {
            if let Some(frame) = self.frames.get_mut(idx) {
                frame.visible_pieces = restored_pieces;
            }
        }
        let current = self.frames.last().ok_or(CaptureError::LongshotEmpty)?;
        Ok(Some((
            Arc::clone(&current.image),
            current.coverage_rect.left,
            current.coverage_rect.top,
        )))
    }

    /// 在全画布邻域中寻找正交对齐或同带重叠邻接帧，在任意转向/回滚后继续执行防重影中点接缝裁剪，
    /// 并将新帧可见区向后交叉邻接片区扣除，保证零重影与零透明空洞。
    fn plan_neighbor_seams(
        &self,
        next: Rect,
        margins: SeamMargins,
    ) -> (Vec<Rect>, Vec<(usize, Vec<Rect>)>) {
        let mut upper: Option<(usize, i64)> = None;
        let mut lower: Option<(usize, i64)> = None;
        let mut left_n: Option<(usize, i64)> = None;
        let mut right_n: Option<(usize, i64)> = None;

        for (idx, frame) in self.frames.iter().enumerate() {
            let cov = frame.coverage_rect;
            let Some(ov) = cov.intersection(next) else {
                continue;
            };
            if cov.left == next.left && cov.right == next.right && cov.top != next.top {
                let ov_h = ov.bottom - ov.top;
                let slot = if cov.top < next.top {
                    &mut upper
                } else {
                    &mut lower
                };
                if slot.is_none_or(|(_, best_h)| ov_h >= best_h) {
                    *slot = Some((idx, ov_h));
                }
            } else if cov.top == next.top && cov.bottom == next.bottom && cov.left != next.left {
                let ov_w = ov.right - ov.left;
                let slot = if cov.left < next.left {
                    &mut left_n
                } else {
                    &mut right_n
                };
                if slot.is_none_or(|(_, best_w)| ov_w >= best_w) {
                    *slot = Some((idx, ov_w));
                }
            }
        }

        let mut new_visible = next;
        let mut staged: Vec<(usize, Vec<Rect>)> = Vec::new();
        let effective_pieces = |idx: usize, staged: &[(usize, Vec<Rect>)]| -> Vec<Rect> {
            staged
                .iter()
                .find_map(|(s_idx, pieces)| (*s_idx == idx).then(|| pieces.clone()))
                .unwrap_or_else(|| self.frames[idx].visible_pieces.clone())
        };

        let mut v_bands: Vec<(i64, i64)> = Vec::new();
        for maybe_neighbor in [upper, lower] {
            let Some((idx, _)) = maybe_neighbor else {
                continue;
            };
            let cov = self.frames[idx].coverage_rect;
            v_bands.push((cov.top, cov.bottom));
            let cur_pieces = effective_pieces(idx, &staged);
            let Some(cur_bbox) = bounding_rect(&cur_pieces) else {
                continue;
            };
            if let Some((cand_bbox, cand_new_vis)) =
                compute_vertical_seam(cov, cur_bbox, next, new_visible, margins)
            {
                let cand_neighbor_pieces: Vec<Rect> = cur_pieces
                    .iter()
                    .filter_map(|piece| piece.intersection(cand_bbox))
                    .collect();
                if self.is_seam_clip_safe(
                    idx,
                    &cur_pieces,
                    &cand_neighbor_pieces,
                    new_visible,
                    cand_new_vis,
                    &staged,
                ) {
                    new_visible = cand_new_vis;
                    upsert_staged_clip(&mut staged, idx, cand_neighbor_pieces);
                }
            }
        }

        let mut h_bands: Vec<(i64, i64)> = Vec::new();
        for maybe_neighbor in [left_n, right_n] {
            let Some((idx, _)) = maybe_neighbor else {
                continue;
            };
            let cov = self.frames[idx].coverage_rect;
            h_bands.push((cov.left, cov.right));
            let cur_pieces = effective_pieces(idx, &staged);
            let Some(cur_bbox) = bounding_rect(&cur_pieces) else {
                continue;
            };
            if let Some((cand_bbox, cand_new_vis)) =
                compute_horizontal_seam(cov, cur_bbox, next, new_visible, margins)
            {
                let cand_neighbor_pieces: Vec<Rect> = cur_pieces
                    .iter()
                    .filter_map(|piece| piece.intersection(cand_bbox))
                    .collect();
                if self.is_seam_clip_safe(
                    idx,
                    &cur_pieces,
                    &cand_neighbor_pieces,
                    new_visible,
                    cand_new_vis,
                    &staged,
                ) {
                    new_visible = cand_new_vis;
                    upsert_staged_clip(&mut staged, idx, cand_neighbor_pieces);
                }
            }
        }

        // Phase B：同带交叉重叠裁剪——若新帧跨越到与对齐邻帧同一行/列的早前帧区域，
        // 避开新帧自身的固定侧边栏/顶底栏后，把重叠洁净内容区从早前帧中扣除，防止早前帧固定边缘残留重影。
        let aligned_indices: [Option<usize>; 4] = [
            upper.map(|(i, _)| i),
            lower.map(|(i, _)| i),
            left_n.map(|(i, _)| i),
            right_n.map(|(i, _)| i),
        ];
        for (idx, frame) in self.frames.iter().enumerate() {
            if aligned_indices.contains(&Some(idx)) {
                continue;
            }
            let cov = frame.coverage_rect;
            if cov.intersection(new_visible).is_none() {
                continue;
            }
            let same_v_band = v_bands.contains(&(cov.top, cov.bottom));
            let same_h_band = h_bands.contains(&(cov.left, cov.right));
            if !same_v_band && !same_h_band {
                continue;
            }
            let cur_pieces = effective_pieces(idx, &staged);
            let mut trimmed = cur_pieces.clone();
            if same_v_band {
                let cut_left = (new_visible.left + i64::from(margins.left)).min(new_visible.right);
                let cut_right = (new_visible.right - i64::from(margins.right)).max(cut_left);
                if cut_left < cut_right {
                    let cut = Rect {
                        left: cut_left,
                        right: cut_right,
                        ..new_visible
                    };
                    trimmed = subtract_pieces(&trimmed, cut);
                }
            }
            if same_h_band {
                let cut_top = (new_visible.top + i64::from(margins.top)).min(new_visible.bottom);
                let cut_bottom = (new_visible.bottom - i64::from(margins.bottom)).max(cut_top);
                if cut_top < cut_bottom {
                    let cut = Rect {
                        top: cut_top,
                        bottom: cut_bottom,
                        ..new_visible
                    };
                    trimmed = subtract_pieces(&trimmed, cut);
                }
            }
            if trimmed != cur_pieces {
                upsert_staged_clip(&mut staged, idx, trimmed);
            }
        }

        (non_empty_rect_vec(new_visible), staged)
    }

    fn is_seam_clip_safe(
        &self,
        neighbor_idx: usize,
        cur_neighbor_pieces: &[Rect],
        cand_neighbor_pieces: &[Rect],
        cur_new_vis: Rect,
        cand_new_vis: Rect,
        staged: &[(usize, Vec<Rect>)],
    ) -> bool {
        if cand_new_vis.left >= cand_new_vis.right || cand_new_vis.top >= cand_new_vis.bottom {
            return false;
        }
        let mut required = Vec::new();
        for &piece in cur_neighbor_pieces {
            let mut rem = vec![piece];
            for &kept in cand_neighbor_pieces {
                let mut next_rem = Vec::new();
                for candidate in rem {
                    subtract_rect(candidate, kept, &mut next_rem);
                }
                rem = next_rem;
            }
            required.extend(rem);
        }
        subtract_rect(cur_new_vis, cand_new_vis, &mut required);
        if required.is_empty() {
            return true;
        }

        let mut pool = Vec::with_capacity(self.frames.len() * 2 + 1);
        pool.push(cand_new_vis);
        for (idx, frame) in self.frames.iter().enumerate() {
            let pieces: &[Rect] = if idx == neighbor_idx {
                cand_neighbor_pieces
            } else {
                staged
                    .iter()
                    .find_map(|(s_idx, s_pieces)| (*s_idx == idx).then_some(s_pieces.as_slice()))
                    .unwrap_or(&frame.visible_pieces)
            };
            for &vis in pieces {
                if vis.left < vis.right && vis.top < vis.bottom {
                    pool.push(vis);
                }
            }
        }
        is_covered_by_rects(required, &pool)
    }

    pub(super) fn frame_count(&self) -> usize {
        self.frames.len()
    }

    pub(super) fn frame_dimensions(&self) -> (u32, u32) {
        (self.frame_width, self.frame_height)
    }

    pub(super) fn dimensions(&self) -> Result<(u32, u32), CaptureError> {
        Ok((self.bounds.width()?, self.bounds.height()?))
    }

    pub(super) fn offset(&self) -> (i64, i64) {
        (self.bounds.left, self.bounds.top)
    }

    pub(super) fn finish_png(&self) -> Result<Vec<u8>, CaptureError> {
        let image = self.materialize()?;
        crate::png_io::encode_png(image.as_raw(), image.width(), image.height())
            .map_err(CaptureError::codec)
    }

    pub(super) fn preview_png(&self) -> Result<Vec<u8>, CaptureError> {
        let preview = self.preview_pixels()?;
        let png = crate::png_io::encode_png(preview.as_raw(), preview.width(), preview.height())
            .map_err(CaptureError::codec)?;
        validate_preview_png_bytes(png)
    }

    /// 生成不超过 `320×360` 的全画布缩略图，直接分帧采样，不分配全尺寸全景缓冲。
    pub(super) fn preview_pixels(&self) -> Result<RgbaImage, CaptureError> {
        let (width, height) = self.dimensions()?;
        validate_dimensions(width, height)?;
        let width_ratio = f64::from(PREVIEW_MAX_WIDTH) / f64::from(width);
        let height_ratio = f64::from(PREVIEW_MAX_HEIGHT) / f64::from(height);
        let ratio = width_ratio.min(height_ratio).min(1.0);
        let target_width = (f64::from(width) * ratio).round().max(1.0) as u32;
        let target_height = scaled_height(height, target_width, width)?.min(PREVIEW_MAX_HEIGHT);
        self.render_scaled_region(self.bounds, target_width, target_height)
    }

    /// 生成恒定 O(1) 尺寸、始终聚焦当前活跃二维视口的实时预览图，绝不调用 `materialize()`。
    pub(super) fn preview_viewport_pixels(
        &self,
        active_origin: (i64, i64),
        max_width: u32,
        max_height: u32,
    ) -> Result<RgbaImage, CaptureError> {
        if max_width == 0 || max_height == 0 {
            return Err(CaptureError::LongshotResourceLimit);
        }
        let (canvas_w, canvas_h) = self.dimensions()?;
        validate_dimensions(canvas_w, canvas_h)?;
        let active = Rect {
            left: active_origin.0,
            top: active_origin.1,
            right: active_origin
                .0
                .checked_add(i64::from(self.frame_width))
                .ok_or(CaptureError::LongshotResourceLimit)?,
            bottom: active_origin
                .1
                .checked_add(i64::from(self.frame_height))
                .ok_or(CaptureError::LongshotResourceLimit)?,
        };

        if canvas_w == self.frame_width {
            let target_w = canvas_w.min(max_width).max(1);
            let scaled_full_h = scaled_height(canvas_h, target_w, canvas_w)?;
            if scaled_full_h <= max_height {
                return self.render_scaled_region(self.bounds, target_w, scaled_full_h);
            }

            // 超过侧边栏可视高度时，只切片渲染靠近当前活跃视口的一段纵带。
            let slice_h = u64::from(max_height)
                .checked_mul(u64::from(canvas_w))
                .ok_or(CaptureError::LongshotResourceLimit)?
                .div_ceil(u64::from(target_w))
                .min(u64::from(canvas_h));
            let slice_h_i64 =
                i64::try_from(slice_h).map_err(|_| CaptureError::LongshotResourceLimit)?;
            let (view_top, view_bottom) = anchor_interval(
                self.bounds.top,
                self.bounds.bottom,
                active.top,
                active.bottom,
                slice_h_i64,
                i64::from(self.frame_height),
            );
            let region = Rect {
                left: self.bounds.left,
                top: view_top,
                right: self.bounds.right,
                bottom: view_bottom,
            };
            let region_h = region.height()?;
            let target_h = scaled_height(region_h, target_w, canvas_w)?.min(max_height);
            return self.render_scaled_region(region, target_w, target_h);
        }

        // 横向或二维展开画布：保持至少单帧可读比例的一半，并在 X/Y 双轴同时锚定当前活跃视口。
        let fit_scale = (f64::from(max_width) / f64::from(canvas_w))
            .min(f64::from(max_height) / f64::from(canvas_h))
            .min(1.0);
        let frame_fit_scale = (f64::from(max_width) / f64::from(self.frame_width))
            .min(f64::from(max_height) / f64::from(self.frame_height))
            .min(1.0);
        let min_readable_scale = frame_fit_scale * 0.5;
        if fit_scale >= min_readable_scale {
            let target_w = (f64::from(canvas_w) * fit_scale)
                .round()
                .clamp(1.0, f64::from(max_width)) as u32;
            let target_h = (f64::from(canvas_h) * fit_scale)
                .round()
                .clamp(1.0, f64::from(max_height)) as u32;
            return self.render_scaled_region(self.bounds, target_w, target_h);
        }

        let scale = min_readable_scale;
        let slice_w = (f64::from(max_width) / scale)
            .ceil()
            .clamp(f64::from(self.frame_width), f64::from(canvas_w)) as i64;
        let slice_h = (f64::from(max_height) / scale)
            .ceil()
            .clamp(f64::from(self.frame_height), f64::from(canvas_h)) as i64;
        let (view_left, view_right) = anchor_interval(
            self.bounds.left,
            self.bounds.right,
            active.left,
            active.right,
            slice_w,
            i64::from(self.frame_width),
        );
        let (view_top, view_bottom) = anchor_interval(
            self.bounds.top,
            self.bounds.bottom,
            active.top,
            active.bottom,
            slice_h,
            i64::from(self.frame_height),
        );
        let region = Rect {
            left: view_left,
            top: view_top,
            right: view_right,
            bottom: view_bottom,
        };
        let region_w = region.width()?;
        let region_h = region.height()?;
        let target_w = (f64::from(region_w) * scale)
            .round()
            .clamp(1.0, f64::from(max_width)) as u32;
        let target_h = (f64::from(region_h) * scale)
            .round()
            .clamp(1.0, f64::from(max_height)) as u32;
        self.render_scaled_region(region, target_w, target_h)
    }

    fn render_scaled_region(
        &self,
        region: Rect,
        target_w: u32,
        target_h: u32,
    ) -> Result<RgbaImage, CaptureError> {
        let region_w = region.width()?;
        let region_h = region.height()?;
        let mut output = RgbaImage::from_pixel(target_w, target_h, Rgba([0, 0, 0, 0]));
        let region_w_u64 = u64::from(region_w);
        let region_h_u64 = u64::from(region_h);
        let target_w_u64 = u64::from(target_w);
        let target_h_u64 = u64::from(target_h);

        for frame in self.frames.iter().rev() {
            for &piece in &frame.visible_pieces {
                let Some(vis) = piece.intersection(region) else {
                    continue;
                };
                let rel_left = u64::try_from(vis.left - region.left).unwrap_or(0);
                let rel_right = u64::try_from(vis.right - region.left).unwrap_or(region_w_u64);
                let rel_top = u64::try_from(vis.top - region.top).unwrap_or(0);
                let rel_bottom = u64::try_from(vis.bottom - region.top).unwrap_or(region_h_u64);

                let tx_start = ((rel_left * target_w_u64) / region_w_u64).saturating_sub(1) as u32;
                let tx_end = ((rel_right * target_w_u64).div_ceil(region_w_u64) + 1)
                    .min(target_w_u64) as u32;
                let ty_start = ((rel_top * target_h_u64) / region_h_u64).saturating_sub(1) as u32;
                let ty_end = ((rel_bottom * target_h_u64).div_ceil(region_h_u64) + 1)
                    .min(target_h_u64) as u32;

                for ty in ty_start..ty_end {
                    let cy_offset = (((u64::from(ty) * 2 + 1) * region_h_u64) / (target_h_u64 * 2))
                        .min(region_h_u64 - 1);
                    let cy = region.top + cy_offset as i64;
                    if cy < vis.top || cy >= vis.bottom {
                        continue;
                    }
                    let src_y = (cy - frame.image_rect.top) as u32;
                    for tx in tx_start..tx_end {
                        let cx_offset = (((u64::from(tx) * 2 + 1) * region_w_u64)
                            / (target_w_u64 * 2))
                            .min(region_w_u64 - 1);
                        let cx = region.left + cx_offset as i64;
                        if !vis.contains_point(cx, cy) {
                            continue;
                        }
                        let src_x = (cx - frame.image_rect.left) as u32;
                        output.put_pixel(tx, ty, *frame.image.get_pixel(src_x, src_y));
                    }
                }
            }
        }
        Ok(output)
    }

    pub(super) fn materialize(&self) -> Result<RgbaImage, CaptureError> {
        let (width, height) = self.dimensions()?;
        validate_dimensions(width, height)?;
        let mut output = RgbaImage::from_pixel(width, height, Rgba([0, 0, 0, 0]));
        // 后提交帧先画，较早帧只覆盖其未剪裁部分；同轴与同带各帧按接缝无重叠拼接，消除顶底及边栏重影。
        for frame in self.frames.iter().rev() {
            for &vis in &frame.visible_pieces {
                let vis_w = vis.width()?;
                let vis_h = vis.height()?;
                if vis_w == 0 || vis_h == 0 {
                    continue;
                }
                let src_x = u32::try_from(vis.left - frame.image_rect.left)
                    .map_err(|_| CaptureError::LongshotResourceLimit)?;
                let src_y = u32::try_from(vis.top - frame.image_rect.top)
                    .map_err(|_| CaptureError::LongshotResourceLimit)?;
                let dst_x = i64::from(
                    u32::try_from(vis.left - self.bounds.left)
                        .map_err(|_| CaptureError::LongshotResourceLimit)?,
                );
                let dst_y = i64::from(
                    u32::try_from(vis.top - self.bounds.top)
                        .map_err(|_| CaptureError::LongshotResourceLimit)?,
                );
                if src_x == 0
                    && src_y == 0
                    && vis_w == frame.image.width()
                    && vis_h == frame.image.height()
                {
                    image::imageops::replace(&mut output, frame.image.as_ref(), dst_x, dst_y);
                } else {
                    let view = imageops::crop_imm(frame.image.as_ref(), src_x, src_y, vis_w, vis_h);
                    image::imageops::replace(&mut output, &view.to_image(), dst_x, dst_y);
                }
            }
        }
        Ok(output)
    }

    fn is_covered(&self, rect: Rect) -> bool {
        let mut uncovered = vec![rect];
        for frame in &self.frames {
            let mut next = Vec::new();
            for candidate in uncovered {
                subtract_rect(candidate, frame.coverage_rect, &mut next);
            }
            if next.is_empty() {
                return true;
            }
            if next.len() > MAX_FRAMES * MAX_FRAMES {
                return false;
            }
            uncovered = next;
        }
        false
    }
}

fn rect_contains_rect(outer: Rect, inner: Rect) -> bool {
    inner.left >= inner.right
        || inner.top >= inner.bottom
        || (inner.left >= outer.left
            && inner.right <= outer.right
            && inner.top >= outer.top
            && inner.bottom <= outer.bottom)
}

fn bounding_rect(pieces: &[Rect]) -> Option<Rect> {
    pieces
        .iter()
        .copied()
        .filter(|rect| rect.left < rect.right && rect.top < rect.bottom)
        .reduce(Rect::union)
}

fn non_empty_rect_vec(rect: Rect) -> Vec<Rect> {
    if rect.left < rect.right && rect.top < rect.bottom {
        vec![rect]
    } else {
        Vec::new()
    }
}

fn subtract_pieces(pieces: &[Rect], cut: Rect) -> Vec<Rect> {
    let mut out = Vec::with_capacity(pieces.len() + 2);
    for &piece in pieces {
        subtract_rect(piece, cut, &mut out);
    }
    out
}

fn upsert_staged_clip(staged: &mut Vec<(usize, Vec<Rect>)>, idx: usize, pieces: Vec<Rect>) {
    if let Some(slot) = staged.iter_mut().find(|(s_idx, _)| *s_idx == idx) {
        slot.1 = pieces;
    } else {
        staged.push((idx, pieces));
    }
}

fn is_covered_by_rects(mut uncovered: Vec<Rect>, pool: &[Rect]) -> bool {
    for &cover in pool {
        let mut next = Vec::new();
        for candidate in uncovered {
            subtract_rect(candidate, cover, &mut next);
        }
        if next.is_empty() {
            return true;
        }
        if next.len() > MAX_FRAMES * MAX_FRAMES {
            return false;
        }
        uncovered = next;
    }
    uncovered.is_empty()
}

fn anchor_interval(
    bounds_min: i64,
    bounds_max: i64,
    active_min: i64,
    active_max: i64,
    span: i64,
    frame_span: i64,
) -> (i64, i64) {
    let total = bounds_max - bounds_min;
    if span >= total {
        return (bounds_min, bounds_max);
    }
    let edge_tol = (frame_span / 4).max(1);
    let start = if active_max >= bounds_max - edge_tol {
        bounds_max - span
    } else if active_min <= bounds_min + edge_tol {
        bounds_min
    } else {
        let center = (active_min + active_max) / 2;
        (center - span / 2).clamp(bounds_min, bounds_max - span)
    };
    (start, (start + span).min(bounds_max))
}

#[derive(Clone, Copy)]
struct AxisSeamSpan {
    cov_min: i64,
    cov_max: i64,
    vis_min: i64,
    vis_max: i64,
}

fn compute_axis_seam_interval(
    prev: AxisSeamSpan,
    next: AxisSeamSpan,
    guard_min: u32,
    guard_max: u32,
) -> Option<((i64, i64), (i64, i64))> {
    let ov_min = prev.cov_min.max(next.cov_min);
    let ov_max = prev.cov_max.min(next.cov_max);
    let overlap = ov_max - ov_min;
    if overlap <= 1 {
        return None;
    }
    let guard_a = i64::from(guard_min);
    let guard_b = i64::from(guard_max);
    let offset = if guard_a + guard_b < overlap {
        (overlap / 2).clamp(guard_a, overlap - guard_b)
    } else {
        overlap / 2
    };
    let raw_seam = ov_min + offset;
    if next.cov_min > prev.cov_min {
        let seam = raw_seam.clamp(prev.vis_min, ov_max);
        Some((
            (prev.vis_min, prev.vis_max.min(seam)),
            (next.vis_min.max(seam), next.vis_max),
        ))
    } else {
        let seam = raw_seam.clamp(ov_min, prev.vis_max);
        Some((
            (prev.vis_min.max(seam), prev.vis_max),
            (next.vis_min, next.vis_max.min(seam)),
        ))
    }
}

fn compute_vertical_seam(
    prev_cov: Rect,
    prev_vis: Rect,
    next_cov: Rect,
    next_vis: Rect,
    margins: SeamMargins,
) -> Option<(Rect, Rect)> {
    let ((prev_top, prev_bottom), (next_top, next_bottom)) = compute_axis_seam_interval(
        AxisSeamSpan {
            cov_min: prev_cov.top,
            cov_max: prev_cov.bottom,
            vis_min: prev_vis.top,
            vis_max: prev_vis.bottom,
        },
        AxisSeamSpan {
            cov_min: next_cov.top,
            cov_max: next_cov.bottom,
            vis_min: next_vis.top,
            vis_max: next_vis.bottom,
        },
        margins.top,
        margins.bottom,
    )?;
    Some((
        Rect {
            top: prev_top,
            bottom: prev_bottom,
            ..prev_vis
        },
        Rect {
            top: next_top,
            bottom: next_bottom,
            ..next_vis
        },
    ))
}

fn compute_horizontal_seam(
    prev_cov: Rect,
    prev_vis: Rect,
    next_cov: Rect,
    next_vis: Rect,
    margins: SeamMargins,
) -> Option<(Rect, Rect)> {
    let ((prev_left, prev_right), (next_left, next_right)) = compute_axis_seam_interval(
        AxisSeamSpan {
            cov_min: prev_cov.left,
            cov_max: prev_cov.right,
            vis_min: prev_vis.left,
            vis_max: prev_vis.right,
        },
        AxisSeamSpan {
            cov_min: next_cov.left,
            cov_max: next_cov.right,
            vis_min: next_vis.left,
            vis_max: next_vis.right,
        },
        margins.left,
        margins.right,
    )?;
    Some((
        Rect {
            left: prev_left,
            right: prev_right,
            ..prev_vis
        },
        Rect {
            left: next_left,
            right: next_right,
            ..next_vis
        },
    ))
}

fn frame_raw_bytes(image: &RgbaImage) -> Result<u64, CaptureError> {
    checked_pixel_count(image.width(), image.height())?
        .checked_mul(RGBA_BYTES_PER_PIXEL)
        .ok_or(CaptureError::LongshotResourceLimit)
}

fn subtract_rect(source: Rect, cover: Rect, output: &mut Vec<Rect>) {
    let Some(overlap) = source.intersection(cover) else {
        output.push(source);
        return;
    };
    if source.top < overlap.top {
        output.push(Rect {
            bottom: overlap.top,
            ..source
        });
    }
    if overlap.bottom < source.bottom {
        output.push(Rect {
            top: overlap.bottom,
            ..source
        });
    }
    if source.left < overlap.left {
        output.push(Rect {
            top: overlap.top,
            right: overlap.left,
            bottom: overlap.bottom,
            ..source
        });
    }
    if overlap.right < source.right {
        output.push(Rect {
            left: overlap.right,
            top: overlap.top,
            bottom: overlap.bottom,
            ..source
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: u32, height: u32, value: u8) -> Arc<RgbaImage> {
        Arc::new(RgbaImage::from_pixel(
            width,
            height,
            Rgba([value, 0, 0, 255]),
        ))
    }

    #[test]
    fn extends_in_all_directions_and_preserves_earlier_overlap() {
        let mut canvas = LongshotCanvas::start(solid(8, 8, 1)).unwrap();
        assert_eq!(
            canvas.append(solid(8, 8, 2), 0, 4).unwrap(),
            CanvasAppend::Committed
        );
        assert_eq!(
            canvas.append(solid(8, 8, 3), 4, 4).unwrap(),
            CanvasAppend::Committed
        );
        assert_eq!(
            canvas.append(solid(8, 8, 4), -4, -4).unwrap(),
            CanvasAppend::Committed
        );
        assert_eq!(canvas.dimensions().unwrap(), (16, 16));
        assert_eq!(canvas.offset(), (-4, -4));

        let png = canvas.finish_png().unwrap();
        let image = image::load_from_memory(&png).unwrap().into_rgba8();
        assert_eq!(image.get_pixel(4, 4).0[0], 1, "首帧必须覆盖后续重叠像素");
        assert_eq!(image.get_pixel(0, 0).0[0], 4);
        assert_eq!(image.get_pixel(15, 15).0[0], 3);
    }

    #[test]
    fn revisit_does_not_commit_and_undo_only_removes_latest_commit() {
        let first = solid(8, 8, 1);
        let mut canvas = LongshotCanvas::start(Arc::clone(&first)).unwrap();
        assert_eq!(
            canvas.append(solid(8, 8, 2), 0, 4).unwrap(),
            CanvasAppend::Committed
        );
        assert_eq!(
            canvas.append(solid(8, 8, 9), 0, 0).unwrap(),
            CanvasAppend::Revisited
        );
        assert_eq!(canvas.frame_count(), 2);
        let restored = canvas.undo().unwrap().unwrap();
        assert_eq!((restored.1, restored.2), (0, 0));
        assert!(Arc::ptr_eq(&restored.0, &first));
        assert_eq!(canvas.frame_count(), 1);
        assert_eq!(canvas.dimensions().unwrap(), (8, 8));
        assert!(canvas.undo().unwrap().is_none());
    }

    #[test]
    fn fills_a_hole_even_when_bounds_do_not_expand() {
        let mut canvas = LongshotCanvas::start(solid(8, 8, 1)).unwrap();
        canvas.append(solid(8, 8, 2), 8, 0).unwrap();
        canvas.append(solid(8, 8, 3), 0, 8).unwrap();
        canvas.append(solid(8, 8, 4), 8, 8).unwrap();
        assert_eq!(canvas.dimensions().unwrap(), (16, 16));
        assert_eq!(
            canvas.append(solid(8, 8, 5), 4, 4).unwrap(),
            CanvasAppend::Revisited,
            "四个已提交矩形已经联合覆盖中心"
        );
    }

    #[test]
    fn midpoint_seam_eliminates_both_sticky_header_and_sticky_footer_ghosting() {
        // 高度 100，顶栏 12px，底栏 12px；步进 40px（重叠 60px，中点接缝 y=30）
        let make_frame = |scroll_y: u32| -> Arc<RgbaImage> {
            Arc::new(RgbaImage::from_fn(40, 100, |_x, y| {
                if y < 12 {
                    Rgba([200, 10, 10, 255]) // Sticky Header
                } else if y >= 88 {
                    Rgba([10, 10, 200, 255]) // Sticky Footer
                } else {
                    let abs_y = scroll_y + y;
                    Rgba([20, (abs_y & 0xff) as u8, 80, 255]) // 滚动正文
                }
            }))
        };
        let mut canvas = LongshotCanvas::start(make_frame(0)).unwrap();
        let margins = SeamMargins {
            top: 12,
            bottom: 12,
            left: 0,
            right: 0,
        };
        canvas
            .append_with_margins(make_frame(40), 0, 40, margins)
            .unwrap();
        canvas
            .append_with_margins(make_frame(80), 0, 80, margins)
            .unwrap();
        let stitched = canvas.materialize().unwrap();
        assert_eq!(stitched.height(), 180);
        // 顶栏只保留在 y=0..12
        assert_eq!(stitched.get_pixel(10, 5).0, [200, 10, 10, 255]);
        // 正文区 y=12..168 严禁出现任何红(顶栏)或蓝(底栏)重影
        for y in 12..168 {
            assert_eq!(
                stitched.get_pixel(10, y).0,
                [20, (y & 0xff) as u8, 80, 255],
                "第 {y} 行出现固定顶栏/底栏重影"
            );
        }
        // 底栏只保留在末帧最底 y=168..180
        assert_eq!(stitched.get_pixel(10, 175).0, [10, 10, 200, 255]);
    }

    #[test]
    fn compacts_old_single_axis_frames_so_40_frames_of_1080p_fit_within_256_mib() {
        let make = || Arc::new(RgbaImage::from_pixel(1920, 1080, Rgba([12, 34, 56, 255])));
        let mut canvas = LongshotCanvas::start(make()).unwrap();
        for idx in 1..40 {
            canvas
                .append(make(), 0, i64::from(idx * 324))
                .expect("单轴条带压缩应使 40 帧 1080p（30% 步进）稳居 256 MiB 以内");
        }
        assert_eq!(canvas.frame_count(), 40);
        assert_eq!(canvas.dimensions().unwrap(), (1920, 1080 + 39 * 324));
        // 最近 4 帧保留完整尺寸且可连续撤销，预览维持 O(1) 有界视口输出
        assert!(canvas.can_undo());
        let preview = canvas
            .preview_viewport_pixels((0, i64::from(39 * 324)), 160, 480)
            .unwrap();
        assert_eq!(preview.dimensions(), (160, 480));
        assert!(canvas.undo().unwrap().is_some());
    }

    #[test]
    fn reversing_past_origin_clips_origin_sticky_header_and_supports_undo() {
        let make_frame = |scroll_y: i64| -> Arc<RgbaImage> {
            Arc::new(RgbaImage::from_fn(40, 100, |_x, y| {
                if y < 12 {
                    Rgba([200, 10, 10, 255])
                } else if y >= 88 {
                    Rgba([10, 10, 200, 255])
                } else {
                    let abs_y = scroll_y + i64::from(y) + 100;
                    Rgba([20, (abs_y & 0xff) as u8, 80, 255])
                }
            }))
        };
        let mut canvas = LongshotCanvas::start(make_frame(0)).unwrap();
        let margins = SeamMargins {
            top: 12,
            bottom: 12,
            left: 0,
            right: 0,
        };
        canvas
            .append_with_margins(make_frame(40), 0, 40, margins)
            .unwrap();
        canvas
            .append_with_margins(make_frame(80), 0, 80, margins)
            .unwrap();
        // 越过原点回滚至 -40：必须裁掉原点首帧 (0,0) 的旧顶栏，避免正文 y=0..12 出现顶栏重影
        canvas
            .append_with_margins(make_frame(-40), 0, -40, margins)
            .unwrap();
        assert_eq!(canvas.dimensions().unwrap(), (40, 220));
        assert_eq!(canvas.offset(), (0, -40));

        let stitched = canvas.materialize().unwrap();
        assert_eq!(stitched.get_pixel(10, 5).0, [200, 10, 10, 255]);
        for img_y in 12..208 {
            let canvas_y = i64::from(img_y) - 40;
            let expected_g = ((canvas_y + 100) & 0xff) as u8;
            assert_eq!(
                stitched.get_pixel(10, img_y).0,
                [20, expected_g, 80, 255],
                "canvas_y={canvas_y} 出现顶栏/底栏重影"
            );
        }
        assert_eq!(stitched.get_pixel(10, 214).0, [10, 10, 200, 255]);

        // 撤销向上的跨原点提交后应精准恢复首帧 (0,0) 的 visible，使新顶部仍完整保留顶栏
        assert!(canvas.can_undo());
        canvas.undo().unwrap().expect("撤销应成功");
        assert_eq!(canvas.dimensions().unwrap(), (40, 180));
        assert_eq!(canvas.offset(), (0, 0));
        let restored = canvas.materialize().unwrap();
        assert_eq!(restored.get_pixel(10, 5).0, [200, 10, 10, 255]);
    }

    #[test]
    fn multi_axis_2d_loop_preserves_midpoint_seams_zero_holes_and_undo() {
        let make_frame = |ox: i64, oy: i64| -> Arc<RgbaImage> {
            Arc::new(RgbaImage::from_fn(100, 100, |x, y| {
                if y < 10 {
                    Rgba([220, 20, 20, 255])
                } else if y >= 90 {
                    Rgba([20, 20, 220, 255])
                } else if x < 10 {
                    Rgba([220, 200, 20, 255])
                } else if x >= 90 {
                    Rgba([200, 20, 220, 255])
                } else {
                    let ax = (ox + i64::from(x)) as u8;
                    let ay = (oy + i64::from(y)) as u8;
                    Rgba([30, ax, ay, 255])
                }
            }))
        };
        let margins = SeamMargins {
            top: 10,
            bottom: 10,
            left: 10,
            right: 10,
        };
        let mut canvas = LongshotCanvas::start(make_frame(0, 0)).unwrap();
        canvas
            .append_with_margins(make_frame(0, 40), 0, 40, margins)
            .unwrap();
        canvas
            .append_with_margins(make_frame(40, 40), 40, 40, margins)
            .unwrap();
        canvas
            .append_with_margins(make_frame(40, 0), 40, 0, margins)
            .unwrap();

        let stitched = canvas.materialize().unwrap();
        assert_eq!(stitched.dimensions(), (140, 140));
        for y in 10..130 {
            for x in 10..130 {
                let pixel = stitched.get_pixel(x, y).0;
                assert_eq!(pixel[3], 255, "2D 回环内部 ({x}, {y}) 出现透明空洞");
                assert_eq!(
                    pixel,
                    [30, x as u8, y as u8, 255],
                    "2D 回环 ({x}, {y}) 出现固定栏重影或错位"
                );
            }
        }
        assert!(canvas.can_undo());
        canvas.undo().unwrap().expect("2D 回环撤销应成功");
        assert_eq!(canvas.frame_count(), 3);
    }

    #[test]
    fn multi_axis_compaction_keeps_undo_safe_and_stays_within_budget() {
        let make = || Arc::new(RgbaImage::from_pixel(1920, 1080, Rgba([12, 34, 56, 255])));
        let mut canvas = LongshotCanvas::start(make()).unwrap();
        for idx in 1..=5 {
            canvas.append(make(), 0, i64::from(idx * 324)).unwrap();
        }
        canvas.append(make(), 400, i64::from(5 * 324)).unwrap();
        for idx in 6..=30 {
            canvas
                .append(make(), 400, i64::from(idx * 324))
                .expect("多轴转向后仍应压缩安全窗口外历史帧以维持 256 MiB 上限以内");
        }
        assert_eq!(canvas.frame_count(), 32);
        assert!(canvas.can_undo());
        assert!(canvas.undo().unwrap().is_some());
    }

    #[test]
    fn preview_viewport_tracks_horizontal_and_2d_active_cursor() {
        let make_tile = |ox: i64| -> Arc<RgbaImage> {
            let color = if ox == 0 {
                [220, 40, 40, 255]
            } else if ox >= 2000 {
                [40, 220, 40, 255]
            } else {
                [40, 80, 220, 255]
            };
            Arc::new(RgbaImage::from_pixel(320, 240, Rgba(color)))
        };
        let mut canvas = LongshotCanvas::start(make_tile(0)).unwrap();
        for step in (200..=2000).step_by(200) {
            canvas.append(make_tile(step), step, 0).unwrap();
        }
        assert_eq!(canvas.dimensions().unwrap(), (2320, 240));

        // 锚点在右端：预览应保持可读高度 (>=48px) 并呈现右端绿色
        let right_vp = canvas.preview_viewport_pixels((2000, 0), 160, 480).unwrap();
        assert!(right_vp.height() >= 48, "height={}", right_vp.height());
        let rx = right_vp.width() - 4;
        let ry = right_vp.height() / 2;
        assert_eq!(right_vp.get_pixel(rx, ry).0, [40, 220, 40, 255]);

        // 锚点回到左端：预览应随视口左移呈现左端红色
        let left_vp = canvas.preview_viewport_pixels((0, 0), 160, 480).unwrap();
        assert_eq!(
            left_vp.get_pixel(4, left_vp.height() / 2).0,
            [220, 40, 40, 255]
        );
    }
}
