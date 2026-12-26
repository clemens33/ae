//! Frozen acceptance of the peer move: `ae reseat <orchestrator session> <its main
//! seat> --using <profile>` from the lead pair of another session, at a limit that
//! stands on the orchestrator's screen now.
//!
//! The fixture is the one of the peer restart. The orchestrator runs on the profile
//! `seat`; the profiles `spare` and `backup` are other models on the same login.

use super::*;
use ae::watchdog::{LimitStanding, limit_footer_idle, limit_notice, limit_standing};

const OTHER_UUID: &str = "0199c0de-dddd-4890-abcd-ef0123456789";
/// The screen of Claude at a limit that stands, as the real tool draws it.
const STANDS: &str = include_str!(
    "../../fixtures/claude-limit-menu/claude-limit-after-answer-2026-12-21-100col.txt"
);
const ENDED: &str =
    include_str!("../../fixtures/harness-state/shellmark/shell-ended-fullscreen-2.1.357-80x24.esc");
/// The last words of both screens.
const MODE_ROW: &str = "bypass permissions on (shift+tab to cycle)";
/// The rule for every caller and target that this move does not admit.
const OWN_ONLY: &str = "reseat works on the caller's own session only";

/// A running orchestrator on `seat`, and its conversation.
fn at_work(tag: &str) -> (Rig, String) {
    conversation_in(tag, "claude", |command| {
        format!(
            "\"{command} --model claude-opus-5\"\nspare = \"{command} --model claude-sonnet-5\"\n\
             backup = \"{command} --model claude-haiku-5\""
        )
    })
}

fn at_limit(tag: &str) -> (Rig, String) {
    let (rig, id) = at_work(tag);
    shows_limit(&rig);
    (rig, id)
}

fn shows_limit(rig: &Rig) {
    shows(rig, STANDS, MODE_ROW);
    let drawn = screen(rig);
    assert!(
        limit_footer_idle(&drawn, "claude"),
        "SETUP: a limit that stands: {drawn}"
    );
}

/// An idle screen with the limit of an earlier turn: a later turn has ended since. It
/// is the last one of the capture alone, because ae reads a limit only near the box.
fn shows_old_limit(rig: &Rig) {
    let later: Vec<&str> = ENDED.lines().skip(13).collect();
    assert!(
        later[0].contains("Background command") && later[4].contains("Crunched"),
        "SETUP: the last turn: {later:?}"
    );
    let frame = format!("{LIMITED}\n\n{}", later.join("\n"));
    shows(rig, &frame, MODE_ROW);
    let drawn = screen(rig);
    assert!(
        limit_notice(&drawn, "claude").is_some(),
        "SETUP: a limit is in view: {drawn}"
    );
    assert!(
        limit_standing(&drawn, "claude") != LimitStanding::Stands
            && !limit_footer_idle(&drawn, "claude"),
        "SETUP: it stands no more: {drawn}"
    );
    assert_eq!(
        ae::harness_state::classify(&drawn, ae::tool::ToolKind::Claude),
        ae::harness_state::HarnessState::Idle,
        "SETUP: an idle seat: {drawn}"
    );
}

/// The command for the orchestrator's main seat, with `tail` behind the names.
fn reseat(rig: &Rig, pane: &str, tail: &[&str]) -> Out {
    let name = row(rig, "seat.main");
    run(
        rig,
        Some(pane),
        &[&["reseat", ROLE, name.as_str()][..], tail].concat(),
    )
}

fn reseat_child(rig: &Rig, pane: &str, to: &str) -> OwnedChild {
    let name = row(rig, "seat.main");
    command(rig, Some(pane), &["reseat", ROLE, &name, "--using", to])
        .spawn()
        .expect("a lead")
}

fn ended(child: OwnedChild) -> Out {
    said(&child.wait_with_output().expect("the command ends"))
}

/// Nothing was stopped, moved or told: the first tool runs on in its profile.
fn stays(rig: &Rig, pid: &str, why: &str) {
    tool_lives(rig, 1, why);
    assert_eq!(tool_pid(rig), pid, "{why}: the same tool");
    assert_eq!(row(rig, "profile.main"), "seat", "{why}: the same profile");
    assert!(
        notices(rig).is_empty(),
        "{why}: no notice: {:?}",
        notices(rig)
    );
}

fn denied<'a>(out: &'a Out, why: &str) -> &'a str {
    assert!(
        out.0.is_some_and(|code| code != 0),
        "{why}: a refusal: {}",
        words(out)
    );
    &out.2
}

/// The refusal at a limit that does not stand: one line and no other. It denies that
/// a limit stands there now, and it names the command that is right then.
fn no_standing_limit(out: &Out, why: &str) {
    let line = refused(out);
    assert!(
        has_word(&line.to_lowercase(), &["limit"])
            && has_word(&line.to_lowercase(), &["no", "not", "none", "old"]),
        "{why}: the line says that no limit stands: {line}"
    );
    assert!(
        line.contains("ae orchestrator --restart"),
        "{why}: the line names the restart: {line}"
    );
}

fn journal_lines(rig: &Rig) -> Vec<String> {
    fs::read_to_string(journal(rig))
        .expect("the orchestrator's journal")
        .lines()
        .map(ToOwned::to_owned)
        .collect()
}

/// How many journal rows and notices there are before a move.
fn told_so_far(rig: &Rig) -> (usize, usize) {
    (journal_lines(rig).len(), notices(rig).len())
}

/// One row that the move added, and one new notice, each say who ordered it, that the
/// reason was the limit, and a word of each group in `result`.
fn move_is_told(rig: &Rig, before: (usize, usize), name: &str, result: &[&[&str]]) {
    let tells = |text: &str| {
        let lower = text.to_lowercase();
        names(rig, text, name)
            && has_word(&lower, &["limit"])
            && result.iter().all(|group| has_word(&lower, group))
    };
    let added: Vec<Event> = journal_lines(rig)[before.0..]
        .iter()
        .map(|line| Event::parse_line(line).expect("a readable journal row"))
        .filter(|event| event.action != "chat")
        .collect();
    assert!(
        added.iter().any(|event| tells(&format!("{event:?}"))),
        "one new row with {name}, the limit and {result:?}: {added:#?}"
    );
    let told = notices(rig);
    assert_eq!(told.len(), before.1 + 1, "one notice: {told:?}");
    let last = told.last().expect("a notice");
    assert!(
        tells(last),
        "the notice names {name}, the limit and {result:?}: {last}"
    );
}

/// Both seats of a lead pair may do it. The orchestrator moves in place and goes on
/// in its conversation.
#[test]
fn a_lead_and_a_colead_of_another_session_move_the_orchestrator_at_its_limit() {
    let (rig, id) = at_limit("move-pair");
    let second = colead(&rig);
    let (role, pane) = (row(&rig, "session_id"), row(&rig, "main_pane"));
    let start = live(&rig);
    let lead = rig.tool.pane.clone();
    for (count, (caller, name, to)) in
        (1..).zip([(&lead, "lead", "spare"), (&second, "colead", "backup")])
    {
        if count > 1 {
            shows_limit(&rig);
        }
        let old = tool_pid(&rig);
        let before = told_so_far(&rig);
        let out = reseat(&rig, caller, &["--using", to]);
        assert_eq!(out.0, Some(0), "{name} moves it: {}", words(&out));
        assert_eq!(
            tool_lives(&rig, count + 1, name),
            format!("resume {id}"),
            "{name}: the conversation comes along"
        );
        assert!(!signal("-0", &old), "{name}: the old tool is gone");
        assert_eq!(row(&rig, "profile.main"), to);
        assert_eq!(row(&rig, "harness_session.main"), id);
        assert_eq!(row(&rig, "session_id"), role, "the same role session");
        assert_eq!(row(&rig, "main_pane"), pane, "the same pane");
        assert_eq!(live(&rig), start, "the session was not restarted");
        move_is_told(&rig, before, name, &[&[to], &["reseated", "moved"]]);
    }
}

/// A worker is refused at a limit that stands, and a lead gets no other seat of
/// another session. What a lead may do in its own session stays.
#[test]
fn every_other_caller_and_target_is_refused_in_the_words_of_before() {
    let (rig, _) = at_limit("move-others");
    let pid = tool_pid(&rig);
    for (slot, name) in [("worker.1", "builder"), ("spawned.0", "scout")] {
        let pane = seat(&rig, slot, name);
        let out = reseat(&rig, &pane, &["--using", "spare"]);
        assert!(denied(&out, name).contains(OWN_ONLY), "{}", words(&out));
        stays(&rig, &pid, name);
    }

    let third = rig.root.join("sessions/third");
    fs::create_dir_all(&third).expect("another session");
    fs::write(
        third.join("meta"),
        format!(
            "session=third\nmode=local\nsession_id={OTHER_UUID}\nlayout=lead-pair\n\
             tmux_server_kind=socket\ntmux_server={}\n\
             seat.main=lead\nagent_bin.main=claude\nlaunch_id.main=tok-third\nprofile.main=seat\n",
            rig.socket.display()
        ),
    )
    .expect("the record of another session");
    let path = role_dir(&rig).join("meta");
    let meta = fs::read_to_string(&path).expect("role meta");
    fs::write(
        &path,
        format!(
            "{meta}seat.spawned.0=desk\nagent_bin.spawned.0=claude\n\
             launch_id.spawned.0=tok-desk\nprofile.spawned.0=seat\n"
        ),
    )
    .expect("a second seat beside the orchestrator");
    for (session, name) in [("third", "lead"), (ROLE, "desk")] {
        let words_of = ["reseat", session, name, "--using", "spare"];
        let out = run(&rig, Some(&rig.tool.pane), &words_of);
        assert!(denied(&out, session).contains(OWN_ONLY), "{}", words(&out));
        stays(&rig, &pid, session);
    }

    let own = ["reseat", rig.home.as_str(), "nobody", "--using", "spare"];
    let out = run(&rig, Some(&rig.tool.pane), &own);
    assert!(
        denied(&out, "the own session").contains("has no seat named 'nobody'"),
        "a lead still reaches the roster of its own session: {}",
        words(&out)
    );
}

/// The lead stands before the lock with its proof of the old start. Another lead
/// restarts the orchestrator meanwhile, and the new start stands at a limit too.
#[test]
fn a_start_that_replaced_the_proven_one_is_not_moved() {
    let (rig, _) = at_limit("move-replaced");
    let second = colead(&rig);
    age_start(&rig, OLD);
    let lock = hold_lifecycle(&rig);
    let name = row(&rig, "seat.main");
    let mut parent = private(
        helper(&shim(&rig).join("parent")),
        &rig,
        Some(&rig.tool.pane),
    );
    parent
        .arg(shim(&rig))
        .arg(ae().get_program())
        .args(["reseat", ROLE, &name, "--using", "spare"]);
    let mut late = Stalled {
        parent: Some(parent.spawn().expect("the late lead")),
        pid: String::new(),
    };
    let told = shim(&rig).join("late-pid");
    wait_for("the late lead", || told.exists());
    late.pid = fs::read_to_string(told).expect("the pid of the late lead");
    let pid = late.pid.parse().expect("a pid");
    let file = fs::canonicalize(rig.root.join("sessions/.lifecycle.orchestrator.lock"))
        .expect("the lifecycle lock");
    let looks = std::cell::Cell::new(0);
    wait_for("the late lead at the lifecycle lock", || {
        looks.set(if has_open(pid, &file) {
            looks.get() + 1
        } else {
            0
        });
        looks.get() == 5
    });
    assert!(signal("-STOP", &late.pid), "SETUP: stop the late lead");
    let stopped = shim(&rig).join("late-stopped");
    wait_for("the stop of the late lead", || stopped.exists());
    drop(lock);

    succeeded(&restart(&rig, &second, OTHER_WHY));
    tool_lives(&rig, 2, "SETUP: the new start");
    shows_limit(&rig);
    let (before, tool) = (facts(&rig), tool_pid(&rig));
    let out = late.wake();
    let text = denied(&out, "the late lead");
    assert!(
        !text.contains("another lifecycle operation"),
        "SETUP: it must reach the check under the lock: {text}"
    );
    assert_eq!(facts(&rig), before, "the new start is left alone");
    tool_lives(&rig, 2, "the new start");
    assert_eq!(tool_pid(&rig), tool, "the same tool");
    assert_eq!(row(&rig, "profile.main"), "seat");
}

/// The record names another session when the lead gets the lock.
#[test]
fn a_target_whose_uuid_changed_under_the_lock_is_not_moved() {
    let (rig, _) = at_limit("move-uuid");
    let pid = tool_pid(&rig);
    let lock = hold_lifecycle(&rig);
    let mut child = reseat_child(&rig, &rig.tool.pane, "spare");
    waits_at_the_lock(&rig, &mut child);
    let path = role_dir(&rig).join("meta");
    let meta = fs::read_to_string(&path).expect("role meta");
    let uuid = row(&rig, "session_id");
    assert!(!uuid.is_empty(), "SETUP: the uuid of the role");
    fs::write(&path, meta.replace(&uuid, OTHER_UUID)).expect("another session's record");
    drop(lock);
    denied(&ended(child), "another uuid");
    stays(&rig, &pid, "another uuid");
}

/// The seat is idle, so a stop would do no harm. The move is for a limit only.
#[test]
fn an_old_limit_row_is_refused_and_the_restart_is_named() {
    let (rig, _) = at_work("move-old");
    shows_old_limit(&rig);
    let pid = tool_pid(&rig);
    let out = reseat(&rig, &rig.tool.pane, &["--using", "spare"]);
    no_standing_limit(&out, "an old limit");
    stays(&rig, &pid, "an old limit");
}

/// Whether ae stands before its next look at a screen; false when it has ended.
fn next_look(rig: &Rig, child: &mut OwnedChild) -> bool {
    let held = shim(rig).join("held-capture");
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        if held.exists() {
            return true;
        }
        if !matches!(child.try_wait(), Ok(None)) {
            return false;
        }
        assert!(Instant::now() < until, "SETUP: ae neither looks nor ends");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Start the move to `to` and hold ae before its look number `look`. The answer is
/// false when the stop came before that look, or when ae ended without it.
fn held_at_look(rig: &Rig, to: &str, look: usize) -> (OwnedChild, bool) {
    let pid = tool_pid(rig);
    arm(rig, "hold-capture");
    let mut child = reseat_child(rig, &rig.tool.pane, to);
    let mut stands = next_look(rig, &mut child);
    for _ in 1..look {
        if stands {
            arm(rig, "hold-capture");
            let_look(rig);
            stands = next_look(rig, &mut child);
        }
    }
    (child, stands && signal("-0", &pid))
}

fn let_look(rig: &Rig) {
    fs::remove_file(shim(rig).join("held-capture")).expect("let ae look");
}

/// Hold ae no more, wherever it stands.
fn let_go(rig: &Rig) {
    for point in ["hold-capture", "held-capture"] {
        let _ = fs::remove_file(shim(rig).join(point));
    }
}

/// The limit stands at first and is gone from one look of ae on. Whichever look that
/// is, the last one before the stop shows no limit, so nothing is stopped. The test
/// tries each look in turn until the stop comes before it.
#[test]
fn a_limit_that_is_gone_at_any_look_before_the_stop_moves_nothing() {
    let (rig, id) = at_work("move-looks");
    let pid = tool_pid(&rig);
    for look in 1..=10 {
        shows_limit(&rig);
        let (child, stands) = held_at_look(&rig, "spare", look);
        if !stands {
            let_go(&rig);
            let out = ended(child);
            assert_eq!(out.0, Some(0), "the limit stood: {}", words(&out));
            assert_eq!(tool_lives(&rig, 2, "moved"), format!("resume {id}"));
            return;
        }
        shows_old_limit(&rig);
        let_look(&rig);
        let why = format!("no limit from look {look} on");
        no_standing_limit(&ended(child), &why);
        stays(&rig, &pid, &why);
    }
    panic!("SETUP: more than ten looks before a stop");
}

/// One single look shows no limit, and every other one shows it. ae must need two
/// good readings, so at least two different looks refuse the move, the first of the
/// two readings among them. A look that is no reading may let the move go on.
#[test]
fn each_of_two_readings_alone_refuses_the_move() {
    let (rig, _) = at_work("move-readings");
    let (mut on, mut to) = ("seat", "spare");
    let (mut starts, mut refusals) = (1, 0);
    for look in 1..=10 {
        shows_limit(&rig);
        let pid = tool_pid(&rig);
        let (mut child, stands) = held_at_look(&rig, to, look);
        if !stands {
            let_go(&rig);
            let out = ended(child);
            assert_eq!(out.0, Some(0), "the limit stood: {}", words(&out));
            assert!(refusals >= 2, "two readings decide, not {refusals}");
            return;
        }
        shows_old_limit(&rig);
        arm(&rig, "hold-capture");
        let_look(&rig);
        if next_look(&rig, &mut child) && signal("-0", &pid) {
            shows_limit(&rig);
        }
        let_go(&rig);
        let out = ended(child);
        if out.0 == Some(0) {
            starts += 1;
            std::mem::swap(&mut on, &mut to);
        } else {
            refusals += 1;
            no_standing_limit(&out, &format!("no limit at look {look} alone"));
            assert_eq!(tool_pid(&rig), pid, "look {look}: the same tool");
        }
        tool_lives(&rig, starts, &format!("look {look}"));
        assert_eq!(row(&rig, "profile.main"), on, "look {look}");
    }
    panic!("SETUP: more than ten looks before a stop");
}

/// The guards of the orchestrator hold for a lead as for every other caller.
#[test]
fn a_draft_a_dialog_and_a_running_turn_are_not_stopped() {
    let (rig, _) = at_work("move-guards");
    let pid = tool_pid(&rig);
    let draft = typed(STANDS, "half a sentence");
    for (why, frame, end) in [
        ("a draft at the limit", draft.as_str(), MODE_ROW),
        ("a dialog", QUESTION, "enter to confirm · esc to exit"),
    ] {
        shows(&rig, frame, end);
        denied(&reseat(&rig, &rig.tool.pane, &["--using", "spare"]), why);
        stays(&rig, &pid, why);
    }
    shows_turn(&rig);
    let out = reseat(&rig, &rig.tool.pane, &["--using", "spare"]);
    denied(&out, "a running turn");
    stays(&rig, &pid, "a running turn");
}

/// Without the flag the same command would move the seat.
#[test]
fn the_flags_of_a_person_are_refused() {
    let (rig, id) = at_limit("move-flags");
    let pid = tool_pid(&rig);
    for tail in [
        &["--using", "spare", "--stop-unknown"][..],
        &["--using", "spare", "--conversation", id.as_str()],
        &["--using", "spare", "--fast"],
        &["--using", "spare", "--no-fast"],
    ] {
        let out = reseat(&rig, &rig.tool.pane, tail);
        let flag = tail[2];
        assert!(
            denied(&out, flag).contains(flag),
            "the refusal names the flag: {}",
            words(&out)
        );
        stays(&rig, &pid, flag);
    }
}

/// A profile that ae does not know, one that would start a new conversation, and a
/// conversation that ae cannot prove in its store.
#[test]
fn a_profile_that_cannot_take_the_conversation_stops_nothing() {
    let (rig, _) = at_limit("move-profile");
    let pid = tool_pid(&rig);
    for profile in ["nosuch", "idle"] {
        let out = reseat(&rig, &rig.tool.pane, &["--using", profile]);
        assert!(
            denied(&out, profile).contains(profile),
            "the refusal names the profile: {}",
            words(&out)
        );
        stays(&rig, &pid, profile);
    }
    break_store(&rig);
    let out = reseat(&rig, &rig.tool.pane, &["--using", "spare"]);
    denied(&out, "an unreadable store");
    stays(&rig, &pid, "an unreadable store");
}

/// ae has recorded that the vendor refuses the account of the profile. The same command
/// moves the seat as soon as that record is gone, so nothing else refused it.
#[test]
fn a_profile_at_a_limit_of_its_own_stops_nothing() {
    const REASON: &str = "Fixture account at its weekly limit";
    let (rig, id) = conversation_in("move-blocked", "claude", |command| {
        let (tool, script) = command.rsplit_once(' ').expect("a script");
        let (home, tool) = tool.split_once(' ').expect("a tool");
        let home = home
            .strip_prefix("CLAUDE_CONFIG_DIR=")
            .expect("a home of the tool");
        format!(
            "\"cc {script} --model claude-opus-5\"\n\
             spare = \"cc {script} --model claude-sonnet-5\"\n\n\
             [clients]\ncc = {tool} config_home={home}"
        )
    });
    shows_limit(&rig);
    let pid = tool_pid(&rig);
    let block = rig.root.join("vendorblock/client-cc.rec");
    fs::create_dir_all(block.parent().expect("a directory")).expect("block directory");
    let since = Timestamp::now().epoch();
    fs::write(
        &block,
        format!(
            "version=1\ntool=claude\nclient=cc\nsince={since}\nkind=account\n\
             seat=lead\nreason={REASON}\n"
        ),
    )
    .expect("the recorded limit");
    let out = reseat(&rig, &rig.tool.pane, &["--using", "spare"]);
    assert!(
        denied(&out, "a limited profile").contains(REASON),
        "the refusal names the limit of the profile: {}",
        words(&out)
    );
    stays(&rig, &pid, "a limited profile");

    fs::remove_file(&block).expect("the vendor lifts the limit");
    let out = reseat(&rig, &rig.tool.pane, &["--using", "spare"]);
    assert_eq!(out.0, Some(0), "without the limit: {}", words(&out));
    assert_eq!(tool_lives(&rig, 2, "moved"), format!("resume {id}"));
}

/// The tool is stopped and no shell comes back to start the next one in. The owner has
/// no orchestrator now and must hear it.
#[test]
fn a_move_that_fails_after_the_stop_is_journaled_and_told() {
    let (rig, _) = at_limit("move-no-shell");
    let pid = tool_pid(&rig);
    let before = told_so_far(&rig);
    arm(&rig, "no-shell");
    let out = reseat(&rig, &rig.tool.pane, &["--using", "spare"]);
    denied(&out, "no shell came back");
    assert!(
        !shim(&rig).join("no-shell").exists() && !signal("-0", &pid),
        "SETUP: the tool was stopped: {}",
        words(&out)
    );
    assert_eq!(opened(&rig).len(), 1, "no other tool started");
    move_is_told(&rig, before, "lead", &[&["failed", "failure", "not"]]);
}

/// Both leads have proven the limit and wait for the lock. The first one moves the
/// seat, and the second one finds no limit there any more.
#[test]
fn two_leads_at_once_give_one_move() {
    let (rig, id) = at_limit("move-race");
    let second = colead(&rig);
    let lock = hold_lifecycle(&rig);
    let mut both =
        [rig.tool.pane.as_str(), second.as_str()].map(|pane| reseat_child(&rig, pane, "spare"));
    for child in &mut both {
        waits_at_the_lock(&rig, child);
    }
    drop(lock);
    let outs = both.map(ended);
    let (won, lost): (Vec<&Out>, Vec<&Out>) = outs.iter().partition(|out| out.0 == Some(0));
    assert_eq!(
        (won.len(), lost.len()),
        (1, 1),
        "exactly one move: {outs:?}"
    );
    no_standing_limit(lost[0], "the second lead");
    assert_eq!(tool_lives(&rig, 2, "one move"), format!("resume {id}"));
    assert_eq!(row(&rig, "profile.main"), "spare");
    assert_eq!(notices(&rig).len(), 1, "one notice: {:?}", notices(&rig));
}
