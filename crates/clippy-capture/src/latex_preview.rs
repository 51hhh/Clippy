use crate::render_v2::decompress_font_bytes;
use image::RgbaImage;
use resvg::tiny_skia;
use std::fmt::Write as _;
use std::sync::Arc;

const MATH_FONT_FAMILY: &str =
    "DejaVu Serif, Noto Sans Math, Cambria Math, STIX Two Math, STIXGeneral, Liberation Serif, Noto Serif, Segoe UI Symbol, Apple Symbols, Times New Roman, Georgia, Noto Sans CJK SC";
const TEXT_FONT_FAMILY: &str =
    "Noto Sans CJK SC, Segoe UI, PingFang SC, DejaVu Sans, Liberation Sans, Noto Serif, DejaVu Serif";
const FALLBACK_FONT_FAMILY: &str = "Noto Sans CJK SC";
const MAX_AST_DEPTH: usize = 64;
const MAX_TOKENS: usize = 16_384;
const MAX_GRID_ROWS: usize = 256;
const MAX_GRID_COLS: usize = 128;
const MAX_GRID_CELLS: usize = 4_096;
const INK_COLOR: &str = "#0f172a";
const PAPER_COLOR: &str = "#ffffff";

/// 缓存加载后的离线公式排版字体库，避免实时编辑时重复扫描系统字体与解压内嵌字体。
#[derive(Clone)]
pub struct LatexPreviewFontDb(Arc<resvg::usvg::fontdb::Database>);

impl LatexPreviewFontDb {
    pub fn load() -> Self {
        Self(latex_font_database())
    }
}

/// 实时 LaTeX 语法结构诊断结果（括号、`\left`/`\right` 与环境栈）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LatexSyntaxError {
    UnexpectedCloseBrace,
    UnclosedOpenBrace,
    UnmatchedRightDelim,
    MissingRightDelim,
    IncompleteBeginEnv,
    UnexpectedEndEnv(String),
    MismatchedEndEnv { expected: String, found: String },
    UnclosedBeginEnv(String),
}

/// 公开给上层 UI 展示的 LaTeX 语法校验结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatexDiagnostics {
    pub valid: bool,
    pub error: Option<LatexSyntaxError>,
    pub issue: Option<String>,
}

impl LatexSyntaxError {
    pub fn describe(&self) -> String {
        match self {
            Self::UnexpectedCloseBrace => "Unexpected '}'".to_string(),
            Self::UnclosedOpenBrace => "Unclosed '{'".to_string(),
            Self::UnmatchedRightDelim => r"Unmatched \right".to_string(),
            Self::MissingRightDelim => r"Missing \right".to_string(),
            Self::IncompleteBeginEnv => r"Incomplete \begin{...}".to_string(),
            Self::UnexpectedEndEnv(name) => format!(r"Unexpected \end{{{name}}}"),
            Self::MismatchedEndEnv { expected, found } => {
                format!(r"Expected \end{{{expected}}}, found \end{{{found}}}")
            }
            Self::UnclosedBeginEnv(name) => format!(r"Unclosed \begin{{{name}}}"),
        }
    }
}

/// 校验公式源码中的未转义花括号、`\left`/`\right` 及 `\begin{...}`/`\end{...}` 栈平衡。
pub fn inspect_latex_syntax(latex: &str) -> LatexDiagnostics {
    let stripped = strip_math_delimiters(latex);
    if stripped.is_empty() {
        return LatexDiagnostics {
            valid: true,
            error: None,
            issue: None,
        };
    }

    let tokens = tokenize(stripped);
    let mut brace_depth = 0usize;
    let mut lr_depth = 0usize;
    let mut env_stack: Vec<String> = Vec::new();
    let mut idx = 0usize;

    while idx < tokens.len() {
        match &tokens[idx] {
            Token::LBrace => {
                brace_depth += 1;
                idx += 1;
            }
            Token::RBrace => {
                if brace_depth == 0 {
                    return diag_error(LatexSyntaxError::UnexpectedCloseBrace);
                }
                brace_depth -= 1;
                idx += 1;
            }
            Token::Command(cmd) if cmd == "left" => {
                lr_depth += 1;
                idx += 1;
            }
            Token::Command(cmd) if cmd == "right" => {
                if lr_depth == 0 {
                    return diag_error(LatexSyntaxError::UnmatchedRightDelim);
                }
                lr_depth -= 1;
                idx += 1;
            }
            Token::Command(cmd) if cmd == "begin" => {
                idx += 1;
                let Some(env) = read_braced_env_name(&tokens, &mut idx) else {
                    return diag_error(LatexSyntaxError::IncompleteBeginEnv);
                };
                env_stack.push(env);
            }
            Token::Command(cmd) if cmd == "end" => {
                idx += 1;
                let Some(found) = read_braced_env_name(&tokens, &mut idx) else {
                    return diag_error(LatexSyntaxError::UnexpectedEndEnv("?".to_string()));
                };
                match env_stack.pop() {
                    None => return diag_error(LatexSyntaxError::UnexpectedEndEnv(found)),
                    Some(expected) if expected != found => {
                        return diag_error(LatexSyntaxError::MismatchedEndEnv { expected, found });
                    }
                    Some(_) => {}
                }
            }
            _ => idx += 1,
        }
    }

    if brace_depth > 0 {
        return diag_error(LatexSyntaxError::UnclosedOpenBrace);
    }
    if let Some(open_env) = env_stack.pop() {
        return diag_error(LatexSyntaxError::UnclosedBeginEnv(open_env));
    }
    if lr_depth > 0 {
        return diag_error(LatexSyntaxError::MissingRightDelim);
    }

    LatexDiagnostics {
        valid: true,
        error: None,
        issue: None,
    }
}

fn diag_error(error: LatexSyntaxError) -> LatexDiagnostics {
    let issue = Some(error.describe());
    LatexDiagnostics {
        valid: false,
        error: Some(error),
        issue,
    }
}

fn read_braced_env_name(tokens: &[Token], pos: &mut usize) -> Option<String> {
    while tokens.get(*pos) == Some(&Token::Space) {
        *pos += 1;
    }
    if tokens.get(*pos) != Some(&Token::LBrace) {
        return None;
    }
    *pos += 1;
    let mut name = String::new();
    while *pos < tokens.len() {
        match &tokens[*pos] {
            Token::RBrace => {
                *pos += 1;
                let trimmed = name.trim().to_string();
                return (!trimmed.is_empty()).then_some(trimmed);
            }
            Token::Char(ch) => name.push(*ch),
            Token::Command(c) => name.push_str(c),
            Token::Space => {}
            _ => return None,
        }
        *pos += 1;
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MathStyle {
    Roman,
    Bold,
    Italic,
    Blackboard,
    Calligraphic,
    Text,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MatrixAlign {
    Center,
    Left,
    Aligned,
}

#[derive(Debug, Clone, PartialEq)]
enum Node {
    Empty,
    Group(Vec<Node>),
    Text(String),
    Symbol(String),
    Space(f32),
    Frac {
        num: Box<Node>,
        den: Box<Node>,
    },
    Sqrt {
        index: Option<Box<Node>>,
        body: Box<Node>,
    },
    Script {
        base: Box<Node>,
        sup: Option<Box<Node>>,
        sub: Option<Box<Node>>,
    },
    Accent {
        mark: &'static str,
        body: Box<Node>,
        below: bool,
    },
    Stack {
        base: Box<Node>,
        over: Option<Box<Node>>,
        under: Option<Box<Node>>,
    },
    Delimited {
        left: &'static str,
        right: &'static str,
        body: Box<Node>,
    },
    ScaledDelim {
        delim: &'static str,
        scale: f32,
    },
    Styled {
        style: MathStyle,
        body: Box<Node>,
    },
    Matrix {
        left: &'static str,
        right: &'static str,
        col_aligns: Vec<ColAlign>,
        default_align: MatrixAlign,
        rows: Vec<Vec<Node>>,
    },
}

#[derive(Debug, Clone, Copy)]
struct LayoutCtx {
    font_px: f32,
    style: Option<MathStyle>,
}

impl LayoutCtx {
    fn scaled(self, factor: f32, min_px: f32) -> Self {
        Self {
            font_px: (self.font_px * factor).max(min_px),
            style: self.style,
        }
    }

    fn with_style(self, style: MathStyle) -> Self {
        Self {
            font_px: self.font_px,
            style: Some(style),
        }
    }
}

#[derive(Debug, Clone)]
struct BoxLayout {
    width: f32,
    ascent: f32,
    descent: f32,
    svg: String,
    limit_op: LimitPlacement,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LimitPlacement {
    Inline,
    CenteredBig,
    CenteredText,
}

/// 在纯离线 Rust 管线中将 LaTeX 公式编译为 SVG 并光栅化为白底高清 PNG（零 WebView/外部网络依赖）。
pub fn render_latex_preview_png(latex: &str, font_px: f32) -> Result<Vec<u8>, String> {
    let image = render_latex_preview_image(latex, font_px)?;
    crate::png_io::encode_png(image.as_raw(), image.width(), image.height())
        .map_err(|err| format!("公式 PNG 编码失败: {err}"))
}

/// 将 LaTeX 公式光栅化为白底 RGBA 预览图（用于 Slint 预览展示与一键复制/贴图）。
pub fn render_latex_preview_image(latex: &str, font_px: f32) -> Result<RgbaImage, String> {
    let fontdb = LatexPreviewFontDb::load();
    render_latex_preview_image_with_db(latex, font_px, &fontdb)
}

/// 复用已加载的 `LatexPreviewFontDb` 光栅化 LaTeX 公式，降低高频编辑时的重绘延迟。
pub fn render_latex_preview_image_with_db(
    latex: &str,
    font_px: f32,
    fontdb: &LatexPreviewFontDb,
) -> Result<RgbaImage, String> {
    let base_size = if font_px.is_finite() { font_px } else { 28.0 }.clamp(16.0, 64.0);
    let stripped = strip_math_delimiters(latex);
    let nodes = parse_latex(stripped);
    let ctx = LayoutCtx {
        font_px: base_size,
        style: None,
    };
    let body = layout_nodes(&nodes, ctx, 0);

    let pad_x = (base_size * 0.9).round().max(18.0);
    let pad_y = (base_size * 0.75).round().max(14.0);
    let total_h_raw = (body.ascent + body.descent).max(base_size * 1.2);
    let width = (body.width + pad_x * 2.0).ceil().clamp(160.0, 2600.0) as u32;
    let height = (total_h_raw + pad_y * 2.0).ceil().clamp(72.0, 1600.0) as u32;
    let baseline_y =
        pad_y + ((height as f32 - pad_y * 2.0) - (body.ascent + body.descent)) * 0.5 + body.ascent;
    let offset_x = ((width as f32) - body.width).max(pad_x * 2.0) * 0.5;

    let mut svg = String::with_capacity(body.svg.len() + 512);
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">"#
    );
    let _ = writeln!(
        svg,
        r#"<rect x="0" y="0" width="{width}" height="{height}" fill="{PAPER_COLOR}"/>"#
    );
    let _ = writeln!(
        svg,
        r#"<g transform="translate({offset_x:.2}, {baseline_y:.2})" fill="{INK_COLOR}">{}</g></svg>"#,
        body.svg
    );

    let options = resvg::usvg::Options {
        font_family: FALLBACK_FONT_FAMILY.to_string(),
        fontdb: Arc::clone(&fontdb.0),
        ..resvg::usvg::Options::default()
    };
    let tree = resvg::usvg::Tree::from_data(svg.as_bytes(), &options)
        .map_err(|err| format!("公式 SVG 解析失败: {err}"))?;
    let mut pixmap =
        tiny_skia::Pixmap::new(width, height).ok_or_else(|| "公式画布创建失败".to_string())?;
    resvg::render(
        &tree,
        tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );

    // resvg 输出为预乘 RGBA；反预乘保证 PNG 与常规 RGBA 图像通道一致。
    let mut raw = pixmap.take();
    for pixel in raw.as_chunks_mut::<4>().0 {
        let a = pixel[3];
        if a > 0 && a < 255 {
            pixel[0] =
                ((u16::from(pixel[0]) * 255 + u16::from(a) / 2) / u16::from(a)).min(255) as u8;
            pixel[1] =
                ((u16::from(pixel[1]) * 255 + u16::from(a) / 2) / u16::from(a)).min(255) as u8;
            pixel[2] =
                ((u16::from(pixel[2]) * 255 + u16::from(a) / 2) / u16::from(a)).min(255) as u8;
        }
    }
    RgbaImage::from_raw(width, height, raw).ok_or_else(|| "公式像素封装失败".to_string())
}

fn latex_font_database() -> Arc<resvg::usvg::fontdb::Database> {
    let mut database = resvg::usvg::fontdb::Database::new();
    database.load_system_fonts();
    database.load_font_source(resvg::usvg::fontdb::Source::Binary(Arc::new(
        decompress_font_bytes(),
    )));
    Arc::new(database)
}

fn strip_math_delimiters(input: &str) -> &str {
    let trimmed = input.trim();
    for (open, close) in [("$$", "$$"), ("\\[", "\\]"), ("\\(", "\\)"), ("$", "$")] {
        if trimmed.len() >= open.len() + close.len()
            && trimmed.starts_with(open)
            && trimmed.ends_with(close)
        {
            return trimmed[open.len()..trimmed.len() - close.len()].trim();
        }
    }
    trimmed
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Char(char),
    Command(String),
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Sup,
    Sub,
    Amp,
    NewLine,
    Space,
}

fn tokenize(input: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;
    while i < chars.len() && tokens.len() < MAX_TOKENS {
        match chars[i] {
            '{' => {
                tokens.push(Token::LBrace);
                i += 1;
            }
            '}' => {
                tokens.push(Token::RBrace);
                i += 1;
            }
            '[' => {
                tokens.push(Token::LBracket);
                i += 1;
            }
            ']' => {
                tokens.push(Token::RBracket);
                i += 1;
            }
            '^' => {
                tokens.push(Token::Sup);
                i += 1;
            }
            '_' => {
                tokens.push(Token::Sub);
                i += 1;
            }
            '&' => {
                tokens.push(Token::Amp);
                i += 1;
            }
            '\\' => {
                if i + 1 < chars.len() {
                    let next = chars[i + 1];
                    if next == '\\' {
                        tokens.push(Token::NewLine);
                        i += 2;
                    } else if next.is_ascii_alphabetic() {
                        let start = i + 1;
                        let mut end = start;
                        while end < chars.len() && chars[end].is_ascii_alphabetic() {
                            end += 1;
                        }
                        if chars.get(end) == Some(&'*')
                            && matches!(
                                chars[start..end].iter().collect::<String>().as_str(),
                                "align"
                                    | "gather"
                                    | "eqnarray"
                                    | "equation"
                                    | "operatorname"
                                    | "tag"
                                    | "hspace"
                                    | "vspace"
                            )
                        {
                            end += 1;
                        }
                        let cmd: String = chars[start..end].iter().collect();
                        tokens.push(Token::Command(cmd));
                        i = end;
                    } else {
                        let cmd = next.to_string();
                        tokens.push(Token::Command(cmd));
                        i += 2;
                    }
                } else {
                    i += 1;
                }
            }
            ch if ch.is_whitespace() => {
                if tokens.last() != Some(&Token::Space) {
                    tokens.push(Token::Space);
                }
                i += 1;
            }
            ch => {
                tokens.push(Token::Char(ch));
                i += 1;
            }
        }
    }
    tokens
}

fn parse_latex(input: &str) -> Vec<Node> {
    let tokens = tokenize(input);
    let mut pos = 0usize;
    let first = parse_sequence(&tokens, &mut pos, &[], 0);
    if !matches!(tokens.get(pos), Some(Token::Amp | Token::NewLine)) {
        return first;
    }

    let mut grid_pos = 0usize;
    let rows = parse_grid_rows(&tokens, &mut grid_pos, false, 0);
    if rows.len() <= 1 && rows.first().is_none_or(|r| r.len() <= 1) {
        return first;
    }
    let has_multi_cols = rows.iter().any(|r| r.len() > 1);
    vec![Node::Matrix {
        left: "",
        right: "",
        col_aligns: Vec::new(),
        default_align: if has_multi_cols {
            MatrixAlign::Aligned
        } else {
            MatrixAlign::Left
        },
        rows,
    }]
}

fn skip_optional_bracket_spacing(tokens: &[Token], pos: &mut usize) {
    while tokens.get(*pos) == Some(&Token::Space) {
        *pos += 1;
    }
    if tokens.get(*pos) != Some(&Token::LBracket) {
        return;
    }
    let mut end = *pos + 1;
    let mut text = String::new();
    while end < tokens.len() && end - *pos <= 16 {
        match &tokens[end] {
            Token::RBracket => {
                let lower = text.trim().to_ascii_lowercase();
                let is_length = ["pt", "ex", "em", "mm", "cm", "px", "in", "mu"]
                    .iter()
                    .any(|unit| lower.ends_with(unit));
                if is_length {
                    *pos = end + 1;
                }
                return;
            }
            Token::Char(c) if c.is_ascii_alphanumeric() || *c == '.' || *c == '-' => text.push(*c),
            Token::Space => {}
            _ => return,
        }
        end += 1;
    }
}

fn parse_sequence(tokens: &[Token], pos: &mut usize, stop_at: &[&str], depth: usize) -> Vec<Node> {
    if depth >= MAX_AST_DEPTH {
        skip_excess_nesting(tokens, pos);
        return Vec::new();
    }
    let mut out = Vec::new();
    while *pos < tokens.len() {
        match &tokens[*pos] {
            Token::RBrace | Token::Amp | Token::NewLine => break,
            Token::Command(cmd) if stop_at.contains(&cmd.as_str()) => break,
            Token::Space => {
                *pos += 1;
            }
            _ => {
                let before = *pos;
                if let Some(node) = parse_scripted_atom(tokens, pos, depth + 1) {
                    if !matches!(node, Node::Empty) {
                        out.push(node);
                    }
                }
                if *pos == before {
                    *pos += 1;
                }
            }
        }
    }
    out
}

fn skip_excess_nesting(tokens: &[Token], pos: &mut usize) {
    let mut brace_depth = 0usize;
    while *pos < tokens.len() {
        match &tokens[*pos] {
            Token::LBrace => {
                brace_depth += 1;
                *pos += 1;
            }
            Token::RBrace => {
                if brace_depth == 0 {
                    break;
                }
                brace_depth -= 1;
                *pos += 1;
            }
            Token::Amp | Token::NewLine if brace_depth == 0 => break,
            _ => *pos += 1,
        }
    }
}

fn parse_text_arg(tokens: &[Token], pos: &mut usize, depth: usize) -> Node {
    if depth >= MAX_AST_DEPTH {
        return Node::Empty;
    }
    while tokens.get(*pos) == Some(&Token::Space) {
        *pos += 1;
    }
    if tokens.get(*pos) != Some(&Token::LBrace) {
        return parse_atom(tokens, pos, depth + 1).unwrap_or(Node::Empty);
    }
    *pos += 1;
    let mut out = Vec::new();
    while *pos < tokens.len() {
        match &tokens[*pos] {
            Token::RBrace => {
                *pos += 1;
                break;
            }
            Token::Space => {
                *pos += 1;
                if !matches!(out.last(), Some(Node::Space(_))) {
                    out.push(Node::Space(0.28));
                }
            }
            _ => {
                if let Some(node) = parse_scripted_atom(tokens, pos, depth + 1) {
                    if !matches!(node, Node::Empty) {
                        out.push(node);
                    }
                } else {
                    *pos += 1;
                }
            }
        }
    }
    Node::Group(out)
}

fn parse_scripted_atom(tokens: &[Token], pos: &mut usize, depth: usize) -> Option<Node> {
    let base = parse_atom(tokens, pos, depth)?;
    if matches!(base, Node::Empty) {
        return Some(Node::Empty);
    }
    let mut sup: Option<Box<Node>> = None;
    let mut sub: Option<Box<Node>> = None;

    loop {
        while tokens.get(*pos) == Some(&Token::Space) {
            *pos += 1;
        }
        // 消费修饰脚本定位指令，保留上下标附着于前导算子。
        if matches!(
            tokens.get(*pos),
            Some(Token::Command(c)) if matches!(c.as_str(), "limits" | "nolimits")
        ) {
            *pos += 1;
            continue;
        }
        match tokens.get(*pos) {
            Some(Token::Sup) if sup.is_none() => {
                *pos += 1;
                if let Some(arg) = parse_arg(tokens, pos, depth + 1) {
                    sup = Some(Box::new(arg));
                }
            }
            Some(Token::Sub) if sub.is_none() => {
                *pos += 1;
                if let Some(arg) = parse_arg(tokens, pos, depth + 1) {
                    sub = Some(Box::new(arg));
                }
            }
            _ => break,
        }
    }

    if sup.is_some() || sub.is_some() {
        Some(Node::Script {
            base: Box::new(base),
            sup,
            sub,
        })
    } else {
        Some(base)
    }
}

fn parse_arg(tokens: &[Token], pos: &mut usize, depth: usize) -> Option<Node> {
    if depth >= MAX_AST_DEPTH {
        return Some(Node::Empty);
    }
    while tokens.get(*pos) == Some(&Token::Space) {
        *pos += 1;
    }
    if tokens.get(*pos) == Some(&Token::LBrace) {
        *pos += 1;
        let nodes = parse_sequence(tokens, pos, &[], depth + 1);
        if tokens.get(*pos) == Some(&Token::RBrace) {
            *pos += 1;
        }
        Some(Node::Group(nodes))
    } else {
        parse_atom(tokens, pos, depth + 1)
    }
}

fn parse_optional_bracket_arg(tokens: &[Token], pos: &mut usize, depth: usize) -> Option<Node> {
    if depth >= MAX_AST_DEPTH {
        return None;
    }
    while tokens.get(*pos) == Some(&Token::Space) {
        *pos += 1;
    }
    if tokens.get(*pos) != Some(&Token::LBracket) {
        return None;
    }
    *pos += 1;
    let mut inner = Vec::new();
    while *pos < tokens.len() && tokens[*pos] != Token::RBracket {
        if tokens[*pos] == Token::Space {
            *pos += 1;
            continue;
        }
        if let Some(node) = parse_scripted_atom(tokens, pos, depth + 1) {
            if !matches!(node, Node::Empty) {
                inner.push(node);
            }
        } else {
            *pos += 1;
        }
    }
    if tokens.get(*pos) == Some(&Token::RBracket) {
        *pos += 1;
    }
    Some(Node::Group(inner))
}

fn parse_atom(tokens: &[Token], pos: &mut usize, depth: usize) -> Option<Node> {
    if depth >= MAX_AST_DEPTH {
        skip_excess_nesting(tokens, pos);
        return Some(Node::Empty);
    }
    while tokens.get(*pos) == Some(&Token::Space) {
        *pos += 1;
    }
    let token = tokens.get(*pos)?.clone();
    match token {
        Token::LBrace => {
            *pos += 1;
            let nodes = parse_sequence(tokens, pos, &[], depth + 1);
            if tokens.get(*pos) == Some(&Token::RBrace) {
                *pos += 1;
            }
            Some(Node::Group(nodes))
        }
        Token::LBracket => {
            *pos += 1;
            Some(Node::Symbol("[".to_string()))
        }
        Token::RBracket => {
            *pos += 1;
            Some(Node::Symbol("]".to_string()))
        }
        Token::Char('\'') => {
            *pos += 1;
            Some(Node::Symbol("′".to_string()))
        }
        Token::Char(ch) => {
            *pos += 1;
            Some(Node::Text(ch.to_string()))
        }
        Token::Command(cmd) => {
            *pos += 1;
            parse_command(&cmd, tokens, pos, depth + 1)
        }
        Token::RBrace | Token::Amp | Token::NewLine | Token::Space => None,
        Token::Sup | Token::Sub => {
            *pos += 1;
            Some(Node::Empty)
        }
    }
}

fn parse_command(cmd: &str, tokens: &[Token], pos: &mut usize, depth: usize) -> Option<Node> {
    if depth >= MAX_AST_DEPTH {
        return Some(Node::Empty);
    }
    match cmd {
        "frac" | "dfrac" | "tfrac" | "cfrac" => {
            let num = parse_arg(tokens, pos, depth + 1).unwrap_or_else(|| Node::Group(Vec::new()));
            let den = parse_arg(tokens, pos, depth + 1).unwrap_or_else(|| Node::Group(Vec::new()));
            Some(Node::Frac {
                num: Box::new(num),
                den: Box::new(den),
            })
        }
        "binom" | "dbinom" | "tbinom" => {
            let num = parse_arg(tokens, pos, depth + 1).unwrap_or_else(|| Node::Group(Vec::new()));
            let den = parse_arg(tokens, pos, depth + 1).unwrap_or_else(|| Node::Group(Vec::new()));
            Some(Node::Delimited {
                left: "(",
                right: ")",
                body: Box::new(Node::Matrix {
                    left: "",
                    right: "",
                    col_aligns: Vec::new(),
                    default_align: MatrixAlign::Center,
                    rows: vec![vec![num], vec![den]],
                }),
            })
        }
        "sqrt" => {
            let index = parse_optional_bracket_arg(tokens, pos, depth + 1).map(Box::new);
            let body = parse_arg(tokens, pos, depth + 1).unwrap_or_else(|| Node::Group(Vec::new()));
            Some(Node::Sqrt {
                index,
                body: Box::new(body),
            })
        }
        "hat" | "widehat" => accent_node("^", false, tokens, pos, depth + 1),
        "bar" | "overline" => accent_node("—", false, tokens, pos, depth + 1),
        "vec" => accent_node("→", false, tokens, pos, depth + 1),
        "tilde" | "widetilde" => accent_node("~", false, tokens, pos, depth + 1),
        "dot" => accent_node("·", false, tokens, pos, depth + 1),
        "ddot" => accent_node("¨", false, tokens, pos, depth + 1),
        "check" => accent_node("ˇ", false, tokens, pos, depth + 1),
        "breve" => accent_node("˘", false, tokens, pos, depth + 1),
        "underline" => accent_node("—", true, tokens, pos, depth + 1),
        "overbrace" => accent_node("⏞", false, tokens, pos, depth + 1),
        "underbrace" => accent_node("⏟", true, tokens, pos, depth + 1),
        "overset" | "stackrel" => {
            let over = parse_arg(tokens, pos, depth + 1).unwrap_or(Node::Empty);
            let base = parse_arg(tokens, pos, depth + 1).unwrap_or(Node::Empty);
            Some(Node::Stack {
                base: Box::new(base),
                over: Some(Box::new(over)),
                under: None,
            })
        }
        "underset" => {
            let under = parse_arg(tokens, pos, depth + 1).unwrap_or(Node::Empty);
            let base = parse_arg(tokens, pos, depth + 1).unwrap_or(Node::Empty);
            Some(Node::Stack {
                base: Box::new(base),
                over: None,
                under: Some(Box::new(under)),
            })
        }
        "mathrm" | "operatorname" | "operatorname*" => Some(Node::Styled {
            style: MathStyle::Roman,
            body: Box::new(parse_arg(tokens, pos, depth + 1).unwrap_or(Node::Empty)),
        }),
        "mathbf" | "boldsymbol" | "bm" => Some(Node::Styled {
            style: MathStyle::Bold,
            body: Box::new(parse_arg(tokens, pos, depth + 1).unwrap_or(Node::Empty)),
        }),
        "mathit" => Some(Node::Styled {
            style: MathStyle::Italic,
            body: Box::new(parse_arg(tokens, pos, depth + 1).unwrap_or(Node::Empty)),
        }),
        "mathbb" => Some(Node::Styled {
            style: MathStyle::Blackboard,
            body: Box::new(parse_arg(tokens, pos, depth + 1).unwrap_or(Node::Empty)),
        }),
        "mathcal" | "mathscr" => Some(Node::Styled {
            style: MathStyle::Calligraphic,
            body: Box::new(parse_arg(tokens, pos, depth + 1).unwrap_or(Node::Empty)),
        }),
        "text" | "textrm" | "textbf" | "textsf" | "texttt" | "mbox" => Some(Node::Styled {
            style: MathStyle::Text,
            body: Box::new(parse_text_arg(tokens, pos, depth + 1)),
        }),
        "left" => {
            let left = read_delimiter(tokens, pos);
            let body = parse_sequence(tokens, pos, &["right"], depth + 1);
            if matches!(tokens.get(*pos), Some(Token::Command(c)) if c == "right") {
                *pos += 1;
            }
            let right = read_delimiter(tokens, pos);
            Some(Node::Delimited {
                left,
                right,
                body: Box::new(Node::Group(body)),
            })
        }
        "big" | "bigl" | "bigr" | "Big" | "Bigl" | "Bigr" | "bigg" | "biggl" | "biggr" | "Bigg"
        | "Biggl" | "Biggr" => {
            let delim = read_delimiter(tokens, pos);
            let scale = match cmd {
                "big" | "bigl" | "bigr" => 1.18,
                "Big" | "Bigl" | "Bigr" => 1.42,
                "bigg" | "biggl" | "biggr" => 1.70,
                _ => 2.0,
            };
            if delim.is_empty() {
                Some(Node::Empty)
            } else {
                Some(Node::ScaledDelim { delim, scale })
            }
        }
        "begin" => parse_begin_environment(tokens, pos, depth + 1),
        "tag" | "tag*" => {
            let label = parse_text_arg(tokens, pos, depth + 1);
            Some(Node::Group(vec![
                Node::Space(0.9),
                Node::Delimited {
                    left: "(",
                    right: ")",
                    body: Box::new(label),
                },
            ]))
        }
        "hspace" | "hspace*" | "vspace" | "vspace*" => {
            let _ = parse_arg(tokens, pos, depth + 1);
            Some(Node::Space(0.5))
        }
        "phantom" | "hphantom" | "vphantom" => {
            let _ = parse_arg(tokens, pos, depth + 1);
            Some(Node::Space(0.45))
        }
        "displaystyle" | "textstyle" | "scriptstyle" | "scriptscriptstyle" | "limits"
        | "nolimits" | "nonumber" | "notag" | "strut" | "relax" | "smallskip" | "medskip"
        | "bigskip" => Some(Node::Empty),
        "," => Some(Node::Space(0.20)),
        ";" | ":" => Some(Node::Space(0.28)),
        "quad" => Some(Node::Space(0.85)),
        "qquad" => Some(Node::Space(1.4)),
        "!" => Some(Node::Space(-0.10)),
        " " => Some(Node::Space(0.32)),
        other => Some(Node::Symbol(command_to_unicode(other))),
    }
}

fn accent_node(
    mark: &'static str,
    below: bool,
    tokens: &[Token],
    pos: &mut usize,
    depth: usize,
) -> Option<Node> {
    Some(Node::Accent {
        mark,
        body: Box::new(parse_arg(tokens, pos, depth).unwrap_or_else(|| Node::Group(Vec::new()))),
        below,
    })
}

fn parse_begin_environment(tokens: &[Token], pos: &mut usize, depth: usize) -> Option<Node> {
    if depth >= MAX_AST_DEPTH {
        return Some(Node::Empty);
    }
    let env_raw = read_braced_env_name(tokens, pos).unwrap_or_else(|| {
        parse_arg(tokens, pos, depth + 1)
            .map(|n| flatten_text(&n))
            .unwrap_or_default()
    });
    let env = env_raw.trim();

    let mut col_aligns = Vec::new();
    if env == "array" {
        if let Some(spec) = read_braced_env_name(tokens, pos) {
            for ch in spec.chars() {
                match ch {
                    'l' => col_aligns.push(ColAlign::Left),
                    'c' => col_aligns.push(ColAlign::Center),
                    'r' => col_aligns.push(ColAlign::Right),
                    _ => {}
                }
            }
        }
    }

    let (left, right, default_align) = match env {
        "pmatrix" => ("(", ")", MatrixAlign::Center),
        "bmatrix" => ("[", "]", MatrixAlign::Center),
        "Bmatrix" => ("{", "}", MatrixAlign::Center),
        "vmatrix" => ("|", "|", MatrixAlign::Center),
        "Vmatrix" => ("‖", "‖", MatrixAlign::Center),
        "cases" | "dcases" => ("{", "", MatrixAlign::Left),
        "rcases" => ("", "}", MatrixAlign::Left),
        "aligned" | "align" | "align*" | "eqnarray" | "eqnarray*" | "flalign" | "split" => {
            ("", "", MatrixAlign::Aligned)
        }
        _ => ("", "", MatrixAlign::Center),
    };

    let rows = parse_grid_rows(tokens, pos, true, depth + 1);

    Some(Node::Matrix {
        left,
        right,
        col_aligns,
        default_align,
        rows,
    })
}

fn parse_grid_rows(
    tokens: &[Token],
    pos: &mut usize,
    stop_at_end: bool,
    depth: usize,
) -> Vec<Vec<Node>> {
    if depth >= MAX_AST_DEPTH {
        return Vec::new();
    }
    let stop: &[&str] = if stop_at_end { &["end"] } else { &[] };
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut total_cells = 0usize;
    while *pos < tokens.len() {
        let iter_start = *pos;
        while tokens.get(*pos) == Some(&Token::Space) {
            *pos += 1;
        }
        if stop_at_end && matches!(tokens.get(*pos), Some(Token::Command(c)) if c == "end") {
            *pos += 1;
            let _ = read_braced_env_name(tokens, pos);
            break;
        }
        if rows.len() >= MAX_GRID_ROWS || total_cells >= MAX_GRID_CELLS {
            skip_remaining_grid(tokens, pos, stop_at_end);
            break;
        }
        let cell = parse_sequence(tokens, pos, stop, depth + 1);
        if row.len() < MAX_GRID_COLS {
            row.push(Node::Group(cell));
            total_cells += 1;
        }
        match tokens.get(*pos) {
            Some(Token::Amp) => {
                *pos += 1;
            }
            Some(Token::NewLine) => {
                *pos += 1;
                skip_optional_bracket_spacing(tokens, pos);
                rows.push(std::mem::take(&mut row));
            }
            Some(Token::Command(c)) if stop_at_end && c == "end" => {
                *pos += 1;
                let _ = read_braced_env_name(tokens, pos);
                if !is_trailing_empty_row(&row) {
                    rows.push(std::mem::take(&mut row));
                }
                break;
            }
            _ => {
                if *pos == iter_start {
                    *pos += 1;
                } else {
                    break;
                }
            }
        }
    }
    if !row.is_empty() && !is_trailing_empty_row(&row) && rows.len() < MAX_GRID_ROWS {
        rows.push(row);
    }
    rows
}

fn skip_remaining_grid(tokens: &[Token], pos: &mut usize, stop_at_end: bool) {
    let mut env_depth = 0usize;
    while *pos < tokens.len() {
        match tokens.get(*pos) {
            Some(Token::Command(c)) if stop_at_end && c == "begin" => {
                env_depth += 1;
                *pos += 1;
            }
            Some(Token::Command(c)) if stop_at_end && c == "end" => {
                *pos += 1;
                let _ = read_braced_env_name(tokens, pos);
                if env_depth == 0 {
                    break;
                }
                env_depth -= 1;
            }
            _ => *pos += 1,
        }
    }
}

fn is_trailing_empty_row(row: &[Node]) -> bool {
    row.len() == 1 && matches!(&row[0], Node::Group(nodes) if nodes.is_empty())
}

fn read_delimiter(tokens: &[Token], pos: &mut usize) -> &'static str {
    while tokens.get(*pos) == Some(&Token::Space) {
        *pos += 1;
    }
    let delim = match tokens.get(*pos) {
        Some(Token::Char('(')) => "(",
        Some(Token::Char(')')) => ")",
        Some(Token::Char('|')) => "|",
        Some(Token::Char('.')) => "",
        Some(Token::LBracket) => "[",
        Some(Token::RBracket) => "]",
        Some(Token::LBrace) => "{",
        Some(Token::RBrace) => "}",
        Some(Token::Command(c)) => match c.as_str() {
            "{" => "{",
            "}" => "}",
            "|" | "Vert" => "‖",
            "langle" => "⟨",
            "rangle" => "⟩",
            "lfloor" => "⌊",
            "rfloor" => "⌋",
            "lceil" => "⌈",
            "rceil" => "⌉",
            _ => "",
        },
        _ => return "",
    };
    *pos += 1;
    delim
}

fn flatten_text(node: &Node) -> String {
    match node {
        Node::Text(s) | Node::Symbol(s) => s.clone(),
        Node::Group(nodes) => nodes.iter().map(flatten_text).collect(),
        Node::Styled { body, .. } => flatten_text(body),
        Node::Space(_) => " ".to_string(),
        _ => String::new(),
    }
}

fn empty_box_layout(ctx: LayoutCtx) -> BoxLayout {
    BoxLayout {
        width: ctx.font_px * 0.16,
        ascent: ctx.font_px * 0.72,
        descent: ctx.font_px * 0.22,
        svg: String::new(),
        limit_op: LimitPlacement::Inline,
    }
}

fn layout_nodes(nodes: &[Node], ctx: LayoutCtx, depth: usize) -> BoxLayout {
    if nodes.is_empty() || depth >= MAX_AST_DEPTH {
        return empty_box_layout(ctx);
    }
    let mut x = 0.0f32;
    let mut ascent = ctx.font_px * 0.72;
    let mut descent = ctx.font_px * 0.22;
    let mut svg = String::new();
    let mut last_limit_op = LimitPlacement::Inline;
    let tight_run = matches!(
        ctx.style,
        Some(MathStyle::Roman | MathStyle::Text | MathStyle::Bold)
    );

    let mut prev_node: Option<&Node> = None;
    for node in nodes {
        if matches!(node, Node::Empty) {
            continue;
        }
        let b = layout_node(node, ctx, depth + 1);
        let gap = match prev_node {
            None => 0.0,
            Some(prev) => {
                if matches!(node, Node::Space(_)) || matches!(prev, Node::Space(_)) {
                    0.0
                } else if is_binary_rel(node) || is_binary_rel(prev) {
                    ctx.font_px * 0.22
                } else if tight_run && is_letter_or_digit(node) && is_letter_or_digit(prev) {
                    ctx.font_px * 0.01
                } else {
                    ctx.font_px * 0.05
                }
            }
        };
        x = (x + gap).max(0.0);
        if !b.svg.is_empty() {
            let _ = write!(svg, r#"<g transform="translate({x:.2}, 0)">{}</g>"#, b.svg);
        }
        x += b.width;
        ascent = ascent.max(b.ascent);
        descent = descent.max(b.descent);
        last_limit_op = b.limit_op;
        prev_node = Some(node);
    }

    BoxLayout {
        width: x.max(1.0),
        ascent,
        descent,
        svg,
        limit_op: if nodes.len() == 1 {
            last_limit_op
        } else {
            LimitPlacement::Inline
        },
    }
}

fn is_letter_or_digit(node: &Node) -> bool {
    matches!(node, Node::Text(s) | Node::Symbol(s) if s == "_" || s.chars().all(|c| c.is_alphanumeric()))
}

fn is_binary_rel(node: &Node) -> bool {
    matches!(
        node,
        Node::Text(s) | Node::Symbol(s) if matches!(
            s.as_str(),
            "=" | "+" | "-" | "−" | "±" | "∓" | "×" | "÷" | "·" | "≤" | "≥" | "≠" | "≈" | "→"
                | "←" | "↔" | "⇒" | "⇐" | "⇔" | "↦" | "∈" | "∉" | "<" | ">" | "∣" | "∥" | "‖"
                | "≅" | "≜" | "≐" | "≪" | "≫" | "≺" | "≻" | "⪯" | "⪰" | "≔" | "∼" | "≃" | "≡"
                | "∧" | "∨" | "⊕" | "⊗" | "⊙" | "∩" | "∪" | "⊂" | "⊆" | "⊃" | "⊇"
        )
    )
}

fn layout_node(node: &Node, ctx: LayoutCtx, depth: usize) -> BoxLayout {
    if depth >= MAX_AST_DEPTH {
        return empty_box_layout(ctx);
    }
    let font_px = ctx.font_px;
    match node {
        Node::Empty => BoxLayout {
            width: 0.0,
            ascent: 0.0,
            descent: 0.0,
            svg: String::new(),
            limit_op: LimitPlacement::Inline,
        },
        Node::Group(children) => layout_nodes(children, ctx, depth + 1),
        Node::Styled { style, body } => layout_node(body, ctx.with_style(*style), depth + 1),
        Node::Space(em) => BoxLayout {
            width: font_px * *em,
            ascent: font_px * 0.5,
            descent: font_px * 0.1,
            svg: String::new(),
            limit_op: LimitPlacement::Inline,
        },
        Node::Text(txt) => layout_styled_text(txt, font_px, true, ctx.style),
        Node::Symbol(sym) => layout_styled_text(sym, font_px, false, ctx.style),
        Node::ScaledDelim { delim, scale } => {
            let scaled_px = (font_px * *scale).max(font_px);
            let mut b = layout_glyph(delim, scaled_px, false, false, MATH_FONT_FAMILY);
            let y_shift = font_px * 0.14 * (*scale - 1.0);
            b.svg = format!(r#"<g transform="translate(0, {y_shift:.2})">{}</g>"#, b.svg);
            b.ascent = (b.ascent - y_shift).max(font_px * 0.8);
            b.descent = (b.descent + y_shift).max(font_px * 0.3);
            b
        }
        Node::Frac { num, den } => {
            let child_ctx = ctx.scaled(0.80, 11.0);
            let n = layout_node(num, child_ctx, depth + 1);
            let d = layout_node(den, child_ctx, depth + 1);
            let rule_y = -font_px * 0.28;
            let bar_w = n.width.max(d.width) + font_px * 0.34;
            let num_x = (bar_w - n.width) * 0.5;
            let num_y = rule_y - font_px * 0.16 - n.descent;
            let den_x = (bar_w - d.width) * 0.5;
            let den_y = rule_y + font_px * 0.16 + d.ascent;
            let stroke = (font_px * 0.06).max(1.2);
            let svg = format!(
                r#"<g transform="translate({num_x:.2}, {num_y:.2})">{}</g><line x1="0" y1="{rule_y:.2}" x2="{bar_w:.2}" y2="{rule_y:.2}" stroke="{INK_COLOR}" stroke-width="{stroke:.2}"/><g transform="translate({den_x:.2}, {den_y:.2})">{}</g>"#,
                n.svg, d.svg
            );
            BoxLayout {
                width: bar_w,
                ascent: (-num_y + n.ascent).max(font_px * 0.9),
                descent: (den_y + d.descent).max(font_px * 0.45),
                svg,
                limit_op: LimitPlacement::Inline,
            }
        }
        Node::Sqrt { index, body } => {
            let inner = layout_node(body, ctx, depth + 1);
            let idx_box = index
                .as_ref()
                .map(|n| layout_node(n, ctx.scaled(0.56, 9.0), depth + 1));
            let idx_pad = idx_box
                .as_ref()
                .map(|b| (b.width + 2.0).max(font_px * 0.35))
                .unwrap_or(0.0);
            let tick_w = font_px * 0.52 + idx_pad;
            let pad_top = font_px * 0.14;
            let top_y = -(inner.ascent + pad_top);
            let bot_y = inner.descent + font_px * 0.06;
            let total_w = tick_w + inner.width + font_px * 0.18;
            let stroke = (font_px * 0.06).max(1.25);
            let mid_y = (top_y + bot_y) * 0.48;
            let start_x = idx_pad.max(0.0);
            let v_x = start_x + font_px * 0.20;
            let valley_x = start_x + font_px * 0.34;
            let apex_x = tick_w - font_px * 0.04;
            let mut svg = format!(
                r#"<path d="M {start_x:.2} {mid_y:.2} L {v_x:.2} {mid_y:.2} L {valley_x:.2} {bot_y:.2} L {apex_x:.2} {top_y:.2} L {total_w:.2} {top_y:.2}" fill="none" stroke="{INK_COLOR}" stroke-width="{stroke:.2}" stroke-linejoin="round"/><g transform="translate({tick_w:.2}, 0)">{}</g>"#,
                inner.svg
            );
            let mut extra_ascent = inner.ascent + pad_top + stroke;
            if let Some(ib) = idx_box {
                let ix = (idx_pad - ib.width + font_px * 0.14).max(0.0);
                let iy = mid_y - ib.descent - font_px * 0.12;
                let _ = write!(
                    svg,
                    r#"<g transform="translate({ix:.2}, {iy:.2})">{}</g>"#,
                    ib.svg
                );
                extra_ascent = extra_ascent.max(-iy + ib.ascent);
            }
            BoxLayout {
                width: total_w,
                ascent: extra_ascent,
                descent: bot_y + stroke,
                svg,
                limit_op: LimitPlacement::Inline,
            }
        }
        Node::Script { base, sup, sub } => {
            let b = layout_node(base, ctx, depth + 1);
            let sc_ctx = ctx.scaled(0.68, 10.0);
            let sup_b = sup.as_ref().map(|n| layout_node(n, sc_ctx, depth + 1));
            let sub_b = sub.as_ref().map(|n| layout_node(n, sc_ctx, depth + 1));

            if b.limit_op != LimitPlacement::Inline {
                let max_w = b
                    .width
                    .max(sup_b.as_ref().map_or(0.0, |s| s.width))
                    .max(sub_b.as_ref().map_or(0.0, |s| s.width));
                let bx = (max_w - b.width) * 0.5;
                let mut svg = format!(r#"<g transform="translate({bx:.2}, 0)">{}</g>"#, b.svg);
                let mut asc = b.ascent;
                let mut desc = b.descent;
                if let Some(sb) = sup_b {
                    let sx = (max_w - sb.width) * 0.5;
                    let sy = -(b.ascent + font_px * 0.10 + sb.descent);
                    let _ = write!(
                        svg,
                        r#"<g transform="translate({sx:.2}, {sy:.2})">{}</g>"#,
                        sb.svg
                    );
                    asc = asc.max(-sy + sb.ascent);
                }
                if let Some(sb) = sub_b {
                    let sx = (max_w - sb.width) * 0.5;
                    let sy = b.descent + font_px * 0.10 + sb.ascent;
                    let _ = write!(
                        svg,
                        r#"<g transform="translate({sx:.2}, {sy:.2})">{}</g>"#,
                        sb.svg
                    );
                    desc = desc.max(sy + sb.descent);
                }
                return BoxLayout {
                    width: max_w,
                    ascent: asc,
                    descent: desc,
                    svg,
                    limit_op: LimitPlacement::Inline,
                };
            }

            let mut svg = b.svg.clone();
            let mut max_right = b.width;
            let mut asc = b.ascent;
            let mut desc = b.descent;
            let sx = b.width + font_px * 0.04;
            if let Some(sb) = sup_b {
                let sy = -(b.ascent * 0.52 + sb.descent * 0.35).max(font_px * 0.38);
                let _ = write!(
                    svg,
                    r#"<g transform="translate({sx:.2}, {sy:.2})">{}</g>"#,
                    sb.svg
                );
                max_right = max_right.max(sx + sb.width);
                asc = asc.max(-sy + sb.ascent);
            }
            if let Some(sb) = sub_b {
                let sy = (b.descent * 0.45 + font_px * 0.22 + sb.ascent * 0.15).max(font_px * 0.24);
                let _ = write!(
                    svg,
                    r#"<g transform="translate({sx:.2}, {sy:.2})">{}</g>"#,
                    sb.svg
                );
                max_right = max_right.max(sx + sb.width);
                desc = desc.max(sy + sb.descent);
            }
            BoxLayout {
                width: max_right,
                ascent: asc,
                descent: desc,
                svg,
                limit_op: LimitPlacement::Inline,
            }
        }
        Node::Accent { mark, body, below } => {
            let b = layout_node(body, ctx, depth + 1);
            if *mark == "—" {
                let bar_w = b.width.max(font_px * 0.45);
                let stroke = (font_px * 0.065).max(1.2);
                let (line_y, asc, desc) = if *below {
                    let y = b.descent + font_px * 0.16;
                    (y, b.ascent, y + stroke * 1.5)
                } else {
                    let y = -(b.ascent + font_px * 0.14);
                    (
                        y,
                        (-y + stroke * 1.5).max(b.ascent + font_px * 0.22),
                        b.descent,
                    )
                };
                let svg = format!(
                    r#"{}<line x1="0" y1="{line_y:.2}" x2="{bar_w:.2}" y2="{line_y:.2}" stroke="{INK_COLOR}" stroke-width="{stroke:.2}" stroke-linecap="round"/>"#,
                    b.svg
                );
                return BoxLayout {
                    width: bar_w,
                    ascent: asc,
                    descent: desc,
                    svg,
                    limit_op: LimitPlacement::Inline,
                };
            }
            let m = layout_glyph(
                mark,
                (font_px * 0.72).max(11.0),
                false,
                false,
                MATH_FONT_FAMILY,
            );
            let w = b.width.max(m.width);
            let bx = (w - b.width) * 0.5;
            let mx = (w - m.width) * 0.5;
            let (my, asc, desc) = if *below {
                let y = b.descent + font_px * 0.22;
                (y, b.ascent, y + m.descent)
            } else {
                let y = -(b.ascent + font_px * 0.06);
                (y, (-y + m.ascent).max(b.ascent + font_px * 0.24), b.descent)
            };
            let svg = format!(
                r#"<g transform="translate({bx:.2}, 0)">{}</g><g transform="translate({mx:.2}, {my:.2})">{}</g>"#,
                b.svg, m.svg
            );
            BoxLayout {
                width: w,
                ascent: asc,
                descent: desc,
                svg,
                limit_op: LimitPlacement::Inline,
            }
        }
        Node::Stack { base, over, under } => {
            let b = layout_node(base, ctx, depth + 1);
            let sub_ctx = ctx.scaled(0.66, 10.0);
            let o = over.as_ref().map(|n| layout_node(n, sub_ctx, depth + 1));
            let u = under.as_ref().map(|n| layout_node(n, sub_ctx, depth + 1));
            let max_w = b
                .width
                .max(o.as_ref().map_or(0.0, |x| x.width))
                .max(u.as_ref().map_or(0.0, |x| x.width));
            let bx = (max_w - b.width) * 0.5;
            let mut svg = format!(r#"<g transform="translate({bx:.2}, 0)">{}</g>"#, b.svg);
            let mut asc = b.ascent;
            let mut desc = b.descent;
            if let Some(ob) = o {
                let ox = (max_w - ob.width) * 0.5;
                let oy = -(b.ascent + font_px * 0.14 + ob.descent);
                let _ = write!(
                    svg,
                    r#"<g transform="translate({ox:.2}, {oy:.2})">{}</g>"#,
                    ob.svg
                );
                asc = asc.max(-oy + ob.ascent);
            }
            if let Some(ub) = u {
                let ux = (max_w - ub.width) * 0.5;
                let uy = b.descent + font_px * 0.14 + ub.ascent;
                let _ = write!(
                    svg,
                    r#"<g transform="translate({ux:.2}, {uy:.2})">{}</g>"#,
                    ub.svg
                );
                desc = desc.max(uy + ub.descent);
            }
            BoxLayout {
                width: max_w,
                ascent: asc,
                descent: desc,
                svg,
                limit_op: LimitPlacement::Inline,
            }
        }
        Node::Delimited { left, right, body } => {
            let inner = layout_node(body, ctx, depth + 1);
            let target_h = (inner.ascent + inner.descent).max(font_px);
            let delim_size = (target_h * 1.05).max(font_px);
            let lb = (!left.is_empty())
                .then(|| layout_glyph(left, delim_size, false, false, MATH_FONT_FAMILY));
            let rb = (!right.is_empty())
                .then(|| layout_glyph(right, delim_size, false, false, MATH_FONT_FAMILY));
            let lw = lb.as_ref().map_or(0.0, |b| b.width + font_px * 0.06);
            let rw = rb.as_ref().map_or(0.0, |b| b.width + font_px * 0.06);
            let center_shift = (inner.descent - inner.ascent) * 0.5;
            let mut svg = String::new();
            let mut asc = inner.ascent;
            let mut desc = inner.descent;
            if let Some(l) = lb {
                let ly = center_shift + (l.ascent - l.descent) * 0.48;
                let _ = write!(svg, r#"<g transform="translate(0, {ly:.2})">{}</g>"#, l.svg);
                asc = asc.max(-ly + l.ascent);
                desc = desc.max(ly + l.descent);
            }
            let _ = write!(
                svg,
                r#"<g transform="translate({lw:.2}, 0)">{}</g>"#,
                inner.svg
            );
            if let Some(r) = rb {
                let rx = lw + inner.width + font_px * 0.06;
                let ry = center_shift + (r.ascent - r.descent) * 0.48;
                let _ = write!(
                    svg,
                    r#"<g transform="translate({rx:.2}, {ry:.2})">{}</g>"#,
                    r.svg
                );
                asc = asc.max(-ry + r.ascent);
                desc = desc.max(ry + r.descent);
            }
            BoxLayout {
                width: lw + inner.width + rw,
                ascent: asc,
                descent: desc,
                svg,
                limit_op: LimitPlacement::Inline,
            }
        }
        Node::Matrix {
            left,
            right,
            col_aligns,
            default_align,
            rows,
        } => layout_matrix(
            left,
            right,
            col_aligns,
            *default_align,
            rows,
            ctx,
            depth + 1,
        ),
    }
}

fn layout_matrix(
    left: &str,
    right: &str,
    col_aligns: &[ColAlign],
    default_align: MatrixAlign,
    rows: &[Vec<Node>],
    ctx: LayoutCtx,
    depth: usize,
) -> BoxLayout {
    if depth >= MAX_AST_DEPTH {
        return empty_box_layout(ctx);
    }
    let font_px = ctx.font_px;
    let cell_scale = match default_align {
        MatrixAlign::Aligned | MatrixAlign::Left => 0.96,
        MatrixAlign::Center => 0.88,
    };
    let cell_ctx = ctx.scaled(cell_scale, 12.0);
    let cols = rows.iter().map(|r| r.len()).max().unwrap_or(1).max(1);
    let mut laid = Vec::with_capacity(rows.len());
    let mut col_w = vec![0.0f32; cols];
    for row in rows {
        let mut lrow = Vec::with_capacity(row.len());
        for (c, cell) in row.iter().enumerate() {
            let b = layout_node(cell, cell_ctx, depth + 1);
            col_w[c] = col_w[c].max(b.width);
            lrow.push(b);
        }
        laid.push(lrow);
    }

    let col_gap = match default_align {
        MatrixAlign::Aligned => font_px * 0.24,
        MatrixAlign::Left => font_px * 0.55,
        MatrixAlign::Center => font_px * 0.65,
    };
    let row_gap = font_px * 0.40;
    let mut total_h = 0.0f32;
    let row_heights: Vec<(f32, f32)> = laid
        .iter()
        .map(|r| {
            let a = r.iter().map(|c| c.ascent).fold(font_px * 0.65, f32::max);
            let d = r.iter().map(|c| c.descent).fold(font_px * 0.20, f32::max);
            (a, d)
        })
        .collect();
    for (idx, &(a, d)) in row_heights.iter().enumerate() {
        total_h += a + d;
        if idx + 1 < row_heights.len() {
            total_h += row_gap;
        }
    }

    let inner_w: f32 = col_w.iter().sum::<f32>() + col_gap * (cols.saturating_sub(1) as f32);
    let mut inner_svg = String::new();
    let mut y_cursor = -total_h * 0.5;
    for (r_idx, row) in laid.iter().enumerate() {
        let (ra, rd) = row_heights[r_idx];
        let baseline = y_cursor + ra;
        let mut x_cursor = 0.0f32;
        for (c_idx, cell) in row.iter().enumerate() {
            let align = if !col_aligns.is_empty() {
                col_aligns[c_idx % col_aligns.len()]
            } else {
                match default_align {
                    MatrixAlign::Left => ColAlign::Left,
                    MatrixAlign::Center => ColAlign::Center,
                    MatrixAlign::Aligned => {
                        if c_idx % 2 == 0 {
                            ColAlign::Right
                        } else {
                            ColAlign::Left
                        }
                    }
                }
            };
            let cx = match align {
                ColAlign::Left => x_cursor,
                ColAlign::Center => x_cursor + (col_w[c_idx] - cell.width) * 0.5,
                ColAlign::Right => x_cursor + (col_w[c_idx] - cell.width),
            };
            let _ = write!(
                inner_svg,
                r#"<g transform="translate({cx:.2}, {baseline:.2})">{}</g>"#,
                cell.svg
            );
            x_cursor += col_w[c_idx] + col_gap;
        }
        y_cursor += ra + rd + row_gap;
    }

    let body_box = BoxLayout {
        width: inner_w.max(font_px * 0.4),
        ascent: (total_h * 0.5 + font_px * 0.25).max(font_px * 0.8),
        descent: (total_h * 0.5 - font_px * 0.25).max(font_px * 0.3),
        svg: inner_svg,
        limit_op: LimitPlacement::Inline,
    };
    if left.is_empty() && right.is_empty() {
        return body_box;
    }

    let delim_h = (total_h * 1.08).max(font_px);
    let lb =
        (!left.is_empty()).then(|| layout_glyph(left, delim_h, false, false, MATH_FONT_FAMILY));
    let rb =
        (!right.is_empty()).then(|| layout_glyph(right, delim_h, false, false, MATH_FONT_FAMILY));
    let lw = lb.as_ref().map_or(0.0, |b| b.width + font_px * 0.08);
    let rw = rb.as_ref().map_or(0.0, |b| b.width + font_px * 0.08);
    let mut svg = String::new();
    if let Some(l) = &lb {
        let ly = (l.ascent - l.descent) * 0.42 - font_px * 0.25;
        let _ = write!(svg, r#"<g transform="translate(0, {ly:.2})">{}</g>"#, l.svg);
    }
    let _ = write!(
        svg,
        r#"<g transform="translate({lw:.2}, 0)">{}</g>"#,
        body_box.svg
    );
    if let Some(r) = &rb {
        let rx = lw + body_box.width + font_px * 0.08;
        let ry = (r.ascent - r.descent) * 0.42 - font_px * 0.25;
        let _ = write!(
            svg,
            r#"<g transform="translate({rx:.2}, {ry:.2})">{}</g>"#,
            r.svg
        );
    }
    BoxLayout {
        width: lw + body_box.width + rw,
        ascent: body_box.ascent.max(delim_h * 0.65),
        descent: body_box.descent.max(delim_h * 0.38),
        svg,
        limit_op: LimitPlacement::Inline,
    }
}

fn layout_styled_text(
    text: &str,
    font_px: f32,
    default_var_italic: bool,
    style: Option<MathStyle>,
) -> BoxLayout {
    match style {
        Some(MathStyle::Bold) => layout_glyph(text, font_px, false, true, MATH_FONT_FAMILY),
        Some(MathStyle::Roman) => layout_glyph(text, font_px, false, false, MATH_FONT_FAMILY),
        Some(MathStyle::Italic) => layout_glyph(text, font_px, true, false, MATH_FONT_FAMILY),
        Some(MathStyle::Text) => layout_glyph(text, font_px, false, false, TEXT_FONT_FAMILY),
        Some(MathStyle::Blackboard) => {
            let mapped = to_blackboard_bold(text);
            layout_glyph(&mapped, font_px, false, false, MATH_FONT_FAMILY)
        }
        Some(MathStyle::Calligraphic) => {
            let mapped = to_calligraphic(text);
            layout_glyph(&mapped, font_px, true, false, MATH_FONT_FAMILY)
        }
        None => {
            let italic = default_var_italic && is_italic_var(text);
            layout_glyph(text, font_px, italic, false, MATH_FONT_FAMILY)
        }
    }
}

fn layout_glyph(
    text: &str,
    font_px: f32,
    italic: bool,
    bold: bool,
    font_family: &str,
) -> BoxLayout {
    let is_centered_big = matches!(text, "∑" | "∏" | "⋃" | "⋂" | "∐" | "⨁" | "⨂");
    let is_tall_integral = matches!(text, "∫" | "∬" | "∭" | "∮");
    let is_centered_text = matches!(
        text,
        "lim"
            | "limsup"
            | "liminf"
            | "max"
            | "min"
            | "sup"
            | "inf"
            | "arg max"
            | "arg min"
            | "det"
            | "Pr"
    );

    let effective = if is_centered_big || is_tall_integral {
        font_px * 1.48
    } else {
        font_px
    };
    let w = estimate_text_width(text, effective, bold);
    let style_attr = if italic {
        r#" font-style="italic""#
    } else {
        ""
    };
    let weight_attr = if bold { r#" font-weight="700""# } else { "" };
    let escaped = xml_escape(text);
    let svg = format!(
        r#"<text x="0" y="0" font-family="{font_family}" font-size="{effective:.2}"{style_attr}{weight_attr} fill="{INK_COLOR}">{escaped}</text>"#
    );
    let limit_op = if is_centered_big {
        LimitPlacement::CenteredBig
    } else if is_centered_text {
        LimitPlacement::CenteredText
    } else {
        LimitPlacement::Inline
    };
    BoxLayout {
        width: w,
        ascent: effective * 0.78,
        descent: effective * 0.24,
        svg,
        limit_op,
    }
}

fn to_blackboard_bold(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            'C' => 'ℂ',
            'H' => 'ℍ',
            'N' => 'ℕ',
            'P' => 'ℙ',
            'Q' => 'ℚ',
            'R' => 'ℝ',
            'Z' => 'ℤ',
            'E' => '𝔼',
            'A' => '𝔸',
            'B' => '𝔹',
            'D' => '𝔻',
            'F' => '𝔽',
            'G' => '𝔾',
            'I' => '𝕀',
            'J' => '𝕁',
            'K' => '𝕂',
            'L' => '𝕃',
            'M' => '𝕄',
            'O' => '𝕆',
            'S' => '𝕊',
            'T' => '𝕋',
            'U' => '𝕌',
            'V' => '𝕍',
            'W' => '𝕎',
            'X' => '𝕏',
            'Y' => '𝕐',
            other => other,
        })
        .collect()
}

fn to_calligraphic(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            'B' => 'ℬ',
            'E' => 'ℰ',
            'F' => 'ℱ',
            'H' => 'ℋ',
            'I' => 'ℐ',
            'L' => 'ℒ',
            'M' => 'ℳ',
            'R' => 'ℛ',
            other => other,
        })
        .collect()
}

fn is_italic_var(text: &str) -> bool {
    text.chars().count() == 1 && text.chars().all(|c| c.is_ascii_alphabetic())
}

fn estimate_text_width(text: &str, font_px: f32, bold: bool) -> f32 {
    let mut sum = 0.0f32;
    for ch in text.chars() {
        let ratio = match ch {
            'i' | 'l' | '1' | '.' | ',' | '|' | '∣' | ':' | ';' | '\'' | '!' | '′' => 0.34,
            '(' | ')' | '[' | ']' | '{' | '}' | '-' | '/' | '‖' => 0.42,
            '=' | '+' | '−' | '±' | '∓' | '×' | '÷' | '≤' | '≥' | '≠' | '≈' | '≡' | '∼' => {
                0.78
            }
            'm' | 'w' | 'M' | 'W' | '∑' | '∏' | '∀' | '∃' | '∬' | '∭' | '∮' | '∇' => {
                0.88
            }
            _ if ch.is_ascii() => 0.56,
            _ => 0.92,
        };
        sum += font_px * ratio * if bold { 1.08 } else { 1.0 };
    }
    sum.max(font_px * 0.24)
}

fn xml_escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

fn command_to_unicode(cmd: &str) -> String {
    match cmd {
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" | "varepsilon" => "ε",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" | "vartheta" => "θ",
        "iota" => "ι",
        "kappa" => "κ",
        "lambda" => "λ",
        "mu" => "μ",
        "nu" => "ν",
        "xi" => "ξ",
        "pi" | "varpi" => "π",
        "rho" | "varrho" => "ρ",
        "sigma" | "varsigma" => "σ",
        "tau" => "τ",
        "upsilon" => "υ",
        "phi" | "varphi" => "φ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        "Gamma" => "Γ",
        "Delta" => "Δ",
        "Theta" => "Θ",
        "Lambda" => "Λ",
        "Xi" => "Ξ",
        "Pi" => "Π",
        "Sigma" => "Σ",
        "Upsilon" => "Υ",
        "Phi" => "Φ",
        "Psi" => "Ψ",
        "Omega" => "Ω",
        "sum" => "∑",
        "prod" => "∏",
        "coprod" => "∐",
        "int" => "∫",
        "iint" => "∬",
        "iiint" => "∭",
        "oint" => "∮",
        "bigcup" => "⋃",
        "bigcap" => "⋂",
        "bigoplus" => "⨁",
        "bigotimes" => "⨂",
        "lim" => "lim",
        "limsup" => "limsup",
        "liminf" => "liminf",
        "log" => "log",
        "ln" => "ln",
        "exp" => "exp",
        "sin" => "sin",
        "cos" => "cos",
        "tan" => "tan",
        "sec" => "sec",
        "csc" => "csc",
        "cot" => "cot",
        "sinh" => "sinh",
        "cosh" => "cosh",
        "tanh" => "tanh",
        "arcsin" => "arcsin",
        "arccos" => "arccos",
        "arctan" => "arctan",
        "max" => "max",
        "min" => "min",
        "sup" => "sup",
        "inf" => "inf",
        "argmax" => "arg max",
        "argmin" => "arg min",
        "det" => "det",
        "dim" => "dim",
        "ker" => "ker",
        "Pr" => "Pr",
        "deg" => "deg",
        "gcd" => "gcd",
        "bmod" => "mod",
        "partial" => "∂",
        "nabla" => "∇",
        "infty" => "∞",
        "ell" => "ℓ",
        "hbar" => "ℏ",
        "top" => "⊤",
        "bot" | "perp" => "⊥",
        "angle" => "∠",
        "triangle" => "△",
        "prime" => "′",
        "Re" => "ℜ",
        "Im" => "ℑ",
        "aleph" => "ℵ",
        "therefore" => "∴",
        "because" => "∵",
        "pm" => "±",
        "mp" => "∓",
        "times" => "×",
        "div" => "÷",
        "cdot" => "·",
        "circ" => "∘",
        "oplus" => "⊕",
        "otimes" => "⊗",
        "odot" => "⊙",
        "ominus" => "⊖",
        "dagger" => "†",
        "ddagger" => "‡",
        "ast" => "∗",
        "star" => "⋆",
        "bullet" => "•",
        "mid" => "∣",
        "nmid" => "∤",
        "parallel" => "∥",
        "Vert" | "|" => "‖",
        "leq" | "le" => "≤",
        "geq" | "ge" => "≥",
        "neq" | "ne" => "≠",
        "approx" => "≈",
        "equiv" => "≡",
        "sim" => "∼",
        "simeq" => "≃",
        "cong" => "≅",
        "triangleq" => "≜",
        "doteq" => "≐",
        "coloneqq" => "≔",
        "ll" => "≪",
        "gg" => "≫",
        "prec" => "≺",
        "succ" => "≻",
        "preceq" => "⪯",
        "succeq" => "⪰",
        "propto" => "∝",
        "in" => "∈",
        "notin" => "∉",
        "subset" => "⊂",
        "subseteq" => "⊆",
        "supset" => "⊃",
        "supseteq" => "⊇",
        "cup" => "∪",
        "cap" => "∩",
        "emptyset" | "varnothing" => "∅",
        "forall" => "∀",
        "exists" => "∃",
        "neg" | "lnot" => "¬",
        "land" | "wedge" => "∧",
        "lor" | "vee" => "∨",
        "to" | "rightarrow" => "→",
        "leftarrow" => "←",
        "leftrightarrow" => "↔",
        "Rightarrow" | "implies" => "⇒",
        "Leftarrow" => "⇐",
        "Leftrightarrow" | "iff" => "⇔",
        "mapsto" => "↦",
        "dots" | "ldots" => "…",
        "cdots" => "⋯",
        "vdots" => "⋮",
        "ddots" => "⋱",
        "langle" => "⟨",
        "rangle" => "⟩",
        "lfloor" => "⌊",
        "rfloor" => "⌋",
        "lceil" => "⌈",
        "rceil" => "⌉",
        "{" => "{",
        "}" => "}",
        "%" => "%",
        "$" => "$",
        "_" => "_",
        "&" => "&",
        "#" => "#",
        other => return other.to_string(),
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_non_blank_png(latex: &str) {
        let png = render_latex_preview_png(latex, 28.0).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let img = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .into_rgba8();
        assert!(img.width() >= 160 && img.height() >= 72);
        let ink_count = img
            .pixels()
            .filter(|p| p[0] < 120 && p[1] < 120 && p[2] < 120)
            .count();
        assert!(ink_count > 120, "公式渲染墨迹过少 ({ink_count}): {latex}");
    }

    #[test]
    fn renders_softmax_and_integral_to_non_empty_png() {
        assert_non_blank_png(r"$$ \mathrm{softmax}(x_i) = \frac{e^{x_i}}{\sum_{j=1}^K e^{x_j}} $$");
    }

    #[test]
    fn tolerates_malformed_braces_and_matrices() {
        let png = render_latex_preview_png(
            r"\begin{pmatrix} a & b \\ c & \sqrt{x^2 + y \end{pmatrix}",
            24.0,
        )
        .unwrap();
        assert!(png.len() > 200);
    }

    #[test]
    fn flatten_text_joins_identifiers_without_spaces_and_renders_subscripts() {
        let nodes = parse_latex(r"\mathrm{imu\_query}");
        assert_eq!(flatten_text(&nodes[0]), "imu_query");

        let mat_nodes = parse_latex(r"\begin{bmatrix} a & b \\ c & d \end{bmatrix}");
        assert!(matches!(
            mat_nodes[0],
            Node::Matrix {
                left: "[",
                right: "]",
                ..
            }
        ));

        assert_non_blank_png(
            r"t_{\mathrm{imu\_query}}(y) = t_{\mathrm{exp\_start}} + \frac{t_{\mathrm{exp}}}{2} + \frac{y}{H} \cdot RS_{\mathrm{cfg}} + TD",
        );
    }

    #[test]
    fn syntax_diagnostics_catches_braces_left_right_and_environments() {
        assert_eq!(
            inspect_latex_syntax(
                r"\begin{aligned} a &= \left[ x_{\mathrm{KL}} \right] \end{aligned}"
            ),
            LatexDiagnostics {
                valid: true,
                error: None,
                issue: None,
            }
        );
        // 转义花括号 \{ \} 不应误报失配
        assert!(inspect_latex_syntax(r"S = \{ x_1, x_2 \}").valid);

        let missing_brace = inspect_latex_syntax(r"\frac{1}{2");
        assert!(!missing_brace.valid);
        assert_eq!(
            missing_brace.error,
            Some(LatexSyntaxError::UnclosedOpenBrace)
        );

        let extra_brace = inspect_latex_syntax(r"\frac{1}{2}}");
        assert_eq!(
            extra_brace.error,
            Some(LatexSyntaxError::UnexpectedCloseBrace)
        );

        let mismatch_env = inspect_latex_syntax(r"\begin{aligned} a \\ b \end{cases}");
        assert_eq!(
            mismatch_env.error,
            Some(LatexSyntaxError::MismatchedEndEnv {
                expected: "aligned".into(),
                found: "cases".into(),
            })
        );

        let unmatched_lr = inspect_latex_syntax(r"\left( a + b");
        assert_eq!(
            unmatched_lr.error,
            Some(LatexSyntaxError::MissingRightDelim)
        );
    }

    #[test]
    fn renders_all_seven_complex_formulas_and_variant_environments() {
        let formulas = [
            // 1. 嵌套 softmax + 粗体转置 + 条件竖线
            r"P(y_i \mid \mathbf{x}) = \frac{\exp(\mathbf{w}_i^\top \mathbf{x} + b_i)}{\sum_{j=1}^{K} \exp(\mathbf{w}_j^\top \mathbf{x} + b_j)}",
            // 2. 3x3 旋转矩阵及 \left[\begin{array}{ccc} 变体
            r"R_z(\theta) = \begin{bmatrix} \cos\theta & -\sin\theta & 0 \\ \sin\theta & \cos\theta & 0 \\ 0 & 0 & 1 \end{bmatrix}",
            r"R_z(\theta) = \left[\begin{array}{ccc} \cos\theta & -\sin\theta & 0 \\ \sin\theta & \cos\theta & 0 \\ 0 & 0 & 1 \end{array}\right]",
            // 3. 分段 cases
            r"f(x) = \begin{cases} \frac{\sin x}{x}, & x \neq 0 \\ 1, & x = 0 \end{cases}",
            // 4. 双行 aligned ELBO + \mathcal + \mathbb + \left/\right + \|，以及顶层 \\[1ex] 变体
            r"\begin{aligned} \mathcal{L}(\theta, \phi; \mathbf{x}) &= \mathbb{E}_{q_\phi(\mathbf{z}\mid\mathbf{x})}\left[\log p_\theta(\mathbf{x}, \mathbf{z}) - \log q_\phi(\mathbf{z}\mid\mathbf{x})\right] \\ &= \mathbb{E}_{q_\phi(\mathbf{z}\mid\mathbf{x})}[\log p_\theta(\mathbf{x}\mid\mathbf{z})] - D_{\mathrm{KL}}\left(q_\phi(\mathbf{z}\mid\mathbf{x}) \| p(\mathbf{z})\right) \end{aligned}",
            "a &= b \\\\[1ex] c &= d",
            // 5. Navier-Stokes PDE
            r"\rho \left( \frac{\partial \mathbf{u}}{\partial t} + \mathbf{u} \cdot \nabla \mathbf{u} \right) = -\nabla p + \mu \nabla^2 \mathbf{u} + \mathbf{f}",
            // 6. Kalman + sqrt + 重音
            r"\hat{x}_{k|k} = \hat{x}_{k|k-1} + K_k (z_k - H_k \hat{x}_{k|k-1}), \quad \sigma = \sqrt{\frac{1}{N-1} \sum_{i=1}^{N} (x_i - \bar{x})^2}",
            // 7. 格林公式二重与环路积分
            r"\iint_{\Omega} \left( \frac{\partial Q}{\partial x} - \frac{\partial P}{\partial y} \right) dx\,dy = \oint_{\partial \Omega} (P\,dx + Q\,dy)",
            // 额外控制宏与算子覆盖
            r"\displaystyle \lim_{n \to \infty} \overset{\text{def}}{=} \max_{i} \begin{Vmatrix} a & b \\ c & d \end{Vmatrix} \tag{1}",
        ];
        for latex in formulas {
            assert_non_blank_png(latex);
        }

        // 确保 \begin{array}{ccc} 的列规格被消费而不会渲染成正文 "ccc"
        let array_nodes = parse_latex(r"\begin{array}{ccc} a & b & c \end{array}");
        if let Node::Matrix {
            col_aligns, rows, ..
        } = &array_nodes[0]
        {
            assert_eq!(
                col_aligns,
                &[ColAlign::Center, ColAlign::Center, ColAlign::Center]
            );
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].len(), 3);
        } else {
            panic!("expected Matrix node");
        }
    }

    #[test]
    fn guards_nan_font_size_deep_nesting_starred_commands_and_cached_fontdb() {
        let db = LatexPreviewFontDb::load();

        // NaN / Inf font_px 回退默认 28px，不触发 panic
        let nan_img = render_latex_preview_image_with_db(r"\frac{1}{2}", f32::NAN, &db).unwrap();
        assert!(nan_img.width() >= 160 && nan_img.height() >= 72);

        // 128 层深嵌套花括号不会栈溢出
        let deep = format!("{}x{}", "{".repeat(128), "}".repeat(128));
        let deep_img = render_latex_preview_image_with_db(&deep, 28.0, &db).unwrap();
        assert!(deep_img.width() >= 160);

        // 带星号控制宏 \tag* / \hspace* / \vspace* 正确被分词且吞掉维度参数
        let tokens = tokenize(r"\tag*{1} x + \hspace*{1em} y");
        assert!(tokens.contains(&Token::Command("tag*".to_string())));
        assert!(tokens.contains(&Token::Command("hspace*".to_string())));
        assert_non_blank_png(r"a + \hspace*{1em} b \tag*{S1}");
    }

    #[test]
    fn grid_bomb_input_is_bounded_and_layouts_without_oom() {
        let payload = format!("{}{}", "&".repeat(10_000), r"\\".repeat(10_000));
        assert!(tokenize(&payload).len() <= MAX_TOKENS);
        let nodes = parse_latex(&payload);
        if let Some(Node::Matrix { rows, .. }) = nodes.first() {
            assert!(rows.len() <= MAX_GRID_ROWS);
            assert!(rows.iter().all(|row| row.len() <= MAX_GRID_COLS));
            assert!(rows.iter().map(Vec::len).sum::<usize>() <= MAX_GRID_CELLS);
        }
        let ctx = LayoutCtx {
            font_px: 20.0,
            style: None,
        };
        let _ = layout_nodes(&nodes, ctx, 0);
    }
}
