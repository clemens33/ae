//! A resumed conversation gets one turn only for work it owes. Inspect the fake's actual input.
use super::super::codexfast_spec::{ID, log_argv, logged, register_conversation, spawn};
use super::*;
use crate::codexfake::{Question, taken};
use std::fs;

const NAME: &str = "resumeseat";

fn head(rig: &Rig) -> String {
    format!(
        "⟦ae:ctx⟧\nae: this conversation was resumed. You are agent lead (slot main) of session {NAME}, and the helpers in {}/ are your own.",
        rig.dir(NAME).display()
    )
}

const CUT: &str = "Your last turn was cut: check what its command already did before you go on.";

fn fake(rig: &Rig, question: Question) {
    let plan = Plan {
        starting: Duration::ZERO,
        late: Duration::ZERO,
        question,
        ..Plan::KNOWN
    };
    install(&rig.scratch.join("codex"), &rig.scratch, plan);
}

fn registered() -> Rig {
    registered_with("[profiles]")
}

fn registered_with(profiles: &str) -> Rig {
    let rig = Rig::new(NAME, &["codex"], None);
    rig.without_chat();
    native(&rig, "codex");
    edit(&rig, "[profiles]", profiles);
    fake(&rig, Question::Never);
    start(&rig, NAME);
    register_conversation(&rig, NAME, ".codex", "main");
    stop(&rig, NAME);
    rig
}

fn resume(rig: &Rig) {
    fake(rig, Question::Never);
    start(rig, NAME);
    assert_eq!(recorded(rig, NAME, "harness_session.main="), ID);
}

fn ask(rig: &Rig) -> String {
    let dir = rig.dir(NAME);
    let uuid = recorded(rig, NAME, "session_id=");
    let (bob, lead) = (["bob", "worker.0"], ["lead", "main"]);
    let row = between([NAME, &uuid], "ask", 1, bob, lead);
    ae::store::open(&dir).append_event(&row).expect("ask");
    block(&dir, &format!("{} from bob", id(1)))
}

fn cut(rig: &Rig) {
    let uuid = recorded(rig, NAME, "session_id=");
    let seat = ae::effort_journal::DiscardSeat {
        session: NAME,
        session_id: &uuid,
        slot: "main",
        agent: "lead",
    };
    let now = ae::time::Timestamp::now();
    let row = ae::effort_journal::line(now, &seat, "turn-cut", "", ae::conversation::CUT_WORDS);
    ae::store::open(&rig.dir(NAME))
        .append_event(&format!("{row}\n"))
        .expect("cut");
}

fn one(rig: &Rig) -> String {
    let body = turn(&rig.scratch);
    let turns = taken(&rig.scratch);
    let count = turns.iter().filter(|s| s.starts_with("turn ")).count();
    assert_eq!(count, 1, "{turns:?}");
    assert!(!body.contains("do not start any work"), "{body}");
    assert!(!body.contains("_register-sid main once"), "{body}");
    fs::remove_file(rig.scratch.join("codex.turn")).expect("consume the turn");
    body
}

#[test]
fn a_recorded_id_with_a_missing_rollout_still_needs_registration() {
    if skip() {
        return;
    }
    let rig = registered();
    fs::remove_dir_all(rig.scratch.join(".codex/sessions")).expect("lose the rollout");
    fake(&rig, Question::Never);
    start(&rig, NAME);
    let fallback = turn(&rig.scratch);
    assert!(fallback.contains("_register-sid main once"), "{fallback}");
    assert!(fallback.contains("do not start any work"), "{fallback}");
}

#[test]
fn an_exact_codex_is_silent_even_at_a_cut_then_names_it_with_an_ask() {
    if skip() {
        return;
    }
    let rig = registered();
    for interrupted in [false, true] {
        if interrupted {
            cut(&rig);
        }
        resume(&rig);
        assert!(taken(&rig.scratch).is_empty(), "{:?}", taken(&rig.scratch));
        stop(&rig, NAME);
    }
    resume(&rig);
    relaunch(&rig, NAME);
    assert!(taken(&rig.scratch).is_empty());
    stop(&rig, NAME);
    let request = ask(&rig);
    resume(&rig);
    assert_eq!(one(&rig), format!("{} {request} {CUT}", head(&rig)));
}

#[test]
fn a_new_render_is_owed_until_submit_and_shares_one_turn_with_the_ask() {
    if skip() {
        return;
    }
    let rig = registered();
    let stamp = || recorded(&rig, NAME, "instructions.main=");
    let before = stamp();
    let changed = "Count the blue doors twice.";
    let prompt = format!("[prompt]\ninstructions = {changed}\n[profiles]");
    edit(&rig, "[profiles]", &prompt);
    fake(&rig, Question::AfterPaste);
    start(&rig, NAME);
    assert!(taken(&rig.scratch).iter().any(|s| s.starts_with("paste ")));
    assert!(!rig.scratch.join("codex.turn").exists());
    assert_eq!(stamp(), before, "no proven submit");
    stop(&rig, NAME);
    resume(&rig);
    let update = one(&rig);
    let update_head = format!("{}\n\nINSTRUCTIONS UPDATE (ae ", head(&rig));
    assert!(update.starts_with(&update_head), "{update}");
    assert!(update.contains(changed), "{update}");
    assert_ne!(stamp(), before);
    stop(&rig, NAME);
    resume(&rig);
    assert!(taken(&rig.scratch).is_empty());
    stop(&rig, NAME);
    edit(&rig, changed, "Count the green doors twice.");
    let request = ask(&rig);
    cut(&rig);
    resume(&rig);
    let all = one(&rig);
    let intro = head(&rig);
    let prefix = format!("{intro} {request} {CUT}\n\nINSTRUCTIONS UPDATE (ae ");
    assert!(all.starts_with(&prefix), "{all}");
    assert!(all.contains("Count the green doors twice."), "{all}");
}

fn capture_claude(rig: &Rig) -> std::path::PathBuf {
    let file = native(rig, "claude");
    let script = fs::read_to_string(&file).expect("fake");
    let log = rig.scratch.join("typed");
    let capture = format!(
        "open(my $keys, '>>', '{}') or die; while (sysread(STDIN,my $key,1)) {{ syswrite($keys,$key); }}",
        log.display()
    );
    let script = edit_once(&script, r#"join(" ", @ARGV)"#, r#"join("\0", @ARGV), "\0""#);
    fs::write(
        &file,
        edit_once(&script, "while (1) { sleep 1; }", &capture),
    )
    .expect("record input");
    file
}

fn submitted(log: &std::path::Path) -> String {
    evidence("Claude submit", || {
        let text = fs::read_to_string(log).map_err(|why| why.to_string())?;
        let body = text.replace('\r', "\n");
        if body.ends_with('\n') {
            Ok(body)
        } else {
            Err(body)
        }
    })
}

const OFF: &str = "--system-prompt-snapshot off";

fn change_prompt(rig: &Rig) {
    edit(
        rig,
        "[profiles]",
        "[prompt]\ninstructions = Always count twice.\n[profiles]",
    );
}

fn snapshot_start(rig: &Rig, session: &str, id: &str, setting: &str) -> String {
    fs::write(&rig.launched, "").expect("fresh receipt");
    start(rig, session);
    let argv = rig.launch_argv();
    let words: Vec<_> = argv.split('\0').collect();
    assert!(words.contains(&"--append-system-prompt"), "{argv}");
    let count = argv.matches("--system-prompt-snapshot").count();
    assert_eq!(count, usize::from(!setting.is_empty()), "{words:?}");
    let wanted = setting.replace(' ', "\0");
    assert!(argv.contains(&wanted), "{words:?}");
    if id.is_empty() {
        assert!(words.contains(&"--session-id"), "{argv}");
    } else {
        assert!(argv.contains(&format!("--resume\0{id}\0")), "{argv}");
    }
    argv
}

fn snapshot_stopped(name: &str, setting: &str, release: &str) -> (Rig, String) {
    let rig = Rig::new(name, &["claude"], None);
    rig.without_chat();
    let script = capture_claude(&rig);
    if !setting.is_empty() {
        let end = format!("{}\"", script.display());
        edit(&rig, &end, &format!("{} {setting}\"", script.display()));
    }
    crate::deadtool::claude_release(&rig.bin.join("claude"), release);
    snapshot_start(&rig, name, "", setting);
    let id = recorded(&rig, name, "harness_session.main=");
    let project = fs::canonicalize(&rig.project).expect("project");
    plant_transcript(&rig.scratch.join(".claude"), &project, &id);
    stop(&rig, name);
    (rig, id)
}

#[test]
fn claudesnap163_an_exact_restart_uses_the_current_prompt() {
    if skip() {
        return;
    }
    let name = "snapfirst";
    let (rig, id) = snapshot_stopped(name, "", "2.1.267");
    snapshot_start(&rig, name, &id, "");
    stop(&rig, name);
    change_prompt(&rig);
    let resumed = snapshot_start(&rig, name, &id, OFF);
    assert!(resumed.contains("Always count twice."), "{resumed}");
    assert_eq!(fs::read(rig.scratch.join("typed")).expect("quiet"), b"");
    stop(&rig, name);
    snapshot_start(&rig, name, &id, OFF);
}

#[test]
fn claudesnap163_an_older_conversation_has_no_proof_of_its_first_prompt() {
    if skip() {
        return;
    }
    let name = "snaplegacy";
    let (rig, id) = snapshot_stopped(name, "", "2.1.358");
    fs::remove_file(rig.dir(name).join("policy.main")).expect("remove start proof");
    snapshot_start(&rig, name, &id, OFF);
}

#[test]
fn claudesnap163_a_stopped_rename_tells_the_same_conversation_its_new_folder() {
    if skip() {
        return;
    }
    let name = "snapold";
    let (rig, id) = snapshot_stopped(name, "", "2.1.267");
    let new = "snapnew";
    stopwork_spec::command(&rig, &["rename", name, "snapmiddle"]);
    stopwork_spec::command(&rig, &["rename", "snapmiddle", new]);
    let resumed = snapshot_start(&rig, new, &id, OFF);
    assert!(
        resumed.contains(&rig.dir(new).display().to_string()),
        "{resumed}"
    );
    assert!(!resumed.contains("snapmiddle"), "{resumed}");
    assert!(resumed.contains(&format!("Session: {new}.")), "{resumed}");
    let typed = fs::read(rig.scratch.join("typed")).expect("quiet rename");
    assert!(typed.is_empty());
}

#[test]
fn claudesnap163_the_profile_owns_its_snapshot_setting_on_an_exact_resume() {
    if skip() {
        return;
    }
    let on = "--system-prompt-snapshot on";
    let off = "--system-prompt-snapshot=off";
    for (name, version, setting, handed) in [
        ("snapon", "2.1.358", on, false),
        ("snapoff", "2.1.358", off, true),
        ("snapoldbin", "2.1.266", "", true),
        ("snapunknown", "", "", false),
    ] {
        let (rig, id) = snapshot_stopped(name, setting, version);
        if setting == on {
            snapshot_start(&rig, name, &id, on);
            stop(&rig, name);
            assert_eq!(fs::read(rig.scratch.join("typed")).expect("quiet"), b"");
        }
        let before = recorded(&rig, name, "instructions.main=");
        change_prompt(&rig);
        snapshot_start(&rig, name, &id, setting);
        let log = rig.scratch.join("typed");
        if handed {
            assert_ne!(recorded(&rig, name, "instructions.main="), before);
            assert!(fs::read(log).expect("quiet seat").is_empty());
        } else {
            let turn = submitted(&log);
            assert_eq!(turn.matches("Always count twice.").count(), 1, "{turn}");
            assert_eq!(turn.matches("INSTRUCTIONS UPDATE").count(), 1, "{turn}");
            if version.is_empty() {
                stop(&rig, name);
                assert_ne!(recorded(&rig, name, "instructions.main="), before);
                let bin = rig.bin.join("claude");
                let shim = fs::read_to_string(&bin).expect("version shim");
                let newer = shim.replace(" (Claude Code)", "2.1.358 (Claude Code)");
                fs::write(&bin, newer).expect("upgrade");
                snapshot_start(&rig, name, &id, OFF);
            }
        }
    }
}

#[test]
fn claude_receives_the_ask_at_the_pane_on_an_exact_resume() {
    if skip() {
        return;
    }
    let (rig, sid) = snapshot_stopped(NAME, "", "2.1.358");
    let log = rig.scratch.join("typed");
    change_prompt(&rig);
    start(&rig, NAME);
    stop(&rig, NAME);
    assert_eq!(fs::read(&log).expect("quiet Claude"), b"");
    let request = ask(&rig);
    start(&rig, NAME);
    assert_eq!(recorded(&rig, NAME, "harness_session.main="), sid);
    let typed = submitted(&log);
    let reminder = format!("{} {request}", head(&rig));
    assert!(typed.contains(&reminder), "{typed}");
    assert_eq!(typed.matches(request.as_str()).count(), 1, "{typed}");
}

fn spawned() -> Rig {
    let rig = Rig::new(NAME, &["claude", "codex"], None);
    rig.without_chat();
    native(&rig, "claude");
    let script = native(&rig, "codex");
    fake(&rig, Question::Never);
    log_argv(&rig, &script);
    start(&rig, NAME);
    let sid = recorded(&rig, NAME, "harness_session.main=");
    let project = fs::canonicalize(&rig.project).expect("project");
    plant_transcript(&rig.scratch.join(".claude"), &project, &sid);
    let out = spawn(
        &rig,
        NAME,
        &["w1", "--using", "codex", "--", "Answer READY once."],
    );
    assert!(out.status.success(), "{out:?}");
    logged(&rig, "Answer READY once.");
    register_conversation(&rig, NAME, ".codex", "spawned.0");
    stop(&rig, NAME);
    rig
}

fn resume_worker(rig: &Rig, name: &str) {
    fs::write(&rig.launched, "").expect("fresh argv log");
    fake(rig, Question::Never);
    log_argv(rig, &rig.scratch.join("codex"));
    start(rig, name);
    logged(rig, &format!("resume {ID}"));
    assert_eq!(recorded(rig, name, "harness_session.spawned.0="), ID);
}

#[test]
fn a_spawned_codex_with_a_brief_stays_silent_across_two_restarts() {
    if skip() {
        return;
    }
    let rig = spawned();
    let stamp = || recorded(&rig, NAME, "instructions.spawned.0=");
    let before = stamp();
    for _ in 0..2 {
        resume_worker(&rig, NAME);
        assert!(taken(&rig.scratch).is_empty(), "{:?}", taken(&rig.scratch));
        assert_eq!(stamp(), before);
        stop(&rig, NAME);
    }
}

fn watch(rig: &Rig) {
    edit(rig, "watchdog = false", "watchdog = true");
    ae::meta::rewrite(&rig.dir(NAME), "watchdog", Some("true")).expect("watch on");
}

fn resume_watched(rig: &Rig, name: &str) {
    let mut launch = rig.launch_command_no_autostart(&["--local", name]);
    let out = launch.output().expect("resume");
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn a_spawned_codex_gets_one_short_line_for_two_stopped_renames() {
    if skip() {
        return;
    }
    let rig = spawned();
    let new = "renamedseat";
    let before = recorded(&rig, NAME, "instructions.spawned.0=");
    watch(&rig);
    stopwork_spec::command(&rig, &["rename", NAME, "halfway"]);
    stopwork_spec::command(&rig, &["rename", "halfway", new]);
    fs::write(&rig.launched, "").expect("fresh argv log");
    fake(&rig, Question::Never);
    log_argv(&rig, &rig.scratch.join("codex"));
    resume_watched(&rig, new);
    logged(&rig, &format!("resume {ID}"));
    assert!(taken(&rig.scratch).is_empty(), "{:?}", taken(&rig.scratch));
    let daemon = stopwork_spec::verdicts(&rig, &rig.dir(new), 2);
    evidence("Codex rename notice", || {
        let rows = crate::relay_chat_spec::events(&rig.dir(new));
        rows.iter()
            .any(|row| row.action == "rename" && row.target_slot.value() == Some("spawned.0"))
            .then_some(())
            .ok_or_else(|| "no rename row for spawned.0".to_owned())
    });
    drop(daemon);
    let rows = crate::relay_chat_spec::events(&rig.dir(new));
    // The Claude fake on main reports no Claude version, so it can owe a notice too.
    let mut seats: Vec<_> = rows
        .iter()
        .filter(|row| row.action == "rename")
        .map(|row| row.target_slot.value())
        .collect();
    seats.sort_unstable();
    assert!(
        matches!(
            seats.as_slice(),
            [Some("spawned.0")] | [Some("main"), Some("spawned.0")]
        ),
        "{seats:?}"
    );
    let body = one(&rig);
    let folder = rig.dir(new);
    let chain = format!("session renamed: {NAME} -> {new}.");
    assert!(body.contains(&chain), "{body}");
    assert!(body.contains(folder.to_string_lossy().as_ref()), "{body}");
    assert!(body.contains("other instructions are unchanged"), "{body}");
    assert!(!body.contains("INSTRUCTIONS UPDATE"), "{body}");
    assert!(!body.contains("Answer READY once."), "{body}");
    let after = recorded(&rig, new, "instructions.spawned.0=");
    assert_ne!(before.rsplit(':').next(), after.rsplit(':').next());
    stop(&rig, new);
    fake(&rig, Question::Never);
    resume_watched(&rig, new);
    drop(stopwork_spec::verdicts(&rig, &rig.dir(new), 2));
    assert!(taken(&rig.scratch).is_empty(), "{:?}", taken(&rig.scratch));
}

#[test]
fn a_spawned_codex_renamed_while_stopped_with_watchdog_off_gets_the_new_instructions_once() {
    if skip() {
        return;
    }
    for watched in [false, true] {
        let rig = spawned();
        let new = "renamedseat";
        if watched {
            watch(&rig);
        }
        stopwork_spec::command(&rig, &["rename", NAME, new]);
        ae::meta::rewrite(&rig.dir(new), "watchdog", Some("false")).expect("watch off");
        resume_worker(&rig, new);
        let rows = crate::relay_chat_spec::events(&rig.dir(new));
        assert_eq!(rows.iter().any(|r| r.action == "rename"), watched);
        let body = one(&rig);
        let worker = format!("You are agent w1 (slot spawned.0) of session {new}");
        assert!(body.contains(&worker), "{body}");
        assert!(body.contains("INSTRUCTIONS UPDATE (ae "), "{body}");
        assert!(!body.contains("Answer READY once."), "{body}");
        stop(&rig, new);
        resume_worker(&rig, new);
        assert!(taken(&rig.scratch).is_empty(), "{:?}", taken(&rig.scratch));
    }
}

#[test]
fn an_open_ask_goes_before_the_watchdog_line_on_a_stopped_rename() {
    if skip() {
        return;
    }
    let rig = registered();
    ask(&rig);
    let new = "askedseat";
    watch(&rig);
    stopwork_spec::command(&rig, &["rename", NAME, new]);
    fake(&rig, Question::Never);
    resume_watched(&rig, new);
    let body = one(&rig);
    assert!(body.contains(&format!("of session {new},")), "{body}");
    assert!(body.contains(&id(1)), "{body}");
    assert!(!body.contains("INSTRUCTIONS UPDATE"), "{body}");
    drop(stopwork_spec::verdicts(&rig, &rig.dir(new), 2));
    let notice = turn(&rig.scratch);
    let chain = format!("session renamed: {NAME} -> {new}.");
    assert!(notice.contains(&chain), "{notice}");
    assert!(notice.contains("instructions are unchanged"), "{notice}");
}

#[test]
fn a_stopped_rename_cannot_hide_a_prompt_change_from_a_resuming_codex() {
    if skip() {
        return;
    }
    let rig = registered();
    let new = "changedseat";
    let changed = "Count every door in the west wing.";
    let prompt = format!("[prompt]\ninstructions = {changed}\n[profiles]");
    watch(&rig);
    stopwork_spec::command(&rig, &["rename", NAME, new]);
    edit(&rig, "[profiles]", &prompt);
    fake(&rig, Question::Never);
    resume_watched(&rig, new);
    assert_eq!(recorded(&rig, new, "harness_session.main="), ID);
    drop(stopwork_spec::verdicts(&rig, &rig.dir(new), 2));
    let body = one(&rig);
    assert!(body.contains("INSTRUCTIONS UPDATE (ae "), "{body}");
    assert!(body.contains(changed), "{body}");
    let rows = crate::relay_chat_spec::events(&rig.dir(new));
    assert!(rows.iter().all(|row| row.action != "session-notice"));
}

/// The `ae list` row of the seat `agent`.
fn row_of(rig: &Rig, agent: &str) -> String {
    let listed = stopwork_spec::command(rig, &["list"]);
    let row = listed
        .lines()
        .find(|line| line.split_whitespace().next() == Some(agent));
    row.unwrap_or_else(|| panic!("no row of {agent}: {listed}"))
        .to_owned()
}

/// smalls177 (S4): the short line of a watched rename tells the agent all that changed, so the
/// seat is not stale.
#[test]
fn smalls177_a_short_rename_line_leaves_a_codex_seat_current() {
    if skip() {
        return;
    }
    let rig = spawned();
    let new = "renamedseat";
    watch(&rig);
    stopwork_spec::command(&rig, &["rename", NAME, new]);
    fs::write(&rig.launched, "").expect("fresh argv log");
    fake(&rig, Question::Never);
    log_argv(&rig, &rig.scratch.join("codex"));
    resume_watched(&rig, new);
    logged(&rig, &format!("resume {ID}"));
    let daemon = stopwork_spec::verdicts(&rig, &rig.dir(new), 2);
    evidence("Codex rename notice", || {
        let rows = crate::relay_chat_spec::events(&rig.dir(new));
        rows.iter()
            .any(|row| row.action == "rename" && row.target_slot.value() == Some("spawned.0"))
            .then_some(())
            .ok_or_else(|| "no rename row for spawned.0".to_owned())
    });
    drop(daemon);
    let body = one(&rig);
    assert!(body.contains("other instructions are unchanged"), "{body}");
    let row = row_of(&rig, "w1");
    assert!(!row.contains("instructions"), "{row}");
}

/// smalls177 (S4) control: a prompt that changed with the name stays stale after its update.
#[test]
fn smalls177_a_prompt_changed_with_a_rename_leaves_a_codex_seat_stale() {
    if skip() {
        return;
    }
    let rig = spawned();
    let new = "renamedseat";
    stopwork_spec::command(&rig, &["rename", NAME, new]);
    change_prompt(&rig);
    resume_worker(&rig, new);
    let body = one(&rig);
    assert!(body.contains("INSTRUCTIONS UPDATE (ae "), "{body}");
    assert!(body.contains("Always count twice."), "{body}");
    let row = row_of(&rig, "w1");
    assert!(row.contains("instructions stale"), "{row}");
}

/// smalls177 (S4): with `off` Claude runs the prompt that this start hands it, so the resume
/// leaves no older text behind. A text that was pasted stays in the conversation.
#[test]
fn smalls177_a_claude_seat_resumed_with_off_is_stale_only_after_a_paste() {
    if skip() {
        return;
    }
    for pasted in [false, true] {
        let name = if pasted { "offpaste" } else { "offquiet" };
        let (rig, id) = snapshot_stopped(name, "", "2.1.358");
        if pasted {
            let proof = rig.dir(name).join("policy.main");
            let clean = fs::read_to_string(&proof).expect("the start proof");
            let seen = format!("\nexposed={}:kept\n", "b".repeat(64));
            let marked = clean.replace("\nexposed=\n", &seen);
            assert_ne!(clean, marked, "SETUP: an empty list: {clean}");
            fs::write(&proof, marked).expect("SETUP: a landed paste");
        }
        change_prompt(&rig);
        let resumed = snapshot_start(&rig, name, &id, OFF);
        assert!(resumed.contains("Always count twice."), "{resumed}");
        let row = row_of(&rig, &recorded(&rig, name, "seat.main="));
        if pasted {
            assert!(row.contains("instructions stale"), "{row}");
        } else {
            assert!(!row.contains("instructions"), "{row}");
        }
    }
}

// Each footerless launch waits 30 seconds. Keep each route within the 60 second test budget.
#[test]
fn a_restart_restores_the_original_instructions_after_an_unconfirmed_update() {
    rollback(false);
}

#[test]
fn a_relaunch_restores_the_original_instructions_after_an_unconfirmed_update() {
    rollback(true);
}

fn rollback(in_place: bool) {
    if skip() {
        return;
    }
    let original = "Count only the silver doors.";
    let changed = "Count only the brass doors.";
    let rig = registered_with(&format!("[prompt]\ninstructions = {original}\n[profiles]"));
    let stamp = || recorded(&rig, NAME, "instructions.main=");
    let before = stamp();
    edit(&rig, original, changed);
    let plan = Plan {
        footerless: true,
        ..Plan::KNOWN
    };
    install(&rig.scratch.join("codex"), &rig.scratch, plan);
    start(&rig, NAME);
    let sent = one(&rig);
    assert!(sent.contains(changed), "{sent}");
    assert_eq!(stamp(), before, "the tool took Enter but ae lacks proof");
    edit(&rig, changed, original);
    if in_place {
        fake(&rig, Question::Never);
        relaunch(&rig, NAME);
    } else {
        stop(&rig, NAME);
        resume(&rig);
    }
    assert_eq!(recorded(&rig, NAME, "harness_session.main="), ID);
    let correction = one(&rig);
    let prefix = format!("{}\n\nINSTRUCTIONS UPDATE (ae ", head(&rig));
    assert!(correction.starts_with(&prefix), "{correction}");
    assert!(
        correction.contains(original) && !correction.contains(changed),
        "{correction}"
    );
    stop(&rig, NAME);
    resume(&rig);
    assert!(taken(&rig.scratch).is_empty(), "{:?}", taken(&rig.scratch));
}
