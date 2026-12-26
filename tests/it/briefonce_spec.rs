//! briefonce acceptance (issue #360): a new agent never gets its order twice.
//!
//! After a paste that may have reached the seat, `spawn` keeps the body, arms
//! no retry and says what to look at. A refusal decided before the first key
//! keeps its retry.
//!
//! Real `_spawn`, the real watchdog and the real `_send` leg it shells to,
//! against a private tmux server. The pane's own paste log is the witness: it
//! says how often the order reached the seat, whatever ae reports.
//!
//! Mounted from `tests/it/spawn.rs` so it may use that module's [`Rig`].

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance fixtures own private tmux servers and scratch directories"
)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::super::cli::{OwnedScratch, ae};
use super::{
    HIGHLIGHTS_TITLE, OPENCODE_HIGHLIGHTS_SESSION, OPENCODE_IDLE_SESSION, Rig,
    assert_opencode_screen, opencode_input, opencode_startup_rig, spawn_opencode,
    switch_opencode_screen, tmux_present, wait_for_path,
};

const SEAT: &str = "once";
const SLOT: &str = "spawned.0";
const ORDER: &str = "count the orders canary";

/// What every order carries on its first line, typed or as a long body's
/// pointer.
const ORDER_MARK: &str = "ae:brief from";

/// How long one watchdog sweep may take before an arm fails rather than hangs.
const SWEEP_BUDGET: Duration = Duration::from_secs(20);

/// The trust block a claude seat draws, as measured.
const TRUST_BLOCK: &str = include_str!("../fixtures/dialogseat/claude-2.1.330-settings-80x24.txt");

/// A claude-shaped fake that logs every paste, NUL after each one.
///
/// While the hold file stands it ignores every Enter; with `hide` in that file
/// it also draws other text than it was given. When the hold file goes, it
/// takes what its box holds, as a late Enter would, and empties the box. A
/// screen file makes it draw that screen once.
const FAKE: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
my ($pastes, $received, $hold, $screen) = ("__PASTES__", "__RECEIVED__", "__HOLD__", "__SCREEN__");
system("stty raw -echo 2>/dev/null");
binmode(STDIN, ':raw');
binmode(STDOUT, ':raw');
$| = 1;
print "\e[?2004h";
my $border = "\xe2\x94\x80" x 400;
my $ornament = "\xe2\x9d\xaf";
my $nbsp = "\xc2\xa0";
my $mode = '';
if (open(my $file, '<', $hold)) {
    $mode = <$file> // '';
    close($file);
}
sub append {
    my ($path, $text) = @_;
    open(my $file, '>>', $path) or die;
    binmode($file);
    print $file $text;
    close($file);
}
sub draw {
    my ($content) = @_;
    $content = 'something else' if $mode eq 'hide' && length $content;
    $content =~ s/[\r\n]/ /g;
    print "\e[H\e[2J";
    print "fake claude transcript\r\n";
    print "\e[1m$ornament\e[0m$nbsp$content\r\n";
    print "$border\r\n";
    print "  fake-model  ~/x\r\n";
}
draw("");
my ($buf, $pasting, $start, $shown) = ("", 0, 0, 0);
my $ch;
while (1) {
    if ($mode ne '' && !-e $hold) {
        $mode = '';
        append($received, $buf);
        $buf = "";
        draw("");
        append("$hold.released", "");
    }
    if (!$shown && -e $screen) {
        open(my $file, '<:raw', $screen) or die;
        local $/;
        my $frame = <$file>;
        close($file);
        $frame =~ s/\r?\n/\r\n/g;
        print "\e[H\e[2J", $frame;
        $shown = 1;
        append("$screen.shown", "");
    }
    my $ready = '';
    vec($ready, fileno(STDIN), 1) = 1;
    next unless select($ready, undef, undef, 0.05) > 0;
    last unless sysread(STDIN, $ch, 1);
    $buf .= $ch;
    if ($buf =~ s/\e\[200~\z//) { $pasting = 1; $start = length($buf); next; }
    if ($buf =~ s/\e\[201~\z//) {
        $pasting = 0;
        append($pastes, substr($buf, $start) . "\0");
        draw($buf);
        next;
    }
    if ($pasting && $ch eq "\r") { chop($buf); $buf .= "\n"; next; }
    if (!$pasting && ($ch eq "\r" || $ch eq "\n")) {
        chop($buf);
        next if $mode ne '';
        append($received, $buf);
        $buf = "";
        draw("");
        next;
    }
    draw($buf) unless $pasting;
}
"#;

/// A tmux that refuses the paste of the stored order, and nothing before it:
/// the launch command is pasted before any order is stored.
const REFUSING_TMUX: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
my $i = 0;
while ($i < @ARGV && $ARGV[$i] =~ /^-/) {
    $i += ($ARGV[$i] =~ /^-[SLf]$/) ? 2 : 1;
}
if (($ARGV[$i] // '') eq 'paste-buffer' && opendir(my $dir, "__MESSAGES__")) {
    exit 1 if grep { /^spawn-spawned\.0\.spawn\./ } readdir($dir);
}
exec {"__TMUX__"} "__TMUX__", @ARGV;
"#;

/// The spawn rig with the counting fake installed as its claude.
struct Counted {
    rig: Rig,
    pastes: PathBuf,
    hold: PathBuf,
    screen: PathBuf,
}

/// What a `_spawn` run answered.
type Run = (Option<i32>, String, String);

impl Counted {
    /// `None` where no tmux runs. `hold` is the fake's mode, if it holds.
    fn new(tag: &str, hold: Option<&str>) -> Option<Self> {
        if !tmux_present(&OwnedScratch::root("sp", tag)) {
            return None;
        }
        let rig = Rig::new(tag);
        let seat = Self {
            pastes: rig.scratch.join("pastes"),
            hold: rig.scratch.join("hold"),
            screen: rig.scratch.join("screen"),
            rig,
        };
        if let Some(mode) = hold {
            std::fs::write(&seat.hold, mode).expect("the hold");
        }
        let body = FAKE
            .replace("__PASTES__", &seat.pastes.display().to_string())
            .replace("__RECEIVED__", &seat.rig.received.display().to_string())
            .replace("__HOLD__", &seat.hold.display().to_string())
            .replace("__SCREEN__", &seat.screen.display().to_string());
        std::fs::write(seat.rig.scratch.join("claude"), body).expect("the counting fake");
        Some(seat)
    }

    fn hand_order(&self, order: &str) -> Run {
        self.rig
            .run(ae::cli::SPAWN, &[SEAT, "--using", "fake", "--", order])
    }

    /// How often an order reached the pane.
    fn order_pastes(&self) -> usize {
        let log = std::fs::read(&self.pastes).unwrap_or_default();
        String::from_utf8_lossy(&log)
            .split('\0')
            .filter(|paste| paste.contains(ORDER_MARK))
            .count()
    }

    /// Let the held box go, and wait until the pane is empty again.
    fn let_go(&self) {
        std::fs::remove_file(&self.hold).expect("the hold goes");
        let released = self.rig.scratch.join("hold.released");
        wait_for_path(&released, "the emptied box");
    }
}

fn retry_record(rig: &Rig) -> PathBuf {
    ae::brief_retry::path(&rig.dir, SLOT)
}

fn held_within(within: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + within;
    while !done() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

/// Run the session's real watchdog for three sweeps of its retry records and
/// then until `done` holds. Its `send` helper logs each call and runs the
/// product's own `_send`. Returns that log.
///
/// A sweep is witnessed by a damaged record of the lead's slot being set
/// aside, so an arm that expects nothing cannot pass on a sleeping watchdog.
fn watch_sweeps(rig: &Rig, done: impl FnMut() -> bool) -> String {
    let send = rig.dir.join("send");
    let calls = rig.scratch.join("send-calls");
    // Never write through a helper path.
    let _ = std::fs::remove_file(&send);
    let script = format!(
        "#!/bin/sh\nprintf '%s|%s\\n' \"${{_AE_EVENT_ACTION:-none}}\" \"$1\" >> '{}'\n\
         exec '{}' {} '{}' \"$@\"\n",
        calls.display(),
        env!("CARGO_BIN_EXE_ae"),
        ae::cli::SEND,
        rig.dir.display()
    );
    std::fs::write(&send, script).expect("the send helper");
    std::fs::set_permissions(&send, std::fs::Permissions::from_mode(0o755))
        .expect("an executable send helper");

    let out = std::fs::File::create(rig.scratch.join("daemon-out")).expect("daemon stdout");
    let err = std::fs::File::create(rig.scratch.join("daemon-err")).expect("daemon stderr");
    let mut daemon = ae()
        .arg("_watchdog-run")
        .arg(&rig.dir)
        .args(["--interval", "1", "--stale-secs", "999999"])
        .args(["--tg-supervise-secs", "0"])
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("HOME", &rig.scratch)
        .env("AE_HOME", &rig.scratch)
        .env("CONFIG_FILE", rig.scratch.join("config"))
        .stdout(out)
        .stderr(err)
        .spawn()
        .expect("the watchdog starts");

    let sentinel = ae::brief_retry::path(&rig.dir, "main");
    let aside = ae::brief_retry::damaged_path(&rig.dir, "main");
    let mut sweeps = 0;
    while sweeps < 3 {
        let _ = std::fs::remove_file(&aside);
        std::fs::write(&sentinel, "not a record\n").expect("the sweep witness");
        if !held_within(SWEEP_BUDGET, || aside.exists()) {
            break;
        }
        sweeps += 1;
    }
    let held = held_within(SWEEP_BUDGET, done);
    let _ = daemon.kill();
    assert_eq!(sweeps, 3, "the watchdog stopped sweeping its records");
    let log = std::fs::read_to_string(calls).unwrap_or_default();
    assert!(held, "the watchdog never got there; it called: {log:?}");
    log
}

/// The report of a spawn whose order may already be in the pane: it keeps the
/// whole `order`, names the seat to look at, and offers no way to hand it over
/// again, neither by a send nor by a second spawn.
fn assert_says_look_only(rig: &Rig, run: &Run, order: &str) {
    let (code, stdout, stderr) = run;
    assert_eq!(*code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains("SPAWN INCOMPLETE"), "{stderr}");
    assert!(
        stderr.contains("will NOT be retried automatically"),
        "{stderr}"
    );
    assert!(!stderr.contains("will retry it itself"), "{stderr}");
    let dir = rig.dir.display();
    assert!(
        stderr.contains(&format!("{dir}/peek {SEAT}")),
        "what to look at: {stderr}"
    );
    assert!(!stderr.contains(&format!("{dir}/send {SEAT}")), "{stderr}");
    assert!(!stderr.contains("send to the existing agent"), "{stderr}");
    // "do not re-send" is true advice; only the advice to do it is refused.
    let advice = stderr
        .to_lowercase()
        .replace("not re-send", "")
        .replace("not re-spawn", "")
        .replace("not respawn", "")
        .replace("not spawn again", "");
    for second in ["re-send", "re-spawn", "respawn", "spawn again"] {
        assert!(
            !advice.contains(second),
            "no line may advise {second:?}, the work could run twice: {stderr}"
        );
    }
    let kept = rig.dir.join(format!("undelivered.{SEAT}.txt"));
    let body = std::fs::read_to_string(kept).expect("the kept body");
    // The whole order, then at most the reply footer the spawn appends.
    assert!(body.starts_with(order), "the kept body lost text: {body}");
    assert!(stderr.contains("the brief is preserved at"), "{stderr}");
}

/// Nothing hands the order over later: no record, and a watchdog that sweeps
/// an empty, composed box calls no retry.
fn assert_never_handed_over_again(rig: &Rig, armed: bool, calls: &str) {
    assert!(!armed, "spawn armed a retry record");
    assert!(!retry_record(rig).exists(), "a retry record appeared later");
    assert!(
        !calls.contains(ae::brief_retry::RETRY_ACTION),
        "the watchdog tried a retry: {calls}"
    );
    assert!(
        !rig.events().contains("\"action\":\"brief-delivered\""),
        "{}",
        rig.events()
    );
}

/// A refusal before the first key: nothing reached the pane and ae will try
/// again itself.
fn assert_retry_armed(rig: &Rig, run: &Run) {
    let (code, stdout, stderr) = run;
    assert_eq!(*code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains("SPAWN INCOMPLETE"), "{stderr}");
    assert!(
        stderr.contains("ae has RECORDED this brief and will retry it itself"),
        "{stderr}"
    );
    assert!(
        !stderr.contains("will NOT be retried automatically"),
        "{stderr}"
    );
    let saved = std::fs::read_to_string(retry_record(rig)).expect("the armed retry record");
    assert!(
        saved.contains(ORDER) && saved.contains("phase=armed"),
        "{saved}"
    );
}

/// The fault of #360: the box took the paste and the Enter was lost. A retry
/// would paste the same order into the living seat once the box is empty.
#[test]
fn a_swallowed_enter_gets_one_paste_no_retry_and_no_second_delivery() {
    let Some(seat) = Counted::new("onceenter", Some("swallow")) else {
        return;
    };
    let run = seat.hand_order(ORDER);
    let armed = retry_record(&seat.rig).exists();
    assert_eq!(seat.order_pastes(), 1, "one paste at spawn: {}", run.2);
    assert!(run.2.contains("submit UNCONFIRMED to pane"), "{}", run.2);
    seat.let_go();
    let calls = watch_sweeps(&seat.rig, || true);

    assert_eq!(seat.order_pastes(), 1, "the order came twice: {calls}");
    assert_never_handed_over_again(&seat.rig, armed, &calls);
    assert_says_look_only(&seat.rig, &run, ORDER);
    assert!(
        !run.2.contains("NOT proven live or dead"),
        "the box took the paste, so that text is not true: {}",
        run.2
    );
}

/// The same for a long order, pasted as a pointer whose on-screen proof fails:
/// the pointer is in the pane, only its Enter was never sent.
#[test]
fn an_unproven_long_order_pointer_is_pasted_once_and_never_retried() {
    let Some(seat) = Counted::new("oncenotice", Some("hide")) else {
        return;
    };
    let order = format!("{ORDER} {}the last words", "x ".repeat(4_600));
    let run = seat.hand_order(&order);
    let armed = retry_record(&seat.rig).exists();
    assert_eq!(seat.order_pastes(), 1, "one paste at spawn: {}", run.2);
    assert!(run.2.contains("notice UNCONFIRMED"), "{}", run.2);
    seat.let_go();
    let calls = watch_sweeps(&seat.rig, || true);

    assert_eq!(seat.order_pastes(), 1, "the order came twice: {calls}");
    assert_never_handed_over_again(&seat.rig, armed, &calls);
    assert_says_look_only(&seat.rig, &run, &order);
    assert!(!run.2.contains("NOT proven live or dead"), "{}", run.2);
}

/// A failed paste call proves nothing about what reached the pane, so the
/// spawn boundary never retries it.
#[test]
fn a_failed_paste_call_is_never_retried() {
    let Some(seat) = Counted::new("oncepaste", None) else {
        return;
    };
    let inherited = std::env::var_os("PATH").expect("a PATH");
    let real = std::env::split_paths(&inherited)
        .map(|dir| dir.join("tmux"))
        .find(|path| path.is_file())
        .expect("the real tmux");
    let bin = seat.rig.scratch.join("refusing");
    std::fs::create_dir_all(&bin).expect("the shim directory");
    let shim = bin.join("tmux");
    let script = REFUSING_TMUX
        .replace("__TMUX__", &real.display().to_string())
        .replace(
            "__MESSAGES__",
            &seat.rig.dir.join("messages").display().to_string(),
        );
    std::fs::write(&shim, script).expect("the refusing tmux");
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))
        .expect("an executable shim");
    crate::warm::script(&shim);
    let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&inherited)))
        .expect("the shim PATH")
        .into_string()
        .expect("a text PATH");

    let run = seat.rig.run_with_env(
        ae::cli::SPAWN,
        &[SEAT, "--using", "fake", "--", ORDER],
        &[("PATH", path.as_str())],
    );
    let armed = retry_record(&seat.rig).exists();
    assert!(run.2.contains("paste FAILED into pane"), "{}", run.2);
    let calls = watch_sweeps(&seat.rig, || true);

    assert_eq!(seat.order_pastes(), 0, "ae pasted by itself: {calls}");
    assert_never_handed_over_again(&seat.rig, armed, &calls);
    assert_says_look_only(&seat.rig, &run, ORDER);
}

/// The target lock cannot be taken, so no key is sent. The retry stays, and
/// the same watchdog rig delivers it once: the control for the arms above.
#[test]
fn an_unobtainable_lock_keeps_its_retry_and_the_watchdog_delivers_it_once() {
    let Some(seat) = Counted::new("oncelock", None) else {
        return;
    };
    let locks = seat.rig.dir.parent().expect("a state root").join(".locks");
    let blockers: Vec<PathBuf> = (0..16)
        .map(|pane| locks.join(format!("send-lock-_{pane}")))
        .collect();
    for blocker in &blockers {
        std::fs::create_dir_all(blocker).expect("a directory in the lock's place");
    }
    let run = seat.hand_order(ORDER);
    assert!(
        run.2.contains("another delivery held the target lock"),
        "{}",
        run.2
    );
    assert_retry_armed(&seat.rig, &run);
    // chipmark K4: the lock line may not advise what the retry will do.
    let advice = run
        .2
        .to_lowercase()
        .replace("not re-send", "")
        .replace("not send again", "")
        .replace("not send it again", "");
    for resend in ["re-send", "resend", "send again", "send it again"] {
        assert!(
            !advice.contains(resend),
            "ae repeats it by itself, no {resend:?}: {}",
            run.2
        );
    }
    assert_eq!(seat.order_pastes(), 0, "nothing was pasted");

    for blocker in &blockers {
        std::fs::remove_dir(blocker).expect("the lock is free again");
    }
    let calls = watch_sweeps(&seat.rig, || !retry_record(&seat.rig).exists());

    assert_eq!(seat.order_pastes(), 1, "delivered once: {calls}");
    assert!(seat.rig.submitted().contains(ORDER), "{calls}");
    assert!(calls.contains(ae::brief_retry::RETRY_ACTION), "{calls}");
}

#[test]
fn a_body_that_cannot_be_stored_keeps_its_retry() {
    let Some(seat) = Counted::new("oncestore", None) else {
        return;
    };
    std::fs::write(seat.rig.dir.join("messages"), "not a directory").expect("the blocker");
    let run = seat.hand_order(ORDER);
    assert!(run.2.contains("message body storage failed"), "{}", run.2);
    assert_retry_armed(&seat.rig, &run);
    assert_eq!(seat.order_pastes(), 0, "nothing was pasted");
}

/// A trust block drawn between the readiness proof and the first key.
#[test]
fn a_human_prompt_found_before_the_first_key_keeps_its_retry() {
    let Some(seat) = Counted::new("oncetrust", None) else {
        return;
    };
    let mut locks = seat.rig.hold_delivery_locks();
    let run = std::thread::scope(|scope| {
        let spawned = scope.spawn(|| seat.hand_order(ORDER));
        seat.rig.wait_for_stored_brief(SLOT);
        let staged = seat.rig.scratch.join("screen.new");
        std::fs::write(&staged, TRUST_BLOCK).expect("the trust block");
        std::fs::rename(&staged, &seat.screen).expect("the fake sees it whole");
        wait_for_path(&seat.rig.scratch.join("screen.shown"), "the trust block");
        locks.clear();
        spawned.join().expect("the spawn thread")
    });
    assert!(
        run.2.contains("REFUSED — target needs a human"),
        "{}",
        run.2
    );
    assert_retry_armed(&seat.rig, &run);
    assert_eq!(seat.order_pastes(), 0, "nothing was pasted");
}

/// The under-lock composed check of an unmodelled box, with a named dialog and
/// with none.
#[test]
fn a_box_lost_under_the_lock_keeps_its_retry() {
    for (tag, dialog) in [
        ("oncedialog", Some(OPENCODE_HIGHLIGHTS_SESSION)),
        ("onceboot", None),
    ] {
        if !tmux_present(&OwnedScratch::root("sp", tag)) {
            return;
        }
        let rig = opencode_startup_rig(tag);
        let control = rig.enable_opencode_profile();
        std::fs::write(&control.start_frame, OPENCODE_IDLE_SESSION).expect("ready frame");
        if let Some(frame) = dialog {
            std::fs::write(&control.next_frame, frame).expect("dialog frame");
        }
        let mut locks = rig.hold_delivery_locks();
        let run = std::thread::scope(|scope| {
            let spawning = scope.spawn(|| spawn_opencode(&rig, SEAT));
            rig.wait_for_stored_brief(SLOT);
            switch_opencode_screen(&control);
            let drawn = if dialog.is_some() {
                "ok enter"
            } else {
                "opencode is starting"
            };
            assert_opencode_screen(&rig, SEAT, drawn);
            locks.clear();
            spawning.join().expect("the spawn process")
        });
        assert_eq!(run.0, Some(1), "stdout: {}\nstderr: {}", run.1, run.2);
        assert!(run.2.contains("NOTHING was pasted"), "{}", run.2);
        assert_eq!(
            run.2.contains(HIGHLIGHTS_TITLE),
            dialog.is_some(),
            "{}",
            run.2
        );
        assert!(
            run.2
                .contains("ae has RECORDED this brief and will retry it itself"),
            "{}",
            run.2
        );
        assert!(retry_record(&rig).exists(), "{}", run.2);
        assert!(opencode_input(&control).is_empty(), "nothing was pasted");
    }
}
