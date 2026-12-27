//! Frozen acceptance: claude 2.1.358 draws a folder path too long for one row
//! UNDER the question, behind a `│` gutter, cut four cells short of the frame.
//! ae reads that one path under the proof a wrapped folder already owes in the
//! older layout, and in no weaker case. Every frame is a real capture
//! (`tests/fixtures/claude-trust/README.md`); every expected folder is the one
//! the probe made.

#![allow(
    clippy::expect_used,
    reason = "fixture failures identify the missing prerequisite"
)]

use super::{
    Rig, fs, trustfix_named_without_keys, trustwrap_silent_leader_query, trustwrap_stand, write,
};
use ae::watchdog::{DialogKind, HumanPrompt, TrustVariant, human_prompt_class};

macro_rules! frame {
    ($name:literal) => {
        include_str!(concat!("../fixtures/claude-trust/", $name, ".txt"))
    };
}

const WIDE40: &str = frame!("claude-trust-longpath-2.1.358-40x30");
const WIDE80: &str = frame!("claude-trust-longpath-2.1.358-80x30");

/// The first of the three folder rows of [`WIDE40`], and the other two.
const ROW1: &str = " │ /private/tmp/claude-trust-probe/long\n";
const ROW2: &str = " │ /abcdefghijklmnopqrstuvwxyz012345678\n";
const ROW3: &str = " │ 9ABCDEFGHIJKLMNOPQRSTUVWXYZ\n";

const PROBE: &str = "/private/tmp/claude-trust-probe";
const ALNUM: &str = "abcdefghijklmnopqrstuvwxyz0123456789";

/// The probe folder `<PROBE>/<under>` of `cells` cells, filled with the
/// alphabet and digits over again.
fn filled(under: &str, cells: usize) -> String {
    let head = format!("{PROBE}/{under}/");
    let tail = cells - head.len();
    format!(
        "{head}{}",
        ALNUM.chars().cycle().take(tail).collect::<String>()
    )
}

fn long(under: &str) -> String {
    format!("{PROBE}/{under}/{ALNUM}ABCDEFGHIJKLMNOPQRSTUVWXYZ")
}

fn read(frame: &str) -> Option<HumanPrompt> {
    human_prompt_class(frame, "claude")
}

/// `frame` with its one `from` replaced, so a control never tests an unchanged frame.
fn swap(frame: &str, from: &str, to: &str) -> String {
    assert_eq!(frame.matches(from).count(), 1, "setup: one {from:?}");
    frame.replacen(from, to, 1)
}

/// The prompt is named as the folder-trust question and authorizes nothing.
fn named_only(case: &str, frame: &str) {
    let prompt = read(frame).unwrap_or_else(|| panic!("{case}: still named for the human"));
    assert_eq!(prompt.kind, DialogKind::FolderTrust, "{case}");
    assert_eq!(prompt.question, "Trust this folder?", "{case}");
    assert_eq!(prompt.trust, None, "{case}: never answered");
}

/// A real wrapped frame: its case, the frame, the folder the probe made, its
/// variant and whether trust-yes still needs an arrow.
type Wrapped = (&'static str, &'static str, String, TrustVariant, bool);

fn wrapped_frames() -> Vec<Wrapped> {
    use TrustVariant::{Home, Plain};
    vec![
        (
            "39",
            frame!("claude-trust-longpath-2.1.358-39x30"),
            long("long"),
            Plain,
            true,
        ),
        ("40", WIDE40, long("long"), Plain, true),
        (
            "60",
            frame!("claude-trust-longpath-2.1.358-60x30"),
            long("long"),
            Plain,
            true,
        ),
        ("80", WIDE80, long("long"), Plain, true),
        (
            "yes",
            frame!("claude-trust-longpath-yes-2.1.358-40x30"),
            long("long"),
            Plain,
            false,
        ),
        (
            "five rows",
            frame!("claude-trust-longpath-fiverows-2.1.358-40x30"),
            filled("five", 170),
            Plain,
            true,
        ),
        (
            "two full rows",
            frame!("claude-trust-fullrows-2.1.358-40x30"),
            filled("n", 72),
            Plain,
            true,
        ),
        (
            "one cell over",
            frame!("claude-trust-onecellover-2.1.358-40x30"),
            format!("{PROBE}/n/abc"),
            Plain,
            true,
        ),
        (
            "project settings",
            frame!("claude-trust-longpath-settings-2.1.358-40x40"),
            long("long-settings"),
            Plain,
            true,
        ),
        (
            "home 40",
            frame!("claude-home-trust-longpath-2.1.358-40x30"),
            long("long-home"),
            Home,
            true,
        ),
        (
            "home 60",
            frame!("claude-home-trust-longpath-2.1.358-60x30"),
            long("long-home"),
            Home,
            true,
        ),
        // The space of `n/AB tail` sat at the cut and claude dropped it: the
        // rows are those of `n/ABtail`, so only where claude stands can tell.
        (
            "space at the cut",
            frame!("claude-trust-wordbreak-fullrow-2.1.358-40x30"),
            format!("{PROBE}/n/ABtail"),
            Plain,
            true,
        ),
    ]
}

#[test]
fn trustbelow_each_measured_wrap_is_one_folder_named_as_wrapped() {
    for (case, frame, folder, variant, arrow) in wrapped_frames() {
        let prompt = read(frame).unwrap_or_else(|| panic!("{case}: a drawn prompt"));
        assert_eq!(prompt.kind, DialogKind::FolderTrust, "{case}");
        assert_eq!(prompt.question, "Trust this folder?", "{case}");
        assert_eq!(prompt.differs, None, "{case}");
        let sighting = prompt
            .trust
            .unwrap_or_else(|| panic!("{case}: the wrapped block is read"));
        assert_eq!(sighting.folder, folder, "{case}");
        assert_eq!(sighting.variant, variant, "{case}");
        assert_eq!(sighting.toward_yes.is_some(), arrow, "{case}");
        assert_eq!(sighting.block, "", "{case}");
        let why = sighting
            .wrapped
            .unwrap_or_else(|| panic!("{case}: a joined folder is named as wrapped"));
        assert!(!why.trim().is_empty(), "{case}: the reason says something");
    }
}

/// The boundary's other side: the same folder one cell shorter stands bare on
/// one row and owes no further proof.
#[test]
fn trustbelow_a_path_of_the_wrap_width_is_one_bare_row() {
    let sighting = read(frame!("claude-trust-onerow-2.1.358-40x30"))
        .and_then(|prompt| prompt.trust)
        .expect("the one-row block is read");
    assert_eq!(sighting.folder, format!("{PROBE}/n/ab"));
    assert_eq!(sighting.wrapped, None);
}

/// Real frames of paths with a space where claude broke the row short, kept a
/// space, or drew an empty row: none is one path.
#[test]
fn trustbelow_a_measured_word_break_is_no_wrapped_path() {
    for (case, frame) in [
        (
            "short first row",
            frame!("claude-trust-wordbreak-2.1.358-40x30"),
        ),
        (
            "two spaces",
            frame!("claude-trust-wordbreak-twospaces-2.1.358-40x30"),
        ),
        (
            "a full word",
            frame!("claude-trust-wordbreak-fullword-2.1.358-40x30"),
        ),
    ] {
        named_only(case, frame);
    }
}

#[test]
fn trustbelow_a_row_off_the_measured_wrap_authorizes_nothing() {
    let rows = format!("{ROW1}{ROW2}{ROW3}");
    let edit = |from: &str, to: &str| swap(WIDE40, from, to);
    let cases = [
        (
            "short first row",
            edit(ROW1, " │ /private/tmp/claude-trust-probe/lon\n"),
        ),
        (
            "long first row",
            edit(ROW1, " │ /private/tmp/claude-trust-probe/longg\n"),
        ),
        (
            "short middle row",
            edit(ROW2, " │ /abcdefghijklmnopqrstuvwxyz01234567\n"),
        ),
        (
            "long last row",
            edit(ROW3, " │ 9ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789\n"),
        ),
        (
            "a row without its gutter",
            edit(ROW2, " /abcdefghijklmnopqrstuvwxyz012345678\n"),
        ),
        (
            "a first row without its gutter",
            edit(ROW1, " /private/tmp/claude-trust-probe/long\n"),
        ),
        (
            "an ASCII gutter",
            edit(ROW2, " | /abcdefghijklmnopqrstuvwxyz012345678\n"),
        ),
        (
            "no space after the gutter",
            edit(ROW2, " │/abcdefghijklmnopqrstuvwxyz012345678\n"),
        ),
        (
            "a deeper gutter",
            edit(ROW2, "  │ /abcdefghijklmnopqrstuvwxyz012345678\n"),
        ),
        (
            "an outdented gutter",
            edit(ROW2, "│ /abcdefghijklmnopqrstuvwxyz012345678\n"),
        ),
        (
            "a space in a row",
            edit(ROW2, " │ /abcdefghij lmnopqrstuvwxyz012345678\n"),
        ),
        (
            "a letter past ASCII",
            edit(ROW2, " │ /abcdefghijklmnopqrstuvwxyz01234567é\n"),
        ),
        (
            "a relative path",
            edit(ROW1, " │ private/tmp/claude-trust-probe/long/\n"),
        ),
        ("one gutter row alone", edit(&rows, ROW1)),
        (
            "a short path alone behind the gutter",
            edit(&rows, " │ /tmp/probe\n"),
        ),
        ("an empty gutter row", edit(ROW2, &format!(" │\n{ROW2}"))),
        ("a blank row between", edit(ROW2, &format!("\n{ROW2}"))),
        (
            "a second block",
            edit(ROW3, &format!("{ROW3}\n{ROW1}{ROW3}")),
        ),
        (
            "a block below the warning",
            edit(" Learn more\n", &format!(" Learn more\n\n{ROW1}{ROW3}")),
        ),
        (
            "no blank row under the path",
            edit(&format!("{ROW3}\n"), ROW3),
        ),
        (
            "an unmeasured row above the path",
            edit(ROW1, &format!(" Run all scripts?\n\n{ROW1}")),
        ),
        (
            "an unmeasured row under the path",
            edit(ROW3, &format!("{ROW3}\n Run all scripts?\n")),
        ),
    ];
    for (case, frame) in cases {
        named_only(case, &frame);
    }
}

/// The home block answers only with both sentences whole, each from its own
/// row: the 40 column capture with its wrapped warning changed, or begun on the
/// row that ends the home sentence, stays the human's.
#[test]
fn trustbelow_a_changed_home_warning_authorizes_nothing() {
    let home = frame!("claude-home-trust-longpath-2.1.358-40x30");
    let edit = |from: &str, to: &str| swap(home, from, to);
    let same_row = edit(
        " for this session only.\n Files here can run code without\n",
        " for this session only. Files here\n can run code without\n",
    );
    assert!(
        same_row.split_whitespace().eq(home.split_whitespace()),
        "setup: only the row break moved"
    );
    for (case, frame) in [
        ("another word", edit(" asking.\n", " warning.\n")),
        ("no last row", edit(" Learn more\n", "")),
        (
            "an extra row",
            edit(" Learn more\n", " Learn more\n about hooks.\n"),
        ),
        ("the warning on the home sentence's last row", same_row),
    ] {
        named_only(case, &frame);
    }
}

/// The wrap width is the rule's: without the rule, or under a rule of another
/// width or glyph, the same rows are no measured wrap.
#[test]
fn trustbelow_the_wrap_width_is_read_from_the_blocks_own_rule() {
    let rule = "─".repeat(40);
    for (case, to) in [
        ("no rule", String::new()),
        ("a narrower rule", "─".repeat(39)),
        ("a wider rule", "─".repeat(41)),
        ("a mixed rule", format!("▔{}", "─".repeat(39))),
    ] {
        named_only(case, &swap(WIDE40, &rule, &to));
    }
}

/// Pane text is hostile: any cut of the frame and any stub of a folder row is
/// read without a panic, and a cut that keeps the whole block names the whole
/// folder.
#[test]
fn trustbelow_no_cut_or_stub_of_the_block_panics_or_names_another_folder() {
    let rows: Vec<&str> = WIDE40.trim_end().lines().collect();
    for from in 0..rows.len() {
        for to in from..=rows.len() {
            if let Some(sighting) = read(&rows[from..to].join("\n")).and_then(|p| p.trust) {
                assert_eq!(sighting.folder, long("long"), "rows {from}..{to}");
            }
        }
    }
    let stubs = ["│", " │", " │ ", " │  ", "│ /", " │ /", " │ é", "─", " ❯"];
    for folder_row in [ROW1, ROW2, ROW3] {
        for stub in stubs {
            let _ = read(&swap(WIDE40, folder_row, &format!("{stub}\n")));
        }
        for (at, _) in folder_row.char_indices() {
            let _ = read(&swap(
                WIDE40,
                folder_row,
                &format!("{}\n", &folder_row[..at]),
            ));
        }
    }
}

/// The cells of a folder row at 80 columns in this layout.
const CUT: usize = 76;

/// [`WIDE80`] with its folder rows replaced by `folder`, cut as measured.
fn dialog(folder: &str) -> String {
    assert!(folder.is_ascii(), "setup: an ASCII folder: {folder}");
    let cut: Vec<String> = folder
        .as_bytes()
        .chunks(CUT)
        .map(|row| format!(" │ {}", String::from_utf8_lossy(row)))
        .collect();
    assert!(cut.len() > 1, "setup: the folder wraps: {folder}");
    let drawn = " │ /private/tmp/claude-trust-probe/long/abcdefghijklmnopqrstuvwxyz0123456789ABC\n \
                 │ DEFGHIJKLMNOPQRSTUVWXYZ";
    swap(WIDE80.trim_end(), drawn, &cut.join("\n"))
}

/// The reason `frame`'s joined folder is named with when it is not proven: the
/// notice must carry these words.
fn refusal(frame: &str) -> String {
    let why = read(frame)
        .and_then(|prompt| prompt.trust)
        .and_then(|sighting| sighting.wrapped)
        .expect("the wrapped block is read, and named as wrapped");
    assert!(!why.trim().is_empty(), "the reason says something");
    why
}

/// A rig whose seat records a folder that wraps, with a wrap point inside its
/// last component: the folder, and the same name with a space at that point,
/// which claude draws as the very same rows.
fn wrapping_rig(tag: &str) -> (Rig, String, String) {
    let rig = Rig::new(tag, "claude", "normal");
    let root = fs::canonicalize(&rig.root).unwrap_or_else(|why| panic!("setup: root: {why}"));
    let root = root.to_str().expect("setup: UTF-8 root");
    assert!(!root.contains(' '), "setup: a root without spaces: {root}");
    let point = ((root.len() + 1) / CUT + 1) * CUT;
    let folder = format!("{root}/{}", "n".repeat(point + 20 - root.len() - 1));
    let lookalike = format!("{} {}", &folder[..point], &folder[point..]);
    for made in [&folder, &lookalike] {
        fs::create_dir(made).unwrap_or_else(|why| panic!("setup: {made}: {why}"));
    }
    rig.replace_meta("work_dir.main", &folder);
    (rig, folder, lookalike)
}

#[test]
fn trustbelow_a_wrapped_folder_claude_stands_in_is_answered_once_for_the_start() {
    let (mut rig, folder, _) = wrapping_rig("below-stands");
    let frame = dialog(&folder);
    trustwrap_stand(&rig, &folder, &frame, false);
    rig.start_stepped();
    rig.trusted(b"\x1b[B\r");
    assert_eq!(rig.count("auto-trust-reserved"), 1);
    assert_eq!(rig.count("human-prompt"), 0, "a landed answer is not named");

    // The same block on the same start is spent, also for a new watchdog.
    rig.stop();
    rig.repaint(&frame);
    rig.start_stepped();
    rig.stepper.borrow_mut().as_mut().expect("stepper").steps(2);
    assert_eq!(rig.count("human-prompt"), 1, "the spent prompt is named");
    assert_eq!(rig.wire(), b"\x1b[B\r", "one answer for one start");
    assert_eq!(rig.count("auto-trust-reserved"), 1);
}

/// One drawn frame and one seat folder; only where claude stands differs.
#[test]
fn trustbelow_one_frame_and_seat_answer_only_a_claude_standing_in_the_seat_folder() {
    let (mut rig, folder, lookalike) = wrapping_rig("below-collide");
    let frame = dialog(&folder);

    trustwrap_stand(&rig, &lookalike, &frame, false);
    let why = refusal(&frame);
    trustfix_named_without_keys(&mut rig, "the look-alike start", &["folder trust", &why]);
    assert_eq!(rig.count("auto-trust-reserved"), 0, "nothing is spent");

    trustwrap_stand(&rig, &folder, &frame, false);
    rig.until("the seat folder's start answered", || {
        rig.count("auto-trust") == 1
    });
    assert_eq!(rig.wire(), b"\x1b[B\r", "one arrow and one Enter");
}

#[test]
fn trustbelow_a_wrapped_folder_claude_does_not_provably_stand_in_is_named() {
    for (tag, stand, wrapper) in [
        ("below-elsewhere", "other", ""),
        ("below-behind", "behind", ""),
        ("below-nocwd", "folder", "cwd-unknown"),
        ("below-nops", "folder", "ps-silent"),
    ] {
        let (mut rig, folder, _) = wrapping_rig(tag);
        let frame = dialog(&folder);
        let cwd = if stand == "other" {
            rig.root.join("other").display().to_string()
        } else {
            folder
        };
        trustwrap_stand(&rig, &cwd, &frame, stand == "behind");
        if wrapper == "ps-silent" {
            trustwrap_silent_leader_query(&rig);
        }
        write(rig.root.join("wrapper"), wrapper);
        let why = refusal(&frame);
        trustfix_named_without_keys(&mut rig, tag, &["folder trust", &why]);
    }
}

#[test]
fn trustbelow_claude_leaving_the_folder_between_keys_gets_no_enter() {
    let (mut rig, folder, _) = wrapping_rig("below-moves");
    trustwrap_stand(&rig, &folder, &dialog(&folder), false);
    write(rig.root.join("wrapper"), "cwd-moves");
    rig.start_stepped();
    rig.until("the stopped answer", || rig.count("auto-trust-failed") == 1);
    assert_eq!(rig.wire(), b"\x1b[B", "Down only: the Enter is never sent");
    assert_eq!(rig.count("auto-trust"), 0, "no completion");
    assert_eq!(rig.count("auto-trust-reserved"), 1, "the start is spent");
}
