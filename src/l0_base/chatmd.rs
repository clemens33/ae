//! The Markdown subset a chat reply may use, read once for every surface:
//! `ae web` turns [`read`] into page elements, and the plain surfaces, Telegram
//! and the terminal chat, print [`plain`].
//!
//! PURE. No I/O, no world read.
//!
//! The subset is paragraphs, bold, italic, inline code, code blocks, bullet and
//! numbered lists, links to `http` and `https` addresses, and `#` headings of
//! levels 1 to 3. Everything else stays literal source text: deeper and
//! underlined headings, quotes, tables, strikethrough, rules, HTML, images,
//! reference links and every other destination. A list or a quote that holds a
//! reference definition is literal too, and none of its links is offered: the
//! parser leaves no event for a definition. The tree's vocabulary is closed and
//! each of its strings is text, never markup.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, LinkType, Options, Parser, Tag};

/// The deepest nesting of blocks and inline marks a tree holds.
pub const MAX_DEPTH: usize = 32;
/// The most nodes a tree holds.
pub const MAX_NODES: usize = 20_000;

/// A run of text of the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leaf {
    /// The text.
    pub text: String,
    /// The byte of the body where `text` stands unchanged, when it does.
    pub at: Option<usize>,
}

/// What a line of a tree holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inline {
    /// Text, shown as it is.
    Text(Leaf),
    /// Bold.
    Strong(Vec<Inline>),
    /// Italic.
    Emphasis(Vec<Inline>),
    /// Inline code.
    Code(Leaf),
    /// A link the body wrote, to an `http` or `https` address.
    Link {
        /// The address: printable ASCII that starts with the scheme.
        href: String,
        /// The label.
        content: Vec<Inline>,
    },
}

/// A block of a tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// A paragraph, or literal source.
    Paragraph(Vec<Inline>),
    /// A heading of level 1 to 3.
    Heading(Vec<Inline>),
    /// A code block: text only.
    Code(Vec<Inline>),
    /// A bullet list, each item its blocks.
    Bullets(Vec<Vec<Block>>),
    /// A numbered list from its first number, each item its blocks.
    Numbered(u64, Vec<Vec<Block>>),
}

/// What [`read`] makes of a body.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reading {
    /// The tree. `None` when the body is to be shown as it stands: it uses
    /// nothing of the subset, or it is past a bound.
    pub blocks: Option<Vec<Block>>,
    /// The byte ranges of the body that no surface may offer as a link: refused
    /// links, images and reference definitions.
    pub inert: Vec<Range<usize>>,
}

/// `body` as a tree of the subset.
#[must_use]
pub fn read(body: &str) -> Reading {
    if !marked(body) {
        return Reading::default();
    }
    let walked = walk(body);
    Reading {
        blocks: walked.blocks,
        inert: walked.inert,
    }
}

/// `body` without the marks of the subset: the delimiters of bold, italic and
/// code, the fence lines, the `#` of a heading and the brackets of a link, whose
/// address then follows its label. Every other byte stays, list markers and all
/// literal source included. Borrowed when nothing is marked.
#[must_use]
pub fn plain(body: &str) -> Cow<'_, str> {
    if !marked(body) {
        return Cow::Borrowed(body);
    }
    let mut edits = walk(body).edits;
    if edits.is_empty() {
        return Cow::Borrowed(body);
    }
    edits.sort_by_key(|(range, _)| (range.start, range.end));
    let mut out = String::with_capacity(body.len());
    let mut done = 0;
    for (range, new) in edits {
        let Some(kept) = body.get(done..range.start) else {
            continue;
        };
        out.push_str(kept);
        out.push_str(new);
        done = range.end;
    }
    out.push_str(body.get(done..).unwrap_or_default());
    Cow::Owned(out)
}

/// Whether `address` is an `http` or `https` address, its scheme in any case.
#[must_use]
pub fn is_web(address: &str) -> bool {
    ["https://", "http://"].into_iter().any(|scheme| {
        address.len() > scheme.len()
            && (address.get(..scheme.len())).is_some_and(|head| head.eq_ignore_ascii_case(scheme))
    })
}

/// Whether `body` holds a byte or a line start that some construct needs. A
/// body without one is not parsed.
#[must_use]
pub fn marked(body: &str) -> bool {
    let byte = |byte| matches!(byte, b'*' | b'_' | b'`' | b'~' | b'[' | b'<' | b'#');
    body.bytes().any(byte)
        || body.lines().any(|line| {
            let rest = line.trim_start_matches([' ', '\t']);
            let indent = line.len() - rest.len();
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            !rest.is_empty()
                && (indent >= 4
                    || line.starts_with('\t')
                    || rest.starts_with(['-', '+'])
                    || (digits > 0 && matches!(rest.as_bytes().get(digits), Some(b'.' | b')'))))
        })
}

/// The address a link of `kind` to `dest` may open: an inline or `<…>` link to
/// an `http` or `https` address. Every non-ASCII byte is percent-encoded; a
/// space or a control character refuses the link.
fn href(kind: LinkType, dest: &str) -> Option<String> {
    if !matches!(kind, LinkType::Inline | LinkType::Autolink) || !is_web(dest) {
        return None;
    }
    let mut out = String::with_capacity(dest.len());
    for ch in dest.chars() {
        if ch.is_whitespace() || ch.is_control() {
            return None;
        }
        if ch.is_ascii() {
            out.push(ch);
        } else {
            for byte in ch.encode_utf8(&mut [0; 4]).bytes() {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    Some(out)
}

/// An open construct of the subset.
enum Kind {
    Root,
    Paragraph,
    Heading,
    Strong,
    Emphasis,
    Link(String, LinkType),
    /// A code block, and whether fences open it.
    Code(bool),
    List(Option<u64>),
    Item,
}

struct Frame {
    kind: Kind,
    range: Range<usize>,
    /// Where the last construct inside ends: the closing marks follow it.
    inner_end: usize,
    /// Whether it holds a character that is not white space.
    visible: bool,
    inline: Vec<Inline>,
    blocks: Vec<Block>,
    items: Vec<Vec<Block>>,
}

impl Frame {
    fn new(kind: Kind, range: Range<usize>) -> Self {
        Self {
            kind,
            inner_end: range.start,
            range,
            visible: false,
            inline: Vec::new(),
            blocks: Vec::new(),
            items: Vec::new(),
        }
    }

    /// Close the inline run as a paragraph: the text of a tight list item.
    fn settle(&mut self) {
        if !self.inline.is_empty() {
            let run = std::mem::take(&mut self.inline);
            self.blocks.push(Block::Paragraph(run));
        }
    }
}

/// What one pass over a body yields.
struct Walked {
    blocks: Option<Vec<Block>>,
    inert: Vec<Range<usize>>,
    edits: Vec<(Range<usize>, &'static str)>,
}

struct Walk<'a> {
    body: &'a str,
    /// The open constructs, the document first.
    open: Vec<Frame>,
    /// How many starts deep the walk is inside literal source.
    skip: usize,
    nodes: usize,
    /// Past a bound: no node is added and there is no tree.
    over: bool,
    /// Whether the body uses anything of the subset.
    formatted: bool,
    /// The ranges of the document's own blocks, in order.
    roots: Vec<Range<usize>>,
    /// Whether the body holds a reference definition.
    defines: bool,
    inert: Vec<Range<usize>>,
    edits: Vec<(Range<usize>, &'static str)>,
}

fn walk(body: &str) -> Walked {
    let mut walk = Walk {
        body,
        open: vec![Frame::new(Kind::Root, 0..body.len())],
        skip: 0,
        nodes: 0,
        over: false,
        formatted: false,
        roots: Vec::new(),
        defines: false,
        inert: Vec::new(),
        edits: Vec::new(),
    };
    let events = Parser::new_ext(body, options()).into_offset_iter();
    // The first definition of each label: the parser's first pass names them.
    let defined: Vec<Range<usize>> = events
        .reference_definitions()
        .iter()
        .map(|(_, definition)| definition.span.clone())
        .collect();
    walk.defines = !defined.is_empty();
    for (event, range) in events {
        walk.event(event, range);
    }
    walk.finish(defined)
}

/// The parser's extensions: the constructs it must see to keep them literal.
fn options() -> Options {
    Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH
}

impl Walk<'_> {
    fn event(&mut self, event: Event<'_>, range: Range<usize>) {
        if self.skip > 0 {
            match event {
                Event::Start(tag) => {
                    self.skip += 1;
                    self.refused(&tag, &range);
                }
                Event::End(_) => self.skip -= 1,
                _ => {}
            }
            return;
        }
        if !matches!(event, Event::End(_)) {
            if self.open.len() == 1 {
                self.roots.push(range.clone());
            }
            if let Some(top) = self.open.last_mut() {
                top.inner_end = top.inner_end.max(range.end);
            }
        }
        match event {
            Event::Start(tag) => self.start(&tag, range),
            Event::End(_) => self.end(),
            Event::Text(text) => {
                let leaf = self.leaf(&text, range.start, range.end);
                self.text(leaf);
            }
            Event::Code(text) => self.code(&text, &range),
            Event::SoftBreak | Event::HardBreak => {
                let leaf = self.leaf("\n", range.start, range.end);
                self.text(leaf);
            }
            Event::Rule => self.literal_block(range),
            _ => self.literal_inline(range),
        }
    }

    fn start(&mut self, tag: &Tag<'_>, range: Range<usize>) {
        let kind = match tag {
            Tag::Paragraph => Kind::Paragraph,
            Tag::Heading {
                level: HeadingLevel::H1 | HeadingLevel::H2 | HeadingLevel::H3,
                ..
            } if self.hashes(&range).is_some() => Kind::Heading,
            Tag::CodeBlock(block) => {
                let fenced = matches!(block, CodeBlockKind::Fenced(_));
                if fenced {
                    self.open_fence(&range);
                }
                Kind::Code(fenced)
            }
            // A definition inside a list or a quote leaves no event, and a
            // repeated label has no span: such a block is shown as its source,
            // and none of its links is offered.
            Tag::List(_) | Tag::BlockQuote(_) if self.holds_definition(&range) => {
                self.inert.push(range.clone());
                return self.skipped(tag, range, false);
            }
            Tag::List(first) => Kind::List(*first),
            Tag::Item => Kind::Item,
            Tag::Strong => Kind::Strong,
            Tag::Emphasis => Kind::Emphasis,
            Tag::Link {
                link_type,
                dest_url,
                ..
            } => match href(*link_type, dest_url) {
                Some(href) => Kind::Link(href, *link_type),
                None => return self.skipped(tag, range, true),
            },
            Tag::Image { .. } | Tag::Strikethrough => return self.skipped(tag, range, true),
            _ => return self.skipped(tag, range, false),
        };
        match &kind {
            Kind::Strong => self.unwrap_marks(&range, 2, b"*_"),
            Kind::Emphasis => self.unwrap_marks(&range, 1, b"*_"),
            _ => {}
        }
        if matches!(kind, Kind::Code(_) | Kind::List(_))
            && let Some(top) = self.open.last_mut()
        {
            top.settle();
        }
        self.open.push(Frame::new(kind, range));
        self.over |= self.open.len() > MAX_DEPTH;
    }

    /// Show the construct `tag` opens as its source, and pass over its inside.
    fn skipped(&mut self, tag: &Tag<'_>, range: Range<usize>, inline: bool) {
        self.refused(tag, &range);
        self.skip = 1;
        if inline {
            self.literal_inline(range);
        } else {
            self.literal_block(range);
        }
    }

    /// Keep a link or an image shown as source from being offered as a link.
    fn refused(&mut self, tag: &Tag<'_>, range: &Range<usize>) {
        let refused = match tag {
            Tag::Image { .. } => true,
            Tag::Link {
                link_type,
                dest_url,
                ..
            } => href(*link_type, dest_url).is_none(),
            _ => false,
        };
        if refused {
            self.inert.push(range.clone());
        }
    }

    fn end(&mut self) {
        if self.open.len() < 2 {
            return;
        }
        let Some(mut frame) = self.open.pop() else {
            return;
        };
        if let Some(parent) = self.open.last_mut() {
            parent.visible |= frame.visible;
        }
        let range = frame.range.clone();
        match frame.kind {
            Kind::Root => {}
            Kind::Paragraph => self.block(Block::Paragraph(frame.inline)),
            Kind::Heading if !frame.visible => self.literal_block(range),
            Kind::Heading => {
                self.edits
                    .extend(self.hashes(&range).map(|hashes| (hashes, "")));
                self.close_heading(frame.inner_end, &range);
                self.formatted = true;
                self.block(Block::Heading(frame.inline));
            }
            Kind::Strong => self.mark(Inline::Strong(frame.inline)),
            Kind::Emphasis => self.mark(Inline::Emphasis(frame.inline)),
            Kind::Link(..) if !frame.visible => {
                self.inert.push(range.clone());
                self.literal_inline(range);
            }
            Kind::Link(href, kind) => {
                self.unwrap_link(kind, frame.inner_end, &range);
                self.mark(Inline::Link {
                    href,
                    content: frame.inline,
                });
            }
            Kind::Code(fenced) => {
                if fenced {
                    self.close_fence(frame.inner_end, &range);
                }
                self.formatted = true;
                self.block(Block::Code(frame.inline));
            }
            Kind::Item => {
                frame.settle();
                if self.room()
                    && let Some(list) = self.open.last_mut()
                {
                    list.items.push(frame.blocks);
                }
            }
            Kind::List(first) => {
                self.formatted = true;
                self.block(match first {
                    Some(first) => Block::Numbered(first, frame.items),
                    None => Block::Bullets(frame.items),
                });
            }
        }
    }

    /// Whether one more node fits the bounds.
    fn room(&mut self) -> bool {
        self.nodes += 1;
        self.over |= self.nodes > MAX_NODES;
        !self.over
    }

    fn block(&mut self, block: Block) {
        if self.room()
            && let Some(top) = self.open.last_mut()
        {
            top.settle();
            top.blocks.push(block);
        }
    }

    fn mark(&mut self, inline: Inline) {
        self.formatted = true;
        if self.room()
            && let Some(top) = self.open.last_mut()
        {
            top.inline.push(inline);
        }
    }

    /// `text`, standing at byte `from` when the body reads the same there.
    fn leaf(&self, text: &str, from: usize, to: usize) -> Leaf {
        let same = self.body.get(from..to) == Some(text);
        Leaf {
            text: text.to_owned(),
            at: same.then_some(from),
        }
    }

    /// Add `leaf`, joining it to the text before it when the two stand side by
    /// side in the body.
    fn text(&mut self, leaf: Leaf) {
        let Some(top) = self.open.last_mut() else {
            return;
        };
        top.visible |= !leaf.text.trim().is_empty();
        if let Some(Inline::Text(last)) = top.inline.last_mut()
            && let (Some(before), Some(at)) = (last.at, leaf.at)
            && before + last.text.len() == at
        {
            last.text.push_str(&leaf.text);
            return;
        }
        if self.room()
            && let Some(top) = self.open.last_mut()
        {
            top.inline.push(Inline::Text(leaf));
        }
    }

    fn literal_inline(&mut self, range: Range<usize>) {
        if let Some(source) = self.body.get(range.clone()) {
            let leaf = self.leaf(source, range.start, range.end);
            self.text(leaf);
        }
    }

    fn literal_block(&mut self, range: Range<usize>) {
        let source = self.body.get(range.clone()).unwrap_or_default();
        let source = source.trim_end_matches(['\n', '\r']);
        let leaf = self.leaf(source, range.start, range.start + source.len());
        self.block(Block::Paragraph(vec![Inline::Text(leaf)]));
    }

    fn code(&mut self, text: &str, range: &Range<usize>) {
        let source = self.body.get(range.clone()).unwrap_or_default();
        let ticks = source.bytes().take_while(|byte| *byte == b'`').count();
        let (from, to) = (range.start + ticks, range.end.saturating_sub(ticks));
        let inner = self.body.get(from..to).unwrap_or_default();
        let leaf = if inner.strip_prefix(' ').and_then(|it| it.strip_suffix(' ')) == Some(text) {
            self.leaf(text, from + 1, to.saturating_sub(1))
        } else {
            self.leaf(text, from, to)
        };
        self.unwrap_marks(range, ticks, b"`");
        if let Some(top) = self.open.last_mut() {
            top.visible |= !text.trim().is_empty();
        }
        self.mark(Inline::Code(leaf));
    }

    /// Drop `width` bytes of `marks` from both ends of `range`.
    fn unwrap_marks(&mut self, range: &Range<usize>, width: usize, marks: &[u8]) {
        let (Some(head), Some(tail)) =
            (range.start.checked_add(width), range.end.checked_sub(width))
        else {
            return;
        };
        let marked = |from, to| {
            (self.body.as_bytes().get(from..to))
                .is_some_and(|run| run.iter().all(|byte| marks.contains(byte)))
        };
        if width > 0 && head <= tail && marked(range.start, head) && marked(tail, range.end) {
            self.edits.push((range.start..head, ""));
            self.edits.push((tail..range.end, ""));
        }
    }

    /// The opening `#` run of the heading at `range` and the space after it;
    /// `None` for a heading the next line underlines.
    fn hashes(&self, range: &Range<usize>) -> Option<Range<usize>> {
        let source = self.body.get(range.clone())?;
        let run = source.bytes().take_while(|byte| *byte == b'#').count();
        let rest = source.get(run..)?;
        let after = rest.trim_start_matches([' ', '\t']);
        let spaced = rest.len() > after.len() || rest.starts_with(['\n', '\r']) || rest.is_empty();
        (run > 0 && spaced).then(|| range.start..range.start + source.len() - after.len())
    }

    /// Drop the closing `#` run of a heading whose text ends at `inner_end`.
    fn close_heading(&mut self, inner_end: usize, range: &Range<usize>) {
        let tail = self.body.get(inner_end..range.end).unwrap_or_default();
        let tail = tail.trim_end();
        if !tail.is_empty() && tail.trim_start().bytes().all(|byte| byte == b'#') {
            self.edits.push((inner_end..inner_end + tail.len(), ""));
        }
    }

    /// Drop the brackets of a link: `[label](address)` reads `label (address)`,
    /// `<address>` reads `address`.
    fn unwrap_link(&mut self, kind: LinkType, inner_end: usize, range: &Range<usize>) {
        if kind == LinkType::Autolink {
            self.unwrap_marks(range, 1, b"<>");
            return;
        }
        let tail = self.body.get(inner_end..range.end).unwrap_or_default();
        if let Some(close) = tail.find("](") {
            let close = inner_end + close;
            self.edits.push((range.start..range.start + 1, ""));
            self.edits.push((close..close + 2, " ("));
        }
    }

    /// Drop the opening line of the fenced code block at `range`, a list marker
    /// before the fence excepted.
    fn open_fence(&mut self, range: &Range<usize>) {
        let source = self.body.get(range.clone()).unwrap_or_default();
        if !source.starts_with(['`', '~']) {
            return;
        }
        let head = self.body.get(..range.start).unwrap_or_default();
        let start = head.rfind('\n').map_or(0, |end| end + 1);
        let first = source.find('\n');
        let alone = (head.get(start..)).is_some_and(|before| before.trim().is_empty());
        let opening = if alone {
            start..first.map_or(range.end, |end| range.start + end + 1)
        } else {
            range.start..first.map_or(range.end, |end| range.start + end)
        };
        self.edits.push((opening, ""));
    }

    /// Drop the closing line of the fenced code block at `range`, whose code
    /// ends at `code_end`: what the parser consumed after the code. A block no
    /// fence closes has none, whatever its last line looks like.
    fn close_fence(&mut self, code_end: usize, range: &Range<usize>) {
        let source = self.body.get(range.clone()).unwrap_or_default();
        if !source.starts_with(['`', '~']) {
            return;
        }
        let opened = source
            .find('\n')
            .map_or(range.end, |end| range.start + end + 1);
        let from = code_end.max(opened);
        let after = self.body.get(from..range.end).unwrap_or_default();
        let Some(fence) = after.find(['`', '~']) else {
            return;
        };
        let head = after.get(..fence).unwrap_or_default();
        let line = head.rfind('\n').map_or(0, |end| end + 1);
        let end = from + after.trim_end().len();
        let rest = self.body.get(end..).unwrap_or_default();
        let newline = ["\r\n", "\n"]
            .into_iter()
            .find(|newline| rest.starts_with(newline))
            .map_or(0, str::len);
        self.edits.push((from + line..end + newline, ""));
    }

    /// Whether the document block that opens at `range` holds a reference
    /// definition. The parser names only the first of a label in a text, so
    /// the block is read by itself, from the start of its first line; the
    /// blocks of a document are disjoint, so this reads a body once more at
    /// the most.
    fn holds_definition(&self, range: &Range<usize>) -> bool {
        if !self.defines || self.open.len() != 1 {
            return false;
        }
        let head = self.body.get(..range.start).unwrap_or_default();
        let start = head.rfind('\n').map_or(0, |end| end + 1);
        self.body.get(start..range.end).is_some_and(|source| {
            source.contains("]:")
                && (Parser::new_ext(source, options()).reference_definitions())
                    .iter()
                    .next()
                    .is_some()
        })
    }

    /// The tree and the rest of the pass, once every event is read. `defined`
    /// names the reference definitions, which no event shows.
    fn finish(mut self, defined: Vec<Range<usize>>) -> Walked {
        let mut gaps = Vec::new();
        let mut done = 0;
        let ends = self.body.len()..self.body.len();
        for (index, root) in self.roots.iter().chain([&ends]).enumerate() {
            let gap = self
                .body
                .get(done..root.start.max(done))
                .unwrap_or_default();
            let source = gap.trim();
            if !source.is_empty() {
                let from = done + (gap.len() - gap.trim_start().len());
                gaps.push((index, from..from + source.len()));
            }
            done = done.max(root.end);
        }
        let mut blocks = self.open.drain(..).next().map(|root| root.blocks);
        for (added, (index, range)) in gaps.into_iter().enumerate() {
            let leaf = self.leaf(
                self.body.get(range.clone()).unwrap_or_default(),
                range.start,
                range.end,
            );
            if let Some(blocks) = &mut blocks {
                let at = (index + added).min(blocks.len());
                blocks.insert(at, Block::Paragraph(vec![Inline::Text(leaf)]));
            }
            self.inert.push(range);
        }
        self.inert.extend(defined);
        Walked {
            blocks: blocks.filter(|_| self.formatted && !self.over),
            inert: self.inert,
            edits: self.edits,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Block, Inline, Leaf, MAX_DEPTH, MAX_NODES, Reading, marked, plain, read};

    fn blocks(body: &str) -> Vec<Block> {
        read(body)
            .blocks
            .unwrap_or_else(|| panic!("a tree for {body:?}"))
    }

    fn text(text: &str, at: usize) -> Inline {
        Inline::Text(Leaf {
            text: text.to_owned(),
            at: Some(at),
        })
    }

    /// Every string of `blocks`, and every address of a link.
    fn strings(blocks: &[Block], text: &mut String, links: &mut Vec<String>) {
        fn run(inline: &[Inline], text: &mut String, links: &mut Vec<String>) {
            for one in inline {
                match one {
                    Inline::Text(leaf) | Inline::Code(leaf) => text.push_str(&leaf.text),
                    Inline::Strong(inner) | Inline::Emphasis(inner) => run(inner, text, links),
                    Inline::Link { href, content } => {
                        links.push(href.clone());
                        run(content, text, links);
                    }
                }
            }
        }
        for block in blocks {
            match block {
                Block::Paragraph(inline) | Block::Heading(inline) | Block::Code(inline) => {
                    run(inline, text, links);
                }
                Block::Bullets(items) | Block::Numbered(_, items) => {
                    for item in items {
                        strings(item, text, links);
                    }
                }
            }
            text.push('\n');
        }
    }

    fn shown(body: &str) -> (String, Vec<String>) {
        let (mut text, mut links) = (String::new(), Vec::new());
        strings(&blocks(body), &mut text, &mut links);
        (text, links)
    }

    #[test]
    fn the_subset_is_read_and_its_marks_are_dropped() {
        let body =
            "## Title ##\n\n**bold** *it* `co de`\n\n- one\n- two\n\n3) three\n\n```sh\nls\n```\n";
        assert_eq!(
            plain(body),
            "Title\n\nbold it co de\n\n- one\n- two\n\n3) three\n\nls\n"
        );
        let tree = blocks(body);
        assert_eq!(tree[0], Block::Heading(vec![text("Title", 3)]));
        assert!(matches!(&tree[1], Block::Paragraph(line) if line.len() == 5));
        assert!(matches!(&tree[2], Block::Bullets(items) if items.len() == 2));
        assert!(matches!(&tree[3], Block::Numbered(3, items) if items.len() == 1));
        assert!(matches!(&tree[4], Block::Code(code) if code.len() == 1));
    }

    #[test]
    fn a_literal_block_is_passed_whole_and_what_follows_it_is_read() {
        assert_eq!(
            blocks("> *x* y\n\n**b**"),
            [
                Block::Paragraph(vec![text("> *x* y", 0)]),
                Block::Paragraph(vec![Inline::Strong(vec![text("b", 11)])]),
            ]
        );
    }

    #[test]
    fn a_tight_item_keeps_its_text_before_its_inner_list_and_a_break_is_one_line_end() {
        assert_eq!(
            blocks("- **a** b\n  - c"),
            [Block::Bullets(vec![vec![
                Block::Paragraph(vec![Inline::Strong(vec![text("a", 4)]), text(" b", 7)]),
                Block::Bullets(vec![vec![Block::Paragraph(vec![text("c", 14)])]]),
            ]])]
        );
        assert_eq!(shown("**a**\\\nb  \nc\nd").0, "a\nb\nc\nd\n");
    }

    #[test]
    fn a_code_span_names_where_its_text_stands_and_is_a_label_of_its_own() {
        let code = |text: &str, at: usize| {
            Inline::Code(Leaf {
                text: text.to_owned(),
                at: Some(at),
            })
        };
        assert_eq!(blocks("` a `"), [Block::Paragraph(vec![code("a", 2)])]);
        assert_eq!(
            blocks("[`x`](https://a.example)"),
            [Block::Paragraph(vec![Inline::Link {
                href: "https://a.example".to_owned(),
                content: vec![code("x", 2)],
            }])]
        );
    }

    #[test]
    fn a_link_keeps_its_address_in_plain_text() {
        let body = "see [the *page*](https://example.invalid/a_b) or <http://example.invalid>";
        assert_eq!(
            plain(body),
            "see the page (https://example.invalid/a_b) or http://example.invalid"
        );
        assert_eq!(
            shown(body).1,
            ["https://example.invalid/a_b", "http://example.invalid"]
        );
        assert_eq!(
            shown("[x](HTTPS://example.invalid/\u{fc})").1,
            ["HTTPS://example.invalid/%C3%BC"]
        );
        // A label that ends before the indentation of its closing line.
        assert_eq!(
            plain("- [a\n  ](https://a.example)"),
            "- a\n   (https://a.example)"
        );
    }

    #[test]
    fn everything_outside_the_subset_stays_literal_and_a_refused_link_is_inert() {
        for refused in [
            "[x](javascript:alert)",
            "[x](data:text/html,1)",
            "[x](/file/etc/hosts)",
            "[x](//example.invalid/page)",
            "[x](mailto:a@example.invalid)",
            "![x](https://example.invalid/i.png)",
            "[x](<https://example.invalid/a b>)",
            "[](https://example.invalid)",
            "[x](https:)",
        ] {
            let body = format!("**k** {refused}");
            let (seen, links) = shown(&body);
            assert!(seen.contains(refused), "{refused} in {seen:?}");
            assert!(links.is_empty(), "{refused} gave {links:?}");
            assert_eq!(plain(&body), format!("k {refused}"));
            let reading = read(&body);
            let inert = reading.inert.first().and_then(|it| body.get(it.clone()));
            assert_eq!(inert, Some(refused));
        }
        for kept in [
            "#### four **x**",
            "> quoted **x**",
            "| a | **b** |\n| --- | --- |\n| c | d |",
            "<div onclick=x>\n**x**\n</div>",
            "title **x**\n---",
            "***",
        ] {
            let body = format!("*k*\n\n{kept}");
            assert!(shown(&body).0.contains(kept), "{kept:?}");
            assert_eq!(plain(&body), format!("k\n\n{kept}"));
        }
        // A heading the next line underlines stays as written when indented.
        assert_eq!(read("   title\n===").blocks, None);
        for inline in ["~~gone~~", "<b onclick=x>", "<a@example.invalid>"] {
            assert!(
                shown(&format!("*k* {inline}")).0.contains(inline),
                "{inline}"
            );
        }
    }

    #[test]
    fn a_reference_definition_stays_visible_and_inert() {
        let body = "**k** [a]\n\n[a]: /file/x/y\n[a]: /file/x/z";
        let (seen, links) = shown(body);
        assert!(seen.contains("[a]: /file/x/y\n[a]: /file/x/z"), "{seen:?}");
        assert!(seen.contains("[a]"));
        assert!(links.is_empty());
        assert!(read(body).inert.iter().any(|it| it.contains(&15)));
        // Each definition stands where it was written.
        assert_eq!(
            shown("[a]: /x\n\n**k**\n\n[b]: /y").0,
            "[a]: /x\nk\n[b]: /y\n"
        );
    }

    #[test]
    fn a_definition_in_a_list_below_a_leading_line_end_offers_no_link() {
        let reading = read("\n- [a]: /file/x/y");
        assert!(reading.inert.iter().any(|it| it.contains(&8)));
    }

    #[test]
    fn a_list_keeps_its_marks_beside_a_definition_of_the_document() {
        let body = "- **k**\n\n[a]: /file/x/y";
        let tree = blocks(body);
        assert!(matches!(&tree[0], Block::Bullets(items) if items.len() == 1));
        assert_eq!(tree[1], Block::Paragraph(vec![text("[a]: /file/x/y", 9)]));
        assert_eq!(plain(body), "- k\n\n[a]: /file/x/y");
        assert!(read(body).inert.iter().any(|it| it.contains(&14)));
    }

    #[test]
    fn a_block_that_only_writes_the_marker_of_a_definition_keeps_its_marks() {
        let body = "[a]: /file/x/y\n\n- **k** `token]:` /file/x/w\n- see [1]: more";
        let tree = blocks(body);
        assert!(matches!(&tree[1], Block::Bullets(items) if items.len() == 2));
        let at = body.find("/file/x/w").unwrap_or_else(|| panic!("the link"));
        assert!(!read(body).inert.iter().any(|it| it.contains(&at)));
        assert_eq!(
            plain(body),
            "[a]: /file/x/y\n\n- k token]: /file/x/w\n- see [1]: more"
        );
    }

    #[test]
    fn a_block_that_holds_a_definition_is_shown_as_source_and_offers_no_link() {
        for hidden in [
            "- b\n\n  [a]: /file/x/z",
            "   -  b\n\n      [a]: /file/x/z",
            "> [a]: /file/x/z",
            "- > [a]: /file/x/z",
        ] {
            let body = format!("[a]: /file/x/y\n\n{hidden}\n\n**see** https://example.invalid");
            let (seen, _) = shown(&body);
            assert!(seen.contains(hidden.trim_start()), "{hidden:?} in {seen:?}");
            let inert = read(&body).inert;
            let offered = |part: &str| {
                let at = body.find(part).unwrap_or_else(|| panic!("{part}"));
                !inert.iter().any(|it| it.contains(&at))
            };
            assert!(!offered("/file/x/y"), "{hidden:?}");
            assert!(!offered("/file/x/z"), "{hidden:?}");
            assert!(offered("https://"), "{hidden:?}");
            assert_eq!(
                plain(&body),
                format!("[a]: /file/x/y\n\n{hidden}\n\nsee https://example.invalid")
            );
        }
        assert_eq!(blocks("> [a]: /x\n\n- **k** [b]").len(), 2);
        assert_eq!(read("> [a]: /x\n\n- **k** [b]").inert.len(), 2);
    }

    #[test]
    fn a_body_that_uses_nothing_of_the_subset_has_no_tree_and_no_edit() {
        for body in [
            "",
            "plain words, two\nlines",
            "\t\t\t\t",
            "a_b and 2 * 3",
            "[x](/a/b)",
            "#### four",
        ] {
            assert_eq!(read(body).blocks, None, "{body:?}");
            assert_eq!(plain(body), body);
        }
        assert!(!marked("plain words\nand 2 lines"));
        // Digits mark a list only before `.` or `)`, and neither does alone.
        assert!(!marked("2026 was long\n.hidden\n) closed"));
        assert_eq!(read("words"), Reading::default());
        assert_eq!(
            read("[x](/a/b)").inert.as_slice(),
            std::slice::from_ref(&(0..9))
        );
    }

    #[test]
    fn each_construct_alone_is_noticed() {
        for body in [
            "- a",
            "+ a",
            "* a",
            "7. a",
            "7) a",
            "    a",
            "\ta",
            "x\n  - y",
            "`c`",
            "~~~\na\n~~~",
            "# h",
            "*e*",
            "_e_",
            "<http://example.invalid>",
            "[a](http://example.invalid)",
        ] {
            assert!(read(body).blocks.is_some(), "{body:?}");
        }
        for body in ["2 - 3", "x1. a", "   a", "- ", "1.5 is more"] {
            assert_eq!(plain(body), body, "{body:?}");
        }
    }

    #[test]
    fn only_a_web_address_whole_and_printable_opens() {
        for refused in [
            "[x](http://)",
            "[x](https://)",
            "[x](httpx://example.invalid)",
            "[x](<https://example.invalid/a\u{80}b>)",
        ] {
            let body = format!("**k** {refused}");
            assert!(shown(&body).1.is_empty(), "{refused:?}");
            assert_eq!(plain(&body), format!("k {refused}"));
        }
        assert!(super::is_web("hTtPs://x"));
        assert!(!super::is_web("ftp://x"));
    }

    #[test]
    fn only_the_marks_of_a_heading_and_a_fence_are_dropped() {
        for (body, left) in [
            ("# C#", "C#"),
            ("## *x* ## ", "x "),
            ("###", "###"),
            ("#\tT", "T"),
            ("#tag\n===", "#tag\n==="),
            ("````\na\n```", "a\n```"),
            ("```\na\n~~~", "a\n~~~"),
            ("```\na\n    ```", "a\n    ```"),
            ("```\n```", ""),
            ("x\n\n```\n```", "x\n\n"),
            ("```\r\na\r\n```\r\nb", "a\r\nb"),
            ("  ```\n  a\n  ```\nb", "  a\nb"),
            ("***x***", "x"),
            ("__x__ and ``y``", "x and y"),
        ] {
            assert_eq!(plain(body), left, "{body:?}");
        }
    }

    #[test]
    fn text_split_by_the_parser_is_joined_where_it_stands_in_the_body() {
        let tree = blocks("**k** src/a_b_c.rs [x");
        assert!(
            matches!(&tree[0], Block::Paragraph(line) if line[1] == text(" src/a_b_c.rs [x", 5)),
            "{tree:?}"
        );
    }

    #[test]
    fn a_tree_past_a_bound_is_refused_but_its_refused_links_are_still_named() {
        let deep = format!("{}x [y](/a/b)", "- ".repeat(MAX_DEPTH));
        let wide = format!("{}\n\n[y](/a/b)", "*a* ".repeat(MAX_NODES));
        for body in [deep, wide] {
            let reading = read(&body);
            assert_eq!(reading.blocks, None);
            assert_eq!(reading.inert.len(), 1);
        }
        // At the bound exactly: the document, a list and an item for each
        // bullet, and the bold.
        let full = format!("{}**b**", "- ".repeat((MAX_DEPTH - 2) / 2));
        assert!(read(&full).blocks.is_some());
        // Two parts for each plain paragraph and four for the last one.
        let many = format!("{}**b** c", "a\n\n".repeat((MAX_NODES - 4) / 2));
        assert!(read(&many).blocks.is_some());
    }

    #[test]
    fn plain_keeps_a_fence_inside_a_list_item_readable() {
        assert_eq!(plain("- ```\n  a\n  ```\n- b"), "- \n  a\n- b");
        assert_eq!(
            plain("- ```\n  a\n      ```\n- b"),
            "- \n  a\n      ```\n- b"
        );
        assert_eq!(plain("```\nopen **x**"), "open **x**");
        assert_eq!(plain("    code **x**"), "    code **x**");
    }
}
