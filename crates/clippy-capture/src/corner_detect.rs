use image::{GenericImageView, Rgba};

/// 用户界面可选的标准圆角候选值（像素）。
pub const CORNER_RADIUS_CANDIDATES: [u32; 10] = [0, 4, 6, 8, 10, 12, 16, 18, 20, 24];

const MAX_TEST_RADIUS: u32 = 24;
const PATCH_SIZE: u32 = 28;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetectedCornerRadius {
    pub radius: u32,
    pub confidence: u8,
    pub snapped_window: bool,
}

/// 基于桌面全图和吸附窗口边界，混合四角透明度及 45° 对角像素圆弧拟合探测窗口圆角半径。
/// 未吸附窗口（`snapped_window == false`）或全屏/贴满桌面的窗口返回 `radius = 0`。
pub fn detect_window_corner_radius(
    desktop: &impl GenericImageView<Pixel = Rgba<u8>>,
    bounds: (u32, u32, u32, u32),
    snapped_window: bool,
) -> DetectedCornerRadius {
    if !snapped_window {
        return DetectedCornerRadius {
            radius: 0,
            confidence: 0,
            snapped_window: false,
        };
    }

    let (bx, by, bw, bh) = bounds;
    let img_w = desktop.width();
    let img_h = desktop.height();
    if bw < PATCH_SIZE * 2 || bh < PATCH_SIZE * 2 || bx >= img_w || by >= img_h {
        return DetectedCornerRadius {
            radius: 0,
            confidence: 0,
            snapped_window: true,
        };
    }
    let bw = bw.min(img_w - bx);
    let bh = bh.min(img_h - by);
    if bw < PATCH_SIZE * 2 || bh < PATCH_SIZE * 2 {
        return DetectedCornerRadius {
            radius: 0,
            confidence: 0,
            snapped_window: true,
        };
    }

    // 最大化/铺满屏幕边角的窗口按直角处理，避免把桌面边距误判为大圆角。
    if bx == 0 && by == 0 && bw == img_w && bh == img_h {
        return DetectedCornerRadius {
            radius: 0,
            confidence: 95,
            snapped_window: true,
        };
    }

    let mut corner_radii = Vec::with_capacity(4);
    let corners = [
        (bx, by, 1i32, 1i32),
        (bx + bw - 1, by, -1i32, 1i32),
        (bx, by + bh - 1, 1i32, -1i32),
        (bx + bw - 1, by + bh - 1, -1i32, -1i32),
    ];

    for (cx, cy, dx, dy) in corners {
        if let Some(estimated) = estimate_corner_radius(desktop, cx, cy, dx, dy) {
            corner_radii.push(estimated);
        }
    }

    if corner_radii.len() < 2 {
        return DetectedCornerRadius {
            radius: 0,
            confidence: 20,
            snapped_window: true,
        };
    }

    corner_radii.sort_unstable();
    let median = if corner_radii.len() % 2 == 1 {
        corner_radii[corner_radii.len() / 2]
    } else {
        let mid = corner_radii.len() / 2;
        (corner_radii[mid - 1] + corner_radii[mid]) / 2
    };

    // 至少有两个角落在中位值 ±3px 内才认为结果可信，减少角标/图标误判。
    let agreeing = corner_radii
        .iter()
        .filter(|&&value| value.abs_diff(median) <= 3)
        .count();
    if agreeing < 2 {
        return DetectedCornerRadius {
            radius: 0,
            confidence: 25,
            snapped_window: true,
        };
    }

    let snapped = snap_candidate(median);
    let confidence = ((agreeing * 25) as u8).min(100);
    DetectedCornerRadius {
        radius: snapped,
        confidence,
        snapped_window: true,
    }
}

fn estimate_corner_radius(
    desktop: &impl GenericImageView<Pixel = Rgba<u8>>,
    cx: u32,
    cy: u32,
    dx: i32,
    dy: i32,
) -> Option<u32> {
    let sample = |ox: u32, oy: u32| -> Rgba<u8> {
        let px = (cx as i32 + dx * ox as i32) as u32;
        let py = (cy as i32 + dy * oy as i32) as u32;
        desktop.get_pixel(px, py)
    };

    // 优先检查带透明通道的独立窗口缓冲区：角点 alpha 显著低于内部时沿 45° 对角线找不透明边界。
    let vertex = sample(0, 0);
    let edge_h = sample(MAX_TEST_RADIUS + 2, 1);
    let edge_v = sample(1, MAX_TEST_RADIUS + 2);
    let inner = sample(16, 16);

    if vertex[3] < 64 && edge_h[3] > 200 && edge_v[3] > 200 {
        for t in 1..=12u32 {
            if sample(t, t)[3] >= 180 {
                let radius = ((t as f32) / (1.0 - std::f32::consts::FRAC_1_SQRT_2)).round() as u32;
                return Some(radius.min(MAX_TEST_RADIUS));
            }
        }
        return Some(MAX_TEST_RADIUS);
    }

    // 参考窗口边缘颜色与外围背景颜色（尽量取紧邻角点外侧像素作为外底参考）。
    let outer_bg = outer_reference_pixel(desktop, cx, cy, dx, dy).unwrap_or(vertex);
    let win_ref_dist_v = pixel_distance(edge_h, edge_v);
    let win_ref =
        if win_ref_dist_v <= 64 || pixel_distance(edge_h, inner) <= pixel_distance(edge_v, inner) {
            edge_h
        } else {
            edge_v
        };

    // 如果角点外侧颜色与窗口边缘颜色几乎一致，说明没有圆角遮露背景。
    let contrast = pixel_distance(outer_bg, win_ref);
    if contrast < 18 {
        return None;
    }

    // 顶点与窗口边缘一致 -> 直角窗口（R = 0）。
    if pixel_distance(sample(1, 1), win_ref) <= (contrast / 4).max(10) {
        return Some(0);
    }

    // 沿 45° 对角线查找从“外部/阴影”稳定跨入“窗口本体”的像素距离 t。
    // 对任意半径 R，圆弧与 45° 对角线的理论交点在 d_45 = (1 - 1/sqrt(2)) * R ≈ 0.2929 * R。
    for t in 1..=11u32 {
        let diag = sample(t, t);
        let d_win = pixel_distance(diag, win_ref);
        let d_inner = pixel_distance(diag, inner);
        let d_bg = pixel_distance(diag, outer_bg);
        if (d_win <= d_bg && d_win <= (contrast / 2).max(16)) || (d_inner < d_bg && d_inner <= 22) {
            if t == 1 && pixel_distance(sample(2, 2), win_ref) <= 14 {
                return Some(4);
            }
            let raw = (t as f32 - 0.35).max(0.5) / (1.0 - std::f32::consts::FRAC_1_SQRT_2);
            let radius = (raw.round() as u32).clamp(0, MAX_TEST_RADIUS);
            if verify_arc_symmetry(&sample, radius, win_ref, outer_bg) {
                return Some(radius);
            }
        }
    }

    None
}

fn verify_arc_symmetry(
    sample: &impl Fn(u32, u32) -> Rgba<u8>,
    radius: u32,
    win_ref: Rgba<u8>,
    outer_bg: Rgba<u8>,
) -> bool {
    if radius <= 4 {
        return true;
    }
    let edge_offset = (radius + 2).min(MAX_TEST_RADIUS + 3);
    let on_top_edge = sample(edge_offset, 1);
    let on_left_edge = sample(1, edge_offset);
    let outer_corner = sample(1, 1);
    let top_matches =
        pixel_distance(on_top_edge, win_ref) <= pixel_distance(on_top_edge, outer_bg) + 12;
    let left_matches =
        pixel_distance(on_left_edge, win_ref) <= pixel_distance(on_left_edge, outer_bg) + 12;
    let corner_is_outer =
        pixel_distance(outer_corner, outer_bg) <= pixel_distance(outer_corner, win_ref);
    top_matches && left_matches && corner_is_outer
}

fn outer_reference_pixel(
    desktop: &impl GenericImageView<Pixel = Rgba<u8>>,
    cx: u32,
    cy: u32,
    dx: i32,
    dy: i32,
) -> Option<Rgba<u8>> {
    let ox = cx as i32 - dx * 2;
    let oy = cy as i32 - dy * 2;
    if ox >= 0 && oy >= 0 && (ox as u32) < desktop.width() && (oy as u32) < desktop.height() {
        Some(desktop.get_pixel(ox as u32, oy as u32))
    } else {
        None
    }
}

fn pixel_distance(a: Rgba<u8>, b: Rgba<u8>) -> u32 {
    let dr = i32::from(a[0]) - i32::from(b[0]);
    let dg = i32::from(a[1]) - i32::from(b[1]);
    let db = i32::from(a[2]) - i32::from(b[2]);
    let da = i32::from(a[3]) - i32::from(b[3]);
    (dr.abs() + dg.abs() + db.abs() + da.abs()) as u32
}

fn snap_candidate(value: u32) -> u32 {
    CORNER_RADIUS_CANDIDATES
        .iter()
        .copied()
        .min_by_key(|&candidate| (candidate.abs_diff(value), candidate))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbaImage;

    fn draw_window(width: u32, height: u32, rect: (u32, u32, u32, u32), radius: u32) -> RgbaImage {
        let mut img = RgbaImage::from_pixel(width, height, Rgba([24, 32, 48, 255]));
        let (rx, ry, rw, rh) = rect;
        let r_f = radius as f32;
        for py in ry..(ry + rh) {
            for px in rx..(rx + rw) {
                let lx = (px - rx) as f32 + 0.5;
                let ly = (py - ry) as f32 + 0.5;
                let w_f = rw as f32;
                let h_f = rh as f32;
                let mut inside = true;
                if radius > 0 {
                    let cx = if lx < r_f {
                        Some(r_f)
                    } else if lx > w_f - r_f {
                        Some(w_f - r_f)
                    } else {
                        None
                    };
                    let cy = if ly < r_f {
                        Some(r_f)
                    } else if ly > h_f - r_f {
                        Some(h_f - r_f)
                    } else {
                        None
                    };
                    if let (Some(cx), Some(cy)) = (cx, cy) {
                        let dist_sq = (lx - cx).powi(2) + (ly - cy).powi(2);
                        inside = dist_sq <= r_f * r_f;
                    }
                }
                if inside {
                    img.put_pixel(px, py, Rgba([244, 246, 250, 255]));
                }
            }
        }
        img
    }

    #[test]
    fn unsnapped_capture_always_reports_zero_radius() {
        let img = draw_window(400, 300, (40, 40, 260, 200), 12);
        let detected = detect_window_corner_radius(&img, (40, 40, 260, 200), false);
        assert_eq!(detected.radius, 0);
        assert!(!detected.snapped_window);
    }

    #[test]
    fn sharp_window_detects_zero_radius() {
        let img = draw_window(400, 300, (40, 40, 260, 200), 0);
        let detected = detect_window_corner_radius(&img, (40, 40, 260, 200), true);
        assert_eq!(detected.radius, 0);
    }

    #[test]
    fn rounded_windows_snap_to_nearest_standard_radius() {
        for expected in [8u32, 12, 16, 24] {
            let img = draw_window(420, 320, (50, 40, 300, 220), expected);
            let detected = detect_window_corner_radius(&img, (50, 40, 300, 220), true);
            assert!(
                detected.radius.abs_diff(expected) <= 4,
                "expected ~{expected}, got {}",
                detected.radius
            );
            assert!(detected.radius > 0);
        }
    }

    #[test]
    fn fullscreen_window_detects_zero_radius() {
        let img = RgbaImage::from_pixel(320, 240, Rgba([244, 246, 250, 255]));
        let detected = detect_window_corner_radius(&img, (0, 0, 320, 240), true);
        assert_eq!(detected.radius, 0);
    }
}
