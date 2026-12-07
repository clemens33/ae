//! Owner-configured wake turns of the orchestrator seat: the global config's
//! `[orchestrator_wake]` section, the slot that is due at a local wall-clock
//! time, and the journal folds that spend a slot.
//!
//! The section is hand-edited text, so the grammar is strict and each row
//! stands alone: a refused row is named once and every other row applies.
//!
//! ```text
//! [orchestrator_wake]
//! rounds = every 30m 08:00-18:00 | Run the fleet pass.
//! morning = daily 07:20 | Run the morning brief.
//! ```
//!
//! A row is `<name> = every <N>m HH:MM-HH:MM | <prompt>` (slots from the start
//! every N minutes, start inclusive, end exclusive, inside one local day) or
//! `<name> = daily HH:MM | <prompt>`. The name has the config key shape; N is
//! 1 to 1439; the prompt is everything after the first `|`, cut at `#` like
//! every config value, and must not be empty.
//!
//! A slot is named by its row and its LOCAL date and minute
//! (`rounds@2026-12-07T08:30`), computed from the zone offset the machine has
//! now: only the current offset matters, so no zone database is read. The
//! journal is the whole record of a slot: a watchdog [`DUE_ACTION`] (written
//! before the paste) or [`SKIP_ACTION`] with that reference spends it, so a
//! restarted watchdog never delivers it again.

use crate::events::Event;
use crate::time::Timestamp;

use super::WATCHDOG_ACTOR;

/// The global config section that holds the schedule.
pub const SECTION: &str = "orchestrator_wake";

/// The watchdog's record that a slot is claimed for its one delivery,
/// appended before the paste: it spends the slot.
pub const DUE_ACTION: &str = "scheduled-wake-due";

/// The send helper action of the wake turn itself.
pub const WAKE_ACTION: &str = "scheduled-wake";

/// The watchdog's record that a slot was not delivered before the row's next
/// slot came due: it spends the slot and names the condition that held it.
pub const SKIP_ACTION: &str = "scheduled-wake-skip";

/// The watchdog's record that the local zone could not be read, so no
/// scheduled wake is delivered: written once per episode.
pub const ZONE_UNKNOWN_ACTION: &str = "scheduled-wake-zone-unknown";

/// The watchdog's record that ends a zone-unknown episode.
pub const ZONE_KNOWN_ACTION: &str = "scheduled-wake-zone-known";

/// The longest row name, in bytes: the agent-name width.
pub const MAX_NAME: usize = 64;

/// The longest interval, in minutes: one minute short of a day.
pub const MAX_INTERVAL: u16 = 1439;

/// The longest prompt, in bytes: with its marker and envelope the turn stays far
/// below the send helper's inline limit, so it is never turned into a pointer notice.
pub const MAX_PROMPT: usize = 1024;

/// The most characters a refused row's quoted name keeps.
const NAME_CLIP: usize = 48;

/// When a row's slots fall, in minutes of the local day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cadence {
    /// Every `interval` minutes from `start`, before `end`.
    Every {
        /// Minutes between two slots.
        interval: u16,
        /// The first slot of the day.
        start: u16,
        /// The window's end, never a slot.
        end: u16,
    },
    /// Once a day at `at`.
    Daily {
        /// The slot's minute of the day.
        at: u16,
    },
}

/// One accepted row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The row's name, which the marker and every record carry.
    pub id: String,
    /// When its slots fall.
    pub cadence: Cadence,
    /// The prompt text the turn delivers after the marker.
    pub prompt: String,
    /// The row's 1-based line in the config file.
    pub line: usize,
}

/// One refused row: its line, the name it carries (or its text when it has
/// none) and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The row's 1-based line in the config file.
    pub line: usize,
    /// The row's name as written, clipped, or its text when it has no `=`.
    pub row: String,
    /// Why the row was refused.
    pub reason: &'static str,
}

impl Refusal {
    /// The one warning line that names the row.
    #[must_use]
    pub fn warning(&self) -> String {
        format!(
            "[{SECTION}] row '{}' (line {}) refused: {}",
            self.row, self.line, self.reason
        )
    }
}

/// The schedule a config text holds: the accepted rows in file order and the
/// refused ones.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Schedule {
    /// The rows that apply.
    pub rows: Vec<Row>,
    /// The rows refused, each named once.
    pub refused: Vec<Refusal>,
}

/// The schedule of one global config text. A text the config reader cannot
/// walk (a broken block elsewhere) holds no schedule; that reader names it.
#[must_use]
pub fn parse(text: &str) -> Schedule {
    let file = std::path::Path::new("config");
    crate::config::section_lines(file, text, SECTION)
        .map(|lines| parse_lines(lines.into_iter()))
        .unwrap_or_default()
}

/// The schedule of the section's lines: each `(line, trimmed text)` that is
/// neither blank nor a whole-line comment.
#[must_use]
pub fn parse_lines<'a>(lines: impl Iterator<Item = (usize, &'a str)>) -> Schedule {
    let mut schedule = Schedule::default();
    for (line, text) in lines {
        match parse_row(text) {
            Ok((id, cadence, prompt)) => {
                if schedule.rows.iter().any(|row| row.id == id) {
                    schedule.refused.push(Refusal {
                        line,
                        row: id.to_owned(),
                        reason: "the name repeats an earlier row, which stays in force",
                    });
                } else {
                    schedule.rows.push(Row {
                        id: id.to_owned(),
                        cadence,
                        prompt,
                        line,
                    });
                }
            }
            Err((row, reason)) => schedule.refused.push(Refusal {
                line,
                row: clip_name(row),
                reason,
            }),
        }
    }
    schedule
}

/// A refused row's name as a warning quotes it: one line, clipped.
fn clip_name(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(NAME_CLIP)
        .collect()
}

/// Whether `id` has the config key shape: an ASCII letter or `_`, then ASCII
/// letters, digits, `_` or `-`, at most [`MAX_NAME`] bytes.
fn is_row_name(id: &str) -> bool {
    let mut bytes = id.bytes();
    id.len() <= MAX_NAME
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// One row: its name, cadence and prompt, or the name to quote and why.
fn parse_row(text: &str) -> Result<(&str, Cadence, String), (&str, &'static str)> {
    let Some((key, value)) = text.split_once('=') else {
        return Err((text, "the line has no '='"));
    };
    let id = key.trim();
    if !is_row_name(id) {
        return Err((id, "the name is not a config key"));
    }
    let value = value.split_once('#').map_or(value, |(value, _)| value);
    if value.contains('\0') {
        return Err((id, "the row holds a NUL byte"));
    }
    let Some((form, prompt)) = value.split_once('|') else {
        return Err((id, "no '|' separates the time from the prompt"));
    };
    let prompt: String = prompt
        .trim()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let cadence = cadence(form).map_err(|reason| (id, reason))?;
    if prompt.is_empty() {
        return Err((id, "the prompt is empty"));
    }
    if prompt.len() > MAX_PROMPT {
        return Err((id, "the prompt is longer than 1024 bytes"));
    }
    Ok((id, cadence, prompt))
}

/// The time half of a row.
fn cadence(form: &str) -> Result<Cadence, &'static str> {
    let words: Vec<&str> = form.split_ascii_whitespace().collect();
    match words.as_slice() {
        ["daily", at] => Ok(Cadence::Daily { at: minute(at)? }),
        ["every", interval, window] => {
            let interval = interval_minutes(interval)?;
            let (start, end) = window
                .split_once('-')
                .ok_or("the window is not HH:MM-HH:MM")?;
            let (start, end) = (minute(start)?, minute(end)?);
            if start >= end {
                return Err("the window must end later on the same day than it starts");
            }
            Ok(Cadence::Every {
                interval,
                start,
                end,
            })
        }
        _ => Err("the form is neither 'every <N>m HH:MM-HH:MM' nor 'daily HH:MM'"),
    }
}

/// `<N>m`, N plain decimal from 1 to [`MAX_INTERVAL`].
fn interval_minutes(text: &str) -> Result<u16, &'static str> {
    const WHY: &str = "the interval is not <N>m with N from 1 to 1439";
    let digits = text.strip_suffix('m').ok_or(WHY)?;
    if digits.is_empty() || digits.len() > 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(WHY);
    }
    match digits.parse::<u16>() {
        Ok(n) if (1..=MAX_INTERVAL).contains(&n) => Ok(n),
        _ => Err(WHY),
    }
}

/// `HH:MM` as a minute of the day: two digits, a colon, two digits.
fn minute(text: &str) -> Result<u16, &'static str> {
    let bytes = text.as_bytes();
    let shaped = bytes.len() == 5
        && bytes[2] == b':'
        && [0, 1, 3, 4].iter().all(|&at| bytes[at].is_ascii_digit());
    if !shaped {
        return Err("a time is not HH:MM");
    }
    let digit = |at: usize| u16::from(bytes[at] - b'0');
    let (hour, minute) = (digit(0) * 10 + digit(1), digit(3) * 10 + digit(4));
    if hour > 23 {
        return Err("an hour is above 23");
    }
    if minute > 59 {
        return Err("a minute is above 59");
    }
    Ok(hour * 60 + minute)
}

/// The zone offset in seconds of a `[+-]HHMM` answer: at most 14 hours and
/// minutes below 60. Anything else is an unknown zone, and the reason says so.
///
/// # Errors
///
/// The reason the answer names no usable zone.
pub fn zone_offset(answer: Option<&str>) -> Result<i64, String> {
    let Some(answer) = answer else {
        return Err("the local zone could not be read".to_owned());
    };
    let text = answer.trim();
    let bytes = text.as_bytes();
    let shaped = bytes.len() == 5
        && (bytes[0] == b'+' || bytes[0] == b'-')
        && bytes[1..].iter().all(u8::is_ascii_digit);
    let unusable = || {
        format!(
            "the local zone answer '{}' is not +HHMM or -HHMM",
            clip_name(text)
        )
    };
    if !shaped {
        return Err(unusable());
    }
    let digit = |at: usize| i64::from(bytes[at] - b'0');
    let (hours, minutes) = (digit(1) * 10 + digit(2), digit(3) * 10 + digit(4));
    if hours > 14 || minutes > 59 {
        return Err(unusable());
    }
    let offset = (hours * 60 + minutes) * 60;
    Ok(if bytes[0] == b'-' { -offset } else { offset })
}

/// The newest slot of `cadence` due at the local wall clock `local` (UTC
/// epoch seconds plus the zone offset), as that local clock's epoch.
#[must_use]
pub fn newest_due(cadence: Cadence, local: i64) -> i64 {
    const DAY: i64 = 86_400;
    let day = local - local.rem_euclid(DAY);
    let now = local.rem_euclid(DAY) / 60;
    match cadence {
        Cadence::Daily { at } => {
            let at = i64::from(at);
            if now >= at {
                day + at * 60
            } else {
                day - DAY + at * 60
            }
        }
        Cadence::Every {
            interval,
            start,
            end,
        } => {
            let (interval, start, end) = (i64::from(interval), i64::from(start), i64::from(end));
            let last = start + (end - 1 - start) / interval * interval;
            if now < start {
                day - DAY + last * 60
            } else {
                let upto = now.min(end - 1);
                day + (start + (upto - start) / interval * interval) * 60
            }
        }
    }
}

/// The reference that names `row`'s slot at the local clock epoch `slot`:
/// `<row>@YYYY-MM-DDTHH:MM`.
#[must_use]
pub fn slot_reference(row: &str, slot: i64) -> String {
    let text = Timestamp::from_epoch(slot).to_string();
    format!("{row}@{}", text.get(..16).unwrap_or_default())
}

/// The newest due slot of `row` at UTC epoch `now` in a zone `offset`
/// seconds east, as its reference.
#[must_use]
pub fn due_reference(row: &Row, now: i64, offset: i64) -> String {
    slot_reference(&row.id, newest_due(row.cadence, now.saturating_add(offset)))
}

/// Whether the watchdog already spent the slot `reference` names: a
/// [`DUE_ACTION`] or [`SKIP_ACTION`] record of its own with that reference.
#[must_use]
pub fn spent(events: &[Event], reference: &str) -> bool {
    events.iter().any(|event| {
        event.actor == WATCHDOG_ACTOR
            && (event.action == DUE_ACTION || event.action == SKIP_ACTION)
            && event.reference.as_deref() == Some(reference)
    })
}

/// The open zone-unknown episode: the newest watchdog zone record, when it is
/// a [`ZONE_UNKNOWN_ACTION`]. A [`ZONE_KNOWN_ACTION`] after it closes it.
#[must_use]
pub fn zone_episode(events: &[Event]) -> Option<&Event> {
    events
        .iter()
        .rev()
        .find(|event| {
            event.actor == WATCHDOG_ACTOR
                && (event.action == ZONE_UNKNOWN_ACTION || event.action == ZONE_KNOWN_ACTION)
        })
        .filter(|event| event.action == ZONE_UNKNOWN_ACTION)
}

/// The summary of a [`ZONE_UNKNOWN_ACTION`] record.
#[must_use]
pub fn zone_unknown_summary(reason: &str) -> String {
    format!("{reason}; no scheduled wake is delivered until it reads again")
}

/// The wake turn's body: the row tag [`crate::provenance::wake`] on its first
/// line, then the prompt. The send helper puts the watchdog's peer envelope
/// above it, so the pane shows the envelope, the tag and the prompt.
#[must_use]
pub fn turn_text(row: &Row) -> String {
    crate::provenance::first_line(&crate::provenance::wake(&row.id), &row.prompt)
}

#[cfg(test)]
mod tests {
    use super::{
        Cadence, DUE_ACTION, SKIP_ACTION, ZONE_KNOWN_ACTION, ZONE_UNKNOWN_ACTION, due_reference,
        newest_due, parse, slot_reference, spent, turn_text, zone_episode, zone_offset,
    };
    use crate::events::Event;
    use crate::time::Timestamp;

    fn at(text: &str) -> i64 {
        Timestamp::parse(text).expect("fixture instant").epoch()
    }

    fn event(actor: &str, action: &str, reference: &str) -> Event {
        Event::parse_line(&format!(
            r#"{{"ts":"2026-12-07T08:00:00Z","actor":"{actor}","action":"{action}","ref":"{reference}"}}"#
        ))
        .expect("fixture record")
    }

    #[test]
    fn both_owner_uses_parse_and_name_their_slots() {
        let schedule = parse(
            "[workspace]\nx = 1\n[orchestrator_wake]\n\
             rounds = every 30m 08:00-18:00 | Run the fleet pass.\n\
             morning = daily 07:20 | Run the morning brief.\n",
        );
        assert!(schedule.refused.is_empty(), "{:?}", schedule.refused);
        let [rounds, morning] = schedule.rows.as_slice() else {
            panic!("two rows: {:?}", schedule.rows);
        };
        assert_eq!(
            rounds.cadence,
            Cadence::Every {
                interval: 30,
                start: 480,
                end: 1080
            }
        );
        assert_eq!(morning.cadence, Cadence::Daily { at: 440 });
        assert_eq!(
            due_reference(rounds, at("2026-12-07T09:59:00Z"), 3600),
            "rounds@2026-12-07T10:30"
        );
        assert_eq!(
            due_reference(rounds, at("2026-12-07T17:00:00Z"), 3600),
            "rounds@2026-12-07T17:30",
            "after the window the last slot stays the newest"
        );
        assert_eq!(
            due_reference(rounds, at("2026-12-07T06:59:59Z"), 3600),
            "rounds@2026-12-06T17:30",
            "before the window the newest slot is yesterday's last"
        );
        assert_eq!(
            due_reference(morning, at("2026-12-07T06:19:59Z"), 3600),
            "morning@2026-12-06T07:20"
        );
        assert_eq!(
            due_reference(morning, at("2026-12-07T06:20:00Z"), 3600),
            "morning@2026-12-07T07:20"
        );
        assert_eq!(
            turn_text(morning),
            "⟦ae:wake morning⟧\nRun the morning brief."
        );
    }

    #[test]
    fn a_west_zone_and_a_window_of_one_slot_count_from_the_start() {
        let one = Cadence::Every {
            interval: 1439,
            start: 0,
            end: 1439,
        };
        let local = at("2026-12-07T23:59:30Z") - 5 * 3600;
        assert_eq!(
            slot_reference("r", newest_due(one, local)),
            "r@2026-12-07T00:00"
        );
    }

    #[test]
    fn every_refusal_names_its_row_and_the_others_apply() {
        let schedule = parse(
            "[orchestrator_wake]\nok = daily 08:00 | Go.\nwide = every 1440m 08:00-09:00 | x\n\
             tab = daily 08:00\t| x\nok = daily 09:00 | again\n",
        );
        assert_eq!(schedule.rows.len(), 2, "{schedule:?}");
        assert_eq!(schedule.refused.len(), 2, "{schedule:?}");
        assert_eq!(schedule.refused[0].row, "wide");
        assert!(schedule.refused[1].warning().contains("'ok' (line 5)"));
    }

    /// The caps that keep the framed turn far below the send helper's inline
    /// limit: a name of at most 64 bytes, a prompt of at most 1024 bytes, and no
    /// NUL anywhere in the row, which an argv string cannot carry.
    #[test]
    fn the_name_and_prompt_caps_and_a_nul_refuse_the_row() {
        let name = "n".repeat(super::MAX_NAME);
        let prompt = "p".repeat(super::MAX_PROMPT);
        let text = format!(
            "[orchestrator_wake]\n{name} = daily 08:00 | {prompt}\n{name}x = daily 08:00 | x\n\
             wide = daily 08:00 | {prompt}x\nnul = daily 08:00 | a\0b\n"
        );
        let schedule = parse(&text);
        assert_eq!(schedule.rows.len(), 1, "{schedule:?}");
        let reasons: Vec<&str> = schedule.refused.iter().map(|r| r.reason).collect();
        assert_eq!(
            reasons,
            [
                "the name is not a config key",
                "the prompt is longer than 1024 bytes",
                "the row holds a NUL byte"
            ]
        );
    }

    /// The grammar's edges: a name may open with `_` but not a digit or `-`,
    /// and holds `-` and `_` inside; an interval has at most four digits,
    /// `1439m` included; a time is exactly `HH:MM`, `23:59` included.
    #[test]
    fn the_grammar_holds_at_its_edges() {
        let schedule = parse(concat!(
            "[orchestrator_wake]\n",
            "_private = daily 00:00 | a\n",
            "a-b_c = daily 07:25 | h\n",
            "9row = daily 00:00 | b\n",
            "-dash = daily 00:00 | c\n",
            "wide = every 1439m 00:00-23:59 | d\n",
            "padded = every 00001m 00:00-01:00 | e\n",
            "long = daily 07:200 | f\n",
            "dash = daily 07-20 | g\n",
        ));
        let rows: Vec<(&str, &Cadence)> = schedule
            .rows
            .iter()
            .map(|row| (row.id.as_str(), &row.cadence))
            .collect();
        assert_eq!(
            rows,
            [
                ("_private", &Cadence::Daily { at: 0 }),
                ("a-b_c", &Cadence::Daily { at: 7 * 60 + 25 }),
                (
                    "wide",
                    &Cadence::Every {
                        interval: 1439,
                        start: 0,
                        end: 23 * 60 + 59
                    }
                ),
            ]
        );
        let refused: Vec<(&str, &str)> = schedule
            .refused
            .iter()
            .map(|refusal| (refusal.row.as_str(), refusal.reason))
            .collect();
        assert_eq!(
            refused,
            [
                ("9row", "the name is not a config key"),
                ("-dash", "the name is not a config key"),
                ("padded", "the interval is not <N>m with N from 1 to 1439"),
                ("long", "a time is not HH:MM"),
                ("dash", "a time is not HH:MM"),
            ]
        );
    }

    #[test]
    fn the_zone_answer_is_strict() {
        assert_eq!(zone_offset(Some("+0530\n")), Ok(19_800));
        assert_eq!(zone_offset(Some("+0559")), Ok(21_540));
        assert_eq!(zone_offset(Some("-1200")), Ok(-43_200));
        assert_eq!(zone_offset(Some("+1400")), Ok(50_400));
        for bad in ["+1500", "+0560", "UTC", "0530", "+530", "+05:30", ""] {
            assert!(zone_offset(Some(bad)).is_err(), "{bad}");
        }
        assert!(zone_offset(None).is_err_and(|why| why.contains("zone")));
    }

    #[test]
    fn only_the_watchdogs_due_or_skip_record_spends_a_slot() {
        let slot = "rounds@2026-12-07T08:30";
        assert!(spent(&[event("watchdog", DUE_ACTION, slot)], slot));
        assert!(spent(&[event("watchdog", SKIP_ACTION, slot)], slot));
        assert!(!spent(&[event("lead", DUE_ACTION, slot)], slot));
        assert!(!spent(&[event("watchdog", "scheduled-wake", slot)], slot));
        assert!(!spent(
            &[event("watchdog", DUE_ACTION, "rounds@2026-12-07T09:00")],
            slot
        ));
    }

    /// A row that looks like a config block opener is one refused row: the
    /// row after it still applies.
    #[test]
    fn a_block_opener_row_is_refused_alone() {
        let schedule =
            parse("[orchestrator_wake]\nbad = \"\"\"\nfirst = daily 07:00 | Run the pass.\n");
        assert_eq!(
            schedule
                .rows
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            ["first"]
        );
        assert_eq!(
            schedule
                .refused
                .iter()
                .map(|refusal| (refusal.row.as_str(), refusal.line))
                .collect::<Vec<_>>(),
            [("bad", 2)]
        );
    }

    #[test]
    fn the_newest_zone_record_decides_the_episode() {
        let unknown = event("watchdog", ZONE_UNKNOWN_ACTION, "");
        let known = event("watchdog", ZONE_KNOWN_ACTION, "");
        assert!(zone_episode(std::slice::from_ref(&unknown)).is_some());
        assert!(zone_episode(&[unknown.clone(), known.clone()]).is_none());
        assert!(zone_episode(&[known, unknown]).is_some());
        assert!(zone_episode(&[event("lead", ZONE_UNKNOWN_ACTION, "")]).is_none());
    }
}
