#![allow(clippy::unwrap_used, reason = "a failed TUI fixture stops the test")]

use std::cell::Cell;
use std::time::Duration;

use ae::deliver::{Request, Shape, deliver_composed};
use ae::tool::Composed;

use super::Rig;

const IDLE: &str = include_str!("../../fixtures/harness-state/claude-idle-167x40.txt");

#[test]
fn context_is_composed_under_the_target_lock_and_only_its_late_words_reach_the_pane() {
    for compose in [true, false] {
        let rig = Rig::with_frame(&format!("chatq2-composed-{compose}"), "claude", IDLE);
        let fresh = "new context chosen after the quiet read";
        let stale = "old context that must not leave the caller";
        let server = rig.server();
        let request = Request {
            dir: &rig.dir,
            server: &server,
            pane: &rig.pane,
            logged_target: "tui",
            target_session: &rig.session,
            pane_slot: "main",
            own_session: &rig.session,
            action: "context",
            reference: "chatq2-late-context",
            actor: "tui",
            body: stale,
            shape: Shape::Context,
            defer: Duration::from_secs(2),
            composed: Composed::NONE,
        };
        rig.arm_frame("onenter", IDLE);
        let called = Cell::new(0);
        let mut err = Vec::new();
        let result = deliver_composed(
            &request,
            || {
                called.set(called.get() + 1);
                assert!(
                    ae::store::lock(&rig.send_lock_path(), Duration::ZERO).is_err(),
                    "composition must run under the target lock"
                );
                compose.then(|| fresh.to_owned())
            },
            &mut err,
        )
        .unwrap();
        assert_eq!(called.get(), 1, "late callback: {err:?}");
        let wire = String::from_utf8_lossy(&rig.wire()).into_owned();
        if compose {
            assert!(matches!(result, Some(Ok(_))), "{result:?} {err:?}");
            assert_eq!(wire.matches(fresh).count(), 1, "{wire:?}");
            assert!(wire.contains("⟦ae:ctx⟧"), "{wire:?}");
            assert!(!wire.contains(stale), "{wire:?}");
            assert_eq!(rig.enter_count(), 1, "{wire:?}");
        } else {
            assert!(result.is_none(), "{result:?} {err:?}");
            assert!(wire.is_empty(), "{wire:?}");
            assert_eq!(rig.enter_count(), 0);
        }
    }
}

use std::collections::BTreeSet;
use std::fs;

use crate::app_writer_spec::Rig as Writer;
use crate::draftclaim_spec::{
    OFFER_DROP, OFFER_FILL, assert_kept_drafts, draft_bodies, offer_shown,
};

const BUSY: &str = include_str!("../../fixtures/harness-state/claude-busy-167x40.txt");

fn meta_replace(writer: &Writer, from: &str, to: &str) {
    let path = writer.tool.dir.join("meta");
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains(from), "fixture lacks {from:?}: {text:?}");
    ae::store::publish_private(&path, text.replacen(from, to, 1).as_bytes()).unwrap();
}

fn framed_writer(tag: &str, initial: &str) -> Writer {
    let tool = Rig::with_frame(tag, "claude", initial);
    fs::write(tool.scratch.join("control.show-overview-paste"), []).unwrap();
    let writer = Writer::with_tool(tool);
    meta_replace(&writer, "agent_bin.main=codex", "agent_bin.main=claude");
    writer
}

fn start(writer: &Writer, chat: bool) -> String {
    let pane = writer.console(chat);
    if !chat {
        writer.raw(&pane, "i");
        writer.wait(&pane, "owner app is composing", crate::app_mode::writing);
    }
    pane
}

fn frame(writer: &Writer, text: &str) {
    fs::write(writer.tool.scratch.join("control"), text).unwrap();
    writer.tool.frame_barrier();
}

fn send(writer: &Writer, pane: &str, text: &str) {
    writer.raw(pane, text);
    writer.key(pane, "Enter");
}

fn queued(writer: &Writer, pane: &str, ahead: usize, class: &str) {
    let words = format!("queued ({ahead} ahead, waiting: {class})");
    writer.wait(pane, &words, |screen| screen.contains(&words));
}

fn delivered(writer: &Writer, want: &[&str]) {
    assert!(
        super::await_evidence(Duration::from_secs(22), || {
            (writer.asks().len() >= want.len()).then_some(())
        })
        .is_some(),
        "expected bodies {want:?}; journal: {}",
        writer.tool.events(),
    );
    let asks = writer.asks();
    let bodies: Vec<_> = asks
        .iter()
        .map(|ask| ask.summary.as_deref().unwrap())
        .collect();
    assert_eq!(bodies, want);
    let ids: BTreeSet<_> = asks
        .iter()
        .map(|ask| ask.reference.as_deref().unwrap())
        .collect();
    assert_eq!(ids.len(), want.len(), "one durable id per Send: {asks:?}");
    let wire = String::from_utf8_lossy(&writer.tool.wire()).into_owned();
    let mut next = 0;
    for body in want {
        assert_eq!(wire.matches(body).count(), 1, "{wire:?}");
        next += wire.get(next..).unwrap().find(body).unwrap() + body.len();
    }
    assert_eq!(writer.tool.enter_count(), want.len(), "{wire:?}");
}

fn limitact_writer(tag: &str, timed: bool) -> Writer {
    use ae::time::Timestamp;
    let writer = framed_writer(tag, BUSY);
    meta_replace(&writer, "layout=lead-pair", "layout=vertical");
    let peer = "seat.worker.0=colead\nagent_bin.worker.0=codex\nlaunch_id.worker.0=tok-peer\n";
    meta_replace(&writer, peer, "");
    let row = |action: &str, reference: &str| {
        format!(
            r#"{{"ts":"{}","actor":"watchdog","action":"{action}","target":"lead","target_slot":"main","target_session":"{}","ref":"{reference}"}}"#,
            Timestamp::now(),
            writer.home
        )
    };
    let mut rows = vec![row("limit", "")];
    if timed {
        let zone = writer.tmux(&["display-message", "-p", "%z"]);
        let offset = ae::watchdog::schedwake::zone_offset(Some(&zone)).unwrap();
        let at = Timestamp::parse("2037-01-07T16:45:00Z").unwrap().epoch() - offset;
        rows.push(row("limit-reset", &format!("{at}:10080")));
    }
    fs::write(writer.tool.dir.join("events.jsonl"), rows.join("\n") + "\n").unwrap();
    writer
}

#[test]
fn limitact160_the_app_names_the_reset_beneath_the_limited_seat() {
    let writer = limitact_writer("actsidebar", true);
    let pane = writer.console(false);
    writer.wait(&pane, "reset under lead before any send", |screen| {
        let rows: Vec<_> = screen.lines().collect();
        rows.windows(2)
            .any(|pair| pair[0].contains("lead") && pair[1].contains("resets Jan 7 16:45"))
    });
}

#[test]
fn limitact160_the_app_and_chat_accept_the_line_and_tell_the_person_it_waits() {
    for (chat, timed) in [(false, true), (true, true), (false, false), (true, false)] {
        let writer = limitact_writer(&format!("actwait-{chat}-{timed}"), timed);
        let pane = start(&writer, chat);
        let body = "watch this limit";
        let address = if timed { "@lead " } else { "" };
        send(&writer, &pane, &format!("{address}{body}"));
        let when = if timed { ", resets Jan 7 16:45" } else { "" };
        let note = format!("lead is out of quota{when}; your message waits");
        writer.wait(&pane, &note, |screen| screen.contains(&note));
        assert!(writer.tool.wire().is_empty());
        frame(&writer, IDLE);
        delivered(&writer, &[body]);
    }
}

#[test]
fn app_and_chat_send_three_waiting_lines_in_order_with_one_ask_each() {
    for chat in [false, true] {
        let writer = framed_writer(&format!("chatq2-fifo-{chat}"), BUSY);
        let pane = start(&writer, chat);
        let want = [
            "first fifo witness",
            "second fifo witness",
            "third fifo witness",
        ];
        for (ahead, body) in want.iter().enumerate() {
            send(&writer, &pane, &format!("@lead {body}"));
            queued(&writer, &pane, ahead, "busy");
        }
        assert!(writer.asks().is_empty());
        assert!(writer.tool.wire().is_empty(), "busy target received input");
        frame(&writer, IDLE);
        delivered(&writer, &want);
    }
}

#[test]
fn a_human_chip_after_selection_gets_no_enter_and_keeps_the_waiting_line() {
    let writer = framed_writer("chatq2-late-chip", IDLE);
    let pane = start(&writer, false);
    let send_lock_path = writer.tool.send_lock_path();
    fs::create_dir_all(send_lock_path.parent().unwrap()).unwrap();
    let hold = ae::store::lock(&send_lock_path, Duration::ZERO).unwrap();
    send(&writer, &pane, "@lead late chip witness");
    writer.wait(&pane, "the carrier selected a ready head", |s| {
        s.contains("sending…")
    });

    let chip = IDLE.replace("❯\u{a0}", "❯\u{a0}[Pasted Content 42 chars]");
    assert_ne!(chip, IDLE, "fixture injection reaches the composer");
    frame(&writer, &chip);
    drop(hold);
    queued(&writer, &pane, 0, "draft");
    assert!(writer.tool.wire().is_empty(), "the chip was typed over");
    assert_eq!(writer.tool.enter_count(), 0, "a human chip was submitted");
    assert!(writer.asks().is_empty());

    frame(&writer, IDLE);
    delivered(&writer, &["late chip witness"]);
}

#[test]
fn delayed_durable_ack_does_not_clear_newer_composer_text() {
    for chat in [false, true] {
        let writer = framed_writer(&format!("chatq2-ack-{chat}"), BUSY);
        let pane = start(&writer, chat);
        let hold = ae::store::lock(
            &writer.tool.dir.join(".console-draft-mutation.lock"),
            Duration::ZERO,
        )
        .unwrap();
        send(&writer, &pane, "@lead line before slow save");
        writer.wait(&pane, "the Send is awaiting record publication", |s| {
            s.contains("queuing")
        });
        writer.raw(&pane, "new composer bytes");
        writer.wait(&pane, "owner typed with publication held", |s| {
            s.contains("new composer bytes")
        });
        assert_kept_drafts(&writer.tool.dir, &[]);
        drop(hold);

        queued(&writer, &pane, 0, "busy");
        writer.wait(&pane, "the queued ack preserves newer bytes", |s| {
            if chat {
                s.lines()
                    .rev()
                    .skip_while(|line| line.trim().is_empty())
                    .take(4)
                    .any(|line| line.trim_end() == "to lead> new composer bytes")
            } else {
                writer.draft_row(s).contains("new composer bytes")
            }
        });
        assert_kept_drafts(&writer.tool.dir, &[b"@lead line before slow save"]);
        frame(&writer, IDLE);
        delivered(&writer, &["line before slow save"]);
    }
}

#[test]
fn a_waiting_line_returns_when_the_same_pane_gets_a_new_launch() {
    let writer = framed_writer("chatq2-reseat", BUSY);
    let pane = start(&writer, false);
    send(&writer, &pane, "@lead line bound to original launch");
    queued(&writer, &pane, 0, "busy");
    meta_replace(
        &writer,
        "launch_id.main=tok-rig",
        "launch_id.main=replacement-launch",
    );
    frame(&writer, IDLE);
    writer.wait(
        &pane,
        "replacement launch refuses before input and returns the line",
        |s| {
            s.contains("changed while waiting")
                && writer
                    .draft_row(s)
                    .contains("line bound to original launch")
        },
    );
    assert!(writer.asks().is_empty());
    assert!(writer.tool.wire().is_empty());
}

#[test]
fn an_unproved_oversized_notice_pauses_and_confirmed_retry_dedupes_a_late_ask() {
    let writer = framed_writer("chatq2-unknown", BUSY);
    // Keep an empty, readable composer even after a paste. The notice cannot
    // be positively identified there and must never acquire an Enter.
    fs::remove_file(writer.tool.scratch.join("control.show-overview-paste")).unwrap();
    fs::write(writer.tool.scratch.join("control.frames-only"), []).unwrap();
    let pane = start(&writer, false);
    let large = format!("@lead oversized queue witness {}", "x".repeat(8193));
    send(&writer, &pane, &large);
    queued(&writer, &pane, 0, "busy");
    send(&writer, &pane, "@lead after the unknown head");
    queued(&writer, &pane, 1, "busy");
    frame(&writer, IDLE);
    let screen = writer.wait(&pane, "the unconfirmed notice pauses the later Send", |s| {
        s.contains("unknown") && s.contains("waiting: paused")
    });
    let id = screen
        .lines()
        .find_map(|line| {
            let (_, retry) = line.split_once("/retry ")?;
            retry.split_whitespace().next()
        })
        .unwrap();
    let wire = writer.tool.wire();
    assert!(!wire.is_empty(), "notice paste is the uncertain cut");
    let wire = String::from_utf8_lossy(&wire);
    assert!(!wire.contains("after the unknown head"), "{wire:?}");
    assert_eq!(writer.tool.enter_count(), 0);
    assert!(writer.asks().is_empty());
    let drafts = draft_bodies(&writer.tool.dir);
    assert!(drafts.iter().any(|body| body == large.as_bytes()));
    assert!(
        drafts
            .iter()
            .any(|body| body == b"@lead after the unknown head")
    );

    exercise_late_retry(&writer, &pane, id, wire.as_bytes());
}

#[test]
fn direct_send_refuses_a_waiting_key_and_verified_unmodelled_receipt_allows_the_next() {
    let writer = framed_writer("chatq2-unmodelled", BUSY);
    let pane = start(&writer, false);
    let hold = writer.lease();
    send(&writer, &pane, "@lead original waiting item");
    queued(&writer, &pane, 0, "held");
    meta_replace(&writer, "agent_bin.main=claude", "agent_bin.main=gemini");
    send(&writer, &pane, "@lead direct body");
    writer.wait(&pane, "direct refusal keeps the source composer", |s| {
        s.contains("earlier messages to lead wait") && writer.draft_row(s).contains("direct body")
    });
    assert!(writer.tool.wire().is_empty());
    assert!(writer.asks().is_empty());

    writer.key(&pane, "C-c");
    send(&writer, &pane, "/close");
    writer.wait(&pane, "explicit withdrawal resolves the key", |s| {
        s.contains("withdrawn")
    });
    writer.key(&pane, "C-c");
    drop(hold);
    for (index, body) in ["direct uncertain one", "direct uncertain two"]
        .iter()
        .enumerate()
    {
        send(&writer, &pane, &format!("@lead {body}"));
        writer.wait(
            &pane,
            "direct attempt records its current uncertain receipt",
            |s| s.contains("uncertain") && writer.asks().len() == index + 1,
        );
        let asks = writer.asks();
        assert_eq!(asks[index].summary.as_deref(), Some(*body));
        assert_eq!(
            asks[index].unverifiable.as_deref(),
            Some("unmodelled-input")
        );
    }
    assert!(
        super::await_evidence(Duration::from_secs(8), || {
            (draft_bodies(&writer.tool.dir) == [b"@lead direct uncertain two".to_vec()])
                .then_some(())
        })
        .is_some(),
        "only the latest direct uncertain record survives: {:?}",
        draft_bodies(&writer.tool.dir),
    );
    assert_eq!(writer.tool.enter_count(), 2);
}

#[test]
fn chat_quit_and_crash_leave_only_the_waiting_records_in_recovery_order() {
    for crash in [false, true] {
        let writer = framed_writer(&format!("chatq2-recovery-{crash}"), IDLE);
        let pane = start(&writer, true);
        send(&writer, &pane, "@lead already sent");
        delivered(&writer, &["already sent"]);
        assert!(
            super::await_evidence(Duration::from_secs(8), || {
                draft_bodies(&writer.tool.dir).is_empty().then_some(())
            })
            .is_some(),
            "verified Send has not retired its record"
        );

        let hold = writer.lease();
        send(&writer, &pane, "@lead oldest kept first");
        queued(&writer, &pane, 0, "held");
        send(&writer, &pane, "@lead next kept second");
        queued(&writer, &pane, 1, "held");
        if crash {
            writer.tmux(&["kill-window", "-t", &pane]);
        } else {
            send(&writer, &pane, "/quit");
            assert!(
                super::await_evidence(Duration::from_secs(8), || {
                    let shown =
                        writer.tmux(&["list-panes", "-s", "-t", &writer.home, "-F", "#{pane_id}"]);
                    (!shown.lines().any(|id| id == pane)).then_some(())
                })
                .is_some(),
                "graceful chat quit did not leave its window"
            );
        }
        assert_kept_drafts(
            &writer.tool.dir,
            &[b"@lead oldest kept first", b"@lead next kept second"],
        );
        assert_eq!(writer.tool.enter_count(), 1);
        drop(hold);

        fs::remove_dir_all(writer.root.join("gates-owner")).unwrap();
        let recovered = start(&writer, true);
        // Both lines waited behind the lease and were never typed, and ae knows it.
        let proven = |line: &str| {
            line.contains("queued, never sent")
                && line.contains(OFFER_FILL)
                && line.contains(OFFER_DROP)
        };
        let offers = |screen: &str| screen.lines().filter(|line| proven(line)).count();
        let first = writer.wait(
            &recovered,
            "the oldest recovery offer says it was never sent",
            |screen| offers(screen) > 0,
        );
        let seen = offers(&first);
        assert_eq!(seen, 1, "the fresh window shows one offer");
        writer.key(&recovered, "Enter");
        writer.wait(
            &recovered,
            "accept restores the original seat prefix",
            |screen| screen.contains("@lead oldest kept first"),
        );
        assert_eq!(writer.asks().len(), 1, "acceptance fills the composer");
        writer.key(&recovered, "Enter");
        delivered(&writer, &["already sent", "oldest kept first"]);
        writer.wait(
            &recovered,
            "the next recovery offer arrives without a restart",
            |screen| offers(screen) > seen,
        );
        writer.key(&recovered, "Enter");
        writer.wait(
            &recovered,
            "the second offer preserves its address",
            |screen| screen.contains("@lead next kept second"),
        );
        assert_eq!(writer.asks().len(), 2);
    }
}

fn colead_window(writer: &Writer, tag: &str, initial: &str) -> (String, std::path::PathBuf) {
    let root = &writer.root;
    let control = root.join(format!("control-{tag}"));
    let wire = root.join(format!("wire-{tag}"));
    fs::write(&control, initial).unwrap();
    fs::write(wire.with_extension("wire"), []).unwrap();
    let command = format!(
        "exec perl {} {} {} 400 claude 0 frame {}",
        root.join("faketui.pl").display(),
        wire.display(),
        root.join(format!("enters-{tag}")).display(),
        control.display(),
    );
    let pane = writer
        .tmux(&[
            "new-window",
            "-d",
            "-P",
            "-F",
            "#{pane_id}",
            "-t",
            &format!("{}:", writer.home),
            "-n",
            tag,
            &command,
        ])
        .trim()
        .to_owned();
    for (key, value) in [("@ae_slot", "worker.0"), ("@ae_agent", "colead")] {
        writer.tmux(&["set-option", "-p", "-t", &pane, key, value]);
    }
    writer.tmux(&[
        "wait-for",
        control.with_extension("ready").to_str().unwrap(),
    ]);
    (pane, wire.with_extension("wire"))
}

#[test]
fn retired_or_reused_seats_do_not_receive_a_waiting_line_with_or_without_a_retire_row() {
    for (arm, reuse, retire_row) in [
        ("retired", false, true),
        ("reuse-marked", true, true),
        ("reuse-unmarked", true, false),
    ] {
        let writer = framed_writer(&format!("chatq2-{arm}"), IDLE);
        let (old, old_wire) = colead_window(&writer, "before", BUSY);
        meta_replace(
            &writer,
            "agent_bin.worker.0=codex",
            "agent_bin.worker.0=claude",
        );
        let pane = start(&writer, false);
        send(&writer, &pane, "@colead words for the original peer");
        queued(&writer, &pane, 0, "busy");

        if retire_row {
            fs::write(writer.tool.dir.join("events.jsonl"), concat!(
                r#"{"ts":"2026-12-10T00:00:00Z","actor":"lead","action":"retire","target":"colead","target_slot":"worker.0"}"#,
                "\n"
            )).unwrap();
        }
        writer.tmux(&["kill-pane", "-t", &old]);
        let replacement = if reuse {
            meta_replace(
                &writer,
                "launch_id.worker.0=tok-peer",
                "launch_id.worker.0=new-peer",
            );
            Some(colead_window(&writer, "after", IDLE))
        } else {
            None
        };
        writer.wait(
            &pane,
            "the originally addressed seat changed and its words returned",
            |s| {
                s.contains("changed while waiting")
                    && writer.draft_row(s).contains("words for the original peer")
            },
        );
        assert!(writer.asks().is_empty(), "{arm}");
        assert!(fs::read(old_wire).unwrap().is_empty(), "{arm}");
        if let Some((new, new_wire)) = replacement {
            assert_ne!(old, new, "a different physical pane reused worker.0");
            assert!(fs::read(new_wire).unwrap().is_empty(), "{arm}");
        }
    }
}

#[test]
fn only_the_provenance_carried_by_a_verified_send_consumes_a_recovery_claim() {
    for identical_after_clear in [false, true] {
        let writer = framed_writer(&format!("chatq2-provenance-{identical_after_clear}"), IDLE);
        let kept = "@lead restored original";
        fs::write(writer.tool.dir.join("console.draft"), kept).unwrap();
        let pane = start(&writer, true);
        writer.wait(&pane, "claim has an explicit restore offer", offer_shown);
        writer.key(&pane, "Enter");
        writer.wait(&pane, "claim is attached to the restored composer", |s| {
            s.lines()
                .any(|line| line.trim_end() == format!("to lead> {kept}"))
        });
        let want = if identical_after_clear {
            writer.key(&pane, "C-u");
            writer.wait(&pane, "clear detaches the provenance", |s| {
                s.lines().any(|line| line.trim_end() == "to lead>")
            });
            writer.raw(&pane, kept);
            "restored original"
        } else {
            writer.raw(&pane, " with added words");
            "restored original with added words"
        };
        writer.key(&pane, "Enter");
        delivered(&writer, &[want]);
        let expected = if identical_after_clear {
            vec![kept.as_bytes().to_vec()]
        } else {
            Vec::new()
        };
        assert!(
            super::await_evidence(Duration::from_secs(8), || {
                (draft_bodies(&writer.tool.dir) == expected).then_some(())
            })
            .is_some(),
            "claim custody after Send: {:?}",
            draft_bodies(&writer.tool.dir)
        );
    }
}

#[test]
fn replacing_the_target_after_paste_pauses_without_enter_or_later_input() {
    use std::os::unix::fs::PermissionsExt as _;

    // This wrapper delegates every operation to the private tmux server. It
    // publishes the replacement's launch stamp after the test observes the
    // real paste, before ae receives its completion and makes its next proof.
    const CUT: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
use Time::HiRes qw(sleep time);
my $tmux = $ENV{CHATQ2_FIXTURE_TMUX};
my $next = $ENV{CHATQ2_FIXTURE_REPLACEMENT};
my $meta = $ENV{CHATQ2_FIXTURE_META};
my $observed = $ENV{CHATQ2_FIXTURE_PASTE_OBSERVED};
if ((grep { $_ eq 'paste-buffer' } @ARGV) && -e $next) {
    my $exit = system {$tmux} $tmux, @ARGV;
    exit 1 if $exit != 0;
    my $deadline = time() + 20;
    until (-e $observed) {
        die "test did not observe the paste" if time() >= $deadline;
        sleep(0.025);
    }
    rename $next, $meta or die "publish replacement: $!";
    exit 0;
}
exec {$tmux} $tmux, @ARGV;
die "exec private tmux: $!";
"#;

    let writer = framed_writer("chatq2-after-paste", IDLE);
    let bin = writer.root.join("fixture-bin");
    fs::create_dir(&bin).unwrap();
    let wrapper = bin.join("tmux");
    fs::write(&wrapper, CUT).unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    crate::warm::script(&wrapper);

    let system_path = std::env::var_os("PATH").unwrap();
    let tmux = std::env::split_paths(&system_path)
        .map(|dir| dir.join("tmux"))
        .find(|bin| bin.is_file())
        .unwrap();
    let meta = writer.tool.dir.join("meta");
    let replacement = writer.tool.dir.join("meta.replacement");
    let paste_observed = writer.root.join("paste-observed");
    let original = fs::read_to_string(&meta).unwrap();
    fs::write(
        &replacement,
        original.replace("launch_id.main=tok-rig", "launch_id.main=new-launch"),
    )
    .unwrap();
    for (name, value) in [
        ("CHATQ2_FIXTURE_TMUX", tmux.to_str().unwrap()),
        ("CHATQ2_FIXTURE_REPLACEMENT", replacement.to_str().unwrap()),
        ("CHATQ2_FIXTURE_META", meta.to_str().unwrap()),
        (
            "CHATQ2_FIXTURE_PASTE_OBSERVED",
            paste_observed.to_str().unwrap(),
        ),
    ] {
        writer.tmux(&["set-environment", "-t", &writer.home, name, value]);
    }
    let pane = writer.console_with_tmux_wrapper(false, Some((&bin, &tmux)));
    writer.raw(&pane, "i");
    writer.wait(&pane, "owner app is composing", crate::app_mode::writing);
    let hold = writer.lease();
    send(&writer, &pane, "@lead pasted before replacement");
    queued(&writer, &pane, 0, "held");
    send(&writer, &pane, "@lead must wait behind ambiguous paste");
    queued(&writer, &pane, 1, "held");
    drop(hold);

    witness_paste_then_replacement(&writer, &meta, &original, &paste_observed);
    writer.wait(
        &pane,
        "replacement after paste is an unknown paused head",
        |s| s.contains("unknown") && s.contains("waiting: paused"),
    );
    let wire = String::from_utf8_lossy(&writer.tool.wire()).into_owned();
    assert_eq!(
        wire.matches("pasted before replacement").count(),
        1,
        "{wire:?}"
    );
    assert!(
        !wire.contains("must wait behind ambiguous paste"),
        "{wire:?}"
    );
    assert_eq!(writer.tool.enter_count(), 0, "seat changed before Enter");
    assert!(writer.asks().is_empty());
    assert!(!replacement.exists(), "the paste cut ran");
    assert_kept_drafts(
        &writer.tool.dir,
        &[
            b"@lead pasted before replacement",
            b"@lead must wait behind ambiguous paste",
        ],
    );
}

fn witness_paste_then_replacement(
    writer: &Writer,
    meta: &std::path::Path,
    original: &str,
    paste_observed: &std::path::Path,
) {
    let wire_path = writer.tool.received.with_extension("wire");
    assert!(
        super::await_evidence(Duration::from_secs(20), || {
            let wire = fs::read_to_string(&wire_path).ok()?;
            wire.contains("pasted before replacement").then_some(())
        })
        .is_some(),
        "actual paste reaches the original target"
    );
    assert_eq!(fs::read_to_string(meta).unwrap(), original);
    fs::write(paste_observed, []).unwrap();
    assert!(
        super::await_evidence(Duration::from_secs(20), || {
            let meta = fs::read_to_string(meta).ok()?;
            meta.lines()
                .any(|line| line == "launch_id.main=new-launch")
                .then_some(())
        })
        .is_some(),
        "replacement stamp lands after the observed paste"
    );
}

fn exercise_late_retry(writer: &Writer, pane: &str, id: &str, initial_wire: &[u8]) {
    use std::io::Write as _;

    let retry = format!("/retry {id}");
    send(writer, pane, &retry);
    writer.wait(pane, "unknown retry requires explicit consent", |s| {
        s.contains("may paste a second copy") && s.contains("Enter confirms")
    });
    assert_eq!(writer.tool.wire(), initial_wire, "retry before consent");
    writer.key(pane, "Escape");
    writer.wait(pane, "Esc retains the paused head", |s| {
        s.contains("waiting: paused") && !s.contains("may paste a second copy")
    });
    assert_eq!(writer.tool.wire(), initial_wire, "Esc never dispatches");

    send(writer, pane, &retry);
    writer.wait(pane, "fresh retry confirmation", |s| {
        s.contains("may paste a second copy")
    });
    let event = format!(
        "{{\"ts\":\"2026-12-10T00:00:00Z\",\"actor\":\"console:local\",\"action\":\"ask\",\"target\":\"lead\",\"ref\":\"{id}\",\"summary\":\"late verified row\"}}\n"
    );
    fs::OpenOptions::new()
        .append(true)
        .open(writer.tool.dir.join("events.jsonl"))
        .unwrap()
        .write_all(event.as_bytes())
        .unwrap();
    writer.key(pane, "Enter");
    writer.wait(
        pane,
        "the late verified row settles the head and releases the next",
        |_| writer.asks().len() >= 2,
    );
    let asks = writer.asks();
    assert_eq!(asks.len(), 2, "{asks:?}");
    assert_eq!(asks[0].reference.as_deref(), Some(id));
    assert_ne!(asks[1].reference.as_deref(), Some(id));
    assert_eq!(asks[1].summary.as_deref(), Some("after the unknown head"));
    let wire = writer.tool.wire();
    let delta = wire.strip_prefix(initial_wire).unwrap();
    let delta = String::from_utf8_lossy(delta);
    assert_eq!(
        delta.matches("after the unknown head").count(),
        1,
        "{delta:?}"
    );
    assert_eq!(
        writer.tool.enter_count(),
        1,
        "retry did not repeat the first paste"
    );
    assert_eq!(delta.matches("\x1b[200~").count(), 1, "{delta:?}");
}
