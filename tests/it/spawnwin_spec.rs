//! Drive the real _spawn command against private tmux and change the
//! foreground at a witnessed transport boundary. The shim never forwards
//! brief bytes or Enter to a shell. It records attempted effects after loss.
#![allow(
    clippy::expect_used,
    clippy::pedantic,
    reason = "acceptance fixtures report setup failures at their private tmux and scratch boundaries"
)]

use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;

use super::{
    OPENCODE_HIGHLIGHTS_SESSION, OPENCODE_IDLE_SESSION, Rig, opencode_startup_rig, wait_for_path,
};

const TASK: &str = "Read the acceptance specification.\nCheck the delivery receipt.";
const LINGER_TASK: &str =
    "Read the delivery receipt for this spawn and compare it to the specification.";
const LINGER_HEAD: &str = "Read the delivery receipt for this spawn";

const FAULT_TMUX: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
use Time::HiRes qw(time sleep);

my $tmux = $ENV{SPAWNWIN_TMUX};
my @server;
while (@ARGV && $ARGV[0] =~ /^-/) {
    my $option = shift @ARGV;
    push @server, $option;
    if ($option eq '-S' || $option eq '-L' || $option eq '-f') {
        push @server, shift @ARGV;
    } elsif ($option ne '-u') {
        die "unexpected tmux global option: $option";
    }
}
my $cmd = $ARGV[0] // die "missing tmux command";
my $mode = $ENV{SPAWNWIN_MODE};
my $trace = $ENV{SPAWNWIN_TRACE};
my $composed = $ENV{SPAWNWIN_COMPOSED};
my $received = $ENV{SPAWNWIN_RECEIVED};
my $exit = $ENV{SPAWNWIN_EXIT};
my $meta = $ENV{SPAWNWIN_META};
my $modelled = $ENV{SPAWNWIN_MODELLED} eq 'yes';
my $armed = "$trace.pane";

sub read_file {
    my ($path) = @_;
    open my $file, '<:raw', $path or return '';
    local $/;
    return <$file> // '';
}
sub write_file {
    my ($path, $data, $mode) = @_;
    open my $file, $mode, $path or die "$path: $!";
    print {$file} $data or die "$path: $!";
    close $file or die "$path: $!";
}
sub note { write_file($trace, "$_[0]\n", '>>'); }
sub capture {
    open my $read, '-|', $tmux, @server, @_ or die "start real tmux: $!";
    local $/;
    my $out = <$read> // '';
    close $read or die "real tmux @_ failed: $?";
    return $out;
}
sub forward {
    system {$tmux} $tmux, @server, @ARGV;
    die "real tmux @ARGV failed: $?" if $?;
}
sub flag {
    my ($name) = @_;
    for (my $i = 1; $i < $#ARGV; ++$i) {
        return $ARGV[$i + 1] if $ARGV[$i] eq $name;
    }
    return '';
}
sub await {
    my ($description, $ready) = @_;
    my $limit = time() + 8;
    until ($ready->()) {
        die "fixture did not witness $description" if time() > $limit;
        sleep(0.025);
    }
}
sub foreground {
    my ($pane) = @_;
    my $command = capture('display-message', '-p', '-t', $pane, '#{pane_current_command}');
    chomp $command;
    return $command;
}
sub is_shell { $_[0] =~ m{(?:^|/)-?(?:bash|zsh|fish|sh|dash)\z}; }
sub lose_agent {
    my ($pane) = @_;
    die "already a shell at fault injection" if is_shell(foreground($pane));
    write_file($exit, '', '>');
    await('the returning shell', sub { is_shell(foreground($pane)) });
    if ($ENV{SPAWNWIN_UNPROVEN} eq 'yes') {
        my $contents = read_file($meta);
        $contents =~ s/^agent_bin\.spawned\.0=[^\n]*\n//m
            or die "fixture could not remove recorded agent identity";
        write_file("$meta.spawnwin", $contents, '>');
        rename "$meta.spawnwin", $meta or die "replace meta: $!";
    }
    note('shell');
}
sub journal_brief_tail {
    # The spawn mints its id inside the seat write, so the receipt must match
    # the FULL return command, never a prefix: a fault cannot fire on a
    # half-rendered line. The record whose target_slot is this fixture's
    # spawned.0 carries both the seat name and the id.
    my $dir = $meta;
    $dir =~ s{/meta\z}{};
    my $events = read_file("$dir/events.jsonl");
    my $tail = '';
    for my $line (split /\n/, $events) {
        next unless $line =~ /"action":"assign"/;
        next unless $line =~ /"target_slot":"spawned\.0"/;
        next unless $line =~ /"target":"([^"]+)"/;
        my $name = $1;
        next unless $line =~ /"ref":"([^"]+)"/;
        $tail = "$dir/reply --as \"$name\" \"$1\" \"<your reply>\"";
    }
    return $tail;
}
sub expected_tail {
    # Only the spawn calls set this: their payload carries an id minted inside
    # the spawn, so the receipt must be the full journaled command. Every other
    # shim user (send, interrupt, context, compact, retry) names its actual
    # payload in SPAWNWIN_TAIL.
    return $ENV{SPAWNWIN_TAIL} unless ($ENV{SPAWNWIN_DYNAMIC} // 'no') eq 'yes';
    return journal_brief_tail();
}
sub wait_for_body {
    my ($pane) = @_;
    await('the full brief bytes at the live agent', sub {
        my $tail = expected_tail();
        return 0 unless length $tail;
        my $text = $modelled
            ? capture('capture-pane', '-p', '-t', $pane)
            : read_file($received);
        index($text, $tail) != -1
    });
}

if ($cmd eq 'load-buffer' && -e $composed && !-e $armed) {
    forward();
    my $rows = capture('list-panes', '-s', '-t', $ENV{SPAWNWIN_SESSION},
                       '-F', '#{@ae_slot}:#{pane_id}');
    my ($pane) = $rows =~ /^spawned\.0:(%\d+)$/m;
    die "fixture did not find the spawned pane: $rows" unless $pane;
    write_file($armed, $pane, '>');
    note('load');
    lose_agent($pane) if $mode eq 'paste';
    exit 0;
}
my $pane = read_file($armed);
if ($pane ne '' && flag('-t') eq $pane) {
    if ($cmd eq 'paste-buffer') {
        note('paste');
        exit 1 if is_shell(foreground($pane));
        forward();
        wait_for_body($pane);
        lose_agent($pane) if $mode eq 'enter';
        exit 0;
    }
    if ($cmd eq 'send-keys' && $ARGV[-1] eq 'Enter') {
        note('enter');
        exit 1 if is_shell(foreground($pane));
        if ($mode eq 'refused-enter') {
            note('transport refused');
            exit 1;
        }
        if ($mode eq 'retry-enter') {
            write_file($ENV{SPAWNWIN_DROP_ENTER}, '', '>');
            forward();
            await('the fake declined its first Enter',
                  sub { -e $ENV{SPAWNWIN_DROPPED_ENTER} });
            exit 0;
        }
        forward();
        await('the first Enter at the live agent', sub {
            my $receipt = read_file($received);
            if ($modelled) {
                my $tail = expected_tail();
                return 0 unless length $tail;
                return index($receipt, $tail) != -1;
            }
            return $receipt =~ /\r\z/;
        });
        if ($modelled && $mode eq 'result') {
            await('the modelled composer cleared', sub {
                my $tail = expected_tail();
                return 0 unless length $tail;
                my $screen = capture('capture-pane', '-p', '-t', $pane);
                index($screen, 'fake claude transcript') != -1
                    && index($screen, $tail) == -1
            });
        }
        lose_agent($pane) if $mode eq 'result';
        if ($mode eq 'linger') {
            write_file($ENV{SPAWNWIN_SWITCH}, '', '>');
            await('the staged head drawn by the agent', sub { -e $ENV{SPAWNWIN_SWITCHED} });
        }
        exit 0;
    }
    if ($cmd eq 'display-message' && $mode eq 'unreadable-enter'
            && read_file($trace) =~ /^paste$/m
            && index($ARGV[-1], '#{pane_pid}') != -1
            && index($ARGV[-1], '#{pane_current_command}') != -1) {
        note('unreadable probe');
        exit 1;
    }
    if ($cmd eq 'display-message' && $mode eq 'census'
            && index($ARGV[-1], '#{pane_pid}') != -1
            && index($ARGV[-1], '#{pane_current_command}') != -1) {
        note('probe');
    }
    if ($cmd eq 'capture-pane' && $mode eq 'linger'
            && read_file($trace) =~ /^enter$/m && read_file($trace) !~ /^shell$/m) {
        my $screen = capture(@ARGV);
        if (index($screen, $ENV{SPAWNWIN_HEAD}) != -1) {
            note('linger capture');
            lose_agent($pane);
        }
        print $screen;
        exit 0;
    }
    if ($cmd eq 'capture-pane' && $mode eq 'retry-enter'
            && -e $ENV{SPAWNWIN_DROPPED_ENTER} && read_file($trace) !~ /^shell$/m) {
        my $screen = capture(@ARGV);
        my $tail = expected_tail();
        if (length $tail && index($screen, $tail) != -1) {
            note('retry capture');
            lose_agent($pane);
        }
        print $screen;
        exit 0;
    }
}
exec {$tmux} $tmux, @server, @ARGV;
"#;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Boundary {
    Paste,
    Enter,
    Result,
    LingerEnter,
    Live,
    UnreadableEnter,
    RefusedEnter,
    RetryEnter,
    Census,
}

impl Boundary {
    fn mode(self) -> &'static str {
        match self {
            Self::Paste => "paste",
            Self::Enter => "enter",
            Self::Result => "result",
            Self::LingerEnter => "linger",
            Self::Live => "live",
            Self::UnreadableEnter => "unreadable-enter",
            Self::RefusedEnter => "refused-enter",
            Self::RetryEnter => "retry-enter",
            Self::Census => "census",
        }
    }

    fn trace(self) -> &'static str {
        match self {
            Self::Paste => "load\nshell\n",
            Self::Enter => "load\npaste\nshell\n",
            Self::Result => "load\npaste\nenter\nshell\n",
            Self::LingerEnter => "load\npaste\nenter\nlinger capture\nshell\n",
            Self::Live => "load\npaste\nenter\n",
            Self::UnreadableEnter => "load\npaste\nunreadable probe\nenter\nunreadable probe\n",
            Self::RefusedEnter => "load\npaste\nenter\ntransport refused\n",
            Self::RetryEnter => "load\npaste\nenter\nretry capture\nshell\n",
            Self::Census => "load\nprobe\npaste\nprobe\nenter\nprobe\n",
        }
    }
}

fn shim_path(rig: &Rig) -> (String, String) {
    let inherited = env::var_os("PATH").expect("fixture PATH");
    let real = env::split_paths(&inherited)
        .map(|dir| dir.join("tmux"))
        .find(|path| path.is_file())
        .expect("real tmux");
    let bin = rig.scratch.join("spawnwin-bin");
    fs::create_dir(&bin).expect("shim directory");
    let shim = bin.join("tmux");
    fs::write(&shim, FAULT_TMUX).expect("tmux fault shim");
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).expect("executable shim");
    crate::warm::script(&shim);
    let path = env::join_paths(std::iter::once(bin).chain(env::split_paths(&inherited)))
        .expect("shim PATH");
    (
        real.into_os_string().into_string().expect("tmux path"),
        path.into_string().expect("shim path"),
    )
}

struct FaultRig {
    rig: Rig,
    profile: &'static str,
    composed: std::path::PathBuf,
    received: std::path::PathBuf,
    exit: std::path::PathBuf,
    frames: Option<Frames>,
}

struct Frames {
    start: std::path::PathBuf,
    next: std::path::PathBuf,
    switch: std::path::PathBuf,
    switched: std::path::PathBuf,
}

impl FaultRig {
    fn new(tag: &str, modelled: bool) -> Self {
        let rig = if modelled {
            Rig::new(tag)
        } else {
            opencode_startup_rig(tag)
        };
        assert!(
            rig.tmux(&["set-option", "-t", &rig.session, "default-shell", "/bin/sh"])
                .0
        );
        if modelled {
            assert!(
                rig.tmux(&["set-option", "-t", &rig.session, "default-size", "400x40"])
                    .0
            );
            let fake = rig.scratch.join("claude");
            let exit = rig.scratch.join("claude-exit");
            let source = fs::read_to_string(&fake).expect("the modelled fake");
            let loop_head = "while (1) {";
            assert_eq!(
                source.matches(loop_head).count(),
                1,
                "the fake's input loop"
            );
            let stoppable = format!("{loop_head}\n    last if -e \"{}\";", exit.display());
            let submit = "        open(my $fh, '>>', $out) or die;";
            assert_eq!(source.matches(submit).count(), 1, "the fake's submit");
            let drop_enter = rig.scratch.join("drop-enter");
            let dropped_enter = rig.scratch.join("dropped-enter");
            let optional_drop = format!(
                "        if (unlink \"{}\") {{\n            draw($buf);\n            open(my $seen, '>', \"{}\") or die; close($seen) or die;\n            next;\n        }}\n{submit}",
                drop_enter.display(),
                dropped_enter.display()
            );
            let source =
                source
                    .replacen(loop_head, &stoppable, 1)
                    .replacen(submit, &optional_drop, 1);
            fs::write(fake, source).expect("stoppable fake");
            Self {
                composed: rig.launched.clone(),
                received: rig.received.clone(),
                rig,
                profile: "fake",
                exit,
                frames: None,
            }
        } else {
            let control = rig.enable_opencode_profile();
            Self {
                rig,
                profile: "ocfake",
                composed: control.composed,
                received: control.received,
                exit: control.exit,
                frames: Some(Frames {
                    start: control.start_frame,
                    next: control.next_frame,
                    switch: control.switch,
                    switched: control.switched,
                }),
            }
        }
    }

    fn env(&self, boundary: Boundary, unproven: bool, tail: &str) -> Vec<(&'static str, String)> {
        let rig = &self.rig;
        let (real, path) = shim_path(rig);
        let mut vars = vec![
            ("PATH", path),
            ("SPAWNWIN_TMUX", real),
            ("SPAWNWIN_MODE", boundary.mode().to_owned()),
            ("SPAWNWIN_TRACE", self.trace_path().display().to_string()),
            ("SPAWNWIN_SESSION", rig.session.clone()),
            ("SPAWNWIN_COMPOSED", self.composed.display().to_string()),
            ("SPAWNWIN_RECEIVED", self.received.display().to_string()),
            ("SPAWNWIN_EXIT", self.exit.display().to_string()),
            ("SPAWNWIN_META", rig.dir.join("meta").display().to_string()),
            ("SPAWNWIN_TAIL", tail.to_owned()),
            ("SPAWNWIN_UNPROVEN", yes_no(unproven).to_owned()),
            (
                "SPAWNWIN_MODELLED",
                yes_no(self.frames.is_none()).to_owned(),
            ),
        ];
        if boundary == Boundary::LingerEnter {
            let frames = self.frames.as_ref().expect("unmodelled frames");
            let frame = format!("{}{LINGER_TASK}", "\n".repeat(19));
            fs::write(&frames.next, frame).expect("staged linger frame");
            vars.extend([
                ("SPAWNWIN_SWITCH", frames.switch.display().to_string()),
                ("SPAWNWIN_SWITCHED", frames.switched.display().to_string()),
                ("SPAWNWIN_HEAD", LINGER_HEAD.to_owned()),
            ]);
        }
        if boundary == Boundary::RetryEnter {
            vars.extend([
                (
                    "SPAWNWIN_DROP_ENTER",
                    rig.scratch.join("drop-enter").display().to_string(),
                ),
                (
                    "SPAWNWIN_DROPPED_ENTER",
                    rig.scratch.join("dropped-enter").display().to_string(),
                ),
            ]);
        }
        vars
    }

    fn trace_path(&self) -> std::path::PathBuf {
        self.rig.scratch.join("spawnwin-trace")
    }

    fn trace(&self) -> String {
        fs::read_to_string(self.trace_path()).expect("delivery transport trace")
    }

    fn start_live(&self, tag: &str) {
        let (_, stdout, stderr) = self.rig.run(
            ae::cli::SPAWN,
            &[tag, "--using", self.profile, "--", "Read the workspace."],
        );
        assert!(stdout.contains("Spawned"), "{stdout}\n{stderr}");
        fs::write(&self.received, "").expect("begin a separate delivery receipt");
    }

    fn pane(&self) -> String {
        self.rig
            .panes()
            .into_iter()
            .find(|(_, slot, _)| slot == "spawned.0")
            .expect("spawned pane")
            .0
    }
}

const fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

fn env_refs<'a>(vars: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
    vars.iter()
        .map(|(key, value)| (*key, value.as_str()))
        .collect()
}

fn spawn_at_boundary(tag: &str, boundary: Boundary, unproven: bool, modelled: bool) {
    let fixture = FaultRig::new(tag, modelled);
    let rig = &fixture.rig;
    let task = if boundary == Boundary::LingerEnter {
        LINGER_TASK
    } else {
        TASK
    };
    // The id is minted inside the spawn, so the shim's completion locator is
    // the stable head of the return sentence; the full brief below is built
    // from the id the journal records and compared byte for byte.
    let locator = format!("{task} — When done, reply back via: ");
    let mut vars = fixture.env(boundary, unproven, &locator);
    vars.push(("SPAWNWIN_DYNAMIC", "yes".to_owned()));
    let (code, stdout, stderr) = rig.run_with_env(
        ae::cli::SPAWN,
        &[tag, "--using", fixture.profile, "--", task],
        &env_refs(&vars),
    );
    let assignment = super::spawntask_spec::single_assign_id(&rig.events());
    let tail = format!(
        "{}/reply --as \"{tag}\" \"{assignment}\" \"<your reply>\"",
        rig.dir.display()
    );
    let brief = format!("{task} — When done, reply back via: {tail}");

    let trace = fixture.trace();
    let diagnostic = format!("trace: {trace:?}\nstdout: {stdout}\nstderr: {stderr}");
    let retry = ae::brief_retry::path(&rig.dir, "spawned.0");
    if modelled && boundary == Boundary::Result {
        let server =
            ae::inventory::ServerId::Selected(ae::meta::Selector::Socket(rig.sock.clone()));
        assert_eq!(
            ae::deliver::still_staged(
                &server,
                &fixture.pane(),
                ae::tool::InputModel::BorderDelimited
            ),
            ae::deliver::SubmitState::Submitted,
            "the dead modelled pane's stale clear composer still reads as submitted: {diagnostic}"
        );
    }
    if boundary == Boundary::Live {
        assert_eq!(code, Some(0), "{diagnostic}");
        assert_eq!(trace, boundary.trace(), "{diagnostic}");
        assert!(stdout.contains("Spawned"), "{diagnostic}");
        let normalized = fs::read_to_string(&fixture.received)
            .expect("receipt")
            .replace('\r', "\n");
        assert_eq!(normalized.matches(&brief).count(), 1, "{normalized:?}");
        assert!(!retry.exists(), "{diagnostic}");
        return;
    }
    assert_eq!(trace, boundary.trace(), "{diagnostic}");
    assert_eq!(code, Some(1), "{diagnostic}");
    assert!(stderr.contains("SPAWN INCOMPLETE"), "{diagnostic}");
    assert!(!stdout.contains("Spawned"), "{diagnostic}");
    if unproven {
        assert!(stderr.contains("inspect the seat"), "{diagnostic}");
    } else {
        assert!(stderr.contains("the agent is GONE"), "{diagnostic}");
    }
    assert_eq!(
        fs::read_to_string(rig.dir.join(format!("undelivered.{tag}.txt")))
            .expect("the recovery body"),
        brief,
        "{diagnostic}"
    );
    if boundary == Boundary::Paste {
        assert!(
            fs::read_to_string(&fixture.received)
                .expect("receipt")
                .is_empty(),
            "{diagnostic}"
        );
        // A proven exit now puts the tool's last line in the spawn reason.
        // The delivery refusal itself still says that it withheld the paste.
        let withheld = if unproven {
            "NOTHING was pasted"
        } else {
            "Nothing pasted;"
        };
        assert!(stderr.contains(withheld), "{diagnostic}");
        assert_eq!(retry.exists(), unproven, "{diagnostic}");
    } else {
        let detail = stderr.to_ascii_lowercase();
        assert!(!detail.contains("nothing was pasted"), "{diagnostic}");
        assert!(!detail.contains("nothing pasted"), "{diagnostic}");
        assert!(
            !detail.contains("re-send") && !detail.contains("send to the existing agent"),
            "{diagnostic}"
        );
        assert!(!retry.exists(), "{diagnostic}");
    }
}

#[test]
fn spawnwin_dead_before_paste_withholds_the_buffer() {
    spawn_at_boundary("swpaste", Boundary::Paste, false, false);
}

#[test]
fn spawnwin_unproven_before_paste_preserves_the_guarded_retry() {
    spawn_at_boundary("swearly", Boundary::Paste, true, false);
}

#[test]
fn spawnwin_dead_after_paste_withholds_enter() {
    spawn_at_boundary("swenter", Boundary::Enter, false, false);
}

#[test]
fn spawnwin_unproven_after_paste_requires_inspection_without_retry() {
    spawn_at_boundary("swlate", Boundary::Enter, true, false);
}

#[test]
fn spawnwin_death_after_enter_refuses_an_unverified_spawn() {
    spawn_at_boundary("swresult", Boundary::Result, false, false);
}

#[test]
fn spawnwin_unproven_after_enter_refuses_an_unverified_spawn() {
    spawn_at_boundary("swnoproof", Boundary::Result, true, false);
}

#[test]
fn spawnwin_death_after_linger_capture_withholds_its_enter() {
    spawn_at_boundary("swlinger", Boundary::LingerEnter, false, false);
}

#[test]
fn spawnwin_a_live_unmodelled_seat_receives_the_multiline_brief_once() {
    spawn_at_boundary("swlive", Boundary::Live, false, false);
}

#[test]
fn spawnwin_a_modelled_dead_pane_receives_no_paste() {
    spawn_at_boundary("swclpaste", Boundary::Paste, false, true);
}

#[test]
fn spawnwin_a_modelled_pane_dying_after_paste_receives_no_enter() {
    spawn_at_boundary("swclenter", Boundary::Enter, false, true);
}

#[test]
fn spawnwin_an_unproven_modelled_pane_receives_no_enter() {
    spawn_at_boundary("swclunknown", Boundary::Enter, true, true);
}

#[test]
fn spawnwin_a_modelled_seat_dying_after_verification_receives_no_retry_enter() {
    spawn_at_boundary("swclretry", Boundary::RetryEnter, false, true);
}

#[test]
fn spawnwin_a_modelled_pane_dying_after_enter_refuses_despite_clear_composer() {
    spawn_at_boundary("swclresult", Boundary::Result, false, true);
}

#[test]
fn spawnwin_an_ordinary_send_to_a_newly_dead_seat_refuses() {
    let fixture = FaultRig::new("swsend", false);
    let rig = &fixture.rig;
    fixture.start_live("swsend");
    let before = rig.events();
    let boundary = Boundary::Enter;
    let vars = fixture.env(boundary, false, "Check the delivery receipt.");
    let (code, stdout, stderr) =
        rig.run_with_env(ae::cli::SEND, &["swsend", TASK], &env_refs(&vars));
    let trace = fixture.trace();
    let diagnostic = format!("trace: {trace:?}\nstdout: {stdout}\nstderr: {stderr}");
    assert_eq!(code, Some(1), "{diagnostic}");
    assert_eq!(trace, boundary.trace(), "{diagnostic}");
    assert_eq!(rig.events(), before, "a late dead refusal adds no row");
    assert!(
        !stderr.to_ascii_lowercase().contains("re-send"),
        "{diagnostic}"
    );
}

#[test]
fn spawnwin_an_ordinary_send_keeps_its_unproven_fallback() {
    let fixture = FaultRig::new("swsunknown", false);
    fixture.start_live("swsunknown");
    let boundary = Boundary::UnreadableEnter;
    let vars = fixture.env(boundary, false, "Check the delivery receipt.");
    let (code, stdout, stderr) =
        fixture
            .rig
            .run_with_env(ae::cli::SEND, &["swsunknown", TASK], &env_refs(&vars));
    let trace = fixture.trace();
    let diagnostic = format!("trace: {trace:?}\nstdout: {stdout}\nstderr: {stderr}");
    assert_eq!(code, Some(0), "{diagnostic}");
    assert_eq!(trace, boundary.trace(), "{diagnostic}");
}

fn compaction_at_boundary(boundary: Boundary, test_name: &str, tag: &str) {
    use ae::deliver::{self, GuardedRequest, Leg};
    use ae::inventory::ServerId;
    use ae::meta::Selector;
    use ae::tool::InputModel;
    use std::path::PathBuf;
    use std::time::Duration;

    const COMPACT: &str = "/compact";
    if let Some(dir) = env::var_os("SPAWNWIN_COMPACT_DIR") {
        let dir = PathBuf::from(dir);
        let scratch = dir
            .parent()
            .and_then(std::path::Path::parent)
            .expect("test root");
        let server = ServerId::Selected(Selector::Socket(scratch.join("sock")));
        let session = dir
            .file_name()
            .and_then(|name| name.to_str())
            .expect("session");
        let pane = env::var("SPAWNWIN_COMPACT_PANE").expect("pane");
        let request = GuardedRequest {
            dir: &dir,
            server: &server,
            pane: &pane,
            pane_slot: "spawned.0",
            target_session: session,
            own_session: session,
            model: InputModel::BorderDelimited,
            text: COMPACT,
            defer: Duration::ZERO,
        };
        let result = deliver::deliver_guarded(&request, || {
            ae::store::lock(&scratch.join("compact-life"), Duration::ZERO)
                .map_err(|_| Leg::LifecycleLocked)
        });
        assert!(matches!(result, Err(deliver::EnterFailed)), "{result:?}");
        return;
    }

    let fixture = FaultRig::new(tag, true);
    fixture.start_live(tag);
    let vars = fixture.env(boundary, false, COMPACT);
    let executable = env::current_exe().expect("integration test binary");
    let output = super::super::cli::helper(&executable)
        .args(["--exact", test_name])
        .envs(vars)
        .env("SPAWNWIN_COMPACT_DIR", &fixture.rig.dir)
        .env("SPAWNWIN_COMPACT_PANE", fixture.pane())
        .output()
        .expect("isolated compaction test");
    let trace = fixture.trace();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let diagnostic = format!("trace: {trace:?}\nstdout: {stdout}\nstderr: {stderr}");
    assert_eq!(trace, boundary.trace(), "{diagnostic}");
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{diagnostic}"
    );
}

#[test]
fn spawnwin_compaction_withholds_enter_after_the_agent_exits() {
    compaction_at_boundary(
        Boundary::Enter,
        "spawn::spawnwin_spec::spawnwin_compaction_withholds_enter_after_the_agent_exits",
        "swcompact",
    );
}

#[test]
fn spawnwin_a_transport_enter_refusal_on_a_live_compaction_is_enter_failed() {
    compaction_at_boundary(
        Boundary::RefusedEnter,
        "spawn::spawnwin_spec::spawnwin_a_transport_enter_refusal_on_a_live_compaction_is_enter_failed",
        "swkeyfail",
    );
}

#[test]
fn spawnwin_the_brief_retry_gives_up_on_death_after_its_first_enter() {
    let tag = "swretry";
    let fixture = FaultRig::new(tag, false);
    let rig = &fixture.rig;
    let frames = fixture.frames.as_ref().expect("unmodelled frames");
    fs::write(&frames.start, OPENCODE_HIGHLIGHTS_SESSION).expect("startup modal");
    fs::write(&frames.next, OPENCODE_IDLE_SESSION).expect("idle composer");
    let (code, _, stderr) = rig.run(
        ae::cli::SPAWN,
        &[tag, "--using", fixture.profile, "--", TASK],
    );
    assert_eq!(code, Some(1), "{stderr}");
    let record = ae::brief_retry::path(&rig.dir, "spawned.0");
    assert!(
        record.is_file(),
        "the modal armed the ordinary guarded retry: {stderr}"
    );
    fs::write(&frames.switch, "").expect("dismiss the fixture's startup modal");
    wait_for_path(&frames.switched, "idle composer");

    let boundary = Boundary::Result;
    let assignment = super::spawntask_spec::single_assign_id(&rig.events());
    let tail = format!(
        "{}/reply --as \"{tag}\" \"{assignment}\" \"<your reply>\"",
        rig.dir.display()
    );
    let mut vars = fixture.env(boundary, false, &tail);
    vars.push(("SPAWNWIN_DYNAMIC", "yes".to_owned()));
    vars.push(("_AE_EVENT_ACTION", ae::brief_retry::RETRY_ACTION.to_owned()));
    let before = rig.events();
    let (code, stdout, stderr) = rig.run_with_env(ae::cli::SEND, &[tag, ""], &env_refs(&vars));
    let trace = fixture.trace();
    let diagnostic = format!("trace: {trace:?}\nstdout: {stdout}\nstderr: {stderr}");
    assert_eq!(trace, boundary.trace(), "{diagnostic}");
    assert_eq!(code, Some(1), "{diagnostic}");
    assert!(
        !record.exists(),
        "a late fault does not re-arm: {diagnostic}"
    );
    let after = rig.events();
    let events = after.strip_prefix(&before).expect("append-only events");
    assert!(events.contains("\"action\":\"brief-gave-up\""), "{events}");
    assert!(
        !events.contains("\"action\":\"brief-delivered\""),
        "{events}"
    );
}

fn interrupt_at_boundary(tag: &str, boundary: Boundary, expected: i32) {
    let fixture = FaultRig::new(tag, false);
    fixture.start_live(tag);
    let vars = fixture.env(boundary, false, "Check the delivery receipt.");
    let (code, stdout, stderr) =
        fixture
            .rig
            .run_with_env(ae::cli::INTERRUPT, &[tag, TASK], &env_refs(&vars));
    let trace = fixture.trace();
    let diagnostic = format!("trace: {trace:?}\nstdout: {stdout}\nstderr: {stderr}");
    assert_eq!(trace, boundary.trace(), "{diagnostic}");
    assert_eq!(code, Some(expected), "{diagnostic}");
}

#[test]
fn spawnwin_interrupt_withholds_enter_on_late_death() {
    interrupt_at_boundary("swintdead", Boundary::Enter, 1);
}

#[test]
fn spawnwin_interrupt_keeps_its_unproven_fallback() {
    interrupt_at_boundary("swintunknown", Boundary::UnreadableEnter, 0);
}

fn context_at_boundary(tag: &str, boundary: Boundary, expected: i32) -> (String, String) {
    let fixture = FaultRig::new(tag, false);
    let rig = &fixture.rig;
    fixture.start_live(tag);

    // A rename after this seat's launch makes a real context notice due.
    let summary = format!("prior-name -> {}", rig.session);
    let rename = ae::state::event_line(
        ae::time::Timestamp::now(),
        "ae:rename",
        "rename",
        "",
        &summary,
    );
    ae::store::open(&rig.dir)
        .append_event(&rename)
        .expect("append a complete rename record");
    let before = rig.events();
    let mut vars = fixture.env(boundary, false, "goal: none");
    vars.push(("_AE_EVENT_ACTION", "session-notice-due".to_owned()));
    let (code, stdout, stderr) = rig.run_with_env(ae::cli::SEND, &[tag, ""], &env_refs(&vars));
    let trace = fs::read_to_string(fixture.trace_path()).unwrap_or_default();
    let after = rig.events();
    let added = after
        .strip_prefix(&before)
        .expect("append-only notice events");
    let diagnostic = format!(
        "exit: {code:?}\ntrace: {trace:?}\nstdout: {stdout}\nstderr: {stderr}\nevents: {added}"
    );
    assert_eq!(trace, boundary.trace(), "{diagnostic}");
    assert_eq!(code, Some(expected), "{diagnostic}");
    assert!(
        added.contains("\"action\":\"session-notice-attempt\""),
        "{added}"
    );
    let terminal = if expected == 0 {
        "\"action\":\"session-notice\""
    } else {
        "\"action\":\"session-notice-failed\""
    };
    assert!(added.contains(terminal), "{added}");
    assert!(
        expected == 0 || !added.contains("\"action\":\"session-notice\""),
        "{added}"
    );
    (stdout, stderr)
}

#[test]
fn spawnwin_context_withholds_enter_on_late_death() {
    context_at_boundary("swctxdead", Boundary::Enter, 1);
}

#[test]
fn spawnwin_context_keeps_its_unproven_fallback() {
    context_at_boundary("swctxunknown", Boundary::UnreadableEnter, 0);
}

#[test]
fn spawnwin_an_unproven_modelled_pane_receives_no_paste() {
    spawn_at_boundary("swmodunknownpaste", Boundary::Paste, true, true);
}

#[test]
fn spawnwin_an_unproven_modelled_pane_after_enter_refuses_spawn() {
    spawn_at_boundary("swmodunknownresult", Boundary::Result, true, true);
}

#[test]
fn spawnwin_unproven_after_linger_capture_withholds_its_enter() {
    spawn_at_boundary("swlingerunknown", Boundary::LingerEnter, true, false);
}

#[test]
fn spawnwin_compaction_withholds_retry_enter_after_the_agent_exits() {
    compaction_at_boundary(
        Boundary::RetryEnter,
        "spawn::spawnwin_spec::spawnwin_compaction_withholds_retry_enter_after_the_agent_exits",
        "swcompactretry",
    );
}

/// The agent is proven gone after the last Enter: no stream calls the text
/// delivered, and the refusal sends a person to the pane.
fn assert_told_gone_after_enter(stdout: &str, stderr: &str, diagnostic: &str) {
    assert!(!stdout.contains("outcome:"), "a receipt: {diagnostic}");
    let said = format!("{stdout}{stderr}");
    assert!(
        !said.to_ascii_lowercase().contains("delivered"),
        "{diagnostic}"
    );
    crate::support::assert_sends_a_person_to_the_pane(&said, diagnostic);
}

/// No row of `action` calls the text delivered. A failure record and an
/// unconfirmed row are allowed.
fn assert_no_delivered_row(added: &str, action: &str, diagnostic: &str) {
    let kind = format!("\"action\":\"{action}\"");
    for row in added.lines().filter(|row| row.contains(&kind)) {
        assert!(row.contains("\"summary\":\"[unconfirmed] "), "{diagnostic}");
    }
}

/// One ordinary send to a seat spawned by `tag`, under `boundary`.
fn send_at_boundary(
    tag: &str,
    modelled: bool,
    boundary: Boundary,
    unproven: bool,
) -> (Option<i32>, String, String, String) {
    let fixture = FaultRig::new(tag, modelled);
    let rig = &fixture.rig;
    fixture.start_live(tag);
    let before = rig.events();
    let vars = fixture.env(boundary, unproven, "Check the delivery receipt.");
    let (code, stdout, stderr) = rig.run_with_env(ae::cli::SEND, &[tag, TASK], &env_refs(&vars));
    let trace = fixture.trace();
    let added = rig
        .events()
        .strip_prefix(&before)
        .expect("append-only send events")
        .to_owned();
    let diagnostic =
        format!("trace: {trace:?}\nstdout: {stdout}\nstderr: {stderr}\nevents: {added}");
    assert_eq!(trace, boundary.trace(), "{diagnostic}");
    (code, stdout, stderr, added)
}

fn assert_a_send_dying_during_its_enter_refuses(tag: &str, modelled: bool) {
    let (code, stdout, stderr, added) = send_at_boundary(tag, modelled, Boundary::Result, false);
    let diagnostic = format!("stdout: {stdout}\nstderr: {stderr}\nevents: {added}");
    assert_eq!(code, Some(1), "{diagnostic}");
    assert_no_delivered_row(&added, "send", &diagnostic);
    assert_told_gone_after_enter(&stdout, &stderr, &diagnostic);
}

#[test]
fn spawnwin_a_send_dying_during_its_enter_is_not_delivered() {
    assert_a_send_dying_during_its_enter_refuses("lrsend", false);
}

/// The dead pane's stale empty composer reads as a proved submit.
#[test]
fn spawnwin_a_modelled_send_dying_during_its_enter_is_not_delivered() {
    assert_a_send_dying_during_its_enter_refuses("lrsendm", true);
}

/// A shell that no record names proves no death: today's answer stays.
fn assert_an_unproven_shell_after_enter_keeps_the_answer(tag: &str, modelled: bool) {
    let (code, stdout, stderr, added) = send_at_boundary(tag, modelled, Boundary::Result, true);
    let diagnostic = format!("stdout: {stdout}\nstderr: {stderr}\nevents: {added}");
    assert_eq!(code, Some(0), "{diagnostic}");
    assert!(stdout.contains("outcome:"), "{diagnostic}");
    assert!(added.contains("\"action\":\"send\""), "{diagnostic}");
}

#[test]
fn spawnwin_a_send_keeps_its_answer_for_an_unproven_shell_after_enter() {
    assert_an_unproven_shell_after_enter_keeps_the_answer("lrunk", false);
}

#[test]
fn spawnwin_a_modelled_send_keeps_its_answer_for_an_unproven_shell_after_enter() {
    assert_an_unproven_shell_after_enter_keeps_the_answer("lrunkm", true);
}

/// Under a restricted process table a hidden foreground reads `Obscured`
/// although the record still names the tool: today's answer stays. The dead
/// pane is the only one whose shell makes ae ask `ps` at all.
#[cfg(target_os = "linux")]
#[test]
fn spawnwin_a_send_keeps_its_answer_for_a_hidden_shell_after_enter() {
    let tag = "lrhidden";
    let fixture = FaultRig::new(tag, false);
    let rig = &fixture.rig;
    fixture.start_live(tag);
    let before = rig.events();
    let boundary = Boundary::Result;
    let vars = fixture.env(boundary, false, "Check the delivery receipt.");
    let root = rig
        .tmux(&[
            "display-message",
            "-p",
            "-t",
            &fixture.pane(),
            "#{pane_pid}",
        ])
        .1
        .trim()
        .to_owned();
    let asked = rig.scratch.join("foreground-asked");
    let ps = rig.scratch.join("spawnwin-bin").join("ps");
    let script = HIDING_PS
        .replace(
            "__REAL__",
            &crate::autotrust_spec::real_ps().display().to_string(),
        )
        .replace("__ROOT__", &root)
        .replace("__ASKED__", &asked.display().to_string());
    fs::write(&ps, script).expect("ps fault shim");
    fs::set_permissions(&ps, fs::Permissions::from_mode(0o755)).expect("executable shim");
    crate::warm::script(&ps);
    let (code, stdout, stderr) = rig.run_with_env(ae::cli::SEND, &[tag, TASK], &env_refs(&vars));
    let trace = fixture.trace();
    let added = rig
        .events()
        .strip_prefix(&before)
        .expect("append-only send events")
        .to_owned();
    let diagnostic =
        format!("trace: {trace:?}\nstdout: {stdout}\nstderr: {stderr}\nevents: {added}");
    assert_eq!(trace, boundary.trace(), "{diagnostic}");
    assert!(
        asked.is_file(),
        "the hidden foreground was read: {diagnostic}"
    );
    assert_eq!(code, Some(0), "{diagnostic}");
    assert!(stdout.contains("outcome:"), "{diagnostic}");
    assert!(added.contains("\"action\":\"send\""), "{diagnostic}");
}

/// A `ps` under which pid 1 is hidden and the pane root's terminal is held by
/// a group the table does not list.
#[cfg(target_os = "linux")]
const HIDING_PS: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
my ($real, $root, $asked) = ('__REAL__', '__ROOT__', '__ASKED__');
my %flag;
for my $at (0 .. $#ARGV - 1) {
    $flag{$ARGV[$at]} = $ARGV[$at + 1] if $ARGV[$at] eq '-o' || $ARGV[$at] eq '-p';
}
if (($flag{'-p'} // '') eq $root && ($flag{'-o'} // '') eq 'pgid=,tpgid=,tty=') {
    open(my $mark, '>', $asked) or die "asked: $!";
    close($mark);
    print "$root 999999999 pts/0\n";
    exit 0;
}
exec { $real } $real, @ARGV if defined $flag{'-p'};
open(my $ps, '-|', $real, @ARGV) or die "ps: $!";
my @rows = <$ps>;
close($ps);
my $code = $? >> 8;
print grep { !/\A\s*1\s/ } @rows;
exit $code;
"#;

/// One pane read before the paste, one before the Enter, and one after it:
/// the whole price of the last read, with no loop.
fn assert_a_living_send_reads_the_pane_once_more(tag: &str, modelled: bool) {
    let (code, stdout, stderr, _) = send_at_boundary(tag, modelled, Boundary::Census, false);
    assert_eq!(code, Some(0), "{stdout}\n{stderr}");
    assert!(stdout.contains("outcome:"), "{stdout}\n{stderr}");
}

#[test]
fn spawnwin_a_living_send_reads_the_pane_once_after_its_enter() {
    assert_a_living_send_reads_the_pane_once_more("lrone", false);
}

#[test]
fn spawnwin_a_living_modelled_send_reads_the_pane_once_after_its_enter() {
    assert_a_living_send_reads_the_pane_once_more("lronem", true);
}

#[test]
fn spawnwin_an_interrupt_dying_during_its_enter_is_not_delivered() {
    let tag = "lrint";
    let fixture = FaultRig::new(tag, false);
    let rig = &fixture.rig;
    fixture.start_live(tag);
    let before = rig.events();
    let boundary = Boundary::Result;
    let vars = fixture.env(boundary, false, "Check the delivery receipt.");
    let (code, stdout, stderr) =
        rig.run_with_env(ae::cli::INTERRUPT, &[tag, TASK], &env_refs(&vars));
    let trace = fixture.trace();
    let added = rig
        .events()
        .strip_prefix(&before)
        .expect("append-only interrupt events")
        .to_owned();
    let diagnostic =
        format!("trace: {trace:?}\nstdout: {stdout}\nstderr: {stderr}\nevents: {added}");
    assert_eq!(trace, boundary.trace(), "{diagnostic}");
    assert_eq!(code, Some(1), "{diagnostic}");
    assert_no_delivered_row(&added, "interrupt", &diagnostic);
    assert_told_gone_after_enter(&stdout, &stderr, &diagnostic);
}

#[test]
fn spawnwin_a_context_notice_dying_during_its_enter_is_not_delivered() {
    let (stdout, stderr) = context_at_boundary("lrctx", Boundary::Result, 1);
    assert_told_gone_after_enter(&stdout, &stderr, &format!("{stdout}\n{stderr}"));
}
