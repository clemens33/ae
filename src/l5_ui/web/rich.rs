//! The rich form of a served turn: the `md` value that shows its Markdown
//! subset ([`crate::chatmd`]), and which of the links found in it the page may
//! offer.
//!
//! `md` is a closed JSON vocabulary the page maps to elements of its own:
//! blocks `["p",run]`, `["h",run]`, `["pre",run]`, `["ul",[blocks]]` and
//! `["ol",first,[blocks]]`; a run holds strings, `["b",run]`, `["i",run]`,
//! `["code",run]`, `["a",href,run]` for a web address and `["f",href,run]` for a
//! file link. Every string is text.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::ops::Range;

use super::{chat, state};
use crate::chatmd::{self, Block, Inline, Leaf, Reading};
use crate::console::link::{self, Base};

/// The most served bytes of one rendered run of rows that are read as
/// Markdown, the newest rows first. One row of [`chat::BODY_MAX`] bytes fits it
/// many times over.
pub const PARSE_BUDGET: usize = 4 * 1024 * 1024;

/// What a link inside an unread turn cannot be told apart from.
const LINK_MARKS: [&str; 3] = ["](", "]:", "!["];

/// How the page reads one row's served text.
pub(super) enum Form {
    /// It is shown as it stands.
    Verbatim,
    /// It is an agent's turn that was read as Markdown.
    Read(Reading),
    /// It is an agent's turn past [`PARSE_BUDGET`]; `linkless` when it writes
    /// something that may be a refused link.
    Unread {
        /// Whether none of its links may be offered.
        linkless: bool,
    },
}

/// A link found in a served text, as the page may offer it.
pub(super) struct Offered {
    /// Its bytes in the text.
    pub range: Range<usize>,
    /// What the page opens: the file route for a file link, else the URL.
    pub href: String,
    /// Whether it is a file link.
    pub file: bool,
}

/// Whether a row of `kind` spoken by `who` is text an agent wrote, which the
/// page shows formatted. The owner's lines and ae's own notices are not.
fn written(kind: &str, who: &str) -> bool {
    match kind {
        "assistant" | "answer" | "card" | "past_card" => true,
        "said" => who != "ae",
        _ => false,
    }
}

/// The form of each of `rows`, oldest first, whose served texts are `texts`:
/// the newest agent turns that may hold Markdown are read until
/// [`PARSE_BUDGET`] is spent, and every older one stays unread.
pub(super) fn forms(rows: &[&chat::Row], texts: &[Cow<'_, str>]) -> Vec<Form> {
    let mut left = PARSE_BUDGET;
    let mut forms: Vec<Form> = rows
        .iter()
        .zip(texts)
        .rev()
        .map(|(row, text)| {
            if !written(&row.kind, &row.who) || !chatmd::marked(text) {
                return Form::Verbatim;
            }
            if let Some(rest) = left.checked_sub(text.len()) {
                left = rest;
                let mut reading = chatmd::read(text);
                joined(&mut reading.inert);
                Form::Read(reading)
            } else {
                left = 0;
                let linkless = LINK_MARKS.iter().any(|mark| text.contains(mark));
                Form::Unread { linkless }
            }
        })
        .collect();
    forms.reverse();
    forms
}

/// `ranges` in order with every overlap joined.
fn joined(ranges: &mut Vec<Range<usize>>) {
    ranges.sort_by_key(|range| range.start);
    ranges.dedup_by(|next, kept| {
        let overlaps = next.start <= kept.end;
        if overlaps {
            kept.end = kept.end.max(next.end);
        }
        overlaps
    });
}

impl Form {
    /// Whether the page may offer a link at `range` of the text: one that
    /// touches no refused link, image or reference definition.
    pub(super) fn offers(&self, range: &Range<usize>) -> bool {
        match self {
            Self::Verbatim => true,
            Self::Read(reading) => {
                let after = reading.inert.partition_point(|it| it.end <= range.start);
                (reading.inert.get(after)).is_none_or(|it| it.start >= range.end)
            }
            Self::Unread { linkless } => !linkless,
        }
    }

    /// The `md` value of the turn `text`, whose offered links are `links` in
    /// order, with paths resolved against `base`. `None` when the page shows
    /// the text as it stands: the turn was not read, has no tree, or its shown
    /// strings would spell what the served text masks or drops.
    pub(super) fn md(&self, text: &str, links: &[Offered], base: &Base) -> Option<String> {
        let Self::Read(Reading {
            blocks: Some(blocks),
            ..
        }) = self
        else {
            return None;
        };
        let mut writer = Writer {
            text,
            links,
            base,
            out: String::with_capacity(text.len().saturating_mul(2)),
            seen: String::with_capacity(text.len()),
            sound: true,
        };
        writer.blocks(blocks);
        (writer.sound && unchanged(&writer.seen)).then_some(writer.out)
    }
}

/// Whether the outbound text rule leaves `text` as it is.
fn unchanged(text: &str) -> bool {
    chat::plain(text, usize::MAX) == text
}

struct Writer<'a> {
    text: &'a str,
    links: &'a [Offered],
    base: &'a Base,
    out: String,
    /// Every string written, joined, so what the parser put together is judged
    /// whole.
    seen: String,
    sound: bool,
}

impl Writer<'_> {
    fn list<T>(&mut self, items: &[T], mut each: impl FnMut(&mut Self, &T)) {
        self.out.push('[');
        for (at, item) in items.iter().enumerate() {
            if at > 0 {
                self.out.push(',');
            }
            each(self, item);
        }
        self.out.push(']');
    }

    fn blocks(&mut self, blocks: &[Block]) {
        self.list(blocks, Self::block);
    }

    fn block(&mut self, block: &Block) {
        match block {
            Block::Paragraph(run) => self.node("p", run),
            Block::Heading(run) => self.node("h", run),
            Block::Code(run) => self.node("pre", run),
            Block::Bullets(items) => {
                self.out.push_str("[\"ul\",");
                self.list(items, |writer, item| writer.blocks(item));
                self.out.push(']');
            }
            Block::Numbered(first, items) => {
                let _ = write!(self.out, "[\"ol\",{first},");
                self.list(items, |writer, item| writer.blocks(item));
                self.out.push(']');
            }
        }
    }

    fn node(&mut self, name: &str, run: &[Inline]) {
        let _ = write!(self.out, "[\"{name}\",");
        self.run(run, true);
        self.out.push(']');
    }

    /// A run of inline nodes; `open` where a found link may become an anchor,
    /// which is everywhere but inside a link's label.
    fn run(&mut self, run: &[Inline], open: bool) {
        self.out.push('[');
        let mut first = true;
        for inline in run {
            match inline {
                Inline::Text(leaf) => self.leaf(leaf, open, &mut first),
                Inline::Strong(inner) => {
                    self.next(&mut first);
                    self.nested("b", inner, open);
                }
                Inline::Emphasis(inner) => {
                    self.next(&mut first);
                    self.nested("i", inner, open);
                }
                Inline::Code(leaf) => {
                    self.next(&mut first);
                    self.out.push_str("[\"code\",[");
                    self.leaf(leaf, open, &mut true);
                    self.out.push_str("]]");
                }
                Inline::Link { href, content } => {
                    self.next(&mut first);
                    self.anchor("a", href);
                    self.run(content, false);
                    self.out.push(']');
                }
            }
        }
        self.out.push(']');
    }

    fn next(&mut self, first: &mut bool) {
        if !std::mem::take(first) {
            self.out.push(',');
        }
    }

    fn nested(&mut self, name: &str, run: &[Inline], open: bool) {
        let _ = write!(self.out, "[\"{name}\",");
        self.run(run, open);
        self.out.push(']');
    }

    /// The start of an anchor node of kind `name` that opens `href`.
    fn anchor(&mut self, name: &str, href: &str) {
        self.sound &= unchanged(href);
        let _ = write!(self.out, "[\"{name}\",");
        state::string(&mut self.out, href);
        self.out.push(',');
    }

    fn string(&mut self, text: &str) {
        self.seen.push_str(text);
        state::string(&mut self.out, text);
    }

    /// The strings and anchors of `leaf`. A found link becomes an anchor only
    /// where the leaf reads as the served text does and holds the whole link;
    /// a web address that runs on into closing marks is read again without
    /// them.
    fn leaf(&mut self, leaf: &Leaf, open: bool, first: &mut bool) {
        let mut done = 0;
        if let Some(at) = leaf.at.filter(|_| open) {
            let end = at + leaf.text.len();
            let from = self.links.partition_point(|link| link.range.start < at);
            let links = self.links;
            for link in links.iter().skip(from) {
                if link.range.start >= end {
                    break;
                }
                let found = if link.range.end <= end {
                    Some((link.range.end, link.file, Cow::Borrowed(link.href.as_str())))
                } else {
                    self.cut(link, end)
                };
                let Some((to, file, href)) = found else {
                    break;
                };
                let (start, to) = (link.range.start - at, to - at);
                let (Some(before), Some(label)) =
                    (leaf.text.get(done..start), leaf.text.get(start..to))
                else {
                    break;
                };
                if !before.is_empty() {
                    self.next(first);
                    self.string(before);
                }
                self.next(first);
                self.anchor(if file { "f" } else { "a" }, &href);
                self.out.push('[');
                self.string(label);
                self.out.push_str("]]");
                done = to;
            }
        }
        let rest = leaf.text.get(done..).unwrap_or_default();
        if !rest.is_empty() {
            self.next(first);
            self.string(rest);
        }
    }

    /// The web link `link` cut at `end`, when only closing marks follow there
    /// and what stands before them is that address whole.
    fn cut(&self, link: &Offered, end: usize) -> Option<(usize, bool, Cow<'static, str>)> {
        let over = self.text.get(end..link.range.end)?;
        if link.file || !over.chars().all(|ch| matches!(ch, '*' | '_' | '~' | '`')) {
            return None;
        }
        let address = self.text.get(link.range.start..end)?;
        let (found, file) = link::found(address, self.base).into_iter().next()?;
        let whole = file.is_none() && found.start == 0 && found.end == address.len();
        whole.then_some((end, false, Cow::Owned(found.url)))
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::sync::Arc;

    use super::{Form, forms};
    use crate::json;
    use crate::web::chat::Row;
    use crate::web::state;

    fn row(kind: &str, who: &str, body: &str) -> Row {
        Row {
            kind: kind.to_owned(),
            who: who.to_owned(),
            body: body.to_owned(),
            ..Row::default()
        }
    }

    fn read(rows: &[Row]) -> Vec<Form> {
        let texts: Vec<Cow<'_, str>> = rows.iter().map(|row| Cow::from(&*row.body)).collect();
        forms(&rows.iter().collect::<Vec<_>>(), &texts)
    }

    /// The state document and the file census of one answer row of `body`, its
    /// work dir `/w`.
    fn served(body: &str) -> (String, Vec<String>) {
        let mut read = state::Read::default();
        read.base.dir = Some("/w".to_owned());
        read.chat.rows.push(row("answer", "lead", body));
        let snapshot = state::render(Arc::new(read), "v", 0, &[0; 32]);
        (
            String::from_utf8_lossy(&snapshot.body).into_owned(),
            snapshot.files.iter().cloned().collect(),
        )
    }

    #[test]
    fn a_row_of_refused_destinations_offers_no_link_and_keeps_the_file_census() {
        let (document, files) = served("[x](/a/b) ![i](/a/c.png)");
        assert!(document.contains(r#""links":[],"tags""#), "{document}");
        assert_eq!(files, ["/a/b", "/a/c.png"]);
    }

    #[test]
    fn a_repeated_definition_in_a_list_offers_no_link_and_keeps_the_file_census() {
        let (document, files) = served("[a]: /p/y\n\n- b\n\n  [a]: /p/z\n\n**see** /p/w");
        assert!(
            document.contains(r#""href":"/file/p/w"}],"md":"#),
            "{document}"
        );
        assert!(!document.contains(r#""href":"/file/p/z""#), "{document}");
        assert!(!document.contains(r#"["f","/file/p/z""#), "{document}");
        assert_eq!(files, ["/p/w", "/p/y", "/p/z"]);
    }

    #[test]
    fn a_formatted_row_anchors_the_found_links_where_they_stand_whole() {
        let (document, files) =
            served("**see** src/lib.rs, **https://example.invalid/x** and `/a/b`");
        let md = concat!(
            r#""md":[["p",[["b",["see"]]," ",["f","/file/w/src/lib.rs",["src/lib.rs"]],", ","#,
            r#"["b",[["a","https://example.invalid/x",["https://example.invalid/x"]]]]," and ","#,
            r#"["code",[["f","/file/a/b",["/a/b"]]]]]]]"#,
        );
        assert!(document.contains(md), "{document}");
        assert_eq!(files, ["/a/b", "/w/src/lib.rs"]);
    }

    #[test]
    fn a_list_of_two_items_is_written_as_one_json_value() {
        let (document, _) = served("- one\n- **two**");
        let md = r#""md":[["ul",[[["p",["one"]]],[["p",[["b",["two"]]]]]]]]"#;
        assert!(document.contains(md), "{document}");
        assert!(json::parse(&document).is_ok(), "{document}");
    }

    #[test]
    fn a_row_whose_formatted_strings_spell_a_code_stays_plain() {
        let code = "0123456789abcdef".repeat(2);
        for body in [
            format!("**k** #c=**{code}**"),
            format!("**k** [x](https://example.invalid/&#35;c={code})"),
            "**k** &#27;[31m".to_owned(),
        ] {
            let (document, _) = served(&body);
            assert!(!document.contains(r#""md":"#), "{document}");
        }
        assert!(served("**k** #c=short").0.contains(r#""md":"#));
    }

    #[test]
    fn only_what_an_agent_wrote_is_read() {
        let rows = [
            row("asked", "you", "**k**"),
            row("said", "ae", "**k**"),
            row("said", "lead", "**k**"),
            row("answer", "lead", "**k**"),
            row("answer", "lead", "words"),
        ];
        let seen: Vec<bool> = read(&rows)
            .iter()
            .map(|form| matches!(form, Form::Read(_)))
            .collect();
        assert_eq!(seen, [false, false, true, true, false]);
    }

    #[test]
    fn the_newest_rows_are_read_until_the_budget_is_spent() {
        // Two rows of half the 4 MiB docs/web.md "Formatting" names, and a bit:
        // the newer one fits, the older one does not.
        let big = format!("**k** {}", "x".repeat(2 << 20));
        let rows = [
            row("answer", "lead", "**old** [x](/a/b)"),
            row("answer", "lead", "**old** words"),
            row("answer", "lead", &big),
            row("answer", "lead", &big),
        ];
        let forms = read(&rows);
        assert!(matches!(forms[3], Form::Read(_)));
        assert!(matches!(forms[2], Form::Unread { linkless: false }));
        assert!(matches!(forms[1], Form::Unread { linkless: false }));
        assert!(matches!(forms[0], Form::Unread { linkless: true }));
        assert!(!forms[0].offers(&(0..1)));
        assert!(forms[1].offers(&(0..1)));
    }

    #[test]
    fn a_link_is_offered_only_clear_of_every_refused_range() {
        let rows = [row("answer", "lead", "[a](/a/b) mid ![i](/c/d) end")];
        let form = &read(&rows)[0];
        for (range, offered) in [
            (0..1, false),
            (4..8, false),
            (8..12, false),
            (9..13, true),
            (13..15, false),
            (14..22, false),
            (24..27, true),
        ] {
            assert_eq!(form.offers(&range), offered, "{range:?}");
        }
    }
}
