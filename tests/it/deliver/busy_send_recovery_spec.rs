//! An interrupted busy steer is durable, read-only and never offered again.
//! The crash fixtures use real chat/app workers and real private tmux. Only
//! Codex's frame and user receipt are fixture inputs, as in the delivery spec.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "private fixture failures need their causal context"
)]

use super::{
    ACTIVE, BODY, BUSY, CARRY_WAIT, Rig, THREAD, TestClock, Value, Web, Writer, add_receipt,
    assert_wire, await_evidence, configure_seat, fs, read_paste, request_id, rollout_path,
    title_for, tui, wire,
};
use crate::draftclaim_spec::{assert_kept_drafts, assert_no_kept_draft, no_offer, offer_shown};
use ae::events::Event;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

const FIRST: &str = "ae-20261215T000000Z-aabb0001";
const SECOND: &str = "ae-20261215T000000Z-aabb0002";
const PREVIEW: &str = "Check Grüße.";
const COVERAGE: &str = "interrupted sends";
const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cut {
    BeforePaste,
    AfterPaste,
    AfterEnter,
}

impl Cut {
    fn name(self) -> &'static str {
        match self {
            Self::BeforePaste => "before-paste",
            Self::AfterPaste => "after-paste",
            Self::AfterEnter => "after-enter",
        }
    }
}

// These are existing transport boundaries. The shim does not supply or
// alter the carry's result. It parks until released or its owning process
// dies. Its independent deadline also bounds a failed or unwound test.
const TMUX_CUT: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
use FindBin qw($Bin);
use Time::HiRes qw(sleep);
my $real = $ENV{CHATQ2_FIXTURE_TMUX};
my $root = "$Bin/..";
open(my $settings, '<', "$root/cut") or die $!;
chomp(my ($cut, $target) = <$settings>);
close($settings) or die $!;
my $cut_paste = 0;
my $cut_enter = 0;
my $our_pane = 0;
for (my $i = 0; $i < $#ARGV; ++$i) {
    $our_pane = 1 if $ARGV[$i] eq '-t' && $ARGV[$i+1] eq $target;
    $cut_paste = 1 if $ARGV[$i] eq 'paste-buffer';
    $cut_enter = 1 if $ARGV[$i] eq 'send-keys' && $ARGV[-1] eq 'Enter';
}
my $stop = $our_pane && ($cut eq 'after-enter' ? $cut_enter : $cut_paste);
if (!$stop || -e "$root/cut-reached") { exec {$real} $real, @ARGV; die $!; }
my $owner = getppid();
if ($cut ne 'before-paste') {
    system {$real} $real, @ARGV;
    die "private transport failed: $?" if $?;
}
open(my $out, '>', "$root/cut-next") or die $!;
print {$out} "$owner\n";
close($out) or die $!;
rename("$root/cut-next", "$root/cut-reached") or die $!;
for (1..900) {
    exit 1 if getppid() != $owner;
    if (-e "$root/cut-release") {
        exit 0 if $cut ne 'before-paste';
        exec {$real} $real, @ARGV;
        die $!;
    }
    sleep(0.05);
}
die "test did not release the private transport cut";
"#;

fn wrapper(writer: &Writer, cut: Cut) -> (PathBuf, PathBuf) {
    let path = std::env::var_os("PATH").expect("SETUP: runner PATH");
    let tmux = std::env::split_paths(&path)
        .map(|dir| dir.join("tmux"))
        .find(|bin| bin.is_file())
        .expect("SETUP: real tmux on PATH");
    let bin = writer.root.join("recovery-bin");
    fs::create_dir(&bin).expect("SETUP: private transport path");
    let shim = bin.join("tmux");
    fs::write(
        writer.root.join("cut"),
        format!("{}\n{}\n", cut.name(), writer.tool.pane),
    )
    .expect("SETUP: cut and bound target");
    fs::write(&shim, TMUX_CUT).expect("SETUP: private tmux shim");
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).expect("SETUP: executable shim");
    crate::warm::script(&shim);
    writer.tmux(&[
        "set-environment",
        "-t",
        &writer.home,
        "CHATQ2_FIXTURE_TMUX",
        tmux.to_str().expect("SETUP: tmux path"),
    ]);
    (bin, tmux)
}

fn writer(tag: &str) -> Writer {
    let mut rig = tui(tag, BUSY);
    let name = ae::orchestrator::ORCHESTRATOR_SESSION;
    let (ok, output) = rig.tmux(&["rename-session", "-t", &rig.session, name]);
    assert!(ok, "SETUP: rename the private role session: {output}");
    let dir = rig.dir.with_file_name(name);
    fs::rename(&rig.dir, &dir).expect("SETUP: move the private role record");
    rig.dir = dir;
    name.clone_into(&mut rig.session);

    let writer = Writer::with_tool(rig);
    super::super::configure_role(&writer.tool);
    let path = writer.tool.dir.join("meta");
    let meta = fs::read_to_string(&path)
        .expect("SETUP: role metadata")
        .replace(
            "seat.worker.0=side-old\nlaunch_id.worker.0=worker-launch\n",
            "",
        )
        .replacen("layout=lead-pair\n", "", 1);
    fs::write(path, meta).expect("SETUP: one record for each roster field");
    writer.tmux(&[
        "set-environment",
        "-t",
        &writer.home,
        ae::tmux::OWNERSHIP_VARIABLE,
        &writer.home,
    ]);
    ae::watchdog_glue::touch_beat(&writer.tool.dir).expect("SETUP: live role beat");
    configure_seat(&writer.tool, Some("0.177.4"), &title_for(THREAD));
    writer
}

fn start(writer: &Writer, chat: bool, cut: Option<Cut>) -> String {
    let pane = if let Some(cut) = cut {
        let (bin, tmux) = wrapper(writer, cut);
        writer.console_with_tmux_wrapper(chat, Some((&bin, &tmux)))
    } else {
        writer.console(chat)
    };
    writer.tmux(&[
        "resize-window",
        "-t",
        &writer.tool.pane,
        "-x",
        "720",
        "-y",
        "40",
    ]);
    writer.tool.frame_barrier();
    if !chat {
        writer.raw(&pane, "i");
        writer.wait(
            &pane,
            "SETUP: role app is composing",
            crate::app_mode::writing,
        );
    }
    pane
}

fn type_line(writer: &Writer, pane: &str, body: &str) {
    writer.raw(pane, body);
    writer.key(pane, "Enter");
}

fn rows(rig: &Rig, action: &str) -> Vec<Event> {
    rig.events()
        .lines()
        .map(|row| Event::parse_line(row).expect("complete journal record"))
        .filter(|row| row.actor == "console:local" && row.action == action)
        .collect()
}

fn holds_admission(dir: &Path) -> bool {
    ae::store::open(dir)
        .console_admission_now()
        .is_err_and(|why| why.kind() == ErrorKind::WouldBlock)
}

struct Reached {
    pid: String,
    id: String,
    pane_wire: String,
    rollout: Vec<u8>,
}

fn reach(writer: &Writer, pane: &str, cut: Cut) -> Reached {
    let rollout = rollout_path(&writer.tool, THREAD);
    let before = fs::read(&rollout).expect("SETUP: rollout before user input");
    let pid_line = writer.tmux(&[
        "display-message",
        "-p",
        "-t",
        pane,
        "#{pane_pid} #{pane_current_command}",
    ]);
    let (pid, command) = pid_line
        .trim()
        .split_once(' ')
        .expect("SETUP: owner process");
    assert_eq!(command, "ae");
    assert!(pid.parse::<u32>().is_ok_and(|pid| pid > 1));
    type_line(writer, pane, &format!("@lead {BODY}"));
    let owner = super::super::signal(&writer.root, "cut-reached");
    assert_eq!(
        owner.trim(),
        pid,
        "SETUP: transport runs under the owned writer"
    );

    let markers = rows(&writer.tool, "steer-input");
    assert_eq!(
        markers.len(),
        1,
        "SETUP: exactly one durable marker at the cut"
    );
    let id = markers[0]
        .reference
        .clone()
        .expect("SETUP: marked request id");
    assert!(ae::tracked::is_request_id(&id));
    assert!(
        holds_admission(&writer.tool.dir),
        "SETUP: real submit holds admission across transport"
    );
    assert_no_kept_draft(&writer.tool.dir);
    if cut == Cut::BeforePaste {
        assert!(
            wire(&writer.tool).is_empty(),
            "SETUP: no paste or key before transport"
        );
    } else {
        let payload = read_paste(&writer.tool, cut == Cut::AfterEnter);
        assert_eq!(
            request_id(&payload, BODY),
            id,
            "SETUP: paste belongs to the marker"
        );
    }
    assert_eq!(fs::read(&rollout).expect("rollout at the cut"), before);
    assert!(writer.asks().is_empty(), "SETUP: no verified opening yet");
    Reached {
        pid: pid.to_owned(),
        id,
        pane_wire: wire(&writer.tool),
        rollout: before,
    }
}

fn kill_writer(writer: &Writer, pane: &str, pid: &str) {
    let status = crate::cli::helper(Path::new("/bin/kill"))
        .args(["-KILL", pid])
        .output()
        .expect("signal the owned fixture writer");
    assert!(
        status.status.success(),
        "only the held writer process is killed: {}",
        String::from_utf8_lossy(&status.stderr)
    );
    await_evidence(CARRY_WAIT, || {
        let (ok, dead) = writer
            .tool
            .tmux(&["display-message", "-p", "-t", pane, "#{pane_dead}"]);
        ((!ok || dead.trim() != "0") && !holds_admission(&writer.tool.dir)).then_some(())
    })
    .expect("SETUP: writer died and its kernel admission lock released");
    let _ = writer.tool.tmux(&["kill-pane", "-t", pane]);
    fs::rename(
        writer.root.join("gates-owner"),
        writer.root.join("gates-before"),
    )
    .expect("SETUP: preserve the first writer's read traces");
}

fn words(screen: &str) -> String {
    screen
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn paused(screen: &str, id: &str) -> bool {
    let shown = words(screen);
    shown.contains(&id.to_ascii_lowercase())
        && shown.contains("paused")
        && shown.contains("may have landed")
        && shown.contains("running turn")
        && shown.contains("not resent")
        && shown.contains(&format!("/close {}", id.to_ascii_lowercase()))
}

fn assert_paused(writer: &Writer, pane: &str, id: &str, preview: Option<&str>) {
    let screen = writer.wait(
        pane,
        "a restarted writer must show the original Paused id",
        |s| paused(s, id) && preview.is_none_or(|body| s.contains(body)),
    );
    let count = words(&screen)
        .matches(&format!("/close {}", id.to_ascii_lowercase()))
        .count();
    assert_eq!(count, 1, "one read-only pause for {id}:\n{screen}");
    assert!(
        no_offer(&screen),
        "the interrupted ask was offered for editing"
    );
    assert!(
        !screen.contains(&format!("/retry {id}")),
        "a possible steer is never retried"
    );
}

fn await_web(web: &Web, proof: impl Fn(&Value) -> bool) -> Value {
    await_evidence(CARRY_WAIT, || {
        let reply = web.get("/api/state");
        assert_eq!(reply.status, 200);
        let chat = reply.value.get("chat").expect("SETUP: browser chat lane");
        proof(chat).then(|| chat.clone())
    })
    .expect("the browser chat never showed the expected recovery state")
}

fn web_pauses(chat: &Value, id: &str) -> usize {
    let Some(Value::Arr(rows)) = chat.get("rows") else {
        panic!("SETUP: browser chat rows")
    };
    rows.iter()
        .filter(|row| {
            let words = [
                row.get_str("kind").unwrap_or_default(),
                row.get_str("what").unwrap_or_default(),
                row.get_str("body").unwrap_or_default(),
            ]
            .join(" ");
            paused(&words, id)
        })
        .count()
}

fn assert_crash_recovery(tag: &str, cut: Cut, chat: bool) {
    let writer = writer(tag);
    let pane = start(&writer, chat, Some(cut));
    let reached = reach(&writer, &pane, cut);
    kill_writer(&writer, &pane, &reached.pid);

    let pane = start(&writer, !chat, None);
    assert_paused(&writer, &pane, &reached.id, Some(PREVIEW));
    if chat {
        assert!(writer.draft_row(&writer.screen(&pane)).trim().is_empty());
    } else {
        assert!(
            writer
                .screen(&pane)
                .lines()
                .any(|row| row.trim() == "to lead>")
        );
    }
    let web = Web::live(&writer.tool, &TestClock::new(), 0);
    let chat_view = await_web(&web, |lane| web_pauses(lane, &reached.id) == 1);
    assert!(chat_view.render().contains(PREVIEW));
    assert_no_kept_draft(&writer.tool.dir);
    assert_eq!(
        fs::read(rollout_path(&writer.tool, THREAD)).expect("same rollout"),
        reached.rollout
    );
    assert_eq!(rows(&writer.tool, "steer-input").len(), 1);
    assert!(writer.asks().is_empty());
    assert_wire(&writer.tool, &reached.pane_wire);
}

#[test]
fn kill_between_waiting_copy_deletion_and_paste_recovers_the_original_id() {
    assert_crash_recovery("sr-cut-delete", Cut::BeforePaste, true);
}

#[test]
fn kill_between_paste_and_receipt_before_enter_recovers_the_original_id() {
    assert_crash_recovery("sr-cut-paste", Cut::AfterPaste, false);
}

#[test]
fn kill_between_paste_and_receipt_after_enter_recovers_the_original_id() {
    assert_crash_recovery("sr-cut-enter", Cut::AfterEnter, true);
}

#[test]
fn a_second_window_shows_no_pause_during_a_live_steer_then_shows_its_ask() {
    let writer = writer("sr-live");
    let pane = start(&writer, true, Some(Cut::AfterEnter));
    let reached = reach(&writer, &pane, Cut::AfterEnter);
    append_ask(&writer.tool, SECOND, "Other ask read control");
    let clock = TestClock::new();
    let web = Web::live(&writer.tool, &clock, 0);
    let live_chat = await_web(&web, |lane| {
        lane.render().contains("Other ask read control")
    });
    assert_eq!(web_pauses(&live_chat, &reached.id), 0);
    assert!(holds_admission(&writer.tool.dir));
    let payload = read_paste(&writer.tool, true);
    add_receipt(&writer.tool, ACTIVE, &payload);
    fs::write(writer.root.join("cut-release"), "").expect("release the live transport");
    await_evidence(CARRY_WAIT, || (writer.asks().len() == 2).then_some(()))
        .expect("SETUP: live worker settled the exact receipt");
    clock.advance(10);
    let settled = await_web(&web, |lane| {
        let Some(Value::Arr(rows)) = lane.get("rows") else {
            return false;
        };
        rows.iter().any(|row| {
            row.get_str("kind") == Some("asked")
                && row.get_str("body").is_some_and(|body| body.contains(BODY))
        })
    });
    assert_eq!(web_pauses(&settled, &reached.id), 0);
    assert_eq!(
        writer.asks()[1].reference.as_deref(),
        Some(reached.id.as_str())
    );
    assert_wire(&writer.tool, &reached.pane_wire);
}

fn write_marker(writer: &Writer, id: &str, extra: &str, named: bool) {
    let key = if named {
        format!(",\"ref\":\"{id}\"")
    } else {
        String::new()
    };
    append_journal(
        &writer.tool,
        &format!(
            "{{\"ts\":\"2026-12-15T00:00:00Z\",\"actor\":\"console:local\",\"action\":\"steer-input\",\"summary\":\"steer aabb0001 {DIGEST}\"{key}{extra}}}\n"
        ),
    );
}

fn append_journal(rig: &Rig, row: &str) {
    use std::io::Write as _;
    fs::OpenOptions::new()
        .append(true)
        .open(rig.dir.join("events.jsonl"))
        .expect("SETUP: open the private journal")
        .write_all(row.as_bytes())
        .expect("SETUP: append fixture bytes");
}

#[test]
fn a_missing_body_does_not_hide_the_pause_and_a_web_ask_does_not_settle_it() {
    let writer = writer("sr-origin");
    write_marker(&writer, FIRST, "", true);
    write_marker(&writer, SECOND, ",\"origin\":\"web:local\"", true);
    append_journal(
        &writer.tool,
        &format!(
            "{{\"ts\":\"2026-12-15T00:00:01Z\",\"actor\":\"console:local\",\"action\":\"ask\",\"ref\":\"{FIRST}\",\"origin\":\"web:local\",\"summary\":\"Different origin\"}}\n"
        ),
    );
    let pane = start(&writer, true, None);
    assert_paused(&writer, &pane, FIRST, None);
    assert!(!paused(&writer.screen(&pane), SECOND));
    assert!(wire(&writer.tool).is_empty());
    let web = Web::live(&writer.tool, &TestClock::new(), 0);
    let chat = await_web(&web, |lane| web_pauses(lane, FIRST) == 1);
    assert_eq!(
        web_pauses(&chat, SECOND),
        0,
        "web claims stay separate from the console lane"
    );
}

#[test]
fn damaged_or_unfinished_steer_records_report_recovery_coverage() {
    for case in ["origin", "ref", "unfinished"] {
        let writer = writer(&format!("sr-gap-{case}"));
        write_marker(&writer, FIRST, "", true);
        match case {
            "origin" => write_marker(&writer, SECOND, ",\"origin\":7", true),
            "ref" => write_marker(&writer, SECOND, "", false),
            _ => append_journal(&writer.tool, "{\"action\":\"steer-input\""),
        }
        let web = Web::live(&writer.tool, &TestClock::new(), 0);
        let chat = await_web(&web, |lane| {
            let Some(Value::Arr(notes)) = lane.get("coverage") else {
                return false;
            };
            notes
                .iter()
                .filter_map(Value::as_str)
                .any(|line| line.to_ascii_lowercase().contains(COVERAGE))
        });
        assert_eq!(
            web_pauses(&chat, FIRST),
            1,
            "complete placeable rows survive damage"
        );
        assert_eq!(web_pauses(&chat, SECOND), 0);
        assert!(wire(&writer.tool).is_empty());
    }
}

#[test]
fn close_after_restart_is_once_only_and_append_failure_keeps_the_pause() {
    let writer = writer("sr-close");
    let copy = b"@lead Already possibly delivered";
    let marker = format!(
        "{{\"ts\":\"2026-12-15T00:00:00Z\",\"actor\":\"console:local\",\"action\":\"steer-input\",\"ref\":\"{FIRST}\",\"summary\":\"steer aabb0001 {}\"}}\n",
        ae::install::sha256_hex(copy)
    );
    append_journal(&writer.tool, &marker);
    fs::write(writer.tool.dir.join("console.draft"), copy).expect("SETUP: matching orphan");
    let pane = start(&writer, true, None);
    assert_paused(&writer, &pane, FIRST, None);
    assert_kept_drafts(&writer.tool.dir, &[copy]);

    let store = ae::store::open(&writer.tool.dir);
    let events_hold = store
        .hold_events()
        .expect("SETUP: real journal lock held by another writer");
    type_line(&writer, &pane, &format!("/close {FIRST}"));
    writer.wait(&pane, "failed close explains its refusal", |s| {
        s.contains("refused") && s.contains("the journal is busy")
    });
    assert!(rows(&writer.tool, "steer-closed").is_empty());
    drop(events_hold);
    let web = Web::live(&writer.tool, &TestClock::new(), 0);
    await_web(&web, |lane| web_pauses(lane, FIRST) == 1);

    type_line(&writer, &pane, &format!("/close {FIRST}"));
    await_evidence(CARRY_WAIT, || {
        (rows(&writer.tool, "steer-closed").len() == 1).then_some(())
    })
    .expect("exact close must append one durable close for the recovered id");
    let closed = rows(&writer.tool, "steer-closed");
    assert_eq!(closed[0].reference.as_deref(), Some(FIRST));
    type_line(&writer, &pane, "/quit");
    await_evidence(CARRY_WAIT, || {
        let (ok, dead) = writer
            .tool
            .tmux(&["display-message", "-p", "-t", &pane, "#{pane_dead}"]);
        (!ok || dead.trim() != "0").then_some(())
    })
    .expect("SETUP: closed writer exited");
    let _ = writer.tool.tmux(&["kill-pane", "-t", &pane]);
    fs::rename(
        writer.root.join("gates-owner"),
        writer.root.join("gates-before"),
    )
    .expect("SETUP: preserve the first writer's read traces");
    let pane = start(&writer, true, None);
    let screen = writer.screen(&pane);
    assert!(!paused(&screen, FIRST));
    assert!(no_offer(&screen));
    assert_eq!(rows(&writer.tool, "steer-closed").len(), 1);
    assert_kept_drafts(&writer.tool.dir, &[copy]);
    assert!(wire(&writer.tool).is_empty());
}

fn append_ask(rig: &Rig, id: &str, body: &str) {
    append_journal(
        rig,
        &format!(
            "{{\"ts\":\"2026-12-15T00:00:02Z\",\"actor\":\"console:local\",\"action\":\"ask\",\"target\":\"lead\",\"ref\":\"{id}\",\"summary\":\"{body}\"}}\n"
        ),
    );
}

#[test]
fn a_reader_without_an_unsettled_marker_never_takes_admission() {
    let writer = writer("sr-no-lock");
    let path = writer.tool.dir.join(".console-admission.lock");
    append_ask(&writer.tool, FIRST, "Closed-scope no-lock control");
    assert!(!path.exists(), "SETUP: nothing has attempted admission");
    let web = Web::live(&writer.tool, &TestClock::new(), 0);
    let chat = await_web(&web, |lane| {
        lane.render().contains("Closed-scope no-lock control")
    });
    assert_eq!(web_pauses(&chat, FIRST), 0);
    assert!(
        !path.exists(),
        "an ordinary lane read must not acquire admission"
    );
}

#[test]
fn a_later_verified_opening_ends_the_recovered_pause_without_a_steer_close() {
    let writer = writer("sr-later-ask");
    write_marker(&writer, FIRST, "", true);
    let pane = start(&writer, true, None);
    assert_paused(&writer, &pane, FIRST, None);

    let journal = writer.tool.dir.join("events.jsonl");
    let before = fs::read(&journal).expect("SETUP: pure marker journal");
    append_ask(
        &writer.tool,
        FIRST,
        "Verified opening that raced the displayed pause",
    );
    let after = fs::read(&journal).expect("SETUP: verified opening is durable");
    assert_ne!(before, after);
    type_line(&writer, &pane, &format!("/close {FIRST}"));
    writer.wait(&pane, "chat prints the verified opening", |s| {
        s.contains("Verified opening that raced the displayed pause")
    });
    writer.raw(&pane, "Q");
    writer.wait(
        &pane,
        "the loop processed the close before repainting input",
        |s| s.lines().any(|row| row.starts_with("to lead> Q")),
    );
    let web = Web::live(&writer.tool, &TestClock::new(), 0);
    let current = await_web(&web, |lane| {
        lane.render()
            .contains("Verified opening that raced the displayed pause")
    });
    assert_eq!(web_pauses(&current, FIRST), 0);
    assert!(rows(&writer.tool, "steer-closed").is_empty());
    assert!(
        rows(&writer.tool, "cancel").is_empty(),
        "closing the recovered pause canceled the verified ask"
    );
    let asks = writer.asks();
    assert_eq!(asks.len(), 1);
    let ask = &asks[0];
    assert_eq!(ask.reference.as_deref(), Some(FIRST));
    assert!(ask.unverifiable.is_none());
    assert_eq!(
        ask.summary.as_deref(),
        Some("Verified opening that raced the displayed pause")
    );
    assert_no_kept_draft(&writer.tool.dir);
    assert!(wire(&writer.tool).is_empty());
}

#[test]
fn a_pause_does_not_prevent_offering_an_unrelated_orphan() {
    let writer = writer("sr-unrelated");
    write_marker(&writer, FIRST, "", true);
    let orphan = "An unrelated draft from a different window.";
    fs::write(writer.tool.dir.join("console.draft"), orphan).expect("SETUP: unrelated orphan");
    let pane = start(&writer, true, None);
    writer.wait(
        &pane,
        "SETUP: the unrelated old draft is offered",
        offer_shown,
    );
    writer.key(&pane, "Enter");
    let screen = writer.wait(
        &pane,
        "the owner chooses the unrelated line for editing",
        |s| {
            s.lines()
                .any(|line| line.starts_with("to lead>") && line.contains(orphan))
        },
    );
    assert!(screen.contains(orphan));
    assert!(
        wire(&writer.tool).is_empty(),
        "accepting the unrelated draft does not send anything"
    );
    assert!(writer.asks().is_empty());
}

#[test]
fn a_chat_own_queue_and_the_recovered_lane_show_one_paused_id() {
    let writer = writer("sr-dedup");
    let other = title_for(super::OTHER_THREAD);
    writer
        .tool
        .arm_frame("onpaste", &format!("\x1b]2;{other}\x07{BUSY}"));
    let pane = start(&writer, true, None);
    type_line(&writer, &pane, &format!("@lead {BODY}"));
    let payload = read_paste(&writer.tool, false);
    let id = request_id(&payload, BODY);
    let before = wire(&writer.tool);
    assert_paused(&writer, &pane, &id, None);
    let web = Web::live(&writer.tool, &TestClock::new(), 0);
    await_web(&web, |lane| web_pauses(lane, &id) == 1);
    // Reading the recovered row from another process must not add another
    // copy of the same paused request to the carrier's visible queue/lane.
    assert_paused(&writer, &pane, &id, None);
    assert!(writer.asks().is_empty());
    assert_wire(&writer.tool, &before);
}

#[test]
fn a_bad_body_path_cannot_be_used_as_the_recovered_preview() {
    let writer = writer("sr-body");
    let messages = writer.tool.dir.join("messages");
    fs::create_dir_all(&messages).expect("SETUP: private stored messages");
    let other = messages.join(format!("{SECOND}.ask.aabbcc.txt"));
    let sentinel = "This other request's confidential text";
    let measured_id = "ae-20261214T210000Z-0badc0de";
    let record = ACTIVE
        .lines()
        .find(|row| row.contains(measured_id) && row.contains(r#""role":"user""#))
        .and_then(|row| ae::json::parse(row).ok())
        .expect("SETUP: measured owner body");
    let Some(Value::Arr(parts)) = record.get("payload").and_then(|p| p.get("content")) else {
        panic!("SETUP: measured owner contents")
    };
    let body = parts[0]
        .get_str("text")
        .expect("SETUP: measured owner text")
        .replace(measured_id, FIRST)
        .replace("please also check the footer wording", sentinel);
    assert_eq!(ae::tracked::uncompose_ask(&body, FIRST), Some(sentinel));
    fs::write(&other, body).expect("SETUP: private wrong-id body");
    let member = format!(
        ",\"body_file\":{}",
        Value::str(other.to_string_lossy()).render()
    );
    write_marker(&writer, FIRST, &member, true);
    let web = Web::live(&writer.tool, &TestClock::new(), 0);
    let chat = await_web(&web, |lane| web_pauses(lane, FIRST) == 1);
    assert!(!chat.render().contains(sentinel));
}

#[test]
fn a_damaged_marker_with_an_id_still_shows_its_pause() {
    let writer = writer("sr-named-conflict");
    append_journal(
        &writer.tool,
        &format!(
            "{{\"ts\":\"2026-12-15T00:00:00Z\",\"actor\":\"console:local\",\"action\":\"steer-input\",\"ref\":\"{FIRST}\",\"summary\":\"broken marker\"}}\n"
        ),
    );
    let pane = start(&writer, true, None);
    assert_paused(&writer, &pane, FIRST, None);
    assert!(wire(&writer.tool).is_empty());
}

fn age_journal(path: &Path) {
    use std::fmt::Write as _;
    use std::io::Write as _;
    let mut pad = String::new();
    for at in 0..1005 {
        writeln!(
            pad,
            "{{\"ts\":\"2026-12-15T00:01:00Z\",\"actor\":\"human\",\"action\":\"memo\",\"summary\":\"resume-trim-control-{at}\"}}"
        )
        .expect("format ordinary history");
    }
    fs::OpenOptions::new()
        .append(true)
        .open(path)
        .expect("SETUP: private retained event log")
        .write_all(pad.as_bytes())
        .expect("SETUP: age the marker out of the newest 1000 lines");
}

fn assert_pause_through_trim(tag: &str, cut: Cut) {
    use crate::clientfollow_resume_spec::{Rig as ResumeRig, Shape};

    // The carrier writes the real marker and body. Copy this exact durable
    // state, and nothing about its process or queue, into the launch rig.
    let carrier = writer(tag);
    let pane = start(&carrier, true, Some(cut));
    let reached = reach(&carrier, &pane, cut);
    kill_writer(&carrier, &pane, &reached.pid);

    let resume = ResumeRig::new(tag, Shape::Flagless);
    resume.launch();
    let dir = resume.dir();
    let marker = rows(&carrier.tool, "steer-input")
        .pop()
        .expect("real marker");
    let original = Path::new(marker.body_file.as_deref().expect("real stored body name"));
    let messages = dir.join("messages");
    fs::create_dir_all(&messages).expect("SETUP: retained messages directory");
    fs::copy(
        original,
        messages.join(original.file_name().expect("body file")),
    )
    .expect("SETUP: carry's original stored body bytes");
    let journal = dir.join("events.jsonl");
    fs::write(&journal, carrier.tool.events()).expect("SETUP: carry's exact journal");
    age_journal(&journal);
    assert!(resume.tmux(&["kill-session", "-t", "=cfsession"]).0);
    let launched = resume.resume();
    assert!(
        launched.status.success(),
        "SETUP: real resume: {}",
        String::from_utf8_lossy(&launched.stderr)
    );
    let kept = fs::read_to_string(journal).expect("retained journal after real resume");
    assert!(
        !kept.contains("resume-trim-control-0\""),
        "SETUP: resume really did cut"
    );
    let view = resume
        .command()
        .args(["chat", "cfsession"])
        .output()
        .expect("start a fresh real chat reader after resume");
    assert!(
        view.status.success(),
        "SETUP: fresh chat reader {:?}",
        view.status
    );
    let printed = String::from_utf8_lossy(&view.stdout);
    assert!(
        paused(&printed, &reached.id),
        "aged journal-only pause is missing: {printed}"
    );
    assert!(printed.contains(PREVIEW));
    assert_no_kept_draft(&dir);
    assert_wire(&carrier.tool, &reached.pane_wire);
}

#[test]
fn a_real_resume_keeps_the_pause_after_deletion_before_paste() {
    assert_pause_through_trim("sr-trim-del", Cut::BeforePaste);
}

#[test]
fn a_real_resume_keeps_the_pause_after_paste_before_enter() {
    assert_pause_through_trim("sr-trim-paste", Cut::AfterPaste);
}

#[test]
fn a_real_resume_keeps_the_pause_after_enter_before_receipt() {
    assert_pause_through_trim("sr-trim-key", Cut::AfterEnter);
}
#[path = "busy_send_withheld_spec.rs"]
mod withheld_spec;
