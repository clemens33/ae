use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::{Output, Stdio};

const SESSION: &str = "0199c0de-3333-4890-abcd-ef0123456789";
const OTHER: &str = "0199c0de-4444-4890-abcd-ef0123456789";
const START: &str = "0199c0de-5555-4890-abcd-ef0123456789";
const BODY: &str = "frozen resubmit body";
const FRAMED: &str = "⟦ae:msg from tui⟧\nfrozen resubmit body";
const DONE: &str = "✻ Worked · done in 1s";

// tmux remains the actual transport. The wrapper can withhold one externally
// observable effect or spoil a capture, and records every input operation.
const TMUX_FAULT: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
my $tmux = $ENV{RESUBMIT_REAL_TMUX};
my $trace = $ENV{RESUBMIT_TRACE};
my $mode = $ENV{RESUBMIT_FAULT};
my $seen = "$trace.seen";
my ($verb) = grep { /^(send-keys|paste-buffer|load-buffer|delete-buffer|capture-pane)$/ } @ARGV;
if (defined $verb) {
    if ($verb ne 'capture-pane') {
        open(my $log, '>>', $trace) or die;
        print $log $verb, ($verb eq 'send-keys' ? ":$ARGV[-1]" : ''), "\n";
        close $log;
    }
    exit 1 if $verb eq 'paste-buffer' && $mode eq 'reject-paste';
    if ($verb eq 'paste-buffer' && $mode eq 'hide-paste') {
        my $status = system {$tmux} $tmux, @ARGV;
        exit 1 if $status != 0;
        open(my $mark, '>', $seen) or die;
        close $mark;
        exit 0;
    }
    if ($verb eq 'send-keys' && $ARGV[-1] eq 'Enter') {
        if ($ENV{RESUBMIT_PHASE} eq 'resubmit') {
            my $spent = 0;
            if (open(my $journal, '<', $ENV{RESUBMIT_LEDGER})) {
                while (<$journal>) {
                    $spent = 1 if /"action":"resubmit"/ && /"outcome":"attempt"/;
                }
                close $journal;
            }
            if (!$spent) {
                open(my $log, '>>', $trace) or die;
                print $log "unspent-at-enter\n";
                close $log;
            }
        }
        exit 1 if $mode eq 'reject-enter';
        exit 0 if $mode eq 'drop-enter';
        if ($mode eq 'blind-after-enter') {
            open(my $mark, '>', $seen) or die;
            close $mark;
            exit 0;
        }
    }
    if ($verb eq 'capture-pane' && -e $seen) {
        exit 1 if $mode eq 'blind-after-enter';
        if ($mode eq 'hide-paste') {
            print "fake capture without a composer\n";
            exit 0;
        }
    }
}
exec {$tmux} $tmux, @ARGV;
die "exec private tmux: $!";
"#;

fn frame(top: &str) -> String {
    let line = "─".repeat(400);
    format!("{top}\n{line}\n❯ \n{line}\n🧠 fake context\n⏵⏵ bypass permissions on\n")
}

struct Seat {
    rig: Rig,
    path: String,
    tmux: PathBuf,
    trace: PathBuf,
}

impl Seat {
    fn new(tag: &str) -> Self {
        let rig = Rig::with_mode_frame(tag, "claude", 0, "resubmit-frame", Some(&frame(DONE)));
        let (_, pid) = rig.tmux(&["display-message", "-p", "-t", &rig.pane, "#{pane_pid}"]);
        let pid = pid.trim().parse::<u32>().expect("SETUP: live pane pid");
        assert!(
            ae::procs::snapshot().is_some_and(|table| {
                table
                    .iter()
                    .any(|row| row.pid == pid && row.comm.rsplit('/').next() == Some("claude"))
            }),
            "SETUP: the real process table sees one Claude in the fake pane"
        );
        assert!(
            rig.tmux(&[
                "set-option",
                "-t",
                &rig.session,
                "@ae_session_uuid",
                SESSION
            ])
            .0
        );
        let meta = rig.dir.join("meta");
        let text = fs::read_to_string(&meta).expect("SETUP: target meta");
        fs::write(
            meta,
            format!(
                "{}session_id={SESSION}\nlaunched.main=main:{START}:{pid}\nlaunched_model.main=sonnet\nlaunched_effort.main=-\n",
                text.replace("launch_id.main=tok-rig", &format!("launch_id.main={START}"))
            ),
        )
        .expect("SETUP: current launch facts");
        fs::write(rig.scratch.join("control.show-overview-paste"), []).expect("SETUP: draw drafts");
        assert_eq!(
            rig.await_frame(DONE).state,
            ae::harness_state::HarnessState::Idle,
            "SETUP: the original fixture is idle"
        );
        let path = std::env::var("PATH").expect("SETUP: PATH");
        let tmux = std::env::split_paths(&path)
            .map(|dir| dir.join("tmux"))
            .find(|bin| bin.is_file())
            .expect("SETUP: real tmux on PATH");
        let wrapper = rig.scratch.join("tmux");
        fs::write(&wrapper, TMUX_FAULT).expect("SETUP: transport fault fixture");
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755))
            .expect("SETUP: executable transport fixture");
        crate::warm::script(&wrapper);
        let path = format!("{}:{path}", rig.scratch.display());
        let trace = rig.scratch.join("native-input");
        Self {
            rig,
            path,
            tmux,
            trace,
        }
    }

    fn command(
        &self,
        caller: &str,
        action: &str,
        words: &[&str],
        fault: &str,
    ) -> super::super::cli::Runner {
        let mut command = ae();
        command
            .env("AE_HOME", &self.rig.scratch)
            .env("TMUX", format!("{},0,0", self.rig.sock.display()))
            .env("TMUX_PANE", caller)
            .env_remove("AE_SENDER_OVERRIDE")
            .env("PATH", &self.path)
            .env("RESUBMIT_REAL_TMUX", &self.tmux)
            .env("RESUBMIT_TRACE", &self.trace)
            .env("RESUBMIT_FAULT", fault)
            .env("RESUBMIT_PHASE", action)
            .env("RESUBMIT_LEDGER", self.rig.dir.join("events.jsonl"))
            .env("AE_SEND_DEFER_SEC", "0")
            .arg(format!("@{}", self.rig.session))
            .arg(action)
            .args(words)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn send(&self, body: &str, fault: &str) -> Output {
        self.command(&self.rig.pane, "send", &["tui", body], fault)
            .output()
            .expect("SETUP: real send helper")
    }

    fn recover(&self, fault: &str) -> Output {
        self.command(&self.rig.pane, "resubmit", &["tui"], fault)
            .output()
            .expect("real resubmit helper")
    }

    fn stage(&self, body: &str, fault: &str, visible: &str) {
        let sent = self.send(body, fault);
        assert!(
            self.trace().lines().any(|line| line == "paste-buffer"),
            "SETUP: no paste: {sent:?}"
        );
        assert_eq!(
            self.rig.enter_count(),
            0,
            "SETUP: original Enter must not reach the TUI"
        );
        assert!(
            await_evidence(WITNESS_WAIT, || self
                .screen()
                .contains(visible)
                .then_some(()))
            .is_some(),
            "SETUP: real delivery did not stage {visible}: {sent:?}"
        );
        assert!(
            fs::read_to_string(&self.rig.received)
                .expect("SETUP: receipt")
                .is_empty()
        );
        self.reset_trace();
    }

    fn replace(&self, draft: &str, new_frame: &str) {
        fs::write(self.rig.scratch.join("control"), new_frame).expect("SETUP: changed display");
        let replaced = self.rig.scratch.join("control.replaced");
        fs::remove_file(&replaced).unwrap_or_else(|error| {
            assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        });
        let temp = self.rig.scratch.join("draft.next");
        fs::write(&temp, draft).expect("SETUP: draft");
        fs::rename(temp, self.rig.scratch.join("control.replace")).expect("SETUP: publish draft");
        assert!(
            await_evidence(WITNESS_WAIT, || {
                if !replaced.is_file() {
                    return None;
                }
                let drawn = self.screen();
                let frame_visible = new_frame
                    .lines()
                    .next()
                    .is_some_and(|row| drawn.contains(row));
                let draft_visible = match draft.lines().last() {
                    Some(row) => drawn.contains(row),
                    None if new_frame.starts_with(DONE) => !deliver::input_busy(
                        &self.rig.server(),
                        &self.rig.pane,
                        InputModel::BorderDelimited,
                    ),
                    None => true,
                };
                (frame_visible && draft_visible).then_some(())
            })
            .is_some(),
            "SETUP: fake must acknowledge the change after drawing"
        );
    }

    fn screen(&self) -> String {
        let (ok, frame) = self
            .rig
            .tmux(&["capture-pane", "-ep", "-t", &self.rig.pane]);
        assert!(ok, "SETUP: capture private pane");
        frame
    }

    fn body_path(&self) -> PathBuf {
        let all: Vec<_> = fs::read_dir(self.rig.dir.join("messages"))
            .expect("SETUP: messages")
            .map(|entry| entry.expect("SETUP: body").path())
            .collect();
        let [file] = all.as_slice() else {
            panic!("SETUP: expected one stored body, got {all:?}");
        };
        file.clone()
    }

    fn trace(&self) -> String {
        fs::read_to_string(&self.trace).unwrap_or_default()
    }

    fn reset_trace(&self) {
        fs::write(&self.trace, []).expect("SETUP: recapture future input attempts");
        let mark = self.trace.with_extension("seen");
        if mark.exists() {
            fs::remove_file(mark).expect("SETUP: clear transport fault witness");
        }
    }

    fn receipts(&self) -> Vec<String> {
        self.rig
            .events()
            .lines()
            .filter(|line| line.contains("\"action\":\"paste-receipt\""))
            .map(ToOwned::to_owned)
            .collect()
    }

    fn outcomes(&self, outcome: &str) -> usize {
        self.rig
            .events()
            .lines()
            .filter(|line| {
                line.contains("\"action\":\"resubmit\"")
                    && line.contains(&format!("\"outcome\":\"{outcome}\""))
            })
            .count()
    }

    fn refuse(&self, output: &Output, class: &str, previous: &str) {
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let err = String::from_utf8_lossy(&output.stderr);
        assert!(err.contains(&format!("REFUSED — {class}:")), "{err}");
        assert!(
            self.trace().is_empty(),
            "refusal mutated tmux: {}",
            self.trace()
        );
        assert_eq!(self.screen(), previous, "refusal changed the pane");
        assert_eq!(self.rig.enter_count(), 0, "refusal sent a real Enter");
    }

    fn positive(&self, output: &Output, received: &str) {
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(
            self.trace(),
            "send-keys:Enter\n",
            "the entire mutation trace"
        );
        assert_eq!(self.rig.submitted(), received, "expected tool input");
        assert_eq!(self.rig.enter_count(), 1);
        assert_eq!(self.outcomes("attempt"), 1);
        assert_eq!(self.outcomes("submitted"), 1);
    }
}

#[test]
fn resubmit_the_real_direct_paste_once() {
    let seat = Seat::new("rsdirect");
    seat.stage(BODY, "drop-enter", BODY);
    seat.positive(&seat.recover(""), FRAMED);
    let receipts = seat.receipts();
    let [receipt] = receipts.as_slice() else {
        panic!("one receipt must be written by real send: {receipts:?}");
    };
    assert!(receipt.contains(&format!("\"paste_pane\":\"{}\"", seat.rig.pane)));
    assert!(receipt.contains(&format!("\"paste_session_uuid\":\"{SESSION}\"")));
    assert!(receipt.contains(&format!("\"paste_start\":\"main:{START}:")));
    assert!(!receipt.contains("\"paste_pointer\""));
    assert_eq!(
        fs::read_to_string(seat.body_path()).expect("saved body"),
        FRAMED
    );
}

#[test]
fn resubmit_the_real_notice_pastes_only_its_pointer() {
    let seat = Seat::new("rsnotice");
    let body = "oversize".repeat(1_200);
    seat.stage(&body, "hide-paste", "LONG BODY");
    let receipts = seat.receipts();
    let [receipt] = receipts.as_slice() else {
        panic!("real unproved notice must have one paste receipt: {receipts:?}");
    };
    let event = ae::json::parse(receipt).expect("journal row");
    let pointer = event
        .get("paste_pointer")
        .and_then(ae::json::Value::as_str)
        .expect("the exact pointer");
    assert!(pointer.contains("LONG BODY"));
    assert!(!pointer.contains(&body));
    seat.positive(&seat.recover(""), pointer);
    assert!(
        seat.rig.events().contains("\"action\":\"send\""),
        "the notice's success is recorded"
    );
}

#[test]
fn resubmit_refuses_even_an_exact_draft_if_the_paste_failed() {
    let seat = Seat::new("rspastefailed");
    let sent = seat.send(BODY, "reject-paste");
    assert_eq!(sent.status.code(), Some(1), "{sent:?}");
    assert!(
        seat.trace().contains("paste-buffer"),
        "SETUP: injected failure reached paste"
    );
    assert_eq!(
        fs::read_to_string(seat.body_path()).expect("stored draft"),
        FRAMED
    );
    assert!(seat.receipts().is_empty(), "a saved body is not a paste");
    seat.replace(FRAMED, &frame(DONE));
    seat.reset_trace();
    let before = seat.screen();
    seat.refuse(&seat.recover(""), "no-receipt", &before);
}

#[test]
fn resubmit_refuses_legacy_unconfirmed_without_a_paste_receipt() {
    let seat = Seat::new("rslegacy");
    seat.stage(BODY, "drop-enter", BODY);
    let ledger = seat.rig.dir.join("events.jsonl");
    let ordinary: String = seat
        .rig
        .events()
        .lines()
        .filter(|line| !line.contains("\"action\":\"paste-receipt\""))
        .map(|line| format!("{line}\n"))
        .collect();
    assert!(
        ordinary.contains("[unconfirmed]"),
        "SETUP: original journal row must survive"
    );
    fs::write(ledger, ordinary).expect("SETUP: simulate pre-upgrade journal");
    let before = seat.screen();
    seat.refuse(&seat.recover(""), "no-receipt", &before);
}

#[test]
fn resubmit_refuses_wrong_process_body_or_composer() {
    for case in [
        "seat",
        "record",
        "start",
        "body",
        "different",
        "chip",
        "empty",
        "busy",
        "unknown",
        "dialog",
    ] {
        let seat = Seat::new(&format!("rs{case}"));
        seat.stage(BODY, "drop-enter", BODY);
        let class = match case {
            "seat" => {
                let ledger = seat.rig.dir.join("events.jsonl");
                let pane = format!("\"paste_pane\":\"{}\"", seat.rig.pane);
                let events = seat.rig.events();
                assert!(events.contains(&pane), "SETUP: original pane was recorded");
                fs::write(ledger, events.replace(&pane, "\"paste_pane\":\"%999\""))
                    .expect("SETUP: a receipt for a different pane");
                "seat"
            }
            "record" => {
                let ledger = seat.rig.dir.join("events.jsonl");
                let receipt = seat.receipts();
                let [receipt] = receipt.as_slice() else {
                    panic!("SETUP: exactly one receipt: {receipt:?}");
                };
                fs::write(ledger, format!("{receipt}\n"))
                    .expect("SETUP: an orphaned paste receipt");
                "record"
            }
            "start" => {
                let meta = seat.rig.dir.join("meta");
                let old = fs::read_to_string(&meta).expect("SETUP: meta");
                let old_row = old
                    .lines()
                    .find(|line| line.starts_with("launched.main="))
                    .expect("SETUP: launch");
                fs::write(
                    meta,
                    old.replace(old_row, &format!("launched.main=main:{START}:1")),
                )
                .expect("SETUP: changed launch process");
                "tool-start"
            }
            "body" => {
                fs::write(seat.body_path(), format!("{FRAMED}!")).expect("SETUP: changed file");
                "body"
            }
            "different" => {
                let draft = FRAMED.replace("body", "copy");
                assert_eq!(draft.len(), FRAMED.len());
                seat.replace(&draft, &frame(DONE));
                "composer"
            }
            "chip" => {
                seat.replace("[Pasted text #1 +1 lines]", &frame(DONE));
                "composer"
            }
            "empty" => {
                seat.replace("", &frame(DONE));
                "composer"
            }
            "busy" => {
                seat.replace(FRAMED, &frame("✶ Thinking… (2s)"));
                "not-idle"
            }
            "unknown" => {
                seat.replace(FRAMED, &frame("unmeasured fixture line"));
                "not-idle"
            }
            "dialog" => {
                seat.replace("", HUMAN_CLAUDE);
                "prompt"
            }
            _ => unreachable!(),
        };
        let before = seat.screen();
        seat.refuse(&seat.recover(""), class, &before);
        assert_eq!(
            seat.outcomes("attempt"),
            0,
            "{case} must leave the receipt usable"
        );
    }
}

#[test]
fn resubmit_spends_before_the_key_and_cannot_replay_an_unverified_attempt() {
    for (fault, outcome) in [
        ("drop-enter", "still-staged"),
        ("blind-after-enter", "unreadable"),
        ("reject-enter", "enter-failed"),
    ] {
        let seat = Seat::new(outcome);
        seat.stage(BODY, "drop-enter", BODY);
        let before = seat.screen();
        let recovered = seat.recover(fault);
        assert_eq!(recovered.status.code(), Some(1), "{recovered:?}");
        assert_eq!(seat.trace(), "send-keys:Enter\n", "{outcome}");
        assert_eq!(seat.outcomes("attempt"), 1);
        assert_eq!(seat.outcomes(outcome), 1);
        assert_eq!(seat.outcomes("submitted"), 0);
        // Model termination after the key by dropping only the outcome row.
        let interrupted: String = seat
            .rig
            .events()
            .lines()
            .filter(|line| {
                !(line.contains("\"action\":\"resubmit\"")
                    && line.contains(&format!("\"outcome\":\"{outcome}\"")))
            })
            .map(|line| format!("{line}\n"))
            .collect();
        fs::write(seat.rig.dir.join("events.jsonl"), interrupted).expect("SETUP: lost result");
        seat.reset_trace();
        seat.refuse(&seat.recover(""), "spent", &before);
    }
}

#[test]
fn resubmit_writes_no_key_if_the_attempt_journal_cannot_be_locked() {
    let seat = Seat::new("rsjournal");
    seat.stage(BODY, "drop-enter", BODY);
    let before = seat.screen();
    let lock = ae::store::lock_path(&seat.rig.dir.join("events.jsonl"));
    if lock.is_file() {
        fs::remove_file(&lock).expect("SETUP: replace the lock node");
    }
    fs::create_dir(lock).expect("SETUP: the ledger remains readable but its write lock fails");
    seat.refuse(&seat.recover(""), "journal", &before);
    assert_eq!(seat.outcomes("attempt"), 0);
}

#[test]
fn resubmit_concurrent_calls_send_only_one_enter() {
    let seat = Seat::new("rsrace");
    seat.stage(BODY, "drop-enter", BODY);
    let clients: Vec<_> = (0..2)
        .map(|_| {
            seat.command(&seat.rig.pane, "resubmit", &["tui"], "")
                .spawn()
                .expect("run resubmit")
        })
        .collect();
    let codes: Vec<_> = clients
        .into_iter()
        .map(|client| {
            client
                .wait_with_output()
                .expect("resubmit result")
                .status
                .code()
        })
        .collect();
    assert_eq!(
        codes.iter().filter(|code| **code == Some(0)).count(),
        1,
        "{codes:?}"
    );
    assert_eq!(
        codes.iter().filter(|code| **code == Some(1)).count(),
        1,
        "{codes:?}"
    );
    assert_eq!(seat.trace(), "send-keys:Enter\n");
    assert_eq!(seat.outcomes("attempt"), 1);
    assert_eq!(seat.outcomes("submitted"), 1);
}

#[test]
fn resubmit_foreign_caller_needs_explicit_cross_session_authority() {
    let seat = Seat::new("rsscope");
    seat.stage(BODY, "drop-enter", BODY);
    let (ok, caller) = seat.rig.tmux(&[
        "new-session",
        "-d",
        "-P",
        "-F",
        "#{pane_id}",
        "-s",
        "foreign",
        "exec sleep 600",
    ]);
    assert!(ok, "SETUP: foreign pane private to this fixture");
    let caller = caller.trim();
    assert!(
        seat.rig
            .tmux(&["set-option", "-p", "-t", caller, "@ae_slot", "main"])
            .0
    );
    assert!(
        seat.rig
            .tmux(&["set-option", "-p", "-t", caller, "@ae_agent", "outsider"])
            .0
    );
    assert!(
        seat.rig
            .tmux(&["set-option", "-t", "foreign", "@ae_session_uuid", OTHER])
            .0
    );
    let dir = seat.rig.scratch.join("sessions/foreign");
    fs::create_dir(&dir).expect("SETUP: caller session");
    fs::write(
        dir.join("meta"),
        format!("session=foreign\nsession_id={OTHER}\ntmux_server_kind=socket\ntmux_server={}\nseat.main=outsider\nagent_bin.main=claude\nlaunch_id.main={START}\n", seat.rig.sock.display()),
    ).expect("SETUP: physical caller record");
    let before = seat.screen();
    let denied = seat
        .command(caller, "resubmit", &["tui"], "")
        .output()
        .expect("cross-session refusal");
    assert_eq!(denied.status.code(), Some(1), "{denied:?}");
    assert!(
        String::from_utf8_lossy(&denied.stderr).contains("--cross-session"),
        "{denied:?}"
    );
    assert_eq!(seat.screen(), before);
    assert!(seat.trace().is_empty());
    assert_eq!(seat.outcomes("attempt"), 0);
    let allowed = seat
        .command(caller, "resubmit", &["--cross-session", "tui"], "")
        .output()
        .expect("explicitly allowed control");
    seat.positive(&allowed, FRAMED);
}
