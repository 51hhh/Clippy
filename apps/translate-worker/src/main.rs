use ct2rs::{Config, Tokenizer, TranslationOptions, Translator};
use sentencepiece::SentencePieceProcessor;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 60;
const MAX_REQUEST_BYTES: u64 = 4 * 1024 * 1024;
const STDIN_CHANNEL_BOUND: usize = 4;
const MAX_BATCH_ITEMS: usize = 512;

struct ArgosTokenizer {
    processor: SentencePieceProcessor,
}

impl ArgosTokenizer {
    fn open(path: &Path) -> anyhow::Result<Self> {
        Ok(Self {
            processor: SentencePieceProcessor::open(path)?,
        })
    }
}

impl Tokenizer for ArgosTokenizer {
    fn encode(&self, input: &str) -> anyhow::Result<Vec<String>> {
        // CTranslate2 的 Argos model/config.json 已设置 add_source_bos / add_source_eos，
        // 这里不能再重复追加 </s>，否则会影响解码质量。
        Ok(self
            .processor
            .encode(input)?
            .into_iter()
            .map(|piece| piece.piece)
            .collect())
    }

    fn decode(&self, tokens: Vec<String>) -> anyhow::Result<String> {
        // 与上游 Argos SentencePieceTokenizer 一致：decode_pieces 后显式把 U+2581 还原为空格。
        Ok(self
            .processor
            .decode_pieces(&tokens)?
            .replace('\u{2581}', " "))
    }
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WorkerRequest {
    Translate {
        id: u64,
        source: String,
        target: String,
        text: String,
    },
    Shutdown,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
struct WorkerReply {
    id: u64,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    translated_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl WorkerReply {
    fn success(id: u64, translated_text: String) -> Self {
        Self {
            id,
            ok: true,
            translated_text: Some(translated_text),
            code: None,
            error: None,
        }
    }

    fn failure(id: u64, code: &str, error: impl Into<String>) -> Self {
        Self {
            id,
            ok: false,
            translated_text: None,
            code: Some(code.to_string()),
            error: Some(error.into()),
        }
    }
}

struct CliArgs {
    models_dir: PathBuf,
    idle_timeout: Duration,
}

struct Engine {
    models_dir: PathBuf,
    translators: HashMap<String, Translator<ArgosTokenizer>>,
}

impl Engine {
    fn new(models_dir: PathBuf) -> Self {
        Self {
            models_dir,
            translators: HashMap::new(),
        }
    }

    fn translate(
        &mut self,
        source: &str,
        target: &str,
        text: &str,
    ) -> Result<String, (&'static str, String)> {
        if text.trim().is_empty() {
            return Err(("empty_input", "Translation input is empty".to_string()));
        }
        let pair = normalize_pair(source, target).ok_or_else(|| {
            (
                "unsupported_language_pair",
                format!("Unsupported offline language pair: {source} -> {target}"),
            )
        })?;
        let translator = self.translator_for(pair)?;
        translate_preserving_lines(translator, pair, text)
    }

    fn translator_for(
        &mut self,
        pair: &'static str,
    ) -> Result<&Translator<ArgosTokenizer>, (&'static str, String)> {
        if !self.translators.contains_key(pair) {
            let pair_dir = self.models_dir.join(pair);
            let (ct2_dir, sp_path) = resolve_model_paths(&pair_dir).ok_or_else(|| {
                (
                    "model_not_installed",
                    format!("Offline translation model is not installed for {pair}"),
                )
            })?;
            let tokenizer = ArgosTokenizer::open(&sp_path).map_err(|error| {
                (
                    "internal",
                    format!("Failed to load SentencePiece tokenizer: {error}"),
                )
            })?;
            let translator = Translator::with_tokenizer(&ct2_dir, tokenizer, &Config::default())
                .map_err(|error| {
                    (
                        "internal",
                        format!("Failed to load CTranslate2 model: {error}"),
                    )
                })?;
            self.translators.insert(pair.to_string(), translator);
        }
        Ok(self.translators.get(pair).expect("translator inserted"))
    }
}

fn normalize_pair(source: &str, target: &str) -> Option<&'static str> {
    let src = normalize_lang(source)?;
    let tgt = normalize_lang(target)?;
    match (src, tgt) {
        ("en", "zh") => Some("en-zh"),
        ("zh", "en") => Some("zh-en"),
        _ => None,
    }
}

fn normalize_lang(code: &str) -> Option<&'static str> {
    let normalized = code.trim().replace('_', "-").to_ascii_lowercase();
    if normalized == "en" || normalized.starts_with("en-") {
        Some("en")
    } else if normalized == "zh" || normalized.starts_with("zh-") {
        Some("zh")
    } else {
        None
    }
}

fn resolve_model_paths(pair_dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let ct2_dir = if pair_dir.join("model").join("model.bin").is_file() {
        pair_dir.join("model")
    } else if pair_dir.join("model.bin").is_file() {
        pair_dir.to_path_buf()
    } else {
        return None;
    };
    let sp_path = [
        pair_dir.join("sentencepiece.model"),
        ct2_dir.join("sentencepiece.model"),
    ]
    .into_iter()
    .find(|path| path.is_file())?;
    Some((ct2_dir, sp_path))
}

fn check_batch_limit(count: usize) -> Result<(), (&'static str, String)> {
    if count > MAX_BATCH_ITEMS {
        return Err((
            "input_too_large",
            format!("Translation batch exceeds limit of {MAX_BATCH_ITEMS} items"),
        ));
    }
    Ok(())
}

fn translate_preserving_lines(
    translator: &Translator<ArgosTokenizer>,
    pair: &str,
    text: &str,
) -> Result<String, (&'static str, String)> {
    let normalized = text.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let segmented: Vec<Vec<LineSegment<'_>>> =
        lines.iter().map(|line| segment_line(line, pair)).collect();

    let mut batch = Vec::new();
    for segments in &segmented {
        for segment in segments {
            if let LineSegment::Translate(piece) = segment {
                batch.push(*piece);
            }
        }
    }
    if batch.is_empty() {
        return Ok(lines.join("\n"));
    }
    check_batch_limit(batch.len())?;

    let options = TranslationOptions {
        beam_size: 4,
        length_penalty: 0.2,
        replace_unknowns: true,
        ..Default::default()
    };
    let translated = translator
        .translate_batch(&batch, &options, None)
        .map_err(|error| ("internal", error.to_string()))?;
    if translated.len() != batch.len() {
        return Err((
            "internal",
            "Unexpected translation batch output length".to_string(),
        ));
    }

    let mut translated_iter = translated
        .into_iter()
        .map(|(piece, _score)| clean_decoded_text(&piece));
    let mut output_lines = Vec::with_capacity(segmented.len());
    for segments in segmented {
        output_lines.push(assemble_line(pair, &segments, &mut translated_iter));
    }
    Ok(output_lines.join("\n"))
}

fn assemble_line(
    pair: &str,
    segments: &[LineSegment<'_>],
    translated_iter: &mut impl Iterator<Item = String>,
) -> String {
    let mut out = String::new();
    let mut last_was_translated = false;
    for segment in segments {
        match segment {
            LineSegment::Literal(lit) => {
                if pair == "zh-en"
                    && last_was_translated
                    && lit.starts_with('(')
                    && out
                        .chars()
                        .next_back()
                        .is_some_and(|ch| ch.is_ascii_alphanumeric())
                {
                    out.push(' ');
                }
                out.push_str(lit);
                last_was_translated = false;
            }
            LineSegment::Translate(_) => {
                if let Some(piece) = translated_iter.next() {
                    out.push_str(&piece);
                }
                last_was_translated = true;
            }
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineSegment<'a> {
    Literal(&'a str),
    Translate(&'a str),
}

fn is_han(ch: char) -> bool {
    matches!(ch as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff)
}

fn is_latin_letter(ch: char) -> bool {
    matches!(ch as u32, 0x41..=0x5a | 0x61..=0x7a | 0xc0..=0x24f)
}

fn is_protected_identifier(token: &str) -> bool {
    if !token.chars().any(|ch| ch.is_ascii_alphanumeric()) {
        return false;
    }
    if token
        .chars()
        .any(|ch| matches!(ch, '_' | '/' | '\\' | '{' | '}' | '!' | '@' | '#' | '='))
        || token.contains("::")
    {
        return true;
    }

    let bytes = token.as_bytes();
    if bytes
        .windows(3)
        .any(|w| w[1] == b'.' && w[0].is_ascii_alphanumeric() && w[2].is_ascii_alphanumeric())
    {
        return true;
    }

    let chars: Vec<char> = token.chars().collect();
    chars
        .windows(2)
        .any(|pair| pair[0].is_ascii_lowercase() && pair[1].is_ascii_uppercase())
        || chars.windows(3).any(|triple| {
            triple[0].is_ascii_uppercase()
                && triple[1].is_ascii_uppercase()
                && triple[2].is_ascii_lowercase()
        })
}

fn is_translatable_slice(text: &str, pair: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    if pair == "zh-en" {
        trimmed.chars().any(is_han)
    } else {
        has_english_prose(trimmed)
    }
}

fn has_english_prose(text: &str) -> bool {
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

    let check = |slice: &str| {
        let trimmed = slice.trim_matches(|c: char| matches!(c, '.' | ':' | '!' | '?' | '-'));
        trimmed.chars().any(is_latin_letter) && !is_protected_identifier(trimmed)
    };

    let mut start = None;
    for (idx, ch) in text.char_indices() {
        if is_token_char(ch) {
            start.get_or_insert(idx);
        } else if let Some(begin) = start.take()
            && check(&text[begin..idx])
        {
            return true;
        }
    }
    start.is_some_and(|begin| check(&text[begin..]))
}

fn split_leading_prefix(line: &str) -> (&str, &str) {
    let ws_end = line
        .char_indices()
        .find(|(_, ch)| !ch.is_whitespace())
        .map_or(line.len(), |(idx, _)| idx);
    let after_ws = &line[ws_end..];
    if let Some(first) = after_ws.chars().next() {
        if matches!(first, '•' | '◦' | '▪' | '-' | '*' | '>') {
            let after_marker = &after_ws[first.len_utf8()..];
            let space_len = after_marker
                .char_indices()
                .find(|(_, ch)| *ch != ' ' && *ch != '\t')
                .map_or(after_marker.len(), |(idx, _)| idx);
            if space_len > 0 || after_marker.is_empty() {
                let split = ws_end + first.len_utf8() + space_len;
                return (&line[..split], &line[split..]);
            }
        } else if first.is_ascii_digit() {
            let digit_len = after_ws
                .bytes()
                .take_while(|byte| byte.is_ascii_digit())
                .count();
            let after_digits = &after_ws[digit_len..];
            if after_digits.starts_with('.') || after_digits.starts_with(')') {
                let after_punct = &after_digits[1..];
                let space_len = after_punct
                    .char_indices()
                    .find(|(_, ch)| *ch != ' ' && *ch != '\t')
                    .map_or(after_punct.len(), |(idx, _)| idx);
                if space_len > 0 {
                    let split = ws_end + digit_len + 1 + space_len;
                    return (&line[..split], &line[split..]);
                }
            }
        }
    }
    (&line[..ws_end], after_ws)
}

fn find_protected_spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut idx = 0usize;
    while idx < text.len() {
        let slice = &text[idx..];
        let ch = slice.chars().next().expect("non-empty slice");
        if ch == '`' {
            if let Some(rel_end) = slice[1..].find('`') {
                let end = idx + 1 + rel_end + 1;
                spans.push((idx, end));
                idx = end;
                continue;
            }
            idx += 1;
            continue;
        }
        if slice.starts_with("http://") || slice.starts_with("https://") {
            let mut rel_end = slice
                .char_indices()
                .find(|(_, c)| {
                    c.is_whitespace()
                        || matches!(
                            c,
                            ')' | ']' | '>' | '"' | '\'' | '，' | '。' | '）' | '】' | '；'
                        )
                })
                .map_or(slice.len(), |(pos, _)| pos);
            while rel_end > 0 {
                let last = slice[..rel_end].chars().next_back().unwrap_or_default();
                if matches!(last, '.' | ',' | ';' | ':' | '!' | '?') {
                    rel_end -= last.len_utf8();
                } else {
                    break;
                }
            }
            if rel_end > "https://".len() {
                let end = idx + rel_end;
                spans.push((idx, end));
                idx = end;
                continue;
            }
        }
        if ch.is_ascii_alphanumeric() || matches!(ch, '/' | '.' | '~') {
            let mut brace_depth = 0usize;
            let mut rel_end = 0usize;
            for (pos, c) in slice.char_indices() {
                let is_tok = c.is_ascii_alphanumeric()
                    || matches!(
                        c,
                        '_' | '/'
                            | '\\'
                            | '-'
                            | '.'
                            | '!'
                            | '@'
                            | '#'
                            | '$'
                            | '%'
                            | '='
                            | '<'
                            | '>'
                            | ':'
                            | '{'
                            | '}'
                            | '~'
                    )
                    || (brace_depth > 0 && c == ',');
                if !is_tok {
                    break;
                }
                if c == '{' {
                    brace_depth += 1;
                } else if c == '}' {
                    brace_depth = brace_depth.saturating_sub(1);
                }
                rel_end = pos + c.len_utf8();
            }
            let mut end = idx + rel_end;
            while end > idx {
                let last = text[idx..end].chars().next_back().unwrap_or_default();
                if matches!(last, '.' | ':' | '!' | '?' | '-' | ',') {
                    end -= last.len_utf8();
                } else {
                    break;
                }
            }
            if end > idx && is_protected_identifier(&text[idx..end]) {
                spans.push((idx, end));
                idx = end;
                continue;
            }
            idx += rel_end.max(ch.len_utf8());
            continue;
        }
        idx += ch.len_utf8();
    }
    spans
}

fn unmatched_counts(text: &str, open: char, close: char) -> (usize, usize) {
    let mut excess_open = 0usize;
    let mut unmatched_close = 0usize;
    for ch in text.chars() {
        if ch == open {
            excess_open += 1;
        } else if ch == close {
            if excess_open > 0 {
                excess_open -= 1;
            } else {
                unmatched_close += 1;
            }
        }
    }
    (excess_open, unmatched_close)
}

fn push_gap_segments<'a>(gap: &'a str, pair: &str, out: &mut Vec<LineSegment<'a>>) {
    if !is_translatable_slice(gap, pair) {
        if !gap.is_empty() {
            out.push(LineSegment::Literal(gap));
        }
        return;
    }

    let mut start = 0usize;
    let mut end = gap.len();
    loop {
        let mut changed = false;
        let inner = &gap[start..end];
        if let (Some(first), Some(last)) = (inner.chars().next(), inner.chars().next_back()) {
            let matching_pair = matches!(
                (first, last),
                ('(', ')') | ('（', '）') | ('[', ']') | ('【', '】')
            );
            if matching_pair && closes_only_at_end(inner, first, last) {
                start += first.len_utf8();
                end -= last.len_utf8();
                changed = true;
            }
        }
        let inner = &gap[start..end];
        if let Some(first) = inner.chars().next() {
            let is_unmatched_open = match first {
                '(' => unmatched_counts(inner, '(', ')').0 > 0,
                '（' => unmatched_counts(inner, '（', '）').0 > 0,
                '[' => unmatched_counts(inner, '[', ']').0 > 0,
                '【' => unmatched_counts(inner, '【', '】').0 > 0,
                _ => false,
            };
            if first.is_whitespace()
                || matches!(
                    first,
                    '+' | '|'
                        | ','
                        | '，'
                        | ';'
                        | '；'
                        | ':'
                        | '：'
                        | '•'
                        | '·'
                        | ')'
                        | '）'
                        | ']'
                        | '】'
                )
                || is_unmatched_open
            {
                start += first.len_utf8();
                changed = true;
            }
        }
        let inner = &gap[start..end];
        if let Some(last) = inner.chars().next_back() {
            let is_unmatched_close = match last {
                ')' => unmatched_counts(inner, '(', ')').1 > 0,
                '）' => unmatched_counts(inner, '（', '）').1 > 0,
                ']' => unmatched_counts(inner, '[', ']').1 > 0,
                '】' => unmatched_counts(inner, '【', '】').1 > 0,
                _ => false,
            };
            if last.is_whitespace()
                || matches!(
                    last,
                    '+' | '|'
                        | ','
                        | '，'
                        | ';'
                        | '；'
                        | ':'
                        | '：'
                        | '•'
                        | '·'
                        | '('
                        | '（'
                        | '['
                        | '【'
                )
                || is_unmatched_close
            {
                end -= last.len_utf8();
                changed = true;
            }
        }
        if !changed || start >= end {
            break;
        }
    }

    let inner = &gap[start..end];
    if !is_translatable_slice(inner, pair) {
        out.push(LineSegment::Literal(gap));
        return;
    }
    if start > 0 {
        out.push(LineSegment::Literal(&gap[..start]));
    }
    out.push(LineSegment::Translate(inner));
    if end < gap.len() {
        out.push(LineSegment::Literal(&gap[end..]));
    }
}

fn closes_only_at_end(text: &str, open: char, close: char) -> bool {
    let mut depth = 0usize;
    let mut chars = text.char_indices().peekable();
    while let Some((_, ch)) = chars.next() {
        if ch == open {
            depth += 1;
        } else if ch == close {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return chars.peek().is_none();
            }
        }
    }
    false
}

fn segment_line<'a>(line: &'a str, pair: &str) -> Vec<LineSegment<'a>> {
    let (prefix, rest) = split_leading_prefix(line);
    if !is_translatable_slice(rest, pair) {
        return if line.is_empty() {
            Vec::new()
        } else {
            vec![LineSegment::Literal(line)]
        };
    }

    let spans = find_protected_spans(rest);
    if spans.is_empty() {
        let trimmed = rest.trim_end();
        let trailing_len = trimmed.len();
        let mut segments = Vec::new();
        if !prefix.is_empty() {
            segments.push(LineSegment::Literal(prefix));
        }
        segments.push(LineSegment::Translate(trimmed));
        if trailing_len < rest.len() {
            segments.push(LineSegment::Literal(&rest[trailing_len..]));
        }
        return segments;
    }

    let mut segments = Vec::new();
    if !prefix.is_empty() {
        segments.push(LineSegment::Literal(prefix));
    }
    let mut cursor = 0usize;
    for (start, end) in spans {
        if start > cursor {
            push_gap_segments(&rest[cursor..start], pair, &mut segments);
        }
        segments.push(LineSegment::Literal(&rest[start..end]));
        cursor = end;
    }
    if cursor < rest.len() {
        push_gap_segments(&rest[cursor..], pair, &mut segments);
    }
    segments
}

fn clean_decoded_text(text: &str) -> String {
    text.replace("<s>", "")
        .replace("</s>", "")
        .replace("<unk>", "")
        .replace('\u{2581}', " ")
        .trim()
        .to_string()
}

fn parse_args<I, S>(args: I) -> Result<CliArgs, String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut iter = args.into_iter().skip(1).map(Into::into);
    let mut models_dir = None;
    let mut idle_timeout_secs = DEFAULT_IDLE_TIMEOUT_SECS;

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--models-dir" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "Missing value for --models-dir".to_string())?;
                models_dir = Some(PathBuf::from(value));
            }
            "--idle-timeout-secs" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "Missing value for --idle-timeout-secs".to_string())?;
                idle_timeout_secs = value
                    .parse::<u64>()
                    .map_err(|_| format!("Invalid --idle-timeout-secs: {value}"))?;
            }
            other => return Err(format!("Unknown argument: {other}")),
        }
    }

    let models_dir = models_dir.ok_or_else(|| "--models-dir is required".to_string())?;
    Ok(CliArgs {
        models_dir,
        idle_timeout: Duration::from_secs(idle_timeout_secs),
    })
}

enum StdinEvent {
    Line(String),
    TooLarge,
    Eof,
}

fn read_bounded_line(reader: &mut impl BufRead, max_bytes: u64) -> io::Result<StdinEvent> {
    let mut bytes = Vec::new();
    let read = reader.take(max_bytes + 1).read_until(b'\n', &mut bytes)?;
    if read == 0 {
        return Ok(StdinEvent::Eof);
    }
    if (read as u64) > max_bytes {
        if bytes.last() != Some(&b'\n') {
            loop {
                let buf = reader.fill_buf()?;
                if buf.is_empty() {
                    break;
                }
                if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
                    reader.consume(pos + 1);
                    break;
                }
                let len = buf.len();
                reader.consume(len);
            }
        }
        return Ok(StdinEvent::TooLarge);
    }
    let line = String::from_utf8(bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    Ok(StdinEvent::Line(line))
}

fn spawn_stdin_reader() -> mpsc::Receiver<StdinEvent> {
    let (tx, rx) = mpsc::sync_channel(STDIN_CHANNEL_BOUND);
    thread::spawn(move || {
        let mut reader = BufReader::new(io::stdin().lock());
        loop {
            match read_bounded_line(&mut reader, MAX_REQUEST_BYTES) {
                Ok(StdinEvent::Line(text)) => {
                    if tx.send(StdinEvent::Line(text)).is_err() {
                        break;
                    }
                }
                Ok(StdinEvent::TooLarge) => {
                    if tx.send(StdinEvent::TooLarge).is_err() {
                        break;
                    }
                }
                Ok(StdinEvent::Eof) | Err(_) => break,
            }
        }
        let _ = tx.send(StdinEvent::Eof);
    });
    rx
}

fn write_reply(writer: &mut BufWriter<io::StdoutLock<'_>>, reply: &WorkerReply) -> io::Result<()> {
    serde_json::to_writer(&mut *writer, reply).map_err(io::Error::other)?;
    writer.write_all(b"\n")?;
    writer.flush()
}

fn main() {
    let args = match parse_args(std::env::args()) {
        Ok(args) => args,
        Err(error) => {
            eprintln!("clippy-translate-worker: {error}");
            std::process::exit(2);
        }
    };

    let mut engine = Engine::new(args.models_dir);
    let rx = spawn_stdin_reader();
    let stdout = io::stdout();
    let mut writer = BufWriter::new(stdout.lock());

    while let Ok(event) = rx.recv_timeout(args.idle_timeout) {
        let line = match event {
            StdinEvent::Eof => break,
            StdinEvent::TooLarge => {
                if write_reply(
                    &mut writer,
                    &WorkerReply::failure(
                        0,
                        "input_too_large",
                        format!("Request exceeded {MAX_REQUEST_BYTES} bytes"),
                    ),
                )
                .is_err()
                {
                    break;
                }
                continue;
            }
            StdinEvent::Line(line) => line,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let request: WorkerRequest = match serde_json::from_str(trimmed) {
            Ok(req) => req,
            Err(error) => {
                let _ = write_reply(
                    &mut writer,
                    &WorkerReply::failure(0, "invalid_request", error.to_string()),
                );
                continue;
            }
        };

        match request {
            WorkerRequest::Shutdown => break,
            WorkerRequest::Translate {
                id,
                source,
                target,
                text,
            } => {
                let reply = match engine.translate(&source, &target, &text) {
                    Ok(translated) => WorkerReply::success(id, translated),
                    Err((code, message)) => WorkerReply::failure(id, code, message),
                };
                if write_reply(&mut writer, &reply).is_err() {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_args_and_rejects_missing_models_dir() {
        let parsed = parse_args([
            "clippy-translate-worker",
            "--models-dir",
            "/tmp/models",
            "--idle-timeout-secs",
            "15",
        ])
        .unwrap();
        assert_eq!(parsed.models_dir, PathBuf::from("/tmp/models"));
        assert_eq!(parsed.idle_timeout, Duration::from_secs(15));
        assert!(parse_args(["clippy-translate-worker"]).is_err());
    }

    #[test]
    fn protocol_messages_round_trip_expected_wire_format() {
        let req: WorkerRequest = serde_json::from_str(
            r#"{"type":"translate","id":7,"source":"en","target":"zh","text":"Hello"}"#,
        )
        .unwrap();
        assert_eq!(
            req,
            WorkerRequest::Translate {
                id: 7,
                source: "en".into(),
                target: "zh".into(),
                text: "Hello".into(),
            }
        );

        let shutdown: WorkerRequest = serde_json::from_str(r#"{"type":"shutdown"}"#).unwrap();
        assert_eq!(shutdown, WorkerRequest::Shutdown);

        let reply = WorkerReply::success(7, "你好".into());
        assert_eq!(
            serde_json::to_value(&reply).unwrap(),
            serde_json::json!({
                "id": 7,
                "ok": true,
                "translated_text": "你好",
            })
        );
    }

    #[test]
    fn normalizes_supported_pairs_and_rejects_invalid_pairs() {
        assert_eq!(normalize_pair("en-US", "zh_Hans"), Some("en-zh"));
        assert_eq!(normalize_pair("zh-CN", "en"), Some("zh-en"));
        assert_eq!(normalize_pair("en", "en"), None);
        assert_eq!(normalize_pair("fr", "zh"), None);
    }

    #[test]
    fn clean_decoded_text_strips_sentencepiece_control_tokens() {
        assert_eq!(clean_decoded_text("<s> 你好，世界 </s>"), "你好，世界");
    }

    #[test]
    fn segment_line_preserves_technical_tokens_in_zh_to_en() {
        assert_eq!(
            segment_line("1. SDK数据生产与开机提升层(argos-sdk!451)", "zh-en"),
            vec![
                LineSegment::Literal("1. "),
                LineSegment::Translate("SDK数据生产与开机提升层"),
                LineSegment::Literal("("),
                LineSegment::Literal("argos-sdk!451"),
                LineSegment::Literal(")"),
            ]
        );
        assert_eq!(
            segment_line(
                "eis_capture_promote_pending.sh (开机严格 Schema v3 校验提升配置)",
                "zh-en"
            ),
            vec![
                LineSegment::Literal("eis_capture_promote_pending.sh"),
                LineSegment::Literal(" ("),
                LineSegment::Translate("开机严格 Schema v3 校验提升配置"),
                LineSegment::Literal(")"),
            ]
        );
        assert_eq!(
            segment_line(
                "capture/eis_capture_plan.h (零依赖严格解析，off 态零开销)",
                "zh-en"
            ),
            vec![
                LineSegment::Literal("capture/eis_capture_plan.h"),
                LineSegment::Literal(" ("),
                LineSegment::Translate("零依赖严格解析，off 态零开销"),
                LineSegment::Literal(")"),
            ]
        );
        assert_eq!(
            segment_line(
                "FlowstateWrapper + SdkAdapter (帧时序/配置+实际 Mesh +回灌对照正反向Mesh)",
                "zh-en"
            ),
            vec![
                LineSegment::Literal("FlowstateWrapper"),
                LineSegment::Literal(" + "),
                LineSegment::Literal("SdkAdapter"),
                LineSegment::Literal(" ("),
                LineSegment::Translate("帧时序/配置+实际 Mesh +回灌对照正反向Mesh"),
                LineSegment::Literal(")"),
            ]
        );
        assert_eq!(
            segment_line(
                "SHIIMUSensor + ImuPublisher (六轴IMU+温度，代次与休眠增量快照)",
                "zh-en"
            ),
            vec![
                LineSegment::Literal("SHIIMUSensor"),
                LineSegment::Literal(" + "),
                LineSegment::Literal("ImuPublisher"),
                LineSegment::Literal(" ("),
                LineSegment::Translate("六轴IMU+温度，代次与休眠增量快照"),
                LineSegment::Literal(")"),
            ]
        );
        assert_eq!(segment_line("V", "zh-en"), vec![LineSegment::Literal("V")]);
        assert_eq!(
            segment_line("/dev/shm 无锁共享内存环", "zh-en"),
            vec![
                LineSegment::Literal("/dev/shm"),
                LineSegment::Literal(" "),
                LineSegment::Translate("无锁共享内存环"),
            ]
        );
        assert_eq!(
            segment_line("• md_camera_imu_metadata", "zh-en"),
            vec![LineSegment::Literal("• md_camera_imu_metadata")]
        );
        assert_eq!(
            segment_line("• md_eis_capture_{lv,vd}_{mesh,replay_mesh}_v1", "zh-en"),
            vec![LineSegment::Literal(
                "• md_eis_capture_{lv,vd}_{mesh,replay_mesh}_v1"
            )]
        );
        assert_eq!(
            segment_line("• md_eis_homography (常驻 LV Tracking)", "zh-en"),
            vec![
                LineSegment::Literal("• "),
                LineSegment::Literal("md_eis_homography"),
                LineSegment::Literal(" ("),
                LineSegment::Translate("常驻 LV Tracking"),
                LineSegment::Literal(")"),
            ]
        );
    }

    #[test]
    fn segment_line_preserves_tokens_in_en_to_zh_and_keeps_prose_intact() {
        assert_eq!(
            segment_line(
                "capture/eis_capture_plan.h (zero-dependency parser)",
                "en-zh"
            ),
            vec![
                LineSegment::Literal("capture/eis_capture_plan.h"),
                LineSegment::Literal(" ("),
                LineSegment::Translate("zero-dependency parser"),
                LineSegment::Literal(")"),
            ]
        );
        assert_eq!(
            segment_line("• md_eis_capture_{lv,vd}_events", "en-zh"),
            vec![LineSegment::Literal("• md_eis_capture_{lv,vd}_events")]
        );
        assert_eq!(
            segment_line("Hello world (this is a test)", "en-zh"),
            vec![LineSegment::Translate("Hello world (this is a test)")]
        );
        assert_eq!(
            segment_line("你好，世界", "zh-en"),
            vec![LineSegment::Translate("你好，世界")]
        );
    }

    fn assert_lossless_segments(line: &str, pair: &str) {
        let segments = segment_line(line, pair);
        let reconstructed: String = segments
            .iter()
            .map(|seg| match seg {
                LineSegment::Literal(lit) | LineSegment::Translate(lit) => *lit,
            })
            .collect();
        assert_eq!(reconstructed, line, "lossless mismatch for {line:?}");
    }

    #[test]
    fn segment_line_lossless_invariants_and_edge_cases() {
        let zh_cases = [
            "1. SDK数据生产与开机提升层(argos-sdk!451)",
            "请查看 `eis_capture_plan.h` 中的说明",
            "请访问 https://translate.ziyourufeng.eu.org/s/clippy_abc/v1 查看状态",
            "eis_capture_promote_pending.sh（开机严格 Schema v3 校验）",
            "说明：((内部子项) 与 FlowstateWrapper 对齐)",
            "• md_eis_capture_{lv,vd}_{mesh,replay_mesh}_v1",
            "   ",
            "---",
        ];
        for line in zh_cases {
            assert_lossless_segments(line, "zh-en");
        }

        let en_cases = [
            "Inspect capture/eis_capture_plan.h and `md_eis_homography` carefully.",
            "FlowstateWrapper + SdkAdapter (frame timing & mesh verification)",
            "• md_camera_imu_metadata",
            "Visit https://translate.ziyourufeng.eu.org/s/clippy_abc/v1 for details.",
        ];
        for line in en_cases {
            assert_lossless_segments(line, "en-zh");
        }

        assert_eq!(
            segment_line("请查看 `eis_capture_plan.h` 中的说明", "zh-en"),
            vec![
                LineSegment::Translate("请查看"),
                LineSegment::Literal(" "),
                LineSegment::Literal("`eis_capture_plan.h`"),
                LineSegment::Literal(" "),
                LineSegment::Translate("中的说明"),
            ]
        );
        assert_eq!(
            segment_line(
                "请访问 https://translate.ziyourufeng.eu.org/s/clippy_abc/v1 查看状态",
                "zh-en"
            ),
            vec![
                LineSegment::Translate("请访问"),
                LineSegment::Literal(" "),
                LineSegment::Literal("https://translate.ziyourufeng.eu.org/s/clippy_abc/v1"),
                LineSegment::Literal(" "),
                LineSegment::Translate("查看状态"),
            ]
        );
        assert_eq!(
            segment_line("   ", "zh-en"),
            vec![LineSegment::Literal("   ")]
        );
        assert_eq!(
            segment_line("---", "en-zh"),
            vec![LineSegment::Literal("---")]
        );

        let spaced = segment_line("1. SDK数据生产与开机提升层(argos-sdk!451)", "zh-en");
        let mut iter = ["SDK data production and start-up upgrades".to_string()].into_iter();
        assert_eq!(
            assemble_line("zh-en", &spaced, &mut iter),
            "1. SDK data production and start-up upgrades (argos-sdk!451)"
        );

        let already_spaced = segment_line("eis_capture_promote_pending.sh (开机严格校验)", "zh-en");
        let mut iter = ["Boot-up strict verification".to_string()].into_iter();
        assert_eq!(
            assemble_line("zh-en", &already_spaced, &mut iter),
            "eis_capture_promote_pending.sh (Boot-up strict verification)"
        );
    }

    #[test]
    fn bounded_stdin_and_batch_limit_reject_oversized_inputs() {
        let mut cursor = io::Cursor::new(b"hello\n1234567890overflow\nnext\n".to_vec());
        let first = read_bounded_line(&mut cursor, 8).unwrap();
        assert!(matches!(first, StdinEvent::Line(s) if s == "hello\n"));
        let second = read_bounded_line(&mut cursor, 8).unwrap();
        assert!(matches!(second, StdinEvent::TooLarge));
        let third = read_bounded_line(&mut cursor, 8).unwrap();
        assert!(matches!(third, StdinEvent::Line(s) if s == "next\n"));
        let eof = read_bounded_line(&mut cursor, 8).unwrap();
        assert!(matches!(eof, StdinEvent::Eof));

        let mut utf8_cursor = io::Cursor::new("你好世界你好\n恢复\n".as_bytes().to_vec());
        let utf8_over = read_bounded_line(&mut utf8_cursor, 8).unwrap();
        assert!(matches!(utf8_over, StdinEvent::TooLarge));
        let utf8_next = read_bounded_line(&mut utf8_cursor, 8).unwrap();
        assert!(matches!(utf8_next, StdinEvent::Line(s) if s == "恢复\n"));

        assert!(check_batch_limit(MAX_BATCH_ITEMS).is_ok());
        let err = check_batch_limit(MAX_BATCH_ITEMS + 1).unwrap_err();
        assert_eq!(err.0, "input_too_large");
    }
}
