use clippy_core::clipboard::rgba_fingerprint;
use clippy_storage::StoredPinPlacement;
use image::RgbaImage;
use slint::winit_030::winit::event::MouseScrollDelta;
use std::collections::VecDeque;

pub(super) const ZOOM_CHANGE_EPSILON: f64 = 1e-6;
pub(super) const WHEEL_OPACITY_STEP: f64 = 0.05;

const ORIGIN_REGISTRY_CAPACITY: usize = 16;
const MIN_ZOOM: f64 = 0.10;
const MAX_ZOOM: f64 = 24.0;
const PERSIST_MIN_ZOOM: f64 = 0.25;
const PERSIST_MAX_ZOOM: f64 = 4.0;
const WHEEL_ZOOM_BASE: f64 = 1.10;
const MAX_WHEEL_ZOOM_UNITS: f64 = 100.0;
const INITIAL_FIT_MAX_WIDTH: f64 = 760.0;
const INITIAL_FIT_MAX_HEIGHT: f64 = 520.0;
/// 贴图外窗缩放预留的系统顶栏、Dock / 任务栏安全边距，确保纯等比扩张贴近桌面可用上限且不被合成器截断。
const WORKAREA_MARGIN_X: f64 = 64.0;
const WORKAREA_MARGIN_Y: f64 = 96.0;
const FALLBACK_MAX_WIDTH: f64 = 1856.0;
const FALLBACK_MAX_HEIGHT: f64 = 984.0;
const MIN_OPACITY: f64 = 0.15;
const MAX_OPACITY: f64 = 1.0;
const PIXEL_SCROLL_STEP: f64 = 24.0;
pub(super) const EDIT_CHROME_H: f64 = 84.0;
pub(super) const DETACHED_EDIT_BAR_W: f64 = 536.0;
const DETACHED_EDIT_BAR_H: f64 = 78.0;
const DETACHED_ADJ_W: f64 = 312.0;
const DETACHED_ADJ_COMPACT_H: f64 = 212.0;
const DETACHED_ADJ_WATERMARK_H: f64 = 278.0;
const DETACHED_GAP: f64 = 6.0;
const MONITOR_EDGE_PAD: f64 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LogicalRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) struct PinOrigin {
    pub logical_size: (f64, f64),
    pub placement: StoredPinPlacement,
}

#[derive(Clone)]
struct OriginEntry {
    fingerprint: u64,
    width: u32,
    height: u32,
    origin: PinOrigin,
}

/// 缓存最近"截图 → 复制到剪贴板"时的屏幕选区与显示器来源，使紧随其后的"Pin 最新剪贴板/历史图片"能原位、原大小弹出。
#[derive(Default)]
pub(super) struct PinOriginRegistry {
    entries: VecDeque<OriginEntry>,
}

impl PinOriginRegistry {
    pub(super) fn remember(&mut self, image: &RgbaImage, origin: PinOrigin) {
        let width = image.width();
        let height = image.height();
        let fingerprint = rgba_fingerprint(width as usize, height as usize, image.as_raw());
        self.entries.retain(|entry| {
            entry.fingerprint != fingerprint || entry.width != width || entry.height != height
        });
        self.entries.push_back(OriginEntry {
            fingerprint,
            width,
            height,
            origin,
        });
        while self.entries.len() > ORIGIN_REGISTRY_CAPACITY {
            self.entries.pop_front();
        }
    }

    pub(super) fn lookup(&self, image: &RgbaImage) -> Option<PinOrigin> {
        let width = image.width();
        let height = image.height();
        if !self
            .entries
            .iter()
            .any(|entry| entry.width == width && entry.height == height)
        {
            return None;
        }
        let fingerprint = rgba_fingerprint(width as usize, height as usize, image.as_raw());
        self.entries
            .iter()
            .rev()
            .find(|entry| {
                entry.fingerprint == fingerprint && entry.width == width && entry.height == height
            })
            .map(|entry| entry.origin.clone())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct MonitorGeometry {
    pub name: Option<String>,
    pub pos: (i32, i32),
    pub size: (u32, u32),
    pub scale_factor: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PinLayout {
    pub width: f64,
    pub height: f64,
    pub desired_width: f32,
    pub image_width: f64,
    pub image_height: f64,
    pub dock_overlay: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct CapturePlacement {
    pub placement: StoredPinPlacement,
    pub image_offset_x: f64,
}

pub(super) fn sanitize_display_name(name: Option<String>) -> Option<String> {
    let raw = name?;
    let cleaned: String = raw
        .chars()
        .filter(|ch| !ch.is_control())
        .take(256)
        .collect();
    if cleaned.is_empty() {
        None
    } else {
        // 截断时保证不超过 Storage 校验的 256 字节上限。
        let mut end = cleaned.len().min(256);
        while !cleaned.is_char_boundary(end) {
            end -= 1;
        }
        Some(cleaned[..end].to_owned())
    }
}

pub(super) fn normalize_zoom_for(scale: f64, has_image: bool) -> f64 {
    if !scale.is_finite() {
        return 1.0;
    }
    let (min_z, max_z) = if has_image {
        (MIN_ZOOM, MAX_ZOOM)
    } else {
        (PERSIST_MIN_ZOOM, PERSIST_MAX_ZOOM)
    };
    // 运行时保留 1e-5 粒度，避免低倍率下高精度触控板细微 PixelDelta 舍入回原值而停滞。
    ((scale.clamp(min_z, max_z)) * 100_000.0).round() / 100_000.0
}

pub(super) fn persist_zoom(scale: f64) -> f64 {
    if !scale.is_finite() {
        return 1.0;
    }
    ((scale.clamp(PERSIST_MIN_ZOOM, PERSIST_MAX_ZOOM)) * 100.0).round() / 100.0
}

pub(super) fn normalize_opacity(opacity: f64) -> f64 {
    if !opacity.is_finite() {
        return MAX_OPACITY;
    }
    ((opacity.clamp(MIN_OPACITY, MAX_OPACITY)) * 100.0).round() / 100.0
}

pub(super) fn wheel_zoom_multiplier(delta: MouseScrollDelta, scale_factor: f64) -> Option<f64> {
    let units = match delta {
        MouseScrollDelta::LineDelta(_, y) => {
            if y == 0.0 || !y.is_finite() {
                return None;
            }
            f64::from(y)
        }
        MouseScrollDelta::PixelDelta(position) => {
            if !position.y.is_finite() {
                return None;
            }
            let units = position.y / scale_factor.max(1.0) / PIXEL_SCROLL_STEP;
            if units.abs() < 1e-4 {
                return None;
            }
            units
        }
    };
    let clamped = units.clamp(-MAX_WHEEL_ZOOM_UNITS, MAX_WHEEL_ZOOM_UNITS);
    Some(WHEEL_ZOOM_BASE.powf(clamped))
}

pub(super) fn wheel_steps(
    delta: MouseScrollDelta,
    scale_factor: f64,
    pixel_accum_y: &mut f64,
) -> i32 {
    match delta {
        MouseScrollDelta::LineDelta(_, y) => {
            *pixel_accum_y = 0.0;
            if y == 0.0 {
                0
            } else {
                let rounded = y.round() as i32;
                if rounded == 0 {
                    y.signum() as i32
                } else {
                    rounded
                }
            }
        }
        MouseScrollDelta::PixelDelta(position) => {
            *pixel_accum_y += position.y / scale_factor.max(1.0);
            let steps = (*pixel_accum_y / PIXEL_SCROLL_STEP).trunc() as i32;
            if steps != 0 {
                *pixel_accum_y -= f64::from(steps) * PIXEL_SCROLL_STEP;
            }
            steps
        }
    }
}

/// 非截图来源（剪贴板/历史/编辑器/公式等）仍按 760×520 卡片上限收敛首次展示尺寸。
pub(super) fn fit_initial_viewport(width: u32, height: u32) -> (f64, f64) {
    let w = f64::from(width.max(1));
    let h = f64::from(height.max(1));
    let fit = (INITIAL_FIT_MAX_WIDTH / w)
        .min(INITIAL_FIT_MAX_HEIGHT / h)
        .min(1.0);
    ((w * fit).max(1.0), (h * fit).max(1.0))
}

/// 内联标注或裁剪重新渲染后，按像素比例等比更新逻辑视口；若像素尺寸未变则严格保持原逻辑尺寸，
/// 避免 HiDPI 截图（如 1.5x/2x）加标注后窗口骤然放大。
pub(super) fn scaled_viewport(
    old_viewport: (f64, f64),
    old_pixels: (u32, u32),
    new_pixels: (u32, u32),
) -> (f64, f64) {
    if old_pixels == new_pixels {
        return (old_viewport.0.max(1.0), old_viewport.1.max(1.0));
    }
    let rx = f64::from(new_pixels.0.max(1)) / f64::from(old_pixels.0.max(1));
    let ry = f64::from(new_pixels.1.max(1)) / f64::from(old_pixels.1.max(1));
    (
        (old_viewport.0 * rx).max(1.0),
        (old_viewport.1 * ry).max(1.0),
    )
}

pub(super) fn workarea_bounds(
    min_w: f64,
    min_h: f64,
    monitor_logical_size: Option<(f64, f64)>,
) -> (f64, f64) {
    let max_w = monitor_logical_size
        .map(|(w, _)| (w - WORKAREA_MARGIN_X).max(min_w))
        .unwrap_or(FALLBACK_MAX_WIDTH.max(min_w));
    let max_h = monitor_logical_size
        .map(|(_, h)| (h - WORKAREA_MARGIN_Y).max(min_h))
        .unwrap_or(FALLBACK_MAX_HEIGHT.max(min_h));
    (max_w, max_h)
}

struct ImageLayoutMetrics {
    chrome_h: f64,
    min_w: f64,
    min_h: f64,
    max_w: f64,
    max_h: f64,
    avail_img_w: f64,
    avail_img_h: f64,
    base_w: f64,
    base_h: f64,
}

impl ImageLayoutMetrics {
    fn new(
        viewport: (f64, f64),
        editing: bool,
        show_adjustments: bool,
        monitor_logical_size: Option<(f64, f64)>,
    ) -> Self {
        let chrome_h = if editing { EDIT_CHROME_H } else { 0.0 };
        let min_w = if editing { 544.0 } else { 156.0 };
        let min_h = if editing {
            if show_adjustments {
                360.0
            } else {
                148.0
            }
        } else {
            64.0
        };
        let (max_w, max_h) = workarea_bounds(min_w, min_h, monitor_logical_size);
        // 查看态与编辑态按完整工作区上限计算缩放，高图由浮动底栏接管而不缩图、不移窗。
        let avail_img_w = max_w.max(156.0);
        let avail_img_h = max_h.max(64.0);
        // `viewport` 已代表 100% 逻辑显示尺寸（截图为 1:1 选区，非截图经 fit_initial_viewport 预处理）。
        let base_w = viewport.0.max(1.0);
        let base_h = viewport.1.max(1.0);
        Self {
            chrome_h,
            min_w,
            min_h,
            max_w,
            max_h,
            avail_img_w,
            avail_img_h,
            base_w,
            base_h,
        }
    }
}

pub(super) fn max_zoom_for(
    viewport: (f64, f64),
    has_image: bool,
    editing: bool,
    show_adjustments: bool,
    monitor_logical_size: Option<(f64, f64)>,
) -> f64 {
    if !has_image {
        return PERSIST_MAX_ZOOM;
    }
    let metrics =
        ImageLayoutMetrics::new(viewport, editing, show_adjustments, monitor_logical_size);
    let fit_max = (metrics.avail_img_w / metrics.base_w)
        .min(metrics.avail_img_h / metrics.base_h)
        .max(1.0);
    // 向 0.001 刻度上取整，确保触及 max_zoom 时窗口确实铺满可用工作区上限而不差 1px。
    let rounded_up = ((fit_max * 1000.0) - 1e-9).ceil() / 1000.0;
    normalize_zoom_for(rounded_up, true)
}

pub(super) fn pin_layout(
    viewport: (f64, f64),
    scale: f64,
    has_image: bool,
    editing: bool,
    show_adjustments: bool,
    monitor_logical_size: Option<(f64, f64)>,
) -> PinLayout {
    let scale = normalize_zoom_for(scale, has_image);
    if !has_image {
        let base = (INITIAL_FIT_MAX_WIDTH / viewport.0.max(1.0))
            .min(INITIAL_FIT_MAX_HEIGHT / viewport.1.max(1.0))
            .min(1.0);
        let min_w = 200.0;
        let min_h = 110.0;
        let (max_w, max_h) = workarea_bounds(min_w, min_h, monitor_logical_size);
        let width = (viewport.0 * base * scale + 28.0)
            .clamp(min_w, max_w)
            .round();
        let height = (viewport.1 * base * scale + 24.0)
            .clamp(min_h, max_h)
            .round();
        return PinLayout {
            width,
            height,
            desired_width: 0.0,
            image_width: 0.0,
            image_height: 0.0,
            dock_overlay: false,
        };
    }

    let metrics =
        ImageLayoutMetrics::new(viewport, editing, show_adjustments, monitor_logical_size);
    let target_w = (metrics.base_w * scale).max(1.0);
    let target_h = (metrics.base_h * scale).max(1.0);
    // 纯等比外窗扩张：保持图片始终完整可见，最大放大到当前桌面工作区安全上限。
    let fit_ratio = (metrics.avail_img_w / target_w)
        .min(metrics.avail_img_h / target_h)
        .min(1.0);
    let frame_img_w = (target_w * fit_ratio).max(1.0);
    let frame_img_h = (target_h * fit_ratio).max(1.0);
    let dock_overlay = editing && (frame_img_h + metrics.chrome_h) > metrics.max_h;
    let effective_chrome_h = if editing && !dock_overlay {
        metrics.chrome_h
    } else {
        0.0
    };
    let width = frame_img_w.clamp(metrics.min_w, metrics.max_w).round();
    let height = (frame_img_h + effective_chrome_h)
        .clamp(metrics.min_h, metrics.max_h)
        .round();
    let desired_width =
        if frame_img_w < metrics.min_w || (frame_img_h + effective_chrome_h) < metrics.min_h {
            frame_img_w as f32
        } else {
            0.0
        };
    PinLayout {
        width,
        height,
        desired_width,
        image_width: frame_img_w,
        image_height: frame_img_h,
        dock_overlay,
    }
}

pub(super) fn saved_monitor_logical_size(
    placement: Option<&StoredPinPlacement>,
) -> Option<(f64, f64)> {
    let saved = placement?;
    (saved.display_width.is_finite()
        && saved.display_height.is_finite()
        && saved.display_width > 0.0
        && saved.display_height > 0.0)
        .then_some((saved.display_width, saved.display_height))
}

/// 切换内联编辑前后保持图片画布停留在原桌面坐标所需的窗口外框位移 `(dx, dy)`。
/// 常规左上角 `(0, 0)` 锚点下双向均为 `(0.0, 0.0)`；仅当右边缘钳位产生内部水平偏移时补偿还原。
pub(super) fn edit_toggle_window_delta(
    old_image_offset_x: f64,
    new_image_offset_x: f64,
) -> (f64, f64) {
    (old_image_offset_x - new_image_offset_x, 0.0)
}

/// 根据截图选区（原位逻辑坐标与宽高）计算贴图窗外框的初始放置位置；默认左上角原位不动，
/// 仅在贴近显示器右/底边时将窗口钳回屏内，并通过 `image_offset_x` 保持画布像素精准落在原选区坐标。
pub(super) fn placement_for_capture_origin(origin: &PinOrigin, editing: bool) -> CapturePlacement {
    let mut placement = origin.placement.clone();
    placement.display_name = sanitize_display_name(placement.display_name.take());
    let monitor_size = saved_monitor_logical_size(Some(&placement));
    let layout = pin_layout(origin.logical_size, 1.0, true, editing, false, monitor_size);

    let orig_x = placement.x;
    let mut x = orig_x;
    let mut y = placement.y;

    if placement.display_width > 0.0 {
        if layout.width <= placement.display_width {
            x = x.clamp(
                placement.display_x,
                placement.display_x + placement.display_width - layout.width,
            );
        } else {
            x = x.max(placement.display_x);
        }
    }
    if placement.display_height > 0.0 {
        if layout.height <= placement.display_height {
            y = y.clamp(
                placement.display_y,
                placement.display_y + placement.display_height - layout.height,
            );
        } else {
            y = y.max(placement.display_y);
        }
    }

    let image_offset_x = if orig_x > x {
        (orig_x - x)
            .clamp(0.0, (layout.width - layout.image_width).max(0.0))
            .round()
    } else {
        0.0
    };

    placement.x = x;
    placement.y = y;
    CapturePlacement {
        placement,
        image_offset_x,
    }
}

pub(super) fn clamped_logical_position(
    saved: &StoredPinPlacement,
    window_logical_size: (f64, f64),
) -> (f64, f64) {
    let mut x = saved.x;
    let mut y = saved.y;
    if saved.display_width > 0.0 && saved.display_width >= window_logical_size.0.max(0.0) {
        x = x.clamp(
            saved.display_x,
            saved.display_x + saved.display_width - window_logical_size.0.max(0.0),
        );
    }
    if saved.display_height > 0.0 && saved.display_height >= window_logical_size.1.max(0.0) {
        y = y.clamp(
            saved.display_y,
            saved.display_y + saved.display_height - window_logical_size.1.max(0.0),
        );
    }
    (x, y)
}

pub(super) fn clamp_wayland_position(
    saved: &StoredPinPlacement,
    window_logical_size: (f64, f64),
) -> (i32, i32) {
    let (x, y) = clamped_logical_position(saved, window_logical_size);
    (x.round() as i32, y.round() as i32)
}

#[cfg(not(target_os = "macos"))]
pub(super) fn fallback_physical_position(
    saved: &StoredPinPlacement,
    window_logical_size: (f64, f64),
) -> (i32, i32) {
    let (lx, ly) = clamped_logical_position(saved, window_logical_size);
    let scale = saved.display_scale.max(0.5);
    ((lx * scale).round() as i32, (ly * scale).round() as i32)
}

fn monitor_logical_bounds(monitor: &MonitorGeometry) -> (f64, f64, f64, f64) {
    let factor = monitor.scale_factor.max(0.5);
    (
        f64::from(monitor.pos.0) / factor,
        f64::from(monitor.pos.1) / factor,
        f64::from(monitor.size.0) / factor,
        f64::from(monitor.size.1) / factor,
    )
}

pub(super) fn restore_physical_position(
    saved: &StoredPinPlacement,
    monitors: &[MonitorGeometry],
    primary_name: Option<&str>,
    window_logical_size: (f64, f64),
) -> Option<(i32, i32)> {
    let valid: Vec<&MonitorGeometry> = monitors
        .iter()
        .filter(|item| item.size.0 > 0 && item.size.1 > 0)
        .collect();
    let target = saved
        .display_name
        .as_ref()
        .and_then(|name| {
            valid
                .iter()
                .copied()
                .find(|item| item.name.as_deref() == Some(name.as_str()))
        })
        // 跨平台 `xcap` 与 `winit` 的显示器名称格式可能不同（如 Windows `\\.\DISPLAY1`），
        // 名称未命中时优先按保存的显示器逻辑矩形或锚点坐标匹配显示器。
        .or_else(|| {
            (saved.display_width > 0.0 && saved.display_height > 0.0)
                .then(|| {
                    valid
                        .iter()
                        .copied()
                        .find(|item| {
                            let (mx, my, mw, mh) = monitor_logical_bounds(item);
                            (mx - saved.display_x).abs() <= 2.0
                                && (my - saved.display_y).abs() <= 2.0
                                && (mw - saved.display_width).abs() <= 2.0
                                && (mh - saved.display_height).abs() <= 2.0
                        })
                        .or_else(|| {
                            valid.iter().copied().find(|item| {
                                let (mx, my, mw, mh) = monitor_logical_bounds(item);
                                saved.x >= mx - 2.0
                                    && saved.x < mx + mw + 2.0
                                    && saved.y >= my - 2.0
                                    && saved.y < my + mh + 2.0
                            })
                        })
                })
                .flatten()
        })
        .or_else(|| {
            primary_name.and_then(|name| {
                valid
                    .iter()
                    .copied()
                    .find(|item| item.name.as_deref() == Some(name))
            })
        })
        .or_else(|| valid.first().copied())?;

    let factor = target.scale_factor.max(0.5);
    let (mon_logical_x, mon_logical_y, mon_w, mon_h) = monitor_logical_bounds(target);

    // 使用显示器相对逻辑偏移恢复位置，避免跨屏混合 DPI 或重排后窗口偏移到屏外。
    let (rel_x, rel_y) = if saved.display_width > 0.0 && saved.display_height > 0.0 {
        (saved.x - saved.display_x, saved.y - saved.display_y)
    } else {
        (saved.x - mon_logical_x, saved.y - mon_logical_y)
    };

    let max_rel_x = (mon_w - window_logical_size.0.max(0.0)).max(0.0);
    let max_rel_y = (mon_h - window_logical_size.1.max(0.0)).max(0.0);
    let clamped_rel_x = rel_x.clamp(0.0, max_rel_x);
    let clamped_rel_y = rel_y.clamp(0.0, max_rel_y);

    let phys_x = target.pos.0 + (clamped_rel_x * factor).round() as i32;
    let phys_y = target.pos.1 + (clamped_rel_y * factor).round() as i32;

    let win_phys_w = (window_logical_size.0.max(0.0) * factor).round() as i32;
    let win_phys_h = (window_logical_size.1.max(0.0) * factor).round() as i32;
    let max_phys_x = target.pos.0 + i32::try_from(target.size.0).unwrap_or(i32::MAX) - win_phys_w;
    let max_phys_y = target.pos.1 + i32::try_from(target.size.1).unwrap_or(i32::MAX) - win_phys_h;

    Some((
        phys_x.clamp(target.pos.0, max_phys_x.max(target.pos.0)),
        phys_y.clamp(target.pos.1, max_phys_y.max(target.pos.1)),
    ))
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn pick_monitor_for_rect(
    pin: LogicalRect,
    monitors: &[LogicalRect],
) -> Option<LogicalRect> {
    let cx = pin.x + pin.width.max(1.0) / 2.0;
    let cy = pin.y + pin.height.max(1.0) / 2.0;
    if let Some(found) = monitors
        .iter()
        .copied()
        .find(|m| cx >= m.x && cx < m.x + m.width && cy >= m.y && cy < m.y + m.height)
    {
        return Some(found);
    }
    let mut best: Option<(f64, LogicalRect)> = None;
    for &m in monitors {
        let ix = (pin.x + pin.width).min(m.x + m.width) - pin.x.max(m.x);
        let iy = (pin.y + pin.height).min(m.y + m.height) - pin.y.max(m.y);
        let area = ix.max(0.0) * iy.max(0.0);
        if area > 0.0 && best.is_none_or(|(best_area, _)| area > best_area) {
            best = Some((area, m));
        }
    }
    best.map(|(_, m)| m).or_else(|| monitors.first().copied())
}

pub(super) fn detached_edit_bar_rect(pin: LogicalRect, monitor: LogicalRect) -> LogicalRect {
    let w = DETACHED_EDIT_BAR_W
        .min((monitor.width - 2.0 * MONITOR_EDGE_PAD).max(320.0))
        .round();
    let h = DETACHED_EDIT_BAR_H;
    let min_x = monitor.x + MONITOR_EDGE_PAD;
    let max_x = (monitor.x + monitor.width - w - MONITOR_EDGE_PAD).max(min_x);
    let x = (pin.x + (pin.width - w) / 2.0).clamp(min_x, max_x).round();
    let min_y = monitor.y + MONITOR_EDGE_PAD;
    let max_y = (monitor.y + monitor.height - h - MONITOR_EDGE_PAD).max(min_y);
    let below_y = pin.y + pin.height + DETACHED_GAP;
    let above_y = pin.y - h - DETACHED_GAP;
    let y = if below_y <= max_y {
        below_y
    } else if above_y >= min_y {
        above_y
    } else {
        (pin.y + pin.height - h - 8.0).clamp(min_y, max_y)
    }
    .round();
    LogicalRect {
        x,
        y,
        width: w,
        height: h,
    }
}

pub(super) fn detached_adjustments_rect(
    bar: LogicalRect,
    pin: LogicalRect,
    monitor: LogicalRect,
    watermark_open: bool,
) -> LogicalRect {
    let w = DETACHED_ADJ_W
        .min((monitor.width - 2.0 * MONITOR_EDGE_PAD).max(240.0))
        .round();
    let target_h = if watermark_open {
        DETACHED_ADJ_WATERMARK_H
    } else {
        DETACHED_ADJ_COMPACT_H
    };
    let h = target_h
        .min((monitor.height - 2.0 * MONITOR_EDGE_PAD).max(160.0))
        .round();
    let min_x = monitor.x + MONITOR_EDGE_PAD;
    let max_x = (monitor.x + monitor.width - w - MONITOR_EDGE_PAD).max(min_x);
    let x = (bar.x + (bar.width - w) / 2.0).clamp(min_x, max_x).round();
    let min_y = monitor.y + MONITOR_EDGE_PAD;
    let max_y = (monitor.y + monitor.height - h - MONITOR_EDGE_PAD).max(min_y);
    let below_bar = bar.y + bar.height + DETACHED_GAP;
    let above_bar = bar.y - h - DETACHED_GAP;
    // 默认放在背离贴图画布的一侧，避免遮挡实时色彩/圆角/水印预览。
    let y = if bar.y >= pin.y + pin.height - 1.0 {
        if below_bar <= max_y {
            below_bar
        } else if above_bar >= min_y {
            above_bar
        } else {
            above_bar.clamp(min_y, max_y)
        }
    } else if above_bar >= min_y {
        above_bar
    } else if below_bar <= max_y {
        below_bar
    } else {
        above_bar.clamp(min_y, max_y)
    }
    .round();
    LogicalRect {
        x,
        y,
        width: w,
        height: h,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::winit_030::winit::dpi::PhysicalPosition;

    #[test]
    fn zoom_and_opacity_normalization_clamp_and_remove_float_drift() {
        assert_eq!(normalize_zoom_for(1.50000011920929, true), 1.5);
        assert_eq!(normalize_zoom_for(25.0, true), 24.0);
        assert_eq!(normalize_zoom_for(0.05, true), 0.1);
        assert_eq!(normalize_zoom_for(f64::NAN, true), 1.0);
        assert_eq!(normalize_zoom_for(24.0, false), 4.0);
        assert_eq!(normalize_zoom_for(0.1, false), 0.25);

        // 低倍率下微小触控板增量不得因四舍五入退回原值而卡死。
        let tiny_step = 0.15
            * wheel_zoom_multiplier(
                MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, 0.25)),
                2.0,
            )
            .unwrap();
        let next = normalize_zoom_for(tiny_step, true);
        assert!(next - 0.15 > ZOOM_CHANGE_EPSILON, "next={next}");

        assert_eq!(persist_zoom(24.0), 4.0);
        assert_eq!(persist_zoom(0.1), 0.25);
        assert_eq!(persist_zoom(1.50000011920929), 1.5);
        assert_eq!(persist_zoom(f64::NAN), 1.0);

        assert_eq!(normalize_opacity(0.65000004), 0.65);
        assert_eq!(normalize_opacity(0.05), 0.15);
        assert_eq!(normalize_opacity(1.2), 1.0);
        assert_eq!(normalize_opacity(f64::NAN), 1.0);
    }

    #[test]
    fn wheel_zoom_multiplier_supports_stepless_exponential_line_and_pixel_deltas() {
        let up = wheel_zoom_multiplier(MouseScrollDelta::LineDelta(0.0, 1.0), 1.0).unwrap();
        let down = wheel_zoom_multiplier(MouseScrollDelta::LineDelta(0.0, -1.0), 1.0).unwrap();
        assert!((up - WHEEL_ZOOM_BASE).abs() < 1e-9);
        assert!((up * down - 1.0).abs() < 1e-9);
        assert!(wheel_zoom_multiplier(MouseScrollDelta::LineDelta(0.0, 0.0), 1.0).is_none());

        // 触控板细微 PixelDelta 无需等待凑满一整步，立即连续平滑缩放。
        let trackpad_small = wheel_zoom_multiplier(
            MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, 6.0)),
            2.0,
        )
        .unwrap();
        assert!(trackpad_small > 1.0 && trackpad_small < WHEEL_ZOOM_BASE);
        let trackpad_one_step = wheel_zoom_multiplier(
            MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, 48.0)),
            2.0,
        )
        .unwrap();
        assert!((trackpad_one_step - WHEEL_ZOOM_BASE).abs() < 1e-9);

        // 极端合成滚轮事件必须钳位在有限范围内，不能溢出为 INFINITY 导致缩放复位。
        let extreme_up =
            wheel_zoom_multiplier(MouseScrollDelta::LineDelta(0.0, 10_000.0), 1.0).unwrap();
        assert!(extreme_up.is_finite() && extreme_up > MAX_ZOOM);
        let extreme_px = wheel_zoom_multiplier(
            MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, 1e9)),
            1.0,
        )
        .unwrap();
        assert!(extreme_px.is_finite() && extreme_px > MAX_ZOOM);
    }

    #[test]
    fn wheel_steps_handle_line_and_hidpi_pixel_deltas() {
        let mut accum = 0.0;
        assert_eq!(
            wheel_steps(MouseScrollDelta::LineDelta(0.0, 1.0), 1.0, &mut accum),
            1
        );
        assert_eq!(
            wheel_steps(MouseScrollDelta::LineDelta(0.0, -0.2), 1.0, &mut accum),
            -1
        );
        assert_eq!(
            wheel_steps(MouseScrollDelta::LineDelta(0.0, 0.0), 1.0, &mut accum),
            0
        );

        // HiDPI scale_factor=2.0 下，单步需要 48px 物理位移（24px 逻辑位移），并保留余数。
        assert_eq!(
            wheel_steps(
                MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, 30.0)),
                2.0,
                &mut accum
            ),
            0
        );
        assert!((accum - 15.0).abs() < 1e-9);
        assert_eq!(
            wheel_steps(
                MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, 30.0)),
                2.0,
                &mut accum
            ),
            1
        );
        assert!((accum - 6.0).abs() < 1e-9);
    }

    #[test]
    fn initial_fit_and_scaled_viewport_preserve_1_to_1_capture_and_hidpi_edits() {
        assert_eq!(fit_initial_viewport(320, 200), (320.0, 200.0));
        let fitted = fit_initial_viewport(1920, 1080);
        assert!((fitted.0 - 760.0).abs() < 1e-6);
        assert!((fitted.1 - 427.5).abs() < 1e-6);

        // 截图来源的大尺寸选区（1200×700）在工作区内按原大小 1:1 展示，不缩进 760×520 卡片盒。
        let capture_1x = pin_layout(
            (1200.0, 700.0),
            1.0,
            true,
            false,
            false,
            Some((1920.0, 1200.0)),
        );
        assert_eq!((capture_1x.width, capture_1x.height), (1200.0, 700.0));

        // HiDPI 2x 截图在逻辑视口 (500, 300)、物理像素 (1000, 600) 下添加标注不改变物理宽高，视口保持 (500, 300)。
        assert_eq!(
            scaled_viewport((500.0, 300.0), (1000, 600), (1000, 600)),
            (500.0, 300.0)
        );
        // 裁剪一半物理像素时，逻辑视口同比例缩小 50%。
        assert_eq!(
            scaled_viewport((500.0, 300.0), (1000, 600), (500, 300)),
            (250.0, 150.0)
        );
    }

    #[test]
    fn pin_layout_scales_past_150_percent_and_accounts_for_editing_and_monitor_bounds() {
        let normal = pin_layout(
            (320.0, 200.0),
            1.0,
            true,
            false,
            false,
            Some((1920.0, 1200.0)),
        );
        assert_eq!((normal.width, normal.height), (320.0, 200.0));
        assert_eq!(normal.desired_width, 0.0);

        let zoomed_200 = pin_layout(
            (320.0, 200.0),
            2.0,
            true,
            false,
            false,
            Some((1920.0, 1200.0)),
        );
        assert_eq!((zoomed_200.width, zoomed_200.height), (640.0, 400.0));

        let shrunk = pin_layout(
            (320.0, 200.0),
            0.25,
            true,
            false,
            false,
            Some((1920.0, 1200.0)),
        );
        assert_eq!((shrunk.width, shrunk.height), (156.0, 64.0));
        assert_eq!(shrunk.desired_width, 80.0);

        let text = pin_layout(
            (200.0, 100.0),
            1.0,
            false,
            false,
            false,
            Some((1920.0, 1200.0)),
        );
        assert_eq!((text.width, text.height), (228.0, 124.0));

        // 纯等比外窗扩张：贴近桌面可用工作区上限（1920×1200 -> 1856×1104），绝不裁切图片。
        let large_400 = pin_layout(
            (1920.0, 1080.0),
            4.0,
            true,
            false,
            false,
            Some((1920.0, 1200.0)),
        );
        assert_eq!((large_400.width, large_400.height), (1856.0, 1044.0));
        assert_eq!(large_400.desired_width, 0.0);

        let zoomed_2400 = pin_layout(
            (320.0, 200.0),
            24.0,
            true,
            false,
            false,
            Some((1920.0, 1200.0)),
        );
        assert_eq!((zoomed_2400.width, zoomed_2400.height), (1766.0, 1104.0));

        let longshot_400 = pin_layout(
            (400.0, 2400.0),
            4.0,
            true,
            false,
            false,
            Some((1920.0, 1200.0)),
        );
        assert_eq!((longshot_400.width, longshot_400.height), (184.0, 1104.0));
        assert_eq!(longshot_400.desired_width, 0.0);

        let editing = pin_layout(
            (320.0, 200.0),
            1.0,
            true,
            true,
            false,
            Some((1920.0, 1200.0)),
        );
        assert_eq!(editing.width, 544.0);
        assert_eq!(editing.height, 284.0);
        assert_eq!(editing.desired_width, 320.0);
        let adjusting = pin_layout(
            (320.0, 200.0),
            1.0,
            true,
            true,
            true,
            Some((1920.0, 1200.0)),
        );
        assert_eq!(adjusting.width, 544.0);
        assert_eq!(adjusting.height, 360.0);
    }

    #[test]
    fn pin_layout_max_zoom_clamps_cleanly_to_desktop_workarea_without_overscroll() {
        let monitors = [
            (1280.0, 800.0),
            (1707.0, 1067.0),
            (1920.0, 1080.0),
            (1920.0, 1200.0),
            (2560.0, 1440.0),
        ];
        for (mon_w, mon_h) in monitors {
            let max_z = max_zoom_for((800.0, 500.0), true, false, false, Some((mon_w, mon_h)));
            assert!(
                max_z > 1.3,
                "expected usable zoom margin on {mon_w}x{mon_h}, got {max_z}"
            );
            let at_max = pin_layout(
                (800.0, 500.0),
                max_z,
                true,
                false,
                false,
                Some((mon_w, mon_h)),
            );
            let overscrolled = pin_layout(
                (800.0, 500.0),
                max_z * 2.0,
                true,
                false,
                false,
                Some((mon_w, mon_h)),
            );
            assert_eq!(
                (at_max.width, at_max.height),
                (overscrolled.width, overscrolled.height)
            );
            assert!(at_max.width <= mon_w - WORKAREA_MARGIN_X + 1.0);
            assert!(at_max.height <= mon_h - WORKAREA_MARGIN_Y + 1.0);
        }

        // 小图可无损等比放大超过 10 倍铺满桌面可用宽度，且不超桌面安全上限。
        let small_max = max_zoom_for((140.0, 80.0), true, false, false, Some((1920.0, 1200.0)));
        assert!(small_max > 10.0 && (small_max - 13.258).abs() < 1e-3);
        let small_layout = pin_layout(
            (140.0, 80.0),
            small_max,
            true,
            false,
            false,
            Some((1920.0, 1200.0)),
        );
        assert_eq!((small_layout.width, small_layout.height), (1856.0, 1061.0));
        assert_eq!(
            max_zoom_for((200.0, 100.0), false, false, false, Some((1920.0, 1200.0))),
            PERSIST_MAX_ZOOM
        );
    }

    #[test]
    fn placement_for_capture_origin_preserves_origin_and_compensates_padding() {
        let base_display = StoredPinPlacement {
            x: 240.0,
            y: 120.0,
            display_name: Some("DP-1".into()),
            display_x: 0.0,
            display_y: 0.0,
            display_width: 1920.0,
            display_height: 1080.0,
            display_scale: 1.5,
        };
        let normal = PinOrigin {
            logical_size: (400.0, 150.0),
            placement: base_display.clone(),
        };
        let placed = placement_for_capture_origin(&normal, false);
        assert_eq!((placed.placement.x, placed.placement.y), (240.0, 120.0));
        assert_eq!(placed.image_offset_x, 0.0);

        // 极小选区（100×40）保持左上角原位 (200, 100) 且无水平/垂直偏移，切编辑零位移动。
        let tiny = PinOrigin {
            logical_size: (100.0, 40.0),
            placement: StoredPinPlacement {
                x: 200.0,
                y: 100.0,
                ..base_display.clone()
            },
        };
        let placed_tiny = placement_for_capture_origin(&tiny, false);
        assert_eq!(
            (placed_tiny.placement.x, placed_tiny.placement.y),
            (200.0, 100.0)
        );
        assert_eq!(placed_tiny.image_offset_x, 0.0);

        // 贴底边编辑态保留原 x 并仅垂直钳回屏内；贴右边窄图钳回后通过 image_offset_x 保持原图桌面坐标不变。
        let editing_bottom = PinOrigin {
            logical_size: (140.0, 100.0),
            placement: StoredPinPlacement {
                x: 10.0,
                y: 960.0,
                ..base_display.clone()
            },
        };
        let placed_edit = placement_for_capture_origin(&editing_bottom, true);
        assert_eq!(placed_edit.placement.x, 10.0);
        assert_eq!(placed_edit.placement.y, 1080.0 - 184.0);
        assert_eq!(placed_edit.image_offset_x, 0.0);

        let editing_right_edge = PinOrigin {
            logical_size: (140.0, 100.0),
            placement: StoredPinPlacement {
                x: 1750.0,
                y: 120.0,
                ..base_display.clone()
            },
        };
        let placed_right = placement_for_capture_origin(&editing_right_edge, true);
        assert_eq!(placed_right.placement.x, 1920.0 - 544.0);
        assert_eq!(placed_right.placement.y, 120.0);
        assert_eq!(placed_right.image_offset_x, 374.0);
        assert_eq!(
            placed_right.placement.x + placed_right.image_offset_x,
            1750.0
        );

        let editing_wide = PinOrigin {
            logical_size: (600.0, 300.0),
            placement: StoredPinPlacement {
                x: 200.0,
                y: 120.0,
                ..base_display
            },
        };
        let placed_wide = placement_for_capture_origin(&editing_wide, true);
        assert_eq!(
            (placed_wide.placement.x, placed_wide.placement.y),
            (200.0, 120.0)
        );
        assert_eq!(placed_wide.image_offset_x, 0.0);

        // 常规位置下无论窄图或宽图，进入/退出编辑位移严格为零；仅右边缘钳位退出时回弹恢复窗口 x。
        assert_eq!(edit_toggle_window_delta(0.0, 0.0), (0.0, 0.0));
        assert_eq!(
            edit_toggle_window_delta(placed_right.image_offset_x, 0.0),
            (374.0, 0.0)
        );
    }

    #[test]
    fn tall_or_fullscreen_pins_float_edit_dock_without_shrinking_canvas() {
        let view = pin_layout(
            (1920.0, 1080.0),
            1.0,
            true,
            false,
            false,
            Some((1920.0, 1200.0)),
        );
        let edit = pin_layout(
            (1920.0, 1080.0),
            1.0,
            true,
            true,
            false,
            Some((1920.0, 1200.0)),
        );
        assert!(!view.dock_overlay);
        assert!(edit.dock_overlay);
        assert_eq!((edit.width, edit.height), (view.width, view.height));
        assert_eq!(
            (edit.image_width, edit.image_height),
            (view.image_width, view.image_height)
        );

        let maxed_view = pin_layout(
            (800.0, 500.0),
            max_zoom_for((800.0, 500.0), true, false, false, Some((1920.0, 1200.0))),
            true,
            false,
            false,
            Some((1920.0, 1200.0)),
        );
        let maxed_edit = pin_layout(
            (800.0, 500.0),
            max_zoom_for((800.0, 500.0), true, true, false, Some((1920.0, 1200.0))),
            true,
            true,
            false,
            Some((1920.0, 1200.0)),
        );
        assert!(maxed_edit.dock_overlay);
        assert_eq!(
            (maxed_edit.width, maxed_edit.height),
            (maxed_view.width, maxed_view.height)
        );
    }

    #[test]
    fn origin_registry_matches_copied_rgba_pixels_and_evicts_oldest() {
        use image::Rgba;

        let mut registry = PinOriginRegistry::default();
        let make_origin = |x: f64| PinOrigin {
            logical_size: (200.0, 120.0),
            placement: StoredPinPlacement {
                x,
                y: 80.0,
                display_name: Some("DP-1".into()),
                display_x: 0.0,
                display_y: 0.0,
                display_width: 1920.0,
                display_height: 1080.0,
                display_scale: 1.5,
            },
        };
        let img_a = RgbaImage::from_fn(8, 6, |x, y| Rgba([x as u8, y as u8, 42, 255]));
        let mut img_a_changed = img_a.clone();
        img_a_changed.put_pixel(3, 2, Rgba([255, 0, 0, 255]));
        let img_wrong_dim = RgbaImage::from_pixel(6, 8, Rgba([1, 2, 3, 255]));

        registry.remember(&img_a, make_origin(110.0));
        // 经剪贴板往返的新拷贝缓冲只要宽高与 RGBA 像素一致即命中原位坐标。
        let roundtrip = RgbaImage::from_raw(8, 6, img_a.as_raw().to_vec()).unwrap();
        assert_eq!(registry.lookup(&roundtrip), Some(make_origin(110.0)));
        assert_eq!(registry.lookup(&img_a_changed), None);
        assert_eq!(registry.lookup(&img_wrong_dim), None);

        // 超过 16 条容量时淘汰最旧项，保留最新 16 项。
        for i in 1..=16u8 {
            let entry = RgbaImage::from_pixel(8, 6, Rgba([i, i, i, 255]));
            registry.remember(&entry, make_origin(200.0 + f64::from(i)));
        }
        assert_eq!(registry.lookup(&img_a), None);
        let newest = RgbaImage::from_pixel(8, 6, Rgba([16, 16, 16, 255]));
        assert_eq!(registry.lookup(&newest), Some(make_origin(216.0)));
    }

    #[test]
    fn restore_physical_position_handles_mixed_dpi_monitors_geometry_fallback_and_wayland_clamp() {
        let edp = MonitorGeometry {
            name: Some("eDP-1".into()),
            pos: (0, 966),
            size: (2560, 1600),
            scale_factor: 2560.0 / 1920.0,
        };
        let hdmi = MonitorGeometry {
            name: Some("HDMI-1".into()),
            pos: (1920, 0),
            size: (2560, 1440),
            scale_factor: 1.0,
        };
        let monitors = vec![edp.clone(), hdmi.clone()];

        let on_hdmi = StoredPinPlacement {
            x: 2120.0,
            y: 120.0,
            display_name: Some("HDMI-1".into()),
            display_x: 1920.0,
            display_y: 0.0,
            display_width: 2560.0,
            display_height: 1440.0,
            display_scale: 1.0,
        };
        assert_eq!(
            restore_physical_position(&on_hdmi, &monitors, Some("eDP-1"), (460.0, 410.0)),
            Some((2120, 120))
        );

        // 名称与 winit 不一致时，应凭保存的显示器逻辑矩形准确匹配 HDMI-1，而不是误落回 primary eDP-1。
        let renamed_hdmi = StoredPinPlacement {
            display_name: Some(r"\\.\DISPLAY2".into()),
            ..on_hdmi
        };
        assert_eq!(
            restore_physical_position(&renamed_hdmi, &monitors, Some("eDP-1"), (460.0, 410.0)),
            Some((2120, 120))
        );

        let on_edp = StoredPinPlacement {
            x: 180.0,
            y: 825.0,
            display_name: Some("eDP-1".into()),
            display_x: 0.0,
            display_y: 724.5,
            display_width: 1920.0,
            display_height: 1200.0,
            display_scale: edp.scale_factor,
        };
        assert_eq!(
            restore_physical_position(&on_edp, &monitors, Some("eDP-1"), (460.0, 410.0)),
            Some((240, 1100))
        );

        let missing_display = StoredPinPlacement {
            x: 6760.0,
            y: 1200.0,
            display_name: Some("DP-9".into()),
            display_x: 4480.0,
            display_y: 0.0,
            display_width: 2560.0,
            display_height: 1440.0,
            display_scale: 1.0,
        };
        assert_eq!(
            restore_physical_position(&missing_display, &monitors, Some("eDP-1"), (460.0, 410.0)),
            Some((1947, 2019))
        );

        assert_eq!(clamp_wayland_position(&on_edp, (460.0, 410.0)), (180, 825));

        // 退化显示器条目（宽高为 0）不得截断窗口，并应由 fallback_physical_position 按保存倍率还原。
        let degenerate = [MonitorGeometry {
            name: Some("eDP-1".into()),
            pos: (0, 0),
            size: (0, 0),
            scale_factor: 1.5,
        }];
        assert_eq!(
            restore_physical_position(&on_hdmi, &degenerate, Some("eDP-1"), (460.0, 410.0)),
            None
        );
        #[cfg(not(target_os = "macos"))]
        {
            assert_eq!(
                fallback_physical_position(&on_hdmi, (460.0, 410.0)),
                (2120, 120)
            );
            assert_eq!(
                fallback_physical_position(&on_edp, (460.0, 410.0)),
                (240, 1100)
            );
        }
    }

    #[test]
    fn detached_edit_bar_and_adjustments_track_pin_across_edges_and_monitors() {
        let edp = LogicalRect {
            x: 0.0,
            y: 725.0,
            width: 1920.0,
            height: 1200.0,
        };
        let hdmi = LogicalRect {
            x: 1920.0,
            y: 0.0,
            width: 2560.0,
            height: 1440.0,
        };
        let monitors = [edp, hdmi];

        // 1. 常规居中窄图：工具栏放在正下方并居中对齐，不放大窄图本身。
        let narrow_center = LogicalRect {
            x: 400.0,
            y: 900.0,
            width: 200.0,
            height: 120.0,
        };
        assert_eq!(pick_monitor_for_rect(narrow_center, &monitors), Some(edp));
        let bar_center = detached_edit_bar_rect(narrow_center, edp);
        assert_eq!(
            bar_center,
            LogicalRect {
                x: 232.0,
                y: 1026.0,
                width: 536.0,
                height: 78.0,
            }
        );

        // 2. 左/右贴边窄图：工具栏独立钳位至显示器安全边距内，不推动贴图窗口。
        let near_left = LogicalRect {
            x: 12.0,
            y: 900.0,
            width: 160.0,
            height: 100.0,
        };
        let bar_left = detached_edit_bar_rect(near_left, edp);
        assert_eq!(bar_left.x, 6.0);
        assert_eq!(bar_left.y, 1006.0);

        let near_right = LogicalRect {
            x: 1800.0,
            y: 900.0,
            width: 100.0,
            height: 100.0,
        };
        let bar_right = detached_edit_bar_rect(near_right, edp);
        assert_eq!(bar_right.x, 1920.0 - 536.0 - 6.0);
        assert_eq!(bar_right.y, 1006.0);

        // 3. 贴底缘贴图：下方放不下时自动翻转至贴图正上方。
        let near_bottom = LogicalRect {
            x: 2000.0,
            y: 1250.0,
            width: 300.0,
            height: 150.0,
        };
        assert_eq!(pick_monitor_for_rect(near_bottom, &monitors), Some(hdmi));
        let bar_above = detached_edit_bar_rect(near_bottom, hdmi);
        assert_eq!(
            bar_above,
            LogicalRect {
                x: 1926.0,
                y: 1250.0 - 78.0 - 6.0,
                width: 536.0,
                height: 78.0,
            }
        );

        // 4. 满屏大图：上下都放不下时贴底缘悬浮于贴图内部。
        let full_hdmi = LogicalRect {
            x: 1952.0,
            y: 48.0,
            width: 2496.0,
            height: 1344.0,
        };
        let bar_overlay = detached_edit_bar_rect(full_hdmi, hdmi);
        assert_eq!(bar_overlay.x, 1952.0 + (2496.0 - 536.0) / 2.0);
        assert_eq!(bar_overlay.y, (48.0 + 1344.0 - 78.0 - 8.0));

        // 5. 独立调节窗：栏在图下且下面有空间时放到栏下方；关闭/展开水印高度精确切换。
        let adj_below = detached_adjustments_rect(bar_center, narrow_center, edp, false);
        assert_eq!(
            adj_below,
            LogicalRect {
                x: 232.0 + (536.0 - 312.0) / 2.0,
                y: 1026.0 + 78.0 + 6.0,
                width: 312.0,
                height: DETACHED_ADJ_COMPACT_H,
            }
        );
        let adj_wm = detached_adjustments_rect(bar_center, narrow_center, edp, true);
        assert_eq!(adj_wm.height, DETACHED_ADJ_WATERMARK_H);

        // 栏在图上或贴底时，调节窗避开遮挡：贴底翻转至上方，在图上则向栏上方延伸。
        let adj_above_bar = detached_adjustments_rect(bar_above, near_bottom, hdmi, false);
        assert_eq!(adj_above_bar.y, bar_above.y - DETACHED_ADJ_COMPACT_H - 6.0);
    }
}
