//! FROZEN ACCEPTANCE (draftturn), the reader: install byte-identically as
//! `src/l2_model/harness_state/draftturn_spec.rs`, with `#[cfg(test)] mod draftturn_spec;` in
//! `src/l2_model/harness_state.rs`.
//!
//! While text stands in its input box Claude offers no interrupt. Only its own row above the box
//! then shows the turn. The screens are recorded (`tests/fixtures/draft-turn` and `stock-claude`).
//! Where a test changes a row, the changed row was measured too or the contract names it.

use super::running_turn;

macro_rules! recorded {
    ($name:literal) => {
        include_str!(concat!("../../../tests/fixtures/", $name, "-2.1.358.txt"))
    };
}

macro_rules! frames {
    ($($name:literal),+ $(,)?) => {
        [$((
            $name,
            include_str!(concat!("../../../tests/fixtures/", $name, "-2.1.358.txt")),
        )),+]
    };
}

type Screens = Vec<(String, String)>;

const TEXT: &str = "a thought";
/// The signs of the spinner, and `●` with reduced motion.
const SIGNS: [&str; 7] = ["✻", "✽", "✶", "✳", "✢", "·", "●"];
/// What 40 columns leave of a long task name.
const NAME: &str = "Reading every note that the person wrot…";
const DONE: &str = "✻ Cooked for 4s · done 3:40 AM";

/// `screen` while `text` stands in its empty box. Claude then takes back its offer to interrupt.
fn with(text: &str, screen: &str) -> String {
    let mut boxes = 0;
    let rows: Vec<String> = screen
        .lines()
        .map(|row| {
            if row.trim_end() == "❯" {
                boxes += 1;
                return format!("❯\u{a0}{text}");
            }
            row.split(" · esc to i").next().unwrap_or(row).to_owned()
        })
        .collect();
    assert_eq!(boxes, 1, "SETUP: one empty box: {screen}");
    rows.join("\n")
}

/// `screen` with `new` in place of `old`, which stands there once.
fn edited(screen: &str, old: &str, new: &str) -> String {
    assert_eq!(screen.matches(old).count(), 1, "SETUP: {old:?}: {screen}");
    screen.replace(old, new)
}

/// `screen` with `rows` between an empty row and the box.
fn above_the_box(screen: &str, rows: &str) -> String {
    let Some((above, below)) = screen.split_once("\n─") else {
        panic!("SETUP: a box: {screen}");
    };
    format!("{above}\n\n{rows}\n\n─{below}")
}

fn typed(frames: &[(&str, &str)]) -> Screens {
    frames
        .iter()
        .map(|(name, screen)| (format!("{name} with text"), with(TEXT, screen)))
        .collect()
}

fn as_recorded(frames: &[(&str, &str)]) -> Screens {
    frames
        .iter()
        .map(|(name, screen)| ((*name).to_owned(), (*screen).to_owned()))
        .collect()
}

/// Names every wrong screen at once.
#[track_caller]
fn judged(screens: &[(String, String)], runs: bool) {
    let wrong: Vec<&str> = screens
        .iter()
        .filter(|(_, screen)| running_turn(screen, "claude") != runs)
        .map(|(name, _)| name.as_str())
        .collect();
    assert!(
        wrong.is_empty(),
        "a turn runs: {runs}. {} of {} screens say the opposite: {wrong:#?}",
        wrong.len(),
        screens.len()
    );
}

#[test]
fn a_recorded_turn_behind_text_runs() {
    judged(
        &as_recorded(&frames![
            "draft-turn/text-80x24",
            "draft-turn/insert-80x24",
            "draft-turn/rows-40x23",
            "draft-turn/scrolled-40x23",
            "draft-turn/short-80x12",
            "draft-turn/tasks-40x23",
            "draft-turn/tasks-hidden-40x23",
            "draft-turn/name-40x23",
            "draft-turn/name-alone-40x23",
            "draft-turn/name-calm-40x23",
            "draft-turn/name-calm-80x24",
            "draft-turn/calm-80x24",
            "draft-turn/shell-40x23",
            "draft-turn/retry-40x23",
            "stock-claude/turn-draft-40x23",
        ]),
        true,
    );
}

/// The same turns that ae sees over an empty box, now with text in it.
#[test]
fn text_in_the_box_hides_no_turn_that_an_empty_box_shows() {
    let empty = frames![
        "stock-claude/bare-40x23",
        "stock-claude/bare-80x24",
        "stock-claude/bare-120x40",
        "stock-claude/bare-tip-40x23",
        "stock-claude/bare-plan-40x23",
        "stock-claude/bare-status-120x40",
        "stock-claude/bare-odd-80x24",
        "stock-claude/bare-classic-40x23",
        "stock-claude/turn-40x23",
        "stock-claude/turn-80x24",
        "stock-claude/compacting-40x23",
        "stock-claude/calm-80x24",
        "stock-claude/insert-turn-40x23",
        "stock-claude/insert-turn-80x24",
        "draft-turn/tasks-empty-40x23",
    ];
    judged(&as_recorded(&empty), true);
    let mut screens = typed(&empty);
    let hint = "Press up to edit queued messages";
    screens.push((
        "a queued message".to_owned(),
        with(
            TEXT,
            &edited(recorded!("stock-claude/turn-queued-40x23"), hint, ""),
        ),
    ));
    judged(&screens, true);
}

/// The message of a hook wraps to the first two columns.
#[test]
fn a_turn_with_the_message_of_a_hook_runs_until_its_done_row_comes() {
    let hooks = typed(&frames![
        "stock-claude/hook-40x23",
        "stock-claude/hook-tip-40x23",
        "stock-claude/hook-stop-40x23",
        "stock-claude/hook-long-40x23",
        "stock-claude/hook-wide-80x24",
    ]);
    judged(&hooks, true);
    let ended: Screens = hooks
        .into_iter()
        .map(|(name, screen)| (format!("{name}, done"), above_the_box(&screen, DONE)))
        .collect();
    judged(&ended, false);
}

/// These screens show another row directly above the spinner.
#[test]
fn a_row_that_touches_the_spinner_from_above_does_not_matter() {
    judged(
        &typed(&[
            (
                "167 columns",
                include_str!("../../../tests/fixtures/harness-state/claude-busy-167x40.txt"),
            ),
            (
                "280 columns",
                include_str!("../../../tests/fixtures/harness-state/claude-busy-280x40.txt"),
            ),
            (
                "101 columns",
                include_str!(
                    "../../../tests/fixtures/harness-state/claude-busy-nbsp-tip-101x41.txt"
                ),
            ),
        ]),
        true,
    );
}

/// At 40 columns Claude breaks a long task name at any letter. Between two waves of its colors the
/// sign stands alone, with an empty row above the task list.
#[test]
fn a_task_name_that_wraps_at_any_letter_hides_no_turn() {
    let wrapped = recorded!("draft-turn/name-40x23");
    let (head, tail) = ("✳ Readi", "ng every note that the person wrot…");
    let alone = recorded!("draft-turn/name-alone-40x23");
    let mut screens = Screens::new();
    for sign in SIGNS {
        for at in 1..=38 {
            let block = format!("{sign} {}\n{}", &NAME[..at], &NAME[at..]);
            screens.push((
                block.clone(),
                edited(wrapped, &format!("{head}\n{tail}"), &block),
            ));
        }
        let block = format!("{sign}\n{NAME}");
        screens.push((block.clone(), edited(alone, &format!("✳\n{NAME}"), &block)));
    }
    judged(&screens, true);
    let vim: Screens = screens
        .into_iter()
        .map(|(name, screen)| {
            let empty = edited(&screen, &format!("❯\u{a0}{TEXT}"), "❯\u{a0}");
            let mode = "  ⏵⏵ bypass permissions on";
            let insert = "  -- INSERT -- ⏵⏵ bypass permissions";
            (
                format!("INSERT, empty box: {name}"),
                edited(&empty, mode, insert),
            )
        })
        .collect();
    judged(&vim, true);
}

/// `row` as Claude wraps it at each blank behind its sign, once and twice. The further rows start
/// with two blanks.
fn wraps(row: &str) -> Vec<String> {
    let blanks: Vec<usize> = row.match_indices(' ').skip(1).map(|(at, _)| at).collect();
    let mut all = Vec::new();
    for (count, &first) in blanks.iter().enumerate() {
        let (head, rest) = (&row[..first], &row[first + 1..]);
        all.push(format!("{head}\n  {rest}"));
        for &second in &blanks[count + 1..] {
            let (middle, tail) = (&row[first + 1..second], &row[second + 1..]);
            all.push(format!("{head}\n  {middle}\n  {tail}"));
        }
    }
    all
}

/// Between two tries no turn sign moves, and Claude names the next try in place of its spinner.
#[test]
fn the_wait_for_the_next_try_after_an_error_is_a_running_turn() {
    let empty = frames![
        "stock-claude/retry-40x23",
        "stock-claude/retry-80x24",
        "stock-claude/insert-retry-80x24",
    ];
    judged(&as_recorded(&empty), true);
    judged(&typed(&empty), true);
    let base = recorded!("draft-turn/calm-80x24");
    let mut screens = Screens::new();
    for row in [
        "✻ 529 Overloaded · retrying in 2s · attempt 3/10",
        "✻ API overloaded · retrying in 1m 4s · attempt 10/10",
        "✻ 401 invalid x-api-key · retrying… · attempt 6/10",
    ] {
        for block in std::iter::once(row.to_owned()).chain(wraps(row)) {
            for below in [
                "  ⎿ \u{a0}If it persists, check your\n     inference gateway",
                "                       ○ low · /effort",
            ] {
                let block = format!("{block}\n{below}");
                screens.push((block.clone(), edited(base, "● Wandering…", &block)));
            }
        }
    }
    judged(&screens, true);
    let resembling: Screens = [
        "✻ 529 Overloaded · retrying in 2s · attempt 3",
        "✻ 529 Overloaded · retrying in 2s ·\n\n  attempt 3/10",
    ]
    .iter()
    .map(|row| ((*row).to_owned(), edited(base, "● Wandering…", row)))
    .collect();
    judged(&resembling, false);
}

/// Outside macOS a reply starts with the same `●`.
#[test]
fn reduced_motion_shows_a_turn_and_a_reply_with_the_same_sign_shows_none() {
    let base = recorded!("draft-turn/calm-80x24");
    let drawn = |rows: &[&str]| -> Screens {
        rows.iter()
            .map(|row| ((*row).to_owned(), edited(base, "● Wandering…", row)))
            .collect()
    };
    judged(
        &drawn(&[
            "● Considering…",
            "● Considering… (0s · ↓ 20 tokens)",
            "● Running… (1m 2s)",
            "● Compacting conversation… (1s)",
            "● Reading the notes… (4s · ↓ 40 tokens)",
        ]),
        true,
    );
    judged(
        &drawn(&[
            "● I will look at it…",
            "● Okay… (a note)",
            "● Two are left… (2 of 5)",
            "● Reading 1 file… (ctrl+o to expand)",
            "● I will look at every note that the person\n  wrote about it…",
            "● The spinner reads:\n\n  ✻ Thinking… (4s)",
        ]),
        false,
    );
}

#[test]
fn text_over_a_seat_at_rest_is_no_turn() {
    judged(
        &as_recorded(&frames![
            "draft-turn/tasks-done-40x23",
            "draft-turn/stopped-40x23",
            "draft-turn/gaveup-40x23",
            "stock-claude/draft-40x23",
            "stock-claude/draft-80x24",
            "stock-claude/draft-shellmode-40x23",
            "stock-claude/insert-draft-80x24",
            "stock-claude/visual-draft-80x24",
            "stock-claude/visual-line-draft-80x24",
        ]),
        false,
    );
    judged(
        &typed(&frames![
            "stock-claude/first-40x23",
            "stock-claude/done-40x23",
            "stock-claude/done-80x24",
            "stock-claude/done-plan-40x23",
            "stock-claude/done-status-40x23",
            "stock-claude/done-odd-80x24",
            "stock-claude/done-classic-40x23",
            "stock-claude/insert-done-40x23",
            "stock-claude/verbose-40x23",
            "stock-claude/compacted-40x23",
            "stock-claude/failed-40x23",
            "stock-claude/unanswered-40x23",
            "stock-claude/stopped-text-40x23",
            "stock-claude/stopped-tool-40x23",
        ]),
        false,
    );
}

/// The live rows count only where Claude draws them.
#[test]
fn a_live_row_that_is_typed_quoted_or_old_is_no_turn() {
    let rest = recorded!("stock-claude/draft-80x24");
    let (words, rule) = ("a thought for later", "─".repeat(80));
    let insert = |screen: &str| {
        let mode = "  ⏵⏵ bypass permissions on (shift+tab to cycle)";
        edited(screen, mode, &format!("  -- INSERT -- {}", mode.trim()))
    };
    let mut screens = Screens::new();
    for live in [
        "✻ Thinking… (4s · ↓ 20 tokens)",
        "✢ Thinking…",
        "● Thinking… (4s)",
        "✻ 529 Overloaded · retrying in 2s · attempt 3/10",
    ] {
        let first = edited(rest, words, live);
        let later = edited(rest, words, &format!("look at this:\n  {live}"));
        let quoted = edited(
            rest,
            "✻ Crunched for 6s · done 2:42 AM",
            &format!("⏺ The row reads:\n\n  {live}"),
        );
        let status = edited(rest, "  ⏵⏵ bypass", &format!("  {live}\n  ⏵⏵ bypass"));
        for (place, screen) in [
            ("typed", first),
            ("typed in a later row", later),
            ("quoted by a reply", quoted),
            ("printed by a status line", status),
        ] {
            screens.push((format!("INSERT, {place}: {live}"), insert(&screen)));
            screens.push((format!("{place}: {live}"), screen));
        }
        for newer in [
            "∷ Interrupted · What should Claude do instead?",
            "❯ Look at it (soon)",
            "❯ Go on…",
            "⏺ The task is done.",
            DONE,
        ] {
            let old = edited(
                rest,
                "✻ Crunched for 6s · done 2:42 AM",
                &format!("{live}\n\n{newer}"),
            );
            screens.push((format!("older than {newer:?}: {live}"), old));
        }
    }
    assert!(rest.contains(&rule), "SETUP: 80 columns: {rest}");
    judged(&screens, false);
}

/// Claude names a lost connection with its code in brackets. At some widths the row ends right
/// behind them, and only the next row tells the next try.
#[test]
fn the_wait_after_a_lost_connection_is_a_running_turn_at_any_width() {
    judged(
        &as_recorded(&frames![
            "draft-turn/refused-77x24",
            "draft-turn/offline-69x24",
        ]),
        true,
    );
    let base = recorded!("draft-turn/calm-80x24");
    let mut screens = Screens::new();
    for cause in [
        "Connection refused — a firewall or proxy may be blocking it (ECONNREFUSED)",
        "Connection dropped (ECONNRESET)",
        "Can't reach the API server — check your internet or DNS (ENOTFOUND)",
    ] {
        for wait in [" in 1s", "…"] {
            let row = format!("✻ {cause} · retrying{wait} · attempt 2/10");
            for block in std::iter::once(row.clone()).chain(wraps(&row)) {
                screens.push((block.clone(), edited(base, "● Wandering…", &block)));
            }
        }
    }
    judged(&screens, true);
}

/// A task name that fills its row pushes the words of a running hook to the next one. Claude cuts
/// the name at 40 columns, so at 42 and 43 columns every long name does.
#[test]
fn a_hook_below_a_task_name_that_fills_its_row_hides_no_turn() {
    let screens = as_recorded(&frames![
        "draft-turn/name-hook-42x23",
        "draft-turn/name-hook-43x23",
        "draft-turn/name-hook-calm-40x23",
        "draft-turn/name-hook-insert-40x23",
    ]);
    judged(&screens, true);
    let ended: Screens = screens
        .into_iter()
        .map(|(name, screen)| (format!("{name}, done"), above_the_box(&screen, DONE)))
        .collect();
    judged(&ended, false);
    let reply = "● I will look at every note that the person…\n  (there are two)";
    let base = recorded!("draft-turn/calm-80x24");
    judged(
        &[(reply.to_owned(), edited(base, "● Wandering…", reply))],
        false,
    );
}
