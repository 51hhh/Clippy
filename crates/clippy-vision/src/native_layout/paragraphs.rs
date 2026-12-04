use super::Bounds;
use clippy_ocr_protocol::Line;

pub(super) fn refine(
    groups: Vec<Vec<usize>>,
    lines: &[Line],
    boxes: &[Bounds],
    height: f64,
    edge: Option<&[usize]>,
) -> Vec<Vec<usize>> {
    let mut paragraphs = Vec::with_capacity(groups.len());
    for group in groups {
        let mut start = 0;
        if group.len() > 1 && !is_code_block(&group, lines) {
            for i in 1..group.len() {
                let above = group[i - 1];
                let below = group[i];
                let before = i.checked_sub(2).map(|index| &boxes[group[index]]);
                let after = group.get(i + 1).map(|&index| &boxes[index]);
                let edge_split = edge.is_some_and(|labels| {
                    i >= 2
                        && i + 1 < group.len()
                        && labels[above] != labels[below]
                        && labels[group[i - 2]] == labels[above]
                        && labels[group[i + 1]] == labels[below]
                });
                if split_before(
                    before,
                    &boxes[above],
                    &boxes[below],
                    after,
                    height,
                    edge_split,
                ) {
                    paragraphs.push(group[start..i].to_vec());
                    start = i;
                }
            }
        }
        if start == 0 {
            paragraphs.push(group);
        } else {
            paragraphs.push(group[start..].to_vec());
        }
    }
    paragraphs
}

fn split_before(
    before: Option<&Bounds>,
    above: &Bounds,
    below: &Bounds,
    after: Option<&Bounds>,
    height: f64,
    edge_split: bool,
) -> bool {
    // 同基线的各格维持按行分组，回到原左边距的文字接续缩进首行。
    if below.min[1] - above.min[1] <= 0.5 * height
        || before.is_some_and(|line| first_line_indent(line, above, below, height))
    {
        return false;
    }
    if after.is_some_and(|line| first_line_indent(above, below, line, height))
        || above.extent(1) >= 1.45 * below.extent(1)
    {
        return true;
    }
    // 同栏的两组连续文字才足以支持较弱的段距，单行的模型分组不参与。
    let (gap, pitch) = if edge_split && (above.min[0] - below.min[0]).abs() <= 0.4 * height {
        (0.4, 1.20)
    } else {
        (0.5, 1.25)
    };
    if below.min[1] - above.max[1] < gap * height {
        return false;
    }
    let neighbor = before
        .map(|line| midline(above) - midline(line))
        .into_iter()
        .chain(after.map(|line| midline(line) - midline(below)))
        .reduce(f64::max);
    neighbor.is_some_and(|space| {
        space > 0.5 * height && midline(below) - midline(above) >= pitch * space
    })
}

fn midline(bounds: &Bounds) -> f64 {
    (bounds.min[1] + bounds.max[1]) / 2.0
}

fn first_line_indent(before: &Bounds, middle: &Bounds, after: &Bounds, height: f64) -> bool {
    (before.min[0] - after.min[0]).abs() <= 0.4 * height
        && middle.min[0] - before.min[0].max(after.min[0]) >= 0.4 * height
        && middle.min[1] - before.min[1] > 0.5 * height
        && after.min[1] - middle.min[1] > 0.5 * height
}

fn is_code_block(group: &[usize], lines: &[Line]) -> bool {
    // OCR 往往丢掉缩进空格，多行语法线索可以防止把代码缩进当成正文分段。
    let signals = group
        .iter()
        .filter(|&&index| has_code_syntax(&lines[index].text))
        .count();
    signals >= 2 && signals * 2 >= group.len()
}

fn has_code_syntax(text: &str) -> bool {
    let text = text.trim();
    matches!(text, "{" | "}" | "[" | "]" | "}," | "],")
        || text.contains("\":")
        || text.contains("$(")
        || text.contains("\"$")
        || (text.contains('(') && text.ends_with(['{', ':', ';']))
        || (text.starts_with("for ") && text.ends_with(['{', ':']))
        || ["SELECT ", "FROM ", "WHERE ", "GROUP BY ", "ORDER BY "]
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
