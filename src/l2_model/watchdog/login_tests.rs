//! The expired-login reading, its fold and what a resume keeps of it.

use super::*;

const FRAME: &str =
    include_str!("../../../tests/fixtures/login-expiry/claude-login-expired-reconstructed.esc");
const HINT: &str = include_str!(
    "../../../tests/fixtures/login-expiry/claude-login-expired-hint-reconstructed.esc"
);
/// claude 2.1.330's own 401 frame: the measured geometry and style the row's
/// are taken from.
const MEASURED: &str =
    include_str!("../../../tests/fixtures/claude-composer/claude-once-fixed-resend-2.1.330.esc");
const ROW: &str = "⏺ Login reached its time limit · Please run /login";
const DONE: &str = "✻ Worked · done (1s)";
const SPINNER: &str = "✳ Thinking… (3s · esc to interrupt)";
const ECHO: &str = "❯ go on";

fn plain_of(frame: &str) -> String {
    sgr::plain_text(frame)
}

/// A plain frame whose transcript is `rows`.
fn frame(rows: &[&str]) -> String {
    let rule = "─".repeat(40);
    format!(
        "{}\n{rule}\n❯ \n{rule}\n  ⏵⏵ auto mode on\n\n",
        rows.join("\n")
    )
}

fn read(rows: &[&str]) -> Transcript {
    transcript(&frame(rows), "claude").expect("a composer in view")
}

// Rebuilt from the Codex 0.180.0 auth manager and error cell, not recorded.
const FAILURES: [&str; 5] = [
    "Your access token could not be refreshed because your refresh token has expired. Please log out and sign in again.",
    "Your access token could not be refreshed because your refresh token was already used. Please log out and sign in again.",
    "Your access token could not be refreshed because your refresh token was revoked. Please log out and sign in again.",
    "Your access token could not be refreshed. Please log out and sign in again.",
    "Your access token could not be refreshed because you have since logged out or signed in to another account. Please sign in again.",
];

#[test]
fn codexlogin161_all_five_wrapped_refresh_failures_prove_a_login_cell() {
    let rule = "─".repeat(80);
    for text in FAILURES {
        let wrapped = text
            .replace(" because ", "\nbecause ")
            .replace(". Please", ".\nPlease");
        let row = format!("\x1b[31m■ {wrapped}\x1b[0m");
        let screen = |body: &str| {
            format!(
                "{body}\n\n{rule}\n› \x1b[2mAsk Codex to do anything\x1b[0m\n{rule}\n  GPT-6.2 Sol high · ~/work\n"
            )
        };
        let cell = screen(&format!("› go\n\n{row}"));
        assert!(candidate(&plain_of(&cell), "codex"), "{text}");
        assert!(confirmed(&cell, "codex"), "{text}");
        let done = screen(&format!(
            "{row}\n› try again\n• ready\n  Worked for <1s • 12:15"
        ));
        let turn = transcript(&plain_of(&done), "codex").expect("Codex composer");
        assert!(turn.answered(), "{text}");
    }
}

#[test]
fn the_row_reads_only_at_the_measured_place() {
    assert!(candidate(&plain_of(FRAME), "claude"));
    assert!(candidate(&plain_of(HINT), "claude"));
    assert!(confirmed(FRAME, "claude"));
    assert!(confirmed(HINT, "claude"));
    assert!(candidate(&frame(&["old", ROW, "", ""]), "claude"));
    for tool in ["codex", "opencode", "Claude", ""] {
        assert!(!candidate(&plain_of(FRAME), tool), "{tool}");
        assert!(!confirmed(FRAME, tool), "{tool}");
        assert_eq!(transcript(&plain_of(FRAME), tool), None, "{tool}");
    }
    assert!(!candidate("", "claude"));
    assert!(!candidate(ROW, "claude"), "no composer");
}

#[test]
fn the_window_bounds_the_blank_rows_under_the_row() {
    let blank = |count: usize| {
        let mut rows = vec![ROW];
        rows.extend(std::iter::repeat_n("", count));
        frame(&rows)
    };
    assert!(candidate(&blank(80), "claude"));
    assert!(!candidate(&blank(81), "claude"));
}

#[test]
fn a_frame_without_its_composer_is_no_candidate() {
    let rule = "─".repeat(40);
    for (kind, text) in [
        ("no mode row", format!("{ROW}\n{rule}\n❯ \n{rule}\n")),
        (
            "other text below",
            format!("{ROW}\n{rule}\n❯ \n{rule}\n⏵⏵ auto\nshell$ \n"),
        ),
        ("no lower rule", format!("{ROW}\n{rule}\n❯ \n⏵⏵ auto\n")),
        ("no upper rule", format!("{ROW}\n\n❯ \n{rule}\n⏵⏵ auto\n")),
        (
            "a second input row",
            format!("{ROW}\n{rule}\n❯ \n  more\n{rule}\n⏵⏵ auto\n"),
        ),
        (
            "a draft",
            format!("{ROW}\n{rule}\n❯ hello\n{rule}\n⏵⏵ auto\n"),
        ),
        (
            "another hint",
            format!("{ROW}\n{rule}\n❯ Press up to edit queued messages\n{rule}\n⏵⏵ auto\n"),
        ),
    ] {
        assert!(!candidate(&text, "claude"), "{kind}");
    }
}

#[test]
fn the_style_proves_what_the_text_cannot() {
    let row = FRAME.lines().next().expect("the row");
    let styled = |first: &str| FRAME.replacen(row, first, 1);
    for (kind, first) in [
        ("no foreground", ROW.to_owned()),
        (
            "two foregrounds",
            ROW.replacen("⏺ ", "\x1b[38;5;220m⏺ \x1b[38;5;221m", 1),
        ),
        (
            "a default word",
            ROW.replacen("⏺ ", "\x1b[38;5;220m⏺ \x1b[39m", 1),
        ),
    ] {
        let text = styled(&first);
        assert!(candidate(&plain_of(&text), "claude"), "{kind}");
        assert!(!confirmed(&text, "claude"), "{kind}");
    }
    // The measured row draws the blank behind the bullet in the default colour.
    let blank = styled(
        "\x1b[38;5;220m⏺\x1b[39m \x1b[38;5;220mLogin reached its time limit · Please run /login\x1b[0m",
    );
    assert!(confirmed(&blank, "claude"));
    assert!(MEASURED.contains("\x1b[39m"), "the measured frame does");
    for (kind, text) in [
        ("typed", HINT.replace("\x1b[7mO\x1b[0;2mnce", "Once")),
        ("bold cursor", HINT.replace("\x1b[7mO", "\x1b[1;7mO")),
        ("bright rest", HINT.replace("\x1b[0;2mnce", "\x1b[0mnce")),
        ("bold rest", HINT.replace("\x1b[0;2mnce", "\x1b[0;1;2mnce")),
    ] {
        assert_ne!(text, HINT, "{kind}");
        assert!(!confirmed(&text, "claude"), "{kind}");
    }
    let unfocused = HINT.replace("\x1b[7mO\x1b[0;2mnce", "\x1b[2mOnce");
    assert!(
        confirmed(&unfocused, "claude"),
        "a dim cursor cell is drawn"
    );
    let wrapped = FRAME.replacen("time limit", "time\nlimit", 1);
    assert!(!confirmed(&wrapped, "claude"));
}

#[test]
fn the_401_row_is_not_the_login_row() {
    assert!(!candidate(&plain_of(MEASURED), "claude"));
    assert!(!confirmed(MEASURED, "claude"));
    assert!(
        transcript(&plain_of(MEASURED), "claude").is_some(),
        "its composer is the one this reader knows"
    );
}

#[test]
fn the_transcript_says_where_each_row_stands() {
    let found = read(&[ROW, ECHO, "⏺ an answer", DONE]);
    assert_eq!(found.echo.as_deref(), Some(ECHO));
    assert!(found.login_before && !found.login_after);
    assert_eq!(found.newest, Newest::Done);
    assert!(found.answered());

    for (kind, rows) in [
        ("no login row", vec![ECHO, DONE]),
        ("no echo", vec![ROW, DONE]),
        ("a login row since", vec![ROW, ECHO, ROW, DONE]),
        ("the done row is older than the echo", vec![ROW, DONE, ECHO]),
        ("not finished", vec![ROW, ECHO, SPINNER]),
        ("more than done", vec![ROW, ECHO, DONE, "⏺ more"]),
        ("an empty echo", vec![ROW, "❯ ", DONE]),
        ("an indented echo", vec![ROW, "  ❯ go on", DONE]),
    ] {
        assert!(!read(&rows).answered(), "{kind}");
    }
    assert_eq!(read(&[ECHO, SPINNER]).newest, Newest::Spinner);
    assert_eq!(
        read(&[ECHO, SPINNER, "  ⎿  Tip: use /help", ""]).newest,
        Newest::Spinner,
        "a running turn draws indented rows of its own"
    );
    assert_eq!(read(&[SPINNER, ECHO]).newest, Newest::Other);
    assert_eq!(read(&[ECHO, SPINNER, "⏺ text"]).newest, Newest::Other);
    assert_eq!(read(&[ECHO, DONE, "  ⎿  output"]).newest, Newest::Other);
    assert_eq!(read(&["nothing"]).newest, Newest::Other);
    assert!(read(&[ROW, "text"]).login_after, "no echo in view");
    // Two echoes: only what stands below the newest one answers it.
    let two = read(&[ROW, ECHO, DONE, "❯ again", SPINNER]);
    assert_eq!(two.echo.as_deref(), Some("❯ again"));
    assert!(two.login_before && !two.answered());
    assert_eq!(
        transcript("Do you want to proceed?\n❯ 1. Yes\n  2. No\n", "claude"),
        None
    );
}

const SESSION: &str = "s";
const SLOT: &str = "spawned.0";
const SEAT: &str = "scout";
const DIGEST: &str = "v1:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn line(actor: &str, action: &str, reference: &str, rest: &str) -> String {
    let reference = if reference.is_empty() {
        String::new()
    } else {
        format!(r#","ref":"{reference}""#)
    };
    format!(
        r#"{{"ts":"2026-11-30T10:00:00Z","actor":"{actor}","action":"{action}"{reference}{rest}}}"#
    )
}

fn routed(slot: &str) -> String {
    format!(r#","target":"{SEAT}","target_slot":"{slot}","target_session":"{SESSION}""#)
}

fn onset(key: &str) -> String {
    let rest = format!(r#"{},"login_source":"{DIGEST}""#, routed(SLOT));
    line("watchdog", SUSPECTED_ACTION, key, &rest)
}

fn release(key: &str) -> String {
    line("watchdog", RELEASED_ACTION, key, &routed(SLOT))
}

fn told_line(key: &str) -> String {
    line("watchdog", "chat", key, r#","summary":"scout may""#)
}

fn open_after(lines: &[String]) -> Option<(String, Option<String>)> {
    let events: Vec<Event> = lines
        .iter()
        .map(|line| Event::parse_line(line).expect("a record"))
        .collect();
    standing(&events, SessionKey::named(SESSION), SLOT, SEAT)
        .map(|found| (found.episode.to_owned(), found.source.map(str::to_owned)))
}

#[test]
fn only_its_own_release_or_a_new_seat_ends_an_episode() {
    let open = Some(("login:a".to_owned(), Some(DIGEST.to_owned())));
    assert_eq!(open_after(&[]), None);
    assert_eq!(open_after(&[onset("login:a")]), open);
    assert_eq!(open_after(&[onset("login:a"), release("login:a")]), None);
    let slot_only = format!(r#","target":"{SEAT}","target_slot":"{SLOT}""#);
    let born = certificate("");
    for (action, rest) in [("retire", ""), ("worker-birth", born.as_str())] {
        let ended = line("human", action, "", &format!("{slot_only}{rest}"));
        assert_eq!(open_after(&[onset("login:a"), ended]), None, "{action}");
        let elsewhere = format!(r#","target":"x","target_slot":"main"{rest}"#);
        let other = line("human", action, "", &elsewhere);
        assert_eq!(open_after(&[onset("login:a"), other]), open, "{action}");
    }
    for (kind, kept) in [
        ("another episode", release("login:b")),
        (
            "another actor",
            line("human", RELEASED_ACTION, "login:a", &routed(SLOT)),
        ),
        (
            "another seat",
            line("watchdog", RELEASED_ACTION, "login:a", &routed("main")),
        ),
        (
            "no reference",
            line("watchdog", RELEASED_ACTION, "", &routed(SLOT)),
        ),
        (
            "a late brief",
            line("lead", "spawn", "spawn-spawned.0", &routed(SLOT)),
        ),
        ("a relaunch", line("human", "relaunch", "", &routed(SLOT))),
        ("a reseat", line("human", "reseat", "", &routed(SLOT))),
        (
            "an alert clear",
            line("watchdog", "alert-cleared", "", &routed(SLOT)),
        ),
        (
            "its own activity",
            line(
                SEAT,
                "state",
                "working",
                r#","actor_slot":"spawned.0","actor_session":"s""#,
            ),
        ),
    ] {
        assert_eq!(open_after(&[onset("login:a"), kept]), open, "{kind}");
    }
    for (kind, none) in [
        (
            "another actor",
            line("lead", SUSPECTED_ACTION, "login:a", &routed(SLOT)),
        ),
        (
            "another seat",
            line("watchdog", SUSPECTED_ACTION, "login:a", &routed("main")),
        ),
        (
            "no reference",
            line("watchdog", SUSPECTED_ACTION, "", &routed(SLOT)),
        ),
    ] {
        assert_eq!(open_after(&[none]), None, "{kind}");
    }
    assert_eq!(
        open_after(&[onset("login:a"), release("login:a"), onset("login:c")]).map(|found| found.0),
        Some("login:c".to_owned())
    );
}

/// A birth certificate's members, with the rest of a routing key.
fn certificate(session: &str) -> String {
    let session = if session.is_empty() {
        String::new()
    } else {
        format!(r#","target_session_id":"{session}""#)
    };
    format!(
        r#"{session},"birth_v":1,"birth":"22222222-2222-4222-8222-222222222222","birth_tool":"claude","birth_profile":"fable""#
    )
}

#[test]
fn only_a_proved_birth_in_this_session_ends_an_episode() {
    const HERE: &str = "77a27fd1-3a4f-4098-92a0-99b1b4ebfbab";
    const ELSEWHERE: &str = "88a27fd1-3a4f-4098-92a0-99b1b4ebfbab";
    let stands = |rest: &str, id: Option<&str>| {
        let born = line(
            "lead",
            "worker-birth",
            "",
            &format!(r#","target":"{SEAT}","target_slot":"{SLOT}"{rest}"#),
        );
        let events =
            [onset("login:a"), born].map(|line| Event::parse_line(&line).expect("a record"));
        let key = SessionKey { name: SESSION, id };
        standing(&events, key, SLOT, SEAT).is_some()
    };
    assert!(!stands(&certificate(HERE), Some(HERE)));
    assert!(!stands(&certificate(""), Some(HERE)), "it names no session");
    assert!(!stands(&certificate(""), None), "neither names one");
    assert!(stands(&certificate(HERE), None), "this session has no id");
    assert!(stands(&certificate(ELSEWHERE), Some(HERE)));
    assert!(stands("", Some(HERE)), "no certificate");
    let damaged = certificate(HERE).replace(r#""birth_v":1"#, r#""birth_v":"one""#);
    assert!(stands(&damaged, Some(HERE)), "a damaged certificate");
}

#[test]
fn a_draft_is_never_a_recovery() {
    let typed = |prompt: &str, rows: &[&str]| {
        transcript(&frame(rows).replace("❯ \n", prompt), "claude").expect("a composer in view")
    };
    let done = [ROW, ECHO, DONE];
    assert!(typed("❯ \n", &done).answered());
    for draft in [
        "❯ Once fixed, resend your message\n",
        "❯ a draft\n",
        "❯\u{a0}x\n",
        "❯ \n  second row\n",
    ] {
        let found = typed(draft, &done);
        assert!(found.drafted && !found.answered(), "{draft:?}");
        assert_eq!(found.newest, Newest::Done, "{draft:?}");
    }
}

#[test]
fn a_source_is_compared_only_when_it_is_exactly_one_known_value() {
    assert_eq!(
        source_word(&"a".repeat(64)),
        format!("v1:{}", "a".repeat(64))
    );
    let read = |member: &str| {
        let rest = format!("{}{member}", routed(SLOT));
        Event::parse_line(&line("watchdog", SUSPECTED_ACTION, "login:a", &rest))
            .expect("the record stands whatever the member is")
            .login_source
    };
    let of = |text: &str| read(&format!(r#","login_source":"{text}""#));
    assert_eq!(of(DIGEST).as_deref(), Some(DIGEST));
    for bad in [
        String::new(),
        "v1:".to_owned(),
        "v2:".to_owned() + &"a".repeat(64),
        "v1:".to_owned() + &"a".repeat(63),
        "v1:".to_owned() + &"a".repeat(65),
        "v1:".to_owned() + &"A".repeat(64),
        "v1:".to_owned() + &"g".repeat(64),
        "a".repeat(64),
    ] {
        assert_eq!(of(&bad), None, "{bad}");
    }
    assert_eq!(read(""), None);
    assert_eq!(read(r#","login_source":7"#), None);
    assert_eq!(read(r#","login_source":["v1"]"#), None);
    let twice = format!(r#","login_source":"{DIGEST}","login_source":"{DIGEST}""#);
    assert_eq!(read(&twice), None);
    let elsewhere = format!(r#"{},"login_source":"{DIGEST}""#, routed(SLOT));
    let other = Event::parse_line(&line("watchdog", RELEASED_ACTION, "login:a", &elsewhere))
        .expect("a record");
    assert_eq!(other.login_source, None, "the onset alone carries it");
}

#[test]
fn a_trim_keeps_the_standing_onset_and_its_chat_row() {
    let seats = [(SLOT, SEAT.to_owned())];
    let kept = |dropped: &[String], window: &[String]| {
        let dropped: Vec<&str> = dropped.iter().map(String::as_str).collect();
        let window: Vec<&str> = window.iter().map(String::as_str).collect();
        retained(&dropped, &window, SessionKey::named(SESSION), &seats)
    };
    let noise = line("human", "chat", "", r#","summary":"x""#);
    let standing = [
        noise.clone(),
        onset("login:a"),
        told_line("login:a"),
        told_line("login:b"),
        "not json".to_owned(),
    ];
    assert_eq!(
        kept(&standing, std::slice::from_ref(&noise)),
        [false, true, true, false, false]
    );
    assert_eq!(kept(&standing, &[release("login:a")]), [false; 5]);
    let ended = [onset("login:a"), told_line("login:a"), release("login:a")];
    assert_eq!(kept(&ended, &[]), [false; 3]);
    // The newest episode stands in the window: nothing dropped is its own.
    assert_eq!(
        kept(&ended, &[onset("login:b"), told_line("login:b")]),
        [false; 3]
    );
    // The onset alone was dropped; its chat row is in the window already.
    assert_eq!(kept(&[onset("login:a")], &[told_line("login:a")]), [true]);
    assert_eq!(kept(&[], &[onset("login:a")]), [] as [bool; 0]);
}

#[test]
fn the_chat_row_is_told_only_by_the_watchdog_to_the_human() {
    let seen = |line: &str| told(&[Event::parse_line(line).expect("a record")], "login:a");
    assert!(seen(&told_line("login:a")));
    assert!(!seen(&told_line("login:b")));
    assert!(!seen(&line("lead", "chat", "login:a", "")));
    assert!(!seen(&line("watchdog", "send", "login:a", "")));
    assert!(!seen(&line(
        "watchdog",
        "chat",
        "login:a",
        r#","target":"lead""#
    )));
}

#[test]
fn the_ledger_skips_a_damaged_line_and_refuses_an_unreadable_journal() {
    use crate::store::SourceRead;
    let bytes = format!(
        "{}\nnot json\n{}\n{}",
        onset("login:a"),
        told_line("login:a"),
        "torn"
    );
    let events = ledger(SourceRead::Ready(bytes.into_bytes())).expect("readable");
    assert_eq!(events.len(), 2);
    assert_eq!(ledger(SourceRead::Absent).map(|events| events.len()), Ok(0));
    assert!(ledger(SourceRead::Unreadable("denied".to_owned())).is_err());
    assert!(ledger(SourceRead::Invalid("a directory".into())).is_err());
}

#[test]
fn the_message_names_the_seat_and_every_step() {
    assert_eq!(
        message("scout", "claude"),
        "scout may have an expired login (provisional): check its pane, run /login there, then send it one message"
    );
}
