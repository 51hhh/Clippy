use crate::protocol::{OcrLine, StructuredOcr};
use image::{imageops, GenericImage, Rgba, RgbaImage};

const FORMULA_MIN_SIDE_THRESHOLD: u32 = 140;
const FORMULA_UPSCALE_TARGET: f32 = 220.0;
const FORMULA_MAX_DIMENSION: f32 = 1600.0;

/// 针对数学公式截图执行 VLM/OCR 前的视觉归一化预处理：
/// 1) 透明底合成白底；
/// 2) 自动识别深色主题黑底白字并反色为高对比度白底黑字；
/// 3) 对动态范围受限的灰底/雾化截图做 2%–98% 温柔线性拉伸；
/// 4) 对矮小公式条按 Lanczos3 放大，并补足四周对称白边防止边缘注意力截断。
pub fn preprocess_formula_image(image: &RgbaImage) -> RgbaImage {
    let orig_w = image.width();
    let orig_h = image.height();
    if orig_w == 0 || orig_h == 0 {
        return image.clone();
    }

    // 在分配 normalized / lumas 前先将超大原图缩至 FORMULA_MAX_DIMENSION 以内，避免无界内存峰值。
    let orig_max_side = orig_w.max(orig_h);
    let prescaled = if orig_max_side > FORMULA_MAX_DIMENSION as u32 {
        let scale = FORMULA_MAX_DIMENSION / orig_max_side as f32;
        let new_w = ((orig_w as f32 * scale).round() as u32).max(1);
        let new_h = ((orig_h as f32 * scale).round() as u32).max(1);
        Some(imageops::resize(
            image,
            new_w,
            new_h,
            imageops::FilterType::Triangle,
        ))
    } else {
        None
    };
    let src = prescaled.as_ref().unwrap_or(image);
    let w = src.width();
    let h = src.height();

    let mut normalized = RgbaImage::new(w, h);
    let mut border_luma_sum = 0.0f64;
    let mut border_count = 0usize;
    let mut all_luma_sum = 0.0f64;
    let mut lumas = Vec::with_capacity((w as usize) * (h as usize));

    for y in 0..h {
        for x in 0..w {
            let p = src.get_pixel(x, y);
            let a = u16::from(p[3]);
            let r = ((u16::from(p[0]) * a + 255 * (255 - a) + 127) / 255) as u8;
            let g = ((u16::from(p[1]) * a + 255 * (255 - a) + 127) / 255) as u8;
            let b = ((u16::from(p[2]) * a + 255 * (255 - a) + 127) / 255) as u8;
            normalized.put_pixel(x, y, Rgba([r, g, b, 255]));

            let luma = 0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b);
            all_luma_sum += luma;
            lumas.push(luma.clamp(0.0, 255.0) as u8);
            if x < 2 || x + 2 >= w || y < 2 || y + 2 >= h {
                border_luma_sum += luma;
                border_count += 1;
            }
        }
    }

    let total_px = (w as usize) * (h as usize);
    let mean_luma = all_luma_sum / total_px.max(1) as f64;
    let border_luma = border_luma_sum / border_count.max(1) as f64;
    let dark_mode = border_luma < 128.0 && mean_luma < 135.0;

    if dark_mode {
        for px in normalized.pixels_mut() {
            px[0] = 255 - px[0];
            px[1] = 255 - px[1];
            px[2] = 255 - px[2];
        }
        for l in &mut lumas {
            *l = 255 - *l;
        }
    }

    let mut hist = [0usize; 256];
    for l in &lumas {
        hist[*l as usize] += 1;
    }
    let lo_target = (total_px as f64 * 0.02).floor() as usize;
    let hi_target = (total_px as f64 * 0.98).ceil() as usize;
    let mut acc = 0usize;
    let mut lo = 0u8;
    let mut hi = 255u8;
    for (val, &cnt) in hist.iter().enumerate() {
        acc += cnt;
        if acc >= lo_target {
            lo = val as u8;
            break;
        }
    }
    acc = 0;
    for (val, &cnt) in hist.iter().enumerate() {
        acc += cnt;
        if acc >= hi_target {
            hi = val as u8;
            break;
        }
    }
    let span = hi.saturating_sub(lo);
    if (24..220).contains(&span) {
        let scale = 255.0f32 / f32::from(span);
        for px in normalized.pixels_mut() {
            for ch in &mut px.0[..3] {
                let adj = (f32::from(ch.saturating_sub(lo)) * scale).round();
                *ch = adj.clamp(0.0, 255.0) as u8;
            }
        }
    }

    let min_side = w.min(h);
    let max_side = w.max(h);
    let working = if max_side > FORMULA_MAX_DIMENSION as u32 {
        let scale = FORMULA_MAX_DIMENSION / max_side as f32;
        let new_w = ((w as f32 * scale).round() as u32).max(1);
        let new_h = ((h as f32 * scale).round() as u32).max(1);
        imageops::resize(&normalized, new_w, new_h, imageops::FilterType::Lanczos3)
    } else if min_side < FORMULA_MIN_SIDE_THRESHOLD {
        let desired = (FORMULA_UPSCALE_TARGET / min_side as f32).clamp(1.0, 3.0);
        let max_safe = (FORMULA_MAX_DIMENSION / max_side as f32).max(1.0);
        let scale = desired.min(max_safe);
        if scale > 1.05 {
            let new_w = ((w as f32 * scale).round() as u32).max(w);
            let new_h = ((h as f32 * scale).round() as u32).max(h);
            imageops::resize(&normalized, new_w, new_h, imageops::FilterType::Lanczos3)
        } else {
            normalized
        }
    } else {
        normalized
    };

    let pad = ((working.width().min(working.height()) as f32) * 0.14)
        .round()
        .clamp(24.0, 48.0) as u32;
    let mut padded = RgbaImage::from_pixel(
        working.width() + pad * 2,
        working.height() + pad * 2,
        Rgba([255, 255, 255, 255]),
    );
    let _ = padded.copy_from(&working, pad, pad);
    padded
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LatexWrap {
    #[default]
    Raw,
    InlineDollar,
    DisplayDollar,
    DisplayBracket,
}

fn strip_leading_label(mut s: &str) -> &str {
    loop {
        let mut stripped = false;
        for prefix in ["LaTeX:", "latex:", "Output:", "Result:"] {
            if let Some(rest) = s.strip_prefix(prefix) {
                s = rest.trim();
                stripped = true;
            }
        }
        if !stripped {
            return s;
        }
    }
}

/// 剥离模型思维链标签（`<think>`）、Markdown 代码块围栏与外层 `$` / `$$` / `\[` 定界符。
pub fn strip_latex_fences(raw: &str) -> String {
    let without_think = strip_tag_block(raw, "<think>", "</think>");
    let without_thought = strip_tag_block(&without_think, "<thought>", "</thought>");
    let mut s = strip_leading_label(without_thought.trim());

    if s.starts_with("```") {
        if let Some(newline) = s.find('\n') {
            s = s[newline + 1..].trim();
        } else {
            s = s.trim_start_matches('`').trim();
        }
        if let Some(end_fence) = s.rfind("```") {
            s = s[..end_fence].trim();
        }
    }

    s = strip_leading_label(s);

    for (open, close) in [("$$", "$$"), ("\\[", "\\]"), ("\\(", "\\)"), ("$", "$")] {
        if s.len() >= open.len() + close.len() && s.starts_with(open) && s.ends_with(close) {
            s = s[open.len()..s.len() - close.len()].trim();
        }
    }
    s.to_string()
}

pub fn wrap_latex(raw: &str, mode: LatexWrap) -> String {
    let clean = strip_latex_fences(raw);
    match mode {
        LatexWrap::Raw => clean,
        LatexWrap::InlineDollar => format!("${clean}$"),
        LatexWrap::DisplayDollar => {
            if clean.contains('\n') {
                format!("$$\n{clean}\n$$")
            } else {
                format!("$$ {clean} $$")
            }
        }
        LatexWrap::DisplayBracket => {
            if clean.contains('\n') {
                format!("\\[\n{clean}\n\\]")
            } else {
                format!("\\[ {clean} \\]")
            }
        }
    }
}

#[derive(Debug, Clone)]
struct GeomToken {
    text: String,
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl GeomToken {
    fn mid_y(&self) -> f64 {
        (self.top + self.bottom) * 0.5
    }

    fn height(&self) -> f64 {
        (self.bottom - self.top).max(1.0)
    }

    fn width(&self) -> f64 {
        (self.right - self.left).max(1.0)
    }
}

/// 在未配置云端视觉大模型时，将本地 PP-OCRv6 输出的行框与常见数学符号/上下标/叠置分式启发式重建为 LaTeX。
pub fn offline_formula_from_ocr(ocr: &StructuredOcr) -> String {
    let mut items: Vec<GeomToken> = ocr
        .lines
        .iter()
        .filter(|line| line.accepted && !line.text.trim().is_empty())
        .map(geom_from_line)
        .collect();
    if items.is_empty() {
        return normalize_math_symbols(ocr.text.trim());
    }
    if items.len() == 1 {
        return normalize_math_symbols(items[0].text.trim());
    }

    items.sort_by(|a, b| {
        a.mid_y()
            .total_cmp(&b.mid_y())
            .then_with(|| a.left.total_cmp(&b.left))
    });

    let mut heights: Vec<f64> = items.iter().map(GeomToken::height).collect();
    heights.sort_by(f64::total_cmp);
    let med_h = heights[heights.len() / 2].max(8.0);

    // 将水平相邻或垂直重叠的项聚类为表达式视觉行，避免把行内右上方上标误拆成单独一行。
    let mut rows: Vec<Vec<GeomToken>> = Vec::new();
    for item in items {
        let matched = rows.iter_mut().find(|row| {
            let row_mid = row.iter().map(GeomToken::mid_y).sum::<f64>() / row.len() as f64;
            let row_top = row.iter().map(|t| t.top).fold(f64::INFINITY, f64::min);
            let row_bot = row
                .iter()
                .map(|t| t.bottom)
                .fold(f64::NEG_INFINITY, f64::max);
            let h_overlapping = row.iter().any(|t| {
                let ov = (t.right.min(item.right) - t.left.max(item.left)).max(0.0);
                ov > t.width().min(item.width()) * 0.35
            });
            if h_overlapping {
                false
            } else {
                (item.mid_y() - row_mid).abs() <= med_h * 0.68
                    || (item.bottom > row_top - med_h * 0.15
                        && item.top < row_bot + med_h * 0.15
                        && (item.mid_y() - row_mid).abs() <= med_h * 0.95)
            }
        });
        if let Some(row) = matched {
            row.push(item);
        } else {
            rows.push(vec![item]);
        }
    }

    for row in &mut rows {
        row.sort_by(|a, b| a.left.total_cmp(&b.left));
    }

    // 尝试将正对上下两短行配对为分式 `\frac{num}{den}`（常见于截图分数线未被 PP-OCR 检出文本）。
    let mut rendered_rows: Vec<String> = Vec::with_capacity(rows.len());
    let mut r = 0usize;
    while r < rows.len() {
        if r + 1 < rows.len() && rows[r].len() == 1 && rows[r + 1].len() == 1 {
            let top = &rows[r][0];
            let bot = &rows[r + 1][0];
            let overlap = (top.right.min(bot.right) - top.left.max(bot.left)).max(0.0);
            let min_w = top.width().min(bot.width());
            let v_gap = (bot.top - top.bottom).max(0.0);
            let center_diff = (((top.left + top.right) - (bot.left + bot.right)) * 0.5).abs();
            if overlap >= min_w * 0.45
                && v_gap <= med_h * 1.15
                && center_diff <= top.width().max(bot.width()) * 0.35
                && !top.text.contains('=')
                && !bot.text.contains('=')
            {
                let num = normalize_math_symbols(top.text.trim());
                let den = normalize_math_symbols(bot.text.trim());
                rendered_rows.push(format!(r"\frac{{{num}}}{{{den}}}"));
                r += 2;
                continue;
            }
        }
        rendered_rows.push(render_row_with_scripts(&rows[r], med_h));
        r += 1;
    }

    if rendered_rows.len() <= 1 {
        rendered_rows.into_iter().next().unwrap_or_default()
    } else {
        rendered_rows.join(" \\\\\n")
    }
}

fn render_row_with_scripts(row: &[GeomToken], med_h: f64) -> String {
    if row.is_empty() {
        return String::new();
    }
    let baseline_mid_y = {
        let mut ys: Vec<f64> = row
            .iter()
            .filter(|t| t.height() >= med_h * 0.72)
            .map(GeomToken::mid_y)
            .collect();
        if ys.is_empty() {
            row.iter().map(GeomToken::mid_y).sum::<f64>() / row.len() as f64
        } else {
            ys.sort_by(f64::total_cmp);
            ys[ys.len() / 2]
        }
    };

    let mut out = String::new();
    for (idx, token) in row.iter().enumerate() {
        let norm = normalize_math_symbols(token.text.trim());
        if norm.is_empty() {
            continue;
        }
        let is_small = token.height() <= med_h * 0.80;
        let dy = token.mid_y() - baseline_mid_y;
        if idx > 0 && is_small && dy <= -med_h * 0.24 {
            if norm.chars().count() == 1 {
                out.push('^');
                out.push_str(&norm);
            } else {
                out.push_str(&format!("^{{{norm}}}"));
            }
        } else if idx > 0 && is_small && dy >= med_h * 0.24 {
            if norm.chars().count() == 1 {
                out.push('_');
                out.push_str(&norm);
            } else {
                out.push_str(&format!("_{{{norm}}}"));
            }
        } else {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&norm);
        }
    }
    out
}

fn geom_from_line(line: &OcrLine) -> GeomToken {
    let mut left = f64::INFINITY;
    let mut top = f64::INFINITY;
    let mut right = f64::NEG_INFINITY;
    let mut bottom = f64::NEG_INFINITY;
    for pt in &line.quad {
        left = left.min(pt[0]);
        top = top.min(pt[1]);
        right = right.max(pt[0]);
        bottom = bottom.max(pt[1]);
    }
    GeomToken {
        text: line.text.clone(),
        left,
        top,
        right,
        bottom,
    }
}

fn normalize_math_symbols(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    for ch in input.chars() {
        let replacement = match ch {
            'α' => r"\alpha ",
            'β' => r"\beta ",
            'γ' => r"\gamma ",
            'δ' => r"\delta ",
            'ε' => r"\varepsilon ",
            'ζ' => r"\zeta ",
            'η' => r"\eta ",
            'θ' => r"\theta ",
            'ι' => r"\iota ",
            'κ' => r"\kappa ",
            'λ' => r"\lambda ",
            'μ' => r"\mu ",
            'ν' => r"\nu ",
            'ξ' => r"\xi ",
            'π' => r"\pi ",
            'ρ' => r"\rho ",
            'σ' => r"\sigma ",
            'τ' => r"\tau ",
            'φ' => r"\phi ",
            'χ' => r"\chi ",
            'ψ' => r"\psi ",
            'ω' => r"\omega ",
            'Γ' => r"\Gamma ",
            'Δ' => r"\Delta ",
            'Θ' => r"\Theta ",
            'Λ' => r"\Lambda ",
            'Π' => r"\Pi ",
            'Σ' => r"\Sigma ",
            'Φ' => r"\Phi ",
            'Ψ' => r"\Psi ",
            'Ω' => r"\Omega ",
            '∑' => r"\sum ",
            '∏' => r"\prod ",
            '∫' => r"\int ",
            '∂' => r"\partial ",
            '∇' => r"\nabla ",
            '∞' => r"\infty ",
            '±' => r"\pm ",
            '∓' => r"\mp ",
            '×' => r"\times ",
            '÷' => r"\div ",
            '·' => r"\cdot ",
            '≤' => r"\leq ",
            '≥' => r"\geq ",
            '≠' => r"\neq ",
            '≈' => r"\approx ",
            '≡' => r"\equiv ",
            '∈' => r"\in ",
            '∉' => r"\notin ",
            '⊂' => r"\subset ",
            '⊆' => r"\subseteq ",
            '∪' => r"\cup ",
            '∩' => r"\cap ",
            '∀' => r"\forall ",
            '∃' => r"\exists ",
            '→' => r"\rightarrow ",
            '←' => r"\leftarrow ",
            '⇒' => r"\Rightarrow ",
            '⇔' => r"\Leftrightarrow ",
            '√' => r"\sqrt",
            '−' => "-",
            other => {
                out.push(other);
                continue;
            }
        };
        out.push_str(replacement);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_tag_block(raw: &str, open_tag: &str, close_tag: &str) -> String {
    let mut result = String::with_capacity(raw.len());
    // to_ascii_lowercase 保持 UTF-8 字节长度与字符边界完全一致，避免循环内重复全串小写分配。
    let lower = raw.to_ascii_lowercase();
    let lower_open = open_tag.to_ascii_lowercase();
    let lower_close = close_tag.to_ascii_lowercase();
    let mut cursor = 0usize;
    while cursor < raw.len() {
        let Some(start_rel) = lower[cursor..].find(&lower_open) else {
            result.push_str(&raw[cursor..]);
            break;
        };
        let start = cursor + start_rel;
        result.push_str(&raw[cursor..start]);
        let after_open = start + open_tag.len();
        if let Some(end_rel) = lower[after_open..].find(&lower_close) {
            cursor = after_open + end_rel + close_tag.len();
        } else {
            break;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{OcrParagraph, OcrPipeline};

    fn mk_line(id: u32, text: &str, l: f64, t: f64, r: f64, b: f64) -> OcrLine {
        OcrLine {
            id,
            quad: vec![[l, t], [r, t], [r, b], [l, b]],
            text: text.to_string(),
            accepted: true,
            confidence: 0.92,
            char_confidences: vec![0.92; text.chars().count()],
            paragraph_id: id,
            reading_order: id,
        }
    }

    #[test]
    fn strips_fences_and_wraps_modes() {
        let raw = "<think>ok</think>\n```latex\n$$ \\frac{1}{n} \\sum x_i $$\n```";
        assert_eq!(strip_latex_fences(raw), r"\frac{1}{n} \sum x_i");
        assert_eq!(
            wrap_latex(raw, LatexWrap::InlineDollar),
            r"$\frac{1}{n} \sum x_i$"
        );
        assert_eq!(
            wrap_latex(raw, LatexWrap::DisplayDollar),
            r"$$ \frac{1}{n} \sum x_i $$"
        );
        assert_eq!(
            wrap_latex(raw, LatexWrap::DisplayBracket),
            r"\[ \frac{1}{n} \sum x_i \]"
        );
        assert_eq!(
            wrap_latex("a \\\\\nb", LatexWrap::DisplayBracket),
            "\\[\na \\\\\nb\n\\]"
        );
    }

    #[test]
    fn offline_formula_reconstructs_fraction_scripts_and_greek() {
        let ocr = StructuredOcr {
            width: 300,
            height: 160,
            text: String::new(),
            lines: vec![
                mk_line(0, "α + β", 40.0, 20.0, 120.0, 44.0),
                mk_line(1, "x", 50.0, 80.0, 70.0, 110.0),
                mk_line(2, "2", 72.0, 72.0, 84.0, 88.0),
            ],
            paragraphs: vec![OcrParagraph {
                id: 0,
                line_ids: vec![0, 1, 2],
                reading_order: 0,
            }],
            pipeline: OcrPipeline {
                id: "test".into(),
                engine: "test".into(),
                feature_schema: None,
                layout_executed: true,
                layout_reason: None,
            },
            fallback_reason: None,
        };
        let latex = offline_formula_from_ocr(&ocr);
        assert!(latex.contains(r"\alpha + \beta"), "got {latex}");
        assert!(latex.contains("x^2"), "got {latex}");

        let stacked = StructuredOcr {
            lines: vec![
                mk_line(0, "e^x", 80.0, 20.0, 130.0, 46.0),
                mk_line(1, "1 + e^x", 65.0, 56.0, 145.0, 82.0),
            ],
            paragraphs: vec![],
            ..ocr
        };
        assert_eq!(offline_formula_from_ocr(&stacked), r"\frac{e^x}{1 + e^x}");
    }

    #[test]
    fn preprocess_formula_inverts_dark_mode_upscales_and_adds_white_padding() {
        let mut dark = RgbaImage::from_pixel(120, 44, Rgba([18, 20, 26, 255]));
        for y in 14..30 {
            for x in 20..100 {
                dark.put_pixel(x, y, Rgba([242, 245, 250, 255]));
            }
        }
        let processed = preprocess_formula_image(&dark);
        // 矮小截图应被 Lanczos3 放大并补上四周对称纯白边框
        assert!(processed.height() > 140);
        assert!(processed.width() > dark.width());
        let corner = processed.get_pixel(0, 0);
        assert_eq!(*corner, Rgba([255, 255, 255, 255]));
        let center = processed.get_pixel(processed.width() / 2, processed.height() / 2);
        assert!(
            center[0] < 40 && center[1] < 40 && center[2] < 40,
            "白字笔画反色后应变为深色像素: {center:?}"
        );

        let mut light = RgbaImage::from_pixel(320, 180, Rgba([248, 249, 250, 255]));
        for y in 60..120 {
            for x in 80..240 {
                light.put_pixel(x, y, Rgba([20, 24, 30, 255]));
            }
        }
        let processed_light = preprocess_formula_image(&light);
        let light_corner = processed_light.get_pixel(0, 0);
        assert_eq!(*light_corner, Rgba([255, 255, 255, 255]));
        let light_center =
            processed_light.get_pixel(processed_light.width() / 2, processed_light.height() / 2);
        assert!(light_center[0] < 40, "浅底黑字应保持黑色前景");
        assert_eq!(strip_latex_fences("LaTeX: $x^2 + y^2$"), "x^2 + y^2");
        assert_eq!(strip_latex_fences("LaTeX:\n```latex\nx^2\n```"), "x^2");

        let oversized = RgbaImage::from_pixel(3200, 800, Rgba([255, 255, 255, 255]));
        let downscaled = preprocess_formula_image(&oversized);
        assert!(
            downscaled.width() <= 1700 && downscaled.height() <= 600,
            "大图应缩放到不超过 1600px + 白边，实得 {}×{}",
            downscaled.width(),
            downscaled.height()
        );
    }

    #[test]
    fn strip_tag_block_handles_repeated_tags_and_unicode_linearly() {
        let input = format!("{}α+β", "<THINK>ignore</THINK>x".repeat(5_000));
        let stripped = strip_tag_block(&input, "<think>", "</think>");
        assert_eq!(stripped.len(), 5_000 + "α+β".len());
        assert!(stripped.ends_with("α+β"));
        assert_eq!(
            strip_tag_block("a<think>unclosed", "<think>", "</think>"),
            "a"
        );
    }
}
