use crate::{RichAlignment, RichBlock, RichBlockKind, RichKeyValue, RichTableCell, RichTableRow};
use html5ever::tokenizer::{
    states::RawKind, BufferQueue, Tag as HtmlTag, TagKind, Token, TokenSink, TokenSinkResult,
    Tokenizer,
};
use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, Options, Parser, Tag, TagEnd,
};
use slint::{Color, ModelRc, StyledText, VecModel};
use std::{
    cell::RefCell,
    collections::{hash_map::DefaultHasher, VecDeque},
    hash::{Hash, Hasher},
    sync::{LazyLock, Mutex},
};

mod classify;
mod code;

pub(super) const MAX_MARKUP_BYTES: usize = 128 * 1024;
const MAX_TABLE_CELLS: usize = 1024;
const MAX_TABLE_COLUMNS: usize = 32;
const MAX_NESTING: usize = 64;
const MAX_BLOCKS: usize = 512;
const DOC_CACHE_MAX: usize = 32;

#[derive(Clone)]
pub(super) struct Document {
    blocks: Vec<Block>,
    plain_text: String,
    prose_block_count: usize,
}

#[derive(Clone)]
enum Block {
    Text {
        body: StyledText,
        plain: String,
    },
    Heading {
        level: u8,
        body: StyledText,
        plain: String,
    },
    Quote {
        alert_kind: u8,
        title: String,
        body: StyledText,
        plain: String,
    },
    ListItem {
        depth: u8,
        marker: String,
        body: StyledText,
        plain: String,
    },
    Divider,
    Code {
        label: String,
        raw: String,
        code: code::Code,
    },
    Table {
        columns: usize,
        rows: Vec<Vec<RichTableCell>>,
    },
    KvCard {
        accented: bool,
        label: String,
        raw_text: String,
        raw_styled: StyledText,
        fields: Vec<(String, String)>,
        hint: String,
    },
    ColorCard {
        label: String,
        rgba: [u8; 4],
        light_text: bool,
        raw_text: String,
        fields: Vec<(String, String)>,
    },
}

impl Document {
    pub(super) fn plain_text(&self) -> &str {
        &self.plain_text
    }

    pub(super) fn prose_block_count(&self) -> i32 {
        self.prose_block_count as i32
    }

    pub(super) fn into_model(self) -> ModelRc<RichBlock> {
        let blocks = self
            .blocks
            .into_iter()
            .map(|block| match block {
                Block::Text { body, .. } => RichBlock {
                    kind: RichBlockKind::Text,
                    body,
                    ..Default::default()
                },
                Block::Heading { level, body, .. } => RichBlock {
                    kind: RichBlockKind::Heading,
                    level: i32::from(level),
                    body,
                    ..Default::default()
                },
                Block::Quote {
                    alert_kind,
                    title,
                    body,
                    ..
                } => RichBlock {
                    kind: RichBlockKind::Quote,
                    level: i32::from(alert_kind),
                    label: title.into(),
                    body,
                    ..Default::default()
                },
                Block::ListItem {
                    depth,
                    marker,
                    body,
                    ..
                } => RichBlock {
                    kind: RichBlockKind::ListItem,
                    level: i32::from(depth),
                    label: marker.into(),
                    body,
                    ..Default::default()
                },
                Block::Divider => RichBlock {
                    kind: RichBlockKind::Divider,
                    ..Default::default()
                },
                Block::Code { label, raw, code } => RichBlock {
                    kind: RichBlockKind::Code,
                    label: label.into(),
                    raw_text: raw.into(),
                    body: code.light,
                    dark_code: code.dark,
                    code_font: code::FONT.into(),
                    ..Default::default()
                },
                Block::Table { columns, rows } => {
                    let rows = rows
                        .into_iter()
                        .map(|cells| RichTableRow {
                            cells: ModelRc::new(VecModel::from(cells)),
                        })
                        .collect::<Vec<_>>();
                    RichBlock {
                        kind: RichBlockKind::Table,
                        columns: columns as i32,
                        rows: ModelRc::new(VecModel::from(rows)),
                        ..Default::default()
                    }
                }
                Block::KvCard {
                    accented,
                    label,
                    raw_text,
                    raw_styled,
                    fields,
                    hint,
                } => RichBlock {
                    kind: RichBlockKind::KvCard,
                    level: i32::from(accented),
                    label: label.into(),
                    raw_text: raw_text.into(),
                    dark_code: raw_styled,
                    code_font: code::FONT.into(),
                    hint: hint.into(),
                    fields: kv_model(fields),
                    ..Default::default()
                },
                Block::ColorCard {
                    label,
                    rgba,
                    light_text,
                    raw_text,
                    fields,
                } => RichBlock {
                    kind: RichBlockKind::ColorCard,
                    label: label.into(),
                    raw_text: raw_text.into(),
                    code_font: code::FONT.into(),
                    accent_color: Color::from_argb_u8(rgba[3], rgba[0], rgba[1], rgba[2]),
                    accent_light_text: light_text,
                    fields: kv_model(fields),
                    ..Default::default()
                },
            })
            .collect::<Vec<_>>();
        ModelRc::new(VecModel::from(blocks))
    }
}

fn kv_model(fields: Vec<(String, String)>) -> ModelRc<RichKeyValue> {
    let items = fields
        .into_iter()
        .map(|(label, value)| RichKeyValue {
            label: label.into(),
            value: value.into(),
        })
        .collect::<Vec<_>>();
    ModelRc::new(VecModel::from(items))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CacheKind {
    Markdown,
    Html,
    Classified,
}

struct CachedDoc {
    hash: u64,
    kind: CacheKind,
    allow_links: bool,
    source: String,
    badge: &'static str,
    document: Document,
}

static DOC_CACHE: LazyLock<Mutex<VecDeque<CachedDoc>>> =
    LazyLock::new(|| Mutex::new(VecDeque::with_capacity(DOC_CACHE_MAX)));

fn source_hash(source: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    source.len().hash(&mut hasher);
    source.hash(&mut hasher);
    hasher.finish()
}

fn cache_get(kind: CacheKind, allow_links: bool, source: &str) -> Option<(&'static str, Document)> {
    let hash = source_hash(source);
    let mut cache = DOC_CACHE.lock().expect("文档缓存锁被污染");
    let pos = cache.iter().position(|entry| {
        entry.hash == hash
            && entry.kind == kind
            && entry.allow_links == allow_links
            && entry.source == source
    })?;
    let entry = cache.remove(pos)?;
    let out = (entry.badge, entry.document.clone());
    cache.push_back(entry);
    Some(out)
}

fn cache_put(
    kind: CacheKind,
    allow_links: bool,
    source: &str,
    badge: &'static str,
    document: &Document,
) {
    let hash = source_hash(source);
    let mut cache = DOC_CACHE.lock().expect("文档缓存锁被污染");
    if let Some(pos) = cache.iter().position(|entry| {
        entry.hash == hash
            && entry.kind == kind
            && entry.allow_links == allow_links
            && entry.source == source
    }) {
        cache.remove(pos);
    } else if cache.len() >= DOC_CACHE_MAX {
        cache.pop_front();
    }
    cache.push_back(CachedDoc {
        hash,
        kind,
        allow_links,
        source: source.to_owned(),
        badge,
        document: document.clone(),
    });
}

#[derive(Default)]
struct Table {
    alignments: Vec<Alignment>,
    columns: usize,
    rows: Vec<Vec<RichTableCell>>,
    row: Vec<RichTableCell>,
    cell: Option<RichTableCell>,
    heading: bool,
}

#[derive(Clone)]
struct QuoteFrame {
    alert_kind: u8,
    title: String,
    emitted_title: bool,
}

struct ListItemFrame {
    depth: u8,
    marker: String,
}

#[derive(Default)]
struct Builder {
    blocks: Vec<Block>,
    markup: String,
    plain: String,
    heading_level: Option<u8>,
    quotes: Vec<QuoteFrame>,
    list_item: Option<ListItemFrame>,
    table: Option<Table>,
    cell_count: usize,
    rejected: bool,
}

impl Builder {
    fn push_block(&mut self, block: Block) {
        if self.blocks.len() >= MAX_BLOCKS {
            self.rejected = true;
            return;
        }
        self.blocks.push(block);
    }

    fn clear_buffers(&mut self) {
        self.markup.clear();
        self.plain.clear();
    }

    fn flush_text(&mut self) {
        let heading_level = self.heading_level.take();
        let list_item = self.list_item.take();
        let plain_trimmed = self.plain.trim();
        let markup_trimmed = self.markup.trim();
        if markup_trimmed.is_empty() && plain_trimmed.is_empty() {
            self.clear_buffers();
            return;
        }
        let body = styled_or_plain(markup_trimmed, plain_trimmed);
        let plain_owned = plain_trimmed.to_owned();
        self.clear_buffers();
        let Some(body) = body else {
            return;
        };

        if let Some(level) = heading_level {
            self.push_block(Block::Heading {
                level,
                body,
                plain: plain_owned,
            });
        } else if let Some(item) = list_item {
            self.push_block(Block::ListItem {
                depth: item.depth,
                marker: item.marker,
                body,
                plain: plain_owned,
            });
        } else if let Some(top_quote) = self.quotes.last_mut() {
            let alert_kind = top_quote.alert_kind;
            let title = if !top_quote.emitted_title {
                top_quote.emitted_title = true;
                top_quote.title.clone()
            } else {
                String::new()
            };
            self.push_block(Block::Quote {
                alert_kind,
                title,
                body,
                plain: plain_owned,
            });
        } else {
            self.push_block(Block::Text {
                body,
                plain: plain_owned,
            });
        }
    }

    fn start_table(&mut self, alignments: Vec<Alignment>) {
        if self.table.is_some() || alignments.len() > MAX_TABLE_COLUMNS {
            self.rejected = true;
            return;
        }
        self.flush_text();
        self.table = Some(Table {
            alignments,
            ..Default::default()
        });
    }

    fn start_cell(&mut self, cell: RichTableCell) {
        self.end_cell();
        if let Some(table) = &mut self.table {
            table.cell = Some(cell);
        }
    }

    fn end_cell(&mut self) {
        if let Some(table) = &mut self.table {
            if let Some(mut cell) = table.cell.take() {
                if self.cell_count == MAX_TABLE_CELLS {
                    self.rejected = true;
                } else {
                    self.cell_count += 1;
                    let body = styled(self.markup.trim());
                    self.rejected |= body.is_none() && !self.markup.trim().is_empty();
                    cell.body = body.unwrap_or_default();
                    table.row.push(cell);
                }
            }
            self.clear_buffers();
        }
    }

    fn end_row(&mut self) {
        self.end_cell();
        if let Some(table) = &mut self.table {
            if !table.row.is_empty() {
                let columns = table.row.iter().map(|cell| cell.span as usize).sum();
                self.rejected |= columns > MAX_TABLE_COLUMNS;
                table.columns = table.columns.max(columns);
                table.rows.push(std::mem::take(&mut table.row));
            }
        }
    }

    fn end_table(&mut self) {
        self.end_row();
        if let Some(table) = self.table.take() {
            if table.columns > 0 {
                self.push_block(Block::Table {
                    columns: table.columns,
                    rows: table.rows,
                });
            }
        }
    }

    fn finish(mut self) -> Option<Document> {
        self.end_table();
        self.flush_text();
        if self.rejected || self.blocks.is_empty() {
            return None;
        }
        Some(build_document(self.blocks))
    }
}

fn build_document(blocks: Vec<Block>) -> Document {
    let mut plain_parts = Vec::new();
    let mut prose_block_count = 0usize;
    for block in &blocks {
        match block {
            Block::Text { plain, .. }
            | Block::Heading { plain, .. }
            | Block::Quote { plain, .. }
            | Block::ListItem { plain, .. } => {
                if !plain.is_empty() {
                    prose_block_count += 1;
                    plain_parts.push(plain.as_str());
                }
            }
            Block::Divider
            | Block::Code { .. }
            | Block::Table { .. }
            | Block::KvCard { .. }
            | Block::ColorCard { .. } => {}
        }
    }
    Document {
        plain_text: plain_parts.join("\n"),
        prose_block_count,
        blocks,
    }
}

fn escape(text: &str, output: &mut String) {
    for character in text.chars() {
        if character.is_ascii_punctuation() {
            output.push('\\');
        }
        output.push(character);
    }
}

fn styled(markup: &str) -> Option<StyledText> {
    let markup = markup.trim();
    if markup.is_empty() || markup.len() > MAX_MARKUP_BYTES {
        return None;
    }
    StyledText::from_markdown(markup).ok()
}

fn styled_or_plain(markup: &str, plain: &str) -> Option<StyledText> {
    if let Some(ok) = styled(markup) {
        return Some(ok);
    }
    if plain.trim().is_empty() {
        return None;
    }
    let mut escaped = String::with_capacity(plain.len() * 2);
    escape(plain.trim(), &mut escaped);
    styled(&escaped)
}

pub(super) fn is_safe_https_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed.len() > 2048
        || trimmed.chars().any(char::is_control)
        || trimmed.chars().any(char::is_whitespace)
    {
        return false;
    }
    trimmed
        .parse::<http::Uri>()
        .ok()
        .is_some_and(|uri| uri.scheme_str() == Some("https") && uri.authority().is_some())
}

#[derive(Default)]
struct HtmlText {
    document: Builder,
    hidden: Option<html5ever::LocalName>,
    in_heading: Option<u8>,
}

#[derive(Default)]
struct HtmlTokens(RefCell<HtmlText>);

impl TokenSink for HtmlTokens {
    type Handle = ();

    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<Self::Handle> {
        let mut state = self.0.borrow_mut();
        if let Some(hidden) = &state.hidden {
            if matches!(token, Token::TagToken(tag) if tag.kind == TagKind::EndTag && tag.name == *hidden)
            {
                state.hidden = None;
            }
            return TokenSinkResult::Continue;
        }
        match token {
            Token::CharacterTokens(text) => {
                let is_table = state.document.table.is_some();
                let doc = &mut state.document;
                for character in text.chars() {
                    // HTML 正文的空白折叠为一个空格，段落由标签控制。
                    if character.is_ascii_whitespace() {
                        if !doc.markup.is_empty() && !doc.markup.ends_with([' ', '\n']) {
                            doc.markup.push(' ');
                        }
                        if !is_table && !doc.plain.is_empty() && !doc.plain.ends_with([' ', '\n']) {
                            doc.plain.push(' ');
                        }
                    } else {
                        if character.is_ascii_punctuation() {
                            doc.markup.push('\\');
                        }
                        doc.markup.push(character);
                        if !is_table {
                            doc.plain.push(character);
                        }
                    }
                }
            }
            Token::TagToken(tag) => match (tag.name.as_ref(), tag.kind) {
                ("script" | "style" | "iframe" | "title", TagKind::StartTag) => {
                    let mode = match tag.name.as_ref() {
                        "script" => RawKind::ScriptData,
                        "title" => RawKind::Rcdata,
                        _ => RawKind::Rawtext,
                    };
                    state.hidden = Some(tag.name);
                    return TokenSinkResult::RawData(mode);
                }
                ("table", TagKind::StartTag) => state.document.start_table(Vec::new()),
                ("table", TagKind::EndTag) => state.document.end_table(),
                ("tr", _) => state.document.end_row(),
                ("caption", TagKind::EndTag) if state.document.table.is_some() => {
                    state.document.flush_text()
                }
                ("td" | "th", TagKind::StartTag) if state.document.table.is_some() => {
                    state.document.start_cell(html_cell(&tag));
                    state.document.rejected |= attribute(&tag, "rowspan")
                        .and_then(|value| value.trim().parse::<usize>().ok())
                        .is_some_and(|value| value != 1);
                }
                ("td" | "th", TagKind::EndTag) => state.document.end_cell(),
                ("b" | "strong", _) => {
                    if state.in_heading.is_none() {
                        state.document.markup.push_str("**");
                    }
                }
                ("i" | "em", _) => state.document.markup.push('*'),
                ("s" | "del" | "strike", _) => state.document.markup.push_str("~~"),
                ("u", TagKind::StartTag) => state.document.markup.push_str("<u>"),
                ("u", TagKind::EndTag) => state.document.markup.push_str("</u>"),
                ("code", TagKind::StartTag | TagKind::EndTag) if state.document.table.is_none() => {
                    state.document.markup.push('`');
                }
                ("br", TagKind::StartTag) => {
                    state.document.markup.push_str("  \n");
                    if state.document.table.is_none() {
                        state.document.plain.push('\n');
                    }
                }
                ("hr", TagKind::StartTag) if state.document.table.is_none() => {
                    state.document.flush_text();
                    state.document.push_block(Block::Divider);
                }
                ("blockquote", TagKind::StartTag) if state.document.table.is_none() => {
                    state.document.flush_text();
                    state.document.quotes.push(QuoteFrame {
                        alert_kind: 0,
                        title: String::new(),
                        emitted_title: false,
                    });
                }
                ("blockquote", TagKind::EndTag) if state.document.table.is_none() => {
                    state.document.flush_text();
                    state.document.quotes.pop();
                }
                ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", TagKind::StartTag)
                    if state.document.table.is_none() =>
                {
                    let level = tag.name.as_bytes()[1] - b'0';
                    state.document.flush_text();
                    state.in_heading = Some(level);
                    state.document.heading_level = Some(level);
                    state.document.markup.push_str("**");
                }
                ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", TagKind::EndTag)
                    if state.document.table.is_none() =>
                {
                    if state.in_heading.take().is_some() {
                        state.document.markup.push_str("**");
                        state.document.flush_text();
                    }
                }
                ("div" | "p" | "li" | "pre", _) => {
                    let doc = &mut state.document;
                    if !doc.markup.is_empty() && !doc.markup.ends_with("\n\n") {
                        doc.markup.push_str("\n\n");
                    }
                    if doc.table.is_none() && !doc.plain.is_empty() && !doc.plain.ends_with('\n') {
                        doc.plain.push('\n');
                    }
                    if tag.name.as_ref() == "li" && tag.kind == TagKind::StartTag {
                        doc.markup.push_str("• ");
                        if doc.table.is_none() {
                            doc.plain.push_str("• ");
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

fn attribute<'a>(tag: &'a HtmlTag, name: &str) -> Option<&'a str> {
    tag.attrs
        .iter()
        .find(|attr| attr.name.local.as_ref() == name)
        .map(|attr| attr.value.as_ref())
}

fn html_cell(tag: &HtmlTag) -> RichTableCell {
    let span = attribute(tag, "colspan")
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, MAX_TABLE_COLUMNS + 1);
    let alignment = match attribute(tag, "align")
        .map(|value| value.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("left") => RichAlignment::Left,
        Some("center") => RichAlignment::Center,
        Some("right") => RichAlignment::Right,
        _ => RichAlignment::Start,
    };
    RichTableCell {
        span: span as i32,
        heading: tag.name.as_ref() == "th",
        alignment,
        ..Default::default()
    }
}

pub(super) fn html(source: &str) -> Option<Document> {
    if source.len() > MAX_MARKUP_BYTES {
        return None;
    }
    if let Some((_, cached)) = cache_get(CacheKind::Html, false, source) {
        return Some(cached);
    }
    let input = BufferQueue::default();
    input.push_back(source.into());
    let tokenizer = Tokenizer::new(HtmlTokens::default(), Default::default());
    let _ = tokenizer.feed(&input);
    tokenizer.end();
    let doc = tokenizer.sink.0.into_inner().document.finish()?;
    cache_put(CacheKind::Html, false, source, "HTML", &doc);
    Some(doc)
}

pub(super) fn has_code_hint(source: &str) -> bool {
    if source.len() > MAX_MARKUP_BYTES {
        return false;
    }
    classify::has_match(source) || code::hint(source).is_some()
}

#[cfg(test)]
pub(super) fn text(source: &str) -> Option<Document> {
    text_classified(source).map(|(_, document)| document)
}

pub(super) fn text_classified(source: &str) -> Option<(&'static str, Document)> {
    if source.len() > MAX_MARKUP_BYTES {
        return None;
    }
    if let Some(hit) = cache_get(CacheKind::Classified, false, source) {
        return Some(hit);
    }
    let result = if let Some(classified) = classify::classify(source) {
        Some(classified)
    } else {
        match code::hint(source)? {
            code::Hint::Markdown => markdown(source).map(|doc| ("MARKDOWN", doc)),
            code::Hint::Shebang => {
                code_document_with_badge(source, "", "SCRIPT").map(|doc| ("SCRIPT", doc))
            }
            code::Hint::Language("json") => {
                serde_json::from_str::<serde_json::Value>(source.trim()).ok()?;
                code_document_with_badge(source, "json", "JSON").map(|doc| ("JSON", doc))
            }
            code::Hint::Language(language) => {
                let badge = code::badge_for_language(language);
                code_document_with_badge(source, language, badge).map(|doc| (badge, doc))
            }
        }
    }?;
    cache_put(CacheKind::Classified, false, source, result.0, &result.1);
    Some(result)
}

pub(super) fn trim_cache() {
    DOC_CACHE.lock().expect("文档缓存锁被污染").clear();
    code::trim_cache();
}

pub(super) fn plain_styled(source: &str) -> Option<StyledText> {
    if source.is_empty() || source.chars().count() > super::preview::MAX_TEXT_CHARS {
        return None;
    }
    code::plain_styled(source)
}

pub(super) fn code_font() -> &'static str {
    code::FONT
}

pub(super) fn code_document(source: &str, language: &str) -> Option<Document> {
    let badge = if language.is_empty() {
        ""
    } else {
        code::badge_for_language(language)
    };
    code_document_with_badge(source, language, badge)
}

fn code_document_with_badge(source: &str, language: &str, badge: &str) -> Option<Document> {
    if source.is_empty() || source.len() > MAX_MARKUP_BYTES {
        return None;
    }
    let body = code::Highlighter::default().render(source, language)?;
    Some(build_document(vec![Block::Code {
        label: badge.to_owned(),
        raw: source.to_owned(),
        code: body,
    }]))
}

pub(super) fn markdown(source: &str) -> Option<Document> {
    render_markdown(source, false)
}

pub(super) fn markdown_with_links(source: &str) -> Option<Document> {
    render_markdown(source, true)
}

fn render_markdown(source: &str, allow_links: bool) -> Option<Document> {
    if source.len() > MAX_MARKUP_BYTES {
        return None;
    }
    if let Some((_, cached)) = cache_get(CacheKind::Markdown, allow_links, source) {
        return Some(cached);
    }

    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_SMART_PUNCTUATION
        | Options::ENABLE_GFM;
    let mut document = Builder::default();
    let mut highlighter = code::Highlighter::default();
    let mut list_stack: Vec<Option<u64>> = Vec::new();
    let mut link_stack: Vec<(Option<String>, usize)> = Vec::new();
    let mut image_depth: usize = 0;
    let mut image_plain_start: Option<usize> = None;
    let mut code_block: Option<(String, String)> = None;
    let mut nesting: usize = 0;

    for event in Parser::new_ext(source, options) {
        match event {
            Event::Start(tag) => {
                nesting += 1;
                if nesting > MAX_NESTING {
                    return None;
                }
                match tag {
                    Tag::CodeBlock(kind) => {
                        document.flush_text();
                        let language = match kind {
                            CodeBlockKind::Fenced(info) => info
                                .split_ascii_whitespace()
                                .next()
                                .unwrap_or_default()
                                .to_owned(),
                            CodeBlockKind::Indented => String::new(),
                        };
                        code_block = Some((language, String::new()));
                    }
                    Tag::Table(alignments) => document.start_table(alignments),
                    Tag::TableHead => {
                        document
                            .table
                            .as_mut()
                            .expect("Markdown 表头属于表格")
                            .heading = true;
                    }
                    Tag::TableRow => {}
                    Tag::TableCell => {
                        let table = document.table.as_ref().expect("Markdown 单元格属于表格");
                        let alignment = match table.alignments.get(table.row.len()) {
                            Some(Alignment::Left) => RichAlignment::Left,
                            Some(Alignment::Center) => RichAlignment::Center,
                            Some(Alignment::Right) => RichAlignment::Right,
                            _ => RichAlignment::Start,
                        };
                        document.start_cell(RichTableCell {
                            span: 1,
                            heading: table.heading,
                            alignment,
                            ..Default::default()
                        });
                    }
                    Tag::Heading { level, .. } => {
                        document.flush_text();
                        let level_num = heading_level_u8(level);
                        document.heading_level = Some(level_num);
                        document.markup.push_str("**");
                    }
                    Tag::BlockQuote(kind) => {
                        document.flush_text();
                        let (alert_kind, title) = match kind {
                            Some(BlockQuoteKind::Note) => (1, "NOTE".to_owned()),
                            Some(BlockQuoteKind::Tip) => (2, "TIP".to_owned()),
                            Some(BlockQuoteKind::Important) => (3, "IMPORTANT".to_owned()),
                            Some(BlockQuoteKind::Warning) => (4, "WARNING".to_owned()),
                            Some(BlockQuoteKind::Caution) => (5, "CAUTION".to_owned()),
                            None => (0, String::new()),
                        };
                        document.quotes.push(QuoteFrame {
                            alert_kind,
                            title,
                            emitted_title: false,
                        });
                    }
                    Tag::List(start) => {
                        // 开始任何列表（含引用块后接列表或嵌套子列表）前先提交已有文本。
                        document.flush_text();
                        list_stack.push(start);
                    }
                    Tag::Item => {
                        if document.list_item.is_some() {
                            document.flush_text();
                        }
                        let depth = list_stack.len().saturating_sub(1).min(6) as u8;
                        let marker = match list_stack.last_mut() {
                            Some(Some(num)) => {
                                let label = format!("{num}.");
                                *num = num.saturating_add(1);
                                label
                            }
                            _ => match depth % 3 {
                                0 => "•",
                                1 => "◦",
                                _ => "▪",
                            }
                            .to_owned(),
                        };
                        document.list_item = Some(ListItemFrame { depth, marker });
                    }
                    Tag::Paragraph => {
                        if (document.list_item.is_some() || !document.quotes.is_empty())
                            && !document.markup.is_empty()
                        {
                            if !document.markup.ends_with("\n\n") {
                                document.markup.push_str("\n\n");
                            }
                            if !document.plain.is_empty() && !document.plain.ends_with('\n') {
                                document.plain.push('\n');
                            }
                        }
                    }
                    Tag::Strong => {
                        if document.heading_level.is_none() {
                            document.markup.push_str("**");
                        }
                    }
                    Tag::Emphasis => document.markup.push('*'),
                    Tag::Strikethrough => document.markup.push_str("~~"),
                    Tag::Link { dest_url, .. } => {
                        let safe = (allow_links && is_safe_https_url(&dest_url))
                            .then(|| dest_url.to_string());
                        if safe.is_some() {
                            document.markup.push('[');
                        }
                        let start = document.markup.len();
                        link_stack.push((safe, start));
                    }
                    Tag::Image { .. } => {
                        if image_depth == 0 {
                            document.markup.push_str("🖼 ");
                            if document.table.is_none() {
                                document.plain.push_str("🖼 ");
                            }
                            image_plain_start = Some(document.markup.len());
                        }
                        image_depth += 1;
                    }
                    _ => {}
                }
            }
            Event::End(end) => {
                nesting = nesting.saturating_sub(1);
                match end {
                    TagEnd::CodeBlock => {
                        let (language, code_source) = code_block.take()?;
                        if !code_source.is_empty() {
                            let badge = if language.is_empty() {
                                String::new()
                            } else {
                                code::badge_for_language(&language).to_owned()
                            };
                            let rendered = highlighter.render(&code_source, &language)?;
                            document.push_block(Block::Code {
                                label: badge,
                                raw: code_source,
                                code: rendered,
                            });
                        }
                    }
                    TagEnd::Table => document.end_table(),
                    TagEnd::TableHead => {
                        document.end_row();
                        document
                            .table
                            .as_mut()
                            .expect("Markdown 表头属于表格")
                            .heading = false;
                    }
                    TagEnd::TableRow => document.end_row(),
                    TagEnd::TableCell => document.end_cell(),
                    TagEnd::Heading(_) => {
                        document.markup.push_str("**");
                        document.flush_text();
                    }
                    TagEnd::BlockQuote(_) => {
                        document.flush_text();
                        document.quotes.pop();
                    }
                    TagEnd::List(_) => {
                        list_stack.pop();
                    }
                    TagEnd::Item => {
                        document.flush_text();
                    }
                    TagEnd::Paragraph => {
                        if document.table.is_none()
                            && document.list_item.is_none()
                            && document.quotes.is_empty()
                        {
                            document.flush_text();
                        }
                    }
                    TagEnd::Strong => {
                        if document.heading_level.is_none() {
                            document.markup.push_str("**");
                        }
                    }
                    TagEnd::Emphasis => document.markup.push('*'),
                    TagEnd::Strikethrough => document.markup.push_str("~~"),
                    TagEnd::Link => {
                        if let Some((Some(url), label_start)) = link_stack.pop() {
                            if document.markup.len() == label_start {
                                escape(&url, &mut document.markup);
                                if document.table.is_none() {
                                    document.plain.push_str(&url);
                                }
                            }
                            document.markup.push_str("](<");
                            document.markup.push_str(&url.replace(['<', '>', '\\'], ""));
                            document.markup.push_str(">)");
                        }
                    }
                    TagEnd::Image => {
                        image_depth = image_depth.saturating_sub(1);
                        if image_depth == 0
                            && image_plain_start
                                .take()
                                .is_some_and(|start| document.markup.len() == start)
                        {
                            document.markup.push_str("Image");
                            if document.table.is_none() {
                                document.plain.push_str("Image");
                            }
                        }
                    }
                    _ => {}
                }
            }
            Event::TaskListMarker(checked) => {
                if let Some(item) = &mut document.list_item {
                    item.marker = if checked { "☑" } else { "☐" }.to_owned();
                }
            }
            Event::Rule => {
                document.flush_text();
                document.push_block(Block::Divider);
            }
            Event::SoftBreak | Event::HardBreak => {
                if !document.markup.is_empty() {
                    document.markup.push_str("  \n");
                }
                if document.table.is_none() && !document.plain.is_empty() {
                    document.plain.push('\n');
                }
            }
            Event::Text(text) => {
                if let Some((_, code_source)) = &mut code_block {
                    code_source.push_str(&text);
                } else {
                    escape(&text, &mut document.markup);
                    if document.table.is_none() {
                        document.plain.push_str(&text);
                    }
                }
            }
            Event::Code(text) => {
                push_inline_code(&text, &mut document.markup);
                if document.table.is_none() {
                    document.plain.push_str(&text);
                }
            }
            _ => {}
        }
        if document.rejected {
            return None;
        }
    }

    let doc = document.finish()?;
    cache_put(CacheKind::Markdown, allow_links, source, "MARKDOWN", &doc);
    Some(doc)
}

fn heading_level_u8(level: pulldown_cmark::HeadingLevel) -> u8 {
    use pulldown_cmark::HeadingLevel::*;
    match level {
        H1 => 1,
        H2 => 2,
        H3 => 3,
        H4 => 4,
        H5 => 5,
        H6 => 6,
    }
}

fn push_inline_code(code_text: &str, output: &mut String) {
    let mut max_run = 0usize;
    let mut current_run = 0usize;
    for ch in code_text.chars() {
        if ch == '`' {
            current_run += 1;
            max_run = max_run.max(current_run);
        } else {
            current_run = 0;
        }
    }
    let fence = "`".repeat(max_run + 1);
    let pad = code_text.starts_with(['`', ' ']) || code_text.ends_with(['`', ' ']);
    output.push_str(&fence);
    if pad {
        output.push(' ');
    }
    output.push_str(code_text);
    if pad {
        output.push(' ');
    }
    output.push_str(&fence);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_preserves_basic_styles_and_leaves_external_content_inert() {
        let output = html(
            r#"<style>not shown</style><p><strong>剪贴板</strong> &amp; <em>text</em></p><img src="https://example.test/pixel" onload="alert()"><script>not shown</script><a href="https://example.test">link label</a>"#,
        );
        let expected = StyledText::from_markdown("**剪贴板** & *text*\n\nlink label").unwrap();
        assert!(
            matches!(output.unwrap().blocks.as_slice(), [Block::Text { body, .. }] if *body == expected)
        );
    }

    #[test]
    fn markdown_renders_headings_lists_alerts_and_inert_or_active_links() {
        let output =
            markdown("# Heading\n\n- Read [the label](https://example.test) and `a+b`.").unwrap();
        assert_eq!(output.plain_text(), "Heading\nRead the label and a+b.");
        assert_eq!(output.prose_block_count(), 2);
        let [Block::Heading {
            level: 1,
            body: h_body,
            ..
        }, Block::ListItem {
            depth: 0,
            marker,
            body: li_body,
            ..
        }] = output.blocks.as_slice()
        else {
            panic!("expected separate heading and list item blocks");
        };
        assert_eq!(h_body, &StyledText::from_markdown("**Heading**").unwrap());
        assert_eq!(marker, "•");
        assert_eq!(
            li_body,
            &StyledText::from_markdown("Read the label and `a+b`.").unwrap()
        );

        let with_links = markdown_with_links(
            "Visit [Clippy](https://github.com/51hhh/Clippy) and [bad](javascript:alert(1)).",
        )
        .unwrap();
        let [Block::Text { body, .. }] = with_links.blocks.as_slice() else {
            panic!("expected single text block");
        };
        assert_eq!(
            body,
            &StyledText::from_markdown(
                "Visit [Clippy](<https://github.com/51hhh/Clippy>) and bad."
            )
            .unwrap()
        );

        assert!(markdown(&"a".repeat(MAX_MARKUP_BYTES + 1)).is_none());
    }

    #[test]
    fn markdown_supports_gfm_alerts_tasks_ordered_nested_lists_strikethrough_and_hr() {
        let doc = markdown(concat!(
            "> [!WARNING]\n> Watch out.\n\n",
            "1. First **step**\n",
            "2. Second step with ~~old~~ ``x`y``\n",
            "   - [x] Done task\n",
            "   - [ ] Todo task\n\n",
            "---\n",
        ))
        .unwrap();

        assert!(matches!(
            &doc.blocks[0],
            Block::Quote {
                alert_kind: 4,
                title,
                plain,
                ..
            } if title == "WARNING" && plain == "Watch out."
        ));
        assert!(matches!(
            &doc.blocks[1],
            Block::ListItem { depth: 0, marker, plain, .. } if marker == "1." && plain == "First step"
        ));
        assert!(matches!(
            &doc.blocks[2],
            Block::ListItem { depth: 0, marker, plain, .. } if marker == "2." && plain == "Second step with old x`y"
        ));
        assert!(matches!(
            &doc.blocks[3],
            Block::ListItem { depth: 1, marker, plain, .. } if marker == "☑" && plain == "Done task"
        ));
        assert!(matches!(
            &doc.blocks[4],
            Block::ListItem { depth: 1, marker, plain, .. } if marker == "☐" && plain == "Todo task"
        ));
        assert!(matches!(&doc.blocks[5], Block::Divider));
    }

    #[test]
    fn markdown_native_qa_fixture_preserves_multiline_selection_plain_text() {
        let doc = markdown("# Native markup\n\n**bold QA** and `code`.").unwrap();
        assert_eq!(doc.plain_text(), "Native markup\nbold QA and code.");
        assert_eq!(doc.prose_block_count(), 2);
    }

    #[test]
    fn deep_nesting_is_rejected_safely_and_cache_trims() {
        let deep = format!("{}leaf", "> ".repeat(MAX_NESTING + 5));
        assert!(markdown(&deep).is_none());

        let sample = "## Cached heading\n\nBody text";
        let doc = markdown(sample).unwrap();
        assert_eq!(doc.blocks.len(), 2);
        trim_cache();
        assert!(cache_get(CacheKind::Markdown, false, sample).is_none());
    }

    #[test]
    fn code_blocks_keep_order_and_plain_history_stays_plain() {
        let rendered =
            markdown("Before\n\n```typescript title\nconst sample: number = 42;\n```\n\nAfter")
                .unwrap();
        let [Block::Text { .. }, Block::Code { label, code, .. }, Block::Text { .. }] =
            rendered.blocks.as_slice()
        else {
            panic!("Markdown code should remain a separate block");
        };
        assert_eq!(label, "TYPESCRIPT");
        assert_ne!(code.light, code.dark);

        let json = text(r#"{"code":"中文","count":42}"#).unwrap();
        assert!(matches!(json.blocks.as_slice(), [Block::Code { label, .. }] if label == "JSON"));
        let notes = format!(
            "[Notes]\n\n{}\n\n```rust\nlet value = 42;\n```",
            "Description line\n".repeat(20)
        );
        assert!(matches!(
            text(&notes).unwrap().blocks.as_slice(),
            [Block::Text { .. }, Block::Text { .. }, Block::Code { .. }]
        ));
        assert!(text("[A plain checklist]").is_none());
        assert!(!has_code_hint("Let's call later."));
    }

    #[test]
    fn quote_followed_by_list_empty_link_and_inert_images_render_cleanly() {
        let doc = markdown_with_links(concat!(
            "> [!NOTE]\n> Important context.\n\n",
            "- First item with ![shot](https://example.test/a.png)\n",
            "- Second item with ![]() and [](https://github.com/51hhh/Clippy)\n",
        ))
        .unwrap();

        assert!(matches!(
            &doc.blocks[0],
            Block::Quote { alert_kind: 1, title, plain, .. } if title == "NOTE" && plain == "Important context."
        ));
        assert!(matches!(
            &doc.blocks[1],
            Block::ListItem { marker, plain, .. } if marker == "•" && plain.contains("🖼 shot")
        ));
        assert!(matches!(
            &doc.blocks[2],
            Block::ListItem { marker, plain, .. } if marker == "•" && plain.contains("🖼 Image") && plain.contains("https://github.com/51hhh/Clippy")
        ));
    }

    #[test]
    fn markdown_preserves_table_order_and_column_alignment() {
        let doc = markdown(
            "Before\n\n| Name | Qty | Note |\n| :--- | ---: | :---: |\n| 剪贴板 | 42 | **bold** |\n\nAfter",
        )
        .unwrap();
        let [Block::Text { body: before, .. }, Block::Table { columns: 3, rows }, Block::Text { body: after, .. }] =
            doc.blocks.as_slice()
        else {
            panic!("expected text, table, and trailing text");
        };
        assert_eq!(before, &styled("Before").unwrap());
        assert_eq!(after, &styled("After").unwrap());
        assert_eq!(rows.len(), 2);
        assert!(rows[0].iter().all(|cell| cell.heading));
        assert!(rows[1].iter().all(|cell| !cell.heading && cell.span == 1));
        assert_eq!(rows[1][0].body, styled("剪贴板").unwrap());
        assert_eq!(rows[1][2].body, styled("**bold**").unwrap());
        assert_eq!(rows[1][0].alignment, RichAlignment::Left);
        assert_eq!(rows[1][1].alignment, RichAlignment::Right);
        assert_eq!(rows[1][2].alignment, RichAlignment::Center);
    }

    #[test]
    fn html_preserves_column_spans_and_keeps_cell_resources_inert() {
        let doc = html(concat!(
            "<p>Before</p><table><caption>表格说明</caption><tr><th colspan='2'>Header</th></tr>",
            "<tr><td align='RIGHT'><b>42</b><img src='https://example.test/pixel'>",
            "<script>not shown</script></td><td>剪贴板 &amp; 🦀</td></tr></table><p>After</p>"
        ))
        .unwrap();
        let [Block::Text { body: before, .. }, Block::Text { body: caption, .. }, Block::Table { columns: 2, rows }, Block::Text { body: after, .. }] =
            doc.blocks.as_slice()
        else {
            panic!("expected text, caption, table, and trailing text");
        };
        assert_eq!(before, &styled("Before").unwrap());
        assert_eq!(caption, &styled("表格说明").unwrap());
        assert_eq!(after, &styled("After").unwrap());
        assert_eq!(rows[0].len(), 1);
        assert!(rows[0][0].heading);
        assert_eq!(rows[0][0].span, 2);
        assert_eq!(rows[1][0].body, styled("**42**").unwrap());
        assert_eq!(rows[1][0].alignment, RichAlignment::Right);
        assert_eq!(rows[1][1].body, styled("剪贴板 & 🦀").unwrap());
    }

    #[test]
    fn oversized_or_unsupported_tables_keep_the_plain_preview_available() {
        let html_rows = "<tr><td>a</td></tr>".repeat(MAX_TABLE_CELLS + 1);
        assert!(html(&format!("<table>{html_rows}</table>")).is_none());
        let header = "| a ".repeat(MAX_TABLE_COLUMNS + 1);
        let rule = "| --- ".repeat(MAX_TABLE_COLUMNS + 1);
        assert!(markdown(&format!("{header}|\n{rule}|")).is_none());
        assert!(html("<table><tr><td rowspan=2>a</td></tr></table>").is_none());
        assert!(html("<table><tr><td><table></table></td></tr></table>").is_none());
    }

    #[test]
    fn shared_preview_edge_case_corpus_enforces_classification_and_safety_invariants() {
        let root: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/preview-edge-cases.json"
        ))
        .expect("preview-edge-cases.json is valid JSON");
        let cases = root.as_array().expect("corpus must be a JSON array");

        let block_kind_name = |block: &Block| match block {
            Block::Text { .. } => "text",
            Block::Heading { .. } => "heading",
            Block::Quote { .. } => "quote",
            Block::ListItem { .. } => "list-item",
            Block::Divider => "divider",
            Block::Code { .. } => "code",
            Block::Table { .. } => "table",
            Block::KvCard { .. } => "kv-card",
            Block::ColorCard { .. } => "color-card",
        };

        for case in cases {
            let name = case["name"].as_str().expect("case name");
            let mode = case["mode"].as_str().expect("case mode");
            let input = case["input"].as_str().expect("case input");
            let expected_badge = case["expected_badge"].as_str();
            let expected_first_block = case["expected_first_block"].as_str();
            let must_contain_raw_text = case["must_contain_raw_text"].as_bool().unwrap_or(false);

            match mode {
                "text_classified" => {
                    let result = text_classified(input);
                    let actual_badge = result.as_ref().map(|(badge, _)| *badge);
                    assert_eq!(actual_badge, expected_badge, "badge mismatch for {name}");
                    if let Some(expected_block) = expected_first_block {
                        let (_, doc) = result.expect("expected structured document");
                        let first = doc.blocks.first().expect("at least one block");
                        assert_eq!(
                            block_kind_name(first),
                            expected_block,
                            "block kind mismatch for {name}"
                        );
                        if must_contain_raw_text {
                            match first {
                                Block::KvCard { raw_text, .. } => {
                                    assert_eq!(
                                        raw_text, input,
                                        "raw_text truncated or modified for {name}"
                                    );
                                }
                                other => panic!(
                                    "expected kv-card for raw_text check on {name}, got {}",
                                    block_kind_name(other)
                                ),
                            }
                        }
                    } else {
                        assert!(result.is_none(), "expected fallback plain text for {name}");
                    }
                }
                "markdown_inert" => {
                    let doc = markdown(input).expect("markdown renders safely");
                    if let Some(expected_block) = expected_first_block {
                        assert_eq!(
                            block_kind_name(doc.blocks.first().expect("first block")),
                            expected_block,
                            "markdown first block mismatch for {name}"
                        );
                    }
                    assert!(
                        doc.blocks
                            .iter()
                            .any(|b| matches!(b, Block::ListItem { .. })),
                        "quote-followed-by-list lost list items for {name}"
                    );
                }
                other => panic!("unsupported corpus mode: {other}"),
            }
        }
    }
}
