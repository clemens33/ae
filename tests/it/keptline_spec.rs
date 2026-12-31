//! keptline157: the person recovers one real queued line through a restart.
#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "private tmux servers, a harmless tool and real on-disk recovery records"
)]

use super::*;
use crate::draftclaim_spec::{KEPT_WARN, OFFER_WARN, offer_shown};
use std::fs;

#[path = "keptnext159_spec.rs"]
mod keptnext159_spec;

const LINE: &str = "check-keep-157";
const BODY: &[u8] = b"@lead check-keep-157";
const PROOF: &str = "queued, never sent";

fn live(tag: &str) -> Rig {
    let r = Rig::split(tag);
    let tool = r.scratch.join("claude");
    let script = r.scratch.join("idle.pl");
    fs::copy("/usr/bin/perl", &tool).expect("a process named claude");
    crate::warm::perl(&tool);
    fs::create_dir_all(r.scratch.join(".claude")).expect("private tool home");
    let idle = include_str!("../fixtures/harness-state/claude-idle-167x40.txt");
    let perl = format!("$|=1;print <<'IDLE';\n{idle}\nIDLE\nsleep 1 while 1;\n");
    fs::write(&script, perl).expect("idle seat");
    let seat = format!("{} {}", tool.display(), script.display());
    let config = CONFIG.replace("sleep 600", &seat);
    fs::write(
        r.home.join("config"),
        format!("{config}auto_trust = off\nwatchdog = false\nchat = on\n"),
    )
    .expect("private launch");
    r.launch("one");
    r
}

fn viewer(r: &Rig) -> String {
    let sock = quote(&r.socket.display().to_string());
    let pane = r.pane(
        "host",
        &format!(
            "env -u TMUX -u TMUX_PANE TERM=xterm-256color tmux -u -S {sock} attach-session -t one:0"
        ),
    );
    r.wait(&pane, "chat viewer", |s| s.contains("to lead>"));
    pane
}

fn key(r: &Rig, pane: &str, key: &str) {
    assert!(r.pane_tmux(&["send-keys", "-t", pane, key]).0);
}

fn mark(dir: &Path) -> PathBuf {
    let record = fs::read_dir(dir)
        .expect("state")
        .filter_map(Result::ok)
        .find(|e| fs::read(e.path()).is_ok_and(|b| b == BODY))
        .expect("one complete line");
    dir.join(format!(".queued.{}", record.file_name().to_string_lossy()))
}

fn queue(r: &Rig) -> (String, fs::File) {
    let chat = viewer(r);
    let dir = r.dir("one");
    let lease = ae::store::open(&dir).console_writer().expect("writer");
    key(r, &chat, LINE);
    r.wait(&chat, "chat input", |s| s.contains(LINE));
    key(r, &chat, "Enter");
    r.wait(&chat, "writer holds delivery before typing", |s| {
        s.contains("queued (0 ahead, waiting: held)")
    });
    (chat, lease)
}

fn crash(r: &Rig) {
    r.stop("one");
    ae::watchdog_glue::touch_beat(&r.dir("one")).expect("recent beat");
}

fn run(r: &Rig, args: &[&str]) -> String {
    let out = r.run(args, "kept");
    let err = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.code, Some(0), "{args:?}: {stdout} {err}");
    assert!(
        !err.lines()
            .any(|s| s.contains("unsent text in:") && s.contains("chat window")),
        "{err}"
    );
    stdout.into_owned()
}

fn restore(r: &Rig) -> String {
    let pane = r.pane("host", &command(&[], &r.scratch.join("rc"), true));
    r.wait(&pane, "plain ae after the crash", |s| lands(s, "one"));
    assert!(r.has_session("one"));
    pane
}

#[test]
fn the_viewed_chat_keeps_the_proof_through_stop_and_end() {
    let r = live("kchat");
    let (_, lease) = queue(&r);
    assert!(mark(&r.dir("one")).is_file(), "queued without proof");
    crash(&r);
    drop(lease);
    run(&r, &["--no-attach"]);
    let chat = viewer(&r);
    let shown = r.wait(&chat, "queued offer", |s| s.contains(PROOF));
    assert!(
        shown.contains("Enter restores") && !shown.contains(OFFER_WARN),
        "{shown}"
    );
    key(&r, &chat, "Enter");
    let filled = r.wait(&chat, "fill only", |s| {
        s.contains("to lead> @lead check-keep-157")
    });
    assert!(!filled.contains(KEPT_WARN), "{filled}");
    let dir = r.dir("one");
    assert!(mark(&dir).is_file(), "a claim moved only the bytes");
    let stop = run(&r, &["stop", "one"]);
    assert!(
        stop.contains("one: 1 unsent line is kept") && stop.contains("next start"),
        "{stop}"
    );
    mark(&dir);
    run(&r, &["one", "--no-attach"]);
    let again = viewer(&r);
    r.wait(&again, "the promised offer", |s| s.contains(PROOF));
    let end = run(&r, &["end", "-f", "--keep-history", "one"]);
    assert!(
        end.contains("one: 1 unsent line is kept in the archive"),
        "{end}"
    );
    let archive = fs::read_dir(r.home.join("archive"))
        .expect("archive")
        .filter_map(Result::ok)
        .find(|e| e.path().join("retained").is_dir())
        .expect("one");
    mark(&archive.path().join("retained"));
}

#[test]
fn an_old_record_without_proof_still_warns_and_an_edit_is_at_risk() {
    let r = live("klegacy");
    r.stop("one");
    let dir = r.dir("one");
    fs::write(dir.join("console.draft"), BODY).expect("old record");
    run(&r, &["one", "--no-attach"]);
    let chat = viewer(&r);
    let shown = r.wait(&chat, "no proof", offer_shown);
    assert!(!shown.contains(PROOF), "{shown}");
    key(&r, &chat, "Enter");
    r.wait(&chat, "old warning", |s| s.contains(KEPT_WARN));
    key(&r, &chat, "extra");
    r.wait(&chat, "new bytes", |s| s.contains("check-keep-157extra"));
    let out = r.run(&["stop", "one"], "edited");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("unsent text in: chat window"), "{err}");
    mark(&dir);
    let end = run(&r, &["end", "-f", "--purge-history", "one"]);
    assert!(
        end.contains("one: 1 unsent line is dropped") && end.contains("no archive"),
        "{end}"
    );
}

#[test]
fn a_refused_send_does_not_make_an_edit_durable() {
    let r = live("krefuse");
    let (_, lease) = queue(&r);
    crash(&r);
    drop(lease);
    run(&r, &["--no-attach"]);
    let chat = viewer(&r);
    r.wait(&chat, "queued offer", |s| s.contains(PROOF));
    key(&r, &chat, "Enter");
    r.wait(&chat, "restored", |s| {
        s.contains("to lead> @lead check-keep-157")
    });
    key(&r, &chat, "extra");
    r.wait(&chat, "edited", |s| s.contains("check-keep-157extra"));
    let dir = r.dir("one");
    let lock = dir.join(".console-writer.lock");
    fs::remove_file(&lock).expect("old lease");
    fs::create_dir(&lock).expect("refuse before the queue");
    key(&r, &chat, "Enter");
    r.wait(&chat, "refused edit", |s| {
        s.contains("writer lease") && s.contains("check-keep-157extra")
    });
    fs::remove_dir(lock).expect("allow stop");
    mark(&dir);
    let out = r.run(&["stop", "one"], "refused");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("unsent text in: chat window"), "{err}");
}

/// Restart with just the read or the write of the parking option refused.
fn parking_fault(tag: &str, verb: &str) -> Rig {
    use std::os::unix::fs::PermissionsExt as _;

    let r = live(tag);
    let (_, lease) = queue(&r);
    crash(&r);
    drop(lease);
    let shim = r.scratch.join("tmux");
    let body = r#"#!/bin/sh
case " $* " in
    *" VERB "*" @ae_chat_parked "*) touch "$0.refused"; exit 1 ;;
esac
real=$(PATH=${PATH#*:} command -v tmux)
exec "$real" "$@"
"#;
    fs::write(&shim, body.replace("VERB", verb)).expect("tmux fault");
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).expect("executable");
    crate::warm::script(&shim);
    let rc = r.scratch.join("rc");
    let line = command(&["--no-attach"], &rc, true);
    let bin = quote(&r.scratch.display().to_string());
    let pane = r.pane("host", &format!("PATH={bin}:$PATH {line}"));
    assert_eq!(wait_for_rc(&rc), "0", "{}", r.screen(&pane));
    r.wait(&pane, "parking fault reached", |_| {
        shim.with_extension("refused").is_file()
    });
    r
}

#[test]
fn failure_to_park_does_not_start_a_hidden_claimant() {
    let r = parking_fault("kstamp", "set-option");
    let (ok, panes) = r.tmux(&["list-panes", "-s", "-t", "one", "-F", "#{@ae_console}"]);
    assert!(ok && panes.trim().is_empty(), "unparked chat: {panes}");
    assert_eq!(run(&r, &["next"]), "one  attn:unsent  rank:0  lead\n");
}

#[test]
fn an_unreadable_parking_stamp_leaves_the_offer_for_the_app() {
    let r = parking_fault("kread", "show-options");
    let (ok, pane) = r.tmux(&["display-message", "-p", "-t", "one:0", "#{@ae_console}"]);
    assert!(ok && !pane.trim().is_empty(), "the chat must run");
    std::thread::sleep(Duration::from_secs(6));
    assert_eq!(run(&r, &["next"]), "one  attn:unsent  rank:0  lead\n");
}

#[test]
fn an_unremovable_mark_prevents_delivery() {
    let r = live("kmark");
    let (chat, lease) = queue(&r);
    let dir = r.dir("one");
    let proof = mark(&dir);
    if proof.exists() {
        fs::remove_file(&proof).expect("replace proof");
    }
    fs::create_dir(&proof).expect("cannot unlink");
    fs::write(proof.join("child"), "keep").expect("nonempty directory");
    drop(lease);
    let screen = r.wait(&chat, "the mark failed", |s| {
        s.contains("not sent") && s.contains("queued mark")
    });
    assert!(!screen.contains("→ lead · sent"), "{screen}");
    mark(&dir);
    let (ok, seat) = r.tmux(&["capture-pane", "-p", "-t", "one:1"]);
    assert!(ok && !seat.contains(LINE), "{seat}");
    let journal = fs::read_to_string(dir.join("events.jsonl")).expect("journal");
    assert!(
        !journal
            .lines()
            .any(|s| s.contains(LINE) && s.contains(r#""action":"ask""#)),
        "{journal}"
    );
}

#[test]
fn plain_ae_offers_the_queued_line_once_even_with_a_parked_chat() {
    let r = live("kapp");
    let (_, lease) = queue(&r);
    crash(&r);
    drop(lease);
    let app = restore(&r);
    let _control = crate::cli::tmux_attached_client(&r.socket, "one:0").expect("control mode");
    r.wait(&app, "control client on chat", |_| {
        r.tmux(&[
            "list-clients",
            "-F",
            "#{client_control_mode}:#{window_name}",
        ])
        .1
        .contains("1:chat")
    });
    // Give the parked owner a full five-second polling cycle with a control viewer.
    std::thread::sleep(Duration::from_secs(6));
    let next = run(&r, &["next"]);
    assert_eq!(next, "one  attn:unsent  rank:0  lead\n");
    key(&r, &app, "Enter");
    let shown = r.wait(&app, "the person gets the offer", |s| s.contains(PROOF));
    assert!(
        !shown.contains(OFFER_WARN) && !shown.contains(LINE),
        "{shown}"
    );
    let held = r.run(&["next"], "claimed");
    assert_eq!(held.code, Some(1), "the app owns it");
    let chat = viewer(&r);
    key(&r, &app, "Enter");
    let filled = r.wait(&app, "restore once", |s| s.contains(LINE));
    assert!(!filled.contains(KEPT_WARN), "{filled}");
    std::thread::sleep(Duration::from_secs(6));
    assert!(!r.screen(&chat).contains("Esc discards"));
    assert!(mark(&r.dir("one")).is_file());
    run(&r, &["stop", "one"]);
    assert_eq!(r.run(&["next"], "stopped").code, Some(1));
}
