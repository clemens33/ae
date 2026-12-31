//! Slim seats (`ae spawn --slim`) through the public commands: spawn, list, relaunch, stop and
//! resume, reseat, retire and rename. The bench, its stubs and its two Claude accounts are those
//! of the composed workers.
//!
//! `slim_run_spec.rs` judges word for word what one start hands the client. Here a start only has
//! to show its form, its account and its core text. The core texts are invented.

use std::fs;
use std::path::{Path, PathBuf};

use ae::json::{Value, parse};

use super::{BRIEF, Bench, Said, Start, WORKER, helper, plant_transcript, rows, skip, worker_row};
use crate::cli::git_in;

/// The worker's profile on the second Claude account, side `b` of the bench.
const PAIR: &str = "fablex@cc-work";

const CORE: &str = "Hard limits of this fixture.\n1. Nothing leaves the folder.";
const EDITED: &str = "Hard limits, second edition.\n1. Write in `work/` only.";

const TOOLS: &str = "Bash,Read,Edit,Write,Monitor,TaskStop,WebSearch,WebFetch,ToolSearch";

/// Every option that a slim start adds.
const ADDED: [&str; 6] = [
    "--no-chrome",
    "--strict-mcp-config",
    "--mcp-config",
    "--tools",
    "--settings",
    "--system-prompt-snapshot",
];

/// A bench with the switch on and a core text in its state root.
fn thin(session: &'static str) -> Bench {
    let bench = Bench::new(session);
    bench.edit_config("compose = on\n", "compose = on\nslim = on\n");
    write_core(&bench, CORE);
    bench
}

fn core(bench: &Bench) -> PathBuf {
    bench.rig.home.join("slim-rules.md")
}

fn write_core(bench: &Bench, text: &str) {
    assert!(fs::write(core(bench), text).is_ok(), "SETUP: a core text");
}

fn drop_core(bench: &Bench) {
    assert!(fs::remove_file(core(bench)).is_ok(), "SETUP: no core text");
}

/// `spawn` with exactly these words, from a shell outside ae.
fn spawn(bench: &Bench, words: &[&str]) -> Said {
    let output = helper(&bench.rig.dir(bench.session).join("spawn"))
        .args(words)
        .env("HOME", &bench.rig.scratch)
        .env("AE_HOME", &bench.rig.home)
        .env("CONFIG_FILE", &bench.rig.config)
        .env("TMUX_TMPDIR", &bench.rig.scratch)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env_remove("AE_SENDER_OVERRIDE")
        .output()
        .unwrap_or_else(|why| panic!("the spawn helper should run: {why}"));
    Said::of(&output)
}

/// A worker with a task, in the form of `option`.
fn slim(bench: &Bench, name: &str, profile: &str, option: &str) -> Said {
    spawn(bench, &[name, "--using", profile, option, "--", BRIEF])
}

/// The start is slim: its options, the files of the account in `store` left out, the project files
/// left out in the form `bare` alone, and `text` once as its core text.
#[track_caller]
fn assert_slim(bench: &Bench, start: &Start, store: &str, form: &str, text: &str) {
    for flag in ADDED {
        let count = start.argv.iter().filter(|word| *word == flag).count();
        assert_eq!(count, 1, "one {flag}: {start:?}");
    }
    assert_eq!(start.values(&["--tools"]), [TOOLS], "{start:?}");
    assert_eq!(
        start.values(&["--mcp-config"]),
        [r#"{"mcpServers":{}}"#],
        "{start:?}"
    );
    assert_eq!(
        start.values(&["--system-prompt-snapshot"]),
        ["off"],
        "{start:?}"
    );

    let settings = parse(&start.values(&["--settings"]).concat())
        .unwrap_or_else(|why| panic!("settings in JSON: {why:?} {start:?}"));
    let files: Vec<&str> = rows(&settings, "claudeMdExcludes")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let real = fs::canonicalize(&bench.rig.scratch).unwrap_or_default();
    let own = [bench.rig.scratch.join(store), real.join(store)].map(|dir| dir.join("CLAUDE.md"));
    assert!(
        files
            .iter()
            .any(|file| own.iter().any(|path| path == Path::new(file))),
        "the global file of the account in {store}: {files:?}"
    );
    assert_eq!(files.contains(&"**/CLAUDE.md"), form == "bare", "{files:?}");

    let told = start.values(&["--append-system-prompt"]).concat();
    assert_eq!(told.matches(text).count(), 1, "the core text: {told}");
}

/// A normal seat replaces the saved slim prompt only on an exact resume.
#[track_caller]
fn assert_normal(start: &Start) {
    for flag in ADDED {
        let joined = format!("{flag}=");
        let count = start
            .argv
            .iter()
            .filter(|word| *word == flag || word.starts_with(&joined))
            .count();
        if flag == "--system-prompt-snapshot" && start.has("--resume") {
            assert_eq!(count, 1, "{start:?}");
            assert_eq!(start.values(&[flag]), ["off"], "{start:?}");
        } else {
            assert_eq!(count, 0, "a normal start has no {flag}: {start:?}");
        }
    }
    let told = start.values(&["--append-system-prompt"]).concat();
    assert!(
        told.contains("workspace.md") && !told.contains("Hard limits"),
        "the normal seat text: {told}"
    );
}

/// Every row of the record that speaks of slim, in its order.
fn slim_rows(bench: &Bench) -> Vec<String> {
    bench
        .rig
        .meta(bench.session)
        .lines()
        .filter(|line| line.starts_with("slim."))
        .map(str::to_owned)
        .collect()
}

/// The line of `name` in the public list.
#[track_caller]
fn listed(bench: &Bench, name: &str) -> String {
    let said = bench.human(&["list"]);
    said.accepted("the list");
    said.out
        .lines()
        .find(|line| line.split_whitespace().next() == Some(name))
        .unwrap_or_else(|| panic!("{name} is listed: {said:?}"))
        .to_owned()
}

/// The entry of `name` in the list as JSON.
#[track_caller]
fn entry(bench: &Bench, name: &str) -> Value {
    let said = bench.human(&["list", "--json"]);
    said.accepted("the list as JSON");
    let listing = parse(&said.out).unwrap_or_else(|why| panic!("list JSON: {why:?}"));
    rows(&listing, "sessions")
        .iter()
        .filter(|entry| entry.get_str("name") == Some(bench.session))
        .flat_map(|entry| rows(entry, "agents"))
        .find(|seat| seat.get_str("name") == Some(name))
        .unwrap_or_else(|| panic!("{name} is on the list: {said:?}"))
        .clone()
}

/// The member `slim` of `name` in the list as JSON.
#[track_caller]
fn member(bench: &Bench, name: &str) -> Option<Value> {
    entry(bench, name).get("slim").cloned()
}

/// The worker had a turn, so its Claude left a transcript in the account of `store`. ae looks for
/// it under the project as the record spells it, and a start under its resolved spelling.
#[track_caller]
fn had_a_turn(bench: &Bench, store: &str, id: &str) {
    let project = &bench.rig.project;
    let real = fs::canonicalize(project).unwrap_or_else(|why| panic!("SETUP: the project: {why}"));
    for place in [project, &real] {
        plant_transcript(&bench.rig.scratch.join(store), place, id);
    }
}

/// The process of the worker's pane, and what runs in it.
#[track_caller]
fn running(bench: &Bench) -> String {
    let format = "#{pane_pid} #{pane_current_command}";
    let (ok, facts) = bench
        .rig
        .tmux(&["display-message", "-p", "-t", &bench.pane(), format]);
    assert!(ok && facts.contains("claude"), "SETUP: a client: {facts}");
    facts
}

/// S1 to S5, S8, S14: the two forms, on two accounts, beside a normal lead.
#[test]
fn a_slim_worker_starts_slim_and_the_roster_says_so() {
    if skip() {
        return;
    }
    let bench = thin("thinone");
    slim(&bench, WORKER, PAIR, "--slim").accepted("a slim worker");
    let first = bench.start("claude", "b", 1);
    assert_slim(&bench, &first, ".claude-work", "on", CORE);
    assert_eq!(first.values(&["--model"]), ["fable"], "{first:?}");
    assert!(
        !first.argv.iter().any(|word| word.contains(BRIEF)),
        "ae pastes the task, so no option can take it as a value: {first:?}"
    );
    slim(&bench, "second", "otherx", "--slim=bare").accepted("a worker without project files");
    let second = bench.start("claude", "a", 2);
    assert_slim(&bench, &second, ".claude", "bare", CORE);
    assert_normal(&bench.start("claude", "a", 1));

    assert_eq!(
        slim_rows(&bench),
        ["slim.spawned.0=on", "slim.spawned.1=bare"]
    );
    let shown = [WORKER, "second", "lead"].map(|name| listed(&bench, name));
    assert!(
        shown[0].contains(" · slim") && !shown[0].contains(" · slim bare"),
        "{shown:?}"
    );
    assert!(shown[1].contains(" · slim bare"), "{shown:?}");
    assert!(!shown[2].contains("slim"), "{shown:?}");
    assert_eq!(
        [WORKER, "second", "lead"].map(|name| member(&bench, name)),
        [Some(Value::str("on")), Some(Value::str("bare")), None]
    );
}

/// S11: ae compares the slim text, so an edit of the core file shows. The next start hands the new
/// text to the same conversation, and the seat is current again.
#[test]
fn an_edited_core_text_is_old_for_a_running_seat_until_its_next_start() {
    if skip() {
        return;
    }
    let bench = thin("thinedit");
    slim(&bench, WORKER, PAIR, "--slim").accepted("a slim worker");
    let first = bench.start("claude", "b", 1);
    assert_slim(&bench, &first, ".claude-work", "on", CORE);
    let fresh = listed(&bench, WORKER);
    assert!(!fresh.contains("instructions"), "a new seat: {fresh}");

    write_core(&bench, EDITED);
    let old = listed(&bench, WORKER);
    assert!(old.contains("instructions stale"), "after the edit: {old}");

    let id = first.values(&["--session-id"]).concat();
    had_a_turn(&bench, ".claude-work", &id);
    bench.end_worker();
    bench.relaunch().accepted("the next start");
    let again = bench.start("claude", "b", 2);
    assert_eq!(again.values(&["--resume"]), [id.as_str()], "{again:?}");
    assert_slim(&bench, &again, ".claude-work", "on", EDITED);
    let now = listed(&bench, WORKER);
    assert!(!now.contains("instructions"), "with the new text: {now}");
}

/// The request fails, its message names `what`, and nothing is created: no row, no event, no pane,
/// no start.
#[track_caller]
fn refused(bench: &Bench, words: &[&str], what: &str) {
    let before = bench.facts();
    let said = spawn(bench, words);
    assert!(matches!(said.code, Some(1 | 2)), "{words:?}: {said:?}");
    assert_eq!(bench.facts(), before, "{words:?} creates nothing: {said:?}");
    assert!(said.text().contains(what), "{words:?}, {what}: {said:?}");
}

/// S1, S2, S7, S9.
#[test]
fn a_slim_request_that_cannot_be_kept_creates_nothing_and_says_why() {
    if skip() {
        return;
    }
    let bench = Bench::new("thinrefuse");
    write_core(&bench, CORE);
    let profiles = "otherx = \"claude --model other\"\n";
    let own = format!("{profiles}ownset = \"claude --settings own.json\"\n");
    bench.edit_config(profiles, &own);
    let sound = [WORKER, "--using", PAIR, "--slim", "--", BRIEF];

    let way_out = "ae features slim on";
    refused(&bench, &sound, way_out);
    bench.edit_config("compose = on\n", "compose = on\nslim = off\n");
    refused(&bench, &sound, way_out);
    bench.edit_config("slim = off\n", "slim = on\n");

    for option in ["--slim=full", "--slim="] {
        let words = [WORKER, "--using", PAIR, option, "--", BRIEF];
        refused(&bench, &words, "bare");
    }
    for both in [["--slim", "--slim=bare"], ["--slim=bare", "--slim"]] {
        let words = [&[WORKER, "--using", PAIR][..], &both, &["--", BRIEF]].concat();
        refused(&bench, &words, "--slim");
    }
    refused(&bench, &[WORKER, "--using", PAIR, "--slim"], "slim");
    let composed = "cc-work:fable-5-2:high";
    refused(
        &bench,
        &[WORKER, "--using", composed, "--slim", "--", BRIEF],
        "--slim",
    );
    refused(
        &bench,
        &[WORKER, "--using", "ownset", "--slim", "--", BRIEF],
        "--settings",
    );
    drop_core(&bench);
    refused(&bench, &sound, "slim-rules.md");

    // The control: with every condition met, the very same request is a slim worker.
    write_core(&bench, CORE);
    spawn(&bench, &sound).accepted("the sound request");
    let start = bench.start("claude", "b", 1);
    assert_slim(&bench, &start, ".claude-work", "on", CORE);
}

/// A bench with the profile `grokx`, whose client has no slim form. Nothing here ever starts it.
fn with_grok(session: &'static str) -> Bench {
    let bench = thin(session);
    let client = bench.rig.bin.join("a/grok");
    let copied = fs::copy(bench.rig.bin.join("a/claude"), &client);
    assert!(copied.is_ok(), "SETUP: a client: {copied:?}");
    let profiles = "otherx = \"claude --model other\"\n";
    let own = format!("{profiles}grokx = \"{}\"\n", client.display());
    bench.edit_config(profiles, &own);
    bench
}

/// S15, X11.
#[test]
fn a_slim_request_for_a_client_without_a_slim_form_creates_nothing() {
    if skip() {
        return;
    }
    let bench = with_grok("thingrok");
    let words = [WORKER, "--using", "grokx", "--slim", "--", BRIEF];
    for what in ["slim", "Claude", "Codex"] {
        refused(&bench, &words, what);
    }
}

/// S9: ae reads the core text before it makes a branch and a folder. With a sound text the same
/// request starts a slim worker in its new tree.
#[test]
fn a_new_worktree_waits_for_a_sound_core_text() {
    if skip() {
        return;
    }
    let bench = thin("thintree");
    bench.edit_config("slim = on\n", "slim = on\nworktree = on\n");
    let repo = &bench.rig.project;
    git_in(repo, &["init", "-q", "-b", "main"]);
    fs::write(repo.join("a.txt"), "one\n").expect("SETUP: a file");
    git_in(repo, &["add", "a.txt"]);
    git_in(repo, &["commit", "-q", "-m", "one"]);
    let branches = || git_in(repo, &["branch", "--format=%(refname:short)"]);
    let beside = repo.with_file_name("project-wt");
    let words = [
        WORKER,
        "--using",
        PAIR,
        "--worktree",
        "thin-one",
        "--slim",
        "--",
        BRIEF,
    ];

    drop_core(&bench);
    refused(&bench, &words, "slim-rules.md");
    assert_eq!(branches(), "main", "no branch is left behind");
    assert!(!beside.exists(), "no folder is left behind");

    write_core(&bench, CORE);
    spawn(&bench, &words).accepted("a slim worker in its own tree");
    let start = bench.start("claude", "b", 1);
    assert_slim(&bench, &start, ".claude-work", "on", CORE);
    assert!(beside.join(WORKER).join("a.txt").is_file(), "its own tree");
}

/// A Codex server that is on and has no transport. A slim start refuses the layer that names it.
const NO_TRANSPORT: &str = "[mcp_servers.docs]\nenabled = true\n";

const TREE: [&str; 8] = [
    WORKER,
    "--using",
    "solwork",
    "--worktree",
    "topic",
    "--slim",
    "--",
    BRIEF,
];

/// A slim bench whose project is a repository with one commit, and worktrees are on.
fn repository(session: &'static str) -> Bench {
    let bench = thin(session);
    bench.edit_config("slim = on\n", "slim = on\nworktree = on\n");
    let repo = &bench.rig.project;
    git_in(repo, &["init", "-q", "-b", "main"]);
    git_in(repo, &["commit", "-q", "--allow-empty", "-m", "one"]);
    bench
}

/// Write `text` as the Codex layer of `dir`.
#[track_caller]
fn layer(dir: &Path, text: &str) {
    let folder = dir.join(".codex");
    let written =
        fs::create_dir_all(&folder).and_then(|()| fs::write(folder.join("config.toml"), text));
    assert!(written.is_ok(), "SETUP: a layer: {written:?}");
}

#[track_caller]
fn unlayer(dir: &Path) {
    let gone = fs::remove_file(dir.join(".codex/config.toml"));
    assert!(gone.is_ok(), "SETUP: no layer: {gone:?}");
}

/// A refusal that also leaves Git alone: the same branches and no folder for the worker.
#[track_caller]
fn no_tree(bench: &Bench, words: &[&str], what: &str) {
    let repo = &bench.rig.project;
    let branches = || git_in(repo, &["branch", "--format=%(refname:short)"]);
    let before = branches();
    refused(bench, words, what);
    assert_eq!(branches(), before, "no branch: {words:?}, {what}");
    let folder = repo.with_file_name("project-wt").join(WORKER);
    assert!(!folder.exists(), "no folder: {words:?}, {what}");
}

/// The new checkout does not have the untracked files of the session directory.
#[test]
fn a_slim_codex_worktree_ignores_an_untracked_layer_of_the_session_directory() {
    if skip() {
        return;
    }
    let bench = repository("thinsource");
    layer(&bench.rig.project, NO_TRANSPORT);
    spawn(&bench, &TREE).accepted("a worker whose tree has no such layer");
    let start = bench.start("codex", "b", 1);
    assert_eq!(
        start.settings("mcp_servers"),
        [r#"{"codex_tui"={url="http://127.0.0.1",enabled=false}}"#],
        "{start:?}"
    );
}

/// Every layer that the worker would read is judged before Git makes anything.
#[test]
fn a_slim_codex_worktree_with_a_bad_layer_of_its_own_creates_nothing() {
    if skip() {
        return;
    }
    let bench = repository("thinowntree");
    let (repo, scratch) = (&bench.rig.project, &bench.rig.scratch);
    layer(scratch, NO_TRANSPORT);
    no_tree(&bench, &TREE, "mcp_servers");
    unlayer(scratch);
    let account = scratch.join(".codex-work/config.toml");
    fs::write(&account, NO_TRANSPORT).expect("SETUP: a bad account layer");
    no_tree(&bench, &TREE, ".codex-work/config.toml");
    fs::remove_file(&account).expect("SETUP: a sound account");

    let other = scratch.join("other");
    layer(&other, NO_TRANSPORT);
    let there = other.to_string_lossy();
    let words = [
        WORKER, "--using", "solwork", "--dir", &there, "--slim", "--", BRIEF,
    ];
    no_tree(&bench, &words, "other/.codex/config.toml");

    // Committed and checked out: the session directory and the new tree both have it.
    layer(repo, NO_TRANSPORT);
    git_in(repo, &["add", "-f", ".codex/config.toml"]);
    git_in(repo, &["commit", "-q", "-m", "layer"]);
    no_tree(&bench, &TREE, "mcp_servers");
    git_in(repo, &["rm", "-q", ".codex/config.toml"]);
    git_in(repo, &["commit", "-q", "-m", "no layer"]);

    // Above the new tree only: the session directory never reads this one.
    layer(&repo.with_file_name("project-wt"), NO_TRANSPORT);
    no_tree(&bench, &TREE, "project-wt/.codex/config.toml");
}

/// The base commit brings its layer into the new tree, although the session directory has none.
#[test]
fn a_slim_codex_worktree_reads_the_layer_of_its_base_commit() {
    if skip() {
        return;
    }
    let bench = repository("thinbase");
    let repo = &bench.rig.project;
    git_in(repo, &["checkout", "-q", "-b", "side"]);
    layer(repo, NO_TRANSPORT);
    git_in(repo, &["add", "-f", ".codex/config.toml"]);
    git_in(repo, &["commit", "-q", "-m", "layer"]);
    git_in(repo, &["checkout", "-q", "main"]);
    let words = [&TREE[..6], &["--base", "side"], &TREE[6..]].concat();
    no_tree(&bench, &words, "mcp_servers");
}

/// A layer that a slim start accepts, with one server to turn off.
const SOUND: &str = "[mcp_servers.plain]\ncommand = \"true\"\n";

/// A checkout filter can write other bytes than the commit holds. ae refuses such a layer and does
/// not run the driver to find out.
#[test]
fn a_slim_codex_worktree_refuses_a_filtered_layer_without_running_the_driver() {
    if skip() {
        return;
    }
    let bench = repository("thinsmudge");
    let (repo, marker) = (&bench.rig.project, bench.rig.scratch.join("smudged"));
    layer(repo, SOUND);
    let attributes = repo.join(".gitattributes");
    fs::write(attributes, ".codex/config.toml filter=mark\n").expect("SETUP: a filter");
    git_in(repo, &["add", "-f", ".codex/config.toml", ".gitattributes"]);
    git_in(repo, &["commit", "-q", "-m", "filtered"]);
    let driver = format!("tee '{}'", marker.display());
    git_in(repo, &["config", "filter.mark.smudge", &driver]);
    no_tree(&bench, &TREE, ".codex/config.toml");
    assert!(!marker.exists(), "the driver ran");

    // The same layer without the filter starts, also beside a name that is not UTF-8. APFS takes
    // no such name: there the sibling holds the character that stands for a bad byte.
    git_in(repo, &["rm", "-q", ".gitattributes"]);
    let latin = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"caf\xe9");
    if fs::write(repo.join(latin), "x").is_err() {
        fs::write(repo.join("caf\u{fffd}"), "x").expect("SETUP: a sibling");
    }
    git_in(repo, &["add", "--", "caf*"]);
    git_in(repo, &["commit", "-q", "-m", "unfiltered"]);
    spawn(&bench, &TREE).accepted("a sound layer beside that name");
    let start = bench.start("codex", "b", 1);
    assert_eq!(
        start.settings("mcp_servers"),
        [concat!(
            r#"{"codex_tui"={url="http://127.0.0.1",enabled=false},"#,
            r#""plain"={command="false",enabled=false}}"#
        )],
        "{start:?}"
    );
}

/// The blob of a link holds the name of its target, not the layer that Codex reads through it.
/// This target has a name that also reads as TOML.
#[test]
fn a_slim_codex_worktree_refuses_a_linked_layer_of_its_base_commit() {
    if skip() {
        return;
    }
    let bench = repository("thinlink");
    let repo = &bench.rig.project;
    git_in(repo, &["checkout", "-q", "-b", "side"]);
    let folder = repo.join(".codex");
    let linked = fs::create_dir(&folder)
        .and_then(|()| fs::write(folder.join("a=1"), NO_TRANSPORT))
        .and_then(|()| std::os::unix::fs::symlink("a=1", folder.join("config.toml")));
    assert!(linked.is_ok(), "SETUP: a linked layer: {linked:?}");
    git_in(repo, &["add", "-f", ".codex"]);
    git_in(repo, &["commit", "-q", "-m", "link"]);
    git_in(repo, &["checkout", "-q", "main"]);
    let words = [&TREE[..6], &["--base", "side"], &TREE[6..]].concat();
    no_tree(&bench, &words, ".codex/config.toml");
}

/// S1, S3, S10: a stop and a resume rebuild the whole record. The row comes through as it stands,
/// also with the switch off. A row or a core text that is not sound never makes a normal worker.
#[test]
fn a_stopped_slim_worker_comes_back_slim_or_not_at_all() {
    if skip() {
        return;
    }
    let bench = thin("thinstop");
    slim(&bench, WORKER, PAIR, "--slim").accepted("a slim worker");
    let first = bench.start("claude", "b", 1);
    assert_slim(&bench, &first, ".claude-work", "on", CORE);
    let id = first.values(&["--session-id"]).concat();
    had_a_turn(&bench, ".claude-work", &id);
    bench.stop();
    bench.edit_config("slim = on\n", "slim = off\n");
    bench.launch().accepted("the session resumes");
    let again = bench.start("claude", "b", 2);
    assert_eq!(again.values(&["--resume"]), [id.as_str()], "{again:?}");
    assert_slim(&bench, &again, ".claude-work", "on", CORE);
    assert_eq!(slim_rows(&bench), ["slim.spawned.0=on"]);

    bench.stop();
    let path = bench.rig.dir(bench.session).join("meta");
    let sound = bench.rig.meta(bench.session);
    for claims in [
        "slim.spawned.0=yes",
        "slim.spawned.0=on\nslim.spawned.0=bare",
        "slim.spawned.0=on",
    ] {
        let text = sound.replace("slim.spawned.0=on", claims);
        fs::write(&path, text).expect("SETUP: a record");
        // The last round has a sound row and no core text.
        if claims == "slim.spawned.0=on" {
            drop_core(&bench);
        }
        let known = bench.log().len();
        let said = bench.launch();
        // The whole session may refuse a damaged record, so the lead starts once or not at all.
        let fresh = bench.starts_after(known);
        assert!(
            fresh.len() <= 1 && fresh.iter().all(Start::is_ordinary),
            "{claims:?}, at most the lead starts: {fresh:?} {said:?}"
        );
        let kept: Vec<&str> = claims.lines().collect();
        assert_eq!(slim_rows(&bench), kept, "the rows as they stand: {said:?}");
        let live = bench.rig.sessions();
        if live.iter().any(|name| name == bench.session) {
            bench.stop();
        }
    }
    // The control: with a sound row and a core text the same record brings the worker back.
    fs::write(&path, &sound).expect("SETUP: the sound record");
    write_core(&bench, CORE);
    bench.launch().accepted("the sound record");
    let back = bench.start("claude", "b", 3);
    assert_slim(&bench, &back, ".claude-work", "on", CORE);
}

/// The move to `profile` refuses and names `what`. The client runs on, and the record is the same.
/// The stub shows no frame that ae can prove, so `--stop-unknown` takes that question away: only
/// the form of the seat is left as a reason.
#[track_caller]
fn keeps_running(bench: &Bench, profile: &str, what: &str) {
    let facts = || {
        (
            running(bench),
            bench.rig.meta(bench.session),
            bench.log().len(),
        )
    };
    let before = facts();
    let said = bench.reseat(&["--using", profile, "--stop-unknown"]);
    assert!(matches!(said.code, Some(1 | 2)), "{profile}: {said:?}");
    assert!(said.text().contains(what), "{profile}, {what}: {said:?}");
    assert_eq!(facts(), before, "{profile} stops nothing: {said:?}");
}

/// S9, S10, S12.
#[test]
fn a_reseat_keeps_the_form_and_takes_the_files_of_the_new_account() {
    if skip() {
        return;
    }
    let bench = thin("thinmove");
    slim(&bench, WORKER, PAIR, "--slim=bare").accepted("a slim worker");
    let first = bench.start("claude", "b", 1);
    assert_slim(&bench, &first, ".claude-work", "bare", CORE);

    drop_core(&bench);
    keeps_running(&bench, "otherx", "slim-rules.md");
    write_core(&bench, EDITED);

    bench.end_worker();
    had_a_turn(
        &bench,
        ".claude-work",
        &worker_row(&bench, "harness_session"),
    );
    bench
        .reseat(&["--using", "otherx"])
        .accepted("another profile on another account");
    let moved = bench.start("claude", "a", 2);
    assert_eq!(moved.values(&["--model"]), ["other"], "{moved:?}");
    assert_slim(&bench, &moved, ".claude", "bare", EDITED);
    assert_eq!(slim_rows(&bench), ["slim.spawned.0=bare"]);
}

/// S12: the way back, alone and together with a profile. Alone it stays on the account, so the
/// client opens the same conversation.
#[test]
fn no_slim_starts_the_seat_in_its_normal_form() {
    if skip() {
        return;
    }
    let both = ["--using", "otherx", "--no-slim"];
    for (session, choice, side, model) in [
        ("thinback", &both[2..], "b", "fable"),
        ("thinother", &both[..], "a", "other"),
    ] {
        let bench = thin(session);
        slim(&bench, WORKER, PAIR, "--slim").accepted("a slim worker");
        let first = bench.start("claude", "b", 1);
        assert_slim(&bench, &first, ".claude-work", "on", CORE);
        let id = first.values(&["--session-id"]).concat();
        had_a_turn(&bench, ".claude-work", &id);
        bench.end_worker();
        bench.reseat(choice).accepted("the normal form");
        // Side `b` had the first start of the worker, side `a` the one of the lead.
        let normal = bench.start("claude", side, 2);
        assert_normal(&normal);
        assert_eq!(normal.values(&["--model"]), [model], "{normal:?}");
        if side == "b" {
            assert_eq!(normal.values(&["--resume"]), [id.as_str()], "{normal:?}");
        }
        assert_eq!(slim_rows(&bench), Vec::<String>::new());
        let shown = listed(&bench, WORKER);
        assert!(!shown.contains("slim"), "{shown}");
        assert_eq!(member(&bench, WORKER), None);
    }
}

/// S12, S15, X11.
#[test]
fn a_move_to_a_client_without_a_slim_form_refuses_before_the_stop_and_names_the_way_out() {
    if skip() {
        return;
    }
    let bench = with_grok("thinaway");
    slim(&bench, WORKER, PAIR, "--slim").accepted("a slim worker");
    let first = bench.start("claude", "b", 1);
    assert_slim(&bench, &first, ".claude-work", "on", CORE);
    for what in ["--no-slim", "Claude", "Codex"] {
        keeps_running(&bench, "grokx", what);
    }
}

/// S13, and S2 for the words behind two dashes: they stay part of the task.
#[test]
fn a_retired_slim_seat_leaves_nothing_on_its_slot() {
    if skip() {
        return;
    }
    let bench = thin("thinretire");
    slim(&bench, WORKER, PAIR, "--slim").accepted("a slim worker");
    let first = bench.start("claude", "b", 1);
    assert_slim(&bench, &first, ".claude-work", "on", CORE);
    let session = format!("@{}", bench.session);
    let reason = "the test is done with it";
    bench
        .human(&[&session, "retire", WORKER, "--drop-owed", reason])
        .accepted("a retire");
    assert_eq!(slim_rows(&bench), Vec::<String>::new());

    let task = "--slim is a word of this task";
    spawn(&bench, &[WORKER, "--using", PAIR, "--", task]).accepted("a normal worker");
    assert_eq!(
        worker_row(&bench, "seat"),
        WORKER,
        "SETUP: on the same slot"
    );
    assert_normal(&bench.start("claude", "b", 2));
    assert_eq!(slim_rows(&bench), Vec::<String>::new());
}

/// S10: the row moves with the session, and the text of the next start names the new one.
#[test]
fn a_renamed_session_keeps_its_slim_worker() {
    if skip() {
        return;
    }
    let bench = thin("thinbefore");
    slim(&bench, WORKER, PAIR, "--slim").accepted("a slim worker");
    let first = bench.start("claude", "b", 1);
    assert_slim(&bench, &first, ".claude-work", "on", CORE);
    bench
        .human(&["rename", bench.session, "thinafter"])
        .accepted("a new name");
    let bench = Bench {
        rig: bench.rig,
        session: "thinafter",
    };
    assert_eq!(slim_rows(&bench), ["slim.spawned.0=on"]);
    bench.end_worker();
    bench.relaunch().accepted("the next start");
    let again = bench.start("claude", "b", 2);
    assert_slim(&bench, &again, ".claude-work", "on", CORE);
    let told = again.values(&["--append-system-prompt"]).concat();
    assert!(
        told.contains("sessions/thinafter/ask") && !told.contains("sessions/thinbefore"),
        "the helpers of the new session: {told}"
    );
}

#[path = "slim_codex_spawn_spec.rs"]
mod slim_codex_spawn_spec;
