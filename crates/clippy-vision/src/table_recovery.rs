use crate::layout_rules::{group_document, LayoutBox, TableGrid};
use crate::protocol::{OcrLine, OcrParagraph, StructuredOcr};
use crate::table_grid::group_document_with_image;
use image::{Rgba, RgbaImage};
use std::collections::HashSet;

/// 识别到的表格空缺单元格区域，包含原图坐标裁剪框 `[x0, y0, x1, y1]`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmptyTableCell {
    pub row: usize,
    pub col: usize,
    pub rect: [u32; 4],
}

/// 扫描表格中未识别到文字的单元格，过滤掉与已有识别框重叠的区域后，
/// 对照四边底色探测是否存在墨迹/文本笔画，返回最多 `max_cells` 个可裁格补识的目标区域。
pub fn find_ink_bearing_empty_cells(
    image: &RgbaImage,
    grid: &TableGrid,
    existing_boxes: &[LayoutBox],
    max_cells: usize,
) -> Vec<EmptyTableCell> {
    let (img_w, img_h) = image.dimensions();
    if img_w < 16 || img_h < 16 || max_cells == 0 {
        return Vec::new();
    }

    let mut cells = Vec::new();
    for (r_idx, &(top, bottom)) in grid.row_bands.iter().enumerate() {
        let Some(row_flags) = grid.populated.get(r_idx) else {
            continue;
        };
        for (c_idx, &(left, right)) in grid.col_tracks.iter().enumerate() {
            if row_flags.get(c_idx).copied().unwrap_or(false) {
                continue;
            }
            if has_existing_box_overlap(left, top, right, bottom, existing_boxes) {
                continue;
            }
            if let Some(rect) = probe_cell_ink(image, [left, top, right, bottom]) {
                cells.push(EmptyTableCell {
                    row: r_idx,
                    col: c_idx,
                    rect,
                });
                if cells.len() >= max_cells {
                    return cells;
                }
            }
        }
    }
    cells
}

fn has_existing_box_overlap(
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
    existing_boxes: &[LayoutBox],
) -> bool {
    let slot_w = (right - left).max(1.0);
    let slot_h = (bottom - top).max(1.0);
    let slot_area = slot_w * slot_h;
    existing_boxes.iter().any(|b| {
        let ov_x = (b.right.min(right) - b.left.max(left)).max(0.0);
        let ov_y = (b.bottom.min(bottom) - b.top.max(top)).max(0.0);
        let ov_area = ov_x * ov_y;
        if ov_area <= 0.0 {
            return false;
        }
        let box_area = (b.width() * b.height()).max(1.0);
        ov_area >= 0.15 * slot_area || ov_area >= 0.25 * box_area
    })
}

fn probe_cell_ink(image: &RgbaImage, [left, top, right, bottom]: [f64; 4]) -> Option<[u32; 4]> {
    let (img_w, img_h) = image.dimensions();
    let x0 = (left.floor().max(0.0) as u32).min(img_w);
    let y0 = (top.floor().max(0.0) as u32).min(img_h);
    let x1 = (right.ceil().clamp(0.0, f64::from(img_w)) as u32).max(x0);
    let y1 = (bottom.ceil().clamp(0.0, f64::from(img_h)) as u32).max(y0);
    let w = x1.saturating_sub(x0);
    let h = y1.saturating_sub(y0);
    if w < 18 || h < 14 {
        return None;
    }

    // 跳过紧贴单元格外框边框线的干扰，只检查单元格内部文字区。
    let inset_x = (w / 8).clamp(4, 10);
    let inset_y = (h / 6).clamp(3, 8);
    let ix0 = x0 + inset_x;
    let iy0 = y0 + inset_y;
    let ix1 = x1.saturating_sub(inset_x);
    let iy1 = y1.saturating_sub(inset_y);
    if ix1.saturating_sub(ix0) < 8 || iy1.saturating_sub(iy0) < 6 {
        return None;
    }

    let border_bg = sample_border_background(image, [ix0, iy0, ix1, iy1]);
    let mut total = 0usize;
    let mut ink = 0usize;
    for y in iy0..iy1 {
        for x in ix0..ix1 {
            total += 1;
            let pixel = image.get_pixel(x, y);
            if max_rgb_delta(*pixel, border_bg) >= 28 {
                ink += 1;
            }
        }
    }
    if total == 0 {
        return None;
    }
    let ratio = ink as f64 / total as f64;
    if !(0.005..=0.65).contains(&ratio) {
        return None;
    }

    // 为局部 OCR 裁剪框适当扩充干净边距（左右 +4px、上下 +3px），帮助字形完整检出。
    let crop_x0 = x0.saturating_sub(4);
    let crop_y0 = y0.saturating_sub(3);
    let crop_x1 = (x1 + 4).min(img_w);
    let crop_y1 = (y1 + 3).min(img_h);
    Some([crop_x0, crop_y0, crop_x1, crop_y1])
}

fn sample_border_background(image: &RgbaImage, [x0, y0, x1, y1]: [u32; 4]) -> Rgba<u8> {
    let mut rs = Vec::new();
    let mut gs = Vec::new();
    let mut bs = Vec::new();
    for x in x0..x1 {
        let p_top = image.get_pixel(x, y0);
        let p_bot = image.get_pixel(x, y1 - 1);
        rs.extend([p_top[0], p_bot[0]]);
        gs.extend([p_top[1], p_bot[1]]);
        bs.extend([p_top[2], p_bot[2]]);
    }
    for y in (y0 + 1)..(y1.saturating_sub(1)) {
        let p_left = image.get_pixel(x0, y);
        let p_right = image.get_pixel(x1 - 1, y);
        rs.extend([p_left[0], p_right[0]]);
        gs.extend([p_left[1], p_right[1]]);
        bs.extend([p_left[2], p_right[2]]);
    }
    Rgba([
        median_u8(&mut rs),
        median_u8(&mut gs),
        median_u8(&mut bs),
        255,
    ])
}

fn median_u8(values: &mut [u8]) -> u8 {
    if values.is_empty() {
        return 255;
    }
    values.sort_unstable();
    values[values.len() / 2]
}

fn max_rgb_delta(a: Rgba<u8>, b: Rgba<u8>) -> i32 {
    (i32::from(a[0]) - i32::from(b[0]))
        .abs()
        .max((i32::from(a[1]) - i32::from(b[1])).abs())
        .max((i32::from(a[2]) - i32::from(b[2])).abs())
}

fn line_bounds(line: &OcrLine) -> Option<[f64; 4]> {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for pt in &line.quad {
        min_x = min_x.min(pt[0]);
        min_y = min_y.min(pt[1]);
        max_x = max_x.max(pt[0]);
        max_y = max_y.max(pt[1]);
    }
    (max_x > min_x && max_y > min_y).then_some([min_x, min_y, max_x, max_y])
}

fn has_meaningful_cell_text(text: &str) -> bool {
    text.chars()
        .any(|c| c.is_alphanumeric() || ('\u{4E00}'..='\u{9FFF}').contains(&c))
}

fn boxes_overlap_15_percent(a: [f64; 4], b: [f64; 4]) -> bool {
    let ov_x = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
    let ov_y = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
    let ov_area = ov_x * ov_y;
    if ov_area <= 0.0 {
        return false;
    }
    let area_a = ((a[2] - a[0]) * (a[3] - a[1])).max(1.0);
    let area_b = ((b[2] - b[0]) * (b[3] - b[1])).max(1.0);
    ov_area >= 0.15 * area_a || ov_area >= 0.15 * area_b
}

/// 将局部补识到的单元格文字回写到 `StructuredOcr` 并按版面重排 `paragraphs` 与 `reading_order`。
pub fn merge_recovered_cells(ocr: &mut StructuredOcr, recovered: Vec<(EmptyTableCell, String)>) {
    merge_recovered_cells_with_image(ocr, recovered, None);
}

/// 将局部补识到的单元格文字回写到 `StructuredOcr`，并可结合原图像素网格重排 `paragraphs` 与 `reading_order`。
pub fn merge_recovered_cells_with_image(
    ocr: &mut StructuredOcr,
    recovered: Vec<(EmptyTableCell, String)>,
    image: Option<&RgbaImage>,
) {
    if ocr.width < 2 || ocr.height < 2 {
        return;
    }
    let existing_bounds: Vec<[f64; 4]> = ocr
        .lines
        .iter()
        .filter(|line| line.accepted && !line.text.trim().is_empty())
        .filter_map(line_bounds)
        .collect();
    let max_w = f64::from(ocr.width);
    let max_h = f64::from(ocr.height);

    let mut valid: Vec<([f64; 4], String)> = Vec::new();
    for (cell, text) in recovered {
        let clean = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if !has_meaningful_cell_text(&clean) {
            continue;
        }
        let [x0, y0, x1, y1] = cell.rect;
        // 收缩掉探测时外扩的边距，让补识框中心严格落在所属列轨道内；同时防止贴边坐标引发 clamp 越界。
        let lx0 = f64::from(x0.saturating_add(4)).clamp(0.0, max_w - 1.0);
        let ly0 = f64::from(y0.saturating_add(3)).clamp(0.0, max_h - 1.0);
        let lx1 = f64::from(x1.saturating_sub(4)).clamp(lx0 + 1.0, max_w);
        let ly1 = f64::from(y1.saturating_sub(3)).clamp(ly0 + 1.0, max_h);
        let candidate = [lx0, ly0, lx1, ly1];
        if existing_bounds
            .iter()
            .any(|&eb| boxes_overlap_15_percent(candidate, eb))
        {
            continue;
        }
        valid.push((candidate, clean));
    }
    if valid.is_empty() {
        return;
    }

    let base_line_id = ocr.lines.iter().map(|line| line.id).max().unwrap_or(0) + 1;
    let base_order = ocr.lines.len() as u32;
    for (offset, ([lx0, ly0, lx1, ly1], text)) in valid.into_iter().enumerate() {
        let idx = offset as u32;
        let line_id = base_line_id + idx;
        let char_len = text.chars().count();
        ocr.lines.push(OcrLine {
            id: line_id,
            quad: vec![[lx0, ly0], [lx1, ly0], [lx1, ly1], [lx0, ly1]],
            text,
            accepted: true,
            confidence: 0.85,
            char_confidences: vec![0.85; char_len],
            paragraph_id: 0,
            reading_order: base_order + idx,
        });
    }

    relayout_structured_ocr_with_image(image, ocr);
}

/// 结合原图视觉网格或纯几何版面规则重排 `StructuredOcr` 的 `paragraphs`、`reading_order` 与全文文本。
pub fn relayout_structured_ocr_with_image(image: Option<&RgbaImage>, ocr: &mut StructuredOcr) {
    let layout_boxes: Vec<LayoutBox> = ocr
        .lines
        .iter()
        .filter(|line| line.accepted && !line.text.trim().is_empty())
        .filter_map(|line| {
            let [left, top, right, bottom] = line_bounds(line)?;
            Some(LayoutBox {
                id: line.id,
                text: line.text.clone(),
                left,
                top,
                right,
                bottom,
            })
        })
        .collect();
    if layout_boxes.is_empty() {
        return;
    }

    let blocks = match image {
        Some(img) => group_document_with_image(img, &layout_boxes),
        None => group_document(&layout_boxes),
    };
    let mut visited = HashSet::new();
    let mut joined = Vec::new();
    let mut new_paragraphs = Vec::with_capacity(blocks.len());
    let mut line_para_map = std::collections::HashMap::new();
    let mut line_order_map = std::collections::HashMap::new();
    let mut next_order = 0u32;

    for (p_idx, block) in blocks.iter().enumerate() {
        let pid = p_idx as u32;
        let mut p_line_ids = Vec::with_capacity(block.box_ids.len());
        for &id in &block.box_ids {
            if visited.insert(id) {
                line_para_map.insert(id, pid);
                line_order_map.insert(id, next_order);
                next_order += 1;
                p_line_ids.push(id);
            }
        }
        if !p_line_ids.is_empty() {
            new_paragraphs.push(OcrParagraph {
                id: pid,
                line_ids: p_line_ids,
                reading_order: pid,
            });
        }
        if !block.text.is_empty() {
            joined.push(block.text.clone());
        }
    }
    for line in &mut ocr.lines {
        if let Some(&pid) = line_para_map.get(&line.id) {
            line.paragraph_id = pid;
        }
        if let Some(&ord) = line_order_map.get(&line.id) {
            line.reading_order = ord;
        }
    }
    if !new_paragraphs.is_empty() {
        ocr.paragraphs = new_paragraphs;
    }
    if !joined.is_empty() {
        ocr.text = joined.join("\n\n");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout_rules::{extract_table_grid, DetectedFormat};
    use crate::protocol::OcrPipeline;

    fn mk_line(id: u32, text: &str, l: f64, t: f64, r: f64, b: f64) -> OcrLine {
        OcrLine {
            id,
            quad: vec![[l, t], [r, t], [r, b], [l, b]],
            text: text.to_string(),
            accepted: true,
            confidence: 0.95,
            char_confidences: vec![0.95; text.chars().count()],
            paragraph_id: id,
            reading_order: id,
        }
    }

    #[test]
    fn finds_ink_in_missed_table_cell_and_skips_blank_cells() {
        let mut img = RgbaImage::from_pixel(400, 180, Rgba([255, 255, 255, 255]));
        // 第 1 行第 2 列空缺区 (220..320, 72..100) 画出文字墨迹
        for y in 78..92 {
            for x in 236..278 {
                img.put_pixel(x, y, Rgba([20, 24, 30, 255]));
            }
        }
        let boxes = vec![
            LayoutBox {
                id: 0,
                text: "Metric".into(),
                left: 20.,
                top: 20.,
                right: 110.,
                bottom: 44.,
            },
            LayoutBox {
                id: 1,
                text: "Score".into(),
                left: 220.,
                top: 20.,
                right: 300.,
                bottom: 44.,
            },
            LayoutBox {
                id: 2,
                text: "Precision".into(),
                left: 20.,
                top: 72.,
                right: 120.,
                bottom: 96.,
            },
            LayoutBox {
                id: 3,
                text: "Recall".into(),
                left: 20.,
                top: 122.,
                right: 100.,
                bottom: 146.,
            },
            LayoutBox {
                id: 4,
                text: "0.91".into(),
                left: 220.,
                top: 122.,
                right: 270.,
                bottom: 146.,
            },
        ];
        let grid = extract_table_grid(&boxes).expect("应识别为 3×2 表格");
        let empty = find_ink_bearing_empty_cells(&img, &grid, &boxes, 16);
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0].row, 1);
        assert_eq!(empty[0].col, 1);
    }

    #[test]
    fn skips_slots_overlapping_existing_boxes_and_filters_noise() {
        let mut img = RgbaImage::from_pixel(400, 180, Rgba([255, 255, 255, 255]));
        // 即使格子位置有深色墨迹，若 existing_boxes 已经重叠该区域，不能重复探测裁切。
        for y in 74..94 {
            for x in 228..288 {
                img.put_pixel(x, y, Rgba([20, 24, 30, 255]));
            }
        }
        let grid = TableGrid {
            col_tracks: vec![(20.0, 120.0), (220.0, 320.0)],
            row_bands: vec![(20.0, 44.0), (72.0, 98.0)],
            populated: vec![vec![true, true], vec![true, false]],
        };
        let existing_boxes = vec![LayoutBox {
            id: 99,
            text: "居中跨行框".into(),
            left: 225.0,
            top: 66.0,
            right: 295.0,
            bottom: 102.0,
        }];
        let empty = find_ink_bearing_empty_cells(&img, &grid, &existing_boxes, 16);
        assert!(empty.is_empty(), "重叠区域应跳过，实际检出 {empty:?}");

        let mut ocr = StructuredOcr {
            width: 400,
            height: 180,
            text: String::new(),
            lines: vec![
                mk_line(0, "Metric", 20., 20., 110., 44.),
                mk_line(1, "Score", 220., 20., 300., 44.),
                mk_line(2, "Precision", 20., 72., 120., 96.),
                mk_line(3, "Centered", 225., 66., 295., 102.),
            ],
            paragraphs: Vec::new(),
            pipeline: OcrPipeline {
                id: "test".into(),
                engine: "test".into(),
                feature_schema: None,
                layout_executed: true,
                layout_reason: None,
            },
            fallback_reason: None,
        };
        merge_recovered_cells(
            &mut ocr,
            vec![
                (
                    EmptyTableCell {
                        row: 1,
                        col: 1,
                        rect: [216, 69, 304, 99],
                    },
                    "米M duplicate".into(),
                ),
                (
                    EmptyTableCell {
                        row: 0,
                        col: 1,
                        rect: [216, 17, 304, 47],
                    },
                    "---|---".into(),
                ),
            ],
        );
        assert_eq!(ocr.lines.len(), 4, "重叠与纯标点噪声不应插入 lines");
    }

    #[test]
    fn merges_recovered_cell_text_into_markdown_and_tsv() {
        let mut ocr = StructuredOcr {
            width: 400,
            height: 180,
            text: String::new(),
            lines: vec![
                mk_line(0, "Metric", 20., 20., 110., 44.),
                mk_line(1, "Score", 220., 20., 300., 44.),
                mk_line(2, "Precision", 20., 72., 120., 96.),
                mk_line(3, "Recall", 20., 122., 100., 146.),
                mk_line(4, "0.91", 220., 122., 270., 146.),
            ],
            paragraphs: (0..5)
                .map(|i| OcrParagraph {
                    id: i,
                    line_ids: vec![i],
                    reading_order: i,
                })
                .collect(),
            pipeline: OcrPipeline {
                id: "test".into(),
                engine: "test".into(),
                feature_schema: None,
                layout_executed: true,
                layout_reason: None,
            },
            fallback_reason: None,
        };
        merge_recovered_cells(
            &mut ocr,
            vec![(
                EmptyTableCell {
                    row: 1,
                    col: 1,
                    rect: [216, 69, 304, 99],
                },
                "0.94".into(),
            )],
        );
        let boxes: Vec<LayoutBox> = ocr
            .lines
            .iter()
            .map(|l| LayoutBox {
                id: l.id,
                text: l.text.clone(),
                left: l.quad[0][0],
                top: l.quad[0][1],
                right: l.quad[2][0],
                bottom: l.quad[2][1],
            })
            .collect();
        let blocks = group_document(&boxes);
        assert_eq!(blocks.len(), 1);
        assert_eq!(
            blocks[0].format,
            DetectedFormat::MarkdownTable { rows: 3, cols: 2 }
        );
        assert!(blocks[0].text.contains("0.94"));
        assert!(blocks[0]
            .table_tsv
            .as_deref()
            .unwrap()
            .contains("Precision\t0.94"));
    }

    #[test]
    fn edge_cells_and_degenerate_ocr_dimensions_never_panic() {
        let mut degenerate = StructuredOcr {
            width: 0,
            height: 0,
            text: String::new(),
            lines: Vec::new(),
            paragraphs: Vec::new(),
            pipeline: OcrPipeline {
                id: "test".into(),
                engine: "test".into(),
                feature_schema: None,
                layout_executed: true,
                layout_reason: None,
            },
            fallback_reason: None,
        };
        merge_recovered_cells(
            &mut degenerate,
            vec![(
                EmptyTableCell {
                    row: 0,
                    col: 0,
                    rect: [0, 0, 20, 12],
                },
                "edge".into(),
            )],
        );
        assert!(degenerate.lines.is_empty());

        let mut near_edge = StructuredOcr {
            width: 100,
            height: 60,
            ..degenerate
        };
        merge_recovered_cells(
            &mut near_edge,
            vec![(
                EmptyTableCell {
                    row: 0,
                    col: 0,
                    rect: [98, 58, 100, 60],
                },
                "edge".into(),
            )],
        );
        assert_eq!(near_edge.lines.len(), 1);
    }
}
