//! The refusals of `resubmit` the frozen spec leaves to the builder, through the
//! real helper over a private tmux server and a real `send`.

#![allow(
    clippy::expect_used,
    reason = "acceptance fixtures fail loudly when external setup fails"
)]

use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::{Output, Stdio};
use std::time::Duration;

const SESSION: &str = "0199c0de-6666-4890-abcd-ef0123456789";
const OTHER: &str = "0199c0de-7777-4890-abcd-ef0123456789";
const START: &str = "0199c0de-8888-4890-abcd-ef0123456789";
const BODY: &str = "classed resubmit body";
const DONE: &str = "✻ Worked · done in 1s";

// The real tmux, with one fault per run; every input verb is recorded.
const FAULT: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
my $tmux = $ENV{CLASS_REAL_TMUX};
my $trace = $ENV{CLASS_TRACE};
my $mode = $ENV{CLASS_FAULT};
my ($verb) = grep { /^(send-keys|paste-buffer|load-buffer|delete-buffer|capture-pane|list-clients)$/ } @ARGV;
if (defined $verb) {
    if ($verb ne 'capture-pane' && $verb ne 'list-clients') {
        open(my $log, '>>', $trace) or die;
        print $log $verb, ($verb eq 'send-keys' ? ":$ARGV[-1]" : ''), "\n";
        close $log;
    }
    exit 1 if $verb eq 'list-clients' && $mode eq 'no-clients';
    exit 1 if $verb eq 'send-keys' && $ARGV[-1] eq 'Enter' && $mode eq 'reject-enter';
    # An Enter the tool takes only after the first read of the box.
    if ($mode eq 'late-enter') {
        if ($verb eq 'send-keys' && $ARGV[-1] eq 'Enter') {
            open(my $mark, '>', "$trace.late") or die;
            close $mark;
            exit 0;
        }
        if ($verb eq 'capture-pane' && -e "$trace.late") {
            if (!-e "$trace.read") {
                open(my $mark, '>', "$trace.read") or die;
                close $mark;
            } else {
                unlink "$trace.late";
                system {$tmux} $tmux, '-S', $ENV{CLASS_SOCK}, 'send-keys', '-t', $ENV{CLASS_PANE}, 'Enter';
                select(undef, undef, undef, 1.0);
            }
        }
    }
    if ($verb eq 'send-keys' && $ARGV[-1] eq 'Enter' && $mode eq 'unrecordable-after-enter') {
        unlink($ENV{CLASS_LOCK});
        mkdir($ENV{CLASS_LOCK}) or die;
    }
    exit 0 if $verb eq 'send-keys' && $ARGV[-1] eq 'Enter'
        && $mode =~ /^(drop-enter|hide-paste)$/;
    # Every Enter of the delivery is lost; the pane is restamped at its third
    # and last, after the delivery's own last address check.
    if ($verb eq 'send-keys' && $ARGV[-1] eq 'Enter' && $mode eq 'restamp-at-last-enter') {
        open(my $count, '>>', "$trace.enters") or die;
        print $count 'x';
        close $count;
        if (-s "$trace.enters" == 3) {
            my @restamp = ('set-option', '-p', '-t', $ENV{CLASS_PANE}, '@ae_slot', 'other');
            system {$tmux} $tmux, '-S', $ENV{CLASS_SOCK}, @restamp;
        }
        exit 0;
    }
    if ($verb eq 'paste-buffer' && $mode eq 'hide-paste') {
        my $status = system {$tmux} $tmux, @ARGV;
        exit 1 if $status != 0;
        open(my $mark, '>', "$trace.hidden") or die;
        close $mark;
        exit 0;
    }
    if ($verb eq 'capture-pane' && $mode eq 'hide-paste' && -e "$trace.hidden") {
        print "a capture without a composer\n";
        exit 0;
    }
    if ($verb eq 'capture-pane' && $mode eq 'turn-after-claim' && !-e "$trace.appended") {
        open(my $journal, '>>', $ENV{CLASS_LEDGER}) or die;
        print $journal qq({"ts":"2026-12-05T00:00:00Z","actor":"lead","action":"send",),
            qq("target":"tui","body_file":"/elsewhere/later.txt"}\n);
        close $journal;
        open(my $mark, '>', "$trace.appended") or die;
        close $mark;
    }
    if ($verb eq 'capture-pane' && $mode eq 'blind-after-spend') {
        if (open(my $journal, '<', $ENV{CLASS_LEDGER})) {
            exit 1 if grep { /"action":"resubmit"/ } <$journal>;
        }
    }
}
exec {$tmux} $tmux, @ARGV;
die "exec private tmux: $!";
"#;

fn frame() -> String {
    let line = "─".repeat(400);
    format!("{DONE}\n{line}\n❯ \n{line}\n🧠 fake context\n⏵⏵ bypass permissions on\n")
}

struct Seat {
    rig: Rig,
    path: String,
    tmux: PathBuf,
    trace: PathBuf,
}

impl Seat {
    /// A claude seat with a recorded current tool start, idle.
    fn new(tag: &str) -> Self {
        let rig = Rig::with_mode_frame(tag, "claude", 0, "resubmit-frame", Some(&frame()));
        let (_, pid) = rig.tmux(&["display-message", "-p", "-t", &rig.pane, "#{pane_pid}"]);
        let pid = pid.trim();
        let set = [
            "set-option",
            "-t",
            &rig.session,
            "@ae_session_uuid",
            SESSION,
        ];
        assert!(rig.tmux(&set).0, "SETUP: session id stamp");
        let meta = rig.dir.join("meta");
        let text = fs::read_to_string(&meta)
            .expect("SETUP: meta")
            .replace("launch_id.main=tok-rig", &format!("launch_id.main={START}"));
        let facts = format!(
            "{text}session_id={SESSION}\nlaunched.main=main:{START}:{pid}\nlaunched_model.main=sonnet\nlaunched_effort.main=-\n"
        );
        fs::write(meta, facts).expect("SETUP: launch facts");
        fs::write(rig.scratch.join("control.show-overview-paste"), []).expect("SETUP: draw drafts");
        assert_eq!(
            rig.await_frame(DONE).state,
            ae::harness_state::HarnessState::Idle,
            "SETUP: idle"
        );
        let path = std::env::var("PATH").expect("SETUP: PATH");
        let tmux = std::env::split_paths(&path)
            .map(|dir| dir.join("tmux"))
            .find(|bin| bin.is_file())
            .expect("SETUP: real tmux");
        let wrapper = rig.scratch.join("tmux");
        fs::write(&wrapper, FAULT).expect("SETUP: wrapper");
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).expect("SETUP: mode");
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

    fn run(&self, action: &str, words: &[&str], fault: &str) -> Output {
        ae().env("AE_HOME", &self.rig.scratch)
            .env("TMUX", format!("{},0,0", self.rig.sock.display()))
            .env("TMUX_PANE", &self.rig.pane)
            .env_remove("AE_SENDER_OVERRIDE")
            .env("PATH", &self.path)
            .env("CLASS_REAL_TMUX", &self.tmux)
            .env("CLASS_TRACE", &self.trace)
            .env("CLASS_FAULT", fault)
            .env("CLASS_LEDGER", self.ledger())
            .env("CLASS_LOCK", ae::store::lock_path(&self.ledger()))
            .env("CLASS_SOCK", &self.rig.sock)
            .env("CLASS_PANE", &self.rig.pane)
            .env("AE_SEND_DEFER_SEC", "0")
            .arg(format!("@{}", self.rig.session))
            .arg(action)
            .args(words)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .expect("SETUP: real helper")
    }

    /// A real send whose paste stays unsubmitted in the box.
    fn stage(&self, body: &str, fault: &str, visible: &str) {
        let sent = self.run("send", &["tui", body], fault);
        assert!(
            await_evidence(WITNESS_WAIT, || self
                .screen()
                .contains(visible)
                .then_some(()))
            .is_some(),
            "SETUP: not staged: {sent:?}"
        );
        assert_eq!(
            self.rig.enter_count(),
            0,
            "SETUP: the paste stays unsubmitted"
        );
        assert_eq!(
            self.rows("paste-receipt").len(),
            1,
            "SETUP: one receipt: {sent:?}"
        );
        fs::write(&self.trace, []).expect("SETUP: trace");
    }

    fn direct(tag: &str) -> Self {
        let seat = Self::new(tag);
        seat.stage(BODY, "drop-enter", BODY);
        seat
    }

    fn screen(&self) -> String {
        let (ok, frame) = self
            .rig
            .tmux(&["capture-pane", "-ep", "-t", &self.rig.pane]);
        assert!(ok, "SETUP: capture");
        frame
    }

    fn ledger(&self) -> PathBuf {
        self.rig.dir.join("events.jsonl")
    }

    fn rows(&self, action: &str) -> Vec<String> {
        self.rig
            .events()
            .lines()
            .filter(|line| line.contains(&format!("\"action\":\"{action}\"")))
            .map(ToOwned::to_owned)
            .collect()
    }

    fn append(&self, line: &str) {
        let mut journal = self.rig.events();
        journal.push_str(line);
        journal.push('\n');
        fs::write(self.ledger(), journal).expect("SETUP: appended journal");
    }

    /// The receipt row's `member`, its value replaced by `value`.
    fn rewrite(&self, member: &str, value: &str) {
        let receipts = self.rows("paste-receipt");
        let [receipt] = receipts.as_slice() else {
            panic!("SETUP: one receipt: {receipts:?}");
        };
        let row = ae::json::parse(receipt).expect("SETUP: receipt row");
        let old = row
            .get(member)
            .and_then(ae::json::Value::as_str)
            .expect("SETUP: receipt member");
        let spelled = |text: &str| format!("\"{member}\":{}", ae::json::Value::str(text).render());
        assert!(receipt.contains(&spelled(old)), "SETUP: {receipt}");
        self.change(receipt, &receipt.replace(&spelled(old), &spelled(value)));
    }

    /// The journal with its row `old` replaced by `new`.
    fn change(&self, old: &str, new: &str) {
        let changed = self.rig.events().replace(old, new);
        fs::write(self.ledger(), changed).expect("SETUP: changed journal");
    }

    /// `resubmit` of `target` refuses as `class` with no key, no input verb, no
    /// attempt and the pane unchanged.
    fn refused(&self, target: &str, class: &str, fault: &str) {
        let before = self.screen();
        let entered = self.rig.enter_count();
        let output = self.run("resubmit", &[target], fault);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let err = String::from_utf8_lossy(&output.stderr);
        assert!(err.contains(&format!("REFUSED — {class}:")), "{err}");
        assert_eq!(
            fs::read_to_string(&self.trace).unwrap_or_default(),
            "",
            "{err}"
        );
        assert_eq!(self.screen(), before);
        assert_eq!(self.rig.enter_count(), entered);
        assert!(
            self.rows("resubmit").is_empty(),
            "{:?}",
            self.rows("resubmit")
        );
    }

    /// Put `draft` in the box; an empty one takes [`BODY`] out of it.
    fn draw(&self, draft: &str) {
        fs::write(self.rig.scratch.join("control"), frame()).expect("SETUP: frame");
        let done = self.rig.scratch.join("control.replaced");
        fs::write(&done, []).expect("SETUP: handshake");
        fs::remove_file(&done).expect("SETUP: handshake");
        let temp = self.rig.scratch.join("draft.next");
        fs::write(&temp, draft).expect("SETUP: draft");
        fs::rename(temp, self.rig.scratch.join("control.replace")).expect("SETUP: publish");
        let drawn = || {
            let screen = self.screen();
            let shows = if draft.is_empty() {
                !screen.contains(BODY)
            } else {
                screen.contains(draft)
            };
            (shows && fs::metadata(&done).is_ok()).then_some(())
        };
        assert!(
            await_evidence(WITNESS_WAIT, drawn).is_some(),
            "SETUP: the draft is drawn"
        );
    }
}

#[test]
fn resubmit_refuses_a_pointer_ae_would_not_compose_even_when_the_box_shows_it() {
    let seat = Seat::new("rcpointer");
    seat.stage(&"oversize".repeat(1_200), "hide-paste", "LONG BODY");
    let typed = "a text the human typed";
    seat.rewrite("paste_pointer", typed);
    seat.draw(typed);
    seat.refused("tui", "body", "");
    // Nor with a digest to match it.
    let digest = ae::install::sha256_hex(typed.as_bytes());
    seat.rewrite("paste_pointer_sha256", &digest);
    seat.refused("tui", "body", "");
}

#[test]
fn resubmit_refuses_when_the_clients_cannot_be_listed() {
    Seat::direct("rcclients").refused("tui", "viewed", "no-clients");
}

#[test]
fn resubmit_refuses_a_pane_in_a_tmux_mode() {
    let seat = Seat::direct("rcmode");
    assert!(seat.rig.tmux(&["copy-mode", "-t", &seat.rig.pane]).0);
    seat.refused("tui", "viewed", "");
}

#[test]
fn resubmit_refuses_on_a_damaged_journal_line() {
    let seat = Seat::direct("rcdamaged");
    seat.append("{\"ts\":\"2026-12-05T00:00:00Z\",\"actor\":\"tui\",\"action\":\"resubmit\"");
    let before = seat.screen();
    let output = seat.run("resubmit", &["tui"], "");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("REFUSED — journal:"),
        "{output:?}"
    );
    assert_eq!(seat.screen(), before);
    assert_eq!(seat.rig.enter_count(), 0);
}

#[test]
fn resubmit_refuses_after_any_later_turn_into_the_seat() {
    let seat = Seat::direct("rclater");
    // Delivered, though its caller's words begin like the unconfirmed marker.
    seat.append(
        r#"{"ts":"2026-12-05T00:00:00Z","actor":"lead","action":"ask","target":"tui","ref":"ae-later","summary":"[unconfirmed] is what I typed","body_file":"/elsewhere/later.txt"}"#,
    );
    seat.refused("tui", "superseded", "");
}

#[test]
fn resubmit_refuses_while_the_send_lock_is_held() {
    let seat = Seat::direct("rclocked");
    let name = format!("send-lock-{}", seat.rig.pane.replace('%', "_"));
    let locks = seat
        .rig
        .dir
        .parent()
        .expect("SETUP: sessions root")
        .join(".locks");
    let _held = ae::store::lock(&locks.join(name), Duration::ZERO).expect("SETUP: the send lock");
    seat.refused("tui", "locked", "");
}

#[test]
fn resubmit_refuses_another_server_session_incarnation_or_start_identity() {
    let seat = Seat::direct("rcfacts");
    let whole = seat.rig.events();
    for (member, value, class) in [
        ("paste_server", "/elsewhere/socket", "seat"),
        ("paste_session_uuid", OTHER, "seat"),
        ("paste_identity", "MonJan10000002000", "tool-start"),
    ] {
        fs::write(seat.ledger(), &whole).expect("SETUP: the journal as sent");
        seat.rewrite(member, value);
        seat.refused("tui", class, "");
    }
}

#[test]
fn resubmit_refuses_a_pane_that_is_no_seat() {
    let seat = Seat::direct("rcplain");
    let open = [
        "new-window",
        "-d",
        "-P",
        "-F",
        "#{pane_id}",
        "-t",
        &seat.rig.session,
        "exec sleep 60",
    ];
    let (ok, pane) = seat.rig.tmux(&open);
    assert!(ok, "SETUP: a plain pane");
    seat.refused(pane.trim(), "target", "");
}

#[test]
fn resubmit_presses_nothing_when_the_frame_is_lost_after_the_spend() {
    let seat = Seat::direct("rclate");
    let before = seat.screen();
    let output = seat.run("resubmit", &["tui"], "blind-after-spend");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(err.contains("REFUSED — composer:"), "{err}");
    assert!(err.contains("This receipt is spent."), "{err}");
    assert_eq!(fs::read_to_string(&seat.trace).unwrap_or_default(), "");
    assert_eq!(seat.screen(), before);
    let outcomes = seat.rows("resubmit");
    let [attempt, ended] = outcomes.as_slice() else {
        panic!("the attempt and its end: {outcomes:?}");
    };
    assert!(attempt.contains("\"outcome\":\"attempt\""), "{attempt}");
    assert!(ended.contains("\"outcome\":\"not-pressed\""), "{ended}");
    let replay = seat.run("resubmit", &["tui"], "");
    assert!(
        String::from_utf8_lossy(&replay.stderr).contains("REFUSED — spent:"),
        "{replay:?}"
    );
}

#[test]
fn resubmit_submits_a_proven_notice_that_stayed_staged() {
    let seat = Seat::new("rcstaged");
    seat.stage(&"oversize".repeat(1_200), "drop-enter", "LONG BODY");
    let output = seat.run("resubmit", &["tui"], "");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        fs::read_to_string(&seat.trace).unwrap_or_default(),
        "send-keys:Enter\n"
    );
    assert!(seat.rig.submitted().contains("LONG BODY"));
}

#[test]
fn resubmit_still_submits_after_a_later_send_that_found_the_box_full() {
    // The quiet gate stops that send before it reaches the paste step.
    let seat = Seat::direct("rcfull");
    let later = seat.run("send", &["tui", "a later turn"], "");
    assert_ne!(later.status.code(), Some(0), "{later:?}");
    assert_eq!(fs::read_to_string(&seat.trace).unwrap_or_default(), "");
    let output = seat.run("resubmit", &["tui"], "");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(seat.rig.submitted().contains(BODY));
}

#[test]
fn resubmit_takes_the_text_from_the_stored_body_not_from_the_receipts_shape() {
    // A long body whose receipt lost its pointer names no text a delivery pastes.
    let long = Seat::new("rcnopointer");
    long.stage(&"oversize".repeat(1_200), "drop-enter", "LONG BODY");
    let receipt = long.rows("paste-receipt").remove(0);
    let row = ae::json::parse(&receipt).expect("SETUP: receipt row");
    let pointer = row
        .get("paste_pointer")
        .and_then(ae::json::Value::as_str)
        .expect("SETUP: the pointer");
    let member =
        |name: &str, value: &str| format!(",\"{name}\":{}", ae::json::Value::str(value).render());
    let digest = ae::install::sha256_hex(pointer.as_bytes());
    let both = [
        member("paste_pointer", pointer),
        member("paste_pointer_sha256", &digest),
    ]
    .concat();
    assert!(receipt.contains(&both), "SETUP: {receipt}");
    long.change(&receipt, &receipt.replace(&both, ""));
    long.refused("tui", "body", "");

    // A short body takes no pointer, not even the one ae would compose for it.
    let short = Seat::direct("rcextrapointer");
    let receipt = short.rows("paste-receipt").remove(0);
    let row = ae::json::parse(&receipt).expect("SETUP: receipt row");
    let name = row
        .get("body_file")
        .and_then(ae::json::Value::as_str)
        .expect("SETUP: the stored body");
    let bytes = fs::metadata(name).expect("SETUP: body").len();
    let composed = ae::deliver::notice::compose(
        "send",
        "",
        "tui",
        std::path::Path::new(name),
        bytes,
        &short.rig.session,
        &short.rig.session,
        &short.rig.dir,
    )
    .expect("SETUP: a pointer ae composes");
    let body = receipt.strip_suffix('}').expect("SETUP: an object");
    let with = format!(
        "{body},\"paste_pointer\":{},\"paste_pointer_sha256\":\"{}\"}}",
        ae::json::Value::str(composed.as_str()).render(),
        ae::install::sha256_hex(composed.as_bytes())
    );
    short.change(&receipt, &with);
    short.draw(&composed);
    short.refused("tui", "body", "");
}

#[test]
fn resubmit_gets_no_receipt_from_a_paste_into_a_pane_restamped_under_it() {
    let seat = Seat::new("rcrestamped");
    let output = seat.run("send", &["tui", BODY], "restamp-at-last-enter");
    assert!(
        seat.rows("send")
            .iter()
            .any(|row| row.contains("[unconfirmed]")),
        "SETUP: the paste stayed unsubmitted: {output:?} {}",
        seat.rig.events()
    );
    assert_eq!(
        fs::read_to_string(seat.trace.with_extension("enters")).unwrap_or_default(),
        "xxx",
        "SETUP: the pane was restamped at the last Enter"
    );
    assert_eq!(seat.rig.enter_count(), 0);
    assert!(
        seat.rows("paste-receipt").is_empty(),
        "{}",
        seat.rig.events()
    );
}

#[test]
fn resubmit_reads_the_box_again_when_the_tool_takes_the_enter_late() {
    let seat = Seat::direct("rcslow");
    let output = seat.run("resubmit", &["tui"], "late-enter");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(seat.rig.submitted().contains(BODY));
    assert_eq!(
        fs::read_to_string(&seat.trace).unwrap_or_default(),
        "send-keys:Enter\n"
    );
}

#[test]
fn resubmit_says_what_it_knows_about_an_enter_the_box_did_not_take() {
    for (tag, fault, said) in [
        (
            "rcrejected",
            "reject-enter",
            "tmux did not confirm the one Enter, enter-failed",
        ),
        ("rcswallowed", "drop-enter", "one Enter sent, still-staged"),
    ] {
        let seat = Seat::direct(tag);
        let output = seat.run("resubmit", &["tui"], fault);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let err = String::from_utf8_lossy(&output.stderr);
        assert!(
            err.contains(&format!("UNCONFIRMED — {said}; this receipt is spent.")),
            "{err}"
        );
    }
}

#[test]
fn resubmit_that_cannot_record_its_outcome_is_not_a_clean_success() {
    let seat = Seat::direct("rcunrecorded");
    let output = seat.run("resubmit", &["tui"], "unrecordable-after-enter");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(seat.rig.enter_count(), 1);
    assert!(output.stdout.is_empty(), "{output:?}");
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(err.contains("UNRECORDED"), "{err}");
    let rows = seat.rows("resubmit");
    let [attempt] = rows.as_slice() else {
        panic!("the spent attempt alone: {rows:?}");
    };
    assert!(attempt.contains("\"outcome\":\"attempt\""), "{attempt}");
}
