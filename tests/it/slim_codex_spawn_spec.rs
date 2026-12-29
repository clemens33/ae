//! Slim Codex seats through the public commands: spawn, list, relaunch and reseat. The bench, the
//! core texts and the checks of a slim Claude start are those of `slim_spawn_spec.rs`.
//!
//! `slim_codex_run_spec.rs` judges word for word what one start hands the client. Here a start only
//! has to show its form and its core text.

use std::fs;

use ae::json::{Value, parse};

use super::super::{CONVERSATION, draw_codex, register_conversation, write_rollout};
use super::{
    ADDED as CLAUDE_WORDS, BRIEF, Bench, CORE, EDITED, PAIR, Said, Start, WORKER, assert_slim,
    helper, keeps_running, listed, member, refused, skip, slim, slim_rows, spawn, thin, worker_row,
    write_core,
};

/// The worker's profile on the second Codex account, side `b` of the bench.
const SOL: &str = "solwork";
/// Where that account keeps its configuration.
const LAYER: &str = ".codex-work/config.toml";

/// The conversation that a later start opens.
const NEXT: &str = "0199c0de-7171-4890-abcd-ef0123456789";

/// The settings that every slim Codex start adds.
const ADDED: [&str; 6] = [
    "agents.enabled",
    "features.apps",
    "features.connectors",
    "features.multi_agent_v2",
    "features.plugins",
    "skills.include_instructions",
];

const BROKEN: &str = "[mcp_servers.plain]\ncommand = \"SECRET-MARK\n";

/// A bench whose second Codex draws the screen of the real one, which a relaunch and a reseat read.
fn drawing(session: &'static str) -> Bench {
    let bench = thin(session);
    draw_codex(&bench.rig, &bench.rig.bin.join("b/codex"));
    bench
}

/// The screen of that Codex is 80 columns wide.
#[track_caller]
fn narrow(bench: &Bench) {
    let pane = bench.pane();
    let resize = ["resize-window", "-t", &pane, "-x", "80", "-y", "24"];
    assert!(bench.rig.tmux(&resize).0, "SETUP: the width of the screen");
}

/// The one seat text of a Codex start. The escapes that ae writes are the same in TOML and JSON.
#[track_caller]
fn told(start: &Start) -> String {
    let words = start.argv.iter();
    let texts: Vec<&str> = words
        .filter_map(|word| word.strip_prefix("developer_instructions="))
        .collect();
    assert_eq!(texts.len(), 1, "one text: {start:?}");
    match parse(texts[0]) {
        Ok(Value::Str(text)) => text,
        other => panic!("a seat text: {other:?}"),
    }
}

/// The start is slim: its settings, the project files left out in the form `bare` alone, and `text`
/// once as its core text. It has no word of a slim Claude start.
#[track_caller]
fn assert_thin(start: &Start, form: &str, text: &str) {
    for key in ADDED {
        assert_eq!(start.settings(key), ["false"], "one {key}: {start:?}");
    }
    let bare = if form == "bare" {
        vec!["0"]
    } else {
        Vec::new()
    };
    assert_eq!(start.settings("project_doc_max_bytes"), bare, "{start:?}");
    for flag in CLAUDE_WORDS {
        assert!(!start.has(flag), "{flag} is for Claude: {start:?}");
    }
    let told = told(start);
    assert_eq!(told.matches(text).count(), 1, "the core text: {told}");
}

/// X1: both forms, on two accounts, beside a normal lead.
#[test]
fn a_slim_codex_worker_starts_slim_and_the_roster_says_so() {
    if skip() {
        return;
    }
    let bench = thin("thincx");
    fs::create_dir_all(bench.rig.scratch.join(".codex")).expect("SETUP: the first account");
    slim(&bench, WORKER, SOL, "--slim").accepted("a slim Codex worker");
    let first = bench.start("codex", "b", 1);
    assert_thin(&first, "on", CORE);
    assert_eq!(first.values(&["-m"]), ["sol"], "{first:?}");
    let account = bench.store(".codex-work");
    assert_eq!(first.var("CODEX_HOME"), Some(account.as_str()), "{first:?}");
    assert!(
        first.argv.last().is_some_and(|word| word.contains(BRIEF)),
        "the task comes last: {first:?}"
    );
    slim(&bench, "second", "solx", "--slim=bare").accepted("a worker without project files");
    assert_thin(&bench.start("codex", "a", 1), "bare", CORE);

    assert_eq!(
        slim_rows(&bench),
        ["slim.spawned.0=on", "slim.spawned.1=bare"]
    );
    let shown = [WORKER, "second"].map(|name| listed(&bench, name));
    assert!(
        shown[0].contains(" · slim") && !shown[0].contains(" · slim bare"),
        "{shown:?}"
    );
    assert!(shown[1].contains(" · slim bare"), "{shown:?}");
    assert_eq!(
        [WORKER, "second"].map(|name| member(&bench, name)),
        [Some(Value::str("on")), Some(Value::str("bare"))]
    );
}

/// X4, X5, X6: ae reads the profile and the layers before the first effect of a spawn.
#[test]
fn a_slim_codex_request_that_cannot_be_kept_creates_nothing_and_says_why() {
    if skip() {
        return;
    }
    let bench = thin("thincxno");
    let profile = "solwork = \"cx-work -m sol\"\n";
    let own = format!("{profile}solown = \"cx-work -m sol -c agents.enabled=true\"\n");
    bench.edit_config(profile, &own);
    let sound = [WORKER, "--using", SOL, "--slim", "--", BRIEF];

    let clash = [WORKER, "--using", "solown", "--slim", "--", BRIEF];
    refused(&bench, &clash, "agents");
    let layer = bench.rig.scratch.join(LAYER);
    let project = bench.rig.project.join(".codex/config.toml");
    fs::create_dir_all(bench.rig.project.join(".codex")).expect("SETUP: a project layer");
    for path in [&layer, &project] {
        fs::write(path, BROKEN).expect("SETUP: a layer that nobody can read");
        refused(&bench, &sound, "config.toml");
        let said = spawn(&bench, &sound);
        assert!(!said.text().contains("SECRET-MARK"), "{said:?}");
        fs::remove_file(path).expect("SETUP: no such layer");
    }

    // The control: with a sound layer the very same request is a slim worker, and its server is off.
    fs::write(&layer, "[mcp_servers.plain]\ncommand = \"SECRET-MARK\"\n").expect("SETUP: a layer");
    spawn(&bench, &sound).accepted("the sound request");
    let start = bench.start("codex", "b", 1);
    assert_thin(&start, "on", CORE);
    assert_eq!(
        start.settings("mcp_servers"),
        [concat!(
            r#"{"codex_tui"={url="http://127.0.0.1",enabled=false},"#,
            r#""plain"={command="false",enabled=false}}"#
        )],
        "{start:?}"
    );
    let facts = bench.facts();
    assert!(
        !facts.meta.contains("SECRET-MARK") && !facts.events.contains("SECRET-MARK"),
        "{facts:?}"
    );
}

/// The Codex of the worker writes conversation `id` for its last start, and its first turn
/// registers it.
#[track_caller]
fn opens(bench: &Bench, id: &str) {
    let floor = worker_row(bench, "capture_floor");
    let born = floor
        .parse::<i64>()
        .unwrap_or_else(|why| panic!("SETUP: a capture floor: {why}"));
    let now = ae::time::Timestamp::now().epoch();
    write_rollout(bench, id, &worker_row(bench, "launch_id"), born, now);
    let output = helper(&bench.rig.dir(bench.session).join("_register-sid"))
        .args(["spawned.0", id])
        .env("HOME", &bench.rig.scratch)
        .output()
        .unwrap_or_else(|why| panic!("SETUP: the registration runs: {why}"));
    Said::of(&output).accepted("SETUP: the registration");
}

/// X9: a resumed Codex conversation keeps the text that it began with, so ae goes on showing the
/// seat as old. A new conversation has the new text, also when the old one is gone.
#[test]
fn an_edited_core_text_stays_old_until_codex_opens_a_new_conversation() {
    if skip() {
        return;
    }
    let bench = drawing("thincxold");
    slim(&bench, WORKER, SOL, "--slim").accepted("a slim Codex worker");
    assert_thin(&bench.start("codex", "b", 1), "on", CORE);
    register_conversation(&bench);
    narrow(&bench);
    let fresh = listed(&bench, WORKER);
    assert!(!fresh.contains("instructions"), "a new seat: {fresh}");

    write_core(&bench, EDITED);
    let old = listed(&bench, WORKER);
    assert!(old.contains("instructions stale"), "after the edit: {old}");

    bench.end_worker();
    bench.relaunch().accepted("the next start");
    let again = bench.start("codex", "b", 2);
    assert_eq!(again.values(&["resume"]), [CONVERSATION], "{again:?}");
    assert_thin(&again, "on", EDITED);
    let same = listed(&bench, WORKER);
    assert!(
        same.contains("instructions stale"),
        "the same conversation: {same}"
    );

    bench.end_worker();
    let rollouts = bench.rig.scratch.join(".codex-work/sessions");
    fs::remove_dir_all(rollouts).expect("SETUP: the old conversation is gone");
    bench.relaunch().accepted("a new conversation");
    let third = bench.start("codex", "b", 3);
    assert!(third.values(&["resume"]).is_empty(), "{third:?}");
    assert_thin(&third, "on", EDITED);
    opens(&bench, NEXT);
    let now = listed(&bench, WORKER);
    assert!(!now.contains("instructions"), "with the new text: {now}");
}

/// X4, X11: a slim Claude worker moves to Codex in its form, with the words of Codex alone. A
/// layer that ae cannot read stops nothing. `--no-slim` is the way out there too.
#[test]
fn a_slim_claude_worker_moves_to_codex_in_its_form() {
    if skip() {
        return;
    }
    let bench = drawing("thincxto");
    slim(&bench, WORKER, PAIR, "--slim=bare").accepted("a slim Claude worker");
    let first = bench.start("claude", "b", 1);
    assert_slim(&bench, &first, ".claude-work", "bare", CORE);
    let layer = bench.rig.scratch.join(LAYER);
    fs::write(&layer, BROKEN).expect("SETUP: a layer that nobody can read");
    keeps_running(&bench, SOL, "config.toml");
    fs::remove_file(&layer).expect("SETUP: no such layer");

    narrow(&bench);
    bench.end_worker();
    let moved = bench.reseat(&["--using", SOL]);
    moved.accepted("a move to Codex");
    assert_thin(&bench.start("codex", "b", 1), "bare", CORE);
    assert_eq!(slim_rows(&bench), ["slim.spawned.0=bare"]);

    bench.end_worker();
    let back = bench.reseat(&["--no-slim"]);
    back.accepted("the normal form");
    let normal = bench.start("codex", "b", 2);
    for key in ADDED {
        assert!(normal.settings(key).is_empty(), "no {key}: {normal:?}");
    }
    let text = told(&normal);
    assert!(
        text.contains("workspace.md") && !text.contains("Hard limits"),
        "the normal seat text: {text}"
    );
    assert_eq!(slim_rows(&bench), Vec::<String>::new());
}

/// X11: the same move the other way.
#[test]
fn a_slim_codex_worker_moves_to_claude_in_its_form() {
    if skip() {
        return;
    }
    let bench = thin("thincxfrom");
    slim(&bench, WORKER, SOL, "--slim").accepted("a slim Codex worker");
    assert_thin(&bench.start("codex", "b", 1), "on", CORE);

    bench.end_worker();
    let moved = bench.reseat(&["--using", PAIR]);
    moved.accepted("a move to Claude");
    let start = bench.start("claude", "b", 1);
    assert_slim(&bench, &start, ".claude-work", "on", CORE);
    assert!(!start.has("-c"), "no word of Codex: {start:?}");
    assert_eq!(slim_rows(&bench), ["slim.spawned.0=on"]);
}

#[path = "slim_tools_spawn_spec.rs"]
mod slim_tools_spawn_spec;
