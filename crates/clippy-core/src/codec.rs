use base64::{
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD},
    Engine,
};
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, Utc};
use md5::Md5;
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde_json::Value;
use sha2::{Digest, Sha256, Sha512};
use url::Url;

/// RFC 3986 非保留字符集之外的字节均进行百分号编码，与原 URL 组件编码规则保持一致。
const URL_ESCAPE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// 单个结构化解码字段（供工具窗口逐项展示与单键复制）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodecField {
    pub label: String,
    pub value: String,
}

/// 编解码/哈希/格式化的统一输出。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodecOutput {
    pub primary: String,
    pub fields: Vec<CodecField>,
}

impl CodecOutput {
    fn plain(primary: impl Into<String>) -> Self {
        Self {
            primary: primary.into(),
            fields: Vec::new(),
        }
    }

    fn structured(primary: impl Into<String>, fields: Vec<CodecField>) -> Self {
        Self {
            primary: primary.into(),
            fields,
        }
    }
}

/// Clippy v0.2 支持的全部 21 种本地文本编解码、格式化与哈希运算。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodecOp {
    FormatJson,
    Base64Encode,
    Base64Decode,
    UrlEncode,
    UrlDecode,
    HexEncode,
    HexDecode,
    MinifyJson,
    UrlParse,
    HtmlEncode,
    HtmlDecode,
    UnicodeEscape,
    UnicodeUnescape,
    Rot13,
    Md5,
    Sha1,
    Sha256,
    Sha512,
    JwtDecode,
    TimestampConvert,
    NumberBase,
}

impl CodecOp {
    pub const ALL: [Self; 21] = [
        Self::FormatJson,
        Self::Base64Encode,
        Self::Base64Decode,
        Self::UrlEncode,
        Self::UrlDecode,
        Self::HexEncode,
        Self::HexDecode,
        Self::MinifyJson,
        Self::UrlParse,
        Self::HtmlEncode,
        Self::HtmlDecode,
        Self::UnicodeEscape,
        Self::UnicodeUnescape,
        Self::Rot13,
        Self::Md5,
        Self::Sha1,
        Self::Sha256,
        Self::Sha512,
        Self::JwtDecode,
        Self::TimestampConvert,
        Self::NumberBase,
    ];

    /// 与 `ToolsWindow` 下拉菜单索引（2..=22，0=翻译、1=Markdown 预览）一一对应的下标。
    pub fn from_tools_index(index: i32) -> Option<Self> {
        let offset = usize::try_from(index.checked_sub(2)?).ok()?;
        Self::ALL.get(offset).copied()
    }

    pub fn tools_index(self) -> i32 {
        Self::ALL
            .iter()
            .position(|op| *op == self)
            .expect("CodecOp 枚举已完整登记") as i32
            + 2
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::FormatJson => "Format JSON",
            Self::Base64Encode => "Encode Base64",
            Self::Base64Decode => "Decode Base64",
            Self::UrlEncode => "Encode URL component",
            Self::UrlDecode => "Decode URL component",
            Self::HexEncode => "Encode hex",
            Self::HexDecode => "Decode hex",
            Self::MinifyJson => "Minify JSON",
            Self::UrlParse => "Parse URL",
            Self::HtmlEncode => "Encode HTML entities",
            Self::HtmlDecode => "Decode HTML entities",
            Self::UnicodeEscape => "Escape Unicode",
            Self::UnicodeUnescape => "Unescape Unicode",
            Self::Rot13 => "ROT13",
            Self::Md5 => "MD5 hash",
            Self::Sha1 => "SHA-1 hash",
            Self::Sha256 => "SHA-256 hash",
            Self::Sha512 => "SHA-512 hash",
            Self::JwtDecode => "Decode JWT",
            Self::TimestampConvert => "Convert timestamp",
            Self::NumberBase => "Convert number base",
        }
    }

    pub fn reverse(self) -> Option<Self> {
        Some(match self {
            Self::FormatJson => Self::MinifyJson,
            Self::MinifyJson => Self::FormatJson,
            Self::Base64Encode => Self::Base64Decode,
            Self::Base64Decode => Self::Base64Encode,
            Self::UrlEncode => Self::UrlDecode,
            Self::UrlDecode => Self::UrlEncode,
            Self::HexEncode => Self::HexDecode,
            Self::HexDecode => Self::HexEncode,
            Self::HtmlEncode => Self::HtmlDecode,
            Self::HtmlDecode => Self::HtmlEncode,
            Self::UnicodeEscape => Self::UnicodeUnescape,
            Self::UnicodeUnescape => Self::UnicodeEscape,
            Self::Rot13 => Self::Rot13,
            Self::UrlParse
            | Self::Md5
            | Self::Sha1
            | Self::Sha256
            | Self::Sha512
            | Self::JwtDecode
            | Self::TimestampConvert
            | Self::NumberBase => return None,
        })
    }

    pub fn run(self, input: &str) -> Result<CodecOutput, String> {
        match self {
            Self::FormatJson => {
                let value: Value =
                    serde_json::from_str(input).map_err(|err| format!("Invalid JSON: {err}"))?;
                let formatted = serde_json::to_string_pretty(&value)
                    .map_err(|err| format!("Could not format JSON: {err}"))?;
                Ok(CodecOutput::plain(formatted))
            }
            Self::MinifyJson => {
                let value: Value =
                    serde_json::from_str(input).map_err(|err| format!("Invalid JSON: {err}"))?;
                let compact = serde_json::to_string(&value)
                    .map_err(|err| format!("Could not minify JSON: {err}"))?;
                Ok(CodecOutput::plain(compact))
            }
            Self::Base64Encode => Ok(CodecOutput::plain(STANDARD.encode(input))),
            Self::Base64Decode => decode_base64_utf8(input).map(CodecOutput::plain),
            Self::UrlEncode => Ok(CodecOutput::plain(
                utf8_percent_encode(input, URL_ESCAPE).to_string(),
            )),
            Self::UrlDecode => percent_decode_str(input)
                .decode_utf8()
                .map(|text| CodecOutput::plain(text.into_owned()))
                .map_err(|err| format!("Invalid UTF-8 in URL text: {err}")),
            Self::HexEncode => Ok(CodecOutput::plain(encode_hex(input.as_bytes()))),
            Self::HexDecode => decode_hex(input).map(CodecOutput::plain),
            Self::UrlParse => parse_url(input),
            Self::HtmlEncode => Ok(CodecOutput::plain(html_encode(input))),
            Self::HtmlDecode => Ok(CodecOutput::plain(html_decode(input))),
            Self::UnicodeEscape => Ok(CodecOutput::plain(unicode_escape(input))),
            Self::UnicodeUnescape => Ok(CodecOutput::plain(unicode_unescape(input))),
            Self::Rot13 => Ok(CodecOutput::plain(rot13(input))),
            Self::Md5 => Ok(CodecOutput::plain(encode_hex(&Md5::digest(
                input.as_bytes(),
            )))),
            Self::Sha1 => Ok(CodecOutput::plain(encode_hex(&sha1_digest(
                input.as_bytes(),
            )))),
            Self::Sha256 => Ok(CodecOutput::plain(encode_hex(&Sha256::digest(
                input.as_bytes(),
            )))),
            Self::Sha512 => Ok(CodecOutput::plain(encode_hex(&Sha512::digest(
                input.as_bytes(),
            )))),
            Self::JwtDecode => decode_jwt(input),
            Self::TimestampConvert => convert_timestamp(input),
            Self::NumberBase => convert_number_base(input),
        }
    }
}

/// 根据剪贴板或输入文本特征给出高置信度的推荐动作，避免误判纯文本。
pub fn smart_suggest(input: &str) -> Option<CodecOp> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if looks_like_jwt(trimmed) {
        return Some(CodecOp::JwtDecode);
    }
    if looks_like_url(trimmed) {
        return Some(CodecOp::UrlParse);
    }
    if (trimmed.starts_with('{') || trimmed.starts_with('['))
        && serde_json::from_str::<Value>(trimmed).is_ok()
    {
        return Some(CodecOp::FormatJson);
    }
    if has_percent_encoding(trimmed) {
        return Some(CodecOp::UrlDecode);
    }
    if has_unicode_escape(trimmed) {
        return Some(CodecOp::UnicodeUnescape);
    }
    if has_html_entity(trimmed) {
        return Some(CodecOp::HtmlDecode);
    }
    if looks_like_unix_timestamp(trimmed) {
        return Some(CodecOp::TimestampConvert);
    }
    if looks_like_prefixed_number(trimmed) {
        return Some(CodecOp::NumberBase);
    }
    if looks_like_base64(trimmed) {
        return Some(CodecOp::Base64Decode);
    }
    None
}

fn decode_base64_bytes(trimmed: &str) -> Result<Vec<u8>, String> {
    STANDARD
        .decode(trimmed)
        .or_else(|_| STANDARD_NO_PAD.decode(trimmed))
        .or_else(|_| URL_SAFE.decode(trimmed))
        .or_else(|_| URL_SAFE_NO_PAD.decode(trimmed))
        .map_err(|_| "Invalid Base64 text".to_owned())
}

fn decode_base64_utf8(input: &str) -> Result<String, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Enter Base64 text to decode".to_owned());
    }
    let bytes = decode_base64_bytes(trimmed)?;
    String::from_utf8(bytes).map_err(|_| "Decoded Base64 bytes are not valid UTF-8".to_owned())
}

fn encode_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn decode_hex(input: &str) -> Result<String, String> {
    let trimmed = input.trim();
    if !trimmed.is_ascii() || !trimmed.len().is_multiple_of(2) {
        return Err("Enter pairs of hex digits".to_owned());
    }
    let bytes = (0..trimmed.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&trimmed[index..index + 2], 16))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "Enter valid hex digits (0-9, a-f)".to_owned())?;
    String::from_utf8(bytes).map_err(|_| "Decoded hex bytes are not valid UTF-8".to_owned())
}

fn parse_url(input: &str) -> Result<CodecOutput, String> {
    let url = Url::parse(input.trim()).map_err(|err| format!("Invalid URL: {err}"))?;
    let mut fields = Vec::new();
    let push = |fields: &mut Vec<CodecField>, label: &str, value: String| {
        fields.push(CodecField {
            label: label.to_owned(),
            value,
        });
    };

    push(&mut fields, "Protocol", format!("{}:", url.scheme()));
    if let Some(host) = url.host_str() {
        push(&mut fields, "Host", host.to_owned());
    }
    if let Some(port) = url.port() {
        push(&mut fields, "Port", port.to_string());
    }
    push(&mut fields, "Pathname", url.path().to_owned());
    if let Some(query) = url.query() {
        push(&mut fields, "Search", format!("?{query}"));
        for (key, value) in url.query_pairs() {
            push(&mut fields, &format!("Query: {key}"), value.into_owned());
        }
    }
    if let Some(fragment) = url.fragment() {
        push(&mut fields, "Hash", format!("#{fragment}"));
    }

    let primary = fields
        .iter()
        .map(|field| format!("{}: {}", field.label, field.value))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(CodecOutput::structured(primary, fields))
}

fn html_encode(input: &str) -> String {
    let mut encoded = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => encoded.push_str("&amp;"),
            '<' => encoded.push_str("&lt;"),
            '>' => encoded.push_str("&gt;"),
            '"' => encoded.push_str("&quot;"),
            '\'' => encoded.push_str("&#39;"),
            other => encoded.push(other),
        }
    }
    encoded
}

fn html_decode(input: &str) -> String {
    const MAX_HTML_ENTITY_BYTES: usize = 16;

    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let after_amp = &rest[pos + 1..];
        if let Some(semi) = after_amp
            .as_bytes()
            .iter()
            .take(MAX_HTML_ENTITY_BYTES)
            .position(|&b| b == b';')
        {
            let entity = &after_amp[..semi];
            if let Some(decoded) = decode_entity(entity) {
                out.push(decoded);
                rest = &after_amp[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after_amp;
    }
    out.push_str(rest);
    out
}

fn decode_entity(entity: &str) -> Option<char> {
    match entity {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some('\u{00A0}'),
        _ if entity.starts_with("#x") || entity.starts_with("#X") => {
            let code = u32::from_str_radix(&entity[2..], 16).ok()?;
            char::from_u32(code).filter(|c| *c != '\0')
        }
        _ if entity.starts_with('#') => {
            let code = entity[1..].parse::<u32>().ok()?;
            char::from_u32(code).filter(|c| *c != '\0')
        }
        _ => None,
    }
}

fn unicode_escape(input: &str) -> String {
    use std::fmt::Write;

    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let code = ch as u32;
        if (0x20..=0x7E).contains(&code) {
            out.push(ch);
        } else {
            let mut units = [0u16; 2];
            for unit in ch.encode_utf16(&mut units) {
                let _ = write!(out, "\\u{unit:04x}");
            }
        }
    }
    out
}

fn unicode_unescape(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut idx = 0;

    while idx < bytes.len() {
        if idx + 1 < bytes.len() && bytes[idx] == b'\\' && bytes[idx + 1] == b'u' {
            // 优先匹配 `\u{XXXXXX}` 扩展语法。
            if idx + 2 < bytes.len() && bytes[idx + 2] == b'{' {
                if let Some(close_rel) = bytes[idx + 3..].iter().take(8).position(|&b| b == b'}') {
                    let hex_bytes = &bytes[idx + 3..idx + 3 + close_rel];
                    if !hex_bytes.is_empty()
                        && hex_bytes.len() <= 6
                        && hex_bytes.iter().all(u8::is_ascii_hexdigit)
                    {
                        let hex_slice = &input[idx + 3..idx + 3 + close_rel];
                        if let Ok(code) = u32::from_str_radix(hex_slice, 16) {
                            if let Some(ch) = char::from_u32(code) {
                                out.push(ch);
                                idx += 4 + close_rel;
                                continue;
                            }
                        }
                    }
                }
            }
            // 标准 `\uXXXX`（支持 UTF-16 代理对）。
            if idx + 6 <= bytes.len() && bytes[idx + 2..idx + 6].iter().all(u8::is_ascii_hexdigit) {
                if let Ok(unit) = u16::from_str_radix(&input[idx + 2..idx + 6], 16) {
                    if (0xD800..=0xDBFF).contains(&unit)
                        && idx + 12 <= bytes.len()
                        && bytes[idx + 6] == b'\\'
                        && bytes[idx + 7] == b'u'
                        && bytes[idx + 8..idx + 12].iter().all(u8::is_ascii_hexdigit)
                    {
                        if let Ok(low) = u16::from_str_radix(&input[idx + 8..idx + 12], 16) {
                            if (0xDC00..=0xDFFF).contains(&low) {
                                let combined = 0x10000
                                    + (((u32::from(unit) - 0xD800) << 10)
                                        | (u32::from(low) - 0xDC00));
                                if let Some(ch) = char::from_u32(combined) {
                                    out.push(ch);
                                    idx += 12;
                                    continue;
                                }
                            }
                        }
                    }
                    if let Some(ch) = char::from_u32(u32::from(unit)) {
                        out.push(ch);
                        idx += 6;
                        continue;
                    }
                }
            }
        }
        let ch = input[idx..]
            .chars()
            .next()
            .expect("idx 始终落在 UTF-8 字符边界上");
        out.push(ch);
        idx += ch.len_utf8();
    }

    out
}

fn rot13(input: &str) -> String {
    input
        .chars()
        .map(|ch| match ch {
            'a'..='z' => (((ch as u8 - b'a') + 13) % 26 + b'a') as char,
            'A'..='Z' => (((ch as u8 - b'A') + 13) % 26 + b'A') as char,
            other => other,
        })
        .collect()
}

/// 纯 Rust FIPS 180-4 / RFC 3174 SHA-1 实现，避免引入额外第三方 crate。
fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = data.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for block in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for (i, &chunk) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(chunk);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }

    let mut digest = [0u8; 20];
    for (idx, word) in h.iter().enumerate() {
        digest[idx * 4..idx * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    digest
}

fn decode_jwt_part(part: &str, name: &str) -> Result<Value, String> {
    let bytes = URL_SAFE_NO_PAD
        .decode(part)
        .or_else(|_| URL_SAFE.decode(part))
        .map_err(|_| format!("Invalid Base64URL in JWT {name}"))?;
    let json_str =
        String::from_utf8(bytes).map_err(|_| format!("JWT {name} is not valid UTF-8"))?;
    serde_json::from_str(&json_str).map_err(|err| format!("Invalid JSON in JWT {name}: {err}"))
}

fn decode_jwt(input: &str) -> Result<CodecOutput, String> {
    let parts: Vec<&str> = input.trim().split('.').collect();
    if parts.len() != 3 || parts[0].is_empty() || parts[1].is_empty() {
        return Err("Invalid JWT format (expected header.payload.signature)".to_owned());
    }

    let header = decode_jwt_part(parts[0], "header")?;
    let payload = decode_jwt_part(parts[1], "payload")?;
    let header_pretty =
        serde_json::to_string_pretty(&header).map_err(|err| format!("JWT header error: {err}"))?;
    let payload_pretty = serde_json::to_string_pretty(&payload)
        .map_err(|err| format!("JWT payload error: {err}"))?;

    let mut fields = vec![
        CodecField {
            label: "Header".to_owned(),
            value: header_pretty.clone(),
        },
        CodecField {
            label: "Payload".to_owned(),
            value: payload_pretty.clone(),
        },
    ];

    let now = Utc::now();
    for (claim, label) in [
        ("iat", "Issued at (iat)"),
        ("nbf", "Not before (nbf)"),
        ("exp", "Expires (exp)"),
    ] {
        if let Some(secs) = payload.get(claim).and_then(Value::as_i64) {
            if let Some(dt) = DateTime::from_timestamp(secs, 0) {
                fields.push(CodecField {
                    label: label.to_owned(),
                    value: dt.to_rfc3339(),
                });
            }
        }
    }

    let status = match payload.get("exp").and_then(Value::as_i64) {
        Some(exp) => match DateTime::from_timestamp(exp, 0) {
            Some(dt) if dt < now => format!("Expired ({})", dt.to_rfc3339()),
            Some(dt) => format!("Valid until {}", dt.to_rfc3339()),
            None => "Invalid exp timestamp".to_owned(),
        },
        None => "No expiry claim".to_owned(),
    };
    fields.push(CodecField {
        label: "Status".to_owned(),
        value: status.clone(),
    });
    fields.push(CodecField {
        label: "Signature".to_owned(),
        value: if parts[2].is_empty() {
            "(empty)".to_owned()
        } else {
            parts[2].to_owned()
        },
    });

    let primary =
        format!("Header:\n{header_pretty}\n\nPayload:\n{payload_pretty}\n\nStatus: {status}");
    Ok(CodecOutput::structured(primary, fields))
}

fn convert_timestamp(input: &str) -> Result<CodecOutput, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Enter a Unix timestamp or ISO date string".to_owned());
    }

    let dt: DateTime<Utc> = if let Ok(raw) = trimmed.parse::<i64>() {
        // 绝对值 >= 1e12 按毫秒处理（覆盖 2001 年后的 13 位毫秒级时间戳）。
        if raw.unsigned_abs() >= 1_000_000_000_000 {
            let secs = raw.div_euclid(1_000);
            let millis = raw.rem_euclid(1_000) as u32;
            DateTime::from_timestamp(secs, millis * 1_000_000)
                .ok_or_else(|| "Timestamp out of range".to_owned())?
        } else {
            DateTime::from_timestamp(raw, 0).ok_or_else(|| "Timestamp out of range".to_owned())?
        }
    } else if let Ok(fixed) = DateTime::parse_from_rfc3339(trimmed) {
        fixed.with_timezone(&Utc)
    } else if let Ok(rfc2822) = DateTime::parse_from_rfc2822(trimmed) {
        rfc2822.with_timezone(&Utc)
    } else if let Some(naive) = parse_naive_datetime(trimmed) {
        naive.and_utc()
    } else if let Some(date) = parse_naive_date(trimmed) {
        date.and_hms_opt(0, 0, 0)
            .ok_or_else(|| "Invalid calendar date".to_owned())?
            .and_utc()
    } else {
        return Err("Enter a Unix timestamp or ISO 8601 date string".to_owned());
    };

    let unix_secs = dt.timestamp();
    let unix_millis = dt.timestamp_millis();
    let utc_iso = dt.to_rfc3339();
    let local_str = dt
        .with_timezone(&Local)
        .format("%Y-%m-%d %H:%M:%S %:z")
        .to_string();
    let relative = format_relative_time(dt, Utc::now());

    let fields = vec![
        CodecField {
            label: "Unix (seconds)".to_owned(),
            value: unix_secs.to_string(),
        },
        CodecField {
            label: "Unix (milliseconds)".to_owned(),
            value: unix_millis.to_string(),
        },
        CodecField {
            label: "UTC (ISO 8601)".to_owned(),
            value: utc_iso.clone(),
        },
        CodecField {
            label: "Local time".to_owned(),
            value: local_str.clone(),
        },
        CodecField {
            label: "Relative".to_owned(),
            value: relative.clone(),
        },
    ];
    let primary = format!(
        "Unix (seconds): {unix_secs}\nUnix (milliseconds): {unix_millis}\nUTC: {utc_iso}\nLocal: {local_str}\nRelative: {relative}"
    );
    Ok(CodecOutput::structured(primary, fields))
}

fn parse_naive_datetime(text: &str) -> Option<NaiveDateTime> {
    const FORMATS: [&str; 6] = [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y/%m/%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
    ];
    FORMATS
        .iter()
        .find_map(|fmt| NaiveDateTime::parse_from_str(text, fmt).ok())
}

fn parse_naive_date(text: &str) -> Option<NaiveDate> {
    ["%Y-%m-%d", "%Y/%m/%d"]
        .iter()
        .find_map(|fmt| NaiveDate::parse_from_str(text, fmt).ok())
}

fn format_relative_time(target: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let diff = target.signed_duration_since(now).num_seconds();
    if diff == 0 {
        return "just now".to_owned();
    }
    let abs = diff.unsigned_abs();
    let unit = if abs < 60 {
        format!("{abs}s")
    } else if abs < 3_600 {
        format!("{}m", abs / 60)
    } else if abs < 86_400 {
        format!("{}h", abs / 3_600)
    } else {
        format!("{}d", abs / 86_400)
    };
    if diff > 0 {
        format!("in {unit}")
    } else {
        format!("{unit} ago")
    }
}

fn convert_number_base(input: &str) -> Result<CodecOutput, String> {
    let cleaned = input.trim().replace('_', "");
    if cleaned.is_empty() {
        return Err("Enter a decimal, 0x hex, 0b binary, or 0o octal integer".to_owned());
    }

    let (negative, digits) = if let Some(rest) = cleaned.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = cleaned.strip_prefix('+') {
        (false, rest)
    } else {
        (false, cleaned.as_str())
    };
    if digits.starts_with('+') || digits.starts_with('-') {
        return Err("Enter a single sign before the number".to_owned());
    }

    let (radix, body) = if let Some(rest) = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        (16, rest)
    } else if let Some(rest) = digits
        .strip_prefix("0b")
        .or_else(|| digits.strip_prefix("0B"))
    {
        (2, rest)
    } else if let Some(rest) = digits
        .strip_prefix("0o")
        .or_else(|| digits.strip_prefix("0O"))
    {
        (8, rest)
    } else {
        (10, digits)
    };

    if body.is_empty() {
        return Err("Enter digits after the base prefix".to_owned());
    }
    if body.starts_with('+') || body.starts_with('-') {
        return Err("Enter a single sign before the number".to_owned());
    }
    let magnitude = i128::from_str_radix(body, radix)
        .map_err(|_| "Enter a valid integer (decimal, 0x..., 0b..., or 0o...)".to_owned())?;
    let value = if negative {
        magnitude
            .checked_neg()
            .ok_or_else(|| "Integer out of range".to_owned())?
    } else {
        magnitude
    };

    let sign = if value < 0 { "-" } else { "" };
    let abs = value.unsigned_abs();
    let dec_str = value.to_string();
    let hex_str = format!("{sign}0x{abs:x}");
    let bin_str = format!("{sign}0b{abs:b}");
    let oct_str = format!("{sign}0o{abs:o}");

    let fields = vec![
        CodecField {
            label: "Decimal (10)".to_owned(),
            value: dec_str.clone(),
        },
        CodecField {
            label: "Hexadecimal (16)".to_owned(),
            value: hex_str.clone(),
        },
        CodecField {
            label: "Binary (2)".to_owned(),
            value: bin_str.clone(),
        },
        CodecField {
            label: "Octal (8)".to_owned(),
            value: oct_str.clone(),
        },
    ];
    let primary = format!("DEC: {dec_str}\nHEX: {hex_str}\nBIN: {bin_str}\nOCT: {oct_str}");
    Ok(CodecOutput::structured(primary, fields))
}

fn looks_like_jwt(trimmed: &str) -> bool {
    let mut parts = trimmed.split('.');
    let (Some(header), Some(payload), Some(_sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    !header.is_empty()
        && !payload.is_empty()
        && decode_jwt_part(header, "header").is_ok()
        && decode_jwt_part(payload, "payload").is_ok()
}

fn looks_like_url(trimmed: &str) -> bool {
    let lower = trimmed.to_ascii_lowercase();
    (lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("ws://")
        || lower.starts_with("wss://")
        || lower.starts_with("ftp://"))
        && !trimmed.contains(char::is_whitespace)
        && Url::parse(trimmed).is_ok()
}

fn has_percent_encoding(trimmed: &str) -> bool {
    let bytes = trimmed.as_bytes();
    bytes
        .windows(3)
        .any(|w| w[0] == b'%' && w[1].is_ascii_hexdigit() && w[2].is_ascii_hexdigit())
}

fn has_unicode_escape(trimmed: &str) -> bool {
    let bytes = trimmed.as_bytes();
    (0..bytes.len()).any(|i| {
        i + 6 <= bytes.len()
            && bytes[i] == b'\\'
            && bytes[i + 1] == b'u'
            && bytes[i + 2..i + 6].iter().all(u8::is_ascii_hexdigit)
    })
}

fn has_html_entity(trimmed: &str) -> bool {
    [
        "&amp;", "&lt;", "&gt;", "&quot;", "&#39;", "&apos;", "&nbsp;",
    ]
    .iter()
    .any(|entity| trimmed.contains(entity))
        || trimmed.contains("&#x")
        || trimmed.contains("&#X")
}

fn looks_like_unix_timestamp(trimmed: &str) -> bool {
    let len = trimmed.len();
    (len == 10 || len == 13) && trimmed.bytes().all(|b| b.is_ascii_digit())
}

fn looks_like_prefixed_number(trimmed: &str) -> bool {
    let digits = trimmed
        .strip_prefix('-')
        .or_else(|| trimmed.strip_prefix('+'))
        .unwrap_or(trimmed);
    let cleaned = digits.replace('_', "");
    if let Some(rest) = cleaned
        .strip_prefix("0x")
        .or_else(|| cleaned.strip_prefix("0X"))
    {
        !rest.is_empty() && rest.chars().all(|c| c.is_ascii_hexdigit())
    } else if let Some(rest) = cleaned
        .strip_prefix("0b")
        .or_else(|| cleaned.strip_prefix("0B"))
    {
        !rest.is_empty() && rest.chars().all(|c| matches!(c, '0' | '1'))
    } else if let Some(rest) = cleaned
        .strip_prefix("0o")
        .or_else(|| cleaned.strip_prefix("0O"))
    {
        !rest.is_empty() && rest.chars().all(|c| matches!(c, '0'..='7'))
    } else {
        false
    }
}

fn looks_like_base64(trimmed: &str) -> bool {
    if trimmed.len() < 8
        || !trimmed.len().is_multiple_of(4)
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'-' | b'_' | b'='))
    {
        return false;
    }
    let has_base64_punct = trimmed.ends_with('=') || trimmed.contains('+') || trimmed.contains('/');
    let has_mixed_classes = trimmed.bytes().any(|b| b.is_ascii_digit())
        && trimmed.bytes().any(|b| b.is_ascii_uppercase())
        && trimmed.bytes().any(|b| b.is_ascii_lowercase());
    if !has_base64_punct && !has_mixed_classes {
        return false;
    }
    let Ok(bytes) = decode_base64_bytes(trimmed) else {
        return false;
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return false;
    };
    !text.is_empty()
        && text
            .chars()
            .all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indices_cover_all_21_ops_and_round_trips() {
        assert_eq!(CodecOp::ALL.len(), 21);
        for (offset, op) in CodecOp::ALL.iter().enumerate() {
            assert_eq!(CodecOp::from_tools_index(offset as i32 + 2), Some(*op));
            assert_eq!(op.tools_index(), offset as i32 + 2);
        }
        assert_eq!(CodecOp::from_tools_index(1), None);
        assert_eq!(CodecOp::from_tools_index(23), None);

        let sample = "剪贴板 /+? 🦀 <tag>&\"ok\"";
        for (encode, decode) in [
            (CodecOp::Base64Encode, CodecOp::Base64Decode),
            (CodecOp::UrlEncode, CodecOp::UrlDecode),
            (CodecOp::HexEncode, CodecOp::HexDecode),
            (CodecOp::HtmlEncode, CodecOp::HtmlDecode),
            (CodecOp::UnicodeEscape, CodecOp::UnicodeUnescape),
            (CodecOp::Rot13, CodecOp::Rot13),
        ] {
            let encoded = encode.run(sample).unwrap().primary;
            let decoded = decode.run(&encoded).unwrap().primary;
            assert_eq!(decoded, sample, "round-trip failed for {:?}", encode);
            assert_eq!(encode.reverse(), Some(decode));
            assert_eq!(decode.reverse(), Some(encode));
        }

        let json_pretty = CodecOp::FormatJson
            .run("{\"a\":1,\"b\":[2,3]}")
            .unwrap()
            .primary;
        let json_min = CodecOp::MinifyJson.run(&json_pretty).unwrap().primary;
        assert_eq!(json_min, "{\"a\":1,\"b\":[2,3]}");
        assert_eq!(CodecOp::FormatJson.reverse(), Some(CodecOp::MinifyJson));
    }

    #[test]
    fn hashes_match_standard_vectors() {
        assert_eq!(
            CodecOp::Md5.run("abc").unwrap().primary,
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert_eq!(
            CodecOp::Sha1.run("").unwrap().primary,
            "da39a3ee5e6b4b0d3255bfef95601890afd80709"
        );
        assert_eq!(
            CodecOp::Sha1.run("abc").unwrap().primary,
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            CodecOp::Sha256.run("abc").unwrap().primary,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            CodecOp::Sha512.run("abc").unwrap().primary,
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
    }

    #[test]
    fn structured_decoders_and_smart_suggest() {
        let parsed = CodecOp::UrlParse
            .run("https://example.com:8443/v2/items?q=hello+world&page=2#top")
            .unwrap();
        assert!(parsed.fields.contains(&CodecField {
            label: "Host".to_owned(),
            value: "example.com".to_owned()
        }));
        assert!(parsed.fields.contains(&CodecField {
            label: "Query: q".to_owned(),
            value: "hello world".to_owned()
        }));

        // 标准测试 JWT（header: {"alg":"HS256","typ":"JWT"}, payload: {"sub":"42","iat":1700000000}）
        let jwt =
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiI0MiIsImlhdCI6MTcwMDAwMDAwMH0.sig123";
        let jwt_out = CodecOp::JwtDecode.run(jwt).unwrap();
        assert!(jwt_out
            .fields
            .iter()
            .any(|f| f.label == "Header" && f.value.contains("HS256")));
        assert!(jwt_out
            .fields
            .iter()
            .any(|f| f.label == "Payload" && f.value.contains("\"sub\": \"42\"")));
        assert_eq!(smart_suggest(jwt), Some(CodecOp::JwtDecode));

        let ts_out = CodecOp::TimestampConvert.run("1700000000").unwrap();
        assert!(ts_out.fields.contains(&CodecField {
            label: "Unix (milliseconds)".to_owned(),
            value: "1700000000000".to_owned(),
        }));
        assert!(ts_out.fields.contains(&CodecField {
            label: "UTC (ISO 8601)".to_owned(),
            value: "2023-11-14T22:13:20+00:00".to_owned(),
        }));
        let iso_out = CodecOp::TimestampConvert
            .run("2023-11-14T22:13:20Z")
            .unwrap();
        assert!(iso_out.fields.contains(&CodecField {
            label: "Unix (seconds)".to_owned(),
            value: "1700000000".to_owned(),
        }));

        let base_out = CodecOp::NumberBase.run("0xff").unwrap();
        assert!(base_out.fields.contains(&CodecField {
            label: "Decimal (10)".to_owned(),
            value: "255".to_owned(),
        }));
        assert!(base_out.fields.contains(&CodecField {
            label: "Binary (2)".to_owned(),
            value: "0b11111111".to_owned(),
        }));

        assert_eq!(
            smart_suggest("https://example.com/a?x=1"),
            Some(CodecOp::UrlParse)
        );
        assert_eq!(smart_suggest("{\"k\":1}"), Some(CodecOp::FormatJson));
        assert_eq!(smart_suggest("hello%20world"), Some(CodecOp::UrlDecode));
        assert_eq!(
            smart_suggest("\\u4e2d\\u6587"),
            Some(CodecOp::UnicodeUnescape)
        );
        assert_eq!(smart_suggest("&lt;div&gt;"), Some(CodecOp::HtmlDecode));
        assert_eq!(smart_suggest("1700000000"), Some(CodecOp::TimestampConvert));
        assert_eq!(smart_suggest("0xff"), Some(CodecOp::NumberBase));
        assert_eq!(
            smart_suggest(&STANDARD.encode("clippy-codec")),
            Some(CodecOp::Base64Decode)
        );
        assert_eq!(smart_suggest("plain text message"), None);
    }

    #[test]
    fn malicious_inputs_do_not_panic_overflow_or_blow_up() {
        assert_eq!(
            CodecOp::UnicodeUnescape.run("\\u中中").unwrap().primary,
            "\\u中中"
        );
        assert_eq!(
            CodecOp::UnicodeUnescape
                .run("\\ud83d\\u中中")
                .unwrap()
                .primary,
            "\\ud83d\\u中中"
        );
        // 单独的高代理项不是合法 Unicode scalar value，应原样保留而不是切片 panic。
        assert_eq!(
            CodecOp::UnicodeUnescape.run("\\u{中}").unwrap().primary,
            "\\u{中}"
        );
        assert_eq!(
            CodecOp::UnicodeUnescape
                .run("\\ud83d\\ude00")
                .unwrap()
                .primary,
            "😀"
        );
        assert_eq!(
            CodecOp::UnicodeUnescape.run("\\u{1f600}").unwrap().primary,
            "😀"
        );

        let amps = "&".repeat(200_000);
        assert_eq!(
            CodecOp::HtmlDecode.run(&amps).unwrap().primary.len(),
            200_000
        );
        let escapes = "\\u{".repeat(200_000);
        assert_eq!(
            CodecOp::UnicodeUnescape
                .run(&escapes)
                .unwrap()
                .primary
                .len(),
            600_000
        );

        assert!(CodecOp::TimestampConvert
            .run(&i64::MIN.to_string())
            .is_err());
        assert!(CodecOp::NumberBase
            .run("--170141183460469231731687303715884105728")
            .is_err());
        assert!(CodecOp::NumberBase.run("-0x-10").is_err());
        assert!(CodecOp::NumberBase.run("+-10").is_err());
    }
}
