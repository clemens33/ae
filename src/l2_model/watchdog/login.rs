//! A login the client reports as expired: what the pane proves, and the
//! journal's account of it.
//!
//! A client that can no longer use its login can answer with the message in
//! [`LOGIN_EXPIRED`] or [`CODEX_EXPIRED`] and stop there. The finding is
//! provisional: the watchdog holds automatic moves and leaves the decision to
//! the person.
//!
//! Three things live here, all pure:
//!
//! - the RECOGNITION, in two halves. [`candidate`] reads the cycle's own plain
//!   capture. [`confirmed`] reads one styled, unjoined capture of the same pane
//!   and proves what plain text cannot: one colour from the
//!   lead to the last word, and a hint that is drawn and not typed;
//! - the RECOVERY reading, [`transcript`]: where the login row, the newest user
//!   echo, a running turn and a finished turn stand in one frame;
//! - the EPISODE, [`standing`]: the fold over the watchdog's own two records. An
//!   alert, its clear and the seat's own activity never touch it.

use std::ops::Range;

use crate::events::{Event, SessionKey};
use crate::harness_state::{ClaudePane, claude_chrome, claude_done, claude_spinner};
use crate::harness_state::{
    codex_box, codex_completion, codex_ink, codex_placeholder, codex_running,
};
use crate::sgr::{self, Segment};

/// The watchdog's record of a suspected expired login, addressed to the seat.
pub const SUSPECTED_ACTION: &str = "login-suspected";
/// The watchdog's record that ends the episode its ref names.
pub const RELEASED_ACTION: &str = "login-released";
/// The record of a seat that left its slot, as `ae retire` writes it.
const RETIRE_ACTION: &str = "retire";
/// The journal member an onset carries its login source under.
pub const SOURCE_KEY: &str = "login_source";

/// One login message and the frame that can carry it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct LoginRow {
    /// The binary name of the client that draws it.
    tool: &'static str,
    /// The leads the row may start with, at column 0.
    leads: &'static [&'static str],
    /// The whole text behind the lead.
    text: &'static str,
    /// How many rows may stand between the message and the composer.
    window: usize,
    /// The placeholders the open composer may show beside being empty.
    hints: &'static [&'static str],
    /// What opens the prompt row of its ruled composer, and a user's echo.
    prompt: char,
}

/// The words were observed. The layout, wrap and hint are reconstructed
/// from the 401 screens of Claude Code 2.1.330 and 2.1.358. See
/// `tests/fixtures/login-expiry/README.md`.
const LOGIN_EXPIRED: &[LoginRow] = &[LoginRow {
    tool: "claude",
    leads: &["⏺ ", "● ", "∷ "],
    text: "Login reached its time limit · Please run /login",
    window: 80,
    hints: &[
        "Once fixed, resend your message",
        "Once fixed, send a message",
    ],
    prompt: '❯',
}];

/// Codex 0.180.0's words and red `■ ` cell, rebuilt from its source; never recorded.
const CODEX_EXPIRED: [&str; 5] = [
    "Your access token could not be refreshed because your refresh token has expired. Please log out and sign in again.",
    "Your access token could not be refreshed because your refresh token was already used. Please log out and sign in again.",
    "Your access token could not be refreshed because your refresh token was revoked. Please log out and sign in again.",
    "Your access token could not be refreshed. Please log out and sign in again.",
    "Your access token could not be refreshed because you have since logged out or signed in to another account. Please sign in again.",
];

/// The end of the cell at `all[from]`, when it spells one of [`CODEX_EXPIRED`] behind `■ `.
fn codex_cell(all: &[&str], from: usize) -> Option<usize> {
    let mut text = all.get(from)?.strip_prefix("■ ")?.to_owned();
    let mut end = from + 1;
    while !CODEX_EXPIRED.contains(&text.as_str()) {
        // An indented or blank row leaves a double space, which no sentence has.
        text = format!("{text} {}", all.get(end)?);
        end += 1;
    }
    Some(end)
}

/// The login cell newest over codex's empty box, and the box's prompt row.
fn codex_newest(capture: &str) -> Option<(Range<usize>, usize)> {
    let (rows, at) = codex_box(capture)?;
    let above: Vec<&str> = rows[..at - 1].iter().map(String::as_str).collect();
    let end = above.iter().rposition(|row| !row.is_empty())? + 1;
    let from = above[..end].iter().rposition(|row| row.starts_with("■ "))?;
    let whole = codex_placeholder(&rows[at]) && codex_cell(&above, from) == Some(end);
    whole.then_some((from..end, at))
}

/// The table row for the client `bin`.
fn row_of(bin: &str) -> Option<&'static LoginRow> {
    LOGIN_EXPIRED.iter().find(|row| row.tool == bin)
}

/// `line` without blanks at its edges, with every U+00A0 read as a blank.
fn plain(line: &str) -> String {
    line.replace('\u{a0}', " ")
        .trim_matches([' ', '\t', '\r'])
        .to_owned()
}

fn is_blank(line: &str) -> bool {
    plain(line).is_empty()
}

impl LoginRow {
    /// The physical rows of a complete message ending here. Claude can
    /// break it between words and indent the continuation by two spaces.
    fn ending(&self, rows: &[&str]) -> Option<Range<usize>> {
        let (&last, before) = rows.split_last()?;
        let last = last.trim_end_matches([' ', '\t', '\r']);
        let (first, before, text) = if let Some(tail) = last.strip_prefix("  ") {
            let (&head, rest) = before.split_last()?;
            let text = self.text.strip_suffix(tail)?.strip_suffix(' ')?;
            (head.trim_end_matches([' ', '\t', '\r']), rest, text)
        } else {
            (last, before, self.text)
        };
        self.leads
            .iter()
            .any(|lead| first.strip_prefix(lead) == Some(text))
            .then_some(before.len()..rows.len())
    }

    /// Only the latest output above an empty box can open an episode.
    fn newest(&self, pane: &ClaudePane<'_>) -> Option<Range<usize>> {
        let text = plain(pane.input()?.strip_prefix(self.prompt)?);
        if pane.interruptible() || (!text.is_empty() && !self.hints.contains(&text.as_str())) {
            return None;
        }
        let output = pane.output();
        if pane.prompt - 1 - output.len() > self.window {
            return None;
        }
        self.ending(output)
    }
}

/// Whether the plain `capture` of `bin`'s pane shows the login row as the newest
/// row over an open, empty composer. No style is read here: [`confirmed`] is.
pub(crate) fn candidate(capture: &str, bin: &str) -> bool {
    if bin == "codex" {
        return codex_newest(capture).is_some();
    }
    let Some(row) = row_of(bin) else {
        return false;
    };
    ClaudePane::read(capture).is_some_and(|pane| row.newest(&pane).is_some())
}

/// Whether the styled, unjoined `capture` proves [`candidate`]: the same row and
/// geometry on physical rows, one explicit foreground on every inked cell of the
/// row, and, when the composer shows the hint, the hint's own rendering.
pub(crate) fn confirmed(capture: &str, bin: &str) -> bool {
    let segments = sgr::parse(capture);
    let text = sgr::plain_rows(&segments);
    if bin == "codex" {
        return codex_newest(&text).is_some_and(|(cell, at)| {
            one_colour(&segments, &cell) && drawn_hint('›', &segments, at)
        });
    }
    let Some(row) = row_of(bin) else {
        return false;
    };
    let Some(pane) = ClaudePane::read(&text) else {
        return false;
    };
    let Some(message) = row.newest(&pane) else {
        return false;
    };
    one_colour(&segments, &message)
        && (pane.input() == Some("❯") || drawn_hint(row.prompt, &segments, pane.prompt))
}

/// Whether every inked segment across the message has the same explicit foreground.
fn one_colour(segments: &[Segment], message: &Range<usize>) -> bool {
    let mut inked = segments
        .iter()
        .filter(|segment| message.contains(&segment.line) && codex_ink(&plain(&segment.text)))
        .map(|segment| segment.fg);
    let Some(Some(first)) = inked.next() else {
        return false;
    };
    inked.all(|fg| fg == Some(first))
}

/// Whether the text on the prompt row is a drawn placeholder: the
/// cursor cell inverse or dim, every cell behind it dim, none of them bold.
fn drawn_hint(mark: char, segments: &[Segment], prompt: usize) -> bool {
    let mut cells = Vec::new();
    for segment in segments.iter().filter(|seg| seg.line == prompt) {
        for ch in segment.text.chars() {
            if ch != ' ' && ch != '\u{a0}' && ch != mark {
                cells.push(segment);
            }
        }
    }
    let Some((cursor, rest)) = cells.split_first() else {
        return false;
    };
    !cursor.bold && (cursor.inverse || cursor.dim) && rest.iter().all(|cell| cell.dim && !cell.bold)
}

/// What stands newest above the composer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Newest {
    /// A finished turn.
    Done,
    /// A running turn.
    Spinner,
    /// Anything else.
    Other,
}

/// One frame's transcript, as recovery reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Transcript {
    /// The newest user echo in view, its whole row.
    pub(crate) echo: Option<String>,
    /// A login row stands above that echo.
    pub(crate) login_before: bool,
    /// A login row stands below that echo, or anywhere when no echo is in view.
    pub(crate) login_after: bool,
    /// The newest row.
    pub(crate) newest: Newest,
    /// The composer holds something. Plain text cannot tell the hint from the same
    /// words typed, so the hint counts as a draft here.
    pub(crate) drafted: bool,
}

impl Transcript {
    /// The one-frame recovery: the login row, the human's echo below it, a
    /// finished turn newest, no login row since the echo, and nothing drafted.
    pub(crate) fn answered(&self) -> bool {
        !self.drafted && self.login_before && !self.login_after && self.newest == Newest::Done
    }
}

/// The transcript the plain `capture` of `bin`'s pane shows, or `None` when no
/// composer can be read: a dialog, a blank read or another client's frame.
pub(crate) fn transcript(capture: &str, bin: &str) -> Option<Transcript> {
    if bin == "codex" {
        let (rows, at) = codex_box(capture)?;
        let above: Vec<&str> = rows[..at - 1].iter().map(String::as_str).collect();
        // Codex draws a turn under a second as `<1s`.
        let done = |line: &str| codex_completion(&line.replacen("for <", "for ", 1));
        let cell = |from| codex_cell(&above, from).is_some();
        let drafted = !codex_placeholder(&rows[at]);
        return Some(scan(&above, '›', drafted, cell, done, codex_running));
    }
    let row = row_of(bin)?;
    let pane = ClaudePane::read(capture)?;
    let above = pane.output();
    Some(scan(
        above,
        row.prompt,
        pane.input() != Some("❯"),
        |at| row.ending(&above[..=at]).is_some(),
        |line| claude_done(line) && !pane.interruptible(),
        claude_spinner,
    ))
}

/// The rows over one client's composer as [`Transcript`] says them.
fn scan(
    above: &[&str],
    prompt: char,
    drafted: bool,
    login_at: impl Fn(usize) -> bool,
    done: impl Fn(&str) -> bool,
    running: impl Fn(&str) -> bool,
) -> Transcript {
    let echo = above.iter().rposition(|line| is_echo(prompt, line));
    let logins = |mut range: Range<usize>| range.any(&login_at);
    let split = echo.map_or(0, |at| at + 1);
    let last = above.iter().rposition(|line| {
        let line = plain(line);
        !line.is_empty() && !claude_chrome(&line)
    });
    // A running turn may draw its own indented rows (a tip, a todo list) below.
    let head = above
        .iter()
        .rposition(|line| !is_blank(line) && !line.starts_with([' ', '\u{a0}', '\t']));
    let newest = match (last, head) {
        (Some(at), _) if at >= split && done(above[at]) => Newest::Done,
        (_, Some(at)) if at >= split && running(above[at]) => Newest::Spinner,
        _ => Newest::Other,
    };
    Transcript {
        echo: echo.map(|at| plain(above[at])),
        login_before: echo.is_some_and(|at| logins(0..at)),
        login_after: logins(split..above.len()),
        newest,
        drafted,
    }
}

/// Whether `line` is a user's submitted turn: the marker at column 0 with text.
fn is_echo(prompt: char, line: &str) -> bool {
    line.strip_prefix(prompt)
        .is_some_and(|rest| rest.starts_with([' ', '\u{a0}']) && !is_blank(rest))
}

/// One standing episode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Standing<'a> {
    /// Its key: the ref of the onset, opaque, what its release and its chat row
    /// name.
    pub episode: &'a str,
    /// The digest of the login source the seat recorded at onset, when one was
    /// proven.
    pub source: Option<&'a str>,
    /// The index of the onset in the events the fold read.
    pub at: usize,
}

/// The suspected login of the seat at `slot` / `agent` that stands at the end of
/// `events`, if any.
///
/// An onset opens an episode and only three records close it: the release whose
/// ref is that episode's, a `retire` of the slot and the certificate of a new
/// worker in it.
/// A relaunch, a restart, a reseat, a brief delivered late, every alert and the
/// seat's own activity leave it standing. An onset and a release count only from
/// the watchdog and by the seat's own routing key. A retire names the slot in
/// this session's journal without the session, which is half a key and addresses
/// nobody, so the slot itself is read; a certificate is read by its own session.
#[must_use]
pub fn standing<'a>(
    events: &'a [Event],
    key: SessionKey<'_>,
    slot: &str,
    agent: &str,
) -> Option<Standing<'a>> {
    let mut open: Option<Standing<'a>> = None;
    for (at, event) in events.iter().enumerate() {
        let watchdog = event.actor == super::WATCHDOG_ACTOR;
        match event.action.as_str() {
            SUSPECTED_ACTION if watchdog => {
                if let Some(episode) = event.reference.as_deref().filter(|key| !key.is_empty())
                    && super::event_is_addressed_to_in(event, key, slot, agent)
                {
                    open = Some(Standing {
                        episode,
                        source: event.login_source.as_deref(),
                        at,
                    });
                }
            }
            RELEASED_ACTION if watchdog => {
                if open.is_some_and(|found| event.reference.as_deref() == Some(found.episode))
                    && super::event_is_addressed_to_in(event, key, slot, agent)
                {
                    open = None;
                }
            }
            RETIRE_ACTION if event.target_slot.value() == Some(slot) => open = None,
            crate::birth::BIRTH if born(event, key, slot) => open = None,
            _ => {}
        }
    }
    open
}

/// Whether `event` certifies a new worker in `slot` of this session: a proved
/// certificate that names this session's id, or names none. A session without an
/// id matches no certificate that names one.
fn born(event: &Event, key: SessionKey<'_>, slot: &str) -> bool {
    let Some(Ok(crate::birth::Record::Birth(birth))) = crate::birth::decode(event) else {
        return false;
    };
    birth
        .session
        .as_deref()
        .is_none_or(|session| key.id == Some(session))
        && event.target_slot.value() == Some(slot)
}

/// Whether the watchdog's chat row for `episode` is among `events`.
pub(crate) fn told(events: &[Event], episode: &str) -> bool {
    events.iter().any(|event| is_told(event, episode))
}

fn is_told(event: &Event, episode: &str) -> bool {
    super::told_of(event) == Some(episode)
}

/// The journal's records, for a decision made in its own lock: a line that does
/// not parse is nobody's record, and an absent journal holds none.
///
/// # Errors
///
/// Why the journal could not be read; nothing may be decided then.
pub(crate) fn ledger(source: crate::store::SourceRead) -> Result<Vec<Event>, String> {
    use crate::store::SourceRead;
    let bytes = match source {
        SourceRead::Ready(bytes) => bytes,
        SourceRead::Absent => Vec::new(),
        SourceRead::Invalid(what) => return Err(format!("the journal is {what}")),
        SourceRead::Unreadable(why) => return Err(format!("the journal is unreadable: {why}")),
    };
    Ok(crate::event_text::read_lines(&bytes)
        .into_iter()
        .filter_map(|line| Event::parse_line(&String::from_utf8_lossy(line)).ok())
        .collect())
}

/// The message that names a suspected login of client `bin` to the human.
pub(crate) fn message(agent: &str, bin: &str) -> String {
    let sign_in = match bin {
        "codex" => "sign in again (codex login)",
        _ => "run /login there",
    };
    format!(
        "{agent} may have an expired login (provisional): check its pane, {sign_in}, \
         then send it one message"
    )
}

/// Which of the `dropped` journal lines a resume's trim must keep, read with the
/// newest `window` it keeps anyway: each seat's standing onset and that
/// episode's chat row. An episode that ended keeps neither.
#[must_use]
pub(crate) fn retained(
    dropped: &[&str],
    window: &[&str],
    key: SessionKey<'_>,
    seats: &[(&str, String)],
) -> Vec<bool> {
    let mut held = vec![false; dropped.len()];
    if !dropped.iter().any(|line| line.contains(SUSPECTED_ACTION)) {
        return held;
    }
    let (lines, events): (Vec<usize>, Vec<Event>) = dropped
        .iter()
        .chain(window)
        .enumerate()
        .filter_map(|(at, line)| Event::parse_line(line).ok().map(|event| (at, event)))
        .unzip();
    for (slot, agent) in seats {
        let Some(found) = standing(&events, key, slot, agent) else {
            continue;
        };
        for (at, event) in events.iter().enumerate() {
            if (at == found.at || is_told(event, found.episode))
                && let Some(keep) = held.get_mut(lines[at])
            {
                *keep = true;
            }
        }
    }
    held
}

/// The value of [`SOURCE_KEY`] for the hex digest `hex`.
#[must_use]
pub(crate) fn source_word(hex: &str) -> String {
    format!("v1:{hex}")
}

/// Whether `text` is a [`SOURCE_KEY`] value this core can compare: the version
/// word and 64 lowercase hex digits. Any other text is no identity.
#[must_use]
pub(crate) fn is_source(text: &str) -> bool {
    text.strip_prefix("v1:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

#[cfg(test)]
mod stockclaude_spec;
#[cfg(test)]
#[path = "login_tests.rs"]
mod tests;
