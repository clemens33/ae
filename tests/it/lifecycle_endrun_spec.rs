//! Phase-1 characterisation of `lifecycle::end::run` at 441e1662.
//!
//! Oracle: documented per-target acknowledgement, history flag precedence,
//! caller targeting and capture-before-delete guarantees. Exact diagnostics,
//! last mode wins and refusal order are BASELINE BEHAVIOUR pins. These tests
//! deliberately preserve oddities; they do not prescribe a behaviour fix.
//! One text is prescribed (#249): [`KEPT`], and no deletion recipe beside it.
//! Every filesystem and tmux effect uses the parent Rig/OwnedScratch fixtures.

use super::*;

const USAGE: &str = "Usage: _end [-f] [--purge-history|--keep-history] [--assume-stopped] [--reason <text>] <session-name|all>\n";
const SUPERVISOR: &str = "Error: end supervisor received no matching confirmed plan.\n";
const ALL_ACK: &str = "Error: --assume-stopped is per-target only — not valid with 'all'.\n";

/// What an end and a reboot say of the conversations they keep. It names no command, because a
/// later purge has no safe target: without a name it takes the session of the pane it is typed
/// in, and with the old name whichever session has that name by then.
pub(super) const KEPT: &str = "kept agent conversation files in the agents' own stores";

/// Nothing in `said` is a recipe that ends or purges a session.
#[track_caller]
pub(super) fn no_deletion_recipe(said: &str) {
    let said = said.to_ascii_lowercase();
    for recipe in ["purge", "ae end", "ae rm"] {
        assert!(!said.contains(recipe), "{recipe:?} in: {said}");
    }
}

fn words(tail: &[&str]) -> Vec<String> {
    tail.iter().map(|word| (*word).to_owned()).collect()
}

fn run(rig: &Rig, tail: &[String], inside: bool) -> (Option<i32>, String, String) {
    let mut argv = vec!["_end"];
    argv.extend(tail.iter().map(String::as_str));
    if inside {
        rig.run_inside(&argv)
    } else {
        rig.run(&argv)
    }
}

fn unchanged(rig: &Rig, tail: &[String], inside: bool, expected: (i32, &str, &str)) {
    let before = guard_spec::tree(&rig.dir);
    let archives = rig.home.join("archive");
    let before_archive = archives.exists().then(|| guard_spec::tree(&archives));
    assert_eq!(
        run(rig, tail, inside),
        (
            Some(expected.0),
            expected.1.to_owned(),
            expected.2.to_owned()
        ),
        "argv={tail:?}, inside={inside}"
    );
    assert_eq!(
        guard_spec::tree(&rig.dir),
        before,
        "no target writes: {tail:?}"
    );
    assert_eq!(
        archives.exists().then(|| guard_spec::tree(&archives)),
        before_archive,
        "no archive writes: {tail:?}"
    );
    assert!(rig.session_is_live(), "original session survives: {tail:?}");
}

fn carried(name: &str) -> Vec<String> {
    words(&[
        &format!("--confirmed-target={name}"),
        "--confirmed-action=keep",
        "--confirmed-detail=/frozen/archive",
        "--confirmed-purge=off",
        "--confirmed-source=explicit",
        "--confirmed-tmux=unknown",
    ])
}

/// BASELINE BEHAVIOUR: argv errors win before target/caller/mode resolution;
/// ordinary words fail left to right, then completed carried rows are checked.
#[test]
fn endrun_grammar_refusal_precedence_table() {
    let rig = Rig::new("ergrammar");
    let unknown = "Error: unknown flag '--bogus'. Use -f/--force, --purge-history, --keep-history, --assume-stopped, --pane=<id>.\n";
    let extra =
        "Error: unexpected extra argument 'extra' — _end takes one session name (or 'all').\n";
    let table = [
        (words(&["--bogus", &rig.name, "extra"]), unknown),
        (words(&[&rig.name, "extra", "--bogus"]), extra),
        (words(&["--supervise", "--bogus"]), unknown),
        (
            words(&["--pane", "--bogus"]),
            "Error: --pane needs a pane id as its next argument.\n",
        ),
        (
            words(&["--confirmed-target=", "--bogus"]),
            "Error: a carried end plan has no target.\n",
        ),
        (words(&["--confirmed-target=alpha", "--bogus"]), unknown),
        (
            words(&["--confirmed-target=alpha"]),
            "Error: carried end plan for 'alpha' is incomplete.\n",
        ),
        (
            words(&["--confirmed-action=keep"]),
            "Error: '--confirmed-action=keep' has no carried end target.\n",
        ),
    ];
    for (tail, err) in table {
        unchanged(&rig, &tail, false, (2, "", err));
    }
}

/// Missing target precedes mode dispatch. A proven caller supplies exactly
/// one target even in supervisor mode; it does not produce public usage.
#[test]
fn endrun_missing_and_inferred_target_table() {
    let rig = Rig::new("ertarget");
    for mode in [&[][..], &["--handoff"][..], &["--supervise"][..]] {
        for flags in [
            &[][..],
            &["-f"][..],
            &["--assume-stopped", "--purge-history"][..],
        ] {
            let mut tail = words(mode);
            tail.extend(words(flags));
            unchanged(&rig, &tail, false, (2, "", USAGE));
        }
    }
    let mut tail = words(&["--supervise"]);
    tail.push(format!("--pane={}", rig.pane));
    unchanged(&rig, &tail, true, (2, "", SUPERVISOR));
    tail.push(rig.name.clone());
    unchanged(&rig, &tail, true, (2, "", SUPERVISOR));
    unchanged(
        &rig,
        &words(&["--supervise", "--pane="]),
        true,
        (2, "", USAGE),
    );
}

/// BASELINE BEHAVIOUR: the last mode flag wins. Supervise's matching-plan
/// refusal precedes all+assume-stopped and every ordinary existence check.
#[test]
fn endrun_mode_flag_target_refusal_table() {
    let rig = Rig::new("ermodes");
    for target in ["all", "missing", "bad/name", rig.name.as_str()] {
        for history in [&[][..], &["--purge-history"][..], &["--keep-history"][..]] {
            let mut tail = words(&[target, "--handoff", "--supervise", "--assume-stopped", "-f"]);
            tail.extend(words(history));
            unchanged(&rig, &tail, false, (2, "", SUPERVISOR));
        }
    }
    for mode in [
        &[][..],
        &["--handoff"][..],
        &["--supervise", "--handoff"][..],
    ] {
        let mut tail = words(&["all", "--assume-stopped", "-f"]);
        tail.extend(words(mode));
        unchanged(&rig, &tail, false, (2, "", ALL_ACK));
        for target in ["missing", "bad/name"] {
            let mut tail = words(&[target, "-f"]);
            tail.extend(words(mode));
            let message = if target == "bad/name" {
                format!("ae: '{target}' is not a usable session name.\n")
            } else {
                format!("Session '{target}' not found.\n")
            };
            unchanged(&rig, &tail, false, (1, "", &message));
        }
    }
}

/// Carried lists are checked before existence or rename only in handoff;
/// duplicates are refused even when 'all' would accept the operand.
#[test]
fn endrun_carried_plan_refusal_precedence_table() {
    let rig = Rig::new("ercarried");
    for target in ["missing", "bad/name", rig.name.as_str()] {
        let mut tail = words(&[target, "--handoff", "-f"]);
        tail.extend(carried("other"));
        let message = format!("Error: carried end plans do not match '{target}'.\n");
        unchanged(&rig, &tail, false, (2, "", &message));
        tail.push("--supervise".to_owned());
        unchanged(&rig, &tail, false, (2, "", SUPERVISOR));
    }
    let mut tail = words(&["all", "--handoff", "-f"]);
    tail.extend(carried(&rig.name));
    tail.extend(carried(&rig.name));
    unchanged(
        &rig,
        &tail,
        false,
        (2, "", "Error: carried end plans do not match 'all'.\n"),
    );
    tail.push("--assume-stopped".to_owned());
    unchanged(&rig, &tail, false, (2, "", ALL_ACK));
    let mut direct = words(&["missing", "-f"]);
    direct.extend(carried("other"));
    unchanged(
        &rig,
        &direct,
        false,
        (1, "", "Session 'missing' not found.\n"),
    );
}

/// Resolve target existence before rename, and rename before freezing any
/// policy, prompting or starting a detached handoff. The damaged carrier
/// fixture is intentionally persisted hostile input, a documented refusal.
#[test]
fn endrun_pending_rename_precedes_prompt_and_handoff() {
    let rig = Rig::new("errename");
    let carrier = rig
        .home
        .join("sessions")
        .join(format!(".rename.{}.other.intent", rig.name));
    std::fs::write(&carrier, b"broken\n").expect("damaged carrier");
    let message = format!(
        "Error: a damaged rename carrier for '{}' → 'other' is pending ({} is not a valid rename intent (rename intent has a line without '=': \"broken\")) — repair or remove it by hand; this operation stands aside. Nothing was ended.\n",
        rig.name,
        carrier.display()
    );
    for mode in [&[][..], &["--handoff"][..]] {
        let mut tail = words(&[&rig.name]);
        tail.extend(words(mode));
        unchanged(&rig, &tail, false, (1, "", &message));
        tail.push("--supervise".to_owned());
        unchanged(&rig, &tail, false, (2, "", SUPERVISOR));
    }
    unchanged(
        &rig,
        &words(&["missing"]),
        false,
        (1, "", "Session 'missing' not found.\n"),
    );

    // Distinct carried names for all are accepted even when the first is
    // absent; the second's rename guard, not existence, is the next refusal.
    let mut tail = words(&["all", "--handoff"]);
    tail.extend(carried("missing"));
    tail.extend(carried(&rig.name));
    unchanged(&rig, &tail, false, (1, "", &message));
    let mut mismatch = words(&[&rig.name, "--handoff"]);
    mismatch.extend(carried(&rig.name));
    mismatch.extend(carried("other"));
    unchanged(
        &rig,
        &mismatch,
        false,
        (
            2,
            "",
            &format!("Error: carried end plans do not match '{}'.\n", rig.name),
        ),
    );
}

/// BASELINE BEHAVIOUR: the target need only have a worktree directory to
/// reach confirmation. Requiring a session directory would change this arm.
#[test]
fn endrun_worktree_only_target_reaches_confirmation() {
    let rig = Rig::new("erwtonly");
    let worktree = rig.home.join("worktrees").join("orphan");
    std::fs::create_dir_all(&worktree).expect("worktree-only target");
    let body = format!(
        "  - orphan: CANNOT be archived (its meta is missing or unreadable, so ae cannot identify {} — session memory or retained evidence is still there) — end will refuse it",
        rig.home.join("sessions/orphan").display()
    );
    let err = no_stdin_prompt(&rig, "This will END the session:", &body);
    unchanged(&rig, &words(&["orphan"]), false, (1, "", &err));
    assert!(worktree.is_dir(), "confirmation failure preserves worktree");
}

/// The unanswered question for sessions that work in the project itself: their end commits and
/// pushes nothing.
fn no_stdin_prompt(rig: &Rig, header: &str, body: &str) -> String {
    unanswered(rig, header, body, "Your project files stay as they are")
}

/// The unanswered question. `work` is what it says about the files of the project.
fn unanswered(rig: &Rig, header: &str, body: &str, work: &str) -> String {
    format!(
        "{header}\n{body}\n{work}; an ended session is removed from {}.\nContinue? [y/N] Error: could not obtain confirmation — no input on stdin.\n  Nothing was stopped and nothing was deleted. Run it from a terminal, or\n  pass -f if you mean to proceed without being asked.\n",
        rig.home.join("sessions").display(),
    )
}

/// What the question says when the end commits the work of a managed workspace. `branches` are the
/// real ones, as the end pushes them.
fn pushed_to(branches: &str) -> String {
    format!(
        "New work in a managed workspace is committed and, if there is an origin remote, pushed to {branches} first"
    )
}

/// Only `--worktree` (`git`) and `--copy` (`full`) give a session a workspace that its end commits
/// and pushes. A damaged mode takes the same way in the end, so the question must not promise that
/// nothing happens. A record without a mode is an old local one.
#[test]
fn endrun_question_speaks_of_a_push_only_for_a_managed_workspace() {
    let rig = Rig::new("ermanaged");
    let meta = rig.dir.join("meta");
    let local = std::fs::read_to_string(&meta).expect("meta");
    let header = "This will END the session:";
    let body = format!(
        "  - {}: archive -> {}/ · conversation files KEPT",
        rig.name,
        rig.archive().display()
    );
    let pushed = pushed_to(&format!("ae/{}", rig.name));
    let table = [
        ("mode=git\n", pushed.as_str()),
        ("mode=full\n", pushed.as_str()),
        ("mode=damaged\n", pushed.as_str()),
        ("mode=local\n", "Your project files stay as they are"),
        ("", "Your project files stay as they are"),
    ];
    for (mode, work) in table {
        std::fs::write(&meta, local.replace("mode=local\n", mode)).expect("the recorded mode");
        let err = unanswered(&rig, header, &body, work);
        unchanged(&rig, &words(&[&rig.name]), false, (1, "", &err));
    }
}

/// The question about every session names the branches of the managed ones alone, in the order of
/// the list and spelled as the end pushes them (`ae-dup` goes to `ae/dup`). A session that the end
/// refuses is not pushed, so its branch is not named.
#[test]
fn endrun_question_for_all_names_only_the_branches_it_pushes_to() {
    let rig = Rig::new("ermixed");
    let sessions = rig.home.join("sessions");
    let plant = |name: &str, record: &str| {
        std::fs::create_dir_all(sessions.join(name)).expect("a session dir");
        std::fs::write(
            sessions.join(name).join("meta"),
            format!(
                "session={name}\nwork_dir={}\nschema=2\n{record}",
                rig.home.display()
            ),
        )
        .expect("a session record");
    };
    let id = |last: u32| format!("44444444-4444-4444-4444-44444444444{last}");
    plant("ae-dup", &format!("session_id={}\nmode=full\n", id(1)));
    plant("zlocal", &format!("session_id={}\nmode=local\n", id(2)));
    plant("zrefused", "mode=git\n");
    let archive = rig.home.join("archive");
    let kept = |name: &str, id: &str| {
        format!(
            "  - {name}: archive -> {}/ · conversation files KEPT",
            archive.join(id).display()
        )
    };
    let body = [
        kept("ae-dup", &id(1)),
        kept(&rig.name, UUID),
        kept("zlocal", &id(2)),
        format!(
            "  - zrefused: CANNOT be archived (it records no valid session id — once stopped, move {} out of the sessions folder) — end will refuse it",
            sessions.join("zrefused").display()
        ),
    ]
    .join("\n");
    let header = "This will END every ae session:";
    let err = unanswered(&rig, header, &body, &pushed_to("ae/dup"));
    unchanged(&rig, &words(&["all"]), false, (1, "", &err));

    let meta = rig.dir.join("meta");
    let local = std::fs::read_to_string(&meta).expect("meta");
    std::fs::write(&meta, local.replace("mode=local\n", "mode=git\n")).expect("a second one");
    let branches = format!("ae/dup, ae/{}", rig.name);
    let err = unanswered(&rig, header, &body, &pushed_to(&branches));
    unchanged(&rig, &words(&["all"]), false, (1, "", &err));
}

/// Documented CLI history flags override config; BASELINE BEHAVIOUR keeps
/// the last conflicting flag. The frozen plan is what the prompt describes.
#[test]
fn endrun_history_policy_prompt_table() {
    let rig = Rig::new("erpolicy");
    for default_purge in [false, true] {
        let config = rig.home.join("config");
        let original = std::fs::read_to_string(&config).expect("config");
        std::fs::write(
            &config,
            format!("{original}purge_agent_history = {default_purge}\n"),
        )
        .expect("policy");
        for (flags, purge) in [
            (words(&[]), default_purge),
            (words(&["--keep-history"]), false),
            (words(&["--purge-history"]), true),
            (words(&["--purge-history", "--keep-history"]), false),
            (words(&["--keep-history", "--purge-history"]), true),
        ] {
            let mut tail = words(&[&rig.name]);
            tail.extend(flags);
            let archive = rig.archive();
            let body = if purge {
                format!(
                    "  - {}: NO archive, and {}/ is DELETED if it exists · conversation files DELETED",
                    rig.name,
                    archive.display()
                )
            } else {
                format!(
                    "  - {}: archive -> {}/ · conversation files KEPT",
                    rig.name,
                    archive.display()
                )
            };
            let err = no_stdin_prompt(&rig, "This will END the session:", &body);
            unchanged(&rig, &tail, false, (1, "", &err));
        }
        std::fs::write(&config, original).expect("restore config");
    }
}

/// An empty census succeeds without a prompt, regardless of authorization or
/// history policy. Earlier mode refusals still take precedence.
#[test]
fn endrun_empty_fleet_confirmation_order_table() {
    let rig = Rig::new("erempty");
    let parked = rig.home.join("parked");
    std::fs::rename(&rig.dir, &parked).expect("empty census");
    for tail in [
        words(&["all"]),
        words(&["all", "--keep-history"]),
        words(&["all", "--purge-history"]),
        words(&["all", "-f"]),
        words(&["all", "--handoff"]),
        words(&["all", "--supervise", "--handoff"]),
    ] {
        assert_eq!(
            run(&rig, &tail, false),
            (Some(0), "No ae sessions.\n".to_owned(), String::new())
        );
    }
    assert_eq!(
        run(&rig, &words(&["all", "--handoff", "--supervise"]), false),
        (Some(2), String::new(), SUPERVISOR.to_owned())
    );
    assert!(rig.session_is_live());
    assert!(!rig.archive().exists());
    std::fs::rename(parked, &rig.dir).expect("restore registration");
}

fn answered(rig: &Rig, tail: &[&str], answer: &[u8]) -> (Option<i32>, String, String) {
    let input = rig.home.join("endrun-answer");
    std::fs::write(&input, answer).expect("supplied stdin line");
    let mut cmd = ae();
    cmd.env("AE_HOME", &rig.home);
    cmd.env_remove("TMUX");
    cmd.env_remove("TMUX_PANE");
    cmd.args(tail);
    let output = bounded(
        cmd.stdin(std::fs::File::open(input).expect("answer file"))
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("ae starts"),
        Duration::from_secs(30),
    )
    .expect("ae returns");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// Declining the question fails without writes. An empty census never asks,
/// even when an answer was supplied.
#[test]
fn endrun_supplied_reply_classification_table() {
    let rig = Rig::new("erreply");
    let before = guard_spec::tree(&rig.dir);
    let body = format!(
        "  - {}: archive -> {}/ · conversation files KEPT",
        rig.name,
        rig.archive().display()
    );
    let full = no_stdin_prompt(&rig, "This will END the session:", &body);
    let prefix = full
        .split_once("Error: could not obtain")
        .expect("prompt boundary")
        .0;
    for answer in [b"n\n".as_slice(), b"\n", b"no\n"] {
        for command in ["_end", "end", "rm"] {
            assert_eq!(
                answered(&rig, &[command, &rig.name], answer),
                (
                    Some(1),
                    String::new(),
                    format!("{prefix}Nothing was ended.\n")
                )
            );
            assert_eq!(guard_spec::tree(&rig.dir), before);
            assert!(rig.session_is_live());
            assert!(!rig.archive().exists());
        }
    }
    let parked = rig.home.join("parked");
    std::fs::rename(&rig.dir, &parked).expect("empty census");
    for answer in [b"y\n".as_slice(), b"  Yes\n", b"n\n", b"\n", b""] {
        assert_eq!(
            answered(&rig, &["_end", "all"], answer),
            (Some(0), "No ae sessions.\n".to_owned(), String::new())
        );
    }
    assert!(rig.session_is_live());
    std::fs::rename(parked, &rig.dir).expect("restore registration");
}

/// Public aliases use stop's unusable-name refusal and do not enter the prompt.
#[test]
fn endrun_public_unusable_name_refusals_preserve_state() {
    let rig = Rig::new("erbadname");
    for name in ["bad/name", ".", "..", "../outside", "no space"] {
        for command in ["end", "rm"] {
            let before = guard_spec::tree(&rig.dir);
            assert_eq!(
                rig.run(&[command, name]),
                (
                    Some(1),
                    String::new(),
                    format!("ae: '{name}' is not a usable session name.\n")
                )
            );
            assert_eq!(guard_spec::tree(&rig.dir), before);
            assert!(rig.session_is_live());
            assert!(!rig.archive().exists());
        }
    }
}

fn wait_ended(rig: &Rig) {
    let deadline = Instant::now() + SETUP_WAIT;
    while Instant::now() < deadline {
        if rig.archive().is_dir() && !rig.dir.exists() && !rig.session_is_live() {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("supervisor did not finish: {}", rig.name);
}

fn unstamp_agent(rig: &Rig) {
    assert!(
        rig.tmux(&["set-option", "-p", "-u", "-t", &rig.pane, "@ae_agent"])
            .0
    );
}

/// Caller membership selects the handoff for an agent seat ending its own
/// session and for a non-seat pane ending the fleet.
#[test]
fn endrun_caller_membership_handoff_table() {
    for (tag, target) in [("erself", "self"), ("erfleet", "all")] {
        let rig = Rig::new(tag);
        let mut tail = words(&["-f"]);
        if target == "all" {
            unstamp_agent(&rig);
            tail.push("all".to_owned());
        }
        let got = run(&rig, &tail, true);
        let expected = if target == "all" {
            "Ending all ae sessions out of pane.\n".to_owned()
        } else {
            format!("Ending '{}' out of pane; this pane will close.\n", rig.name)
        };
        assert_eq!(got, (Some(0), expected, String::new()));
        wait_ended(&rig);
        let events = std::fs::read_to_string(rig.archive().join("events.jsonl"))
            .expect("archived handoff journal");
        assert!(events.contains("\"action\":\"end-request\""), "{events}");
        assert!(!events.contains("\"action\":\"end-result\""), "{events}");
    }
}

/// A fleet end names sessions beyond the calling seat's own.
#[test]
fn endrun_agent_seat_cannot_end_the_fleet() {
    let rig = Rig::new("erfleet-seat");
    let before = guard_spec::tree(&rig.dir);
    let (code, out, err) = run(&rig, &words(&["-f", "all"]), true);
    assert_eq!(code, Some(2), "{out}{err}");
    assert!(out.is_empty(), "{out}");
    assert!(
        err.contains("ae: end REFUSED") && err.contains("'all' is not its own"),
        "{err}"
    );
    assert!(err.contains("the refusal could not be journaled"), "{err}");
    assert_eq!(guard_spec::tree(&rig.dir), before);
    assert!(rig.session_is_live());
    assert!(!rig.archive().exists());
}

/// A non-seat caller outside the target set does not cause handoff. An
/// unresolvable pane is likewise harmless when an explicit target supplies
/// the intent. The caller lives on, so the text of the end may not hand it a
/// deletion.
#[test]
fn endrun_explicit_target_direct_despite_other_or_unreadable_caller() {
    for (tag, pane) in [("erother", None), ("erunread", Some("%999999"))] {
        let rig = Rig::new(tag);
        unstamp_agent(&rig);
        let target = "victim";
        let dir = rig.home.join("sessions").join(target);
        std::fs::create_dir(&dir).expect("target dir");
        let text = std::fs::read_to_string(rig.dir.join("meta")).expect("meta");
        let other_id = "44444444-4444-4444-8444-444444444444";
        let text = text
            .replace(&format!("session={}\n", rig.name), "session=victim\n")
            .replace(UUID, other_id);
        assert!(rig.tmux(&["new-session", "-d", "-s", target, "sh"]).0);
        let pane_id = first_pane(
            |args| rig.tmux(args),
            &["-s", "-t", "=victim"],
            Instant::now() + SETUP_WAIT,
        );
        assert!(
            rig.tmux(&["set-option", "-p", "-t", &pane_id, "@ae_agent", "lead"])
                .0
        );
        let text = text.replace(
            &format!("main_pane={}\n", rig.pane),
            &format!("main_pane={pane_id}\n"),
        );
        std::fs::write(dir.join("meta"), text).expect("target registration");
        assert!(
            ae::migrate::session_noted(&dir, target).is_some(),
            "fixture meta migrated before the observation"
        );
        let before = guard_spec::tree(&rig.dir);
        let mut tail = words(&[target, "-f"]);
        if let Some(pane) = pane {
            tail.push(format!("--pane={pane}"));
        }
        let got = run(&rig, &tail, true);
        assert_eq!(got.0, Some(0), "{got:?}");
        assert!(got.2.is_empty(), "{got:?}");
        assert!(!got.1.contains("out of pane"), "{got:?}");
        assert!(!dir.exists(), "explicit target removed");
        assert!(rig.session_is_live(), "caller survives");
        assert_eq!(guard_spec::tree(&rig.dir), before);
        let archive = rig.home.join("archive").join(other_id);
        assert!(archive.is_dir(), "target archived");
        let events = std::fs::read_to_string(archive.join("events.jsonl")).unwrap_or_default();
        assert!(
            !events.contains("\"action\":\"end-request\""),
            "direct path: {events}"
        );
        no_deletion_recipe(&got.1);
        assert!(got.1.contains(&format!("\n  {KEPT}\n")), "{got:?}");
    }
}
