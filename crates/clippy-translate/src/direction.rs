//! 翻译方向：支持基于语言优先级列表的自动识别与双向互转。
//!
//! 行为参考 translator 的 `language_direction`（GPL-3.0-only，未复制其代码）：
//! 用户没有显式指定源语言时，先识别文本语种；
//! - 若配置了优先级语言列表（`preferred_languages`，如 `["zh", "en"]`），自动挑选列表里
//!   第一个与文本语言不同的语种（实现英文→中文、中文→英文及小语种→首顺位语言）；
//! - 未配置优先级列表时，沿用 `translation_target_language`，若与文本同语种则换向。
//!
//! 语言识别**只**用于决定翻译目标：发给 provider 的源语言在未显式指定时仍保持 `auto`。

use clippy_core::config::AppConfig;

/// 交给服务自行检测源语言的取值，同时也是配置里「自动」的取值。
pub const AUTO_LANGUAGE: &str = "auto";
/// 配置与备选语言都为空时的兜底语言对。
const FALLBACK_TARGET: &str = "en";
const FALLBACK_COUNTERPART: &str = "zh";

const FRENCH_MARKERS: &[&str] = &[
    "bonjour", "merci", "avec", "pour", "dans", "les", "des", "une", "est", "pas", "vous", "nous",
    "monde", "cette", "sont", "mais", "tout", "comme",
];
const GERMAN_MARKERS: &[&str] = &[
    "guten", "morgen", "danke", "nicht", "und", "der", "die", "das", "ist", "ein", "eine", "mit",
    "für", "welt", "sind", "auch", "wie", "bitte",
];
const SPANISH_MARKERS: &[&str] = &[
    "hola", "gracias", "buenos", "para", "por", "con", "los", "las", "una", "mundo", "como",
    "esta", "pero", "muy", "todos", "porque", "puede",
];
const ENGLISH_MARKERS: &[&str] = &[
    "the",
    "and",
    "for",
    "with",
    "that",
    "this",
    "from",
    "are",
    "was",
    "have",
    "hello",
    "world",
    "please",
    "thank",
    "what",
    "when",
    "where",
    "which",
    "how",
    "you",
    "your",
    "not",
    "can",
    "will",
    "about",
    "into",
    "clip",
    "clipboard",
];

/// 一次请求最终使用的翻译方向。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslationDirection {
    /// 发给 provider 的源语言；`auto` 表示由服务检测。
    pub source: String,
    pub target: String,
}

/// 解析本次请求的翻译方向。
///
/// `source_override` / `target_override` 来自调用方（选区翻译等）：显式给出的目标语言
/// 表示调用方明确知道要译成什么，此时不再换向。
pub fn resolve_direction(
    config: &AppConfig,
    text: &str,
    source_override: Option<&str>,
    target_override: Option<&str>,
) -> TranslationDirection {
    let explicit_source = explicit_language(source_override)
        .or_else(|| explicit_language(Some(&config.translation_source_language)));
    let source = explicit_source
        .clone()
        .unwrap_or_else(|| AUTO_LANGUAGE.to_string());

    if let Some(target) = explicit_language(target_override) {
        return TranslationDirection { source, target };
    }

    // 用户指定了源语言就直接用它判断，否则先识别文本语种（覆盖 CJK 与常见拉丁语种）。
    let effective_source =
        explicit_source.or_else(|| detect_text_language(text).map(str::to_string));

    let has_priority_list = config
        .preferred_languages
        .iter()
        .any(|language| explicit_language(Some(language)).is_some());

    let target = if has_priority_list {
        let priority = preferred_languages(config);
        match effective_source {
            Some(effective) => priority
                .into_iter()
                .find(|language| !same_language(language, &effective))
                .unwrap_or_else(|| default_counterpart(&effective).to_string()),
            None => priority
                .into_iter()
                .next()
                .unwrap_or_else(|| FALLBACK_TARGET.to_string()),
        }
    } else {
        let configured_target = explicit_language(Some(&config.translation_target_language))
            .unwrap_or_else(|| FALLBACK_TARGET.to_string());
        match effective_source {
            Some(effective) if same_language(&effective, &configured_target) => {
                swapped_target(config, &effective)
            }
            _ => configured_target,
        }
    };

    TranslationDirection { source, target }
}

/// 空串与 `auto` 都表示「没有指定」，统一折叠成 None。
fn explicit_language(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case(AUTO_LANGUAGE))
        .map(str::to_string)
}

/// 换向后的目标语言：备选语言里第一个与当前文本语言不同的。
fn swapped_target(config: &AppConfig, source: &str) -> String {
    preferred_languages(config)
        .into_iter()
        .find(|language| !same_language(language, source))
        .unwrap_or_else(|| default_counterpart(source).to_string())
}

/// 备选语言列表，按优先级排列且至少两项，否则换向没有落点。
/// 未配置时用配置里的目标/源语言，这正是用户关心的语言对。
fn preferred_languages(config: &AppConfig) -> Vec<String> {
    let mut languages: Vec<String> = Vec::new();
    for language in &config.preferred_languages {
        push_unique(&mut languages, explicit_language(Some(language)));
    }
    if languages.is_empty() {
        for language in [
            &config.translation_target_language,
            &config.translation_source_language,
        ] {
            push_unique(&mut languages, explicit_language(Some(language)));
        }
    }
    if languages.is_empty() {
        languages.push(FALLBACK_TARGET.to_string());
    }
    if languages.len() == 1 {
        let counterpart = default_counterpart(&languages[0]).to_string();
        push_unique(&mut languages, Some(counterpart));
    }
    languages
}

fn push_unique(languages: &mut Vec<String>, language: Option<String>) {
    let Some(language) = language else { return };
    if !languages
        .iter()
        .any(|existing| same_language(existing, &language))
    {
        languages.push(language);
    }
}

/// 只有一项备选语言时的对手语言。中英互译是最常见的场景，其余语言配英文。
fn default_counterpart(language: &str) -> &'static str {
    if language_key(language) == "en" {
        FALLBACK_COUNTERPART
    } else {
        FALLBACK_TARGET
    }
}

fn same_language(left: &str, right: &str) -> bool {
    language_key(left) == language_key(right)
}

/// 归一化语言标签用于比较。`zh-CN` 与 `zh-Hans` 视为同一语言，
/// 但简体与繁体必须分开：目标是简体时，繁体文本仍然需要翻译。
fn language_key(language: &str) -> String {
    let normalized = language.trim().replace('_', "-").to_ascii_lowercase();
    for prefix in ["zh-hant", "zh-tw", "zh-hk", "zh-mo"] {
        if normalized.starts_with(prefix) {
            return "zh-hant".to_string();
        }
    }
    if normalized == "zh" || normalized.starts_with("zh-") {
        return "zh-hans".to_string();
    }
    normalized.split('-').next().unwrap_or_default().to_string()
}

fn is_latin_letter(ch: char) -> bool {
    matches!(ch as u32, 0x41..=0x5a | 0x61..=0x7a | 0xc0..=0x24f)
}

fn is_technical_latin_token(token: &str) -> bool {
    if token.chars().any(|ch| {
        matches!(
            ch,
            '_' | '/'
                | '\\'
                | '{'
                | '}'
                | '!'
                | '@'
                | '#'
                | '$'
                | '%'
                | '='
                | '<'
                | '>'
                | ':'
                | '.'
        ) || ch.is_ascii_digit()
    }) {
        return true;
    }

    let chars: Vec<char> = token.chars().collect();
    if !chars.is_empty()
        && chars.iter().all(|ch| ch.is_ascii_uppercase() || *ch == '-')
        && chars.iter().any(char::is_ascii_uppercase)
    {
        return true;
    }

    chars
        .windows(2)
        .any(|pair| pair[0].is_ascii_lowercase() && pair[1].is_ascii_uppercase())
        || chars.windows(3).any(|triple| {
            triple[0].is_ascii_uppercase()
                && triple[1].is_ascii_uppercase()
                && triple[2].is_ascii_lowercase()
        })
}

fn count_latin_prose_chars(text: &str) -> usize {
    let is_token_char = |ch: char| {
        is_latin_letter(ch)
            || ch.is_ascii_digit()
            || matches!(
                ch,
                '_' | '/'
                    | '\\'
                    | '{'
                    | '}'
                    | '!'
                    | '@'
                    | '#'
                    | '$'
                    | '%'
                    | '='
                    | '<'
                    | '>'
                    | ':'
                    | '.'
                    | '-'
            )
    };

    let mut prose = 0usize;
    let mut start = None;
    for (idx, ch) in text.char_indices() {
        if is_token_char(ch) {
            start.get_or_insert(idx);
        } else if let Some(begin) = start.take() {
            let trimmed =
                text[begin..idx].trim_matches(|c: char| matches!(c, '.' | ':' | '!' | '?' | '-'));
            if !trimmed.is_empty() && !is_technical_latin_token(trimmed) {
                prose += trimmed.chars().filter(|c| is_latin_letter(*c)).count();
            }
        }
    }
    if let Some(begin) = start {
        let trimmed =
            text[begin..].trim_matches(|c: char| matches!(c, '.' | ':' | '!' | '?' | '-'));
        if !trimmed.is_empty() && !is_technical_latin_token(trimmed) {
            prose += trimmed.chars().filter(|c| is_latin_letter(*c)).count();
        }
    }
    prose
}

/// 按字符集粗判非拉丁文本语言，拉丁文本与纯符号返回 None（供离线双语引擎分流使用）。
pub(crate) fn detect_script_language(text: &str) -> Option<&'static str> {
    let mut han = 0usize;
    let mut kana = 0usize;
    let mut hangul = 0usize;
    let mut cyrillic = 0usize;
    let mut arabic = 0usize;

    for ch in text.chars() {
        match ch as u32 {
            0x3041..=0x3096 | 0x30a1..=0x30fa => kana += 1,
            0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff => han += 1,
            0x1100..=0x11ff | 0x3130..=0x318f | 0xac00..=0xd7af => hangul += 1,
            0x400..=0x4ff => cyrillic += 1,
            0x600..=0x6ff | 0x750..=0x77f => arabic += 1,
            _ => {}
        }
    }

    // 假名只出现在日文里：日文常混用汉字，按数量取最大会把它误判成中文。
    if kana > 0 {
        return Some("ja");
    }
    // 忽略代码/路径/缩写等技术 token 中的拉丁字母，避免中英混排技术笔记被误判为英文。
    let latin_prose = count_latin_prose_chars(text);
    // 汉字/谚文单字信息密度高于拉丁字母，避免含少量英文标识符的中文短句被误判。
    [
        ("ko", hangul.saturating_mul(3)),
        ("zh", han.saturating_mul(3)),
        ("ru", cyrillic),
        ("ar", arabic),
        ("unknown", latin_prose),
    ]
    .into_iter()
    .filter(|(_, count)| *count > 0)
    .max_by_key(|(_, count)| *count)
    .and_then(|(language, _)| (language != "unknown").then_some(language))
}

/// 综合字符集、特有变音符与常见功能词识别文本语种（覆盖中/英/日/韩/法/德/西/俄/阿）。
pub fn detect_text_language(text: &str) -> Option<&'static str> {
    if let Some(script_lang) = detect_script_language(text) {
        return Some(script_lang);
    }

    let mut latin = 0usize;
    let mut french_score = 0usize;
    let mut german_score = 0usize;
    let mut spanish_score = 0usize;

    for ch in text.chars() {
        if matches!(ch as u32, 0x41..=0x5a | 0x61..=0x7a | 0xc0..=0x24f) {
            latin += 1;
        }
        if "éèêëàâùûîïçœæÉÈÊËÀÂÙÛÎÏÇŒÆ".contains(ch) {
            french_score += 2;
        }
        if "äöüßÄÖÜ".contains(ch) {
            german_score += 2;
        }
        if "ñÑ¿¡áíóúÁÍÓÚ".contains(ch) {
            spanish_score += 2;
        }
    }
    if latin == 0 {
        return None;
    }

    let mut english_score = 0usize;
    let mut word_count = 0usize;
    for raw_word in text.split(|ch: char| !ch.is_alphabetic()) {
        if raw_word.is_empty() {
            continue;
        }
        word_count += 1;
        let word = raw_word.to_ascii_lowercase();
        if FRENCH_MARKERS.contains(&word.as_str()) {
            french_score += 2;
        }
        if GERMAN_MARKERS.contains(&word.as_str()) {
            german_score += 2;
        }
        if SPANISH_MARKERS.contains(&word.as_str()) {
            spanish_score += 2;
        }
        if ENGLISH_MARKERS.contains(&word.as_str()) {
            english_score += 2;
        }
    }

    let best_other = [
        ("fr", french_score),
        ("de", german_score),
        ("es", spanish_score),
    ]
    .into_iter()
    .max_by_key(|(_, score)| *score);

    if let Some((lang, score)) = best_other {
        if score >= 2 && score > english_score {
            return Some(lang);
        }
    }

    (word_count > 0).then_some("en")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(source: &str, target: &str, preferred: &[&str]) -> AppConfig {
        AppConfig {
            translation_source_language: source.to_string(),
            translation_target_language: target.to_string(),
            preferred_languages: preferred.iter().map(|value| value.to_string()).collect(),
            ..AppConfig::default()
        }
    }

    #[test]
    fn explicit_english_in_the_target_language_switches_to_the_next_preferred() {
        let config = config("en", "en", &["en", "zh", "ja"]);
        let direction = resolve_direction(&config, "Hello there", None, None);
        assert_eq!(direction.target, "zh");
        // 显式源语言保持不变。
        assert_eq!(direction.source, "en");
    }

    #[test]
    fn priority_list_drives_automatic_bidirectional_translation() {
        // 优先级为 中文、英文：英文翻中文、中文翻英文、其他语种翻最高优先级中文
        let zh_first = config("auto", "en", &["zh", "en"]);
        assert_eq!(
            resolve_direction(&zh_first, "Hello world", None, None).target,
            "zh"
        );
        assert_eq!(
            resolve_direction(&zh_first, "你好，世界", None, None).target,
            "en"
        );
        assert_eq!(
            resolve_direction(&zh_first, "Bonjour le monde", None, None).target,
            "zh"
        );
        assert_eq!(
            resolve_direction(&zh_first, "日本語のテスト", None, None).target,
            "zh"
        );
        assert_eq!(
            resolve_direction(&zh_first, "42 :-)", None, None).target,
            "zh"
        );

        // 优先级为 英文、中文：中文翻英文、英文翻中文、法/德/西文翻英文
        let en_first = config("auto", "zh", &["en", "zh"]);
        assert_eq!(
            resolve_direction(&en_first, "你好，世界", None, None).target,
            "en"
        );
        assert_eq!(
            resolve_direction(&en_first, "Hello there", None, None).target,
            "zh"
        );
        for text in ["Bonjour le monde", "Hola mundo", "Guten Morgen"] {
            let direction = resolve_direction(&en_first, text, None, None);
            assert_eq!(direction.target, "en", "{text}");
            assert_eq!(direction.source, AUTO_LANGUAGE);
        }
    }

    #[test]
    fn text_in_another_language_keeps_the_configured_target() {
        let config = config("auto", "en", &["en", "zh"]);
        assert_eq!(
            resolve_direction(&config, "你好，世界", None, None).target,
            "en"
        );
        // 判不出语言时使用最高优先级目标语言。
        assert_eq!(
            resolve_direction(&config, "42 :-)", None, None).target,
            "en"
        );
    }

    #[test]
    fn an_explicit_source_language_decides_the_direction_instead_of_the_text() {
        // 用户说这是英文，即使文本是中文也按英文处理：显式设置优先于粗判。
        let config = config("en", "en", &["en", "zh"]);
        let direction = resolve_direction(&config, "你好", None, None);
        assert_eq!(direction.source, "en");
        assert_eq!(direction.target, "zh");
    }

    #[test]
    fn an_explicit_target_override_is_never_switched() {
        let config = config("en", "en", &["en", "zh"]);
        let direction = resolve_direction(&config, "Hello", None, Some("en"));
        assert_eq!(direction.target, "en");
        // 空串与 auto 不算显式指定，仍然走换向。
        assert_eq!(
            resolve_direction(&config, "Hello", None, Some("  ")).target,
            "zh"
        );
    }

    #[test]
    fn without_preferred_languages_the_configured_pair_is_used() {
        // 源=ja 目标=ja 时换向落到配置里的另一门语言。
        let direction = resolve_direction(&config("ja", "ja", &[]), "テスト", None, None);
        assert_eq!(direction.target, "en");

        // 源语言是 auto 时只有目标语言可用，补一个对手语言才有换向的落点。
        let direction = resolve_direction(&config("en", "en", &[]), "Hello", None, None);
        assert_eq!(direction.target, "zh");
        let direction = resolve_direction(&config("auto", "zh", &[]), "你好", None, None);
        assert_eq!(direction.target, "en");
    }

    #[test]
    fn a_single_preferred_language_gains_a_counterpart() {
        let direction = resolve_direction(
            &config("auto", "fr", &["fr"]),
            "Bonjour le monde",
            None,
            None,
        );
        // 识别到法文且唯一优先级就是 fr，自动切换为对手语言 en。
        assert_eq!(direction.target, "en");
        let direction = resolve_direction(&config("en", "en", &["en"]), "Hello", None, None);
        assert_eq!(direction.target, "zh");
    }

    #[test]
    fn chinese_variants_compare_as_the_same_language_except_simplified_versus_traditional() {
        assert!(same_language("zh", "zh-CN"));
        assert!(same_language("zh-Hans", "zh_cn"));
        assert!(same_language("zh-TW", "zh-Hant"));
        assert!(!same_language("zh-Hans", "zh-Hant"));
        assert!(same_language("EN", "en-GB"));
        assert!(!same_language("en", "de"));
    }

    #[test]
    fn preferred_languages_ignore_blanks_auto_and_duplicates() {
        let config = config("auto", "en", &["  ", "auto", "en", "zh-CN", "zh"]);
        assert_eq!(preferred_languages(&config), ["en", "zh-CN"]);
    }

    #[test]
    fn script_detection_prefers_kana_over_han_for_japanese() {
        assert_eq!(detect_script_language("日本語のテキスト"), Some("ja"));
        assert_eq!(detect_script_language("这是一段中文"), Some("zh"));
        assert_eq!(
            detect_script_language("React 中的 useEffect 怎么用"),
            Some("zh")
        );
        assert_eq!(detect_script_language("한국어 문장"), Some("ko"));
        assert_eq!(detect_script_language("Привет"), Some("ru"));
        assert_eq!(detect_script_language("مرحبا"), Some("ar"));
        assert_eq!(detect_script_language("Grüße"), None);
        assert_eq!(detect_script_language("123 —— ()"), None);
        assert_eq!(detect_text_language("Grüße"), Some("de"));
        assert_eq!(detect_text_language("Bonjour le monde"), Some("fr"));
        assert_eq!(detect_text_language("Hola mundo"), Some("es"));
        assert_eq!(detect_text_language("Hello Clippy"), Some("en"));
    }

    #[test]
    fn mixed_chinese_technical_notes_route_from_zh_to_en() {
        let sample = "\
1. SDK数据生产与开机提升层(argos-sdk!451)

eis_capture_promote_pending.sh (开机严格 Schema v3 校验提升配置)

capture/eis_capture_plan.h (零依赖严格解析，off 态零开销)

FlowstateWrapper + SdkAdapter (帧时序/配置+实际 Mesh +回灌对照正反向Mesh)

SHIIMUSensor + ImuPublisher (六轴IMU+温度，代次与休眠增量快照)

V

/dev/shm 无锁共享内存环

• md_camera_imu_metadata
• md_eis_capture_{lv,vd}_events
• md_eis_capture_{lv,vd}_{mesh,replay_mesh}_v1
• md_eis_homography (常驻 LV Tracking)";

        assert_eq!(detect_script_language(sample), Some("zh"));
        assert_eq!(
            resolve_direction(&config("auto", "zh-CN", &[]), sample, None, None).target,
            "en"
        );
        assert_eq!(
            resolve_direction(&config("auto", "en", &["zh", "en"]), sample, None, None).target,
            "en"
        );
    }

    #[test]
    fn english_prose_and_pure_technical_english_keep_english_detection() {
        let pure_tech = "Fix FlowstateWrapper in eis_capture_plan.h";
        assert_eq!(detect_script_language(pure_tech), None);
        assert_eq!(detect_text_language(pure_tech), Some("en"));

        let english_with_han = "Translate this English paragraph about 中文 support and rendering.";
        assert_eq!(detect_script_language(english_with_han), None);
        assert_eq!(detect_text_language(english_with_han), Some("en"));
        assert_eq!(
            resolve_direction(&config("auto", "zh", &[]), english_with_han, None, None).target,
            "zh"
        );
    }

    #[test]
    fn shared_direction_corpus_matches_cross_engine_expectations() {
        #[derive(serde::Deserialize)]
        struct CorpusCase {
            name: String,
            text: String,
            expected_detected: Option<String>,
            zh_first_target: String,
            en_first_target: String,
            zh_cn_explicit_target: String,
        }

        let cases: Vec<CorpusCase> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/translate-direction-corpus.json"
        ))
        .expect("translate-direction-corpus.json is valid JSON");

        let zh_first = config("auto", "en", &["zh", "en"]);
        let en_first = config("auto", "zh", &["en", "zh"]);
        let zh_cn_explicit = config("auto", "zh-CN", &[]);

        for case in cases {
            assert_eq!(
                detect_text_language(&case.text),
                case.expected_detected.as_deref(),
                "corpus detected mismatch for {}",
                case.name
            );
            assert_eq!(
                resolve_direction(&zh_first, &case.text, None, None).target,
                case.zh_first_target,
                "zh_first mismatch for {}",
                case.name
            );
            assert_eq!(
                resolve_direction(&en_first, &case.text, None, None).target,
                case.en_first_target,
                "en_first mismatch for {}",
                case.name
            );
            assert_eq!(
                resolve_direction(&zh_cn_explicit, &case.text, None, None).target,
                case.zh_cn_explicit_target,
                "zh_cn_explicit mismatch for {}",
                case.name
            );
        }
    }
}
