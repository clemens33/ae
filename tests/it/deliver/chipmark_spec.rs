//! chipmark acceptance (issue #355): a text ae refused to send never goes out
//! with the next message.
//!
//! The watchdog pastes a turn, cannot prove it and leaves it in the box as a
//! chip. No later delivery may press Enter on it or paste beside it. A chip an
//! ordinary send left there by itself is drained as before. Where ae repeats a
//! refused delivery by itself, the refusal says so instead of "Re-send.".
//!
//! The hold is the pane option `@ae_refused_chip`: it stands from before the
//! paste until the paste is proved, and ends when the box is seen empty, shows
//! another chip, or the tool starts anew.
//!
//! Real `_send` and `_interrupt` against a private tmux server. The fake TUI's
//! own receipts are the witness: what was pasted, every Enter and Escape, and
//! the text behind the chip if one ever goes out.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "fixtures build real files and a private tmux shim, beside the assertions"
)]

use super::{Rig, WITNESS_WAIT, await_evidence};

/// What a watchdog turn carries, long enough to be folded into a chip.
const REFUSED: &str = "refused overview canary";

/// The pane option that holds a chip ae refused.
const HOLD: &str = "@ae_refused_chip";

/// The defer of every send here: a box that stays occupied is given up soon.
const DEFER: (&str, &str) = ("AE_SEND_DEFER_SEC", "3");

fn chip_long_text() -> String {
    format!("{REFUSED} {}", "word ".repeat(60))
}

/// A seat whose tool folds a long paste into `[Pasted Content N chars]`.
fn chip_seat(tag: &str, tool: &str) -> Rig {
    Rig::with_mode(tag, tool, 0, "chipfold")
}

fn chip_read(rig: &Rig, name: &str) -> String {
    std::fs::read_to_string(rig.scratch.join(name)).unwrap_or_default()
}

fn chip_pastes(rig: &Rig) -> usize {
    chip_read(rig, "received.pastes").matches('\0').count()
}

fn chip_escapes(rig: &Rig) -> usize {
    chip_read(rig, "received.escapes").lines().count()
}

fn chip_screen(rig: &Rig) -> String {
    rig.tmux(&["capture-pane", "-p", "-t", &rig.pane]).1
}

fn chip_control(rig: &Rig, name: &str) {
    std::fs::write(rig.scratch.join(format!("control.{name}")), "").expect("a control file");
}

fn chip_uncontrol(rig: &Rig, name: &str) {
    std::fs::remove_file(rig.scratch.join(format!("control.{name}"))).expect("a control file");
}

/// Every byte the pane has been given so far, read once the TUI has no input
/// left.
fn chip_wire(rig: &Rig) -> Vec<u8> {
    chip_control(rig, "drain");
    let mark = rig.scratch.join("control.drain");
    let drained = await_evidence(WITNESS_WAIT, || (!mark.exists()).then_some(()));
    assert!(drained.is_some(), "the fake TUI never drained its input");
    std::fs::read(rig.scratch.join("received.wire")).unwrap_or_default()
}

/// What a refused delivery leaves exactly as it was: the bytes the pane was
/// given and the box it draws.
fn chip_untouched(rig: &Rig) -> (Vec<u8>, String) {
    (chip_wire(rig), chip_screen(rig))
}

/// Send into a held box, and require the refusal to give the pane no byte.
fn assert_send_gives_the_pane_nothing(rig: &Rig, envs: &[(&str, &str)]) {
    let before = chip_untouched(rig);
    let (code, stderr) = rig.run(ae::cli::SEND, &["tui", "after the chip"], envs);
    assert_refused_before_typing(rig, code, &stderr);
    assert_eq!(
        chip_untouched(rig),
        before,
        "the pane was typed into: {stderr}"
    );
}

/// Run one watchdog turn that ae pastes and then cannot prove: no Enter, the
/// chip stays in the box.
fn leave_a_refused_chip(rig: &Rig, action: &str) {
    let (_, stdout, stderr) = rig.run_said(
        ae::cli::SEND,
        &["tui", &chip_long_text()],
        &[("_AE_EVENT_ACTION", action), DEFER],
    );
    assert!(
        stdout
            .lines()
            .any(|line| line == "ae-send: left-in-composer"),
        "the setup: ae refuses this paste: {stdout}{stderr}"
    );
    let _ = chip_wire(rig);
    assert_eq!((chip_pastes(rig), rig.enter_count()), (1, 0), "{stderr}");
    assert!(
        chip_screen(rig).contains("[Pasted Content "),
        "{}",
        chip_screen(rig)
    );
}

/// The refusal of a later delivery: it typed nothing and pressed nothing, and
/// it says what stands in the box and what helps.
fn assert_refused_before_typing(rig: &Rig, code: Option<i32>, stderr: &str) {
    assert_eq!(code, Some(1), "{stderr}");
    let _ = chip_wire(rig);
    assert_eq!(
        rig.enter_count(),
        0,
        "ae pressed Enter on the chip: {stderr}"
    );
    assert_eq!(chip_pastes(rig), 1, "ae typed into the box: {stderr}");
    assert_eq!(chip_read(rig, "received"), "", "the refused text went out");
    assert!(
        chip_screen(rig).contains("[Pasted Content "),
        "{}",
        chip_screen(rig)
    );
    assert!(
        stderr.contains("Pasted Content"),
        "what stands there: {stderr}"
    );
    let lower = stderr.to_lowercase();
    assert!(
        lower.contains("clear") && lower.contains("enter") && lower.contains("send"),
        "what helps: {stderr}"
    );
}

/// The hold on the pane, empty where there is none.
fn chip_hold(rig: &Rig) -> String {
    let (_, value) = rig.tmux(&["show-options", "-pqv", "-t", &rig.pane, HOLD]);
    value.trim().to_owned()
}

/// Press `keys` in the pane as a person does, and wait for the box to show it.
fn chip_types(rig: &Rig, keys: &[&str], shown: impl Fn(&str) -> bool) {
    let mut args = vec!["send-keys", "-t", &rig.pane];
    args.extend(keys);
    assert!(rig.tmux(&args).0, "setup: typing into the pane");
    let drawn = await_evidence(WITNESS_WAIT, || shown(&chip_screen(rig)).then_some(()));
    assert!(drawn.is_some(), "{}", chip_screen(rig));
}

fn chip_clear_box(rig: &Rig) {
    chip_types(rig, &["C-u"], |screen| !screen.contains("[Pasted Content "));
}

/// A tmux that does one thing to ae's own calls, chosen by `CHIP_SHIM`:
/// `draft` types a draft right before the paste is loaded, `seal` makes the
/// session directory read-only once a brief's flight mark is down, `cut` kills
/// the sender right after its paste, `deny` refuses every write of the hold and
/// `spy` records the hold as it stands at the paste.
const CHIP_TMUX: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
my ($mode, $tmux, $pane, $spy) = @ENV{qw(CHIP_SHIM CHIP_TMUX CHIP_PANE CHIP_SPY)};
my $i = 0;
while ($i < @ARGV && $ARGV[$i] =~ /^-/) {
    $i += ($ARGV[$i] =~ /^-[SLf]$/) ? 2 : 1;
}
my @server = @ARGV[0 .. $i - 1];
my %word = map { $_ => 1 } @ARGV;
if ($mode eq 'draft' && $word{'load-buffer'}) {
    system($tmux, @server, 'send-keys', '-t', $pane, '-l', 'half a question') == 0 or die;
    for (1 .. 200) {
        open(my $screen, '-|', $tmux, @server, 'capture-pane', '-p', '-t', $pane) or die;
        my $drawn = join('', <$screen>);
        close($screen);
        last if $drawn =~ /half a question/;
        select(undef, undef, undef, 0.025);
    }
}
if ($mode eq 'seal' && open(my $record, '<', "$ENV{CHIP_SEAL}/brief-retry.main.rec")) {
    # The flight mark is down: from here the record cannot be written back.
    if (grep { $_ eq "phase=pasting\n" } <$record>) {
        chmod(0500, $ENV{CHIP_SEAL}) == 1 or die;
    }
}
if ($mode eq 'deny' && $word{'@ae_refused_chip'} && ($word{'set-option'} || $word{'set'})) {
    print STDERR "refused by the fixture\n";
    exit 1;
}
if ($mode eq 'spy' && $word{'paste-buffer'}) {
    open(my $held, '-|', $tmux, @server, 'show-options', '-pqv', '-t', $pane, '@ae_refused_chip') or die;
    my $value = join('', <$held>);
    close($held);
    open(my $log, '>>', $spy) or die;
    print $log "paste:$value\n";
    close($log);
}
if ($mode eq 'cut' && $word{'paste-buffer'}) {
    system($tmux, @ARGV) == 0 or die;
    kill('KILL', getppid());
    exit 0;
}
exec {$tmux} $tmux, @ARGV;
"#;

/// The environment that puts [`CHIP_TMUX`] in front of the real tmux.
fn chip_shim(rig: &Rig, mode: &str) -> Vec<(String, String)> {
    use std::os::unix::fs::PermissionsExt as _;
    let inherited = std::env::var_os("PATH").expect("a PATH");
    let real = std::env::split_paths(&inherited)
        .map(|dir| dir.join("tmux"))
        .find(|path| path.is_file())
        .expect("the real tmux");
    let bin = rig.scratch.join("chip-shim");
    std::fs::create_dir_all(&bin).expect("the shim directory");
    let shim = bin.join("tmux");
    std::fs::write(&shim, CHIP_TMUX).expect("the shim");
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))
        .expect("an executable shim");
    crate::warm::script(&shim);
    let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&inherited)))
        .expect("the shim PATH");
    [
        ("PATH", path.into_string().expect("a text PATH")),
        ("CHIP_SHIM", mode.to_owned()),
        ("CHIP_TMUX", real.display().to_string()),
        ("CHIP_PANE", rig.pane.clone()),
        ("CHIP_SPY", rig.scratch.join("spy").display().to_string()),
        ("CHIP_SEAL", rig.dir.display().to_string()),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value))
    .collect()
}

/// Send `text` with `extra` set beside the defer.
fn chip_send_with(
    rig: &Rig,
    text: &str,
    action: &str,
    extra: &[(String, String)],
) -> (Option<i32>, String) {
    let mut envs = vec![DEFER, ("_AE_EVENT_ACTION", action)];
    envs.extend(
        extra
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str())),
    );
    rig.run(ae::cli::SEND, &["tui", text], &envs)
}

/// Every later delivery is refused, the first one and the ones after it, a
/// person's send and a watchdog notice alike.
fn assert_no_later_delivery_drains_it(rig: &Rig) {
    for envs in [
        vec![DEFER],
        vec![DEFER],
        vec![DEFER, ("_AE_EVENT_ACTION", "quota-advisory")],
    ] {
        assert_send_gives_the_pane_nothing(rig, &envs);
    }
}

/// K1, Muse's chip: the harness has no chip ae can prove, so the watchdog's
/// overview and its limit probe both stay unsent.
#[test]
fn k1_a_refused_muse_chip_is_not_drained_by_a_later_send() {
    for (tag, action) in [("cmsweep", "sweep-nudge"), ("cmprobe", "limit-probe")] {
        let rig = chip_seat(tag, "muse");
        leave_a_refused_chip(&rig, action);
        assert!(!chip_hold(&rig).is_empty(), "the hold is on the pane");
        for elsewhere in [
            vec!["show-options", "-gqv", HOLD],
            vec!["show-options", "-qv", "-t", &rig.session, HOLD],
            vec!["show-options", "-wqv", "-t", &rig.pane, HOLD],
        ] {
            assert_eq!(rig.tmux(&elsewhere).1.trim(), "", "{elsewhere:?}");
        }
        assert_no_later_delivery_drains_it(&rig);
        assert!(!chip_hold(&rig).is_empty(), "the hold outlasts refusals");
    }
}

/// Codex's chip: a person typed beside the paste, ae refused it, and the
/// person took their words away again. The bare chip is still the refused one.
fn leave_a_refused_codex_chip(tag: &str) -> Rig {
    let rig = chip_seat(tag, "codex");
    chip_control(&rig, "beside");
    leave_a_refused_chip(&rig, "sweep-nudge");
    chip_uncontrol(&rig, "beside");
    chip_control(&rig, "tidy");
    let tidied = await_evidence(WITNESS_WAIT, || {
        (!chip_screen(&rig).contains("my own words")).then_some(())
    });
    assert!(tidied.is_some(), "{}", chip_screen(&rig));
    rig
}

#[test]
fn k1_a_refused_codex_chip_is_not_drained_by_a_later_send() {
    let rig = leave_a_refused_codex_chip("cmcodex");
    assert_no_later_delivery_drains_it(&rig);
}

/// The stop of an interrupt stays; only its message is refused.
#[test]
fn k1_an_interrupt_stops_the_turn_and_pastes_nothing_beside_a_refused_chip() {
    for codex in [false, true] {
        let rig = if codex {
            leave_a_refused_codex_chip("cmintcx")
        } else {
            let rig = chip_seat("cmintmu", "muse");
            leave_a_refused_chip(&rig, "sweep-nudge");
            rig
        };

        // A bare stop is today's: the Escape, and nothing else.
        let before = chip_wire(&rig).len();
        let (code, stderr) = rig.run(ae::cli::INTERRUPT, &["tui"], &[]);
        assert_eq!(code, Some(0), "{stderr}");
        // ae returns with the key sent. The fake books it only once no byte has followed it for
        // 100 ms, so wait for that receipt, then let it read all it was given and count.
        let _ = await_evidence(WITNESS_WAIT, || (chip_escapes(&rig) > 0).then_some(()));
        let stopped = chip_wire(&rig);
        assert_eq!((chip_escapes(&rig), rig.enter_count()), (1, 0), "{stderr}");
        let stop = stopped[before..].to_vec();
        assert!(
            !stop.is_empty() && stop.iter().all(|byte| *byte == 0x1b),
            "a bare stop: {stop:?}"
        );
        let screen = chip_screen(&rig);

        let (code, stderr) = rig.run(ae::cli::INTERRUPT, &["tui", "stop", "that"], &[]);
        let after = chip_wire(&rig);
        assert_eq!(
            &after[stopped.len()..],
            &stop[..],
            "the stop, and no other byte: {stderr}"
        );
        assert_eq!(chip_screen(&rig), screen, "{stderr}");
        assert_eq!(
            chip_escapes(&rig),
            2,
            "the urgent stop is still made: {stderr}"
        );
        assert_refused_before_typing(&rig, code, &stderr);
        let lower = stderr.to_lowercase();
        assert!(lower.contains("escape"), "the stop was made: {stderr}");
        assert!(
            ["not sent", "nothing was pasted", "not pasted", "withheld"]
                .iter()
                .any(|said| lower.contains(said)),
            "the message was not sent: {stderr}"
        );
    }
}

/// K3: an ordinary send whose turn the harness refused leaves its own chip.
/// The next send drains it, as it did before.
#[test]
fn k3_a_chip_an_ordinary_send_left_is_still_drained_by_the_next_send() {
    for (tag, tool) in [("cmownmu", "muse"), ("cmowncx", "codex")] {
        let rig = chip_seat(tag, tool);
        chip_control(&rig, "stuck");
        let (_, stderr) = rig.run(ae::cli::SEND, &["tui", &chip_long_text()], &[DEFER]);
        assert!(stderr.contains("UNCONFIRMED"), "{stderr}");
        let _ = chip_wire(&rig);
        assert!(
            chip_screen(&rig).contains("[Pasted Content "),
            "{}",
            chip_screen(&rig)
        );
        assert_eq!(chip_read(&rig, "received"), "", "{stderr}");
        assert_eq!(chip_hold(&rig), "", "an ordinary send holds nothing");
        let pressed = rig.enter_count();

        chip_uncontrol(&rig, "stuck");
        let (code, stderr) = rig.run(ae::cli::SEND, &["tui", "after the chip"], &[DEFER]);
        assert_eq!(code, Some(0), "{stderr}");
        let _ = chip_wire(&rig);
        let received = chip_read(&rig, "received");
        assert!(
            received.contains(REFUSED) && received.ends_with("after the chip"),
            "the earlier turn, then this one: {received}"
        );
        assert_eq!(rig.enter_count(), pressed + 2, "one drains, one sends");
    }
}

/// The hold stands before the first byte of a proved paste reaches the box and
/// is gone after the proof.
#[test]
fn k2_a_proved_paste_is_held_from_before_the_paste_until_the_proof() {
    let rig = chip_seat("cmproved", "codex");
    let (code, stderr) = chip_send_with(
        &rig,
        "a short overview",
        "sweep-nudge",
        &chip_shim(&rig, "spy"),
    );
    assert_eq!(code, Some(0), "{stderr}");
    assert!(rig.submitted().contains("a short overview"), "{stderr}");
    let spied = chip_read(&rig, "spy");
    assert!(
        spied.starts_with("paste:") && spied.trim() != "paste:",
        "no hold at the paste: {spied:?}"
    );
    assert_eq!(chip_hold(&rig), "", "a proved paste leaves no hold");
}

/// A sender that dies after its paste, as a restarted watchdog's does, leaves
/// the hold behind.
#[test]
fn k2_a_paste_cut_off_before_its_verdict_is_not_drained() {
    let rig = chip_seat("cmcut", "muse");
    let (code, stderr) = chip_send_with(
        &rig,
        &chip_long_text(),
        "sweep-nudge",
        &chip_shim(&rig, "cut"),
    );
    assert_eq!(code, None, "the setup: the sender is killed: {stderr}");
    let drawn = await_evidence(WITNESS_WAIT, || {
        chip_screen(&rig).contains("[Pasted Content ").then_some(())
    });
    assert!(drawn.is_some(), "{}", chip_screen(&rig));
    assert_send_gives_the_pane_nothing(&rig, &[DEFER]);
}

/// Put a directory where the pane's send lock is taken, or take it away.
fn chip_block_lock(rig: &Rig, blocked: bool) {
    let locks = rig.dir.parent().expect("a state root").join(".locks");
    let lock = locks.join(format!("send-lock-_{}", rig.pane.trim_start_matches('%')));
    if blocked {
        let _ = std::fs::remove_file(&lock);
        std::fs::create_dir_all(&lock).expect("a directory in the lock's place");
    } else {
        std::fs::remove_dir(&lock).expect("the lock is free again");
    }
}

/// The hold is written under the send lock: a delivery that does not get the
/// lock neither marks a clean pane nor changes a hold that stands.
#[test]
fn k2_a_delivery_without_the_lock_writes_no_hold() {
    let rig = chip_seat("cmnolock", "muse");
    let envs = [DEFER, ("_AE_EVENT_ACTION", "sweep-nudge")];
    chip_block_lock(&rig, true);
    let (code, stderr) = rig.run(ae::cli::SEND, &["tui", &chip_long_text()], &envs);
    assert_eq!(code, Some(1), "{stderr}");
    let _ = chip_wire(&rig);
    assert_eq!(chip_pastes(&rig), 0, "{stderr}");
    assert_eq!(chip_hold(&rig), "", "a clean pane stays unmarked");

    chip_block_lock(&rig, false);
    leave_a_refused_chip(&rig, "sweep-nudge");
    let held = chip_hold(&rig);
    assert!(!held.is_empty(), "the hold is on the pane");
    chip_block_lock(&rig, true);
    let (code, stderr) = rig.run(ae::cli::SEND, &["tui", &chip_long_text()], &envs);
    assert_eq!(code, Some(1), "{stderr}");
    assert_eq!(chip_hold(&rig), held, "a hold that stands is not rewritten");
}

/// Without the hold nothing may be pasted that could not be taken back.
#[test]
fn k2_a_proved_paste_is_refused_when_the_hold_cannot_be_written() {
    let rig = chip_seat("cmdeny", "muse");
    let deny = chip_shim(&rig, "deny");
    let (code, stderr) = chip_send_with(&rig, &chip_long_text(), "sweep-nudge", &deny);
    assert_eq!(code, Some(1), "{stderr}");
    let _ = chip_wire(&rig);
    assert_eq!((chip_pastes(&rig), rig.enter_count()), (0, 0), "{stderr}");
    // An ordinary send needs no hold.
    let (code, stderr) = chip_send_with(&rig, "a plain turn", "send", &deny);
    assert_eq!(code, Some(0), "{stderr}");
    assert!(rig.submitted().contains("a plain turn"), "{stderr}");
}

/// The person cleared the box, and the next delivery saw it empty.
#[test]
fn k2_the_hold_ends_when_the_box_is_seen_empty() {
    let rig = chip_seat("cmempty", "muse");
    leave_a_refused_chip(&rig, "sweep-nudge");
    chip_clear_box(&rig);
    let (code, stderr) = rig.run(ae::cli::SEND, &["tui", "after the chip"], &[DEFER]);
    assert_eq!(code, Some(0), "{stderr}");
    let _ = chip_wire(&rig);
    let received = chip_read(&rig, "received");
    assert!(
        received.ends_with("after the chip") && !received.contains(REFUSED),
        "{received}"
    );
    assert_eq!(received.matches("after the chip").count(), 1, "{received}");
    assert_eq!(rig.enter_count(), 1, "{received}");
    assert_eq!(chip_hold(&rig), "", "the hold has ended");
}

/// The typed `chip` went out once, and then the new message once.
fn assert_drained_then_sent(rig: &Rig, chip: &str) {
    let _ = chip_wire(rig);
    let received = chip_read(rig, "received");
    assert!(
        received.starts_with(chip)
            && received.ends_with("after the chip")
            && !received.contains(REFUSED),
        "{received}"
    );
    assert_eq!(received.matches(chip).count(), 1, "{received}");
    assert_eq!(received.matches("after the chip").count(), 1, "{received}");
    assert_eq!(rig.enter_count(), 2, "one drains, one sends: {received}");
}

/// The chip in the box as the harness draws it.
fn chip_drawn(rig: &Rig) -> String {
    let screen = chip_screen(rig);
    let from = screen.find("[Pasted Content ").unwrap_or(screen.len());
    screen[from..]
        .split_inclusive(']')
        .next()
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn k2_the_hold_ends_with_a_chip_of_another_count() {
    let rig = chip_seat("cmother", "muse");
    leave_a_refused_chip(&rig, "sweep-nudge");
    chip_clear_box(&rig);
    let other = "[Pasted Content 999 chars]";
    chip_types(&rig, &["-l", other], |screen| screen.contains(other));
    let (code, stderr) = rig.run(ae::cli::SEND, &["tui", "after the chip"], &[DEFER]);
    assert_eq!(code, Some(0), "{stderr}");
    assert_drained_then_sent(&rig, other);
    assert_eq!(chip_hold(&rig), "", "the hold has ended");
}

/// The meta rows of one tool start, as `_run` writes them.
fn chip_record_start(rig: &Rig, launch: &str) {
    let (_, pid) = rig.tmux(&["display-message", "-p", "-t", &rig.pane, "#{pane_pid}"]);
    let meta = std::fs::read_to_string(rig.dir.join("meta")).unwrap_or_default();
    let kept: Vec<&str> = meta
        .lines()
        .filter(|row| !row.starts_with("launch"))
        .collect();
    let kept = kept.join("\n");
    let rows = format!(
        "{kept}\nlaunch_id.main={launch}\nlaunched.main=main:{launch}:{}\n\
         launched_model.main=-\nlaunched_effort.main=-\n",
        pid.trim()
    );
    std::fs::write(rig.dir.join("meta"), rows).expect("the meta");
}

/// The same count is not told apart: without proof of a new start the hold
/// stays, whether the start reads the same or cannot be read.
#[test]
fn k2_a_chip_of_the_same_count_stays_held_without_proof_of_a_new_start() {
    let rig = chip_seat("cmsame", "muse");
    chip_record_start(&rig, "tok-rig");
    leave_a_refused_chip(&rig, "sweep-nudge");
    let same = chip_drawn(&rig);
    chip_clear_box(&rig);
    chip_types(&rig, &["-l", &same], |screen| screen.contains(&same));

    assert_send_gives_the_pane_nothing(&rig, &[DEFER]);

    // The same process still draws this box: a new launch id beside the old
    // start row proves no new start, and neither does a start row ae cannot read.
    let meta = std::fs::read_to_string(rig.dir.join("meta")).unwrap_or_default();
    for (from, to) in [
        ("launch_id.main=tok-rig", "launch_id.main=tok-new"),
        ("launched.main=main:", "launched.main=other:"),
    ] {
        let changed = meta.replace(from, to);
        assert_ne!(changed, meta, "setup: {from}");
        std::fs::write(rig.dir.join("meta"), changed).expect("the meta");
        assert_send_gives_the_pane_nothing(&rig, &[DEFER]);
    }
}

#[test]
fn k2_the_hold_ends_when_the_tool_starts_anew() {
    let rig = chip_seat("cmanew", "muse");
    chip_record_start(&rig, "tok-rig");
    leave_a_refused_chip(&rig, "sweep-nudge");
    let same = chip_drawn(&rig);

    let fake = format!(
        "exec perl '{0}/faketui.pl' '{0}/received' '{0}/enters' 400 muse 0 chipfold '{0}/control'",
        rig.scratch.display()
    );
    assert!(
        rig.tmux(&["respawn-pane", "-k", "-t", &rig.pane, &fake]).0,
        "setup: the tool starts anew"
    );
    let booted = await_evidence(WITNESS_WAIT, || {
        let screen = chip_screen(&rig);
        (!screen.trim().is_empty() && !screen.contains("[Pasted Content ")).then_some(())
    });
    assert!(booted.is_some(), "{}", chip_screen(&rig));
    chip_record_start(&rig, "tok-new");
    chip_types(&rig, &["-l", &same], |screen| screen.contains(&same));

    let (code, stderr) = rig.run(ae::cli::SEND, &["tui", "after the chip"], &[DEFER]);
    assert_eq!(code, Some(0), "{stderr}");
    assert_drained_then_sent(&rig, &same);
    assert_eq!(chip_hold(&rig), "", "the hold has ended");
}

/// Which refusal before the paste a delivery runs into.
#[derive(Debug, Clone, Copy)]
enum Before {
    /// The target lock cannot be taken.
    Lock,
    /// The quiet gate gives up on a person's draft.
    QuietGate,
    /// The draft appears between the quiet gate and the paste.
    LastRead,
}

impl Before {
    /// What the refusal's own line says, apart from what to do next.
    const fn line(self) -> &'static str {
        match self {
            Self::Lock => "ABANDONED — another delivery held the target lock",
            Self::QuietGate => "not clear within",
            Self::LastRead => "; nothing was pasted.",
        }
    }
}

/// Run `action` into the refusal `before`, and return that refusal's line and
/// the whole diagnostic.
fn refusal(tag: &str, action: &str, before: Before) -> (String, String) {
    let rig = Rig::new(tag, "claude", 0);
    let mut envs = vec![
        ("AE_SEND_DEFER_SEC".to_owned(), "1".to_owned()),
        ("_AE_EVENT_ACTION".to_owned(), action.to_owned()),
    ];
    match before {
        Before::Lock => {
            let locks = rig.dir.parent().expect("a state root").join(".locks");
            let name = format!("send-lock-_{}", rig.pane.trim_start_matches('%'));
            std::fs::create_dir_all(locks.join(name)).expect("a directory in the lock's place");
        }
        Before::QuietGate => {
            assert!(
                rig.tmux(&["send-keys", "-t", &rig.pane, "-l", "half a question"])
                    .0
            );
            assert!(rig.composer_reads_occupied(), "the draft is drawn");
        }
        Before::LastRead => envs.extend(chip_shim(&rig, "draft")),
    }
    let envs: Vec<(&str, &str)> = envs
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let (_, _, stderr) = rig.run_said(ae::cli::SEND, &["tui", "a short turn"], &envs);
    assert!(!chip_screen(&rig).contains("a short turn"), "{stderr}");
    assert_eq!(rig.enter_count(), 0, "{stderr}");
    let line = stderr
        .lines()
        .find(|line| line.contains(before.line()))
        .unwrap_or_else(|| panic!("{before:?} for {action} is not the refusal: {stderr}"))
        .to_owned();
    (line, stderr)
}

/// What a refusal ae repeats by itself says, on its line or with its owner's.
fn assert_says_ae_repeats(said: &str) {
    let lower = said.to_lowercase();
    assert!(
        lower.contains("by itself") || lower.contains("retry it itself"),
        "ae repeats it: {said}"
    );
    assert!(
        lower.contains("do not send") || lower.contains("do not re-send"),
        "nobody sends it again: {said}"
    );
    assert!(!chip_advises_a_resend(said), "{said}");
}

/// Whether any part of the diagnostic advises to send it again.
fn chip_advises_a_resend(said: &str) -> bool {
    let mut lower = said.to_lowercase();
    for negated in ["not re-send", "not send again", "not send it again"] {
        lower = lower.replace(negated, "");
    }
    ["re-send", "resend", "send again", "send it again"]
        .iter()
        .any(|resend| lower.contains(resend))
}

/// Whether any part of the diagnostic claims that ae tries again.
fn chip_claims_a_repeat(said: &str) -> bool {
    let mut lower = said.to_lowercase();
    for negated in [
        "not be retried automatically",
        "no automatic retry",
        "nothing will retry",
    ] {
        lower = lower.replace(negated, "");
    }
    [
        "by itself",
        "retry it itself",
        "will retry",
        "will repeat",
        "ae retries",
        "ae repeats",
        "automatic",
    ]
    .iter()
    .any(|claim| lower.contains(claim))
}

/// K4: a watchdog notice whose turn the watchdog repeats.
#[test]
fn k4_a_refusal_the_watchdog_repeats_says_so() {
    for (tag, action, before) in [
        ("cmlkq", "quota-advisory", Before::Lock),
        ("cmqgq", "quota-advisory", Before::QuietGate),
        ("cmqgs", "sweep-nudge", Before::QuietGate),
        ("cmlrs", "sweep-nudge", Before::LastRead),
    ] {
        let (line, stderr) = refusal(tag, action, before);
        assert_says_ae_repeats(&line);
        assert!(!chip_advises_a_resend(&stderr), "{stderr}");
    }
}

/// An ordinary send is repeated by nobody: it still says "Re-send.".
#[test]
fn k4_a_refusal_nobody_repeats_still_says_to_send_again() {
    for (tag, before) in [
        ("cmlko", Before::Lock),
        ("cmqgo", Before::QuietGate),
        ("cmlro", Before::LastRead),
    ] {
        let (line, stderr) = refusal(tag, "send", before);
        assert!(line.ends_with("Re-send."), "{line}");
        assert!(!chip_claims_a_repeat(&stderr), "{stderr}");
    }
    // No retry is armed for a limit probe, so none is claimed.
    let (_, stderr) = refusal("cmlkp", "limit-probe", Before::Lock);
    assert!(!chip_claims_a_repeat(&stderr), "{stderr}");
}

/// A refusal before the paste that nobody repeats says that ae kept nothing,
/// then says to send again, at every place it can happen.
#[test]
fn a_busy_refusal_nobody_repeats_says_that_ae_queued_nothing() {
    for (tag, action, before) in [
        ("cmnql", "send", Before::Lock),
        ("cmnqg", "send", Before::QuietGate),
        ("cmnqr", "send", Before::LastRead),
        ("cmnqa", "ask", Before::QuietGate),
        ("cmnqp", "limit-probe", Before::Lock),
    ] {
        let (line, stderr) = refusal(tag, action, before);
        assert!(line.ends_with(" ae queued nothing. Re-send."), "{line}");
        assert!(!chip_claims_a_repeat(&stderr), "{stderr}");
    }
}

/// The fourth refusal before the paste, a chip ae refused earlier, gives the
/// same verdict; the watchdog's own notice keeps its promise there too.
#[test]
fn a_held_chip_refusal_says_that_ae_queued_nothing() {
    let rig = chip_seat("cmnqc", "muse");
    leave_a_refused_chip(&rig, "sweep-nudge");
    for (action, verdict) in [
        ("send", " ae queued nothing. Re-send."),
        (
            "quota-advisory",
            " ae will retry it by itself. Do not send it again.",
        ),
    ] {
        let (_, stderr) = rig.run(
            ae::cli::SEND,
            &["tui", "a short turn"],
            &[DEFER, ("_AE_EVENT_ACTION", action)],
        );
        let line = stderr
            .lines()
            .find(|line| line.contains("may still hold a [Pasted Content] chip"))
            .unwrap_or_else(|| panic!("no held-chip refusal: {stderr}"));
        assert!(
            line.ends_with(&format!("or press Enter there.{verdict}")),
            "{line}"
        );
    }
}

/// Control: a refusal the watchdog repeats keeps its promise word for word and
/// takes none of the queue verdict.
#[test]
fn a_busy_refusal_the_watchdog_repeats_keeps_its_promise() {
    for (tag, action, before) in [
        ("cmnrl", "quota-advisory", Before::Lock),
        ("cmnrg", "sweep-nudge", Before::QuietGate),
        ("cmnrr", "sweep-nudge", Before::LastRead),
    ] {
        let (line, stderr) = refusal(tag, action, before);
        assert!(
            line.ends_with(" ae will retry it by itself. Do not send it again."),
            "{line}"
        );
        assert!(!stderr.contains("queued nothing"), "{stderr}");
    }
}

/// A seat with one armed brief record that has spent `attempts`.
fn chip_brief_seat(tag: &str, attempts: u32) -> Rig {
    let rig = Rig::new(tag, "claude", 0);
    let created = ae::time::Timestamp::now().epoch() - 30;
    let record = format!(
        "brief-retry 1\nslot=main\nreference=spawn-main\npane={}\nlaunch_id=tok-rig\n\
         actor=lead\nattempts={attempts}\ncreated={created}\nphase=armed\nbody\ndo the thing",
        rig.pane
    );
    std::fs::write(ae::brief_retry::path(&rig.dir, "main"), record).expect("a record");
    rig
}

/// Run the watchdog's delivery of that record with `extra` set.
fn chip_retry_brief(rig: &Rig, extra: &[(String, String)]) -> String {
    let mut envs = vec![("_AE_EVENT_ACTION", ae::brief_retry::RETRY_ACTION), DEFER];
    envs.extend(
        extra
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str())),
    );
    let (_, stderr) = rig.run(ae::cli::SEND, &["tui", ""], &envs);
    assert!(!chip_screen(rig).contains("do the thing"), "{stderr}");
    assert_eq!(rig.enter_count(), 0, "{stderr}");
    stderr
}

/// The brief retry's own delivery: a first attempt goes back on record, so ae
/// repeats it; the last one is given up, so no repeat is claimed.
#[test]
fn k4_a_brief_retry_claims_a_repeat_only_while_one_is_left() {
    let rig = chip_brief_seat("cmbr0", 0);
    chip_block_lock(&rig, true);
    let stderr = chip_retry_brief(&rig, &[]);
    assert!(stderr.contains(Before::Lock.line()), "{stderr}");
    let Some(Ok(record)) = ae::brief_retry::read(&rig.dir, "main") else {
        panic!("the record went back: {stderr}");
    };
    assert_eq!(
        (record.phase, record.attempts),
        (ae::brief_retry::Phase::Armed, 1),
        "{stderr}"
    );
    // The refusal line comes before ae knows the record went back, so the
    // advice may stand on the owner's line after it.
    assert_says_ae_repeats(&stderr);

    let rig = chip_brief_seat("cmbr1", 1);
    chip_block_lock(&rig, true);
    let stderr = chip_retry_brief(&rig, &[]);
    assert!(stderr.contains(Before::Lock.line()), "{stderr}");
    assert!(
        ae::brief_retry::read(&rig.dir, "main").is_none(),
        "{stderr}"
    );
    assert!(
        rig.events().contains(ae::brief_retry::GAVE_UP_ACTION),
        "the brief is given up in the open: {}",
        rig.events()
    );
    assert!(!chip_claims_a_repeat(&stderr), "{stderr}");
}

/// The record cannot go back: the flight mark stands and nobody repeats it.
#[test]
fn k4_a_brief_retry_that_cannot_rearm_claims_no_repeat() {
    use std::os::unix::fs::PermissionsExt as _;
    let rig = chip_brief_seat("cmbrseal", 0);
    // The body store must exist before the directory around it is sealed.
    std::fs::create_dir_all(rig.dir.join("messages")).expect("the body store");
    chip_block_lock(&rig, true);
    let stderr = chip_retry_brief(&rig, &chip_shim(&rig, "seal"));
    std::fs::set_permissions(&rig.dir, std::fs::Permissions::from_mode(0o700))
        .expect("the directory opens again");
    let Some(Ok(record)) = ae::brief_retry::read(&rig.dir, "main") else {
        panic!("the flight mark stands: {stderr}");
    };
    assert!(stderr.contains(Before::Lock.line()), "{stderr}");
    assert_eq!(record.phase, ae::brief_retry::Phase::Pasting, "{stderr}");
    assert!(!chip_claims_a_repeat(&stderr), "{stderr}");
}
