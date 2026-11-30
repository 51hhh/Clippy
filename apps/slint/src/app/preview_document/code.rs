use slint::StyledText;
use std::fmt::Write;
use two_face::re_exports::syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxSet};

const MAX_LINE_BYTES: usize = 4 * 1024;

pub(super) const FONT: &str = if cfg!(target_os = "windows") {
    "Consolas"
} else if cfg!(target_os = "macos") {
    "Menlo"
} else {
    "DejaVu Sans Mono"
};

pub(super) struct Code {
    pub(super) light: StyledText,
    pub(super) dark: StyledText,
}

pub(super) enum Hint {
    Markdown,
    Shebang,
    Language(&'static str),
}

pub(super) fn hint(source: &str) -> Option<Hint> {
    let first = source.trim_start().lines().next()?.trim_end();
    if first.starts_with("#!") {
        return Some(Hint::Shebang);
    }
    if source.lines().any(|line| {
        let line = line.trim_start();
        line.starts_with("```") || line.starts_with("~~~")
    }) {
        return Some(Hint::Markdown);
    }
    if first.starts_with(['{', '[']) {
        return Some(Hint::Language("json"));
    }

    let declaration = first.strip_prefix("pub ").unwrap_or(first);
    let declaration = declaration.strip_prefix("async ").unwrap_or(declaration);
    if (declaration.starts_with("fn ") && declaration.contains('('))
        || (first.starts_with("use ") && first.contains("::") && first.ends_with(';'))
    {
        return Some(Hint::Language("rust"));
    }
    if (declaration.starts_with("def ") || declaration.starts_with("class "))
        && declaration.ends_with(':')
    {
        return Some(Hint::Language("python"));
    }
    let script = first.strip_prefix("export ").unwrap_or(first);
    if (script.starts_with("interface ") && script.contains('{'))
        || (script.starts_with("type ") && script.contains('='))
    {
        return Some(Hint::Language("typescript"));
    }
    if let Some((binding, _)) = script.split_once('=') {
        if script.starts_with("const ") || script.starts_with("var ") {
            return Some(Hint::Language(if binding.contains(':') {
                "typescript"
            } else {
                "javascript"
            }));
        }
    }
    (script.starts_with("function ") && script.contains('('))
        .then_some(Hint::Language("javascript"))
}

#[derive(Default)]
pub(super) struct Highlighter {
    syntaxes: Option<SyntaxSet>,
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
        let syntaxes = self
            .syntaxes
            .get_or_insert_with(two_face::syntax::extra_newlines);
        let syntax = if language.is_empty() {
            syntaxes.find_syntax_by_first_line(first)
        } else {
            syntaxes.find_syntax_by_token(language)
        }?;
        let scopes = COLOR_SCOPES.map(|(name, palette)| (Scope::new(name).unwrap(), palette));
        let mut parser = ParseState::new(syntax);
        let mut stack = ScopeStack::new();
        let mut light = String::new();
        let mut dark = String::new();
        for line in source.split_inclusive('\n') {
            let mut start = 0;
            for (end, change) in parser.parse_line(line, syntaxes).ok()? {
                if start < end {
                    push_span(&line[start..end], &stack, &scopes, &mut light, &mut dark);
                }
                stack.apply(&change).ok()?;
                start = end;
            }
            if start < line.len() {
                push_span(&line[start..], &stack, &scopes, &mut light, &mut dark);
            }
        }
        Some(Code {
            light: StyledText::from_markdown(&light).ok()?,
            dark: StyledText::from_markdown(&dark).ok()?,
        })
    }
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

fn plain(source: &str) -> Option<Code> {
    let mut markup = String::new();
    escape(source, &mut markup);
    let body = StyledText::from_markdown(&markup).ok()?;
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
        ] {
            let code = highlighter.render(source, language).unwrap();
            assert_ne!(code.light, code.dark);
        }
        let plain = highlighter.render("  <tag>`literal`\n", "unknown").unwrap();
        assert_eq!(plain.light, plain.dark);
        let long = highlighter
            .render(&"let n = 42;".repeat(MAX_LINE_BYTES / 4), "rust")
            .unwrap();
        assert_eq!(long.light, long.dark);
    }
}
