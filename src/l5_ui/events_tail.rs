//! The `events-tail` read surface.
//!
//! A monitor pane: a cyan banner, then the last thirty records of the session's
//! event container formatted one line each, then the same formatting applied to
//! every record appended afterwards. It never finishes on its own.

use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

use crate::event_text::{
    char_count, char_prefix, char_slice, complete_prefix, event_line, extract, last_records,
    pad_left_aligned, read_lines,
};

/// How many records the replay shows.
pub const REPLAY_RECORDS: usize = 30;

/// How long a summary may be before it is cut, in CHARACTERS.
const SUMMARY_LIMIT: usize = 60;

/// What a cut summary keeps, in CHARACTERS, before the ellipsis.
const SUMMARY_KEPT: usize = 57;

/// The banner, byte for byte, for the session named `label`.
///
/// The three box lines have FIXED rule widths — the label is interpolated into
/// the top line without re-padding it — so a longer session name makes a longer
/// first line rather than a re-drawn box.
///
/// The surrounding SGR pair is part of the banner: `ESC[1;36m` opens before the
/// box and `ESC[0m` plus a newline closes after it.
///
/// ```
/// let banner = ae::events_tail::banner(b"tg1");
/// assert!(banner.starts_with(b"\x1b[1;36m"));
/// assert!(banner.ends_with(b"\x1b[0m\n"));
/// assert_eq!(banner.iter().filter(|byte| **byte == b'\n').count(), 4);
/// ```
#[must_use]
pub fn banner(label: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"\x1b[1;36m");
    out.extend_from_slice("╭─ ae events — session: ".as_bytes());
    out.extend_from_slice(label);
    out.push(b' ');
    for _ in 0..31 {
        out.extend_from_slice("─".as_bytes());
    }
    out.extend_from_slice("╮\n".as_bytes());
    out.extend_from_slice(
        "│ date+time (UTC)  action   actor                  → target                 summary\n"
            .as_bytes(),
    );
    out.extend_from_slice("╰".as_bytes());
    for _ in 0..74 {
        out.extend_from_slice("─".as_bytes());
    }
    out.extend_from_slice("╯\n".as_bytes());
    out.extend_from_slice(b"\x1b[0m\n");
    out
}

/// One formatted line for one event line, or `None` for a line that is not one.
///
/// `printf '%s  %-8s %-22s → %-22s %s\n'` when the record carries a target and
/// `'%s  %-8s %-22s   %-22s %s\n'` when it does not — note that the arrow's
/// three-byte glyph is replaced by ONE space, so the no-target line is two bytes
/// narrower before its summary and the columns do not actually line up. That
/// asymmetry is in the format strings themselves; it is deliberate, not
/// corrected.
///
/// The timestamp is cut to `MM-DDTHH:MM:SS` — fourteen CHARACTERS from character
/// offset five — so a day rollover stays visible in a monitor pane while the
/// full ISO value stays in the container for audit.
///
/// ```
/// use ae::events_tail::format_event;
///
/// let line = br#"{"ts":"2026-08-20T16:12:52Z","actor":"a:lead","action":"state","summary":"working"}"#;
/// let rendered = format_event(line).expect("an event line");
/// assert!(rendered.starts_with(b"08-20T16:12:52  state    a:lead"));
/// assert!(rendered.ends_with(b" working\n"));
/// assert_eq!(format_event(b"Terminated: 15"), None);
/// ```
#[must_use]
pub fn format_event(line: &[u8]) -> Option<Vec<u8>> {
    let line = event_line(line)?;
    let timestamp = extract(line, "ts");
    let actor = extract(line, "actor");
    let action = extract(line, "action");
    let target = extract(line, "target");
    let summary = extract(line, "summary");

    let mut out = Vec::new();
    out.extend_from_slice(char_slice(&timestamp, 5, 14));
    out.extend_from_slice(b"  ");
    pad_left_aligned(&mut out, &action, 8);
    out.push(b' ');
    pad_left_aligned(&mut out, &actor, 22);
    out.push(b' ');
    if target.is_empty() {
        // The no-target branch's THREE spaces, one of which stands where the
        // separating space would be: `%-22s   %-22s` against `%-22s → %-22s`.
        out.extend_from_slice(b"  ");
    } else {
        out.extend_from_slice("→ ".as_bytes());
    }
    pad_left_aligned(&mut out, &target, 22);
    out.push(b' ');
    out.extend_from_slice(&cut_summary(&summary));
    out.push(b'\n');
    Some(out)
}

/// `if ((${#summary} > 60)); then summary="${summary:0:57}..."; fi`.
fn cut_summary(summary: &[u8]) -> Vec<u8> {
    if char_count(summary) <= SUMMARY_LIMIT {
        return summary.to_vec();
    }
    let mut out = char_prefix(summary, SUMMARY_KEPT).to_vec();
    out.extend_from_slice(b"...");
    out
}

/// The replay: the last [`REPLAY_RECORDS`] complete records of `container`,
/// formatted. An unterminated line is not yet written, so it takes no slot and
/// the follow prints it once its `\n` arrives.
#[must_use]
pub fn replay(container: &[u8]) -> Vec<u8> {
    let window = last_records(complete_prefix(container), REPLAY_RECORDS);
    let mut out = Vec::new();
    for line in read_lines(&window) {
        if let Some(rendered) = format_event(line) {
            out.extend_from_slice(&rendered);
        }
    }
    out
}

/// How long to sleep between checks for a container that does not exist yet,
/// and how long to wait between reads once it does.
pub const POLL: Duration = Duration::from_secs(1);

/// Print the opening, then follow the container until the process is signalled.
///
/// # Errors
///
/// Returns the [`io::Error`] from writing to `out` — a closed pane is the way
/// this ends when it is not a signal.
pub fn follow(dir: &Path, out: &mut impl Write) -> io::Result<std::convert::Infallible> {
    let label = dir
        .file_name()
        .map_or_else(Vec::new, |name| name.as_encoded_bytes().to_vec());
    out.write_all(&banner(&label))?;
    out.flush()?;

    let store = crate::store::open(dir);
    while !store.has_container() {
        std::thread::sleep(POLL);
    }

    // `None` is "the replay window has not been taken yet", which is NOT the
    // same as offset zero: a container that exists but is still empty has
    // offset zero forever, and conflating the two re-entered the replay branch
    // on every poll.
    let mut consumed: Option<usize> = None;
    loop {
        let body = store.container();
        match consumed {
            None => {
                // The first read IS the replay window; everything after it
                // belongs to the follow.
                out.write_all(&replay(&body))?;
                out.flush()?;
                consumed = Some(complete_prefix(&body).len());
            }
            // Truncated or replaced beneath us.
            Some(offset) if body.len() < offset => consumed = None,
            Some(offset) => {
                let fresh = &body[offset..];
                if !fresh.is_empty() {
                    for line in read_lines(fresh) {
                        if let Some(rendered) = format_event(line) {
                            out.write_all(&rendered)?;
                        }
                    }
                    out.flush()?;
                    consumed = Some(offset + complete_prefix(fresh).len());
                }
            }
        }
        std::thread::sleep(POLL);
    }
}

#[cfg(test)]
mod tests {
    use super::{REPLAY_RECORDS, banner, cut_summary, format_event, replay};
    use std::fs;
    use std::path::PathBuf;

    fn text(bytes: &[u8]) -> String {
        String::from_utf8(bytes.to_vec()).expect("test fixtures are utf-8")
    }

    fn container(lines: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        for line in lines {
            out.extend_from_slice(line.as_bytes());
            out.push(b'\n');
        }
        out
    }

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("ae-eventstail-{}-{tag}", std::process::id()))
                .join(tag);
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("scratch");
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_banner_is_the_frozen_bytes() {
        // Written out here, not rebuilt from the same loops the code uses.
        let expected = concat!(
            "\u{1b}[1;36m",
            "╭─ ae events — session: tg1 ───────────────────────────────╮\n",
            "│ date+time (UTC)  action   actor                  → target                 summary\n",
            "╰──────────────────────────────────────────────────────────────────────────╯\n",
            "\u{1b}[0m\n",
        );
        assert_eq!(text(&banner(b"tg1")), expected);
    }

    #[test]
    fn a_longer_label_lengthens_the_first_line_and_leaves_the_rules_alone() {
        let short = banner(b"tg1");
        let long = banner(b"tg11");
        assert_eq!(
            long.len(),
            short.len() + 1,
            "the label is interpolated, never padded"
        );
        let rule = |bytes: &[u8]| {
            text(bytes)
                .lines()
                .nth(2)
                .expect("the bottom rule")
                .to_owned()
        };
        assert_eq!(rule(&short), rule(&long));
    }

    #[test]
    fn the_target_and_no_target_lines_are_the_two_frozen_formats() {
        let with = format_event(
            br#"{"ts":"2026-08-20T16:12:54Z","actor":"fake:lead","action":"send","target":"fake:worker","summary":"body"}"#,
        )
        .expect("an event");
        let without = format_event(
            br#"{"ts":"2026-08-20T16:12:52Z","actor":"fake:lead","action":"state","summary":"building the healthy fixture"}"#,
        )
        .expect("an event");
        // Measured byte offsets: the summary starts at
        // 75 with a target and at 73 without one, because the arrow's glyph is
        // three bytes and its replacement is one space.
        assert_eq!(
            with.windows(4).position(|w| w == b"body"),
            Some(75),
            "{}",
            text(&with)
        );
        assert_eq!(
            without.windows(8).position(|w| w == b"building"),
            Some(73),
            "{}",
            text(&without)
        );
        assert_eq!(&with[48..51], "→".as_bytes());
    }

    #[test]
    fn the_timestamp_is_fourteen_characters_from_offset_five() {
        let rendered = format_event(br#"{"ts":"2026-08-20T16:12:52Z","actor":"a","action":"x"}"#)
            .expect("an event");
        assert!(rendered.starts_with(b"08-20T16:12:52  "));
        // A short or absent timestamp is an empty column, not a panic.
        let short = format_event(br#"{"ts":"2026","actor":"a","action":"x"}"#).expect("an event");
        assert!(short.starts_with(b"  x       "), "{}", text(&short));
        let none = format_event(br#"{"actor":"a","action":"x"}"#).expect("an event");
        assert!(none.starts_with(b"  x       "), "{}", text(&none));
    }

    #[test]
    fn a_long_summary_is_cut_after_fifty_seven_characters() {
        // The G11 capture's own summary, and its own expected cut. 62 characters
        // in 66 bytes: only a CHARACTER count exceeds 60 here and only a
        // CHARACTER slice stops after `and `.
        let summary = "⟦ae:msg from fake:lead⟧ quote class: he said \"hello\" and 'bye'";
        assert_eq!(summary.chars().count(), 62);
        assert_eq!(summary.len(), 66);
        assert_eq!(
            text(&cut_summary(summary.as_bytes())),
            "⟦ae:msg from fake:lead⟧ quote class: he said \"hello\" and ..."
        );
    }

    #[test]
    fn a_summary_at_the_limit_is_left_alone() {
        let sixty = "x".repeat(60);
        assert_eq!(cut_summary(sixty.as_bytes()), sixty.as_bytes());
        let sixty_one = "x".repeat(61);
        assert_eq!(
            text(&cut_summary(sixty_one.as_bytes())),
            format!("{}...", "x".repeat(57)),
            "the boundary is > 60, not >= 60"
        );
        // Sixty multibyte characters are 120 bytes and still under the limit: a
        // byte test would have cut this one.
        let wide = "α".repeat(60);
        assert_eq!(cut_summary(wide.as_bytes()), wide.as_bytes());
    }

    #[test]
    fn a_line_that_is_not_an_event_is_no_line_at_all() {
        assert_eq!(format_event(b""), None);
        assert_eq!(format_event(b"Terminated: 15"), None);
        assert_eq!(format_event(b" {\"ts\":\"x\"}"), None);
        // Unlike the request sensor, this surface does NOT require a ref: every
        // brace-prefixed line is shown, which is why an unknown action appears.
        let unknown =
            format_event(br#"{"ts":"2026-08-20T16:00:00Z","actor":"a","action":"frobnicate"}"#);
        assert!(text(&unknown.expect("shown")).contains("frobnicate"));
    }

    #[test]
    fn the_replay_is_the_last_thirty_records() {
        let mut lines = Vec::new();
        for index in 0..35 {
            lines.push(format!(
                r#"{{"ts":"2026-08-20T16:00:{index:02}Z","actor":"a","action":"n{index}"}}"#
            ));
        }
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let rendered = text(&replay(&container(&refs)));
        assert_eq!(rendered.lines().count(), REPLAY_RECORDS);
        assert!(rendered.contains("n5 "), "the 30th-from-last is n5");
        assert!(!rendered.contains("n4 "), "n4 is one too far back");
        assert!(rendered.contains("n34"));
    }

    #[test]
    fn an_unterminated_remainder_takes_no_replay_slot_and_is_never_shown() {
        let mut body = Vec::new();
        for index in 0..31 {
            body.extend_from_slice(
                format!(
                    r#"{{"ts":"2026-08-20T16:00:{index:02}Z","actor":"a","action":"n{index}"}}"#
                )
                .as_bytes(),
            );
            body.push(b'\n');
        }
        body.extend_from_slice(br#"{"ts":"2026-08-20T16:00:99Z","actor":"a","action":"tor"#);
        let rendered = text(&replay(&body));
        assert_eq!(
            rendered.lines().count(),
            REPLAY_RECORDS,
            "the remainder is not yet written: thirty complete records show"
        );
        assert!(!rendered.contains("tor"));
        assert!(rendered.contains("n30"));
        assert!(rendered.contains("n1 "));
        assert!(!rendered.contains("n0 "));
    }

    /// A pane that appends the next piece of the journal as each read is
    /// flushed, and closes after the last one.
    struct Pane {
        journal: PathBuf,
        appends: Vec<String>,
        flushes: usize,
        shown: Vec<u8>,
    }

    impl std::io::Write for Pane {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.shown.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.flushes += 1;
            // The first flush is the banner; every later one is a read.
            if self.flushes == 1 {
                return Ok(());
            }
            let Some(piece) = self.appends.get(self.flushes - 2) else {
                return Err(std::io::Error::other("the pane closes"));
            };
            let mut file = fs::OpenOptions::new().append(true).open(&self.journal)?;
            std::io::Write::write_all(&mut file, piece.as_bytes())
        }
    }

    #[test]
    fn the_follow_shows_each_appended_record_once() {
        let scratch = Scratch::new("follow-once");
        let first = r#"{"ts":"2026-08-20T16:00:00Z","actor":"a","action":"first","summary":"the longest of the three records"}"#;
        let second = r#"{"ts":"2026-08-20T16:00:01Z","actor":"a","action":"second"}"#;
        let third = r#"{"ts":"2026-08-20T16:00:02Z","actor":"a","action":"third"}"#;
        let journal = crate::store::open(&scratch.0).events_path();
        fs::write(&journal, container(&[first])).expect("journal");
        let (half, rest) = third.split_at(third.len() / 2);
        let mut pane = Pane {
            journal,
            appends: vec![format!("{second}\n{half}"), format!("{rest}\n")],
            flushes: 0,
            shown: Vec::new(),
        };
        assert!(super::follow(&scratch.0, &mut pane).is_err());
        let label = scratch.0.file_name().expect("a name");
        let mut want = banner(label.as_encoded_bytes());
        want.extend(replay(&container(&[first])));
        for line in [second, third] {
            want.extend(format_event(line.as_bytes()).expect("an event line"));
        }
        assert_eq!(text(&pane.shown), text(&want));
    }

    #[test]
    fn an_absent_or_unreadable_container_replays_nothing() {
        // One answer for "no container" and for "no permission": no lines, no
        // complaint.
        let scratch = Scratch::new("nolog");
        let missing = crate::store::open(&scratch.0).container();
        assert!(missing.is_empty());
        assert!(replay(&missing).is_empty());
        // A directory where the container should be reads the same way.
        fs::create_dir_all(crate::store::open(&scratch.0).events_path())
            .expect("a directory in its place");
        assert!(replay(&crate::store::open(&scratch.0).container()).is_empty());
    }
}
