use image::{GenericImageView, Rgba, RgbaImage};

/// 用户界面可选的标准圆角候选值（像素）。
pub const CORNER_RADIUS_CANDIDATES: [u32; 10] = [0, 4, 6, 8, 10, 12, 16, 18, 20, 24];

const MAX_TEST_RADIUS: u32 = 32;
const PATCH_SIZE: u32 = 38;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetectedCornerRadius {
    pub radius: u32,
    pub confidence: u8,
    pub snapped_window: bool,
}

/// 基于桌面全图和吸附窗口边界，利用 2D L 型边缘像素圆弧最小二乘拟合探测窗口圆角半径。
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
        (corner_radii[mid - 1] + corner_radii[mid]).div_ceil(2)
    };

    // 至少有两个角落在中位值容差内才认为结果可信，避免角标/图标误判同时不再向下粗取整。
    let tol = if median >= 16 { 3 } else { 2 };
    let agreeing = corner_radii
        .iter()
        .filter(|&&value| value.abs_diff(median) <= tol)
        .count();
    if agreeing < 2 {
        return DetectedCornerRadius {
            radius: 0,
            confidence: 25,
            snapped_window: true,
        };
    }

    let confidence = ((agreeing * 25) as u8).min(100);
    DetectedCornerRadius {
        radius: median,
        confidence,
        snapped_window: true,
    }
}

/// 去除桌面合成抓屏裁切圆角边缘 1–2px 内残留的底层背景颜色混入（保留透明通道裁切一致性）。
pub fn decontaminate_window_corners(image: &mut RgbaImage, radius: f32) {
    if !radius.is_finite() || radius < 2.0 {
        return;
    }
    let (w, h) = image.dimensions();
    if w < 8 || h < 8 {
        return;
    }
    let r = radius.round().min(w.min(h) as f32 / 2.0);
    if r < 2.0 {
        return;
    }

    let src = image.clone();
    let max_coord = w.min(h).saturating_sub(5);
    let edge_off = (r as u32 + 2).min(max_coord);
    let lim_x = (r as u32 + 1).min(w - 1);
    let lim_y = (r as u32 + 1).min(h - 1);
    let corners = [
        (0u32, 0u32, 1i32, 1i32),
        (w - 1, 0u32, -1i32, 1i32),
        (0u32, h - 1, 1i32, -1i32),
        (w - 1, h - 1, -1i32, -1i32),
    ];

    for (cx, cy, dx, dy) in corners {
        let src_sample = |ox: u32, oy: u32| -> Rgba<u8> {
            let px = (cx as i32 + dx * ox as i32) as u32;
            let py = (cy as i32 + dy * oy as i32) as u32;
            *src.get_pixel(px, py)
        };

        // 若角点本身已是透明通道（原生窗口缓冲抓图），无需去色边。
        if src_sample(0, 0)[3] < 240 {
            continue;
        }

        let mut bg_pts = Vec::with_capacity(6);
        for (ox, oy) in [(0u32, 0u32), (1, 0), (0, 1), (2, 0), (0, 2), (1, 1)] {
            if ox >= w || oy >= h {
                continue;
            }
            let lx = ox as f32 + 0.5;
            let ly = oy as f32 + 0.5;
            if lx < r && ly < r && (r - lx).hypot(r - ly) > r + 1.0 {
                bg_pts.push(src_sample(ox, oy));
            }
        }
        if bg_pts.is_empty() {
            bg_pts.push(src_sample(0, 0));
        }
        let bg = average_rgb(&bg_pts);

        let mut in_pts = Vec::with_capacity(8);
        for k in 0..4u32 {
            if edge_off + k < w && 2 < h {
                in_pts.push(src_sample(edge_off + k, 2));
            }
            if 2 < w && edge_off + k < h {
                in_pts.push(src_sample(2, edge_off + k));
            }
        }
        if in_pts.is_empty() {
            continue;
        }
        let win_in = average_rgb(&in_pts);
        if rgb_distance(bg, win_in) < 24 {
            continue;
        }

        let d_clean = (r - 2.8).max(0.0);
        let max_x_f = (w - 1) as f32;
        let max_y_f = (h - 1) as f32;

        for oy in 0..=lim_y {
            for ox in 0..=lim_x {
                let lx = ox as f32 + 0.5;
                let ly = oy as f32 + 0.5;
                if lx >= r || ly >= r {
                    continue;
                }
                let d = (r - lx).hypot(r - ly);
                if d <= f32::EPSILON || d < r - 2.4 {
                    continue;
                }
                let nx = (r - lx) / d;
                let ny = (r - ly) / d;
                let sx = (r - nx * d_clean).floor().clamp(0.0, max_x_f) as u32;
                let sy = (r - ny * d_clean).floor().clamp(0.0, max_y_f) as u32;
                let raw_in = src_sample(sx, sy);
                let c_in = if rgb_distance(raw_in, bg) < rgb_distance(raw_in, win_in) {
                    win_in
                } else {
                    raw_in
                };

                let px = (cx as i32 + dx * ox as i32) as u32;
                let py = (cy as i32 + dy * oy as i32) as u32;
                let target = image.get_pixel_mut(px, py);

                if d >= r - 0.85 {
                    target[0] = c_in[0];
                    target[1] = c_in[1];
                    target[2] = c_in[2];
                } else {
                    let u = [
                        f32::from(bg[0]) - f32::from(c_in[0]),
                        f32::from(bg[1]) - f32::from(c_in[1]),
                        f32::from(bg[2]) - f32::from(c_in[2]),
                    ];
                    let u2 = u[0] * u[0] + u[1] * u[1] + u[2] * u[2];
                    if u2 >= 300.0 {
                        let dp = [
                            f32::from(target[0]) - f32::from(c_in[0]),
                            f32::from(target[1]) - f32::from(c_in[1]),
                            f32::from(target[2]) - f32::from(c_in[2]),
                        ];
                        let t_bg = (dp[0] * u[0] + dp[1] * u[1] + dp[2] * u[2]) / u2;
                        let cl = t_bg.clamp(0.0, 1.0);
                        let orth = ((dp[0] - cl * u[0]).powi(2)
                            + (dp[1] - cl * u[1]).powi(2)
                            + (dp[2] - cl * u[2]).powi(2))
                        .sqrt();
                        if t_bg > 0.10 && orth <= 36.0 {
                            target[0] = c_in[0];
                            target[1] = c_in[1];
                            target[2] = c_in[2];
                        }
                    }
                }
            }
        }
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

    let edge_h = average_rgb(&[
        sample(MAX_TEST_RADIUS + 2, 2),
        sample(MAX_TEST_RADIUS + 3, 2),
        sample(MAX_TEST_RADIUS + 4, 2),
        sample(MAX_TEST_RADIUS + 5, 2),
    ]);
    let edge_v = average_rgb(&[
        sample(2, MAX_TEST_RADIUS + 2),
        sample(2, MAX_TEST_RADIUS + 3),
        sample(2, MAX_TEST_RADIUS + 4),
        sample(2, MAX_TEST_RADIUS + 5),
    ]);

    // 优先检查带透明通道的独立窗口缓冲区：沿 L 型区域做 2D 圆弧 coverage 拟合。
    let vertex = sample(0, 0);
    if vertex[3] < 64
        && sample(MAX_TEST_RADIUS + 2, 2)[3] > 200
        && sample(2, MAX_TEST_RADIUS + 2)[3] > 200
    {
        let mut obs = Vec::new();
        for oy in 0..=MAX_TEST_RADIUS {
            for ox in 0..=MAX_TEST_RADIUS {
                if ox > 11 && oy > 11 {
                    continue;
                }
                obs.push((ox, oy, f32::from(sample(ox, oy)[3]) / 255.0));
            }
        }
        let mut best_r = 1.0f32;
        let mut best_err = f32::INFINITY;
        for r2 in 1..=(MAX_TEST_RADIUS * 2) {
            let r = r2 as f32 * 0.5;
            let err = arc_coverage_sse(&obs, r);
            if err < best_err {
                best_err = err;
                best_r = r;
            }
        }
        return Some(((best_r + 0.55).floor() as u32).clamp(1, MAX_TEST_RADIUS));
    }

    let inner = sample(16, 16);
    let win_in = if rgb_distance(edge_h, edge_v) <= 64
        || rgb_distance(edge_h, inner) <= rgb_distance(edge_v, inner)
    {
        edge_h
    } else {
        edge_v
    };
    let border_h = average_rgb(&[
        sample(MAX_TEST_RADIUS + 2, 0),
        sample(MAX_TEST_RADIUS + 3, 0),
        sample(MAX_TEST_RADIUS + 4, 0),
        sample(MAX_TEST_RADIUS + 5, 0),
    ]);
    let border_v = average_rgb(&[
        sample(0, MAX_TEST_RADIUS + 2),
        sample(0, MAX_TEST_RADIUS + 3),
        sample(0, MAX_TEST_RADIUS + 4),
        sample(0, MAX_TEST_RADIUS + 5),
    ]);

    let outer = outer_reference_pixel(desktop, cx, cy, dx, dy).unwrap_or(vertex);
    let contrast_ext = rgb_distance(outer, win_in);
    let contrast_vtx = rgb_distance(vertex, win_in);
    if contrast_ext.max(contrast_vtx) < 20 {
        return None;
    }

    // 顶点与窗口内 edge 一致 -> 直角窗口（R = 0）。
    if rgb_distance(vertex, win_in) <= (contrast_ext / 4).max(14)
        && rgb_distance(sample(1, 1), win_in) <= (contrast_ext / 4).max(14)
    {
        return Some(0);
    }
    if contrast_vtx < 20 {
        return None;
    }
    // 角点色需偏向外围背景，避免把直角窗口角落里的浅色按钮误判成圆角缺口。
    if rgb_distance(vertex, outer) > rgb_distance(vertex, win_in) + 48 {
        return None;
    }

    let bg = vertex;
    let mut obs = Vec::new();
    for oy in 0..=MAX_TEST_RADIUS {
        for ox in 0..=MAX_TEST_RADIUS {
            if ox > 11 && oy > 11 {
                continue;
            }
            let wcol = if ox == 0 {
                border_v
            } else if oy == 0 {
                border_h
            } else {
                win_in
            };
            let v = [
                f32::from(wcol[0]) - f32::from(bg[0]),
                f32::from(wcol[1]) - f32::from(bg[1]),
                f32::from(wcol[2]) - f32::from(bg[2]),
            ];
            let v2 = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
            if v2 < 300.0 {
                continue;
            }
            let p = sample(ox, oy);
            let dv = [
                f32::from(p[0]) - f32::from(bg[0]),
                f32::from(p[1]) - f32::from(bg[1]),
                f32::from(p[2]) - f32::from(bg[2]),
            ];
            let t = (dv[0] * v[0] + dv[1] * v[1] + dv[2] * v[2]) / v2;
            let cl = t.clamp(0.0, 1.0);
            let orth = ((dv[0] - cl * v[0]).powi(2)
                + (dv[1] - cl * v[1]).powi(2)
                + (dv[2] - cl * v[2]).powi(2))
            .sqrt();
            let t_obs = if orth > 45.0 && rgb_distance(p, bg) > contrast_vtx / 2 {
                1.0
            } else {
                cl
            };
            obs.push((ox, oy, t_obs));
        }
    }
    if obs.is_empty() {
        return None;
    }

    let err_zero = arc_coverage_sse(&obs, 0.0);
    let mut best_r = 0.0f32;
    let mut best_err = err_zero;
    for r2 in 1..=(MAX_TEST_RADIUS * 2) {
        let r = r2 as f32 * 0.5;
        let err = arc_coverage_sse(&obs, r);
        if err < best_err {
            best_err = err;
            best_r = r;
        }
    }

    if best_r < 2.0 {
        return Some(0);
    }
    if best_err > err_zero * 0.65 {
        return None;
    }

    let radius = ((best_r + 0.55).floor() as u32).clamp(0, MAX_TEST_RADIUS);
    if verify_arc_symmetry(&sample, radius, win_in, bg) {
        Some(radius)
    } else {
        None
    }
}

fn arc_coverage_sse(obs: &[(u32, u32, f32)], radius: f32) -> f32 {
    let mut sse = 0.0f32;
    for &(ox, oy, t_obs) in obs {
        let lx = ox as f32 + 0.5;
        let ly = oy as f32 + 0.5;
        let sd = if radius > 0.0 && lx < radius && ly < radius {
            (radius - lx).hypot(radius - ly) - radius
        } else {
            -1.0
        };
        let t_pred = (0.5 - sd).clamp(0.0, 1.0);
        let d = t_obs - t_pred;
        sse += d * d;
    }
    sse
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
        rgb_distance(on_top_edge, win_ref) <= rgb_distance(on_top_edge, outer_bg) + 16;
    let left_matches =
        rgb_distance(on_left_edge, win_ref) <= rgb_distance(on_left_edge, outer_bg) + 16;
    let corner_is_outer =
        rgb_distance(outer_corner, outer_bg) <= rgb_distance(outer_corner, win_ref) + 12;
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

fn average_rgb(pixels: &[Rgba<u8>]) -> Rgba<u8> {
    let count = pixels.len().max(1) as u32;
    let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
    for px in pixels {
        r += u32::from(px[0]);
        g += u32::from(px[1]);
        b += u32::from(px[2]);
    }
    Rgba([(r / count) as u8, (g / count) as u8, (b / count) as u8, 255])
}

fn rgb_distance(a: Rgba<u8>, b: Rgba<u8>) -> u32 {
    let dr = i32::from(a[0]) - i32::from(b[0]);
    let dg = i32::from(a[1]) - i32::from(b[1]);
    let db = i32::from(a[2]) - i32::from(b[2]);
    (dr.abs() + dg.abs() + db.abs()) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render_v2;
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

    struct AaStyle {
        win_rgb: [u8; 3],
        border_rgb: [u8; 3],
        bg_rgb: [u8; 3],
        shadow: bool,
    }

    fn draw_aa_window(
        width: u32,
        height: u32,
        rect: (u32, u32, u32, u32),
        radius: u32,
        style: AaStyle,
    ) -> RgbaImage {
        let AaStyle {
            win_rgb,
            border_rgb,
            bg_rgb,
            shadow,
        } = style;
        let mut img = RgbaImage::new(width, height);
        let (rx, ry, rw, rh) = rect;
        let rx_f = rx as f32;
        let ry_f = ry as f32;
        let rw_f = rw as f32;
        let rh_f = rh as f32;
        let r_f = radius as f32;

        for py in 0..height {
            for px in 0..width {
                let mut bg = bg_rgb;
                if shadow {
                    let dx = (rx_f - (px as f32 + 0.5))
                        .max(0.0)
                        .max((px as f32 + 0.5) - (rx_f + rw_f));
                    let dy = (ry_f - (py as f32 + 0.5))
                        .max(0.0)
                        .max((py as f32 + 0.5) - (ry_f + rh_f));
                    let sdist = dx.hypot(dy);
                    if sdist < 10.0 {
                        let sa = 0.14 * (1.0 - sdist / 10.0).max(0.0);
                        bg = [
                            (f32::from(bg_rgb[0]) * (1.0 - sa)).round() as u8,
                            (f32::from(bg_rgb[1]) * (1.0 - sa)).round() as u8,
                            (f32::from(bg_rgb[2]) * (1.0 - sa)).round() as u8,
                        ];
                    }
                }
                if px >= rx && px < rx + rw && py >= ry && py < ry + rh {
                    let mut acc = [0.0f32; 3];
                    for sy in 0..4 {
                        for sx in 0..4 {
                            let lx = (px - rx) as f32 + (sx as f32 + 0.5) / 4.0;
                            let ly = (py - ry) as f32 + (sy as f32 + 0.5) / 4.0;
                            let sd = if radius > 0 {
                                let cx = if lx < r_f {
                                    r_f
                                } else if lx > rw_f - r_f {
                                    rw_f - r_f
                                } else {
                                    lx
                                };
                                let cy = if ly < r_f {
                                    r_f
                                } else if ly > rh_f - r_f {
                                    rh_f - r_f
                                } else {
                                    ly
                                };
                                if (cx - lx).abs() > f32::EPSILON && (cy - ly).abs() > f32::EPSILON
                                {
                                    (lx - cx).hypot(ly - cy) - r_f
                                } else {
                                    -lx.min(rw_f - lx).min(ly).min(rh_f - ly)
                                }
                            } else {
                                -lx.min(rw_f - lx).min(ly).min(rh_f - ly)
                            };
                            let col = if sd <= 0.0 {
                                if sd > -1.0 {
                                    border_rgb
                                } else {
                                    win_rgb
                                }
                            } else {
                                bg
                            };
                            acc[0] += f32::from(col[0]);
                            acc[1] += f32::from(col[1]);
                            acc[2] += f32::from(col[2]);
                        }
                    }
                    img.put_pixel(
                        px,
                        py,
                        Rgba([
                            (acc[0] / 16.0).round() as u8,
                            (acc[1] / 16.0).round() as u8,
                            (acc[2] / 16.0).round() as u8,
                            255,
                        ]),
                    );
                } else {
                    img.put_pixel(px, py, Rgba([bg[0], bg[1], bg[2], 255]));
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
                detected.radius.abs_diff(expected) <= 1,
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

    #[test]
    fn antialiased_windows_with_border_and_shadow_never_underestimate() {
        for expected in [0u32, 6, 8, 10, 12, 14, 15, 16, 18, 20, 24, 28] {
            let dark_on_light = draw_aa_window(
                360,
                280,
                (40, 40, 260, 200),
                expected,
                AaStyle {
                    win_rgb: [58, 9, 42],
                    border_rgb: [71, 25, 56],
                    bg_rgb: [245, 245, 245],
                    shadow: true,
                },
            );
            let detected_dark =
                detect_window_corner_radius(&dark_on_light, (40, 40, 260, 200), true);
            if expected == 0 {
                assert_eq!(detected_dark.radius, 0);
            } else {
                assert!(
                    detected_dark.radius >= expected && detected_dark.radius <= expected + 1,
                    "dark-on-light expected {expected}..={}, got {}",
                    expected + 1,
                    detected_dark.radius
                );
            }

            let light_on_dark = draw_aa_window(
                360,
                280,
                (40, 40, 260, 200),
                expected,
                AaStyle {
                    win_rgb: [245, 247, 250],
                    border_rgb: [210, 214, 220],
                    bg_rgb: [24, 28, 36],
                    shadow: true,
                },
            );
            let detected_light =
                detect_window_corner_radius(&light_on_dark, (40, 40, 260, 200), true);
            if expected == 0 {
                assert_eq!(detected_light.radius, 0);
            } else {
                assert!(
                    detected_light.radius >= expected && detected_light.radius <= expected + 1,
                    "light-on-dark expected {expected}..={}, got {}",
                    expected + 1,
                    detected_light.radius
                );
            }
        }
    }

    #[test]
    fn decontaminate_window_corners_removes_background_bleed_and_preserves_alpha_and_interior() {
        let full = draw_aa_window(
            360,
            280,
            (40, 40, 260, 200),
            16,
            AaStyle {
                win_rgb: [58, 9, 42],
                border_rgb: [71, 25, 56],
                bg_rgb: [245, 245, 245],
                shadow: true,
            },
        );
        let detected = detect_window_corner_radius(&full, (40, 40, 260, 200), true);
        assert!(detected.radius >= 16);

        let mut cropped = image::imageops::crop_imm(&full, 40, 40, 260, 200).to_image();
        let before = cropped.clone();
        decontaminate_window_corners(&mut cropped, detected.radius as f32);

        // 严格位于内部 (>= 4px 远离圆弧) 的像素保持逐像素一致。
        for py in 24..(200 - 24) {
            for px in 24..(260 - 24) {
                assert_eq!(cropped.get_pixel(px, py), before.get_pixel(px, py));
            }
        }

        let adjustments = serde_json::json!({
            "grayscale": false,
            "brightness": 0,
            "contrast": 0,
            "saturation": 0,
            "cornerRadius": detected.radius,
        });
        let png = render_v2::render_capture(
            cropped,
            (0, 0, 260, 200),
            &serde_json::json!([]),
            &adjustments,
        )
        .unwrap();
        let decoded = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .into_rgba8();

        for (cx, cy, dx, dy) in [
            (0u32, 0u32, 1i32, 1i32),
            (259, 0, -1, 1),
            (0, 199, 1, -1),
            (259, 199, -1, -1),
        ] {
            assert_eq!(
                decoded.get_pixel(cx, cy)[3],
                0,
                "corner ({cx},{cy}) must stay transparent"
            );
            for oy in 0..20u32 {
                for ox in 0..20u32 {
                    let px = (cx as i32 + dx * ox as i32) as u32;
                    let py = (cy as i32 + dy * oy as i32) as u32;
                    let pixel = decoded.get_pixel(px, py);
                    if pixel[3] > 0 {
                        let max_rgb = pixel[0].max(pixel[1]).max(pixel[2]);
                        assert!(
                            max_rgb <= 95,
                            "background bleed remains at ({px},{py}): {pixel:?}"
                        );
                    }
                }
            }
        }

        // 原生带透明通道的角点不做无谓改写。
        let mut transparent_corner = RgbaImage::from_pixel(64, 64, Rgba([120, 130, 140, 255]));
        transparent_corner.put_pixel(0, 0, Rgba([0, 0, 0, 0]));
        let before_transparent = transparent_corner.clone();
        decontaminate_window_corners(&mut transparent_corner, 12.0);
        assert_eq!(transparent_corner, before_transparent);
    }
}
