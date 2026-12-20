use sha2::{Digest, Sha256};

/// 允许完整 8K 原图，但拒绝异常剪贴板提供者制造的超大分配。
const MAX_CLIPBOARD_IMAGE_DIMENSION: usize = 16_384;
const MAX_CLIPBOARD_IMAGE_PIXELS: usize = 40_000_000;
const RGBA_BYTES_PER_PIXEL: usize = 4;
/// 文本与 HTML 共用的入库上限。按 UTF-8 字节计数，与数据库 `byte_size` 一致。
pub const MAX_CLIPBOARD_TEXT_BYTES: usize = 1_048_576;
pub const MAX_CLIPBOARD_PNG_BYTES: usize = 64 * 1024 * 1024;

pub fn validate_image_layout(
    width: usize,
    height: usize,
    byte_len: usize,
) -> Result<(u32, u32), &'static str> {
    if width == 0 || height == 0 {
        return Err("图片尺寸不能为空");
    }
    if width > MAX_CLIPBOARD_IMAGE_DIMENSION || height > MAX_CLIPBOARD_IMAGE_DIMENSION {
        return Err("图片尺寸超过安全上限");
    }
    let pixels = width.checked_mul(height).ok_or("图片尺寸计算溢出")?;
    if pixels > MAX_CLIPBOARD_IMAGE_PIXELS {
        return Err("图片像素数超过安全上限");
    }
    let expected = pixels
        .checked_mul(RGBA_BYTES_PER_PIXEL)
        .ok_or("图片字节数计算溢出")?;
    if byte_len != expected {
        return Err("图片 RGBA 字节长度与尺寸不匹配");
    }
    let width = u32::try_from(width).map_err(|_| "图片宽度无法编码")?;
    let height = u32::try_from(height).map_err(|_| "图片高度无法编码")?;
    Ok((width, height))
}

/// 简单去除 HTML 标签，用于生成 FTS 可搜索的纯文本。
pub fn strip_html_tags(html: &str) -> String {
    let mut result = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => result.push(ch),
            _ => {}
        }
    }
    result
}

/// 检测文本是否可能包含敏感内容（密码、Token、API Key 等）。
pub fn is_sensitive_text(text: &str) -> bool {
    if text.len() < 8 {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    if contains_bearer_value(&lower)
        || contains_secret_token(text)
        || [
            "-----begin private key-----",
            "-----begin rsa private key-----",
            "-----begin ec private key-----",
            "-----begin openssh private key-----",
        ]
        .iter()
        .any(|marker| lower.contains(marker))
    {
        return true;
    }

    const ASSIGNMENT_KEYS: &[&str] = &[
        "password",
        "passwd",
        "secret",
        "api_key",
        "api-key",
        "apikey",
        "access_token",
        "access-token",
        "token",
        "authorization",
        "private_key",
        "client_secret",
        "aws_secret_access_key",
    ];
    ASSIGNMENT_KEYS
        .iter()
        .any(|key| has_nonempty_assignment(&lower, key))
}

fn contains_bearer_value(lower: &str) -> bool {
    lower.match_indices("bearer").any(|(index, _)| {
        lower[index + "bearer".len()..]
            .trim_start_matches(|ch: char| ch.is_ascii_whitespace() || ch == ':' || ch == '=')
            .split(|ch: char| ch.is_ascii_whitespace() || matches!(ch, '"' | '\'' | ',' | '}'))
            .next()
            .is_some_and(|value| {
                value.len() >= 24
                    || (value.len() >= 12
                        && value
                            .chars()
                            .any(|ch| ch.is_ascii_digit() || matches!(ch, '_' | '-' | '.')))
            })
    })
}

fn contains_secret_token(text: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "sk-",
        "sk_live_",
        "sk_test_",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "akia",
        "xoxa-",
        "xoxb-",
        "xoxc-",
        "xoxe-",
        "xoxp-",
        "xoxr-",
        "xoxs-",
        "glpat-",
        "npm_",
        "pypi-",
    ];
    text.split(|ch: char| {
        !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | '+' | '~'))
    })
    .filter(|token| token.len() >= 8)
    .any(|token| {
        let lower = token.to_ascii_lowercase();
        PREFIXES
            .iter()
            .any(|prefix| lower.starts_with(prefix) && lower.len() >= prefix.len() + 4)
            || is_clippy_secret_token(&lower)
            || (token.starts_with("eyJ") && token.matches('.').count() == 2)
    })
}

fn is_clippy_secret_token(lower: &str) -> bool {
    lower
        .strip_prefix("clippy_")
        .is_some_and(|rest| rest.len() >= 16 && rest.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn has_nonempty_assignment(lower: &str, key: &str) -> bool {
    lower.match_indices(key).any(|(index, _)| {
        let suffix = &lower[index + key.len()..];
        let suffix = suffix.trim_start_matches(|ch: char| {
            ch.is_ascii_whitespace() || matches!(ch, '"' | '\'' | '}' | ']')
        });
        let Some(value) = suffix
            .strip_prefix('=')
            .or_else(|| suffix.strip_prefix(':'))
        else {
            return false;
        };
        value
            .trim_start_matches(|ch: char| ch.is_ascii_whitespace() || matches!(ch, '"' | '\''))
            .split(|ch: char| ch.is_ascii_whitespace() || matches!(ch, '"' | '\'' | ',' | '}'))
            .next()
            .is_some_and(|value| value.len() >= 4)
    })
}

pub fn compute_hash(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    format!("{:x}", hasher.finalize())
}

/// 剪贴板里这张图**这一轮和上一轮是不是同一张**的指纹。
///
/// 只用来做轮询之间的短路，永不入库、永不和 `content_hash` 比较，所以不需要抗碰撞的
/// 密码学哈希：这里要的是"扫一遍 8 MB RGBA 尽量便宜"。轮询每 500 ms 都会走一遍，
/// 而它挡掉的是一整次 PNG 编码（1080p ~77 ms）。
///
/// 宽高一起进哈希：同样的字节按不同宽高解读是不同的图。
pub fn rgba_fingerprint(width: usize, height: usize, bytes: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    width.hash(&mut hasher);
    height.hash(&mut hasher);
    hasher.write(bytes);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_detection_covers_tokens_and_assignments() {
        assert!(is_sensitive_text("ghp_1234567890"));
        assert!(is_sensitive_text("OPENAI_API_KEY=sk-proj-12345678"));
        assert!(is_sensitive_text("token=ghp_1234567890"));
        assert!(is_sensitive_text(
            "Authorization: Bearer opaque-token-value"
        ));
        assert!(is_sensitive_text(r#"{"apiKey":"sk-test-12345678"}"#));
        assert!(is_sensitive_text("eyJhbGciOiJIUzI1NiJ9.payload.signature"));
        assert!(is_sensitive_text("password: hunter2"));
        assert!(is_sensitive_text("AWS_SECRET_ACCESS_KEY=0123456789abcdef"));
        assert!(is_sensitive_text(
            "-----BEGIN OPENSSH PRIVATE KEY-----\nsecret"
        ));
        assert!(!is_sensitive_text(
            "the word token appears in documentation"
        ));
        assert!(!is_sensitive_text("a bearskin is not a bearer credential"));
        assert!(!is_sensitive_text("ordinary clipboard text"));
        assert!(!is_sensitive_text("short"));
    }

    #[test]
    fn sensitive_detection_matches_clippy_hex_tokens_without_crate_names() {
        let token = "clippy_0123456789abcdef0123456789abcdef0123456789abcdef";
        assert!(is_sensitive_text(token));
        assert!(is_sensitive_text(&format!(
            "https://example.workers.dev/s/{token}/v1"
        )));
        assert!(is_sensitive_text("clippy_0123456789ABCDEF"));
        assert!(!is_sensitive_text("clippy_0123456789abcde"));
        assert!(!is_sensitive_text("clippy_storage"));
        assert!(!is_sensitive_text("clippy_core"));
        assert!(!is_sensitive_text("clippy_meta"));
    }

    /// 指纹要认出"同一张图"，也要认出"字节一样但宽高不同"——后者是不同的图，
    /// 若被判成同一张，改完窗口大小重新复制就再也进不了历史。
    #[test]
    fn the_fingerprint_separates_pixels_and_dimensions() {
        let bytes: Vec<u8> = (0..(8 * 4 * 4)).map(|index| (index % 251) as u8).collect();
        let base = rgba_fingerprint(8, 4, &bytes);

        assert_eq!(base, rgba_fingerprint(8, 4, &bytes), "同一张图必须同指纹");
        assert_ne!(base, rgba_fingerprint(4, 8, &bytes), "宽高换了就是另一张图");

        let mut changed = bytes.clone();
        changed[17] = changed[17].wrapping_add(1);
        assert_ne!(base, rgba_fingerprint(8, 4, &changed), "改一个字节要认出来");
    }

    #[test]
    fn html_fallback_drops_markup() {
        assert_eq!(strip_html_tags("<p>Hello <b>world</b></p>"), "Hello world");
    }

    #[test]
    fn image_layout_accepts_4k_and_8k_without_changing_dimensions() {
        for (width, height) in [(3840usize, 2160usize), (7680, 4320)] {
            let byte_len = width * height * RGBA_BYTES_PER_PIXEL;
            assert_eq!(
                validate_image_layout(width, height, byte_len).unwrap(),
                (width as u32, height as u32)
            );
        }
    }

    #[test]
    fn image_layout_rejects_budget_overflow_and_mismatched_rgba() {
        assert!(validate_image_layout(0, 1, 0).is_err());
        assert!(validate_image_layout(usize::MAX, 2, 0).is_err());
        assert!(validate_image_layout(10_000, 5_000, 200_000_000).is_err());
        assert!(validate_image_layout(32, 32, 4095).is_err());
        assert!(validate_image_layout(32, 32, 4097).is_err());
    }

    #[test]
    fn image_layout_accepts_the_pixel_budget_boundary() {
        let width = 8_000usize;
        let height = 5_000usize;
        assert_eq!(
            validate_image_layout(width, height, width * height * RGBA_BYTES_PER_PIXEL).unwrap(),
            (8_000, 5_000)
        );
    }
}
