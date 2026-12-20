//! 基于原图像素几何信号（水平/垂直分割线、表头底色带、斑马纹）的视觉表格网格检测与重建。
//!
//! 补齐纯文字框启发式在以下场景中的短板：
//! 1. 某列多行折行、其他列垂直居中导致原始视觉行中「多格行比例」被严重稀释；
//! 2. 现代深浅色 UI 表格行间距或列沟槽较宽，纯位置切分易将其横劈或竖劈为孤立段落；
//! 3. 仅有横线（Markdown/三线表/斑马纹）或缺失部分竖线的混合表格。

use crate::layout_rules::{
    assign_column_track, cluster_visual_rows, cluster_x_tracks, count_straight_double_quotes,
    format_md_row, format_tsv_rows, group_document, is_axis_aligned, is_cjk_char,
    is_two_column_prose, join_inline_text, join_wrapped_prose, median_f64, merge_row_segments,
    summarize_blocks_format, DetectedFormat, FormattedBlock, FormattedSelection, LayoutBox,
    MergedSegment, Metrics, SelectionOrder, TableGrid,
};
use image::RgbaImage;
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// 图像坐标系中检测到的视觉表格网格边界。
#[derive(Debug, Clone, PartialEq)]
pub struct VisualTableGrid {
    /// 表格在原图坐标系下的像素外包框 `[left, top, right, bottom]`。
    pub bounds: [f64; 4],
    /// 从上到下的逻辑行分隔坐标（含顶边与底边，长度 `>= 3`）。
    pub row_edges: Vec<f64>,
    /// 从左到右的列分隔坐标（含左边与右边，长度 `>= 3`）。
    pub col_edges: Vec<f64>,
}

impl VisualTableGrid {
    #[inline]
    pub fn row_count(&self) -> usize {
        self.row_edges.len().saturating_sub(1)
    }

    #[inline]
    pub fn col_count(&self) -> usize {
        self.col_edges.len().saturating_sub(1)
    }

    /// 返回 `(row, col)` 单元格对应的 `[left, top, right, bottom]` 像素矩形。
    pub fn cell_bounds(&self, row: usize, col: usize) -> Option<[f64; 4]> {
        if row + 1 >= self.row_edges.len() || col + 1 >= self.col_edges.len() {
            return None;
        }
        Some([
            self.col_edges[col],
            self.row_edges[row],
            self.col_edges[col + 1],
            self.row_edges[row + 1],
        ])
    }

    /// 判断文本框中心是否落在该视觉表格网格内（保留 `±4px` 贴边容错）。
    pub fn contains_box(&self, b: &LayoutBox) -> bool {
        let cx = b.center_x();
        let cy = b.center_y();
        cx >= self.bounds[0] - 4.0
            && cx <= self.bounds[2] + 4.0
            && cy >= self.bounds[1] - 4.0
            && cy <= self.bounds[3] + 4.0
    }

    /// 根据文本框中心 `(cx, cy)` 定位所属 `(row, col)` 单元格下标。
    pub fn locate_cell(&self, cx: f64, cy: f64) -> Option<(usize, usize)> {
        if self.row_edges.len() < 3 || self.col_edges.len() < 3 {
            return None;
        }
        if cx < self.bounds[0] - 4.0
            || cx > self.bounds[2] + 4.0
            || cy < self.bounds[1] - 4.0
            || cy > self.bounds[3] + 4.0
        {
            return None;
        }
        let row = locate_band(cy, &self.row_edges);
        let col = locate_band(cx, &self.col_edges);
        Some((row, col))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuleKind {
    PositiveRidge,
    NegativeRidge,
    PositiveStep,
    NegativeStep,
}

#[derive(Debug, Clone)]
struct HorizontalRule {
    y: f64,
    x0: f64,
    x1: f64,
    strength: f64,
}

#[derive(Debug, Clone)]
struct VerticalRule {
    x: f64,
    coverage: f64,
}

struct ImageLuma {
    width: usize,
    height: usize,
    luma: Vec<u8>,
}

impl ImageLuma {
    fn from_rgba(image: &RgbaImage) -> Self {
        let width = image.width() as usize;
        let height = image.height() as usize;
        let raw = image.as_raw();
        let mut luma = Vec::with_capacity(width * height);
        for px in raw.as_chunks::<4>().0 {
            let y =
                ((54u32 * u32::from(px[0]) + 183u32 * u32::from(px[1]) + 19u32 * u32::from(px[2]))
                    >> 8) as u8;
            luma.push(y);
        }
        Self {
            width,
            height,
            luma,
        }
    }

    #[inline]
    fn get(&self, x: usize, y: usize) -> i32 {
        i32::from(self.luma[y * self.width + x])
    }
}

/// 基于原图像素横竖分割线、底色带边界与已识别文字框，检测全部视觉表格网格。
pub fn detect_visual_table_grids(image: &RgbaImage, boxes: &[LayoutBox]) -> Vec<VisualTableGrid> {
    let (img_w, img_h) = image.dimensions();
    if img_w < 32 || img_h < 32 || boxes.len() < 4 {
        return Vec::new();
    }

    let metrics = Metrics::from_boxes(boxes);
    let span_w = boxes_horizontal_span(boxes, img_w);
    let min_h_span = 72.0_f64.max((span_w * 0.22).min(140.0));

    let luma = ImageLuma::from_rgba(image);
    let h_rules = detect_horizontal_rules(&luma, boxes, min_h_span);
    if h_rules.is_empty() {
        return Vec::new();
    }

    let rule_groups = cluster_horizontal_rule_groups(h_rules);
    let mut grids = Vec::new();
    for group in rule_groups {
        collect_grids_from_h_group(&luma, &group, boxes, metrics, 0, &mut grids);
    }

    grids.sort_by(|a, b| {
        a.bounds[1]
            .total_cmp(&b.bounds[1])
            .then_with(|| a.bounds[0].total_cmp(&b.bounds[0]))
    });
    dedup_overlapping_grids(grids)
}

/// 优先利用预先检测好的视觉表格网格构建整图语义块；表外区域回退至 [`group_document`]。
pub fn group_document_with_visual_grids(
    boxes: &[LayoutBox],
    grids: &[VisualTableGrid],
) -> Vec<FormattedBlock> {
    if boxes.is_empty() {
        return Vec::new();
    }
    if grids.is_empty() {
        return group_document(boxes);
    }

    let mut ordered_grids: Vec<usize> = (0..grids.len()).collect();
    ordered_grids.sort_by(|&a, &b| {
        grids[a].bounds[1]
            .total_cmp(&grids[b].bounds[1])
            .then_with(|| grids[a].bounds[0].total_cmp(&grids[b].bounds[0]))
    });

    // 为每个文本框排他地分配至多一个命中的视觉表格网格，严格守恒所有 `box_ids` 不重不漏。
    let mut box_to_grid: Vec<Option<usize>> = vec![None; boxes.len()];
    let mut grid_box_indices: Vec<Vec<usize>> = vec![Vec::new(); grids.len()];
    for (idx, b) in boxes.iter().enumerate() {
        for &g_idx in &ordered_grids {
            if grids[g_idx].contains_box(b) {
                box_to_grid[idx] = Some(g_idx);
                grid_box_indices[g_idx].push(idx);
                break;
            }
        }
    }

    let metrics = Metrics::from_boxes(boxes);
    let mut blocks = Vec::new();
    let mut emitted_non_table = vec![false; boxes.len()];
    let mut any_visual_table_emitted = false;

    for &g_idx in &ordered_grids {
        let grid = &grids[g_idx];
        let mut before_boxes = Vec::new();
        for (idx, b) in boxes.iter().enumerate() {
            if box_to_grid[idx].is_none()
                && !emitted_non_table[idx]
                && b.center_y() < grid.bounds[1]
            {
                emitted_non_table[idx] = true;
                before_boxes.push(b.clone());
            }
        }
        if !before_boxes.is_empty() {
            blocks.extend(group_document(&before_boxes));
        }

        let claimed = &grid_box_indices[g_idx];
        if let Some(table_block) = build_table_block_from_grid(grid, claimed, boxes, metrics) {
            blocks.push(table_block);
            any_visual_table_emitted = true;
        } else if !claimed.is_empty() {
            let fallback: Vec<LayoutBox> = claimed.iter().map(|&idx| boxes[idx].clone()).collect();
            blocks.extend(group_document(&fallback));
        }
    }

    let mut trailing_boxes = Vec::new();
    for (idx, b) in boxes.iter().enumerate() {
        if box_to_grid[idx].is_none() && !emitted_non_table[idx] {
            emitted_non_table[idx] = true;
            trailing_boxes.push(b.clone());
        }
    }
    if !trailing_boxes.is_empty() {
        blocks.extend(group_document(&trailing_boxes));
    }

    if !any_visual_table_emitted {
        return group_document(boxes);
    }
    blocks
}

/// 使用原图像素网格增强整图排版重建；无网格时直接回退 [`group_document`]。
pub fn group_document_with_image(image: &RgbaImage, boxes: &[LayoutBox]) -> Vec<FormattedBlock> {
    let grids = detect_visual_table_grids(image, boxes);
    group_document_with_visual_grids(boxes, &grids)
}

/// 对识字窗中的多选框执行排序与格式重建；空间模式下会优先匹配跨格视觉表格。
pub fn format_selection_with_visual_grids(
    boxes: &[LayoutBox],
    order: SelectionOrder,
    grids: &[VisualTableGrid],
) -> FormattedSelection {
    if boxes.is_empty()
        || boxes.len() == 1
        || order == SelectionOrder::ClickOrder
        || grids.is_empty()
    {
        return crate::layout_rules::format_selection(boxes, order);
    }

    let metrics = Metrics::from_boxes(boxes);
    // 先过滤出至少命中 2×2 子单元格的视觉网格；若用户仅框选了单个单元格或单列，保持普通段落/换行文本体验。
    let matching_grids: Vec<VisualTableGrid> = grids
        .iter()
        .filter(|grid| selection_spans_subtable(grid, boxes))
        .cloned()
        .collect();
    if matching_grids.is_empty() {
        return crate::layout_rules::format_selection(boxes, order);
    }

    let mut blocks = Vec::new();
    let mut box_to_grid: Vec<Option<usize>> = vec![None; boxes.len()];
    let mut grid_box_indices: Vec<Vec<usize>> = vec![Vec::new(); matching_grids.len()];
    for (idx, b) in boxes.iter().enumerate() {
        for (g_idx, grid) in matching_grids.iter().enumerate() {
            if grid.contains_box(b) {
                box_to_grid[idx] = Some(g_idx);
                grid_box_indices[g_idx].push(idx);
                break;
            }
        }
    }

    let mut emitted_non_table = vec![false; boxes.len()];
    for (g_idx, grid) in matching_grids.iter().enumerate() {
        let mut before = Vec::new();
        for (idx, b) in boxes.iter().enumerate() {
            if box_to_grid[idx].is_none()
                && !emitted_non_table[idx]
                && b.center_y() < grid.bounds[1]
            {
                emitted_non_table[idx] = true;
                before.push(b.clone());
            }
        }
        if !before.is_empty() {
            blocks.extend(group_document(&before));
        }

        let claimed = &grid_box_indices[g_idx];
        if let Some(subtable) = build_subtable_block_from_grid(grid, claimed, boxes, metrics) {
            blocks.push(subtable);
        } else {
            let fallback: Vec<LayoutBox> = claimed.iter().map(|&idx| boxes[idx].clone()).collect();
            blocks.extend(group_document(&fallback));
        }
    }

    let mut trailing = Vec::new();
    for (idx, b) in boxes.iter().enumerate() {
        if box_to_grid[idx].is_none() && !emitted_non_table[idx] {
            emitted_non_table[idx] = true;
            trailing.push(b.clone());
        }
    }
    if !trailing.is_empty() {
        blocks.extend(group_document(&trailing));
    }

    if blocks.is_empty() {
        return crate::layout_rules::format_selection(boxes, order);
    }
    let ordered_ids: Vec<u32> = blocks
        .iter()
        .flat_map(|block| block.box_ids.iter().copied())
        .collect();
    let text = blocks
        .iter()
        .map(|block| block.text.as_str())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    let tsv_parts: Vec<&str> = blocks
        .iter()
        .filter_map(|block| block.table_tsv.as_deref())
        .collect();
    let table_tsv = (!tsv_parts.is_empty()).then(|| tsv_parts.join("\n\n"));
    let format = summarize_blocks_format(&blocks);
    FormattedSelection {
        ordered_ids,
        text,
        table_tsv,
        format,
        blocks,
    }
}

/// 优先利用原图视觉表格网格返回 [`TableGrid`]（供空白格墨迹补识使用）；无视觉网格时回退文字坐标推导。
pub fn extract_table_grid_with_image(image: &RgbaImage, boxes: &[LayoutBox]) -> Option<TableGrid> {
    if boxes.len() < 2 {
        return None;
    }
    for visual in detect_visual_table_grids(image, boxes) {
        let rows = visual.row_count();
        let cols = visual.col_count();
        if rows < 2 || cols < 2 {
            continue;
        }
        let mut populated = vec![vec![false; cols]; rows];
        for b in boxes {
            if let Some((r, c)) = visual.locate_cell(b.center_x(), b.center_y()) {
                populated[r][c] = true;
            }
        }
        let row_bands: Vec<(f64, f64)> = visual
            .row_edges
            .windows(2)
            .map(|pair| (pair[0], pair[1]))
            .collect();
        let col_tracks: Vec<(f64, f64)> = visual
            .col_edges
            .windows(2)
            .map(|pair| (pair[0], pair[1]))
            .collect();
        return Some(TableGrid {
            col_tracks,
            row_bands,
            populated,
        });
    }
    crate::layout_rules::extract_table_grid(boxes)
}

fn boxes_horizontal_span(boxes: &[LayoutBox], img_w: u32) -> f64 {
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    for b in boxes {
        min_x = min_x.min(b.left);
        max_x = max_x.max(b.right);
    }
    if min_x.is_finite() && max_x > min_x {
        (max_x - min_x).min(f64::from(img_w))
    } else {
        f64::from(img_w)
    }
}

fn detect_horizontal_rules(
    img: &ImageLuma,
    boxes: &[LayoutBox],
    min_span: f64,
) -> Vec<HorizontalRule> {
    let w = img.width;
    let h = img.height;
    if w < 32 || h < 12 {
        return Vec::new();
    }

    // 预提取文本框垂直中心核心区，扫描水平线时跳过文字字形中部，只看行间留白与边框带。
    let core_boxes: Vec<(usize, usize, usize, usize)> = boxes
        .iter()
        .filter_map(|b| {
            let bw = b.width();
            let bh = b.height();
            let ct = (b.top + 0.24 * bh).ceil().max(0.0) as usize;
            let cb = (b.bottom - 0.24 * bh).floor().min(h as f64) as usize;
            let cl = (b.left + 0.10 * bw).ceil().max(0.0) as usize;
            let cr = (b.right - 0.10 * bw).floor().min(w as f64) as usize;
            (cb > ct && cr > cl).then_some((cl, ct, cr, cb))
        })
        .collect();

    let mut blocked_x = vec![false; w];
    let mut active_xs = Vec::with_capacity(w);
    let mut candidates = Vec::new();

    for y in 4..(h - 4) {
        blocked_x.fill(false);
        for &(cl, ct, cr, cb) in &core_boxes {
            if y >= ct && y < cb {
                blocked_x[cl..cr].fill(true);
            }
        }

        for kind in [
            RuleKind::PositiveRidge,
            RuleKind::NegativeRidge,
            RuleKind::PositiveStep,
            RuleKind::NegativeStep,
        ] {
            let mut run_start: Option<usize> = None;
            let mut last_active: Option<usize> = None;
            active_xs.clear();

            for (x, &is_blocked) in blocked_x.iter().enumerate().take(w) {
                if is_blocked {
                    if let (Some(start), Some(last)) = (run_start, last_active) {
                        if x.saturating_sub(last) > 10 {
                            flush_horizontal_run(
                                img,
                                y,
                                start,
                                last,
                                &active_xs,
                                kind,
                                min_span,
                                &mut candidates,
                            );
                            run_start = None;
                            last_active = None;
                            active_xs.clear();
                        }
                    }
                    continue;
                }

                let c = img.get(x, y);
                let a2 = img.get(x, y - 4) + img.get(x, y - 3);
                let b2 = img.get(x, y + 3) + img.get(x, y + 4);
                let hit = match kind {
                    RuleKind::PositiveRidge => 2 * c - a2 >= 5 && 2 * c - b2 >= 5,
                    RuleKind::NegativeRidge => a2 - 2 * c >= 5 && b2 - 2 * c >= 5,
                    RuleKind::PositiveStep => {
                        b2 - a2 >= 10 && img.get(x, y + 2) - img.get(x, y - 2) >= 4
                    }
                    RuleKind::NegativeStep => {
                        a2 - b2 >= 10 && img.get(x, y - 2) - img.get(x, y + 2) >= 4
                    }
                };

                if hit {
                    if run_start.is_none() {
                        run_start = Some(x);
                    }
                    last_active = Some(x);
                    active_xs.push(x);
                } else if let (Some(start), Some(last)) = (run_start, last_active) {
                    if x.saturating_sub(last) > 10 {
                        flush_horizontal_run(
                            img,
                            y,
                            start,
                            last,
                            &active_xs,
                            kind,
                            min_span,
                            &mut candidates,
                        );
                        run_start = None;
                        last_active = None;
                        active_xs.clear();
                    }
                }
            }
            if let (Some(start), Some(last)) = (run_start, last_active) {
                flush_horizontal_run(
                    img,
                    y,
                    start,
                    last,
                    &active_xs,
                    kind,
                    min_span,
                    &mut candidates,
                );
            }
        }
    }

    candidates.sort_by(|a, b| {
        a.y.total_cmp(&b.y)
            .then_with(|| b.strength.total_cmp(&a.strength))
    });
    let mut merged: Vec<HorizontalRule> = Vec::new();
    for rule in candidates {
        if let Some(prev) = merged.last_mut() {
            if (rule.y - prev.y).abs() <= 5.0
                && interval_iou(rule.x0, rule.x1, prev.x0, prev.x1) >= 0.70
            {
                let rule_score = (rule.x1 - rule.x0) * rule.strength;
                let prev_score = (prev.x1 - prev.x0) * prev.strength;
                if rule_score > prev_score {
                    *prev = rule;
                }
                continue;
            }
        }
        merged.push(rule);
    }
    merged
}

#[allow(clippy::too_many_arguments)]
fn flush_horizontal_run(
    img: &ImageLuma,
    y: usize,
    start: usize,
    last: usize,
    active_xs: &[usize],
    kind: RuleKind,
    min_span: f64,
    out: &mut Vec<HorizontalRule>,
) {
    let span = last.saturating_sub(start) + 1;
    if (span as f64) < min_span || active_xs.len() * 100 < span * 72 {
        return;
    }

    let consistent = match kind {
        RuleKind::PositiveRidge | RuleKind::NegativeRidge => {
            let mut vals: Vec<u8> = active_xs
                .iter()
                .map(|&x| img.luma[y * img.width + x])
                .collect();
            quantile_spread(&mut vals) <= 24
        }
        RuleKind::PositiveStep | RuleKind::NegativeStep => {
            let mut above: Vec<u8> = active_xs
                .iter()
                .map(|&x| img.luma[(y - 3) * img.width + x])
                .collect();
            let mut below: Vec<u8> = active_xs
                .iter()
                .map(|&x| img.luma[(y + 3) * img.width + x])
                .collect();
            quantile_spread(&mut above) <= 20 && quantile_spread(&mut below) <= 20
        }
    };
    if consistent {
        out.push(HorizontalRule {
            y: y as f64,
            x0: start as f64,
            x1: last as f64,
            strength: active_xs.len() as f64 / span as f64,
        });
    }
}

fn cluster_horizontal_rule_groups(mut rules: Vec<HorizontalRule>) -> Vec<Vec<HorizontalRule>> {
    rules.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x0.total_cmp(&b.x0)));
    let mut groups: Vec<Vec<HorizontalRule>> = Vec::new();
    for rule in rules {
        let mut best: Option<(usize, f64)> = None;
        for (idx, group) in groups.iter().enumerate() {
            let gx0 = median_rule_x0(group);
            let gx1 = median_rule_x1(group);
            let iou = interval_iou(rule.x0, rule.x1, gx0, gx1);
            let min_w = (rule.x1 - rule.x0).min(gx1 - gx0);
            let max_w = (rule.x1 - rule.x0).max(gx1 - gx0).max(1.0);
            if iou >= 0.72 && min_w / max_w >= 0.75 && best.is_none_or(|(_, s)| iou > s) {
                best = Some((idx, iou));
            }
        }
        if let Some((idx, _)) = best {
            groups[idx].push(rule);
        } else {
            groups.push(vec![rule]);
        }
    }
    groups
}

const MAX_GRID_SPLIT_DEPTH: usize = 16;

fn collect_grids_from_h_group(
    img: &ImageLuma,
    group: &[HorizontalRule],
    boxes: &[LayoutBox],
    metrics: Metrics,
    depth: usize,
    out: &mut Vec<VisualTableGrid>,
) {
    if group.is_empty() {
        return;
    }

    let mut tx0 = median_rule_x0(group);
    let mut tx1 = median_rule_x1(group);
    if tx1 - tx0 < 48.0 {
        return;
    }

    let mut row_edges: Vec<f64> = group.iter().map(|r| r.y).collect();
    row_edges.sort_by(f64::total_cmp);
    row_edges.dedup_by(|a, b| (*a - *b).abs() <= 5.0);

    // 针对无外框顶/底线的横向分隔表（如 GitHub Markdown 表格、现代极简列表）：自动探测首尾紧邻表格行。
    if let Some(&first_y) = row_edges.first() {
        let above_boxes: Vec<&LayoutBox> = boxes
            .iter()
            .filter(|b| {
                b.center_x() >= tx0 - 6.0
                    && b.center_x() <= tx1 + 6.0
                    && b.bottom <= first_y + 4.0
                    && first_y - b.top <= 2.4 * metrics.line_height
            })
            .collect();
        if above_boxes.len() >= 2 {
            let min_top = above_boxes
                .iter()
                .map(|b| b.top)
                .fold(f64::INFINITY, f64::min);
            if first_y - min_top >= 0.65 * metrics.line_height {
                row_edges.insert(0, (min_top - 4.0).max(0.0));
            }
        }
    }
    if let Some(&last_y) = row_edges.last() {
        let mut below_boxes: Vec<&LayoutBox> = boxes
            .iter()
            .filter(|b| {
                b.center_x() >= tx0 - 6.0
                    && b.center_x() <= tx1 + 6.0
                    && b.top >= last_y - 4.0
                    && b.top - last_y <= 1.35 * metrics.line_height
            })
            .collect();
        below_boxes.sort_by(|a, b| a.top.total_cmp(&b.top));
        if let Some(first_below) = below_boxes.first() {
            // 仅把紧贴末横线下方同一视觉行的单元格纳入隐式末行。
            let row_boxes: Vec<&LayoutBox> = boxes
                .iter()
                .filter(|b| {
                    b.center_x() >= tx0 - 6.0
                        && b.center_x() <= tx1 + 6.0
                        && b.top >= last_y - 4.0
                        && (b.center_y() - first_below.center_y()).abs()
                            <= metrics.row_cy_tol + metrics.y_jitter
                })
                .collect();
            if row_boxes.len() >= 2 {
                let max_bottom = row_boxes
                    .iter()
                    .map(|b| b.bottom)
                    .fold(f64::NEG_INFINITY, f64::max);
                if max_bottom > last_y + 0.5 * metrics.line_height {
                    row_edges.push((max_bottom + 4.0).min(img.height as f64));
                }
            }
        }
    }

    if row_edges.len() < 3 {
        return;
    }

    // 压缩并裁掉纯背景装饰外框空隙。
    row_edges = normalize_row_edges(&row_edges, boxes, tx0, tx1, metrics);
    if row_edges.len() < 3 {
        return;
    }

    // 检查是否存在上下两段表格被中间跨栏文本分隔（例如同宽度的两张表中间夹了说明文字）。
    let ty0 = row_edges[0];
    let ty1 = *row_edges.last().unwrap();
    let region_boxes: Vec<&LayoutBox> = boxes
        .iter()
        .filter(|b| {
            let cx = b.center_x();
            let cy = b.center_y();
            cx >= tx0 - 4.0 && cx <= tx1 + 4.0 && cy >= ty0 - 4.0 && cy <= ty1 + 4.0
        })
        .collect();
    if region_boxes.len() < 4 {
        return;
    }

    // 将落在左右边缘的微调对齐文本框外边缘纳入有效左右包框（支持 rounded table）。
    let min_box_x = region_boxes
        .iter()
        .map(|b| b.left)
        .fold(f64::INFINITY, f64::min);
    let max_box_x = region_boxes
        .iter()
        .map(|b| b.right)
        .fold(f64::NEG_INFINITY, f64::max);
    tx0 = tx0.min((min_box_x - 4.0).max(0.0));
    tx1 = tx1.max((max_box_x + 4.0).min(img.width as f64));

    let v_rules = detect_vertical_rules(img, tx0, tx1, ty0, ty1, &region_boxes);
    let mut initial_cols = Vec::with_capacity(v_rules.len() + 2);
    initial_cols.push(tx0);
    for vr in v_rules {
        if vr.x > tx0 + 12.0 && vr.x < tx1 - 12.0 {
            initial_cols.push(vr.x);
        }
    }
    initial_cols.push(tx1);
    initial_cols.sort_by(f64::total_cmp);
    initial_cols.dedup_by(|a, b| (*a - *b).abs() <= 6.0);

    // 混合列拆分：对缺竖线或无竖线的视觉列区间，用内部 OCR 框的垂直列轨道投影继续细分。
    let col_edges =
        refine_columns_with_box_tracks(&initial_cols, &row_edges, &region_boxes, metrics);
    if col_edges.len() < 3 {
        return;
    }

    // 若表区内部夹杂了横跨多个列轨道的单框整段（如两张独立同宽表格之间夹着一句全宽正文），
    // 按该带拆分，以免误把两张表融成一体。
    if depth < MAX_GRID_SPLIT_DEPTH {
        if let Some(split_band) =
            find_cross_column_banner_band(&row_edges, &col_edges, &region_boxes)
        {
            if split_band >= 2 && (row_edges.len() - 1) - (split_band + 1) >= 2 {
                let upper_rules: Vec<HorizontalRule> = group
                    .iter()
                    .filter(|r| r.y <= row_edges[split_band] + 2.0)
                    .cloned()
                    .collect();
                let lower_rules: Vec<HorizontalRule> = group
                    .iter()
                    .filter(|r| r.y >= row_edges[split_band + 1] - 2.0)
                    .cloned()
                    .collect();
                if upper_rules.len() < group.len() && lower_rules.len() < group.len() {
                    collect_grids_from_h_group(img, &upper_rules, boxes, metrics, depth + 1, out);
                    collect_grids_from_h_group(img, &lower_rules, boxes, metrics, depth + 1, out);
                    return;
                }
            }
        }
    }

    // 细化大行带（如学术三线表表体内部无横分隔线、却包含多行多列记录的情况）。
    let refined_rows =
        subdivide_tall_bands_without_rules(&row_edges, &col_edges, &region_boxes, metrics);

    // 裁掉首尾全空或外框单标题装饰行，以及首尾全空装饰列。
    let (final_rows, final_cols) = trim_empty_grid_margins(refined_rows, col_edges, &region_boxes);
    if final_rows.len() < 3 || final_cols.len() < 3 {
        return;
    }

    if !validate_grid_population(&final_rows, &final_cols, &region_boxes) {
        return;
    }

    out.push(VisualTableGrid {
        bounds: [
            final_cols[0],
            final_rows[0],
            *final_cols.last().unwrap(),
            *final_rows.last().unwrap(),
        ],
        row_edges: final_rows,
        col_edges: final_cols,
    });
}

fn normalize_row_edges(
    raw_edges: &[f64],
    boxes: &[LayoutBox],
    tx0: f64,
    tx1: f64,
    metrics: Metrics,
) -> Vec<f64> {
    if raw_edges.len() < 3 {
        return raw_edges.to_vec();
    }
    let band_has_box = |y0: f64, y1: f64| -> bool {
        boxes.iter().any(|b| {
            let cx = b.center_x();
            let cy = b.center_y();
            cx >= tx0 - 4.0 && cx <= tx1 + 4.0 && cy >= y0 - 2.0 && cy <= y1 + 2.0
        })
    };

    // 先过滤掉与相邻横线夹出超窄纯装饰空隙（< 0.7 * H 且不含任何文本框）的双重边线。
    let mut filtered = vec![raw_edges[0]];
    for &y in raw_edges.iter().skip(1) {
        let prev = *filtered.last().unwrap();
        if y - prev < 0.7 * metrics.line_height && !band_has_box(prev, y) {
            continue;
        }
        filtered.push(y);
    }
    if filtered.len() < 3 {
        return filtered;
    }

    let mut start = 0usize;
    while start + 2 < filtered.len() && !band_has_box(filtered[start], filtered[start + 1]) {
        start += 1;
    }
    let mut end = filtered.len() - 1;
    while end >= start + 2 && !band_has_box(filtered[end - 1], filtered[end]) {
        end -= 1;
    }
    filtered[start..=end].to_vec()
}

fn detect_vertical_rules(
    img: &ImageLuma,
    tx0: f64,
    tx1: f64,
    ty0: f64,
    ty1: f64,
    region_boxes: &[&LayoutBox],
) -> Vec<VerticalRule> {
    let x_min = (tx0.floor() as usize).saturating_add(12).max(4);
    let x_max = (tx1.ceil() as usize)
        .saturating_sub(12)
        .min(img.width.saturating_sub(4));
    let y_min = (ty0.floor() as usize).saturating_add(4).min(img.height);
    let y_max = (ty1.ceil() as usize).saturating_sub(4).min(img.height);
    if x_max <= x_min || y_max <= y_min.saturating_add(16) {
        return Vec::new();
    }

    // 文本核心区：严禁垂直分割线穿过任何单元格内文本框的水平中部（±28% 内留白之外），彻底消除字符左边缘误检。
    let core_x_ranges: Vec<(f64, f64)> = region_boxes
        .iter()
        .filter(|b| b.width() >= 14.0)
        .map(|b| {
            let inset = (b.width() * 0.25).min(12.0);
            (b.left + inset, b.right - inset)
        })
        .filter(|(l, r)| r > l)
        .collect();

    let mut blocked_y = vec![false; img.height];
    let mut active_ys = Vec::with_capacity(y_max - y_min);
    let mut candidates = Vec::new();

    for x in x_min..x_max {
        let xf = x as f64;
        if core_x_ranges.iter().any(|&(l, r)| xf >= l && xf <= r) {
            continue;
        }

        blocked_y[y_min..y_max].fill(false);
        for b in region_boxes {
            if xf >= b.left - 1.0 && xf <= b.right + 1.0 {
                let bt = (b.top.floor().max(0.0) as usize).max(y_min);
                let bb = (b.bottom.ceil().min(img.height as f64) as usize).min(y_max);
                if bb > bt {
                    blocked_y[bt..bb].fill(true);
                }
            }
        }

        let unblocked_total = (y_min..y_max).filter(|&y| !blocked_y[y]).count();
        if unblocked_total < 16 {
            continue;
        }

        for kind in [
            RuleKind::PositiveRidge,
            RuleKind::NegativeRidge,
            RuleKind::PositiveStep,
            RuleKind::NegativeStep,
        ] {
            active_ys.clear();
            for (y, &is_blocked) in blocked_y.iter().enumerate().take(y_max).skip(y_min) {
                if is_blocked {
                    continue;
                }
                let c = img.get(x, y);
                let l2 = img.get(x - 4, y) + img.get(x - 3, y);
                let r2 = img.get(x + 3, y) + img.get(x + 4, y);
                let hit = match kind {
                    RuleKind::PositiveRidge => 2 * c - l2 >= 5 && 2 * c - r2 >= 5,
                    RuleKind::NegativeRidge => l2 - 2 * c >= 5 && r2 - 2 * c >= 5,
                    RuleKind::PositiveStep => {
                        r2 - l2 >= 10 && img.get(x + 2, y) - img.get(x - 2, y) >= 4
                    }
                    RuleKind::NegativeStep => {
                        l2 - r2 >= 10 && img.get(x - 2, y) - img.get(x + 2, y) >= 4
                    }
                };
                if hit {
                    active_ys.push(y);
                }
            }

            let coverage = active_ys.len() as f64 / unblocked_total as f64;
            if coverage < 0.55 {
                continue;
            }
            let consistent = match kind {
                RuleKind::PositiveRidge | RuleKind::NegativeRidge => {
                    let mut vals: Vec<u8> = active_ys
                        .iter()
                        .map(|&y| img.luma[y * img.width + x])
                        .collect();
                    quantile_spread(&mut vals) <= 24
                }
                RuleKind::PositiveStep | RuleKind::NegativeStep => {
                    let mut left_vals: Vec<u8> = active_ys
                        .iter()
                        .map(|&y| img.luma[y * img.width + (x - 3)])
                        .collect();
                    let mut right_vals: Vec<u8> = active_ys
                        .iter()
                        .map(|&y| img.luma[y * img.width + (x + 3)])
                        .collect();
                    quantile_spread(&mut left_vals) <= 20 && quantile_spread(&mut right_vals) <= 20
                }
            };
            if consistent {
                candidates.push(VerticalRule { x: xf, coverage });
            }
        }
    }

    candidates.sort_by(|a, b| {
        a.x.total_cmp(&b.x)
            .then_with(|| b.coverage.total_cmp(&a.coverage))
    });
    let mut merged: Vec<VerticalRule> = Vec::new();
    for rule in candidates {
        if let Some(prev) = merged.last_mut() {
            if (rule.x - prev.x).abs() <= 5.0 {
                if rule.coverage > prev.coverage {
                    *prev = rule;
                }
                continue;
            }
        }
        merged.push(rule);
    }
    merged
}

fn refine_columns_with_box_tracks(
    initial_cols: &[f64],
    row_edges: &[f64],
    region_boxes: &[&LayoutBox],
    metrics: Metrics,
) -> Vec<f64> {
    let mut final_cols = Vec::with_capacity(initial_cols.len() + 4);
    final_cols.push(initial_cols[0]);
    let rows_count = row_edges.len().saturating_sub(1);

    for seg in initial_cols.windows(2) {
        let seg_l = seg[0];
        let seg_r = seg[1];
        let seg_boxes: Vec<&LayoutBox> = region_boxes
            .iter()
            .copied()
            .filter(|b| {
                let cx = b.center_x();
                cx >= seg_l - 2.0 && cx <= seg_r + 2.0
            })
            .collect();

        let splits = detect_subcolumn_splits(&seg_boxes, row_edges, rows_count, metrics);
        for cut in splits {
            if cut > *final_cols.last().unwrap() + 10.0 && cut < seg_r - 10.0 {
                final_cols.push(cut);
            }
        }
        final_cols.push(seg_r);
    }

    final_cols.sort_by(f64::total_cmp);
    final_cols.dedup_by(|a, b| (*a - *b).abs() <= 6.0);
    final_cols
}

fn detect_subcolumn_splits(
    seg_boxes: &[&LayoutBox],
    row_edges: &[f64],
    rows_count: usize,
    metrics: Metrics,
) -> Vec<f64> {
    if seg_boxes.len() < 4 || rows_count < 2 {
        return Vec::new();
    }

    // 先按逻辑行聚合每行内各自紧密邻接的小片段，以免同一单元格内部的空格把 1 列误拆成 2 列。
    let owned: Vec<LayoutBox> = seg_boxes.iter().map(|&b| b.clone()).collect();
    let mut row_segments: Vec<(usize, MergedSegment)> = Vec::new();
    for r in 0..rows_count {
        let r_top = row_edges[r];
        let r_bot = row_edges[r + 1];
        let row_indices: Vec<usize> = owned
            .iter()
            .enumerate()
            .filter(|(_, b)| {
                let cy = b.center_y();
                cy >= r_top - 2.0 && cy <= r_bot + 2.0
            })
            .map(|(i, _)| i)
            .collect();
        if row_indices.is_empty() {
            continue;
        }
        let sub_rows = cluster_visual_rows(&row_indices, &owned, metrics);
        for sub_row in sub_rows {
            for seg in merge_row_segments(&sub_row, &owned, metrics, true) {
                row_segments.push((r, seg));
            }
        }
    }

    if row_segments.len() < 4 {
        return Vec::new();
    }

    let shrink = 0.15 * metrics.line_height;
    let projected: Vec<(f64, f64)> = row_segments
        .iter()
        .map(|(_, seg)| {
            let inset = shrink.min(seg.width() * 0.15);
            let s = seg.left + inset;
            let e = (seg.right - inset).max(s + 1.0);
            (s, e)
        })
        .collect();
    let track_tol = (metrics.line_height * 0.45).max(4.0);
    let mut tracks = cluster_x_tracks(projected, track_tol);

    let cols = tracks.len();
    if cols < 2 {
        return Vec::new();
    }

    let mut track_row_sets: Vec<HashSet<usize>> = vec![HashSet::new(); cols];
    let mut row_col_segs: BTreeMap<(usize, usize), Vec<&MergedSegment>> = BTreeMap::new();
    let mut raw_bounds: Vec<(f64, f64)> = vec![(f64::INFINITY, f64::NEG_INFINITY); cols];

    for (r, seg) in &row_segments {
        let Some(c) = assign_column_track(seg, &tracks) else {
            return Vec::new();
        };
        track_row_sets[c].insert(*r);
        row_col_segs.entry((*r, c)).or_default().push(seg);
        raw_bounds[c].0 = raw_bounds[c].0.min(seg.left);
        raw_bounds[c].1 = raw_bounds[c].1.max(seg.right);
    }

    if track_row_sets.iter().any(|rows| rows.len() < 2) {
        return Vec::new();
    }

    // 检查各逻辑行内列间真实间距与坐标对齐。
    let mut col_gaps = Vec::new();
    let mut last_by_row: BTreeMap<usize, f64> = BTreeMap::new();
    for ((r, _c), segs) in row_col_segs {
        let l = segs.iter().map(|s| s.left).fold(f64::INFINITY, f64::min);
        let right = segs
            .iter()
            .map(|s| s.right)
            .fold(f64::NEG_INFINITY, f64::max);
        if let Some(prev_r) = last_by_row.insert(r, right) {
            col_gaps.push((l - prev_r).max(0.0));
        }
        tracks[_c].lefts.push(l);
        tracks[_c].centers.push((l + right) * 0.5);
        tracks[_c].rights.push(right);
    }
    if col_gaps.is_empty() {
        return Vec::new();
    }
    let min_gap = if cols >= 3 {
        (0.90 * metrics.line_height).max(11.0)
    } else {
        (1.15 * metrics.line_height).max(14.0)
    };
    if median_f64(&mut col_gaps) < min_gap {
        return Vec::new();
    }

    let align_tol = (metrics.line_height * 1.15).max(16.0);
    for t in &tracks {
        if t.lefts.len() >= 2
            && !is_axis_aligned(&t.lefts, align_tol)
            && !is_axis_aligned(&t.centers, align_tol)
            && !is_axis_aligned(&t.rights, align_tol)
        {
            return Vec::new();
        }
    }

    if cols == 2 && rows_count == 2 {
        let col_widths: Vec<Vec<f64>> = tracks
            .iter()
            .map(|t| {
                t.lefts
                    .iter()
                    .zip(t.rights.iter())
                    .map(|(&l, &r)| (r - l).max(1.0))
                    .collect()
            })
            .collect();
        let row_vecs: Vec<Vec<MergedSegment>> =
            row_segments.iter().map(|(_, s)| vec![s.clone()]).collect();
        let row_gap = (row_edges[1] - row_edges[0]).max(0.0);
        if is_two_column_prose(&row_vecs, &col_widths, row_gap, metrics) {
            return Vec::new();
        }
    }

    let mut cuts = Vec::with_capacity(cols - 1);
    for pair in raw_bounds.windows(2) {
        cuts.push((pair[0].1 + pair[1].0) * 0.5);
    }
    cuts
}

fn find_cross_column_banner_band(
    row_edges: &[f64],
    col_edges: &[f64],
    region_boxes: &[&LayoutBox],
) -> Option<usize> {
    if row_edges.len() < 5 || col_edges.len() < 3 {
        return None;
    }
    let mut col_multi_count = 0usize;
    let mut banner = None;
    for r in 0..row_edges.len() - 1 {
        let r_top = row_edges[r];
        let r_bot = row_edges[r + 1];
        let row_boxes: Vec<&&LayoutBox> = region_boxes
            .iter()
            .filter(|b| {
                let cy = b.center_y();
                cy >= r_top - 2.0 && cy <= r_bot + 2.0
            })
            .collect();
        if row_boxes.len() == 1 {
            let b = row_boxes[0];
            let touched_cols = col_edges
                .windows(2)
                .filter(|col| b.right.min(col[1]) - b.left.max(col[0]) >= 12.0)
                .count();
            if touched_cols >= 2 && r > 0 && r + 2 < row_edges.len() {
                banner = Some(r);
            }
        } else if row_boxes.len() >= 2 {
            col_multi_count += 1;
        }
    }
    (col_multi_count >= 2).then_some(banner).flatten()
}

fn subdivide_tall_bands_without_rules(
    row_edges: &[f64],
    col_edges: &[f64],
    region_boxes: &[&LayoutBox],
    metrics: Metrics,
) -> Vec<f64> {
    let cols = col_edges.len().saturating_sub(1);
    if cols < 2 {
        return row_edges.to_vec();
    }

    let mut out = vec![row_edges[0]];
    for band in row_edges.windows(2) {
        let b_top = band[0];
        let b_bot = band[1];
        let band_boxes: Vec<LayoutBox> = region_boxes
            .iter()
            .filter(|b| {
                let cy = b.center_y();
                cy >= b_top - 2.0 && cy <= b_bot + 2.0
            })
            .map(|&b| b.clone())
            .collect();
        if (b_bot - b_top) > 2.2 * metrics.line_height && band_boxes.len() >= 4 {
            let sub_cuts = detect_internal_row_cuts(&band_boxes, col_edges, metrics);
            for cut in sub_cuts {
                if cut > *out.last().unwrap() + 0.6 * metrics.line_height
                    && cut < b_bot - 0.6 * metrics.line_height
                {
                    out.push(cut);
                }
            }
        }
        out.push(b_bot);
    }
    out
}

fn detect_internal_row_cuts(
    band_boxes: &[LayoutBox],
    col_edges: &[f64],
    metrics: Metrics,
) -> Vec<f64> {
    let cols = col_edges.len().saturating_sub(1);
    let indices: Vec<usize> = (0..band_boxes.len()).collect();
    let v_rows = cluster_visual_rows(&indices, band_boxes, metrics);
    if v_rows.len() < 2 {
        return Vec::new();
    }

    // 映射到已知列：只有存在 ≥2 个真正不可折叠的多列表行时（如无内部横线的学术三线表表体），才切分内部行带。
    let mut row_cols: Vec<Vec<Option<String>>> = Vec::with_capacity(v_rows.len());
    let mut row_spans: Vec<(f64, f64)> = Vec::with_capacity(v_rows.len());
    for row in &v_rows {
        let mut cells: Vec<Vec<&LayoutBox>> = vec![Vec::new(); cols];
        let mut r_top = f64::INFINITY;
        let mut r_bot = f64::NEG_INFINITY;
        for &idx in row {
            let b = &band_boxes[idx];
            r_top = r_top.min(b.top);
            r_bot = r_bot.max(b.bottom);
            let col = locate_band(b.center_x(), col_edges);
            cells[col].push(b);
        }
        let mut cell_texts = vec![None; cols];
        for (c, mut list) in cells.into_iter().enumerate() {
            if list.is_empty() {
                continue;
            }
            list.sort_by(|a, b| a.left.total_cmp(&b.left));
            let mut text = list[0].text.trim().to_string();
            let mut quote_open = count_straight_double_quotes(&text) % 2 == 1;
            let mut right = list[0].right;
            for item in list.iter().skip(1) {
                let dx = (item.left - right).max(0.0);
                join_inline_text(
                    &mut text,
                    item.text.trim(),
                    dx,
                    metrics.line_height,
                    &mut quote_open,
                );
                right = right.max(item.right);
            }
            if !text.is_empty() {
                cell_texts[c] = Some(text);
            }
        }
        row_cols.push(cell_texts);
        row_spans.push((r_top, r_bot));
    }

    let mut cuts = Vec::new();
    let mut logical_rows: Vec<(Vec<bool>, f64)> = Vec::new();
    for (idx, cells) in row_cols.iter().enumerate() {
        let populated_flags: Vec<bool> = cells.iter().map(Option::is_some).collect();
        let populated_count = populated_flags.iter().filter(|&&v| v).count();
        let gap = if idx > 0 {
            (row_spans[idx].0 - row_spans[idx - 1].1).max(0.0)
        } else {
            999.0
        };

        let fold = if let Some((prev_flags, _)) = logical_rows.last() {
            let prev_count = prev_flags.iter().filter(|&&v| v).count();
            let all_fit_existing = populated_flags
                .iter()
                .enumerate()
                .all(|(c, &has)| !has || prev_flags[c]);
            let prev_has_empty = prev_flags.iter().any(|&v| !v);
            let fills_empty = populated_flags
                .iter()
                .enumerate()
                .any(|(c, &has)| has && !prev_flags[c]);
            let continues_existing = populated_flags
                .iter()
                .enumerate()
                .any(|(c, &has)| has && prev_flags[c]);

            !(idx == 1 && populated_count == cols && prev_count == cols)
                && ((prev_has_empty
                    && fills_empty
                    && continues_existing
                    && gap <= 0.65 * metrics.line_height)
                    || (populated_count < cols
                        && all_fit_existing
                        && gap <= 0.72 * metrics.line_height)
                    || (!prev_flags[0] && populated_flags[0] && gap <= 0.60 * metrics.line_height))
        } else {
            false
        };

        if fold {
            let (prev_flags, prev_bot) = logical_rows.last_mut().unwrap();
            for (c, &has) in populated_flags.iter().enumerate() {
                prev_flags[c] |= has;
            }
            *prev_bot = prev_bot.max(row_spans[idx].1);
        } else {
            if let Some((_, prev_bot)) = logical_rows.last() {
                cuts.push((*prev_bot + row_spans[idx].0) * 0.5);
            }
            logical_rows.push((populated_flags, row_spans[idx].1));
        }
    }

    let multi_logical = logical_rows
        .iter()
        .filter(|(flags, _)| flags.iter().filter(|&&v| v).count() >= 2)
        .count();
    if multi_logical >= 2 {
        cuts
    } else {
        Vec::new()
    }
}

fn trim_empty_grid_margins(
    mut rows: Vec<f64>,
    mut cols: Vec<f64>,
    region_boxes: &[&LayoutBox],
) -> (Vec<f64>, Vec<f64>) {
    let row_pop_count = |r0: f64, r1: f64, c_edges: &[f64]| -> (usize, Vec<&&LayoutBox>) {
        let r_boxes: Vec<&&LayoutBox> = region_boxes
            .iter()
            .filter(|b| {
                let cy = b.center_y();
                cy >= r0 - 2.0 && cy <= r1 + 2.0
            })
            .collect();
        let mut touched_cols = HashSet::new();
        for b in &r_boxes {
            touched_cols.insert(locate_band(b.center_x(), c_edges));
        }
        (touched_cols.len(), r_boxes)
    };

    // 裁掉顶部纯装饰空行或单框卡标题行。
    while rows.len() > 3 {
        let (pop, _) = row_pop_count(rows[0], rows[1], &cols);
        if pop == 0 || (pop == 1 && cols.len() >= 4) {
            rows.remove(0);
        } else {
            break;
        }
    }
    // 裁掉底部纯装饰空行或横跨两列以上的全宽注脚。
    while rows.len() > 3 {
        let n = rows.len();
        let (pop, r_boxes) = row_pop_count(rows[n - 2], rows[n - 1], &cols);
        let spans_multiple_cols = r_boxes.len() == 1 && cols.len() >= 3 && {
            let b = r_boxes[0];
            cols.windows(2)
                .filter(|col| b.right.min(col[1]) - b.left.max(col[0]) >= 12.0)
                .count()
                >= 2
        };
        if pop == 0 || spans_multiple_cols {
            rows.pop();
        } else {
            break;
        }
    }

    // 裁掉首尾全空装饰窄列（例如表格最左侧图标栏没有识别出文字框时）。
    while cols.len() > 3 {
        let first_pop = region_boxes.iter().any(|b| {
            let cy = b.center_y();
            let cx = b.center_x();
            cy >= rows[0] - 2.0
                && cy <= *rows.last().unwrap() + 2.0
                && cx >= cols[0] - 2.0
                && cx <= cols[1] + 2.0
        });
        if !first_pop {
            cols.remove(0);
        } else {
            break;
        }
    }
    while cols.len() > 3 {
        let n = cols.len();
        let last_pop = region_boxes.iter().any(|b| {
            let cy = b.center_y();
            let cx = b.center_x();
            cy >= rows[0] - 2.0
                && cy <= *rows.last().unwrap() + 2.0
                && cx >= cols[n - 2] - 2.0
                && cx <= cols[n - 1] + 2.0
        });
        if !last_pop {
            cols.pop();
        } else {
            break;
        }
    }

    (rows, cols)
}

fn validate_grid_population(
    row_edges: &[f64],
    col_edges: &[f64],
    region_boxes: &[&LayoutBox],
) -> bool {
    let rows = row_edges.len().saturating_sub(1);
    let cols = col_edges.len().saturating_sub(1);
    if rows < 2 || cols < 2 {
        return false;
    }

    let mut row_cols: Vec<HashSet<usize>> = vec![HashSet::new(); rows];
    let mut col_rows: Vec<HashSet<usize>> = vec![HashSet::new(); cols];
    for b in region_boxes {
        let cy = b.center_y();
        let cx = b.center_x();
        if cy < row_edges[0] - 4.0
            || cy > *row_edges.last().unwrap() + 4.0
            || cx < col_edges[0] - 4.0
            || cx > *col_edges.last().unwrap() + 4.0
        {
            continue;
        }
        let r = locate_band(cy, row_edges);
        let c = locate_band(cx, col_edges);
        row_cols[r].insert(c);
        col_rows[c].insert(r);
    }

    let multi_rows = row_cols.iter().filter(|set| set.len() >= 2).count();
    if multi_rows < 2 {
        return false;
    }
    // 至少有 2 列各自覆盖 >= 2 个逻辑行，防止把跨栏标题硬拆成多列。
    col_rows.iter().filter(|s| s.len() >= 2).count() >= 2
}

fn build_table_block_from_grid(
    grid: &VisualTableGrid,
    claimed_indices: &[usize],
    boxes: &[LayoutBox],
    metrics: Metrics,
) -> Option<FormattedBlock> {
    if claimed_indices.is_empty() || grid.row_count() < 2 || grid.col_count() < 2 {
        return None;
    }
    let rows = grid.row_count();
    let cols = grid.col_count();

    let mut cell_indices: Vec<Vec<Vec<usize>>> = vec![vec![Vec::new(); cols]; rows];
    for &idx in claimed_indices {
        let b = &boxes[idx];
        let (r, c) = grid
            .locate_cell(b.center_x(), b.center_y())
            .unwrap_or_else(|| {
                (
                    locate_band(b.center_y(), &grid.row_edges),
                    locate_band(b.center_x(), &grid.col_edges),
                )
            });
        cell_indices[r][c].push(idx);
    }

    let mut cell_texts = vec![vec![String::new(); cols]; rows];
    let mut box_ids = Vec::with_capacity(claimed_indices.len());
    let mut seen_ids = HashSet::with_capacity(claimed_indices.len());

    for r in 0..rows {
        for c in 0..cols {
            let ids = &cell_indices[r][c];
            if ids.is_empty() {
                continue;
            }
            let (text, ordered) = assemble_cell_boxes(ids, boxes, metrics);
            for id in ordered {
                if seen_ids.insert(id) {
                    box_ids.push(id);
                }
            }
            cell_texts[r][c] = text;
        }
    }

    // 若整表某末行纯空，裁掉以免生成空 Markdown 行（box_ids 已全部收集）。
    let non_empty_rows: Vec<Vec<String>> = cell_texts
        .into_iter()
        .filter(|row| row.iter().any(|cell| !cell.trim().is_empty()))
        .collect();
    if non_empty_rows.len() < 2 {
        return None;
    }

    let multi_rows = non_empty_rows
        .iter()
        .filter(|row| row.iter().filter(|cell| !cell.trim().is_empty()).count() >= 2)
        .count();
    if multi_rows < 2 {
        return None;
    }

    render_markdown_table_block(&non_empty_rows, box_ids)
}

fn build_subtable_block_from_grid(
    grid: &VisualTableGrid,
    claimed_indices: &[usize],
    boxes: &[LayoutBox],
    metrics: Metrics,
) -> Option<FormattedBlock> {
    if claimed_indices.is_empty() {
        return None;
    }
    let mut hit_rows = BTreeSet::new();
    let mut hit_cols = BTreeSet::new();
    let mut cell_map: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();

    for &idx in claimed_indices {
        let b = &boxes[idx];
        let (r, c) = grid
            .locate_cell(b.center_x(), b.center_y())
            .unwrap_or_else(|| {
                (
                    locate_band(b.center_y(), &grid.row_edges),
                    locate_band(b.center_x(), &grid.col_edges),
                )
            });
        hit_rows.insert(r);
        hit_cols.insert(c);
        cell_map.entry((r, c)).or_default().push(idx);
    }

    if hit_rows.len() < 2 || hit_cols.len() < 2 {
        return None;
    }

    let active_rows: Vec<usize> = hit_rows.into_iter().collect();
    let active_cols: Vec<usize> = hit_cols.into_iter().collect();
    let mut cell_texts = vec![vec![String::new(); active_cols.len()]; active_rows.len()];
    let mut box_ids = Vec::with_capacity(claimed_indices.len());
    let mut seen_ids = HashSet::with_capacity(claimed_indices.len());

    for (ri, &r) in active_rows.iter().enumerate() {
        for (ci, &c) in active_cols.iter().enumerate() {
            if let Some(ids) = cell_map.get(&(r, c)) {
                let (text, ordered) = assemble_cell_boxes(ids, boxes, metrics);
                for id in ordered {
                    if seen_ids.insert(id) {
                        box_ids.push(id);
                    }
                }
                cell_texts[ri][ci] = text;
            }
        }
    }

    render_markdown_table_block(&cell_texts, box_ids)
}

fn render_markdown_table_block(rows: &[Vec<String>], box_ids: Vec<u32>) -> Option<FormattedBlock> {
    let row_count = rows.len();
    let col_count = rows.first().map_or(0, Vec::len);
    if row_count < 2 || col_count < 2 {
        return None;
    }
    let mut md_lines = Vec::with_capacity(row_count + 1);
    md_lines.push(format_md_row(&rows[0]));
    md_lines.push(format!("|{}|", vec![" --- "; col_count].join("|")));
    for row in rows.iter().skip(1) {
        md_lines.push(format_md_row(row));
    }
    Some(FormattedBlock {
        box_ids,
        text: md_lines.join("\n"),
        table_tsv: Some(format_tsv_rows(rows)),
        format: DetectedFormat::MarkdownTable {
            rows: row_count,
            cols: col_count,
        },
    })
}

fn selection_spans_subtable(grid: &VisualTableGrid, boxes: &[LayoutBox]) -> bool {
    let mut hit_rows = HashSet::new();
    let mut hit_cols = HashSet::new();
    for b in boxes {
        if let Some((r, c)) = grid.locate_cell(b.center_x(), b.center_y()) {
            hit_rows.insert(r);
            hit_cols.insert(c);
        }
    }
    hit_rows.len() >= 2 && hit_cols.len() >= 2
}

/// 组装单个单元格内部的视觉子行与跨行续写，过滤右侧游离图标噪声并严格保留所有 `box.id`。
fn assemble_cell_boxes(
    indices: &[usize],
    boxes: &[LayoutBox],
    metrics: Metrics,
) -> (String, Vec<u32>) {
    let v_rows = cluster_visual_rows(indices, boxes, metrics);
    let mut ordered_ids = Vec::with_capacity(indices.len());
    let mut assembled = String::new();

    for v_row in v_rows {
        let row_segments = merge_row_segments(&v_row, boxes, metrics, false);
        let mut row_text = String::new();
        let mut quote_open = false;
        let mut prev_right: Option<f64> = None;

        for (seg_idx, seg) in row_segments.iter().enumerate() {
            for &bi in &seg.box_indices {
                ordered_ids.push(boxes[bi].id);
            }
            if seg_idx > 0
                && prev_right.is_some_and(|pr| {
                    is_trailing_icon_noise(seg, seg.left - pr, metrics.line_height)
                })
            {
                continue;
            }
            let cleaned = seg.text.trim();
            if cleaned.is_empty() {
                continue;
            }
            if row_text.is_empty() {
                row_text.push_str(cleaned);
                quote_open = count_straight_double_quotes(&row_text) % 2 == 1;
            } else {
                let dx = prev_right.map_or(0.0, |pr| (seg.left - pr).max(0.0));
                join_inline_text(
                    &mut row_text,
                    cleaned,
                    dx,
                    metrics.line_height,
                    &mut quote_open,
                );
            }
            prev_right = Some(prev_right.map_or(seg.right, |pr| pr.max(seg.right)));
        }

        if !row_text.is_empty() {
            if assembled.is_empty() {
                assembled.push_str(&row_text);
            } else {
                join_wrapped_prose(&mut assembled, &row_text);
            }
        }
    }

    (assembled, ordered_ids)
}

fn is_trailing_icon_noise(seg: &MergedSegment, gap: f64, line_height: f64) -> bool {
    let trimmed = seg.text.trim();
    if trimmed.is_empty() || gap < 2.2 * line_height || seg.width() > 2.0 * line_height {
        return false;
    }
    trimmed.chars().count() <= 3
        && !trimmed
            .chars()
            .any(|c| c.is_alphanumeric() || is_cjk_char(c))
}

fn locate_band(coord: f64, edges: &[f64]) -> usize {
    debug_assert!(edges.len() >= 2);
    let bands = edges.len() - 1;
    for i in 0..bands {
        if coord <= edges[i + 1] {
            return i;
        }
    }
    bands - 1
}

fn quantile_spread(values: &mut [u8]) -> u8 {
    if values.len() < 5 {
        return 0;
    }
    values.sort_unstable();
    let p20 = values[values.len() / 5];
    let p80 = values[(values.len() * 4) / 5];
    p80.saturating_sub(p20)
}

fn interval_iou(a0: f64, a1: f64, b0: f64, b1: f64) -> f64 {
    let ov = (a1.min(b1) - a0.max(b0)).max(0.0);
    let un = (a1.max(b1) - a0.min(b0)).max(1.0);
    ov / un
}

fn median_rule_x0(group: &[HorizontalRule]) -> f64 {
    let mut xs: Vec<f64> = group.iter().map(|r| r.x0).collect();
    median_f64(&mut xs)
}

fn median_rule_x1(group: &[HorizontalRule]) -> f64 {
    let mut xs: Vec<f64> = group.iter().map(|r| r.x1).collect();
    median_f64(&mut xs)
}

fn dedup_overlapping_grids(grids: Vec<VisualTableGrid>) -> Vec<VisualTableGrid> {
    let mut kept: Vec<VisualTableGrid> = Vec::with_capacity(grids.len());
    for g in grids {
        let g_area = (g.bounds[2] - g.bounds[0]).max(1.0) * (g.bounds[3] - g.bounds[1]).max(1.0);
        let overlaps = kept.iter().position(|existing| {
            let ov_x = (g.bounds[2].min(existing.bounds[2]) - g.bounds[0].max(existing.bounds[0]))
                .max(0.0);
            let ov_y = (g.bounds[3].min(existing.bounds[3]) - g.bounds[1].max(existing.bounds[1]))
                .max(0.0);
            let ov = ov_x * ov_y;
            let e_area = (existing.bounds[2] - existing.bounds[0]).max(1.0)
                * (existing.bounds[3] - existing.bounds[1]).max(1.0);
            ov >= 0.4 * g_area.min(e_area)
        });
        if let Some(pos) = overlaps {
            let existing = &kept[pos];
            let existing_score = existing.row_count() * existing.col_count();
            let g_score = g.row_count() * g.col_count();
            if g_score > existing_score {
                kept[pos] = g;
            }
        } else {
            kept.push(g);
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout_rules::format_selection;
    use image::Rgba;

    fn bx(id: u32, text: &str, left: f64, top: f64, width: f64, height: f64) -> LayoutBox {
        LayoutBox {
            id,
            text: text.into(),
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }

    fn fill_rect(img: &mut RgbaImage, x0: u32, y0: u32, x1: u32, y1: u32, color: Rgba<u8>) {
        let (w, h) = img.dimensions();
        for y in y0.min(h)..y1.min(h) {
            for x in x0.min(w)..x1.min(w) {
                img.put_pixel(x, y, color);
            }
        }
    }

    fn draw_h_line(img: &mut RgbaImage, y: u32, x0: u32, x1: u32, color: Rgba<u8>) {
        fill_rect(img, x0, y, x1 + 1, y + 1, color);
    }

    fn draw_v_line(img: &mut RgbaImage, x: u32, y0: u32, y1: u32, color: Rgba<u8>) {
        fill_rect(img, x, y0, x + 1, y1 + 1, color);
    }

    fn assert_box_id_bijection(blocks: &[FormattedBlock], expected_count: usize) {
        let mut seen = HashSet::new();
        for block in blocks {
            for &id in &block.box_ids {
                assert!(seen.insert(id), "重复出现 box_id {id}");
            }
        }
        assert_eq!(seen.len(), expected_count, "存在遗漏或多余的 box_id");
    }

    #[test]
    fn dark_bordered_4x4_table_handles_centered_wraps_margin_trim_and_icon_noise() {
        let mut img = RgbaImage::from_pixel(640, 420, Rgba([18, 20, 26, 255]));
        // 外框卡边（表外空隙）与内部表区 [24..604, 60..360]
        draw_h_line(&mut img, 20, 24, 604, Rgba([44, 48, 58, 255]));
        // 表头亮色底条 y=60..90
        fill_rect(&mut img, 24, 60, 604, 90, Rgba([38, 42, 52, 255]));
        // 表行内部背景
        fill_rect(&mut img, 24, 90, 604, 360, Rgba([20, 22, 28, 255]));
        // 横分隔线：Row1 bottom=162, Row2 bottom=270, Row3 bottom=360
        for &y in &[162u32, 270, 360] {
            draw_h_line(&mut img, y, 24, 604, Rgba([52, 58, 68, 255]));
        }
        // 竖分隔线：Col0|Col1=145, Col1|Col2=325, Col2|Col3=395
        for &x in &[145u32, 325, 395] {
            draw_v_line(&mut img, x, 60, 360, Rgba([52, 58, 68, 255]));
        }

        let boxes = vec![
            bx(0, "本地仓库状态", 30.0, 28.0, 96.0, 16.0),
            bx(1, "仓库", 34.0, 67.0, 34.0, 16.0),
            bx(2, "当前分支", 155.0, 67.0, 56.0, 16.0),
            bx(3, "最新提交", 332.0, 67.0, 56.0, 16.0),
            bx(4, "说明", 405.0, 67.0, 32.0, 16.0),
            bx(5, "…", 580.0, 67.0, 12.0, 16.0),
            // Row 1
            bx(
                6,
                "将原有 19 项 WIP 修改归档至本地分支",
                405.0,
                98.0,
                180.0,
                16.0,
            ),
            bx(7, "stabilization", 34.0, 118.0, 76.0, 16.0),
            bx(8, "feat/x5-native-cuda-rms", 155.0, 118.0, 146.0, 16.0),
            bx(9, "362890f", 332.0, 118.0, 48.0, 16.0),
            bx(
                10,
                "archive/wip-abi3-multiprofile",
                405.0,
                118.0,
                165.0,
                16.0,
            ),
            bx(
                11,
                "(498b63e)，主检查分支恢复干净",
                405.0,
                138.0,
                158.0,
                16.0,
            ),
            // Row 2
            bx(
                12,
                "纯 CPU 构建与 CTest 通过; 补充 120",
                405.0,
                170.0,
                170.0,
                16.0,
            ),
            bx(13, "fps batch2 导出 docstring", 405.0, 190.0, 146.0, 16.0),
            bx(14, "rscalib", 34.0, 210.0, 48.0, 16.0),
            bx(15, "feat/rs-td-cpu-gpu-unified", 155.0, 210.0, 156.0, 16.0),
            bx(16, "863ebf9", 332.0, 210.0, 48.0, 16.0),
            bx(
                17,
                "(export_diagnostic_frames.py) 与",
                405.0,
                210.0,
                170.0,
                16.0,
            ),
            bx(18, "1600 Hz IMU 配置", 405.0, 230.0, 110.0, 16.0),
            bx(19, "(imu_rdkx5_1600hz.yaml)", 405.0, 250.0, 138.0, 16.0),
            // Row 3
            bx(
                20,
                "基线提交 2554c6c 上完成 ABI v4 /",
                405.0,
                278.0,
                166.0,
                16.0,
            ),
            bx(21, "motioncal-studio", 34.0, 298.0, 96.0, 16.0),
            bx(22, "feat/cli-eis331-1600hz-", 155.0, 298.0, 136.0, 16.0),
            bx(23, "c4cbcbd", 332.0, 298.0, 48.0, 16.0),
            bx(
                24,
                "1600 Hz / rational8 / Stage 1 /",
                405.0,
                298.0,
                162.0,
                16.0,
            ),
            bx(25, "rational8", 155.0, 318.0, 56.0, 16.0),
            bx(
                26,
                "TD_native / 特征点抖动 / 独立 CLI 与",
                405.0,
                318.0,
                172.0,
                16.0,
            ),
            bx(27, "文档", 405.0, 338.0, 28.0, 16.0),
            // 表外脚注
            bx(28, "Updated just now", 30.0, 384.0, 120.0, 16.0),
        ];

        let grids = detect_visual_table_grids(&img, &boxes);
        assert_eq!(grids.len(), 1, "应检出 1 个视觉表格网格: {grids:#?}");
        assert_eq!(grids[0].row_count(), 4);
        assert_eq!(grids[0].col_count(), 4);

        let blocks = group_document_with_visual_grids(&boxes, &grids);
        assert_box_id_bijection(&blocks, boxes.len());
        assert_eq!(blocks.len(), 3, "{blocks:#?}");
        assert_eq!(blocks[0].text, "本地仓库状态");
        assert_eq!(
            blocks[1].format,
            DetectedFormat::MarkdownTable { rows: 4, cols: 4 }
        );
        assert!(blocks[1]
            .text
            .contains("| 仓库 | 当前分支 | 最新提交 | 说明 |"));
        assert!(!blocks[1].text.contains("说明…"));
        assert!(blocks[1]
            .text
            .contains("本地分支 archive/wip-abi3-multiprofile (498b63e)，主检查分支恢复干净"));
        assert!(blocks[1]
            .text
            .contains("| motioncal-studio | feat/cli-eis331-1600hz-rational8 | c4cbcbd |"));
        assert_eq!(blocks[2].text, "Updated just now");
    }

    #[test]
    fn light_horizontal_rules_only_table_infers_header_and_splits_columns() {
        // 浅色背景仅包含行间水平分隔线（无顶线、无底线、无任何竖线）
        let mut img = RgbaImage::from_pixel(520, 220, Rgba([255, 255, 255, 255]));
        draw_h_line(&mut img, 56, 20, 480, Rgba([208, 215, 222, 255]));
        draw_h_line(&mut img, 108, 20, 480, Rgba([208, 215, 222, 255]));

        let boxes = vec![
            bx(0, "Component", 28.0, 28.0, 82.0, 18.0),
            bx(1, "Backend", 210.0, 28.0, 68.0, 18.0),
            bx(2, "Status", 380.0, 28.0, 52.0, 18.0),
            bx(3, "Vision", 28.0, 74.0, 48.0, 18.0),
            bx(4, "PP-OCRv6", 210.0, 74.0, 76.0, 18.0),
            bx(5, "Ready", 380.0, 74.0, 46.0, 18.0),
            bx(6, "Translate", 28.0, 126.0, 70.0, 18.0),
            bx(7, "CTranslate2", 210.0, 126.0, 88.0, 18.0),
            bx(8, "Active", 380.0, 126.0, 48.0, 18.0),
        ];

        let grids = detect_visual_table_grids(&img, &boxes);
        assert_eq!(grids.len(), 1, "{grids:#?}");
        assert_eq!(grids[0].row_count(), 3);
        assert_eq!(grids[0].col_count(), 3);

        let blocks = group_document_with_visual_grids(&boxes, &grids);
        assert_box_id_bijection(&blocks, boxes.len());
        assert_eq!(blocks.len(), 1);
        assert_eq!(
            blocks[0].format,
            DetectedFormat::MarkdownTable { rows: 3, cols: 3 }
        );
        assert!(blocks[0]
            .text
            .contains("| Translate | CTranslate2 | Active |"));
    }

    #[test]
    fn zebra_striped_borderless_table_detects_step_row_bands() {
        let mut img = RgbaImage::from_pixel(520, 240, Rgba([255, 255, 255, 255]));
        fill_rect(&mut img, 20, 24, 490, 64, Rgba([236, 241, 248, 255]));
        fill_rect(&mut img, 20, 64, 490, 108, Rgba([255, 255, 255, 255]));
        fill_rect(&mut img, 20, 108, 490, 152, Rgba([244, 247, 251, 255]));
        fill_rect(&mut img, 20, 152, 490, 196, Rgba([255, 255, 255, 255]));

        let boxes = vec![
            bx(0, "Preset", 32.0, 36.0, 52.0, 16.0),
            bx(1, "Model", 200.0, 36.0, 48.0, 16.0),
            bx(2, "Latency", 370.0, 36.0, 58.0, 16.0),
            bx(3, "fast", 32.0, 78.0, 34.0, 16.0),
            bx(4, "gemma4", 200.0, 78.0, 64.0, 16.0),
            bx(5, "0.9s", 370.0, 78.0, 36.0, 16.0),
            bx(6, "pro", 32.0, 122.0, 28.0, 16.0),
            bx(7, "qwen", 200.0, 122.0, 44.0, 16.0),
            bx(8, "1.4s", 370.0, 122.0, 36.0, 16.0),
            bx(9, "deep", 32.0, 166.0, 40.0, 16.0),
            bx(10, "gemma4-deep", 200.0, 166.0, 96.0, 16.0),
            bx(11, "2.1s", 370.0, 166.0, 36.0, 16.0),
        ];

        let grids = detect_visual_table_grids(&img, &boxes);
        assert_eq!(grids.len(), 1, "斑马纹无框表应检出 step 行带: {grids:#?}");
        assert_eq!(grids[0].row_count(), 4);
        assert_eq!(grids[0].col_count(), 3);

        let blocks = group_document_with_visual_grids(&boxes, &grids);
        assert_box_id_bijection(&blocks, boxes.len());
        assert_eq!(
            blocks[0].format,
            DetectedFormat::MarkdownTable { rows: 4, cols: 3 }
        );
    }

    #[test]
    fn partial_vertical_rules_table_splits_missing_divider_column() {
        let mut img = RgbaImage::from_pixel(540, 200, Rgba([250, 251, 253, 255]));
        for &y in &[20u32, 62, 110, 158] {
            draw_h_line(&mut img, y, 20, 500, Rgba([200, 208, 218, 255]));
        }
        // 只画 Col0|Col1 一条竖线，刻意省略 Col1|Col2 竖线
        draw_v_line(&mut img, 150, 20, 158, Rgba([200, 208, 218, 255]));

        let boxes = vec![
            bx(0, "Key", 30.0, 34.0, 32.0, 16.0),
            bx(1, "Default", 170.0, 34.0, 56.0, 16.0),
            bx(2, "Scope", 350.0, 34.0, 48.0, 16.0),
            bx(3, "theme", 30.0, 78.0, 48.0, 16.0),
            bx(4, "system", 170.0, 78.0, 54.0, 16.0),
            bx(5, "global", 350.0, 78.0, 48.0, 16.0),
            bx(6, "language", 30.0, 126.0, 68.0, 16.0),
            bx(7, "en", 170.0, 126.0, 22.0, 16.0),
            bx(8, "ui", 350.0, 126.0, 18.0, 16.0),
        ];

        let grids = detect_visual_table_grids(&img, &boxes);
        assert_eq!(grids.len(), 1);
        assert_eq!(grids[0].col_count(), 3);
        let blocks = group_document_with_visual_grids(&boxes, &grids);
        assert_box_id_bijection(&blocks, boxes.len());
        assert_eq!(
            blocks[0].format,
            DetectedFormat::MarkdownTable { rows: 3, cols: 3 }
        );
    }

    #[test]
    fn booktabs_three_line_table_subdivides_body_rows() {
        let mut img = RgbaImage::from_pixel(500, 220, Rgba([255, 255, 255, 255]));
        draw_h_line(&mut img, 20, 24, 460, Rgba([60, 64, 72, 255]));
        draw_h_line(&mut img, 56, 24, 460, Rgba([60, 64, 72, 255]));
        draw_h_line(&mut img, 178, 24, 460, Rgba([60, 64, 72, 255]));

        let boxes = vec![
            bx(0, "Method", 32.0, 30.0, 58.0, 16.0),
            bx(1, "Precision", 200.0, 30.0, 68.0, 16.0),
            bx(2, "Recall", 350.0, 30.0, 48.0, 16.0),
            bx(3, "Baseline", 32.0, 68.0, 60.0, 16.0),
            bx(4, "0.81", 200.0, 68.0, 34.0, 16.0),
            bx(5, "0.79", 350.0, 68.0, 34.0, 16.0),
            bx(6, "Heuristic", 32.0, 108.0, 68.0, 16.0),
            bx(7, "0.88", 200.0, 108.0, 34.0, 16.0),
            bx(8, "0.84", 350.0, 108.0, 34.0, 16.0),
            bx(9, "VisualGrid", 32.0, 148.0, 74.0, 16.0),
            bx(10, "0.97", 200.0, 148.0, 34.0, 16.0),
            bx(11, "0.96", 350.0, 148.0, 34.0, 16.0),
        ];

        let grids = detect_visual_table_grids(&img, &boxes);
        assert_eq!(grids.len(), 1);
        assert_eq!(grids[0].row_count(), 4);
        assert_eq!(grids[0].col_count(), 3);
        let blocks = group_document_with_visual_grids(&boxes, &grids);
        assert_box_id_bijection(&blocks, boxes.len());
        assert_eq!(
            blocks[0].format,
            DetectedFormat::MarkdownTable { rows: 4, cols: 3 }
        );
    }

    #[test]
    fn marquee_selection_on_visual_grid_extracts_subtable_and_single_column_falls_back() {
        let grid = VisualTableGrid {
            bounds: [20.0, 20.0, 420.0, 170.0],
            row_edges: vec![20.0, 65.0, 115.0, 170.0],
            col_edges: vec![20.0, 150.0, 285.0, 420.0],
        };
        let boxes = vec![
            bx(0, "A", 30.0, 32.0, 20.0, 16.0),
            bx(1, "B", 160.0, 32.0, 20.0, 16.0),
            bx(2, "C", 295.0, 32.0, 20.0, 16.0),
            bx(3, "1", 30.0, 82.0, 20.0, 16.0),
            bx(4, "2", 160.0, 82.0, 20.0, 16.0),
            bx(5, "3", 295.0, 82.0, 20.0, 16.0),
            bx(6, "4", 30.0, 134.0, 20.0, 16.0),
            bx(7, "5", 160.0, 134.0, 20.0, 16.0),
            bx(8, "6", 295.0, 134.0, 20.0, 16.0),
        ];

        // 框选右下 2×2 子表
        let sub = format_selection_with_visual_grids(
            &[
                boxes[4].clone(),
                boxes[5].clone(),
                boxes[7].clone(),
                boxes[8].clone(),
            ],
            SelectionOrder::Spatial,
            std::slice::from_ref(&grid),
        );
        assert_eq!(
            sub.format,
            DetectedFormat::MarkdownTable { rows: 2, cols: 2 }
        );
        assert_eq!(sub.text, "| 2 | 3 |\n| --- | --- |\n| 5 | 6 |");

        // 仅选中单列时保持非表格文本语义（与无网格选中一致）
        let single_col_only = [boxes[0].clone(), boxes[3].clone(), boxes[6].clone()];
        let col_sel =
            format_selection_with_visual_grids(&single_col_only, SelectionOrder::Spatial, &[grid]);
        assert_eq!(
            col_sel.text,
            format_selection(&single_col_only, SelectionOrder::Spatial).text
        );
        assert!(!matches!(
            col_sel.format,
            DetectedFormat::MarkdownTable { .. }
        ));
    }
}
