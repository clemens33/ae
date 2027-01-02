//! Frozen acceptance (dialogseat, live half): a Claude seat held at the
//! settings-variant folder-trust dialog, drawn in a pane SHORTER than the
//! modal, is reported by the relay at once, by the watchdog as needs-human and
//! by a launch and a resume, and no key ever reaches the dialog with
//! `auto_trust = on`. Real private tmux, real `ae` binary and owners; only the
//! vendor UI is fake: a native perl copy named `claude` that draws a measured
//! frame (`tests/fixtures/dialogseat/`) and records every input byte.
//!
//! This half names no new type, so it runs unchanged against the base: every
//! wording pin is a literal. The kind words ("trust") and the action word
//! ("attach") are the ones `dialogseat_spec` pins on `DialogKind`.
#![allow(
    clippy::disallowed_methods,
    reason = "acceptance fixtures own private filesystem, environment and tmux state"
)]

use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::cli::OwnedScratch;
use super::parity::{
    Invocation,
    capture::{ExitOutcome, raw},
};
use super::watchdog_step::Stepper;
use ae::deliver;
use ae::events::Event;
use ae::inventory::ServerId;
use ae::meta::Selector;
use ae::tool::{Composed, ToolKind};

/// 40x12, 1 permission: rule and question are above the visible screen.
const SHORT_40: &str =
    include_str!("../fixtures/dialogseat/claude-2.1.330-settings-40x12.history.txt");
/// 80x24, 40 permissions + hooks + `.mcp.json`: 27 rows from rule to hint.
pub(super) const MCP40_80: &str =
    include_str!("../fixtures/dialogseat/claude-2.1.330-mcp40-80x24.history.txt");
/// Grok's folder trust question, whole and cut at the pane edge.
const GROK_80: &str = include_str!("../fixtures/dialogseat/grok-1.0.116-trust-80x24.txt");
const GROK_39: &str = include_str!("../fixtures/dialogseat/grok-1.0.116-trust-39x23.txt");
const GROK_QUESTION: &str = "Do you trust the contents";
const UUID: &str = "0199c0de-bbbb-4890-abcd-ef0123456789";
const TITLE: &str = "Accessing workspace:";
const HINT: &str = "Enter to confirm · Esc to cancel";
const LOADS: &str = "Trusting this folder loads .claude/settings.json";
/// The measured warning head, as the 80-column frame draws it on one row.
const PERMS_40: &str = "pre-approves 40 tool permissions";
/// The deferral a quiet gate would spend on an occupied composer; a refusal
/// "at once" ends in well under half of it.
const DEFER: Duration = Duration::from_mins(1);
/// The bound of a wait on evidence; a passing run spends none of it (#234).
const WITNESS_WAIT: Duration = Duration::from_mins(1);
/// A safety against a hung launch, never the measure of "bounded" (#234).
const LAUNCH_HANG: Duration = Duration::from_mins(10);
/// A launch-wide observation spends pane reads, not seconds: the fast path
/// reads a pane a handful of times, a per-seat long poll reads it 60+ times.
const LAUNCH_READS: usize = 60;

/// The fake vendor: draws `<root>/frame` from the top of a cleared screen, so a
/// frame taller than the pane scrolls its first rows into history exactly as
/// the real harness does, then records every input byte in `<root>/wire`.
/// `<root>/drain` is acknowledged by `<root>/drained` after the bytes already
/// queued on its terminal were read. A frame renamed to `<root>/next` is drawn
/// in place of the first one.
const VENDOR: &str = r#"use strict;
use warnings;
my $root = shift @ARGV;
system('stty raw -echo') == 0 or die 'stty';
binmode STDIN; binmode STDOUT; $| = 1;
sub get { my ($p) = @_; open(my $f, '<:raw', $p) or return ''; local $/; return <$f> // ''; }
sub put { my ($p,$s) = @_; open(my $f, '>:raw', $p) or die $p; print $f $s; close $f; }
sub logline { my ($p,$s) = @_; open(my $f, '>>:raw', $p) or die $p; print $f $s; close $f; }
sub draw { my $frame = get("$root/frame"); $frame =~ s/\r?\n/\r\n/g; $frame =~ s/\r\n\z//;
    print "\e[H\e[2J", $frame; }
draw();
put("$root/ready.tmp", "$$"); rename("$root/ready.tmp", "$root/ready") or die 'ready';
while (1) {
    my $bits = ''; vec($bits, fileno(STDIN), 1) = 1;
    if (select($bits, undef, undef, 0.01) > 0) {
        my $bytes; last unless sysread(STDIN, $bytes, 4096);
        logline("$root/wire", $bytes);
        next;
    }
    if (-e "$root/next") { rename("$root/next", "$root/frame") or die 'next'; draw(); }
    if (-e "$root/drain") { unlink "$root/drain"; put("$root/drained", 'yes'); }
}
"#;

/// `<root>/bin/tmux`: counts the pane reads on this fixture's socket and keeps
/// the watchdog's notices, then runs the real tmux unchanged. While `<root>/blind`
/// exists every pane read fails.
const TMUX: &str = r#"#!/usr/bin/perl
use strict; use warnings;
my $root = '__ROOT__'; my $real = '__TMUX__';
my $owned = grep { $_ eq "$root/sock" } @ARGV;
if ($owned && grep { $_ eq 'capture-pane' } @ARGV) {
    open(my $log, '>>', "$root/captures") or die; print $log "capture\n"; close $log;
    exit 1 if -e "$root/blind";
}
if ($owned && (grep { $_ eq 'display-message' } @ARGV) && $ARGV[-1] =~ /^\[ae watchdog\] /) {
    open(my $log, '>>', "$root/notifications") or die; print $log "$ARGV[-1]\n"; close $log;
}
exec {$real} $real, @ARGV; die 'tmux exec';
"#;

fn text(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

fn write(path: impl AsRef<Path>, body: impl AsRef<[u8]>) {
    assert!(fs::write(path, body).is_ok(), "setup: fixture write");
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

fn real_tmux(root: &Path) -> String {
    let (out, err) = (root.join("which.out"), root.join("which.err"));
    let status = raw::run(&Invocation::new("which").arg("tmux"), root, &out, &err)
        .unwrap_or_else(|why| panic!("setup: which tmux: {why}"));
    assert!(
        matches!(status.outcome(), ExitOutcome::Code(0)),
        "setup: which"
    );
    let real = text(&out).trim().to_owned();
    assert!(Path::new(&real).is_absolute(), "setup: real tmux path");
    real
}

/// The native fake named `claude`, the vendor script and the counting tmux
/// wrapper, all under `<root>/bin` and `<root>`.
pub(super) fn install_fakes(root: &Path, frame: &str) {
    for dir in [root.join("bin"), root.join("tmp")] {
        assert!(fs::create_dir_all(dir).is_ok(), "setup: directories");
    }
    assert!(
        fs::copy("/usr/bin/perl", root.join("bin/claude")).is_ok(),
        "setup: native fake vendor named claude"
    );
    write(root.join("vendor.pl"), VENDOR);
    write(root.join("frame"), frame);
    write(root.join("wire"), "");
    let wrapper = TMUX
        .replace("__ROOT__", &root.display().to_string())
        .replace("__TMUX__", &real_tmux(root));
    write(root.join("bin/tmux"), wrapper);
    assert!(
        fs::set_permissions(root.join("bin/tmux"), fs::Permissions::from_mode(0o755)).is_ok(),
        "setup: executable wrapper"
    );
}

/// Every byte the fake read, after the bytes queued on its terminal drained.
fn wire(root: &Path) -> String {
    let _ = fs::remove_file(root.join("drained"));
    write(root.join("drain"), "drain");
    wait_within("the fake drained its input", WITNESS_WAIT, || {
        root.join("drained").is_file()
    });
    text(root.join("wire"))
}

fn pane_reads(root: &Path) -> usize {
    text(root.join("captures")).lines().count()
}

fn events(path: &Path) -> Vec<Event> {
    text(path)
        .lines()
        .filter_map(|line| Event::parse_line(line).ok())
        .collect()
}

fn no_auto_answer(events: &[Event]) {
    assert!(
        events.iter().all(|e| !e.action.starts_with("auto-trust")),
        "auto_trust reserved or answered an unmeasured variant: {events:?}"
    );
}

/// One seat, `main` = agent `lead`, in session `s` of a private server, its
/// pane `cols` x `rows` drawing `frame`.
struct Seat {
    scratch: OwnedScratch,
    root: PathBuf,
    dir: PathBuf,
    pane: String,
    daemon: Option<JoinHandle<()>>,
    stepper: RefCell<Option<Stepper>>,
}

impl Seat {
    /// A claude seat whose modal is taller than its pane.
    fn new(tag: &str, cols: u16, rows: u16, frame: &str) -> Self {
        let seat = Self::on("claude", tag, (cols, rows), frame);
        // The frame is drawn whole before ready; the setup proves the CLIPPED
        // shape: the hint on screen, the title only in history.
        let screen = seat.tmux(&["capture-pane", "-p", "-t", &seat.pane]);
        assert!(
            screen.contains(HINT) && !screen.contains(TITLE),
            "setup: the modal is taller than the pane: {screen}"
        );
        let history = seat.tmux(&["capture-pane", "-p", "-S", "-", "-t", &seat.pane]);
        assert!(history.contains(TITLE), "setup: the title is in history");
        seat
    }

    /// A grok seat that shows the folder trust question.
    fn grok(tag: &str, cols: u16, rows: u16, frame: &str) -> Self {
        let seat = Self::on("grok", tag, (cols, rows), frame);
        let screen = seat.tmux(&["capture-pane", "-p", "-t", &seat.pane]);
        assert!(
            screen.contains(GROK_QUESTION) && screen.contains("No, quit"),
            "setup: the question is on the screen: {screen}"
        );
        seat
    }

    fn on(tool: &str, tag: &str, (cols, rows): (u16, u16), frame: &str) -> Self {
        let mut scratch = OwnedScratch::root("ds", tag);
        let root =
            fs::canonicalize(scratch.path()).unwrap_or_else(|why| panic!("setup: scratch: {why}"));
        scratch.add_tmux_server(root.join("sock"));
        let dir = root.join("sessions/s");
        assert!(fs::create_dir_all(&dir).is_ok(), "setup: session dir");
        install_fakes(&root, frame);
        if tool != "claude" {
            assert!(
                fs::rename(root.join("bin/claude"), root.join("bin").join(tool)).is_ok(),
                "setup: native fake vendor named {tool}"
            );
        }
        write(
            root.join("config"),
            "[workspace]\nauto_trust = on\nquota = off\nauto_upgrade = off\ntheme = off\nmotion = off\n",
        );
        let mut seat = Self {
            scratch,
            root,
            dir,
            pane: String::new(),
            daemon: None,
            stepper: RefCell::new(None),
        };
        let command = format!("exec {0}/bin/{tool} {0}/vendor.pl {0}", seat.root.display());
        let (cols, rows) = (cols.to_string(), rows.to_string());
        seat.tmux(&[
            "-f",
            "/dev/null",
            "new-session",
            "-d",
            "-x",
            &cols,
            "-y",
            &rows,
            "-s",
            "s",
            &command,
        ]);
        seat.tmux(&["set-option", "-t", "s", "status", "off"]);
        seat.tmux(&["list-panes", "-t", "s", "-F", "#{pane_id}"])
            .trim()
            .clone_into(&mut seat.pane);
        assert!(seat.pane.starts_with('%'), "setup: pane id");
        let pane = seat.pane.clone();
        seat.tmux(&["set-option", "-p", "-t", &pane, "@ae_slot", "main"]);
        seat.tmux(&["set-option", "-p", "-t", &pane, "@ae_agent", "lead"]);
        seat.tmux(&["set-option", "-t", "s", "@ae_session_uuid", UUID]);
        seat.tmux(&["set-environment", "-t", "s", "AE_SESSION", "s"]);
        let folder = seat.root.display().to_string();
        write(
            seat.dir.join("meta"),
            format!(
                "schema=2\nsession=s\nsession_id={UUID}\nmode=local\nlayout=vertical\ntmux_server_kind=socket\ntmux_server={0}/sock\nseat.main=lead\nprofile.main=fake\nagent_bin.main={tool}\nlaunch_id.main=start-one\nwork_dir={folder}\nwork_dir.main={folder}\nconfig={0}/config\nquota_aware=off\nidle_nudge_secs=0\norigin={folder}\nmain_pane={pane}\n",
                seat.root.display()
            ),
        );
        write(
            seat.dir.join("events.jsonl"),
            "{\"ts\":\"2026-11-21T00:00:00Z\",\"actor\":\"ae:launch\",\"action\":\"launch\"}\n",
        );
        for helper in ["send", "_run"] {
            assert!(
                symlink(env!("CARGO_BIN_EXE_ae"), seat.dir.join(helper)).is_ok(),
                "setup: helper link"
            );
        }
        wait_within("fake vendor ready", WITNESS_WAIT, || {
            seat.root.join("ready").is_file()
        });
        seat
    }

    fn server(&self) -> ServerId {
        ServerId::Selected(Selector::Socket(self.root.join("sock")))
    }

    fn tmux(&self, args: &[&str]) -> String {
        let mut call = Invocation::new("tmux")
            .arg("-S")
            .arg(self.root.join("sock"));
        for arg in args {
            call = call.arg(arg);
        }
        let (out, err) = (self.root.join("tmux.out"), self.root.join("tmux.err"));
        let status = raw::run(&call, &self.root, &out, &err)
            .unwrap_or_else(|why| panic!("setup: tmux {args:?}: {why}"));
        assert!(
            matches!(status.outcome(), ExitOutcome::Code(0)),
            "setup: tmux {args:?}: {}",
            text(&err)
        );
        text(&out)
    }

    fn events(&self) -> Vec<Event> {
        events(&self.dir.join("events.jsonl"))
    }

    fn watchdog(&mut self) {
        static STARTS: AtomicU64 = AtomicU64::new(0);
        let channel = format!("ds-step-{}", STARTS.fetch_add(1, Ordering::Relaxed));
        let path = std::env::var("PATH").unwrap_or_else(|why| panic!("setup: PATH: {why}"));
        let mut command = Invocation::new(env!("CARGO_BIN_EXE_ae"))
            .env_cleared()
            .env("PATH", format!("{}/bin:{path}", self.root.display()))
            .env("HOME", &self.root)
            .env("AE_HOME", &self.root)
            .env("CONFIG_FILE", self.root.join("config"))
            .env("TMUX_TMPDIR", self.root.join("tmp"))
            .env("AE_NO_AUTOSTART", "1")
            .env("TERM", "xterm-256color")
            .env("LC_ALL", "en_US.UTF-8")
            .env("TMUX", format!("{},0,0", self.root.join("sock").display()))
            .env("TMUX_PANE", &self.pane)
            .arg(ae::cli::WATCHDOG_RUN)
            .arg(&self.dir);
        for arg in [
            "--interval",
            "1",
            "--quota-every-secs",
            "0",
            "--idle-nudge-secs",
            "0",
            "--sweep-secs",
            "0",
            "--tg-supervise-secs",
            "0",
            "--step-channel",
            channel.as_str(),
        ] {
            command = command.arg(arg);
        }
        let root = self.root.clone();
        self.daemon = Some(std::thread::spawn(move || {
            let _ = raw::run(
                &command,
                &root,
                &root.join("watch.out"),
                &root.join("watch.err"),
            );
        }));
        let mut stepper = Stepper::new(&self.root.join("sock"), &channel);
        stepper.ready();
        *self.stepper.get_mut() = Some(stepper);
    }

    fn step_until(&self, what: &str, ready: impl Fn() -> bool) {
        let mut stepper = self.stepper.borrow_mut();
        let Some(stepper) = stepper.as_mut() else {
            panic!("setup: a stepped watchdog");
        };
        assert!(
            stepper.step_until_within(WITNESS_WAIT, ready).is_some(),
            "timed out waiting for {what}"
        );
    }

    /// Exactly `count` further looks of the watchdog.
    fn looks(&self, count: u64) {
        let mut stepper = self.stepper.borrow_mut();
        let Some(stepper) = stepper.as_mut() else {
            panic!("setup: a stepped watchdog");
        };
        stepper.steps(count);
    }

    /// The fake shows `frame` from now on, and the pane holds nothing else: the real tools draw on
    /// the alternate screen, which keeps no history.
    fn redraw(&self, frame: &str) {
        write(self.root.join("next.tmp"), frame);
        assert!(
            fs::rename(self.root.join("next.tmp"), self.root.join("next")).is_ok(),
            "setup: the next frame"
        );
        wait_within("the pane shows the next frame", WITNESS_WAIT, || {
            let screen = self.tmux(&["capture-pane", "-p", "-t", &self.pane]);
            screen.trim_end() == frame.trim_end()
        });
        self.tmux(&["clear-history", "-t", &self.pane]);
    }

    /// What the journal says under `action`, one text per row.
    fn said(&self, action: &str) -> Vec<String> {
        let rows = self.events().into_iter().filter(|e| e.action == action);
        rows.filter_map(|e| e.summary).collect()
    }

    /// Whether the overview marks the seat as waiting for a person.
    fn needs_you(&self) -> bool {
        self.tmux(&["show-options", "-qv", "-t", "s", ae::theme::AGENTS_OPTION])
            .contains(":prompt:")
    }

    /// The word of the seat in the overview.
    fn shown(&self) -> String {
        let fact = self.tmux(&["show-options", "-qv", "-t", "s", ae::theme::AGENTS_OPTION]);
        fact.split(':').nth(2).unwrap_or_default().to_owned()
    }

    /// The overview has `word` for the seat, and the border of its pane says `said`.
    #[track_caller]
    fn shows(&self, word: &str, said: &str, frame: &str) {
        assert_eq!(self.shown(), word, "the overview\n{frame}");
        let border = self.tmux(&[
            "show-options",
            "-pqv",
            "-t",
            &self.pane,
            ae::theme::PANE_STATE_OPTION,
        ]);
        let last = border.trim().rsplit(' ').next();
        assert_eq!(last, Some(said), "the border: {border}\n{frame}");
    }

    /// The states in the overview as the app reads it, or nothing when the app refuses it.
    fn overview(&self) -> Option<Vec<String>> {
        let fact = self.tmux(&["show-options", "-qv", "-t", "s", ae::theme::AGENTS_OPTION]);
        let written = fact.split(';').nth(1)?.parse().ok()?;
        let agents = ae::tmux::parse_picker_agents(fact.trim(), written)?;
        Some(agents.into_iter().map(|agent| agent.state).collect())
    }

    /// What a refused send says. The caller proves that no byte reached the pane.
    fn refuses_a_send(&self) -> String {
        let server = self.server();
        let request = deliver::Request {
            dir: &self.dir,
            server: &server,
            pane: &self.pane,
            logged_target: "lead",
            target_session: "s",
            pane_slot: "main",
            own_session: "other",
            action: "send",
            reference: "",
            actor: "lead",
            body: "acceptance: must never reach the pane",
            shape: deliver::Shape::Send,
            defer: Duration::ZERO,
            composed: Composed::NONE,
        };
        let mut err = Vec::new();
        let result = deliver::deliver(&request, &mut err)
            .unwrap_or_else(|why| panic!("setup: delivery io: {why}"));
        let stderr = String::from_utf8_lossy(&err).into_owned();
        assert!(result.is_err(), "not delivered: {stderr}");
        stderr
    }

    fn stop_watchdog(&mut self) {
        if let Some(handle) = self.daemon.take() {
            let meta = self.dir.join("meta");
            let saved = fs::read(&meta).unwrap_or_else(|why| panic!("setup: meta: {why}"));
            fs::remove_file(&meta).unwrap_or_else(|why| panic!("setup: end watchdog: {why}"));
            drop(self.stepper.get_mut().take());
            wait_within("watchdog exit", WITNESS_WAIT, || handle.is_finished());
            handle
                .join()
                .unwrap_or_else(|_| panic!("setup: watchdog thread"));
            write(meta, saved);
        }
    }
}

impl Drop for Seat {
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
        drop(self.stepper.get_mut().take());
        if let Some(handle) = self.daemon.take() {
            let _ = handle.join();
        }
        let _ = self.scratch.path();
    }
}

#[test]
fn dialogseat_a_relay_to_a_seat_held_at_a_clipped_settings_dialog_is_refused_at_once() {
    for (tag, cols, rows, frame) in [
        ("relay-40", 40, 12, SHORT_40),
        ("relay-80", 80, 24, MCP40_80),
    ] {
        let seat = Seat::new(tag, cols, rows, frame);
        let server = seat.server();
        let before = seat.events().len();
        let request = deliver::Request {
            dir: &seat.dir,
            server: &server,
            pane: &seat.pane,
            logged_target: "lead",
            target_session: "s",
            pane_slot: "main",
            own_session: "other",
            action: "send",
            reference: "",
            actor: "lead",
            body: "dialogseat acceptance: must never reach a trust dialog",
            shape: deliver::Shape::Send,
            defer: DEFER,
            composed: Composed::NONE,
        };
        let started = Instant::now();
        let mut err = Vec::new();
        let result = deliver::deliver(&request, &mut err)
            .unwrap_or_else(|why| panic!("{tag}: delivery io: {why}"));
        let spent = started.elapsed();
        let stderr = String::from_utf8_lossy(&err).into_owned();
        assert!(result.is_err(), "{tag}: not delivered: {stderr}");
        assert!(
            spent < DEFER / 2,
            "{tag}: refused at once, not after the quiet deferral: {spent:?}: {stderr}"
        );
        assert!(
            stderr.contains(" REFUSED — ") && !stderr.contains("ABANDONED"),
            "{tag}: the exact refusal: {stderr}"
        );
        let lower = stderr.to_lowercase();
        assert!(
            lower.contains("trust") && lower.contains("attach"),
            "{tag}: the kind and the one human action: {stderr}"
        );
        assert!(stderr.contains(LOADS), "{tag}: the warning rows: {stderr}");
        assert!(
            !stderr.contains('\u{1b}'),
            "{tag}: terminal-safe: {stderr:?}"
        );
        assert!(
            wire(&seat.root).is_empty(),
            "{tag}: NO byte reached the pane"
        );
        let delta = &seat.events()[before..];
        assert!(
            delta.iter().all(|e| e.action != "send"),
            "{tag}: no delivery recorded: {delta:?}"
        );
        no_auto_answer(delta);
    }
}

#[test]
fn dialogseat_the_watchdog_names_a_clipped_settings_dialog_needs_human_and_sends_no_key() {
    let mut seat = Seat::new("watch-80", 80, 24, MCP40_80);
    seat.watchdog();
    seat.step_until(
        "a named human prompt and a published prompt verdict",
        || {
            seat.events().iter().any(|e| e.action == "human-prompt")
                && seat
                    .tmux(&["show-options", "-qv", "-t", "s", ae::theme::AGENTS_OPTION])
                    .contains(":prompt:")
        },
    );
    seat.stop_watchdog();
    let events = seat.events();
    let summaries: String = events
        .iter()
        .filter(|e| e.action == "human-prompt")
        .filter_map(|e| e.summary.clone())
        .collect::<Vec<_>>()
        .join("\n");
    let told = format!(
        "{summaries}\n{}\n{}",
        text(seat.root.join("notifications")),
        text(seat.root.join("watch.err"))
    );
    assert!(
        told.contains(PERMS_40) && told.contains(LOADS),
        "the watchdog reports the warning rows: {told}"
    );
    assert!(
        told.to_lowercase().contains("trust"),
        "the watchdog names the kind: {told}"
    );
    assert!(wire(&seat.root).is_empty(), "NO key with auto_trust = on");
    no_auto_answer(&events);
}

/// groktrust (issue #224): the watchdog names the seat as waiting for a person,
/// a send is refused, and no key answers with `auto_trust = on`.
#[test]
fn groktrust_the_watchdog_names_the_question_and_auto_trust_never_answers_it() {
    for (tag, cols, rows, frame) in [("grok-80", 80, 24, GROK_80), ("grok-39", 39, 23, GROK_39)] {
        let mut seat = Seat::grok(tag, cols, rows, frame);
        seat.watchdog();
        seat.step_until(
            "a named human prompt and a published prompt verdict",
            || {
                seat.events().iter().any(|e| e.action == "human-prompt")
                    && seat
                        .tmux(&["show-options", "-qv", "-t", "s", ae::theme::AGENTS_OPTION])
                        .contains(":prompt:")
            },
        );
        let server = seat.server();
        let request = deliver::Request {
            dir: &seat.dir,
            server: &server,
            pane: &seat.pane,
            logged_target: "lead",
            target_session: "s",
            pane_slot: "main",
            own_session: "other",
            action: "send",
            reference: "",
            actor: "lead",
            body: "groktrust acceptance: must never reach the question",
            shape: deliver::Shape::Send,
            defer: Duration::ZERO,
            composed: Composed::NONE,
        };
        let mut err = Vec::new();
        let result = deliver::deliver(&request, &mut err)
            .unwrap_or_else(|why| panic!("{tag}: delivery io: {why}"));
        let stderr = String::from_utf8_lossy(&err).into_owned();
        assert!(result.is_err(), "{tag}: not delivered: {stderr}");
        assert!(stderr.contains(GROK_QUESTION), "{tag}: named: {stderr}");
        seat.stop_watchdog();
        let events = seat.events();
        let named: Vec<_> = events
            .iter()
            .filter(|e| e.action == "human-prompt")
            .filter_map(|e| e.summary.as_deref())
            .collect();
        assert_eq!(named.len(), 1, "{tag}: named once: {named:?}");
        assert!(
            named[0].to_lowercase().contains("trust"),
            "{tag}: the kind: {named:?}"
        );
        assert!(wire(&seat.root).is_empty(), "{tag}: NO byte, auto_trust on");
        no_auto_answer(&events);
    }
}

macro_rules! prompt224 {
    ($name:literal) => {
        include_str!(concat!("../fixtures/prompt224/", $name, ".txt"))
    };
}

/// The screens of one seat in the order a person sees them: free, a permission, the same permission
/// after a key of the person, free again, and a question of the model.
struct Turn {
    tool: &'static str,
    tag: &'static str,
    idle: &'static str,
    permission: &'static str,
    moved: &'static str,
    question: &'static str,
}

/// prompt224 (issue #224): the watchdog says that a seat waits for a person in its second look at
/// a question, once for as long as the question stands, and takes it back when the question is
/// gone. The next question is told again. No key answers one with `auto_trust = on`.
#[test]
fn prompt224_the_watchdog_tells_each_question_once_in_its_second_look() {
    for turn in [
        Turn {
            tool: "opencode",
            tag: "p224-oc",
            idle: prompt224!("opencode-2.6.7-idle-39x23"),
            permission: prompt224!("opencode-2.6.7-permission-39x23"),
            moved: prompt224!("opencode-2.6.7-permission-full-39x23"),
            question: prompt224!("opencode-2.6.7-question-39x23"),
        },
        Turn {
            tool: "grok",
            tag: "p224-gk",
            idle: prompt224!("grok-1.0.122-idle-39x23"),
            permission: prompt224!("grok-1.0.122-permission-39x23"),
            moved: prompt224!("grok-1.0.122-permission-focus-39x23"),
            question: prompt224!("grok-1.0.122-question-39x23"),
        },
    ] {
        let tool = turn.tool;
        let mut seat = Seat::on(tool, turn.tag, (39, 23), turn.idle);
        seat.watchdog();
        seat.looks(2);
        assert!(!seat.needs_you(), "{tool}: nothing is asked");

        seat.redraw(turn.permission);
        seat.looks(2);
        let named = seat.said("human-prompt");
        assert_eq!(named.len(), 1, "{tool}: told in the second look: {named:?}");
        assert!(
            named[0].to_lowercase().contains("permission"),
            "{tool}: what is asked: {named:?}"
        );
        assert!(seat.needs_you(), "{tool}: the overview says so");

        seat.redraw(turn.moved);
        seat.looks(3);
        let named = seat.said("human-prompt");
        assert_eq!(named.len(), 1, "{tool}: one question, told once: {named:?}");
        assert!(seat.needs_you(), "{tool}: it still stands");

        seat.redraw(turn.idle);
        seat.looks(2);
        let gone = seat.said("human-prompt-cleared");
        assert_eq!(gone.len(), 1, "{tool}: taken back once: {gone:?}");
        assert!(!seat.needs_you(), "{tool}: nobody is asked any more");

        seat.redraw(turn.question);
        seat.looks(2);
        let named = seat.said("human-prompt");
        assert_eq!(named.len(), 2, "{tool}: the next question: {named:?}");
        assert!(
            named[1].to_lowercase().contains("question"),
            "{tool}: what is asked: {named:?}"
        );
        assert!(seat.needs_you(), "{tool}: the overview says so again");

        seat.stop_watchdog();
        let typed = wire(&seat.root);
        assert!(typed.is_empty(), "{tool}: no byte: {typed:?}");
        no_auto_answer(&seat.events());
    }
}

/// A person answers the permission and the tool asks its next question before the watchdog looks
/// again. One look at it can be a redraw. The second look tells it, no later one does, and the
/// overview says at every look that a person is asked.
fn nextask_told_in_the_second_look(tool: &str, tag: &str, permission: &str, question: &str) {
    let mut seat = Seat::on(tool, tag, (39, 23), permission);
    seat.watchdog();
    seat.looks(2);
    assert_eq!(seat.said("human-prompt").len(), 1, "the permission");
    seat.redraw(question);
    for told in [1, 2, 2, 2, 2] {
        seat.looks(1);
        let named = seat.said("human-prompt");
        assert_eq!(named.len(), told, "{named:?}");
        assert!(seat.needs_you(), "a person is still asked");
    }
    let last = seat.said("human-prompt").pop().unwrap_or_default();
    assert!(last.contains("question"), "what is asked: {last}");
    seat.stop_watchdog();
    assert!(wire(&seat.root).is_empty(), "no byte");
    no_auto_answer(&seat.events());
}

#[test]
fn nextask_an_opencode_question_after_a_permission_is_told() {
    nextask_told_in_the_second_look(
        "opencode",
        "next-oc",
        prompt224!("opencode-2.6.7-permission-39x23"),
        prompt224!("opencode-2.6.7-question-39x23"),
    );
}

#[test]
fn nextask_a_grok_question_after_a_permission_is_told() {
    nextask_told_in_the_second_look(
        "grok",
        "next-gk",
        prompt224!("grok-1.0.122-permission-39x23"),
        prompt224!("grok-1.0.122-question-39x23"),
    );
}

/// nidle: the consent for Bypass Permissions waits for a person. The watchdog says so in its second
/// look and once, a send is refused with its name, and no key answers it with `auto_trust = on`.
/// The narrow pane has lost the title: only the history still shows it.
#[test]
fn nidle_the_consent_is_told_once_refuses_a_send_and_gets_no_key() {
    for (tag, size, titled, frame) in [
        (
            "nidle-80",
            (80, 24),
            true,
            include_str!("../fixtures/claude-bypass-consent/consent-80x24-2.1.358.txt"),
        ),
        (
            "nidle-40",
            (40, 23),
            false,
            include_str!("../fixtures/claude-bypass-consent/consent-40x23-2.1.358.txt"),
        ),
    ] {
        let mut seat = Seat::on("claude", tag, size, frame);
        let screen = seat.tmux(&["capture-pane", "-p", "-t", &seat.pane]);
        assert_eq!(screen.contains("WARNING"), titled, "setup: {screen}");
        seat.watchdog();
        for look in ["second", "third", "fourth"] {
            seat.looks(1);
            let named = seat.said("human-prompt");
            assert_eq!(named.len(), 1, "{tag}: the {look} look: {named:?}");
            assert!(
                named[0].contains("Bypass Permissions consent"),
                "{tag}: {named:?}"
            );
            assert!(seat.needs_you(), "{tag}: the overview says so");
        }
        let why = seat.refuses_a_send();
        assert!(
            why.contains("Bypass Permissions consent") && why.contains("attach"),
            "{tag}: the name and the one action: {why}"
        );
        seat.stop_watchdog();
        assert!(wire(&seat.root).is_empty(), "{tag}: no byte");
        no_auto_answer(&seat.events());
    }
}

/// stockclaude: a brief that met this consent says so. In a short pane only the history still shows
/// the title. Without the title ae names nothing. The question about a folder, which has the same
/// hint, keeps its own words.
#[test]
fn anyclaude_the_reason_of_a_refused_brief_names_the_consent() {
    const NAMED: &str = "Bypass Permissions consent is open in the pane now; answer it once in that pane (ae never answers it)";
    let wide = include_str!("../fixtures/claude-bypass-consent/consent-80x24-2.1.358.txt");
    let narrow = include_str!("../fixtures/claude-bypass-consent/consent-40x23-2.1.358.txt");
    let trust = include_str!("../fixtures/claude-trust/claude-home-trust-2.1.358-80x24.txt");
    let reason = |seat: &Seat| {
        deliver::pane_blocker(&seat.server(), &seat.pane, ToolKind::Claude).map(|it| it.clause())
    };
    let seat = Seat::on("claude", "consent-80", (80, 24), wide);
    assert_eq!(reason(&seat).as_deref(), Some(NAMED), "{wide}");
    for other in ["  enter to confirm · esc to cancel", trust] {
        seat.redraw(other);
        assert_eq!(reason(&seat), None, "{other}");
    }
    let seat = Seat::on("claude", "consent-40", (40, 23), narrow);
    let screen = seat.tmux(&["capture-pane", "-p", "-t", &seat.pane]);
    assert!(!screen.contains("WARNING"), "setup: a short pane: {screen}");
    assert_eq!(reason(&seat).as_deref(), Some(NAMED), "{screen}");
    seat.tmux(&["clear-history", "-t", &seat.pane]);
    assert_eq!(reason(&seat), None, "no title anywhere: {screen}");
    assert!(wire(&seat.root).is_empty(), "no byte");
}

macro_rules! stock {
    ($name:literal) => {
        include_str!(concat!("../fixtures/stock-claude/", $name, "-2.1.358.txt"))
    };
}

/// The window for a pane of 40 columns and 23 rows, the size of the narrow frames: the border of ae
/// takes the first row.
const PHONE: (u16, u16) = (40, 24);

/// nidle: a Claude without the status line of the owner in a pane as narrow as a phone. The
/// overview follows it: at rest before its first turn, at work from the first second of a turn,
/// and at rest again.
#[test]
fn nidle_the_overview_follows_a_stock_claude_through_its_first_turn() {
    let mut seat = Seat::on("claude", "nidle-turn", PHONE, stock!("first-40x23"));
    seat.watchdog();
    for (frame, word) in [
        (stock!("first-40x23"), "idle"),
        (stock!("bare-40x23"), "working"),
        (stock!("bare-tip-40x23"), "working"),
        (stock!("turn-40x23"), "working"),
        (stock!("done-40x23"), "idle"),
    ] {
        seat.redraw(frame);
        seat.looks(2);
        assert_eq!(seat.shown(), word, "{frame}");
    }
    seat.stop_watchdog();
    assert!(wire(&seat.root).is_empty(), "no byte");
}

/// stockclaude: the same for a person with vim keys. Claude writes the state of the keys before the
/// mode and offers no interrupt there.
#[test]
fn anyclaude_the_overview_follows_a_claude_with_vim_keys() {
    let mut seat = Seat::on("claude", "vim-turn", PHONE, stock!("insert-first-40x23"));
    seat.watchdog();
    for (frame, word) in [
        (stock!("insert-first-40x23"), "idle"),
        (stock!("insert-turn-40x23"), "working"),
        (stock!("insert-done-40x23"), "idle"),
    ] {
        seat.redraw(frame);
        seat.looks(2);
        assert_eq!(seat.shown(), word, "{frame}");
    }
    seat.stop_watchdog();
    assert!(wire(&seat.root).is_empty(), "no byte");
}

/// `frame` with `from` replaced, which it holds.
fn other(frame: &str, from: &str, to: &str) -> String {
    let other = frame.replacen(from, to, 1);
    assert_ne!(other, frame, "setup: {from:?}\n{frame}");
    other
}

/// The slot beside the box of a pane of 40 columns: what Claude draws there, and its counter.
const EFFORT_40: &str = "                       ○ low · /effort";
const COUNTER_40: &str = "                 9% until auto-compact";

/// nidle: a Claude whose screen ae cannot read does not look busy. The overview and the border say
/// "unknown": over a resumed conversation without an answer, an error, a notice and a dialog that
/// nobody has measured.
#[test]
fn nidle_a_claude_that_ae_cannot_read_is_shown_as_unknown() {
    let notice = other(stock!("first-40x23"), EFFORT_40, "  A notice of tomorrow");
    let consent = include_str!("../fixtures/claude-bypass-consent/consent-80x24-2.1.358.txt");
    let title = "WARNING: Claude Code running in Bypass Permissions mode";
    let dialog = other(consent, title, "A question of tomorrow");
    let narrow = [stock!("unanswered-40x23"), stock!("failed-40x23"), &notice];
    for (tag, size, frames) in [
        ("nidle-unread", PHONE, &narrow[..]),
        ("nidle-dialog", (80, 24), &[dialog.as_str()][..]),
    ] {
        let mut seat = Seat::on("claude", tag, size, frames[0]);
        seat.watchdog();
        for frame in frames {
            seat.redraw(frame);
            seat.looks(2);
            seat.shows("stale", "unknown", frame);
        }
        seat.stop_watchdog();
        assert!(wire(&seat.root).is_empty(), "{tag}: no byte");
        no_auto_answer(&seat.events());
    }
}

/// nidle: a running turn keeps the working mark on each of its screens in a pane as narrow as a
/// phone, also where only the mode row proves it: by its offer to interrupt, or by its count of
/// shells. A read of the pane that fails proves nothing and changes nothing.
#[test]
fn nidle_a_running_claude_stays_working_in_a_narrow_pane() {
    let counted = other(stock!("unanswered-40x23"), "← for ag…", "1 shell ·");
    let mut seat = Seat::on("claude", "nidle-busy", PHONE, stock!("bare-40x23"));
    seat.watchdog();
    for frame in [
        stock!("bare-40x23"),
        stock!("bare-tip-40x23"),
        stock!("turn-40x23"),
        stock!("hook-40x23"),
        stock!("hook-tip-40x23"),
        stock!("hook-stop-40x23"),
        stock!("hook-long-40x23"),
        stock!("turn-queued-40x23"),
        stock!("turn-draft-40x23"),
        stock!("compacting-40x23"),
        stock!("retry-40x23"),
        stock!("shellmode-40x23"),
        &counted,
    ] {
        seat.redraw(frame);
        seat.looks(1);
        seat.shows("working", "working", frame);
    }
    write(seat.root.join("blind"), "");
    seat.looks(2);
    seat.shows("working", "working", "no answer of tmux");
    seat.stop_watchdog();
    assert!(wire(&seat.root).is_empty(), "no byte");
}

/// nidle: an agent that runs behind a quiet box is work. The mode row cannot count a single one.
#[test]
fn nidle_a_claude_with_an_agent_in_the_background_stays_working() {
    let frame = include_str!("../fixtures/harness-state/taskcell/agent-2.1.358-38x40.esc");
    let mut seat = Seat::on("claude", "nidle-agent", (38, 40), frame);
    let screen = seat.tmux(&["capture-pane", "-p", "-t", &seat.pane]);
    assert!(screen.contains("◯ general-purpose"), "setup: {screen}");
    seat.watchdog();
    seat.looks(2);
    seat.shows("working", "working", &screen);
    seat.stop_watchdog();
}

/// nidle: typed text at rest keeps the mark of today, in one row, in several and as a command of the
/// shell mode.
#[test]
fn nidle_a_claude_with_typed_text_keeps_its_mark() {
    let one = stock!("draft-40x23").trim_start_matches('\n');
    let typed = "a thought for later";
    let two = other(one, typed, &format!("{typed}\n  and one more row"));
    let below = other(one, typed, "\n  only in the second row");
    let mut seat = Seat::on("claude", "nidle-typed", PHONE, one);
    seat.watchdog();
    for frame in [one, &two, &below, stock!("draft-shellmode-40x23")] {
        seat.redraw(frame);
        seat.looks(2);
        seat.shows("working", "working", frame);
    }
    seat.stop_watchdog();
    assert!(wire(&seat.root).is_empty(), "no byte");
}

/// nidle: a context counter on a screen that ae cannot read costs nobody the overview. The app
/// refuses the whole overview when an unknown seat has a counter in it.
#[test]
fn nidle_the_overview_survives_a_counter_on_an_unread_screen() {
    let read = other(stock!("first-40x23"), EFFORT_40, COUNTER_40);
    let unread = other(stock!("unanswered-40x23"), EFFORT_40, COUNTER_40);
    let mut seat = Seat::on("claude", "nidle-counter", PHONE, &read);
    seat.watchdog();
    seat.looks(2);
    let fact = seat.tmux(&["show-options", "-qv", "-t", "s", ae::theme::AGENTS_OPTION]);
    assert!(fact.trim().ends_with(":9"), "setup: a counter: {fact}");
    seat.redraw(&unread);
    seat.looks(2);
    assert_eq!(seat.overview(), Some(vec!["stale".to_owned()]), "{unread}");
    seat.stop_watchdog();
}

/// nidle: the mark of every other tool stays, also of the one that shares the reader of Claude.
#[test]
fn nidle_another_tool_that_ae_cannot_read_stays_working() {
    let frame = stock!("unanswered-40x23");
    for (tool, tag) in [
        ("muse", "nidle-muse"),
        ("codex", "nidle-codex"),
        ("grok", "nidle-grok"),
    ] {
        let mut seat = Seat::on(tool, tag, (40, 23), frame);
        seat.watchdog();
        seat.looks(2);
        seat.shows("working", "working", frame);
        seat.stop_watchdog();
    }
}

/// One `ae --local lw --no-attach` against the fake seat: a fresh launch the
/// first time, a resume after its session is killed.
fn launch(root: &Path, home: &Path, sock: &Path, round: &str) -> String {
    let path = std::env::var("PATH").unwrap_or_else(|why| panic!("setup: PATH: {why}"));
    let command = Invocation::new(env!("CARGO_BIN_EXE_ae"))
        .env_cleared()
        .env("PATH", format!("{}/bin:{path}", root.display()))
        .env("HOME", root)
        .env("AE_HOME", home)
        .env("CONFIG_FILE", root.join("config"))
        .env("TMUX_TMPDIR", root.join("tmp"))
        .env("AE_NO_AUTOSTART", "1")
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", sock)
        .env("TERM", "xterm-256color")
        .env("LC_ALL", "en_US.UTF-8")
        .arg("--local")
        .arg("lw")
        .arg("--no-attach");
    for stale in ["ready", "captures"] {
        let _ = fs::remove_file(root.join(stale));
    }
    write(root.join("wire"), "");
    let (cwd, out, err) = (
        root.join("project"),
        root.join(format!("{round}.out")),
        root.join(format!("{round}.err")),
    );
    let (out_path, err_path) = (out.clone(), err.clone());
    let launched = std::thread::spawn(move || {
        raw::run(&command, &cwd, &out, &err)
            .unwrap_or_else(|why| panic!("setup: launch: {why}"))
            .outcome()
    });
    wait_within("fake vendor ready", LAUNCH_HANG, || {
        root.join("ready").is_file() || launched.is_finished()
    });
    assert!(
        root.join("ready").is_file(),
        "{round}: the launch ended before the fake drew: {}",
        text(&err_path)
    );
    wait_within("the launch to end", LAUNCH_HANG, || {
        let reads = pane_reads(root);
        assert!(
            reads < LAUNCH_READS,
            "{round}: one bounded observation: {reads} pane reads"
        );
        launched.is_finished()
    });
    let reads = pane_reads(root);
    assert!(reads < LAUNCH_READS, "{round}: {reads} pane reads");
    let outcome = launched
        .join()
        .unwrap_or_else(|_| panic!("setup: launch thread"));
    assert!(
        matches!(outcome, ExitOutcome::Code(0)),
        "{round}: the session did start, so the launch exits 0: {}",
        text(&err_path)
    );
    format!("{}\n{}", text(out_path), text(err_path))
}

fn reported(round: &str, output: &str) {
    let line = output.lines().find(|line| {
        let lower = line.to_lowercase();
        (line.contains("lead") || line.contains("main"))
            && lower.contains("trust")
            && lower.contains("attach")
    });
    assert!(
        line.is_some(),
        "{round}: one result line names the seat, the kind and the action: {output}"
    );
    assert!(
        output.contains(PERMS_40) && output.contains(LOADS),
        "{round}: the warning rows: {output}"
    );
    assert!(
        !output.contains('\u{1b}'),
        "{round}: terminal-safe: {output:?}"
    );
}

#[test]
fn dialogseat_a_launch_and_a_resume_report_a_seat_held_at_the_settings_dialog() {
    let mut scratch = OwnedScratch::root("ds", "launch");
    let root =
        fs::canonicalize(scratch.path()).unwrap_or_else(|why| panic!("setup: scratch: {why}"));
    let sock = root.join("sock");
    scratch.add_tmux_server(sock.clone());
    let home = root.join("home");
    for dir in [root.join("project"), home.clone()] {
        assert!(fs::create_dir_all(dir).is_ok(), "setup: directories");
    }
    install_fakes(&root, MCP40_80);
    write(
        root.join("config"),
        format!(
            "[profiles]\nfake = \"{0}/bin/claude {0}/vendor.pl {0}\"\n\n[roster]\nlead = fake\n\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\nchat = off\nquota = off\nauto_upgrade = off\nauto_trust = on\ntheme = off\nmotion = off\n",
            root.display()
        ),
    );
    let journal = home.join("sessions/lw/events.jsonl");
    let fresh = launch(&root, &home, &sock, "launch");
    reported("launch", &fresh);
    assert!(wire(&root).is_empty(), "launch: NO key reached the dialog");
    no_auto_answer(&events(&journal));
    // Resume: the session's tmux is gone, its meta stays.
    let kill = Invocation::new("tmux")
        .arg("-S")
        .arg(&sock)
        .arg("kill-session")
        .arg("-t")
        .arg("=lw");
    let status = raw::run(&kill, &root, &root.join("kill.out"), &root.join("kill.err"))
        .unwrap_or_else(|why| panic!("setup: kill-session: {why}"));
    assert!(
        matches!(status.outcome(), ExitOutcome::Code(0)),
        "setup: kill-session: {}",
        text(root.join("kill.err"))
    );
    let resumed = launch(&root, &home, &sock, "resume");
    reported("resume", &resumed);
    assert!(wire(&root).is_empty(), "resume: NO key reached the dialog");
    let events = events(&journal);
    no_auto_answer(&events);
    // Slice jnarrow, row 4: these settings run no watchdog, so nobody could take a mark away.
    assert!(
        events.iter().all(|row| row.action != "human-prompt"),
        "{events:?}"
    );
}

/// The recorded picker sits in a private pane with `auto_trust` on. Both the watchdog and
/// a real direct delivery see it. The sender can still read the complete refused text.
#[test]
fn agyquestion216_the_picker_needs_a_person_keeps_the_message_and_receives_no_key() {
    let frame = include_str!("../fixtures/dialogseat/agy-1.6.7-question.txt");
    let mut seat = Seat::on("agy", "agq216", (120, 40), frame);
    seat.watchdog();
    seat.looks(2);
    assert!(seat.needs_you(), "the overview marks the seat");
    let said = seat.said("human-prompt");
    assert_eq!(said.len(), 1, "{said:?}");
    let question = "Do you prefer red or blue?";
    assert!(said[0].contains(question), "{said:?}");
    assert!(
        said[0].contains("↑/↓ navigate · enter select · esc skip"),
        "{said:?}"
    );

    let why = seat.refuses_a_send();
    assert!(why.contains(question), "{why}");
    let saved = why
        .split_whitespace()
        .map(|word| word.trim_matches(|c: char| "'\"`().,;:".contains(c)))
        .find(|word| word.contains("/messages/"))
        .unwrap_or_else(|| panic!("missing recovery path: {why}"));
    assert!(
        text(saved).contains("acceptance: must never reach the pane"),
        "{why}"
    );
    seat.redraw(include_str!(
        "../fixtures/dialogseat/agy-1.6.7-answered.txt"
    ));
    seat.looks(2);
    assert!(!seat.needs_you(), "the answer cleared the question");
    seat.stop_watchdog();
    assert!(wire(&seat.root).is_empty(), "the picker received a key");
    no_auto_answer(&seat.events());
}
