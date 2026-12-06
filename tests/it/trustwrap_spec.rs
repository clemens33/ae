//! Claude Code's folder-trust block with a folder longer than its row, from
//! real 2.1.332 frames captured 2026-12-05 in private probes
//! (`tests/fixtures/claude-trust/README.md`). claude hard-wraps the folder at
//! the frame width less two cells, behind a one-cell indent, and drops a space
//! at a wrap point. The expected folders are the folders the probes ran in,
//! under the same-length scrubbed prefix.
//!
//! This module is pure: no tmux, no process, no journal. The proof that claude
//! stands in a joined folder before any key is pinned in `autotrust_spec.rs`.

use ae::tmux::Key;
use ae::watchdog::{HumanPrompt, TrustVariant, human_prompt_class};

/// A captured claude frame under `tests/fixtures/claude-trust/`.
macro_rules! frame {
    ($name:literal) => {
        include_str!(concat!("../fixtures/claude-trust/claude-", $name, ".txt"))
    };
}

const ROOT: &str = "/private/tmp/claude-trust-probe/width-faithful-00";
const LONG_TAIL: &str = "/l/abcdefghij0123456789ABCDEFGHIJ0123456789klmnopqrst\
                         0123456789KLMNOPQRST0123456789uvwxyzUVWXYZ0123456789\
                         mnopqrstuvwxyzMNOPQRSTUVWXYZ";
const ALPHABET: &str = "abcdefghij0123456789ABCDEFGHIJ0123456789klmnopqrst";
/// The measured wrapped folder, three rows of 78, 78 and 26 cells at 80.
const PLAIN_80: &str = frame!("trust-longpath-2.1.332-80x24");
const SETTINGS_80: &str = frame!("trust-longpath-settings-2.1.332-80x24");

fn long() -> String {
    format!("{ROOT}{LONG_TAIL}")
}

fn named(label: &str, frame: &str) -> HumanPrompt {
    human_prompt_class(frame, "claude")
        .unwrap_or_else(|| panic!("{label}: the measured modal must be named"))
}

#[test]
fn trustwrap_every_measured_frame_names_its_whole_folder() {
    let short = format!("{ROOT}/s");
    let longest = format!(
        "{ROOT}/m/{ALPHABET}{ALPHABET}{ALPHABET}{ALPHABET}{}",
        &ALPHABET[..20]
    );
    let narrow = format!("{ROOT}/c/abcdefghij0123456789ABCDEFGHIJ");
    let long = long();
    for (label, frame, folder, variant) in [
        (
            "short-80x24",
            frame!("trust-modal-2.1.332-80x24"),
            &short,
            TrustVariant::Plain,
        ),
        (
            "short-108x44",
            frame!("trust-modal-2.1.332-108x44"),
            &short,
            TrustVariant::Plain,
        ),
        (
            "short-200x50",
            frame!("trust-modal-2.1.332-200x50"),
            &short,
            TrustVariant::Plain,
        ),
        ("long-80x24", PLAIN_80, &long, TrustVariant::Plain),
        (
            "long-108x44",
            frame!("trust-longpath-2.1.332-108x44"),
            &long,
            TrustVariant::Plain,
        ),
        (
            "longest-200x50",
            frame!("trust-longpath-2.1.332-200x50"),
            &longest,
            TrustVariant::Plain,
        ),
        (
            "compact-80x15",
            frame!("trust-longpath-2.1.332-80x15.history"),
            &long,
            TrustVariant::Plain,
        ),
        (
            "compact-108x15",
            frame!("trust-longpath-2.1.332-108x15"),
            &long,
            TrustVariant::Plain,
        ),
        (
            "compact-39x23",
            frame!("trust-longpath-2.1.332-39x23"),
            &narrow,
            TrustVariant::Plain,
        ),
        (
            "five-rows-40x30",
            frame!("trust-longpath-2.1.332-40x30"),
            &long,
            TrustVariant::Plain,
        ),
        (
            "home-80x24",
            frame!("home-trust-longpath-2.1.332-80x24"),
            &long,
            TrustVariant::Home,
        ),
        (
            "home-compact-80x15",
            frame!("home-trust-longpath-2.1.332-80x15.history"),
            &long,
            TrustVariant::Home,
        ),
        (
            "settings-compact-80x24",
            SETTINGS_80,
            &long,
            TrustVariant::Settings,
        ),
        (
            "settings-spaced-80x50",
            frame!("trust-longpath-settings-2.1.332-80x50"),
            &long,
            TrustVariant::Settings,
        ),
    ] {
        let prompt = named(label, frame);
        assert_eq!(prompt.differs, None, "{label}");
        let trust = prompt
            .trust
            .unwrap_or_else(|| panic!("{label}: the measured block is a sighting"));
        assert_eq!(&trust.folder, folder, "{label}");
        assert_eq!(trust.variant, variant, "{label}");
        assert_eq!(trust.toward_yes, Some(Key::Down), "{label}");
    }
}

/// `frame` is not a sighting, and its naming carries `reason`.
fn refused(label: &str, frame: &str, reason: &str) {
    let prompt = named(label, frame);
    assert_eq!(prompt.trust, None, "{label}: never a sighting");
    let why = prompt
        .differs
        .unwrap_or_else(|| panic!("{label}: named with a reason"));
    assert!(
        why.contains("dialog differs from the measured one (claude 2.1.332)"),
        "{label}: {why}"
    );
    assert!(why.contains(reason), "{label}: {why}");
}

const NOT_ONE_ROW: &str = "the folder row is not one row under \"Accessing workspace:\"";

#[test]
fn trustwrap_real_breaks_at_a_space_are_named() {
    for (label, frame) in [
        (
            "word-break-short-row",
            frame!("trust-wordbreak-2.1.332-80x24"),
        ),
        (
            "two-spaces-keep-one-as-indent",
            frame!("trust-wordbreak-twospaces-2.1.332-80x24"),
        ),
        (
            "full-word-draws-a-blank-row",
            frame!("trust-wordbreak-fullword-2.1.332-80x24"),
        ),
    ] {
        refused(label, frame, NOT_ONE_ROW);
    }
}

/// claude drew this frame in `…/e/ABCDEFGHIJKLMNOPQRSTUVWXYZ tail`; the frame
/// of `…/e/ABCDEFGHIJKLMNOPQRSTUVWXYZtail` is byte-identical. The rows cannot
/// tell them apart, so the recogniser reads the fused name and the answerer
/// proves where claude stands before any key: `autotrust_spec.rs`,
/// `trustwrap_one_frame_and_seat_answer_only_a_claude_standing_in_the_seat_folder`.
#[test]
fn trustwrap_a_space_at_a_full_row_leaves_no_trace_in_the_frame() {
    let trust = named(
        "full-row-space",
        frame!("trust-wordbreak-fullrow-2.1.332-80x24"),
    )
    .trust
    .expect("the rows are the measured wrap");
    assert_eq!(
        trust.folder,
        format!("{ROOT}/e/ABCDEFGHIJKLMNOPQRSTUVWXYZtail")
    );
}

#[test]
fn trustwrap_rows_off_the_measured_wrap_are_named() {
    let rows: Vec<&str> = PLAIN_80.lines().collect();
    let first = rows
        .iter()
        .position(|row| row.starts_with(" /private/tmp/"))
        .expect("setup: the first folder row");
    let (one, two, three) = (rows[first], rows[first + 1], rows[first + 2]);
    assert_eq!(
        (one.len(), two.len(), three.len()),
        (79, 79, 27),
        "setup: measured rows"
    );
    let block = format!("{one}\n{two}\n{three}\n");
    assert!(PLAIN_80.contains(&block), "setup: the folder block");
    let short_one = &one[..one.len() - 1];
    let short_two = &two[..two.len() - 1];
    let long_three = format!("{three}{}", "z".repeat(79 - three.len() + 1));
    let spaced_two = format!("{} {}", &two[..40], &two[41..]);
    let accent_two = format!("{}é{}", &two[..40], &two[41..]);
    let indented_two = format!(" {}", &two[..two.len() - 1]);
    let bare_two = &two[1..];
    let nbsp_three = format!("{three}\u{a0}");
    for (label, replacement) in [
        (
            "first row one cell short",
            format!("{short_one}\n{two}\n{three}\n"),
        ),
        (
            "middle row one cell short",
            format!("{one}\n{short_two}\n{three}\n"),
        ),
        (
            "last row over the cut",
            format!("{one}\n{two}\n{long_three}\n"),
        ),
        (
            "a space inside a row",
            format!("{one}\n{spaced_two}\n{three}\n"),
        ),
        (
            "a non-ASCII cell",
            format!("{one}\n{accent_two}\n{three}\n"),
        ),
        (
            "a deeper indent",
            format!("{one}\n{indented_two}\n{three}\n"),
        ),
        ("no indent", format!("{one}\n{bare_two}\n{three}\n")),
        (
            "a trailing no-break space",
            format!("{one}\n{two}\n{nbsp_three}\n"),
        ),
        ("a blank row inside", format!("{one}\n\n{two}\n{three}\n")),
    ] {
        let frame = PLAIN_80.replace(&block, &replacement);
        assert_ne!(frame, PLAIN_80, "setup: {label}");
        refused(label, &frame, NOT_ONE_ROW);
    }
    // The rows are right, the rule is one cell narrower: the cut no longer is
    // the frame width less two.
    let narrow_rule = PLAIN_80.replacen(&"\u{2500}".repeat(80), &"\u{2500}".repeat(79), 1);
    assert_ne!(narrow_rule, PLAIN_80, "setup: the rule");
    refused("a rule of another width", &narrow_rule, NOT_ONE_ROW);
}

#[test]
fn trustwrap_a_settings_block_row_off_the_measured_wrap_is_named() {
    let short = SETTINGS_80.replacen("ABCDEF\n", "ABCDE\n", 1);
    assert_ne!(short, SETTINGS_80, "setup: the first settings folder row");
    refused(
        "settings first row one cell short",
        &short,
        "the folder rows are not one wrapped path",
    );
}

/// The 40-column settings frame once frozen had a 25-cell first row, left by
/// scrubbing its probe path shorter. claude cuts at 38 there.
#[test]
fn trustwrap_a_row_cut_anywhere_else_is_no_wrap() {
    let measured = include_str!("../fixtures/dialogseat/claude-2.1.330-settings-40x12.history.txt");
    let scrubbed = measured.replace(
        " /tmp/ae-dialog-probe/scrubbed-dir/proj\n",
        " /tmp/ae-dialog-probe/proj\n",
    );
    assert_ne!(scrubbed, measured, "setup: the first folder row");
    refused(
        "25 cells at width 40",
        &scrubbed,
        "the folder rows are not one wrapped path",
    );
}

/// The measured wrap is claude's. Another tool's block whose folder runs onto
/// a second row stays named, even drawn the very way claude draws it: agy
/// shares claude's heading, codex has its own. The rule is as wide as the
/// widest captured row, so only the tool decides.
#[test]
fn trustwrap_only_claude_joins_a_wrapped_folder() {
    let ruled = |captured: &str| {
        let width = captured.lines().map(|row| row.chars().count()).max();
        let width = width.expect("setup: rows").max(80);
        let head = format!("{ROOT}/{}", "a".repeat(width - ROOT.len() - 3));
        (
            "\u{2500}".repeat(width),
            format!(" {head}\n tail"),
            format!("{head}tail"),
        )
    };
    for (tool, captured, drawn) in [
        (
            "agy",
            include_str!("../fixtures/agy-composer/agy-trust-modal-frame.txt"),
            "/tmp/agy-trust-probe",
        ),
        (
            "codex",
            include_str!("../fixtures/codex-trust/codex-trust-modal-39x23.txt"),
            "  /tmp/codex-trust-probe",
        ),
    ] {
        let one = human_prompt_class(captured, tool).expect("setup: the measured modal");
        assert!(
            one.trust.is_some(),
            "setup: {tool} as measured is a sighting"
        );
        let heading = captured
            .lines()
            .find(|row| matches!(row.trim(), "Accessing workspace:" | "Folder access"))
            .expect("setup: the heading");
        let (rule, rows, _) = ruled(captured);
        let wrapped = captured
            .replace(heading, &format!("{rule}\n{heading}"))
            .replace(drawn, &rows);
        assert!(wrapped.contains(&rows), "setup: {tool} wrapped");
        let prompt = human_prompt_class(&wrapped, tool).expect("the modal is still named");
        assert_eq!(prompt.trust, None, "{tool}: never a sighting");
    }
    // The same rows under claude's own block are its measured wrap.
    let claude = frame!("trust-modal-2.1.332-80x24");
    let (rule, rows, folder) = ruled(claude);
    let wrapped = claude
        .replacen(&"\u{2500}".repeat(80), &rule, 1)
        .replace(&format!(" {ROOT}/s"), &rows);
    assert!(wrapped.contains(&rows), "setup: claude wrapped");
    let prompt = human_prompt_class(&wrapped, "claude").expect("the modal is named");
    assert_eq!(
        prompt.trust.map(|sighting| sighting.folder),
        Some(folder),
        "control: claude joins them"
    );
}

// claude 2.1.337, the home folder's hooks block in a narrow pane. Real frames
// captured 2026-12-06 in private probes (`tests/fixtures/claude-trust/README.md`):
// the block wraps to 27 rows at 34 to 36 columns and 26 at 37 and 38, taller
// than the 25 rows the settings block was measured at (39 columns).

const HOME_HOOKS_FOLDER: &str = "/private/tmp/u/ck";

/// The measured block at each width, and its rows from rule to hint.
fn home_hooks_frames() -> [(usize, usize, &'static str); 6] {
    [
        (34, 27, frame!("home-trust-hooks-2.1.337-34x30")),
        (35, 27, frame!("home-trust-hooks-2.1.337-35x30")),
        (36, 27, frame!("home-trust-hooks-2.1.337-36x30")),
        (37, 26, frame!("home-trust-hooks-2.1.337-37x30")),
        (38, 26, frame!("home-trust-hooks-2.1.337-38x30")),
        (39, 25, frame!("home-trust-hooks-2.1.337-39x30")),
    ]
}

#[test]
fn trusthome_a_narrow_home_hooks_block_is_a_sighting_at_its_measured_height() {
    for (width, rows, frame) in home_hooks_frames() {
        let rule = frame
            .lines()
            .position(|row| row.starts_with('\u{2500}'))
            .expect("setup: the rule");
        let hint = frame
            .lines()
            .position(|row| row.contains("Enter to confirm"))
            .expect("setup: the hint");
        assert_eq!(
            hint - rule + 1,
            rows,
            "setup: {width} columns draw {rows} rows"
        );
        assert_eq!(
            frame.lines().nth(rule).map(|row| row.chars().count()),
            Some(width),
            "setup: the rule is the frame width"
        );
        let label = format!("{width} columns");
        let prompt = named(&label, frame);
        assert_eq!(prompt.differs, None, "{label}");
        let trust = prompt
            .trust
            .unwrap_or_else(|| panic!("{label}: the measured block is a sighting"));
        assert_eq!(trust.folder, HOME_HOOKS_FOLDER, "{label}");
        assert_eq!(trust.variant, TrustVariant::HomeSettings, "{label}");
        assert_eq!(trust.toward_yes, Some(Key::Down), "{label}");
    }
}

/// The allowance is the measured height and no more: the same words wrapped
/// onto one more row are named, at every width.
#[test]
fn trusthome_one_row_more_than_the_measured_height_is_named() {
    for (width, _, frame) in home_hooks_frames() {
        let row = frame
            .lines()
            .find(|row| row.starts_with(" Claude Code'll"))
            .expect("setup: the access paragraph");
        let (head, last) = row.rsplit_once(' ').expect("setup: a row of words");
        let taller = frame.replacen(&format!("{row}\n"), &format!("{head}\n {last}\n"), 1);
        assert_ne!(taller, frame, "setup: {width}");
        refused(
            &format!("{width} columns, one row more"),
            &taller,
            "the compact block is taller than the measured ones",
        );
    }
}

/// The read after the arrow: the same block with Yes selected is a sighting
/// that needs no further arrow (Enter is still owed), with the folder, variant
/// and warning text of the one before, as `autotrust::Proof::covers` requires.
#[test]
fn trusthome_a_narrow_block_with_yes_selected_needs_no_arrow() {
    for (width, before, after) in [
        (
            34,
            frame!("home-trust-hooks-2.1.337-34x30"),
            frame!("home-trust-hooks-yes-2.1.337-34x30"),
        ),
        (
            38,
            frame!("home-trust-hooks-2.1.337-38x30"),
            frame!("home-trust-hooks-yes-2.1.337-38x30"),
        ),
    ] {
        let label = format!("{width} columns");
        let (down, yes) = (named(&label, before), named(&label, after));
        let (down, yes) = (
            down.trust.expect("the block before the arrow"),
            yes.trust.expect("the block after the arrow"),
        );
        assert_eq!(yes.toward_yes, None, "{label}: Yes is selected");
        assert!(!down.block.is_empty(), "{label}: the warning text is read");
        assert_eq!(
            (&yes.folder, yes.variant, &yes.block),
            (&down.folder, down.variant, &down.block),
            "{label}"
        );
    }
}
