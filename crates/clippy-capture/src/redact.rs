/// 由 OCR 识别行传入的最小几何输入，避免让 `clippy-capture` 直接耦合 OCR 协议层。
#[derive(Debug, Clone, Copy)]
pub struct RedactOcrLine<'a> {
    pub text: &'a str,
    pub quad: [[f32; 2]; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedactKind {
    KeyValueSecret,
    TokenPrefix,
    Email,
    Phone,
    CardNumber,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RedactMatch {
    /// 原图坐标 `[x0, y0, x1, y1]`（已向选区裁切）。
    pub bounds: [f32; 4],
    pub kind: RedactKind,
}

/// 识别每行 OCR 文本中的敏感信息，仅返回需打码的值部分矩形区域（如保留 `API_KEY=` 变量名可读）。
pub fn detect_sensitive_regions(
    lines: &[RedactOcrLine<'_>],
    selection_bounds: Option<[f32; 4]>,
) -> Vec<RedactMatch> {
    let mut matches = Vec::new();
    for line in lines {
        let text = line.text.trim_end();
        if text.is_empty() {
            continue;
        }
        let spans = find_line_sensitive_spans(text);
        for (byte_start, byte_end, kind) in spans {
            if let Some(bounds) =
                slice_quad_bounds(text, line.quad, byte_start, byte_end, selection_bounds)
            {
                matches.push(RedactMatch { bounds, kind });
            }
        }
    }
    matches
}

fn find_line_sensitive_spans(text: &str) -> Vec<(usize, usize, RedactKind)> {
    let mut spans = Vec::new();

    if let Some((start, end)) = detect_key_value_secret_span(text) {
        spans.push((start, end, RedactKind::KeyValueSecret));
    }

    collect_token_prefix_spans(text, &mut spans);
    collect_url_credential_spans(text, &mut spans);
    collect_email_spans(text, &mut spans);
    collect_card_spans(text, &mut spans);
    collect_phone_spans(text, &mut spans);

    merge_overlapping_spans(spans)
}

fn detect_key_value_secret_span(text: &str) -> Option<(usize, usize)> {
    let separators = ['=', ':'];
    for (idx, ch) in text.char_indices() {
        if !separators.contains(&ch) {
            continue;
        }
        let raw_key = text[..idx].trim();
        // 兼容 `export KEY=value`、`const KEY = "..."`、`  "apiKey": "..."`
        let key_token = raw_key
            .rsplit(|c: char| c.is_whitespace() || matches!(c, '\'' | '"' | '`'))
            .find(|token| !token.is_empty())
            .unwrap_or(raw_key);
        if key_token.len() < 3 || !is_sensitive_key_name(key_token) {
            continue;
        }
        let rest_offset = idx + ch.len_utf8();
        let rest = &text[rest_offset..];
        let trimmed_start = rest.len() - rest.trim_start().len();
        let val_start = rest_offset + trimmed_start;
        let mut val_slice = &text[val_start..];
        // 剥离成对或行尾注释前的值边界与包裹引号。
        val_slice = val_slice.trim_end_matches([',', ';', ' ', '\t']);
        let val_len = val_slice.len();
        if val_len == 0 {
            continue;
        }
        let (inner_offset, inner_len) = strip_wrapping_quotes(val_slice);
        let value = &val_slice[inner_offset..inner_offset + inner_len];
        if value.len() < 4 || is_placeholder_value(value) {
            continue;
        }
        return Some((
            val_start + inner_offset,
            val_start + inner_offset + inner_len,
        ));
    }
    None
}

fn strip_wrapping_quotes(slice: &str) -> (usize, usize) {
    let bytes = slice.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\'')
            || (bytes[0] == b'`' && bytes[bytes.len() - 1] == b'`'))
    {
        (1, bytes.len() - 2)
    } else {
        (0, bytes.len())
    }
}

fn is_sensitive_key_name(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    const KEYWORDS: &[&str] = &[
        "KEY",
        "SECRET",
        "TOKEN",
        "PASS",
        "PWD",
        "AUTH",
        "CREDENTIAL",
        "DSN",
        "COOKIE",
        "SESSION",
        "PRIVATE",
        "SIGNING",
        "SALT",
        "ACCESS",
        "BEARER",
        "JWT",
    ];
    KEYWORDS.iter().any(|kw| upper.contains(kw))
}

fn is_placeholder_value(value: &str) -> bool {
    let trimmed = value.trim();
    (trimmed.starts_with('<') && trimmed.ends_with('>'))
        || (trimmed.starts_with("${") && trimmed.ends_with('}'))
        || trimmed.eq_ignore_ascii_case("true")
        || trimmed.eq_ignore_ascii_case("false")
        || trimmed.eq_ignore_ascii_case("null")
        || trimmed.eq_ignore_ascii_case("none")
}

fn collect_token_prefix_spans(text: &str, out: &mut Vec<(usize, usize, RedactKind)>) {
    const PREFIXES: &[(&str, usize)] = &[
        ("github_pat_", 24),
        ("sk_live_", 18),
        ("sk_test_", 18),
        ("pk_live_", 18),
        ("pk_test_", 18),
        ("ghp_", 20),
        ("gho_", 20),
        ("ghu_", 20),
        ("ghs_", 20),
        ("ghr_", 20),
        ("glpat-", 16),
        ("xoxb-", 16),
        ("xoxp-", 16),
        ("xoxa-", 16),
        ("AKIA", 18),
        ("ASIA", 18),
        ("AIza", 26),
        ("sk-", 18),
        ("eyJ", 24),
    ];

    for &(prefix, min_len) in PREFIXES {
        let mut search_from = 0usize;
        while let Some(rel) = text[search_from..].find(prefix) {
            let start = search_from + rel;
            let boundary_ok = start == 0
                || !text[..start]
                    .chars()
                    .next_back()
                    .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_');
            if boundary_ok {
                let end = scan_token_end(text, start);
                if end - start >= min_len && (prefix != "eyJ" || text[start..end].contains('.')) {
                    out.push((start, end, RedactKind::TokenPrefix));
                }
                search_from = end.max(start + prefix.len());
            } else {
                search_from = start + prefix.len();
            }
        }
    }

    for header in ["Bearer ", "bearer ", "Basic ", "basic "] {
        let mut search_from = 0usize;
        while let Some(rel) = text[search_from..].find(header) {
            let val_start = search_from + rel + header.len();
            let end = scan_token_end(text, val_start);
            if end - val_start >= 8 {
                out.push((val_start, end, RedactKind::TokenPrefix));
            }
            search_from = end.max(val_start);
        }
    }
}

fn collect_url_credential_spans(text: &str, out: &mut Vec<(usize, usize, RedactKind)>) {
    let mut search_from = 0usize;
    while let Some(rel) = text[search_from..].find("://") {
        let cred_start = search_from + rel + 3;
        let tail = &text[cred_start..];
        let token_len = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`'))
            .unwrap_or(tail.len());
        let authority = &tail[..token_len];
        if let Some(at_pos) = authority.find('@') {
            if let Some(colon_pos) = authority[..at_pos].find(':') {
                let pass_start = cred_start + colon_pos + 1;
                let pass_end = cred_start + at_pos;
                if pass_end > pass_start {
                    out.push((pass_start, pass_end, RedactKind::KeyValueSecret));
                }
            }
        }
        search_from = cred_start;
    }
}

fn collect_email_spans(text: &str, out: &mut Vec<(usize, usize, RedactKind)>) {
    let bytes = text.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b != b'@' {
            continue;
        }
        let mut left = idx;
        while left > 0 && is_email_local_byte(bytes[left - 1]) {
            left -= 1;
        }
        let mut right = idx + 1;
        while right < bytes.len() && is_email_domain_byte(bytes[right]) {
            right += 1;
        }
        while right > idx + 1 && bytes[right - 1] == b'.' {
            right -= 1;
        }
        let local = &text[left..idx];
        let domain = &text[idx + 1..right];
        if !local.is_empty()
            && domain.contains('.')
            && !domain.starts_with('.')
            && domain
                .split('.')
                .next_back()
                .is_some_and(|tld| tld.len() >= 2)
        {
            out.push((left, right, RedactKind::Email));
        }
    }
}

fn collect_card_spans(text: &str, out: &mut Vec<(usize, usize, RedactKind)>) {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        if i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'.') {
            i += 1;
            continue;
        }
        let start = i;
        let mut end = i;
        let mut digits = Vec::with_capacity(20);
        while end < bytes.len() {
            let b = bytes[end];
            if b.is_ascii_digit() {
                digits.push(b - b'0');
                end += 1;
            } else if (b == b' ' || b == b'-')
                && end + 1 < bytes.len()
                && bytes[end + 1].is_ascii_digit()
            {
                end += 1;
            } else {
                break;
            }
        }
        if (13..=19).contains(&digits.len()) && luhn_valid(&digits) {
            out.push((start, end, RedactKind::CardNumber));
            i = end;
            continue;
        }
        i = end.max(i + 1);
    }
}

fn collect_phone_spans(text: &str, out: &mut Vec<(usize, usize, RedactKind)>) {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let starts_phone = bytes[i].is_ascii_digit()
            || ((bytes[i] == b'+' || bytes[i] == b'(')
                && i + 1 < bytes.len()
                && bytes[i + 1].is_ascii_digit());
        if !starts_phone {
            i += 1;
            continue;
        }
        if i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || matches!(bytes[i - 1], b'.' | b'_')) {
            i += 1;
            continue;
        }
        let start = i;
        let mut end = i;
        let mut digits = 0usize;
        let starts_intl = bytes[i] == b'+' || bytes[i] == b'(';
        let mut has_intl_or_group = starts_intl;
        let mut sep_count = 0usize;
        while end < bytes.len() {
            let b = bytes[end];
            if b.is_ascii_digit() {
                digits += 1;
                end += 1;
            } else if matches!(b, b' ' | b'-' | b')') {
                if end + 1 < bytes.len()
                    && (bytes[end + 1].is_ascii_digit() || bytes[end + 1] == b' ')
                {
                    has_intl_or_group = true;
                    if matches!(b, b'-' | b' ') {
                        sep_count += 1;
                    }
                    end += 1;
                } else {
                    break;
                }
            } else {
                break;
            }
        }
        let span = &text[start..end];
        let looks_like_date = span.len() == 10
            && bytes.get(start + 4) == Some(&b'-')
            && bytes.get(start + 7) == Some(&b'-');
        let grouped_phone = (8..=15).contains(&digits)
            && has_intl_or_group
            && (starts_intl || digits >= 9 || sep_count >= 2);
        if !looks_like_date
            && ((digits == 11 && span.starts_with('1') && !has_intl_or_group) || grouped_phone)
        {
            out.push((start, end, RedactKind::Phone));
            i = end;
            continue;
        }
        i = end.max(i + 1);
    }
}

fn scan_token_end(text: &str, start: usize) -> usize {
    let mut end = start;
    for (rel, ch) in text[start..].char_indices() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | '+' | '/' | '=') {
            end = start + rel + ch.len_utf8();
        } else {
            break;
        }
    }
    end
}

fn is_email_local_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'%' | b'+' | b'-')
}

fn is_email_domain_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')
}

fn luhn_valid(digits: &[u8]) -> bool {
    let mut sum = 0u32;
    let mut double = false;
    for &digit in digits.iter().rev() {
        let mut d = u32::from(digit);
        if double {
            d *= 2;
            if d > 9 {
                d -= 9;
            }
        }
        sum += d;
        double = !double;
    }
    sum.is_multiple_of(10)
}

fn merge_overlapping_spans(
    mut spans: Vec<(usize, usize, RedactKind)>,
) -> Vec<(usize, usize, RedactKind)> {
    spans.sort_by_key(|&(start, end, _)| (start, std::cmp::Reverse(end)));
    let mut merged: Vec<(usize, usize, RedactKind)> = Vec::with_capacity(spans.len());
    for (start, end, kind) in spans {
        if start >= end {
            continue;
        }
        if let Some(last) = merged.last_mut() {
            if start < last.1 {
                if end > last.1 {
                    last.1 = end;
                }
                continue;
            }
        }
        merged.push((start, end, kind));
    }
    merged
}

fn slice_quad_bounds(
    text: &str,
    quad: [[f32; 2]; 4],
    byte_start: usize,
    byte_end: usize,
    selection_bounds: Option<[f32; 4]>,
) -> Option<[f32; 4]> {
    let total_weight = display_weight(text).max(1.0);
    let start_weight = display_weight(&text[..byte_start]);
    let end_weight = display_weight(&text[..byte_end]);
    let frac_start = (start_weight / total_weight).clamp(0.0, 1.0);
    let frac_end = (end_weight / total_weight).clamp(frac_start, 1.0);

    let line_x0 = quad.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min);
    let line_y0 = quad.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
    let line_x1 = quad.iter().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max);
    let line_y1 = quad.iter().map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max);
    let line_w = (line_x1 - line_x0).max(1.0);
    let line_h = (line_y1 - line_y0).max(4.0);

    let mut x0 = (line_x0 + line_w * frac_start - 3.0).max(line_x0);
    let mut x1 = (line_x0 + line_w * frac_end + 3.0).min(line_x1);
    let mut y0 = line_y0 - (line_h * 0.08).min(2.0);
    let mut y1 = line_y1 + (line_h * 0.08).min(2.0);

    if let Some([sx0, sy0, sx1, sy1]) = selection_bounds {
        x0 = x0.max(sx0);
        y0 = y0.max(sy0);
        x1 = x1.min(sx1);
        y1 = y1.min(sy1);
    }

    if x1 - x0 < 6.0 || y1 - y0 < 6.0 {
        return None;
    }
    Some([x0, y0, x1, y1])
}

fn display_weight(slice: &str) -> f32 {
    slice
        .chars()
        .map(|ch| if ch.is_ascii() { 1.0 } else { 1.85 })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> RedactOcrLine<'_> {
        RedactOcrLine {
            text,
            quad: [[0.0, 10.0], [400.0, 10.0], [400.0, 30.0], [0.0, 30.0]],
        }
    }

    #[test]
    fn key_value_redacts_only_secret_value_preserving_key_label() {
        let text = "OPENAI_API_KEY=sk-proj-1234567890abcdefABCDEF";
        let hits = detect_sensitive_regions(&[line(text)], None);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].kind, RedactKind::KeyValueSecret);
        // "OPENAI_API_KEY=" 占整行约前 33%，左边界不应退回到 0。
        assert!(hits[0].bounds[0] > 100.0);
        assert!(hits[0].bounds[2] > 380.0);

        let json_line = r#"  "apiKey": "sk_live_abc12345","#;
        let json_hits = detect_sensitive_regions(&[line(json_line)], None);
        assert_eq!(json_hits.len(), 1);
        assert_eq!(json_hits[0].kind, RedactKind::KeyValueSecret);

        let single_quote = "  'secret_token': 'abcdef1234';";
        let sq_hits = detect_sensitive_regions(&[line(single_quote)], None);
        assert_eq!(sq_hits.len(), 1);
        assert_eq!(sq_hits[0].kind, RedactKind::KeyValueSecret);
    }

    #[test]
    fn detects_email_phone_and_ignores_dates() {
        let lines = [
            line("联系邮箱: dev.team+alerts@example.com"),
            line("客服电话 +86 138-0013-8000 / 2026-12-15"),
            line("BUILD_DATE=2026-12-15 Copyright 2020-2026"),
        ];
        let hits = detect_sensitive_regions(&lines, None);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].kind, RedactKind::Email);
        assert_eq!(hits[1].kind, RedactKind::Phone);
    }

    #[test]
    fn mixed_cjk_prefix_places_slice_after_label() {
        let text = "密钥令牌: ghp_9876543210abcdefghijklmnop";
        let hits = detect_sensitive_regions(&[line(text)], None);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].bounds[0] > 70.0);
    }
}
