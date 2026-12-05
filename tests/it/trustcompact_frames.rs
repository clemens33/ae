//! Claude 2.1.332's folder-trust block as it really draws it when the spaced
//! block does not fit the pane's height: controlled captures at several sizes
//! (`tests/fixtures/trustcompact/CAPTURES.md`), and the differences from them
//! that stay human-only. The frozen half is `trustcompact_spec`.

use ae::tmux::Key;
use ae::watchdog::{DialogKind, HumanPrompt, TrustSighting, TrustVariant, human_prompt_class};

macro_rules! frame {
    ($name:literal) => {
        include_str!(concat!(
            "../fixtures/trustcompact/claude-2.1.332-",
            $name,
            ".history.txt"
        ))
    };
}

const PLAIN: &str = frame!("plain-39x20");
const PLAIN_60: &str = frame!("plain-60x15");
const HOME: &str = frame!("home-39x23");
const HOME_50: &str = frame!("home-50x15");
const HOOKS: &str = frame!("homehooks-39x23");
const HOOKS_YES: &str = frame!("homehooks-39x23-yes");
const HOOKS_80: &str = frame!("homehooks-80x15");
const HOOKS_120: &str = frame!("homehooks-120x15");
const HOOKS_SPACED: &str = frame!("homehooks-39x40");
const SETTINGS: &str = frame!("settings-39x23");
const SETTINGS_80: &str = frame!("settings-80x15");
const SETTINGS_SPACED: &str = frame!("settings-80x24");

/// A project folder with permissions and hooks, spaced, as 2.1.330 drew it.
const BOTH_SPACED: &str = include_str!("../fixtures/dialogseat/claude-2.1.330-hooks-80x50.txt");

const PROJECT_DIR: &str = "/tmp/claude-trust-probe";
const HOME_DIR: &str = "/tmp/claude-home-trust-probe";
const HOOKS_BLOCK: &str = "⚠ This folder configures hooks that can run commands without asking, declared in .claude/settings.json\nTrusting this folder loads .claude/settings.json (runs commands).";
const PERM_BLOCK: &str = "⚠ This folder pre-approves 1 tool permission in .claude/settings.json: Bash(ls:*) These will apply without asking. Only proceed if you trust this configuration.\nTrusting this folder loads .claude/settings.json.";

fn read(label: &str, frame: &str) -> HumanPrompt {
    human_prompt_class(frame, "claude").unwrap_or_else(|| panic!("{label}: named"))
}

fn sighting(label: &str, frame: &str) -> TrustSighting {
    let prompt = read(label, frame);
    assert_eq!(prompt.differs, None, "{label}");
    prompt
        .trust
        .unwrap_or_else(|| panic!("{label}: answerable"))
}

/// The reason of a frame that is named and gets no sighting.
fn refused(label: &str, frame: &str) -> String {
    let prompt = read(label, frame);
    assert_eq!(prompt.kind, DialogKind::FolderTrust, "{label}");
    assert_eq!(prompt.trust, None, "{label}: no sighting, no key");
    prompt
        .differs
        .unwrap_or_else(|| panic!("{label}: named with a reason"))
}

fn changed(frame: &str, from: &str, to: &str) -> String {
    assert!(frame.contains(from), "the mutation must apply: {from}");
    frame.replacen(from, to, 1)
}

/// The frame with every blank row of its block dropped but the last two.
fn compacted(frame: &str) -> String {
    let rows: Vec<&str> = frame.trim_end().lines().collect();
    let heading = rows
        .iter()
        .position(|row| row.trim() == "Accessing workspace:")
        .unwrap_or_else(|| panic!("a heading"));
    let blank: Vec<usize> = (heading..rows.len())
        .filter(|&at| rows[at].trim().is_empty())
        .collect();
    let keep = &blank[blank.len() - 2..];
    rows.iter()
        .enumerate()
        .filter(|(at, row)| *at < heading || !row.trim().is_empty() || keep.contains(at))
        .map(|(_, row)| *row)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every real frame reads its measured block, whatever the size and layout.
#[test]
fn a_real_frame_reads_the_same_block_in_both_layouts() {
    for (label, frame, folder, variant, block) in [
        ("plain 39", PLAIN, PROJECT_DIR, TrustVariant::Plain, ""),
        ("plain 60", PLAIN_60, PROJECT_DIR, TrustVariant::Plain, ""),
        ("home 39", HOME, HOME_DIR, TrustVariant::Home, ""),
        ("home 50", HOME_50, HOME_DIR, TrustVariant::Home, ""),
        (
            "hooks 39",
            HOOKS,
            HOME_DIR,
            TrustVariant::HomeSettings,
            HOOKS_BLOCK,
        ),
        (
            "hooks 80",
            HOOKS_80,
            HOME_DIR,
            TrustVariant::HomeSettings,
            HOOKS_BLOCK,
        ),
        (
            "hooks 120",
            HOOKS_120,
            HOME_DIR,
            TrustVariant::HomeSettings,
            HOOKS_BLOCK,
        ),
        (
            "hooks spaced",
            HOOKS_SPACED,
            HOME_DIR,
            TrustVariant::HomeSettings,
            HOOKS_BLOCK,
        ),
        (
            "settings 39",
            SETTINGS,
            PROJECT_DIR,
            TrustVariant::Settings,
            PERM_BLOCK,
        ),
        (
            "settings 80",
            SETTINGS_80,
            PROJECT_DIR,
            TrustVariant::Settings,
            PERM_BLOCK,
        ),
        (
            "settings spaced",
            SETTINGS_SPACED,
            PROJECT_DIR,
            TrustVariant::Settings,
            PERM_BLOCK,
        ),
    ] {
        assert_eq!(
            sighting(label, frame),
            TrustSighting {
                folder: folder.to_owned(),
                wrapped: None,
                toward_yes: Some(Key::Down),
                variant,
                block: block.to_owned(),
            },
            "{label}"
        );
    }
    assert_eq!(sighting("yes", HOOKS_YES).toward_yes, None);
    assert_eq!(
        TrustSighting {
            toward_yes: Some(Key::Down),
            ..sighting("yes", HOOKS_YES)
        },
        sighting("no", HOOKS)
    );
}

/// A block of permissions and hooks together, its blank rows dropped, reads
/// like the spaced frame.
#[test]
fn a_compact_block_of_both_warnings_reads_like_the_spaced_one() {
    let compact = compacted(BOTH_SPACED);
    assert_ne!(compact, BOTH_SPACED);
    assert_eq!(
        sighting("compact", &compact),
        sighting("spaced", BOTH_SPACED)
    );
}

/// Only the whole compact form counts: one blank row more, anywhere in the
/// block, or one blank row less, is drawn by no capture.
#[test]
fn a_block_with_only_some_paragraphs_separated_is_human_only() {
    for (label, frame) in [
        ("plain", PLAIN),
        ("home", HOME),
        ("hooks", HOOKS),
        ("settings", SETTINGS),
    ] {
        let rows: Vec<&str> = frame.trim_end().lines().collect();
        let heading = rows
            .iter()
            .position(|row| row.trim() == "Accessing workspace:")
            .unwrap_or_else(|| panic!("a heading"));
        for at in heading + 1..rows.len() {
            let mut split = rows.clone();
            split.insert(at, "");
            let prompt = human_prompt_class(&split.join("\n"), "claude");
            assert_eq!(
                prompt.and_then(|prompt| prompt.trust),
                None,
                "{label}: a blank row before row {at}"
            );
        }
        for at in (heading + 1..rows.len()).filter(|&at| rows[at].trim().is_empty()) {
            let mut glued = rows.clone();
            glued.remove(at);
            let prompt = human_prompt_class(&glued.join("\n"), "claude");
            assert_eq!(
                prompt.and_then(|prompt| prompt.trust),
                None,
                "{label}: without the blank row {at}"
            );
        }
    }
    let why = refused(
        "a blank row under the heading",
        &changed(PLAIN, "workspace:\n", "workspace:\n\n"),
    );
    assert!(why.contains("neither the spaced layout nor"), "{why}");
    let why = refused(
        "a blank row under the folder",
        &changed(SETTINGS_80, "probe\n", "probe\n\n"),
    );
    assert!(why.contains("neither the spaced layout nor"), "{why}");
    let why = refused(
        "two blank rows before the options",
        &changed(SETTINGS_80, "guide\n", "guide\n\n"),
    );
    assert!(why.contains("neither the spaced layout nor"), "{why}");
}

/// The words of a block whose paragraphs do not start on their own rows equal
/// the measured ones, and no capture draws them: no key.
#[test]
fn a_joined_equal_block_with_misaligned_rows_is_human_only() {
    for (label, frame, from, to) in [
        (
            "plain: the access text runs on",
            PLAIN_60,
            "this folder first.\n Claude Code'll",
            "this folder first. Claude Code'll\n",
        ),
        (
            "home: the guide runs on",
            HOME,
            "session only.\n Security guide",
            "session only. Security guide",
        ),
        (
            "hooks: the source row runs on",
            HOOKS_120,
            ".claude/settings.json\n Trusting",
            ".claude/settings.json Trusting\n",
        ),
        (
            "settings: the list runs on",
            SETTINGS,
            "settings.json:\n   Bash(ls:*)\n",
            "settings.json:\n Bash(ls:*) These\n",
        ),
    ] {
        let mut frame = changed(frame, from, to);
        if label.starts_with("settings") {
            frame = changed(
                &frame,
                " These will apply without asking. Only",
                " will apply without asking. Only",
            );
        }
        refused(label, &frame);
    }
    let why = refused(
        "plain, the guide on the access row",
        &changed(
            PLAIN,
            "files here.\n Security guide",
            "files here. Security guide",
        ),
    );
    assert!(why.contains("do not start on their own rows"), "{why}");
    let why = refused(
        "settings, the notice on the list row",
        &changed(
            &changed(SETTINGS, "Bash(ls:*)\n", "Bash(ls:*) These\n"),
            " These will apply",
            " will apply",
        ),
    );
    assert!(
        why.contains("warnings do not start on their own rows"),
        "{why}"
    );
    let both = compacted(BOTH_SPACED);
    let at = both
        .find(" ⚠ This folder configures")
        .unwrap_or_else(|| panic!("a hooks row"));
    let run_on = format!("{} {}", both[..at].trim_end(), both[at..].trim_start());
    let prompt = human_prompt_class(&run_on, "claude");
    assert_eq!(prompt.and_then(|prompt| prompt.trust), None, "hooks run on");
}

/// Blanks and digits around the measured words of a compact settings block
/// are text, not layout.
#[test]
fn changed_separators_in_a_compact_settings_block_are_human_only() {
    for (label, from, to) in [
        (
            "two spaces before the file",
            "permission in",
            "permission  in",
        ),
        ("a padded list", "   Bash(ls:*)", "   Bash(ls:*)  ,"),
        (
            "a no-break space at a row's head",
            " These will",
            "\u{a0}These will",
        ),
        (
            "a no-break space at a row's end",
            "configuration.",
            "configuration.\u{a0}",
        ),
        ("a tab before the list", "   Bash", "\tBash"),
        (
            "a no-break space before the list",
            "   Bash",
            "   \u{a0}Bash",
        ),
        ("a no-break space after the list", "(ls:*)", "(ls:*)\u{a0}"),
        ("an em space after the list", "(ls:*)", "(ls:*)\u{2003}"),
        (
            "a signed count",
            "pre-approves 1 tool",
            "pre-approves +1 tool",
        ),
        (
            "a zero-led count",
            "pre-approves 1 tool",
            "pre-approves 01 tool",
        ),
        ("two spaces after the glyph", "❯ No, exit", "❯  No, exit"),
        ("no space after the glyph", "❯ No, exit", "❯No, exit"),
        ("two spaces in the hint", "confirm · Esc", "confirm  · Esc"),
        ("two spaces at the hint's dot", "· Esc to", "·  Esc to"),
        (
            "two spaces in the source row",
            "folder loads",
            "folder  loads",
        ),
        (
            "a no-break space in the folder row",
            "trust-probe",
            "trust-probe\u{a0}",
        ),
        ("a no-break blank row", "guide\n\n", "guide\n\u{a0}\n"),
    ] {
        for frame in [SETTINGS, SETTINGS_80] {
            let frame = changed(frame, from, to);
            let prompt = human_prompt_class(&frame, "claude");
            assert_eq!(prompt.and_then(|prompt| prompt.trust), None, "{label}");
        }
    }
    for (label, from, to) in [
        ("plain glyph", "❯ No, exit", "❯  No, exit"),
        ("plain no-break row end", "guide", "guide\u{a0}"),
        ("plain no-break folder", "trust-probe", "trust-probe\u{a0}"),
    ] {
        refused(label, &changed(PLAIN, from, to));
    }
}

/// The compact settings block is answered only as tall as the captures show
/// it, and with a folder cut over rows only where claude cuts one. The 52-row
/// window still names it.
#[test]
fn a_compact_settings_block_is_answered_up_to_25_rows_with_no_other_folder_cut() {
    let folder = " /tmp/claude-trust-probe\n";
    let wrapped = changed(SETTINGS, folder, " /tmp/claude-trust-pro\n be\n");
    refused("39 columns, two folder rows", &wrapped);

    // A 25-cell first row under a 40-column rule, which claude does not cut, in
    // a compact block of 20 rows: the settings row alone, a measured combination.
    let warning = SETTINGS.find(" ⚠").unwrap_or_else(|| panic!("a warning"));
    let source = SETTINGS
        .find(" Trusting")
        .unwrap_or_else(|| panic!("a source row"));
    let source_only = format!("{}{}", &SETTINGS[..warning], &SETTINGS[source..])
        .replace(&"─".repeat(39), &"─".repeat(40));
    assert_eq!(
        sighting("the source row alone", &source_only).block,
        "Trusting this folder loads .claude/settings.json."
    );
    let wrapped = changed(&source_only, folder, " /tmp/ae-dialog-probe/proj\n ect\n");
    assert_eq!(wrapped.trim().lines().count(), 20);
    let why = refused("a short first folder row", &wrapped);
    assert!(why.contains("not one wrapped path"), "{why}");

    // 25 rows as captured; one more wrapped row keeps every word.
    let taller = changed(
        SETTINGS,
        " Claude Code'll be able to read, edit,\n",
        " Claude Code'll be able\n to read, edit,\n",
    );
    let why = refused("26 rows", &taller);
    assert!(why.contains("taller than the measured ones"), "{why}");
    let shorter = changed(
        &taller,
        " These will apply without asking. Only\n proceed if you trust this\n configuration.\n",
        " These will apply without asking. Only\n proceed if you trust this configuration.\n",
    );
    // That row is one cell wider than the 39-column rule.
    let shorter = shorter.replace(&"─".repeat(39), &"─".repeat(41));
    sighting("25 rows again", &shorter);
}

/// The guide row is text of the block too: a reworded one is human-only in
/// every compact body, and its own row still has to be there.
#[test]
fn a_reworded_guide_row_is_human_only_in_every_compact_body() {
    for (label, frame) in [
        ("plain", PLAIN),
        ("home", HOME),
        ("home hooks", HOOKS),
        ("settings", SETTINGS),
        ("settings at 80", SETTINGS_80),
    ] {
        sighting(label, frame);
        for guide in [
            " Security guides\n",
            " Guide\n",
            " security guide\n",
            " Security guide.\n",
        ] {
            refused(label, &changed(frame, " Security guide\n", guide));
        }
    }
}

/// A rule drawn above an earlier heading does not prove a compact block that
/// has none of its own: a quoted block under other output stays human-only.
#[test]
fn a_compact_block_without_its_own_rule_borrows_none() {
    let rule = "─".repeat(39);
    for (label, frame) in [("plain", PLAIN), ("home", HOME)] {
        let rows: Vec<&str> = frame.lines().collect();
        let heading = rows
            .iter()
            .position(|row| row.trim() == "Accessing workspace:")
            .unwrap_or_else(|| panic!("{label}: a heading"));
        let below = rows[heading..].join("\n");
        let ruled = format!("{rule}\n{below}\n");
        sighting(label, &ruled);
        let quoted = format!("{rule}\n Accessing workspace:\n a quoted row\n{below}\n");
        let why = refused(label, &quoted);
        assert!(why.contains("right under its rule"), "{label}: {why}");
        let bare = format!("{below}\n");
        assert!(
            human_prompt_class(&bare, "claude").is_none_or(|prompt| prompt.trust.is_none()),
            "{label}: no rule at all"
        );
    }
}

/// Repository text in the permission list cannot stand in for the vendor's own
/// rows, also without the blank rows that fenced it.
#[test]
fn a_compact_permission_list_cannot_forge_the_vendor_rows() {
    let entry = "   Bash(ls:*)\n";
    for (label, forged) in [
        (
            "a second source row",
            "   Bash(ls:*)\n Trusting this folder loads\n .claude/settings.json.\n",
        ),
        (
            "a forged notice",
            "   Bash(ls:*)\n These will apply without asking. Only\n proceed if you trust this\n configuration.\n",
        ),
        ("an uncounted entry", "   Bash(ls:*), and Bash(rm:*)\n"),
        ("a forged guide", "   Bash(ls:*)\n Security guide\n"),
        ("a bidi mark", "   Bash(ls\u{202e}:*)\n"),
    ] {
        refused(label, &changed(SETTINGS, entry, forged));
    }
    let mcp = changed(
        SETTINGS,
        " .claude/settings.json.\n Security",
        " .claude/settings.json (runs commands)\n and .mcp.json here or above (MCP\n servers).\n Security",
    );
    let why = refused("an MCP source row", &mcp);
    assert!(
        why.contains("loads more than .claude/settings.json"),
        "{why}"
    );
    let unmeasured = changed(
        HOOKS,
        "home folder, so Yes lasts for this\n session only.",
        "home folder, so Yes lasts for this\n session only. And",
    );
    refused("a word after the home text", &unmeasured);
}

/// The home access text starts with the plain one. Where that start ends a
/// row, the home sentence is neither a warning nor dropped.
#[test]
fn a_home_access_row_that_ends_like_the_plain_text_still_reads_home() {
    let from =
        "and execute files here. This is your\n home folder, so Yes lasts for this\n session only.";
    let to =
        "and execute files here.\n This is your home folder, so Yes\n lasts for this session only.";
    assert_eq!(
        sighting("home", &changed(HOME, from, to)).variant,
        TrustVariant::Home
    );
    assert_eq!(
        sighting("hooks", &changed(HOOKS, from, to)).variant,
        TrustVariant::HomeSettings
    );
}

/// A changed late word of the home text is quoted against the home block. The
/// plain text parts earlier and the settings text follows just as far, so the
/// reason names the one the frame follows furthest, the first of equals.
#[test]
fn a_reworded_home_text_is_quoted_against_the_home_block() {
    let frame = changed(HOME, "session only.", "session once.");
    let why = refused("home reworded", &frame);
    let quoted = "reads \"… lasts for this session once. Security guide\", \
                  not \"… lasts for this session only. Security guide\"";
    assert!(why.contains(quoted), "{why}");
}

/// The refusal quotes around the first differing scalar, shows an invisible or
/// look-alike one escaped, and never loses a window to the outer clip.
#[test]
fn the_refusal_window_shows_the_first_differing_scalar_of_both_texts() {
    for (label, to, drawn, want) in [
        (
            "a no-break space",
            "review\u{a0}what's",
            "review\\u{a0}what",
            "review what",
        ),
        (
            "a curly apostrophe",
            "review what\u{2019}s",
            "what\\u{2019}s",
            "what's",
        ),
        (
            "a homoglyph",
            "r\u{0435}view what's",
            "r\\u{435}view",
            "review",
        ),
        (
            "a wide scalar",
            "review wh\u{10fffd}at's",
            "wh\\u{10fffd}at",
            "what's",
        ),
    ] {
        let why = refused(label, &changed(PLAIN, "review what's", to));
        let (left, right) = why
            .split_once("\", not \"")
            .unwrap_or_else(|| panic!("{label}: {why}"));
        assert!(left.contains(drawn), "{label}: {why}");
        assert!(right.contains(want), "{label}: {why}");
        assert!(left.ends_with('…') && right.ends_with("…\""), "{why}");
    }
    // No hostile neighbour of the difference is drawn.
    let why = refused(
        "hostile neighbours",
        &changed(
            PLAIN,
            "review what's in",
            "revi\u{202e}w wh\u{200b}ts\u{61c} in",
        ),
    );
    assert!(why.contains("\\u{202e}"), "{why}");
    let quoted = why.split_once("reads").map_or("", |(_, quoted)| quoted);
    assert!(
        quoted
            .chars()
            .all(|ch| ch == ' ' || ch == '…' || ch.is_ascii_graphic()),
        "{why}"
    );
    // A spaced claude block gets the same window.
    let why = refused(
        "spaced",
        &changed(SETTINGS_SPACED, "what's in this", "whats in this"),
    );
    assert!(why.contains("whats in this folder first."), "{why}");
    assert!(why.contains("what's in this folder first."), "{why}");
}
