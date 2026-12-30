//! The pure half of `ae refresh`: rows, the frame at rest and the vendor record.

use super::*;
use crate::conversation::{Record, Start};
use crate::tmux::ObservedClient;

const ID: &str = "11111111-1111-4111-8111-111111111111";
const OTHER: &str = "22222222-2222-4222-8222-222222222222";
const STATUS: &str =
    "🧠 Opus 5.6 (xhigh)  📁 ae  🌿 main  ctx 41%  $7.31  cache warm  5h 3%  7d 60%";

fn claude_frame(newest: &str, input: &str, below: &str, width: usize) -> String {
    let rule = "─".repeat(width);
    format!("⏺ Done.\n\n{newest}\n\n{rule}\n❯\u{a0}{input}\n{rule}\n{below}\n")
}

fn claude(below: &str) -> Look {
    claude_at_width(below, 80)
}

fn claude_at_width(below: &str, width: usize) -> Look {
    look(
        ToolKind::Claude,
        claude_frame("✻ Crunched for 16s · done 4:01 PM", "", below, width),
    )
}

fn codex(over: &str, footer: &str) -> Look {
    codex_at_width(over, footer, 60)
}

fn codex_at_width(over: &str, footer: &str, width: usize) -> Look {
    let rule = "─".repeat(width);
    look(
        ToolKind::Codex,
        format!(
            "  1 background terminal running · /ps\n\n• DONE\n\n{over}{rule}\n› Ask Codex to do anything\n{rule}\n{footer}\n"
        ),
    )
}

/// `screen` as a seat that every other reading calls idle.
fn look(tool: ToolKind, screen: String) -> Look {
    Look {
        tool,
        binary: tool.as_str().to_owned(),
        screen,
        state: HarnessState::Idle,
        input: Occupancy::Idle,
        prompt: PromptRead::NoKnownPrompt,
    }
}

fn why(result: Result<(), Refused>) -> Option<Refusal> {
    result.err().map(|refused| refused.why)
}

const MODE: &str = "⏵⏵ bypass permissions on (shift+tab to cycle) · ← for agents";
const CODEX_FOOTER: &str = "  GPT-6.2-Sol high · ~/fixture · Context 2% used\n  ← for agents · ? for shortcuts    ⚠ 2 warnings · f2 to view";

const ORG_RESUME: &str =
    include_str!("../../../tests/fixtures/claude-copy-session/claude-2.1.358-resume-99col.txt");

fn orgform_look(frame: &str) -> Look {
    let mut seat = look(ToolKind::Claude, crate::sgr::plain_text(frame));
    seat.prompt = crate::deliver::prompt_read(Some(ToolKind::Claude), Some(frame));
    seat
}

#[test]
fn orgform_the_live_dialog_outranks_the_old_weekly_limit_on_resume() {
    let seat = orgform_look(ORG_RESUME);
    assert!(
        matches!(&seat.prompt, PromptRead::Drawn(prompt) if prompt.kind == crate::watchdog::DialogKind::AccountSession)
    );
    assert!(crate::watchdog::limit_notice(&seat.screen, "claude").is_some());
    assert_eq!(why(quiet(&seat)), Some(Refusal::Prompt));
    assert_eq!(why(input_ready(&seat)), Some(Refusal::Prompt));

    let (history, _) = ORG_RESUME.split_once("────").expect("the dialog rule");
    let previous = orgform_look(history);
    assert_eq!(why(quiet(&previous)), Some(Refusal::Limit));
}

#[test]
fn orgform_refresh_names_the_account_consent_dialog_without_the_login() {
    let seat = orgform_look(ORG_RESUME);
    for result in [quiet(&seat), input_ready(&seat)] {
        let line = result.expect_err("the dialog holds refresh").line();
        assert!(line.contains("account-consent dialog"), "{line}");
        assert!(!line.contains("@example.com") && !line.contains("Example Data Processing Co"));
    }
}

#[test]
fn a_refusal_is_one_line_with_a_category_and_a_detail() {
    let line = |detail: &str| Refused::new(Refusal::Seat, detail).line();
    assert_eq!(
        line("no\nsuch   seat"),
        "ae refresh: refused (seat): no such seat"
    );
    assert_eq!(line(" \n"), "ae refresh: refused (seat): no detail");
    assert_eq!(
        Failed::new(Fault::Drift, "a\tb").reason(),
        "drift: a b",
        "a reason is one line too"
    );
}

#[test]
fn a_measured_claude_footer_is_at_rest_and_every_other_one_is_named() {
    for below in [
        format!("  {STATUS}\n  {MODE}"),
        format!("  🧠 Opus 5.6  📁 ae\n  {MODE}"),
        format!("  🧠 Opus 5.6  📁 ae  $0.00  7d 60%\n  {MODE}"),
        format!("  {MODE}"),
        "  ⏵⏵ auto mode on (shift+tab to cycle)".to_owned(),
        "  ⏸ manual mode on · ? for shortcuts · ← for agents".to_owned(),
    ] {
        assert_eq!(quiet(&claude(&below)), Ok(()), "{below}");
    }
    for (below, refusal) in [
        (
            "  ⏵⏵ bypass permissions on · 1 shell · ← for agents",
            Refusal::Background,
        ),
        (
            "  ⏵⏵ bypass permissions on · 12 shells",
            Refusal::Background,
        ),
        (
            "  ⏵⏵ bypass permissions on · shell · ← for agents",
            Refusal::Footer,
        ),
        ("  ⏵⏵ bypass permissions on · new part", Refusal::Footer),
        (
            "  ⏵⏵ bypass permissions on\n  ⏵⏵ bypass permissions on",
            Refusal::Footer,
        ),
        ("  ", Refusal::Footer),
    ] {
        assert_eq!(why(quiet(&claude(below))), Some(refusal), "{below}");
    }
    let below = format!("  {MODE}\n  {STATUS}");
    assert_eq!(why(quiet(&claude(&below))), Some(Refusal::Footer));
}

#[test]
fn a_cut_claude_status_can_end_in_any_later_cell_or_its_separator() {
    // At 80 columns the cut falls in the separator. At 99 it reaches the weekly count.
    for (width, status) in [
        (
            80,
            "🧠 Sonnet 5.5 (xhigh)  📁 ae  🌿 main  ctx 21%  $61.39  cache warm  5h 20% …",
        ),
        (
            99,
            "🧠 Sonnet 5.5 (xhigh)  📁 sample-project-one  🌿 main  ctx 21%  $61.39  cache warm  5h 20%  7d 4…",
        ),
    ] {
        let below = format!("  {status}\n  {MODE}");
        assert_eq!(
            quiet(&claude_at_width(&below, width)),
            Ok(()),
            "{width}: {status}"
        );
    }
    for status in [
        "🧠 Opus 5.6  📁 ae  …",
        "🧠 Opus 5.6  📁 ae  🌿…",
        "🧠 Opus 5.6  📁 ae  🌿 topic/wo…",
        "🧠 Opus 5.6  📁 ae  c…",
        "🧠 Opus 5.6  📁 ae  🌿 main  ctx 4…",
        "🧠 Opus 5.6  📁 ae  $…",
        "🧠 Opus 5.6  📁 ae  ctx 41%  $7.…",
        "🧠 Opus 5.6  📁 ae  cache w…",
        "🧠 Opus 5.6  📁 ae  cache co…",
        "🧠 Opus 5.6  📁 ae  ctx 41%  5h …",
        "🧠 Opus 5.6  📁 ae  5h 3…",
        "🧠 Opus 5.6  📁 ae  7…",
        "🧠 Opus 5.6  📁 ae  5h 3%  7d…",
        "🧠 Opus 5.6  📁 ae  5h 3%…",
        "🧠 Opus 5.6  📁 ae  5h 3% …",
        "🧠 Opus 5.6  📁 ae  5h 3%  …",
    ] {
        let below = format!("  {status}\n  {MODE}");
        assert_eq!(quiet(&claude(&below)), Ok(()), "{status}");
    }
}

#[test]
fn a_cut_claude_status_neither_hides_a_shell_nor_admits_a_cut_mode() {
    let status = "🧠 Opus 5.6  📁 ae  cache cold  5h 17%  7…";
    let below = format!("  {status}\n  ⏵⏵ bypass permissions on · 1 shell · ↓ to manage");
    assert_eq!(why(quiet(&claude(&below))), Some(Refusal::Background));
    let below = format!("  {status}\n  ⏵⏵ bypass permissions on (shift+tab to cyc…");
    assert_eq!(why(quiet(&claude(&below))), Some(Refusal::Footer));
    let below = format!("  {STATUS}\n  ⏵⏵ bypass permissions on…");
    assert_eq!(why(quiet(&claude(&below))), Some(Refusal::Footer));
}

/// What persons draw between the box and the mode row.
const PERSONAL: [&str; 11] = [
    "  my line one",
    "  my line one\n  my line two\n  my line three",
    "❯ my prompt glyph",
    "  ❯ my prompt glyph",
    "  🧠 anything a vendor may draw here",
    "  🧠 Opus 5.6  📁 ae  ctx 41%  a new cell",
    "  ⏵⏵ my arrows · 3 files",
    "  ⏸ 2 songs · 3 left ·",
    "  ──────────",
    "  my folder /rc",
    "  /rc is my folder",
];

/// Those rows say nothing about the seat, whatever and how many they are.
#[test]
fn anyclaude_the_status_line_of_a_person_never_refuses() {
    for status in PERSONAL {
        for mode in [
            MODE,
            "⏵⏵ bypass permissions on",
            "⏵⏵ auto mode on (shift+tab to cycle)",
            "⏸ manual mode on",
        ] {
            let below = format!("{status}\n  {mode}");
            assert_eq!(quiet(&claude(&below)), Ok(()), "{below}");
        }
    }
}

/// Claude itself draws `/rc` at the right edge there (`input-rows/`). It probably stands for a remote
/// connection to the seat, which a restart may cut.
#[test]
fn anyclaude_the_rc_sign_of_claude_still_refuses() {
    for status in [
        "",
        "  🧠 Sonnet 5 (low)  📁 ae-rust  🌿 rust-rewrite",
        "  my line one",
        "❯ my prompt glyph",
    ] {
        let row = format!("{status:<75}/rc");
        for rows in [row.clone(), format!("  my line\n{row}")] {
            let below = format!("{rows}\n  {MODE}");
            let found = why(quiet(&claude(&below)));
            assert_eq!(found, Some(Refusal::Footer), "{below}");
        }
    }
}

/// With vim keys Claude writes the state of the keys first. Only a row with the whole key hint
/// proves that nothing was cut from its end.
#[test]
fn anyclaude_the_insert_sign_needs_the_whole_key_hint() {
    for status in ["", "  my line one\n"] {
        for mode in ["⏵⏵ bypass permissions on", "⏵⏵ auto mode on"] {
            for tail in ["", " · ← for agents"] {
                let below = format!("{status}  -- INSERT -- {mode} (shift+tab to cycle){tail}");
                assert_eq!(quiet(&claude(&below)), Ok(()), "{below}");
            }
        }
    }
}

/// A part that nobody measured can stand for work. A status line that starts with `❯` hid it.
#[test]
fn anyclaude_any_other_mode_row_still_refuses() {
    for mode in [
        "⏵⏵ bypass permissions on · new part",
        "⏵⏵ bypass permissions on (shift+tab to cyc…",
        "⏸ plan mode on",
        "-- INSERT --",
        "-- INSERT -- ⏵⏵ bypass permissions on",
        "-- INSERT -- ⏵⏵ auto mode on",
        "-- INSERT -- ⏸ manual mode on",
        "-- INSERT -- ⏵⏵ bypass permissions on (shift+tab to cyc…",
        "-- INSERT -- ⏵⏵ bypass permissions on (shift+tab to cycle) · ← for…",
        "-- INSERT -- ⏵⏵ bypass permissions on (shift+tab to cycle) · new part",
        "-- INSERT -- ⏵⏵ accept edits on (shift+tab to cycle)",
        "-- VISUAL -- ⏵⏵ bypass permissions on (shift+tab to cycle)",
        "-- VISUAL LINE -- ⏵⏵ bypass permissions on (shift+tab to cycle)",
    ] {
        for status in ["", "  my line one\n", "❯ my prompt glyph\n"] {
            let below = format!("{status}  {mode}");
            let found = why(quiet(&claude(&below)));
            assert_eq!(found, Some(Refusal::Footer), "{below}");
        }
    }
}

/// CONTROL: the mode row is one row and the last one.
#[test]
fn anyclaude_the_mode_row_is_one_row_and_the_last_one() {
    let insert = "-- INSERT -- ⏵⏵ bypass permissions on (shift+tab to cycle)";
    for rows in [
        [insert, MODE],
        [MODE, insert],
        [insert, insert],
        ["⏸ plan mode on", MODE],
        [MODE, "my line one"],
        [insert, "my line one"],
        ["my line one", "my line two"],
    ] {
        let below = format!("  {}\n  {}", rows[0], rows[1]);
        let found = why(quiet(&claude(&below)));
        assert_eq!(found, Some(Refusal::Footer), "{below}");
    }
}

/// A restart ends what Claude counts there, whatever a person draws above it. In INSERT a pane of 40
/// to 42 columns has no room for the count, so ae cannot prove that nothing runs.
#[test]
fn anyclaude_a_running_shell_refuses_below_any_status_line() {
    for status in ["", "  my line one\n", "❯ my prompt glyph\n"] {
        for (width, mode) in [
            (80, "⏵⏵ bypass permissions on · 1 shell · ← for agents"),
            (80, "-- INSERT -- ⏵⏵ bypass permissions on · 1 shell"),
            (45, "-- INSERT -- ⏵⏵ bypass permissions on · 1"),
            (43, "-- INSERT -- ⏵⏵ bypass permissions on ·"),
            (42, "-- INSERT -- ⏵⏵ bypass permissions on"),
            (40, "-- INSERT -- ⏵⏵ bypass permissions"),
        ] {
            let below = format!("{status}  {mode}");
            let found = why(quiet(&claude_at_width(&below, width)));
            assert_eq!(found, Some(Refusal::Background), "{width}: {below}");
        }
    }
}

/// CONTROL: a person can type a rule. It ends neither the draft nor the box, so the rest of the draft
/// is no status line.
#[test]
fn anyclaude_a_rule_in_a_draft_still_refuses() {
    for draft in ["\n  ──────────", "\n  ──────────\n  and more"]
    {
        let done = "✻ Crunched for 16s · done 4:01 PM";
        let screen = claude_frame(done, draft, &format!("  {MODE}"), 80);
        let mut seat = look(ToolKind::Claude, screen);
        seat.input = crate::deliver::region::occupancy(&seat.screen, seat.tool.input_model());
        assert_eq!(why(quiet(&seat)), Some(Refusal::Draft), "{}", seat.screen);
    }
}

#[test]
fn a_background_terminal_counts_only_directly_over_the_codex_box() {
    assert_eq!(
        quiet(&codex("", CODEX_FOOTER)),
        Ok(()),
        "history is no terminal"
    );
    for row in [
        "  1 background terminal running · /ps to view · /stop to clo",
        "  2 background terminals running · /ps to view · /stop to close",
    ] {
        let found = quiet(&codex(&format!("{row}\n\n"), CODEX_FOOTER));
        assert_eq!(why(found), Some(Refusal::Background), "{row}");
    }
    let later = "  1 background terminal running · /ps\n\n• It ended.\n\n";
    assert_eq!(quiet(&codex(later, CODEX_FOOTER)), Ok(()));
}

#[test]
fn a_codex_footer_is_measured_whole() {
    for footer in [
        "  GPT-6.2-Sol high · /a/path/which/continues/\n  here · Context 2% used\n  ← for agents · ? for shortcuts  ⚠ 2 warnings · f2 to view",
        "  GPT-6.2-Sol high · /private/tmp/probe-0000/s/000000000000/scratchpad/pa-codex-\n  work · Context 3% used · weekly 56% left\n  ← for agents · ? for shortcuts                      ⚠ 2 warnings · f2 to view",
        "  GPT-6.2-Sol high · ~/fixture\n  ? for shortcuts  ⚠ 1",
        "  GPT-6.2-Sol high · ~/fixture · main\n  · Context 2% used · weekly 70% left\n  ? for shortcuts",
        "  GPT-6.2-Sol high · ~/fixture ·\n  Context 2% used · weekly 70% left\n  ? for shortcuts",
        "  GPT-6.2-\n  Sol high · ~/fixture\n  ? for shortcuts",
        "  GPT-6.2-Sol high · ~/fixture · main-\n  line · Context 2% used\n  ? for shortcuts",
    ] {
        assert_eq!(quiet(&codex("", footer)), Ok(()), "{footer}");
    }
    for footer in [
        "  GPT-6.2-Sol high · ~/fix…\n  ← for agents · ? for shortcuts",
        "  GPT-6.2-Sol high · ~/fixture\n  ← for agents · 2 jobs",
        "  GPT-6.2-Sol high · ~/fixture",
        "  something else · ~/fixture\n  ← for agents · ? for shortcuts",
        "  GPT-6.2-Sol high · ~/fixture\n  a row of its own\n  ? for shortcuts",
        "  GPT-6.2-Sol high · ~/fixture/\n  a row of its own\n  ? for shortcuts",
        "  GPT-6.2-Sol high · ~/fixture-\n  a row of its own\n  ? for shortcuts",
        "  GPT-6.2-Sol high · ~/fixture · main · a new cell\n  ? for shortcuts",
        "  GPT-6.2-Sol high · ~/fixture · Context 2% used ·\n  ? for shortcuts",
        "  GPT-6.2-Sol high · no directory\n  ? for shortcuts",
    ] {
        assert_eq!(
            why(quiet(&codex("", footer))),
            Some(Refusal::Footer),
            "{footer}"
        );
    }
}

#[test]
fn a_codex_branch_can_continue_after_its_hyphen_in_an_eighty_column_pane() {
    // The branch break was observed at 80 columns. The path and branch are redacted.
    let footer = "  GPT-6.2-Sol xhigh · ~/lab/worktrees/blueprint-live-dev · feature/blueprint-\n  live · Context 23% used · weekly 43% left\n  ? for shortcuts";
    assert_eq!(quiet(&codex_at_width("", footer, 80)), Ok(()), "{footer}");
}

#[test]
fn a_codex_hyphen_cannot_hide_a_foreign_row_or_change_the_counts() {
    // One word after a branch hyphen could just finish the branch.
    for status in [
        "GPT-6.2-\n  a row of its own · ~/fixture",
        "GPT-6.2-Sol high · ~/fixture · feature-\n  a row of its own",
        "GPT-6.2-Sol high · ~/fixture · feature-\n  live · another cell",
        "GPT-6.2-Sol high · ~/fixture · feature-\n  live · weekly 43% left · Context 23% used",
        "GPT-6.2-Sol high · ~/fixture · main · Context 2-\n  3% used · weekly 43% left",
        "GPT-6.2-Sol high · ~/fixture · main · Context 23% used · weekly 4-\n  3% left",
        "GPT-6.2-Sol high · ~/fixture · main · Context 23% used · weekly 43% left-\n  extra",
    ] {
        let footer = format!("  {status}\n  ? for shortcuts");
        assert_eq!(
            why(quiet(&codex_at_width("", &footer, 80))),
            Some(Refusal::Footer),
            "{status}"
        );
    }
}

// Only break after a directory slash or hyphen, after a branch hyphen,
// beside · or at a count space. No capture shows a model break or a break
// after a branch slash. The rightmost fit and two spare columns are fixture
// choices. The vendor's choice among competing breaks is unknown.
#[test]
fn a_wrapped_codex_status_is_at_rest_from_sixty_to_a_hundred_and_twenty_columns() {
    let pieces = [
        "GPT-6.2-Sol xhigh",
        " ·",
        " ~/projects/",
        "work-",
        "spaces/",
        "example-",
        "app/",
        "src-",
        "test",
        " ·",
        " fix/pre-",
        "merge",
        " ·",
        " Context",
        " 23%",
        " used",
        " ·",
        " weekly",
        " 43%",
        " left",
    ];
    for width in 60..=120 {
        let mut row = String::new();
        let mut rows = Vec::new();
        for piece in pieces {
            // All scalars here occupy one column. Each row has a two-column indent.
            if row.chars().count() + piece.chars().count() > width - 4 {
                rows.push(row);
                row = piece.trim_start().to_owned();
            } else {
                row.push_str(piece);
            }
        }
        rows.push(row);
        let status = rows.join("\n  ");
        let footer = format!("  {status}\n  ? for shortcuts");
        assert_eq!(
            quiet(&codex_at_width("", &footer, width)),
            Ok(()),
            "width {width}: {status}"
        );
    }
}

#[test]
fn a_codex_count_that_wraps_at_its_space_is_still_that_count() {
    // The first frame is a live seat of 80 columns, 0.179.0, its path redacted at
    // its width. The others wrap the same row at its other spaces.
    let hints = "  ← for agents · ? for shortcuts                      ⚠ 3 warnings · f2 to view";
    let row = "  GPT-6.2-Sol high · ~/projects/workspace/ae · main";
    for counts in [
        "Context 38% used · weekly\n  52% left",
        "Context 38%\n  used · weekly 52% left",
        "Context\n  38% used · weekly 52% left",
        "Context 38%\n  used",
        "Context 38%\n  used ·\n  weekly 52% left",
    ] {
        let footer = format!("{row} · {counts}\n{hints}");
        assert_eq!(quiet(&codex("", &footer)), Ok(()), "{footer}");
    }
    for counts in [
        "Context 38% used · weekly\n  a row of its own",
        "Context 38% used · weekly\n  52% left · a new cell",
        "Context 38% used\n  weekly 52% left",
        "Context 38% used · weekly\n  52% left\n  52% left",
        "52%\n  left",
        "Context\n  52% left",
    ] {
        let footer = format!("{row} · {counts}\n{hints}");
        let found = why(quiet(&codex("", &footer)));
        assert_eq!(found, Some(Refusal::Footer), "{footer}");
    }
}

/// The frames that later releases draw at rest, as the shared readers take them.
#[test]
fn the_footers_of_later_releases_are_at_rest() {
    let hint = "new task? /clear to save 173.4k tokens";
    let below = format!("  {STATUS}\n  {MODE}\n{hint:>78}");
    assert_eq!(quiet(&claude(&below)), Ok(()), "{below}");
    let below = format!("  {STATUS}\n  {MODE}\n  {hint}");
    assert_eq!(
        why(quiet(&claude(&below))),
        Some(Refusal::Footer),
        "not in its slot"
    );

    for model in ["GPT-6.2 Sol high", "GPT-6.3 Astra medium fast"] {
        let footer = format!("  {model} · ~/fixture · Context 2% used\n  ? for shortcuts");
        assert_eq!(quiet(&codex("", &footer)), Ok(()), "{footer}");
    }
    let footer = "  GPT-6.2 Sol-x high · ~/fixture\n  ? for shortcuts";
    assert_eq!(why(quiet(&codex("", footer))), Some(Refusal::Footer));
}

#[test]
fn the_first_thing_that_forbids_a_restart_names_the_refusal() {
    let mut seat = claude("  ⏵⏵ bypass permissions on · 1 shell · new part");
    seat.state = HarnessState::Unknown;
    seat.input = Occupancy::Unreadable;
    seat.screen = seat.screen.replace('❯', "?");
    assert_eq!(
        why(quiet(&seat)),
        Some(Refusal::UnknownFrame),
        "no box at all"
    );

    let mut seat = claude("  ⏵⏵ bypass permissions on · 1 shell · new part");
    assert_eq!(why(quiet(&seat)), Some(Refusal::Background));
    seat.state = HarnessState::Busy;
    assert_eq!(why(quiet(&seat)), Some(Refusal::Busy));
    seat.input = Occupancy::Occupied;
    assert_eq!(why(quiet(&seat)), Some(Refusal::Draft));
    seat.screen = seat.screen.replace(
        "✻ Crunched for 16s · done 4:01 PM",
        "  ⎿  You've hit your session limit · resets 3pm",
    );
    assert_eq!(why(quiet(&seat)), Some(Refusal::Limit));

    let mut recap = codex(
        "  Your 2026 Codex Recap\n› Watch now\n  Don’t ask again for 2026\n\n",
        CODEX_FOOTER,
    );
    recap.state = HarnessState::Busy;
    assert_eq!(why(quiet(&recap)), Some(Refusal::Prompt));
    assert_eq!(why(input_ready(&recap)), Some(Refusal::Prompt));
}

#[test]
fn a_gap_in_a_reading_is_never_rest() {
    let mut seat = claude(MODE);
    seat.prompt = PromptRead::Unreadable;
    assert_eq!(why(quiet(&seat)), Some(Refusal::UnknownFrame));
    seat.prompt = PromptRead::CodexServiceWait;
    assert_eq!(why(quiet(&seat)), Some(Refusal::Busy));
    seat.prompt = PromptRead::NoKnownPrompt;
    seat.state = HarnessState::Unknown;
    assert_eq!(why(quiet(&seat)), Some(Refusal::UnknownFrame));
}

#[test]
fn a_checkpoint_goes_into_an_empty_box_whatever_is_drawn_around_it() {
    let mut seat = claude("  a start notice ae has not measured");
    seat.state = HarnessState::Unknown;
    assert_eq!(input_ready(&seat), Ok(()));
    seat.input = Occupancy::Unreadable;
    assert_eq!(why(input_ready(&seat)), Some(Refusal::UnknownFrame));
    seat.input = Occupancy::Occupied;
    assert_eq!(why(input_ready(&seat)), Some(Refusal::Draft));
    seat.input = Occupancy::Idle;
    seat.state = HarnessState::Busy;
    assert_eq!(why(input_ready(&seat)), Some(Refusal::Busy));
}

#[test]
fn only_input_since_the_run_began_counts_and_an_unread_client_may_have_typed() {
    let client = |pane: &str, activity| ObservedClient {
        name: "/dev/ttys001".to_owned(),
        session: "s".to_owned(),
        pane: pane.to_owned(),
        activity,
    };
    let judged = |clients: &[ObservedClient]| why(untouched(Some(clients), "%1", 100));
    assert_eq!(judged(&[]), None);
    assert_eq!(
        judged(&[client("%1", Some(99)), client("%2", Some(500))]),
        None
    );
    assert_eq!(
        judged(&[client("%1", Some(100))]),
        Some(Refusal::ClientActivity)
    );
    assert_eq!(judged(&[client("%1", None)]), Some(Refusal::ClientActivity));
    assert_eq!(judged(&[client("%2", None)]), None);
    assert_eq!(
        why(untouched(None, "%1", 100)),
        Some(Refusal::ClientActivity)
    );
}

// ---- the journal -----------------------------------------------------------

fn run(id: &str, slot: &str) -> Run {
    Run {
        id: id.to_owned(),
        actor: "human".to_owned(),
        slot: slot.to_owned(),
        session: "s".to_owned(),
        uuid: OTHER.to_owned(),
        launch: "tok".to_owned(),
        conversation: ID.to_owned(),
    }
}

fn at(second: u32) -> Timestamp {
    Timestamp::parse(&format!("2026-12-23T06:00:{second:02}Z")).expect("a timestamp")
}

#[test]
fn a_row_carries_the_whole_run_and_leaves_out_what_it_does_not_know() {
    let bare = run("r1", "main").row(at(1), Phase::Stopping, Facts::default());
    assert_eq!(
        bare,
        format!(
            "{{\"ts\":\"2026-12-23T06:00:01Z\",\"actor\":\"human\",\"action\":\"seat-refresh\",\"ref\":\"r1\",\"summary\":\"stopping main\",\"run\":\"r1\",\"phase\":\"stopping\",\"target_slot\":\"main\",\"target_session\":\"s\",\"target_session_id\":\"{OTHER}\",\"launch\":\"tok\",\"conversation\":\"{ID}\"}}\n"
        )
    );
    let full = run("r1", "main").row(
        at(2),
        Phase::Failed,
        Facts {
            start: Some("main:tok:11:MonDec2210"),
            handed: Some("abc"),
            reason: Some("drift: gone"),
        },
    );
    for member in [
        "\"start\":\"main:tok:11:MonDec2210\"",
        "\"handed\":\"abc\"",
        "\"reason\":\"drift: gone\"",
    ] {
        assert!(full.contains(member), "{full}");
    }
    assert!(crate::events::Event::parse_line(full.trim_end()).is_ok());
}

#[test]
fn a_run_is_unfinished_until_a_row_ends_it() {
    let journal = |rows: &[(&str, &str, Phase)]| -> Vec<u8> {
        rows.iter()
            .map(|(id, slot, phase)| run(id, slot).row(at(1), *phase, Facts::default()))
            .collect::<String>()
            .into_bytes()
    };
    let open = |id: &str, phase: &str| Some((id.to_owned(), phase.to_owned()));
    assert_eq!(unfinished(b"", "main"), None);
    for phase in [Phase::Stopping, Phase::Resumed, Phase::Compacting] {
        let events = journal(&[("r1", "main", Phase::Done), ("r2", "main", phase)]);
        assert_eq!(unfinished(&events, "main"), open("r2", phase.word()));
        assert_eq!(unfinished(&events, "worker.0"), None, "another seat's run");
    }
    for phase in [
        Phase::Refused,
        Phase::ResumeFailed,
        Phase::Done,
        Phase::Failed,
    ] {
        let events = journal(&[("r1", "main", Phase::Stopping), ("r1", "main", phase)]);
        assert_eq!(unfinished(&events, "main"), None, "{phase:?}");
    }
}

#[test]
fn the_strict_line_joins_what_the_record_holds() {
    assert_eq!(with_line(b"", "c tok"), b"c tok\n");
    assert_eq!(with_line(b"b old\n", "c tok"), b"b old\nc tok\n");
    assert_eq!(with_line(b"b old", "c tok"), b"b old\nc tok\n");
    assert_eq!(with_line(b"c tok\nb old\n", "c tok"), b"c tok\nb old\n");
}

#[test]
fn only_the_newest_record_of_this_start_says_that_it_resumed() {
    let start = "main:aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa:11:MonDec2210";
    let row = |key: &str, kind: Start, prior: Option<&str>, id: &str| {
        let reference = crate::conversation::reference(&Record {
            start: kind,
            start_key: key.to_owned(),
            prior: prior.map(str::to_owned),
            id: id.to_owned(),
        });
        format!(
            "{{\"ts\":\"2026-12-23T06:00:01Z\",\"actor\":\"watchdog\",\"action\":\"{}\",\"ref\":\"{reference}\"}}\n",
            crate::conversation::action(kind)
        )
    };
    let resumed = row(
        "main:aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa:11",
        Start::Resumed,
        None,
        ID,
    );
    let chose = |events: &str| chose_resume(events.as_bytes(), start, ID);
    assert!(chose(&resumed));
    assert!(!chose(""));
    assert!(
        !chose(&row(
            "main:aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa:12",
            Start::Resumed,
            None,
            ID
        )),
        "another pid"
    );
    assert!(!chose(&row(
        "main:aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa:11",
        Start::Resumed,
        None,
        OTHER
    )));
    assert!(!chose(&row(
        "main:aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa:11",
        Start::Unproven,
        None,
        ID
    )));
    let fresh = row(
        "main:aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa:11",
        Start::New,
        None,
        OTHER,
    );
    assert!(
        !chose(&format!("{resumed}{fresh}")),
        "the newest one counts"
    );
    let foreign = row(
        "worker.0:aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa:11",
        Start::New,
        None,
        OTHER,
    );
    assert!(chose(&format!("{resumed}{foreign}")));
}

// ---- the vendor's record ---------------------------------------------------

fn claude_row(id: &str) -> String {
    format!(
        "{{\"type\":\"system\",\"subtype\":\"compact_boundary\",\"sessionId\":\"{id}\",\"content\":\"Conversation compacted\"}}\n"
    )
}

const CODEX_ROW: &str =
    "{\"timestamp\":\"t\",\"type\":\"compacted\",\"payload\":{\"message\":\"\"}}\n";

#[test]
fn only_the_whole_top_level_row_of_this_conversation_proves_a_compaction() {
    let claude = |rows: &str| proves_compaction(ToolKind::Claude, ID, rows.as_bytes());
    let codex = |rows: &str| proves_compaction(ToolKind::Codex, ID, rows.as_bytes());
    let row = claude_row(ID);
    assert!(claude(&format!("{{\"type\":\"user\"}}\n{row}not json\n")));
    assert!(codex(&format!("{{}}\n{CODEX_ROW}")));
    for not in [
        String::new(),
        row.trim_end().to_owned(),
        claude_row(OTHER),
        row.replace("\"system\"", "\"user\""),
        row.replace("compact_boundary", "compact_summary"),
        row.replace(
            "\"type\":\"system\"",
            "\"type\":\"system\",\"type\":\"system\"",
        ),
        format!("{{\"type\":\"user\",\"message\":{}}}\n", row.trim_end()),
        format!("[{}]\n", row.trim_end()),
        CODEX_ROW.to_owned(),
    ] {
        assert!(!claude(&not), "{not}");
    }
    for not in [
        CODEX_ROW.trim_end().to_owned(),
        row.clone(),
        "{\"type\":\"event_msg\",\"payload\":{\"type\":\"compacted\"}}\n".to_owned(),
        "{\"type\":\"response_item\",\"payload\":{\"text\":\"{\\\"type\\\":\\\"compacted\\\"}\"}}\n"
            .to_owned(),
    ] {
        assert!(!codex(&not), "{not}");
    }
    assert!(!proves_compaction(ToolKind::Grok, ID, CODEX_ROW.as_bytes()));
}

/// A conversation file, removed on drop.
struct Store(PathBuf);

#[allow(
    clippy::disallowed_methods,
    reason = "the fixture writes and replaces its own scratch file"
)]
impl Store {
    fn new(tag: &str, text: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("ae-refresh-{tag}-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let store = Self(path);
        store.write(text);
        store
    }

    fn write(&self, text: &str) {
        std::fs::write(&self.0, text).expect("the scratch file");
    }

    fn append(&self, text: &str) {
        let held = std::fs::read_to_string(&self.0).expect("the scratch file");
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&self.0)
            .expect("the scratch file");
        std::io::Write::write_all(&mut file, text.as_bytes()).expect("an append");
        assert!(!held.is_empty());
    }

    /// The file with `len` bytes, those past its rows without a disk block.
    fn grow(&self, len: u64) {
        let file = std::fs::OpenOptions::new().write(true).open(&self.0);
        let grown = file.and_then(|file| file.set_len(len));
        grown.expect("the scratch file");
    }

    /// Another file of the same bytes at the same path.
    fn replace(&self) {
        let held = std::fs::read(&self.0).expect("the scratch file");
        let next = self.0.with_extension("next");
        std::fs::write(&next, held).expect("the next file");
        std::fs::rename(&next, &self.0).expect("the replacement");
    }
}

impl Drop for Store {
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture removes its own scratch file"
    )]
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn a_compaction_counts_only_past_the_baseline_of_the_same_file() {
    let old = format!("{{\"type\":\"user\"}}\n{}", claude_row(ID));
    let store = Store::new("past", &old);
    let read = || Baseline::read(ToolKind::Claude, ID, &store.0);
    let before = read().expect("a baseline");
    let seen = || before.compacted(ToolKind::Claude, ID, &store.0);
    assert_eq!(seen(), Ok(false), "a record from before the dispatch");
    store.append(claude_row(ID).trim_end());
    assert_eq!(seen(), Ok(false), "a row that is not whole yet");
    assert!(read().is_err(), "and no baseline ends inside a row");
    store.append("\n");
    assert_eq!(seen(), Ok(true));

    let elsewhere = store.0.with_extension("moved");
    assert!(before.compacted(ToolKind::Claude, ID, &elsewhere).is_err());
    store.write(&format!(
        "{}{}",
        old.replace("user", "uses"),
        claude_row(ID)
    ));
    assert!(seen().is_err(), "rewritten in place");
    store.write("{}\n");
    assert!(seen().is_err(), "cut");
    store.write(&old);
    assert_eq!(seen(), Ok(false));
    store.replace();
    assert!(seen().is_err(), "another file of the same bytes");
}

#[test]
fn a_file_that_grew_past_what_ae_reads_proves_nothing() {
    let store = Store::new("grown", &claude_row(ID));
    let before = Baseline::read(ToolKind::Claude, ID, &store.0).expect("a baseline");
    let seen = || before.compacted(ToolKind::Claude, ID, &store.0);
    store.grow(before.offset + APPENDED);
    assert_eq!(seen(), Ok(false), "the most that ae reads");
    store.grow(before.offset + APPENDED + 1);
    let past = "the conversation file grew past what ae reads";
    assert_eq!(seen(), Err(past.to_owned()));
}

#[test]
fn a_codex_rollout_must_open_with_this_conversation() {
    let head =
        |id: &str| format!("{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\"}}}}\n");
    let store = Store::new("rollout", &head(ID));
    let read = || Baseline::read(ToolKind::Codex, ID, &store.0);
    let before = read().expect("a baseline");
    store.append(CODEX_ROW);
    assert_eq!(before.compacted(ToolKind::Codex, ID, &store.0), Ok(true));
    store.write(&head(OTHER));
    assert!(read().is_err());
    store.write(&format!("{{}}\n{}", head(ID)));
    assert!(read().is_err(), "only the first row names the rollout");
    store.write("");
    assert!(read().is_err());
}
