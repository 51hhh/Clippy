use super::layout_rules::{group_document, FormattedBlock, LayoutBox};
use super::table_grid::group_document_with_image;
use clippy_ocr_protocol::Line;
use image::RgbaImage;

pub(super) fn group_lines_structured_with_image(
    image: Option<&RgbaImage>,
    lines: &[Line],
) -> Vec<FormattedBlock> {
    let boxes: Vec<LayoutBox> = lines
        .iter()
        .enumerate()
        .map(|(index, line)| LayoutBox::from_quad(index as u32, line.text.as_str(), &line.quad))
        .collect();
    match image {
        Some(img) => group_document_with_image(img, &boxes),
        None => group_document(&boxes),
    }
}

#[cfg(test)]
pub(super) fn group_lines_structured(lines: &[Line]) -> Vec<FormattedBlock> {
    group_lines_structured_with_image(None, lines)
}

#[cfg(test)]
pub(super) fn group_lines(lines: &[Line]) -> Vec<Vec<usize>> {
    group_lines_structured(lines)
        .into_iter()
        .map(|block| block.box_ids.into_iter().map(|id| id as usize).collect())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout_rules::DetectedFormat;

    fn line(x: f64, y: f64, width: f64, height: f64) -> Line {
        Line {
            text: "line".into(),
            quad: [
                [x, y],
                [x + width, y],
                [x + width, y + height],
                [x, y + height],
            ],
            confidence: 0.9,
        }
    }

    #[test]
    fn header_precedes_two_columns_and_each_column_keeps_its_paragraph() {
        let lines = [
            line(20.0, 12.0, 320.0, 24.0),
            line(950.0, 12.0, 100.0, 24.0),
            line(20.0, 98.0, 320.0, 24.0),
            line(620.0, 98.0, 310.0, 24.0),
            line(20.0, 134.0, 240.0, 24.0),
            line(625.0, 135.0, 240.0, 24.0),
        ];
        assert_eq!(group_lines(&lines), [vec![0, 1], vec![2, 4], vec![3, 5]]);
    }

    #[test]
    fn repeated_table_cells_form_markdown_table_in_visual_row_order() {
        let mut lines = Vec::new();
        for row in 0..3 {
            for column in 0..3 {
                lines.push(line(
                    260.0 * f64::from(column),
                    40.0 * f64::from(row),
                    90.0,
                    22.0,
                ));
            }
        }
        let blocks = group_lines_structured(&lines);
        assert_eq!(blocks.len(), 1);
        assert_eq!(
            blocks[0].format,
            DetectedFormat::MarkdownTable { rows: 3, cols: 3 }
        );
        assert_eq!(blocks[0].box_ids, [0, 1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(
            blocks[0]
                .text
                .starts_with("| line | line | line |\n| --- | --- | --- |"),
            "{}",
            blocks[0].text
        );
    }

    #[test]
    fn larger_heading_and_large_paragraph_gap_are_separate() {
        let lines = [
            line(10.0, 0.0, 420.0, 50.0),
            line(10.0, 58.0, 240.0, 24.0),
            line(10.0, 94.0, 260.0, 24.0),
            line(10.0, 180.0, 220.0, 24.0),
        ];
        assert_eq!(group_lines(&lines), [vec![0], vec![1, 2], vec![3]]);
    }

    #[test]
    fn first_line_indent_starts_a_paragraph_and_retains_its_continuation() {
        let lines = [
            line(10.0, 12.0, 210.0, 20.0),
            line(10.0, 40.0, 210.0, 20.0),
            line(24.0, 68.0, 210.0, 20.0),
            line(10.0, 96.0, 210.0, 20.0),
        ];
        assert_eq!(group_lines(&lines), [vec![0, 1], vec![2, 3]]);
    }

    #[test]
    fn source_code_keeps_its_indented_statement_inside_the_block() {
        let lines: Vec<_> = ["fn sample() {", "if ready {", "emit(value);", "}"]
            .into_iter()
            .enumerate()
            .map(|(index, text)| {
                let mut source = line(
                    if index == 2 { 30.0 } else { 10.0 },
                    12.0 + 28.0 * index as f64,
                    170.0,
                    20.0,
                );
                source.text = text.into();
                source
            })
            .collect();
        assert_eq!(group_lines(&lines), [vec![0, 1, 2, 3]]);
    }
}
