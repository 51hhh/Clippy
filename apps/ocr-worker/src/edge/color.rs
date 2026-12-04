use image::RgbImage;

pub(super) fn features(image: &RgbImage, quad: [[f64; 2]; 4]) -> [[f64; 3]; 2] {
    let quad = quad.map(|point| point.map(f64::round_ties_even));
    let top = quad
        .iter()
        .map(|point| point[1])
        .fold(f64::INFINITY, f64::min) as u32;
    let bottom = quad
        .iter()
        .map(|point| point[1])
        .fold(f64::NEG_INFINITY, f64::max) as u32;
    // 同时累计灰度直方图和各灰度的 RGB 和，选好 Otsu 阈值后不用再扫描图片。
    let mut histogram = [[0u64; 4]; 256];
    for y in top..bottom.saturating_add(1).min(image.height()) {
        let y_at = f64::from(y);
        let mut left = f64::INFINITY;
        let mut right = f64::NEG_INFINITY;
        for (index, &[ax, ay]) in quad.iter().enumerate() {
            let [bx, by] = quad[(index + 1) % 4];
            if (ay.min(by)..=ay.max(by)).contains(&y_at) {
                if ay == by {
                    left = left.min(ax).min(bx);
                    right = right.max(ax).max(bx);
                } else {
                    let x_at = ax + (bx - ax) * (y_at - ay) / (by - ay);
                    left = left.min(x_at);
                    right = right.max(x_at);
                }
            }
        }
        if left <= right && right >= 0.0 {
            let start = left.max(0.0).round() as u32;
            let end = (right.round() as u32).saturating_add(1).min(image.width());
            for x in start..end {
                let [r, g, b] = image[(x, y)].0.map(u64::from);
                let gray = (9798 * r + 19235 * g + 3735 * b + 16384) >> 15;
                let bin = &mut histogram[gray as usize];
                bin[0] += 1;
                bin[1] += r;
                bin[2] += g;
                bin[3] += b;
            }
        }
    }

    let threshold = otsu(&histogram);
    let dark = color_sum(&histogram[..=threshold]);
    let light = color_sum(&histogram[threshold + 1..]);
    if light[0] < dark[0] {
        [hsv(light), hsv(dark)]
    } else {
        [hsv(dark), hsv(light)]
    }
}

fn otsu(histogram: &[[u64; 4]; 256]) -> usize {
    let count = histogram.iter().map(|bin| bin[0]).sum::<u64>();
    let intensity = histogram
        .iter()
        .enumerate()
        .map(|(gray, bin)| gray as u64 * bin[0])
        .sum::<u64>();
    let (mut left_count, mut left_sum) = (0, 0);
    let (mut threshold, mut best_variance) = (0, 0.0);
    for (gray, bin) in histogram.iter().enumerate() {
        left_count += bin[0];
        left_sum += gray as u64 * bin[0];
        let right_count = count - left_count;
        if left_count == 0 || right_count == 0 {
            continue;
        }
        let (left, right) = (left_count as f64, right_count as f64);
        let difference = left_sum as f64 / left - (intensity - left_sum) as f64 / right;
        let variance = left * right * difference * difference;
        if variance > best_variance {
            (threshold, best_variance) = (gray, variance);
        }
    }
    threshold
}

fn color_sum(bins: &[[u64; 4]]) -> [u64; 4] {
    let mut sum = [0; 4];
    for bin in bins {
        for (part, value) in sum.iter_mut().zip(bin) {
            *part += value;
        }
    }
    sum
}

fn hsv([count, r, g, b]: [u64; 4]) -> [f64; 3] {
    if count == 0 {
        return [0.0; 3];
    }
    let [r, g, b] = [r, g, b].map(|sum| (sum as f64 / count as f64).round_ties_even());
    let value = r.max(g).max(b);
    let delta = value - r.min(g).min(b);
    if delta == 0.0 {
        return [0.0, 0.0, value / 255.0];
    }
    let hue = if value == r {
        (g - b) / delta
    } else if value == g {
        2.0 + (b - r) / delta
    } else {
        4.0 + (r - g) / delta
    };
    let angle = (hue * 30.0).round().rem_euclid(180.0) * std::f64::consts::PI / 90.0;
    let saturation = (255.0 * delta / value).round() / 255.0;
    [
        angle.cos() * saturation,
        angle.sin() * saturation,
        value / 255.0,
    ]
}
