//! FROZEN ACCEPTANCE (errsign): ae knows a turn of Claude that ended on an error, as Claude Code
//! 2.1.358 draws it. Install byte-identically as `tests/it/errsign_spec.rs`, with
//! `mod errsign_spec;` in `tests/it/main.rs` and the folder `tests/fixtures/claude-api-error/`,
//! whose README says how each screen was made. `tests/it/deliver/errhint_spec.rs` sends real
//! messages to such a seat.
//!
//! Claude writes grey words into its empty box after a failed turn. Version 2.1.358 has new words,
//! and ae took them for typed text: no message, reminder or nudge reached the seat until a person
//! typed into its pane.
//!
//! The error itself has a new sign, new words and a wrap, so ae missed it: nobody was told, and the
//! seat did not go on by itself. An error that was over still counted for as long as it was close.

use ae::deliver::region::{self, Occupancy};
use ae::harness_state::has_human_draft;
use ae::tool::{InputModel, ToolKind};
use ae::watchdog::{Throttle, api_failure, throttle_class};

/// Named screens: the styled one, which a delivery reads before it types, and the plain one, which
/// the watchdog reads.
macro_rules! screens {
    ($($name:literal),+ $(,)?) => {
        &[$((
            $name,
            include_str!(concat!("../fixtures/claude-api-error/", $name, "-2.1.358.esc")),
            include_str!(concat!("../fixtures/claude-api-error/", $name, "-2.1.358.txt")),
        )),+]
    };
}

type Screens = &'static [(&'static str, &'static str, &'static str)];

/// An empty box after a failed turn, with either grey hint of Claude in it.
const HINTED: Screens = screens![
    "hint-send-80x24",
    "hint-send-40x23",
    "hint-fixed-80x24",
    "hint-fixed-40x23",
];

/// The words of the first hint, typed by a person. The cursor stands behind them or on the first
/// letter, where Claude draws it in its own hint too.
const TYPED: Screens = screens![
    "typed-end-80x24",
    "typed-end-40x23",
    "typed-home-80x24",
    "typed-home-40x23",
];

const SEND: &str = "Send a message to try again";
const FIXED: &str = "Once fixed, send a message";

/// What the box of a styled screen holds: its occupancy, and the cells and rows of its text.
fn held(styled: &str) -> (Occupancy, usize, usize) {
    let read = region::read(styled, InputModel::BorderDelimited);
    (read.occupancy, read.cells, read.rows)
}

/// `screen` with `new` in place of `old`, which it shows once.
fn swapped(screen: &str, old: &str, new: &str) -> String {
    assert_eq!(screen.matches(old).count(), 1, "SETUP: {old} in {screen}");
    screen.replace(old, new)
}

/// The box is empty for a delivery and for the watchdog, with and without a status line.
#[test]
fn errsign_the_grey_words_in_an_empty_box_are_no_typed_text() {
    for &(name, styled, plain) in HINTED {
        assert_eq!(held(styled), (Occupancy::Idle, 0, 0), "{name}");
        let status = swapped(plain, "  ⏵⏵", "  🧠 Opus 5.6 (high)  📁 work\n  ⏵⏵");
        for (screen, why) in [
            (plain, "as captured"),
            (status.as_str(), "over a status line"),
        ] {
            assert!(
                !has_human_draft(screen, ToolKind::Claude),
                "{name}, {why}: {screen}"
            );
        }
    }
}

/// Claude draws its own words faint, and typed text never. So the same words stay the draft of the
/// person who typed them, and so does a hint that nobody measured.
#[test]
fn errsign_the_same_words_typed_by_a_person_stay_a_draft() {
    let typed = (Occupancy::Occupied, 22, 1);
    for &(name, styled, _) in TYPED {
        assert_eq!(held(styled), typed, "{name}");
    }
    for &(name, styled, _) in &TYPED[..2] {
        assert_eq!(
            held(&swapped(styled, SEND, FIXED)),
            typed,
            "{name}: {FIXED}"
        );
    }
    let (_, hint, _) = HINTED[0];
    for (why, row) in [
        (
            "one more word",
            "\u{1b}[7mS\u{1b}[0;2mend a message to try again now",
        ),
        (
            "one word that is not faint",
            "\u{1b}[7mS\u{1b}[0;2mend a \u{1b}[0mmessage\u{1b}[2m to try again",
        ),
        (
            "a first letter without the cursor",
            "S\u{1b}[2mend a message to try again",
        ),
    ] {
        let screen = swapped(hint, "\u{1b}[7mS\u{1b}[0;2mend a message to try again", row);
        assert_eq!(held(&screen).0, Occupancy::Occupied, "{why}");
    }
}

/// Named screens as the watchdog reads them.
macro_rules! frames {
    ($($name:literal),+ $(,)?) => {
        &[$((
            $name,
            include_str!(concat!("../fixtures/claude-api-error/", $name, "-2.1.358.txt")),
        )),+]
    };
}

type Frames = &'static [(&'static str, &'static str)];

/// The errors that pass by themselves: their screens, and the text of the error, which is the same
/// at every width. In `429-notice` and `hint-send` Claude shows its effort between the error and the
/// box, in `429-notice` right below the error. In `529-100x50` 35 blank rows stand there too.
const PASSING: [(Frames, &str); 7] = [
    (
        frames!["429-80x24", "429-40x23", "429-notice-40x23"],
        "API Error: Request rejected (429) · This request would exceed the rate limit of your organization. Please try again later.",
    ),
    (
        frames!["529-80x24", "529-40x23", "529-classic-40x23", "529-100x50"],
        "API Error: 529 Overloaded. This is a server-side issue, usually temporary — try again in a moment. If it persists, check your inference gateway (127.0.0.1:54815).",
    ),
    (
        frames![
            "503-80x24",
            "503-40x23",
            "hint-send-80x24",
            "hint-send-40x23"
        ],
        "API Error: 503 Service Unavailable. This is a server-side issue, usually temporary — try again in a moment. If it persists, check your inference gateway (127.0.0.1:54815).",
    ),
    (
        frames!["refused-80x24", "refused-40x23"],
        "API Error: Connection refused — a firewall or proxy may be blocking it (ECONNREFUSED)",
    ),
    (
        frames!["host-80x24", "host-40x23"],
        "API Error: Can't reach the API server — check your internet or DNS (ENOTFOUND)",
    ),
    (
        frames!["dropped-80x24", "dropped-40x23"],
        "API Error: Connection dropped (ECONNRESET). Check the gateway set in ANTHROPIC_BASE_URL, then try again.",
    ),
    (
        frames!["lost-80x24", "lost-40x23"],
        "API Error: Connection lost mid-response. The response above may be incomplete.",
    ),
];

/// The errors that do not pass, or that ae does not count as such. On the two `500` screens an older
/// error that passes still stands above.
const OTHERS: Frames = frames![
    "500-80x24",
    "500-40x23",
    "malformed-80x24",
    "400-80x24",
    "401-40x23",
    "403-40x23",
    "404-40x23",
    "413-80x24",
    "token-80x24",
    "hint-fixed-80x24",
];

/// Claude tries again by itself. `stream` has a row of its own under the sign of an error.
const RETRIES: Frames = frames![
    "retry-529-80x24",
    "retry-529-40x23",
    "retry-429-40x23",
    "retry-host-80x24",
    "retry-host-40x23",
    "stream-80x24",
];

/// The seat worked again after an error, which is still on the screen.
const AFTER: Frames = frames!["after-80x24", "after-40x23"];

/// The last error of `529-80x24` as Claude wraps it, and one of an older version.
const NEW: &str = "∷ API Error: 529 Overloaded. This is a server-side issue, usually\n  temporary — try again in a moment. If it persists, check your\n  inference gateway (127.0.0.1:54815).";
const OLD: &str = "⏺ API Error: Overloaded · this may be a temporary\n  capacity issue.";
const MODE: &str = "  ⏵⏵ bypass permissions on (shift+tab to cycle)";
const DONE: &str = "✻ Brewed for 3s · done 4:48 PM";

/// What ae reads of an error: the trouble that it books for a person, and the error on which the
/// last turn ended, after which the seat goes on by itself.
type Trouble = (Option<Throttle>, Option<String>);
const NONE: Trouble = (None, None);

fn trouble(screen: &str) -> Trouble {
    let failure = api_failure(screen, "claude").map(|(error, ours)| {
        assert!(!ours, "a person wrote the last message: {screen}");
        error
    });
    (throttle_class(screen, "claude"), failure)
}

fn passing(error: &str) -> Trouble {
    (Some(Throttle::Throttled), Some(error.to_owned()))
}

/// The screen `529-80x24` with `rows` in place of its last error.
fn ends_on(rows: &str) -> String {
    let (_, screen) = PASSING[1].0[0];
    swapped(screen, NEW, rows)
}

/// `screen` whose last error has lost every row but its first.
fn first_row(screen: &str) -> String {
    let Some((above, cell)) = screen.rsplit_once("\n∷ ") else {
        panic!("SETUP: an error in {screen}");
    };
    let (Some(row), Some(end)) = (cell.find('\n'), cell.find("\n\n")) else {
        panic!("SETUP: an error of several rows in {screen}");
    };
    assert!(row < end, "SETUP: an error of several rows in {screen}");
    format!("{above}\n∷ {}{}", &cell[..row], &cell[end..])
}

/// `screen` with `notice` in the row above the box, where Claude shows its effort too.
fn noticed(screen: &str, width: usize, notice: &str) -> String {
    let rule = "─".repeat(width);
    let Some((above, rest)) = screen.rsplit_once(&format!("\n{rule}\n❯")) else {
        panic!("SETUP: a box of {width} columns in {screen}");
    };
    let Some((above, row)) = above.rsplit_once('\n') else {
        panic!("SETUP: a row above the box in {screen}");
    };
    assert!(
        row.trim().is_empty() || row.ends_with(" · /effort"),
        "SETUP: that row is free: {row}"
    );
    let end = width - 2;
    format!("{above}\n{notice:>end$}\n{rule}\n❯{rest}")
}

/// The screen `after-80x24` with `text` in its empty box.
fn typing(text: &str) -> String {
    let (_, screen) = AFTER[0];
    swapped(screen, "❯\u{a0}", &format!("❯\u{a0}{text}"))
}

#[test]
fn errsign_a_passing_error_that_ended_the_turn_is_read() {
    for (screens, error) in PASSING {
        for &(name, screen) in screens {
            assert_eq!(trouble(screen), passing(error), "{name}: {screen}");
        }
    }
}

/// The sign on Linux is not measured, and the client still holds words of older versions.
#[test]
fn errsign_every_head_counts_under_every_sign() {
    for sign in ["∷ ", "⏺ ", "● "] {
        for (screens, error) in PASSING {
            let (name, screen) = screens[0];
            let screen = screen.replace("∷ ", sign);
            assert_eq!(trouble(&screen), passing(error), "{sign}{name}: {screen}");
        }
        for head in [
            "API Error: Server is temporarily limiting requests",
            "API Error: Repeated 529 Overloaded errors",
            "API Error: Overloaded",
            "API Error: Can not reach the API server",
            "API Error: Connection to the API was lost (ECONNRESET)",
        ] {
            let screen = ends_on(&format!("{sign}{head} · this may be\n  a temporary issue."));
            let error = format!("{head} · this may be a temporary issue.");
            assert_eq!(trouble(&screen), passing(&error), "{sign}{head}: {screen}");
        }
    }
}

/// A pane of 40 columns cuts these heads. The first row alone does not say which error it is, and a
/// row behind a blank one is no part of it.
#[test]
fn errsign_a_head_counts_only_as_a_whole() {
    for (screens, first) in [
        (PASSING[0].0, "∷ API Error: Request rejected\n"),
        (PASSING[2].0, "∷ API Error: 503 Service\n"),
        (PASSING[4].0, "∷ API Error: Can't reach the API\n"),
        (PASSING[6].0, "∷ API Error: Connection lost\n"),
    ] {
        let (name, screen) = screens[1];
        assert!(screen.contains(first), "SETUP: {name}: {screen}");
        let alone = first_row(screen);
        assert_eq!(trouble(&alone), NONE, "{name}, one row: {alone}");
        let apart = swapped(screen, first, &format!("{first}\n"));
        assert_eq!(trouble(&apart), NONE, "{name}, a blank row: {apart}");
    }
    let other = swapped(PASSING[0].0[1].1, "  (429) ·", "  (403) ·");
    assert_eq!(trouble(&other), NONE, "another code: {other}");
}

#[test]
fn errsign_an_error_that_does_not_pass_is_none() {
    for &(name, screen) in OTHERS {
        assert_eq!(trouble(screen), NONE, "{name}: {screen}");
    }
}

#[test]
fn errsign_a_try_of_claude_itself_is_none() {
    for &(name, screen) in RETRIES {
        assert_eq!(trouble(screen), NONE, "{name}: {screen}");
    }
}

/// Nobody has to look at a seat that works again. The row of a finished turn proves it too: no turn
/// that failed ever drew that row, so the text above it is an answer of Claude that quotes an error.
#[test]
fn errsign_an_error_that_is_over_is_none() {
    for &(name, screen) in AFTER {
        assert_eq!(trouble(screen), NONE, "{name}: {screen}");
    }
    for error in [OLD, NEW] {
        assert_ne!(trouble(&ends_on(error)), NONE, "SETUP: {error}");
        for (why, rows) in [
            ("a message", "❯ go on, please"),
            ("an answer", "⏺ I read the file."),
            ("a tool", "⏺ Bash(ls)\n  ⎿  a.txt"),
            (
                "a turn that a person stopped",
                "❯ go on\n\n∷ Interrupted · What should Claude do instead?",
            ),
            (
                "an error that does not pass",
                "❯ go on\n\n∷ API Error: 500 Internal server error.",
            ),
            ("a finished turn", DONE),
        ] {
            let screen = ends_on(&format!("{error}\n\n{rows}"));
            assert_eq!(trouble(&screen), NONE, "{why}: {screen}");
        }
        for offer in ["esc to interrupt", "esc to i…"] {
            let screen = swapped(&ends_on(error), MODE, &format!("{MODE} · {offer}"));
            assert_eq!(trouble(&screen), NONE, "a turn that runs: {screen}");
        }
    }
}

/// Claude shows other notices in the row of the effort: an update that waits for a restart
/// (`claude-resumed-idle-149x37`) and the weekly limit (`claude-voice-startup-notices-2.1.332`).
/// They hide no error and are no part of it.
#[test]
fn errsign_a_notice_at_the_box_hides_no_error() {
    const UPDATE: &str = "✔ Update installed · Restart to update";
    const WEEKLY: &str = "You've used 84% of your weekly limit · resets Nov 30 at 3am · try /model opus · more runway";
    let (screens, error) = PASSING[1];
    let (small, large) = (screens[0].1, screens[3].1);
    let old = ends_on(OLD);
    let overloaded = "API Error: Overloaded · this may be a temporary capacity issue.";
    for (screen, width, notice, error) in [
        (small, 80, UPDATE, error),
        (large, 100, UPDATE, error),
        (large, 100, WEEKLY, error),
        (old.as_str(), 80, UPDATE, overloaded),
    ] {
        let screen = noticed(screen, width, notice);
        assert_eq!(trouble(&screen), passing(error), "{notice}: {screen}");
    }
    let good = noticed(AFTER[0].1, 80, UPDATE);
    assert_eq!(trouble(&good), NONE, "a turn that worked: {good}");
}

/// Words about an error are none, wherever they stand. A row of Claude starts in the first column
/// above the box.
#[test]
fn errsign_a_quoted_or_typed_error_is_none() {
    let quote = "∷ API Error: 529 Overloaded. Try again.";
    for (why, screen) in [
        (
            "an answer",
            ends_on(&format!("⏺ The log says:\n\n  {quote}")),
        ),
        ("a tool", ends_on(&format!("⏺ Bash(cat log)\n  ⎿  {quote}"))),
        ("a message", ends_on(&format!("❯ {quote}"))),
        ("a draft", typing(quote)),
        (
            "a second row of a draft",
            typing(&format!("look at this:\n  {quote}")),
        ),
        (
            "a status line",
            swapped(AFTER[0].1, MODE, &format!("  {quote}\n{MODE}")),
        ),
        (
            "a status line in the first column",
            swapped(AFTER[0].1, MODE, &format!("{quote}\n{MODE}")),
        ),
    ] {
        assert_eq!(trouble(&screen), NONE, "{why}: {screen}");
    }
}

/// The error stays the end of the last turn while a person types. What they type is no part of it.
#[test]
fn errsign_typed_text_does_not_hide_the_error() {
    let (screens, error) = PASSING[2];
    assert!(
        screens[0].0.starts_with("503"),
        "SETUP: the error of `TYPED`"
    );
    for &(name, _, plain) in TYPED {
        assert_eq!(trouble(plain), passing(error), "{name}: {plain}");
    }
    let (screens, error) = PASSING[1];
    let draft = "look at this:\n  ∷ API Error: Connection refused — a firewall";
    let screen = swapped(screens[0].1, SEND, draft);
    assert_eq!(trouble(&screen), passing(error), "a forged row: {screen}");
}
