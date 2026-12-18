//! OCR 版面布局与格式智能重建规则引擎。
//!
//! 统一服务于两条管线：
//! 1. 整图结构化 OCR（[`group_document`]）：对初始检测框做像素抖动容错行聚类、同类拆框合并、
//!    分栏切分、表格切片、段落续行合并及列表/代码块/键值对识别，避免侧栏全是碎片。
//! 2. 识字窗多选组装（[`format_selection`]）：支持拉框/全选的「空间顺序（从左到右、从上到下）」
//!    及 `Ctrl+点击` 累加的「点击先后顺序」，自动识别并输出 Markdown 表格、连续段落、列表、
//!    代码块或键值对。

use std::cmp::Ordering;

/// 用于版面聚类与文本重建的最小文本框几何描述。
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutBox {
    pub id: u32,
    pub text: String,
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl LayoutBox {
    /// 从四点多边形构造轴对齐包围盒，并自动修正退化尺寸与倒置坐标。
    pub fn from_quad(id: u32, text: impl Into<String>, quad: &[[f64; 2]]) -> Self {
        let Some(&first) = quad.first() else {
            return Self {
                id,
                text: text.into(),
                left: 0.0,
                top: 0.0,
                right: 1.0,
                bottom: 1.0,
            };
        };
        let mut left = first[0];
        let mut top = first[1];
        let mut right = first[0];
        let mut bottom = first[1];
        for &[x, y] in quad.iter().skip(1) {
            left = left.min(x);
            top = top.min(y);
            right = right.max(x);
            bottom = bottom.max(y);
        }
        Self {
            id,
            text: text.into(),
            left,
            top,
            right: right.max(left + 1.0),
            bottom: bottom.max(top + 1.0),
        }
    }

    #[inline]
    pub fn width(&self) -> f64 {
        (self.right - self.left).max(1.0)
    }

    #[inline]
    pub fn height(&self) -> f64 {
        (self.bottom - self.top).max(1.0)
    }

    #[inline]
    pub fn center_x(&self) -> f64 {
        (self.left + self.right) * 0.5
    }

    #[inline]
    pub fn center_y(&self) -> f64 {
        (self.top + self.bottom) * 0.5
    }
}

/// 多选框文本的排序模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SelectionOrder {
    /// 空间顺序：忽略微小像素抖动，按视觉行从上到下、行内从左到右排列并自动识别版面格式。
    #[default]
    Spatial,
    /// 点击先后顺序：严格保留用户 `Ctrl+点击` 顺序，同时对紧邻点击做智能合并。
    ClickOrder,
}

/// 识别到的版面结构与渲染格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DetectedFormat {
    SingleLine,
    Paragraph,
    MultiParagraph,
    MarkdownTable { rows: usize, cols: usize },
    List,
    CodeBlock,
    KeyValue,
    ClickSequence,
}

/// 整图排版或选区切分后的单个语义块。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormattedBlock {
    pub box_ids: Vec<u32>,
    pub text: String,
    pub table_tsv: Option<String>,
    pub format: DetectedFormat,
}

/// 识别到的表格列/行像素网格边界与已有内容分布，供空白格补识探测复用。
#[derive(Debug, Clone, PartialEq)]
pub struct TableGrid {
    pub col_tracks: Vec<(f64, f64)>,
    pub row_bands: Vec<(f64, f64)>,
    pub populated: Vec<Vec<bool>>,
}

/// 对一组选中框执行排序与格式重建后的完整结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormattedSelection {
    pub ordered_ids: Vec<u32>,
    pub text: String,
    pub table_tsv: Option<String>,
    pub format: DetectedFormat,
    pub blocks: Vec<FormattedBlock>,
}

/// 规则阈值的像素缩放基准，集中管理所有容错距离以便对比水平/垂直间距。
#[derive(Debug, Clone, Copy)]
pub(crate) struct Metrics {
    pub(crate) line_height: f64,
    pub(crate) y_jitter: f64,
    pub(crate) x_jitter: f64,
    pub(crate) row_cy_tol: f64,
}

impl Metrics {
    pub(crate) fn from_boxes(boxes: &[LayoutBox]) -> Self {
        let mut heights: Vec<f64> = boxes.iter().map(LayoutBox::height).collect();
        let raw_h = if heights.is_empty() {
            16.0
        } else {
            median_f64(&mut heights)
        };
        let line_height = raw_h.max(8.0);
        Self {
            line_height,
            y_jitter: (0.18 * line_height).clamp(3.0, 8.0),
            x_jitter: (0.20 * line_height).clamp(3.0, 8.0),
            row_cy_tol: (0.45 * line_height).max(4.0),
        }
    }
}

/// 对整张图片识别出的全部框做版面分块与文本格式重建。
pub fn group_document(boxes: &[LayoutBox]) -> Vec<FormattedBlock> {
    if boxes.is_empty() {
        return Vec::new();
    }
    let metrics = Metrics::from_boxes(boxes);
    let indices: Vec<usize> = (0..boxes.len()).collect();
    let mut blocks = Vec::new();
    partition_spatial(&indices, boxes, metrics, &mut blocks);
    blocks
}

/// 对用户选中的框（拖拉框选 / `Ctrl+点击` / 段落多选）排序并重建规范文本与格式标签。
pub fn format_selection(boxes: &[LayoutBox], order: SelectionOrder) -> FormattedSelection {
    if boxes.is_empty() {
        return FormattedSelection {
            ordered_ids: Vec::new(),
            text: String::new(),
            table_tsv: None,
            format: DetectedFormat::Paragraph,
            blocks: Vec::new(),
        };
    }
    if boxes.len() == 1 {
        let b = &boxes[0];
        let text = b.text.trim().to_string();
        let block = FormattedBlock {
            box_ids: vec![b.id],
            text: text.clone(),
            table_tsv: None,
            format: DetectedFormat::SingleLine,
        };
        return FormattedSelection {
            ordered_ids: vec![b.id],
            text,
            table_tsv: None,
            format: DetectedFormat::SingleLine,
            blocks: vec![block],
        };
    }

    match order {
        SelectionOrder::Spatial => {
            let blocks = group_document(boxes);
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
        SelectionOrder::ClickOrder => format_click_sequence(boxes),
    }
}

/// 从整图结构化文本框中提取首个表格的行列像素轨道与占位矩阵，供空白格补识使用。
pub fn extract_table_grid(boxes: &[LayoutBox]) -> Option<TableGrid> {
    if boxes.len() < 2 {
        return None;
    }
    let metrics = Metrics::from_boxes(boxes);
    let indices: Vec<usize> = (0..boxes.len()).collect();
    let rows = cluster_visual_rows(&indices, boxes, metrics);
    if rows.len() < 2 {
        return None;
    }
    for start in 0..rows.len() {
        if rows[start].len() < 2 {
            continue;
        }
        for end in (start + 2..=rows.len()).rev() {
            if let Some((_, grid)) = detect_table_layout(&rows[start..end], boxes, metrics) {
                return Some(grid);
            }
        }
    }
    None
}

pub(crate) fn summarize_blocks_format(blocks: &[FormattedBlock]) -> DetectedFormat {
    match blocks.len() {
        0 => DetectedFormat::Paragraph,
        1 => blocks[0].format,
        _ => DetectedFormat::MultiParagraph,
    }
}

fn format_click_sequence(boxes: &[LayoutBox]) -> FormattedSelection {
    let metrics = Metrics::from_boxes(boxes);
    let ordered_ids: Vec<u32> = boxes.iter().map(|b| b.id).collect();
    let mut text = boxes[0].text.trim().to_string();
    let mut quote_open = count_straight_double_quotes(&text) % 2 == 1;

    for pair in boxes.windows(2) {
        let prev = &pair[0];
        let curr = &pair[1];
        let curr_text = curr.text.trim();
        if curr_text.is_empty() {
            continue;
        }
        if text.is_empty() {
            text.push_str(curr_text);
            quote_open = count_straight_double_quotes(&text) % 2 == 1;
            continue;
        }

        let same_row =
            are_same_visual_row(prev, curr, metrics) && curr.left + metrics.x_jitter >= prev.right;
        let dx = (curr.left - prev.right).max(0.0);
        let inline_limit = if is_punct_or_quote_or_marker_boundary(prev.text.trim(), curr_text) {
            (2.2 * metrics.line_height).max(26.0)
        } else {
            (1.6 * metrics.line_height).max(20.0)
        };

        if same_row && dx <= inline_limit {
            join_inline_text(
                &mut text,
                curr_text,
                dx,
                metrics.line_height,
                &mut quote_open,
            );
            continue;
        }

        let dy = curr.top - prev.bottom;
        let height_ratio = prev.height().max(curr.height()) / prev.height().min(curr.height());
        let h_overlap = horizontal_overlap(prev, curr);
        let overlap_ratio = h_overlap / prev.width().min(curr.width());
        let left_close = (prev.left - curr.left).abs() <= (1.6 * metrics.line_height).max(16.0);
        let below_adjacent = (-0.20 * metrics.line_height..=1.15 * metrics.line_height)
            .contains(&dy)
            && height_ratio <= 1.38
            && (left_close || overlap_ratio >= 0.35);

        if below_adjacent {
            let prev_tail = text.lines().last().unwrap_or(&text);
            let structured_line = is_list_item_start(curr_text)
                || is_list_item_start(prev_tail)
                || is_key_value_line(curr_text)
                || (has_code_syntax(prev_tail) && has_code_syntax(curr_text));
            if structured_line {
                text.push('\n');
                text.push_str(curr_text);
            } else {
                join_wrapped_prose(&mut text, curr_text);
            }
            quote_open = count_straight_double_quotes(&text) % 2 == 1;
        } else if (-0.20 * metrics.line_height..=1.45 * metrics.line_height).contains(&dy)
            && (left_close || overlap_ratio >= 0.25)
        {
            text.push('\n');
            text.push_str(curr_text);
            quote_open = count_straight_double_quotes(&text) % 2 == 1;
        } else {
            text.push_str("\n\n");
            text.push_str(curr_text);
            quote_open = count_straight_double_quotes(curr_text) % 2 == 1;
        }
    }

    let format = DetectedFormat::ClickSequence;
    FormattedSelection {
        ordered_ids: ordered_ids.clone(),
        text: text.clone(),
        table_tsv: None,
        format,
        blocks: vec![FormattedBlock {
            box_ids: ordered_ids,
            text,
            table_tsv: None,
            format,
        }],
    }
}

fn partition_spatial(
    indices: &[usize],
    boxes: &[LayoutBox],
    metrics: Metrics,
    blocks: &mut Vec<FormattedBlock>,
) {
    if indices.is_empty() {
        return;
    }
    if indices.len() == 1 {
        let b = &boxes[indices[0]];
        blocks.push(FormattedBlock {
            box_ids: vec![b.id],
            text: b.text.trim().to_string(),
            table_tsv: None,
            format: DetectedFormat::SingleLine,
        });
        return;
    }

    let rows = cluster_visual_rows(indices, boxes, metrics);

    // 若整片区域本身即可稳定识别为单一 Markdown 表格（例如独立表头+多行表体），优先整体渲染。
    if let Some(table) = detect_markdown_table(&rows, boxes, metrics) {
        blocks.push(table);
        return;
    }

    // 规则 4a：离开下方正文足够远的跨栏页眉先读（注意检查不打破完整表格，已在上方判断）。
    if rows.len() >= 3 {
        let r0_bottom = row_bottom(&rows[0], boxes);
        let r1_top = row_top(&rows[1], boxes);
        if r1_top - r0_bottom >= 1.8 * metrics.line_height {
            let header = rows[0].clone();
            let rest: Vec<usize> = rows[1..].iter().flatten().copied().collect();
            partition_spatial(&header, boxes, metrics, blocks);
            partition_spatial(&rest, boxes, metrics, blocks);
            return;
        }
    }

    // 规则 4b 前保护：若区块中明确嵌有跨多行的规则表格（例如 标题 + 多行折行表 + 脚注），
    // 优先先切出嵌入式表格及其上下区块，避免分栏竖切或宽松行距横切先把完整表格劈碎。
    if rows.len() >= 3 {
        if let Some((start, end, table)) = find_best_embedded_table(&rows, boxes, metrics) {
            if start > 0 {
                let before: Vec<usize> = rows[..start].iter().flatten().copied().collect();
                partition_spatial(&before, boxes, metrics, blocks);
            }
            blocks.push(table);
            if end < rows.len() {
                let after: Vec<usize> = rows[end..].iter().flatten().copied().collect();
                partition_spatial(&after, boxes, metrics, blocks);
            }
            return;
        }
    }

    // 规则 4b：优先检查多栏垂直 Gutter（左栏全读完再读右栏）；若某行之间存在大段垂直隔离也先切分。
    if let Some((before, after)) =
        split_at_gap(indices, boxes, 0, 1.5 * metrics.line_height, |l, r| {
            separate_columns(l, r, boxes, metrics)
        })
        .or_else(|| split_at_gap(indices, boxes, 1, 1.15 * metrics.line_height, |_, _| true))
    {
        partition_spatial(&before, boxes, metrics, blocks);
        partition_spatial(&after, boxes, metrics, blocks);
        return;
    }

    // 规则 9：在同一栏内部扫描可成表的连续子切片 [i..j]，支持「标题 + 正文 + 表格 + 注释」混排。
    emit_mixed_column_rows(&rows, boxes, metrics, blocks);
}

fn find_best_embedded_table(
    rows: &[Vec<usize>],
    boxes: &[LayoutBox],
    metrics: Metrics,
) -> Option<(usize, usize, FormattedBlock)> {
    for start in 0..rows.len() {
        if rows[start].len() < 2 {
            continue;
        }
        for end in (start + 2..=rows.len()).rev() {
            if let Some(table) = detect_markdown_table(&rows[start..end], boxes, metrics) {
                return Some((start, end, table));
            }
        }
    }
    None
}

fn emit_mixed_column_rows(
    rows: &[Vec<usize>],
    boxes: &[LayoutBox],
    metrics: Metrics,
    blocks: &mut Vec<FormattedBlock>,
) {
    let mut cursor = 0usize;
    while cursor < rows.len() {
        let mut matched_table: Option<(usize, usize, FormattedBlock)> = None;
        for start in cursor..rows.len() {
            if rows[start].len() < 2 {
                continue;
            }
            for end in (start + 2..=rows.len()).rev() {
                if let Some(table) = detect_markdown_table(&rows[start..end], boxes, metrics) {
                    matched_table = Some((start, end, table));
                    break;
                }
            }
            if matched_table.is_some() {
                break;
            }
        }

        if let Some((start, end, table)) = matched_table {
            if start > cursor {
                emit_non_table_rows(&rows[cursor..start], boxes, metrics, blocks);
            }
            blocks.push(table);
            cursor = end;
        } else {
            emit_non_table_rows(&rows[cursor..], boxes, metrics, blocks);
            break;
        }
    }
}

/// 一个视觉行经同类水平片段合并后的统一表达，供段落/列表/代码/键值对规则消费。
#[derive(Debug, Clone)]
struct VisualRow {
    box_ids: Vec<u32>,
    text: String,
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
    height: f64,
    gap_below: Option<f64>,
    starts_with_list: bool,
    is_code_line: bool,
    is_kv_line: bool,
}

impl VisualRow {
    fn width(&self) -> f64 {
        (self.right - self.left).max(1.0)
    }

    fn midline(&self) -> f64 {
        (self.top + self.bottom) * 0.5
    }
}

fn build_visual_rows(rows: &[Vec<usize>], boxes: &[LayoutBox], metrics: Metrics) -> Vec<VisualRow> {
    let mut result = Vec::with_capacity(rows.len());
    for row in rows {
        let segments = merge_row_segments(row, boxes, metrics, false);
        let mut combined_text = String::new();
        let mut quote_open = false;
        let mut box_ids = Vec::with_capacity(row.len());
        let mut left = f64::INFINITY;
        let mut top = f64::INFINITY;
        let mut right = f64::NEG_INFINITY;
        let mut bottom = f64::NEG_INFINITY;
        let mut heights = Vec::with_capacity(row.len());

        for (seg_idx, seg) in segments.iter().enumerate() {
            if seg_idx > 0 {
                // 在同一非表格视觉行内仍有较宽间隔（例如列表标记与正文、标题与状态角标）：
                // 若前一分片是列表序号/项目符号，只补单空格；否则补双空格或制表提示。
                let prev_text = combined_text.trim_end();
                let next_text = seg.text.trim_start();
                if is_standalone_list_marker(prev_text)
                    || is_punct_or_quote_or_marker_boundary(prev_text, next_text)
                {
                    join_inline_text(
                        &mut combined_text,
                        next_text,
                        seg.left - segments[seg_idx - 1].right,
                        metrics.line_height,
                        &mut quote_open,
                    );
                } else {
                    if !combined_text.ends_with(' ')
                        && !combined_text.is_empty()
                        && !next_text.is_empty()
                    {
                        combined_text.push(' ');
                    }
                    combined_text.push_str(next_text);
                    quote_open = count_straight_double_quotes(&combined_text) % 2 == 1;
                }
            } else {
                combined_text.push_str(seg.text.trim());
                quote_open = count_straight_double_quotes(&combined_text) % 2 == 1;
            }
        }

        for &idx in row {
            let b = &boxes[idx];
            box_ids.push(b.id);
            left = left.min(b.left);
            top = top.min(b.top);
            right = right.max(b.right);
            bottom = bottom.max(b.bottom);
            heights.push(b.height());
        }
        let trimmed = combined_text.trim().to_string();
        let height = if heights.is_empty() {
            metrics.line_height
        } else {
            median_f64(&mut heights)
        };
        result.push(VisualRow {
            box_ids,
            starts_with_list: is_list_item_start(&trimmed),
            is_code_line: has_code_syntax(&trimmed),
            is_kv_line: is_key_value_line(&trimmed),
            text: trimmed,
            left,
            top,
            right,
            bottom,
            height,
            gap_below: None,
        });
    }
    for i in 0..result.len().saturating_sub(1) {
        result[i].gap_below = Some(result[i + 1].top - result[i].bottom);
    }
    result
}

fn emit_non_table_rows(
    rows: &[Vec<usize>],
    boxes: &[LayoutBox],
    metrics: Metrics,
    blocks: &mut Vec<FormattedBlock>,
) {
    if rows.is_empty() {
        return;
    }
    let visual_rows = build_visual_rows(rows, boxes, metrics);
    if visual_rows.len() == 1 {
        let vr = &visual_rows[0];
        blocks.push(FormattedBlock {
            box_ids: vr.box_ids.clone(),
            text: vr.text.clone(),
            table_tsv: None,
            format: if vr.starts_with_list {
                DetectedFormat::List
            } else if vr.is_kv_line {
                DetectedFormat::KeyValue
            } else if vr.box_ids.len() == 1 {
                DetectedFormat::SingleLine
            } else {
                DetectedFormat::Paragraph
            },
        });
        return;
    }

    // 规则 7：整块代码检测（避免把缩进代码块当作正文首行缩进分段）。
    if is_code_block_rows(&visual_rows) {
        blocks.push(render_code_block(&visual_rows, metrics));
        return;
    }

    // 计算当前栏块的全局左/右边距与常见行距，供首行缩进与短尾行分段判断。
    let mut left_edges: Vec<f64> = visual_rows.iter().map(|r| r.left).collect();
    let block_left = percentile_low(&mut left_edges);
    let block_right = visual_rows
        .iter()
        .map(|r| r.right)
        .fold(f64::NEG_INFINITY, f64::max);
    let mut positive_gaps: Vec<f64> = visual_rows
        .iter()
        .filter_map(|r| r.gap_below)
        .filter(|&g| g >= -0.15 * metrics.line_height)
        .collect();
    let local_median_gap = if positive_gaps.is_empty() {
        0.3 * metrics.line_height
    } else {
        median_f64(&mut positive_gaps)
    };

    // 将视觉行切分为语义组（段落 / 列表组 / 键值对组 / 标题）。
    let mut start = 0usize;
    for i in 1..visual_rows.len() {
        let before = i.checked_sub(2).map(|idx| &visual_rows[idx]);
        let prev = &visual_rows[i - 1];
        let curr = &visual_rows[i];
        let after = visual_rows.get(i + 1);

        if should_split_visual_rows(
            before,
            prev,
            curr,
            after,
            &visual_rows[start..i],
            block_left,
            block_right,
            local_median_gap,
            metrics,
        ) {
            blocks.push(assemble_prose_or_list_block(
                &visual_rows[start..i],
                block_left,
                metrics,
            ));
            start = i;
        }
    }
    blocks.push(assemble_prose_or_list_block(
        &visual_rows[start..],
        block_left,
        metrics,
    ));
}

#[allow(clippy::too_many_arguments)]
fn should_split_visual_rows(
    before: Option<&VisualRow>,
    prev: &VisualRow,
    curr: &VisualRow,
    after: Option<&VisualRow>,
    current_group: &[VisualRow],
    block_left: f64,
    block_right: f64,
    local_median_gap: f64,
    metrics: Metrics,
) -> bool {
    let gap = curr.top - prev.bottom;
    let h = metrics.line_height;

    // 高度突变：大标题或小角标各自成段。
    let height_ratio = prev.height.max(curr.height) / prev.height.min(curr.height);
    if height_ratio >= 1.38 {
        return true;
    }

    // 垂直间距过大。
    let max_normal_gap = (1.15 * h).max(1.30 * local_median_gap).min(1.65 * h);
    if gap > max_normal_gap || gap < -0.25 * h {
        return true;
    }

    // 相对行距跳变：若相邻同等字号行距较小而本行距显著放大，说明出现分段空隙。
    let prev_gap = before
        .filter(|b| b.height.max(prev.height) / b.height.min(prev.height) < 1.38)
        .map(|b| prev.top - b.bottom);
    let next_gap = after
        .filter(|a| a.height.max(curr.height) / a.height.min(curr.height) < 1.38)
        .map(|a| a.top - curr.bottom);
    let min_neighbor_gap = [prev_gap, next_gap]
        .into_iter()
        .flatten()
        .filter(|&g| g >= -0.1 * h)
        .reduce(f64::min);
    if let Some(base_gap) = min_neighbor_gap {
        if base_gap >= 0.15 * h && gap >= 0.55 * h && gap >= 1.45 * base_gap {
            return true;
        }
    }

    // 中缝法线跨度对比（兼容原 `paragraphs.rs` 中的相对中心距突变判断，如行间 8px vs 14px）。
    let prev_mid = before
        .filter(|b| b.height.max(prev.height) / b.height.min(prev.height) < 1.38)
        .map(|b| prev.midline() - b.midline());
    let next_mid = after
        .filter(|a| a.height.max(curr.height) / a.height.min(curr.height) < 1.38)
        .map(|a| a.midline() - curr.midline());
    if gap >= 0.45 * h {
        if let Some(min_mid_space) = [prev_mid, next_mid].into_iter().flatten().reduce(f64::min) {
            if min_mid_space > 0.5 * h && curr.midline() - prev.midline() >= 1.32 * min_mid_space {
                return true;
            }
        }
    }

    // 列表模式切换：列表块内保持同一列表（允许新列表项换行，不允许普通段落直接粘进列表）。
    let group_is_list = current_group.first().is_some_and(|r| r.starts_with_list);
    if !group_is_list && curr.starts_with_list {
        return true;
    }

    // 键值对模式保护：连续键值对留在同一 KeyValue 块；键值对与普通段落之间分开。
    let group_is_kv = !current_group.is_empty() && current_group.iter().all(|r| r.is_kv_line);
    if group_is_kv != curr.is_kv_line {
        return true;
    }

    // 列表块内：如果当前行是列表项起始或悬挂缩进续行（左边缘明显右于或对齐主列表左边界），不按段落首行缩进/短尾行切分。
    if !group_is_list {
        // 规则 3：中文/英文经典首行缩进分段（与 `native_layout` 原测试严格对齐）。
        if before.is_some_and(|b| visual_first_line_indent(b, prev, curr, h)) {
            // `prev` 才是新段缩进首行，`curr` 回到左边距，不应在 `curr` 前切断！
            return false;
        }
        if after.is_some_and(|a| visual_first_line_indent(prev, curr, a, h)) {
            return true;
        }

        // 末行缩进首行直接跟在句末行之后（即使只有 2 行也能识别首行缩进）。
        if curr.left - block_left >= (0.85 * h).max(12.0)
            && prev.left - block_left <= 0.45 * h
            && ends_with_sentence_terminator(&prev.text)
        {
            return true;
        }
    }

    // 短尾行判断：前一行明确较短且以句末标点结束，同时左侧对齐规则正文宽度，则下一行开始新段。
    let block_width = (block_right - block_left).max(1.0);
    if !group_is_list
        && !group_is_kv
        && block_width >= 10.0 * h
        && ends_with_sentence_terminator(&prev.text)
        && (block_right - prev.right) >= (2.5 * h).max(0.20 * block_width)
    {
        return true;
    }

    // 水平重叠与左对齐容错检查：若两行完全错位不相关（例如右下角零散注释），应切开；
    // 列表悬挂缩进续行允许右侧适当偏移。
    let h_overlap = horizontal_overlap_coords(prev.left, prev.right, curr.left, curr.right);
    let overlap_ratio = h_overlap / prev.width().min(curr.width());
    let left_close = (prev.left - curr.left).abs() <= (1.6 * h).max(16.0);
    let indent_return = prev.left > curr.left && prev.left - curr.left <= 3.0 * h;
    let hanging_list_wrap = group_is_list && curr.left >= block_left - 0.5 * h;
    if !left_close && !indent_return && !hanging_list_wrap && overlap_ratio < 0.25 {
        return true;
    }

    false
}

fn visual_first_line_indent(
    before: &VisualRow,
    middle: &VisualRow,
    after: &VisualRow,
    height: f64,
) -> bool {
    (before.left - after.left).abs() <= 0.4 * height
        && middle.left - before.left.max(after.left) >= 0.4 * height
        && middle.top - before.top > 0.5 * height
        && after.top - middle.top > 0.5 * height
}

fn assemble_prose_or_list_block(
    rows: &[VisualRow],
    _block_left: f64,
    _metrics: Metrics,
) -> FormattedBlock {
    let box_ids: Vec<u32> = rows
        .iter()
        .flat_map(|r| r.box_ids.iter().copied())
        .collect();
    if rows.len() == 1 {
        let r = &rows[0];
        let format = if r.starts_with_list {
            DetectedFormat::List
        } else if r.is_kv_line {
            DetectedFormat::KeyValue
        } else if r.box_ids.len() == 1 {
            DetectedFormat::SingleLine
        } else {
            DetectedFormat::Paragraph
        };
        return FormattedBlock {
            box_ids,
            text: r.text.clone(),
            table_tsv: None,
            format,
        };
    }

    // 列表块：保留每条列表项各自一行，同一条列表项内部换行则合并续写。
    if rows[0].starts_with_list {
        let mut items: Vec<String> = Vec::new();
        for row in rows {
            if row.starts_with_list || items.is_empty() {
                items.push(row.text.clone());
            } else if let Some(last) = items.last_mut() {
                join_wrapped_prose(last, &row.text);
            }
        }
        return FormattedBlock {
            box_ids,
            text: items.join("\n"),
            table_tsv: None,
            format: DetectedFormat::List,
        };
    }

    // 键值对块：每组保持换行，不强行揉成一段散文。
    if rows.iter().all(|r| r.is_kv_line) {
        let text = rows
            .iter()
            .map(|r| r.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        return FormattedBlock {
            box_ids,
            text,
            table_tsv: None,
            format: DetectedFormat::KeyValue,
        };
    }

    // 普通段落块：自动合并上下换行，处理英文断词连字符与中英文混排空格。
    let mut text = String::new();
    for row in rows {
        if row.text.is_empty() {
            continue;
        }
        if text.is_empty() {
            text.push_str(&row.text);
        } else {
            join_wrapped_prose(&mut text, &row.text);
        }
    }
    FormattedBlock {
        box_ids,
        text,
        table_tsv: None,
        format: DetectedFormat::Paragraph,
    }
}

fn is_code_block_rows(rows: &[VisualRow]) -> bool {
    if rows.len() < 2 {
        return false;
    }
    let signals = rows.iter().filter(|row| row.is_code_line).count();
    signals >= 2 && signals * 2 >= rows.len()
}

fn render_code_block(rows: &[VisualRow], metrics: Metrics) -> FormattedBlock {
    let mut min_left = f64::INFINITY;
    let mut char_widths = Vec::new();
    for row in rows {
        min_left = min_left.min(row.left);
        let chars = row.text.chars().count();
        if chars >= 4 {
            char_widths.push(row.width() / chars as f64);
        }
    }
    let est_char_w = if char_widths.is_empty() {
        (metrics.line_height * 0.55).max(6.0)
    } else {
        median_f64(&mut char_widths).clamp(5.0, metrics.line_height * 0.9)
    };

    let mut lines = Vec::with_capacity(rows.len());
    let mut box_ids = Vec::new();
    for row in rows {
        box_ids.extend(row.box_ids.iter().copied());
        let indent_px = (row.left - min_left).max(0.0);
        // 忽略 `<= x_jitter` 的微小像素对齐抖动；明显右移缩进还原为空格。
        let spaces = if indent_px <= metrics.x_jitter.max(0.4 * metrics.line_height) {
            0
        } else {
            ((indent_px / est_char_w).round() as usize).clamp(2, 16)
        };
        if spaces > 0 {
            lines.push(format!("{}{}", " ".repeat(spaces), row.text));
        } else {
            lines.push(row.text.clone());
        }
    }
    FormattedBlock {
        box_ids,
        text: lines.join("\n"),
        table_tsv: None,
        format: DetectedFormat::CodeBlock,
    }
}

// ============================================================================
// 规则 1：视觉行聚类 + 像素抖动容错 + 同行空格/引号/标点拆框合并
// ============================================================================

#[derive(Debug, Clone)]
pub(crate) struct MergedSegment {
    pub(crate) box_indices: Vec<usize>,
    pub(crate) text: String,
    pub(crate) left: f64,
    pub(crate) top: f64,
    pub(crate) right: f64,
    pub(crate) bottom: f64,
}

impl MergedSegment {
    pub(crate) fn width(&self) -> f64 {
        (self.right - self.left).max(1.0)
    }

    pub(crate) fn center_x(&self) -> f64 {
        (self.left + self.right) * 0.5
    }
}

/// 聚类视觉行，兼容微小的 Y/X 像素抖动，并严格防止垂直堆叠行被误合并为一行。
pub(crate) fn cluster_visual_rows(
    indices: &[usize],
    boxes: &[LayoutBox],
    metrics: Metrics,
) -> Vec<Vec<usize>> {
    if indices.is_empty() {
        return Vec::new();
    }
    let mut order = indices.to_vec();
    order.sort_by(|&a, &b| cmp_top_to_bottom(&boxes[a], &boxes[b]).then_with(|| a.cmp(&b)));

    struct PendingRow {
        members: Vec<usize>,
        cy_sum: f64,
        h_sum: f64,
    }

    let mut pending: Vec<PendingRow> = Vec::new();
    for idx in order {
        let candidate = &boxes[idx];
        let mut best: Option<(usize, f64)> = None;

        for (row_idx, row) in pending.iter().enumerate() {
            let row_cy = row.cy_sum / row.members.len() as f64;
            let row_h = row.h_sum / row.members.len() as f64;
            let row_top = row_cy - row_h * 0.5;
            let row_bottom = row_cy + row_h * 0.5;
            let v_overlap =
                (candidate.bottom.min(row_bottom) - candidate.top.max(row_top)).max(0.0);
            let min_h = candidate.height().min(row_h).max(1.0);
            let overlap_ratio = v_overlap / min_h;
            let cy_diff = (candidate.center_y() - row_cy).abs();

            let row_tol = metrics.row_cy_tol.max(0.45 * row_h);
            let same_band = overlap_ratio >= 0.40
                || (cy_diff <= row_tol && cy_diff <= metrics.row_cy_tol + metrics.y_jitter);
            if !same_band {
                continue;
            }

            // 防垂直堆叠错并：若与该行已有某框水平高度重叠但垂直分离，说明它是上一行/下一行。
            let stacked = row.members.iter().any(|&member_idx| {
                let member = &boxes[member_idx];
                let h_ov = horizontal_overlap(candidate, member);
                let v_ov = vertical_overlap(candidate, member);
                let min_w = candidate.width().min(member.width()).max(1.0);
                let mh = candidate.height().min(member.height()).max(1.0);
                h_ov / min_w >= 0.45 && v_ov / mh < 0.55
            });
            if stacked {
                continue;
            }

            if best.is_none_or(|(_, best_diff)| cy_diff < best_diff) {
                best = Some((row_idx, cy_diff));
            }
        }

        if let Some((row_idx, _)) = best {
            let row = &mut pending[row_idx];
            row.members.push(idx);
            row.cy_sum += candidate.center_y();
            row.h_sum += candidate.height();
        } else {
            pending.push(PendingRow {
                members: vec![idx],
                cy_sum: candidate.center_y(),
                h_sum: candidate.height(),
            });
        }
    }

    pending.sort_by(|a, b| {
        let ay = a.cy_sum / a.members.len() as f64;
        let by = b.cy_sum / b.members.len() as f64;
        ay.total_cmp(&by).then_with(|| {
            let at = a
                .members
                .iter()
                .map(|&i| boxes[i].top)
                .fold(f64::INFINITY, f64::min);
            let bt = b
                .members
                .iter()
                .map(|&i| boxes[i].top)
                .fold(f64::INFINITY, f64::min);
            at.total_cmp(&bt)
        })
    });

    pending
        .into_iter()
        .map(|mut row| {
            row.members
                .sort_by(|&a, &b| cmp_left_to_right(&boxes[a], &boxes[b]).then_with(|| a.cmp(&b)));
            row.members
        })
        .collect()
}

fn are_same_visual_row(a: &LayoutBox, b: &LayoutBox, metrics: Metrics) -> bool {
    let min_h = a.height().min(b.height()).max(1.0);
    let v_ov = vertical_overlap(a, b);
    let cy_diff = (a.center_y() - b.center_y()).abs();
    let h_ov = horizontal_overlap(a, b);
    let min_w = a.width().min(b.width()).max(1.0);
    let stacked = h_ov / min_w >= 0.45 && v_ov / min_h < 0.55;
    !stacked && (v_ov / min_h >= 0.40 || cy_diff <= metrics.row_cy_tol)
}

/// 严格全序（禁止在排序比较器中引入容差分支导致非传递性 panic）；
/// 行内微小 Y 轴抖动由 `cluster_visual_rows` 的行聚类与均值排序处理。
fn cmp_top_to_bottom(a: &LayoutBox, b: &LayoutBox) -> Ordering {
    a.center_y()
        .total_cmp(&b.center_y())
        .then_with(|| a.left.total_cmp(&b.left))
        .then_with(|| a.top.total_cmp(&b.top))
}

/// 严格全序的同行从左到右比较。
fn cmp_left_to_right(a: &LayoutBox, b: &LayoutBox) -> Ordering {
    a.left
        .total_cmp(&b.left)
        .then_with(|| a.center_y().total_cmp(&b.center_y()))
        .then_with(|| a.top.total_cmp(&b.top))
}

/// 将同行中由空格、引号或标点引起的相邻拆框合成为紧凑文本片段。
///
/// `strict_table_probe = true` 时采用更保守的合并阈值（避免误合并相距较近的表格两列），
/// 普通正文排版时则采用较宽容的行内拆词合并阈值。
pub(crate) fn merge_row_segments(
    row: &[usize],
    boxes: &[LayoutBox],
    metrics: Metrics,
    strict_table_probe: bool,
) -> Vec<MergedSegment> {
    if row.is_empty() {
        return Vec::new();
    }
    let mut segments: Vec<MergedSegment> = Vec::with_capacity(row.len());
    let mut quote_open = false;

    for &idx in row {
        let b = &boxes[idx];
        let trimmed = b.text.trim();
        if let Some(last) = segments.last_mut() {
            let dx = (b.left - last.right).max(0.0);
            let overlap = b.left <= last.right + metrics.x_jitter;
            let boundary = is_punct_or_quote_or_marker_boundary(&last.text, trimmed);
            let max_gap = if strict_table_probe {
                // 表格探测阶段仅合并同一格内紧密邻接或轻微重叠的碎片；稍大间隔的同格碎片由列轨道汇聚，
                // 避免以斜杠/标点结尾的窄列被误拉过列沟槽吞掉下一列。
                if boundary {
                    (0.65 * metrics.line_height).max(8.0)
                } else {
                    (0.55 * metrics.line_height).max(6.0)
                }
            } else if boundary {
                (2.20 * metrics.line_height).max(26.0)
            } else {
                (1.45 * metrics.line_height).max(18.0)
            };

            if overlap || dx <= max_gap {
                join_inline_text(
                    &mut last.text,
                    trimmed,
                    dx,
                    metrics.line_height,
                    &mut quote_open,
                );
                last.box_indices.push(idx);
                last.left = last.left.min(b.left);
                last.top = last.top.min(b.top);
                last.right = last.right.max(b.right);
                last.bottom = last.bottom.max(b.bottom);
                continue;
            }
        }

        let initial = trimmed.to_string();
        quote_open = count_straight_double_quotes(&initial) % 2 == 1;
        segments.push(MergedSegment {
            box_indices: vec![idx],
            text: initial,
            left: b.left,
            top: b.top,
            right: b.right,
            bottom: b.bottom,
        });
    }
    segments
}

/// 智能拼接同行内的右框文本，消除因空格/引号/括号拆框造成的畸形空格。
pub(crate) fn join_inline_text(
    acc: &mut String,
    right: &str,
    dx: f64,
    line_height: f64,
    straight_quote_open: &mut bool,
) {
    let right = right.trim();
    if right.is_empty() {
        return;
    }
    while acc.ends_with(' ') {
        acc.pop();
    }
    if acc.is_empty() {
        acc.push_str(right);
        if count_straight_double_quotes(right) % 2 == 1 {
            *straight_quote_open = !*straight_quote_open;
        }
        return;
    }

    let left_last = acc.chars().next_back().unwrap();
    let right_first = right.chars().next().unwrap();

    let need_space = should_insert_inline_space(
        acc,
        left_last,
        right,
        right_first,
        dx,
        line_height,
        *straight_quote_open,
    );
    if need_space {
        acc.push(' ');
    }
    acc.push_str(right);

    if count_straight_double_quotes(right) % 2 == 1 {
        *straight_quote_open = !*straight_quote_open;
    }
}

fn should_insert_inline_space(
    left_full: &str,
    left_last: char,
    right_full: &str,
    right_first: char,
    dx: f64,
    line_height: f64,
    straight_quote_open: bool,
) -> bool {
    // 1. 左边以直双引号结尾：若当前正处于开引号后，内部紧贴右词不加空格（如 `"` + `hello` -> `"hello`）；
    //    若刚刚闭合引号（straight_quote_open == false），且右边不是标点，则加空格（如 `"hello"` + `world`）。
    if left_last == '"' {
        if straight_quote_open {
            return false;
        }
        return !is_attaching_closing_punct(right_first) && !is_cjk_char(right_first);
    }
    // 2. 右边以直双引号开头：若正在引号内待闭合（straight_quote_open == true），紧贴左词（`world` + `"`）；
    //    否则说明是要新开引号，若左边是 ASCII 词或冒号/逗号后通常留空。
    if right_first == '"' {
        if straight_quote_open {
            return false;
        }
        return !(is_cjk_char(left_last)
            || is_opening_bracket_or_quote(left_last)
            || matches!(left_last, '，' | '。' | '：' | '；' | '、' | '！' | '？'));
    }

    // 3. 明确左开符号后、或右闭/粘附标点前不插空格。
    if is_opening_bracket_or_quote(left_last) || is_attaching_closing_punct(right_first) {
        return false;
    }
    // 中文或全角标点紧接左开引号/括号（如 `她说“...`、`测试（...`）不插多余空格。
    if (is_cjk_char(left_last) || is_fullwidth_cjk_punct(left_last))
        && is_opening_bracket_or_quote(right_first)
    {
        return false;
    }
    // 中文全角标点与后文通常紧凑连接。
    if is_fullwidth_cjk_punct(left_last) {
        return false;
    }
    // 连字符、斜杠等紧密符号且水平距离很小（如 `foo` + `-bar`、`2026` + `/12`）。
    if (is_tight_connector(left_last) || is_tight_connector(right_first))
        && dx <= 0.35 * line_height
    {
        return false;
    }
    // 纯中文相邻框：正常字距以内直连，仅明显大空格（大于 0.7 个行高）时补单空格。
    if is_cjk_char(left_last) && is_cjk_char(right_first) {
        return dx > 0.70 * line_height;
    }
    // 中英/数字混排：极紧（<= 0.25 H，例如 `第` + `1` + `章`）直连，否则加标准空格（`使用` + `Rust`）。
    if (is_cjk_char(left_last) && right_first.is_ascii_alphanumeric())
        || (left_last.is_ascii_alphanumeric() && is_cjk_char(right_first))
    {
        return dx > 0.25 * line_height;
    }
    // 列表标记后的正文需要一个空格（`1.` + `Item`）。
    if is_standalone_list_marker(left_full.trim()) {
        return true;
    }
    // 兜底：若只是极微小同词切分（像素级紧贴 <= 0.12 H 且右边为字母小写接续且左边末尾是小写字母），
    // Wait: 常见 OCR 把英语按空格切成两个紧贴词时会有 0.2~0.8 H 间隙，所以正常保留单空格。
    let _ = right_full;
    true
}

fn is_punct_or_quote_or_marker_boundary(left: &str, right: &str) -> bool {
    let l = left.trim();
    let r = right.trim();
    let l_last = l.chars().next_back();
    let r_first = r.chars().next();
    l_last.is_some_and(|c| {
        is_opening_bracket_or_quote(c)
            || is_attaching_closing_punct(c)
            || is_fullwidth_cjk_punct(c)
            || is_tight_connector(c)
            || matches!(c, '"' | '\'' | ':' | ',' | ';')
    }) || r_first.is_some_and(|c| {
        is_opening_bracket_or_quote(c)
            || is_attaching_closing_punct(c)
            || is_fullwidth_cjk_punct(c)
            || is_tight_connector(c)
            || matches!(c, '"' | '\'')
    }) || is_standalone_list_marker(l)
}

fn is_opening_bracket_or_quote(c: char) -> bool {
    matches!(
        c,
        '(' | '[' | '{' | '（' | '【' | '《' | '〈' | '「' | '『' | '“' | '‘' | '`' | '<'
    )
}

fn is_attaching_closing_punct(c: char) -> bool {
    matches!(
        c,
        ')' | ']'
            | '}'
            | '）'
            | '】'
            | '》'
            | '〉'
            | '」'
            | '』'
            | '”'
            | '’'
            | ','
            | '.'
            | ';'
            | ':'
            | '!'
            | '?'
            | '%'
            | '‰'
            | '℃'
            | '，'
            | '。'
            | '；'
            | '：'
            | '！'
            | '？'
            | '、'
            | '…'
            | '>'
    )
}

fn is_fullwidth_cjk_punct(c: char) -> bool {
    matches!(
        c,
        '，' | '。'
            | '；'
            | '：'
            | '！'
            | '？'
            | '、'
            | '）'
            | '」'
            | '』'
            | '”'
            | '’'
            | '】'
            | '》'
            | '〉'
    )
}

fn is_tight_connector(c: char) -> bool {
    matches!(c, '-' | '/' | '\\' | '_' | '.' | '@' | '#' | '~' | '—')
}

pub(crate) fn count_straight_double_quotes(s: &str) -> usize {
    s.chars().filter(|&c| c == '"').count()
}

pub(crate) fn is_cjk_char(c: char) -> bool {
    matches!(
        c as u32,
        0x4E00..=0x9FFF
            | 0x3400..=0x4DBF
            | 0x3040..=0x309F
            | 0x30A0..=0x30FF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2A6DF
    )
}

// ============================================================================
// 规则 2：Markdown 表格自动检测与格式化
// ============================================================================

#[derive(Debug, Clone)]
pub(crate) struct ColumnTrack {
    pub(crate) min_x: f64,
    pub(crate) max_x: f64,
    pub(crate) lefts: Vec<f64>,
    pub(crate) centers: Vec<f64>,
    pub(crate) rights: Vec<f64>,
}

fn detect_markdown_table(
    rows: &[Vec<usize>],
    boxes: &[LayoutBox],
    metrics: Metrics,
) -> Option<FormattedBlock> {
    detect_table_layout(rows, boxes, metrics).map(|(block, _)| block)
}

fn detect_table_layout(
    rows: &[Vec<usize>],
    boxes: &[LayoutBox],
    metrics: Metrics,
) -> Option<(FormattedBlock, TableGrid)> {
    if rows.len() < 2 {
        return None;
    }

    // 用较严格的行内合并阈值拆分每行单元格，避免把跨列间隔误揉成一整句。
    let row_cells: Vec<Vec<MergedSegment>> = rows
        .iter()
        .map(|row| merge_row_segments(row, boxes, metrics, true))
        .collect();

    // 预筛时仅要求至少存在 2 个多列视觉行，不再因某列多行折行稀释占比而提前误杀。
    let multi_cell_rows = row_cells.iter().filter(|cells| cells.len() >= 2).count();
    if multi_cell_rows < 2 {
        return None;
    }

    // 先由多格视觉行推算基准列轨道，拦截跨多列书写的标题/脚注或全宽正文把多列误粘成单列；
    // 同时也拦住“孤立单格顶栏 + 空隙 + 多列表头”被整块吞进表头。
    let shrink = 0.15 * metrics.line_height;
    let track_merge_tol = (metrics.line_height * 0.45).max(4.0);
    let multi_rows: Vec<&[MergedSegment]> = row_cells
        .iter()
        .filter(|c| c.len() >= 2)
        .map(Vec::as_slice)
        .collect();
    let multi_tracks =
        cluster_x_tracks(project_cell_intervals(&multi_rows, shrink), track_merge_tol);
    if multi_tracks.len() >= 2 {
        for (r_idx, cells) in row_cells.iter().enumerate() {
            if cells.len() == 1 {
                let seg = &cells[0];
                let touched_tracks = multi_tracks
                    .iter()
                    .filter(|t| (seg.right.min(t.max_x) - seg.left.max(t.min_x)) >= 4.0)
                    .count();
                if touched_tracks >= 2 {
                    return None;
                }
                if r_idx == 0 {
                    let g0 = (row_top(&rows[1], boxes) - row_bottom(&rows[0], boxes)).max(0.0);
                    if g0 >= 0.70 * metrics.line_height {
                        return None;
                    }
                }
            }
        }
    }

    // 对所有单元格做 X 轴投影聚类得到垂直列轨道（稍后再基于分列后的真实列间距校验 `min_table_gap`，
    // 防止同格内部拆分的多个片段拉低中位数误拒整表）。
    let all_rows: Vec<&[MergedSegment]> = row_cells.iter().map(Vec::as_slice).collect();
    let mut tracks = cluster_x_tracks(project_cell_intervals(&all_rows, shrink), track_merge_tol);

    let cols = tracks.len();
    if cols < 2 {
        return None;
    }
    let min_table_gap = if cols >= 3 {
        (0.95 * metrics.line_height).max(12.0)
    } else {
        (1.20 * metrics.line_height).max(16.0)
    };

    // 校验垂直行距规律，排除跨整屏不相关区块。
    let mut row_gaps = Vec::with_capacity(rows.len() - 1);
    for r in 0..rows.len() - 1 {
        let g = (row_top(&rows[r + 1], boxes) - row_bottom(&rows[r], boxes)).max(0.0);
        row_gaps.push(g);
    }
    let mut sorted_gaps = row_gaps.clone();
    let median_row_gap = median_f64(&mut sorted_gaps);
    let max_row_gap = row_gaps.iter().copied().fold(0.0f64, f64::max);
    if max_row_gap > (3.8 * metrics.line_height).max(3.0 * median_row_gap.max(metrics.line_height))
    {
        return None;
    }

    // 对每行的单元格先在水平同格容限内聚合：同行的空格/代码胶囊碎片应落入同一列轨道并拼成一体。
    let mut cell_buckets: Vec<Vec<Vec<&MergedSegment>>> =
        vec![vec![Vec::new(); cols]; row_cells.len()];
    for (r_idx, cells) in row_cells.iter().enumerate() {
        for cell in cells {
            let best_col = assign_column_track(cell, &tracks)?;
            cell_buckets[r_idx][best_col].push(cell);
        }
    }

    let mut grid: Vec<Vec<Option<String>>> = vec![vec![None; cols]; row_cells.len()];
    let mut col_widths: Vec<Vec<f64>> = vec![Vec::new(); cols];
    let mut raw_col_bounds: Vec<(f64, f64)> = vec![(f64::INFINITY, f64::NEG_INFINITY); cols];
    let mut inter_col_gaps: Vec<f64> = Vec::new();

    for (r_idx, buckets) in cell_buckets.iter().enumerate() {
        let mut prev_right: Option<f64> = None;
        for (c_idx, bucket) in buckets.iter().enumerate() {
            if bucket.is_empty() {
                continue;
            }
            let mut sorted = bucket.clone();
            sorted.sort_by(|a, b| a.left.total_cmp(&b.left));

            let mut combined = sorted[0].text.trim().to_string();
            let mut quote_open = count_straight_double_quotes(&combined) % 2 == 1;
            let mut cell_left = sorted[0].left;
            let mut cell_right = sorted[0].right;
            for seg in sorted.iter().skip(1) {
                let dx = (seg.left - cell_right).max(0.0);
                // 过滤右侧游离小标点图标噪声（如表头右端的 `⋮` 被识别为 `…`）。
                let trailing_icon_noise = dx >= 2.2 * metrics.line_height
                    && seg.width() <= 2.0 * metrics.line_height
                    && seg.text.trim().chars().count() <= 3
                    && !seg
                        .text
                        .trim()
                        .chars()
                        .any(|c| c.is_alphanumeric() || is_cjk_char(c));
                if trailing_icon_noise {
                    continue;
                }
                join_inline_text(
                    &mut combined,
                    &seg.text,
                    dx,
                    metrics.line_height,
                    &mut quote_open,
                );
                cell_left = cell_left.min(seg.left);
                cell_right = cell_right.max(seg.right);
            }

            if let Some(pr) = prev_right {
                inter_col_gaps.push((cell_left - pr).max(0.0));
            }
            prev_right = Some(cell_right);

            let width = (cell_right - cell_left).max(1.0);
            let center_x = (cell_left + cell_right) * 0.5;
            grid[r_idx][c_idx] = Some(combined);
            col_widths[c_idx].push(width);
            tracks[c_idx].lefts.push(cell_left);
            tracks[c_idx].centers.push(center_x);
            tracks[c_idx].rights.push(cell_right);
            raw_col_bounds[c_idx].0 = raw_col_bounds[c_idx].0.min(cell_left);
            raw_col_bounds[c_idx].1 = raw_col_bounds[c_idx].1.max(cell_right);
        }
    }

    if inter_col_gaps.is_empty() {
        return None;
    }
    let real_col_gap = median_f64(&mut inter_col_gaps);
    if real_col_gap < min_table_gap {
        return None;
    }

    // 每列至少有一个已填单元格，且对齐度符合表格特征。
    if col_widths.iter().any(|w| w.is_empty()) {
        return None;
    }
    let align_tol = (metrics.line_height * 1.1).max(16.0);
    for track in &tracks {
        if track.lefts.len() < 2 {
            continue;
        }
        let aligned = is_axis_aligned(&track.lefts, align_tol)
            || is_axis_aligned(&track.centers, align_tol)
            || is_axis_aligned(&track.rights, align_tol);
        if !aligned {
            return None;
        }
    }

    // 关键边界防护：区分「双栏学术文章/对照文档」与「双列表格」。
    if cols == 2 && is_two_column_prose(&row_cells, &col_widths, median_row_gap, metrics) {
        return None;
    }

    // 处理表格单元内部多行折行及垂直居中行首导致的子行折叠：
    // 1) 同单元格内部行距明显紧密（<= 0.45 H）而表行之间存在分隔留白（双峰间距）时，折叠同一逻辑行的各换行子行；
    // 2) 当某列因垂直居中导致首子行留空而下一子行补全该列（含多列同时居中补全且至少一列延续上一子行）时，
    //    将其折叠入同一逻辑行，防止多行折行表格在折叠前被直接判否或折裂。
    let min_row_gap = row_gaps.iter().copied().fold(f64::INFINITY, f64::min);
    let bimodal_gaps = min_row_gap <= 0.45 * metrics.line_height
        && max_row_gap >= (0.65 * metrics.line_height).max(min_row_gap * 1.8);
    let wrap_gap_limit = if bimodal_gaps {
        (0.68 * metrics.line_height)
            .min((min_row_gap.max(2.0) * 1.9).max(0.45 * metrics.line_height))
    } else {
        0.72 * metrics.line_height
    };

    let mut folded_rows: Vec<Vec<String>> = Vec::with_capacity(grid.len());
    let mut folded_bands: Vec<(f64, f64)> = Vec::with_capacity(grid.len());
    let mut folded_flags: Vec<bool> = Vec::with_capacity(grid.len());
    for (r_idx, cells) in grid.into_iter().enumerate() {
        let r_top = row_top(&rows[r_idx], boxes);
        let r_bottom = row_bottom(&rows[r_idx], boxes);
        let populated = cells.iter().filter(|c| c.is_some()).count();
        let gap = row_gaps
            .get(r_idx.saturating_sub(1))
            .copied()
            .unwrap_or(999.0);
        let can_fold = if let Some(prev) = folded_rows.last() {
            let prev_filled = prev.iter().filter(|c| !c.is_empty()).count();
            let all_fit_existing = cells
                .iter()
                .enumerate()
                .all(|(c_idx, val)| val.is_none() || !prev[c_idx].is_empty());
            if r_idx == 1 {
                populated < cols && all_fit_existing && gap <= 0.35 * metrics.line_height
            } else {
                let prev_has_empty = prev.iter().any(String::is_empty);
                let fills_prev_empty = cells
                    .iter()
                    .enumerate()
                    .any(|(c_idx, val)| val.is_some() && prev[c_idx].is_empty());
                let continues_some_existing = cells
                    .iter()
                    .enumerate()
                    .any(|(c_idx, val)| val.is_some() && !prev[c_idx].is_empty());
                let centered_lead_continuation = prev[0].is_empty()
                    && cells[0].is_some()
                    && continues_some_existing
                    && gap <= 0.60 * metrics.line_height;
                let centered_continuation = prev_has_empty
                    && fills_prev_empty
                    && continues_some_existing
                    && folded_rows.len() >= 2
                    && gap <= 0.60 * metrics.line_height
                    && (bimodal_gaps || prev_filled < populated);
                let partial_wrap = populated < cols
                    && gap <= wrap_gap_limit
                    && (all_fit_existing || centered_continuation || centered_lead_continuation);
                let wrap_full_row = populated == cols
                    && folded_rows.len() >= 2
                    && gap <= 0.48 * metrics.line_height
                    && (bimodal_gaps
                        || has_cell_wrap_cue(&prev[0], cells[0].as_deref().unwrap_or("")));
                partial_wrap || centered_lead_continuation || centered_continuation || wrap_full_row
            }
        } else {
            false
        };
        if can_fold {
            let prev = folded_rows.last_mut().unwrap();
            for (c_idx, val) in cells.into_iter().enumerate() {
                if let Some(extra) = val {
                    if prev[c_idx].is_empty() {
                        prev[c_idx] = extra;
                    } else {
                        join_wrapped_prose(&mut prev[c_idx], &extra);
                    }
                }
            }
            if let Some(band) = folded_bands.last_mut() {
                band.0 = band.0.min(r_top);
                band.1 = band.1.max(r_bottom);
            }
            if let Some(flag) = folded_flags.last_mut() {
                *flag = true;
            }
        } else {
            folded_rows.push(cells.into_iter().map(|c| c.unwrap_or_default()).collect());
            folded_bands.push((r_top, r_bottom));
            folded_flags.push(false);
        }
    }

    if folded_rows.len() < 2 {
        return None;
    }

    let populated_matrix: Vec<Vec<bool>> = folded_rows
        .iter()
        .map(|row| row.iter().map(|cell| !cell.trim().is_empty()).collect())
        .collect();

    // 折叠后按「逻辑行」检查多列覆盖度与稀疏孤立列防护，避免多行折行单元格拉低原始视觉行占比。
    let logical_multi_rows = populated_matrix
        .iter()
        .filter(|row| row.iter().filter(|&&v| v).count() >= 2)
        .count();
    if logical_multi_rows < 2 || logical_multi_rows * 100 < folded_rows.len() * 60 {
        return None;
    }

    if folded_rows.len() >= 3 {
        let last_pop = populated_matrix
            .last()
            .unwrap()
            .iter()
            .filter(|&&v| v)
            .count();
        let last_was_folded = *folded_flags.last().unwrap_or(&false);
        if last_pop == 1 && !last_was_folded {
            let last_gap =
                (folded_bands.last().unwrap().0 - folded_bands[folded_bands.len() - 2].1).max(0.0);
            let mut interior_gaps: Vec<f64> = folded_bands
                .windows(2)
                .take(folded_bands.len().saturating_sub(2))
                .map(|pair| (pair[1].0 - pair[0].1).max(0.0))
                .collect();
            let interior_med = if interior_gaps.is_empty() {
                0.0
            } else {
                median_f64(&mut interior_gaps)
            };
            if last_gap >= (1.25 * metrics.line_height).max(1.35 * interior_med) {
                return None;
            }
        }
    }

    let populated_cells: usize = populated_matrix.iter().flatten().filter(|&&v| v).count();
    let total_slots = folded_rows.len() * cols;
    let header_fills_cols = populated_matrix[0].iter().all(|&v| v);
    let has_singleton_col = (0..cols).any(|c| populated_matrix.iter().filter(|r| r[c]).count() < 2);
    if cols >= 3
        && has_singleton_col
        && !header_fills_cols
        && populated_cells * 10 < total_slots * 7
    {
        return None;
    }

    // 渲染 GFM Markdown 表格与制表符分隔 TSV 文本。
    let mut md_lines = Vec::with_capacity(folded_rows.len() + 1);
    md_lines.push(format_md_row(&folded_rows[0]));
    md_lines.push(format!("|{}|", vec![" --- "; cols].join("|")));
    for row in folded_rows.iter().skip(1) {
        md_lines.push(format_md_row(row));
    }
    let table_tsv = format_tsv_rows(&folded_rows);

    let box_ids: Vec<u32> = rows.iter().flatten().map(|&idx| boxes[idx].id).collect();
    let table_grid = TableGrid {
        col_tracks: raw_col_bounds,
        row_bands: folded_bands,
        populated: populated_matrix,
    };
    let block = FormattedBlock {
        box_ids,
        text: md_lines.join("\n"),
        table_tsv: Some(table_tsv),
        format: DetectedFormat::MarkdownTable {
            rows: folded_rows.len(),
            cols,
        },
    };
    Some((block, table_grid))
}

fn has_cell_wrap_cue(prev_col0: &str, curr_col0: &str) -> bool {
    let prev = prev_col0.trim();
    let curr = curr_col0.trim();
    if prev.is_empty() || curr.is_empty() {
        return false;
    }
    if prev.ends_with(['/', '、', ',', '，', '-', ':', '：', '(', '（'])
        || curr.starts_with([')', '）', ']', '】', '、', ',', '，', '.', '。'])
    {
        return true;
    }
    let open_parens = prev
        .chars()
        .filter(|&c| matches!(c, '(' | '（' | '[' | '【'))
        .count();
    let close_parens = prev
        .chars()
        .filter(|&c| matches!(c, ')' | '）' | ']' | '】'))
        .count();
    open_parens > close_parens
}

fn project_cell_intervals(rows: &[&[MergedSegment]], shrink: f64) -> Vec<(f64, f64)> {
    let mut projected = Vec::new();
    for cells in rows {
        for cell in *cells {
            let inset = shrink.min(cell.width() * 0.15);
            let s = cell.left + inset;
            let e = (cell.right - inset).max(s + 1.0);
            projected.push((s, e));
        }
    }
    projected
}

pub(crate) fn cluster_x_tracks(
    mut projected: Vec<(f64, f64)>,
    track_merge_tol: f64,
) -> Vec<ColumnTrack> {
    projected.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
    let mut tracks: Vec<ColumnTrack> = Vec::new();
    for (s, e) in projected {
        if let Some(last) = tracks.last_mut() {
            if s <= last.max_x + track_merge_tol {
                last.max_x = last.max_x.max(e);
                last.min_x = last.min_x.min(s);
                continue;
            }
        }
        tracks.push(ColumnTrack {
            min_x: s,
            max_x: e,
            lefts: Vec::new(),
            centers: Vec::new(),
            rights: Vec::new(),
        });
    }
    tracks
}

pub(crate) fn format_tsv_rows(rows: &[Vec<String>]) -> String {
    rows.iter()
        .map(|row| {
            row.iter()
                .map(|cell| {
                    cell.trim()
                        .replace(['\t', '\r', '\n'], " ")
                        .trim()
                        .to_string()
                })
                .collect::<Vec<_>>()
                .join("\t")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn assign_column_track(cell: &MergedSegment, tracks: &[ColumnTrack]) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for (idx, track) in tracks.iter().enumerate() {
        let ov = (cell.right.min(track.max_x) - cell.left.max(track.min_x)).max(0.0);
        if ov > 0.0 {
            let score = ov;
            if best.is_none_or(|(_, best_ov)| score > best_ov) {
                best = Some((idx, score));
            }
        }
    }
    if let Some((idx, _)) = best {
        return Some(idx);
    }
    // 允许存在极小像素误差但中心距最接近某轨道的情况。
    let cx = cell.center_x();
    tracks
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            let ac = ((a.min_x + a.max_x) * 0.5 - cx).abs();
            let bc = ((b.min_x + b.max_x) * 0.5 - cx).abs();
            ac.total_cmp(&bc)
        })
        .map(|(idx, _)| idx)
}

pub(crate) fn is_axis_aligned(values: &[f64], tol: f64) -> bool {
    if values.len() < 2 {
        return true;
    }
    let mut sorted = values.to_vec();
    let med = median_f64(&mut sorted);
    let matches = values.iter().filter(|&&v| (v - med).abs() <= tol).count();
    matches * 10 >= values.len() * 7
}

pub(crate) fn is_two_column_prose(
    row_cells: &[Vec<MergedSegment>],
    col_widths: &[Vec<f64>],
    median_row_gap: f64,
    metrics: Metrics,
) -> bool {
    let mut w0 = col_widths[0].clone();
    let mut w1 = col_widths[1].clone();
    let med0 = median_f64(&mut w0);
    let med1 = median_f64(&mut w1);
    let both_wide = med0 >= 8.5 * metrics.line_height && med1 >= 8.5 * metrics.line_height;
    let tight_lines = median_row_gap <= 0.70 * metrics.line_height;
    if !both_wide || !tight_lines {
        return false;
    }
    // 若仅有 2 行宽栏（例如典型双栏长段前两行）直接判为双栏散文；
    // 若行数较多，仍允许全篇都是短键或带数据数字的结构化对比表通过。
    if row_cells.len() <= 2 {
        return true;
    }
    let has_table_signals = row_cells.iter().any(|cells| {
        cells
            .iter()
            .any(|cell| is_short_numeric_or_metric(&cell.text))
    });
    !has_table_signals
}

fn is_short_numeric_or_metric(text: &str) -> bool {
    let t = text.trim();
    t.len() <= 20 && t.chars().any(|c| c.is_ascii_digit()) && !t.contains(". ") && !t.contains('。')
}

pub(crate) fn format_md_row(cells: &[String]) -> String {
    let escaped: Vec<String> = cells
        .iter()
        .map(|cell| cell.trim().replace('|', "\\|"))
        .collect();
    format!("| {} |", escaped.join(" | "))
}

// ============================================================================
// 规则 3 / 4 / 6 / 7 / 8：文本合并、分栏切分、列表/代码/键值对辅助识别
// ============================================================================

/// 合并自然换行的上下两行段落文本。
pub(crate) fn join_wrapped_prose(acc: &mut String, next_line: &str) {
    let next = next_line.trim();
    if next.is_empty() {
        return;
    }
    while acc.ends_with(' ') {
        acc.pop();
    }
    if acc.is_empty() {
        acc.push_str(next);
        return;
    }

    // 英文跨行连字符断词回接：`implemen-` + `tation` -> `implementation`
    // 仅当末尾连字符前的最后一个空白分隔 token 全为 >=2 个纯 ASCII 字母时才拆掉连字符，
    // 保护 `UTF-8` 与 `feat/cli-eis331-1600hz-rational8` 等 kebab-case 分支/路径名。
    if acc.ends_with('-') && !acc.ends_with("--") {
        let stem = &acc[..acc.len() - 1];
        let last_token = stem.split_whitespace().next_back().unwrap_or("");
        let is_plain_alpha_prefix =
            last_token.len() >= 2 && last_token.bytes().all(|b| b.is_ascii_alphabetic());
        let next_first = next.chars().next();
        if is_plain_alpha_prefix && next_first.is_some_and(|c| c.is_ascii_lowercase()) {
            acc.pop();
            acc.push_str(next);
            return;
        }
    }

    let left_last = acc.chars().next_back().unwrap();
    let right_first = next.chars().next().unwrap();
    let both_cjk = is_cjk_char(left_last) && is_cjk_char(right_first);
    let no_space = both_cjk
        || is_fullwidth_cjk_punct(left_last)
        || is_fullwidth_cjk_punct(right_first)
        || is_attaching_closing_punct(right_first)
        || is_opening_bracket_or_quote(left_last)
        || (is_tight_connector(left_last) && !acc.ends_with("--"))
        || (is_tight_connector(right_first) && !next.starts_with("--") && !next.starts_with("/ "))
        || (is_cjk_char(left_last) && is_opening_bracket_or_quote(right_first));

    if !no_space {
        acc.push(' ');
    }
    acc.push_str(next);
}

fn split_at_gap(
    indices: &[usize],
    boxes: &[LayoutBox],
    axis: usize,
    minimum: f64,
    accepts: impl Fn(&[usize], &[usize]) -> bool,
) -> Option<(Vec<usize>, Vec<usize>)> {
    if indices.len() < 2 {
        return None;
    }
    let mut ordered = indices.to_vec();
    ordered.sort_by(|&a, &b| {
        let sa = if axis == 0 {
            boxes[a].left
        } else {
            boxes[a].top
        };
        let sb = if axis == 0 {
            boxes[b].left
        } else {
            boxes[b].top
        };
        sa.total_cmp(&sb).then_with(|| a.cmp(&b))
    });
    let mut end = if axis == 0 {
        boxes[ordered[0]].right
    } else {
        boxes[ordered[0]].bottom
    };
    let mut largest = minimum;
    let mut cut = None;
    for (at, &idx) in ordered.iter().enumerate().skip(1) {
        let start = if axis == 0 {
            boxes[idx].left
        } else {
            boxes[idx].top
        };
        let finish = if axis == 0 {
            boxes[idx].right
        } else {
            boxes[idx].bottom
        };
        let gap = start - end;
        if gap > largest && accepts(&ordered[..at], &ordered[at..]) {
            cut = Some(at);
            largest = gap;
        }
        end = end.max(finish);
    }
    let after = ordered.split_off(cut?);
    Some((ordered, after))
}

fn separate_columns(
    left: &[usize],
    right: &[usize],
    boxes: &[LayoutBox],
    metrics: Metrics,
) -> bool {
    let left_rows = cluster_visual_rows(left, boxes, metrics);
    let right_rows = cluster_visual_rows(right, boxes, metrics);
    let shorter = left_rows.len().min(right_rows.len());
    let longer = left_rows.len().max(right_rows.len());
    if shorter < 2 || shorter * 5 < longer * 2 {
        return false;
    }
    let top = min_coord(left, boxes, 1).max(min_coord(right, boxes, 1));
    let bottom = max_coord(left, boxes, 1).min(max_coord(right, boxes, 1));
    bottom - top >= metrics.line_height
        && [left, right].into_iter().all(|column| {
            let mut widths: Vec<f64> = column.iter().map(|&idx| boxes[idx].width()).collect();
            median_f64(&mut widths) >= 2.0 * metrics.line_height
        })
}

fn is_standalone_list_marker(text: &str) -> bool {
    let t = text.trim();
    if matches!(
        t,
        "-" | "•" | "·" | "*" | "▪" | "◦" | "▸" | "►" | "✓" | "✔" | "[ ]" | "[x]" | "[X]"
    ) {
        return true;
    }
    if let Some(stem) = t.strip_suffix(['.', ')', '）', '、']) {
        let stem = stem.strip_prefix(['(', '（']).unwrap_or(stem);
        return !stem.is_empty()
            && stem.len() <= 4
            && (stem.chars().all(|c| c.is_ascii_digit())
                || stem
                    .chars()
                    .all(|c| "一二三四五六七八九十零百千万".contains(c)));
    }
    false
}

fn is_list_item_start(text: &str) -> bool {
    let t = text.trim_start();
    if t.is_empty() {
        return false;
    }
    // 符号列表前缀
    if [
        "• ", "· ", "▪ ", "◦ ", "▸ ", "► ", "✓ ", "✔ ", "[ ] ", "[x] ", "[X] ",
    ]
    .iter()
    .any(|prefix| t.starts_with(prefix))
    {
        return true;
    }
    if (t.starts_with("- ") || t.starts_with("* ")) && t.len() > 2 {
        return true;
    }
    // 无空格紧密项目符号（例如 OCR 把 `•文字` 连在一起）
    if let Some(first) = t.chars().next() {
        if matches!(first, '•' | '▪' | '◦' | '▸' | '►') && t.chars().nth(1).is_some() {
            return true;
        }
    }
    // 数字序号：1. / 1) / (1) / （1） / 1、
    if let Some(rest) = t.strip_prefix('(').or_else(|| t.strip_prefix('（')) {
        if let Some((num, tail)) = rest.split_once([')', '）']) {
            if !num.is_empty()
                && num.len() <= 3
                && num.chars().all(|c| c.is_ascii_digit())
                && !tail.trim().is_empty()
            {
                return true;
            }
        }
    }
    let digits_end = t
        .char_indices()
        .take_while(|(_, c)| c.is_ascii_digit())
        .last()
        .map(|(i, c)| i + c.len_utf8());
    if let Some(end) = digits_end {
        if end <= 4 {
            let after_num = &t[end..];
            if let Some(rest) = after_num
                .strip_prefix(". ")
                .or_else(|| after_num.strip_prefix(") "))
                .or_else(|| after_num.strip_prefix('、'))
            {
                if !rest.trim().is_empty() {
                    return true;
                }
            }
        }
    }
    // 中文顿号序号：`一、` `二、`
    for prefix_ch in ['一', '二', '三', '四', '五', '六', '七', '八', '九', '十'] {
        if let Some(rest) = t.strip_prefix(prefix_ch).and_then(|s| s.strip_prefix('、')) {
            if !rest.trim().is_empty() {
                return true;
            }
        }
    }
    false
}

fn is_key_value_line(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() || t.chars().count() > 64 || t.contains("://") {
        return false;
    }
    let Some((key, val)) = t.split_once('：').or_else(|| t.split_once(": ")) else {
        return false;
    };
    let key = key.trim();
    let val = val.trim();
    !key.is_empty()
        && !val.is_empty()
        && key.chars().count() <= 20
        && !key.contains('。')
        && !key.contains(". ")
        && !has_code_syntax(t)
}

fn ends_with_sentence_terminator(text: &str) -> bool {
    let t = text.trim_end();
    t.chars().next_back().is_some_and(|c| {
        matches!(
            c,
            '.' | '!' | '?' | '。' | '！' | '？' | '…' | '"' | '”' | '」' | ')'
        ) && !(c == '.' && t.split_whitespace().last().is_some_and(|w| w.len() <= 3))
    })
}

fn has_code_syntax(text: &str) -> bool {
    let text = text.trim();
    if text.is_empty() {
        return false;
    }
    matches!(text, "{" | "}" | "[" | "]" | "}," | "],")
        || text.contains("\":")
        || text.contains("$(")
        || text.contains("\"$")
        || text.contains("->")
        || text.contains("=>")
        || text.contains("::")
        || (text.contains('(') && text.ends_with(['{', ':', ';']))
        || ((text.starts_with("if ")
            || text.starts_with("for ")
            || text.starts_with("while ")
            || text.starts_with("fn ")
            || text.starts_with("pub fn ")
            || text.starts_with("def ")
            || text.starts_with("class "))
            && text.ends_with(['{', ':']))
        || [
            "fn ",
            "pub ",
            "let ",
            "const ",
            "def ",
            "class ",
            "import ",
            "return ",
            "export ",
            "SELECT ",
            "FROM ",
            "WHERE ",
            "GROUP BY ",
            "ORDER BY ",
            "$ ",
        ]
        .iter()
        .any(|keyword| text.starts_with(keyword))
        || text.split_once('=').is_some_and(|(left, right)| {
            !right.trim().is_empty()
                && left.split_ascii_whitespace().last().is_some_and(|name| {
                    name.as_bytes()
                        .first()
                        .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_')
                        && name
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || b"_[]".contains(&byte))
                })
        })
}

// ============================================================================
// 基础几何工具
// ============================================================================

#[inline]
fn horizontal_overlap(a: &LayoutBox, b: &LayoutBox) -> f64 {
    horizontal_overlap_coords(a.left, a.right, b.left, b.right)
}

#[inline]
fn horizontal_overlap_coords(a_left: f64, a_right: f64, b_left: f64, b_right: f64) -> f64 {
    (a_right.min(b_right) - a_left.max(b_left)).max(0.0)
}

#[inline]
fn vertical_overlap(a: &LayoutBox, b: &LayoutBox) -> f64 {
    (a.bottom.min(b.bottom) - a.top.max(b.top)).max(0.0)
}

fn row_top(row: &[usize], boxes: &[LayoutBox]) -> f64 {
    row.iter()
        .map(|&i| boxes[i].top)
        .fold(f64::INFINITY, f64::min)
}

fn row_bottom(row: &[usize], boxes: &[LayoutBox]) -> f64 {
    row.iter()
        .map(|&i| boxes[i].bottom)
        .fold(f64::NEG_INFINITY, f64::max)
}

fn min_coord(indices: &[usize], boxes: &[LayoutBox], axis: usize) -> f64 {
    indices
        .iter()
        .map(|&i| {
            if axis == 0 {
                boxes[i].left
            } else {
                boxes[i].top
            }
        })
        .fold(f64::INFINITY, f64::min)
}

fn max_coord(indices: &[usize], boxes: &[LayoutBox], axis: usize) -> f64 {
    indices
        .iter()
        .map(|&i| {
            if axis == 0 {
                boxes[i].right
            } else {
                boxes[i].bottom
            }
        })
        .fold(f64::NEG_INFINITY, f64::max)
}

pub(crate) fn median_f64(values: &mut [f64]) -> f64 {
    debug_assert!(!values.is_empty());
    let middle = (values.len() - 1) / 2;
    *values.select_nth_unstable_by(middle, f64::total_cmp).1
}

fn percentile_low(values: &mut [f64]) -> f64 {
    debug_assert!(!values.is_empty());
    values.sort_by(f64::total_cmp);
    values[values.len() / 5]
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn spatial_order_ignores_minor_pixel_jitter_left_to_right_top_to_bottom() {
        // 输入顺序刻意打乱，并加入 2-3px Y/X 抖动
        let boxes = vec![
            bx(3, "bottom-right", 210.0, 62.0, 110.0, 22.0),
            bx(1, "top-right", 212.0, 22.5, 95.0, 22.0),
            bx(2, "bottom-left", 21.0, 60.0, 110.0, 22.0),
            bx(0, "top-left", 20.0, 20.0, 90.0, 22.0),
        ];
        let result = format_selection(&boxes, SelectionOrder::Spatial);
        assert_eq!(result.ordered_ids, vec![0, 1, 2, 3]);
    }

    #[test]
    fn merges_horizontal_splits_from_spaces_quotes_and_punctuation_in_cjk_and_english() {
        let boxes = vec![
            bx(0, "她说", 20.0, 20.0, 40.0, 22.0),
            bx(1, "“", 64.0, 21.0, 10.0, 22.0),
            bx(2, "使用", 76.0, 20.0, 42.0, 22.0),
            bx(3, "Rust", 125.0, 20.0, 46.0, 22.0),
            bx(4, "2026", 178.0, 20.0, 46.0, 22.0),
            bx(5, "”", 226.0, 21.0, 10.0, 22.0),
            bx(6, "很稳。", 238.0, 20.0, 58.0, 22.0),
            bx(7, "He said", 20.0, 56.0, 72.0, 22.0),
            bx(8, "\"", 99.0, 56.0, 8.0, 22.0),
            bx(9, "fast", 110.0, 56.0, 36.0, 22.0),
            bx(10, "mode", 154.0, 56.0, 48.0, 22.0),
            bx(11, "\"", 204.0, 56.0, 8.0, 22.0),
            bx(12, ",", 213.0, 56.0, 6.0, 22.0),
            bx(13, "then", 226.0, 56.0, 42.0, 22.0),
            bx(14, "left.", 276.0, 56.0, 42.0, 22.0),
        ];
        let blocks = group_document(&boxes);
        assert_eq!(blocks.len(), 1);
        assert_eq!(
            blocks[0].text,
            "她说“使用 Rust 2026”很稳。He said \"fast mode\", then left."
        );
    }

    #[test]
    fn wrapped_lines_with_internal_quote_splits_stay_in_one_paragraph() {
        // 原生排版此前只要某行 >1 个小框就会在段落分组里打断：验证现在合并为完整一段！
        let boxes = vec![
            bx(
                0,
                "第一行完整文字从这里开始并自然折行到",
                20.0,
                10.0,
                360.0,
                22.0,
            ),
            bx(1, "第二行遇到", 20.0, 38.0, 110.0, 22.0),
            bx(2, "“引号切分”", 136.0, 38.0, 100.0, 22.0),
            bx(3, "后继续向后延伸并准备", 242.0, 39.0, 210.0, 22.0),
            bx(4, "第三行正常收尾。", 20.0, 66.0, 180.0, 22.0),
        ];
        let blocks = group_document(&boxes);
        assert_eq!(blocks.len(), 1);
        assert_eq!(
            blocks[0].text,
            "第一行完整文字从这里开始并自然折行到第二行遇到“引号切分”后继续向后延伸并准备第三行正常收尾。"
        );
        assert_eq!(blocks[0].format, DetectedFormat::Paragraph);
    }

    #[test]
    fn merges_english_wrapped_lines_and_handles_soft_hyphenation() {
        let boxes = vec![
            bx(
                0,
                "Clippy reconstructs fragmented implemen-",
                20.0,
                10.0,
                360.0,
                20.0,
            ),
            bx(
                1,
                "tation details cleanly while keeping UTF-",
                20.0,
                36.0,
                360.0,
                20.0,
            ),
            bx(2, "8 boundaries intact.", 20.0, 62.0, 190.0, 20.0),
        ];
        let result = format_selection(&boxes, SelectionOrder::Spatial);
        assert_eq!(result.format, DetectedFormat::Paragraph);
        assert_eq!(
            result.text,
            "Clippy reconstructs fragmented implementation details cleanly while keeping UTF-8 boundaries intact."
        );
    }

    #[test]
    fn detects_and_renders_markdown_table_for_aligned_grid_with_jitter() {
        let boxes = vec![
            bx(0, "Model", 40.0, 10.0, 60.0, 20.0),
            bx(1, "Latency", 221.0, 11.5, 72.0, 20.0),
            bx(2, "Quota", 418.0, 10.0, 58.0, 20.0),
            bx(3, "gemma4", 41.0, 44.0, 74.0, 20.0),
            bx(4, "1.4s", 220.0, 45.0, 42.0, 20.0),
            bx(5, "3,000/day", 420.0, 43.0, 92.0, 20.0),
            bx(6, "glm|pro", 39.0, 78.0, 70.0, 20.0),
            bx(7, "1.1s", 222.0, 77.5, 42.0, 20.0),
            bx(8, "3,800/day", 419.0, 79.0, 92.0, 20.0),
        ];
        let result = format_selection(&boxes, SelectionOrder::Spatial);
        assert_eq!(
            result.format,
            DetectedFormat::MarkdownTable { rows: 3, cols: 3 }
        );
        assert_eq!(
            result.text,
            "| Model | Latency | Quota |\n| --- | --- | --- |\n| gemma4 | 1.4s | 3,000/day |\n| glm\\|pro | 1.1s | 3,800/day |"
        );
    }

    #[test]
    fn two_column_spec_table_renders_markdown_while_two_column_prose_stays_two_paragraphs() {
        // 场景 A：左列短键 + 右列说明的双列表格
        let table_boxes = vec![
            bx(0, "Option", 20.0, 10.0, 66.0, 20.0),
            bx(1, "Description", 160.0, 10.0, 110.0, 20.0),
            bx(2, "Spatial", 20.0, 42.0, 64.0, 20.0),
            bx(
                3,
                "Sort left-to-right, top-to-bottom",
                160.0,
                42.0,
                280.0,
                20.0,
            ),
            bx(4, "Click", 20.0, 74.0, 48.0, 20.0),
            bx(5, "Preserve Ctrl+click sequence", 160.0, 74.0, 250.0, 20.0),
        ];
        let table = format_selection(&table_boxes, SelectionOrder::Spatial);
        assert_eq!(
            table.format,
            DetectedFormat::MarkdownTable { rows: 3, cols: 2 }
        );
        assert!(table.text.contains("| Option | Description |"));

        // 场景 B：双栏正文（两列均宽且紧凑行距）不能误判成表格
        let prose_boxes = vec![
            bx(
                0,
                "Left column first paragraph line",
                20.0,
                10.0,
                260.0,
                20.0,
            ),
            bx(1, "Right column begins another", 420.0, 10.0, 260.0, 20.0),
            bx(2, "continues cleanly down here.", 20.0, 38.0, 230.0, 20.0),
            bx(3, "topic on the right side.", 420.0, 39.0, 230.0, 20.0),
        ];
        let prose_blocks = group_document(&prose_boxes);
        assert_eq!(prose_blocks.len(), 2);
        assert_eq!(prose_blocks[0].box_ids, vec![0, 2]);
        assert_eq!(prose_blocks[1].box_ids, vec![1, 3]);
        assert_eq!(prose_blocks[0].format, DetectedFormat::Paragraph);
    }

    #[test]
    fn mixed_page_extracts_heading_paragraph_table_and_footnote() {
        let boxes = vec![
            bx(0, "Release Summary", 20.0, 10.0, 260.0, 38.0),
            bx(
                1,
                "Performance metrics measured on Linux x86_64",
                20.0,
                60.0,
                420.0,
                20.0,
            ),
            bx(
                2,
                "during offline inference tests.",
                20.0,
                86.0,
                250.0,
                20.0,
            ),
            bx(3, "Metric", 20.0, 130.0, 70.0, 20.0),
            bx(4, "Value", 220.0, 130.0, 60.0, 20.0),
            bx(5, "Idle RSS", 20.0, 162.0, 80.0, 20.0),
            bx(6, "21 MiB", 220.0, 162.0, 68.0, 20.0),
            bx(
                7,
                "Measured without GPU acceleration.",
                20.0,
                210.0,
                310.0,
                20.0,
            ),
        ];
        let blocks = group_document(&boxes);
        assert_eq!(blocks.len(), 4, "{blocks:?}");
        assert_eq!(blocks[0].text, "Release Summary");
        assert_eq!(
            blocks[1].text,
            "Performance metrics measured on Linux x86_64 during offline inference tests."
        );
        assert_eq!(
            blocks[2].format,
            DetectedFormat::MarkdownTable { rows: 2, cols: 2 }
        );
        assert_eq!(blocks[3].text, "Measured without GPU acceleration.");
    }

    #[test]
    fn preserves_bulleted_and_numbered_lists_with_wrapped_continuations() {
        let boxes = vec![
            bx(0, "1.", 20.0, 10.0, 18.0, 20.0),
            bx(
                1,
                "Hold Ctrl to select multiple boxes",
                48.0,
                10.0,
                260.0,
                20.0,
            ),
            bx(2, "in your exact click order.", 48.0, 36.0, 190.0, 20.0),
            bx(
                3,
                "2. Drag a marquee box on the image.",
                20.0,
                64.0,
                290.0,
                20.0,
            ),
        ];
        let result = format_selection(&boxes, SelectionOrder::Spatial);
        assert_eq!(result.format, DetectedFormat::List);
        assert_eq!(
            result.text,
            "1. Hold Ctrl to select multiple boxes in your exact click order.\n2. Drag a marquee box on the image."
        );
    }

    #[test]
    fn code_block_preserves_newlines_and_reconstructs_indentation() {
        let boxes = vec![
            bx(0, "fn sample() {", 20.0, 10.0, 140.0, 20.0),
            bx(1, "let ready = true;", 44.0, 36.0, 170.0, 20.0),
            bx(2, "}", 20.0, 62.0, 14.0, 20.0),
        ];
        let result = format_selection(&boxes, SelectionOrder::Spatial);
        assert_eq!(result.format, DetectedFormat::CodeBlock);
        assert_eq!(result.text, "fn sample() {\n  let ready = true;\n}");
    }

    #[test]
    fn stacked_key_value_pairs_stay_newline_separated() {
        let boxes = vec![
            bx(0, "Name: Clippy", 20.0, 10.0, 130.0, 20.0),
            bx(1, "Version: v2.0.0", 20.0, 36.0, 150.0, 20.0),
            bx(2, "引擎：PP-OCRv6", 20.0, 62.0, 145.0, 20.0),
        ];
        let result = format_selection(&boxes, SelectionOrder::Spatial);
        assert_eq!(result.format, DetectedFormat::KeyValue);
        assert_eq!(result.text, "Name: Clippy\nVersion: v2.0.0\n引擎：PP-OCRv6");
    }

    #[test]
    fn click_order_strictly_preserves_user_sequence_with_smart_neighbor_joins() {
        let b2 = bx(2, "Tail section.", 20.0, 220.0, 120.0, 20.0);
        let b0 = bx(0, "First", 20.0, 10.0, 48.0, 20.0);
        let b1 = bx(1, "segment", 74.0, 10.0, 80.0, 20.0);
        // 用户按 2 -> 0 -> 1 顺序 Ctrl+点击
        let result = format_selection(&[b2, b0, b1], SelectionOrder::ClickOrder);
        assert_eq!(result.ordered_ids, vec![2, 0, 1]);
        assert_eq!(result.format, DetectedFormat::ClickSequence);
        assert_eq!(result.text, "Tail section.\n\nFirst segment");
    }

    #[test]
    fn preserves_three_column_multiline_table_with_centered_headers_and_inline_fragments() {
        // 复现真实 7×3 对比表：同行代码块碎片、多行折行、以及首列垂直居中导致的子行留空。
        let boxes = vec![
            // Row 0: Header
            bx(0, "维度", 20.0, 20.0, 40.0, 18.0),
            bx(1, "ROS 2 DDS (Fast/Cyclone)", 210.0, 20.0, 180.0, 18.0),
            bx(2, "iceoryx2 SHM (原生 POD)", 450.0, 20.0, 175.0, 18.0),
            // Row 1: 通信范围 (Col 2 折行 2 行)
            bx(3, "通信范围", 20.0, 56.0, 66.0, 18.0),
            bx(4, "单机 + 跨机 (以太网 / Wi-Fi)", 210.0, 56.0, 185.0, 18.0),
            bx(
                5,
                "仅限单机跨进程 (跨机需借桥接/网",
                450.0,
                56.0,
                210.0,
                18.0,
            ),
            bx(6, "关)", 450.0, 78.0, 26.0, 18.0),
            // Row 2: 典型延迟与抖动 (Col 0 垂直居中停在第二子行)
            bx(
                7,
                "数十 ~ 数百 μs; 高负载下易出现毫秒",
                210.0,
                114.0,
                210.0,
                18.0,
            ),
            bx(8, "亚微秒 ~ 数微秒; 无锁数据面,", 450.0, 114.0, 195.0, 18.0),
            bx(9, "典型延迟与抖动", 20.0, 136.0, 108.0, 18.0),
            bx(
                10,
                "级尾延迟 (内核中断、UDP 分片、重",
                210.0,
                136.0,
                210.0,
                18.0,
            ),
            bx(11, "P99/P999 尾延迟极其平稳", 450.0, 136.0, 175.0, 18.0),
            bx(12, "传、锁竞争)", 210.0, 158.0, 76.0, 18.0),
            // Row 3: 大载荷传输 (3 列全部折行，Col 1 含短碎片)
            bx(
                13,
                "大载荷传输 (如双目 2.76 MB 图 /",
                20.0,
                194.0,
                170.0,
                18.0,
            ),
            bx(
                14,
                "UDP 易 IP 分片丢包、吃满 CPU 序列",
                210.0,
                194.0,
                210.0,
                18.0,
            ),
            bx(
                15,
                "传输耗时基本与载荷大小无关 (只传",
                450.0,
                194.0,
                210.0,
                18.0,
            ),
            bx(16, "点云)", 20.0, 216.0, 38.0, 18.0),
            bx(17, "化与拷贝; 需调大", 210.0, 216.0, 110.0, 18.0),
            bx(
                18,
                "句柄偏移), 几乎零 CPU 拷贝开销",
                450.0,
                216.0,
                195.0,
                18.0,
            ),
            bx(19, "rmem_max/wmem_max", 210.0, 238.0, 140.0, 18.0),
            // Row 4: 数据类型与 ABI
            bx(20, "数据类型与 ABI", 20.0, 274.0, 108.0, 18.0),
            bx(21, "IDL + CDR 编码; 天然支持", 210.0, 274.0, 165.0, 18.0),
            bx(
                22,
                "强要求定长 trivially_copyable",
                450.0,
                274.0,
                195.0,
                18.0,
            ),
            bx(23, "std::vector/std::string", 210.0, 296.0, 140.0, 18.0),
            bx(24, "变长结", 364.0, 296.0, 44.0, 18.0),
            bx(
                25,
                "standard_layout POD (或定长字节",
                450.0,
                296.0,
                210.0,
                18.0,
            ),
            bx(26, "构、跨端序、跨编译器版本", 210.0, 318.0, 165.0, 18.0),
            bx(
                27,
                "切片); 收发两端须严格锁定内存布",
                450.0,
                318.0,
                210.0,
                18.0,
            ),
            // Row 5: QoS 能力 (同行多碎片：时: enable_safe_overflow + (满时)
            bx(28, "QoS 能力", 20.0, 354.0, 68.0, 18.0),
            bx(29, "极丰富: RELIABLE 重", 210.0, 354.0, 145.0, 18.0),
            bx(30, "精简而实用", 450.0, 354.0, 82.0, 18.0),
            bx(
                31,
                "传、TRANSIENT_LOCAL、DEADLINE",
                210.0,
                376.0,
                200.0,
                18.0,
            ),
            bx(32, "时: enable_safe_overflow", 450.0, 376.0, 150.0, 18.0),
            bx(33, "(满时", 616.0, 376.0, 38.0, 18.0),
            bx(34, "、", 210.0, 398.0, 12.0, 18.0),
            bx(35, "LIVELINESS、复杂流控", 238.0, 398.0, 140.0, 18.0),
            bx(
                36,
                "丢最旧帧不阻塞发布者), history_size",
                450.0,
                398.0,
                210.0,
                18.0,
            ),
            // Row 6: 发现与运维
            bx(37, "发现与运维", 20.0, 434.0, 82.0, 18.0),
            bx(
                38,
                "跨机自动发现很方便, 但局域网多车/",
                210.0,
                434.0,
                210.0,
                18.0,
            ),
            bx(
                39,
                "本地文件系统瞬间发现、零网络干",
                450.0,
                434.0,
                210.0,
                18.0,
            ),
            bx(
                40,
                "笔记本易组播风暴、串话题、受防",
                210.0,
                456.0,
                210.0,
                18.0,
            ),
            bx(
                41,
                "扰; 但需注意 root_path 一致性",
                450.0,
                456.0,
                195.0,
                18.0,
            ),
        ];
        let blocks = group_document(&boxes);
        assert_eq!(blocks.len(), 1, "整个 3 列表格不应被切裂: {blocks:#?}");
        assert_eq!(
            blocks[0].format,
            DetectedFormat::MarkdownTable { rows: 7, cols: 3 }
        );
        assert!(blocks[0].text.contains("iceoryx2 SHM (原生 POD)"));
        assert!(blocks[0].text.contains("典型延迟与抖动"));
        assert!(blocks[0].text.contains("enable_safe_overflow"));
        assert!(blocks[0].text.contains("LIVELINESS、复杂流控"));
        let grid = extract_table_grid(&boxes).expect("应保留完整 7×3 TableGrid");
        assert_eq!(grid.row_bands.len(), 7);
        assert_eq!(grid.col_tracks.len(), 3);
    }

    #[test]
    fn preserves_four_column_centered_repo_table_and_mixed_wraps() {
        // 复现 4×4 垂直居中多行仓库表（共 13 个视觉行）：
        // 验证：1）多行折行不再稀释多格行比例导致误拒；2）kebab-case 连字符完整保留；3）中英文跨行自动补空格；
        // 4）表头右侧游离图标 `…` 不污染表头文本。
        let boxes = vec![
            // Row 0: 表头 + 右侧操作图标噪声
            bx(0, "仓库", 20.0, 20.0, 34.0, 16.0),
            bx(1, "当前分支", 145.0, 20.0, 56.0, 16.0),
            bx(2, "最新提交", 325.0, 20.0, 56.0, 16.0),
            bx(3, "说明", 400.0, 20.0, 32.0, 16.0),
            bx(4, "…", 570.0, 20.0, 12.0, 16.0),
            // Row 1: stabilization (3 视觉行，Col 0..2 居中停在第 2 子行)
            bx(
                5,
                "将原有 19 项 WIP 修改归档至本地分支",
                400.0,
                56.0,
                176.0,
                16.0,
            ),
            bx(6, "stabilization", 36.0, 75.0, 76.0, 16.0),
            bx(7, "feat/x5-native-cuda-rms", 145.0, 75.0, 146.0, 16.0),
            bx(8, "362890f", 325.0, 75.0, 48.0, 16.0),
            bx(9, "archive/wip-abi3-multiprofile", 400.0, 75.0, 165.0, 16.0),
            bx(
                10,
                "(498b63e)，主检查分支恢复干净",
                400.0,
                94.0,
                158.0,
                16.0,
            ),
            // Row 2: rscalib (5 视觉行，Col 0..2 居中停在第 3 子行)
            bx(
                11,
                "纯 CPU 构建与 CTest 通过; 补充 120",
                400.0,
                124.0,
                170.0,
                16.0,
            ),
            bx(12, "fps batch2 导出 docstring", 400.0, 143.0, 146.0, 16.0),
            bx(13, "rscalib", 36.0, 162.0, 48.0, 16.0),
            bx(14, "feat/rs-td-cpu-gpu-unified", 145.0, 162.0, 156.0, 16.0),
            bx(15, "863ebf9", 325.0, 162.0, 48.0, 16.0),
            bx(
                16,
                "(export_diagnostic_frames.py) 与",
                400.0,
                162.0,
                172.0,
                16.0,
            ),
            bx(17, "1600 Hz IMU 配置", 400.0, 181.0, 110.0, 16.0),
            bx(18, "(imu_rdkx5_1600hz.yaml)", 400.0, 200.0, 138.0, 16.0),
            // Row 3: motioncal-studio (4 视觉行，Col 1 折成 2 行且尾含连字符)
            bx(
                19,
                "基线提交 2554c6c 上完成 ABI v4 /",
                400.0,
                230.0,
                166.0,
                16.0,
            ),
            bx(20, "motioncal-studio", 36.0, 249.0, 96.0, 16.0),
            bx(21, "feat/cli-eis331-1600hz-", 145.0, 249.0, 136.0, 16.0),
            bx(22, "c4cbcbd", 325.0, 249.0, 48.0, 16.0),
            bx(
                23,
                "1600 Hz / rational8 / Stage 1 /",
                400.0,
                249.0,
                162.0,
                16.0,
            ),
            bx(24, "rational8", 145.0, 268.0, 56.0, 16.0),
            bx(
                25,
                "TD_native / 特征点抖动 / 独立 CLI 与",
                400.0,
                268.0,
                172.0,
                16.0,
            ),
            bx(26, "文档", 400.0, 287.0, 28.0, 16.0),
        ];

        let blocks = group_document(&boxes);
        assert_eq!(blocks.len(), 1, "4×4 多行表不应被切裂: {blocks:#?}");
        assert_eq!(
            blocks[0].format,
            DetectedFormat::MarkdownTable { rows: 4, cols: 4 }
        );
        assert!(blocks[0]
            .text
            .contains("| 仓库 | 当前分支 | 最新提交 | 说明 |"));
        assert!(!blocks[0].text.contains("说明…"));
        assert!(blocks[0]
            .text
            .contains("本地分支 archive/wip-abi3-multiprofile (498b63e)，主检查分支恢复干净"));
        assert!(blocks[0].text.contains("rscalib"));
        assert!(blocks[0].text.contains("(imu_rdkx5_1600hz.yaml)"));
        assert!(blocks[0]
            .text
            .contains("| motioncal-studio | feat/cli-eis331-1600hz-rational8 | c4cbcbd |"));
    }

    #[test]
    fn embedded_multiline_table_between_title_and_footnote_is_not_split() {
        let boxes = vec![
            bx(0, "Repository Summary", 20.0, 10.0, 180.0, 18.0),
            bx(1, "Repo", 20.0, 52.0, 42.0, 16.0),
            bx(2, "Branch", 160.0, 52.0, 56.0, 16.0),
            bx(3, "Notes", 320.0, 52.0, 48.0, 16.0),
            bx(4, "clippy", 20.0, 86.0, 46.0, 16.0),
            bx(5, "feat/cli-eis331-", 160.0, 86.0, 110.0, 16.0),
            bx(6, "First wrapped line of", 320.0, 86.0, 145.0, 16.0),
            bx(7, "table-v2", 160.0, 105.0, 62.0, 16.0),
            bx(8, "details inside cell", 320.0, 105.0, 128.0, 16.0),
            bx(9, "third wrapped segment", 320.0, 124.0, 148.0, 16.0),
            bx(10, "rscalib", 20.0, 162.0, 52.0, 16.0),
            bx(11, "main", 160.0, 162.0, 36.0, 16.0),
            bx(12, "Ready for release", 320.0, 162.0, 124.0, 16.0),
            bx(13, "Note: generated locally.", 20.0, 212.0, 180.0, 16.0),
        ];

        let blocks = group_document(&boxes);
        assert_eq!(blocks.len(), 3, "{blocks:#?}");
        assert_eq!(blocks[0].text, "Repository Summary");
        assert_eq!(
            blocks[1].format,
            DetectedFormat::MarkdownTable { rows: 3, cols: 3 }
        );
        assert!(blocks[1].text.contains("feat/cli-eis331-table-v2"));
        assert_eq!(blocks[2].text, "Note: generated locally.");
    }

    #[test]
    fn visual_row_sorting_implements_strict_total_order_on_jitter_chains() {
        let mut boxes = vec![
            // 原非传递环反例：y_jitter = 3.0 时 A=(300,10) < B=(100,14) < C=(200,12) < A
            bx(0, "y-chain-0", 300.0, 10.0, 48.0, 16.0),
            bx(1, "y-chain-1", 200.0, 12.0, 48.0, 16.0),
            bx(2, "y-chain-2", 100.0, 14.0, 48.0, 16.0),
            // X 轴 2px 梯度递减 Y 链，触发原 cmp_left_to_right 非传递环
            bx(3, "x-chain-0", 10.0, 300.0, 48.0, 16.0),
            bx(4, "x-chain-1", 12.0, 200.0, 48.0, 16.0),
            bx(5, "x-chain-2", 14.0, 100.0, 48.0, 16.0),
        ];
        // 扩展到 >= 24 个框以确保触发 smallsort / drift 排序边界检查
        for step in 0..20u32 {
            let i = 6 + step;
            let base_y = 40.0 + f64::from(step % 3) * 2.0 + f64::from(step / 5) * 24.0;
            let base_x = 340.0 - f64::from(step % 5) * 60.0 + f64::from(step % 3) * 1.5;
            boxes.push(bx(i, &format!("cell-{i}"), base_x, base_y, 44.0, 16.0));
        }

        for a in &boxes {
            for b in &boxes {
                assert_eq!(cmp_top_to_bottom(a, b), cmp_top_to_bottom(b, a).reverse());
                assert_eq!(cmp_left_to_right(a, b), cmp_left_to_right(b, a).reverse());
                for c in &boxes {
                    if cmp_top_to_bottom(a, b) != Ordering::Greater
                        && cmp_top_to_bottom(b, c) != Ordering::Greater
                    {
                        assert_ne!(
                            cmp_top_to_bottom(a, c),
                            Ordering::Greater,
                            "cmp_top_to_bottom violated transitivity for ({}, {}, {})",
                            a.id,
                            b.id,
                            c.id
                        );
                    }
                    if cmp_left_to_right(a, b) != Ordering::Greater
                        && cmp_left_to_right(b, c) != Ordering::Greater
                    {
                        assert_ne!(
                            cmp_left_to_right(a, c),
                            Ordering::Greater,
                            "cmp_left_to_right violated transitivity for ({}, {}, {})",
                            a.id,
                            b.id,
                            c.id
                        );
                    }
                }
            }
        }

        let blocks = group_document(&boxes);
        let emitted_ids: usize = blocks.iter().map(|b| b.box_ids.len()).sum();
        assert_eq!(emitted_ids, boxes.len());

        let selection = format_selection(&boxes, SelectionOrder::Spatial);
        assert_eq!(selection.ordered_ids.len(), boxes.len());
    }
}
