//! The opaque event-text layer the `requests` and `events-tail` read
//! surfaces frame their bytes with. It reads nothing: the bytes come from
//! [`crate::store::SessionStore::container`], which owns the file's name,
//! its existence test and the quiet read.

use std::borrow::Cow;

/// The journal as a reader that holds no journal lock takes it: every byte
/// through the last `\n`, and nothing when there is none.
///
/// An append is one whole line under the journal lock, and a lock-free read can
/// see part of it. To such a reader a last line without its `\n` is NOT YET
/// WRITTEN, even when its bytes already parse; a damaged line before the last
/// `\n` stays and keeps each reader's own handling. A reader whose verdict is a
/// negative proof (nothing pending, nothing owed, safe to act) must not take
/// the cut for absence: it holds on an [`unterminated`] journal. A reader under
/// the lock sees only crash residue and keeps the raw bytes.
///
/// ```
/// use ae::event_text::complete_prefix;
///
/// assert_eq!(complete_prefix(b"a\nb\n{partial"), b"a\nb\n");
/// assert_eq!(complete_prefix(b"a\nb\n"), b"a\nb\n");
/// assert_eq!(complete_prefix(b"{partial"), b"");
/// assert_eq!(complete_prefix(b""), b"");
/// ```
#[must_use]
pub fn complete_prefix(bytes: &[u8]) -> &[u8] {
    let complete = bytes
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |at| at + 1);
    bytes.get(..complete).unwrap_or_default()
}

/// Whether bytes follow the last `\n`: a line [`complete_prefix`] leaves out.
///
/// ```
/// use ae::event_text::unterminated;
///
/// assert!(unterminated(b"a\n{partial"));
/// assert!(!unterminated(b"a\n"));
/// assert!(!unterminated(b""));
/// ```
#[must_use]
pub fn unterminated(bytes: &[u8]) -> bool {
    bytes.last().is_some_and(|byte| *byte != b'\n')
}

/// The records `tac` and `tail` count: every byte up to and including a `\n`,
/// plus a final unterminated remainder when the container does not end in one.
fn records(bytes: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut start = 0;
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'\n' {
            out.push(&bytes[start..=index]);
            start = index + 1;
        }
    }
    if start < bytes.len() {
        out.push(&bytes[start..]);
    }
    out
}

/// The byte stream `_ae_tac` produces — records in reverse order, concatenated.
///
/// The reversal is of the bytes AS GIVEN. Reversing RECORDS rather than lines
/// keeps `tail -r`'s refusal to invent a newline for an unterminated tail, so a
/// remainder lands first and runs into what was the line before it: a reader
/// under the journal lock sees crash residue as the damage it is. A reader that
/// holds no lock cuts first with [`complete_prefix`].
///
/// ```
/// use ae::event_text::{complete_prefix, read_lines, reversed};
///
/// let stream = reversed(complete_prefix(b"a\nb\n{partial"));
/// assert_eq!(stream, b"b\na\n");
/// assert_eq!(read_lines(&stream), [b"b".as_slice(), b"a".as_slice()]);
/// ```
#[must_use]
pub fn reversed(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for record in records(bytes).into_iter().rev() {
        out.extend_from_slice(record);
    }
    out
}

/// The byte stream `tail -n <count>` produces — the LAST `count` records.
///
/// ```
/// use ae::event_text::last_records;
///
/// assert_eq!(last_records(b"a\nb\nc\n", 2), b"b\nc\n");
/// assert_eq!(last_records(b"a\nb\n", 9), b"a\nb\n");
/// ```
#[must_use]
pub fn last_records(bytes: &[u8], count: usize) -> Vec<u8> {
    let all = records(bytes);
    let start = all.len().saturating_sub(count);
    let mut out = Vec::new();
    for record in &all[start..] {
        out.extend_from_slice(record);
    }
    out
}

/// The lines a `while IFS= read -r line` loop yields: complete lines only.
#[must_use]
pub fn read_lines(bytes: &[u8]) -> Vec<&[u8]> {
    complete_prefix(bytes)
        .split_inclusive(|byte| *byte == b'\n')
        .filter_map(|line| line.strip_suffix(b"\n"))
        .collect()
}

/// A line both helpers accept as an event: nonempty and `{`-prefixed.
#[must_use]
pub fn event_line(line: &[u8]) -> Option<&[u8]> {
    line.first().filter(|byte| **byte == b'{').map(|_| line)
}

/// The value of the FIRST flat `"key":"…"` member, or empty when absent.
///
/// ONE extractor, shared by every reader of the container: a second copy would
/// drift, and the fast path and the unescaping have to agree everywhere.
///
/// The unescape set is the emitter's and only that: `\n` and `\t` become one
/// SPACE, `\r` is dropped entirely, `\"` and `\\` unescape, and any other
/// escape is kept as BOTH its characters — the `\u00XX` spelling the emitter
/// writes for every control character included.
///
/// ```
/// use ae::event_text::extract;
///
/// let line = br#"{"ref":"first","summary":"a\nb\tc\\d\"e","ref":"second"}"#;
/// assert_eq!(extract(line, "ref"), b"first");
/// assert_eq!(extract(line, "summary"), br#"a b c\d"e"#);
/// assert_eq!(extract(line, "absent"), b"");
/// ```
#[must_use]
pub fn extract(line: &[u8], key: &str) -> Vec<u8> {
    member(line, key).value().unwrap_or_default().to_vec()
}

/// A flat string member's three states, read off opaque text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Member<'a> {
    /// The key is not in the record.
    Absent,
    /// The key is present and its value is empty.
    Empty,
    /// The key carries a nonempty value.
    Value(Cow<'a, [u8]>),
}

impl Member<'_> {
    /// The bytes, or `None` when the key is absent.
    #[must_use]
    pub fn value(&self) -> Option<&[u8]> {
        match self {
            Self::Absent => None,
            Self::Empty => Some(&[]),
            Self::Value(bytes) => Some(bytes),
        }
    }
}

/// Read one flat `"key":"…"` member, keeping absent and empty apart.
///
/// This is [`extract`]'s own body; `extract` is the byte-only view of it. The
/// unescaping and the first-occurrence rule are identical, because they have to
/// be: one reader, two views, so a value cannot mean one thing to a matcher and
/// another to a formatter.
///
/// A member whose value is present but empty AFTER unescaping — `"\r"`, say,
/// which the emitter's escape set drops entirely — answers [`Member::Empty`],
/// because what the identity rule compares is the value, not the spelling.
///
/// ```
/// use ae::event_text::{Member, member};
///
/// let line = br#"{"actor_slot":"","actor_session":"s"}"#;
/// assert_eq!(member(line, "actor_slot"), Member::Empty);
/// assert_eq!(member(line, "target_slot"), Member::Absent);
/// assert_eq!(member(line, "actor_session").value(), Some(b"s".as_slice()));
///
/// // Empty and Absent both have no bytes, and are NOT the same identity.
/// assert_eq!(member(line, "actor_slot").value(), Some(b"".as_slice()));
/// assert_eq!(member(line, "target_slot").value(), None);
/// ```
#[must_use]
pub fn member<'a>(line: &'a [u8], key: &str) -> Member<'a> {
    let mut needle = Vec::with_capacity(key.len() + 4);
    needle.push(b'"');
    needle.extend_from_slice(key.as_bytes());
    needle.extend_from_slice(b"\":\"");
    let Some(offset) = find(line, &needle) else {
        return Member::Absent;
    };
    let rest = &line[offset + needle.len()..];
    // The fast path: when nothing before the first quote is a backslash,
    // that quote is the real terminator and there is nothing to unescape.
    let head = match find(rest, b"\"") {
        Some(end) => &rest[..end],
        None => rest,
    };
    let resolved = if head.contains(&b'\\') {
        Cow::Owned(unescape(rest))
    } else {
        Cow::Borrowed(head)
    };
    // A value that RESOLVES to nothing is `Empty`, however it was spelled: the
    // identity rule compares values, not spellings, and `"\r"` unescapes away
    // entirely under the emitter's own escape set.
    if resolved.is_empty() {
        Member::Empty
    } else {
        Member::Value(resolved)
    }
}

/// The per-character walk both frozen bodies fall through to.
fn unescape(rest: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rest.len());
    let mut index = 0;
    while index < rest.len() {
        let byte = rest[index];
        if byte == b'\\' {
            match rest.get(index + 1) {
                Some(b'n' | b't') => out.push(b' '),
                Some(b'r') => {}
                Some(b'"') => out.push(b'"'),
                // `\\` unescapes to one backslash, and so does a TRAILING lone
                // backslash — there is nothing after it to escape, so the byte
                // stands for itself.
                Some(b'\\') | None => out.push(b'\\'),
                Some(other) => {
                    out.push(b'\\');
                    out.push(*other);
                }
            }
            index += 2;
        } else if byte == b'"' {
            break;
        } else {
            out.push(byte);
            index += 1;
        }
    }
    out
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// The value's length in CHARACTERS under a UTF-8 locale, not bytes.
#[must_use]
pub fn char_count(bytes: &[u8]) -> usize {
    char_starts(bytes).count()
}

/// `${value:0:len}` — a prefix of `len` CHARACTERS.
#[must_use]
pub fn char_prefix(bytes: &[u8], len: usize) -> &[u8] {
    match char_starts(bytes).nth(len) {
        Some(offset) => &bytes[..offset],
        None => bytes,
    }
}

/// `${value:start:len}` — `len` CHARACTERS from character offset `start`.
///
/// A `start` past the end yields the empty string, and fewer than `len`
/// characters remaining yields a short slice; both fall out of the clamping
/// here.
///
/// ```
/// use ae::event_text::char_slice;
///
/// // The short-timestamp cut: 14 characters from offset 5.
/// assert_eq!(char_slice(b"2026-08-20T16:12:52Z", 5, 14), b"08-20T16:12:52");
/// assert_eq!(char_slice(b"short", 9, 14), b"");
/// ```
#[must_use]
pub fn char_slice(bytes: &[u8], start: usize, len: usize) -> &[u8] {
    let Some(from) = char_starts(bytes).nth(start) else {
        return &[];
    };
    let tail = &bytes[from..];
    char_prefix(tail, len)
}

/// The byte offset at which each character starts.
fn char_starts(bytes: &[u8]) -> impl Iterator<Item = usize> + '_ {
    let mut index = 0;
    std::iter::from_fn(move || {
        if index >= bytes.len() {
            return None;
        }
        let here = index;
        // `min` keeps a truncated multibyte lead from stepping past the end.
        index += utf8_width(bytes[here]).min(bytes.len() - here);
        Some(here)
    })
}

/// The length of the UTF-8 sequence a lead byte opens; `1` for any byte that
/// opens none, which is how the indexing advances over invalid input.
fn utf8_width(lead: u8) -> usize {
    match lead {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        // ASCII and every byte that opens no sequence at all, together: one
        // byte is one step, so the walk passes invalid input rather than
        // stalling on it.
        _ => 1,
    }
}

/// `printf '%-<width>s'` — left-aligned, padded to `width` BYTES.
pub fn pad_left_aligned(out: &mut Vec<u8>, field: &[u8], width: usize) {
    out.extend_from_slice(field);
    for _ in field.len()..width {
        out.push(b' ');
    }
}

/// Where the one cutter puts its mark when text exceeds its budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cut {
    /// `ab...ij`: the middle cut `display_cell` has always drawn.
    MiddleDots,
    /// `abc…`: the trailing ellipsis aligned dialog columns draw.
    TrailingEllipsis,
    /// `…xyz`: the leading ellipsis a path draws, so its leaf stays.
    LeadingEllipsis,
}

/// Session text projected to printable ASCII: ANSI sequences collapse to one
/// `?`, and so does every non-ASCII scalar. The dialog joins sanitized parts
/// with its own one-cell joiners after this, so the cutter below counts
/// characters, never bytes.
#[must_use]
pub(crate) fn sanitize_menu_text(text: &str) -> String {
    let mut chars = text.chars().peekable();
    let mut clean = String::with_capacity(text.len());
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            clean.push('?');
            consume_escape(&mut chars);
        } else if ch == ' ' || ch.is_ascii_graphic() {
            clean.push(ch);
        } else {
            clean.push('?');
        }
    }
    clean
}

/// The crate's one menu-text cutter: `clean` bounded to `max` cells. All
/// public projectors delegate here, and so does the dialogs' column aligner;
/// a second cutter is a review, pinned beside the dialog tests.
#[must_use]
pub(crate) fn clip_to_width(clean: &str, max: usize, cut: Cut) -> String {
    let chars: Vec<char> = clean.chars().collect();
    if chars.len() <= max {
        return clean.to_owned();
    }
    match cut {
        Cut::MiddleDots => {
            if max <= 3 {
                return ".".repeat(max);
            }
            let content = max - 3;
            let head = content.div_ceil(2);
            let tail = content - head;
            format!(
                "{}...{}",
                chars[..head].iter().collect::<String>(),
                chars[chars.len() - tail..].iter().collect::<String>()
            )
        }
        Cut::TrailingEllipsis => {
            if max == 0 {
                return String::new();
            }
            let mut out: String = chars[..max - 1].iter().collect();
            out.push('…');
            out
        }
        Cut::LeadingEllipsis => {
            if max == 0 {
                return String::new();
            }
            let mut out = String::from('…');
            out.extend(&chars[chars.len() - (max - 1)..]);
            out
        }
    }
}

/// One line of session text projected for a menu cell: printable ASCII only,
/// ANSI sequences collapsed to a single `?`, and bounded to `max` cells with a
/// `...` middle cut.
///
/// Every dynamic menu VALUE goes through the shared sanitize-then-cut path —
/// `sanitize_menu_text` plus the one `clip_to_width` cutter — so no escape,
/// control byte or wide character reaches a terminal. Dialog cells sanitize
/// once at collection (widths are measured on clean text) and cut per column
/// through the cutter directly; literal action rows carry no text and use
/// neither.
/// Because the kept alphabet is ASCII, one byte IS one display cell and `max`
/// means what it says.
#[must_use]
pub fn display_cell(text: &str, max: usize) -> String {
    clip_to_width(&sanitize_menu_text(text), max, Cut::MiddleDots)
}

/// The cells `ch` can take in a terminal row: a SAFE UPPER BOUND, no width
/// table. Printable ASCII is one, a tab eight (the widest a tab stop is), any
/// other scalar two, so a row measured by it never overflows and may only wrap
/// early.
#[must_use]
pub fn cell(ch: char) -> usize {
    match ch {
        ' '..='~' => 1,
        '\t' => 8,
        _ => 2,
    }
}

pub(crate) fn terminal_cells(text: &str) -> usize {
    text.chars().map(terminal_cell_width).sum()
}

/// The symbols below the emoji blocks that a terminal draws two cells wide: every
/// scalar of U+2000 to U+2E7F with East Asian Width W that the ranges of
/// [`terminal_cell_width`] do not name, measured on tmux 3.7b (2026-12-22).
const WIDE_SYMBOLS: &str = "⌚⌛⏩⏪⏫⏬⏰⏳◽◾☔☕☰☱☲☳☴☵☶☷♈♉♊♋♌♍♎♏♐♑♒♓♿⚊⚋⚌⚍\
     ⚎⚏⚓⚡⚪⚫⚽⚾⛄⛅⛎⛔⛪⛲⛳⛵⛺⛽✅✊✋✨❌❎❓❔❕❗➕➖➗➰➿⬛⬜⭐⭕";

/// The terminal widths relevant to picker text, following the usual wcwidth
/// split: combining marks are zero, East Asian wide/fullwidth and emoji are
/// two, and the remaining printable scalars are one.
pub(crate) fn terminal_cell_width(character: char) -> usize {
    let code = u32::from(character);
    if character.is_control()
        || (0x0300..=0x036f).contains(&code)
        || (0x1ab0..=0x1aff).contains(&code)
        || (0x1dc0..=0x1dff).contains(&code)
        || (0x20d0..=0x20ff).contains(&code)
        || (0xfe00..=0xfe0f).contains(&code)
        || (0xfe20..=0xfe2f).contains(&code)
        || (0xe0100..=0xe01ef).contains(&code)
    {
        0
    } else if (0x1100..=0x115f).contains(&code)
        || code == 0x2329
        || code == 0x232a
        || (0x2e80..=0xa4cf).contains(&code)
        || (0xac00..=0xd7a3).contains(&code)
        || (0xf900..=0xfaff).contains(&code)
        || (0xfe10..=0xfe19).contains(&code)
        || (0xfe30..=0xfe6f).contains(&code)
        || (0xff00..=0xff60).contains(&code)
        || (0xffe0..=0xffe6).contains(&code)
        || (0x1f000..=0x1faff).contains(&code)
        || (0x20000..=0x3fffd).contains(&code)
        || ((0x231a..=0x2b55).contains(&code) && WIDE_SYMBOLS.contains(character))
    {
        2
    } else {
        1
    }
}

/// The head-keeping projection for one column: an over-budget value keeps its
/// head and ends in `…`, so a clipped column still reads left to right.
#[must_use]
pub fn display_column(text: &str, max: usize) -> String {
    clip_to_width(&sanitize_menu_text(text), max, Cut::TrailingEllipsis)
}

/// The head-keeping cut for prose whose own bytes must survive: an
/// over-budget value keeps its head and ends in `…`, like [`display_column`]
/// but without the menu alphabet — a session goal in a nudge body is pasted
/// text, not a terminal cell.
#[must_use]
pub fn clip_head(text: &str, max: usize) -> String {
    clip_to_width(text, max, Cut::TrailingEllipsis)
}

/// The tail-keeping cut for a path: an over-budget value keeps its end and
/// begins with `…`, so the leaf dir stays readable.
#[must_use]
pub fn clip_tail(text: &str, max: usize) -> String {
    clip_to_width(text, max, Cut::LeadingEllipsis)
}

/// Skip one escape sequence after its `\u{1b}` was folded to a `?`: a CSI runs
/// to its final byte, an OSC to BEL or ST, and anything else loses its single
/// introducer.
fn consume_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    match chars.next() {
        Some('[') => {
            for ch in chars.by_ref() {
                if ('@'..='~').contains(&ch) {
                    break;
                }
            }
        }
        Some(']') => {
            while let Some(ch) = chars.next() {
                if ch == '\u{7}' {
                    break;
                }
                if ch == '\u{1b}' && chars.next_if_eq(&'\\').is_some() {
                    break;
                }
            }
        }
        Some(_) | None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Cut, char_count, char_prefix, char_slice, clip_head, clip_tail, clip_to_width,
        complete_prefix, display_cell, display_column, event_line, extract, last_records,
        pad_left_aligned, read_lines, records, reversed, unterminated,
    };

    #[test]
    fn unknownframe_each_measured_wide_symbol_has_two_terminal_cells() {
        // Both vendor title rows were measured at 160 columns in tmux 3.7b.
        for group in [
            "⌚⌛⏩⏪⏫⏬⏰⏳◽◾☔☕☰☱☲☳☴☵☶☷♈♉♊♋♌♍♎♏♐♑♒♓♿⚊⚋⚌⚍",
            "⚎⚏⚓⚡⚪⚫⚽⚾⛄⛅⛎⛔⛪⛲⛳⛵⛺⛽✅✊✋✨❌❎❓❔❕❗➕➖➗➰➿⬛⬜⭐⭕",
        ] {
            assert_eq!(group.chars().count(), 37);
            for symbol in group.chars() {
                assert_eq!(super::terminal_cell_width(symbol), 2, "{symbol}");
            }
        }
        for symbol in "⚠✔→…".chars() {
            assert_eq!(super::terminal_cell_width(symbol), 1, "{symbol}");
        }
    }

    fn padded(field: &[u8], width: usize) -> Vec<u8> {
        let mut out = Vec::new();
        pad_left_aligned(&mut out, field, width);
        out
    }

    #[test]
    fn a_record_keeps_its_newline_and_a_remainder_is_still_a_record() {
        assert_eq!(
            records(b"a\nb\n"),
            [b"a\n".as_slice(), b"b\n".as_slice()],
            "two terminated records"
        );
        assert_eq!(
            records(b"a\nb"),
            [b"a\n".as_slice(), b"b".as_slice()],
            "the remainder counts, which is why tail -n 30 shifts by one"
        );
        assert_eq!(records(b""), [] as [&[u8]; 0]);
    }

    #[test]
    fn reversing_records_glues_an_unterminated_tail_onto_the_line_before_it() {
        // The measured `tail -r` behavior, as the property that makes it
        // matter: after reversal the two are ONE line to `read`.
        assert_eq!(reversed(b"a\nb\n{partial"), b"{partialb\na\n");
        assert_eq!(
            read_lines(&reversed(b"a\nb\n{partial")),
            [b"{partialb".as_slice(), b"a".as_slice()]
        );
        // A fully terminated container reverses to the same lines, in order.
        assert_eq!(
            read_lines(&reversed(b"a\nb\nc\n")),
            [b"c".as_slice(), b"b".as_slice(), b"a".as_slice()]
        );
        // A single unterminated record survives reversal and is then dropped by
        // the reader, exactly as `read` drops it.
        assert_eq!(reversed(b"only"), b"only");
        assert_eq!(read_lines(&reversed(b"only")), [] as [&[u8]; 0]);
    }

    #[test]
    fn tail_n_counts_records_so_a_remainder_displaces_a_line() {
        let mut body = Vec::new();
        for line in 1..=31 {
            body.extend_from_slice(format!("L{line}\n").as_bytes());
        }
        body.extend_from_slice(b"PARTIAL");
        let tail = last_records(&body, 30);
        assert!(
            tail.starts_with(b"L3\n"),
            "measured: tail -n 30 starts at L3"
        );
        assert!(tail.ends_with(b"L31\nPARTIAL"));
        assert_eq!(
            read_lines(&tail).len(),
            29,
            "the remainder occupies a slot and is then never yielded"
        );
    }

    #[test]
    fn the_complete_prefix_ends_at_the_last_newline() {
        assert_eq!(complete_prefix(b"a\nb\n"), b"a\nb\n");
        assert_eq!(
            complete_prefix(b"a\nb"),
            b"a\n",
            "the remainder is not yet written"
        );
        assert_eq!(complete_prefix(b"nope"), b"");
        assert_eq!(complete_prefix(b""), b"");
        assert_eq!(
            complete_prefix(b"a\n{\"ref\":\"r\"}"),
            b"a\n",
            "a remainder that already parses is still not written"
        );
        assert_eq!(
            complete_prefix(b"a\n\xc3"),
            b"a\n",
            "a remainder torn inside a character"
        );
        assert_eq!(
            complete_prefix(b"{bad\n\n"),
            b"{bad\n\n",
            "a damaged complete line stays"
        );
        assert!(unterminated(b"nope"));
        assert!(unterminated(b"a\nb"));
        assert!(!unterminated(b"a\nb\n"));
        assert!(!unterminated(b""));
    }

    #[test]
    fn read_lines_never_yields_an_unterminated_remainder() {
        assert_eq!(read_lines(b"a\nb\n"), [b"a".as_slice(), b"b".as_slice()]);
        assert_eq!(read_lines(b"a\nb"), [b"a".as_slice()]);
        assert_eq!(read_lines(b"only"), [] as [&[u8]; 0]);
        assert_eq!(read_lines(b""), [] as [&[u8]; 0]);
        assert_eq!(
            read_lines(b"\n\n"),
            [b"".as_slice(), b"".as_slice()],
            "an empty line is a line"
        );
    }

    #[test]
    fn only_a_brace_prefixed_line_is_an_event_line() {
        assert_eq!(event_line(b"{\"a\":1}"), Some(b"{\"a\":1}".as_slice()));
        assert_eq!(event_line(b" {\"a\":1}"), None);
        assert_eq!(event_line(b"Terminated"), None);
        assert_eq!(event_line(b""), None);
    }

    #[test]
    fn extract_takes_the_first_occurrence_of_a_duplicated_key() {
        let line = br#"{"ref":"first","ref":"second"}"#;
        assert_eq!(extract(line, "ref"), b"first");
    }

    #[test]
    fn extract_unescapes_exactly_the_emitter_set() {
        let line = br#"{"s":"a\nb\tc\rd\"e\\f\qg"}"#;
        // `\n` and `\t` become ONE space, `\r` is dropped entirely — so `c` and
        // `d` end up adjacent (`cr class: before\rafter` renders as
        // `cr class: beforeafter`).
        assert_eq!(extract(line, "s"), br#"a b cd"e\f\qg"#);
    }

    #[test]
    fn extract_is_empty_for_an_absent_key_and_for_a_prefix_of_one() {
        let line = br#"{"summary":"x"}"#;
        assert_eq!(extract(line, "sum"), b"");
        assert_eq!(extract(line, "absent"), b"");
        assert_eq!(extract(line, ""), b"");
    }

    #[test]
    fn extract_survives_a_value_that_never_closes() {
        // `${rest%%\"*}` leaves the whole tail when there is no quote; the walk
        // then ends at the input's end rather than losing the value.
        assert_eq!(extract(br#"{"s":"unterminated"#, "s"), b"unterminated");
        assert_eq!(extract(br#"{"s":"trailing\"#, "s"), b"trailing\\");
    }

    #[test]
    fn extract_copies_undecodable_bytes_through_verbatim() {
        // A byte walk and a character walk agree here only because the escape
        // set is ASCII.
        let mut line = Vec::from(&br#"{"s":"a"#[..]);
        line.extend_from_slice(&[0xFF, 0xFE]);
        line.extend_from_slice(br#"b"}"#);
        assert_eq!(extract(&line, "s"), [b'a', 0xFF, 0xFE, b'b']);
    }

    #[test]
    fn length_and_slicing_count_characters() {
        assert_eq!(char_count("⟦abc⟧".as_bytes()), 5, "not the 9 bytes");
        assert_eq!(char_prefix("⟦abc⟧".as_bytes(), 3), "⟦ab".as_bytes());
        assert_eq!(char_prefix(b"ab", 9), b"ab", "a short value is not padded");
        assert_eq!(
            char_slice(b"2026-08-20T16:12:52Z", 5, 14),
            b"08-20T16:12:52"
        );
        assert_eq!(char_slice(b"2026", 5, 14), b"", "past the end is empty");
        assert_eq!(
            char_slice(b"abcdef", 4, 14),
            b"ef",
            "short tail, not an error"
        );
    }

    #[test]
    fn an_undecodable_byte_counts_as_one_character() {
        assert_eq!(char_count(&[0xFF, 0xFE]), 2);
        assert_eq!(char_prefix(&[0xFF, b'a'], 1), &[0xFF]);
        // A truncated multibyte lead does not read past the end.
        assert_eq!(char_count(&[0xE2, 0x86]), 1);
        assert_eq!(char_prefix(&[0xE2, 0x86], 1), &[0xE2, 0x86]);
    }

    /// One projection for every surface that renders session text into a menu:
    /// printable ASCII only, ANSI-aware, and bounded with a `...` middle cut.
    #[test]
    fn display_cell_is_printable_ascii_bounded_and_ansi_aware() {
        assert_eq!(display_cell("#[fg=red]#", 20), "#[fg=red]#");
        assert_eq!(
            display_cell("\u{1b}[31m", 20),
            "?",
            "an SGR sequence is one ?"
        );
        assert_eq!(display_cell("\u{0007}", 20), "?", "a bell is not printable");
        assert_eq!(display_cell("中", 20), "?", "non-ASCII is not a cell here");
        assert_eq!(display_cell("⚙\u{fe0f}", 20), "??");
        assert_eq!(display_cell("abcdefghij", 10), "abcdefghij", "exact fit");
        assert_eq!(display_cell("abcdefghij", 7), "ab...ij", "a middle cut");
        assert_eq!(display_cell("abcdefghij", 4), "a...", "tiny budgets");
        assert_eq!(display_cell("abcdefghij", 3), "...");
        assert_eq!(display_cell("abcdefghij", 0), "");
        assert_eq!(display_cell("tab\there", 20), "tab?here");
        assert_eq!(
            display_cell("\u{1b}]0;title\u{7}after", 20),
            "?after",
            "an OSC sequence ends at BEL"
        );
    }

    /// The column projector: same sanitize, head kept, `…` marks the cut.
    #[test]
    fn display_column_keeps_the_head_and_marks_the_cut() {
        assert_eq!(display_column("abcdefghij", 10), "abcdefghij");
        assert_eq!(display_column("abcdefghij", 7), "abcdef…");
        assert_eq!(display_column("abcdefghij", 1), "…");
        assert_eq!(display_column("abcdefghij", 0), "");
        assert_eq!(display_column("\u{1b}[31mab", 20), "?ab");
        assert_eq!(display_column("中", 20), "?");
    }

    /// The prose projector: same one cutter, head kept, `…` marks the cut —
    /// but the caller's own bytes survive, so a goal reads back verbatim.
    #[test]
    fn clip_head_keeps_the_head_and_the_callers_bytes() {
        assert_eq!(clip_head("abcdefghij", 10), "abcdefghij");
        assert_eq!(clip_head("abcdefghij", 7), "abcdef…");
        assert_eq!(clip_head("Grüße ◆ header", 20), "Grüße ◆ header");
        assert_eq!(clip_head("Grüße ◆ header", 8), "Grüße ◆…");
    }

    /// The path projector: the head is lost, the leaf kept, `…` leads, and the
    /// result is exactly `max` characters.
    #[test]
    fn clip_tail_keeps_the_leaf_and_leads_with_the_ellipsis() {
        assert_eq!(clip_tail("~/a/b/leaf", 10), "~/a/b/leaf");
        assert_eq!(clip_tail("~/a/b/leaf", 9), "…a/b/leaf");
        assert_eq!(clip_tail("~/a/b/leaf", 5), "…leaf");
        assert_eq!(clip_tail("~/a/b/leaf", 1), "…");
        assert_eq!(clip_tail("~/a/b/leaf", 0), "");
        assert_eq!(clip_tail("", 4), "");
    }

    /// The one cutter counts characters, so the dialog's own `—` joiner —
    /// joined after sanitizing — survives either cut un-split.
    #[test]
    fn the_cutter_never_splits_a_multibyte_joiner() {
        assert_eq!(clip_to_width("ab — cd", 5, Cut::TrailingEllipsis), "ab —…");
        assert_eq!(clip_to_width("ab — cd", 6, Cut::MiddleDots), "ab...d");
    }

    #[test]
    fn padding_counts_bytes_and_never_truncates() {
        assert_eq!(padded(b"ab", 8), b"ab      ");
        assert_eq!(
            padded("αβ".as_bytes(), 8),
            "αβ    ".as_bytes(),
            "four bytes of value, four of padding — not two characters of value"
        );
        assert_eq!(padded(b"abcdefgh", 8), b"abcdefgh");
        assert_eq!(
            padded(b"review-20260820T161305Z-dc302d09", 28),
            b"review-20260820T161305Z-dc302d09",
            "the A6 capture's 31-character id overflows its column"
        );
    }

    #[test]
    fn a_cell_is_a_safe_upper_bound_ascii_one_tab_eight_anything_else_two() {
        use super::cell;
        for ch in [' ', 'a', '~', '0'] {
            assert_eq!(cell(ch), 1, "{ch:?}");
        }
        assert_eq!(cell('\t'), 8);
        for ch in ['\n', '\u{7f}', '\u{fffd}', 'é', '中', '→', '\u{1b}'] {
            assert_eq!(cell(ch), 2, "{ch:?}");
        }
    }
}
