//! Frozen acceptance of the peer restart: `ae orchestrator --restart --reason
//! '<why>' [--new-conversation]` from the lead pair of any session.
//!
//! Every test runs the public binary on a private tmux server, as the owner's
//! restart spec does. Two things are fixtures. A `tmux` shim on `PATH` makes one
//! tmux session older than it is, in every format that names its creation time,
//! and can hold, fail or crash the caller at a kill or a creation. ae's own files
//! get older by rewriting the times they hold. Neither supplies a verdict.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns its private state, shell and tmux effects"
)]

use super::app_writer_spec::Rig;
use super::cli::{Runner, ae, helper_by_name};
use super::relay_chat_spec::{Out, events, wait_for, words};
use ae::events::Event;
use ae::time::Timestamp;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::{Duration, SystemTime};

const ROLE: &str = "orchestrator";
const WHY: &str = "the seat hangs at an unknown dialog";
const OTHER_WHY: &str = "no answer to three deliveries";

/// A start that is old enough for a peer restart, with a wide margin.
const OLD: u64 = 600;
/// Just over the three minutes that a young start or an unfinished claim blocks.
const EXPIRED: u64 = 185;
/// A time this close to now was written by the running test.
const NEAR: u64 = 300;

/// The seat without a conversation: a shell that only stays in its pane.
const RAW: &str = r#""/bin/sh -c 'printf "> "; stty raw -echo; exec cat -u >/dev/null'""#;

const SHIM: &str = r##"#!/usr/bin/perl
use strict;
use warnings;
use Time::HiRes qw(sleep);
my ($dir, $real) = ('__DIR__', '__REAL__');
my @args = @ARGV;
if (open(my $file, '<', "$dir/aged")) {
    my $line = <$file> // '';
    close($file);
    if ($line =~ /^(\$\d+) (\d+)$/) {
        my ($id, $secs) = ($1, $2);
        my $older = "#{?#{==:#{session_id},$id},#{e|-:#{session_created},$secs},#{session_created}}";
        s/\#\{session_created\}/$older/g for @args;
    }
}
my $kill = grep { /kill-session/ } @args;
my $make = grep { $_ eq 'new-session' } @args;
for my $point (['kill', $kill], ['new', $make]) {
    my ($name, $hit) = @$point;
    next unless $hit;
    if (unlink("$dir/crash-$name")) {
        kill('KILL', getppid());
        exit 1;
    }
    if (-e "$dir/fail-$name") {
        print STDERR "fixture: tmux refuses this command\n";
        exit 1;
    }
    if (rename("$dir/hold-$name", "$dir/held-$name")) {
        my $owner = getppid();
        for (1 .. 1200) {
            last if !-e "$dir/held-$name";
            exit 1 if getppid() != $owner;
            sleep(0.05);
        }
    }
}
exec {$real} $real, @args or die $!;
"##;

/// A tool named `claude` that keeps a transcript as Claude does, and logs which
/// conversation each start opened.
const CLAUDE: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
use Cwd qw(getcwd);
use File::Path qw(make_path);
if (@ARGV && $ARGV[0] eq '--version') { print "2.1.0 (Claude Code)\n"; exit 0; }
system("stty raw -echo 2>/dev/null");
binmode(STDOUT, ':raw');
$| = 1;
my ($how, $id) = ('none', '-');
for my $i (0 .. $#ARGV - 1) {
    ($how, $id) = ('resume', $ARGV[$i + 1]) if $ARGV[$i] eq '--resume';
    ($how, $id) = ('new', $ARGV[$i + 1]) if $ARGV[$i] eq '--session-id';
}
if ($how eq 'new') {
    (my $key = getcwd()) =~ s/[^A-Za-z0-9]/-/g;
    my $store = "$ENV{CLAUDE_CONFIG_DIR}/projects/$key";
    eval { make_path($store); 1 };
    if (open(my $file, '>>', "$store/$id.jsonl")) {
        print $file "{\"type\":\"user\"}\n";
        close($file);
    }
}
my $border = "\xe2\x94\x80" x 400;
print "\e[?2004h\e[H\e[2J";
print "fake agent transcript\r\n";
print "\e[1m\xe2\x9d\xaf\e[0m\xc2\xa0\r\n$border\r\n";
print "  fake-model  ~/x\r\n";
open(my $log, '>>', '__OPENED__') or die $!;
print $log "$how $id\n";
close($log);
while (1) { sleep 1; }
"#;

/// The fixture's shim directory.
fn shim(rig: &Rig) -> PathBuf {
    rig.root.join("shim")
}

fn arm(rig: &Rig, point: &str) {
    fs::write(shim(rig).join(point), "").expect("arm the tmux shim");
}

fn executable(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().expect("a parent")).expect("fixture directory");
    fs::write(path, body).expect("fixture program");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("executable fixture");
    super::warm::script(path);
}

fn command(rig: &Rig, pane: Option<&str>, args: &[&str]) -> Runner {
    let mut cmd = ae();
    let inherited = cmd
        .get_envs()
        .find(|(name, _)| *name == "PATH")
        .and_then(|(_, value)| value)
        .expect("isolated runner PATH")
        .to_owned();
    let path =
        std::env::join_paths(std::iter::once(shim(rig)).chain(std::env::split_paths(&inherited)))
            .expect("fixture PATH");
    cmd.env("PATH", path)
        .env("HOME", &rig.root)
        .env("AE_HOME", &rig.root)
        .env("CONFIG_FILE", rig.root.join("config"))
        .env("TMUX_TMPDIR", &rig.root)
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", &rig.socket)
        .env("AE_NO_AUTOSTART", "1")
        .env("AE_SEND_DEFER_SEC", "1")
        .current_dir(&rig.root)
        .args(args);
    if let Some(pane) = pane {
        cmd.env("TMUX", format!("{},0,0", rig.socket.display()))
            .env("TMUX_PANE", pane);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn said(output: &Output) -> Out {
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn run(rig: &Rig, pane: Option<&str>, args: &[&str]) -> Out {
    let child = command(rig, pane, args).spawn().expect("private ae");
    said(&child.wait_with_output().expect("private ae output"))
}

/// The words of a peer restart with `tail` behind `--restart`.
fn restart_words<'a>(tail: &[&'a str]) -> Vec<&'a str> {
    [&[ROLE, "--restart"][..], tail].concat()
}

fn restart(rig: &Rig, pane: &str, why: &str) -> Out {
    run(rig, Some(pane), &restart_words(&["--reason", why]))
}

/// A running orchestrator on the tool `profile`, beside an ordinary session
/// whose lead pair, worker and spawned seat are all recorded.
fn started(rig: Rig, profile: &str) -> Rig {
    let real = std::env::var_os("PATH")
        .and_then(|path| {
            std::env::split_paths(&path)
                .map(|dir| dir.join("tmux"))
                .find(|bin| bin.is_file())
        })
        .expect("SETUP: a real tmux on PATH");
    executable(
        &shim(&rig).join("tmux"),
        &SHIM
            .replace("__DIR__", &shim(&rig).display().to_string())
            .replace("__REAL__", &real.display().to_string()),
    );
    let config = format!(
        "[profiles]\nidle = \"/bin/sleep 600\"\nseat = {profile}\n\n\
         [roster]\nlead = idle\norchestrator = seat\n\n\
         [workspace]\nmain = lead\nlayout = vertical\nchat = off\nwatchdog = false\n\
         quota = off\nauto_upgrade = off\n"
    );
    fs::write(rig.root.join("config"), config).expect("fixture profiles");
    let path = rig.tool.dir.join("meta");
    let meta = fs::read_to_string(&path).expect("caller meta");
    fs::write(
        path,
        format!(
            "{meta}context.main=1\ncontext.worker.0=1\n\
             seat.worker.1=builder\nagent_bin.worker.1=codex\nlaunch_id.worker.1=tok-builder\n\
             seat.spawned.0=scout\nagent_bin.spawned.0=codex\nlaunch_id.spawned.0=tok-scout\n"
        ),
    )
    .expect("fixture roster");
    let out = run(&rig, None, &[ROLE, "--no-attach"]);
    assert_eq!(out.0, Some(0), "SETUP: the role starts: {}", words(&out));
    rig
}

fn plain(tag: &str) -> Rig {
    started(Rig::new(tag), RAW)
}

/// A recorded seat of the ordinary session in a pane of its own.
fn seat(rig: &Rig, slot: &str, name: &str) -> String {
    let window = format!("={}:", rig.home);
    let pane = rig
        .tmux(&[
            "new-window",
            "-d",
            "-P",
            "-F",
            "#{pane_id}",
            "-t",
            &window,
            "exec sleep 600",
        ])
        .trim()
        .to_owned();
    for (option, value) in [("@ae_slot", slot), ("@ae_agent", name)] {
        rig.tmux(&["set-option", "-p", "-t", &pane, option, value]);
    }
    pane
}

fn colead(rig: &Rig) -> String {
    seat(rig, "worker.0", "colead")
}

fn role_dir(rig: &Rig) -> PathBuf {
    rig.root.join("sessions").join(ROLE)
}

fn row(rig: &Rig, key: &str) -> String {
    let bytes = fs::read(role_dir(rig).join("meta")).expect("role meta");
    let value = ae::meta::first_value(&bytes, key).unwrap_or_default();
    String::from_utf8_lossy(value).into_owned()
}

/// The tmux id of the running orchestrator: a new start has a new one.
fn live(rig: &Rig) -> Option<String> {
    rig.tmux(&["list-sessions", "-F", "#{session_name}|#{session_id}"])
        .lines()
        .filter_map(|line| line.split_once('|'))
        .find_map(|(name, id)| (name == ROLE).then(|| id.to_owned()))
}

fn role_pane(rig: &Rig) -> String {
    let target = format!("={ROLE}:");
    let read = ["display-message", "-p", "-t", &target, "#{@ae_main_pane}"];
    let pane = rig.tmux(&read).trim().to_owned();
    assert!(pane.starts_with('%'), "SETUP: the role's pane: {pane:?}");
    pane
}

fn rows(rig: &Rig, action: &str) -> Vec<Event> {
    events(&role_dir(rig))
        .into_iter()
        .filter(|event| event.action == action)
        .collect()
}

fn summary(event: &Event) -> &str {
    event.summary.as_deref().unwrap_or_default()
}

/// The rows ae itself wrote for the owner's chat: an actor `ae:<…>` is what the
/// bridges mirror from this journal.
fn notices(rig: &Rig) -> Vec<String> {
    rows(rig, "chat")
        .iter()
        .filter(|event| event.actor.starts_with("ae:"))
        .map(|event| summary(event).to_owned())
        .collect()
}

/// What a refusal must leave alone: the running start, and the counts of its
/// starts, of its ordered stops and of the owner's notices.
#[derive(Debug, PartialEq, Eq)]
struct Facts {
    live: Option<String>,
    starts: usize,
    stops: usize,
    notices: usize,
}

fn facts(rig: &Rig) -> Facts {
    Facts {
        live: live(rig),
        starts: rows(rig, "session-start").len(),
        stops: rows(rig, "stop-request").len(),
        notices: notices(rig).len(),
    }
}

fn stop_role(rig: &Rig) {
    let out = run(rig, None, &["stop", ROLE]);
    assert_eq!(out.0, Some(0), "SETUP: the role stops: {}", words(&out));
    assert!(live(rig).is_none(), "SETUP: the role is stopped");
}

/// `text` with each time that the running test wrote moved `secs` back: an ISO
/// 8601 second, an epoch second or an epoch millisecond.
fn older(text: &str, secs: u64) -> String {
    let now = Timestamp::now().epoch();
    let secs = i64::try_from(secs).expect("a small age");
    let near = |at: i64| now.abs_diff(at) <= NEAR;
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut inside = false;
    while let Some(first) = rest.chars().next() {
        if !inside {
            if let Some(at) = rest.get(..20).and_then(Timestamp::parse)
                && near(at.epoch())
            {
                out.push_str(&Timestamp::from_epoch(at.epoch() - secs).to_string());
                rest = rest.get(20..).unwrap_or_default();
                inside = true;
                continue;
            }
            let digits = rest.chars().take_while(char::is_ascii_digit).count();
            let (number, tail) = rest.split_at(digits);
            let unit = match digits {
                10 => 1,
                13 => 1000,
                _ => 0,
            };
            if unit > 0
                && !tail.starts_with(char::is_alphanumeric)
                && let Ok(at) = number.parse::<i64>()
                && near(at / unit)
            {
                out.push_str(&(at - secs * unit).to_string());
                rest = tail;
                inside = true;
                continue;
            }
        }
        out.push(first);
        inside = first.is_alphanumeric();
        rest = rest.get(first.len_utf8()..).unwrap_or_default();
    }
    out
}

fn age_dir(rig: &Rig, dir: &Path, secs: u64) {
    let fixture = [
        shim(rig),
        rig.root.join("bin"),
        rig.root.join("claude-home"),
        rig.tool.dir.clone(),
    ];
    for entry in fs::read_dir(dir).expect("fixture directory") {
        let path = entry.expect("fixture entry").path();
        let Ok(kind) = fs::symlink_metadata(&path) else {
            continue;
        };
        if kind.is_dir() && !fixture.contains(&path) {
            age_dir(rig, &path, secs);
        }
        // A helper is a link to the shared core and is never written through.
        if !kind.is_file() || kind.permissions().readonly() || kind.len() > 1 << 20 {
            continue;
        }
        let written = kind.modified().expect("a modification time");
        if let Ok(text) = fs::read_to_string(&path) {
            let aged = older(&text, secs);
            if aged != text {
                fs::write(&path, aged).expect("write the older times");
            }
        }
        let recent = SystemTime::now()
            .duration_since(written)
            .is_ok_and(|age| age.as_secs() <= NEAR);
        let time = if recent {
            written - Duration::from_secs(secs)
        } else {
            written
        };
        fs::File::options()
            .append(true)
            .open(&path)
            .and_then(|file| file.set_modified(time))
            .expect("set the older modification time");
    }
}

/// Everything ae wrote in the last minutes was written `secs` earlier, such as
/// a claim, a journal row or a start time. The tmux session keeps its age.
fn age_files(rig: &Rig, secs: u64) {
    age_dir(rig, &rig.root, secs);
}

/// The running orchestrator started `secs` earlier, for tmux and in ae's files.
fn age_start(rig: &Rig, secs: u64) {
    let id = live(rig).expect("SETUP: a running role to age");
    let path = shim(rig).join("aged");
    let before = fs::read_to_string(&path)
        .ok()
        .and_then(|line| {
            let (aged, secs) = line.trim().split_once(' ')?;
            (aged == id).then(|| secs.parse::<u64>().ok())?
        })
        .unwrap_or_default();
    fs::write(path, format!("{id} {}\n", before + secs)).expect("age the tmux session");
    age_files(rig, secs);
}

/// Whether `text` names the seat `name` of the ordinary session.
fn names(rig: &Rig, text: &str, name: &str) -> bool {
    text.contains(&rig.home) && has_word(text, &[name])
}

fn has_word(text: &str, wanted: &[&str]) -> bool {
    text.split(|c: char| !c.is_alphanumeric())
        .any(|word| wanted.contains(&word))
}

/// Whether `text` holds a clock time such as `09:00`.
fn has_clock(text: &str) -> bool {
    text.as_bytes().windows(5).any(|five| {
        five[2] == b':'
            && [0, 1, 3, 4]
                .iter()
                .all(|&at: &usize| five[at].is_ascii_digit())
    })
}

/// A refusal of the act itself: exit 1, not a usage error, in one line.
fn refused(out: &Out) -> &str {
    assert_eq!(out.0, Some(1), "a refusal: {}", words(out));
    assert_eq!(out.1, "", "a refusal prints no result");
    let lines: Vec<&str> = out
        .2
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    assert_eq!(lines.len(), 1, "one line: {}", words(out));
    lines[0]
}

fn succeeded(out: &Out) {
    assert_eq!(out.0, Some(0), "the restart is carried out: {}", words(out));
}

/// The loss a restart of a running seat brings, in words the owner can read.
fn names_lost_work(text: &str) {
    let text = text.to_lowercase();
    assert!(
        text.contains("turn") && text.contains("draft") && text.contains("lost"),
        "the running turn and the unsent draft are lost: {text}"
    );
}

/// The loss of the conversation `id`, and that a new one runs instead.
fn names_lost_conversation(text: &str, id: &str) {
    let lower = text.to_lowercase();
    assert!(
        text.contains(id)
            && (lower.contains("new conversation") || lower.contains("fresh conversation")),
        "the new conversation and the old id {id} are named: {text}"
    );
}

fn restart_by(rig: &Rig, pane: &str, name: &str) {
    age_start(rig, OLD);
    let role = row(rig, "session_id");
    let before = facts(rig);
    let out = restart(rig, pane, WHY);
    succeeded(&out);
    names_lost_work(&words(&out));

    let after = facts(rig);
    assert!(after.live.is_some(), "the orchestrator runs again");
    assert_ne!(after.live, before.live, "it is another start");
    assert_eq!(after.stops, before.stops + 1, "one ordered stop");
    assert_eq!(after.starts, before.starts + 1, "one start");
    assert_eq!(row(rig, "session_id"), role, "the same role session");

    let orders = rows(rig, "orchestrator-restart");
    assert_eq!(orders.len(), 1, "one order row");
    assert!(
        names(rig, summary(&orders[0]), name) && summary(&orders[0]).contains(WHY),
        "the order row holds the caller and the reason: {:?}",
        orders[0]
    );
    assert_eq!(
        rows(rig, "orchestrator-restart-result").len(),
        1,
        "one result row"
    );

    let told = notices(rig);
    assert_eq!(told.len(), 1, "one notice: {told:?}");
    assert!(
        names(rig, &told[0], name) && told[0].contains(WHY),
        "the notice says who and why: {told:?}"
    );
    assert!(
        told[0].to_lowercase().contains("restarted"),
        "the notice says the result: {told:?}"
    );
    names_lost_work(&told[0]);
}

#[test]
fn a_lead_of_another_session_restarts_an_orchestrator_that_declares_work() {
    let rig = plain("peer-main");
    let role = role_pane(&rig);
    let busy = run(
        &rig,
        Some(&role),
        &["@orchestrator", "state", "working", "a turn is running"],
    );
    assert_eq!(busy.0, Some(0), "SETUP: a busy seat: {}", words(&busy));
    restart_by(&rig, &rig.tool.pane, "lead");
}

#[test]
fn a_colead_of_another_session_restarts_the_orchestrator() {
    let rig = plain("peer-second");
    let pane = colead(&rig);
    restart_by(&rig, &pane, "colead");
}

#[test]
fn a_worker_is_refused_with_one_line_that_names_who_can_restart() {
    let rig = plain("peer-worker");
    age_start(&rig, OLD);
    let before = facts(&rig);
    for (slot, name) in [("worker.1", "builder"), ("spawned.0", "scout")] {
        let pane = seat(&rig, slot, name);
        let out = restart(&rig, &pane, WHY);
        let line = refused(&out);
        assert!(
            has_word(line, &["lead"]) && has_word(line, &["colead"]),
            "{slot}: who can do it: {line}"
        );
        assert_eq!(facts(&rig), before, "{slot}: nothing was stopped");
    }
    assert!(rows(&rig, "orchestrator-restart").is_empty(), "no order");
}

#[test]
fn the_orchestrator_seat_never_restarts_itself() {
    let rig = plain("peer-self");
    age_start(&rig, OLD);
    let before = facts(&rig);
    let out = restart(&rig, &role_pane(&rig), WHY);
    refused(&out);
    assert_eq!(facts(&rig), before, "nothing was stopped");
    assert!(rows(&rig, "orchestrator-restart").is_empty(), "no order");
}

#[test]
fn an_empty_or_missing_reason_is_a_usage_error() {
    let rig = plain("peer-usage");
    age_start(&rig, OLD);
    let before = facts(&rig);
    for tail in [
        &[] as &[&str],
        &["--reason"],
        &["--reason", ""],
        &["--reason", "  "],
        &["--new-conversation"],
        &["--reason", "", "--new-conversation"],
    ] {
        let out = run(&rig, Some(&rig.tool.pane), &restart_words(tail));
        assert_eq!(out.0, Some(2), "{tail:?}: {}", words(&out));
        assert!(out.2.contains("--reason"), "{tail:?}: {}", words(&out));
        assert_eq!(facts(&rig), before, "{tail:?}: nothing was stopped");
    }
    assert!(rows(&rig, "orchestrator-restart").is_empty(), "no order");
}

#[test]
fn a_stopped_orchestrator_starts_at_once_however_young_its_last_start_is() {
    let rig = plain("peer-stopped");
    let role = row(&rig, "session_id");
    stop_role(&rig);
    let before = facts(&rig);
    let out = restart(&rig, &rig.tool.pane, WHY);
    succeeded(&out);
    let after = facts(&rig);
    assert!(after.live.is_some(), "the orchestrator runs");
    assert_eq!(after.starts, before.starts + 1, "one start");
    assert_eq!(after.stops, before.stops, "there was nothing to stop");
    assert_eq!(after.notices, before.notices + 1, "the owner is told once");
    assert_eq!(row(&rig, "session_id"), role, "the same role session");
}

#[test]
fn a_young_start_is_refused_with_the_time_left_until_three_minutes_are_over() {
    let rig = plain("peer-young");
    let mut left = Vec::new();
    for more in [60, 60] {
        age_start(&rig, more);
        let before = facts(&rig);
        let out = restart(&rig, &rig.tool.pane, WHY);
        let line = refused(&out).to_owned();
        assert!(
            line.contains(|c: char| c.is_ascii_digit()),
            "the time left: {line}"
        );
        assert_eq!(facts(&rig), before, "nothing was stopped");
        left.push(line);
    }
    assert_ne!(
        left[0], left[1],
        "the time left at 60 seconds is not the time left at 120 seconds"
    );
    age_start(&rig, 65);
    let before = facts(&rig);
    let out = restart(&rig, &rig.tool.pane, WHY);
    succeeded(&out);
    assert_eq!(facts(&rig).stops, before.stops + 1);
}

/// The first caller stands inside its stop. The second one learns who ordered
/// the restart and when, without a wait for the first to end.
#[test]
fn a_second_lead_is_told_who_ordered_the_restart_and_when() {
    let rig = plain("peer-second-caller");
    let second = colead(&rig);
    age_start(&rig, OLD);
    let before = facts(&rig);
    arm(&rig, "hold-kill");
    let first = command(
        &rig,
        Some(&rig.tool.pane),
        &restart_words(&["--reason", WHY]),
    )
    .spawn()
    .expect("the first lead");
    let held = shim(&rig).join("held-kill");
    wait_for("the first lead inside its stop", || held.exists());

    let out = restart(&rig, &second, OTHER_WHY);
    let line = refused(&out).to_owned();
    assert!(
        held.exists() && live(&rig) == before.live,
        "the first stop is still open: {line}"
    );
    assert!(names(&rig, &line, "lead"), "who ordered it: {line}");
    assert!(has_clock(&line), "when it was ordered: {line}");

    fs::remove_file(&held).expect("release the first lead");
    succeeded(&said(&first.wait_with_output().expect("the first lead")));
    let after = facts(&rig);
    assert_eq!(after.stops, before.stops + 1, "exactly one stop");
    assert_eq!(after.starts, before.starts + 1, "exactly one start");
    assert_eq!(after.notices, before.notices + 1, "exactly one notice");
}

#[test]
fn two_leads_at_the_same_moment_give_exactly_one_stop() {
    let rig = plain("peer-race");
    let second = colead(&rig);
    age_start(&rig, OLD);
    let before = facts(&rig);
    let tail = restart_words(&["--reason", WHY]);
    let both = [rig.tool.pane.as_str(), second.as_str()]
        .map(|pane| command(&rig, Some(pane), &tail).spawn().expect("a lead"));
    let outs = both.map(|child| said(&child.wait_with_output().expect("a lead ends")));
    let won = outs.iter().filter(|out| out.0 == Some(0)).count();
    assert_eq!(won, 1, "exactly one lead restarts: {outs:?}");
    let after = facts(&rig);
    assert!(after.live.is_some() && after.live != before.live);
    assert_eq!(after.stops, before.stops + 1, "exactly one stop");
    assert_eq!(after.starts, before.starts + 1, "exactly one start");
}

#[test]
fn a_crash_between_stop_and_start_does_not_block_the_next_call() {
    let rig = plain("peer-crash-new");
    let second = colead(&rig);
    age_start(&rig, OLD);
    let role = row(&rig, "session_id");
    arm(&rig, "crash-new");
    let crashed = restart(&rig, &rig.tool.pane, WHY);
    assert_eq!(crashed.0, None, "SETUP: killed: {}", words(&crashed));
    assert!(live(&rig).is_none(), "SETUP: stopped and not started");

    let out = restart(&rig, &second, OTHER_WHY);
    succeeded(&out);
    assert!(live(&rig).is_some(), "the orchestrator runs");
    assert_eq!(row(&rig, "session_id"), role, "the same role session");
}

#[test]
fn an_unfinished_claim_blocks_a_running_start_for_three_minutes_only() {
    let rig = plain("peer-crash-kill");
    let second = colead(&rig);
    age_start(&rig, OLD);
    let id = live(&rig);
    arm(&rig, "crash-kill");
    let crashed = restart(&rig, &rig.tool.pane, WHY);
    assert_eq!(crashed.0, None, "SETUP: killed: {}", words(&crashed));
    assert_eq!(live(&rig), id, "SETUP: the start survived the crash");

    let before = facts(&rig);
    let out = restart(&rig, &second, OTHER_WHY);
    let line = refused(&out);
    assert!(names(&rig, line, "lead"), "who claimed it: {line}");
    assert_eq!(facts(&rig), before, "nothing was stopped");

    age_files(&rig, EXPIRED);
    let out = restart(&rig, &second, OTHER_WHY);
    succeeded(&out);
    assert_ne!(live(&rig), id, "the expired claim blocks nothing");
}

/// A stalls between its claim and its stop, its claim expires and B restarts
/// the orchestrator. The stop of A was meant for the start that B replaced.
#[test]
fn a_caller_that_wakes_up_late_leaves_the_newer_start_alone() {
    let rig = plain("peer-late");
    let second = colead(&rig);
    age_start(&rig, OLD);
    let before = facts(&rig);
    let lock = fs::File::options()
        .append(true)
        .create(true)
        .open(rig.root.join("sessions/.lifecycle.orchestrator.lock"))
        .expect("the lifecycle lock");
    lock.lock().expect("hold the lifecycle lock");
    let late = command(
        &rig,
        Some(&rig.tool.pane),
        &restart_words(&["--reason", WHY]),
    )
    .spawn()
    .expect("caller A");
    wait_for("the order of caller A", || {
        !rows(&rig, "orchestrator-restart").is_empty()
    });
    signal("-STOP", late.id());
    std::thread::sleep(Duration::from_millis(200));
    drop(lock);
    assert_eq!(facts(&rig), before, "SETUP: A stopped nothing yet");
    age_files(&rig, EXPIRED);

    let out = restart(&rig, &second, OTHER_WHY);
    succeeded(&out);
    let newer = facts(&rig);
    assert_ne!(newer.live, before.live, "B restarted the orchestrator");

    signal("-CONT", late.id());
    let out = said(&late.wait_with_output().expect("caller A ends"));
    assert_eq!(out.0, Some(1), "A is refused: {}", words(&out));
    assert!(
        !words(&out).contains("another lifecycle operation"),
        "SETUP: A must reach the check under the lock: {}",
        words(&out)
    );
    let after = facts(&rig);
    assert_eq!(after.live, newer.live, "the start of B survives");
    assert_eq!(after.stops, newer.stops, "A stopped nothing");
    assert_eq!(after.starts, newer.starts, "A started nothing");
}

fn signal(name: &str, pid: u32) {
    let done = helper_by_name("kill")
        .args([name, &pid.to_string()])
        .status();
    assert!(
        matches!(&done, Ok(status) if status.success()),
        "SETUP: kill {name}: {done:?}"
    );
}

#[test]
fn a_failed_restart_is_told_once_and_the_next_call_repairs_it() {
    let rig = plain("peer-failed");
    age_start(&rig, OLD);
    let before = facts(&rig);
    arm(&rig, "fail-new");
    let out = restart(&rig, &rig.tool.pane, WHY);
    assert_eq!(out.0, Some(1), "the start failed: {}", words(&out));
    assert!(live(&rig).is_none(), "SETUP: stopped and not started");
    let told = notices(&rig);
    assert_eq!(told.len(), before.notices + 1, "one notice: {told:?}");
    let notice = told.last().expect("the notice");
    assert!(
        names(&rig, notice, "lead") && notice.contains(WHY),
        "who and why: {notice}"
    );
    assert!(notice.to_lowercase().contains("fail"), "result: {notice}");
    names_lost_work(notice);

    fs::remove_file(shim(&rig).join("fail-new")).expect("tmux works again");
    let out = restart(&rig, &rig.tool.pane, OTHER_WHY);
    succeeded(&out);
    assert!(live(&rig).is_some(), "the orchestrator runs");
}

#[test]
fn a_notice_counts_the_peer_restarts_of_the_last_sixty_minutes_from_the_second_on() {
    let rig = plain("peer-count");
    let hour = |text: &str| {
        let text = text.to_lowercase();
        text.contains("60 min") || text.contains("hour")
    };
    for age in [OLD, 3700, OLD] {
        age_start(&rig, age);
        let out = restart(&rig, &rig.tool.pane, WHY);
        succeeded(&out);
    }
    let told = notices(&rig);
    assert_eq!(told.len(), 3, "one notice for each restart: {told:?}");
    assert!(!hour(&told[0]), "the first counts nothing: {}", told[0]);
    assert!(
        !hour(&told[1]),
        "the first was more than 60 minutes ago: {}",
        told[1]
    );
    assert!(
        hour(&told[2]) && has_word(&told[2], &["2", "two"]),
        "two in the last 60 minutes: {}",
        told[2]
    );
}

/// A running orchestrator with a recorded conversation, and that id.
fn conversation(tag: &str) -> (Rig, String) {
    let rig = Rig::new(tag);
    let root = rig.root.clone();
    executable(
        &root.join("bin/claude"),
        &CLAUDE.replace("__OPENED__", &root.join("opened").display().to_string()),
    );
    fs::create_dir_all(root.join("claude-home/projects")).expect("a conversation store");
    let profile = format!(
        "\"CLAUDE_CONFIG_DIR={} {}\"",
        root.join("claude-home").display(),
        root.join("bin/claude").display()
    );
    let rig = started(rig, &profile);
    wait_for("the first conversation", || opened(&rig).len() == 1);
    let id = row(&rig, "harness_session.main");
    assert_eq!(
        opened(&rig),
        [format!("new {id}")],
        "SETUP: the recorded conversation is the one that runs"
    );
    (rig, id)
}

/// Which conversation each start of the fake Claude opened, in order.
fn opened(rig: &Rig) -> Vec<String> {
    fs::read_to_string(rig.root.join("opened"))
        .unwrap_or_default()
        .lines()
        .map(ToOwned::to_owned)
        .collect()
}

/// ae cannot read whether the store holds the conversation: its directory is a
/// link to itself, which no permission of the test's user can read around.
fn break_store(rig: &Rig) {
    let projects = rig.root.join("claude-home/projects");
    fs::rename(&projects, rig.root.join("claude-home/away")).expect("move the store");
    std::os::unix::fs::symlink("projects", &projects).expect("an unreadable store");
}

/// The result row and the owner's notice both name the lost conversation.
fn lost_conversation_is_told(rig: &Rig, old: &str) {
    wait_for("the second conversation", || opened(rig).len() == 2);
    let last = opened(rig).pop().expect("the second start");
    assert!(
        last.starts_with("new ") && !last.contains(old),
        "SETUP: a new conversation runs: {last}"
    );
    let results = rows(rig, "orchestrator-restart-result");
    names_lost_conversation(summary(results.last().expect("a result row")), old);
    let told = notices(rig);
    assert_eq!(told.len(), 1, "one notice: {told:?}");
    names_lost_conversation(&told[0], old);
}

#[test]
fn a_restart_resumes_the_recorded_conversation() {
    let (rig, id) = conversation("peer-conv-same");
    age_start(&rig, OLD);
    let out = restart(&rig, &rig.tool.pane, WHY);
    succeeded(&out);
    wait_for("the resumed conversation", || opened(&rig).len() == 2);
    assert_eq!(opened(&rig)[1], format!("resume {id}"));
    assert_eq!(row(&rig, "harness_session.main"), id);
}

#[test]
fn a_running_turn_survives_when_its_conversation_cannot_be_proven() {
    let (rig, id) = conversation("peer-conv-kept");
    age_start(&rig, OLD);
    break_store(&rig);
    let before = facts(&rig);
    let out = restart(&rig, &rig.tool.pane, WHY);
    assert_eq!(out.0, Some(1), "refused: {}", words(&out));
    assert!(
        out.2.contains("--new-conversation") && out.2.contains("conversation"),
        "the reason and the way on: {}",
        words(&out)
    );
    assert_eq!(facts(&rig), before, "the live turn was not stopped");
    assert_eq!(opened(&rig), [format!("new {id}")], "no other start");
    assert_eq!(row(&rig, "harness_session.main"), id);
}

/// The refusal before it must not block the call that accepts the loss.
#[test]
fn a_lead_accepts_a_new_conversation_and_the_loss_is_named() {
    let (rig, id) = conversation("peer-conv-new");
    age_start(&rig, OLD);
    break_store(&rig);
    let first = restart(&rig, &rig.tool.pane, WHY);
    assert_eq!(first.0, Some(1), "refused: {}", words(&first));
    let before = live(&rig);
    let out = run(
        &rig,
        Some(&rig.tool.pane),
        &restart_words(&["--reason", WHY, "--new-conversation"]),
    );
    succeeded(&out);
    assert_ne!(live(&rig), before, "the orchestrator restarted");
    lost_conversation_is_told(&rig, &id);
}

#[test]
fn a_stopped_orchestrator_starts_without_its_conversation_and_names_the_loss() {
    let (rig, id) = conversation("peer-conv-stopped");
    stop_role(&rig);
    break_store(&rig);
    let out = restart(&rig, &rig.tool.pane, WHY);
    succeeded(&out);
    assert!(live(&rig).is_some(), "the orchestrator runs");
    lost_conversation_is_told(&rig, &id);
}
