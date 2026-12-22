//! A login the client reports as expired: what the pane proves, and the
//! journal's account of it.
//!
//! A client that can no longer use its login answers a turn with one row of its
//! own and stops there. ae reads that row, never guesses it: [`LOGIN_EXPIRED`]
//! holds the one measured row per tool, and a wording, a lead or a frame that is
//! not in it reads as nothing. The finding is PROVISIONAL, because the words are
//! all ae has: a seat shows a suspected login and is never moved by itself, and
//! the human decides.
//!
//! Three things live here, all pure:
//!
//! - the RECOGNITION, in two halves. [`candidate`] reads the cycle's own plain
//!   capture. [`confirmed`] reads one styled, unjoined capture of the same pane
//!   and proves what plain text cannot: one physical row, one colour from the
//!   lead to the last word, and a hint that is drawn and not typed;
//! - the RECOVERY reading, [`transcript`]: where the login row, the newest user
//!   echo, a running turn and a finished turn stand in one frame;
//! - the EPISODE, [`standing`]: the fold over the watchdog's own two records. An
//!   alert, its clear and the seat's own activity never touch it.

use crate::events::{Event, SessionKey};
use crate::harness_state::{
    claude_border, claude_chrome, claude_done, claude_rest_refused, claude_rows, claude_spinner,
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

/// One measured row, and everything ae needs to recognise it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct LoginRow {
    /// The binary name of the client that draws it.
    tool: &'static str,
    /// The leads the row may start with, at column 0.
    leads: &'static [&'static str],
    /// The whole text behind the lead.
    text: &'static str,
    /// How many blank rows may stand between the row and the composer.
    window: usize,
    /// The placeholder the open composer may show beside being empty.
    hint: &'static str,
    /// What opens the prompt row of its ruled composer, and a user's echo.
    prompt: char,
    /// What opens the mode row under the composer.
    footer: char,
}

/// Every measured expired-login row. The words are the observed evidence; the
/// composer and the style are claude 2.1.330's own 401 row
/// (`tests/fixtures/login-expiry/README.md`).
const LOGIN_EXPIRED: &[LoginRow] = &[LoginRow {
    tool: "claude",
    leads: &["⏺ ", "● "],
    text: "Login reached its time limit · Please run /login",
    window: 80,
    hint: "Once fixed, resend your message",
    prompt: '❯',
    footer: '⏵',
}];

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
    /// Whether `line` is this row: a lead at column 0 and the whole text.
    fn is(&self, line: &str) -> bool {
        let line = line.trim_end_matches([' ', '\t', '\r']);
        self.leads
            .iter()
            .any(|lead| line.strip_prefix(lead) == Some(self.text))
    }
}

/// The composer of one frame, as row indices.
struct Open {
    /// The rule above the prompt.
    rule: usize,
    /// The prompt row.
    prompt: usize,
    /// The rule below the prompt and whatever was typed there.
    end: usize,
}

/// The composer in view: the lowest prompt row right under a rule, the next
/// rule below it, and nothing under that rule but chrome with a mode row in it.
/// What stands in the box is not judged here.
fn composer(row: &LoginRow, rows: &[&str]) -> Option<Open> {
    let prompt = (1..rows.len())
        .rev()
        .find(|at| rows[*at].starts_with(row.prompt) && claude_border(&plain(rows[*at - 1])))?;
    let end = (prompt + 1..rows.len()).find(|at| claude_border(&plain(rows[*at])))?;
    let below: Vec<String> = rows[end + 1..].iter().map(|line| plain(line)).collect();
    (below.iter().any(|line| line.starts_with(row.footer))
        && below
            .iter()
            .all(|line| line.is_empty() || claude_chrome(line)))
    .then_some(Open {
        rule: prompt - 1,
        prompt,
        end,
    })
}

/// What the prompt row of `rows` holds behind its marker, blanks trimmed.
fn held(row: &LoginRow, rows: &[&str], open: &Open) -> String {
    plain(
        rows[open.prompt]
            .strip_prefix(row.prompt)
            .unwrap_or_default(),
    )
}

/// Where in `rows` the login row stands when it is the newest row over an open,
/// empty composer.
fn newest(row: &LoginRow, rows: &[&str], open: &Open) -> Option<usize> {
    if open.end != open.prompt + 1 {
        return None;
    }
    let text = held(row, rows, open);
    if !text.is_empty() && text != row.hint {
        return None;
    }
    let at = rows[..open.rule].iter().rposition(|line| !is_blank(line))?;
    (open.rule - at - 1 <= row.window && row.is(rows[at])).then_some(at)
}

/// Whether the plain `capture` of `bin`'s pane shows the login row as the newest
/// row over an open, empty composer. No style is read here: [`confirmed`] is.
pub(crate) fn candidate(capture: &str, bin: &str) -> bool {
    let Some(row) = row_of(bin) else {
        return false;
    };
    let rows = claude_rows(capture);
    !claude_rest_refused(capture)
        && composer(row, &rows).is_some_and(|open| newest(row, &rows, &open).is_some())
}

/// Whether the styled, unjoined `capture` proves [`candidate`]: the same row and
/// geometry on physical rows, one explicit foreground on every inked cell of the
/// row, and, when the composer shows the hint, the hint's own rendering.
pub(crate) fn confirmed(capture: &str, bin: &str) -> bool {
    let Some(row) = row_of(bin) else {
        return false;
    };
    let segments = sgr::parse(capture);
    let text = sgr::plain_rows(&segments);
    let rows = claude_rows(&text);
    let Some(open) = composer(row, &rows) else {
        return false;
    };
    let Some(at) = newest(row, &rows, &open) else {
        return false;
    };
    !claude_rest_refused(&text)
        && one_colour(&segments, at)
        && (held(row, &rows, &open).is_empty() || drawn_hint(row, &segments, &open))
}

/// Whether every inked segment of row `at` has the same explicit foreground.
fn one_colour(segments: &[Segment], at: usize) -> bool {
    let mut inked = segments
        .iter()
        .filter(|segment| segment.line == at && !is_blank(&segment.text))
        .map(|segment| segment.fg);
    let Some(Some(first)) = inked.next() else {
        return false;
    };
    inked.all(|fg| fg == Some(first))
}

/// Whether the text on the prompt row is a placeholder as claude draws it: the
/// cursor cell inverse or dim, every cell behind it dim, none of them bold.
fn drawn_hint(row: &LoginRow, segments: &[Segment], open: &Open) -> bool {
    let mut cells = Vec::new();
    for segment in segments.iter().filter(|seg| seg.line == open.prompt) {
        for ch in segment.text.chars() {
            if ch != ' ' && ch != '\u{a0}' && ch != row.prompt {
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
    let row = row_of(bin)?;
    let rows = claude_rows(capture);
    let open = composer(row, &rows)?;
    let drafted = open.end != open.prompt + 1 || !held(row, &rows, &open).is_empty();
    let above = &rows[..open.rule];
    let echo = above.iter().rposition(|line| is_echo(row, line));
    let logins = |range: std::ops::Range<usize>| above[range].iter().any(|line| row.is(line));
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
        (Some(at), _) if at >= split && claude_done(above[at]) && !claude_rest_refused(capture) => {
            Newest::Done
        }
        (_, Some(at)) if at >= split && claude_spinner(above[at]) => Newest::Spinner,
        _ => Newest::Other,
    };
    Some(Transcript {
        echo: echo.map(|at| plain(above[at])),
        login_before: echo.is_some_and(|at| logins(0..at)),
        login_after: logins(split..above.len()),
        newest,
        drafted,
    })
}

/// Whether `line` is a user's submitted turn: the marker at column 0 with text.
fn is_echo(row: &LoginRow, line: &str) -> bool {
    line.strip_prefix(row.prompt)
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
    event.actor == super::WATCHDOG_ACTOR
        && event.action == "chat"
        && event.target.is_none()
        && event.reference.as_deref() == Some(episode)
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

/// The message that names a suspected login to the human.
pub(crate) fn message(agent: &str) -> String {
    format!(
        "{agent} may have an expired login (provisional): check its pane, run /login there, \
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
#[path = "login_tests.rs"]
mod tests;
