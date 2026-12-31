//! Two different records make the order visible. The older one has no proof.
use super::*;
use crate::draftclaim_spec::{OFFER_DROP, OFFER_FILL, assert_kept_drafts};

const OLD: &str = "@lead discard-159";
const TWO: &str = "2 unsent lines wait · Enter shows the first";
const MORE: &str = "1 more unsent line waits";
const START: &str = "ae: starting ";
const LEAD: &str = "ae: starting lead (one)";
const BOB: &str = "ae: starting bob (one)";

fn pair(tag: &str) -> Rig {
    let r = live(tag);
    let (_, lease) = queue(&r);
    crash(&r);
    drop(lease);
    fs::write(r.dir("one").join("console.draft"), OLD).expect("legacy record");
    r
}

fn hidden(screen: &str) {
    assert!(
        !screen.contains("discard-159") && !screen.contains(LINE),
        "{screen}"
    );
}

fn first_offer(r: &Rig, pane: &str) {
    let shown = r.wait(pane, "legacy offer before the queued one", |s| {
        s.contains(OFFER_FILL) && s.contains(OFFER_DROP) && !s.contains(PROOF)
    });
    hidden(&shown);
}

#[test]
fn browsing_counts_both_without_taking_either_and_enter_shows_the_first() {
    let r = pair("nbrowse");
    let app = restore(&r);
    let shown = r.wait(&app, "waiting count before a key", |s| s.contains(TWO));
    hidden(&shown);
    assert!(!shown.contains(OFFER_DROP), "{shown}");
    assert_eq!(run(&r, &["next"]), "one  attn:unsent  rank:0  lead\n");
    key(&r, &app, "Enter");
    first_offer(&r, &app);
    r.wait(&app, "the held offer is excluded", |s| s.contains(MORE));
}

fn through_escape(r: &Rig, pane: &str, chat: bool) {
    first_offer(r, pane);
    key(r, pane, "Escape");
    let shown = r.wait(pane, "Esc alone brings the queued offer", |s| {
        s.contains(PROOF) && s.contains(OFFER_DROP) && s.contains(OFFER_FILL)
    });
    hidden(&shown);
    // Both histories keep older warnings. Only the quiet count redraws.
    if !chat {
        assert!(!shown.contains(MORE), "{shown}");
    }
    let dir = r.dir("one");
    assert_kept_drafts(&dir, &[BODY]);
    key(r, pane, "Enter");
    r.wait(pane, "Enter fills only the second line", |s| {
        s.contains(LINE)
    });
    assert_kept_drafts(&dir, &[BODY]);
    let journal = fs::read_to_string(dir.join("events.jsonl")).expect("journal");
    assert!(
        !journal.lines().any(|row| {
            row.contains(r#""action":"ask""#) && (row.contains(LINE) || row.contains("discard-159"))
        }),
        "{journal}"
    );
}

#[test]
fn escape_advances_in_the_app_without_leaving_the_composer() {
    let r = pair("napp");
    let app = restore(&r);
    key(&r, &app, "Enter");
    through_escape(&r, &app, false);
}

#[test]
fn escape_advances_in_the_same_chat() {
    let r = pair("nchat");
    run(&r, &["--no-attach"]);
    let pane = viewer(&r);
    through_escape(&r, &pane, true);
}

#[test]
fn an_open_chat_notices_a_late_record_and_enter_only_offers_it() {
    let r = live("nlate");
    let record = r.dir("one").join("console.draft");
    fs::write(&record, OLD).expect("first orphan");
    let pane = viewer(&r);
    first_offer(&r, &pane);
    key(&r, &pane, "Escape");
    r.wait(&pane, "empty chat", |s| s.contains("kept line discarded"));
    late(&r, &pane);
}

#[test]
fn enter_in_an_empty_app_composer_offers_the_late_record() {
    let r = live("nwrite");
    crash(&r);
    let pane = restore(&r);
    key(&r, &pane, "Enter");
    r.wait(&pane, "empty composer", crate::app_mode::writing);
    late(&r, &pane);
}

fn late(r: &Rig, pane: &str) {
    let record = r.dir("one").join("console.draft");
    fs::write(&record, BODY).expect("another window left a line");
    let shown = r.wait(pane, "a hint before a key", |s| {
        s.contains("1 unsent line waits · Enter shows it")
    });
    hidden(&shown);
    assert_eq!(fs::read(&record).expect("still unclaimed"), BODY);
    key(r, pane, "Enter");
    let offered = r.wait(pane, "a new offer after Enter", |s| {
        !record.exists() && s.matches(OFFER_DROP).count() > shown.matches(OFFER_DROP).count()
    });
    hidden(&offered);
}

fn two_seats(tag: &str) -> Rig {
    let r = Rig::split(tag);
    let config = CONFIG
        .replace("lead = idle", "lead = idle\nbob = idle")
        .replace("main = lead", "main = lead\nworkers = bob");
    let cfg = format!("{config}watchdog = false\nchat = off\n");
    fs::write(r.home.join("config"), cfg).expect("two harmless seats");
    r.launch("one");
    let fresh = fs::read_to_string(r.scratch.join("launch-one.stderr")).expect("fresh stderr");
    assert!(!fresh.contains(START), "{fresh}");
    let read = |file: &str| fs::read_to_string(r.dir("one").join(file));
    crate::support::seat_recorded(read, Instant::now() + WAIT);
    crash(&r);
    r
}

#[test]
fn piped_resume_reports_each_start_on_its_own_plain_stderr_line() {
    let r = two_seats("npipe");
    let out = r.run(&["one", "--no-attach"], "resume");
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.code, Some(0), "{err}");
    let rows: Vec<_> = err.lines().filter(|s| s.contains(START)).collect();
    assert_eq!(rows, [LEAD, BOB], "{err}");
    assert!(!err.contains(['\r', '\x1b']), "{err}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains(START));
}

#[test]
fn terminal_restore_updates_one_line_before_each_tool_and_clears_it() {
    use std::os::unix::fs::PermissionsExt as _;

    let r = two_seats("ntty");
    // Hold each launch paste until the test has read the terminal, even on a fast host.
    let shim = r.scratch.join("tmux");
    let body = r#"#!/bin/sh
case " $* " in
    *" paste-buffer "*)
        step=1; if [ -e "$0.1" ]; then step=2; fi
        touch "$0.$step"
        i=0
        while [ ! -e "$0.$step.go" ] && [ "$i" -lt 200 ]; do
            sleep 0.05
            i=$((i+1))
        done ;;
esac
real=$(PATH=${PATH#*:} command -v tmux)
exec "$real" "$@"
"#;
    fs::write(&shim, body).expect("pause before paste");
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).expect("executable");
    crate::warm::script(&shim);
    let rc = r.scratch.join("rc");
    let line = command(&["--no-attach"], &rc, true);
    let bin = quote(&r.scratch.display().to_string());
    let pane = r.pane("host", &format!("PATH={bin}:$PATH {line}"));
    for (step, want) in [("1", LEAD), ("2", BOB)] {
        let frame = r.wait(&pane, "launch paste", |s| {
            shim.with_extension(step).exists() && s.contains(want)
        });
        fs::write(shim.with_extension(format!("{step}.go")), "").expect("release paste");
        assert_eq!(frame.matches(START).count(), 1, "{frame}");
    }
    assert_eq!(wait_for_rc(&rc), "0", "{}", r.screen(&pane));
    let frame = r.screen(&pane);
    assert!(
        frame.contains("ae: restored one") && !frame.contains(START),
        "{frame}"
    );
}
