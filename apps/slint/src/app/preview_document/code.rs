use slint::StyledText;
use std::{
    fmt::Write,
    sync::{Arc, Condvar, LazyLock, Mutex},
    thread,
    time::{Duration, Instant},
};
use two_face::re_exports::syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxSet};

const MAX_LINE_BYTES: usize = 4 * 1024;
const DETECT_SAMPLE_BYTES: usize = 32 * 1024;
const SYNTAX_IDLE_TTL: Duration = Duration::from_secs(20);

pub(super) const FONT: &str = if cfg!(target_os = "windows") {
    "Consolas"
} else if cfg!(target_os = "macos") {
    "Menlo"
} else {
    "DejaVu Sans Mono"
};

#[derive(Clone)]
pub(super) struct Code {
    pub(super) light: StyledText,
    pub(super) dark: StyledText,
}

pub(super) enum Hint {
    Markdown,
    Shebang,
    Language(&'static str),
}

pub(super) fn badge_for_language(language: &str) -> &'static str {
    match language.trim().to_ascii_lowercase().as_str() {
        "rust" | "rs" => "RUST",
        "python" | "py" => "PYTHON",
        "typescript" | "ts" | "tsx" => "TYPESCRIPT",
        "javascript" | "js" | "jsx" => "JAVASCRIPT",
        "json" | "jsonc" => "JSON",
        "go" | "golang" => "GO",
        "sql" => "SQL",
        "cpp" | "c++" | "cc" | "cxx" | "hpp" => "C++",
        "c" | "h" => "C",
        "java" => "JAVA",
        "kotlin" | "kt" => "KOTLIN",
        "csharp" | "c#" | "cs" => "C#",
        "swift" => "SWIFT",
        "php" => "PHP",
        "ruby" | "rb" => "RUBY",
        "lua" => "LUA",
        "bash" | "sh" | "zsh" | "shell" => "SHELL",
        "powershell" | "ps1" => "POWERSHELL",
        "html" | "htm" => "HTML",
        "xml" | "svg" => "XML",
        "css" | "scss" | "less" => "CSS",
        "yaml" | "yml" => "YAML",
        "toml" => "TOML",
        "dockerfile" | "docker" => "DOCKERFILE",
        "diff" | "patch" => "DIFF",
        "markdown" | "md" => "MARKDOWN",
        "" => "TEXT",
        _ => "CODE",
    }
}

fn detection_sample(source: &str) -> &str {
    if source.len() <= DETECT_SAMPLE_BYTES {
        return source;
    }
    let mut end = DETECT_SAMPLE_BYTES;
    while end > 0 && !source.is_char_boundary(end) {
        end -= 1;
    }
    &source[..end]
}

pub(super) fn hint(source: &str) -> Option<Hint> {
    let sample = detection_sample(source);
    let trimmed = sample.trim_start();
    let first = trimmed.lines().next()?.trim_end();
    if first.starts_with("#!") {
        return Some(Hint::Shebang);
    }
    if sample.lines().any(|line| {
        let line = line.trim_start();
        line.starts_with("```") || line.starts_with("~~~")
    }) {
        return Some(Hint::Markdown);
    }
    if first.starts_with(['{', '['])
        && serde_json::from_str::<serde_json::Value>(source.trim()).is_ok()
    {
        return Some(Hint::Language("json"));
    }

    if let Some(lang) = detect_unambiguous_code(trimmed, first) {
        return Some(Hint::Language(lang));
    }
    if looks_like_markdown(sample) {
        return Some(Hint::Markdown);
    }
    let effective_first = trimmed
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .unwrap_or(first);
    detect_language(trimmed, effective_first).map(Hint::Language)
}

fn detect_unambiguous_code(trimmed: &str, first: &str) -> Option<&'static str> {
    let lower_first = first.to_ascii_lowercase();
    if first.starts_with("diff --git ")
        || (trimmed.contains("\n+++ ") && trimmed.contains("\n@@ -"))
    {
        return Some("diff");
    }
    if lower_first.starts_with("<?php") {
        return Some("php");
    }
    if lower_first.starts_with("<!doctype html") || lower_first.starts_with("<html") {
        return Some("html");
    }
    if lower_first.starts_with("<?xml") || lower_first.starts_with("<svg") {
        return Some("xml");
    }
    None
}

fn detect_language(trimmed: &str, first: &str) -> Option<&'static str> {
    let declaration = first.strip_prefix("pub ").unwrap_or(first);
    let declaration = declaration.strip_prefix("async ").unwrap_or(declaration);
    if (declaration.starts_with("fn ") && declaration.contains('('))
        || (first.starts_with("use ") && first.contains("::") && first.ends_with(';'))
        || first.starts_with("#[derive(")
        || (first.starts_with("impl") && trimmed.contains('{'))
    {
        return Some("rust");
    }

    if first.starts_with("import SwiftUI")
        || first.starts_with("import Foundation")
        || first.starts_with("import UIKit")
        || (first.starts_with("struct ") && trimmed.contains(": View {"))
    {
        return Some("swift");
    }

    if first.starts_with("import ")
        && (first.contains(" from '")
            || first.contains(" from \"")
            || first.contains('{')
            || first.starts_with("import type "))
    {
        let is_ts = trimmed.contains("import type ")
            || trimmed.contains("interface ")
            || trimmed.contains("\ntype ")
            || trimmed.contains(": string")
            || trimmed.contains(": number")
            || trimmed.contains(": boolean");
        return Some(if is_ts { "typescript" } else { "javascript" });
    }

    let has_python_def = trimmed.lines().any(|line| {
        let s = line.trim();
        (s.starts_with("def ") || s.starts_with("async def ") || s.starts_with("class "))
            && s.ends_with(':')
    });
    if has_python_def
        || first == "if __name__ == \"__main__\":"
        || (first.starts_with("from ") && first.contains(" import ") && !first.ends_with(';'))
        || (first.starts_with("import ") && !trimmed.contains('{') && !first.ends_with(';'))
    {
        return Some("python");
    }

    let script = first.strip_prefix("export ").unwrap_or(first);
    if (script.starts_with("interface ") && script.contains('{'))
        || (script.starts_with("type ") && script.contains('='))
        || script.starts_with("import type ")
    {
        return Some("typescript");
    }
    if let Some((binding, _)) = script.split_once('=') {
        if script.starts_with("const ") || script.starts_with("let ") || script.starts_with("var ")
        {
            if binding.contains(':') {
                return Some("typescript");
            }
            if script.ends_with(';') || trimmed.contains("=>") || trimmed.lines().nth(1).is_some() {
                return Some("javascript");
            }
        }
    }
    if script.starts_with("function ") && script.contains('(') {
        return Some("javascript");
    }

    if (first.starts_with("package ") && !first.ends_with(';') && trimmed.contains("func "))
        || (first.starts_with("func ") && first.contains('(') && trimmed.contains('{'))
    {
        return Some("go");
    }

    if trimmed.contains("#include <")
        || trimmed.contains("#include \"")
        || trimmed.contains("std::")
    {
        return Some("cpp");
    }

    if (first.starts_with("fun ") && first.contains('(')) || first.starts_with("data class ") {
        return Some("kotlin");
    }

    if (first.starts_with("using System") && first.ends_with(';'))
        || trimmed.contains("public async Task")
    {
        return Some("cs");
    }

    if first.starts_with("package ") && first.ends_with(';') && trimmed.contains("import ") {
        return Some("java");
    }

    if trimmed.contains("local function ")
        || (first.starts_with("local ") && trimmed.contains(" then") && trimmed.contains("end"))
    {
        return Some("lua");
    }

    if (first.starts_with("def ") && !first.ends_with(':'))
        && trimmed.lines().any(|l| l.trim() == "end")
    {
        return Some("ruby");
    }

    if is_likely_sql(trimmed) {
        return Some("sql");
    }

    if is_likely_dockerfile(trimmed) {
        return Some("dockerfile");
    }

    if is_likely_css(trimmed) {
        return Some("css");
    }

    if is_likely_toml(trimmed) {
        return Some("toml");
    }

    if is_likely_yaml(trimmed) {
        return Some("yaml");
    }

    if is_likely_shell(trimmed) {
        return Some("bash");
    }

    None
}

fn is_likely_sql(trimmed: &str) -> bool {
    let upper = trimmed.to_ascii_uppercase();
    let first_word = upper.split_ascii_whitespace().next().unwrap_or("");
    match first_word {
        "SELECT" => upper.contains(" FROM "),
        "INSERT" => upper.contains(" INTO "),
        "UPDATE" => upper.contains(" SET "),
        "DELETE" => upper.contains(" FROM "),
        "CREATE" | "ALTER" | "DROP" => {
            upper.contains(" TABLE ") || upper.contains(" VIEW ") || upper.contains(" INDEX ")
        }
        "WITH" => upper.contains(" AS ") && upper.contains("SELECT "),
        _ => false,
    }
}

fn is_likely_dockerfile(trimmed: &str) -> bool {
    let mut lines = trimmed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'));
    let Some(first) = lines.next() else {
        return false;
    };
    first.starts_with("FROM ")
        && lines.any(|line| {
            [
                "RUN ",
                "COPY ",
                "ADD ",
                "WORKDIR ",
                "ENV ",
                "EXPOSE ",
                "CMD ",
                "ENTRYPOINT ",
            ]
            .iter()
            .any(|kw| line.starts_with(kw))
        })
}

fn is_likely_css(trimmed: &str) -> bool {
    let has_braces = trimmed.contains('{') && trimmed.contains('}');
    if !has_braces {
        return false;
    }
    let first = trimmed.lines().next().unwrap_or("").trim();
    if first.starts_with("@media") || first.starts_with("@keyframes") || first.starts_with(":root")
    {
        return true;
    }
    let decl_count = trimmed
        .lines()
        .filter(|line| {
            let line = line.trim();
            line.ends_with(';')
                && !line.starts_with("use ")
                && !line.starts_with("import ")
                && line.split_once(':').is_some_and(|(k, _)| {
                    !k.is_empty() && k.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
                })
        })
        .count();
    decl_count >= 2
}

fn is_likely_toml(trimmed: &str) -> bool {
    let mut has_section = false;
    let mut has_kv = false;
    for line in trimmed.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') && line.len() > 2 && !line.contains(' ') {
            has_section = true;
        } else if let Some((k, v)) = line.split_once('=') {
            let k = k.trim();
            let v = v.trim();
            if !k.is_empty()
                && !v.is_empty()
                && k.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            {
                has_kv = true;
            }
        }
    }
    has_section && has_kv
}

fn is_likely_yaml(trimmed: &str) -> bool {
    let lines: Vec<&str> = trimmed
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
        .collect();
    if lines.len() < 2 {
        return false;
    }
    let mut kv_lines = 0usize;
    for (idx, line) in lines.iter().enumerate() {
        let t = line.trim_start();
        if idx == 0 && t == "---" {
            continue;
        }
        if t.starts_with("- ") {
            continue;
        }
        let Some((key, val)) = t.split_once(':') else {
            return false;
        };
        if key.is_empty()
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        {
            return false;
        }
        if !val.is_empty() && !val.starts_with(' ') && val != "|" && val != ">" {
            return false;
        }
        kv_lines += 1;
    }
    kv_lines >= 2
}

fn is_likely_shell(trimmed: &str) -> bool {
    let non_empty: Vec<&str> = trimmed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    if non_empty.is_empty() {
        return false;
    }
    non_empty.iter().any(|l| {
        l.starts_with("export ")
            || l.starts_with("set -")
            || l.starts_with("sudo ")
            || (l.starts_with("if [") && l.contains("; then"))
            || (l.starts_with("for ") && l.contains("; do"))
    }) || (non_empty.len() >= 2
        && non_empty
            .iter()
            .filter(|l| {
                [
                    "cd ", "mkdir ", "curl ", "wget ", "cargo ", "git ", "docker ", "npm ", "echo ",
                ]
                .iter()
                .any(|cmd| l.starts_with(cmd))
            })
            .count()
            >= 2)
}

fn looks_like_markdown(sample: &str) -> bool {
    let lines: Vec<&str> = sample.lines().collect();
    if lines.is_empty() {
        return false;
    }
    let trimmed = sample.trim_start();
    // 避免把首行明显为代码的片段误判为 Markdown。
    if let Some(first) = trimmed.lines().next() {
        let f = first.trim();
        if f.starts_with("fn ")
            || f.starts_with("pub fn ")
            || f.starts_with("def ")
            || f.starts_with("class ")
            || f.starts_with("import ")
            || f.starts_with("package ")
            || f.starts_with("SELECT ")
            || f.starts_with("FROM ")
            || f.starts_with("set -")
        {
            return false;
        }
    }

    let mut score = 0usize;
    let mut heading_count = 0usize;
    let mut subheading_count = 0usize;
    let mut list_count = 0usize;
    let mut ordered_count = 0usize;
    let mut quote_count = 0usize;
    let mut hr_count = 0usize;
    let mut alert_hits = 0usize;
    let mut task_hits = 0usize;
    let mut table_pipe_lines = 0usize;
    let mut table_sep_lines = 0usize;

    for (idx, raw) in lines.iter().enumerate() {
        let t = raw.trim();
        let ls = raw.trim_start();
        if ls.starts_with("```") || ls.starts_with("~~~") {
            return true;
        }
        if let Some(hashes) = count_atx_hashes(ls) {
            heading_count += 1;
            if hashes >= 2 {
                subheading_count += 1;
            }
        }
        let prev2_is_rule = idx >= 2 && {
            let p2 = lines[idx - 2].trim();
            p2.len() >= 3 && (p2.bytes().all(|b| b == b'=') || p2.bytes().all(|b| b == b'-'))
        };
        if idx > 0
            && !prev2_is_rule
            && !lines[idx - 1].trim().is_empty()
            && (t.len() >= 3 && (t.bytes().all(|b| b == b'=') || t.bytes().all(|b| b == b'-')))
        {
            score += 2;
        }
        if is_unordered_task_line(ls) {
            task_hits += 1;
        } else if is_unordered_list_line(raw) {
            list_count += 1;
        } else if is_ordered_list_line(raw) {
            ordered_count += 1;
        }
        if let Some(after_gt) = ls.strip_prefix('>') {
            let after = after_gt.trim_start();
            if after.starts_with("[!NOTE]")
                || after.starts_with("[!TIP]")
                || after.starts_with("[!IMPORTANT]")
                || after.starts_with("[!WARNING]")
                || after.starts_with("[!CAUTION]")
            {
                alert_hits += 1;
            } else if after.chars().next().is_some_and(|c| !c.is_whitespace()) {
                quote_count += 1;
            }
        }
        if matches!(t, "---" | "***" | "___") && lines.len() > 1 {
            hr_count += 1;
        }
        if t.contains('|') {
            if is_table_separator(t) {
                table_sep_lines += 1;
            } else if t.matches('|').count() >= 2 {
                table_pipe_lines += 1;
            }
        }
    }

    if alert_hits > 0 || (table_pipe_lines > 0 && table_sep_lines > 0) || task_hits > 0 {
        score += 3;
    }
    if heading_count >= 2
        || subheading_count >= 1
        || (heading_count == 1 && !looks_like_shell_or_python_comment(&lines))
    {
        score += 2;
    }
    score += list_count.min(2);
    score += ordered_count.min(2);
    score += quote_count.min(2);
    if hr_count > 0 {
        score += 1;
    }
    if contains_markdown_image(sample) {
        score += 2;
    }
    if contains_markdown_link(sample) {
        score += 1;
    }
    if contains_delimited_pair(sample, "**") || contains_delimited_pair(sample, "~~") {
        score += 1;
    }
    if contains_inline_code(sample) {
        score += 1;
    }

    score >= 2
}

fn looks_like_shell_or_python_comment(lines: &[&str]) -> bool {
    let mut non_empty = lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty());
    let Some(first) = non_empty.next() else {
        return false;
    };
    if !first.starts_with("# ") {
        return false;
    }
    non_empty.any(|line| {
        line.starts_with("def ")
            || line.starts_with("import ")
            || line.starts_with("from ")
            || line.starts_with("export ")
            || line.starts_with("echo ")
            || line.starts_with("sudo ")
            || line.contains(" = ")
    })
}

fn count_atx_hashes(line: &str) -> Option<usize> {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &line[hashes..];
    (rest.starts_with(' ') && !rest.trim().is_empty()).then_some(hashes)
}

fn is_unordered_task_line(trimmed_start: &str) -> bool {
    let Some(rest) = trimmed_start
        .strip_prefix("- ")
        .or_else(|| trimmed_start.strip_prefix("* "))
        .or_else(|| trimmed_start.strip_prefix("+ "))
    else {
        return false;
    };
    let rest = rest.trim_start();
    (rest.starts_with("[ ] ") || rest.starts_with("[x] ") || rest.starts_with("[X] "))
        && rest.len() > 4
}

fn is_unordered_list_line(raw: &str) -> bool {
    let indent = raw.bytes().take_while(|&b| b == b' ').count();
    if indent > 3 {
        return false;
    }
    let trimmed = &raw[indent..];
    (trimmed.starts_with("- ") || trimmed.starts_with("* ") || trimmed.starts_with("+ "))
        && !trimmed[2..].trim().is_empty()
}

fn is_ordered_list_line(raw: &str) -> bool {
    let indent = raw.bytes().take_while(|&b| b == b' ').count();
    if indent > 3 {
        return false;
    }
    let trimmed = &raw[indent..];
    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && trimmed[digits..].starts_with(". ") && !trimmed[digits + 2..].trim().is_empty()
}

fn is_table_separator(line: &str) -> bool {
    let stripped = line.trim().trim_matches('|');
    if stripped.is_empty() {
        return false;
    }
    stripped.split('|').all(|cell| {
        let cell = cell.trim();
        let dashes = cell.trim_matches(':');
        !dashes.is_empty() && dashes.bytes().all(|b| b == b'-')
    })
}

fn contains_markdown_link(text: &str) -> bool {
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let after_open = &rest[open + 1..];
        if let Some(mid) = after_open.find("](") {
            let label = &after_open[..mid];
            let after_mid = &after_open[mid + 2..];
            if !label.is_empty()
                && !label.contains('\n')
                && after_mid
                    .find(')')
                    .is_some_and(|close| close > 0 && !after_mid[..close].contains('\n'))
            {
                return true;
            }
        }
        rest = after_open;
    }
    false
}

fn contains_markdown_image(text: &str) -> bool {
    let mut rest = text;
    while let Some(pos) = rest.find("![") {
        let after = &rest[pos + 2..];
        if let Some(mid) = after.find("](") {
            let after_mid = &after[mid + 2..];
            if after_mid
                .find(')')
                .is_some_and(|close| close > 0 && !after_mid[..close].contains('\n'))
            {
                return true;
            }
        }
        rest = after;
    }
    false
}

fn contains_delimited_pair(text: &str, delim: &str) -> bool {
    let Some(start) = text.find(delim) else {
        return false;
    };
    let after = &text[start + delim.len()..];
    after
        .find(delim)
        .is_some_and(|end| end > 0 && !after[..end].contains('\n'))
}

fn contains_inline_code(text: &str) -> bool {
    let Some(start) = text.find('`') else {
        return false;
    };
    let after = &text[start + 1..];
    after
        .find('`')
        .is_some_and(|end| end > 0 && !after[..end].contains('\n'))
}

struct CacheState {
    syntaxes: Option<Arc<SyntaxSet>>,
    expires_at: Instant,
    reaper_active: bool,
}

struct SyntaxCache {
    ttl: Duration,
    state: Mutex<CacheState>,
    wake: Condvar,
}

static SYNTAX_CACHE: LazyLock<SyntaxCache> =
    LazyLock::new(|| SyntaxCache::with_ttl(SYNTAX_IDLE_TTL));

static PARSED_SCOPES: LazyLock<[(Scope, Palette); 8]> =
    LazyLock::new(|| COLOR_SCOPES.map(|(name, palette)| (Scope::new(name).unwrap(), palette)));

impl SyntaxCache {
    fn with_ttl(ttl: Duration) -> Self {
        Self {
            ttl,
            state: Mutex::new(CacheState {
                syntaxes: None,
                expires_at: Instant::now(),
                reaper_active: false,
            }),
            wake: Condvar::new(),
        }
    }

    fn acquire(&'static self) -> Arc<SyntaxSet> {
        let mut state = self.state.lock().expect("语法缓存锁被污染");
        state.expires_at = Instant::now() + self.ttl;
        if let Some(cached) = &state.syntaxes {
            return Arc::clone(cached);
        }
        drop(state);

        let built = Arc::new(two_face::syntax::extra_newlines());
        let mut state = self.state.lock().expect("语法缓存锁被污染");
        state.expires_at = Instant::now() + self.ttl;
        let active = if let Some(cached) = &state.syntaxes {
            Arc::clone(cached)
        } else {
            state.syntaxes = Some(Arc::clone(&built));
            Arc::clone(&built)
        };
        if !state.reaper_active {
            state.reaper_active = true;
            if thread::Builder::new()
                .name("clippy-syntax-reaper".into())
                .spawn(move || self.run_reaper())
                .is_err()
            {
                state.reaper_active = false;
            }
        }
        active
    }

    fn run_reaper(&self) {
        let mut state = self.state.lock().expect("语法缓存锁被污染");
        loop {
            if state.syntaxes.is_none() {
                state.reaper_active = false;
                return;
            }
            let now = Instant::now();
            if now >= state.expires_at {
                // 释放锁后再销毁庞大的语法集合，避免阻塞预览线程。
                let released = state.syntaxes.take();
                state.reaper_active = false;
                drop(state);
                drop(released);
                return;
            }
            let wait = state.expires_at.saturating_duration_since(now);
            let (next_state, _) = self
                .wake
                .wait_timeout(state, wait)
                .expect("语法缓存条件变量等待失败");
            state = next_state;
        }
    }

    fn trim(&self) {
        let mut state = self.state.lock().expect("语法缓存锁被污染");
        let released = state.syntaxes.take();
        self.wake.notify_all();
        drop(state);
        drop(released);
    }

    #[cfg(test)]
    fn is_populated(&self) -> bool {
        self.state
            .lock()
            .expect("语法缓存锁被污染")
            .syntaxes
            .is_some()
    }
}

fn acquire_syntaxes() -> Arc<SyntaxSet> {
    SYNTAX_CACHE.acquire()
}

pub(super) fn trim_cache() {
    SYNTAX_CACHE.trim();
}

#[derive(Default)]
pub(super) struct Highlighter {
    syntaxes: Option<Arc<SyntaxSet>>,
}

impl Highlighter {
    pub(super) fn render(&mut self, source: &str, language: &str) -> Option<Code> {
        let first = source.trim_start().lines().next().unwrap_or_default();
        if (language.is_empty() && !first.starts_with("#!"))
            || source
                .split_inclusive('\n')
                .any(|line| line.len() > MAX_LINE_BYTES)
        {
            return plain(source);
        }
        self.color(source, first, language)
            .or_else(|| plain(source))
    }

    fn color(&mut self, source: &str, first: &str, language: &str) -> Option<Code> {
        let syntaxes = Arc::clone(self.syntaxes.get_or_insert_with(acquire_syntaxes));
        let syntax = if language.is_empty() {
            syntaxes.find_syntax_by_first_line(first)
        } else {
            find_syntax(&syntaxes, language)
        }?;
        let scopes = &*PARSED_SCOPES;
        let mut parser = ParseState::new(syntax);
        let mut stack = ScopeStack::new();
        let mut light = String::new();
        let mut dark = String::new();
        for line in source.split_inclusive('\n') {
            let mut start = 0;
            for (end, change) in parser.parse_line(line, &syntaxes).ok()? {
                if start < end {
                    push_span(&line[start..end], &stack, scopes, &mut light, &mut dark);
                }
                stack.apply(&change).ok()?;
                start = end;
            }
            if start < line.len() {
                push_span(&line[start..], &stack, scopes, &mut light, &mut dark);
            }
        }
        Some(Code {
            light: StyledText::from_markdown(&light).ok()?,
            dark: StyledText::from_markdown(&dark).ok()?,
        })
    }
}

fn find_syntax<'a>(
    syntaxes: &'a SyntaxSet,
    language: &str,
) -> Option<&'a two_face::re_exports::syntect::parsing::SyntaxReference> {
    let normalized = match language.trim().to_ascii_lowercase().as_str() {
        "csharp" | "c#" => "cs",
        "dockerfile" | "docker" => "Dockerfile",
        "golang" => "go",
        _ => language.trim(),
    };
    syntaxes
        .find_syntax_by_token(normalized)
        .or_else(|| syntaxes.find_syntax_by_extension(normalized))
        .or_else(|| syntaxes.find_syntax_by_name(normalized))
}

type Palette = [&'static str; 2];

const KEYWORD: Palette = ["#86206a", "#f4a9dd"];
const NAME: Palette = ["#2454a0", "#aebfff"];
const COLOR_SCOPES: [(&str, Palette); 8] = [
    ("comment", ["#596474", "#bcc9d9"]),
    ("string", ["#1f6744", "#a9e1bd"]),
    ("constant", ["#825017", "#f6d37b"]),
    ("keyword", KEYWORD),
    ("storage", KEYWORD),
    ("entity.name", NAME),
    ("support.type", NAME),
    ("support.function", NAME),
];

fn push_span(
    source: &str,
    stack: &ScopeStack,
    scopes: &[(Scope, Palette)],
    light: &mut String,
    dark: &mut String,
) {
    let palette = stack.as_slice().iter().rev().find_map(|active| {
        scopes
            .iter()
            .find_map(|(scope, palette)| scope.is_prefix_of(*active).then_some(*palette))
    });
    if let Some([light_color, dark_color]) = palette {
        write!(light, "<font color=\"{light_color}\">").unwrap();
        write!(dark, "<font color=\"{dark_color}\">").unwrap();
    }
    escape(source, light);
    escape(source, dark);
    if palette.is_some() {
        light.push_str("</font>");
        dark.push_str("</font>");
    }
}

pub(super) fn plain_styled(source: &str) -> Option<StyledText> {
    let mut markup = String::new();
    escape(source, &mut markup);
    StyledText::from_markdown(&markup).ok()
}

fn plain(source: &str) -> Option<Code> {
    let body = plain_styled(source)?;
    Some(Code {
        light: body.clone(),
        dark: body,
    })
}

fn escape(source: &str, output: &mut String) {
    // 用实体把代码交给 Slint，保留段首缩进和字面标记。
    for character in source.chars() {
        if character.is_ascii_punctuation() || character.is_ascii_whitespace() {
            write!(output, "&#{};", character as u8).unwrap();
        } else {
            output.push(character);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_known_syntaxes_and_skips_unknown_or_long_lines() {
        let mut highlighter = Highlighter::default();
        for (source, language) in [
            ("let count = 42; // 中\n", "rust"),
            ("const n: number = 42;\n", "typescript"),
            ("#!/usr/bin/env bash\necho \"hello\"\n", ""),
            ("SELECT id, name FROM users WHERE active = true;\n", "sql"),
            ("func main() {\n\tfmt.Println(\"hi\")\n}\n", "go"),
            ("[package]\nname = \"clippy\"\n", "toml"),
            ("FROM alpine:3.20\nRUN echo ok\n", "dockerfile"),
        ] {
            let code = highlighter.render(source, language).unwrap();
            assert_ne!(
                code.light, code.dark,
                "expected syntax highlight for {language}"
            );
        }
        let plain = highlighter.render("  <tag>`literal`\n", "unknown").unwrap();
        assert_eq!(plain.light, plain.dark);
        let long = highlighter
            .render(&"let n = 42;".repeat(MAX_LINE_BYTES / 4), "rust")
            .unwrap();
        assert_eq!(long.light, long.dark);
        assert!(plain_styled("  <tag>\t*literal*\n中文").is_some());
    }

    #[test]
    fn detects_markdown_without_fences_and_ignores_code_comments() {
        assert!(matches!(
            hint("## Changelog\n\n- Added **support**\n- Fixed bug"),
            Some(Hint::Markdown)
        ));
        assert!(matches!(
            hint("| Key | Value |\n| --- | --- |\n| a | 1 |"),
            Some(Hint::Markdown)
        ));
        assert!(matches!(
            hint("> [!TIP]\n> Useful note."),
            Some(Hint::Markdown)
        ));
        assert!(matches!(
            hint("# Setup script\nimport os\ndef run():\n    return 1\n"),
            Some(Hint::Language("python"))
        ));
        assert!(matches!(
            hint("SELECT id, title FROM clips ORDER BY created_at DESC;"),
            Some(Hint::Language("sql"))
        ));
        assert!(matches!(
            hint("[package]\nname = \"clippy-slint\"\nversion = \"2.0.0\"\n"),
            Some(Hint::Language("toml"))
        ));
        assert!(matches!(
            hint("service: clippy\nmode: release\n"),
            Some(Hint::Language("yaml"))
        ));
        assert!(hint("====\nClippy\n====").is_none());
        assert!(matches!(
            hint("import React from \"react\";\nexport default function App() {}"),
            Some(Hint::Language("javascript"))
        ));
        assert!(matches!(
            hint("import { ref } from \"vue\";\nconst count: number = 1;"),
            Some(Hint::Language("typescript"))
        ));
    }

    #[test]
    fn syntax_cache_reuses_and_expires_after_idle_ttl() {
        static TEST_CACHE: LazyLock<SyntaxCache> =
            LazyLock::new(|| SyntaxCache::with_ttl(Duration::from_millis(40)));
        TEST_CACHE.trim();
        assert!(!TEST_CACHE.is_populated());

        let first = TEST_CACHE.acquire();
        let second = TEST_CACHE.acquire();
        assert!(Arc::ptr_eq(&first, &second));
        assert!(TEST_CACHE.is_populated());
        drop(first);
        drop(second);

        thread::sleep(Duration::from_millis(120));
        assert!(!TEST_CACHE.is_populated());

        let third = TEST_CACHE.acquire();
        assert!(TEST_CACHE.is_populated());
        drop(third);
        TEST_CACHE.trim();
        assert!(!TEST_CACHE.is_populated());
    }

    #[test]
    fn every_detected_language_resolves_in_syntect() {
        let mut highlighter = Highlighter::default();
        for (sample, expected_lang) in [
            ("pub fn main() { println!(\"ok\"); }\n", "rust"),
            ("def greet(name):\n    return name\n", "python"),
            ("export interface User { id: string }\n", "typescript"),
            ("const fn_js = (x) => x + 1;\n", "javascript"),
            ("package main\nfunc main() {}\n", "go"),
            ("SELECT id FROM clips WHERE is_favorite = 1;\n", "sql"),
            (
                "#include <iostream>\nint main() { std::cout << 1; }\n",
                "cpp",
            ),
            (
                "fun greet(name: String) {\n    println(name)\n}\n",
                "kotlin",
            ),
            ("using System;\npublic class Demo {}\n", "cs"),
            (
                "package demo;\nimport java.util.List;\nclass A {}\n",
                "java",
            ),
            ("import SwiftUI\nstruct AppView: View {}\n", "swift"),
            ("local function test()\n    return 1\nend\n", "lua"),
            ("def run\n  puts 'hi'\nend\n", "ruby"),
            ("<?php\necho 'hi';\n", "php"),
            ("<!DOCTYPE html><html><body>Hi</body></html>", "html"),
            ("<?xml version=\"1.0\"?><root><item/></root>", "xml"),
            ("body {\n  color: red;\n  margin: 0;\n}\n", "css"),
            (
                "[package]\nname = \"clippy\"\nversion = \"2.0.0\"\n",
                "toml",
            ),
            ("name: clippy\nmode: release\n", "yaml"),
            ("FROM alpine:3.20\nRUN echo ok\n", "dockerfile"),
            (
                "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-a\n+b\n",
                "diff",
            ),
            ("export PATH=\"/usr/bin\"\necho ok\n", "bash"),
        ] {
            let detected = hint(sample);
            assert!(
                matches!(detected, Some(Hint::Language(lang)) if lang == expected_lang),
                "expected {expected_lang} for sample:\n{sample}"
            );
            let syntaxes = acquire_syntaxes();
            assert!(
                find_syntax(&syntaxes, expected_lang).is_some(),
                "two_face missing syntax for {expected_lang}"
            );
            assert!(highlighter.render(sample, expected_lang).is_some());
        }
    }
}
