use super::{build_document, code, plain_styled, Block, Document, MAX_MARKUP_BYTES};
use crate::locale::tr;
use clippy_core::codec::CodecOp;
use serde_json::Value;
use std::net::IpAddr;

const MAX_JSON_DEPTH: usize = 64;

pub(super) fn has_match(source: &str) -> bool {
    let trimmed = source.trim();
    if trimmed.is_empty() || source.len() > MAX_MARKUP_BYTES {
        return false;
    }
    looks_like_url(trimmed)
        || looks_like_json(trimmed)
        || looks_like_jwt(trimmed)
        || parse_color(trimmed).is_some()
        || looks_like_encoding(trimmed)
        || identify_hash(trimmed).is_some()
        || detect_encrypted(trimmed).is_some()
        || is_unix_timestamp(trimmed)
        || is_uuid(trimmed)
        || parse_ip_cidr(trimmed).is_some()
        || parse_email(trimmed).is_some()
        || parse_mac(trimmed).is_some()
        || parse_cron(trimmed).is_some()
        || is_date_string(trimmed)
        || parse_semver(trimmed).is_some()
        || is_prefixed_number(trimmed)
        || parse_data_size(trimmed).is_some()
        || parse_regex(trimmed).is_some()
        || parse_coordinate(trimmed).is_some()
        || parse_mime(trimmed).is_some()
        || parse_http_status(trimmed).is_some()
}

pub(super) fn classify(source: &str) -> Option<(&'static str, Document)> {
    let trimmed = source.trim();
    if trimmed.is_empty() || source.len() > MAX_MARKUP_BYTES {
        return None;
    }

    if let Some((badge, doc)) = try_url(trimmed) {
        return Some((badge, doc));
    }
    if let Some((badge, doc)) = try_json(trimmed) {
        return Some((badge, doc));
    }
    if let Some((badge, doc)) = try_jwt(trimmed) {
        return Some((badge, doc));
    }
    if let Some((badge, doc)) = try_color(trimmed) {
        return Some((badge, doc));
    }
    if let Some((badge, doc)) = try_encoding(trimmed) {
        return Some((badge, doc));
    }
    if let Some((badge, doc)) = try_hash(trimmed) {
        return Some((badge, doc));
    }
    if let Some((badge, doc)) = try_encrypted(trimmed) {
        return Some((badge, doc));
    }
    if let Some((badge, doc)) = try_timestamp(trimmed) {
        return Some((badge, doc));
    }
    if let Some((badge, doc)) = try_uuid(trimmed) {
        return Some((badge, doc));
    }
    if let Some((badge, doc)) = try_ip(trimmed) {
        return Some((badge, doc));
    }
    if let Some((badge, doc)) = try_email(trimmed) {
        return Some((badge, doc));
    }
    if let Some((badge, doc)) = try_mac(trimmed) {
        return Some((badge, doc));
    }
    if let Some((badge, doc)) = try_cron(trimmed) {
        return Some((badge, doc));
    }
    if let Some((badge, doc)) = try_date(trimmed) {
        return Some((badge, doc));
    }
    if let Some((badge, doc)) = try_semver(trimmed) {
        return Some((badge, doc));
    }
    if let Some((badge, doc)) = try_prefixed_number(trimmed) {
        return Some((badge, doc));
    }
    if let Some((badge, doc)) = try_data_size(trimmed) {
        return Some((badge, doc));
    }
    if let Some((badge, doc)) = try_regex(trimmed) {
        return Some((badge, doc));
    }
    if let Some((badge, doc)) = try_coordinate(trimmed) {
        return Some((badge, doc));
    }
    if let Some((badge, doc)) = try_mime(trimmed) {
        return Some((badge, doc));
    }
    try_http_status(trimmed)
}

fn kv_card(
    accented: bool,
    label: String,
    raw_text: &str,
    fields: Vec<(String, String)>,
    hint: String,
) -> Option<Document> {
    let raw_styled = if raw_text.is_empty() {
        Default::default()
    } else {
        plain_styled(raw_text)?
    };
    Some(build_document(vec![Block::KvCard {
        accented,
        label,
        raw_text: raw_text.to_owned(),
        raw_styled,
        fields,
        hint,
    }]))
}

fn codec_fields_to_pairs(output: clippy_core::codec::CodecOutput) -> Vec<(String, String)> {
    output
        .fields
        .into_iter()
        .map(|f| (super::super::tools::field_label(&f.label), f.value))
        .collect()
}

// ── 1. URL ──

fn looks_like_url(trimmed: &str) -> bool {
    if trimmed.len() >= 2048 || trimmed.contains(char::is_whitespace) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://"))
        && trimmed.parse::<http::Uri>().is_ok()
}

fn try_url(trimmed: &str) -> Option<(&'static str, Document)> {
    if !looks_like_url(trimmed) {
        return None;
    }
    let parsed = CodecOp::UrlParse.run(trimmed).ok()?;
    let doc = kv_card(
        false,
        tr("URL").to_owned(),
        trimmed,
        codec_fields_to_pairs(parsed),
        String::new(),
    )?;
    Some(("URL", doc))
}

// ── 2. JSON ──

fn looks_like_json(trimmed: &str) -> bool {
    (trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']'))
}

fn try_json(trimmed: &str) -> Option<(&'static str, Document)> {
    if !looks_like_json(trimmed) {
        return None;
    }
    let value: Value = serde_json::from_str(trimmed).ok()?;
    let formatted = format_json_within_budget(&value, MAX_MARKUP_BYTES)?;
    let body = code::Highlighter::default().render(&formatted, "json")?;
    let doc = build_document(vec![Block::Code {
        label: "JSON".to_owned(),
        raw: formatted,
        code: body,
    }]);
    Some(("JSON", doc))
}

fn format_json_within_budget(value: &Value, budget: usize) -> Option<String> {
    enum Step<'a> {
        Text(&'static str),
        Owned(String),
        Val(&'a Value, usize),
    }

    let mut out = String::new();
    let mut stack = vec![Step::Val(value, 0)];
    while let Some(step) = stack.pop() {
        match step {
            Step::Text(s) => {
                if out.len() + s.len() > budget {
                    return None;
                }
                out.push_str(s);
            }
            Step::Owned(s) => {
                if out.len() + s.len() > budget {
                    return None;
                }
                out.push_str(&s);
            }
            Step::Val(cur, depth) => {
                if depth > MAX_JSON_DEPTH {
                    return None;
                }
                match cur {
                    Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
                        let s = serde_json::to_string(cur).ok()?;
                        stack.push(Step::Owned(s));
                    }
                    Value::Array(items) => {
                        if items.is_empty() {
                            stack.push(Step::Text("[]"));
                            continue;
                        }
                        let indent = "  ".repeat(depth);
                        let child_indent = "  ".repeat(depth + 1);
                        stack.push(Step::Owned(format!("\n{indent}]")));
                        for (idx, item) in items.iter().enumerate().rev() {
                            if idx + 1 < items.len() {
                                stack.push(Step::Text(",\n"));
                            }
                            stack.push(Step::Val(item, depth + 1));
                            stack.push(Step::Owned(child_indent.clone()));
                        }
                        stack.push(Step::Text("[\n"));
                    }
                    Value::Object(map) => {
                        if map.is_empty() {
                            stack.push(Step::Text("{}"));
                            continue;
                        }
                        let indent = "  ".repeat(depth);
                        let child_indent = "  ".repeat(depth + 1);
                        stack.push(Step::Owned(format!("\n{indent}}}")));
                        let len = map.len();
                        for (idx, (k, v)) in map.iter().enumerate().rev() {
                            if idx + 1 < len {
                                stack.push(Step::Text(",\n"));
                            }
                            stack.push(Step::Val(v, depth + 1));
                            let key_json = serde_json::to_string(k).ok()?;
                            stack.push(Step::Owned(format!("{child_indent}{key_json}: ")));
                        }
                        stack.push(Step::Text("{\n"));
                    }
                }
            }
        }
    }
    Some(out)
}

// ── 3. JWT ──

fn looks_like_jwt(trimmed: &str) -> bool {
    trimmed.starts_with("eyJ")
        && !trimmed.contains(char::is_whitespace)
        && trimmed.split('.').count() == 3
}

fn try_jwt(trimmed: &str) -> Option<(&'static str, Document)> {
    if !looks_like_jwt(trimmed) {
        return None;
    }
    let decoded = CodecOp::JwtDecode.run(trimmed).ok()?;
    let mut blocks = Vec::new();
    let mut highlighter = code::Highlighter::default();
    let mut extra_fields = Vec::new();

    for field in decoded.fields {
        match field.label.as_str() {
            "Header" | "Payload" => {
                if let Some(rendered) = highlighter.render(&field.value, "json") {
                    blocks.push(Block::Code {
                        label: format!("JWT {}", field.label.to_ascii_uppercase()),
                        raw: field.value,
                        code: rendered,
                    });
                }
            }
            _ => extra_fields.push((super::super::tools::field_label(&field.label), field.value)),
        }
    }
    if !extra_fields.is_empty() {
        blocks.push(Block::KvCard {
            accented: false,
            label: tr("Claims & Signature").to_owned(),
            raw_text: String::new(),
            raw_styled: Default::default(),
            fields: extra_fields,
            hint: tr("Signature (not verified)").to_owned(),
        });
    }
    (!blocks.is_empty()).then(|| ("JWT", build_document(blocks)))
}

// ── 4. Color ──

fn try_color(trimmed: &str) -> Option<(&'static str, Document)> {
    let [r, g, b, a] = parse_color(trimmed)?;
    let hex = if a == 255 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    };
    let rgb = if a == 255 {
        format!("rgb({r}, {g}, {b})")
    } else {
        format!("rgba({r}, {g}, {b}, {:.2})", f32::from(a) / 255.0)
    };
    let (h, s, l) = rgb_to_hsl(r, g, b);
    let hsl = if a == 255 {
        format!("hsl({h}, {s}%, {l}%)")
    } else {
        format!("hsla({h}, {s}%, {l}%, {:.2})", f32::from(a) / 255.0)
    };

    // 按白色底合成透明通道以评估对比色推荐。
    let alpha = f32::from(a) / 255.0;
    let eff_r = f32::from(r) * alpha + 255.0 * (1.0 - alpha);
    let eff_g = f32::from(g) * alpha + 255.0 * (1.0 - alpha);
    let eff_b = f32::from(b) * alpha + 255.0 * (1.0 - alpha);
    let lum = (0.299 * eff_r + 0.587 * eff_g + 0.114 * eff_b) / 255.0;
    let light_text = lum <= 0.52;
    let contrast_label = if light_text {
        tr("Light text recommended")
    } else {
        tr("Dark text recommended")
    };

    let doc = build_document(vec![Block::ColorCard {
        label: contrast_label.to_owned(),
        rgba: [r, g, b, a],
        light_text,
        raw_text: trimmed.to_owned(),
        fields: vec![
            ("HEX".to_owned(), hex),
            ("RGB".to_owned(), rgb),
            ("HSL".to_owned(), hsl),
        ],
    }]);
    Some(("COLOR", doc))
}

fn parse_color(trimmed: &str) -> Option<[u8; 4]> {
    if trimmed.len() > 64 || trimmed.contains('\n') {
        return None;
    }
    if let Some(hex) = trimmed.strip_prefix('#') {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        return match hex.len() {
            3 => Some([
                u8::from_str_radix(&hex[0..1], 16).ok()? * 17,
                u8::from_str_radix(&hex[1..2], 16).ok()? * 17,
                u8::from_str_radix(&hex[2..3], 16).ok()? * 17,
                255,
            ]),
            4 => Some([
                u8::from_str_radix(&hex[0..1], 16).ok()? * 17,
                u8::from_str_radix(&hex[1..2], 16).ok()? * 17,
                u8::from_str_radix(&hex[2..3], 16).ok()? * 17,
                u8::from_str_radix(&hex[3..4], 16).ok()? * 17,
            ]),
            6 => Some([
                u8::from_str_radix(&hex[0..2], 16).ok()?,
                u8::from_str_radix(&hex[2..4], 16).ok()?,
                u8::from_str_radix(&hex[4..6], 16).ok()?,
                255,
            ]),
            8 => Some([
                u8::from_str_radix(&hex[0..2], 16).ok()?,
                u8::from_str_radix(&hex[2..4], 16).ok()?,
                u8::from_str_radix(&hex[4..6], 16).ok()?,
                u8::from_str_radix(&hex[6..8], 16).ok()?,
            ]),
            _ => None,
        };
    }

    let lower = trimmed.to_ascii_lowercase();
    if let Some(inner) = lower
        .strip_prefix("rgba(")
        .or_else(|| lower.strip_prefix("rgb("))
        .and_then(|s| s.strip_suffix(')'))
    {
        return parse_rgb_args(inner);
    }
    if let Some(inner) = lower
        .strip_prefix("hsla(")
        .or_else(|| lower.strip_prefix("hsl("))
        .and_then(|s| s.strip_suffix(')'))
    {
        return parse_hsl_args(inner);
    }
    None
}

fn split_color_args(inner: &str) -> Option<(Vec<&str>, Option<&str>)> {
    let (main, alpha) = if let Some((left, right)) = inner.split_once('/') {
        (left.trim(), Some(right.trim()))
    } else {
        (inner.trim(), None)
    };
    let parts: Vec<&str> = if main.contains(',') {
        main.split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect()
    } else {
        main.split_ascii_whitespace().collect()
    };
    match (parts.len(), alpha) {
        (3, a) => Some((parts, a)),
        (4, None) => Some((parts[..3].to_vec(), Some(parts[3]))),
        _ => None,
    }
}

fn parse_alpha(s: Option<&str>) -> Option<u8> {
    let Some(raw) = s else { return Some(255) };
    let val = if let Some(pct) = raw.strip_suffix('%') {
        pct.trim().parse::<f32>().ok()? / 100.0
    } else {
        raw.parse::<f32>().ok()?
    };
    if !(0.0..=1.0).contains(&val) {
        return None;
    }
    Some((val * 255.0).round() as u8)
}

fn parse_rgb_component(s: &str) -> Option<u8> {
    if let Some(pct) = s.strip_suffix('%') {
        let v = pct.trim().parse::<f32>().ok()?;
        (0.0..=100.0)
            .contains(&v)
            .then_some((v * 2.55).round() as u8)
    } else {
        s.parse::<u8>().ok()
    }
}

fn parse_rgb_args(inner: &str) -> Option<[u8; 4]> {
    let (parts, alpha) = split_color_args(inner)?;
    Some([
        parse_rgb_component(parts[0])?,
        parse_rgb_component(parts[1])?,
        parse_rgb_component(parts[2])?,
        parse_alpha(alpha)?,
    ])
}

fn parse_hsl_args(inner: &str) -> Option<[u8; 4]> {
    let (parts, alpha) = split_color_args(inner)?;
    let h_str = parts[0].strip_suffix("deg").unwrap_or(parts[0]).trim();
    let h = h_str.parse::<f32>().ok()?.rem_euclid(360.0);
    let s = parts[1].strip_suffix('%')?.trim().parse::<f32>().ok()? / 100.0;
    let l = parts[2].strip_suffix('%')?.trim().parse::<f32>().ok()? / 100.0;
    if !(0.0..=1.0).contains(&s) || !(0.0..=1.0).contains(&l) {
        return None;
    }
    let [r, g, b] = hsl_to_rgb(h, s, l);
    Some([r, g, b, parse_alpha(alpha)?])
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [u8; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r1, g1, b1) = match h {
        h if h < 60.0 => (c, x, 0.0),
        h if h < 120.0 => (x, c, 0.0),
        h if h < 180.0 => (0.0, c, x),
        h if h < 240.0 => (0.0, x, c),
        h if h < 300.0 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [
        ((r1 + m) * 255.0).round() as u8,
        ((g1 + m) * 255.0).round() as u8,
        ((b1 + m) * 255.0).round() as u8,
    ]
}

fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (u16, u8, u8) {
    let rf = f32::from(r) / 255.0;
    let gf = f32::from(g) / 255.0;
    let bf = f32::from(b) / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;
    let l = (max + min) / 2.0;
    let s = if delta == 0.0 {
        0.0
    } else {
        delta / (1.0 - (2.0 * l - 1.0).abs())
    };
    let mut h = if delta == 0.0 {
        0.0
    } else if (max - rf).abs() < f32::EPSILON {
        60.0 * (((gf - bf) / delta) % 6.0)
    } else if (max - gf).abs() < f32::EPSILON {
        60.0 * ((bf - rf) / delta + 2.0)
    } else {
        60.0 * ((rf - gf) / delta + 4.0)
    };
    if h < 0.0 {
        h += 360.0;
    }
    (
        h.round() as u16,
        (s * 100.0).round() as u8,
        (l * 100.0).round() as u8,
    )
}

// ── 5. Reversible Encodings ──

fn is_readable_text(decoded: &str) -> bool {
    if decoded.is_empty() {
        return false;
    }
    let mut count = 0usize;
    let mut printable = 0usize;
    for ch in decoded.chars().take(256) {
        count += 1;
        if matches!(ch, '\n' | '\r' | '\t') || (!ch.is_control() && ch != '\u{FFFD}') {
            printable += 1;
        }
    }
    count > 0 && printable * 100 >= count * 95
}

fn extract_non_decimal_hex(trimmed: &str) -> Option<&str> {
    let has_prefix = trimmed.starts_with("0x") || trimmed.starts_with("0X");
    let hex_body = if has_prefix { &trimmed[2..] } else { trimmed };
    let valid = hex_body.len() >= 8
        && hex_body.len() <= 2048
        && hex_body.len().is_multiple_of(2)
        && hex_body.bytes().all(|b| b.is_ascii_hexdigit())
        && (has_prefix
            || hex_body
                .bytes()
                .any(|b| matches!(b, b'a'..=b'f' | b'A'..=b'F')));
    valid.then_some(hex_body)
}

fn looks_like_encoding(trimmed: &str) -> bool {
    let pct_looks = !trimmed.contains('\n')
        && trimmed.len() <= 4096
        && trimmed
            .as_bytes()
            .windows(3)
            .filter(|w| w[0] == b'%' && w[1].is_ascii_hexdigit() && w[2].is_ascii_hexdigit())
            .count()
            >= 2;
    if pct_looks || count_html_entities(trimmed) >= 2 || trimmed.matches("\\u").count() >= 2 {
        return true;
    }
    let clean: String = trimmed
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    if clean.len() >= 24
        && clean.len().is_multiple_of(4)
        && !clean.bytes().all(|b| b.is_ascii_hexdigit())
        && is_base64_charset(&clean)
    {
        return true;
    }
    extract_non_decimal_hex(trimmed).is_some()
}

fn try_encoding(trimmed: &str) -> Option<(&'static str, Document)> {
    // URL encoding (>= 2 %XX)
    if !trimmed.contains('\n') && trimmed.len() <= 4096 {
        let pct_count = trimmed
            .as_bytes()
            .windows(3)
            .filter(|w| w[0] == b'%' && w[1].is_ascii_hexdigit() && w[2].is_ascii_hexdigit())
            .count();
        if pct_count >= 2 {
            if let Ok(out) = CodecOp::UrlDecode.run(trimmed) {
                if out.primary != trimmed && is_readable_text(&out.primary) {
                    return encoding_doc("URL ENCODED", trimmed, &out.primary);
                }
            }
        }
    }

    // HTML entities (>= 2 entities)
    if count_html_entities(trimmed) >= 2 {
        if let Ok(out) = CodecOp::HtmlDecode.run(trimmed) {
            if out.primary != trimmed && is_readable_text(&out.primary) {
                return encoding_doc("HTML ENTITY", trimmed, &out.primary);
            }
        }
    }

    // Unicode escapes (\uXXXX >= 2)
    let uni_count = trimmed.matches("\\u").count();
    if uni_count >= 2 {
        if let Ok(out) = CodecOp::UnicodeUnescape.run(trimmed) {
            if out.primary != trimmed && is_readable_text(&out.primary) {
                return encoding_doc("UNICODE", trimmed, &out.primary);
            }
        }
    }

    // Base64 (exclude pure-hex hashes)
    let clean: String = trimmed
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    if clean.len() >= 24
        && clean.len().is_multiple_of(4)
        && !clean.bytes().all(|b| b.is_ascii_hexdigit())
        && is_base64_charset(&clean)
    {
        if let Ok(out) = CodecOp::Base64Decode.run(&clean) {
            if out.primary != trimmed
                && is_readable_text(&out.primary)
                && (clean.contains(['+', '/', '='])
                    || out.primary.contains(char::is_whitespace)
                    || !out.primary.is_ascii()
                    || out.primary.len() >= 8)
            {
                return encoding_doc("BASE64", trimmed, &out.primary);
            }
        }
    }

    // Hex (>= 8 even hex chars decoding to readable UTF-8; requires 0x prefix or a-f letters)
    if let Some(hex_body) = extract_non_decimal_hex(trimmed) {
        if let Ok(out) = CodecOp::HexDecode.run(hex_body) {
            if out.primary != trimmed && is_readable_text(&out.primary) {
                return encoding_doc("HEX", trimmed, &out.primary);
            }
        }
    }

    None
}

fn count_html_entities(text: &str) -> usize {
    let mut count = 0usize;
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            let entity = &after[..semi];
            if !entity.is_empty()
                && entity.len() <= 12
                && (entity.starts_with('#') || entity.bytes().all(|b| b.is_ascii_alphanumeric()))
            {
                count += 1;
            }
            rest = &after[semi + 1..];
        } else {
            break;
        }
    }
    count
}

fn is_base64_charset(clean: &str) -> bool {
    let trimmed_pad = clean.trim_end_matches('=');
    let pad = clean.len() - trimmed_pad.len();
    pad <= 2
        && trimmed_pad
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'-' | b'_'))
}

fn encoding_doc(
    badge: &'static str,
    original: &str,
    decoded: &str,
) -> Option<(&'static str, Document)> {
    let doc = kv_card(
        true,
        tr("Decoded").to_owned(),
        decoded,
        vec![(tr("Original").to_owned(), original.to_owned())],
        String::new(),
    )?;
    Some((badge, doc))
}

// ── 6. Hashes ──

fn identify_hash(trimmed: &str) -> Option<&'static str> {
    if trimmed.contains(char::is_whitespace) {
        return None;
    }
    if trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return match trimmed.len() {
            32 => Some("MD5"),
            40 => Some("SHA-1"),
            64 => Some("SHA-256"),
            128 => Some("SHA-512"),
            _ => None,
        };
    }
    if (trimmed.starts_with("$2a$") || trimmed.starts_with("$2b$") || trimmed.starts_with("$2y$"))
        && trimmed.len() == 60
    {
        return Some("bcrypt");
    }
    if trimmed.starts_with("$argon2id$v=")
        || trimmed.starts_with("$argon2i$v=")
        || trimmed.starts_with("$argon2d$v=")
    {
        return Some("Argon2");
    }
    None
}

fn try_hash(trimmed: &str) -> Option<(&'static str, Document)> {
    let kind = identify_hash(trimmed)?;
    let doc = kv_card(
        false,
        format!("{} · {kind}", tr("Hash")),
        trimmed,
        vec![(tr("Algorithm").to_owned(), kind.to_owned())],
        tr("Irreversible hash — cannot be decoded").to_owned(),
    )?;
    Some(("HASH", doc))
}

// ── 7. Encrypted ──

fn detect_encrypted(trimmed: &str) -> Option<&'static str> {
    if trimmed.starts_with("-----BEGIN PGP MESSAGE-----") {
        return Some("PGP Message");
    }
    if trimmed.starts_with("-----BEGIN ENCRYPTED PRIVATE KEY-----") {
        return Some("Encrypted Private Key");
    }
    if trimmed.starts_with("U2FsdGVkX1")
        && !trimmed.contains(char::is_whitespace)
        && trimmed.len() >= 24
    {
        return Some("OpenSSL AES");
    }
    None
}

fn try_encrypted(trimmed: &str) -> Option<(&'static str, Document)> {
    let kind = detect_encrypted(trimmed)?;
    let doc = kv_card(
        false,
        tr("Encrypted content").to_owned(),
        trimmed,
        vec![(tr("Format").to_owned(), kind.to_owned())],
        String::new(),
    )?;
    Some(("ENCRYPTED", doc))
}

// ── 8. Unix Timestamp ──

fn is_unix_timestamp(trimmed: &str) -> bool {
    let len = trimmed.len();
    if (len != 10 && len != 13) || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let Ok(val) = trimmed.parse::<i64>() else {
        return false;
    };
    let secs = if len == 13 { val / 1000 } else { val };
    (946_684_800..=4_102_444_800).contains(&secs)
}

fn try_timestamp(trimmed: &str) -> Option<(&'static str, Document)> {
    if !is_unix_timestamp(trimmed) {
        return None;
    }
    let out = CodecOp::TimestampConvert.run(trimmed).ok()?;
    let doc = kv_card(
        false,
        tr("Unix timestamp").to_owned(),
        trimmed,
        codec_fields_to_pairs(out),
        String::new(),
    )?;
    Some(("TIMESTAMP", doc))
}

// ── 9. UUID ──

fn is_uuid(trimmed: &str) -> bool {
    parse_uuid_version(trimmed).is_some()
}

fn parse_uuid_version(trimmed: &str) -> Option<&'static str> {
    let bytes = trimmed.as_bytes();
    if bytes.len() != 36 {
        return None;
    }
    for (idx, &b) in bytes.iter().enumerate() {
        if matches!(idx, 8 | 13 | 18 | 23) {
            if b != b'-' {
                return None;
            }
        } else if !b.is_ascii_hexdigit() {
            return None;
        }
    }
    match (bytes[14] as char).to_ascii_lowercase() {
        '1' => Some("v1"),
        '2' => Some("v2"),
        '3' => Some("v3"),
        '4' => Some("v4"),
        '5' => Some("v5"),
        '7' => Some("v7"),
        _ => Some("UUID"),
    }
}

fn try_uuid(trimmed: &str) -> Option<(&'static str, Document)> {
    let ver = parse_uuid_version(trimmed)?;
    let desc = match ver {
        "v1" => "Time-based (MAC + timestamp)",
        "v2" => "DCE Security",
        "v3" => "Name-based (MD5)",
        "v4" => "Random",
        "v5" => "Name-based (SHA-1)",
        "v7" => "Unix Epoch time-ordered",
        _ => "Standard",
    };
    let doc = kv_card(
        false,
        "UUID".to_owned(),
        trimmed,
        vec![
            (tr("Version").to_owned(), ver.to_owned()),
            (tr("Variant").to_owned(), desc.to_owned()),
        ],
        String::new(),
    )?;
    Some(("UUID", doc))
}

// ── 10. IP Address ──

fn parse_ip_cidr(trimmed: &str) -> Option<(IpAddr, Option<u8>)> {
    if trimmed.contains(char::is_whitespace) || trimmed.len() > 49 {
        return None;
    }
    if let Some((ip_part, prefix_part)) = trimmed.split_once('/') {
        let ip: IpAddr = ip_part.parse().ok()?;
        let prefix: u8 = prefix_part.parse().ok()?;
        let max = match ip {
            IpAddr::V4(_) => 32,
            IpAddr::V6(_) => 128,
        };
        (prefix <= max).then_some((ip, Some(prefix)))
    } else {
        trimmed.parse::<IpAddr>().ok().map(|ip| (ip, None))
    }
}

fn try_ip(trimmed: &str) -> Option<(&'static str, Document)> {
    let (ip, cidr) = parse_ip_cidr(trimmed)?;
    let (badge, version, kind) = match ip {
        IpAddr::V4(v4) => {
            let kind = if v4.is_loopback() {
                "Loopback"
            } else if v4.is_private() {
                "Private (RFC 1918)"
            } else if v4.is_link_local() {
                "Link-local"
            } else if v4.is_multicast() {
                "Multicast"
            } else if v4.is_unspecified() {
                "Unspecified"
            } else {
                "Public"
            };
            ("IPv4", "IPv4", kind)
        }
        IpAddr::V6(v6) => {
            let segs = v6.segments();
            let kind = if v6.is_loopback() {
                "Loopback"
            } else if (segs[0] & 0xffc0) == 0xfe80 {
                "Link-local"
            } else if (segs[0] & 0xfe00) == 0xfc00 {
                "Unique local (ULA)"
            } else if v6.is_multicast() {
                "Multicast"
            } else {
                "Global"
            };
            ("IPv6", "IPv6", kind)
        }
    };
    let mut fields = vec![
        (tr("Version").to_owned(), version.to_owned()),
        (tr("Scope").to_owned(), kind.to_owned()),
    ];
    if let Some(prefix) = cidr {
        fields.push(("CIDR".to_owned(), format!("/{prefix}")));
    }
    let doc = kv_card(false, version.to_owned(), trimmed, fields, String::new())?;
    Some((badge, doc))
}

// ── 11. Email ──

fn parse_email(trimmed: &str) -> Option<(&str, &str)> {
    if trimmed.len() < 5 || trimmed.len() > 254 || trimmed.contains(char::is_whitespace) {
        return None;
    }
    let (local, domain) = trimmed.split_once('@')?;
    if local.is_empty()
        || domain.is_empty()
        || domain.contains('@')
        || !domain.contains('.')
        || local.starts_with('.')
        || local.ends_with('.')
    {
        return None;
    }
    let local_ok = local
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+/=?^_`{|}~-.".contains(&b));
    let domain_ok = domain.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    (local_ok && domain_ok).then_some((local, domain))
}

fn try_email(trimmed: &str) -> Option<(&'static str, Document)> {
    let (local, domain) = parse_email(trimmed)?;
    let doc = kv_card(
        false,
        tr("Email address").to_owned(),
        trimmed,
        vec![
            (tr("Local").to_owned(), local.to_owned()),
            (tr("Domain").to_owned(), domain.to_owned()),
        ],
        String::new(),
    )?;
    Some(("EMAIL", doc))
}

// ── 12. MAC Address ──

fn parse_mac(trimmed: &str) -> Option<(&'static str, String)> {
    if trimmed.contains(char::is_whitespace) {
        return None;
    }
    if trimmed.len() == 17 && (trimmed.contains(':') || trimmed.contains('-')) {
        let sep = if trimmed.contains(':') { ':' } else { '-' };
        let parts: Vec<&str> = trimmed.split(sep).collect();
        if parts.len() == 6
            && parts
                .iter()
                .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Some(("EUI-48", parts.join(":").to_ascii_uppercase()));
        }
    }
    if trimmed.len() == 23 && (trimmed.contains(':') || trimmed.contains('-')) {
        let sep = if trimmed.contains(':') { ':' } else { '-' };
        let parts: Vec<&str> = trimmed.split(sep).collect();
        if parts.len() == 8
            && parts
                .iter()
                .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Some(("EUI-64", parts.join(":").to_ascii_uppercase()));
        }
    }
    if trimmed.len() == 14 && trimmed.matches('.').count() == 2 {
        let parts: Vec<&str> = trimmed.split('.').collect();
        if parts.len() == 3
            && parts
                .iter()
                .all(|p| p.len() == 4 && p.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            let joined = parts.concat();
            let norm = (0..12)
                .step_by(2)
                .map(|i| &joined[i..i + 2])
                .collect::<Vec<_>>()
                .join(":")
                .to_ascii_uppercase();
            return Some(("Cisco", norm));
        }
    }
    None
}

fn try_mac(trimmed: &str) -> Option<(&'static str, Document)> {
    let (format, normalized) = parse_mac(trimmed)?;
    let first_byte = u8::from_str_radix(&normalized[0..2], 16).ok()?;
    let oui = normalized.get(..8)?.to_owned();
    let doc = kv_card(
        false,
        format!("MAC · {format}"),
        &normalized,
        vec![
            (tr("Format").to_owned(), format.to_owned()),
            ("OUI".to_owned(), oui),
            (
                tr("Scope").to_owned(),
                if (first_byte & 0x02) != 0 {
                    "Locally administered"
                } else {
                    "Universally administered"
                }
                .to_owned(),
            ),
            (
                tr("Cast").to_owned(),
                if (first_byte & 0x01) != 0 {
                    "Multicast"
                } else {
                    "Unicast"
                }
                .to_owned(),
            ),
        ],
        String::new(),
    )?;
    Some(("MAC", doc))
}

// ── 13. Cron ──

fn parse_cron(trimmed: &str) -> Option<Vec<&str>> {
    if trimmed.contains('\n') || trimmed.len() > 80 {
        return None;
    }
    let parts: Vec<&str> = trimmed.split_ascii_whitespace().collect();
    if !(5..=6).contains(&parts.len()) {
        return None;
    }
    // 至少包含 * 或 / 才认定为 Cron，避免将普通五段纯数字列表误认。
    let has_cron_operator = parts.iter().any(|p| p.contains('*') || p.contains('/'));
    if !has_cron_operator {
        return None;
    }
    let valid = parts.iter().all(|p| {
        !p.is_empty()
            && p.bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'*' | b'/' | b'-' | b','))
    });
    valid.then_some(parts)
}

fn try_cron(trimmed: &str) -> Option<(&'static str, Document)> {
    let parts = parse_cron(trimmed)?;
    let labels = if parts.len() == 6 {
        ["Second", "Minute", "Hour", "Day", "Month", "Weekday"].as_slice()
    } else {
        ["Minute", "Hour", "Day", "Month", "Weekday"].as_slice()
    };
    let fields = labels
        .iter()
        .zip(parts.iter())
        .map(|(&l, &v)| (l.to_owned(), v.to_owned()))
        .collect();
    let doc = kv_card(
        false,
        tr("Cron schedule").to_owned(),
        trimmed,
        fields,
        String::new(),
    )?;
    Some(("CRON", doc))
}

// ── 14. Date ──

fn is_date_string(trimmed: &str) -> bool {
    if trimmed.len() < 8 || trimmed.len() > 40 || trimmed.contains('\n') {
        return false;
    }
    if !trimmed.contains(['-', '/', ':']) || trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    CodecOp::TimestampConvert.run(trimmed).is_ok()
}

fn try_date(trimmed: &str) -> Option<(&'static str, Document)> {
    if !is_date_string(trimmed) {
        return None;
    }
    let out = CodecOp::TimestampConvert.run(trimmed).ok()?;
    let doc = kv_card(
        false,
        tr("Date & time").to_owned(),
        trimmed,
        codec_fields_to_pairs(out),
        String::new(),
    )?;
    Some(("DATE", doc))
}

// ── 15. SemVer ──

struct SemVer<'a> {
    major: &'a str,
    minor: &'a str,
    patch: &'a str,
    pre: Option<&'a str>,
    build: Option<&'a str>,
}

fn parse_semver(trimmed: &str) -> Option<SemVer<'_>> {
    if trimmed.len() < 5 || trimmed.len() > 64 || trimmed.contains(char::is_whitespace) {
        return None;
    }
    let rest = trimmed.strip_prefix('v').unwrap_or(trimmed);
    let (without_build, build) = match rest.split_once('+') {
        Some((a, b)) => {
            if b.is_empty()
                || !b
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
            {
                return None;
            }
            (a, Some(b))
        }
        None => (rest, None),
    };
    let (core, pre) = match without_build.split_once('-') {
        Some((a, b)) => {
            if b.is_empty()
                || !b
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
            {
                return None;
            }
            (a, Some(b))
        }
        None => (without_build, None),
    };
    let mut nums = core.split('.');
    let (Some(major), Some(minor), Some(patch), None) =
        (nums.next(), nums.next(), nums.next(), nums.next())
    else {
        return None;
    };
    let num_ok = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    (num_ok(major) && num_ok(minor) && num_ok(patch)).then_some(SemVer {
        major,
        minor,
        patch,
        pre,
        build,
    })
}

fn try_semver(trimmed: &str) -> Option<(&'static str, Document)> {
    let sv = parse_semver(trimmed)?;
    let mut fields = vec![
        ("Major".to_owned(), sv.major.to_owned()),
        ("Minor".to_owned(), sv.minor.to_owned()),
        ("Patch".to_owned(), sv.patch.to_owned()),
    ];
    if let Some(pre) = sv.pre {
        fields.push(("Pre-release".to_owned(), pre.to_owned()));
    }
    if let Some(build) = sv.build {
        fields.push(("Build".to_owned(), build.to_owned()));
    }
    let doc = kv_card(false, "SemVer".to_owned(), trimmed, fields, String::new())?;
    Some(("SEMVER", doc))
}

// ── 16. Prefixed Number Base ──

fn is_prefixed_number(trimmed: &str) -> bool {
    let raw = trimmed
        .strip_prefix('-')
        .or_else(|| trimmed.strip_prefix('+'))
        .unwrap_or(trimmed);
    let clean = raw.replace('_', "");
    if let Some(hex) = clean
        .strip_prefix("0x")
        .or_else(|| clean.strip_prefix("0X"))
    {
        !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit())
    } else if let Some(bin) = clean
        .strip_prefix("0b")
        .or_else(|| clean.strip_prefix("0B"))
    {
        !bin.is_empty() && bin.bytes().all(|b| matches!(b, b'0' | b'1'))
    } else if let Some(oct) = clean
        .strip_prefix("0o")
        .or_else(|| clean.strip_prefix("0O"))
    {
        !oct.is_empty() && oct.bytes().all(|b| matches!(b, b'0'..=b'7'))
    } else {
        false
    }
}

fn try_prefixed_number(trimmed: &str) -> Option<(&'static str, Document)> {
    if !is_prefixed_number(trimmed) {
        return None;
    }
    let out = CodecOp::NumberBase.run(trimmed).ok()?;
    let doc = kv_card(
        false,
        tr("Number base").to_owned(),
        trimmed,
        codec_fields_to_pairs(out),
        String::new(),
    )?;
    Some(("NUMBER", doc))
}

// ── 17. Data Size ──

fn parse_data_size(trimmed: &str) -> Option<f64> {
    if trimmed.len() < 2 || trimmed.len() > 24 || trimmed.contains('\n') {
        return None;
    }
    let idx = trimmed
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .filter(|&i| i > 0)?;
    let num: f64 = trimmed[..idx].parse().ok()?;
    if !num.is_finite() || num < 0.0 {
        return None;
    }
    let factor = match trimmed[idx..].trim().to_ascii_lowercase().as_str() {
        "b" | "byte" | "bytes" => 1.0,
        "kb" => 1e3,
        "kib" => 1024.0,
        "mb" => 1e6,
        "mib" => 1_048_576.0,
        "gb" => 1e9,
        "gib" => 1_073_741_824.0,
        "tb" => 1e12,
        "tib" => 1_099_511_627_776.0,
        "pb" => 1e15,
        "pib" => 1_125_899_906_842_624.0,
        _ => return None,
    };
    Some(num * factor)
}

fn try_data_size(trimmed: &str) -> Option<(&'static str, Document)> {
    let bytes = parse_data_size(trimmed)?;
    let units = [
        ("B", 1.0),
        ("KB", 1e3),
        ("KiB", 1024.0),
        ("MB", 1e6),
        ("MiB", 1_048_576.0),
        ("GB", 1e9),
        ("GiB", 1_073_741_824.0),
        ("TB", 1e12),
        ("TiB", 1_099_511_627_776.0),
    ];
    let fields = units
        .into_iter()
        .filter_map(|(unit, factor)| {
            let v = bytes / factor;
            (0.01..1_000_000.0).contains(&v).then(|| {
                let text = if (v - v.round()).abs() < 1e-6 {
                    format!("{:.0}", v.round())
                } else {
                    format!("{v:.2}")
                };
                (unit.to_owned(), format!("{text} {unit}"))
            })
        })
        .collect::<Vec<_>>();
    (!fields.is_empty()).then(|| {
        kv_card(
            false,
            tr("Data size").to_owned(),
            trimmed,
            fields,
            String::new(),
        )
        .map(|doc| ("DATA SIZE", doc))
    })?
}

// ── 18. Regex ──

fn parse_regex(trimmed: &str) -> Option<(&str, &str)> {
    if trimmed.len() < 3
        || trimmed.len() > 256
        || trimmed.contains('\n')
        || !trimmed.starts_with('/')
    {
        return None;
    }
    let last_slash = trimmed.rfind('/')?;
    if last_slash == 0 {
        return None;
    }
    let pattern = &trimmed[1..last_slash];
    let flags = &trimmed[last_slash + 1..];
    if pattern.is_empty()
        || !flags
            .bytes()
            .all(|b| matches!(b, b'g' | b'i' | b'm' | b's' | b'u' | b'y'))
    {
        return None;
    }
    // 拦截含有未转义 `/` 的 Unix 路径，并对单字符标志或无标志字面量要求含正则元字符。
    let mut escaped = false;
    for ch in pattern.chars() {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '/' {
            return None;
        }
    }
    let has_meta = pattern.bytes().any(|b| {
        matches!(
            b,
            b'\\'
                | b'^'
                | b'$'
                | b'.'
                | b'*'
                | b'+'
                | b'?'
                | b'('
                | b')'
                | b'['
                | b']'
                | b'{'
                | b'}'
                | b'|'
        )
    });
    if flags.len() <= 1 && !has_meta {
        return None;
    }
    Some((pattern, flags))
}

fn try_regex(trimmed: &str) -> Option<(&'static str, Document)> {
    let (pattern, flags) = parse_regex(trimmed)?;
    let mut flag_descs = Vec::new();
    for (flag, desc) in [
        ('g', "global"),
        ('i', "case-insensitive"),
        ('m', "multiline"),
        ('s', "dotAll"),
        ('u', "unicode"),
        ('y', "sticky"),
    ] {
        if flags.contains(flag) {
            flag_descs.push(desc);
        }
    }
    let mut fields = vec![
        ("Pattern".to_owned(), pattern.to_owned()),
        (
            "Flags".to_owned(),
            if flags.is_empty() {
                "(none)".to_owned()
            } else {
                flags.to_owned()
            },
        ),
    ];
    if !flag_descs.is_empty() {
        fields.push(("Modes".to_owned(), flag_descs.join(", ")));
    }
    let doc = kv_card(
        false,
        tr("Regular expression").to_owned(),
        trimmed,
        fields,
        String::new(),
    )?;
    Some(("REGEX", doc))
}

// ── 19. Coordinate ──

fn parse_coordinate(trimmed: &str) -> Option<(f64, f64)> {
    if trimmed.len() < 5 || trimmed.len() > 48 || trimmed.contains('\n') {
        return None;
    }
    let (a, b) = trimmed.split_once(',')?;
    let a = a.trim();
    let b = b.trim();
    if !a.contains('.') || !b.contains('.') {
        return None;
    }
    let lat: f64 = a.parse().ok()?;
    let lng: f64 = b.parse().ok()?;
    ((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lng)).then_some((lat, lng))
}

fn format_dms(deg: f64, pos_dir: char, neg_dir: char) -> String {
    let dir = if deg >= 0.0 { pos_dir } else { neg_dir };
    let abs = deg.abs();
    let d = abs.floor() as u32;
    let m_f = (abs - f64::from(d)) * 60.0;
    let m = m_f.floor() as u32;
    let s = (m_f - f64::from(m)) * 60.0;
    format!("{d}°{m}′{s:.1}″{dir}")
}

fn try_coordinate(trimmed: &str) -> Option<(&'static str, Document)> {
    let (lat, lng) = parse_coordinate(trimmed)?;
    let dms = format!(
        "{}, {}",
        format_dms(lat, 'N', 'S'),
        format_dms(lng, 'E', 'W')
    );
    let doc = kv_card(
        false,
        tr("Geographic coordinate").to_owned(),
        trimmed,
        vec![
            ("Decimal".to_owned(), format!("{lat:.6}, {lng:.6}")),
            ("DMS".to_owned(), dms),
        ],
        String::new(),
    )?;
    Some(("COORDINATE", doc))
}

// ── 20. MIME Type ──

fn parse_mime(trimmed: &str) -> Option<(&str, &str)> {
    if trimmed.len() < 3 || trimmed.len() > 100 || trimmed.contains(char::is_whitespace) {
        return None;
    }
    let (kind, subtype) = trimmed.split_once('/')?;
    if !matches!(
        kind.to_ascii_lowercase().as_str(),
        "application"
            | "audio"
            | "font"
            | "image"
            | "message"
            | "model"
            | "multipart"
            | "text"
            | "video"
    ) {
        return None;
    }
    let valid_sub = !subtype.is_empty()
        && !subtype.contains('/')
        && subtype
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$&-.^_+".contains(&b));
    valid_sub.then_some((kind, subtype))
}

fn mime_description(lower: &str) -> &'static str {
    match lower {
        "application/json" => "JSON data",
        "application/xml" => "XML document",
        "application/pdf" => "PDF document",
        "application/zip" => "ZIP archive",
        "application/gzip" => "Gzip archive",
        "application/javascript" => "JavaScript",
        "application/typescript" => "TypeScript",
        "application/octet-stream" => "Binary data",
        "application/wasm" => "WebAssembly",
        "text/html" => "HTML document",
        "text/css" => "CSS stylesheet",
        "text/plain" => "Plain text",
        "text/markdown" => "Markdown document",
        "text/csv" => "CSV data",
        "image/png" => "PNG image",
        "image/jpeg" => "JPEG image",
        "image/gif" => "GIF image",
        "image/svg+xml" => "SVG image",
        "image/webp" => "WebP image",
        "audio/mpeg" => "MP3 audio",
        "video/mp4" => "MP4 video",
        "video/webm" => "WebM video",
        _ => "MIME media type",
    }
}

fn try_mime(trimmed: &str) -> Option<(&'static str, Document)> {
    let (kind, subtype) = parse_mime(trimmed)?;
    let lower = trimmed.to_ascii_lowercase();
    let doc = kv_card(
        false,
        "MIME Type".to_owned(),
        trimmed,
        vec![
            ("Type".to_owned(), kind.to_ascii_lowercase()),
            ("Subtype".to_owned(), subtype.to_ascii_lowercase()),
            (
                "Description".to_owned(),
                mime_description(&lower).to_owned(),
            ),
        ],
        String::new(),
    )?;
    Some(("MIME TYPE", doc))
}

// ── 21. HTTP Status Code ──

fn parse_http_status(trimmed: &str) -> Option<(u16, &'static str, &'static str)> {
    if trimmed.len() != 3 || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let code: u16 = trimmed.parse().ok()?;
    let reason = match code {
        100 => "Continue",
        101 => "Switching Protocols",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        410 => "Gone",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        418 => "I'm a teapot",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => return None,
    };
    let category = match code {
        100..=199 => "Informational",
        200..=299 => "Success",
        300..=399 => "Redirection",
        400..=499 => "Client Error",
        _ => "Server Error",
    };
    Some((code, reason, category))
}

fn try_http_status(trimmed: &str) -> Option<(&'static str, Document)> {
    let (code, reason, category) = parse_http_status(trimmed)?;
    let doc = kv_card(
        false,
        format!("HTTP {code} {reason}"),
        "",
        vec![
            ("Code".to_owned(), code.to_string()),
            ("Category".to_owned(), category.to_owned()),
            ("Reason".to_owned(), reason.to_owned()),
        ],
        String::new(),
    )?;
    Some(("HTTP", doc))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_structured_developers_payloads() {
        assert_eq!(
            classify("https://github.com/51hhh/Clippy?tab=readme")
                .unwrap()
                .0,
            "URL"
        );
        let (json_badge, json_doc) = classify(r#"{"a":1,"b":[2,3]}"#).unwrap();
        assert_eq!(json_badge, "JSON");
        assert!(matches!(
            json_doc.blocks.as_slice(),
            [Block::Code { raw, .. }] if raw.contains('\n')
        ));

        let jwt =
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiI0MiIsImlhdCI6MTcwMDAwMDAwMH0.sig";
        let (jwt_badge, jwt_doc) = classify(jwt).unwrap();
        assert_eq!(jwt_badge, "JWT");
        assert_eq!(jwt_doc.blocks.len(), 3);

        let (color_badge, color_doc) = classify("#3b82f6").unwrap();
        assert_eq!(color_badge, "COLOR");
        assert!(matches!(
            color_doc.blocks.as_slice(),
            [Block::ColorCard { rgba: [0x3b, 0x82, 0xf6, 255], fields, .. }] if fields.len() == 3
        ));
        assert_eq!(classify("rgba(16, 185, 129, 0.5)").unwrap().0, "COLOR");
        assert_eq!(classify("hsl(217, 91%, 60%)").unwrap().0, "COLOR");

        assert_eq!(
            classify("aGVsbG8gY2xpcHB5IHdvcmxkIQ==").unwrap().0,
            "BASE64"
        );
        assert_eq!(classify("hello%20clippy%21%3F").unwrap().0, "URL ENCODED");
        assert_eq!(classify("1 &lt; 2 &amp; 3").unwrap().0, "HTML ENTITY");
        assert_eq!(classify(r"\u4f60\u597d").unwrap().0, "UNICODE");
        assert_eq!(classify("0x636c69707079").unwrap().0, "HEX");

        // 合法 16 字节随机 MD5 不应被误判为 Base64 或 Hex 文本。
        assert_eq!(
            classify("5d41402abc4b2a76b9719d911017c592").unwrap().0,
            "HASH"
        );
        assert_eq!(classify("1700000000").unwrap().0, "TIMESTAMP");
        assert_eq!(
            classify("550e8400-e29b-41d4-a716-446655440000").unwrap().0,
            "UUID"
        );
        assert_eq!(classify("192.168.1.10/24").unwrap().0, "IPv4");
        assert_eq!(classify("user@example.com").unwrap().0, "EMAIL");
        assert_eq!(classify("aa:bb:cc:dd:ee:ff").unwrap().0, "MAC");
        assert_eq!(classify("0 9 * * 1-5").unwrap().0, "CRON");
        assert_eq!(classify("2026-12-08T10:30:00Z").unwrap().0, "DATE");
        assert_eq!(classify("v2.0.0-rc.1").unwrap().0, "SEMVER");
        assert_eq!(classify("0xdeadbeef").unwrap().0, "NUMBER");
        assert_eq!(classify("128 MiB").unwrap().0, "DATA SIZE");
        assert_eq!(classify("/^[a-z]+$/i").unwrap().0, "REGEX");
        assert_eq!(classify("31.2304, 121.4737").unwrap().0, "COORDINATE");
        assert_eq!(classify("application/json").unwrap().0, "MIME TYPE");
        assert_eq!(classify("404").unwrap().0, "HTTP");
    }

    #[test]
    fn guards_prevent_common_false_positives() {
        // Unix 路径不应误判为正则表达式；纯数字串不应误判为 Hex/进制卡片；纯句子不应误判为 Cron。
        assert!(classify("/usr/bin/g").is_none());
        assert!(classify("/tmp/s").is_none());
        assert!(classify("42").is_none());
        assert!(classify("2026").is_none());
        assert!(classify("31323334").is_none());
        assert!(classify("41424344").is_none());
        assert_eq!(classify("0x31323334").unwrap().0, "HEX");
        assert_eq!(classify("636c69707079").unwrap().0, "HEX");
        assert!(classify("1 2 3 4 5").is_none());
        assert!(classify("[A plain checklist]").is_none());
        assert!(classify("Let's call later.").is_none());
    }
}
