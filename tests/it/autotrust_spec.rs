//! Frozen acceptance: lead T1-T7/T3prime and plan d4133501. Real private tmux,
//! real delivery/journal/config owners; only the external vendor UI is fake.
#![allow(
    clippy::disallowed_methods,
    reason = "acceptance fixtures own private filesystem, environment and tmux state"
)]

use std::cell::RefCell;
use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::parity::{
    Invocation,
    capture::{ExitOutcome, raw},
};
use super::watchdog_step::Stepper;
use ae::events::Event;

const UUID: &str = "0199c0de-aaaa-4890-abcd-ef0123456789";
const CLAUDE: &str = include_str!("../fixtures/claude-trust/claude-trust-modal-200x50.txt");
const AGY: &str = include_str!("../fixtures/agy-composer/agy-trust-modal-frame.txt");
const CLAUDE_IDLE: &str = include_str!("../fixtures/harness-state/claude-idle-167x40.txt");
const AGY_IDLE: &str = include_str!("../fixtures/agy-composer/agy-composed-frame.txt");

#[test]
fn trustmiss_watchdog_answers_only_the_recorded_folder_and_names_off_or_foreign() {
    let narrow = include_str!("../fixtures/claude-trust/claude-trust-modal-39x23.txt");
    for case in ["on", "off", "foreign"] {
        let mut rig = Rig::new(&format!("tm-{case}"), "claude", "normal");
        // A short, real directory keeps the measured folder on ONE row even
        // when the runner's own scratch base has a longer path.
        rig.replace_meta("work_dir.main", "/tmp");
        if case == "off" {
            write(
                rig.root.join("config"),
                "[workspace]\nauto_trust = off\nquota = off\nauto_upgrade = off\ntheme = off\n",
            );
        } else if case == "foreign" {
            rig.replace_meta("work_dir.main", &rig.root.display().to_string());
        }
        let frame = narrow.replace("/tmp/claude-trust-probe", "/tmp");
        write(rig.root.join("frame"), &frame);
        rig.repaint(&frame);
        rig.start_stepped();
        rig.result();
        if case == "on" {
            assert_eq!(
                rig.count("auto-trust"),
                1,
                "measured narrow modal is answered"
            );
            assert_eq!(rig.wire(), b"\x1b[B\r", "only Down then Enter");
            assert_eq!(rig.count("auto-trust-reserved"), 1);
            assert_eq!(rig.count("human-prompt"), 0, "a landed answer is not named");
        } else {
            assert_eq!(
                rig.count("human-prompt"),
                1,
                "{case}: name the actual question"
            );
            assert_eq!(rig.count("auto-trust"), 0, "{case}: no completion");
            assert_eq!(
                rig.count("auto-trust-reserved"),
                0,
                "{case}: no reservation"
            );
            assert!(rig.wire().is_empty(), "{case}: zero keys");
            let named = rig
                .events()
                .into_iter()
                .find(|event| event.action == "human-prompt")
                .expect("named question");
            assert!(
                named
                    .summary
                    .unwrap_or_default()
                    .contains("Quick safety check:")
            );
        }
    }
}

// Claude Code 2.1.354, measured at 120x40, with No selected by default.
const TRUST2354: &str =
    include_str!("../fixtures/claude-trust/claude-trust-modal-2.1.354-120x40.txt");

fn trust2354_frame(rig: &Rig) -> String {
    let folder = fs::canonicalize(&rig.root).expect("fixture folder");
    TRUST2354.replace(
        "/private/tmp/scratch-dialog-0000/work",
        &folder.display().to_string(),
    )
}

#[test]
fn trust2354_watchdog_answers_only_with_down_then_enter_or_already_selected_yes() {
    for (tag, yes, expected) in [
        ("no", false, b"\x1b[B\r".as_slice()),
        ("yes", true, b"\r".as_slice()),
    ] {
        let mut rig = Rig::new(&format!("t354-{tag}"), "claude", "normal");
        let mut frame = trust2354_frame(&rig);
        if yes {
            frame = frame
                .replace("❯ No, exit", "  No, exit")
                .replace("  Yes, I trust this folder", "❯ Yes, I trust this folder");
        }
        write(rig.root.join("frame"), &frame);
        rig.repaint(&frame);
        rig.start_stepped();
        rig.stepper.borrow_mut().as_mut().expect("stepper").steps(2);
        assert_eq!(rig.count("auto-trust"), 1, "{tag}: one landed answer");
        rig.trusted(expected);
        assert_eq!(rig.count("auto-trust-reserved"), 1);
        assert_eq!(rig.count("human-prompt"), 0);
        // A restart of the watchdog cannot authorize this tool start twice.
        rig.stop();
        rig.repaint(&frame);
        rig.start_stepped();
        rig.stepper.borrow_mut().as_mut().expect("stepper").steps(2);
        assert_eq!(rig.count("human-prompt"), 1, "spent prompt is named");
        assert_eq!(rig.wire(), expected, "no second answer");
        assert_eq!(rig.count("auto-trust-reserved"), 1);
        assert_eq!(rig.count("auto-trust"), 1);
    }
}

#[test]
fn trust2354_watchdog_never_confirms_no_or_a_changed_post_arrow_frame() {
    for mode in ["stay-no", "second-no", "drift"] {
        let mut rig = Rig::new(
            &format!("t354-{mode}"),
            "claude",
            if mode == "second-no" { "normal" } else { mode },
        );
        let frame = trust2354_frame(&rig);
        // second-no uses the real initial frame to oppose the second read.
        write(rig.root.join("frame"), &frame);
        if mode == "second-no" {
            write(rig.root.join("wrapper"), mode);
        }
        rig.repaint(&frame);
        rig.start_stepped();
        rig.stepper.borrow_mut().as_mut().expect("stepper").steps(2);
        assert_eq!(
            rig.wire(),
            b"\x1b[B",
            "{mode}: Down only, no Enter or digit"
        );
        assert_eq!(rig.count("auto-trust-reserved"), 1, "{mode}");
        assert_eq!(rig.count("auto-trust-failed"), 1, "{mode}");
        assert_eq!(rig.count("auto-trust"), 0, "{mode}");
        if mode == "second-no" {
            let reads = text(rig.root.join("nav-captures"));
            assert!(reads.trim().parse::<usize>().is_ok_and(|n| n >= 2));
        }
    }
}

#[test]
fn trust2354_off_and_foreign_folder_are_named_and_delivery_types_nothing() {
    for case in ["off", "foreign"] {
        let mut rig = Rig::new(&format!("t354-{case}"), "claude", "normal");
        let frame = trust2354_frame(&rig);
        if case == "off" {
            write(
                rig.root.join("config"),
                "[workspace]\nauto_trust = off\nquota = off\nauto_upgrade = off\ntheme = off\nmotion = off\n",
            );
        } else {
            rig.replace_meta(
                "work_dir.main",
                &rig.root.join("other").display().to_string(),
            );
        }
        rig.repaint(&frame);
        let call = rig
            .environment()
            .env("AE_SEND_DEFER_SEC", "0")
            .arg("@s")
            .arg("send")
            .arg("lead")
            .arg("harmless trust2354 acceptance");
        let (code, out, err) = rig.invoke(call, "trust2354-send");
        assert_eq!(code, 1, "{case}: {out}\n{err}");
        assert!(err.contains("Trust this folder?"), "named refusal: {err}");
        assert!(
            rig.wire().is_empty(),
            "delivery types nothing, including Enter"
        );
        assert_eq!(rig.count("send"), 0, "no submitted delivery");
        rig.start_stepped();
        rig.stepper.borrow_mut().as_mut().expect("stepper").steps(2);
        assert_eq!(rig.count("human-prompt"), 1, "{case}: prompt named");
        assert_eq!(rig.count("auto-trust-reserved"), 0, "{case}");
        assert_eq!(rig.count("auto-trust"), 0, "{case}");
        assert!(rig.wire().is_empty(), "{case}: no keys");
    }
}

// A copied native perl executable named claude/agy supplies an OS-proven tool
// process, unlike a shebang whose comm is perl. No vendor store is opened.
const VENDOR: &str = r#"use strict;
use warnings;
use utf8;
use Encode qw(encode_utf8 decode_utf8);
my $root = shift @ARGV;
system('stty raw -echo') == 0 or die 'stty';
binmode STDIN; binmode STDOUT; $| = 1;
sub get { my ($p) = @_; open(my $f, '<:raw', $p) or return ''; local $/; return <$f> // ''; }
sub put { my ($p,$s) = @_; open(my $f, '>:raw', $p) or die $p; print $f $s; close $f; }
sub logline { my ($p,$s) = @_; open(my $f, '>>:raw', $p) or die $p; print $f $s; close $f; }
# A claude the kernel will not let others look into: PR_SET_DUMPABLE off
# (x86_64 Linux's prctl).
if (-e "$root/undumpable") { syscall(157, 4, 0, 0, 0, 0) == 0 or die "prctl: $!"; }
# A claude whose argv names a shell: where the kernel hides claude, tmux
# names the pane's shell, and this gives the same read where it does not.
$0 = get("$root/argv0") if -e "$root/argv0";
my $initial = decode_utf8(get("$root/frame"));
my $frame = $initial;
my $mode = get("$root/mode");
my $tool = get("$root/tool");
my $dir = get("$root/session-dir");
my $trusted = 0;
my $buffer = '';
my $pasting = 0;
sub draw {
    my $s = $frame; $s =~ s/\r?\n/\r\n/g;
    print "\e[H\e[2J", encode_utf8($s);
}
sub composer {
    $frame = decode_utf8(get("$root/idle"));
    $trusted = 1; draw();
}
print "\e[?2004h"; draw(); put("$root/ready.tmp", "$$");
rename("$root/ready.tmp", "$root/ready") or die 'publish ready';
while (1) {
    if (-e "$root/repaint") {
        $frame = decode_utf8(get("$root/repaint")); unlink "$root/repaint";
        $trusted = 0; draw(); put("$root/repainted", 'yes');
    }
    my $bits = ''; vec($bits, fileno(STDIN), 1) = 1;
    if (select($bits, undef, undef, 0.01) > 0) {
        my $bytes; last unless sysread(STDIN, $bytes, 4096);
        put("$root/pre-key", get("$dir/events.jsonl")) unless -e "$root/pre-key";
        logline("$root/wire", $bytes);
        $buffer .= $bytes;
        my $submitted = '';
        while (length $buffer) {
            if ($buffer =~ s/^\e\[200~//) { $pasting = 1; next; }
            if ($buffer =~ s/^\e\[201~//) { $pasting = 0; next; }
            if (!$trusted && $tool eq 'codex' && $buffer =~ s/^\e$//) {
                logline("$root/actions", "Escape\n");
                composer() if $mode ne 'remain';
                next;
            }
            if ($buffer =~ /^\e(?:\[|O)?$/) { last; }
            if (!$trusted && $buffer =~ s/^\e(?:\[|O)([AB])//) {
                my $key = $1 eq 'B' ? 'Down' : 'Up';
                logline("$root/actions", "$key\n");
                if ($mode eq 'gone') { composer(); next; }
                if ($mode ne 'stay-no' && (($tool eq 'claude' && $key eq 'Down') || ($tool eq 'agy' && $key eq 'Up'))) {
                    $frame =~ s/❯ No, exit/  No, exit/g;
                    $frame =~ s/  Yes, I trust this (folder|repository)/❯ Yes, I trust this $1/g if $tool eq 'claude';
                    $frame =~ s/> No, exit/  No, exit/g;
                    $frame =~ s/  Yes, I trust this folder/> Yes, I trust this folder/g if $tool eq 'agy';
                    $frame =~ s/No, exit/No, keep running/g if $mode eq 'drift';
                    if ($mode eq 'change-dir' || $mode eq 'change-start') {
                        my $meta = get("$dir/meta");
                        $meta =~ s/^work_dir.main=.*$/work_dir.main=$root\/other/m if $mode eq 'change-dir';
                        $meta =~ s/^launch_id.main=.*$/launch_id.main=changed-start/m if $mode eq 'change-start';
                        put("$dir/meta", $meta);
                    }
                    $frame = decode_utf8(get("$root/after-down")) if -e "$root/after-down";
                    if (-e "$root/moved-by-down") {
                        my ($from, $to) = split /\n/, get("$root/moved-by-down");
                        rename($from, $to) or die "move: $!";
                    }
                }
                draw(); next;
            }
            if ($buffer =~ s/^([\r\n])// && !$pasting) {
                logline("$root/actions", "Enter\n");
                composer() if $mode ne 'remain';
                next;
            }
            my $byte = substr($buffer, 0, 1, '');
            $submitted .= $byte if $trusted && $pasting;
        }
        logline("$root/submitted", $submitted) if length $submitted;
    }
    if (-e "$root/drain") { unlink "$root/drain"; put("$root/drained", 'yes'); }
}
"#;

// Refuses one external key, or changes the UI before the SECOND post-nav
// capture. All other tmux operations use the real server unchanged.
const TMUX: &str = r#"#!/usr/bin/perl
use strict; use warnings;
use Fcntl qw(:flock);
use Time::HiRes qw(time);
my $root = '__ROOT__'; my $real = '__TMUX__';
sub get { open(my $f, '<', $_[0]) or return ''; local $/; return <$f> // ''; }
sub put { open(my $f, '>', $_[0]) or die; print $f $_[1]; close $f; }
my $mode = get("$root/wrapper");
my $owned = grep { $_ eq "$root/sock" } @ARGV;
if ($owned && $mode eq 'panel-input' && (grep { $_ eq 'list-clients' } @ARGV) && get('__DIR__/events.jsonl') =~ /auto-dismiss-reserved/) {
    print '/dev/unreach-fixture | s | ', get("$root/pane"), ' | ', int(time()), "\n";
    put("$root/input-checked", 'yes'); exit 0;
}
if ($owned && grep { $_ eq 'send-keys' } @ARGV) {
    open(my $log, '>>', "$root/attempts") or die; print $log "$ARGV[-1]\n"; close $log;
    if (($mode eq 'refuse-enter' && $ARGV[-1] eq 'Enter') || ($mode eq 'refuse-nav' && $ARGV[-1] eq 'Down') || ($mode eq 'panel-refuse' && $ARGV[-1] eq 'Escape')) {
        put("$root/refused", $ARGV[-1]); put("$root/pre-refusal", get("__DIR__/events.jsonl"));
        exit 1;
    }
}
if ($owned && $mode eq 'reserve-fail' && grep { $_ eq 'capture-pane' } @ARGV) {
    my $count = 1 + (get("$root/initial-captures") || 0); put("$root/initial-captures", $count);
    if ($count == 1) { mkdir '__DIR__/events.jsonl.lock' or die 'lock fixture'; put("$root/armed", 'yes'); }
}
if ($owned && $mode eq 'second-no' && grep { $_ eq 'capture-pane' } @ARGV) {
    if (get("$root/actions") =~ /Down/) {
        my $count = 1 + (get("$root/nav-captures") || 0); put("$root/nav-captures", $count);
        paint("$root/frame") if $count == 2;
    }
}
sub locked {
    open(my $f, '<', get("$root/guard-lock")) or return 0;
    return !flock($f, LOCK_SH | LOCK_NB);
}
# The fake takes the frame as soon as it sees the file, so it gets it whole, by
# a rename. Its report then says that it printed, not that tmux read the bytes.
sub paint {
    unlink "$root/repainted"; put("$root/repaint.$$", get($_[0]));
    rename "$root/repaint.$$", "$root/repaint" or die 'frame fixture';
    for (1..3000) { last if -e "$root/repainted"; select undef,undef,undef,0.01; }
    die 'redraw failed' unless -e "$root/repainted";
}
# Wait for tmux's own grid to hold a whole modal that names the foreign folder
# ($_[0] = 1) or the seat's own ($_[0] = 0).
sub shown {
    for (1..3000) {
        open(my $grid, '-|', $real, '-S', "$root/sock", 'capture-pane', '-p', '-t', get("$root/pane")) or die 'grid';
        my @rows = <$grid>; close $grid;
        my $foreign = grep { m{/other\s*$} } @rows;
        return if (grep { /Enter to confirm/ } @rows) && ($foreign ? 1 : 0) == $_[0];
        select undef,undef,undef,0.01;
    }
    die 'tmux never showed the frame';
}
if ($owned && get("$root/tool") eq 'codex' && locked()) {
    if (grep { $_ eq 'capture-pane' } @ARGV) {
        open(my $log, '>>', "$root/locked-captures") or die;
        print $log time(), "\n"; close $log;
        if ($mode eq 'panel-moves') {
            my $count = 1 + (get("$root/panel-captures") || 0); put("$root/panel-captures", $count);
            paint($count % 2 ? "$root/frame" : "$root/alternate-frame");
        }
    }
    if ($ARGV[-1] eq '#{@ae_slot} | #{session_name} | #{@ae_agent} | #{@ae_session_uuid} | #{socket_path}') {
        open(my $log, '>>', "$root/locked-proofs") or die; print $log "proof\n"; close $log;
        if ($mode eq 'panel-proof') {
            my $meta = get('__DIR__/meta');
            $meta =~ s/^launch_id.main=.*$/launch_id.main=changed-start/m;
            put('__DIR__/meta', $meta);
        }
    }
}
if ($owned && $mode eq 'decline' && locked()) {
    # Each frame must be in the grid before the answerer's next read: a first
    # read of the old one ends the attempt, and no later attempt then puts the
    # seat's own folder back, which only the proof below does.
    if (grep { $_ eq 'capture-pane' } @ARGV) { paint("$root/declined-frame"); shown(1); }
    if ($ARGV[-1] eq '#{@ae_slot} | #{session_name} | #{@ae_agent} | #{@ae_session_uuid} | #{socket_path}') {
        paint("$root/frame"); shown(0);
        open(my $log, '>>', "$root/decline-proofs") or die; print $log "proof\n"; close $log;
    }
}
if ($owned && (grep { $_ eq 'display-message' } @ARGV) && $ARGV[-1] eq '#{pane_current_path}') {
    if ($mode eq 'cwd-unknown') { print "\n"; exit 0; }
    if ($mode eq 'cwd-moves' && get("$root/actions") =~ /Down/) { print "$root/other\n"; exit 0; }
}
if ($owned && ($mode eq 'count-captures' || $mode eq 'stall') && grep { $_ eq 'capture-pane' } @ARGV) {
    open(my $log, '>>', "$root/captures") or die; print $log "capture\n"; close $log;
}
# A machine that stands still: the launch's first read of the pane alone takes
# longer than the 15 s it once watched for. The question is drawn just before
# the seventh read, handed to the fake whole, by a rename.
if ($owned && $mode eq 'stall' && grep { $_ eq 'capture-pane' } @ARGV) {
    my $count = () = get("$root/captures") =~ /^capture$/mg;
    my $wait = sub { for (1..600) { last if -e $_[0]; select undef,undef,undef,0.1; } };
    if ($count == 1) {
        select undef,undef,undef,0.1 for 1..160;
        $wait->("$root/question");
    }
    if ($count == 7) {
        rename "$root/question", "$root/repaint" or die 'question fixture';
        $wait->("$root/repainted");
    }
}
if ($owned && (grep { $_ eq 'display-message' } @ARGV) && $ARGV[-1] =~ /^\[ae watchdog\] /) {
    open(my $log, '>>', "$root/notifications") or die; print $log "$ARGV[-1]\n"; close $log;
}
# A cycle publishes in ONE batched tmux process, or op by op after a refused batch: count a successful process once when it carries the @ae_agents write.
if ($owned && (grep { $_ eq 'set-option' } @ARGV) && (grep { $_ eq '@ae_agents' } @ARGV)) {
    system {$real} $real, @ARGV;
    exit 1 if $? != 0;
    open(my $log, '>>', "$root/published-cycles") or die;
    print $log "published\n"; close $log;
    exit 0;
}
exec {$real} $real, @ARGV; die 'tmux exec';
"#;

fn text(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path).unwrap_or_default()
}
fn write(path: impl AsRef<Path>, body: impl AsRef<[u8]>) {
    assert!(fs::write(path, body).is_ok(), "setup: fixture write");
}
/// Hand `frame` to the fake that reads `dir`, whole, by a rename: it takes the
/// file as soon as it sees one, and a half written one is a blank pane that
/// nothing draws again.
fn hand_frame(dir: &Path, frame: impl AsRef<[u8]>) {
    let next = dir.join("repaint.next");
    write(&next, frame);
    assert!(
        fs::rename(next, dir.join("repaint")).is_ok(),
        "setup: the frame"
    );
}
/// The bound of every wait on evidence: a witness standing where a fixed sleep
/// stood and an ordinary wait alike. A passing run spends none of it, and a
/// slow machine must not be a new way to fail (#234).
const WITNESS_WAIT: Duration = Duration::from_mins(1);
/// The bound of a wait on a whole launch, whose length is its tmux calls times
/// the host's tmux latency: a safety against a hang, never the measure of
/// "bounded", which a test states as a count (#234).
const LAUNCH_HANG: Duration = Duration::from_mins(10);

fn wait_for(what: &str, ready: impl Fn() -> bool) {
    wait_within(what, WITNESS_WAIT, ready);
}

fn wait_within(what: &str, within: Duration, ready: impl Fn() -> bool) {
    let end = Instant::now() + within;
    while Instant::now() < end {
        if ready() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for {what}");
}

fn wait_for_submitted(path: &Path, sentinel: &str) -> String {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let submitted = text(path);
        if submitted.contains(sentinel) || Instant::now() >= end {
            return submitted;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Install the [`TMUX`] wrapper as `<root>/bin/tmux` in front of `real_tmux`,
/// for a launch whose `PATH` starts with `<root>/bin`. Its mode is the text of
/// `<root>/wrapper`, read on every call.
fn install_tmux_wrapper(root: &Path, session_dir: &Path, real_tmux: &str) {
    let wrapper = TMUX
        .replace("__ROOT__", &root.display().to_string())
        .replace("__TMUX__", real_tmux)
        .replace("__DIR__", &session_dir.display().to_string());
    write(root.join("bin/tmux"), wrapper);
    assert!(fs::set_permissions(root.join("bin/tmux"), fs::Permissions::from_mode(0o755)).is_ok());
    crate::warm::script(&root.join("bin/tmux"));
}

/// The pane reads the wrapper counted in mode `count-captures`. A bound on
/// polls is a bound on work: tmux latency stretches the time every poll takes
/// and leaves the number of polls as it was (#234).
fn pane_reads(root: &Path) -> usize {
    text(root.join("captures")).lines().count()
}

struct Rig {
    root: PathBuf,
    dir: PathBuf,
    pane: String,
    tool: String,
    daemon: Option<JoinHandle<()>>,
    /// The step driver of a watchdog started by [`Rig::start_stepped`].
    stepper: RefCell<Option<Stepper>>,
}

impl Rig {
    #[allow(
        clippy::too_many_lines,
        reason = "one fixture setup keeps private server, native fake and ownership proof together"
    )]
    fn new(tag: &str, tool: &str, mode: &str) -> Self {
        let root = super::cli::OwnedScratch::root("at", tag).keep();
        let dir = root.join("sessions/s");
        for p in [
            &dir,
            &root.join("bin"),
            &root.join("tmp"),
            &root.join("other"),
        ] {
            assert!(fs::create_dir_all(p).is_ok(), "setup: directories");
        }
        assert!(
            fs::copy("/usr/bin/perl", root.join("bin").join(tool)).is_ok(),
            "setup: native fake vendor"
        );
        crate::warm::perl(&root.join("bin").join(tool));
        write(root.join("vendor.pl"), VENDOR);
        let folder = fs::canonicalize(&root).unwrap_or_else(|why| panic!("fixture folder: {why}"));
        let frame = if tool == "codex" {
            include_str!("../fixtures/codex-warning/startup-200.txt").to_owned()
        } else if tool == "agy" {
            AGY.replace("/tmp/agy-trust-probe", &folder.display().to_string())
        } else {
            CLAUDE.replace("/tmp/claude-trust-probe", &folder.display().to_string())
        };
        write(root.join("frame"), &frame);
        write(
            root.join("idle"),
            if tool == "codex" {
                include_str!("../fixtures/codex-composer/codex-idle-0.156.1-200x40.esc")
            } else if tool == "agy" {
                AGY_IDLE
            } else {
                CLAUDE_IDLE
            },
        );
        write(root.join("mode"), mode);
        write(root.join("tool"), tool);
        write(root.join("session-dir"), dir.display().to_string());
        write(root.join("wire"), "");
        write(root.join("actions"), "");
        write(
            root.join("config"),
            "[workspace]\nauto_trust = on\nquota = off\nauto_upgrade = off\ntheme = off\nmotion = off\n",
        );
        let mut rig = Self {
            root,
            dir,
            pane: String::new(),
            tool: tool.to_owned(),
            daemon: None,
            stepper: RefCell::new(None),
        };
        let real_tmux = rig
            .invoke(Invocation::new("which").arg("tmux"), "which")
            .1
            .trim()
            .to_owned();
        assert!(Path::new(&real_tmux).is_absolute(), "setup: real tmux path");
        install_tmux_wrapper(&rig.root, &rig.dir, &real_tmux);
        let command = format!(
            "exec {}/bin/{tool} {}/vendor.pl {}",
            rig.root.display(),
            rig.root.display(),
            rig.root.display()
        );
        rig.tmux(&[
            "-f",
            "/dev/null",
            "new-session",
            "-d",
            "-x",
            "200",
            "-y",
            "50",
            "-s",
            "s",
            &command,
        ]);
        rig.tmux(&["list-panes", "-t", "s", "-F", "#{pane_id}"])
            .trim()
            .clone_into(&mut rig.pane);
        assert!(rig.pane.starts_with('%'), "setup: pane id");
        write(rig.root.join("pane"), &rig.pane);
        rig.tmux(&["set-option", "-p", "-t", &rig.pane, "@ae_slot", "main"]);
        rig.tmux(&["set-option", "-p", "-t", &rig.pane, "@ae_agent", "lead"]);
        rig.tmux(&["set-option", "-t", "s", "@ae_session_uuid", UUID]);
        rig.tmux(&["set-environment", "-t", "s", "AE_SESSION", "s"]);
        write(
            rig.dir.join("meta"),
            format!(
                "schema=2\nsession=s\nsession_id={UUID}\nmode=local\nlayout=vertical\ntmux_server_kind=socket\ntmux_server={}/sock\nseat.main=lead\nprofile.main=fake\nagent_bin.main={tool}\nlaunch_id.main=start-one\nwork_dir={}\nwork_dir.main={}\nconfig={}\nquota_aware=off\nidle_nudge_secs=0\n",
                rig.root.display(),
                folder.display(),
                folder.display(),
                rig.root.join("config").display()
            ),
        );
        rig.replace_meta("origin", &folder.display().to_string());
        rig.replace_meta("main_pane", &rig.pane);
        write(
            rig.dir.join("events.jsonl"),
            "{\"ts\":\"2026-10-11T00:00:00Z\",\"actor\":\"ae:launch\",\"action\":\"launch\"}\n",
        );
        for helper in ["send", "_run"] {
            assert!(symlink(env!("CARGO_BIN_EXE_ae"), rig.dir.join(helper)).is_ok());
        }
        wait_for("fake vendor ready", || rig.root.join("ready").is_file());
        let pid: u32 = text(rig.root.join("ready"))
            .parse()
            .unwrap_or_else(|why| panic!("fake pid: {why}"));
        let table = ae::procs::snapshot().unwrap_or_else(|| panic!("setup: process table"));
        assert!(
            table.iter().any(|p| p.pid == pid
                && Path::new(&p.comm)
                    .file_name()
                    .is_some_and(|name| name == tool)),
            "setup: OS proves the actual tool name"
        );
        let capture = rig.tmux(&["capture-pane", "-p", "-t", &rig.pane]);
        assert!(
            ae::watchdog::human_prompt_class(&capture, tool).is_some(),
            "setup: measured human modal"
        );
        rig
    }

    fn invoke(&self, command: Invocation, tag: &str) -> (i32, String, String) {
        let out = self.root.join(format!("{tag}.out"));
        let err = self.root.join(format!("{tag}.err"));
        let status = raw::run(&command, &self.root, &out, &err)
            .unwrap_or_else(|why| panic!("setup: external invocation: {why}"));
        drop(command);
        let ExitOutcome::Code(code) = status.outcome() else {
            panic!("setup: child signalled");
        };
        (code, text(out), text(err))
    }
    fn tmux(&self, args: &[&str]) -> String {
        let mut call = Invocation::new("tmux")
            .arg("-S")
            .arg(self.root.join("sock"));
        for arg in args {
            call = call.arg(arg);
        }
        let (code, out, err) = self.invoke(call, "tmux");
        assert_eq!(code, 0, "setup: private tmux {args:?}: {err}");
        out
    }
    fn environment(&self) -> Invocation {
        let inherited_path =
            std::env::var("PATH").unwrap_or_else(|why| panic!("setup: PATH: {why}"));
        Invocation::new(env!("CARGO_BIN_EXE_ae"))
            .env_cleared()
            .env(
                "PATH",
                format!("{}/bin:{inherited_path}", self.root.display()),
            )
            .env("HOME", &self.root)
            .env("AE_HOME", &self.root)
            .env("CONFIG_FILE", self.root.join("config"))
            .env("TMUX_TMPDIR", self.root.join("tmp"))
            .env("AE_NO_AUTOSTART", "1")
            .env("TERM", "xterm-256color")
            .env("LC_ALL", "en_US.UTF-8")
            .env("TMUX", format!("{},0,0", self.root.join("sock").display()))
            .env("TMUX_PANE", &self.pane)
    }
    fn command(&self, verb: &str) -> Invocation {
        let inherited_path =
            std::env::var("PATH").unwrap_or_else(|why| panic!("setup: PATH: {why}"));
        Invocation::new(env!("CARGO_BIN_EXE_ae"))
            .env_cleared()
            .env(
                "PATH",
                format!("{}/bin:{inherited_path}", self.root.display()),
            )
            .env("HOME", &self.root)
            .env("AE_HOME", &self.root)
            .env("CONFIG_FILE", self.root.join("config"))
            .env("TMUX_TMPDIR", self.root.join("tmp"))
            .env("AE_NO_AUTOSTART", "1")
            .env("TERM", "xterm-256color")
            .env("LC_ALL", "en_US.UTF-8")
            .env("TMUX", format!("{},0,0", self.root.join("sock").display()))
            .env("TMUX_PANE", &self.pane)
            .arg(verb)
            .arg(&self.dir)
    }
    /// Start the watchdog on its real one-second interval.
    fn start(&mut self) {
        let command = self.watchdog("0");
        self.spawn(command);
    }
    /// [`Rig::start`], driven one cycle at a time: see [`Rig::spawn_stepped`].
    fn start_stepped(&mut self) {
        let command = self.watchdog("0");
        self.spawn_stepped(command);
    }
    /// The watchdog under test: one-second interval, the idle nudge after
    /// `idle_nudge_secs`, and every other cadence off.
    fn watchdog(&self, idle_nudge_secs: &str) -> Invocation {
        self.command(ae::cli::WATCHDOG_RUN)
            .arg("--interval")
            .arg("1")
            .arg("--quota-every-secs")
            .arg("0")
            .arg("--idle-nudge-secs")
            .arg(idle_nudge_secs)
            .arg("--sweep-secs")
            .arg("0")
            .arg("--tg-supervise-secs")
            .arg("0")
    }
    fn spawn(&mut self, command: Invocation) {
        assert!(self.daemon.is_none(), "setup: one watchdog");
        let root = self.root.clone();
        self.daemon = Some(std::thread::spawn(move || {
            let _ = raw::run(
                &command,
                &root,
                &root.join("watch.out"),
                &root.join("watch.err"),
            );
        }));
    }
    /// Spawn `command` with a fresh `--step-channel`. It returns once the
    /// startup cycle has completed; from then on the watchdog runs a cycle
    /// only when [`Rig::until_within`] steps it.
    fn spawn_stepped(&mut self, command: Invocation) {
        static STARTS: AtomicU64 = AtomicU64::new(0);
        let channel = format!("at-step-{}", STARTS.fetch_add(1, Ordering::Relaxed));
        self.spawn(command.arg("--step-channel").arg(&channel));
        let mut stepper = Stepper::new(&self.root.join("sock"), &channel);
        stepper.ready();
        *self.stepper.get_mut() = Some(stepper);
    }
    fn stop(&mut self) {
        if let Some(handle) = self.daemon.take() {
            let meta = self.dir.join("meta");
            let saved = fs::read(&meta).unwrap_or_else(|why| panic!("setup: saved meta: {why}"));
            fs::remove_file(&meta).unwrap_or_else(|why| panic!("setup: end watchdog: {why}"));
            // A stepped watchdog rests until its next step. Dropping the
            // stepper signals that step, and the cycle it starts finds no meta.
            drop(self.stepper.get_mut().take());
            wait_for("watchdog exit", || handle.is_finished());
            handle
                .join()
                .unwrap_or_else(|_| panic!("setup: watchdog thread"));
            write(meta, saved);
        }
    }
    fn events(&self) -> Vec<Event> {
        text(self.dir.join("events.jsonl"))
            .lines()
            .filter_map(|line| Event::parse_line(line).ok())
            .collect()
    }
    fn count(&self, action: &str) -> usize {
        self.events().iter().filter(|e| e.action == action).count()
    }
    /// [`wait_for`] on what the watchdog does.
    fn until(&self, what: &str, ready: impl Fn() -> bool) {
        self.until_within(what, WITNESS_WAIT, ready);
    }
    /// [`wait_within`] on what the watchdog does. A stepped watchdog runs no
    /// cycle on its own, so it is stepped while `ready` is false; a real one
    /// runs on its interval meanwhile.
    fn until_within(&self, what: &str, within: Duration, ready: impl Fn() -> bool) {
        match self.stepper.borrow_mut().as_mut() {
            Some(stepper) => assert!(
                stepper.step_until_within(within, ready).is_some(),
                "timed out waiting for {what}"
            ),
            None => wait_within(what, within, ready),
        }
    }
    /// The daemon publishes its roster once per cycle, after applying effects.
    /// Receipts follow successful real tmux writes; a stale roster cannot prove
    /// another cycle ran, especially after restarting the daemon.
    fn wait_five_cycles(&self) {
        let published = || {
            text(self.root.join("published-cycles"))
                .lines()
                .filter(|line| *line == "published")
                .count()
        };
        let before = published();
        self.until_within("five fresh published cycles", WITNESS_WAIT, || {
            published() >= before + 5
        });
    }
    /// A cycle that reached the human-prompt bound has ended. `@ae_agents` says
    /// `prompt` only from that cycle on, and the daemon publishes it after the
    /// cycle's effects, so every key the cycle owed has been sent.
    fn prompt_cycle_closed(&self) {
        self.until_within("a published prompt verdict", WITNESS_WAIT, || {
            self.tmux(&["show-options", "-qv", "-t", "s", ae::theme::AGENTS_OPTION])
                .contains(":prompt:")
        });
    }
    fn named(&self) {
        self.until("named human prompt", || self.count("human-prompt") > 0);
    }
    fn result(&self) {
        self.until("trust decision", || {
            self.count("auto-trust") > 0 || self.count("human-prompt") > 0
        });
    }
    fn wire(&self) -> Vec<u8> {
        let _ = fs::remove_file(self.root.join("drained"));
        write(self.root.join("drain"), "yes");
        wait_for("causal stdin drain", || self.root.join("drained").is_file());
        fs::read(self.root.join("wire")).unwrap_or_else(|why| panic!("wire receipt: {why}"))
    }
    fn repaint(&self, frame: &str) {
        let _ = fs::remove_file(self.root.join("repainted"));
        hand_frame(&self.root, frame);
        wait_for("repaint", || self.root.join("repainted").is_file());
    }
    fn replace_meta(&self, key: &str, value: &str) {
        let mut body = String::new();
        for line in text(self.dir.join("meta"))
            .lines()
            .filter(|line| !line.starts_with(&format!("{key}=")))
        {
            writeln!(body, "{line}").unwrap_or_else(|why| panic!("fixture meta: {why}"));
        }
        write(self.dir.join("meta"), format!("{body}{key}={value}\n"));
    }
    fn trusted(&self, expected: &[u8]) {
        self.result();
        assert_eq!(
            self.count("auto-trust"),
            1,
            "ON accepts measured folder once: {}",
            text(self.root.join("watch.err"))
        );
        assert_eq!(
            self.wire(),
            expected,
            "only the measured navigation/Enter bytes"
        );
        self.until("completed trust chat receipt", || {
            self.events().iter().any(|e| {
                e.action == "chat" && e.summary.as_deref().is_some_and(|s| s.contains("trusted"))
            })
        });
        let events = self.events();
        let done = events
            .iter()
            .position(|e| e.action == "auto-trust")
            .unwrap_or_else(|| panic!("trust completion"));
        let reserved = events
            .iter()
            .position(|e| e.action == "auto-trust-reserved")
            .unwrap_or_else(|| panic!("reservation"));
        assert!(
            reserved < done
                && reserved
                    < events
                        .iter()
                        .position(|e| e.action == "auto-trust-key")
                        .unwrap_or_else(|| panic!("key record")),
            "reservation precedes keys and completion"
        );
        let pre = text(self.root.join("pre-key"));
        assert!(
            pre.contains("auto-trust-reserved") && !pre.contains("\"action\":\"auto-trust\""),
            "durable reservation observable BEFORE first byte"
        );
        assert_eq!(
            events[reserved].reference, events[done].reference,
            "same episode"
        );
        let receipt = events
            .iter()
            .filter(|e| {
                e.action == "chat" && e.summary.as_deref().is_some_and(|s| s.contains("trusted"))
            })
            .collect::<Vec<_>>();
        assert_eq!(receipt.len(), 1, "one human chat receipt");
        assert!(
            receipt[0].target.as_deref().unwrap_or_default().is_empty(),
            "targetless chat"
        );
        for e in events.iter().filter(|e| {
            e.action.starts_with("auto-trust")
                || (e.action == "chat"
                    && e.summary.as_deref().is_some_and(|s| s.contains("trusted")))
        }) {
            assert_eq!(
                e.actor, "watchdog",
                "automatic provenance preserves declarations"
            );
            for state in ["done", "waiting-user", "waiting-agent", "blocked"] {
                assert!(
                    !ae::watchdog::ends_quiet(state, e, false, &[]),
                    "{state} stands"
                );
            }
        }
        let words = events[done]
            .summary
            .as_deref()
            .unwrap_or_else(|| panic!("trust summary"));
        for word in [
            self.tool.as_str(),
            "lead",
            &fs::canonicalize(&self.root)
                .unwrap_or_else(|why| panic!("folder: {why}"))
                .display()
                .to_string(),
        ] {
            assert!(words.contains(word), "tool/folder/seat audit: {words}");
        }
        assert_eq!(
            receipt[0].summary.as_deref(),
            Some(words),
            "receipt follows completed record"
        );
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = raw::run(
            &Invocation::new("tmux")
                .arg("-S")
                .arg(self.root.join("sock"))
                .arg("kill-server"),
            &self.root,
            &self.root.join("drop.out"),
            &self.root.join("drop.err"),
        );
        if let Some(handle) = self.daemon.take() {
            let _ = handle.join();
        }
        // Its release signal finds no server any more, but its scratch must
        // still be there to fail in.
        drop(self.stepper.get_mut().take());
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn measured_yes_and_no_use_only_the_arrow_then_enter_once_across_watchdog_restart() {
    for (tool, yes, keys) in [
        ("claude", false, b"\x1b[B\r".as_slice()),
        ("claude", true, b"\r".as_slice()),
        ("agy", true, b"\r".as_slice()),
        ("agy", false, b"\x1b[A\r".as_slice()),
    ] {
        let mut rig = Rig::new(&format!("once-{tool}-{yes}"), tool, "normal");
        let frame = text(rig.root.join("frame"));
        let frame = if tool == "claude" && yes {
            frame
                .replace("❯ No, exit", "  No, exit")
                .replace("  Yes, I trust this folder", "❯ Yes, I trust this folder")
        } else if tool == "agy" && !yes {
            frame
                .replace("> Yes, I trust this folder", "  Yes, I trust this folder")
                .replace("  No, exit", "> No, exit")
        } else {
            frame
        };
        write(rig.root.join("frame"), &frame);
        rig.repaint(&frame);
        rig.start();
        rig.trusted(keys);
        rig.stop();
        rig.repaint(&frame);
        rig.start();
        rig.named();
        assert_eq!(rig.wire(), keys, "spent start survives watchdog restart");
        assert_eq!(rig.count("auto-trust-reserved"), 1, "no second reservation");
        assert_eq!(rig.count("auto-trust"), 1, "no second completion");
        rig.stop();
        let old_pid = text(rig.root.join("ready"));
        fs::remove_file(rig.root.join("ready")).expect("old start receipt");
        let command = format!(
            "exec {}/bin/{tool} {}/vendor.pl {}",
            rig.root.display(),
            rig.root.display(),
            rig.root.display()
        );
        rig.tmux(&["respawn-pane", "-k", "-t", &rig.pane, &command]);
        wait_for("distinct tool start", || rig.root.join("ready").is_file());
        assert_ne!(
            text(rig.root.join("ready")),
            old_pid,
            "OS gives new start a distinct episode"
        );
        rig.start();
        wait_for("second start accepted", || rig.count("auto-trust") == 2);
        assert_eq!(
            rig.wire(),
            [keys, keys].concat(),
            "new process is eligible despite same launch_id"
        );
        assert_eq!(rig.count("auto-trust-reserved"), 2);
    }
}

/// A new folder on an account that was not asked yet: the Autocompact question follows the
/// answered trust question in the same start. The order is inferred, not measured: each frame
/// was captured alone. The question proves that trust is gone, and it gets no key of its own.
#[test]
fn compactask_the_question_after_an_answered_trust_is_named_and_trust_stays_answered() {
    let mut rig = Rig::new("compactask", "claude", "normal");
    write(
        rig.root.join("idle"),
        include_str!(
            "../fixtures/claude-autocompact-question/claude-autocompact-2.1.358-80col.txt"
        ),
    );
    let keys = b"\x1b[B\r".as_slice();
    rig.start_stepped();
    rig.trusted(keys);
    rig.wait_five_cycles();
    assert_eq!(rig.count("auto-trust-failed"), 0, "trust was answered");
    assert_eq!(rig.count("auto-trust"), 1);
    let named: Vec<_> = rig
        .events()
        .into_iter()
        .filter(|event| event.action == "human-prompt")
        .map(|event| event.summary.unwrap_or_default())
        .collect();
    assert_eq!(named.len(), 1, "one naming: {named:?}");
    assert!(named[0].contains("Autocompact"), "{named:?}");
    assert_eq!(rig.wire(), keys, "no key for the Autocompact question");
}

/// ae answers the folder trust question, and `next` takes its place. The answer counts, and no
/// further key follows it. Returns what the watchdog names in five more looks.
fn nidle_after_the_trust_answer(tag: &str, next: &str) -> Vec<String> {
    let mut rig = Rig::new(tag, "claude", "normal");
    write(rig.root.join("idle"), next);
    let keys = b"\x1b[B\r".as_slice();
    rig.start_stepped();
    rig.trusted(keys);
    rig.wait_five_cycles();
    assert_eq!(rig.count("auto-trust-failed"), 0, "trust was answered");
    assert_eq!(rig.count("auto-trust"), 1);
    assert_eq!(rig.wire(), keys, "no key after the trust answer");
    let rows = rig.events().into_iter();
    rows.filter(|event| event.action == "human-prompt")
        .filter_map(|event| event.summary)
        .collect()
}

/// The first start of a person in a new folder, as measured: the consent for Bypass Permissions
/// follows the answered trust question. It proves that trust is gone, and only a person answers it.
#[test]
fn nidle_the_consent_after_the_trust_answer_is_named_and_gets_no_key() {
    let named = nidle_after_the_trust_answer(
        "nidle-consent",
        include_str!("../fixtures/claude-bypass-consent/consent-120x40-2.1.358.txt"),
    );
    assert_eq!(named.len(), 1, "one naming: {named:?}");
    assert!(named[0].contains("Bypass Permissions consent"), "{named:?}");
}

/// Control: a person who gave that consent before sees the first screen instead.
#[test]
fn nidle_the_trust_answer_that_opens_the_first_screen_still_counts() {
    let named = nidle_after_the_trust_answer(
        "nidle-trusted",
        include_str!("../fixtures/stock-claude/first-120x40-2.1.358.txt"),
    );
    assert!(named.is_empty(), "nobody is asked: {named:?}");
}

/// Another sender holds the pane until the watchdog has named the trust question, so ae answers it
/// late. The question that takes its place is a new one and is named too.
#[test]
fn nextask_the_question_after_a_late_trust_answer_is_named_too() {
    let mut rig = Rig::new("next-late", "claude", "normal");
    write(
        rig.root.join("idle"),
        include_str!(
            "../fixtures/claude-autocompact-question/claude-autocompact-2.1.358-80col.txt"
        ),
    );
    let locks = rig.root.join("sessions/.locks");
    fs::create_dir_all(&locks).expect("locks");
    let lock = locks.join(format!("send-lock-{}", rig.pane.replace('%', "_")));
    let held = ae::store::lock(&lock, Duration::ZERO).expect("another sender holds the pane");
    rig.start_stepped();
    rig.named();
    assert_eq!(rig.count("auto-trust-reserved"), 0, "named first");
    drop(held);
    rig.until("the late answer", || rig.count("auto-trust") > 0);
    rig.trusted(b"\x1b[B\r");
    let named = nextask_five_looks(&rig);
    assert_eq!(named.len(), 2, "each question once: {named:?}");
    assert!(named[0].contains("Quick safety check"), "{named:?}");
    assert!(named[1].contains("Autocompact"), "{named:?}");
    assert_eq!(rig.wire(), b"\x1b[B\r", "no key for the next question");
}

/// Five more looks at a question. The overview says at each one that a person is asked. Returns
/// every naming so far.
fn nextask_five_looks(rig: &Rig) -> Vec<String> {
    for look in 1..=5 {
        let before = heldprompt_published(rig);
        rig.until("one more look", || heldprompt_published(rig) > before);
        let agents = rig.tmux(&["show-options", "-qv", "-t", "s", ae::theme::AGENTS_OPTION]);
        assert!(agents.contains(":prompt:"), "look {look}: {agents}");
    }
    let rows = rig.events().into_iter();
    rows.filter(|event| event.action == "human-prompt")
        .filter_map(|event| event.summary)
        .collect()
}

/// Control: a person attaches at another width and goes back. The tool wraps its question anew,
/// and it stays one question.
#[test]
fn nextask_one_question_at_another_width_is_named_once() {
    let mut rig = heldprompt_rig("next-width");
    rig.repaint(CLAUDE);
    rig.start_stepped();
    rig.named();
    let narrow = include_str!("../fixtures/claude-trust/claude-trust-modal-39x23.txt");
    for frame in [narrow, CLAUDE] {
        rig.repaint(frame);
        let named = nextask_five_looks(&rig);
        assert_eq!(named.len(), 1, "{named:?}");
    }
    assert!(rig.wire().is_empty(), "no key");
}

/// The answer to the account question can lead to a second question of the same kind.
#[test]
fn nextask_a_second_question_of_the_same_kind_is_named_too() {
    let mut rig = Rig::new("next-kind", "claude", "normal");
    rig.repaint(CONSENT_TEAM);
    rig.start_stepped();
    rig.named();
    rig.repaint(include_str!(
        "../fixtures/claude-copy-session/claude-2.1.358-80col-back.txt"
    ));
    let named = nextask_five_looks(&rig);
    assert_eq!(named.len(), 2, "{named:?}");
    assert!(named[1].contains("Copy this session to"), "{named:?}");
    assert!(rig.wire().is_empty(), "no key");
}

/// codex's measured folder-trust block, with the hint of 0.167.0 and with that
/// of 0.180.0, under the same rules: its own
/// canonical folder only, trust-yes preselected so ONE Enter is the whole
/// answer, once per tool start across a watchdog restart; `off`, a foreign
/// folder and a spent start are named with zero keys.
#[test]
fn codex_folder_trust_is_one_enter_for_its_own_folder_once_per_start() {
    const CODEX_TRUST: &str = include_str!("../fixtures/codex-trust/codex-trust-modal-200x50.txt");
    const CODEX_TRUST_180: &str =
        include_str!("../fixtures/codex-trust/codex-trust-modal-0.180.0-200x50.txt");
    const HINT: &str = "Trust this folder? — press: enter continue · esc back";
    const HINT_180: &str = "Trust this folder? — press: enter continue · esc back · ⌃c quit";
    for (tag, case, measured, press) in [
        ("cx-on", "on", CODEX_TRUST, HINT),
        ("cx-off", "off", CODEX_TRUST, HINT),
        ("cx-foreign", "foreign", CODEX_TRUST, HINT),
        ("cx-spent", "spent", CODEX_TRUST, HINT),
        ("cx180-on", "on", CODEX_TRUST_180, HINT_180),
        ("cx180-off", "off", CODEX_TRUST_180, HINT_180),
        ("cx180-foreign", "foreign", CODEX_TRUST_180, HINT_180),
        ("cx180-spent", "spent", CODEX_TRUST_180, HINT_180),
    ] {
        let mut rig = Rig::new(tag, "codex", "normal");
        let canonical = |path: &Path| {
            fs::canonicalize(path)
                .unwrap_or_else(|why| panic!("fixture folder: {why}"))
                .display()
                .to_string()
        };
        let drawn = if case == "foreign" {
            canonical(&rig.root.join("other"))
        } else {
            canonical(&rig.root)
        };
        let frame = measured.replace("/tmp/codex-trust-probe", &drawn);
        write(rig.root.join("frame"), &frame);
        rig.repaint(&frame);
        if case == "off" {
            write(
                rig.root.join("config"),
                "[workspace]\nauto_trust = off\nquota = off\nauto_upgrade = off\ntheme = off\nmotion = off\n",
            );
        } else if case == "spent" {
            let pid = text(rig.root.join("ready"));
            write(
                rig.dir.join("events.jsonl"),
                format!(
                    "{{\"ts\":\"2026-10-11T00:00:00Z\",\"actor\":\"watchdog\",\"action\":\"auto-trust-reserved\",\"target\":\"lead\",\"target_slot\":\"main\",\"ref\":\"main:start-one:{pid}\"}}\n"
                ),
            );
        }
        rig.start_stepped();
        if case == "on" {
            rig.trusted(b"\r");
            rig.stop();
            rig.repaint(&frame);
            rig.start_stepped();
            rig.named();
            assert_eq!(rig.wire(), b"\r", "spent start survives watchdog restart");
            assert_eq!(rig.count("auto-trust-reserved"), 1, "once per start");
            assert_eq!(rig.count("auto-trust"), 1);
        } else {
            rig.named();
            assert!(rig.wire().is_empty(), "{tag}: zero keys");
            assert_eq!(rig.count("auto-trust"), 0, "{tag}: no completion");
            assert_eq!(
                rig.count("auto-trust-reserved"),
                usize::from(case == "spent"),
                "{tag}: no new reservation"
            );
            let named = rig
                .events()
                .into_iter()
                .find(|event| event.action == "human-prompt")
                .expect("named question");
            assert!(named.summary.unwrap_or_default().contains(press), "{tag}");
        }
    }
}

/// PINS (contract.md:337, "a FRESH session launch watches each seat that gets
/// no launch turn and whose tool measured a trust block"): with NO watchdog at
/// all, a fresh launch's turnless claude seat has its measured modal answered
/// inside the launch itself — the reservation, Down, Enter and completion are
/// journaled before `ae` returns. The fake draws nothing until the test paints
/// the modal at the pane's real width, so the watch sees a blank pane first.
#[test]
fn a_fresh_launch_answers_its_turnless_claude_seat_with_no_watchdog() {
    launch_answers_its_turnless_seat("launch-watch", false);
}

/// PINS (#346, "a fixed number of screen reads per launch"): the same launch on
/// a machine that stands still for longer than the 15 s it once watched for.
/// The lag is the wrapper's: the first read of the pane takes 16 s, and the
/// question is drawn two whole reads later. The launch still answers it. Its
/// stderr is a file here, so it says nothing of its wait: only a terminal names
/// the seat (`session_launch::seatwait_launch_spec`).
#[test]
fn a_launch_on_a_machine_that_stands_still_reads_on_and_answers() {
    launch_answers_its_turnless_seat("launch-stall", true);
}

/// A fresh launch of one turnless claude seat that draws the folder question
/// while the launch watches it, on a machine that is `stalled` or not.
#[allow(
    clippy::too_many_lines,
    reason = "one launch fixture keeps its private server, native fake and journal proof together"
)]
fn launch_answers_its_turnless_seat(tag: &str, stalled: bool) {
    const MODAL: &str =
        include_str!("../fixtures/claude-trust/claude-trust-modal-2.1.322-80x24.txt");
    let mut scratch = super::cli::OwnedScratch::root("at", tag);
    let root = fs::canonicalize(scratch.path()).unwrap_or_else(|why| panic!("scratch: {why}"));
    let sock = root.join("sock");
    scratch.add_tmux_server(sock.clone());
    let project = root.join("project");
    let home = root.join("home");
    for dir in [&project, &home, &root.join("bin"), &root.join("tmp")] {
        assert!(fs::create_dir_all(dir).is_ok(), "setup: directories");
    }
    assert!(
        fs::copy("/usr/bin/perl", root.join("bin/claude")).is_ok(),
        "setup: native fake vendor named claude"
    );
    crate::warm::perl(&root.join("bin/claude"));
    write(root.join("vendor.pl"), VENDOR);
    write(root.join("frame"), "");
    write(root.join("idle"), CLAUDE_IDLE);
    write(root.join("mode"), "normal");
    write(root.join("tool"), "claude");
    write(
        root.join("session-dir"),
        home.join("sessions/lw").display().to_string(),
    );
    write(root.join("wire"), "");
    write(root.join("actions"), "");
    write(
        root.join("config"),
        format!(
            "[profiles]\nfake = \"{0}/bin/claude {0}/vendor.pl {0}\"\n\n[roster]\nlead = fake\n\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\nchat = off\nquota = off\nauto_upgrade = off\ntheme = off\nmotion = off\n",
            root.display()
        ),
    );
    // The launch's pane reads are counted through the rig wrapper: the bound
    // on the watch below is the work it spends, not the seconds a slow tmux
    // makes that work take (#234).
    let (which, which_err) = (root.join("which.out"), root.join("which.err"));
    assert!(
        raw::run(
            &Invocation::new("which").arg("tmux"),
            &root,
            &which,
            &which_err
        )
        .is_ok(),
        "setup: which tmux"
    );
    let real_tmux = text(&which).trim().to_owned();
    assert!(Path::new(&real_tmux).is_absolute(), "setup: real tmux path");
    install_tmux_wrapper(&root, &home.join("sessions/lw"), &real_tmux);
    let mode = if stalled { "stall" } else { "count-captures" };
    write(root.join("wrapper"), mode);
    let launch = Invocation::new(env!("CARGO_BIN_EXE_ae"))
        .env_cleared()
        .env(
            "PATH",
            format!(
                "{}/bin:{}",
                root.display(),
                std::env::var("PATH").unwrap_or_else(|why| panic!("setup: PATH: {why}"))
            ),
        )
        .env("HOME", &root)
        .env("AE_HOME", &home)
        .env("CONFIG_FILE", root.join("config"))
        .env("TMUX_TMPDIR", root.join("tmp"))
        .env("AE_NO_AUTOSTART", "1")
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", &sock)
        .env("TERM", "xterm-256color")
        .env("LC_ALL", "en_US.UTF-8")
        .arg("--local")
        .arg("lw")
        .arg("--no-attach");
    let (cwd, out, err) = (
        project.clone(),
        root.join("launch.out"),
        root.join("launch.err"),
    );
    let launched = std::thread::spawn(move || {
        raw::run(&launch, &cwd, &out, &err)
            .unwrap_or_else(|why| panic!("setup: launch: {why}"))
            .outcome()
    });
    // The launch draws the fake vendor after a run of tmux calls, each as slow
    // as the host's tmux. The wait is on that event, or on the launch ending
    // without it; the bound is only against a hang.
    wait_within("fake vendor ready", LAUNCH_HANG, || {
        root.join("ready").is_file() || launched.is_finished()
    });
    assert!(
        root.join("ready").is_file(),
        "the launch ended before the fake vendor drew: {}",
        text(root.join("launch.err"))
    );
    let tmux = |args: &[&str]| {
        let mut call = Invocation::new("tmux").arg("-S").arg(&sock);
        for arg in args {
            call = call.arg(arg);
        }
        let (out, err) = (root.join("tmux.out"), root.join("tmux.err"));
        let status = raw::run(&call, &root, &out, &err)
            .unwrap_or_else(|why| panic!("setup: tmux {args:?}: {why}"));
        assert!(
            matches!(status.outcome(), ExitOutcome::Code(0)),
            "setup: tmux {args:?}: {}",
            text(&err)
        );
        text(&out)
    };
    let panes = tmux(&["list-panes", "-a", "-F", "#{@ae_slot} #{pane_width}"]);
    let width: usize = panes
        .lines()
        .find_map(|row| row.strip_prefix("main "))
        .and_then(|width| width.trim().parse().ok())
        .unwrap_or_else(|| panic!("setup: the main seat's width: {panes}"));
    assert!(
        width >= 80,
        "setup: the measured 80-column modal fits: {width}"
    );
    let modal = MODAL
        .replace("/tmp/claude-trust-probe", &project.display().to_string())
        .replacen(&"─".repeat(80), &"─".repeat(width), 1);
    if stalled {
        // The wrapper draws it, at its read. A rename hands it over whole.
        write(root.join("question.new"), &modal);
        let handed = fs::rename(root.join("question.new"), root.join("question"));
        assert!(handed.is_ok(), "setup: the question");
    } else {
        let _ = fs::remove_file(root.join("repainted"));
        hand_frame(&root, &modal);
        wait_for("modal painted", || root.join("repainted").is_file());
    }
    // The requirement: the watch ends at the answered modal, not at its
    // budget. The product spends that budget in reads of the pane, so the
    // evidence is the count the wrapper saw, which a slower host does not
    // raise: the fast path read the pane 11 times at 0 s and at 1 s of tmux
    // lag, and a watch that ignores its ends passed 60 reads at both. A
    // wall-clock bound fails the fast path under load, because every read
    // then takes longer: the launch took 115 s at 1 s of lag (#234). The count
    // is checked while the launch runs too, so a watch that never ends fails
    // on its reads and does not hang the test.
    let bounded = || {
        let reads = pane_reads(&root);
        assert!(reads < 60, "the watch is bounded: {reads} pane reads");
    };
    wait_within("the launch to end", LAUNCH_HANG, || {
        bounded();
        launched.is_finished()
    });
    bounded();
    let outcome = launched
        .join()
        .unwrap_or_else(|_| panic!("setup: launch thread"));
    assert!(
        matches!(outcome, ExitOutcome::Code(0)),
        "launch: {}",
        text(root.join("launch.err"))
    );
    let events: Vec<Event> = text(home.join("sessions/lw/events.jsonl"))
        .lines()
        .filter_map(|line| Event::parse_line(line).ok())
        .collect();
    let count = |action: &str| events.iter().filter(|e| e.action == action).count();
    assert_eq!(count("auto-trust-reserved"), 1, "{events:?}");
    assert_eq!(
        count("auto-trust"),
        1,
        "answered before the launch returned"
    );
    assert_eq!(count("watchdog-start"), 0, "no watchdog answered it");
    assert_eq!(
        text(root.join("actions")),
        "Down\nEnter\n",
        "only Down then Enter"
    );
    if stalled {
        // The watch begins right after the start row. So the journal proves that
        // the watch itself went past the 15 s, and not a step before it.
        let at = |action: &str| {
            let row = events.iter().find(|e| e.action == action);
            row.unwrap_or_else(|| panic!("no {action}: {events:?}"))
                .ts
                .epoch()
        };
        let watched = at("auto-trust-reserved") - at("session-start");
        assert!(watched > 15, "answered after {watched} s of the watch");
        let said = text(root.join("launch.err"));
        assert!(!said.contains("lead"), "no word of the wait: {said}");
    }
}

#[test]
fn global_default_and_grammar_control_answering_project_cannot_vote() {
    for (tag, global, project, allowed) in [
        ("default", "", "off", true),
        ("on", "auto_trust = on\n", "off", true),
        ("off", "auto_trust = off\n", "on", false),
        ("bad", "auto_trust = yes\n", "on", false),
        ("case", "auto_trust = ON\n", "on", false),
        (
            "duplicate",
            "auto_trust = on\nauto_trust = off\n",
            "on",
            false,
        ),
    ] {
        let mut rig = Rig::new(tag, "agy", "normal");
        write(
            rig.root.join("config"),
            format!("[workspace]\n{global}quota = off\nauto_upgrade = off\ntheme = off\n"),
        );
        let local = rig.root.join("project.conf");
        write(&local, format!("[workspace]\nauto_trust = {project}\n"));
        rig.replace_meta("local_config", &local.display().to_string());
        rig.start_stepped();
        rig.result();
        if allowed {
            rig.trusted(b"\r");
        } else {
            assert!(
                rig.wire().is_empty(),
                "off/invalid global sends NOTHING, local cannot enable: {tag}"
            );
            assert_eq!(rig.count("human-prompt"), 1, "off names as before");
        }
    }
}

#[test]
fn other_questions_extra_options_order_and_quoted_blocks_never_receive_keys() {
    for tag in [
        "question", "extra", "order", "quoted", "heading", "prose", "tilde",
    ] {
        let mut rig = Rig::new(tag, "agy", "normal");
        let frame = text(rig.root.join("frame"));
        let frame = match tag {
            "question" => frame.replace(
                "Do you trust the contents of this project?",
                "Allow this tool to execute a command?",
            ),
            "extra" => frame.replace("> Yes", "  Allow all future commands\n> Yes"),
            "order" => frame.replace(
                "> Yes, I trust this folder\n  No, exit",
                "  No, exit\n> Yes, I trust this folder",
            ),
            "quoted" => format!(
                "{}\nAllow this tool to execute a command?\n\n> Allow once\n  Deny\n\n↑/↓ Navigate · enter Confirm\n",
                frame.trim_end()
            ),
            "heading" => frame.replace("Accessing workspace:", "Tool output:"),
            "prose" => frame.replace(
                "requires permission to read, edit, and execute files here.",
                "requires permission to execute any command.",
            ),
            _ => frame.replace(
                &fs::canonicalize(&rig.root)
                    .expect("folder")
                    .display()
                    .to_string(),
                "~",
            ),
        };
        rig.repaint(&frame);
        rig.start_stepped();
        rig.named();
        assert!(
            rig.wire().is_empty(),
            "only one COMPLETE measured trust identity is answerable: {tag}"
        );
        assert_eq!(rig.count("auto-trust"), 0);
    }
}

#[test]
fn folder_equality_is_canonical_equality_not_containment_or_pane_cwd() {
    for (tag, alias) in [("mismatch", false), ("alias", true)] {
        let mut rig = Rig::new(tag, "claude", "normal");
        let folder = if alias {
            let p = rig.root.join("alias");
            symlink(&rig.root, &p).expect("canonical alias");
            p
        } else {
            rig.root.join("other")
        };
        rig.replace_meta("work_dir.main", &folder.display().to_string());
        rig.start_stepped();
        rig.result();
        if alias {
            rig.trusted(b"\x1b[B\r");
        } else {
            assert!(
                rig.wire().is_empty(),
                "different recorded folder never answered"
            );
        }
    }
}

#[test]
fn navigation_requires_two_fresh_yes_reads_and_unchanged_start_and_folder() {
    for mode in [
        "stay-no",
        "gone",
        "drift",
        "change-dir",
        "change-start",
        "second-no",
    ] {
        let mut rig = Rig::new(
            mode,
            "claude",
            if mode == "second-no" { "normal" } else { mode },
        );
        if mode == "second-no" {
            write(rig.root.join("wrapper"), mode);
        }
        rig.start_stepped();
        rig.until("navigation or old naming", || {
            !text(rig.root.join("actions")).is_empty() || rig.count("human-prompt") > 0
        });
        rig.until("stopped navigation", || {
            rig.count("auto-trust-failed") > 0 || rig.count("human-prompt") > 0
        });
        assert_eq!(
            rig.wire(),
            b"\x1b[B",
            "one arrow; changed/gone/not-yes proof forbids Enter: {mode}"
        );
        assert_eq!(
            rig.count("auto-trust"),
            0,
            "never report trusted on failed proof"
        );
        assert_eq!(
            rig.count("auto-trust-reserved"),
            1,
            "failed navigation stays spent"
        );
    }
}

#[test]
fn failed_keys_and_a_modal_remaining_after_enter_never_report_success() {
    for (mode, keys) in [
        ("refuse-nav", b"".as_slice()),
        ("refuse-enter", b"\x1b[B".as_slice()),
        ("remain", b"\x1b[B\r".as_slice()),
    ] {
        let mut rig = Rig::new(
            mode,
            "claude",
            if mode == "remain" { mode } else { "normal" },
        );
        write(rig.root.join("wrapper"), mode);
        rig.start_stepped();
        rig.until("failure or old naming", || {
            rig.count("auto-trust-failed") > 0 || rig.count("human-prompt") > 0
        });
        assert_eq!(
            rig.wire(),
            keys,
            "wire reflects actual transport outcome: {mode}"
        );
        assert_eq!(rig.count("auto-trust"), 0, "no false completion");
        assert_eq!(
            rig.count("auto-trust-failed"),
            1,
            "failure has durable step/reason"
        );
        assert_eq!(
            rig.count("auto-trust-reserved"),
            1,
            "failure spends episode"
        );
        assert!(
            !rig.events().iter().any(|e| e.action == "chat"
                && e.summary.as_deref().is_some_and(|s| s.contains("trusted"))),
            "no success chat"
        );
        if mode != "remain" {
            assert!(
                text(rig.root.join("pre-refusal")).contains("auto-trust-reserved"),
                "reservation before attempted refused key"
            );
        }
    }
}

#[test]
fn spent_corrupt_and_unreadable_journals_fail_closed() {
    for case in [
        "reserved",
        "bad-action",
        "unrelated",
        "directory",
        "symlink",
        "unreadable",
    ] {
        let mut rig = Rig::new(case, "agy", "normal");
        let journal = rig.dir.join("events.jsonl");
        match case {
            "reserved" => {
                let pid = text(rig.root.join("ready"));
                write(
                    &journal,
                    format!(
                        "{{\"ts\":\"2026-10-11T00:00:00Z\",\"actor\":\"watchdog\",\"action\":\"auto-trust-reserved\",\"target\":\"lead\",\"target_slot\":\"main\",\"ref\":\"main:start-one:{pid}\"}}\n"
                    ),
                );
            }
            "bad-action" => write(
                &journal,
                "{\"ts\":\"bad\",\"actor\":\"watchdog\",\"action\" : \"auto-trust-reserved\",\"ref\":\"live-episode\"}\n",
            ),
            "unrelated" => write(&journal, "an unrelated damaged event\n"),
            "directory" => {
                fs::remove_file(&journal).expect("fixture journal");
                fs::create_dir(&journal).expect("nonregular journal");
            }
            "unreadable" => {
                fs::set_permissions(&journal, fs::Permissions::from_mode(0o000))
                    .expect("unreadable journal");
            }
            _ => {
                fs::remove_file(&journal).expect("fixture journal");
                write(rig.root.join("elsewhere"), "");
                symlink(rig.root.join("elsewhere"), &journal).expect("symlink journal");
            }
        }
        rig.start_stepped();
        if matches!(case, "directory" | "symlink" | "unreadable") {
            rig.until("journal refusal diagnostic", || {
                !text(rig.root.join("watch.err")).is_empty()
            });
            rig.wait_five_cycles();
        } else {
            rig.named();
        }
        assert!(
            rig.wire().is_empty(),
            "unknown/spent ledger never turns into unspent: {case}"
        );
        assert_eq!(rig.count("auto-trust"), 0);
    }
}

#[test]
fn a_foreign_send_lock_names_once_then_retries_after_release() {
    let mut rig = Rig::new("busy-lock", "agy", "normal");
    let locks = rig.root.join("sessions/.locks");
    fs::create_dir_all(&locks).expect("locks");
    let lock = locks.join(format!("send-lock-{}", rig.pane.replace('%', "_")));
    let held = ae::store::lock(&lock, Duration::ZERO).expect("foreign sender holds target lock");
    rig.start_stepped();
    rig.named();
    assert!(
        rig.wire().is_empty(),
        "no first key while other sender holds lock"
    );
    assert_eq!(rig.count("auto-trust-reserved"), 0, "NotYet spends nothing");
    drop(held);
    rig.until("late answer", || rig.count("auto-trust") > 0);
    rig.trusted(b"\r");
    rig.until("prompt cleared", || rig.count("human-prompt-cleared") == 1);
    assert_eq!(rig.count("human-prompt"), 1, "retry never repeats naming");
}

#[test]
fn a_frozen_modal_without_a_live_harness_or_unique_slot_never_receives_a_key() {
    for case in ["shell", "uuid", "duplicate"] {
        let mut rig = Rig::new(case, "agy", "normal");
        match case {
            "shell" => {
                rig.tmux(&[
                    "respawn-pane",
                    "-k",
                    "-t",
                    &rig.pane,
                    &format!("cat {}/frame; exec sleep 60", rig.root.display()),
                ]);
            }
            "uuid" => {
                rig.tmux(&[
                    "set-option",
                    "-t",
                    "s",
                    "@ae_session_uuid",
                    "different-incarnation",
                ]);
            }
            _ => {
                let p = rig.tmux(&[
                    "new-window",
                    "-d",
                    "-P",
                    "-F",
                    "#{pane_id}",
                    "-t",
                    "s:",
                    "exec sleep 60",
                ]);
                rig.tmux(&["set-option", "-p", "-t", p.trim(), "@ae_slot", "main"]);
            }
        }
        rig.start_stepped();
        rig.prompt_cycle_closed();
        if case == "shell" {
            assert!(
                text(rig.root.join("attempts")).is_empty(),
                "dead tool cannot consume retained modal"
            );
        } else {
            assert!(
                rig.wire().is_empty(),
                "no key with unproven ownership: {case}"
            );
        }
        assert_eq!(rig.count("auto-trust"), 0);
        assert_eq!(rig.count("human-prompt"), 1, "{case}: named at the bound");
    }
}

#[test]
fn a_refused_reservation_sends_zero_keys() {
    let mut rig = Rig::new("reserve-write", "claude", "normal");
    write(rig.root.join("wrapper"), "reserve-fail");
    rig.start_stepped();
    rig.until("reservation refusal or old naming", || {
        rig.root.join("armed").is_file() || rig.count("human-prompt") > 0
    });
    assert!(
        rig.root.join("armed").is_file(),
        "first watchdog capture arms the append refusal"
    );
    rig.until("write refusal named", || {
        !text(rig.root.join("watch.err")).is_empty()
    });
    assert!(
        rig.wire().is_empty(),
        "reservation append failure sends ZERO bytes"
    );
    assert_eq!(rig.count("auto-trust-reserved"), 0);
}

fn spawn_wait(tag: &str, value: &str) -> (Rig, PathBuf, i32, String, String) {
    let rig = Rig::new(tag, "claude", "normal");
    if value == "on" {
        rig.replace_meta("agent_bin.main", "agy");
    }
    let child = rig.root.join("child");
    fs::create_dir(&child).unwrap_or_else(|why| panic!("child vendor storage: {why}"));
    fs::create_dir(child.join("other"))
        .unwrap_or_else(|why| panic!("child alternative folder: {why}"));
    for name in ["frame", "idle", "tool", "session-dir"] {
        write(
            child.join(name),
            fs::read(rig.root.join(name)).unwrap_or_else(|why| panic!("child fixture: {why}")),
        );
    }
    if value == "decline" {
        let folder = fs::canonicalize(&rig.root)
            .unwrap_or_else(|why| panic!("fixture folder: {why}"))
            .display()
            .to_string();
        let other = fs::canonicalize(rig.root.join("other"))
            .unwrap_or_else(|why| panic!("other folder: {why}"))
            .display()
            .to_string();
        write(
            child.join("frame"),
            text(child.join("frame")).replace(&folder, &other),
        );
    }
    write(child.join("mode"), "normal");
    write(child.join("wire"), "");
    let config = format!(
        "[profiles]\nfake = \"{}/bin/claude {}/vendor.pl {}\"\n[workspace]\nmain = lead\nlayout = vertical\nauto_trust = {value}\nquota = off\nauto_upgrade = off\ntheme = off\n",
        rig.root.display(),
        rig.root.display(),
        child.display()
    );
    write(rig.root.join("config"), config);
    if value == "decline" {
        write(
            rig.root.join("config"),
            text(rig.root.join("config")).replace("auto_trust = decline", "auto_trust = on"),
        );
    }
    let (code, out, err) = rig.invoke(
        rig.command(ae::cli::SPAWN)
            .arg("helper")
            .arg("--using")
            .arg("fake")
            .arg("--")
            .arg("original trust brief"),
        "spawn",
    );
    (rig, child, code, out, err)
}

#[test]
fn spawn_brief_wait_answers_without_a_watchdog_and_delivers_the_original_brief() {
    let (rig, child, code, out, err) = spawn_wait("spawn-on", "on");
    assert_eq!(
        code, 0,
        "in-wait owner answers with watchdog absent: {out}\n{err}"
    );
    assert_eq!(
        rig.count("watchdog-start"),
        0,
        "in-wait answer needs no daemon"
    );
    assert_eq!(rig.count("auto-trust"), 1, "spawn episode completed once");
    let submitted = wait_for_submitted(&child.join("submitted"), "original trust brief");
    assert!(
        submitted.contains("original trust brief"),
        "original brief reaches composer after trust: {submitted:?}"
    );
    assert_eq!(
        text(child.join("actions"))
            .lines()
            .take(2)
            .collect::<Vec<_>>(),
        ["Down", "Enter"]
    );
    let event = rig
        .events()
        .into_iter()
        .find(|e| e.action == "auto-trust")
        .expect("spawn trust record");
    assert_eq!(
        event.actor, "watchdog",
        "in-wait automatic actor preserves quiet states"
    );
    assert_eq!(event.target.as_deref(), Some("helper"));
    assert_eq!(event.target_slot.value(), Some("spawned.0"));
}

#[test]
fn v14_off_reseat_names_a_trust_prompt_fast_without_keys() {
    let rig = Rig::new("v14-off-reseat", "claude", "normal");
    let command = format!(
        "{}/bin/claude {}/vendor.pl {}",
        rig.root.display(),
        rig.root.display(),
        rig.root.display()
    );
    write(
        rig.root.join("config"),
        format!(
            "[profiles]\nfake = \"{command}\"\nnext = \"{command}\"\n[workspace]\nauto_trust = off\nquota = off\nauto_upgrade = off\ntheme = off\n"
        ),
    );
    rig.replace_meta("harness_session.main", "pending");
    write(
        rig.dir.join("launch.main.prompt"),
        "original off reseat seed",
    );
    let caller = rig.tmux(&[
        "new-window",
        "-d",
        "-P",
        "-F",
        "#{pane_id}",
        "-t",
        "s:1",
        "exec /bin/sh",
    ]);
    for (name, value) in [
        ("HOME", rig.root.display().to_string()),
        ("AE_HOME", rig.root.display().to_string()),
        ("CONFIG_FILE", rig.root.join("config").display().to_string()),
        ("AE_NO_AUTOSTART", "1".to_owned()),
    ] {
        rig.tmux(&["set-environment", "-t", "s", name, &value]);
    }
    rig.tmux(&["respawn-pane", "-k", "-t", &rig.pane, "exec /bin/sh"]);
    wait_for("predecessor at idle shell", || {
        matches!(
            rig.tmux(&[
                "display-message",
                "-p",
                "-t",
                &rig.pane,
                "#{pane_current_command}"
            ])
            .trim(),
            "sh" | "bash" | "dash"
        )
    });
    fs::remove_file(rig.root.join("ready")).expect("old tool receipt");
    write(rig.root.join("wrapper"), "count-captures");
    let (code, out, err) = rig.invoke(
        rig.environment()
            .env("TMUX_PANE", caller.trim())
            .arg("reseat")
            .arg("s")
            .arg("lead")
            .arg("--using")
            .arg("next"),
        "off-reseat",
    );
    assert!(
        rig.root.join("ready").is_file(),
        "successor drew modal: code={code} out={out} err={err}"
    );
    assert_eq!(code, 1, "off seed stays undelivered: {out}\n{err}");
    // The requirement: the pane comes back once the same human-only question
    // held on two consecutive readiness chunks, not after the whole launch
    // wait. The product spends that wait in polls, so the evidence is the
    // count of pane reads the wrapper saw, which a slower host does not change:
    // the fast path read the pane 10 times at 0 s and at 1 s of tmux lag, and a
    // run that waited the whole budget out read it 225 times at 0 s. A
    // wall-clock bound fails the fast path under load, because every poll
    // then takes longer (#234).
    let captures = text(rig.root.join("captures")).lines().count();
    assert!(
        captures < 60,
        "off gives the pane back before the full wait: {captures} pane reads: {err}"
    );
    for words in [
        "Quick safety check: Is this a project you created or one you trust?",
        "only the human",
        "seed.lead.md",
    ] {
        assert!(
            err.contains(words),
            "trust question and next step named: {words}: {err}"
        );
    }
    assert!(rig.wire().is_empty(), "off sends ZERO keys");
    assert!(
        text(rig.root.join("submitted")).is_empty(),
        "off delivers no seed"
    );
    assert!(
        rig.events()
            .iter()
            .all(|e| !e.action.starts_with("auto-trust")),
        "off records no auto-trust action"
    );
    assert_eq!(rig.count("watchdog-start"), 0, "no daemon answers");
    assert!(
        text(rig.dir.join("seed.lead.md")).starts_with("⟦ae:ctx⟧\n"),
        "undelivered checkpoint seed retained"
    );
}

fn spawn_wait_refuses(tag: &str, value: &str) {
    let (rig, child, code, out, err) = spawn_wait(tag, value);
    assert_eq!(code, 1, "{value}: brief stays undelivered: {out}\n{err}");
    assert_eq!(rig.count("watchdog-start"), 0, "no watchdog answers");
    assert!(
        fs::read(child.join("wire"))
            .unwrap_or_else(|why| panic!("child wire: {why}"))
            .is_empty()
    );
    assert!(
        text(child.join("submitted")).is_empty(),
        "no brief delivered"
    );
    assert!(
        rig.events()
            .iter()
            .all(|e| !e.action.starts_with("auto-trust"))
    );
    let kept = ae::brief_retry::read(&rig.dir, "spawned.0")
        .unwrap_or_else(|| panic!("undelivered brief retained"))
        .unwrap_or_else(|why| panic!("valid undelivered brief: {why:?}"));
    assert!(kept.body.contains("original trust brief"));
}

#[test]
fn spawn_brief_wait_with_off_never_answers_or_delivers() {
    spawn_wait_refuses("spawn-off", "off");
}

#[test]
fn spawn_brief_wait_with_invalid_value_never_answers_or_delivers() {
    spawn_wait_refuses("spawn-bad", "INVALID");
}

#[test]
fn v14_spawn_declines_a_foreign_folder_once_and_keeps_the_brief() {
    let (rig, child, code, out, err) = spawn_wait("spawn-no", "decline");
    assert!(child.join("ready").is_file(), "child drew the modal");
    assert_eq!(code, 1, "brief stays undelivered: {out}\n{err}");
    assert_eq!(rig.count("watchdog-start"), 0, "no watchdog answers");
    assert!(text(child.join("wire")).is_empty(), "zero keys");
    assert!(
        text(child.join("submitted")).is_empty(),
        "no brief delivered"
    );
    assert!(
        rig.events()
            .iter()
            .all(|e| !e.action.starts_with("auto-trust"))
    );
    let kept = ae::brief_retry::read(&rig.dir, "spawned.0")
        .expect("undelivered brief retained")
        .expect("valid kept brief");
    assert!(kept.body.contains("original trust brief"));
    assert!(
        err.contains("the modal names ") && err.contains("not the seat's folder"),
        "canonical folder refusal: {err}"
    );
    assert_eq!(
        err.matches("ae: auto_trust did not answer the trust prompt:")
            .count(),
        1,
        "a declined wait never retries: {err}"
    );
}

#[test]
fn v14_a_landed_watchdog_answer_notifies_once_and_is_never_named() {
    let mut rig = Rig::new("v14-notify", "claude", "normal");
    rig.start_stepped();
    rig.result();
    rig.until("real watchdog verdict Notify", || {
        !text(rig.root.join("notifications")).is_empty()
    });
    assert_eq!(rig.count("auto-trust"), 1, "answer landed before verdict");
    assert_eq!(
        rig.count("human-prompt"),
        0,
        "a landed answer is never named"
    );
    let events = rig.events();
    let done = events
        .iter()
        .find(|e| e.action == "auto-trust")
        .expect("completed answer");
    let words = done.summary.as_deref().expect("completed audit summary");
    assert_eq!(
        text(rig.root.join("notifications")),
        format!("[ae watchdog] lead auto-trust: {words}\n"),
        "one Notify follows completed audit"
    );
    rig.trusted(b"\x1b[B\r");
}

#[test]
fn v14_repeated_declines_name_once_without_keys_or_reservation() {
    let mut rig = Rig::new("v14-decline", "claude", "normal");
    let folder = fs::canonicalize(&rig.root)
        .expect("fixture folder")
        .display()
        .to_string();
    let other = fs::canonicalize(rig.root.join("other"))
        .expect("other folder")
        .display()
        .to_string();
    write(
        rig.root.join("declined-frame"),
        text(rig.root.join("frame")).replace(&folder, &other),
    );
    write(
        rig.root.join("guard-lock"),
        rig.root
            .join("sessions/.locks")
            .join(format!("send-lock-{}", rig.pane.replace('%', "_")))
            .display()
            .to_string(),
    );
    write(rig.root.join("wrapper"), "decline");
    rig.start_stepped();
    rig.until("two real locked refusal proofs", || {
        text(rig.root.join("decline-proofs")).lines().count() >= 2
    });
    rig.stop();
    let err = text(rig.root.join("watch.err"));
    assert_eq!(
        err.matches("auto_trust did not answer the trust prompt:")
            .count(),
        1,
        "first Declined names; later Declined stays silent: {err}"
    );
    assert!(
        err.contains("the modal names ") && err.contains("not the seat's folder"),
        "real folder proof refused: {err}"
    );
    assert_eq!(rig.count("human-prompt"), 1, "ordinary naming exactly once");
    assert!(rig.wire().is_empty(), "no key on a declined proof");
    assert!(
        rig.events()
            .iter()
            .all(|e| !e.action.starts_with("auto-trust")),
        "nothing reserved or answered"
    );
}

#[test]
fn v14_fresh_client_activity_holds_every_key_then_detach_allows_answer() {
    let mut rig = Rig::new("v14-viewer", "agy", "normal");
    rig.tmux(&[
        "set-window-option",
        "-t",
        &rig.pane,
        "window-size",
        "manual",
    ]);
    rig.tmux(&["resize-window", "-t", &rig.pane, "-x", "200", "-y", "50"]);
    let attach = |rig: &Rig| {
        let client = super::cli::tmux_attached_client(&rig.root.join("sock"), "s")
            .expect("real control client");
        wait_for("client viewing this pane", || {
            rig.tmux(&["list-clients", "-F", "#{client_pid}|#{pane_id}"])
                .lines()
                .any(|row| row == format!("{}|{}", client.id(), rig.pane))
        });
        client
    };
    let mut client = attach(&rig);
    rig.start();
    // The loop ends when the held attempts reach the bound, which is the
    // record `human-prompt`, not after a fixed span a loaded host can outrun.
    let until = Instant::now() + WITNESS_WAIT;
    while Instant::now() < until {
        let clients = rig.tmux(&[
            "list-clients",
            "-F",
            "#{client_pid}|#{pane_id}|#{client_activity}",
        ]);
        let prefix = format!("{}|{}|", client.id(), rig.pane);
        let epoch: i64 = clients
            .lines()
            .find_map(|row| row.strip_prefix(&prefix))
            .expect("actual client remains on target")
            .parse()
            .expect("actual activity epoch");
        assert!(
            (ae::time::Timestamp::now().epoch() - epoch).max(0) < 4,
            "real client input is inside VIEW_GRACE"
        );
        assert!(rig.wire().is_empty(), "fresh client input sends ZERO keys");
        assert!(
            rig.events()
                .iter()
                .all(|e| !e.action.starts_with("auto-trust")),
            "fresh input spends nothing"
        );
        if rig.count("human-prompt") == 1 {
            break;
        }
        let next = attach(&rig);
        drop(client);
        client = next;
        std::thread::sleep(Duration::from_millis(300));
    }
    assert_eq!(
        rig.count("human-prompt"),
        1,
        "held attempts reached the bound"
    );
    drop(client);
    wait_for("answer after client detaches", || {
        rig.count("auto-trust") == 1
    });
    assert_eq!(rig.wire(), b"\r", "one Enter after input stops");
    rig.trusted(b"\r");
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one real reseat proves predecessor, successor and the original seed together"
)]
fn v14_reseat_seed_wait_answers_without_a_watchdog_and_keeps_the_original_seed() {
    let (rig, child, code, out, err) = spawn_wait("reseat-seed", "off");
    assert_eq!(code, 1, "off predecessor refused: {out}\n{err}");
    assert!(child.join("ready").is_file(), "predecessor drew modal");
    assert!(
        text(child.join("wire")).is_empty(),
        "predecessor keys empty"
    );
    let kept = ae::brief_retry::read(&rig.dir, "spawned.0")
        .expect("original brief retained")
        .expect("valid original brief");
    assert!(kept.body.contains("original trust brief"));
    let row = rig.tmux(&[
        "list-panes",
        "-s",
        "-t",
        "=s",
        "-F",
        "#{pane_id}|#{@ae_slot}",
    ]);
    let pane = row
        .lines()
        .find_map(|line| line.strip_suffix("|spawned.0"))
        .expect("child seat");
    let profile = format!(
        "next = \"{}/bin/claude {}/vendor.pl {}\"\n[workspace]",
        rig.root.display(),
        rig.root.display(),
        child.display()
    );
    write(
        rig.root.join("config"),
        text(rig.root.join("config"))
            .replace("[workspace]", &profile)
            .replace("auto_trust = off", "auto_trust = on"),
    );
    rig.replace_meta("harness_session.spawned.0", "pending");
    write(
        rig.dir.join("launch.spawned.0.prompt"),
        "original trust brief",
    );
    for (name, value) in [
        ("HOME", rig.root.display().to_string()),
        ("AE_HOME", rig.root.display().to_string()),
        ("CONFIG_FILE", rig.root.join("config").display().to_string()),
        ("AE_NO_AUTOSTART", "1".to_owned()),
    ] {
        rig.tmux(&["set-environment", "-t", "s", name, &value]);
    }
    rig.tmux(&["respawn-pane", "-k", "-t", pane, "exec /bin/sh"]);
    wait_for("child at idle shell", || {
        matches!(
            rig.tmux(&[
                "display-message",
                "-p",
                "-t",
                pane,
                "#{pane_current_command}"
            ])
            .trim(),
            "sh" | "bash" | "dash"
        )
    });
    fs::remove_file(child.join("ready")).expect("old child receipt");
    write(rig.root.join("wrapper"), "count-captures");
    let (code, out, err) = rig.invoke(
        rig.environment()
            .arg("reseat")
            .arg("s")
            .arg("helper")
            .arg("--using")
            .arg("next"),
        "reseat",
    );
    assert_eq!(
        code, 0,
        "seed wait answers with daemon absent: {out}\n{err}"
    );
    // The requirement: the answer lands inside the launch wait, which ends at
    // the delivered seed, not at its budget. The product spends that budget in
    // reads of the pane, so the evidence is the count the wrapper saw, which a
    // slower host does not raise: the fast path read the pane 14 times at 0 s
    // and at 1 s of tmux lag, and a wait that spends the whole budget after the
    // seed read it 104 times at both. A wall-clock bound fails the fast path
    // under load, because every read then takes longer: the test took 180 s at
    // 1 s of lag (#234).
    let reads = pane_reads(&rig.root);
    assert!(reads < 60, "launch wait stays bounded: {reads} pane reads");
    assert_eq!(rig.count("watchdog-start"), 0, "seed wait needs no daemon");
    assert!(child.join("ready").is_file(), "successor drew the modal");
    assert_eq!(rig.count("auto-trust"), 1, "one successor trust episode");
    let seed = text(rig.dir.join("seed.helper.md"));
    assert!(
        seed.starts_with("⟦ae:ctx⟧\n") && seed.contains("original trust brief"),
        "original brief is in the kept seed: {seed}"
    );
    let submitted = wait_for_submitted(&child.join("submitted"), "original trust brief");
    assert!(
        submitted.contains("original trust brief"),
        "same sentinel reaches successor composer: {submitted:?}"
    );
    assert_eq!(
        text(child.join("actions"))
            .lines()
            .take(2)
            .collect::<Vec<_>>(),
        ["Down", "Enter"]
    );
    let event = rig
        .events()
        .into_iter()
        .find(|e| e.action == "auto-trust")
        .expect("successor trust record");
    assert_eq!(event.actor, "watchdog");
    assert_eq!(event.target.as_deref(), Some("helper"));
    assert_eq!(event.target_slot.value(), Some("spawned.0"));
}
// Install this one public-API test first, run its behavioural RED, then install
// the complete frozen autotrust_spec.rs (which contains this same test).
#[test]
fn unreach_measured_startup_panel_is_named_before_any_answer() {
    let frame = include_str!("../fixtures/codex-warning/startup-80.txt");
    let prompt = ae::watchdog::human_prompt_class(frame, "codex")
        .expect("the measured Startup panel must be named");
    assert_eq!(prompt.question, "Warnings · 1 of 1 · Startup");
    assert_eq!(
        prompt.keys,
        "k keep & next · esc dismiss & close · ⌃o copy · ←/→ warning · ↓ scroll"
    );
    assert!(prompt.trust.is_none(), "an info panel is not folder trust");
}

#[cfg(test)]
mod unreach {
    use super::*;
    use ae::json::Value;
    use ae::time::Timestamp;

    const HINT: &str = "k keep & next · esc dismiss & close · ⌃o copy · ←/→ warning · ↓ scroll";
    const STARTUP: &str = include_str!("../fixtures/codex-warning/startup-80.txt");
    const WIDE: &str = include_str!("../fixtures/codex-warning/startup-200.txt");
    const MODEL: &str = include_str!("../fixtures/codex-warning/model-80.txt");
    const EMPTY: &str = include_str!("../fixtures/codex-warning/empty-80.txt");

    pub(super) fn line(
        at: i64,
        actor: &str,
        action: &str,
        summary: &str,
        reference: &str,
    ) -> String {
        let mut fields = vec![
            (
                "ts".into(),
                Value::str(Timestamp::from_epoch(at).to_string()),
            ),
            ("actor".into(), Value::str(actor)),
            ("action".into(), Value::str(action)),
            ("summary".into(), Value::str(summary)),
            ("ref".into(), Value::str(reference)),
        ];
        if actor == "lead" {
            fields.extend([
                ("actor_slot".into(), Value::str("main")),
                ("actor_session".into(), Value::str("s")),
                ("actor_session_id".into(), Value::str(UUID)),
            ]);
        } else {
            fields.extend([
                ("target".into(), Value::str("lead")),
                ("target_slot".into(), Value::str("main")),
                ("target_session".into(), Value::str("s")),
                ("target_session_id".into(), Value::str(UUID)),
            ]);
        }
        Value::Obj(fields).render() + "\n"
    }

    pub(super) fn append(rig: &Rig, record: &str) {
        write(
            rig.dir.join("events.jsonl"),
            text(rig.dir.join("events.jsonl")) + record,
        );
    }

    fn start_ref(rig: &Rig) -> String {
        format!("main:start-one:{}", text(rig.root.join("ready")).trim())
    }

    fn old_panel(rig: &Rig) {
        append(
            rig,
            &line(
                Timestamp::now().epoch() - 120,
                "watchdog",
                "human-prompt",
                &format!("Warnings · 1 of 1 · Startup — press: {HINT}"),
                &start_ref(rig),
            ),
        );
        write(
            rig.root.join("guard-lock"),
            rig.root
                .join("sessions/.locks")
                .join(format!("send-lock-{}", rig.pane.replace('%', "_")))
                .display()
                .to_string(),
        );
    }

    fn off(rig: &Rig) {
        write(
            rig.root.join("config"),
            "[workspace]\nauto_trust = off\nquota = off\nauto_upgrade = off\ntheme = off\nmotion = off\n",
        );
    }

    fn completed(rig: &Rig) {
        rig.until("panel dismissal", || rig.count("auto-dismiss") == 1);
        assert_eq!(
            rig.wire(),
            b"\x1b",
            "one Escape, no Enter, arrows, or paste"
        );
        let events = rig.events();
        let reservation = events
            .iter()
            .position(|e| e.action == "auto-dismiss-reserved")
            .expect("durable reservation");
        let done = events
            .iter()
            .position(|e| e.action == "auto-dismiss")
            .expect("completion");
        assert!(reservation < done);
        assert_eq!(rig.count("auto-dismiss-reserved"), 1);
        assert_eq!(rig.count("auto-dismiss-key"), 1);
        let key = events
            .iter()
            .find(|e| e.action == "auto-dismiss-key")
            .expect("key audit");
        assert_eq!(key.summary.as_deref(), Some("Escape sent"));
        let before_key = text(rig.root.join("pre-key"));
        assert!(
            before_key.contains("auto-dismiss-reserved"),
            "reservation was durable before first byte"
        );
        let reference = events[reservation]
            .reference
            .as_deref()
            .expect("episode ref");
        assert!(
            reference.starts_with(&(start_ref(rig) + "@")),
            "tool pid binds episode: {reference}"
        );
        for event in events
            .iter()
            .filter(|e| e.action.starts_with("auto-dismiss"))
        {
            assert_eq!(event.actor, "watchdog");
            assert_eq!(event.reference.as_deref(), Some(reference));
        }
        let chats = events
            .iter()
            .filter(|e| e.action == "chat" && e.summary == events[done].summary)
            .collect::<Vec<_>>();
        assert_eq!(chats.len(), 1, "one completion receipt");
        assert!(
            chats[0].target.as_deref().unwrap_or_default().is_empty(),
            "targetless receipt"
        );
        for event in events.iter().filter(|e| {
            e.action.starts_with("auto-dismiss")
                || (e.action == "chat" && e.summary == events[done].summary)
        }) {
            assert_eq!(event.actor, "watchdog");
            for state in ["done", "waiting-user", "waiting-agent", "blocked"] {
                assert!(
                    !ae::watchdog::ends_quiet(state, event, false, &[]),
                    "automatic action preserves {state}"
                );
            }
        }
        let captures = text(rig.root.join("locked-captures"))
            .lines()
            .map(|s| s.parse::<f64>().expect("capture time"))
            .collect::<Vec<_>>();
        assert!(captures.len() >= 2, "two captures under send lock");
        assert!(
            captures[1] - captures[0] >= 0.9,
            "FRAME_GAP separates reads: {captures:?}"
        );
        assert!(
            text(rig.root.join("locked-proofs")).lines().count() >= 2,
            "identity re-proved before Escape"
        );
        assert!(
            ae::harness_state::classify(
                &rig.tmux(&["capture-pane", "-p", "-t", &rig.pane]),
                ae::tool::ToolKind::Codex
            ) == ae::harness_state::HarnessState::Idle,
            "composer is drawn after completion"
        );
    }

    #[test]
    fn unreach_whitelist_uses_measured_whole_bodies_and_names_drift_without_answering() {
        for (frame, title) in [
            (STARTUP, "Warnings · 1 of 1 · Startup"),
            (WIDE, "Warnings · 1 of 1 · Startup"),
            (MODEL, "Warnings · 2 of 2 · Startup"),
            (EMPTY, "Warnings"),
        ] {
            let prompt =
                ae::watchdog::human_prompt_class(frame, "codex").expect("measured panel named");
            assert_eq!(prompt.question, title);
            assert_eq!(prompt.keys, HINT);
            assert!(prompt.dismiss, "measured whitelist eligible: {title}");
            assert!(prompt.trust.is_none());
        }
        for frame in [
            STARTUP.replace("requires embedded mode.", "requires your approval."),
            STARTUP.replacen("\n\n", "\n  Delete all local files?\n", 1),
            MODEL.replace("gpt-6-luna", "bad model with spaces"),
            MODEL.replace("gpt-6-luna", &"x".repeat(257)),
        ] {
            let prompt = ae::watchdog::human_prompt_class(&frame, "codex")
                .expect("generic panel remains named");
            assert!(!prompt.dismiss, "unknown body is never answered: {frame}");
        }
        for tool in ["claude", "agy", "unknown", ""] {
            assert!(
                ae::watchdog::human_prompt_class(STARTUP, tool).is_none(),
                "codex-only: {tool}"
            );
        }
        for frame in [
            STARTUP.replace(HINT, "esc confirm"),
            format!("{STARTUP}\n› Ask Codex to do anything\n"),
            STARTUP.replace(HINT, &format!("{}{HINT}", "\n".repeat(25))),
        ] {
            assert!(
                ae::watchdog::human_prompt_class(&frame, "codex").is_none(),
                "not the measured bottom panel"
            );
        }
    }

    #[test]
    fn unreach_watchdog_dismisses_each_measured_body_with_one_audited_escape() {
        for (tag, frame) in [("startup", WIDE), ("model", MODEL), ("empty", EMPTY)] {
            let mut rig = Rig::new(&format!("ur-{tag}"), "codex", "normal");
            rig.repaint(frame);
            old_panel(&rig);
            // A previously answered trust prompt must not spend this budget.
            append(
                &rig,
                &line(
                    Timestamp::now().epoch() - 100,
                    "watchdog",
                    "auto-trust-reserved",
                    "earlier trust",
                    &start_ref(&rig),
                ),
            );
            rig.start_stepped();
            completed(&rig);
        }
    }

    #[test]
    fn unreach_newly_named_panel_is_not_answered_early_and_delivery_names_it() {
        let mut rig = Rig::new("ur-young", "codex", "normal");
        rig.start_stepped();
        rig.named();
        rig.wait_five_cycles();
        assert!(
            rig.wire().is_empty(),
            "first sight has not aged sixty seconds"
        );
        assert_eq!(rig.count("auto-dismiss-reserved"), 0);
        let naming = rig
            .events()
            .into_iter()
            .find(|e| e.action == "human-prompt")
            .expect("named record");
        assert_eq!(
            naming.reference.as_deref(),
            Some(start_ref(&rig).as_str()),
            "first sight belongs to proven start"
        );
        rig.stop();
        let call = rig
            .environment()
            .arg("@s")
            .arg("send")
            .arg("lead")
            .arg("harmless unreach acceptance");
        let (code, _, err) = rig.invoke(call, "named-send");
        assert_ne!(code, 0, "human panel blocks delivery");
        assert!(
            err.contains("Warnings · 1 of 1 · Startup"),
            "panel named in refusal: {err}"
        );
        assert!(
            !err.contains("composer unreadable"),
            "known panel has its own refusal: {err}"
        );
        assert!(rig.wire().is_empty());
    }

    #[test]
    fn unreach_off_unknown_body_and_unproven_seat_are_named_without_keys() {
        for case in ["off", "unknown", "uuid", "ledger"] {
            let mut rig = Rig::new(&format!("ur-{case}"), "codex", "normal");
            old_panel(&rig);
            match case {
                "off" => off(&rig),
                "unknown" => {
                    rig.repaint(
                        &WIDE.replace("requires embedded mode.", "requires your approval."),
                    );
                }
                "uuid" => {
                    rig.tmux(&[
                        "set-option",
                        "-t",
                        "s",
                        "@ae_session_uuid",
                        "foreign-incarnation",
                    ]);
                }
                _ => append(&rig, "damaged journal line\n"),
            }
            rig.start_stepped();
            rig.prompt_cycle_closed();
            assert_eq!(
                rig.count("human-prompt"),
                2,
                "{case}: named again at the bound"
            );
            if case == "ledger" {
                assert!(
                    text(rig.root.join("watch.err")).contains("the journal holds a damaged line"),
                    "the damage is what stopped the answer"
                );
            }
            assert!(rig.wire().is_empty(), "{case}: zero keys");
            assert_eq!(
                rig.count("auto-dismiss-reserved"),
                0,
                "{case}: no reservation"
            );
            assert_eq!(rig.count("auto-dismiss"), 0);
            assert!(
                ae::watchdog::human_prompt_class(
                    &rig.tmux(&["capture-pane", "-p", "-t", &rig.pane]),
                    "codex"
                )
                .is_some(),
                "{case}: still named"
            );
        }
    }

    #[test]
    fn unreach_send_lock_moving_frame_changed_proof_and_late_input_hold_escape() {
        for case in ["lock", "panel-moves", "panel-proof", "panel-input"] {
            let mut rig = Rig::new(&format!("ur-{case}"), "codex", "normal");
            old_panel(&rig);
            write(rig.root.join("alternate-frame"), EMPTY);
            let locks = rig.root.join("sessions/.locks");
            fs::create_dir_all(&locks).expect("lock directory");
            let mut held = if case == "lock" {
                Some(
                    ae::store::lock(
                        &locks.join(format!("send-lock-{}", rig.pane.replace('%', "_"))),
                        Duration::ZERO,
                    )
                    .expect("foreign sender"),
                )
            } else {
                write(rig.root.join("wrapper"), case);
                None
            };
            rig.start_stepped();
            match case {
                "panel-input" => {
                    rig.until("fresh client snapshot after reservation", || {
                        rig.root.join("input-checked").is_file()
                    });
                    rig.until("post-reservation client input hold", || {
                        rig.count("auto-dismiss-failed") == 1
                    });
                }
                "panel-proof" => {
                    rig.until_within("the changed start stopping the key", WITNESS_WAIT, || {
                        rig.count("auto-dismiss-failed") == 1
                    });
                }
                "panel-moves" => {
                    rig.until_within(
                        "two captures of the moving panel under the lock",
                        WITNESS_WAIT,
                        || {
                            text(rig.root.join("panel-captures"))
                                .parse::<u32>()
                                .is_ok_and(|captures| captures >= 2)
                        },
                    );
                    rig.prompt_cycle_closed();
                }
                _ => rig.prompt_cycle_closed(),
            }
            assert!(rig.wire().is_empty(), "{case}: zero keys");
            assert_eq!(rig.count("auto-dismiss"), 0);
            if case == "lock" || case == "panel-moves" {
                assert_eq!(
                    rig.count("auto-dismiss-reserved"),
                    0,
                    "{case}: pre-reservation hold"
                );
            }
            if case == "panel-input" {
                assert!(
                    rig.root.join("input-checked").is_file(),
                    "fresh client snapshot was supplied after reservation"
                );
            }
            if case == "lock" {
                // The wrapper logs a capture or a proof while ANY holder has
                // the send lock, so the receipts so far are the foreign
                // sender's cycles. `completed` judges the dismissal's own
                // reads; the stepped watchdog rests until the next step.
                for receipt in ["locked-captures", "locked-proofs"] {
                    let _ = fs::remove_file(rig.root.join(receipt));
                }
                // The foreign sender was all that held the Escape back.
                drop(held.take());
                completed(&rig);
            }
            rig.stop();
            drop(held);
        }
    }

    #[test]
    fn unreach_failed_or_refused_escape_spends_episode_across_daemon_restart() {
        for case in ["remain", "panel-refuse"] {
            let mut rig = Rig::new(
                &format!("ur-{case}"),
                "codex",
                if case == "remain" { "remain" } else { "normal" },
            );
            old_panel(&rig);
            if case == "panel-refuse" {
                write(rig.root.join("wrapper"), case);
            }
            rig.start_stepped();
            rig.until("reserved dismissal fails", || {
                rig.count("auto-dismiss-failed") == 1
            });
            rig.stop();
            rig.start_stepped();
            rig.wait_five_cycles();
            rig.stop();
            assert_eq!(
                rig.count("auto-dismiss-reserved"),
                1,
                "no retry after reservation"
            );
            assert_eq!(rig.count("auto-dismiss-failed"), 1);
            assert_eq!(rig.count("auto-dismiss"), 0);
            assert_eq!(
                rig.wire(),
                if case == "remain" {
                    b"\x1b".as_slice()
                } else {
                    b"".as_slice()
                }
            );
            assert_eq!(
                text(rig.root.join("attempts"))
                    .lines()
                    .filter(|s| *s == "Escape")
                    .count(),
                1,
                "one attempted Escape only"
            );
        }
    }

    #[test]
    fn unreach_remembers_recent_viewer_input_after_detach() {
        let mut rig = Rig::new("ur-detach", "codex", "normal");
        old_panel(&rig);
        rig.tmux(&[
            "set-window-option",
            "-t",
            &rig.pane,
            "window-size",
            "manual",
        ]);
        rig.tmux(&["resize-window", "-t", &rig.pane, "-x", "200", "-y", "50"]);
        let client = super::super::cli::tmux_attached_client(&rig.root.join("sock"), "s")
            .expect("real client");
        wait_for("real client on pane", || {
            rig.tmux(&["list-clients", "-F", "#{client_pid}|#{pane_id}"])
                .contains(&format!("{}|{}", client.id(), rig.pane))
        });
        rig.start_stepped();
        rig.wait_five_cycles();
        drop(client);
        rig.wait_five_cycles();
        assert!(
            rig.wire().is_empty(),
            "detaching does not erase the sixty-second input hold"
        );
        assert_eq!(rig.count("auto-dismiss-reserved"), 0);
    }

    fn start_challenges(rig: &mut Rig) {
        // `watchdog` stamps a one-second interval, and an unstepped daemon
        // sleeps it, so that default stays. This stepped daemon publishes
        // `@ae_agents` and does not sleep the interval. The picker refuses a
        // fact older than two of those intervals. Five cycles stamp the epoch
        // before the pane work, so one second rejects a fact this run just
        // published. The later flag is the product default. Idle nudge stays 1.
        let command = rig.watchdog("1").arg("--interval").arg("60");
        rig.spawn_stepped(command);
    }

    fn unreachable_alerts(rig: &Rig) -> usize {
        rig.events()
            .iter()
            .filter(|e| {
                e.action == "alert"
                    && e.summary
                        .as_deref()
                        .is_some_and(|s| s.starts_with("nudge unreachable/occupied"))
            })
            .count()
    }

    #[test]
    fn unreach_real_watchdog_publishes_one_failure_fact_for_done_and_wait_after_restart() {
        for state in ["done", "blocked"] {
            let mut rig = Rig::new(&format!("ur-once-{state}"), "codex", "normal");
            off(&rig);
            rig.replace_meta("idle_nudge_secs", "1");
            rig.replace_meta("done_confirmations", "2");
            let now = Timestamp::now().epoch();
            append(
                &rig,
                &line(now - 300, "lead", "state", "unreach acceptance", state),
            );
            let action = if state == "done" {
                "done-challenge"
            } else {
                "wait-challenge"
            };
            let summary = if state == "done" {
                "[unconfirmed] confirmation 1/2; refused pre-paste: composer unreadable"
            } else {
                "[unconfirmed] blocked confirmation 1/2; refused pre-paste: composer unreadable"
            };
            for age in [240, 180, 120] {
                append(
                    &rig,
                    &line(now - age, "watchdog", action, summary, "start-one"),
                );
            }
            start_challenges(&mut rig);
            rig.until("first unreachable alert", || unreachable_alerts(&rig) > 0);
            rig.wait_five_cycles();
            rig.stop();
            start_challenges(&mut rig);
            rig.wait_five_cycles();
            assert_eq!(
                unreachable_alerts(&rig),
                1,
                "one episode across cycles and restart: {state}"
            );
            assert!(
                rig.wire().is_empty(),
                "panel has no idle composer, no recovery paste"
            );
            assert_eq!(rig.count(action), 3, "attempt bound is preserved");
            let roster = rig.tmux(&["show-option", "-qv", "-t", "s", "@ae_agents"]);
            let agents = ae::tmux::parse_picker_agents(roster.trim(), Timestamp::now().epoch())
                .expect("actual published roster");
            let seat = agents.iter().find(|a| a.name == "lead").expect("lead fact");
            assert_eq!(
                seat.state, "unreachable",
                "done/wait does not conceal failure: {roster}"
            );
            assert_eq!(seat.mark(), ae::theme::Mark::Stale);
            rig.stop();
            let (code, out, err) = rig.invoke(rig.environment().arg("list"), "unreach-list");
            assert_eq!(code, 0, "list: {err}");
            assert!(
                out.contains("unreachable"),
                "list consumes same standing failure: {out}"
            );
        }
    }
}
include!("unreach_recovery_a1.rs");
include!("unreach_guard_a2.rs");
include!("unreach_restart_a4.rs");

const HOME_TRUST_FOLDER: &str = "/tmp/claude-home-trust-probe";
const HOME_TRUST: &str =
    include_str!("../fixtures/claude-trust/claude-home-trust-2.1.330-default-108x44.txt");
const HOME_TRUST_NARROW: &str =
    include_str!("../fixtures/claude-trust/claude-home-trust-2.1.330-default-80x24.txt");
const HOME_TRUST_HOOKS: &str =
    include_str!("../fixtures/claude-trust/claude-home-trust-2.1.330-hooks-108x44.txt");

fn trustfix_named_without_keys(rig: &mut Rig, case: &str, reason: &[&str]) -> String {
    rig.start_stepped();
    rig.result();
    trustfix_named_after_start(rig, case, reason)
}

/// [`trustfix_named_without_keys`] for a watchdog that already runs and
/// already reached a decision.
fn trustfix_named_after_start(rig: &mut Rig, case: &str, reason: &[&str]) -> String {
    assert!(
        rig.events()
            .iter()
            .all(|event| !event.action.starts_with("auto-trust")),
        "{case}: nothing is reserved, sent, or completed"
    );
    rig.prompt_cycle_closed();
    assert!(rig.wire().is_empty(), "{case}: zero keys");
    let events = rig.events();
    let names: Vec<_> = events
        .iter()
        .filter(|event| event.action == "human-prompt")
        .collect();
    assert_eq!(names.len(), 1, "{case}: one naming");
    let summary = names[0]
        .summary
        .as_deref()
        .unwrap_or_else(|| panic!("{case}: human prompt summary"));
    for words in reason {
        assert!(
            summary.contains(words),
            "{case}: missing {words:?} in {summary:?}"
        );
    }
    assert!(
        text(rig.root.join("notifications")).contains(summary),
        "{case}: the notification carries the same reason as the journal: {summary}"
    );
    summary.to_owned()
}

#[test]
fn trustfix_home_with_the_recorded_default_config_answers_at_both_measured_widths() {
    for (tag, frame, explicit) in [
        ("home-implicit", HOME_TRUST, false),
        ("home-explicit", HOME_TRUST, true),
        ("home-narrow", HOME_TRUST_NARROW, false),
    ] {
        let mut rig = Rig::new(tag, "claude", "normal");
        let home = fs::canonicalize(&rig.root).unwrap_or_else(|why| panic!("watchdog HOME: {why}"));
        let config_home = home.join(".claude");
        fs::create_dir(&config_home).unwrap_or_else(|why| panic!("default config home: {why}"));
        if explicit {
            rig.replace_meta("config_home.main", &config_home.display().to_string());
        } else {
            rig.replace_meta(
                "config_home.main",
                &format!("implicit:{}", config_home.display()),
            );
            rig.replace_meta("config_home_base.main", &home.display().to_string());
        }
        rig.repaint(&frame.replace(HOME_TRUST_FOLDER, &home.display().to_string()));
        rig.start_stepped();
        rig.trusted(b"\x1b[B\r");
        assert_eq!(rig.count("human-prompt"), 0, "{tag}: answer needs no human");
    }
}

#[test]
fn trustfix_home_with_an_alternate_config_answers() {
    for (tag, frame, account) in [
        ("home-work", HOME_TRUST_HOOKS, ".claude-work"),
        ("home-p", HOME_TRUST, ".claude-a"),
    ] {
        let mut rig = Rig::new(tag, "claude", "normal");
        let home = fs::canonicalize(&rig.root).unwrap_or_else(|why| panic!("watchdog HOME: {why}"));
        let config_home = home.join(account);
        fs::create_dir(&config_home).unwrap_or_else(|why| panic!("alternate config home: {why}"));
        fs::create_dir(home.join(".claude"))
            .unwrap_or_else(|why| panic!("default config home: {why}"));
        rig.replace_meta("config_home.main", &config_home.display().to_string());
        rig.repaint(&frame.replace(HOME_TRUST_FOLDER, &home.display().to_string()));
        rig.start_stepped();
        rig.trusted(b"\x1b[B\r");
        assert_eq!(rig.count("human-prompt"), 0, "{tag}: answer needs no human");
    }
}

#[test]
fn trustfix_home_answers_with_or_without_a_config_home_record() {
    for (case, recorded) in [
        ("legacy", None),
        ("unknown", Some("unknown")),
        ("absent", Some("absent")),
        ("invalid", Some("relative/path")),
        ("no-base", Some("implicit")),
        ("other-base", Some("implicit")),
    ] {
        let mut rig = Rig::new(case, "claude", "normal");
        let home = fs::canonicalize(&rig.root).unwrap_or_else(|why| panic!("watchdog HOME: {why}"));
        let config_home = home.join(".claude");
        fs::create_dir(&config_home).unwrap_or_else(|why| panic!("default config home: {why}"));
        if recorded == Some("implicit") {
            rig.replace_meta(
                "config_home.main",
                &format!("implicit:{}", config_home.display()),
            );
        } else if let Some(row) = recorded {
            rig.replace_meta("config_home.main", row);
        }
        if case == "other-base" {
            rig.replace_meta(
                "config_home_base.main",
                &home.join("other").display().to_string(),
            );
        }
        rig.repaint(&HOME_TRUST.replace(HOME_TRUST_FOLDER, &home.display().to_string()));
        rig.start_stepped();
        rig.trusted(b"\x1b[B\r");
        assert_eq!(
            rig.count("human-prompt"),
            0,
            "{case}: answer needs no human"
        );
    }
}

#[test]
fn trustfix_home_with_an_extra_source_names_the_dialog_difference() {
    let mut rig = Rig::new("home-mcp", "claude", "normal");
    let home = fs::canonicalize(&rig.root).unwrap_or_else(|why| panic!("watchdog HOME: {why}"));
    let config_home = home.join(".claude");
    fs::create_dir(&config_home).unwrap_or_else(|why| panic!("default config home: {why}"));
    rig.replace_meta("config_home.main", &config_home.display().to_string());
    let frame = HOME_TRUST_HOOKS
        .replace(HOME_TRUST_FOLDER, &home.display().to_string())
        .replace(
            "Trusting this folder loads .claude/settings.json (runs commands).",
            "Trusting this folder loads .claude/settings.json (runs commands) and .mcp.json.",
        );
    rig.repaint(&frame);
    trustfix_named_without_keys(
        &mut rig,
        "extra .mcp.json source",
        &[
            "folder trust",
            "dialog differs from the measured one",
            ".mcp.json",
        ],
    );
}

#[test]
fn trustfix_home_requires_the_recorded_seat_folder() {
    for (case, matching) in [("matching-seat", true), ("wrong-seat", false)] {
        let mut rig = Rig::new(case, "claude", "normal");
        let watchdog_home =
            fs::canonicalize(&rig.root).unwrap_or_else(|why| panic!("watchdog HOME: {why}"));
        let seat_folder = watchdog_home.join("other");
        let shown = if matching {
            &seat_folder
        } else {
            &watchdog_home
        };
        rig.replace_meta("work_dir.main", &seat_folder.display().to_string());
        rig.repaint(&HOME_TRUST.replace(HOME_TRUST_FOLDER, &shown.display().to_string()));
        if matching {
            rig.start_stepped();
            rig.trusted(b"\x1b[B\r");
            assert_eq!(rig.count("human-prompt"), 0);
        } else {
            trustfix_named_without_keys(&mut rig, case, &["folder trust", "seat's folder"]);
        }
    }
}

#[test]
fn trustfix_home_with_changed_access_text_names_the_difference() {
    let mut rig = Rig::new("home-changed", "claude", "normal");
    let home = fs::canonicalize(&rig.root).unwrap_or_else(|why| panic!("watchdog HOME: {why}"));
    let config_home = home.join(".claude");
    fs::create_dir(&config_home).unwrap_or_else(|why| panic!("default config home: {why}"));
    rig.replace_meta("config_home.main", &config_home.display().to_string());
    let frame = HOME_TRUST
        .replace(HOME_TRUST_FOLDER, &home.display().to_string())
        .replace("read, edit, and execute", "read, edit, and publish");
    rig.repaint(&frame);
    let summary = trustfix_named_without_keys(
        &mut rig,
        "changed access paragraph",
        &[
            "folder trust",
            "dialog differs from the measured one",
            "answer it in the pane",
        ],
    );
    assert!(
        summary.contains("publish")
            || summary.contains("access")
            || summary.contains("paragraph 2"),
        "naming identifies the place that changed: {summary}"
    );
}

#[test]
fn trustfix_non_home_plain_and_measured_settings_dialogs_answer() {
    for (case, captured) in [
        ("project-plain", CLAUDE),
        (
            "project-settings",
            include_str!("../fixtures/dialogseat/claude-2.1.330-settings-only-120x40.txt"),
        ),
        (
            "project-permissions",
            include_str!("../fixtures/dialogseat/claude-2.1.330-settings-80x24.txt"),
        ),
        (
            "project-hooks",
            include_str!("../fixtures/dialogseat/claude-2.1.330-hooks-200x50.txt"),
        ),
    ] {
        let mut rig = Rig::new(case, "claude", "normal");
        let folder = fs::canonicalize(rig.root.join("other"))
            .unwrap_or_else(|why| panic!("project folder: {why}"));
        rig.replace_meta("work_dir.main", &folder.display().to_string());
        let frame = captured
            .replace("/tmp/claude-trust-probe", &folder.display().to_string())
            .replace(
                "/tmp/ae-harness-probe/claude-settings/project",
                &folder.display().to_string(),
            );
        rig.repaint(&frame);
        rig.start_stepped();
        rig.trusted(b"\x1b[B\r");
        assert_eq!(
            rig.count("human-prompt"),
            0,
            "{case}: answer needs no human"
        );
    }
}

#[test]
fn trustfix_measured_claude_settings_dialogs_are_named_when_auto_trust_is_off() {
    for (case, captured) in [
        ("home-hooks-off", HOME_TRUST_HOOKS),
        (
            "project-hooks-off",
            include_str!("../fixtures/dialogseat/claude-2.1.330-hooks-200x50.txt"),
        ),
    ] {
        let mut rig = Rig::new(case, "claude", "normal");
        write(
            rig.root.join("config"),
            "[workspace]\nauto_trust = off\nquota = off\nauto_upgrade = off\ntheme = off\n",
        );
        let folder = fs::canonicalize(&rig.root).unwrap_or_else(|why| panic!("seat folder: {why}"));
        let frame = captured
            .replace(HOME_TRUST_FOLDER, &folder.display().to_string())
            .replace("/tmp/claude-trust-probe", &folder.display().to_string());
        rig.repaint(&frame);
        trustfix_named_without_keys(&mut rig, case, &["folder trust", "hooks"]);
    }
}

#[test]
fn trustfix_home_with_only_the_measured_settings_rows_answers_with_the_default_config() {
    // These rows were measured under a relocated config. Replay that exact
    // text with a default account record to isolate the rule about sources.
    let mut rig = Rig::new("home-default-hooks", "claude", "normal");
    let home = fs::canonicalize(&rig.root).unwrap_or_else(|why| panic!("watchdog HOME: {why}"));
    let config_home = home.join(".claude");
    fs::create_dir(&config_home).unwrap_or_else(|why| panic!("default config home: {why}"));
    rig.replace_meta("config_home.main", &config_home.display().to_string());
    rig.repaint(&HOME_TRUST_HOOKS.replace(HOME_TRUST_FOLDER, &home.display().to_string()));
    rig.start_stepped();
    rig.trusted(b"\x1b[B\r");
    assert_eq!(rig.count("human-prompt"), 0);
}

#[test]
fn trustfix_plain_claude_block_answers_with_an_alternate_config() {
    for (case, account, use_subdir) in [
        ("plain-home-work", ".claude-work", false),
        ("plain-other-p", ".claude-a", true),
    ] {
        let mut rig = Rig::new(case, "claude", "normal");
        let watchdog_home =
            fs::canonicalize(&rig.root).unwrap_or_else(|why| panic!("watchdog HOME: {why}"));
        let folder = if use_subdir {
            watchdog_home.join("other")
        } else {
            watchdog_home
        };
        let config_home = folder.join(account);
        fs::create_dir(&config_home).unwrap_or_else(|why| panic!("alternate config home: {why}"));
        rig.replace_meta("config_home.main", &config_home.display().to_string());
        rig.replace_meta("work_dir.main", &folder.display().to_string());
        rig.repaint(&trustfix_measured_plain_dialog(&folder));
        rig.start_stepped();
        rig.trusted(b"\x1b[B\r");
        assert_eq!(
            rig.count("human-prompt"),
            0,
            "{case}: answer needs no human"
        );
    }
}

#[test]
fn trustfix_home_hooks_answer_once_for_each_new_tool_start() {
    let mut rig = Rig::new("home-hooks-new-start", "claude", "normal");
    let home = fs::canonicalize(&rig.root).unwrap_or_else(|why| panic!("seat folder: {why}"));
    let frame = HOME_TRUST_HOOKS.replace(HOME_TRUST_FOLDER, &home.display().to_string());
    write(rig.root.join("frame"), &frame);
    rig.repaint(&frame);
    rig.start_stepped();
    let keys = b"\x1b[B\r";
    rig.trusted(keys);
    rig.stop();
    rig.repaint(&frame);
    rig.start_stepped();
    rig.named();
    assert_eq!(rig.wire(), keys, "a repeat sighting spends no more keys");
    assert_eq!(rig.count("auto-trust-reserved"), 1);
    rig.stop();

    let old_pid = text(rig.root.join("ready"));
    fs::remove_file(rig.root.join("ready"))
        .unwrap_or_else(|why| panic!("old start receipt: {why}"));
    let command = format!("exec {0}/bin/claude {0}/vendor.pl {0}", rig.root.display());
    rig.tmux(&["respawn-pane", "-k", "-t", &rig.pane, &command]);
    wait_for("distinct tool start", || rig.root.join("ready").is_file());
    assert_ne!(text(rig.root.join("ready")), old_pid);
    rig.start_stepped();
    rig.until("new HOME trust answer", || rig.count("auto-trust") == 2);
    assert_eq!(rig.count("auto-trust-reserved"), 2);
    assert_eq!(rig.wire(), [keys.as_slice(), keys.as_slice()].concat());
}

fn trustfix_measured_plain_dialog(folder: &Path) -> String {
    // Drop the probe shell history before the first rule. Keep the whole dialog.
    CLAUDE
        .lines()
        .skip_while(|row| !row.starts_with('─'))
        .collect::<Vec<_>>()
        .join("\n")
        .replace("/tmp/claude-trust-probe", &folder.display().to_string())
}

#[test]
fn trustfix_measured_project_dialogs_with_mcp_name_the_source_and_send_no_keys() {
    for (case, captured, captured_folder) in [
        (
            "project-mcp-80",
            include_str!("../fixtures/dialogseat/claude-2.1.330-mcp40-80x24.history.txt"),
            " /tmp/claude-trust-probe",
        ),
        (
            "project-mcp-34",
            include_str!("../fixtures/dialogseat/claude-2.1.330-mcp40-34x12.history.txt"),
            " /private/tmp/ae-trust-width.5GRL\n 1i/project",
        ),
    ] {
        let mut rig = Rig::new(case, "claude", "normal");
        // Keep the replacement inside the rule of the 34-column capture.
        let folder = fs::canonicalize("/tmp").unwrap_or_else(|why| panic!("seat folder: {why}"));
        rig.replace_meta("work_dir.main", &folder.display().to_string());
        let frame = captured.replace(captured_folder, &format!(" {}", folder.display()));
        assert_ne!(
            frame, captured,
            "{case}: substitute the measured folder row"
        );
        rig.repaint(&frame);
        trustfix_named_without_keys(
            &mut rig,
            case,
            &[
                "folder trust",
                "dialog differs from the measured one",
                ".mcp.json",
            ],
        );
    }
}

#[test]
fn trustfix_unmeasured_warning_source_combinations_are_named_without_keys() {
    const SETTINGS: &str =
        include_str!("../fixtures/dialogseat/claude-2.1.330-settings-only-120x40.txt");
    const HOOKS: &str = include_str!("../fixtures/dialogseat/claude-2.1.330-hooks-200x50.txt");
    const LOADS: &str = "Trusting this folder loads .claude/settings.json.";
    const LOADS_AND_RUNS: &str =
        "Trusting this folder loads .claude/settings.json (runs commands).";
    for (case, frame, folder, source, replacement) in [
        (
            "runs-without-hooks",
            SETTINGS,
            "/tmp/ae-harness-probe/claude-settings/project",
            LOADS,
            LOADS_AND_RUNS,
        ),
        (
            "hooks-without-runs",
            HOOKS,
            "/tmp/claude-trust-probe",
            LOADS_AND_RUNS,
            LOADS,
        ),
    ] {
        let mut rig = Rig::new(case, "claude", "normal");
        let seat_folder =
            fs::canonicalize("/tmp").unwrap_or_else(|why| panic!("seat folder: {why}"));
        rig.replace_meta("work_dir.main", &seat_folder.display().to_string());
        let changed = frame.replace(source, replacement);
        assert_ne!(changed, frame, "{case}: change the source row only");
        rig.repaint(&changed.replace(folder, &seat_folder.display().to_string()));
        trustfix_named_without_keys(
            &mut rig,
            case,
            &["folder trust", "dialog differs from the measured one"],
        );
    }
}

#[test]
fn trustfix_folder_splits_without_a_measured_wrap_are_named_without_keys() {
    for (case, frame, captured_folder) in [
        (
            "wrap-short-wide",
            include_str!("../fixtures/dialogseat/claude-2.1.330-settings-80x24.txt"),
            " /tmp/claude-trust-probe",
        ),
        (
            "wrap-wrong-column",
            include_str!("../fixtures/dialogseat/claude-2.1.330-settings-40x12.history.txt"),
            " /tmp/ae-dialog-probe/scrubbed-dir/proj\n ect",
        ),
    ] {
        let mut rig = Rig::new(case, "claude", "normal");
        let seat_folder =
            fs::canonicalize("/tmp").unwrap_or_else(|why| panic!("seat folder: {why}"));
        rig.replace_meta("work_dir.main", &seat_folder.display().to_string());
        let shown = seat_folder
            .to_str()
            .unwrap_or_else(|| panic!("setup: UTF-8 folder name"));
        // The fragments concatenate to the true folder, but break far before
        // the measured 40-column wrap and in a wide capture with no wrap.
        let (first, last) = shown.split_at(2);
        let split = format!(" {first}\n {last}");
        let changed = frame.replacen(captured_folder, &split, 1);
        assert_ne!(changed, frame, "{case}: replace the folder rows");
        rig.repaint(&changed);
        trustfix_named_without_keys(
            &mut rig,
            case,
            &[
                "folder trust",
                "dialog differs from the measured one",
                "folder",
            ],
        );
    }
}

/// Owner incident 2026-11-24 16:52Z: a carried reseat of a seat in HOME from
/// one claude config home to another. The fixture does not run the reseat
/// command: it replays the post-reseat state for the same seat and folder (a
/// new profile, config home and launch, and a new tool start with no seed
/// wait) and proves that the watchdog answers its HOME trust dialog at that
/// boundary (R1).
#[test]
fn trustfix_home_answers_again_after_a_carried_reseat_into_another_config_home() {
    let mut rig = Rig::new("home-carried-reseat", "claude", "normal");
    let home = fs::canonicalize(&rig.root).unwrap_or_else(|why| panic!("watchdog HOME: {why}"));
    for account in [".claude", ".claude-work", ".claude-a"] {
        fs::create_dir(home.join(account)).unwrap_or_else(|why| panic!("{account}: {why}"));
    }
    rig.replace_meta("profile.main", "claude-work");
    rig.replace_meta(
        "config_home.main",
        &home.join(".claude-work").display().to_string(),
    );
    let predecessor = HOME_TRUST_HOOKS.replace(HOME_TRUST_FOLDER, &home.display().to_string());
    write(rig.root.join("frame"), &predecessor);
    rig.repaint(&predecessor);
    rig.start_stepped();
    let keys = b"\x1b[B\r";
    rig.trusted(keys);
    rig.stop();

    // The carried reseat: another profile, config home and launch for the same
    // seat, then a new tool process that draws the HOME dialog again.
    rig.replace_meta("profile.main", "claude-a");
    rig.replace_meta(
        "config_home.main",
        &home.join(".claude-a").display().to_string(),
    );
    rig.replace_meta("launch_id.main", "start-two");
    let successor = HOME_TRUST.replace(HOME_TRUST_FOLDER, &home.display().to_string());
    write(rig.root.join("frame"), &successor);
    let old_pid = text(rig.root.join("ready"));
    fs::remove_file(rig.root.join("ready"))
        .unwrap_or_else(|why| panic!("predecessor start receipt: {why}"));
    let command = format!("exec {0}/bin/claude {0}/vendor.pl {0}", rig.root.display());
    rig.tmux(&["respawn-pane", "-k", "-t", &rig.pane, &command]);
    wait_for("successor tool start", || rig.root.join("ready").is_file());
    assert_ne!(text(rig.root.join("ready")), old_pid);
    rig.repaint(&successor);
    rig.start_stepped();
    rig.until("carried reseat answer", || rig.count("auto-trust") == 2);
    assert_eq!(rig.count("auto-trust-reserved"), 2);
    assert_eq!(rig.wire(), [keys.as_slice(), keys.as_slice()].concat());
    assert_eq!(rig.count("human-prompt"), 0, "the successor needs no human");
}

/// trustfix survivor: a block the watchdog found due but the answerer then
/// declined (here the folder changed before the first key) is named with the
/// answerer's reason, in the journal and in the notification alike.
#[test]
fn trustfix_a_block_the_answerer_declines_is_named_with_its_reason() {
    let mut rig = Rig::new("declined-reason", "claude", "normal");
    let folder = fs::canonicalize(&rig.root)
        .expect("fixture folder")
        .display()
        .to_string();
    let other = fs::canonicalize(rig.root.join("other"))
        .expect("other folder")
        .display()
        .to_string();
    write(
        rig.root.join("declined-frame"),
        text(rig.root.join("frame")).replace(&folder, &other),
    );
    write(
        rig.root.join("guard-lock"),
        rig.root
            .join("sessions/.locks")
            .join(format!("send-lock-{}", rig.pane.replace('%', "_")))
            .display()
            .to_string(),
    );
    write(rig.root.join("wrapper"), "decline");
    rig.start_stepped();
    rig.named();
    rig.stop();
    let events = rig.events();
    let named: Vec<_> = events
        .iter()
        .filter(|event| event.action == "human-prompt")
        .collect();
    assert_eq!(named.len(), 1, "one naming");
    let summary = named[0].summary.as_deref().unwrap_or_default();
    assert!(
        summary.contains("auto_trust did not answer: the modal names ")
            && summary.contains("not the seat's folder"),
        "the naming carries the answerer's reason: {summary}"
    );
    assert!(
        text(rig.root.join("notifications")).contains(summary),
        "the notification carries the same reason: {summary}"
    );
    assert!(rig.wire().is_empty(), "no key on a declined proof");
}
// Frozen acceptance addendum for the compact claude folder-trust layout.
// Include at EOF of tests/it/autotrust_spec.rs (after the existing tests, so
// `Rig`, `text`, `write` and `wait_for` are in scope).
//
// The vendor is still the one fake native perl process; the frames are the
// real 2.1.332 39-column captures (see tests/fixtures/trustcompact/README.md).

const TRUSTCOMPACT_PLAIN: &str =
    include_str!("../fixtures/trustcompact/claude-compact-plain-39.txt");
const TRUSTCOMPACT_HOME: &str =
    include_str!("../fixtures/trustcompact/claude-compact-home-default-39.txt");
const TRUSTCOMPACT_HOME_HOOKS: &str =
    include_str!("../fixtures/trustcompact/claude-compact-home-hooks-39.txt");
const TRUSTCOMPACT_SETTINGS: &str =
    include_str!("../fixtures/trustcompact/claude-compact-settings-permissions-39.txt");

/// Put a short real folder on the drawn row: the 39-column rule cannot cover a
/// wrapped scratch path, and `prove` canonicalizes the drawn folder.
fn trustcompact_short_folder(frame: &str) -> String {
    frame
        .replace("/tmp/claude-home-trust-probe", "/tmp")
        .replace("/tmp/claude-trust-probe", "/tmp")
}

/// The shared `Rig::trusted` pins the rig root in the completion summary; these
/// tests record `/tmp`, so the correct summary is `trusted <canonical /tmp> for
/// lead (claude)`. Addendum-only, no `Rig` change: one completion, the same
/// keys, one reservation-key-completion order with one episode reference, and
/// one target-less watchdog chat receipt.
fn trustcompact_trusted(rig: &Rig, expected: &[u8]) {
    rig.result();
    // The watchdog appends its separate chat receipt after the auto-trust
    // record; wait for it as `Rig::trusted` does, so the receipt assertion
    // cannot race.
    rig.until("completed trust chat receipt", || {
        rig.events().iter().any(|event| {
            event.action == "chat"
                && event.actor == "watchdog"
                && event.target.is_none()
                && event
                    .summary
                    .as_deref()
                    .is_some_and(|summary| summary.contains("trusted"))
        })
    });
    assert_eq!(
        rig.count("auto-trust"),
        1,
        "one completion: {}",
        text(rig.root.join("watch.err"))
    );
    assert_eq!(rig.wire(), expected, "only the measured keys");
    let events = rig.events();
    let at = |action: &str| {
        events
            .iter()
            .position(|event| event.action == action)
            .unwrap_or_else(|| panic!("{action} record"))
    };
    let (reserved, key, done) = (
        at("auto-trust-reserved"),
        at("auto-trust-key"),
        at("auto-trust"),
    );
    assert!(
        reserved < key && key < done,
        "reservation, key and completion order"
    );
    let reference = events[reserved].reference.clone();
    assert!(reference.is_some(), "one episode reference");
    for index in [key, done] {
        assert_eq!(
            events[index].reference, reference,
            "the key and completion carry the reservation reference"
        );
    }
    let folder = fs::canonicalize("/tmp").expect("canonical /tmp");
    let summary = format!("trusted {} for lead (claude)", folder.display());
    assert_eq!(
        events[done].summary.as_deref(),
        Some(summary.as_str()),
        "the seat's recorded folder, never the rig root"
    );
    let receipts = events
        .iter()
        .filter(|event| {
            event.action == "chat"
                && event.actor == "watchdog"
                && event.target.is_none()
                && event
                    .summary
                    .as_deref()
                    .is_some_and(|text| text.contains("trusted"))
        })
        .count();
    assert_eq!(receipts, 1, "one target-less watchdog chat receipt");
}

/// One measured variant, two layouts, one answer: the same one arrow and
/// Enter, the same one durable reservation, the same one completion, and no
/// human-prompt naming for a landed answer. The compact layout is not a second
/// answer path; it is the same block read by the same owner.
#[test]
fn trustcompact_a_compact_block_is_answered_exactly_like_the_spaced_one() {
    for (label, spaced, compact) in [
        (
            "plain",
            include_str!("../fixtures/claude-trust/claude-trust-modal-2.1.322-80x24.txt"),
            TRUSTCOMPACT_PLAIN,
        ),
        (
            "home",
            include_str!("../fixtures/claude-trust/claude-home-trust-2.1.330-default-80x24.txt"),
            TRUSTCOMPACT_HOME,
        ),
        (
            "homehooks",
            include_str!("../fixtures/claude-trust/claude-home-trust-2.1.330-hooks-108x44.txt"),
            TRUSTCOMPACT_HOME_HOOKS,
        ),
        (
            "settings",
            include_str!("../fixtures/dialogseat/claude-2.1.330-settings-80x24.txt"),
            TRUSTCOMPACT_SETTINGS,
        ),
    ] {
        for (layout, source) in [("spaced", spaced), ("compact", compact)] {
            let mut rig = Rig::new(&format!("tc-{label}-{layout}"), "claude", "normal");
            rig.replace_meta("work_dir.main", "/tmp");
            let frame = trustcompact_short_folder(source);
            write(rig.root.join("frame"), &frame);
            rig.repaint(&frame);
            rig.start_stepped();
            trustcompact_trusted(&rig, b"\x1b[B\r");
            assert_eq!(
                rig.count("auto-trust-reserved"),
                1,
                "{label}/{layout}: one answer per tool start"
            );
            assert_eq!(
                rig.count("human-prompt"),
                0,
                "{label}/{layout}: a landed answer is not named"
            );
            rig.stop();
        }
    }
}

/// A spent start on a compact block is named with the existing reason and gets
/// no second key, and a compact block for another folder is named with the
/// folder proof's own words and gets no key at all.
#[test]
fn trustcompact_compact_once_per_start_and_foreign_folder_never_get_a_second_key() {
    let mut rig = Rig::new("tc-once", "claude", "normal");
    rig.replace_meta("work_dir.main", "/tmp");
    let frame = trustcompact_short_folder(TRUSTCOMPACT_HOME_HOOKS);
    write(rig.root.join("frame"), &frame);
    rig.repaint(&frame);
    rig.start_stepped();
    trustcompact_trusted(&rig, b"\x1b[B\r");
    rig.repaint(&frame);
    rig.named();
    assert_eq!(
        rig.wire(),
        b"\x1b[B\r",
        "a spent start sends no new keys; the drained wire is the first Down+Enter"
    );
    assert_eq!(rig.count("auto-trust-reserved"), 1, "no second reservation");
    assert_eq!(rig.count("auto-trust"), 1, "no second completion");
    let named = rig
        .events()
        .into_iter()
        .find(|event| event.action == "human-prompt")
        .expect("the spent start is named");
    assert!(
        named
            .summary
            .unwrap_or_default()
            .contains("this tool start was already tried once"),
        "the naming carries the existing spent-start reason"
    );
    rig.stop();

    let mut rig = Rig::new("tc-foreign", "claude", "normal");
    let frame = trustcompact_short_folder(TRUSTCOMPACT_HOME_HOOKS);
    write(rig.root.join("frame"), &frame);
    rig.repaint(&frame);
    rig.start_stepped();
    rig.named();
    assert!(
        rig.wire().is_empty(),
        "a compact block for another folder gets no key"
    );
    assert_eq!(
        rig.count("auto-trust-reserved"),
        0,
        "no reservation for a foreign folder"
    );
    assert_eq!(rig.count("auto-trust"), 0, "no completion");
    let named = rig
        .events()
        .into_iter()
        .find(|event| event.action == "human-prompt")
        .expect("the foreign folder is named");
    let summary = named.summary.unwrap_or_default();
    assert!(
        summary.contains("the modal names /tmp, not the seat's folder"),
        "the compact block reaches the folder proof, not a paragraph diff: {summary}"
    );
    rig.stop();

    let mut rig = Rig::new("tc-truncated", "claude", "normal");
    rig.replace_meta("work_dir.main", "/tmp");
    let frame = TRUSTCOMPACT_HOME_HOOKS
        .replace("/tmp/claude-home-trust-probe", "/tmp/claude-home-trust-pro");
    write(rig.root.join("frame"), &frame);
    rig.repaint(&frame);
    rig.start_stepped();
    rig.named();
    assert!(rig.wire().is_empty(), "a truncated folder gets no key");
    assert_eq!(
        rig.count("auto-trust-reserved"),
        0,
        "no reservation for a truncated folder"
    );
    let named = rig
        .events()
        .into_iter()
        .find(|event| event.action == "human-prompt")
        .expect("the truncated folder is named");
    let summary = named.summary.unwrap_or_default();
    assert!(
        summary.contains("the drawn folder is gone"),
        "a truncated folder fails the canonical proof: {summary}"
    );
    rig.stop();
}
// Frozen acceptance addendum for trustcompact-B: the five-minute chat line.
// Install at EOF of tests/it/autotrust_spec.rs, AFTER the trustcompact rig
// addendum. The `Rig` and its fake vendor are the existing ones; the journal,
// the real stepped daemon and the real tmux are the production path.
//
// The line hangs on the per-cycle state of a standing episode, never on the
// one-shot `human-prompt` naming Emit. The tests seed a naming in the journal,
// start the real daemon, and apply only what its own cycles do.

use std::io::Write as _;

use ae::time::Timestamp;

const HELDPROMPT_SUMMARY: &str = "Quick safety check: Is this a project you created or one you trust? \u{2014} press: Enter to confirm \u{b7} Esc to cancel \u{2014} folder trust \u{2014} attach to review and answer it";
const HELDPROMPT_SECOND: &str = "Quick safety check: Is this a project you created or one you trust? \u{2014} press: Enter to confirm \u{b7} Esc to cancel \u{2014} folder trust: dialog differs from the measured one; attach to answer it in the pane";

/// Append one watchdog record to the session journal. `age` seconds before
/// now; the seat is the Rig's `lead/main` of session `s`.
fn heldprompt_seed(rig: &Rig, age: i64, action: &str, summary: &str) {
    let ts = Timestamp::from_epoch(Timestamp::now().epoch() - age);
    let line = format!(
        r#"{{"ts":"{ts}","actor":"watchdog","action":"{action}","target":"lead","actor_session":"s","summary":"{summary}"}}"#
    );
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(rig.dir.join("events.jsonl"))
        .expect("fixture journal");
    writeln!(file, "{line}").expect("fixture journal line");
}

/// The daemon's own cycle receipts, written by the real tmux wrapper on each
/// successful `@ae_agents` publication.
fn heldprompt_published(rig: &Rig) -> usize {
    text(rig.root.join("published-cycles"))
        .lines()
        .filter(|line| *line == "published")
        .count()
}

/// Step the real daemon exactly one cycle.
fn heldprompt_step(rig: &Rig) {
    let before = heldprompt_published(rig);
    rig.until_within("one watchdog cycle", Duration::from_secs(10), || {
        heldprompt_published(rig) > before
    });
}

/// A prompt ae does NOT answer: `auto_trust = off`, so the measured block
/// stands and only the naming/chat paths can act.
fn heldprompt_rig(tag: &str) -> Rig {
    let rig = Rig::new(tag, "claude", "normal");
    write(
        rig.root.join("config"),
        "[workspace]\nauto_trust = off\nquota = off\nauto_upgrade = off\ntheme = off\nmotion = off\n",
    );
    rig
}

/// A pass-through tmux that can refuse the daemon's captures, plus the same
/// `@ae_agents` publication receipt the shared wrapper writes.
fn heldprompt_install_wrapper(rig: &Rig) {
    let path = std::env::var_os("PATH").expect("PATH");
    let real = std::env::split_paths(&path)
        .map(|dir| dir.join("tmux"))
        .find(|path| path.is_absolute() && path.is_file())
        .expect("real tmux");
    let root = rig.root.display();
    let real = real.display();
    let script = format!(
        "#!/bin/sh\nroot='{root}'\nreal='{real}'\n\
         if [ -e \"$root/no-capture\" ]; then\n\
           for arg in \"$@\"; do\n\
             if [ \"$arg\" = capture-pane ]; then exit 1; fi\n\
           done\n\
         fi\n\
         \"$real\" \"$@\"\nstatus=$?\n\
         case \" $* \" in\n\
           *\" @ae_agents \"*) if [ \"$status\" -eq 0 ]; then echo published >> \"$root/published-cycles\"; fi ;;\n\
         esac\n\
         exit \"$status\"\n"
    );
    let node = rig.root.join("bin/tmux");
    write(&node, script);
    fs::set_permissions(&node, fs::Permissions::from_mode(0o755)).expect("wrapper mode");
    crate::warm::script(&node);
}

/// One named prompt, 301 s old, on a live seat: exactly one target-less
/// `watchdog` chat line in the seat's words, no second Notify, no console
/// writer, and no second line after a daemon restart.
#[test]
fn heldprompt_a_named_prompt_at_three_hundred_seconds_writes_one_chat_line() {
    let mut rig = heldprompt_rig("held-due");
    heldprompt_seed(&rig, 301, "human-prompt", HELDPROMPT_SUMMARY);
    rig.start_stepped();
    rig.until_within("five-minute line", Duration::from_secs(10), || {
        rig.count("chat") > 0
    });
    assert_eq!(rig.count("chat"), 1, "one line for one episode");
    let chat = rig
        .events()
        .into_iter()
        .find(|event| event.action == "chat")
        .expect("the five-minute line");
    assert_eq!(chat.actor, "watchdog");
    assert_eq!(chat.target, None, "the line is for the human, not a seat");
    assert_eq!(
        chat.summary.unwrap_or_default(),
        format!("lead is waiting for you: {HELDPROMPT_SUMMARY}")
    );
    assert!(
        !text(rig.root.join("notifications")).contains("waiting for you"),
        "the line adds no second Notify"
    );
    assert!(
        !rig.dir.join(".console-writer.lock").exists(),
        "the line is a journal record, not a chat submission"
    );

    rig.stop();
    rig.start_stepped();
    heldprompt_step(&rig);
    assert_eq!(
        rig.count("chat"),
        1,
        "a fresh daemon reads the same age from the journal and repeats nothing"
    );
    rig.stop();
}

/// Before 300 s writes nothing; after the real cycles cross 300 s the same
/// episode is due and writes once. The boundary is the clock, not a cycle
/// count. The seed is 290 s so two startup/step cycles and the sleep cannot
/// cross the boundary before the first assertion.
#[test]
fn heldprompt_a_prompt_before_three_hundred_seconds_is_silent_until_due() {
    let mut rig = heldprompt_rig("held-early");
    heldprompt_seed(&rig, 290, "human-prompt", HELDPROMPT_SUMMARY);
    rig.start_stepped();
    heldprompt_step(&rig);
    assert_eq!(rig.count("chat"), 0, "under 300 s is not five minutes");
    std::thread::sleep(Duration::from_secs(6));
    rig.until_within("the line at 300 s", Duration::from_secs(10), || {
        rig.count("chat") > 0
    });
    assert_eq!(rig.count("chat"), 1);
    rig.stop();
}

/// A prompt cleared before its five minutes writes nothing.
#[test]
fn heldprompt_a_cleared_prompt_is_silent() {
    let mut rig = heldprompt_rig("held-cleared");
    heldprompt_seed(&rig, 400, "human-prompt", HELDPROMPT_SUMMARY);
    heldprompt_seed(
        &rig,
        350,
        "human-prompt-cleared",
        "the human-only prompt is gone from the pane",
    );
    rig.start_stepped();
    heldprompt_step(&rig);
    assert_eq!(
        rig.count("chat"),
        0,
        "a prompt cleared before five minutes writes no line"
    );
    rig.stop();
}

/// A clear ends the episode; a naming after it is a new episode and is owed
/// its own line, with its own naming words.
#[test]
fn heldprompt_a_new_episode_writes_again() {
    let mut rig = heldprompt_rig("held-episode");
    heldprompt_seed(&rig, 400, "human-prompt", HELDPROMPT_SUMMARY);
    heldprompt_seed(
        &rig,
        350,
        "human-prompt-cleared",
        "the human-only prompt is gone from the pane",
    );
    heldprompt_seed(&rig, 301, "human-prompt", HELDPROMPT_SUMMARY);
    rig.start_stepped();
    rig.until_within("the new episode line", Duration::from_secs(10), || {
        rig.count("chat") == 1
    });
    assert_eq!(rig.count("chat"), 1);

    heldprompt_seed(
        &rig,
        0,
        "human-prompt-cleared",
        "the human-only prompt is gone from the pane",
    );
    heldprompt_seed(&rig, 301, "human-prompt", HELDPROMPT_SECOND);
    rig.until_within("the next episode line", Duration::from_secs(10), || {
        rig.count("chat") == 2
    });
    let chats: Vec<String> = rig
        .events()
        .into_iter()
        .filter(|event| event.action == "chat")
        .filter_map(|event| event.summary)
        .collect();
    assert_eq!(
        chats.len(),
        2,
        "a clear ends the episode and the next one is owed"
    );
    assert!(
        chats[1].contains(HELDPROMPT_SECOND),
        "the second line carries its own naming words: {}",
        chats[1]
    );
    rig.stop();
}

/// A dead seat and an unreadable capture write nothing; the unreadable cycle
/// does not reset the age, so the line still lands when the capture recovers.
#[test]
fn heldprompt_a_dead_seat_or_unreadable_capture_never_fires_and_keeps_the_age() {
    let mut rig = heldprompt_rig("held-dead");
    heldprompt_seed(&rig, 301, "human-prompt", HELDPROMPT_SUMMARY);
    rig.tmux(&["respawn-pane", "-k", "-t", &rig.pane, "/bin/sh"]);
    rig.start_stepped();
    heldprompt_step(&rig);
    heldprompt_step(&rig);
    assert_eq!(rig.count("chat"), 0, "a dead seat writes no line");
    rig.stop();

    let mut rig = heldprompt_rig("held-unreadable");
    heldprompt_seed(&rig, 301, "human-prompt", HELDPROMPT_SUMMARY);
    heldprompt_install_wrapper(&rig);
    write(rig.root.join("no-capture"), "");
    rig.start_stepped();
    heldprompt_step(&rig);
    assert_eq!(
        rig.count("chat"),
        0,
        "an unreadable capture neither fires nor resets"
    );
    fs::remove_file(rig.root.join("no-capture")).expect("restore capture");
    rig.until_within("the line after recovery", Duration::from_secs(10), || {
        rig.count("chat") > 0
    });
    assert_eq!(
        rig.count("chat"),
        1,
        "the age survived the unreadable cycle"
    );
    rig.stop();
}

/// No naming, no line: ae never chats about a prompt it never named.
#[test]
fn heldprompt_a_prompt_without_a_naming_never_writes() {
    let mut rig = heldprompt_rig("held-unnamed");
    rig.start_stepped();
    rig.wait_five_cycles();
    assert_eq!(rig.count("chat"), 0, "no naming, no five-minute line");
    rig.stop();
}

// A folder longer than its row. claude 2.1.332 cuts it at the frame width less
// two cells and drops a space at a wrap point, so a frame alone never names it:
// a joined folder is answered only while claude provably stands in it (lead
// ruling 2026-12-05). Frames: the measured captures, redrawn for the rig's own
// folder at the measured cut.

const WRAP_PLAIN: &str =
    include_str!("../fixtures/claude-trust/claude-trust-longpath-2.1.332-80x24.txt");
const WRAP_SETTINGS: &str =
    include_str!("../fixtures/claude-trust/claude-trust-longpath-settings-2.1.332-80x24.txt");
const WRAP_PLAIN_REFUSAL: &str = "the folder row is not one row under \"Accessing workspace:\"";
const WRAP_SETTINGS_REFUSAL: &str = "the folder rows are not one wrapped path";
/// The cells of a folder row at 80 columns.
const WRAP_CUT: usize = 78;

/// `captured` with its folder rows replaced by `folder`, cut every
/// [`WRAP_CUT`] cells behind the one-cell indent.
fn trustwrap_dialog(captured: &str, folder: &str) -> String {
    let rows: Vec<&str> = captured.lines().collect();
    let head = rows
        .iter()
        .position(|row| row.trim() == "Accessing workspace:")
        .expect("setup: heading");
    let ask = rows
        .iter()
        .position(|row| row.trim_start().starts_with("Quick safety check:"))
        .expect("setup: question");
    let filled: Vec<usize> = (head + 1..ask)
        .filter(|&at| !rows[at].trim().is_empty())
        .collect();
    let (first, last) = (filled[0], filled[filled.len() - 1]);
    assert!(filled.len() > 1, "setup: the capture is wrapped");
    assert!(folder.is_ascii(), "setup: an ASCII folder: {folder}");
    let cut: Vec<String> = folder
        .as_bytes()
        .chunks(WRAP_CUT)
        .map(|row| format!(" {}", String::from_utf8_lossy(row)))
        .collect();
    assert!(cut.len() > 1, "setup: the folder wraps: {folder}");
    rows[..first]
        .iter()
        .map(|row| (*row).to_owned())
        .chain(cut)
        .chain(rows[last + 1..].iter().map(|row| (*row).to_owned()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A seat folder under the rig's root that wraps, and a wrap point inside its
/// last component: the folder, and the same name with a space at that point,
/// which claude draws as the very same rows.
fn trustwrap_folders(rig: &Rig) -> (String, String) {
    let root = fs::canonicalize(&rig.root).unwrap_or_else(|why| panic!("setup: root: {why}"));
    let root = root.to_str().expect("setup: UTF-8 root");
    assert!(!root.contains(' '), "setup: a root without spaces: {root}");
    let point = ((root.len() + 1) / WRAP_CUT + 1) * WRAP_CUT;
    let folder = format!("{root}/{}", "n".repeat(point + 20 - root.len() - 1));
    let lookalike = format!("{} {}", &folder[..point], &folder[point..]);
    for made in [&folder, &lookalike] {
        fs::create_dir(made).unwrap_or_else(|why| panic!("setup: {made}: {why}"));
    }
    (folder, lookalike)
}

/// Restart the seat's claude standing in `cwd` and drawing `frame`: as the
/// pane's own process, or `behind` a shell that stays the pane's foreground
/// process-group leader.
fn trustwrap_stand(rig: &Rig, cwd: &str, frame: &str, behind: bool) {
    write(rig.root.join("frame"), frame);
    fs::remove_file(rig.root.join("ready")).unwrap_or_else(|why| panic!("old start: {why}"));
    let claude = format!("{0}/bin/claude {0}/vendor.pl {0}", rig.root.display());
    let command = if behind {
        format!("sh -c '{claude}; true'")
    } else {
        format!("exec {claude}")
    };
    rig.tmux(&["respawn-pane", "-k", "-c", cwd, "-t", &rig.pane, &command]);
    wait_for("claude stands", || rig.root.join("ready").is_file());
}

/// A rig whose seat records the wrapping folder.
fn trustwrap_rig(tag: &str) -> (Rig, String, String) {
    let rig = Rig::new(tag, "claude", "normal");
    let (folder, lookalike) = trustwrap_folders(&rig);
    rig.replace_meta("work_dir.main", &folder);
    (rig, folder, lookalike)
}

#[test]
fn trustwrap_a_wrapped_folder_claude_stands_in_is_answered() {
    for (tag, captured) in [("wrap-plain", WRAP_PLAIN), ("wrap-settings", WRAP_SETTINGS)] {
        let (mut rig, folder, _) = trustwrap_rig(tag);
        trustwrap_stand(&rig, &folder, &trustwrap_dialog(captured, &folder), false);
        rig.start_stepped();
        rig.trusted(b"\x1b[B\r");
        assert_eq!(rig.count("auto-trust-reserved"), 1, "{tag}");
        assert_eq!(
            rig.count("human-prompt"),
            0,
            "{tag}: a landed answer is not named"
        );
    }
}

/// One drawn frame and one seat folder; only where claude stands differs. The
/// rows are the ones claude also draws in the folder with a space at the cut
/// (measured: `claude-trust-wordbreak-fullrow-2.1.332-80x24.txt`), so that
/// start gets no key and the start in the seat folder is answered.
#[test]
fn trustwrap_one_frame_and_seat_answer_only_a_claude_standing_in_the_seat_folder() {
    let (mut rig, folder, lookalike) = trustwrap_rig("wrap-collide");
    let frame = trustwrap_dialog(WRAP_PLAIN, &folder);

    trustwrap_stand(&rig, &lookalike, &frame, false);
    trustfix_named_without_keys(
        &mut rig,
        "the look-alike start",
        &["folder trust", WRAP_PLAIN_REFUSAL],
    );
    assert_eq!(rig.count("auto-trust-reserved"), 0, "nothing is spent");

    trustwrap_stand(&rig, &folder, &frame, false);
    rig.until("the seat folder's start answered", || {
        rig.count("auto-trust") == 1
    });
    assert_eq!(rig.wire(), b"\x1b[B\r", "one arrow and one Enter");
}

/// Linux tmux answers a pane's directory with the session leader's when it
/// cannot read the foreground leader's. Here a shell in the seat folder leads
/// the session and a claude the kernel will not show stands in the look-alike:
/// tmux names the seat folder, and no key is sent.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn trustwrap_a_claude_the_kernel_will_not_show_gets_no_key() {
    let (mut rig, folder, lookalike) = trustwrap_rig("wrap-undumpable");
    write(rig.root.join("undumpable"), "yes");
    write(
        rig.root.join("frame"),
        trustwrap_dialog(WRAP_PLAIN, &folder),
    );
    fs::remove_file(rig.root.join("ready")).unwrap_or_else(|why| panic!("old start: {why}"));
    let root = rig.root.display().to_string();
    let job = format!(
        "exec bash --norc --noprofile -c 'set -m; (cd \"{lookalike}\" && exec {root}/bin/claude {root}/vendor.pl {root}); true'"
    );
    rig.tmux(&["respawn-pane", "-k", "-c", &folder, "-t", &rig.pane, &job]);
    wait_for("claude stands", || rig.root.join("ready").is_file());
    let pid = text(rig.root.join("ready"));
    assert!(
        fs::read_link(format!("/proc/{pid}/cwd")).is_err(),
        "setup: the kernel hides claude's directory"
    );
    assert_eq!(
        rig.tmux(&[
            "display-message",
            "-p",
            "-t",
            &rig.pane,
            "#{pane_current_path}"
        ])
        .trim_end_matches('\n'),
        folder,
        "setup: tmux answers with the session leader's directory"
    );
    // One host hides this claude from `ps` as well, another only its
    // directory. The seam lists it on both, anchored to its real start and to
    // the pane shell's real foreground row, so the directory proof is the
    // gate that refuses everywhere.
    let pane_pid = hiddenfront_pane_pid(&rig);
    let front = ps_row(&real_ps(), &pane_pid);
    assert_eq!(
        front.get(1),
        Some(&pid),
        "setup: claude leads the pane's foreground group: {front:?}"
    );
    let tty = front.get(2).cloned().unwrap_or_default();
    install_ps_seam(
        &rig.root.join("bin"),
        &[],
        &[format!("{pid} {pane_pid} {tty} claude")],
    );
    trustfix_named_without_keys(
        &mut rig,
        "a hidden claude",
        &["folder trust", WRAP_PLAIN_REFUSAL],
    );
}

/// A `ps` in front of the real one that shows a table the kernel restricts.
/// Each pid in `ps-hide` beside it is missing from every listing and unknown
/// to `-p`. Each `<pid> <ppid> <tty> <comm>` row of `ps-supply` is listed in
/// its place and answers the foreground question as a host that shows the
/// process does. Every other question goes to the real `ps`.
#[cfg(target_os = "linux")]
const PS_SEAM: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
my ($real, $dir) = ('__REAL__', '__DIR__');
sub rows {
    open(my $f, '<', shift) or return ();
    return grep { /\S/ } map { (my $l = $_) =~ s/\s+\z//; $l } <$f>;
}
my %hide = map { $_ => 1 } rows("$dir/ps-hide");
my %supply = map { my @w = split ' '; ($w[0] => \@w) } rows("$dir/ps-supply");
my %flag;
for my $at (0 .. $#ARGV - 1) {
    $flag{$ARGV[$at]} = $ARGV[$at + 1] if $ARGV[$at] eq '-o' || $ARGV[$at] eq '-p';
}
my $format = $flag{'-o'} // '';
if (defined(my $pid = $flag{'-p'})) {
    exit 1 if $hide{$pid};
    if ((my $row = $supply{$pid}) && $format eq 'pgid=,tpgid=,tty=') {
        print "$pid $pid $row->[2]\n";
        exit 0;
    }
    exec { $real } $real, @ARGV;
    die "ps: $!";
}
open(my $ps, '-|', $real, @ARGV) or die "ps: $!";
my @listed = <$ps>;
close($ps);
my $rc = $? >> 8;
for my $row (@listed) {
    my ($pid) = $row =~ /^\s*(\d+)/;
    print $row unless defined $pid && ($hide{$pid} || $supply{$pid});
}
for my $row (values %supply) {
    my ($pid, $ppid, undef, $comm) = @$row;
    print $format =~ /stat=/ ? "$pid $ppid S+ $comm\n" : "$pid $ppid $comm\n";
}
exit $rc;
"#;

/// The real `ps`: the first one on this test's own `PATH`.
#[cfg(target_os = "linux")]
pub(crate) fn real_ps() -> PathBuf {
    std::env::var_os("PATH")
        .and_then(|path| {
            std::env::split_paths(&path)
                .map(|dir| dir.join("ps"))
                .find(|ps| ps.is_file())
        })
        .unwrap_or_else(|| panic!("setup: no ps on PATH"))
}

/// Install [`PS_SEAM`] as `<bin>/ps` and warm it, as [`write_ps_seam`] writes it.
#[cfg(target_os = "linux")]
fn install_ps_seam(bin: &Path, hide: &[u32], supply: &[String]) {
    crate::warm::script(&write_ps_seam(bin, hide, supply));
}

/// Write [`PS_SEAM`] as `<bin>/ps`, in front of [`real_ps`] for a command
/// whose `PATH` starts with `bin`, hiding `hide` and listing `supply`, and
/// return its path. It runs nothing: each caller warms the script in its own
/// file, so no shared helper starts a process.
#[cfg(target_os = "linux")]
pub(crate) fn write_ps_seam(bin: &Path, hide: &[u32], supply: &[String]) -> PathBuf {
    let lines = |rows: Vec<String>| {
        rows.iter()
            .flat_map(|row| [row.as_str(), "\n"])
            .collect::<String>()
    };
    write(
        bin.join("ps-hide"),
        lines(hide.iter().map(u32::to_string).collect()),
    );
    write(bin.join("ps-supply"), lines(supply.to_vec()));
    let script = PS_SEAM
        .replace("__REAL__", &real_ps().display().to_string())
        .replace("__DIR__", &bin.display().to_string());
    let path = bin.join("ps");
    write(&path, script);
    assert!(fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).is_ok());
    path
}

/// What `ps` prints for one process's group, its terminal's foreground group
/// and that terminal, word by word.
#[cfg(target_os = "linux")]
fn ps_row(ps: &Path, pid: &str) -> Vec<String> {
    let out = super::cli::helper(ps)
        .args(["-o", "pgid=,tpgid=,tty=", "-p", pid])
        .output()
        .unwrap_or_else(|why| panic!("setup: {}: {why}", ps.display()));
    assert!(out.status.success(), "setup: ps has a row for {pid}");
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

/// The pids `ps -A` lists, as the plain snapshot asks for them.
#[cfg(target_os = "linux")]
fn ps_listed(ps: &Path) -> Vec<String> {
    let out = super::cli::helper(ps)
        .args(["-A", "-o", "pid=,ppid=,comm="])
        .output()
        .unwrap_or_else(|why| panic!("setup: {}: {why}", ps.display()));
    assert!(out.status.success(), "setup: ps lists the table");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|row| row.split_whitespace().next().map(str::to_owned))
        .collect()
}

/// The pane's root process, as tmux names it.
#[cfg(target_os = "linux")]
fn hiddenfront_pane_pid(rig: &Rig) -> String {
    rig.tmux(&["display-message", "-p", "-t", &rig.pane, "#{pane_pid}"])
        .trim()
        .to_owned()
}

/// Whether the journal holds the watchdog's dead verdict.
#[cfg(target_os = "linux")]
fn hiddenfront_dead(rig: &Rig) -> bool {
    rig.events().iter().any(|event| {
        event.action == "alert"
            && event
                .summary
                .as_deref()
                .is_some_and(|summary| summary.contains("dropped to shell"))
    })
}

/// Where the kernel hides a process from its reader (`ProtectProc=invisible`,
/// `hidepid`), tmux names the pane's shell as its command and `ps` lists
/// neither the tool nor pid 1, while the shell's own row still names the
/// tool's group as its terminal's foreground. That claude is running: it is
/// not read dead, gets no key, and its trust block is named once.
#[cfg(target_os = "linux")]
#[test]
fn hiddenfront_a_claude_the_process_table_hides_is_named_not_dead() {
    let mut rig = Rig::new("hidden-front", "claude", "normal");
    write(rig.root.join("argv0"), "bash");
    fs::remove_file(rig.root.join("ready")).unwrap_or_else(|why| panic!("old start: {why}"));
    let root = rig.root.display().to_string();
    let job = format!(
        "exec bash --norc --noprofile -c 'set -m; (exec {root}/bin/claude {root}/vendor.pl {root}); true'"
    );
    rig.tmux(&["respawn-pane", "-k", "-t", &rig.pane, &job]);
    wait_for("claude stands", || rig.root.join("ready").is_file());
    let pid = text(rig.root.join("ready"));
    let pane_pid = hiddenfront_pane_pid(&rig);
    assert_eq!(
        rig.tmux(&[
            "display-message",
            "-p",
            "-t",
            &rig.pane,
            "#{pane_current_command}"
        ])
        .trim(),
        "bash",
        "setup: tmux reads the pane's shell"
    );
    let front = ps_row(&real_ps(), &pane_pid);
    assert_eq!(
        front.get(1),
        Some(&pid),
        "setup: claude's group holds the pane's terminal: {front:?}"
    );
    assert!(
        front.get(2).is_some_and(|tty| tty.starts_with("pts/")),
        "setup: on a terminal: {front:?}"
    );
    let hidden: u32 = pid.parse().unwrap_or_else(|why| panic!("pid: {why}"));
    install_ps_seam(&rig.root.join("bin"), &[1, hidden], &[]);
    let seam = rig.root.join("bin/ps");
    let listed = ps_listed(&seam);
    assert!(
        listed.contains(&pane_pid) && !listed.contains(&pid) && !listed.iter().any(|p| p == "1"),
        "setup: the shell is listed, claude and pid 1 are not: {listed:?}"
    );
    assert_eq!(
        ps_row(&seam, &pane_pid),
        front,
        "setup: the shell's own row is the real one"
    );

    rig.start_stepped();
    rig.until("a naming or a dead verdict", || {
        rig.count("human-prompt") > 0 || hiddenfront_dead(&rig)
    });
    assert!(
        !hiddenfront_dead(&rig),
        "a running claude ae cannot see is not dead: {:?}",
        rig.events()
            .iter()
            .map(|event| (&event.action, &event.summary))
            .collect::<Vec<_>>()
    );
    trustfix_named_after_start(
        &mut rig,
        "a claude the process table hides",
        &["folder trust", "no live claude under the pane"],
    );
    assert!(
        !text(rig.root.join("notifications")).contains("is DEAD"),
        "no death is told"
    );
}

/// The same restricted table over a pane whose tool is really gone: its
/// shell holds its own terminal again, so the pane reads dead exactly as on a
/// host that shows every process.
#[cfg(target_os = "linux")]
#[test]
fn hiddenfront_a_bare_shell_under_a_restricted_table_is_dead_as_before() {
    let mut rig = Rig::new("hidden-gone", "claude", "normal");
    let old = hiddenfront_pane_pid(&rig);
    rig.tmux(&[
        "respawn-pane",
        "-k",
        "-t",
        &rig.pane,
        "exec bash --norc --noprofile -i",
    ]);
    wait_for("the bare shell", || {
        let pane_pid = hiddenfront_pane_pid(&rig);
        !pane_pid.is_empty()
            && pane_pid != old
            && ps_row(&real_ps(), &pane_pid).get(1) == Some(&pane_pid)
    });
    let pane_pid = hiddenfront_pane_pid(&rig);
    install_ps_seam(&rig.root.join("bin"), &[1], &[]);
    let listed = ps_listed(&rig.root.join("bin/ps"));
    assert!(
        listed.contains(&pane_pid) && !listed.iter().any(|p| p == "1"),
        "setup: a restricted table that lists the shell: {listed:?}"
    );

    rig.start_stepped();
    rig.until("the dead verdict", || hiddenfront_dead(&rig));
    assert_eq!(
        rig.events()
            .iter()
            .filter(|event| event.action.starts_with("auto-trust"))
            .count(),
        0,
        "nothing is answered"
    );
}

#[test]
fn trustwrap_a_wrapped_folder_claude_does_not_provably_stand_in_is_named() {
    for (tag, captured, refusal, stand, wrapper) in [
        (
            "wrap-set-alike",
            WRAP_SETTINGS,
            WRAP_SETTINGS_REFUSAL,
            "lookalike",
            "",
        ),
        (
            "wrap-elsewhere",
            WRAP_PLAIN,
            WRAP_PLAIN_REFUSAL,
            "other",
            "",
        ),
        ("wrap-behind", WRAP_PLAIN, WRAP_PLAIN_REFUSAL, "folder", ""),
        (
            "wrap-nocwd",
            WRAP_PLAIN,
            WRAP_PLAIN_REFUSAL,
            "folder",
            "cwd-unknown",
        ),
        (
            "wrap-nops",
            WRAP_PLAIN,
            WRAP_PLAIN_REFUSAL,
            "folder",
            "ps-silent",
        ),
    ] {
        let (mut rig, folder, lookalike) = trustwrap_rig(tag);
        let frame = trustwrap_dialog(captured, &folder);
        let cwd = match stand {
            "lookalike" => lookalike,
            "other" => rig.root.join("other").display().to_string(),
            _ => folder,
        };
        trustwrap_stand(&rig, &cwd, &frame, tag == "wrap-behind");
        if wrapper == "ps-silent" {
            trustwrap_silent_leader_query(&rig);
        }
        write(rig.root.join("wrapper"), wrapper);
        trustfix_named_without_keys(&mut rig, tag, &["folder trust", refusal]);
    }
}

/// A `ps` in front of the real one that fails the one question about a pane's
/// foreground process group and answers every other.
fn trustwrap_silent_leader_query(rig: &Rig) {
    let real = rig
        .invoke(Invocation::new("which").arg("ps"), "which-ps")
        .1
        .trim()
        .to_owned();
    assert!(Path::new(&real).is_absolute(), "setup: real ps path");
    let script = format!(
        "#!/usr/bin/perl\nexit 1 if grep {{ /tpgid=/ }} @ARGV;\n\
         exec {{'{real}'}} '{real}', @ARGV; die 'ps exec';\n"
    );
    let path = rig.root.join("bin/ps");
    write(&path, script);
    assert!(fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).is_ok());
    crate::warm::script(&path);
}

#[test]
fn trustwrap_claude_leaving_the_folder_between_keys_gets_no_enter() {
    let (mut rig, folder, _) = trustwrap_rig("wrap-moves");
    trustwrap_stand(&rig, &folder, &trustwrap_dialog(WRAP_PLAIN, &folder), false);
    write(rig.root.join("wrapper"), "cwd-moves");
    rig.start_stepped();
    rig.until("the stopped answer", || rig.count("auto-trust-failed") == 1);
    assert_eq!(rig.wire(), b"\x1b[B", "Down only: the Enter is never sent");
    assert_eq!(rig.count("auto-trust"), 0, "no completion");
    assert_eq!(rig.count("auto-trust-reserved"), 1, "the start is spent");
}

/// A one-row folder is proven by its row alone, as before: the proof of where
/// claude stands is asked only of a joined folder.
#[test]
fn trustwrap_a_one_row_folder_is_answered_as_before() {
    let mut rig = Rig::new("wrap-onerow", "claude", "normal");
    let root = fs::canonicalize(&rig.root).unwrap_or_else(|why| panic!("setup: root: {why}"));
    let frame = trustfix_measured_plain_dialog(&root);
    let other = rig.root.join("other").display().to_string();
    trustwrap_stand(&rig, &other, &frame, true);
    rig.start_stepped();
    rig.trusted(b"\x1b[B\r");
}

// claude 2.1.337's home hooks block after it lost its folder row in a redraw
// (`trustwrap_spec.rs`, real frames). The frame names no folder, so three facts
// stand in for the row: the block says it is the HOME folder's, the seat's
// recorded folder is the watchdog's HOME, and the proven claude stands in that
// folder. The rig's HOME is its root, which is also the seat's recorded folder.

const NAMELESS: &str =
    include_str!("../fixtures/claude-trust/claude-home-trust-hooks-folderless-2.1.337-39x23.txt");
const NAMELESS_YES: &str = include_str!(
    "../fixtures/claude-trust/claude-home-trust-hooks-folderless-yes-2.1.337-39x23.txt"
);
const NAMELESS_NOT_HOME: &str = "the seat's folder is not HOME";
const NAMELESS_NOT_STANDING: &str = "claude is not provably standing in HOME";

/// A folder under the rig's root, canonical.
fn trusthome2_under_root(rig: &Rig, name: &str) -> String {
    fs::canonicalize(rig.root.join(name))
        .unwrap_or_else(|why| panic!("setup: {name}: {why}"))
        .display()
        .to_string()
}

#[test]
fn trusthome2_a_folderless_home_block_is_answered_for_a_claude_standing_in_the_seat_folder() {
    for (tag, frame, keys) in [
        ("nameless-down", NAMELESS, b"\x1b[B\r".as_slice()),
        ("nameless-yes", NAMELESS_YES, b"\r".as_slice()),
    ] {
        let mut rig = Rig::new(tag, "claude", "normal");
        let home = fs::canonicalize(&rig.root).unwrap_or_else(|why| panic!("setup: HOME: {why}"));
        trustwrap_stand(&rig, &home.display().to_string(), frame, false);
        rig.start_stepped();
        rig.trusted(keys);
        assert_eq!(rig.count("auto-trust-reserved"), 1, "{tag}");
        assert_eq!(
            rig.count("human-prompt"),
            0,
            "{tag}: a landed answer is not named"
        );
    }
}

/// The block's own words say home, and the seat's recorded folder is the only
/// folder ae chose: another recorded folder gets no key, even when claude
/// stands in it, and even when claude stands in HOME.
#[test]
fn trusthome2_a_folderless_block_for_a_seat_folder_that_is_not_home_gets_no_key() {
    for (tag, stands_in_home) in [("nameless-seat-other", false), ("nameless-seat-away", true)] {
        let mut rig = Rig::new(tag, "claude", "normal");
        let other = trusthome2_under_root(&rig, "other");
        let home = trusthome2_under_root(&rig, ".");
        rig.replace_meta("work_dir.main", &other);
        let stand = if stands_in_home { &home } else { &other };
        trustwrap_stand(&rig, stand, NAMELESS, false);
        trustfix_named_without_keys(&mut rig, tag, &["folder trust", NAMELESS_NOT_HOME]);
    }
}

/// The seat's folder is HOME, and only a claude the process table, tmux and the
/// kernel all show standing there is answered: anything else, anything unread,
/// is named with the reason and no key.
#[test]
fn trusthome2_a_folderless_block_gets_no_key_unless_claude_provably_stands_in_home() {
    for (tag, away, behind, wrapper) in [
        ("nameless-elsewhere", true, false, ""),
        ("nameless-behind", false, true, ""),
        ("nameless-nocwd", false, false, "cwd-unknown"),
        ("nameless-nops", false, false, "ps-silent"),
    ] {
        let mut rig = Rig::new(tag, "claude", "normal");
        let home = trusthome2_under_root(&rig, ".");
        let stand = if away {
            trusthome2_under_root(&rig, "other")
        } else {
            home
        };
        trustwrap_stand(&rig, &stand, NAMELESS, behind);
        if wrapper == "ps-silent" {
            trustwrap_silent_leader_query(&rig);
        }
        write(rig.root.join("wrapper"), wrapper);
        trustfix_named_without_keys(&mut rig, tag, &["folder trust", NAMELESS_NOT_STANDING]);
    }
}

#[test]
fn trusthome2_claude_leaving_home_between_keys_gets_no_enter() {
    let mut rig = Rig::new("nameless-moves", "claude", "normal");
    let home = trusthome2_under_root(&rig, ".");
    trustwrap_stand(&rig, &home, NAMELESS, false);
    write(rig.root.join("wrapper"), "cwd-moves");
    rig.start_stepped();
    rig.until("the stopped answer", || rig.count("auto-trust-failed") == 1);
    assert_eq!(rig.wire(), b"\x1b[B", "Down only: the Enter is never sent");
    assert_eq!(rig.count("auto-trust"), 0, "no completion");
    assert_eq!(rig.count("auto-trust-reserved"), 1, "the start is spent");
}

// Claude Code 2.1.353, 80 columns, measured after a carried account move.
// The default is Exit Claude Code; a single key would be unsafe in part A.
const COPY_SESSION_ACCOUNT: &str = include_str!(
    "../fixtures/claude-copy-session/claude-copy-session-account-2026-12-21-80col.txt"
);

#[test]
fn limitmenu_copy_session_defers_ordinary_and_continuation_delivery_without_keys() {
    let rig = Rig::new("copy-send", "claude", "normal");
    rig.repaint(COPY_SESSION_ACCOUNT);
    let ordinary = rig
        .environment()
        .env("AE_SEND_DEFER_SEC", "0")
        .arg("@s")
        .arg("send")
        .arg("lead")
        .arg("ordinary delivery after reseat");
    // The leg's actual action and expected seat identify the carried turn.
    let continuation = rig
        .command(ae::cli::SEND)
        .env("AE_SEND_DEFER_SEC", "0")
        .env("AE_SENDER_OVERRIDE", "watchdog")
        .env("_AE_EVENT_ACTION", "auto-reseat-notice")
        .env("_AE_EVENT_SUMMARY", "continuation turn after an automatic carried reseat")
        .env("_AE_EXPECT_SLOT", "main")
        .env("_AE_EXPECT_LAUNCH", "start-one")
        .arg("lead")
        .arg("auto reseat moved you to another account of the same tool, and your conversation came with you. Restore your state first.");
    let before = rig.events().len();
    for (tag, command) in [("ordinary", ordinary), ("continuation", continuation)] {
        let (code, out, err) = rig.invoke(command, tag);
        assert_eq!(code, 1, "{tag}: {out}\n{err}");
        // The existing empty-composer refusal is sufficient as well as a
        // named human-only refusal; an unrelated identity failure is not.
        assert!(
            err.contains("human-only prompt")
                || err.contains("composer unreadable")
                || err.contains("composer occupied"),
            "{tag}: the prompt held delivery: {err}"
        );
        if tag == "continuation" {
            assert!(out.contains("ae-send: retryable-before-submit"), "{out}");
        }
        assert!(rig.wire().is_empty(), "{tag}: zero bytes, including Enter");
    }
    assert!(
        rig.events()[before..]
            .iter()
            .all(|event| { event.action != "send" && event.action != "auto-reseat-notice" }),
        "neither deferred delivery was recorded as submitted"
    );
}

#[test]
fn limitmenu_copy_session_is_named_as_attention_without_an_automatic_answer() {
    let mut rig = Rig::new("copy-attention", "claude", "normal");
    rig.repaint(COPY_SESSION_ACCOUNT);
    // Rig has auto_trust = on, and an OS-proven live Claude process.
    rig.start_stepped();
    rig.prompt_cycle_closed();
    rig.named();
    rig.wait_five_cycles();
    assert_eq!(
        rig.count("human-prompt"),
        1,
        "name the standing question once"
    );
    let naming = rig
        .events()
        .into_iter()
        .find(|event| event.action == "human-prompt")
        .expect("named human prompt");
    let summary = naming.summary.unwrap_or_default();
    assert!(
        summary.contains("This session belongs to another account"),
        "{summary}"
    );
    assert!(
        summary.contains("enter to confirm · esc to exit"),
        "{summary}"
    );
    for action in [
        "auto-trust-reserved",
        "auto-trust",
        "auto-dismiss-reserved",
        "auto-dismiss",
    ] {
        assert_eq!(
            rig.count(action),
            0,
            "{action}: do not automate the account choice"
        );
    }
    assert!(
        rig.wire().is_empty(),
        "Exit is selected; no key may be sent"
    );
    assert!(
        rig.tmux(&["capture-pane", "-p", "-t", &rig.pane])
            .contains("❯ Exit Claude Code")
    );
    rig.stop();
}

const CONSENT_TEAM: &str =
    include_str!("../fixtures/claude-copy-session/claude-2.1.354-account-team-80x24.txt");
const CONSENT_MAX: &str =
    include_str!("../fixtures/claude-copy-session/claude-2.1.354-account-max-120x40.txt");
const CONSENT_STOP: &str = "stopped at the account-consent dialog";

#[test]
fn orgform_the_second_question_with_either_selection_blocks_delivery_by_name() {
    for (tag, frame) in [
        (
            "org-back",
            include_str!("../fixtures/claude-copy-session/claude-2.1.358-80col-back.txt"),
        ),
        (
            "org-continue",
            include_str!("../fixtures/claude-copy-session/claude-2.1.358-120col-continue.txt"),
        ),
    ] {
        let mut rig = Rig::new(tag, "claude", "normal");
        rig.repaint(frame);
        let shown = rig.tmux(&["capture-pane", "-p", "-t", &rig.pane]);
        assert!(shown.contains(frame.trim_end()), "{shown}");
        let call = rig
            .environment()
            .env("AE_SEND_DEFER_SEC", "0")
            .arg("@s")
            .arg("send")
            .arg("lead")
            .arg("ordinary delivery");
        let (code, out, err) = rig.invoke(call, tag);
        assert_eq!(code, 1, "{out}\n{err}");
        assert!(
            err.contains("Copy this session to") && !err.contains("@example.com"),
            "{err}"
        );
        assert_eq!(rig.count("send"), 0);
        assert!(rig.wire().is_empty());
        rig.start_stepped();
        rig.prompt_cycle_closed();
        assert_eq!(rig.count("human-prompt"), 1);
        assert!(
            rig.wire().is_empty(),
            "no automatic key on a resting question"
        );
    }
}

#[test]
fn consent2354_delivery_refuses_by_name_without_input() {
    let rig = Rig::new("consent-send", "claude", "normal");
    rig.repaint(CONSENT_TEAM);
    let shown = rig.tmux(&["capture-pane", "-p", "-t", &rig.pane]);
    for row in [
        "This session belongs to another account",
        "❯ Exit Claude Code",
        "enter to confirm · esc to exit",
    ] {
        assert!(
            shown.contains(row),
            "measured dialog was repainted: {shown}"
        );
    }
    // The ordinary helper must refuse by the dialog's name, not merely by
    // an occupied composer. Its wire receipt is causally drained.
    let send = rig
        .environment()
        .env("AE_SEND_DEFER_SEC", "0")
        .arg("@s")
        .arg("send")
        .arg("lead")
        .arg("a normal message");
    let (code, out, err) = rig.invoke(send, "consent-send");
    assert_eq!(code, 1, "{out}\n{err}");
    assert!(rig.wire().is_empty());
    assert_eq!(rig.count("send"), 0);
    assert!(
        err.contains("This session belongs to another account"),
        "{err}"
    );
}

#[test]
fn consent2354_never_answers_and_names_the_hold_in_both_overviews() {
    let mut rig = Rig::new("consent-overview", "claude", "normal");
    rig.repaint(CONSENT_MAX);
    rig.start_stepped();
    rig.prompt_cycle_closed();
    rig.wait_five_cycles();
    assert_eq!(rig.count("human-prompt"), 1);
    for action in [
        "auto-trust-reserved",
        "auto-trust-key",
        "auto-dismiss-reserved",
        "auto-dismiss-key",
    ] {
        assert_eq!(rig.count(action), 0, "{action}");
    }
    assert!(rig.wire().is_empty(), "Exit remains selected: zero input");
    assert!(
        rig.tmux(&["capture-pane", "-p", "-t", &rig.pane])
            .contains("❯ Exit Claude Code")
    );
    consent_overviews(&rig, true);
    rig.stop();
    rig.start_stepped();
    rig.wait_five_cycles();
    assert!(rig.wire().is_empty(), "restart must not authorize any key");
    consent_overviews(&rig, true);
    rig.repaint(CLAUDE_IDLE);
    rig.until("consent cleared", || rig.count("human-prompt-cleared") > 0);
    consent_overviews(&rig, false);
}

fn consent_overviews(rig: &Rig, standing: bool) {
    for (tag, command) in [
        ("consent-brief", rig.environment().arg("brief").arg("s")),
        ("consent-list", rig.environment().arg("list")),
    ] {
        let (code, out, err) = rig.invoke(command, tag);
        assert_eq!(code, 0, "{tag}: {out}\n{err}");
        let text = out.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(text.contains(CONSENT_STOP), standing, "{tag}: {out}");
        assert!(
            !text.contains("@example.com"),
            "no account address in overview"
        );
    }
}

// A responsive external vendor in a separate pane, with a separate wire file.
// This helper creates no product journal receipts and performs no delivery.
fn consent_recipient(rig: &Rig, name: &str, slot: &str, session: &str) -> (PathBuf, String) {
    let root = rig.root.join(format!("recipient-{session}-{name}"));
    fs::create_dir_all(&root).expect("recipient files");
    for (file, body) in [
        ("frame", CLAUDE_IDLE),
        ("idle", CLAUDE_IDLE),
        ("mode", "normal"),
        ("tool", "claude"),
        ("wire", ""),
    ] {
        write(root.join(file), body);
    }
    write(root.join("session-dir"), rig.dir.display().to_string());
    let command = format!(
        "exec {}/bin/claude {}/vendor.pl {}",
        rig.root.display(),
        rig.root.display(),
        root.display()
    );
    let pane = if session == "s" {
        rig.tmux(&[
            "new-window",
            "-d",
            "-t",
            "s:",
            "-P",
            "-F",
            "#{pane_id}",
            &command,
        ])
    } else {
        rig.tmux(&[
            "new-session",
            "-d",
            "-x",
            "200",
            "-y",
            "50",
            "-s",
            session,
            &command,
        ]);
        rig.tmux(&["list-panes", "-t", session, "-F", "#{pane_id}"])
    };
    let pane = pane.trim().to_owned();
    rig.tmux(&["set-option", "-p", "-t", &pane, "@ae_slot", slot]);
    rig.tmux(&["set-option", "-p", "-t", &pane, "@ae_agent", name]);
    wait_for("recipient vendor ready", || root.join("ready").is_file());
    (root, pane)
}

fn consent_notice_recipients(rig: &Rig) -> (PathBuf, PathBuf, PathBuf) {
    const ORCH_UUID: &str = "0199c0de-bbbb-4890-abcd-ef0123456789";
    // The consent seat is a spawned worker. Its spawner is named from a real
    // spawn-shaped journal row, not taken from the vendor display.
    rig.tmux(&["set-option", "-p", "-t", &rig.pane, "@ae_slot", "spawned.0"]);
    rig.tmux(&["set-option", "-p", "-t", &rig.pane, "@ae_agent", "scout"]);
    let (lead, lead_pane) = consent_recipient(rig, "lead", "main", "s");
    let (scribe, _) = consent_recipient(rig, "scribe", "spawned.1", "s");
    for (key, value) in [
        ("seat.spawned.0", "scout"),
        ("agent_bin.spawned.0", "claude"),
        ("profile.spawned.0", "fake"),
        ("launch_id.spawned.0", "moved-start"),
        ("seat.spawned.1", "scribe"),
        ("agent_bin.spawned.1", "claude"),
        ("profile.spawned.1", "fake"),
        ("launch_id.spawned.1", "scribe-start"),
        ("launch_id.main", "lead-start"),
        ("main_pane", lead_pane.as_str()),
        (
            "work_dir.spawned.0",
            rig.root.to_str().expect("fixture path"),
        ),
        (
            "work_dir.spawned.1",
            rig.root.to_str().expect("fixture path"),
        ),
    ] {
        rig.replace_meta(key, value);
    }
    let mut events = fs::OpenOptions::new()
        .append(true)
        .open(rig.dir.join("events.jsonl"))
        .expect("journal");
    writeln!(events, r#"{{"ts":"2026-10-11T00:00:01Z","actor":"scribe","actor_slot":"spawned.1","actor_session":"s","action":"spawn","target":"scout","target_slot":"spawned.0","target_session":"s"}}"#).expect("spawn provenance");
    let orch_dir = rig.root.join("sessions/orchestrator");
    fs::create_dir_all(&orch_dir).expect("orchestrator session dir");
    let (orch, pane) = consent_recipient(rig, "orchestrator", "main", "orchestrator");
    rig.tmux(&[
        "set-option",
        "-t",
        "orchestrator",
        "@ae_session_uuid",
        ORCH_UUID,
    ]);
    rig.tmux(&[
        "set-environment",
        "-t",
        "orchestrator",
        "AE_SESSION",
        "orchestrator",
    ]);
    write(
        orch_dir.join("meta"),
        format!(
            "schema=2\nsession=orchestrator\nsession_id={ORCH_UUID}\nmeta_agent=true\nmode=local\nlayout=vertical\ntmux_server_kind=socket\ntmux_server={}/sock\nseat.main=orchestrator\nprofile.main=fake\nagent_bin.main=claude\nlaunch_id.main=orch-start\nmain_pane={pane}\nwork_dir={}\nwork_dir.main={}\nconfig={}\nquota_aware=off\nidle_nudge_secs=0\n",
            rig.root.display(),
            orch.display(),
            orch.display(),
            rig.root.join("config").display()
        ),
    );
    assert!(symlink(env!("CARGO_BIN_EXE_ae"), orch_dir.join("send")).is_ok());
    (lead, orch, scribe)
}

fn consent_notice_count(recipient: &Path) -> usize {
    let _ = fs::remove_file(recipient.join("drained"));
    write(recipient.join("drain"), "yes");
    wait_for("recipient stdin drained", || {
        recipient.join("drained").is_file()
    });
    text(recipient.join("wire")).matches(CONSENT_STOP).count()
}

#[test]
fn consent2354_notices_reach_lead_and_orchestrator_once_per_episode() {
    let mut rig = Rig::new("consent-notices", "claude", "normal");
    rig.repaint(CONSENT_MAX);
    let (lead, orchestrator, scribe) = consent_notice_recipients(&rig);
    rig.start_stepped();
    rig.wait_five_cycles();
    for recipient in [&lead, &orchestrator] {
        assert_eq!(
            consent_notice_count(recipient),
            1,
            "{}: {}",
            recipient.display(),
            text(recipient.join("wire"))
        );
        let notice = text(recipient.join("wire"));
        for part in ["scout", "scribe", "answer", "pane", "unknown"] {
            assert!(notice.contains(part), "missing {part}: {notice}");
        }
        assert!(!notice.contains("@example.com"));
    }
    assert!(rig.wire().is_empty(), "the consent seat receives no key");
    assert_eq!(
        consent_notice_count(&scribe),
        0,
        "spawner named, not separately notified"
    );
    for recipient in [&lead, &orchestrator] {
        assert!(
            text(recipient.join("pre-key")).contains("account-consent-notice"),
            "reservation is durable before {} receives a byte",
            recipient.display()
        );
    }
    assert_eq!(
        rig.count("account-consent-notice"),
        1,
        "reservation for the first episode"
    );
    rig.stop();
    rig.start_stepped();
    rig.wait_five_cycles();
    assert_eq!(consent_notice_count(&lead), 1);
    assert_eq!(consent_notice_count(&orchestrator), 1);
    assert_eq!(rig.count("account-consent-notice"), 1);
    rig.repaint(CLAUDE_IDLE);
    rig.until("a successful clear read", || {
        rig.count("human-prompt-cleared") > 0
    });
    rig.repaint(CONSENT_MAX);
    rig.wait_five_cycles();
    assert_eq!(consent_notice_count(&lead), 2);
    assert_eq!(consent_notice_count(&orchestrator), 2);
    assert_eq!(
        rig.count("account-consent-notice"),
        2,
        "new episode on same start"
    );
    assert!(rig.wire().is_empty(), "no answer on either episode");
    assert_eq!(consent_notice_count(&scribe), 0);
}

#[test]
fn orgform_an_unreachable_main_is_booked_once_while_the_local_lead_gets_the_notice() {
    const MISSED: &str = "account-consent-undelivered";
    let mut rig = Rig::new("consent-untold", "claude", "normal");
    rig.repaint(CONSENT_MAX);
    let (lead, orchestrator, _) = consent_notice_recipients(&rig);
    let pane = rig.tmux(&["list-panes", "-t", "orchestrator", "-F", "#{pane_id}"]);
    let slot = |rig: &Rig, name: &str| {
        rig.tmux(&["set-option", "-p", "-t", pane.trim(), "@ae_slot", name]);
    };
    slot(&rig, "spawned.0");
    rig.start_stepped();
    rig.wait_five_cycles();
    assert_eq!(consent_notice_count(&lead), 1);
    assert_eq!(consent_notice_count(&orchestrator), 0);
    let rows = rig.events();
    let missed: Vec<_> = rows.iter().filter(|row| row.action == MISSED).collect();
    assert_eq!(missed.len(), 1, "{rows:?}");
    assert_eq!(
        missed[0].target.as_deref(),
        Some("orchestrator:orchestrator")
    );
    assert!(
        missed[0]
            .summary
            .as_deref()
            .is_some_and(|s| s.contains("it has no one main pane")),
        "{missed:?}"
    );

    // Restore the same recipient before a restart. Only a fresh episode may tell it.
    rig.stop();
    slot(&rig, "main");
    rig.start_stepped();
    rig.wait_five_cycles();
    assert_eq!(rig.count("account-consent-notice"), 1);
    assert_eq!(rig.count(MISSED), 1);
    assert_eq!(consent_notice_count(&lead), 1);
    assert_eq!(consent_notice_count(&orchestrator), 0);
    rig.repaint(CLAUDE_IDLE);
    rig.until("prompt cleared", || rig.count("human-prompt-cleared") > 0);
    rig.repaint(CONSENT_MAX);
    rig.wait_five_cycles();
    assert_eq!(rig.count("account-consent-notice"), 2);
    assert_eq!(rig.count(MISSED), 1);
    assert_eq!(consent_notice_count(&lead), 2);
    assert_eq!(consent_notice_count(&orchestrator), 1);
    assert!(rig.wire().is_empty());
}

#[test]
fn consent2354_a_deferred_notice_is_booked_and_not_retried_in_the_same_episode() {
    let mut rig = Rig::new("consent-defer", "claude", "normal");
    rig.repaint(CONSENT_MAX);
    let (lead, orchestrator, _) = consent_notice_recipients(&rig);
    let draft = CLAUDE_IDLE.replace("❯\u{a0}", "❯\u{a0}human draft");
    assert_ne!(draft, CLAUDE_IDLE);
    hand_frame(&lead, draft);
    wait_for("lead draft drawn", || lead.join("repainted").is_file());
    let command = rig.watchdog("0").env("AE_SEND_DEFER_SEC", "0");
    rig.spawn_stepped(command);
    rig.wait_five_cycles();
    assert_eq!(consent_notice_count(&lead), 0);
    assert_eq!(consent_notice_count(&orchestrator), 1);
    assert_eq!(rig.count("account-consent-notice"), 1);
    let rows = rig.events();
    assert!(
        rows.iter().any(|row| row.target.as_deref() == Some("lead")
            && [row.summary.as_deref(), row.reason.as_deref()]
                .into_iter()
                .flatten()
                .any(|why| why.contains("composer occupied"))),
        "the refused recipient and reason are durable: {rows:?}"
    );
    let _ = fs::remove_file(lead.join("repainted"));
    hand_frame(&lead, CLAUDE_IDLE);
    wait_for("lead now ready", || lead.join("repainted").is_file());
    rig.stop();
    rig.start_stepped();
    rig.wait_five_cycles();
    assert_eq!(
        consent_notice_count(&lead),
        0,
        "no retry after the recipient becomes ready"
    );
    assert_eq!(consent_notice_count(&orchestrator), 1);
    assert_eq!(rig.count("account-consent-notice"), 1);
    assert!(rig.wire().is_empty());
}

#[test]
fn consent2354_allow_list_alone_does_not_authorize_a_dialog_ae_did_not_cause() {
    let mut rig = Rig::new("copy-no-move", "claude", "normal");
    let binary = rig.root.join("bin/claude");
    let source = rig.root.join("copy-a");
    let target = rig.root.join("copy-b");
    for home in [&source, &target] {
        fs::create_dir_all(home).expect("test-only account store");
    }
    let config = text(rig.root.join("config"));
    write(
        rig.root.join("config"),
        format!(
            "{config}account_copy = copy-source, copy-target\n[clients]\ncopy-source = {} config_home={}\ncopy-target = {} config_home={}\n[profiles]\nfake = copy-target\n",
            binary.display(),
            source.display(),
            binary.display(),
            target.display()
        ),
    );
    rig.replace_meta("client.main", "copy-target");
    rig.replace_meta("config_home.main", &source.display().to_string());
    rig.replace_meta(
        "harness_session.main",
        "22222222-2222-4222-8222-222222222222",
    );
    rig.repaint(CONSENT_MAX);
    // A real live tool draws the measured menu, but no ae move is in flight.
    rig.start_stepped();
    rig.prompt_cycle_closed();
    rig.wait_five_cycles();
    assert!(rig.wire().is_empty());
    assert_eq!(rig.count("account-copy-reserved"), 0);
    assert_eq!(rig.count("account-copy-key"), 0);
    assert_eq!(rig.count("account-copy"), 0);
    consent_overviews(&rig, true);
}

fn consent_other_lead(rig: &Rig, session: &str) -> PathBuf {
    let uuid = super::o2guard_p2_spec::uuid_of(session);
    let dir = rig.root.join("sessions").join(session);
    fs::create_dir_all(&dir).expect("session dir");
    let (root, pane) = consent_recipient(rig, "lead", "main", session);
    rig.tmux(&["set-option", "-t", session, "@ae_session_uuid", &uuid]);
    rig.tmux(&["set-environment", "-t", session, "AE_SESSION", session]);
    write(
        dir.join("meta"),
        format!(
            "schema=2\nsession={session}\nsession_id={uuid}\nmode=local\nlayout=vertical\ntmux_server_kind=socket\ntmux_server={}/sock\nseat.main=lead\nprofile.main=fake\nagent_bin.main=claude\nlaunch_id.main={session}-start\nmain_pane={pane}\nwork_dir={}\nwork_dir.main={}\nconfig={}\nquota_aware=off\nidle_nudge_secs=0\n",
            rig.root.display(),
            root.display(),
            root.display(),
            rig.root.join("config").display()
        ),
    );
    assert!(symlink(env!("CARGO_BIN_EXE_ae"), dir.join("send")).is_ok());
    root
}

#[test]
fn orgform_an_ordinary_main_at_consent_tells_the_orchestrator_and_skips_other_leads() {
    let mut rig = Rig::new("consent-main", "claude", "normal");
    let project = consent_other_lead(&rig, "project");
    let orch = consent_other_lead(&rig, "control");
    let path = rig.root.join("sessions/control/meta");
    write(&path, format!("{}meta_agent=true\n", text(&path)));
    rig.repaint(CONSENT_MAX);
    rig.start_stepped();
    rig.prompt_cycle_closed();
    rig.wait_five_cycles();
    assert_eq!(rig.count("account-consent-notice"), 1);
    assert_eq!(consent_notice_count(&orch), 1, "the orchestration seat");
    assert_eq!(consent_notice_count(&project), 0, "an unrelated project");
    assert!(rig.wire().is_empty());
    assert!(
        !rig.events().iter().any(|row| row.action == "chat"
            && row.target.as_deref().is_none_or(str::is_empty)
            && row
                .summary
                .as_deref()
                .is_some_and(|s| s.contains(CONSENT_STOP))),
        "no consent broadcast: {:?}",
        rig.events()
    );
}

#[test]
fn orgform_a_held_worker_in_the_orchestrator_session_tells_its_own_main() {
    let mut rig = Rig::new("consent-orch-worker", "claude", "normal");
    rig.repaint(CONSENT_MAX);
    let (main, _, _) = consent_notice_recipients(&rig);
    rig.replace_meta("meta_agent", "true");
    let project = consent_other_lead(&rig, "project");
    rig.start_stepped();
    rig.wait_five_cycles();
    assert_eq!(rig.count("account-consent-notice"), 1);
    assert_eq!(
        consent_notice_count(&main),
        1,
        "local main must hear about scout"
    );
    assert_eq!(
        consent_notice_count(&project),
        0,
        "no broadcast to another project"
    );
    assert!(rig.wire().is_empty());
    assert!(
        !rig.events().iter().any(|row| row.action == "chat"
            && row.target.as_deref().is_none_or(str::is_empty)
            && row
                .summary
                .as_deref()
                .is_some_and(|s| s.contains(CONSENT_STOP))),
        "no consent broadcast: {:?}",
        rig.events()
    );
}

#[test]
fn consent2354_held_orchestrator_tells_each_reachable_lead_and_the_owner_channel_once() {
    let mut rig = Rig::new("copy-orch-notice", "claude", "normal");
    rig.tmux(&[
        "set-option",
        "-p",
        "-t",
        &rig.pane,
        "@ae_agent",
        "orchestrator",
    ]);
    rig.replace_meta("seat.main", "orchestrator");
    rig.replace_meta("meta_agent", "true");
    let first = consent_other_lead(&rig, "project-one");
    let second = consent_other_lead(&rig, "project-two");
    rig.repaint(CONSENT_MAX);
    rig.start_stepped();
    rig.prompt_cycle_closed();
    rig.wait_five_cycles();
    for lead in [&first, &second] {
        assert_eq!(consent_notice_count(lead), 1, "{}", lead.display());
        let notice = text(lead.join("wire"));
        assert!(
            notice.contains("orchestrator") && notice.contains("answer") && notice.contains("pane"),
            "{notice}"
        );
        assert!(!notice.contains("@example.com"));
    }
    let owner_notices = || {
        rig.events()
            .into_iter()
            .filter(|row| {
                row.action == "chat"
                    && row.target.as_deref().is_none_or(str::is_empty)
                    && row.summary.as_deref().is_some_and(|summary| {
                        summary.contains(CONSENT_STOP) && summary.contains("orchestrator")
                    })
            })
            .count()
    };
    assert_eq!(
        owner_notices(),
        1,
        "owner-channel say receipt: {:?}",
        rig.events()
    );
    assert!(
        rig.wire().is_empty(),
        "the held orchestrator receives no key or self-delivery"
    );
    assert_eq!(rig.count("account-copy-reserved"), 0);
    rig.stop();
    rig.start_stepped();
    rig.wait_five_cycles();
    assert_eq!(consent_notice_count(&first), 1);
    assert_eq!(consent_notice_count(&second), 1);
    assert_eq!(
        rig.events()
            .iter()
            .filter(|row| row.action == "chat"
                && row.target.as_deref().is_none_or(str::is_empty)
                && row
                    .summary
                    .as_deref()
                    .is_some_and(|summary| summary.contains(CONSENT_STOP)
                        && summary.contains("orchestrator")))
            .count(),
        1
    );
    assert!(rig.wire().is_empty());
}

#[test]
fn copytitle_a_titled_question_latches_once_and_notifies_without_input() {
    for (tag, frame) in [
        (
            "ctnotice1",
            include_str!("../fixtures/claude-copy-session/copytitle-org-cut-80-first-copy.txt"),
        ),
        (
            "ctnotice2",
            include_str!("../fixtures/claude-copy-session/copytitle-org-short-120-second.txt"),
        ),
    ] {
        let mut rig = Rig::new(tag, "claude", "normal");
        rig.repaint(frame);
        let (lead, orchestrator, _) = consent_notice_recipients(&rig);
        rig.start_stepped();
        rig.wait_five_cycles();
        assert_eq!(rig.count("human-prompt"), 1, "{tag}");
        assert_eq!(rig.count("account-consent-notice"), 1, "{tag}");
        assert_eq!(consent_notice_count(&lead), 1);
        assert_eq!(consent_notice_count(&orchestrator), 1);
        assert!(rig.wire().is_empty());
        consent_overviews(&rig, true);
    }
}

#[path = "hometrust_spec.rs"]
mod hometrust_spec;

#[path = "trustbelow_spec.rs"]
mod trustbelow_spec;

#[path = "asknotice_spec.rs"]
mod asknotice_spec;

#[path = "askhold_spec.rs"]
mod askhold_spec;

#[path = "wttrust_live_spec.rs"]
mod wttrust_live_spec;
include!("ownerreach_seat.rs");
