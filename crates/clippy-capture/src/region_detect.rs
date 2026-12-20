use image::{GenericImageView, Rgba};

/// 在截屏冻结帧内探测到的视觉子区域（屏幕物理像素坐标）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetectedRegion {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl DetectedRegion {
    pub fn area(self) -> i64 {
        i64::from(self.width.max(0)) * i64::from(self.height.max(0))
    }

    fn contains_point(self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width && y < self.y + self.height
    }

    fn approx_eq(self, other: Self) -> bool {
        (self.x - other.x).abs() <= 10
            && (self.y - other.y).abs() <= 10
            && ((self.x + self.width) - (other.x + other.width)).abs() <= 10
            && ((self.y + self.height) - (other.y + other.height)).abs() <= 10
    }
}

const MIN_SUBREGION_W: i32 = 36;
const MIN_SUBREGION_H: i32 = 24;
const EDGE_THRESHOLD: i32 = 11;

/// 基于纯像素四向跨栏结构边缘射线扫描，识别鼠标处由内到外嵌套的 UI 卡片/面板矩形（最多 3 层）。
/// 当传入操作系统吸附窗口 `outer_bounds` 时，子区域检测严格收敛在该窗口内并保留外层窗口作为最后候选。
pub fn detect_visual_regions(
    image: &impl GenericImageView<Pixel = Rgba<u8>>,
    cursor_x: i32,
    cursor_y: i32,
    outer_bounds: Option<DetectedRegion>,
) -> Vec<DetectedRegion> {
    let img_w = image.width() as i32;
    let img_h = image.height() as i32;
    if img_w < MIN_SUBREGION_W || img_h < MIN_SUBREGION_H {
        return outer_bounds.into_iter().collect();
    }

    let search = match outer_bounds {
        Some(bounds) => {
            let x0 = bounds.x.clamp(0, img_w);
            let y0 = bounds.y.clamp(0, img_h);
            let x1 = (bounds.x + bounds.width).clamp(x0, img_w);
            let y1 = (bounds.y + bounds.height).clamp(y0, img_h);
            DetectedRegion {
                x: x0,
                y: y0,
                width: x1 - x0,
                height: y1 - y0,
            }
        }
        None => DetectedRegion {
            x: 0,
            y: 0,
            width: img_w,
            height: img_h,
        },
    };

    if !search.contains_point(cursor_x, cursor_y)
        || search.width < MIN_SUBREGION_W
        || search.height < MIN_SUBREGION_H
    {
        return outer_bounds.into_iter().collect();
    }

    // 在上下左右四条结构边界方向寻找前两层稳定跨距边框/色块边界。
    let top_edges = find_horizontal_boundaries(image, cursor_x, cursor_y, search, -1, 2);
    let bottom_edges = find_horizontal_boundaries(image, cursor_x, cursor_y, search, 1, 2);
    let left_edges = find_vertical_boundaries(image, cursor_x, cursor_y, search, -1, 2);
    let right_edges = find_vertical_boundaries(image, cursor_x, cursor_y, search, 1, 2);

    let mut candidates = Vec::new();
    let max_depth = top_edges
        .len()
        .min(bottom_edges.len())
        .min(left_edges.len())
        .min(right_edges.len())
        .min(2);

    for tier in 0..max_depth {
        let top = top_edges[tier];
        let bottom = bottom_edges[tier];
        let left = left_edges[tier];
        let right = right_edges[tier];
        let w = right - left;
        let h = bottom - top;
        if w >= MIN_SUBREGION_W
            && h >= MIN_SUBREGION_H
            && (w < search.width - 12 || h < search.height - 12)
        {
            candidates.push(DetectedRegion {
                x: left,
                y: top,
                width: w,
                height: h,
            });
        }
    }

    if let Some(outer) = outer_bounds {
        candidates.push(outer);
    }

    // 面积从小到大排列，并对几乎重合的外框去重，保留更精简的序列。
    candidates.sort_by_key(|region| region.area());
    let mut deduped: Vec<DetectedRegion> = Vec::with_capacity(3);
    for candidate in candidates {
        if !deduped.iter().any(|existing| existing.approx_eq(candidate)) {
            deduped.push(candidate);
            if deduped.len() == 3 {
                break;
            }
        }
    }
    deduped
}

fn find_horizontal_boundaries(
    image: &impl GenericImageView<Pixel = Rgba<u8>>,
    cx: i32,
    cy: i32,
    search: DetectedRegion,
    step_y: i32,
    max_hits: usize,
) -> Vec<i32> {
    let mut hits = Vec::with_capacity(max_hits);
    let x_min = search.x;
    let x_max = search.x + search.width - 1;
    let offsets = [-24i32, -12, 0, 12, 24];
    let limit = if step_y < 0 {
        search.y + 1
    } else {
        search.y + search.height - 2
    };

    let mut y = cy + step_y * 6;
    while (step_y < 0 && y >= limit) || (step_y > 0 && y <= limit) {
        let mut edge_votes = 0usize;
        let mut active_probes = 0usize;
        for offset in offsets {
            let px = cx + offset;
            if px < x_min || px > x_max {
                continue;
            }
            active_probes += 1;
            let p_inner = image.get_pixel(px as u32, (y - step_y * 2) as u32);
            let p_outer = image.get_pixel(px as u32, (y + step_y) as u32);
            let p_on = image.get_pixel(px as u32, y as u32);
            if color_delta(p_inner, p_outer) >= EDGE_THRESHOLD
                || color_delta(p_inner, p_on) >= EDGE_THRESHOLD
            {
                edge_votes += 1;
            }
        }
        // 大多数横向采样点同时跨越色阶，排除单行文字或零散图标。
        if active_probes >= 3
            && edge_votes >= active_probes.saturating_sub(1).max(3)
            && is_sustained_horizontal_span(image, cx, y, step_y, x_min, x_max)
        {
            let boundary = if step_y > 0 { y + 1 } else { y };
            if hits
                .last()
                .is_none_or(|&prev: &i32| prev.abs_diff(boundary) >= 12)
            {
                hits.push(boundary);
                if hits.len() >= max_hits {
                    break;
                }
            }
            y += step_y * 8;
            continue;
        }
        y += step_y;
    }

    if hits.is_empty() {
        hits.push(if step_y < 0 {
            search.y
        } else {
            search.y + search.height
        });
    }
    hits
}

fn find_vertical_boundaries(
    image: &impl GenericImageView<Pixel = Rgba<u8>>,
    cx: i32,
    cy: i32,
    search: DetectedRegion,
    step_x: i32,
    max_hits: usize,
) -> Vec<i32> {
    let mut hits = Vec::with_capacity(max_hits);
    let y_min = search.y;
    let y_max = search.y + search.height - 1;
    let offsets = [-16i32, -8, 0, 8, 16];
    let limit = if step_x < 0 {
        search.x + 1
    } else {
        search.x + search.width - 2
    };

    let mut x = cx + step_x * 8;
    while (step_x < 0 && x >= limit) || (step_x > 0 && x <= limit) {
        let mut edge_votes = 0usize;
        let mut active_probes = 0usize;
        for offset in offsets {
            let py = cy + offset;
            if py < y_min || py > y_max {
                continue;
            }
            active_probes += 1;
            let p_inner = image.get_pixel((x - step_x * 2) as u32, py as u32);
            let p_outer = image.get_pixel((x + step_x) as u32, py as u32);
            let p_on = image.get_pixel(x as u32, py as u32);
            if color_delta(p_inner, p_outer) >= EDGE_THRESHOLD
                || color_delta(p_inner, p_on) >= EDGE_THRESHOLD
            {
                edge_votes += 1;
            }
        }
        if active_probes >= 3
            && edge_votes >= active_probes.saturating_sub(1).max(3)
            && is_sustained_vertical_span(image, x, cy, step_x, y_min, y_max)
        {
            let boundary = if step_x > 0 { x + 1 } else { x };
            if hits
                .last()
                .is_none_or(|&prev: &i32| prev.abs_diff(boundary) >= 12)
            {
                hits.push(boundary);
                if hits.len() >= max_hits {
                    break;
                }
            }
            x += step_x * 8;
            continue;
        }
        x += step_x;
    }

    if hits.is_empty() {
        hits.push(if step_x < 0 {
            search.x
        } else {
            search.x + search.width
        });
    }
    hits
}

fn is_sustained_horizontal_span(
    image: &impl GenericImageView<Pixel = Rgba<u8>>,
    cx: i32,
    y: i32,
    step_y: i32,
    x_min: i32,
    x_max: i32,
) -> bool {
    let mut continuous = 0i32;
    for dir in [-1i32, 1i32] {
        for dist in (4..=40).step_by(4) {
            let px = cx + dir * dist;
            if px < x_min || px > x_max {
                break;
            }
            let p_in = image.get_pixel(px as u32, (y - step_y * 2) as u32);
            let p_out = image.get_pixel(px as u32, (y + step_y) as u32);
            let p_on = image.get_pixel(px as u32, y as u32);
            if color_delta(p_in, p_out) >= EDGE_THRESHOLD - 2
                || color_delta(p_in, p_on) >= EDGE_THRESHOLD - 2
            {
                continuous += 4;
            } else {
                break;
            }
        }
    }
    continuous >= 24
}

fn is_sustained_vertical_span(
    image: &impl GenericImageView<Pixel = Rgba<u8>>,
    x: i32,
    cy: i32,
    step_x: i32,
    y_min: i32,
    y_max: i32,
) -> bool {
    let mut continuous = 0i32;
    for dir in [-1i32, 1i32] {
        for dist in (4..=32).step_by(4) {
            let py = cy + dir * dist;
            if py < y_min || py > y_max {
                break;
            }
            let p_in = image.get_pixel((x - step_x * 2) as u32, py as u32);
            let p_out = image.get_pixel((x + step_x) as u32, py as u32);
            let p_on = image.get_pixel(x as u32, py as u32);
            if color_delta(p_in, p_out) >= EDGE_THRESHOLD - 2
                || color_delta(p_in, p_on) >= EDGE_THRESHOLD - 2
            {
                continuous += 4;
            } else {
                break;
            }
        }
    }
    continuous >= 16
}

fn color_delta(a: Rgba<u8>, b: Rgba<u8>) -> i32 {
    (i32::from(a[0]) - i32::from(b[0]))
        .abs()
        .max((i32::from(a[1]) - i32::from(b[1])).abs())
        .max((i32::from(a[2]) - i32::from(b[2])).abs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbaImage;

    fn fill_rect(img: &mut RgbaImage, x: u32, y: u32, w: u32, h: u32, color: Rgba<u8>) {
        for py in y..(y + h).min(img.height()) {
            for px in x..(x + w).min(img.width()) {
                img.put_pixel(px, py, color);
            }
        }
    }

    #[test]
    fn detects_nested_card_inside_panel_and_orders_small_to_large() {
        let mut img = RgbaImage::from_pixel(600, 460, Rgba([20, 24, 34, 255]));
        // 外层应用面板 (40, 30, 500, 380)
        fill_rect(&mut img, 40, 30, 500, 380, Rgba([36, 42, 56, 255]));
        // 内层白底卡片 (120, 90, 280, 180)
        fill_rect(&mut img, 120, 90, 280, 180, Rgba([248, 250, 252, 255]));
        // 卡片内模拟短文字笔画（不应被误判为外边框）
        fill_rect(&mut img, 150, 150, 14, 8, Rgba([15, 23, 42, 255]));
        fill_rect(&mut img, 170, 150, 12, 8, Rgba([15, 23, 42, 255]));

        let outer = DetectedRegion {
            x: 40,
            y: 30,
            width: 500,
            height: 380,
        };
        let regions = detect_visual_regions(&img, 180, 154, Some(outer));
        assert!(regions.len() >= 2, "got regions: {regions:?}");
        assert!(regions[0].area() < regions.last().unwrap().area());
        assert!((regions[0].x - 120).abs() <= 4);
        assert!((regions[0].y - 90).abs() <= 4);
        assert!((regions[0].width - 280).abs() <= 6);
        assert!((regions[0].height - 180).abs() <= 6);
        assert_eq!(*regions.last().unwrap(), outer);
    }
}
