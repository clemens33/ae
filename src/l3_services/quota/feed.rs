//! Claude's quota as its statusline sees it — the payload a statusline hands
//! `ae _quota-feed` — and ae's own record of it. Both are hostile input, both
//! are pure bytes-to-values boundaries, and nothing here builds a level.

use std::fmt::Write as _;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt as _;
use std::path::PathBuf;

use crate::json;

use super::{ParseError, epoch, percent};

/// The most of a payload ae keeps; a longer one is drained and discarded whole.
pub const STDIN_MAX: usize = 64 * 1024;

/// Three 512-byte blocks cover the longest scope, both windows and 16 clocks.
pub const RECORD_MAX: usize = 1536;

/// A record's scope path, in bytes.
pub const SCOPE_MAX: usize = 512;

/// Fractional digits a percentage may carry: the shortest spelling of the
/// vendor's value is kept exactly, and one needing more is not recorded.
pub const PCT_FRACTION_MAX: usize = 20;

/// Remember the most recent sessions of each login, oldest first.
const SESSIONS_MAX: usize = 16;

/// The directory under the ae state root that holds one record per scope.
pub const DIR: &str = "quota-feed";

const HEADER: &str = "ae-quota-feed 2";
const LEGACY_HEADER: &str = "ae-quota-feed 1";

/// The latest second a four-digit year can name.
const EPOCH_MAX: i64 = 253_402_300_799;

/// Payload field, the `/usage` cache's bucket for it, minutes — record order.
const WINDOWS: [(&str, &str, u32); 2] = [
    ("five_hour", "session", 300),
    ("seven_day", "weekly_all", 10_080),
];

/// One window a payload stated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    /// The `/usage` cache's bucket name for this window.
    pub bucket: &'static str,
    /// The window's length.
    pub window_minutes: u32,
    /// The used percentage, 0 to 100, in the shortest spelling of its value.
    pub used_percent: String,
    /// The window's reset, Unix epoch seconds.
    pub resets_at: i64,
    /// When ae received this window, or zero for an unstamped extraction.
    pub received_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Session {
    id_hash: u64,
    clock_ms: u64,
}

pub(super) struct Payload {
    session: Option<Session>,
    windows: Vec<Window>,
}

/// What ae keeps for one Claude scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// The canonical `.claude.json` path that names the scope.
    pub scope: PathBuf,
    /// The held windows, in record order, at least one.
    pub windows: Vec<Window>,
    /// Scope-bound comparison digest, absent for anonymous and older records.
    pub(super) login: Option<String>,
    sessions: Vec<Session>,
}

/// Read `input` to its end, so the writer upstream never meets a closed pipe,
/// keeping at most [`STDIN_MAX`] bytes: `None` when over it or a read failed.
pub fn drain(input: &mut impl Read) -> Option<Vec<u8>> {
    let mut kept = Vec::new();
    let mut over = false;
    let mut chunk = [0_u8; 8192];
    loop {
        match input.read(&mut chunk) {
            Ok(0) => return (!over).then_some(kept),
            Ok(read) if !over && kept.len() + read <= STDIN_MAX => {
                kept.extend_from_slice(chunk.get(..read).unwrap_or_default());
            }
            Ok(_) => {
                over = true;
                kept = Vec::new();
            }
            Err(why) if why.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
}

/// The valid windows a payload states, without a receive time.
#[must_use]
pub fn extract(payload: &[u8]) -> Vec<Window> {
    decode(payload, 0).map(|p| p.windows).unwrap_or_default()
}

fn session(root: &json::Value) -> Option<Session> {
    let id = root.get_str("session_id").filter(|id| !id.is_empty())?;
    let json::Value::Raw(clock) = root.get("cost")?.get("total_api_duration_ms")? else {
        return None;
    };
    Some(Session {
        id_hash: crate::board::fnv_fold(crate::board::FNV_BASIS, id.as_bytes()),
        clock_ms: clock.parse().ok()?,
    })
}

/// A session can advance its clock even when the payload states no window.
pub(super) fn decode(payload: &[u8], received_at: i64) -> Option<Payload> {
    let root = json::parse_verbatim(std::str::from_utf8(payload).ok()?).ok()?;
    let session = session(&root);
    let limits = root.get("rate_limits");
    let windows: Vec<_> = WINDOWS
        .iter()
        .filter_map(|&(field, bucket, window_minutes)| {
            let window = limits?.get(field)?;
            let used_percent = percent(window.get("used_percentage"))
                .and_then(|literal| literal.parse::<f64>().ok())
                .and_then(spelled)?;
            let resets_at =
                epoch(window.get("resets_at")).filter(|at| (1..=EPOCH_MAX).contains(at))?;
            Some(Window {
                bucket,
                window_minutes,
                used_percent,
                resets_at,
                received_at,
            })
        })
        .collect();
    (session.is_some() || !windows.is_empty()).then_some(Payload { session, windows })
}

/// A percentage's one spelling: the shortest decimal round-tripping the value.
fn spelled(value: f64) -> Option<String> {
    if !(0.0..=100.0).contains(&value) {
        return None;
    }
    // `-0.0` is in range and would spell a sign.
    let text = format!("{}", value.abs());
    let digits = |part: &str, max: usize| {
        (1..=max).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_digit())
    };
    let spelled = match text.split_once('.') {
        Some((whole, fraction)) => digits(whole, 3) && digits(fraction, PCT_FRACTION_MAX),
        None => digits(&text, 3),
    };
    spelled.then_some(text)
}

/// FNV-1a 64 of `scope`; the record carries the scope, so a collision reads foreign.
#[must_use]
pub fn file_name(scope: &std::path::Path) -> String {
    let hash = crate::board::fnv_fold(crate::board::FNV_BASIS, scope.as_os_str().as_bytes());
    format!("claude-{hash:016x}")
}

/// Apply one redraw to this login. Only an answer that started at or after
/// a held reading can lower it or move its reset while it is still live.
pub(super) fn update(
    scope: PathBuf,
    held: Option<&Record>,
    mut payload: Payload,
    now: i64,
    login: impl FnOnce() -> Option<String>,
) -> Option<Record> {
    let held = held.filter(|record| record.scope == scope);
    let mut next = held.cloned().unwrap_or(Record {
        scope,
        login: None,
        windows: Vec::new(),
        sessions: Vec::new(),
    });
    let mut started = None;
    if let Some(session) = payload.session {
        let previous = next
            .sessions
            .iter()
            .find(|old| old.id_hash == session.id_hash)
            .map(|old| old.clock_ms);
        if previous == Some(session.clock_ms) {
            return None; // Idle redraw. Neither the readings nor the session order move.
        }
        if previous.is_none_or(|clock| session.clock_ms > clock) {
            if let Some(clock) = previous {
                // The limits date from the start of the answer, in whole seconds.
                let elapsed = (session.clock_ms - clock) / 1_000;
                started = Some(now.saturating_sub(i64::try_from(elapsed).ok()?));
            }
            next.sessions.retain(|old| old.id_hash != session.id_hash);
            if next.sessions.len() == SESSIONS_MAX {
                next.sessions.remove(0);
            }
            next.sessions.push(session);
        }
    }

    // After a clock correction, a time the reader rejects cannot block a new reading.
    next.windows.retain(|window| {
        window.resets_at > now && window.received_at.saturating_sub(now) < super::FUTURE_SKEW_SECS
    });
    payload.windows.retain(|w| w.resets_at > now);
    if !payload.windows.is_empty() {
        let current = login();
        if next.login != current && started.is_none() && !next.windows.is_empty() {
            return (held != Some(&next)).then_some(next); // Remember only the cold clock.
        }
        next.windows.retain(|_| next.login == current);
        next.login = current;
    }
    for window in payload.windows {
        let Some(old) = next
            .windows
            .iter_mut()
            .find(|old| old.bucket == window.bucket)
        else {
            next.windows.push(window);
            continue;
        };
        if started.is_some_and(|at| at >= old.received_at)
            || (window.resets_at == old.resets_at
                && window.used_percent.parse::<f64>().ok()?
                    > old.used_percent.parse::<f64>().ok()?)
        {
            *old = window;
        }
    }
    next.windows
        .sort_unstable_by_key(|window| window.window_minutes);
    (!next.windows.is_empty() && held != Some(&next)).then_some(next)
}

/// The record's text, or `None` when [`parse`] would not give the same record
/// back: the writer never publishes what its reader refuses.
#[must_use]
pub fn render(record: &Record) -> Option<String> {
    let mut text = format!("{HEADER}\nscope {}\n", record.scope.to_str()?);
    if let Some(login) = &record.login {
        writeln!(text, "login {login}").ok()?;
    }
    for window in &record.windows {
        let (bucket, used) = (window.bucket, &window.used_percent);
        let (resets, received) = (window.resets_at, window.received_at);
        writeln!(text, "window {bucket} {used} {resets} {received}").ok()?;
    }
    for Session { id_hash, clock_ms } in &record.sessions {
        writeln!(text, "session {id_hash:016x} {clock_ms}").ok()?;
    }
    (parse(text.as_bytes()).as_ref() == Ok(record)).then_some(text)
}

/// Read the text [`render`] writes or a version 1 record with a shared time.
///
/// # Errors
///
/// [`ParseError::Utf8`] for bytes that are not UTF-8, else [`ParseError::Shape`].
pub fn parse(bytes: &[u8]) -> Result<Record, ParseError> {
    if bytes.len() > RECORD_MAX {
        return Err(ParseError::Shape);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| ParseError::Utf8)?;
    let body = text.strip_suffix('\n').ok_or(ParseError::Shape)?;
    let mut lines = body.split('\n').peekable();
    let legacy = match lines.next() {
        Some(HEADER) => false,
        Some(LEGACY_HEADER) => true,
        _ => return Err(ParseError::Shape),
    };
    let scope = lines
        .next()
        .and_then(|line| line.strip_prefix("scope "))
        .filter(|scope| {
            scope.starts_with('/')
                && scope.len() <= SCOPE_MAX
                && !scope.chars().any(char::is_control)
        })
        .ok_or(ParseError::Shape)?;
    let shared = if legacy {
        Some(
            lines
                .next()
                .and_then(|line| line.strip_prefix("received "))
                .and_then(epoch_text)
                .ok_or(ParseError::Shape)?,
        )
    } else {
        None
    };
    let login = lines.peek().and_then(|line| line.strip_prefix("login "));
    if let Some(id) = login {
        if legacy || id.len() != 64 || !id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(ParseError::Shape);
        }
        lines.next();
    }
    let mut windows: Vec<Window> = Vec::new();
    while let Some(line) = lines.next_if(|line| line.starts_with("window ")) {
        let after = windows.last().map_or(0, |held| held.window_minutes);
        windows.push(parse_window(line, shared, after).ok_or(ParseError::Shape)?);
    }
    if windows.is_empty() {
        return Err(ParseError::Shape);
    }
    let mut sessions: Vec<Session> = Vec::new();
    for line in lines {
        if legacy || sessions.len() == SESSIONS_MAX {
            return Err(ParseError::Shape);
        }
        let session = parse_session(line).ok_or(ParseError::Shape)?;
        if sessions.iter().any(|old| old.id_hash == session.id_hash) {
            return Err(ParseError::Shape);
        }
        sessions.push(session);
    }
    Ok(Record {
        scope: PathBuf::from(scope),
        login: login.map(str::to_owned),
        windows,
        sessions,
    })
}

fn parse_window(line: &str, shared: Option<i64>, after: u32) -> Option<Window> {
    let mut fields = line.strip_prefix("window ")?.split(' ');
    let name = fields.next()?;
    let &(_, bucket, window_minutes) = WINDOWS
        .iter()
        .find(|(_, bucket, minutes)| *bucket == name && *minutes > after)?;
    let used = fields.next()?;
    if spelled(used.parse().ok()?)? != used {
        return None;
    }
    let resets_at = epoch_text(fields.next()?)?;
    let received_at = match shared {
        Some(at) => at,
        None => epoch_text(fields.next()?)?,
    };
    fields.next().is_none().then_some(Window {
        bucket,
        window_minutes,
        used_percent: used.to_owned(),
        resets_at,
        received_at,
    })
}

fn parse_session(line: &str) -> Option<Session> {
    let fields = line.strip_prefix("session ")?;
    let (hash, clock) = fields.split_once(' ')?;
    let id_hash = u64::from_str_radix(hash, 16).ok()?;
    let clock_ms = clock.parse::<u64>().ok()?;
    (format!("{id_hash:016x} {clock_ms}") == fields).then_some(Session { id_hash, clock_ms })
}

/// A positive epoch in its one spelling: no sign, no leading zero.
fn epoch_text(text: &str) -> Option<i64> {
    let canonical = text.bytes().all(|byte| byte.is_ascii_digit()) && !text.starts_with('0');
    canonical
        .then(|| text.parse().ok())
        .flatten()
        .filter(|at| (1..=EPOCH_MAX).contains(at))
}

#[cfg(test)]
mod tests {
    use super::super::{Budget, FEED_CAP, publish_feed, read_feed};
    use super::{PCT_FRACTION_MAX, SCOPE_MAX, STDIN_MAX, Window, extract, parse, render};
    use std::io::Cursor;
    use std::path::PathBuf;

    const BOTH: &str = r#"{"rate_limits":{"five_hour":{"used_percentage":42,"resets_at":4070908800},"seven_day":{"used_percentage":84,"resets_at":4070908800}}}"#;

    fn windows(five: &str, seven: &str) -> Vec<Window> {
        extract(
            format!(r#"{{"rate_limits":{{"five_hour":{five},"seven_day":{seven}}}}}"#).as_bytes(),
        )
    }

    /// A whole header 2 record: a receive time per window, then the sessions
    /// (hash of the id, API clock).
    fn header_two(scope: &str) -> String {
        format!(
            "ae-quota-feed 2\nscope {scope}\nwindow session 42 4070908800 1000\nwindow weekly_all 84 4070908800 900\nsession 00000000000000aa 0\nsession 0123456789abcdef 1470\n"
        )
    }

    #[test]
    fn the_drain_keeps_up_to_the_cap_and_consumes_every_byte_past_it() {
        let mut exact = Cursor::new(vec![b' '; STDIN_MAX]);
        assert_eq!(
            super::drain(&mut exact).map(|kept| kept.len()),
            Some(STDIN_MAX)
        );
        // The SAME valid payload: under the cap it records, one byte over it
        // records nothing, and either way the input is read to its end.
        let mut padded = BOTH.as_bytes().to_vec();
        padded.resize(STDIN_MAX, b' ');
        assert_eq!(
            extract(&super::drain(&mut Cursor::new(padded.clone())).unwrap_or_default()).len(),
            2
        );
        padded.push(b' ');
        let mut over = Cursor::new(padded);
        assert_eq!(super::drain(&mut over), None);
        assert_eq!(
            over.position(),
            u64::try_from(STDIN_MAX + 1).unwrap_or(u64::MAX)
        );
    }

    #[test]
    fn each_window_is_judged_alone_and_an_empty_answer_records_nothing() {
        let valid = r#"{"used_percentage":42,"resets_at":4070908800}"#;
        let kept = windows(valid, r#"{"used_percentage":"84","resets_at":4070908800}"#);
        assert_eq!(
            kept.iter().map(|window| window.bucket).collect::<Vec<_>>(),
            ["session"]
        );
        let kept = windows("null", valid);
        assert_eq!(
            kept.iter()
                .map(|window| (window.bucket, window.window_minutes))
                .collect::<Vec<_>>(),
            [("weekly_all", 10_080)]
        );
        for payload in [
            r#"{"rate_limits":null}"#,
            r#"{"rate_limits":[]}"#,
            "{}",
            "",
            "\u{0}",
        ] {
            assert!(extract(payload.as_bytes()).is_empty(), "{payload:?}");
        }
    }

    #[test]
    fn a_percentage_keeps_the_vendor_value_exactly_inside_its_bounds() {
        let spelled = |used: &str| {
            windows(
                &format!(r#"{{"used_percentage":{used},"resets_at":4070908800}}"#),
                "null",
            )
            .first()
            .map(|window| window.used_percent.clone())
        };
        for (used, kept) in [
            ("79.999", "79.999"),
            ("42.50", "42.5"),
            ("-0.0", "0"),
            ("100", "100"),
            ("1e-7", "0.0000001"),
            ("2e1", "20"),
        ] {
            assert_eq!(spelled(used).as_deref(), Some(kept), "{used}");
        }
        let longest = format!("0.{}1", "0".repeat(PCT_FRACTION_MAX - 1));
        assert_eq!(spelled(&longest).as_deref(), Some(longest.as_str()));
        for used in ["100.0001", "-1", "1e-30", "\"42\"", "null", "1e400"] {
            assert_eq!(spelled(used), None, "{used}");
        }
        assert!(windows(r#"{"used_percentage":1,"resets_at":1.5}"#, "null").is_empty());
        assert!(windows(r#"{"used_percentage":1,"resets_at":0}"#, "null").is_empty());
    }

    #[test]
    fn a_header_one_record_is_read_and_every_other_spelling_is_refused() {
        let text = "ae-quota-feed 1\nscope /home/u/.claude.json\nreceived 1000\nwindow session 42 4070908800\nwindow weekly_all 84 4070908800\n";
        assert!(parse(text.as_bytes()).is_ok());
        for (from, to) in [
            ("received 1000", "received 01000"),
            ("received 1000", "received +1000"),
            ("session 42 ", "session 042 "),
            ("session 42 ", "session 42.0 "),
            ("session 42 ", "session 42  "),
            ("4070908800\nwindow", "4070908800 \nwindow"),
            (
                "window session 42 4070908800\nwindow weekly_all 84 4070908800\n",
                "window weekly_all 84 4070908800\nwindow session 42 4070908800\n",
            ),
            (
                "window weekly_all 84 4070908800\n",
                "window session 84 4070908800\n",
            ),
            ("window session", "window weekly_scoped"),
            ("scope /home", "scope home"),
            ("scope /home", "scope /h\u{7}ome"),
            ("1000\n", "1000\r\n"),
        ] {
            assert!(
                parse(text.replacen(from, to, 1).as_bytes()).is_err(),
                "{from:?} -> {to:?}"
            );
        }
        let only = "ae-quota-feed 1\nscope /a\nreceived 1\n";
        assert!(parse(only.as_bytes()).is_err());
        assert!(parse(text.trim_end().as_bytes()).is_err());
        assert!(parse(format!("{text}window weekly_all 84 4070908800\n").as_bytes()).is_err());
        assert!(parse(b"ae-quota-feed 1\nscope /\xff\nreceived 1\nwindow session 1 1\n").is_err());
    }

    #[test]
    fn the_writer_publishes_nothing_its_own_reader_would_refuse() {
        let longest = format!("/{}", "a".repeat(SCOPE_MAX - 1));
        let held = parse(header_two(&longest).as_bytes()).expect("the longest scope");
        assert!(render(&held).is_some());
        for scope in [
            format!("{longest}b"),
            "relative".to_owned(),
            "/a\nb".to_owned(),
        ] {
            let mut odd = held.clone();
            odd.scope = PathBuf::from(&scope);
            assert_eq!(render(&odd), None, "{scope:?}");
        }
        let mut odd = held;
        if let Some(window) = odd.windows.first_mut() {
            window.used_percent = "042".to_owned();
        }
        assert_eq!(render(&odd), None);
    }

    #[test]
    fn the_drain_keeps_sixty_four_kibibytes_and_not_one_byte_more() {
        // 65_536 is the plan's bound, spelled apart from the constant it pins.
        let padded = |len: usize| {
            let mut payload = BOTH.as_bytes().to_vec();
            payload.resize(len, b' ');
            Cursor::new(payload)
        };
        let kept = super::drain(&mut padded(65_536)).unwrap_or_default();
        assert_eq!(extract(&kept).len(), 2);
        assert_eq!(super::drain(&mut padded(65_537)), None);
    }

    /// A reader that answers each read from its script, then reports the end.
    struct Scripted(Vec<Result<&'static [u8], std::io::ErrorKind>>);

    impl std::io::Read for Scripted {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.0.is_empty() {
                return Ok(0);
            }
            let bytes = self.0.remove(0)?;
            buf[..bytes.len()].copy_from_slice(bytes);
            Ok(bytes.len())
        }
    }

    #[test]
    fn an_interrupted_read_is_retried_and_any_other_failure_keeps_nothing() {
        use std::io::ErrorKind::{Interrupted, Other};
        let drained = |script| super::drain(&mut Scripted(script));
        let ab = b"ab".as_slice();
        assert_eq!(
            drained(vec![Err(Interrupted), Ok(ab), Ok(b"c")]),
            Some(b"abc".to_vec())
        );
        assert_eq!(drained(vec![Ok(ab), Err(Other), Ok(b"c")]), None);
    }

    /// A contract pin, not a plan rule: `parse` judges the record bound before
    /// it decodes a byte, so one byte over it is a shape refusal whatever the
    /// bytes hold.
    #[test]
    fn the_record_cap_is_judged_before_the_bytes_are_decoded() {
        use super::{ParseError, RECORD_MAX};
        assert_eq!(parse(&[0xff; RECORD_MAX]), Err(ParseError::Utf8));
        assert_eq!(parse(&[0xff; RECORD_MAX + 1]), Err(ParseError::Shape));
    }

    const NOW: i64 = 1_790_000_000;
    /// The resets of the two windows, five-hour and weekly.
    const FIVE: i64 = NOW + 1_000;
    const WEEK: i64 = NOW + 400_000;

    /// One window as the reader shows it: bucket, percentage, reset, receive time.
    type Seen = (String, String, i64, i64);

    fn five(used: &str, received: i64) -> Seen {
        ("session".to_owned(), used.to_owned(), FIVE, received)
    }

    fn week(used: &str, resets: i64, received: i64) -> Seen {
        ("weekly_all".to_owned(), used.to_owned(), resets, received)
    }

    /// The payload fields that name a session and its API clock.
    fn by(id: &str, clock: u32) -> String {
        format!(r#""session_id":"{id}","cost":{{"total_api_duration_ms":{clock}}}"#)
    }

    /// The payload's five-hour and weekly windows, as (percentage, reset).
    fn limits(five: Option<(u32, i64)>, week: Option<(u32, i64)>) -> String {
        let one = |(used, resets): (u32, i64)| {
            format!(r#"{{"used_percentage":{used},"resets_at":{resets}}}"#)
        };
        let stated: Vec<String> = [("five_hour", five), ("seven_day", week)]
            .into_iter()
            .filter_map(|(field, window)| Some(format!(r#""{field}":{}"#, one(window?))))
            .collect();
        format!(r#""rate_limits":{{{}}}"#, stated.join(","))
    }

    /// One Claude login in a scratch state root, fed through the product's
    /// writer and read through its reader, each at the second the test names.
    struct Login {
        root: PathBuf,
        home: PathBuf,
    }

    impl Drop for Login {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    impl Login {
        fn new(tag: &str) -> Self {
            let root = PathBuf::from(format!("/tmp/ae-feedhold-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("home")).expect("a scratch home");
            let root = std::fs::canonicalize(&root).expect("a canonical root");
            let home = root.join("home");
            Self { root, home }
        }

        /// A login whose scope path is exactly [`SCOPE_MAX`] bytes long.
        fn with_the_longest_scope(tag: &str) -> Self {
            let mut login = Self::new(tag);
            let mut left = SCOPE_MAX - login.scope().as_os_str().len();
            while left > 0 {
                let part = if left > 201 { 200 } else { left };
                login.home.push("h".repeat(part - 1));
                left -= part;
            }
            std::fs::create_dir_all(&login.home).expect("a deep scratch home");
            assert_eq!(login.scope().as_os_str().len(), SCOPE_MAX);
            login
        }

        fn scope(&self) -> PathBuf {
            self.home.join(".claude.json")
        }

        /// One redraw of a statusline at `now`: `fields` are the payload's own.
        fn redraw(&self, now: i64, fields: &[&str]) {
            let payload = format!("{{{}}}", fields.join(","));
            publish_feed(&self.root, None, Some(&self.home), payload.as_bytes(), now);
        }

        /// What the reader shows at `now`.
        fn seen(&self, now: i64) -> Vec<Seen> {
            read_feed(
                Some(&self.root.join("sessions")),
                Some(&self.scope()),
                None,
                now,
                &mut Budget::new(),
            )
            .expect("a record the reader accepts")
            .into_iter()
            .map(|row| {
                (
                    row.bucket,
                    row.used_percent.unwrap_or_default(),
                    row.resets_at.unwrap_or_default(),
                    row.observed_at.unwrap_or_default(),
                )
            })
            .collect()
        }

        /// The record's own text.
        fn record(&self) -> String {
            let (dir, name) = (self.root.join(super::DIR), super::file_name(&self.scope()));
            let read = crate::store::read_capped_in(&dir, &name, FEED_CAP);
            let Ok(crate::store::SourceRead::Ready(bytes)) = read else {
                panic!("no record under {}", dir.display());
            };
            String::from_utf8(bytes).expect("a text record")
        }

        /// Plant `text` as the record of this login.
        fn plant(&self, text: &str) {
            let dir = self.root.join(super::DIR);
            std::fs::create_dir_all(&dir).expect("a feed directory");
            std::fs::write(dir.join(super::file_name(&self.scope())), text).expect("a record");
        }
    }

    /// Plan test 1, C2 and C4: the idle window's old 58 % neither replaces the
    /// held 81 % nor refreshes a time, however late it is drawn again.
    #[test]
    fn feedhold_an_idle_redraw_changes_nothing_and_refreshes_no_time() {
        let login = Login::new("idle");
        login.redraw(NOW - 100, &[&by("b", 50), &limits(None, Some((58, WEEK)))]);
        let working = limits(Some((40, FIVE)), Some((81, WEEK)));
        login.redraw(NOW, &[&by("a", 100), &working]);
        let held = login.record();
        let shown = [five("40", NOW), week("81", WEEK, NOW)];
        assert_eq!(login.seen(NOW), shown);
        for (at, id, clock, stated) in [
            (30, "b", 50, limits(None, Some((58, WEEK)))),
            (31, "b", 50, limits(Some((10, FIVE)), Some((58, WEEK)))),
            (600, "b", 50, limits(None, Some((58, WEEK)))),
            (601, "a", 100, working),
        ] {
            login.redraw(NOW + at, &[&by(id, clock), &stated]);
            assert_eq!(login.record(), held, "{id} at +{at}");
        }
        assert_eq!(login.seen(NOW + 601), shown);
    }

    /// Plan test 2, C3 then C1. A new session states limits at clock 0, before
    /// its first answer (measured), so that is the first clock here.
    #[test]
    fn feedhold_an_unknown_session_never_lowers_and_counts_from_its_next_answer() {
        let login = Login::new("unknown");
        login.redraw(NOW, &[&by("a", 100), &limits(None, Some((81, WEEK)))]);
        login.redraw(NOW + 10, &[&by("c", 0), &limits(None, Some((58, WEEK)))]);
        assert_eq!(login.seen(NOW + 10), [week("81", WEEK, NOW)]);
        // Refused, yet remembered: the same clock is an idle redraw now, and
        // not a second unknown session that could raise the value.
        login.redraw(NOW + 15, &[&by("c", 0), &limits(None, Some((82, WEEK)))]);
        assert_eq!(login.seen(NOW + 15), [week("81", WEEK, NOW)]);
        login.redraw(
            NOW + 20,
            &[&by("c", 1_065), &limits(None, Some((82, WEEK)))],
        );
        assert_eq!(login.seen(NOW + 20), [week("82", WEEK, NOW + 20)]);
    }

    /// Plan test 3: the vendor cut the usage. The next answer brings it at
    /// once, and an idle window's old number does not undo it.
    #[test]
    fn feedhold_a_vendor_cut_is_accepted_at_once_and_stands_against_an_idle_redraw() {
        let login = Login::new("cut");
        login.redraw(NOW - 10, &[&by("b", 50), &limits(None, Some((81, WEEK)))]);
        login.redraw(NOW, &[&by("a", 100), &limits(None, Some((81, WEEK)))]);
        login.redraw(NOW + 60, &[&by("a", 200), &limits(None, Some((20, WEEK)))]);
        let cut = [week("20", WEEK, NOW + 60)];
        assert_eq!(login.seen(NOW + 60), cut);
        login.redraw(NOW + 90, &[&by("b", 50), &limits(None, Some((81, WEEK)))]);
        assert_eq!(login.seen(NOW + 90), cut);
    }

    /// Plan test 4, C1: an answer refreshes the time also when its numbers
    /// equal the held ones, without a minimum age.
    #[test]
    fn feedhold_an_answer_with_flat_numbers_refreshes_the_time() {
        let login = Login::new("flat");
        for (at, clock) in [(0, 100), (30, 200), (100, 300)] {
            login.redraw(
                NOW + at,
                &[&by("a", clock), &limits(None, Some((20, WEEK)))],
            );
            assert_eq!(login.seen(NOW + at), [week("20", WEEK, NOW + at)]);
        }
    }

    /// Plan test 5, C4: a window the payload does not state keeps its own time
    /// until its reset. Reader and writer drop it then, and the writer takes
    /// no window that is already expired.
    #[test]
    fn feedhold_a_missing_window_keeps_its_time_and_is_gone_at_its_reset() {
        let login = Login::new("missing");
        let both = limits(Some((40, FIVE)), Some((81, WEEK)));
        login.redraw(NOW, &[&by("a", 100), &both]);
        login.redraw(NOW + 100, &[&by("a", 200), &limits(None, Some((82, WEEK)))]);
        let weekly = week("82", WEEK, NOW + 100);
        assert_eq!(login.seen(FIVE - 1), [five("40", NOW), weekly.clone()]);
        assert_eq!(login.seen(FIVE), [weekly], "the reader drops it");
        assert!(login.record().contains("window session "));
        login.redraw(FIVE, &[&by("a", 300), &limits(None, Some((83, WEEK)))]);
        assert!(
            !login.record().contains("window session "),
            "the writer drops it"
        );
        let expired = limits(Some((90, FIVE + 10)), Some((84, WEEK)));
        login.redraw(FIVE + 10, &[&by("a", 400), &expired]);
        assert!(!login.record().contains("window session "));
        assert_eq!(login.seen(FIVE + 10), [week("84", WEEK, FIVE + 10)]);
    }

    /// Plan test 6, C1 and C3: only an answer moves a live window to another
    /// reset, earlier or later.
    #[test]
    fn feedhold_an_account_switch_needs_an_answer_while_the_held_window_is_live() {
        let login = Login::new("switch");
        login.redraw(NOW - 10, &[&by("b", 50), &limits(None, Some((81, WEEK)))]);
        login.redraw(NOW, &[&by("a", 100), &limits(None, Some((81, WEEK)))]);
        let new = WEEK - 5_000;
        login.redraw(NOW + 10, &[&by("a", 200), &limits(None, Some((5, new)))]);
        let switched = [week("5", new, NOW + 10)];
        assert_eq!(login.seen(NOW + 10), switched);
        let bare = r#""version":"x""#.to_owned();
        for (at, who, used, resets) in [
            (20, by("later-higher", 7), 90, WEEK),
            (21, by("later-lower", 7), 3, WEEK),
            (22, by("earlier-higher", 7), 90, WEEK - 9_000),
            (23, by("earlier-lower", 7), 3, WEEK - 9_000),
            (30, by("b", 50), 90, WEEK),
            (31, by("b", 50), 3, WEEK - 9_000),
            (40, bare.clone(), 90, WEEK),
            (41, bare.clone(), 3, WEEK),
            (42, bare, 3, WEEK - 9_000),
        ] {
            login.redraw(NOW + at, &[&who, &limits(None, Some((used, resets)))]);
            assert_eq!(login.seen(NOW + at), switched, "{who}: {used} to {resets}");
        }
        login.redraw(
            new,
            &[&by("after-expiry", 7), &limits(None, Some((9, WEEK)))],
        );
        assert_eq!(login.seen(new), [week("9", WEEK, new)]);
    }

    /// Plan test 7, C3: a payload that does not prove an answer never lowers.
    #[test]
    fn feedhold_a_payload_without_id_or_clock_never_lowers() {
        let login = Login::new("bare");
        login.redraw(NOW, &[&by("a", 100), &limits(None, Some((81, WEEK)))]);
        let old = limits(None, Some((58, WEEK)));
        for bare in [
            r#""version":"x""#,
            r#""session_id":"a""#,
            r#""session_id":"a","cost":null"#,
            r#""session_id":"a","cost":{"total_api_duration_ms":null}"#,
            r#""session_id":"a","cost":{"total_api_duration_ms":"900"}"#,
            r#""cost":{"total_api_duration_ms":900}"#,
            r#""session_id":null,"cost":{"total_api_duration_ms":900}"#,
        ] {
            login.redraw(NOW + 10, &[bare, &old]);
            assert_eq!(login.seen(NOW + 10), [week("81", WEEK, NOW)], "{bare}");
        }
        let higher = limits(None, Some((82, WEEK)));
        login.redraw(NOW + 20, &[r#""version":"x""#, &higher]);
        assert_eq!(login.seen(NOW + 20), [week("82", WEEK, NOW + 20)]);
    }

    /// Plan test 8, C3a: the clock is a high-water mark, and a payload without
    /// windows moves it too. Each part ends with an answer that is accepted.
    #[test]
    fn feedhold_a_remembered_clock_never_goes_down_and_grows_without_windows() {
        let login = Login::new("late");
        login.redraw(NOW, &[&by("a", 100), &limits(None, Some((80, WEEK)))]);
        // Another session's far higher clock raises the value and must not
        // become the measure for this one.
        login.redraw(
            NOW + 5,
            &[&by("other", 5_000), &limits(None, Some((81, WEEK)))],
        );
        let held = week("81", WEEK, NOW + 5);
        let raised = week("82", WEEK, NOW + 40);
        for (at, clock, used, shown) in [
            (10, 90, 58, &held),
            (20, 100, 57, &held),
            (30, 100, 95, &held),
            (40, 90, 82, &raised),
            (50, 100, 58, &raised),
            (60, 101, 56, &week("56", WEEK, NOW + 60)),
        ] {
            login.redraw(
                NOW + at,
                &[&by("a", clock), &limits(None, Some((used, WEEK)))],
            );
            let seen = login.seen(NOW + at);
            assert_eq!(seen, std::slice::from_ref(shown), "clock {clock}, {used} %");
        }

        let login = Login::new("silent");
        login.redraw(NOW, &[&by("a", 10), &limits(None, Some((81, WEEK)))]);
        login.redraw(NOW + 10, &[&by("a", 11)]);
        login.redraw(NOW + 20, &[&by("a", 11), &limits(None, Some((58, WEEK)))]);
        assert_eq!(login.seen(NOW + 20), [week("81", WEEK, NOW)]);
        login.redraw(NOW + 30, &[&by("a", 12), &limits(None, Some((58, WEEK)))]);
        assert_eq!(login.seen(NOW + 30), [week("58", WEEK, NOW + 30)]);
        // A session first seen without windows is known from then on.
        login.redraw(NOW + 40, &[&by("new", 0)]);
        login.redraw(NOW + 50, &[&by("new", 5), &limits(None, Some((57, WEEK)))]);
        assert_eq!(login.seen(NOW + 50), [week("57", WEEK, NOW + 50)]);
    }

    /// Plan test 9: the first idle redraw after an upgrade meets a header 1
    /// record and cannot erase what it holds.
    #[test]
    fn feedhold_a_header_one_record_seeds_the_windows() {
        let login = Login::new("seed");
        let received = NOW - 50;
        login.plant(&format!(
            "ae-quota-feed 1\nscope {}\nreceived {received}\nwindow session 40 {FIVE}\nwindow weekly_all 81 {WEEK}\n",
            login.scope().display()
        ));
        let seeded = [five("40", received), week("81", WEEK, received)];
        assert_eq!(login.seen(NOW), seeded);
        login.redraw(NOW, &[&by("b", 50), &limits(None, Some((58, WEEK)))]);
        assert_eq!(login.seen(NOW), seeded);
        assert!(login.record().starts_with("ae-quota-feed 2\nscope "));
        login.redraw(NOW + 10, &[&by("b", 60), &limits(None, Some((59, WEEK)))]);
        assert_eq!(
            login.seen(NOW + 10),
            [five("40", received), week("59", WEEK, NOW + 10)]
        );
    }

    /// Plan test 9: of 17 sessions the newest 16 stay known, also beside the
    /// longest scope a record may carry, and no raw id reaches the record.
    #[test]
    fn feedhold_seventeen_sessions_keep_the_newest_sixteen() {
        let login = Login::with_the_longest_scope("many");
        let id = |nth: u32| format!("idle-window-{nth}");
        for nth in 1..=17 {
            login.redraw(
                NOW + i64::from(nth),
                &[&by(&id(nth), 1_000), &limits(None, Some((81, WEEK)))],
            );
        }
        let record = login.record();
        let sessions = record.lines().filter(|line| line.starts_with("session "));
        assert_eq!(sessions.count(), 16, "{record}");
        assert!(!record.contains("idle-window"), "{record}");
        let answer = |nth: u32, at: i64, used: u32| {
            login.redraw(
                NOW + at,
                &[&by(&id(nth), 2_000), &limits(None, Some((used, WEEK)))],
            );
            login.seen(NOW + at)
        };
        let second = [week("57", WEEK, NOW + 100)];
        assert_eq!(answer(2, 100, 57), second, "the second session is known");
        assert_eq!(answer(1, 110, 50), second, "the first one is not");
    }

    /// Plan test 9: the header 2 text, its round trip, and the damage it refuses.
    #[test]
    fn feedhold_a_header_two_record_round_trips_and_hostile_ones_are_refused() {
        let text = header_two("/home/u/.claude.json");
        for good in [
            text.as_str(),
            include_str!("../../../fuzz/seeds/quota_feed/record-two"),
        ] {
            let record = parse(good.as_bytes()).expect("a valid record");
            assert_eq!(render(&record).as_deref(), Some(good));
        }
        let more = (0..14).fold(text.clone(), |text, nth| {
            format!("{text}session 00000000000001{nth:02x} 5\n")
        });
        assert!(parse(more.as_bytes()).is_ok(), "sixteen sessions");
        let seventeen = format!("{more}session 00000000000002ff 5\n");
        assert!(parse(seventeen.as_bytes()).is_err(), "seventeen sessions");
        for (from, to) in [
            ("ae-quota-feed 2", "ae-quota-feed 1"),
            ("ae-quota-feed 2", "ae-quota-feed 3"),
            ("\nwindow session", "\nreceived 1000\nwindow session"),
            (" 4070908800 1000\n", " 4070908800\n"),
            (" 4070908800 1000\n", " 4070908800 01000\n"),
            (" 4070908800 1000\n", " 4070908800 0\n"),
            (" 4070908800 1000\n", " 4070908800 1000 \n"),
            ("session 42 ", "session 042 "),
            ("session 42 ", "session 101 "),
            ("window weekly_all", "window session"),
            ("aa 0\n", "aa -1\n"),
            ("aa 0\n", "aa 00\n"),
            ("aa 0\n", "aa\n"),
            ("aa 0\n", "aa 99999999999999999999999\n"),
            ("00000000000000aa", "00000000000000AA"),
            ("00000000000000aa", "aa"),
            ("00000000000000aa", "00000000000000ag"),
            ("00000000000000aa", "0123456789abcdef"),
            ("1470\n", "1470"),
            ("1470\n", "1470\nextra\n"),
        ] {
            let damaged = text.replacen(from, to, 1);
            assert_ne!(damaged, text, "{from:?}");
            assert!(parse(damaged.as_bytes()).is_err(), "{from:?} -> {to:?}");
        }
    }

    /// C1a: the limits of an answer date from its start, which is now minus the
    /// growth of the clock in whole seconds. An answer that began before the
    /// held reading counts only as an unproven one, each window for itself.
    #[test]
    fn feedhold_a_long_answer_never_undoes_a_newer_reading() {
        let login = Login::new("long");
        let short = |used: u32| limits(None, Some((used, WEEK)));
        let both = limits(Some((30, FIVE)), Some((80, WEEK)));
        let other_reset = limits(None, Some((90, WEEK - 5_000)));
        login.redraw(
            NOW - 20,
            &[&by("a", 100), &limits(Some((40, FIVE)), Some((79, WEEK)))],
        );
        login.redraw(NOW - 10, &[&by("b", 1_000), &short(79)]);
        // Second, session, clock, windows; then five-hour and weekly as shown,
        // each as percentage@receive time.
        for (at, id, clock, stated, shown) in [
            (100, "a", 200, &short(82), "40@-20 82@100"),
            // Began at 0: after the five-hour reading, before the weekly one.
            (300, "b", 301_000, &both, "30@300 82@100"),
            (310, "b", 301_000, &both, "30@300 82@100"),
            // The clock was remembered, so this short answer began at 318.
            (320, "b", 303_000, &short(80), "30@300 80@320"),
            (400, "a", 300, &short(81), "30@300 81@400"),
            // Began at 320, too early to lower, yet a higher value counts.
            (620, "b", 603_000, &short(83), "30@300 83@620"),
            // Began at 400: another reset needs an answer that began later.
            (700, "b", 903_000, &other_reset, "30@300 83@620"),
            // Less than a second of growth begins now; a whole second does not.
            (800, "a", 400, &short(84), "30@300 84@800"),
            (800, "b", 903_999, &short(83), "30@300 83@800"),
            (800, "b", 904_999, &short(82), "30@300 83@800"),
            // A second of growth, received a second after the held reading.
            (801, "b", 905_999, &short(82), "30@300 82@801"),
        ] {
            login.redraw(NOW + at, &[&by(id, clock), stated]);
            let seen: Vec<String> = login
                .seen(NOW + at)
                .into_iter()
                .map(|(_, used, _, received)| format!("{used}@{}", received - NOW))
                .collect();
            assert_eq!(seen.join(" "), shown, "{id} at {at} with clock {clock}");
        }
    }

    /// C1b: a held window whose receive time the reader refuses as too far
    /// ahead, as after a wall clock was set back, holds nothing against an
    /// answer or an unknown session. An idle redraw still changes nothing.
    #[test]
    fn feedhold_a_reading_from_the_future_holds_nothing() {
        let bound = super::super::FUTURE_SKEW_SECS;
        for (ahead, id, clock, counts) in [
            (bound, "a", 200, true),
            (bound, "unknown", 7, true),
            (bound, "a", 100, false),
            (bound - 1, "a", 200, false),
            (bound - 1, "unknown", 7, false),
        ] {
            let login = Login::new("future");
            let held = limits(None, Some((81, WEEK)));
            login.redraw(NOW + ahead, &[&by("a", 100), &held]);
            login.redraw(NOW, &[&by(id, clock), &limits(None, Some((80, WEEK)))]);
            let shown = if counts {
                week("80", WEEK, NOW)
            } else {
                week("81", WEEK, NOW + ahead)
            };
            assert_eq!(login.seen(NOW), [shown], "{id} at {clock}, {ahead} s ahead");
        }
    }

    /// The largest record the writer can meet is published and read: the
    /// longest scope, both windows in their longest spelling and sixteen
    /// sessions at the largest integer a JavaScript payload states exactly.
    #[test]
    fn feedhold_the_largest_record_is_written_and_read() {
        const USED: &str = "0.00012345678901234567";
        let login = Login::with_the_longest_scope("largest");
        let (resets, now) = (super::EPOCH_MAX, super::EPOCH_MAX - 1_000);
        let window = format!(r#"{{"used_percentage":{USED},"resets_at":{resets}}}"#);
        let windows = format!(r#""rate_limits":{{"five_hour":{window},"seven_day":{window}}}"#);
        for nth in 1..=16 {
            let who = format!(
                r#""session_id":"window-{nth}","cost":{{"total_api_duration_ms":9007199254740991}}"#
            );
            login.redraw(now, &[&who, &windows]);
        }
        let record = login.record();
        assert!(record.len() <= super::RECORD_MAX, "{}", record.len());
        let clocks = record
            .lines()
            .filter(|line| line.starts_with("session ") && line.ends_with(" 9007199254740991"));
        assert_eq!(clocks.count(), 16, "{record}");
        let parsed = parse(record.as_bytes()).expect("the largest record parses");
        assert_eq!(render(&parsed).as_deref(), Some(record.as_str()));
        let shown = |bucket: &str| (bucket.to_owned(), USED.to_owned(), resets, now);
        assert_eq!(login.seen(now), [shown("session"), shown("weekly_all")]);
    }

    /// A record over the cap has no text, and a payload whose record has none
    /// leaves the bytes that are there. The payload's case is a scope past its
    /// bound: no legal scope makes a record larger than the cap.
    #[test]
    fn feedhold_a_record_that_cannot_be_written_never_replaces_the_held_bytes() {
        let good = header_two("/home/u/.claude.json");
        let mut over = parse(good.as_bytes()).expect("a valid record");
        over.scope = PathBuf::from(format!("/{}", "a".repeat(super::RECORD_MAX)));
        assert_eq!(render(&over), None);

        let mut login = Login::with_the_longest_scope("over");
        login.home.push("h");
        std::fs::create_dir_all(&login.home).expect("a home past the scope bound");
        login.plant(&good);
        login.redraw(NOW, &[&by("a", 100), &limits(None, Some((81, WEEK)))]);
        assert_eq!(login.record(), good);
    }

    /// One digest line names the login of a record. Another length or alphabet,
    /// a second line and a line in a version 1 record are refused.
    #[test]
    fn feedhold_a_damaged_login_line_is_refused() {
        let line = format!("login {}\n", "0a".repeat(32));
        let marked = |text: &str| text.replacen("window", &format!("{line}window"), 1);
        let one = "ae-quota-feed 1\nscope /h\nreceived 9\nwindow session 1 9\n";
        assert!(parse(one.as_bytes()).is_ok(), "setup: version 1");
        let good = marked(&header_two("/h"));
        let damaged = ["a", "00a", "0A", "0g"].map(|id| good.replacen("0a", id, 1));
        for text in damaged.into_iter().chain([marked(&good), marked(one)]) {
            assert!(parse(text.as_bytes()).is_err(), "{text}");
        }
        let record = parse(good.as_bytes()).expect("a record with a login");
        assert_eq!(render(&record), Some(good));
    }
}
