//! Frozen acceptance: claude's COMPACT folder-trust layout (the 2026-11-30
//! `workflows` incident: about 39 columns, no blank row between paragraphs)
//! must be read exactly like the measured spaced layout, and a block that
//! differs by one word, by a word broken across two rows, by an extra option,
//! by a `.mcp.json` source row or by a mixed paragraph split must never
//! receive a key. The plain/home/home-hooks/yes frames are byte-equal to the
//! real 2.1.332 39-column captures; the settings frame is the real capture;
//! the old derived settings frame is the row-misaligned control. See
//! fixtures/README.md for provenance.
//!
//! This module is pure: no tmux, no process, no journal. The answer path is
//! frozen separately in the rig addendum to autotrust_spec.rs.

use ae::tmux::Key;
use ae::watchdog::{DialogKind, HumanPrompt, TrustSighting, TrustVariant, human_prompt_class};

const PLAIN_SPACED: &str = include_str!("../fixtures/claude-trust/claude-trust-modal-39x23.txt");
const HOME_SPACED: &str =
    include_str!("../fixtures/claude-trust/claude-home-trust-2.1.330-default-80x24.txt");
const HOME_HOOKS_SPACED: &str =
    include_str!("../fixtures/claude-trust/claude-home-trust-2.1.330-hooks-108x44.txt");
const SETTINGS_SPACED: &str =
    include_str!("../fixtures/dialogseat/claude-2.1.330-settings-80x24.txt");

const PLAIN_COMPACT: &str = include_str!("../fixtures/trustcompact/claude-compact-plain-39.txt");
const HOME_COMPACT: &str =
    include_str!("../fixtures/trustcompact/claude-compact-home-default-39.txt");
const HOME_HOOKS_COMPACT: &str =
    include_str!("../fixtures/trustcompact/claude-compact-home-hooks-39.txt");
const HOME_HOOKS_COMPACT_YES: &str =
    include_str!("../fixtures/trustcompact/claude-compact-home-hooks-yes-39.txt");
const SETTINGS_COMPACT: &str =
    include_str!("../fixtures/trustcompact/claude-compact-settings-permissions-39.txt");
/// The old derived settings frame: its joined text is the measured text, but
/// the permission list and the notice share rows. It must never be answered.
const SETTINGS_MISALIGNED: &str =
    include_str!("../fixtures/trustcompact/claude-compact-settings-misaligned-39.txt");
/// The measured settings-only block (loads + guide), used to build the
/// independent 40-cell (40,25) compact-folder control.
const SETTINGS_ONLY_SPACED: &str =
    include_str!("../fixtures/dialogseat/claude-2.1.330-settings-only-120x40.txt");

const PROJECT: &str = "/tmp/claude-trust-probe";
const HOME: &str = "/tmp/claude-home-trust-probe";
const HOOKS_BLOCK: &str = "⚠ This folder configures hooks that can run commands without asking, declared in .claude/settings.json\nTrusting this folder loads .claude/settings.json (runs commands).";
const PERM_BLOCK: &str = "⚠ This folder pre-approves 1 tool permission in .claude/settings.json: Bash(ls:*) These will apply without asking. Only proceed if you trust this configuration.\nTrusting this folder loads .claude/settings.json.";
/// The compact modal's rule: one fewer cell than the 39-column pane.
const RULE: &str = "───────────────────────────────────────";

fn named(frame: &str) -> HumanPrompt {
    human_prompt_class(frame, "claude")
        .unwrap_or_else(|| panic!("the measured modal must be named"))
}

fn sighting(frame: &str) -> TrustSighting {
    named(frame)
        .trust
        .unwrap_or_else(|| panic!("the measured block must be answerable"))
}

/// The two quoted spans of the `paragraph N reads "…", not "…"` arm, in the
/// order the reason prints them. A clipped want side is returned as it stands.
fn quoted(reason: &str) -> (String, String) {
    let (_, rest) = reason
        .split_once(" reads \"")
        .unwrap_or_else(|| panic!("the reads arm: {reason}"));
    let (drawn, rest) = rest
        .split_once("\", not \"")
        .unwrap_or_else(|| panic!("the not arm: {reason}"));
    let (want, _) = rest.split_once('"').unwrap_or((rest, ""));
    (drawn.to_owned(), want.to_owned())
}

/// Every measured variant, in both layouts, reads the SAME answerable block:
/// the same folder, the same arrow, the same variant and the same raw settings
/// text. This equality is what the answerer's two equal reads and its `Proof`
/// compare, so the compact answer is not a second, weaker proof.
#[test]
fn trustcompact_each_measured_variant_reads_the_same_sighting() {
    let cases = [
        (
            "plain",
            PLAIN_SPACED,
            PLAIN_COMPACT,
            PROJECT,
            TrustVariant::Plain,
            "",
        ),
        (
            "home",
            HOME_SPACED,
            HOME_COMPACT,
            HOME,
            TrustVariant::Home,
            "",
        ),
        (
            "home+hooks",
            HOME_HOOKS_SPACED,
            HOME_HOOKS_COMPACT,
            HOME,
            TrustVariant::HomeSettings,
            HOOKS_BLOCK,
        ),
        (
            "settings",
            SETTINGS_SPACED,
            SETTINGS_COMPACT,
            PROJECT,
            TrustVariant::Settings,
            PERM_BLOCK,
        ),
    ];
    for (label, spaced, compact, folder, variant, block) in cases {
        let drawn = named(spaced);
        let read = named(compact);
        assert_eq!(drawn.kind, DialogKind::FolderTrust, "{label}");
        assert_eq!(read.kind, DialogKind::FolderTrust, "{label}");
        assert_eq!(read.kind, drawn.kind, "{label}");
        assert_eq!(read.keys, drawn.keys, "{label}: the same key hint");
        assert_eq!(read.warnings, drawn.warnings, "{label}: the same warnings");
        assert_eq!(read.dismiss, drawn.dismiss, "{label}");
        assert_eq!(
            read.differs, None,
            "{label}: a measured block, not a refusal"
        );
        assert_eq!(drawn.differs, None, "{label}: the control");
        assert!(
            read.question.starts_with("Quick safety check:"),
            "{label}: {}",
            read.question
        );
        assert_eq!(
            read.trust, drawn.trust,
            "{label}: the compact sighting equals the spaced one"
        );
        let sight = read.trust.expect("answerable");
        assert_eq!(sight.folder, folder, "{label}: the drawn folder, verbatim");
        assert_eq!(
            sight.toward_yes,
            Some(Key::Down),
            "{label}: one arrow onto trust-yes"
        );
        assert_eq!(sight.variant, variant, "{label}");
        assert_eq!(sight.block, block, "{label}: the raw settings text");
    }
}

/// The frame the vendor draws after one Down: trust-yes selected, the same
/// block. The answerer's second equal pair reads this, so it must be a
/// sighting with no arrow owed.
#[test]
fn trustcompact_the_yes_selected_compact_read_proves_the_same_block() {
    let no = sighting(HOME_HOOKS_COMPACT);
    let yes = sighting(HOME_HOOKS_COMPACT_YES);
    assert_eq!(no.toward_yes, Some(Key::Down));
    assert_eq!(yes.toward_yes, None);
    assert_eq!(yes.folder, no.folder);
    assert_eq!(yes.variant, no.variant);
    assert_eq!(yes.block, no.block);
}

/// A block that differs by one word anywhere is named, never answered. The
/// change after character 100 is the incident's blind spot; the others pin
/// that the normalization is whole-text equality.
#[test]
fn trustcompact_any_changed_missing_extra_or_reordered_word_is_named() {
    let cases = [
        (
            "late change",
            HOME_HOOKS_COMPACT.replacen(
                "review what's in this folder first.",
                "review whats in this folder first.",
                1,
            ),
            HOME_HOOKS_COMPACT,
        ),
        (
            "early change",
            PLAIN_COMPACT.replacen("well-known", "wellknown", 1),
            PLAIN_COMPACT,
        ),
        (
            "missing word",
            PLAIN_COMPACT.replacen("well-known ", "", 1),
            PLAIN_COMPACT,
        ),
        (
            "extra word",
            PLAIN_COMPACT.replacen("execute files here", "execute all files here", 1),
            PLAIN_COMPACT,
        ),
        (
            "reordered words",
            PLAIN_COMPACT.replacen(
                "you created or one you trust",
                "one you trust or you created",
                1,
            ),
            PLAIN_COMPACT,
        ),
        (
            "unknown warning",
            HOME_HOOKS_COMPACT.replacen(
                "This folder configures hooks that",
                "This folder configures a linter that",
                1,
            ),
            HOME_HOOKS_COMPACT,
        ),
    ];
    for (label, frame, original) in cases {
        assert_ne!(frame.as_str(), original, "{label}: the mutation must apply");
        let prompt = human_prompt_class(&frame, "claude")
            .unwrap_or_else(|| panic!("{label}: a live prompt is still named"));
        assert_eq!(prompt.kind, DialogKind::FolderTrust, "{label}");
        assert!(prompt.trust.is_none(), "{label}: no sighting, no key");
        assert!(prompt.differs.is_some(), "{label}: named with a reason");
    }
}

/// Joining rows with one space must not hide a word the vendor drew in two
/// pieces: `Secu` + `rity` is not `Security`.
#[test]
fn trustcompact_a_word_broken_across_rows_is_not_rejoined() {
    let split = PLAIN_COMPACT.replacen(" Security guide", " Secu\n rity guide", 1);
    assert_ne!(split, PLAIN_COMPACT);
    let prompt =
        human_prompt_class(&split, "claude").unwrap_or_else(|| panic!("the shape is still named"));
    assert!(
        prompt.trust.is_none(),
        "a split word is not the measured word"
    );
}

/// Only two paragraph splits are measured: every boundary drawn (the spaced
/// frame) or no boundary drawn (the compact frame). A mixed split that joins
/// two paragraphs but not the rest is not one of them.
#[test]
fn trustcompact_a_mixed_paragraph_split_is_named_not_answered() {
    let mixed = PLAIN_COMPACT.replacen(
        "review what's in this folder first.\n Claude Code'll be able to read,",
        "review what's in this folder first.\n\n Claude Code'll be able to read,",
        1,
    );
    assert_ne!(mixed, PLAIN_COMPACT);
    let prompt = human_prompt_class(&mixed, "claude")
        .unwrap_or_else(|| panic!("the mixed frame is still named"));
    assert!(
        prompt.trust.is_none(),
        "a mixed split has no measured sighting"
    );
}

/// A third option is not the measured pair, wherever it sits.
#[test]
fn trustcompact_a_third_option_is_named_with_the_options_reason() {
    let third = PLAIN_COMPACT.replacen(
        "   Yes, I trust this folder\n",
        "   Yes, I trust this folder\n   Always allow\n",
        1,
    );
    assert_ne!(third, PLAIN_COMPACT);
    let prompt = human_prompt_class(&third, "claude")
        .unwrap_or_else(|| panic!("the third option is still named"));
    assert!(prompt.trust.is_none(), "never a sighting");
    let why = prompt.differs.unwrap_or_default();
    assert!(why.contains("the options are not exactly"), "{why}");
}

/// No selected option means no answerable choice, and the detector must not
/// invent one; a composer or a quoted transcript is not a live modal.
#[test]
fn trustcompact_unselected_composer_and_quoted_blocks_never_answer() {
    let unselected = PLAIN_COMPACT.replacen("❯ No, exit", "  No, exit", 1);
    assert_ne!(unselected, PLAIN_COMPACT);
    assert_eq!(
        human_prompt_class(&unselected, "claude"),
        None,
        "no selection, no prompt"
    );

    let composed = format!("{PLAIN_COMPACT}\n{RULE}\n❯ \n{RULE}\n  Opus\n");
    assert_eq!(
        human_prompt_class(&composed, "claude"),
        None,
        "a live composer below the block wins"
    );

    let quoted = PLAIN_COMPACT.replace(RULE, "Transcript quoted below:");
    assert_eq!(
        human_prompt_class(&quoted, "claude"),
        None,
        "a quote without the modal rule is not the modal"
    );

    let extra = format!("{PLAIN_COMPACT}  more output\n");
    let prompt =
        human_prompt_class(&extra, "claude").unwrap_or_else(|| panic!("the extra row is named"));
    assert!(
        prompt.trust.is_none(),
        "a row below the hint is not a measured block"
    );
}

/// A compact settings block whose source row names `.mcp.json` is measured
/// text that ae does NOT answer (lead ruling 2026-11-24). The compact layout
/// must reach that same refusal, not a generic paragraph difference.
#[test]
fn trustcompact_a_compact_mcp_source_row_keeps_the_measured_refusal() {
    let rows = " Trusting this folder loads\n .claude/settings.json (runs\n commands).\n";
    let mcp = " Trusting this folder loads\n .claude/settings.json (runs\n commands) and .mcp.json here or above\n (MCP servers).\n";
    let frame = HOME_HOOKS_COMPACT.replace(rows, mcp);
    assert_ne!(frame, HOME_HOOKS_COMPACT);
    let prompt = human_prompt_class(&frame, "claude")
        .unwrap_or_else(|| panic!("the compact modal must still be named"));
    assert!(prompt.trust.is_none(), "MCP loads are not answered");
    let why = prompt.differs.unwrap_or_default();
    assert!(
        why.contains("loads more than .claude/settings.json"),
        "{why}"
    );
}

/// The incident's refusal showed two identical 100-character heads because
/// the first difference sat past character 100. The reason must quote a window
/// around the FIRST differing character, of both texts, with the cut marked.
#[test]
fn trustcompact_the_refusal_quotes_the_first_difference_not_only_the_head() {
    let frame = HOME_HOOKS_COMPACT.replacen(
        "review what's in this folder first.",
        "review whats in this folder first.",
        1,
    );
    assert_ne!(frame, HOME_HOOKS_COMPACT);
    let why = human_prompt_class(&frame, "claude")
        .and_then(|prompt| prompt.differs)
        .unwrap_or_else(|| panic!("the changed word is named with a reason"));
    assert!(
        why.contains("dialog differs from the measured one (claude 2.1.332)"),
        "{why}"
    );
    let (drawn, want) = quoted(&why);
    assert!(drawn.contains("whats in this folder first."), "{why}");
    assert!(want.contains("what's in this folder first."), "{why}");
    assert_ne!(drawn, want, "the two quotes must differ at the change");
    assert!(
        drawn.starts_with('…'),
        "a window that drops the head says so: {drawn}"
    );
    assert!(
        want.starts_with('…'),
        "a window that drops the head says so: {want}"
    );
}

/// Any Some prompt must carry no sighting: the caller then sends no key. A
/// loose parser that folds whitespace, Unicode or case would return a sighting
/// and fail here.
fn not_a_sighting(label: &str, frame: &str) {
    if let Some(prompt) = human_prompt_class(frame, "claude") {
        assert!(
            prompt.trust.is_none(),
            "{label}: no sighting, no key: {prompt:?}"
        );
    }
}

/// The measured text is exact: one ASCII space joins rows, and every scalar
/// must match. `split_whitespace`, Unicode folding, quote folding and case
/// folding are all forbidden.
#[test]
fn trustcompact_exact_text_is_not_folded() {
    let cases = [
        (
            "double space",
            PLAIN_COMPACT.replacen("check: Is", "check:  Is", 1),
        ),
        (
            "no-break space",
            PLAIN_COMPACT.replacen("review what's", "review\u{a0}what's", 1),
        ),
        (
            "curly apostrophe",
            PLAIN_COMPACT.replacen("what's", "what\u{2019}s", 1),
        ),
        (
            "cyrillic homoglyph",
            PLAIN_COMPACT.replacen("a project", "a pr\u{043e}ject", 1),
        ),
        (
            "case fold",
            PLAIN_COMPACT.replacen("you created", "you CREATED", 1),
        ),
    ];
    for (label, frame) in cases {
        assert_ne!(frame.as_str(), PLAIN_COMPACT, "{label}: mutation applies");
        not_a_sighting(label, &frame);
    }
}

/// The measured option pair is ordered and the body has exactly its rows. A
/// set-based or token-based parser must not accept a swap or a row change.
#[test]
fn trustcompact_swapped_options_and_extra_or_missing_rows_are_named() {
    let swapped = PLAIN_COMPACT.replace(
        " \u{276f} No, exit\n   Yes, I trust this folder",
        "   Yes, I trust this folder\n \u{276f} No, exit",
    );
    assert_ne!(swapped, PLAIN_COMPACT);
    not_a_sighting("swapped options", &swapped);

    let extra = PLAIN_COMPACT.replacen(
        " Security guide\n",
        " Security guide\n   Allow future commands\n",
        1,
    );
    assert_ne!(extra, PLAIN_COMPACT);
    not_a_sighting("extra body row", &extra);

    let missing = PLAIN_COMPACT.replacen(" Security guide\n", "", 1);
    assert_ne!(missing, PLAIN_COMPACT);
    not_a_sighting("missing body row", &missing);
}

/// The settings source row wraps, but `Security guide` keeps its own row: the
/// settings reader takes the last row as the guide. Merging or dropping it is
/// not the measured block.
#[test]
fn trustcompact_the_guide_row_must_stay_its_own_row() {
    let merged =
        HOME_HOOKS_COMPACT.replace("commands).\n Security guide", "commands). Security guide");
    assert_ne!(merged, HOME_HOOKS_COMPACT);
    not_a_sighting("merged guide", &merged);

    let missing = HOME_HOOKS_COMPACT.replacen(" Security guide\n", "", 1);
    assert_ne!(missing, HOME_HOOKS_COMPACT);
    not_a_sighting("missing guide", &missing);
}

/// A COMPACT folder is one row. The spaced (40,25)/(34,32) wraps are not
/// compact wraps; the independent 40-cell (40,25) control is in the settings
/// boundary test. The 39-column two-row and unmeasured-head frames here are
/// general negatives (they are also 26 rows, so the height refuses them too).
#[test]
fn trustcompact_a_two_row_or_unmeasured_folder_is_not_answerable() {
    let two_row = HOME_HOOKS_COMPACT.replace(
        " /tmp/claude-home-trust-probe\n",
        " /tmp/claude-home-trust-\n probe\n",
    );
    assert_ne!(two_row, HOME_HOOKS_COMPACT);
    not_a_sighting("39-column two-row folder", &two_row);

    let wide = HOME_HOOKS_COMPACT
        .replace(RULE, &"\u{2500}".repeat(40))
        .replace(
            " /tmp/claude-home-trust-probe\n",
            " /tmp/claude-home-trus\n t-probe\n",
        );
    assert_ne!(wide, HOME_HOOKS_COMPACT);
    not_a_sighting("40-column unmeasured folder head", &wide);
}

/// The legacy prompt window is 25 rows. At 25 rows the rule is still in the
/// window and the extra rows are named; at 26 the rule leaves the window and
/// the plain block is not seen at all.
#[test]
fn trustcompact_the_25_row_window_is_the_cutoff() {
    let with_rows = |count: usize| {
        let extra = vec!["  an extra body row"; count].join("\n");
        PLAIN_COMPACT.replace(
            " Security guide\n\n \u{276f} No, exit",
            &format!(" Security guide\n{extra}\n\n \u{276f} No, exit"),
        )
    };
    let at_25 = with_rows(8);
    assert_ne!(at_25, PLAIN_COMPACT);
    not_a_sighting("25-row compact plain", &at_25);

    let at_26 = with_rows(9);
    assert_ne!(at_26, PLAIN_COMPACT);
    assert_eq!(
        human_prompt_class(&at_26, "claude"),
        None,
        "26 rows pushes the rule out of the 25-row window"
    );
}

/// The real 2.1.332 settings frame is exactly 25 rows from its rule to its
/// hint. A 26th row, a two-row folder, a changed permission-file separator, a
/// list/notice row merge that joins equal, or a changed hint spacing is not
/// answered.
fn rule_to_hint(frame: &str) -> usize {
    let rows: Vec<&str> = frame.lines().collect();
    let rule = rows
        .iter()
        .position(|row| !row.is_empty() && row.chars().all(|ch| ch == '\u{2500}'))
        .expect("the modal rule");
    let hint = rows
        .iter()
        .rposition(|row| row.trim() == "Enter to confirm · Esc to cancel")
        .expect("the key hint");
    hint - rule + 1
}

#[test]
fn trustcompact_a_joined_equal_but_row_misaligned_settings_frame_is_refused() {
    not_a_sighting("misaligned settings", SETTINGS_MISALIGNED);
}

#[test]
fn trustcompact_settings_frame_boundaries_are_exact() {
    assert_eq!(
        rule_to_hint(SETTINGS_COMPACT),
        25,
        "the real 2.1.332 settings frame is the 25-row window"
    );

    // Kills a mutant that accepts any compact height: same text/rows, only the 26th row.
    let at_26 = rewrap_q_26(SETTINGS_COMPACT);
    assert_ne!(at_26, SETTINGS_COMPACT);
    assert_eq!(rule_to_hint(&at_26), 26);
    not_a_sighting("re-wrapped 26-row settings frame", &at_26);

    // Kills a mutant that inherits the spaced wraps: 20 rows, only the (40,25) folder.
    let spaced_wrap = settings_only_compact_40();
    assert!(rule_to_hint(&spaced_wrap) <= 25);
    not_a_sighting("(40,25) wrap in a compact frame", &spaced_wrap);

    // Already refused by the permission-file prefix; kept as an extra.
    let separator = SETTINGS_COMPACT.replace(
        "permission in .claude/settings.json:",
        "permission in .claude/settings.json;",
    );
    assert_ne!(separator, SETTINGS_COMPACT);
    not_a_sighting("changed permission-file separator", &separator);

    // Kills a lenient parser that joins the permission list and notice.
    let merged = SETTINGS_COMPACT.replace(
        "   Bash(ls:*)\n These will apply without asking. Only",
        "   Bash(ls:*) These\n will apply without asking. Only",
    );
    assert_ne!(merged, SETTINGS_COMPACT);
    not_a_sighting("merged permission list and notice", &merged);

    // Kills a lenient row/list trim that folds U+00A0 at the list boundary.
    let nbsp_before = SETTINGS_COMPACT.replace("   Bash(ls:*)", "   \u{a0}Bash(ls:*)");
    assert_ne!(nbsp_before, SETTINGS_COMPACT);
    not_a_sighting("U+00A0 before the permission list", &nbsp_before);
    let nbsp_after = SETTINGS_COMPACT.replace("   Bash(ls:*)", "   Bash(ls:*)\u{a0}");
    assert_ne!(nbsp_after, SETTINGS_COMPACT);
    not_a_sighting("U+00A0 after the permission list", &nbsp_after);

    // Kills a lenient trim that folds a tab at the list boundary.
    let tab_before = SETTINGS_COMPACT.replace("   Bash(ls:*)", "   \tBash(ls:*)");
    assert_ne!(tab_before, SETTINGS_COMPACT);
    not_a_sighting("tab before the permission list", &tab_before);
    let tab_after = SETTINGS_COMPACT.replace("   Bash(ls:*)", "   Bash(ls:*)\t");
    assert_ne!(tab_after, SETTINGS_COMPACT);
    not_a_sighting("tab after the permission list", &tab_after);

    // Kills a lenient joined-row trim that folds leading/trailing U+00A0 on a
    // settings row.
    let settings_leading = SETTINGS_COMPACT.replace(
        " Trusting this folder loads",
        " \u{a0}Trusting this folder loads",
    );
    assert_ne!(settings_leading, SETTINGS_COMPACT);
    not_a_sighting("U+00A0 before the settings source row", &settings_leading);
    let settings_trailing = SETTINGS_COMPACT.replace(
        " Trusting this folder loads",
        " Trusting this folder loads\u{a0}",
    );
    assert_ne!(settings_trailing, SETTINGS_COMPACT);
    not_a_sighting("U+00A0 after the settings source row", &settings_trailing);

    // Already refused by warnings.loads.contains; kept as an extra.
    let double_space =
        SETTINGS_COMPACT.replace("Trusting this folder loads", "Trusting  this folder loads");
    assert_ne!(double_space, SETTINGS_COMPACT);
    not_a_sighting("double space in the settings source row", &double_space);

    // Kills a lenient footer that uses split_whitespace (changed hint spacing).
    let hint_spacing = SETTINGS_COMPACT.replace(
        "Enter to confirm · Esc to cancel",
        "Enter to confirm  ·  Esc to cancel",
    );
    assert_ne!(hint_spacing, SETTINGS_COMPACT);
    not_a_sighting("changed hint spacing", &hint_spacing);
}

/// The accepted plain compact frame with the `Security guide` row merged into
/// the access row: joined-equal and one row shorter, only the guide row start
/// differs. It kills a lenient watchdog.rs reader that flattens the compact
/// body without the measured guide row.
fn misaligned_plain() -> String {
    PLAIN_COMPACT.replace(
        " and execute files here.\n Security guide\n",
        " and execute files here. Security\n guide\n",
    )
}

#[test]
fn trustcompact_a_joined_equal_but_row_misaligned_plain_frame_is_refused() {
    let frame = misaligned_plain();
    assert_ne!(frame, PLAIN_COMPACT);
    not_a_sighting("misaligned plain guide row", &frame);
}

/// Greedy row wrap of one measured paragraph at `width` content cells, one
/// leading space. The words are unchanged; only row breaks move.
fn rewrap(text: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
            out.push(format!(" {line}"));
            line.clear();
        } else if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        out.push(format!(" {line}"));
    }
    out
}

/// The real settings frame with its Q paragraph re-wrapped at 34 content
/// cells: 7 rows instead of 6, the 26th row, the joined text identical.
fn rewrap_q_26(frame: &str) -> String {
    let rows: Vec<&str> = frame.lines().collect();
    let q = rows
        .iter()
        .position(|row| row.trim_start().starts_with("Quick safety check:"))
        .expect("the question row");
    let access = rows
        .iter()
        .position(|row| row.trim_start().starts_with("Claude Code'll"))
        .expect("the access row");
    let text = rows[q..access]
        .iter()
        .map(|row| row.trim())
        .collect::<Vec<_>>()
        .join(" ");
    let mut out: Vec<String> = rows[..q].iter().map(|row| (*row).to_owned()).collect();
    out.extend(rewrap(&text, 34));
    out.extend(rows[access..].iter().map(|row| (*row).to_owned()));
    out.join("\n") + "\n"
}

/// A 40-cell compact settings-only frame with the measured (40,25) two-row
/// folder wrap. The body rows start on their own rows, the height is 20, and
/// the only difference from the accepted one-row-folder form is the folder.
fn settings_only_compact_40() -> String {
    let rows: Vec<&str> = SETTINGS_ONLY_SPACED.lines().collect();
    let find = |prefix: &str| {
        rows.iter()
            .position(|row| row.trim_start().starts_with(prefix))
            .unwrap_or_else(|| panic!("{prefix}"))
    };
    let (q, access) = (find("Quick safety check:"), find("Claude Code'll"));
    let loads = find("Trusting this folder loads");
    let guide = find("Security guide");
    let text = |from: usize, to: usize| {
        rows[from..to]
            .iter()
            .map(|row| row.trim())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut out = vec![
        "\u{2500}".repeat(40),
        " Accessing workspace:".to_owned(),
        " /tmp/claude-trust-probe-e".to_owned(),
        " xtra".to_owned(),
    ];
    out.extend(rewrap(&text(q, access), 39));
    out.extend(rewrap(&text(access, loads), 39));
    out.extend(rewrap(&text(loads, guide), 39));
    out.push(" Security guide".to_owned());
    out.push(String::new());
    out.push(" \u{276f} No, exit".to_owned());
    out.push("   Yes, I trust this folder".to_owned());
    out.push(String::new());
    out.push(" Enter to confirm \u{b7} Esc to cancel".to_owned());
    out.join("\n") + "\n"
}

/// Kills a reader that borrows an earlier output rule to title an unruled
/// compact quote: the accepted frame with one separator row between its rule
/// and the title; every other row is identical. Expected zero sighting.
#[test]
fn trustcompact_a_separated_rule_does_not_title_an_unruled_quote() {
    let separated = PLAIN_COMPACT.replace(
        &format!("{RULE}\n Accessing workspace:"),
        &format!("{RULE}\n earlier output\n Accessing workspace:"),
    );
    assert_ne!(separated, PLAIN_COMPACT);
    not_a_sighting("separated rule", &separated);
}
