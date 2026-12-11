//! 基于 Diff ROI、方向梯度投影、2D 相位相关与变化像素掩码的长截图视觉配准引擎。
//!
//! 专治真实桌面 UI（大面积纯白/纯暗背景、固定侧栏/页眉、水平文字行间隙、局部横滚容器）
//! 下水平与全向滚动配准失准问题。

use super::{validate_dimensions, CaptureError};
use image::RgbaImage;
use std::f32::consts::PI;

const DIFF_PIXEL_THRESHOLD: u8 = 8;
const EDGE_PIXEL_THRESHOLD: u16 = 12;
const BAD_PIXEL_TOL: u8 = 14;
const NMS_EXCLUSION_RADIUS: usize = 3;

const VERIFY_COLS: usize = 96;
const VERIFY_ROWS: usize = 72;
const VERIFY_TILES_X: usize = 8;
const VERIFY_TILES_Y: usize = 6;
const RETAINED_BUCKET_RATIO: f64 = 0.80;

const MASKED_LUMA_THRESHOLD: f64 = 16.0 / 255.0;
const MASKED_GRAD_THRESHOLD: f64 = 24.0 / 255.0;
const MASKED_BAD_RATIO_MAX: f64 = 0.14;
const AMBIGUITY_MARGIN: f64 = 0.08;
const AXIS_HYSTERESIS_ABSOLUTE: f32 = 0.002;
const AXIS_HYSTERESIS_RATIO: f32 = 1.15;
const DIRECTION_AMBIGUITY_MARGIN: f32 = 0.05;
const CROSS_AXIS_REFINE_MAX: i32 = 4;

const MAX_1D_PEAKS: usize = 10;
const MAX_2D_PEAKS: usize = 8;
const MAX_2D_PHASE_AREA: usize = 16_384;

pub(super) const MIN_WIDTH: u32 = 8;
pub(super) const MIN_HEIGHT: u32 = 24;
pub(super) const MAX_ESTIMATE_HEIGHT: u32 = 16_384;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollAxis {
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollDirection {
    Up,
    Down,
    Left,
    Right,
}

impl ScrollDirection {
    pub(super) fn axis(self) -> ScrollAxis {
        match self {
            Self::Up | Self::Down => ScrollAxis::Vertical,
            Self::Left | Self::Right => ScrollAxis::Horizontal,
        }
    }
}

/// 邻接两帧对齐结果，供画布按位移和接缝裁剪拼接。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlapEstimate {
    pub overlap_rows: u32,
    pub displacement_rows: u32,
    pub score: f32,
    pub confidence: f32,
    pub sampled_width: u32,
    pub sampled_rows: u32,
    pub delta_x: i32,
    pub delta_y: i32,
    pub direction: ScrollDirection,
}

/// 缓存单帧灰度平面，避免同一帧多次重算 BT.601 灰度与边缘密度。
#[derive(Clone)]
pub(super) struct LumaPlane {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl LumaPlane {
    pub(super) fn from_rgba(image: &RgbaImage) -> Result<Self, CaptureError> {
        let width =
            usize::try_from(image.width()).map_err(|_| CaptureError::LongshotResourceLimit)?;
        let height =
            usize::try_from(image.height()).map_err(|_| CaptureError::LongshotResourceLimit)?;
        let pixels = width
            .checked_mul(height)
            .ok_or(CaptureError::LongshotResourceLimit)?;
        let mut data = Vec::new();
        data.try_reserve_exact(pixels)
            .map_err(|_| CaptureError::LongshotAllocationFailed)?;

        for pixel in image.as_raw().as_chunks::<4>().0 {
            let value = (u16::from(pixel[0]) * 77
                + u16::from(pixel[1]) * 150
                + u16::from(pixel[2]) * 29
                + 128)
                >> 8;
            data.push(value as u8);
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    #[inline]
    pub(super) fn at(&self, x: usize, y: usize) -> u8 {
        self.data[y * self.width + x]
    }

    /// 计算对齐窗口局部梯度，右边界与下边界严格不借取窗口外像素。
    #[inline]
    fn grad_at(&self, x: usize, y: usize, limit_x: usize, limit_y: usize) -> u16 {
        let center = self.at(x, y);
        let right = if x + 1 < limit_x {
            u16::from(center.abs_diff(self.at(x + 1, y)))
        } else {
            0
        };
        let down = if y + 1 < limit_y {
            u16::from(center.abs_diff(self.at(x, y + 1)))
        } else {
            0
        };
        right + down
    }

    fn has_sufficient_edges(&self) -> bool {
        if self.width < 2 || self.height < 2 {
            return false;
        }
        let step = if self.width * self.height > 1_000_000 {
            2
        } else {
            1
        };
        let mut edges = 0_usize;
        let mut sampled = 0_usize;
        let mut y = 0;
        while y < self.height {
            let has_down = y + 1 < self.height;
            let mut x = 0;
            while x < self.width {
                let c = self.at(x, y);
                let gx = if x + 1 < self.width {
                    u16::from(c.abs_diff(self.at(x + 1, y)))
                } else {
                    0
                };
                let gy = if has_down {
                    u16::from(c.abs_diff(self.at(x, y + 1)))
                } else {
                    0
                };
                if gx + gy >= EDGE_PIXEL_THRESHOLD {
                    edges += 1;
                }
                sampled += 1;
                x += step;
            }
            y += step;
        }
        let min_edges = (sampled / 4000).clamp(16, 400).min(sampled.max(1));
        edges >= min_edges
    }

    /// 按原始分辨率边缘比例度量纹理强度，用于置信度输出。
    fn edge_density_score(&self, roi: &DiffRoi) -> f64 {
        let rw = roi.width();
        let rh = roi.height();
        if rw < 2 || rh < 2 {
            return 0.0;
        }
        let cols = rw.min(96);
        let rows = rh.min(64);
        let mut sum = 0_u64;
        for r in 0..rows {
            let y = roi.y0 + sample_position(r, rows, rh);
            for c in 0..cols {
                let x = roi.x0 + sample_position(c, cols, rw);
                sum += u64::from(self.grad_at(x, y, roi.x1, roi.y1));
            }
        }
        (sum as f64) / ((rows * cols) as f64 * 510.0)
    }
}

struct DiffRoi {
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
    active_cols: Vec<usize>,
    active_rows: Vec<usize>,
}

impl DiffRoi {
    #[inline]
    fn width(&self) -> usize {
        self.x1 - self.x0
    }

    #[inline]
    fn height(&self) -> usize {
        self.y1 - self.y0
    }
}

#[derive(Clone, Copy)]
struct MaskedMatch {
    dx: i32,
    dy: i32,
    luma_mae: f64,
    gradient_mae: f64,
    bad_ratio: f64,
    score: f64,
    sampled_rows: usize,
}

#[derive(Clone, Copy, Default)]
struct TileBucket {
    luma_sum: u64,
    gradient_sum: u64,
    bad_count: usize,
    count: usize,
    score: f64,
}

pub(super) fn validate_input_planes(prev: &LumaPlane, inc: &LumaPlane) -> Result<(), CaptureError> {
    if prev.width == 0 || prev.height == 0 || inc.width == 0 || inc.height == 0 {
        return Err(CaptureError::LongshotFrameEmpty);
    }
    let pw = u32::try_from(prev.width).map_err(|_| CaptureError::LongshotResourceLimit)?;
    let ph = u32::try_from(prev.height).map_err(|_| CaptureError::LongshotResourceLimit)?;
    let iw = u32::try_from(inc.width).map_err(|_| CaptureError::LongshotResourceLimit)?;
    let ih = u32::try_from(inc.height).map_err(|_| CaptureError::LongshotResourceLimit)?;
    validate_dimensions(pw, ph)?;
    validate_dimensions(iw, ih)?;
    if (prev.width, prev.height) != (inc.width, inc.height) {
        return Err(CaptureError::LongshotEstimateSizeMismatch);
    }
    if pw < MIN_WIDTH || ph < MIN_HEIGHT {
        return Err(CaptureError::LongshotEstimateTooSmall);
    }
    if ph > MAX_ESTIMATE_HEIGHT {
        return Err(CaptureError::LongshotResourceLimit);
    }
    Ok(())
}

/// 阶段 A：提取真实变化包围盒与活跃行列索引，并前置校验零变化 / 自周期 / 低纹理 / 骨架屏。
fn compute_diff_roi(prev: &LumaPlane, inc: &LumaPlane) -> Result<DiffRoi, CaptureError> {
    let w = prev.width;
    let h = prev.height;
    let step = if w * h > 2_500_000 { 2 } else { 1 };
    let tile_size = (w.max(h) / 32).clamp(8, 24);
    let tiles_x = w.div_ceil(tile_size);
    let tiles_y = h.div_ceil(tile_size);

    let mut tile_changed = vec![0_usize; tiles_x * tiles_y];
    let mut col_changed = vec![0_usize; w];
    let mut row_changed = vec![0_usize; h];
    let mut total_changed = 0_usize;

    let mut raw_x0 = w;
    let mut raw_x1 = 0_usize;
    let mut raw_y0 = h;
    let mut raw_y1 = 0_usize;

    let mut y = 0;
    while y < h {
        let ty = y / tile_size;
        let row_base = y * w;
        let mut x = 0;
        while x < w {
            if prev.data[row_base + x].abs_diff(inc.data[row_base + x]) >= DIFF_PIXEL_THRESHOLD {
                let tx = x / tile_size;
                tile_changed[ty * tiles_x + tx] += 1;
                col_changed[x] += 1;
                row_changed[y] += 1;
                total_changed += 1;
                raw_x0 = raw_x0.min(x);
                raw_x1 = raw_x1.max(x + 1);
                raw_y0 = raw_y0.min(y);
                raw_y1 = raw_y1.max(y + 1);
            }
            x += step;
        }
        y += step;
    }

    if total_changed < 8 {
        if !prev.has_sufficient_edges() || !inc.has_sufficient_edges() {
            return Err(CaptureError::LongshotEstimateLowTexture);
        }
        if is_self_periodic(prev) {
            return Err(CaptureError::LongshotEstimateAmbiguous);
        }
        return Err(CaptureError::LongshotEstimateNoExtension);
    }

    if !prev.has_sufficient_edges() || !inc.has_sufficient_edges() {
        return Err(CaptureError::LongshotEstimateLowTexture);
    }

    // 过滤与大面积滚动无关的孤立单格闪烁噪点（如固定栏内的闪烁光标）。
    let raw_active: Vec<bool> = tile_changed.iter().map(|&c| c > 0).collect();
    let tile_samples = (tile_size / step).max(1).pow(2);
    let mut kept_x0 = w;
    let mut kept_x1 = 0_usize;
    let mut kept_y0 = h;
    let mut kept_y1 = 0_usize;
    let mut kept_tiles = 0_usize;

    for ty in 0..tiles_y {
        for tx in 0..tiles_x {
            let idx = ty * tiles_x + tx;
            let count = tile_changed[idx];
            if count == 0 {
                continue;
            }
            let has_neighbor = has_active_tile_neighbor(&raw_active, tiles_x, tiles_y, tx, ty);
            let isolated_noise =
                !has_neighbor && count * 4 < tile_samples && count * 20 < total_changed;
            if !isolated_noise {
                kept_tiles += 1;
                kept_x0 = kept_x0.min(tx * tile_size);
                kept_x1 = kept_x1.max(((tx + 1) * tile_size).min(w));
                kept_y0 = kept_y0.min(ty * tile_size);
                kept_y1 = kept_y1.max(((ty + 1) * tile_size).min(h));
            }
        }
    }

    let (mut x0, mut x1, mut y0, mut y1) = if kept_tiles > 0 {
        (kept_x0, kept_x1, kept_y0, kept_y1)
    } else {
        (raw_x0, raw_x1, raw_y0, raw_y1)
    };

    // 向内紧贴到真实发生变化的首尾行列，避免固定侧栏紧邻边缘混入 ROI。
    while x0 < x1 && col_changed[x0] == 0 {
        x0 += 1;
    }
    while x1 > x0 && col_changed[x1 - 1] == 0 {
        x1 -= 1;
    }
    while y0 < y1 && row_changed[y0] == 0 {
        y0 += 1;
    }
    while y1 > y0 && row_changed[y1 - 1] == 0 {
        y1 -= 1;
    }

    if x1.saturating_sub(x0) < MIN_WIDTH as usize || y1.saturating_sub(y0) < MIN_WIDTH as usize {
        return Err(CaptureError::LongshotEstimateNoExtension);
    }

    // 骨架屏原地变高清或单帧纯色闪烁场景：ROI 内某一帧几乎无边缘则不属于视图平移。
    if !roi_has_edges(prev, x0, x1, y0, y1) || !roi_has_edges(inc, x0, x1, y0, y1) {
        return Err(CaptureError::LongshotEstimateLowSimilarity);
    }

    let mut active_cols: Vec<usize> = (x0..x1).filter(|&cx| col_changed[cx] > 0).collect();
    if active_cols.len() < 4 {
        active_cols = (x0..x1).collect();
    }
    let mut active_rows: Vec<usize> = (y0..y1).filter(|&ry| row_changed[ry] > 0).collect();
    if active_rows.len() < 4 {
        active_rows = (y0..y1).collect();
    }

    Ok(DiffRoi {
        x0,
        x1,
        y0,
        y1,
        active_cols,
        active_rows,
    })
}

fn has_active_tile_neighbor(
    active: &[bool],
    tiles_x: usize,
    tiles_y: usize,
    tx: usize,
    ty: usize,
) -> bool {
    let min_x = tx.saturating_sub(1);
    let max_x = (tx + 1).min(tiles_x - 1);
    let min_y = ty.saturating_sub(1);
    let max_y = (ty + 1).min(tiles_y - 1);
    for ny in min_y..=max_y {
        for nx in min_x..=max_x {
            if (nx != tx || ny != ty) && active[ny * tiles_x + nx] {
                return true;
            }
        }
    }
    false
}

fn roi_has_edges(plane: &LumaPlane, x0: usize, x1: usize, y0: usize, y1: usize) -> bool {
    let rw = x1 - x0;
    let rh = y1 - y0;
    if rw < 2 || rh < 2 {
        return false;
    }
    let step = if rw * rh > 500_000 { 2 } else { 1 };
    let mut edges = 0_usize;
    let mut y = y0;
    while y < y1 {
        let mut x = x0;
        while x < x1 {
            if plane.grad_at(x, y, x1, y1) >= EDGE_PIXEL_THRESHOLD {
                edges += 1;
                if edges >= 8 {
                    return true;
                }
            }
            x += step;
        }
        y += step;
    }
    false
}

/// 静止自周期性检查（在仅含前景边缘像素上评估），区分强周期重复纹理与普通静止桌面。
fn is_self_periodic(plane: &LumaPlane) -> bool {
    let w = plane.width;
    let h = plane.height;
    let max_dy = (h / 2).min(48);
    let max_dx = (w / 2).min(48);
    let cols = w.min(48);
    let rows = h.min(36);

    for dy in (NMS_EXCLUSION_RADIUS + 1)..=max_dy {
        if self_shift_matches_edges(plane, 0, dy, cols, rows) {
            return true;
        }
    }
    if w >= MIN_HEIGHT as usize {
        for dx in (NMS_EXCLUSION_RADIUS + 1)..=max_dx {
            if self_shift_matches_edges(plane, dx, 0, cols, rows) {
                return true;
            }
        }
    }
    false
}

fn self_shift_matches_edges(
    plane: &LumaPlane,
    dx: usize,
    dy: usize,
    cols: usize,
    rows: usize,
) -> bool {
    let Some(ov_w) = plane.width.checked_sub(dx) else {
        return false;
    };
    let Some(ov_h) = plane.height.checked_sub(dy) else {
        return false;
    };
    if ov_w < 4 || ov_h < 4 {
        return false;
    }
    let sc = cols.min(ov_w);
    let sr = rows.min(ov_h);
    let mut edge_count = 0_usize;
    let mut luma_sum = 0_u64;
    let mut grad_sum = 0_u64;

    for r in 0..sr {
        let iy = sample_position(r, sr, ov_h);
        let py = iy + dy;
        for c in 0..sc {
            let ix = sample_position(c, sc, ov_w);
            let px = ix + dx;
            let gp = plane.grad_at(px, py, plane.width, plane.height);
            let gi = plane.grad_at(ix, iy, ov_w, ov_h);
            let g_check_i = plane.grad_at(ix, iy, plane.width, plane.height);
            if gp < EDGE_PIXEL_THRESHOLD && g_check_i < EDGE_PIXEL_THRESHOLD {
                continue;
            }
            edge_count += 1;
            luma_sum += u64::from(plane.at(px, py).abs_diff(plane.at(ix, iy)));
            grad_sum += u64::from(plane.grad_at(px, py, dx + ov_w, dy + ov_h).abs_diff(gi));
        }
    }
    if edge_count < 8 {
        return false;
    }
    let luma_mae = luma_sum as f64 / (edge_count as f64 * 255.0);
    let grad_mae = grad_sum as f64 / (edge_count as f64 * 510.0);
    luma_mae < 0.01 && grad_mae < 0.01
}

/// 纯 Rust 原地迭代 Cooley-Tukey Radix-2 FFT（要求长度必为 2 的幂）。
fn fft_1d_inplace(buf: &mut [(f32, f32)], inverse: bool) {
    let n = buf.len();
    debug_assert!(n.is_power_of_two());
    if n <= 1 {
        return;
    }

    let mut j = 0_usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while (j & bit) != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            buf.swap(i, j);
        }
    }

    let sign = if inverse { 1.0_f32 } else { -1.0_f32 };
    let mut len = 2_usize;
    while len <= n {
        let half = len >> 1;
        let angle = sign * (2.0 * PI) / (len as f32);
        let (w_sin, w_cos) = angle.sin_cos();
        for start in (0..n).step_by(len) {
            let mut wr = 1.0_f32;
            let mut wi = 0.0_f32;
            for k in 0..half {
                let even = buf[start + k];
                let odd = buf[start + k + half];
                let tr = wr * odd.0 - wi * odd.1;
                let ti = wr * odd.1 + wi * odd.0;
                buf[start + k] = (even.0 + tr, even.1 + ti);
                buf[start + k + half] = (even.0 - tr, even.1 - ti);
                let next_wr = wr * w_cos - wi * w_sin;
                let next_wi = wr * w_sin + wi * w_cos;
                wr = next_wr;
                wi = next_wi;
            }
        }
        len <<= 1;
    }

    if inverse {
        let inv_n = 1.0_f32 / (n as f32);
        for sample in buf.iter_mut() {
            sample.0 *= inv_n;
            sample.1 *= inv_n;
        }
    }
}

/// 使用 1D FFT + 前缀和在 O(N log N) 内计算去均值窗口 ZNCC 全部 lag 峰值。
///
/// 返回 `d != 0` 的候选位移：正 `d` 表示 `a[i + d]` 对齐 `b[i]`。
fn propose_1d_zncc_peaks(
    a: &[f32],
    b: &[f32],
    min_overlap: usize,
    max_lag: usize,
    max_peaks: usize,
) -> Vec<i32> {
    let n = a.len().min(b.len());
    if n < 2 || min_overlap < 2 || max_lag == 0 || max_peaks == 0 {
        return Vec::new();
    }
    let effective_max = max_lag.min(n.saturating_sub(min_overlap));
    if effective_max == 0 {
        return Vec::new();
    }

    let m = (2 * n).next_power_of_two();
    let mut pa = vec![(0.0_f32, 0.0_f32); m];
    let mut pb = vec![(0.0_f32, 0.0_f32); m];
    for i in 0..n {
        pa[i].0 = a[i];
        pb[i].0 = b[i];
    }
    fft_1d_inplace(&mut pa, false);
    fft_1d_inplace(&mut pb, false);
    for k in 0..m {
        let ar = pa[k].0;
        let ai = pa[k].1;
        let br = pb[k].0;
        let bi = -pb[k].1; // conj(Q[k])
        pa[k] = (ar * br - ai * bi, ar * bi + ai * br);
    }
    fft_1d_inplace(&mut pa, true);

    let mut pref_a = Vec::with_capacity(n + 1);
    let mut pref_a2 = Vec::with_capacity(n + 1);
    let mut pref_b = Vec::with_capacity(n + 1);
    let mut pref_b2 = Vec::with_capacity(n + 1);
    pref_a.push(0.0_f64);
    pref_a2.push(0.0_f64);
    pref_b.push(0.0_f64);
    pref_b2.push(0.0_f64);
    for i in 0..n {
        let va = f64::from(a[i]);
        let vb = f64::from(b[i]);
        pref_a.push(pref_a[i] + va);
        pref_a2.push(pref_a2[i] + va * va);
        pref_b.push(pref_b[i] + vb);
        pref_b2.push(pref_b2[i] + vb * vb);
    }

    let mut pos_scored = Vec::with_capacity(effective_max);
    let mut neg_scored = Vec::with_capacity(effective_max);

    for lag in 1..=effective_max {
        let overlap = (n - lag) as f64;
        // lag > 0: a[lag..n] vs b[0..n - lag]
        if let Some(score) = window_zncc(
            f64::from(pa[lag].0),
            pref_a[n] - pref_a[lag],
            pref_a2[n] - pref_a2[lag],
            pref_b[n - lag],
            pref_b2[n - lag],
            overlap,
        ) {
            pos_scored.push((lag as i32, score));
        }

        // lag < 0 (-lag): a[0..n - lag] vs b[lag..n]
        if let Some(score) = window_zncc(
            f64::from(pa[m - lag].0),
            pref_a[n - lag],
            pref_a2[n - lag],
            pref_b[n] - pref_b[lag],
            pref_b2[n] - pref_b2[lag],
            overlap,
        ) {
            neg_scored.push((-(lag as i32), score));
        }
    }

    let cmp_desc = |left: &(i32, f64), right: &(i32, f64)| {
        right
            .1
            .total_cmp(&left.1)
            .then_with(|| left.0.abs().cmp(&right.0.abs()))
    };
    pos_scored.sort_unstable_by(cmp_desc);
    neg_scored.sort_unstable_by(cmp_desc);

    // 按全局最高相关度选取 Top-K 峰值（确保首位为全局最优，并尽量兼容正反两侧最优峰）。
    let mut combined = Vec::with_capacity(pos_scored.len() + neg_scored.len());
    combined.extend_from_slice(&pos_scored);
    combined.extend_from_slice(&neg_scored);
    combined.sort_unstable_by(cmp_desc);

    let mut selected: Vec<i32> = Vec::with_capacity(max_peaks);
    for &(lag, _) in &combined {
        if selected.len() >= max_peaks {
            break;
        }
        if selected
            .iter()
            .all(|&picked| picked.abs_diff(lag) > NMS_EXCLUSION_RADIUS as u32)
        {
            selected.push(lag);
        }
    }
    if let Some(&(best_pos, _)) = pos_scored.first() {
        if selected
            .iter()
            .all(|&picked| picked.abs_diff(best_pos) > NMS_EXCLUSION_RADIUS as u32)
        {
            if selected.len() >= max_peaks {
                selected.pop();
            }
            selected.push(best_pos);
        }
    }
    if let Some(&(best_neg, _)) = neg_scored.first() {
        if selected
            .iter()
            .all(|&picked| picked.abs_diff(best_neg) > NMS_EXCLUSION_RADIUS as u32)
        {
            if selected.len() >= max_peaks {
                selected.pop();
            }
            selected.push(best_neg);
        }
    }
    selected
}

#[inline]
fn window_zncc(
    dot: f64,
    sum_a: f64,
    sum_a2: f64,
    sum_b: f64,
    sum_b2: f64,
    len: f64,
) -> Option<f64> {
    if len < 2.0 {
        return None;
    }
    let var_a = (sum_a2 - (sum_a * sum_a) / len).max(0.0);
    let var_b = (sum_b2 - (sum_b * sum_b) / len).max(0.0);
    let denom = (var_a * var_b).sqrt();
    if denom <= 1e-6 {
        return None;
    }
    Some(((dot - (sum_a * sum_b) / len) / denom).clamp(-1.0, 1.0))
}

/// 阶段 B1：在 Diff ROI 内累积正交方向边缘梯度投影（屏蔽纯色背景与行间距/列间隙）。
fn propose_directional_1d_candidates(
    prev: &LumaPlane,
    inc: &LumaPlane,
    roi: &DiffRoi,
    horiz_allowed: bool,
) -> (Vec<i32>, Vec<i32>) {
    let rw = roi.width();
    let rh = roi.height();

    let mut prev_gx = vec![0.0_f32; rw.saturating_sub(1)];
    let mut inc_gx = vec![0.0_f32; rw.saturating_sub(1)];
    let mut prev_gy = vec![0.0_f32; rh.saturating_sub(1)];
    let mut inc_gy = vec![0.0_f32; rh.saturating_sub(1)];

    for ry in roi.y0..roi.y1 {
        let py = ry - roi.y0;
        let has_next_y = ry + 1 < roi.y1;
        let row_base = ry * prev.width;
        let next_row_base = (ry + 1) * prev.width;

        let mut prev_gy_acc = 0_u32;
        let mut inc_gy_acc = 0_u32;
        for rx in roi.x0..roi.x1 {
            let px = rx - roi.x0;
            let p_cur = prev.data[row_base + rx];
            let i_cur = inc.data[row_base + rx];
            if horiz_allowed && rx + 1 < roi.x1 {
                prev_gx[px] += f32::from(p_cur.abs_diff(prev.data[row_base + rx + 1]));
                inc_gx[px] += f32::from(i_cur.abs_diff(inc.data[row_base + rx + 1]));
            }
            if has_next_y {
                prev_gy_acc += u32::from(p_cur.abs_diff(prev.data[next_row_base + rx]));
                inc_gy_acc += u32::from(i_cur.abs_diff(inc.data[next_row_base + rx]));
            }
        }
        if has_next_y {
            prev_gy[py] = prev_gy_acc as f32;
            inc_gy[py] = inc_gy_acc as f32;
        }
    }

    let min_roi_w = (rw / 8).clamp(8, 64);
    let min_roi_h = (rh / 8).clamp(8, 64);
    let search_max_dx = prev
        .width
        .saturating_sub(min_evidence_rows(prev.width))
        .min(rw.saturating_sub(min_roi_w));
    let search_max_dy = prev
        .height
        .saturating_sub(min_evidence_rows(prev.height))
        .min(rh.saturating_sub(min_roi_h));

    let h_peaks = if horiz_allowed && prev_gx.len() >= 4 {
        propose_1d_zncc_peaks(
            &prev_gx,
            &inc_gx,
            min_roi_w.saturating_sub(1).max(3),
            search_max_dx,
            MAX_1D_PEAKS,
        )
    } else {
        Vec::new()
    };
    let v_peaks = if prev_gy.len() >= 4 {
        propose_1d_zncc_peaks(
            &prev_gy,
            &inc_gy,
            min_roi_h.saturating_sub(1).max(3),
            search_max_dy,
            MAX_1D_PEAKS,
        )
    } else {
        Vec::new()
    };
    (h_peaks, v_peaks)
}

/// 阶段 B2：基于盒式梯度 + Hann 窗的 2D 相位相关（O(N log N) 全向初搜，免疫纯色背景）。
fn propose_2d_phase_candidates(
    prev: &LumaPlane,
    inc: &LumaPlane,
    roi: &DiffRoi,
    search_max_dx: i32,
    search_max_dy: i32,
) -> Vec<(i32, i32)> {
    let rw = roi.width();
    let rh = roi.height();
    let mut nx = (rw / 4).clamp(32, 256).next_power_of_two().min(256);
    let mut ny = (rh / 4).clamp(32, 256).next_power_of_two().min(256);
    while nx * ny > MAX_2D_PHASE_AREA {
        if nx >= ny && nx > 32 {
            nx >>= 1;
        } else if ny > 32 {
            ny >>= 1;
        } else {
            break;
        }
    }

    let hann_x = hann_window(nx);
    let hann_y = hann_window(ny);

    let mut p_spec = build_grad_grid(prev, roi, nx, ny, &hann_x, &hann_y);
    let mut q_spec = build_grad_grid(inc, roi, nx, ny, &hann_x, &hann_y);

    fft_2d_inplace(&mut p_spec, nx, ny, false);
    fft_2d_inplace(&mut q_spec, nx, ny, false);

    let mut cross = Vec::with_capacity(nx * ny);
    let mut max_mag = 0.0_f32;
    for (&p, &q) in p_spec.iter().zip(q_spec.iter()) {
        let cr = p.0 * q.0 + p.1 * q.1;
        let ci = p.1 * q.0 - p.0 * q.1;
        let mag = cr.hypot(ci);
        max_mag = max_mag.max(mag);
        cross.push((cr, ci, mag));
    }
    let eps = (max_mag * 1e-6).max(1e-9);
    let mut corr_buf: Vec<(f32, f32)> = cross
        .into_iter()
        .map(|(cr, ci, mag)| {
            let denom = mag + eps;
            (cr / denom, ci / denom)
        })
        .collect();
    fft_2d_inplace(&mut corr_buf, nx, ny, true);

    let max_cdx = ((search_max_dx as f64) * (nx as f64) / (rw as f64)).ceil() as i32 + 1;
    let max_cdy = ((search_max_dy as f64) * (ny as f64) / (rh as f64)).ceil() as i32 + 1;

    let mut peaks = Vec::with_capacity(nx * ny);
    for iy in 0..ny {
        let cdy = if iy <= ny / 2 {
            iy as i32
        } else {
            iy as i32 - ny as i32
        };
        if cdy.abs() > max_cdy {
            continue;
        }
        let row = iy * nx;
        for ix in 0..nx {
            let cdx = if ix <= nx / 2 {
                ix as i32
            } else {
                ix as i32 - nx as i32
            };
            if (cdx == 0 && cdy == 0) || cdx.abs() > max_cdx {
                continue;
            }
            peaks.push((cdx, cdy, corr_buf[row + ix].0));
        }
    }
    peaks.sort_unstable_by(|left, right| right.2.total_cmp(&left.2));

    let mut grid_seeds: Vec<(i32, i32)> = Vec::with_capacity(MAX_2D_PEAKS);
    for (cdx, cdy, _) in peaks {
        if grid_seeds.len() >= MAX_2D_PEAKS {
            break;
        }
        if grid_seeds
            .iter()
            .all(|&(sx, sy)| sx.abs_diff(cdx) > 2 || sy.abs_diff(cdy) > 2)
        {
            grid_seeds.push((cdx, cdy));
        }
    }

    let step_x = (rw as f64) / (nx as f64);
    let step_y = (rh as f64) / (ny as f64);
    let init_step = (step_x.ceil().max(step_y.ceil()) as i32).max(1);
    let mut candidates = Vec::with_capacity(MAX_2D_PEAKS * 2);

    for (cdx, cdy) in grid_seeds {
        let dx0 = ((cdx as f64) * step_x)
            .round()
            .clamp(-(search_max_dx as f64), search_max_dx as f64) as i32;
        let dy0 = ((cdy as f64) * step_y)
            .round()
            .clamp(-(search_max_dy as f64), search_max_dy as f64) as i32;
        if (dx0 != 0 || dy0 != 0) && !candidates.contains(&(dx0, dy0)) {
            candidates.push((dx0, dy0));
        }
        let (rx, ry) = refine_2d_coarse_seed(
            prev,
            inc,
            roi,
            dx0,
            dy0,
            init_step,
            search_max_dx,
            search_max_dy,
        );
        if (rx != 0 || ry != 0) && !candidates.contains(&(rx, ry)) {
            candidates.push((rx, ry));
        }
    }
    candidates
}

fn hann_window(n: usize) -> Vec<f32> {
    if n <= 1 {
        return vec![1.0; n];
    }
    let denom = (n - 1) as f32;
    (0..n)
        .map(|i| 0.5 * (1.0 - ((2.0 * PI * (i as f32)) / denom).cos()))
        .collect()
}

fn build_grad_grid(
    plane: &LumaPlane,
    roi: &DiffRoi,
    nx: usize,
    ny: usize,
    hann_x: &[f32],
    hann_y: &[f32],
) -> Vec<(f32, f32)> {
    let rw = roi.width();
    let rh = roi.height();
    let step = if rw * rh > 1_500_000 { 2 } else { 1 };
    let mut grid = Vec::with_capacity(nx * ny);
    for (gy, &wy) in hann_y.iter().enumerate().take(ny) {
        let y_start = roi.y0 + (gy * rh) / ny;
        let y_end = (roi.y0 + ((gy + 1) * rh) / ny).max(y_start + 1).min(roi.y1);
        for (gx, &wx) in hann_x.iter().enumerate().take(nx) {
            let x_start = roi.x0 + (gx * rw) / nx;
            let x_end = (roi.x0 + ((gx + 1) * rw) / nx).max(x_start + 1).min(roi.x1);
            let mut sum = 0_u32;
            let mut count = 0_u32;
            let mut y = y_start;
            while y < y_end {
                let mut x = x_start;
                while x < x_end {
                    sum += u32::from(plane.grad_at(x, y, roi.x1, roi.y1));
                    count += 1;
                    x += step;
                }
                y += step;
            }
            let val = ((sum as f32) / (count.max(1) as f32 * 510.0)) * wy * wx;
            grid.push((val, 0.0));
        }
    }
    grid
}

fn fft_2d_inplace(buf: &mut [(f32, f32)], nx: usize, ny: usize, inverse: bool) {
    for row in buf.chunks_exact_mut(nx) {
        fft_1d_inplace(row, inverse);
    }
    let mut col = vec![(0.0_f32, 0.0_f32); ny];
    for x in 0..nx {
        for y in 0..ny {
            col[y] = buf[y * nx + x];
        }
        fft_1d_inplace(&mut col, inverse);
        for y in 0..ny {
            buf[y * nx + x] = col[y];
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn refine_2d_coarse_seed(
    prev: &LumaPlane,
    inc: &LumaPlane,
    roi: &DiffRoi,
    mut bx: i32,
    mut by: i32,
    init_step: i32,
    search_max_dx: i32,
    search_max_dy: i32,
) -> (i32, i32) {
    let mut step = (init_step / 2).max(1);
    loop {
        let mut best_score = f64::INFINITY;
        let mut best_pt = (bx, by);
        for oy in -2_i32..=2 {
            for ox in -2_i32..=2 {
                let cx = (bx + ox * step).clamp(-search_max_dx, search_max_dx);
                let cy = (by + oy * step).clamp(-search_max_dy, search_max_dy);
                if cx == 0 && cy == 0 {
                    continue;
                }
                if let Some(score) = probe_masked_2d(prev, inc, roi, cx, cy, step) {
                    if score < best_score {
                        best_score = score;
                        best_pt = (cx, cy);
                    }
                }
            }
        }
        bx = best_pt.0;
        by = best_pt.1;
        if step <= 1 {
            break;
        }
        step /= 2;
    }
    (bx, by)
}

fn probe_masked_2d(
    prev: &LumaPlane,
    inc: &LumaPlane,
    roi: &DiffRoi,
    dx: i32,
    dy: i32,
    scale: i32,
) -> Option<f64> {
    let (ix0, ix1, iy0, iy1) = roi_overlap_bounds(roi, dx, dy)?;
    let ov_w = ix1 - ix0;
    let ov_h = iy1 - iy0;
    if ov_w < (roi.width() / 8).clamp(8, 64) || ov_h < (roi.height() / 8).clamp(8, 64) {
        return None;
    }

    let cols = collect_sampled_axis(&roi.active_cols, ix0, ix1, 24);
    let rows = collect_sampled_axis(&roi.active_rows, iy0, iy1, 18);
    if cols.is_empty() || rows.is_empty() {
        return None;
    }

    let blur_r = if scale > 2 {
        usize::try_from((scale / 2).clamp(1, 3)).unwrap_or(1)
    } else {
        0
    };
    let px_max = (ix1 as i32 + dx) as usize;
    let py_max = (iy1 as i32 + dy) as usize;

    let mut eligible = 0_usize;
    let mut luma_sum = 0_u64;
    let mut grad_sum = 0_u64;

    for &iy in &rows {
        let py = (iy as i32 + dy) as usize;
        for &ix in &cols {
            let px = (ix as i32 + dx) as usize;
            let changed_p = prev.at(px, py).abs_diff(inc.at(px, py)) >= DIFF_PIXEL_THRESHOLD;
            let changed_q = prev.at(ix, iy).abs_diff(inc.at(ix, iy)) >= DIFF_PIXEL_THRESHOLD;
            if !changed_p && !changed_q {
                continue;
            }
            eligible += 1;
            let (pl, il) = if blur_r > 0 && ix + blur_r < ix1 && iy + blur_r < iy1 {
                let p_avg = (u16::from(prev.at(px, py))
                    + u16::from(prev.at(px + blur_r, py))
                    + u16::from(prev.at(px, py + blur_r))
                    + u16::from(prev.at(px + blur_r, py + blur_r)))
                    >> 2;
                let i_avg = (u16::from(inc.at(ix, iy))
                    + u16::from(inc.at(ix + blur_r, iy))
                    + u16::from(inc.at(ix, iy + blur_r))
                    + u16::from(inc.at(ix + blur_r, iy + blur_r)))
                    >> 2;
                (p_avg as u8, i_avg as u8)
            } else {
                (prev.at(px, py), inc.at(ix, iy))
            };
            luma_sum += u64::from(pl.abs_diff(il));
            grad_sum += u64::from(
                prev.grad_at(px, py, px_max, py_max)
                    .abs_diff(inc.grad_at(ix, iy, ix1, iy1)),
            );
        }
    }

    if eligible < 8 {
        return None;
    }
    let denom = eligible as f64;
    Some(0.7 * (luma_sum as f64 / (denom * 255.0)) + 0.3 * (grad_sum as f64 / (denom * 510.0)))
}

fn roi_overlap_bounds(roi: &DiffRoi, dx: i32, dy: i32) -> Option<(usize, usize, usize, usize)> {
    let x0 = i32::try_from(roi.x0).ok()?;
    let x1 = i32::try_from(roi.x1).ok()?;
    let y0 = i32::try_from(roi.y0).ok()?;
    let y1 = i32::try_from(roi.y1).ok()?;
    let ix0 = x0.max(x0 - dx);
    let ix1 = x1.min(x1 - dx);
    let iy0 = y0.max(y0 - dy);
    let iy1 = y1.min(y1 - dy);
    if ix1 <= ix0 || iy1 <= iy0 {
        return None;
    }
    Some((ix0 as usize, ix1 as usize, iy0 as usize, iy1 as usize))
}

fn collect_sampled_axis(axis: &[usize], start: usize, end: usize, limit: usize) -> Vec<usize> {
    let lo = axis.partition_point(|&v| v < start);
    let hi = axis.partition_point(|&v| v < end);
    let slice = &axis[lo..hi];
    if slice.len() <= limit {
        return slice.to_vec();
    }
    (0..limit)
        .map(|i| slice[sample_position(i, limit, slice.len())])
        .collect()
}

/// 阶段 C：仅针对 `D(p) || D(q)` 有效变化像素的掩码精排验证，杜绝纯色背景零误差注水。
fn verify_candidate_masked(
    prev: &LumaPlane,
    inc: &LumaPlane,
    roi: &DiffRoi,
    dx: i32,
    dy: i32,
) -> Option<MaskedMatch> {
    if dx == 0 && dy == 0 {
        return None;
    }
    let (ix0, ix1, iy0, iy1) = roi_overlap_bounds(roi, dx, dy)?;
    let ov_w = ix1 - ix0;
    let ov_h = iy1 - iy0;
    let min_roi_w = (roi.width() / 8).clamp(8, 64);
    let min_roi_h = (roi.height() / 8).clamp(8, 64);
    if ov_w < min_roi_w || ov_h < min_roi_h {
        return None;
    }

    let cols = collect_sampled_axis(&roi.active_cols, ix0, ix1, VERIFY_COLS);
    let rows = collect_sampled_axis(&roi.active_rows, iy0, iy1, VERIFY_ROWS);
    if cols.is_empty() || rows.is_empty() {
        return None;
    }

    let tiles_x = cols.len().clamp(1, VERIFY_TILES_X);
    let tiles_y = rows.len().clamp(1, VERIFY_TILES_Y);
    let mut buckets = vec![TileBucket::default(); tiles_x * tiles_y];
    let px_max = (ix1 as i32 + dx) as usize;
    let py_max = (iy1 as i32 + dy) as usize;

    let mut total_eligible = 0_usize;
    for (r, &iy) in rows.iter().enumerate() {
        let py = (iy as i32 + dy) as usize;
        let ty = (r * tiles_y) / rows.len();
        for (c, &ix) in cols.iter().enumerate() {
            let px = (ix as i32 + dx) as usize;
            let changed_p = prev.at(px, py).abs_diff(inc.at(px, py)) >= DIFF_PIXEL_THRESHOLD;
            let changed_q = prev.at(ix, iy).abs_diff(inc.at(ix, iy)) >= DIFF_PIXEL_THRESHOLD;
            if !changed_p && !changed_q {
                continue;
            }
            total_eligible += 1;
            let tx = (c * tiles_x) / cols.len();
            let bucket = &mut buckets[ty * tiles_x + tx];
            let luma_diff = prev.at(px, py).abs_diff(inc.at(ix, iy));
            let grad_diff = prev
                .grad_at(px, py, px_max, py_max)
                .abs_diff(inc.grad_at(ix, iy, ix1, iy1));
            bucket.luma_sum += u64::from(luma_diff);
            bucket.gradient_sum += u64::from(grad_diff);
            if luma_diff > BAD_PIXEL_TOL {
                bucket.bad_count += 1;
            }
            bucket.count += 1;
        }
    }

    let grid_points = cols.len() * rows.len();
    let min_eligible = (grid_points / 50).clamp(16, 48).min(grid_points.max(1));
    if total_eligible < min_eligible {
        return None;
    }

    buckets.retain(|b| b.count > 0);
    for bucket in &mut buckets {
        let denom = bucket.count as f64;
        let luma = bucket.luma_sum as f64 / (denom * 255.0);
        let grad = bucket.gradient_sum as f64 / (denom * 510.0);
        bucket.score = 0.7 * luma + 0.3 * grad;
    }
    buckets.sort_unstable_by(|left, right| left.score.total_cmp(&right.score));

    let retained = if buckets.len() >= 8 {
        ((buckets.len() as f64) * RETAINED_BUCKET_RATIO)
            .ceil()
            .max(1.0) as usize
    } else {
        buckets.len()
    };
    let retained = retained.min(buckets.len());

    let mut luma_sum = 0_u64;
    let mut grad_sum = 0_u64;
    let mut bad_sum = 0_usize;
    let mut sample_count = 0_usize;
    for bucket in &buckets[..retained] {
        luma_sum += bucket.luma_sum;
        grad_sum += bucket.gradient_sum;
        bad_sum += bucket.bad_count;
        sample_count += bucket.count;
    }
    if sample_count == 0 {
        return None;
    }

    let luma_mae = luma_sum as f64 / (sample_count as f64 * 255.0);
    let gradient_mae = grad_sum as f64 / (sample_count as f64 * 510.0);
    let bad_ratio = bad_sum as f64 / (sample_count as f64);
    let score = 0.7 * luma_mae + 0.3 * gradient_mae;
    Some(MaskedMatch {
        dx,
        dy,
        luma_mae,
        gradient_mae,
        bad_ratio,
        score,
        sampled_rows: rows.len(),
    })
}

#[inline]
fn passes_masked_quality(cand: MaskedMatch) -> bool {
    cand.luma_mae <= MASKED_LUMA_THRESHOLD
        && cand.gradient_mae <= MASKED_GRAD_THRESHOLD
        && cand.bad_ratio <= MASKED_BAD_RATIO_MAX
}

fn axis_max_allowed(prev: &LumaPlane) -> (i32, i32, bool) {
    let horiz_allowed = prev.height >= MIN_WIDTH as usize
        && prev.width >= MIN_HEIGHT as usize
        && prev.width <= MAX_ESTIMATE_HEIGHT as usize;
    let allowed_dx = ((prev.width * 2) / 3) as i32;
    let allowed_dy = ((prev.height * 2) / 3) as i32;
    (allowed_dx, allowed_dy, horiz_allowed)
}

fn search_bounds(prev: &LumaPlane) -> (i32, i32) {
    let max_dx = prev.width.saturating_sub(min_evidence_rows(prev.width)) as i32;
    let max_dy = prev.height.saturating_sub(min_evidence_rows(prev.height)) as i32;
    (max_dx, max_dy)
}

/// 一维四向高精度位移估计：Diff ROI + 1D 梯度投影 ZNCC + 掩码精排与副轴微调。
pub(super) fn estimate_1d(
    prev: &LumaPlane,
    inc: &LumaPlane,
    preferred_axis: Option<ScrollAxis>,
) -> Result<OverlapEstimate, CaptureError> {
    validate_input_planes(prev, inc)?;
    let roi = compute_diff_roi(prev, inc)?;
    let (allowed_dx, allowed_dy, horiz_allowed) = axis_max_allowed(prev);
    let (search_max_dx, search_max_dy) = search_bounds(prev);
    let (h_peaks, v_peaks) = propose_directional_1d_candidates(prev, inc, &roi, horiz_allowed);

    let h_cands = evaluate_1d_axis_candidates(prev, inc, &roi, &h_peaks, true, search_max_dx);
    let v_cands = evaluate_1d_axis_candidates(prev, inc, &roi, &v_peaks, false, search_max_dy);

    let mut dir_candidates: Vec<(MaskedMatch, f64, ScrollDirection)> = Vec::with_capacity(4);
    let mut dir_ambiguous = false;

    for (cands, dir) in [
        (&v_cands, ScrollDirection::Down),
        (&v_cands, ScrollDirection::Up),
        (&h_cands, ScrollDirection::Right),
        (&h_cands, ScrollDirection::Left),
    ] {
        let dir_only: Vec<MaskedMatch> = cands
            .iter()
            .copied()
            .filter(|m| match dir {
                ScrollDirection::Down => m.dy > 0,
                ScrollDirection::Up => m.dy < 0,
                ScrollDirection::Right => m.dx > 0,
                ScrollDirection::Left => m.dx < 0,
            })
            .collect();
        if let Some(best) = best_axis_candidate(&dir_only) {
            match check_1d_nms_ambiguity(&dir_only, best) {
                Ok(margin) => dir_candidates.push((best, margin, dir)),
                Err(CaptureError::LongshotEstimateAmbiguous) => dir_ambiguous = true,
                Err(err) => return Err(err),
            }
        }
    }

    if dir_candidates.is_empty() {
        return Err(if dir_ambiguous {
            CaptureError::LongshotEstimateAmbiguous
        } else {
            CaptureError::LongshotEstimateLowSimilarity
        });
    }

    dir_candidates.sort_unstable_by(|left, right| {
        left.0
            .score
            .total_cmp(&right.0.score)
            .then_with(|| {
                (left.0.dx.abs() + left.0.dy.abs()).cmp(&(right.0.dx.abs() + right.0.dy.abs()))
            })
            .then_with(|| direction_rank(left.2).cmp(&direction_rank(right.2)))
    });

    let raw_best = dir_candidates[0];
    let selected = preferred_axis
        .and_then(|axis| {
            dir_candidates
                .iter()
                .copied()
                .find(|(_, _, dir)| dir.axis() == axis)
        })
        .filter(|(pref, _, _)| {
            (pref.score as f32)
                <= (raw_best.0.score as f32) * AXIS_HYSTERESIS_RATIO + AXIS_HYSTERESIS_ABSOLUTE
        })
        .unwrap_or(raw_best);

    if preferred_axis.is_none() {
        if let Some((runner, _, _)) = dir_candidates
            .iter()
            .copied()
            .find(|(_, _, dir)| *dir != selected.2)
        {
            let denom = runner.score.max(1e-6);
            let dir_margin = ((runner.score - selected.0.score) / denom) as f32;
            if (0.0..DIRECTION_AMBIGUITY_MARGIN).contains(&dir_margin) {
                return Err(CaptureError::LongshotEstimateAmbiguous);
            }
        }
    }

    let (chosen_best, nms_margin, chosen_dir) = selected;
    let chosen_axis = chosen_dir.axis();

    // 若胜出的一维估计仍存在轻微误差（常见于触控板轻微斜漂或亚像素模糊），探测 ±1..±4 副轴向量。
    let mut final_best = refine_1d_cross_axis_masked(
        prev,
        inc,
        &roi,
        chosen_best,
        chosen_axis,
        search_max_dx,
        search_max_dy,
    );
    if final_best.dx.abs() > allowed_dx || final_best.dy.abs() > allowed_dy {
        if chosen_best.dx.abs() <= allowed_dx && chosen_best.dy.abs() <= allowed_dy {
            final_best = chosen_best;
        } else {
            return Err(if is_high_confidence_oversize(final_best) {
                CaptureError::LongshotEstimateDisplacementTooLarge
            } else {
                CaptureError::LongshotEstimateLowSimilarity
            });
        }
    }

    build_overlap_estimate(prev, &roi, final_best, nms_margin)
}

#[inline]
fn direction_rank(direction: ScrollDirection) -> u8 {
    match direction {
        ScrollDirection::Down => 0,
        ScrollDirection::Up => 1,
        ScrollDirection::Right => 2,
        ScrollDirection::Left => 3,
    }
}

fn evaluate_1d_axis_candidates(
    prev: &LumaPlane,
    inc: &LumaPlane,
    roi: &DiffRoi,
    peaks: &[i32],
    horizontal: bool,
    max_shift: i32,
) -> Vec<MaskedMatch> {
    let mut tested_shifts = Vec::with_capacity(peaks.len() + 12);
    for &p in peaks {
        if p != 0 && p.abs() <= max_shift && !tested_shifts.contains(&p) {
            tested_shifts.push(p);
        }
    }

    let mut results = Vec::with_capacity(tested_shifts.len() + 12);
    for &shift in &tested_shifts {
        let (dx, dy) = if horizontal { (shift, 0) } else { (0, shift) };
        if let Some(m) = verify_candidate_masked(prev, inc, roi, dx, dy) {
            results.push(m);
        }
    }
    results.sort_unstable_by(|left, right| left.score.total_cmp(&right.score));

    // 对前 2 个粗峰补充 ±1..±2px 邻域（校准像素）以及 ±4/±6px NMS 参比点。
    let top_pivots: Vec<i32> = results
        .iter()
        .take(2)
        .map(|m| if horizontal { m.dx } else { m.dy })
        .collect();
    for pivot in top_pivots {
        for offset in [-6_i32, -4, -2, -1, 1, 2, 4, 6] {
            let candidate = pivot + offset;
            if candidate == 0 || candidate.abs() > max_shift || tested_shifts.contains(&candidate) {
                continue;
            }
            tested_shifts.push(candidate);
            let (dx, dy) = if horizontal {
                (candidate, 0)
            } else {
                (0, candidate)
            };
            if let Some(m) = verify_candidate_masked(prev, inc, roi, dx, dy) {
                results.push(m);
            }
        }
    }

    results.sort_unstable_by(|left, right| {
        left.score
            .total_cmp(&right.score)
            .then_with(|| (left.dx.abs() + left.dy.abs()).cmp(&(right.dx.abs() + right.dy.abs())))
    });
    results
}

fn best_axis_candidate(cands: &[MaskedMatch]) -> Option<MaskedMatch> {
    cands
        .iter()
        .copied()
        .find(|&cand| passes_masked_quality(cand))
}

fn check_1d_nms_ambiguity(cands: &[MaskedMatch], best: MaskedMatch) -> Result<f64, CaptureError> {
    let second = cands.iter().copied().find(|cand| {
        cand.dx.abs_diff(best.dx) > NMS_EXCLUSION_RADIUS as u32
            || cand.dy.abs_diff(best.dy) > NMS_EXCLUSION_RADIUS as u32
    });
    let Some(second) = second else {
        // Diff ROI 唯一峰值时仅允许高质量无争议匹配直接通过，极劣情况拒绝。
        if best.luma_mae <= MASKED_LUMA_THRESHOLD * 0.5 && best.bad_ratio <= 0.12 {
            return Ok(1.0);
        }
        return Err(CaptureError::LongshotEstimateAmbiguous);
    };
    let margin = (second.score - best.score) / second.score.max(1e-12);
    if margin < AMBIGUITY_MARGIN {
        return Err(CaptureError::LongshotEstimateAmbiguous);
    }
    Ok(margin)
}

fn refine_1d_cross_axis_masked(
    prev: &LumaPlane,
    inc: &LumaPlane,
    roi: &DiffRoi,
    base: MaskedMatch,
    axis: ScrollAxis,
    search_max_dx: i32,
    search_max_dy: i32,
) -> MaskedMatch {
    if base.score <= 0.020 {
        return base;
    }
    let mut best_cross: Option<MaskedMatch> = None;
    for offset in 1..=CROSS_AXIS_REFINE_MAX {
        for sign in [-1_i32, 1_i32] {
            let delta = sign * offset;
            let (dx, dy) = match axis {
                ScrollAxis::Vertical => (base.dx + delta, base.dy),
                ScrollAxis::Horizontal => (base.dx, base.dy + delta),
            };
            if dx.abs() > search_max_dx || dy.abs() > search_max_dy {
                continue;
            }
            if let Some(cand) = verify_candidate_masked(prev, inc, roi, dx, dy) {
                if passes_masked_quality(cand) && best_cross.is_none_or(|b| cand.score < b.score) {
                    best_cross = Some(cand);
                }
            }
        }
    }

    let Some(pivot) = best_cross
        .filter(|cand| cand.score < base.score * 0.65 && (base.score - cand.score) > 0.012)
    else {
        return base;
    };

    let mut best = pivot;
    for oy in -1_i32..=1 {
        for ox in -1_i32..=1 {
            if ox == 0 && oy == 0 {
                continue;
            }
            let (dx, dy) = (pivot.dx + ox, pivot.dy + oy);
            if dx.abs() > search_max_dx || dy.abs() > search_max_dy || (dx == 0 && dy == 0) {
                continue;
            }
            if let Some(cand) = verify_candidate_masked(prev, inc, roi, dx, dy) {
                if passes_masked_quality(cand) && cand.score < best.score {
                    best = cand;
                }
            }
        }
    }
    best
}

/// 二维全向高精度位移估计：Diff ROI + 2D 相位相关 & 1D 叉乘种子 + 掩码精排。
pub(super) fn estimate_2d(
    prev: &LumaPlane,
    inc: &LumaPlane,
) -> Result<OverlapEstimate, CaptureError> {
    validate_input_planes(prev, inc)?;
    let roi = compute_diff_roi(prev, inc)?;
    let (allowed_dx, allowed_dy, horiz_allowed) = axis_max_allowed(prev);
    let (search_max_dx, search_max_dy) = search_bounds(prev);
    if !horiz_allowed {
        return Err(CaptureError::LongshotEstimateTooSmall);
    }

    let mut seeds = propose_2d_phase_candidates(prev, inc, &roi, search_max_dx, search_max_dy);

    // 补充正交 1D 梯度投影顶峰组合，覆盖高对比重复纹理斜向运动。
    let (h_peaks, v_peaks) = propose_directional_1d_candidates(prev, inc, &roi, true);
    for &dx in h_peaks.iter().take(3) {
        for &dy in v_peaks.iter().take(3) {
            if dx.abs() <= search_max_dx && dy.abs() <= search_max_dy && !seeds.contains(&(dx, dy))
            {
                seeds.push((dx, dy));
            }
        }
        if dx.abs() <= search_max_dx && !seeds.contains(&(dx, 0)) {
            seeds.push((dx, 0));
        }
    }
    for &dy in v_peaks.iter().take(3) {
        if dy.abs() <= search_max_dy && !seeds.contains(&(0, dy)) {
            seeds.push((0, dy));
        }
    }

    let mut tested = Vec::with_capacity(seeds.len() + 32);
    let mut results = Vec::with_capacity(seeds.len() + 32);
    for (dx, dy) in seeds {
        if (dx == 0 && dy == 0)
            || dx.abs() > search_max_dx
            || dy.abs() > search_max_dy
            || tested.contains(&(dx, dy))
        {
            continue;
        }
        tested.push((dx, dy));
        if let Some(m) = verify_candidate_masked(prev, inc, &roi, dx, dy) {
            results.push(m);
        }
    }
    results.sort_unstable_by(|left, right| left.score.total_cmp(&right.score));

    if let Some(top) = results.first().copied() {
        for oy in -2_i32..=2 {
            for ox in -2_i32..=2 {
                let pt = (top.dx + ox, top.dy + oy);
                if (pt.0 == 0 && pt.1 == 0)
                    || pt.0.abs() > search_max_dx
                    || pt.1.abs() > search_max_dy
                    || tested.contains(&pt)
                {
                    continue;
                }
                tested.push(pt);
                if let Some(m) = verify_candidate_masked(prev, inc, &roi, pt.0, pt.1) {
                    results.push(m);
                }
            }
        }
        let nms_step = i32::try_from(NMS_EXCLUSION_RADIUS + 1).unwrap_or(4);
        for (ox, oy) in [
            (-nms_step, 0),
            (nms_step, 0),
            (0, -nms_step),
            (0, nms_step),
            (-nms_step, -nms_step),
            (nms_step, nms_step),
        ] {
            let pt = (top.dx + ox, top.dy + oy);
            if (pt.0 == 0 && pt.1 == 0)
                || pt.0.abs() > search_max_dx
                || pt.1.abs() > search_max_dy
                || tested.contains(&pt)
            {
                continue;
            }
            tested.push(pt);
            if let Some(m) = verify_candidate_masked(prev, inc, &roi, pt.0, pt.1) {
                results.push(m);
            }
        }
    }

    results.sort_unstable_by(|left, right| {
        left.score
            .total_cmp(&right.score)
            .then_with(|| (left.dx.abs() + left.dy.abs()).cmp(&(right.dx.abs() + right.dy.abs())))
    });

    let best = results
        .first()
        .copied()
        .filter(|&cand| passes_masked_quality(cand))
        .ok_or(CaptureError::LongshotEstimateLowSimilarity)?;

    let margin = check_1d_nms_ambiguity(&results, best)?;
    if best.dx.abs() > allowed_dx || best.dy.abs() > allowed_dy {
        return Err(if is_high_confidence_oversize(best) {
            CaptureError::LongshotEstimateDisplacementTooLarge
        } else {
            CaptureError::LongshotEstimateLowSimilarity
        });
    }
    build_overlap_estimate(prev, &roi, best, margin)
}

#[inline]
fn is_high_confidence_oversize(cand: MaskedMatch) -> bool {
    cand.luma_mae <= 10.0 / 255.0 && cand.gradient_mae <= 16.0 / 255.0 && cand.bad_ratio <= 0.08
}

fn build_overlap_estimate(
    prev: &LumaPlane,
    roi: &DiffRoi,
    best: MaskedMatch,
    margin: f64,
) -> Result<OverlapEstimate, CaptureError> {
    let texture_density = prev.edge_density_score(roi);
    let luma_q = 1.0 - (best.luma_mae / MASKED_LUMA_THRESHOLD);
    let grad_q = 1.0 - (best.gradient_mae / MASKED_GRAD_THRESHOLD);
    let bad_q = 1.0 - (best.bad_ratio / MASKED_BAD_RATIO_MAX);
    let absolute_quality = clamp_unit(luma_q.min(grad_q).min(bad_q));
    let margin_quality = clamp_unit(margin / AMBIGUITY_MARGIN);
    let texture_quality = clamp_unit(texture_density / (24.0 / 255.0));
    let confidence =
        clamp_unit(0.55 * absolute_quality + 0.30 * margin_quality + 0.15 * texture_quality);
    let (direction, displacement_rows, overlap_rows) =
        classify_2d_direction(prev.width, prev.height, best.dx, best.dy);

    Ok(OverlapEstimate {
        overlap_rows,
        displacement_rows,
        score: clamp_unit(best.score) as f32,
        confidence: confidence as f32,
        sampled_width: u32::try_from(prev.width)
            .map_err(|_| CaptureError::LongshotResourceLimit)?,
        sampled_rows: u32::try_from(best.sampled_rows)
            .map_err(|_| CaptureError::LongshotResourceLimit)?,
        delta_x: best.dx,
        delta_y: best.dy,
        direction,
    })
}

fn classify_2d_direction(
    orig_w: usize,
    orig_h: usize,
    dx: i32,
    dy: i32,
) -> (ScrollDirection, u32, u32) {
    let abs_x = dx.unsigned_abs();
    let abs_y = dy.unsigned_abs();
    if abs_y >= abs_x {
        let direction = if dy >= 0 {
            ScrollDirection::Down
        } else {
            ScrollDirection::Up
        };
        let overlap = u32::try_from(orig_h)
            .unwrap_or(u32::MAX)
            .saturating_sub(abs_y);
        (direction, abs_y, overlap)
    } else {
        let direction = if dx >= 0 {
            ScrollDirection::Right
        } else {
            ScrollDirection::Left
        };
        let overlap = u32::try_from(orig_w)
            .unwrap_or(u32::MAX)
            .saturating_sub(abs_x);
        (direction, abs_x, overlap)
    }
}

#[inline]
fn min_evidence_rows(height: usize) -> usize {
    height.div_ceil(8).max(8)
}

#[inline]
pub(super) fn sample_position(index: usize, count: usize, length: usize) -> usize {
    if count <= 1 {
        return 0;
    }
    let numerator = index * (length - 1);
    (numerator + (count - 1) / 2) / (count - 1)
}

#[inline]
pub(super) fn clamp_unit(value: f64) -> f64 {
    value.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn fft_1d_zncc_matches_bruteforce_sign_and_values() {
        let n = 128;
        let a: Vec<f32> = (0..n)
            .map(|i| {
                let x = i as f32;
                (x * 0.13).sin() * 40.0 + ((i * 37) % 19) as f32 * 7.0
            })
            .collect();
        let shift = 29_usize;
        let mut b = vec![0.0_f32; n];
        b[..(n - shift)].copy_from_slice(&a[shift..n]);
        // 正向偏移 peaks 应命中 +29
        let pos_peaks = propose_1d_zncc_peaks(&a, &b, 16, 80, 5);
        assert_eq!(pos_peaks[0], shift as i32);

        // 反向互相关应精确命中 -29
        let neg_peaks = propose_1d_zncc_peaks(&b, &a, 16, 80, 5);
        assert_eq!(neg_peaks[0], -(shift as i32));

        // 对照暴力 DFT 点积验证 FFT 逆变换数值精度与符号对齐
        let m = (2 * n).next_power_of_two();
        let mut pa = vec![(0.0_f32, 0.0_f32); m];
        let mut pb = vec![(0.0_f32, 0.0_f32); m];
        for i in 0..n {
            pa[i].0 = a[i];
            pb[i].0 = b[i];
        }
        fft_1d_inplace(&mut pa, false);
        fft_1d_inplace(&mut pb, false);
        for k in 0..m {
            let (ar, ai) = pa[k];
            let (br, bi) = (pb[k].0, -pb[k].1);
            pa[k] = (ar * br - ai * bi, ar * bi + ai * br);
        }
        fft_1d_inplace(&mut pa, true);
        let expected_dot: f32 = (0..(n - shift)).map(|i| a[i + shift] * b[i]).sum();
        assert!((pa[shift].0 - expected_dot).abs() <= expected_dot.abs() * 1e-5 + 1e-3);
    }

    #[test]
    fn phase_correlation_2d_locates_cardinal_and_diagonal_translations() {
        // 模拟非周期富文本/文档页面（白底 + 随行列哈希变化的字符笔画）
        let canvas = RgbaImage::from_fn(480, 420, |x, y| {
            let line = y / 18;
            let in_line = (y % 18) >= 4 && (y % 18) <= 13;
            let word = x / 6;
            let hash = word.wrapping_mul(37) ^ line.wrapping_mul(53) ^ (x * 13);
            let is_text = in_line && (hash % 7 != 0) && ((hash / 7 + y) % 3 != 0);
            let c = if is_text { 32 } else { 245 };
            Rgba([c, c, c, 255])
        });
        let center = image::imageops::crop_imm(&canvas, 120, 100, 220, 180).to_image();
        let prev = LumaPlane::from_rgba(&center).unwrap();

        for (dx, dy) in [(47_i32, 0_i32), (-53, 0), (0, 39), (38, 22), (-29, -19)] {
            let moved =
                image::imageops::crop_imm(&canvas, (120 + dx) as u32, (100 + dy) as u32, 220, 180)
                    .to_image();
            let inc = LumaPlane::from_rgba(&moved).unwrap();
            let est = estimate_2d(&prev, &inc).expect("2D 相位相关应稳定定位");
            assert!(
                est.delta_x.abs_diff(dx) <= 1 && est.delta_y.abs_diff(dy) <= 1,
                "expected ({dx}, {dy}), got ({}, {})",
                est.delta_x,
                est.delta_y
            );
        }
    }
}
