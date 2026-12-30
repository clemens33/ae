//! FROZEN ACCEPTANCE (draftturn), the warning of a stop: install byte-identically as
//! `tests/it/bcrash_stop_spec/draftturn_spec.rs`, declared at the end of
//! `tests/it/bcrash_stop_spec.rs` with its path.
//!
//! A stop drops unsent text whether a turn runs or not. The new signs of a turn behind text must not
//! silence the warning. The screens are recorded, see `tests/fixtures/draft-turn/README.md`.

use super::*;

/// The seat `name` shows `screen` from now on. `near` stands directly above its box, and the row
/// with `last` ends the screen.
fn shows(rig: &Rig, name: &str, screen: &str, [near, last]: [&str; 2]) {
    let target = format!("={}:", rig.name);
    let seats = "#{@ae_agent} #{pane_id}";
    let (ok, panes) = rig.tmux(&["list-panes", "-s", "-t", &target, "-F", seats]);
    assert!(ok, "SETUP: {panes}");
    let pane = panes
        .lines()
        .filter_map(|row| row.split_once(' '))
        .find_map(|(seat, pane)| (seat == name).then_some(pane))
        .unwrap_or_else(|| panic!("SETUP: the pane of {name}: {panes}"));
    let file = rig.home.join(format!("turn-{name}"));
    std::fs::write(&file, screen.trim_end_matches('\n'))
        .unwrap_or_else(|why| panic!("SETUP: the screen of {name}: {why}"));
    let file = file.display().to_string();
    let draw = ["sh", "-c", "cat \"$1\"; exec sleep 600", "sh", &file];
    let (ok, out) = rig.tmux(&[&["respawn-pane", "-k", "-t", pane][..], &draw].concat());
    assert!(ok, "SETUP: {out}");
    for words in [near, last] {
        rig.shown(pane, words);
    }
}

/// An offer to interrupt and a running Codex keep the warning silent, as before: bob, eve and the
/// chat are not named.
#[test]
fn a_stop_names_unsent_text_also_while_a_turn_runs_behind_it() {
    let rig = session("dnturn", false, "no");
    let mode = "bypass permissions on";
    for (name, screen, near) in [
        (
            "lead",
            include_str!("../../fixtures/draft-turn/calm-80x24-2.1.358.txt"),
            "● Wandering…",
        ),
        (
            "amy",
            include_str!("../../fixtures/draft-turn/text-80x24-2.1.358.esc"),
            "✢ Mulling…",
        ),
        (
            "dan",
            include_str!("../../fixtures/draft-turn/insert-80x24-2.1.358.esc"),
            "✽ Actioning…",
        ),
        (
            "kim",
            include_str!("../../fixtures/draft-turn/retry-40x23-2.1.358.txt"),
            "attempt 3/10",
        ),
    ] {
        shows(&rig, name, screen, [near, mode]);
    }
    let line = format!(
        "Warning: stopping '{}' drops unsent text in: lead, amy, dan, kim",
        rig.name
    );
    assert_eq!(stop(&rig, &["_stop", &rig.name]), [line]);
}
