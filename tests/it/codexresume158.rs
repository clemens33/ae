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

#[test]
fn claude_receives_the_ask_at_the_pane_on_an_exact_resume() {
    if skip() {
        return;
    }
    let rig = Rig::new(NAME, &["claude"], None);
    rig.without_chat();
    let file = native(&rig, "claude");
    let script = fs::read_to_string(&file).expect("fake");
    let log = rig.scratch.join("typed");
    let capture = format!(
        "open(my $keys, '>>', '{}') or die; while (sysread(STDIN,my $key,1)) {{ syswrite($keys,$key); }}",
        log.display()
    );
    fs::write(file, edit_once(&script, "while (1) { sleep 1; }", &capture)).expect("record input");
    start(&rig, NAME);
    let sid = recorded(&rig, NAME, "harness_session.main=");
    let project = fs::canonicalize(&rig.project).expect("project");
    plant_transcript(&rig.scratch.join(".claude"), &project, &sid);
    stop(&rig, NAME);
    edit(
        &rig,
        "[profiles]",
        "[prompt]\ninstructions = Count again.\n[profiles]",
    );
    start(&rig, NAME);
    stop(&rig, NAME);
    assert_eq!(fs::read(&log).expect("quiet Claude"), b"");
    let request = ask(&rig);
    start(&rig, NAME);
    assert_eq!(recorded(&rig, NAME, "harness_session.main="), sid);
    let typed = evidence("Claude submit", || {
        let text = fs::read_to_string(&log).map_err(|why| why.to_string())?;
        let body = text.replace('\r', "\n");
        if body.ends_with('\n') {
            Ok(body)
        } else {
            Err(body)
        }
    });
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
    drop(stopwork_spec::verdicts(&rig, &rig.dir(new), 2));
    let rows = crate::relay_chat_spec::events(&rig.dir(new));
    for row in rows.iter().filter(|row| row.action == "rename") {
        assert_eq!(row.target_slot.value(), Some("spawned.0"));
    }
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
