//! Frozen acceptance: the way out that a refusal names keeps the agents'
//! conversations, also with `purge_agent_history = true`.
//!
//! Each test meets the real refusal, runs the command exactly as the text
//! gives it (plus `-f`, because a test answers no question) and looks at the
//! conversation file. The control ends a second session with a plain `ae end`
//! and shows that this fixture does lose its file.

use super::*;

const PURGED: &str = "0199c0de-aaaa-4890-abcd-ef0123456789";
const KEPT: &str = "0199c0de-bbbb-4890-abcd-ef0123456789";
const KEEP: &str = "--keep-history";
const PURGE: &str = "--purge-history";

type Said = (Option<i32>, String, String);

/// A rig whose config deletes the conversations at a plain end, with its tmux
/// server kept alive by a session that is not ae's.
fn purging(tag: &str) -> Rig {
    let rig = Rig::idle(tag);
    rig.without_chat();
    set_purge(&rig, true);
    bare_session(&rig, &rig.sock, "safeend-keeper");
    rig
}

/// Write the purge default into the `[workspace]` section that ends the config.
fn set_purge(rig: &Rig, purge: bool) {
    let config =
        std::fs::read_to_string(&rig.config).unwrap_or_else(|why| panic!("the rig config: {why}"));
    let mut lines: Vec<&str> = config
        .lines()
        .filter(|line| !line.starts_with("purge_agent_history"))
        .collect();
    let row = format!("purge_agent_history = {purge}");
    lines.push(&row);
    std::fs::write(&rig.config, format!("{}\n", lines.join("\n")))
        .unwrap_or_else(|why| panic!("the purge default: {why}"));
}

/// Launch `name` in `mode` and leave it running.
fn running(rig: &Rig, mode: &str, name: &str) {
    let (code, stdout, stderr) = rig.launch(&[mode, name]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    rig.wait_for_pane_command(name, "main", "sleep");
}

/// Launch `name` in `mode` and stop it.
fn stopped(rig: &Rig, mode: &str, name: &str) {
    running(rig, mode, name);
    stop(rig, name);
}

/// Give the main seat of `name` a claude conversation: the file and the rows
/// that name it.
fn conversation(rig: &Rig, name: &str, id: &str) -> PathBuf {
    let store = rig.scratch.join("claude-account");
    let work = store.join("projects/work");
    let file = work.join(format!("{id}.jsonl"));
    std::fs::create_dir_all(&work).unwrap_or_else(|why| panic!("the store: {why}"));
    std::fs::write(&file, "conversation sentinel\n")
        .unwrap_or_else(|why| panic!("the conversation: {why}"));
    let store = std::fs::canonicalize(store)
        .unwrap_or_else(|why| panic!("the canonical store: {why}"))
        .display()
        .to_string();
    for (key, value) in [
        ("agent_bin.main", "claude"),
        ("config_home.main", store.as_str()),
        ("harness_session.main", id),
    ] {
        ae::meta::rewrite(&rig.dir(name), key, Some(value))
            .unwrap_or_else(|why| panic!("a conversation row: {why:?}"));
    }
    file
}

/// The arguments of the first `ae end` that `text` names, as a user types them.
fn advised(text: &str) -> Vec<String> {
    let from = text
        .find("ae end ")
        .unwrap_or_else(|| panic!("no `ae end` in: {text}"));
    let command = &text[from + "ae ".len()..];
    let to = command
        .find([')', '`', '\'', ',', ';', '\n'])
        .unwrap_or(command.len());
    command[..to]
        .trim_end_matches('.')
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

fn run_advised(rig: &Rig, text: &str) -> Said {
    let mut args = advised(text);
    args.push("-f".to_owned());
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    public(rig, &args)
}

/// The control: in this state a plain end deletes the conversation.
fn plain_end_deletes(rig: &Rig, name: &str, file: &Path) {
    assert!(file.is_file(), "the control starts with its conversation");
    let (code, stdout, stderr) = public(rig, &["end", name, "-f"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(!rig.dir(name).exists(), "the control ended");
    assert!(
        !file.exists(),
        "a plain end must delete the conversation here, or the test proves nothing\n\
         stdout: {stdout}\nstderr: {stderr}"
    );
}

/// The refused resume of `name`: its text.
fn refused(rig: &Rig, mode: &str, name: &str) -> String {
    let (code, stdout, stderr) = rig.launch(&[mode, name]);
    assert_eq!(code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
    assert!(rig.dir(name).is_dir(), "a refusal deletes nothing");
    stderr
}

/// The advised command ends the session and the conversation is still there.
fn advice_keeps(rig: &Rig, name: &str, text: &str, file: &Path) {
    let (code, stdout, stderr) = run_advised(rig, text);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(!rig.dir(name).exists(), "the advised command ends it");
    assert!(
        file.is_file(),
        "the command that ae advised deleted the conversation.\nadvice: {text}\nstdout: {stdout}"
    );
    assert!(
        text.contains(&format!("ae end {name} {KEEP}")),
        "the advice names the flag: {text}"
    );
}

/// Whether `text` prints `path`, as the rig spells it or as the system does.
fn names_path(text: &str, path: &Path) -> bool {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    [path, canonical.as_path()]
        .iter()
        .any(|path| text.contains(&path.display().to_string()))
}

/// Whether the line of `text` that names `state` tells the reader to move it,
/// and names no way to delete it. Whole words only: `remove` is not `move`.
fn says_to_move(text: &str, state: &Path) -> bool {
    text.lines()
        .filter(|line| names_path(line, state))
        .any(|line| {
            let line = line
                .replace(&state.display().to_string(), " ")
                .to_ascii_lowercase();
            let words: Vec<&str> = line.split(|c: char| !c.is_ascii_alphabetic()).collect();
            words.contains(&"move")
                && !["remove", "delete", "erase", "rm"]
                    .iter()
                    .any(|word| words.contains(word))
        })
}

/// Control: the word check takes a move and no kind of removal.
#[test]
fn a_removal_is_no_move() {
    let state = Path::new("/state/sessions/one");
    for (text, moves) in [
        ("move /state/sessions/one out of the sessions folder", true),
        ("Move /state/sessions/one away by hand.", true),
        ("remove /state/sessions/one", false),
        ("move or delete /state/sessions/one", false),
        ("move it by hand", false),
        ("move it\nremove /state/sessions/one", false),
    ] {
        assert_eq!(says_to_move(text, state), moves, "{text}");
    }
}

/// A resume of a session whose recorded client is gone from the config.
#[test]
fn the_way_out_of_a_broken_pair_row_keeps_the_conversation() {
    if skip() {
        return;
    }
    let rig = purging("se-pair");
    for (name, id) in [("sePairCtl", PURGED), ("sePair", KEPT)] {
        stopped(&rig, "--local", name);
        ae::meta::rewrite(&rig.dir(name), "client.main", Some("ghost")).expect("a gone client");
        let text = refused(&rig, "--local", name);
        assert!(text.contains("'ghost'"), "the broken row refuses: {text}");
        let file = conversation(&rig, name, id);
        if id == PURGED {
            plain_end_deletes(&rig, name, &file);
        } else {
            advice_keeps(&rig, name, &text, &file);
        }
    }
}

/// A resume of a local session whose recorded folder is gone.
#[test]
fn the_way_out_of_a_missing_local_folder_keeps_the_conversation() {
    if skip() {
        return;
    }
    let rig = purging("se-local");
    let gone = rig.scratch.join("gone-folder");
    for (name, id) in [("seLocalCtl", PURGED), ("seLocal", KEPT)] {
        stopped(&rig, "--local", name);
        ae::meta::rewrite(&rig.dir(name), "work_dir", gone.to_str()).expect("a gone folder");
        let text = refused(&rig, "--local", name);
        assert!(names_path(&text, &gone), "the folder refuses: {text}");
        let file = conversation(&rig, name, id);
        if id == PURGED {
            plain_end_deletes(&rig, name, &file);
        } else {
            advice_keeps(&rig, name, &text, &file);
        }
    }
}

/// A launch of a RUNNING session whose record is from before the version row.
///
/// Running, because a stopped one never gets this advice: its resume meets the
/// solo check first, which says "doubtful roster metadata (missing schema=2)"
/// and names no end (`recorded_solo_identity` in `session_launch/overrides.rs`).
#[test]
fn the_way_out_of_an_old_record_keeps_the_conversation() {
    if skip() {
        return;
    }
    let rig = purging("se-old");
    for (name, id) in [("seOldCtl", PURGED), ("seOld", KEPT)] {
        running(&rig, "--local", name);
        for key in ["schema", ae::migrate::KEY] {
            ae::meta::rewrite(&rig.dir(name), key, None).expect("an old record");
        }
        let text = refused(&rig, "--local", name);
        assert!(text.contains(ae::migrate::KEY), "its age refuses: {text}");
        let file = conversation(&rig, name, id);
        if id == PURGED {
            plain_end_deletes(&rig, name, &file);
        } else {
            let moves = says_to_move(&text, &rig.dir(name));
            advice_keeps(&rig, name, &text, &file);
            assert!(
                moves,
                "the advice says what to move when the end finds no session id: {text}"
            );
        }
    }
}

/// The same record without a session id: `ae end` refuses it, so its text
/// names the one thing that works, and that keeps the conversation.
#[test]
fn an_old_record_without_an_id_is_moved_and_never_deleted() {
    if skip() {
        return;
    }
    let rig = purging("se-noid");
    let name = "seNoId";
    stopped(&rig, "--local", name);
    let file = conversation(&rig, name, KEPT);
    for key in ["schema", ae::migrate::KEY, "session_id"] {
        ae::meta::rewrite(&rig.dir(name), key, None).expect("an old record without an id");
    }
    let state = rig.dir(name);

    let (code, stdout, stderr) = public(&rig, &["end", name, "-f", KEEP]);
    assert_eq!(code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
    assert!(state.is_dir() && file.is_file(), "the refusal keeps both");
    assert!(
        says_to_move(&stderr, &state),
        "the refusal names the directory to move: {stderr}"
    );
    assert!(
        !stderr.contains("refresh or migrate"),
        "neither command writes a session id: {stderr}"
    );

    std::fs::rename(&state, rig.scratch.join("moved-state")).expect("the advised move");
    let (code, stdout, stderr) = rig.launch(&["--local", name]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(file.is_file(), "the conversation is still there");
}

/// A stopped `--worktree` session on a real repository.
fn worktree(rig: &Rig, name: &str) -> PathBuf {
    git_in(&rig.project, &["init", "-q"]);
    git_in(&rig.project, &["config", "user.email", "t@t"]);
    git_in(&rig.project, &["config", "user.name", "t"]);
    std::fs::write(rig.project.join("f"), "x\n")
        .unwrap_or_else(|why| panic!("a tracked file: {why}"));
    git_in(&rig.project, &["add", "-A"]);
    git_in(&rig.project, &["commit", "-qm", "base"]);
    stopped(rig, "--worktree", name);
    rig.home.join("worktrees").join(name)
}

/// A resume of a worktree session whose managed folder is gone. `ae end`
/// refuses there too, so the text names the folder and not the command.
#[test]
fn a_missing_managed_folder_is_restored_and_not_ended() {
    if skip() {
        return;
    }
    let rig = purging("se-git");
    let name = "seGit";
    let work = worktree(&rig, name);
    let file = conversation(&rig, name, KEPT);
    let aside = rig.scratch.join("aside");
    std::fs::rename(&work, &aside).expect("the folder goes");

    let text = refused(&rig, "--worktree", name);
    assert!(
        text.contains(&work.display().to_string()) && text.contains("restore that folder"),
        "the text names the folder and the remedy: {text}"
    );
    assert!(
        text.contains("ae end refuses too") && !text.contains(&format!("ae end {name}")),
        "the text does not send the user into a second refusal: {text}"
    );
    let (code, stdout, stderr) = public(&rig, &["end", name, "-f", KEEP]);
    assert_eq!(code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
    assert!(rig.dir(name).is_dir() && file.is_file(), "nothing is lost");

    std::fs::rename(&aside, &work).expect("the folder is restored");
    let (code, stdout, stderr) = public(&rig, &["end", name, "-f", KEEP]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(!rig.dir(name).exists() && file.is_file());
}

/// Every history choice of a first call: the purge default of the config, the
/// flag that was typed, and the flag that the re-run advice prints. A purge
/// that comes from the config prints none.
const CHOICES: [(bool, Option<&str>, Option<&str>); 4] = [
    (true, Some(KEEP), Some(KEEP)),
    (false, None, Some(KEEP)),
    (false, Some(PURGE), Some(PURGE)),
    (true, None, None),
];

/// End `name` with every choice while the end fails, and compare the command
/// that follows `lead` in the text with the choice of that call.
fn re_run_repeats_the_choice(rig: &Rig, name: &str, lead: &str, file: &Path) {
    for (purge, typed, printed) in CHOICES {
        set_purge(rig, purge);
        let mut args = vec!["end", name, "-f"];
        args.extend(typed);
        let (code, stdout, stderr) = public(rig, &args);
        assert_eq!(code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
        let command = stderr
            .lines()
            .find_map(|line| line.split_once(lead))
            .unwrap_or_else(|| panic!("no {lead:?} in: {stderr}"))
            .1;
        let words: Vec<&str> = command.split_whitespace().collect();
        assert!(words.contains(&name), "the command names it: {stderr}");
        let flags: Vec<&str> = words
            .into_iter()
            .filter(|word| [KEEP, PURGE].contains(word))
            .collect();
        assert_eq!(
            flags,
            printed.into_iter().collect::<Vec<_>>(),
            "purge={purge} typed={typed:?}: {stderr}"
        );
        assert!(rig.dir(name).is_dir() && file.is_file(), "nothing is lost");
    }
}

/// A commit that fails after the stop.
#[test]
fn the_re_run_advice_of_a_failed_commit_repeats_the_history_choice() {
    if skip() {
        return;
    }
    let rig = purging("se-rerun");
    let name = "seRerun";
    let work = worktree(&rig, name);
    let file = conversation(&rig, name, KEPT);
    let hooks = rig.project.join(".git/hooks");
    std::fs::create_dir_all(&hooks).expect("a hooks directory");
    let hook = hooks.join("pre-commit");
    std::fs::write(&hook, "#!/bin/sh\nexit 1\n").expect("a refusing hook");
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))
        .expect("an executable hook");
    std::fs::write(work.join("work.txt"), "session work\n").expect("uncommitted work");
    re_run_repeats_the_choice(&rig, name, "re-run: ", &file);
}

/// A record without a tmux server: the end refuses before the stop and names
/// the acknowledged form.
#[test]
fn the_assume_stopped_advice_repeats_the_history_choice() {
    if skip() {
        return;
    }
    let rig = purging("se-noserver");
    let name = "seNoServer";
    stopped(&rig, "--local", name);
    let file = conversation(&rig, name, KEPT);
    for key in ["tmux_server_kind", "tmux_server"] {
        ae::meta::rewrite(&rig.dir(name), key, None).expect("a record without a server");
    }
    re_run_repeats_the_choice(&rig, name, "acknowledge it is stopped: ", &file);
}
