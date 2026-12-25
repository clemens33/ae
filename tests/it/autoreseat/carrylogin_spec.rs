//! Frozen acceptance: a carried automatic move of the orchestrator finishes by
//! itself when Claude asks to trust the folder and whether to copy the
//! conversation, in either order and also late.
//!
//! The move, its journal, its meta rows and the watchdog are real. Only the
//! vendor screen is played back, from measured frames, and it leaves each
//! frame on the right keys alone. The leg and the watchdog may share the work
//! as they like: every test judges the seat, never which of them pressed.

use super::super::super::{link_send, rebind};
use super::super::{pin_profile, show_carried_continuation_pastes};
use super::{CARRIED, DESTINATION, FACT, SOURCE, SeatRig, fs, records};
use crate::cli::OwnedChild;
use crate::seat_relaunch::Rig;
use crate::watchdog_step::Stepper;
use ae::autoreseat::NOTICE_ACTION;
use ae::events::Event;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const TRUST: &str =
    include_str!("../../fixtures/claude-trust/claude-trust-modal-2.1.354-120x40.txt");
const COPY: &str =
    include_str!("../../fixtures/claude-copy-session/claude-2.1.358-120col-copy.txt");
const CONFIRM: &str =
    include_str!("../../fixtures/claude-copy-session/claude-2.1.358-120col-back.txt");
const ORGANIZATION: &str =
    include_str!("../../fixtures/claude-copy-session/claude-2.1.358-claude-to-mic-80col.txt");
const PERMISSION: &str = include_str!("../../fixtures/dialoganswer-false-stuck/permission.txt");

/// The copy that Claude makes, and a conversation that is no copy of ours.
const COPIED: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
const STRANGER: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const NEWER: &str = "99999999-9999-4999-8999-999999999999";

/// The login that the measured frames copy to, and one that nobody asked for.
const LOGIN: &str = "userxxxxxxxxxxxxxxxxx@example.com";
const OTHER_LOGIN: &str = "otherxxxxxxxxxxxxxxxx@example.com";

const BOTH: &str = "copy-source, copy-target";
/// The head of the one turn that a moved seat is owed.
const TURN: &str = "auto reseat moved you";
const TRUST_KEYS: &str = "trust:Down\ntrust:Enter\n";
const COPY_KEYS: &str = "account:Down\naccount:Down\naccount:Enter\nconfirm:Up\nconfirm:Enter\n";

/// One whole answer of two questions takes about 40 s of settled reads.
const BOUND: Duration = Duration::from_secs(180);

// The resumed Claude. `carry-stages` lists its screens in order. The right
// answer leaves a screen, and so does the file `carry-go`, which stands for
// time that passes or for a key that no living ae can account for. After the
// last one, `ready`, the rig's ordinary idle fake takes over and logs what it
// is sent. `carry-outcome` says which conversation it then works in. A lost
// record lies ready in `carry-record`, for a test that lets it appear late.
// A resume of the copy itself is a person's restart: no question, only a record.
const PLAYBACK: &str = r##"use strict;
use warnings;
require Cwd;
my $root = '__ROOT__';
my $glyph = "\xe2\x9d\xaf";
sub carry_read { open(my $f, '<:raw', $_[0]) or die "$_[0]: $!"; local $/; return <$f> // ''; }
sub carry_put {
    my ($path, $body) = @_;
    open(my $f, '>:raw', "$path.tmp") or die "$path: $!";
    print $f $body; close($f) or die;
    rename("$path.tmp", $path) or die "$path: $!";
}
sub carry_log {
    open(my $f, '>>:raw', "$root/carry-keys") or die;
    print $f $_[0], "\n"; close($f) or die;
}
my ($resume) = map { $ARGV[$_ + 1] } grep { $ARGV[$_] eq '--resume' } 0 .. $#ARGV;
die 'resume id' unless defined $resume && ($resume eq '__CARRIED__' || $resume eq '__COPIED__');
my @stages = split(/,/, carry_read("$root/carry-stages"));
my $outcome = carry_read("$root/carry-outcome");
my $home = "$root/home-b";
my $project = "$home/projects/__KEY__";
my $record = "$home/sessions/$$.json";
# Claude's own record of its running process, as the measured release writes it.
my ($domain, $born);
if ($^O eq 'linux') {
    my $stat = carry_read("/proc/$$/stat");
    $stat =~ s/^.*\) // or die 'stat comm';
    $born = (split / /, $stat)[19];
    $domain = 'linux::' . (readlink("/proc/$$/ns/pid") or die 'pid namespace');
} else {
    local $ENV{TZ} = 'UTC0';
    local $ENV{LC_ALL} = 'C';
    $domain = 'darwin';
    $born = `/bin/ps -p $$ -o lstart=`;
    $born =~ s/^\s+|\s+$//g;
    die 'birth' unless length $born;
}
my $cwd = Cwd::getcwd();
$cwd =~ s/(["\\])/\\$1/g;
sub carry_publish {
    my ($id, $path) = @_;
    carry_put($path // $record, qq|{"pid":$$,"procStart":"$born","pidDomain":"$domain","kind":"interactive","cwd":"$cwd","sessionId":"$id"}\n|);
}
my $settled = 0;
sub carry_settle {
    return if $settled++;
    if ($outcome eq 'copy' || $outcome eq 'lost') {
        carry_put("$project/__COPIED__.jsonl", qq|{"type":"user","sessionId":"__COPIED__","forkedFrom":{"sessionId":"$resume","messageUuid":"eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee"}}\n|);
        carry_publish('__COPIED__') if $outcome eq 'copy';
        if ($outcome eq 'lost') {
            carry_publish('__COPIED__', "$root/carry-record");
            unlink $record or die 'lost record';
        }
    } elsif ($outcome eq 'stranger') {
        carry_put("$project/__STRANGER__.jsonl", qq|{"type":"user","sessionId":"__STRANGER__"}\n|);
        carry_publish('__STRANGER__');
    } elsif ($outcome eq 'foreign-fork') {
        carry_put("$project/__STRANGER__.jsonl", qq|{"type":"user","sessionId":"__STRANGER__","forkedFrom":{"sessionId":"__PARENT__","messageUuid":"eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee"}}\n|);
        carry_publish('__STRANGER__');
    }
}
# Cleared row by row: a whole-screen clear moves the old question into the
# history that ae also reads.
sub carry_wipe {
    for my $row (1 .. 60) { print "\e[", $row, "H\e[2K"; }
    print "\e[H";
}
my %options = (
    trust => ['No, exit', 'Yes, I trust this folder'],
    account => ['Exit Claude Code', 'Change login', 'Copy to ', "Continue, and don't ask again for "],
    confirm => ['Continue', 'Go Back'],
);
my %answer = (trust => 1, account => 2, confirm => 0);
my ($stage, @rows, @at, $selected);
sub carry_show {
    carry_wipe();
    print join("\r\n", @rows);
}
sub carry_enter {
    ($stage) = @_;
    (@rows, @at) = ();
    $selected = -1;
    if ($stage eq 'ready') {
        carry_settle();
        carry_wipe();
    } elsif ($stage eq 'idle') {
        carry_wipe();
        main::draw('000');
    } elsif ($stage eq 'splash') {
        @rows = ('fake agent is starting');
        carry_show();
    } else {
        my $frame = carry_read("$root/carry-$stage");
        $frame =~ s/\s+\z//;
        @rows = split(/\n/, $frame, -1);
        for my $option (@{ $options{$stage} || [] }) {
            my ($row) = grep { $rows[$_] =~ /^ *(?:$glyph |  )\Q$option\E/ } 0 .. $#rows;
            next unless defined $row;
            $selected = @at if $rows[$row] =~ /^ *$glyph /;
            push @at, $row;
        }
        die "fixture options of $stage" if $options{$stage} && ($selected < 0 || @at < 2);
        carry_show();
    }
    carry_put("$root/carry-stage", $stage);
}
sub carry_next {
    carry_settle() if $stage eq 'confirm';
    shift @stages;
    carry_enter($stages[0]);
}
sub carry_move {
    my ($to) = @_;
    return if $to < 0 || $to > $#at;
    $rows[$at[$selected]] =~ s/$glyph /  /;
    $rows[$at[$to]] =~ s/^( *)  (?=\S)/$1$glyph / or die 'option row';
    $selected = $to;
    carry_show();
}
mkdir "$home/sessions" unless -d "$home/sessions";
if ($resume eq '__COPIED__') {
    # A person started Claude again, on the copy. It asks nothing more.
    carry_publish($resume) if $outcome eq 'copy';
    return 1;
}
carry_publish($resume);
carry_enter($stages[0]);
my $pending = '';
while ($stage ne 'ready') {
    if (-e "$root/carry-go") {
        unlink "$root/carry-go" or die 'go';
        carry_next();
        next;
    }
    my $bits = ''; vec($bits, fileno(STDIN), 1) = 1;
    next unless select($bits, undef, undef, 0.05) > 0;
    last unless sysread(STDIN, my $chunk, 4096);
    $pending .= $chunk;
    while (length $pending && $stage ne 'ready') {
        last if $pending =~ /^\e(?:\[|O)?\z/;
        if ($options{$stage} && $pending =~ s/^\e(?:\[|O)([AB])//) {
            my $down = $1 eq 'B';
            carry_log("$stage:" . ($down ? 'Down' : 'Up'));
            carry_move($selected + ($down ? 1 : -1));
        } elsif ($options{$stage} && $pending =~ s/^[\r\n]//) {
            carry_log("$stage:Enter");
            # Any other option leaves Claude or changes its login.
            exit 44 if $selected != $answer{$stage};
            carry_next();
        } else {
            carry_log("$stage:byte " . ord(substr($pending, 0, 1, '')));
        }
    }
}
1;
"##;

/// What the seat's Claude plays after the move, and what the owner allows.
#[derive(Clone, Copy)]
struct Play {
    stages: &'static str,
    outcome: &'static str,
    auto_trust: &'static str,
    account_copy: &'static str,
    /// The login that the second question of the copy names.
    confirms: &'static str,
}

const ANSWERED: Play = Play {
    stages: "trust,account,confirm,ready",
    outcome: "copy",
    auto_trust: "on",
    account_copy: BOTH,
    confirms: LOGIN,
};

/// One stepped watchdog. The daemon ends first, while it waits between two
/// cycles, so that no cycle is cut in two. Then the stepper frees its waiter.
struct Watch {
    _daemon: OwnedChild,
    steps: Stepper,
}

struct Night {
    seat: SeatRig,
    watcher: String,
}

fn account_frame() -> String {
    let frame = COPY.replacen("  ❯ Copy to ", "    Copy to ", 1).replacen(
        "    Exit Claude Code",
        "  ❯ Exit Claude Code",
        1,
    );
    assert_eq!(frame.matches('❯').count(), 1, "one selection: {frame}");
    frame
}

impl Night {
    /// The orchestrator, moved by the real automatic leg to a login whose
    /// Claude plays `play`. The leg has returned and no watchdog runs yet.
    fn moved(tag: &str, play: Play) -> Self {
        Self::moved_with(tag, play, &account_frame())
    }

    fn moved_with(tag: &str, play: Play, account: &str) -> Self {
        let rig = Rig::new(tag);
        pin_profile(&rig, SOURCE, "claude-opus-5");
        pin_profile(&rig, DESTINATION, "claude-opus-5");
        show_carried_continuation_pastes(&rig);
        let seat = SeatRig::with_rig(rig, true, DESTINATION);
        let rig = &seat.rig;
        crate::reseat_carry::consent_clients(rig, play.account_copy, false);
        stage_the_play(rig, play, account);
        let (created, watcher) = rig.tmux(&[
            "new-window",
            "-d",
            "-t",
            &rig.session,
            "-P",
            "-F",
            "#{pane_id}",
            "sleep",
            "900",
        ]);
        assert!(created, "{watcher}");
        let watcher = watcher.trim().to_owned();
        assert!(
            rig.tmux(&["set-option", "-p", "-t", &watcher, "@ae_agent", "_watchdog"])
                .0
        );
        link_send(rig);

        let receipt = seat.attempt();
        assert_eq!(
            rig.meta_row("profile.main"),
            DESTINATION,
            "the move committed: {receipt:?}\n{}",
            rig.events()
        );
        assert!(
            rig.launched().contains(&format!("--resume {CARRIED}")),
            "{}",
            rig.launched()
        );
        assert_eq!(
            fs::read_to_string(&seat.other_store).expect("carried transcript"),
            FACT
        );
        assert!(
            rig.tool_pid(&rig.main_pane, "claude")
                .is_some_and(|pid| pid != seat.pid),
            "the successor lives: {receipt:?}"
        );
        Self { seat, watcher }
    }

    fn watch(&self, channel: &str) -> Watch {
        let rig = &self.seat.rig;
        let log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(rig.scratch.join("watch.err"))
            .expect("daemon log");
        let mut runner = crate::cli::ae();
        runner
            .arg(ae::cli::WATCHDOG_RUN)
            .arg(&rig.dir)
            .args(["--interval", "1", "--stale-secs", "999999"])
            .args(["--tg-supervise-secs", "0", "--step-channel", channel])
            .env("HOME", rig.scratch.join("home"))
            .env("AE_HOME", &rig.scratch)
            .env("CONFIG_FILE", rig.scratch.join("config"))
            .env("TMUX", format!("{},0,0", rig.sock.display()))
            .env("TMUX_PANE", &self.watcher)
            .env_remove("AE_SENDER_OVERRIDE")
            .stdout(std::process::Stdio::null())
            .stderr(log);
        let daemon = runner.spawn().expect("private stepped watchdog");
        let mut steps = Stepper::new(&rig.sock, channel);
        steps.ready();
        Watch {
            _daemon: daemon,
            steps,
        }
    }

    fn until(&self, watch: &mut Watch, what: &str, ready: impl Fn() -> bool) {
        assert!(
            watch.steps.step_until_within(BOUND, ready).is_some(),
            "{what} did not happen: {}",
            self.report()
        );
    }

    fn report(&self) -> String {
        let rig = &self.seat.rig;
        format!(
            "stage {}\nkeys:\n{}\npane:\n{}\njournal:\n{}\nwatchdog:\n{}",
            self.stage(),
            self.keys(),
            rig.capture(&rig.main_pane),
            rig.events(),
            fs::read_to_string(rig.scratch.join("watch.err")).unwrap_or_default()
        )
    }

    fn file(&self, name: &str) -> PathBuf {
        self.seat.rig.scratch.join(name)
    }

    fn stage(&self) -> String {
        fs::read_to_string(self.file("carry-stage")).unwrap_or_default()
    }

    /// Every key and byte that reached a question, by the screen that took it.
    fn keys(&self) -> String {
        fs::read_to_string(self.file("carry-keys")).expect("the playback's key log")
    }

    /// Let the screen change by itself, and wait until `stage` is drawn.
    fn go(&self, stage: &str) {
        fs::write(self.file("carry-go"), "go").expect("advance the playback");
        let end = Instant::now() + crate::support::SETUP_WAIT;
        while self.stage() != stage {
            assert!(Instant::now() < end, "no {stage}: {}", self.report());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn count(&self, action: &str) -> usize {
        records(&self.seat.rig)
            .iter()
            .filter(|event| event.action == action)
            .count()
    }

    /// The turns that reached the seat's composer.
    fn turns(&self) -> usize {
        self.seat.rig.received().matches(TURN).count()
    }

    /// The one turn is on the record and nothing more is owed.
    fn continued(&self) -> bool {
        !self.seat.records(NOTICE_ACTION).is_empty()
            && self
                .seat
                .rig
                .meta_row("reseat_continuation.main")
                .is_empty()
    }

    /// Exactly one verified turn, for the launch of the move, in `conversation`.
    fn assert_continued(&self, conversation: &str) {
        let rig = &self.seat.rig;
        let report = self.report();
        assert_eq!(self.stage(), "ready", "{report}");
        assert_eq!(
            rig.meta_row("harness_session.main"),
            conversation,
            "{report}"
        );
        let turns = self.seat.records(NOTICE_ACTION);
        let [turn] = turns.as_slice() else {
            panic!("one recorded turn: {report}");
        };
        assert_eq!(turn.unverifiable, None, "a verified submit: {report}");
        assert_eq!(
            turn.reference.as_deref(),
            Some(rig.meta_row("launch_id.main").as_str()),
            "{report}"
        );
        assert_eq!(self.turns(), 1, "one turn in the composer: {report}");
    }

    /// Both questions were answered once, and the journal says so and no more.
    fn assert_both_answered(&self, keys: &str) {
        let report = self.report();
        assert_eq!(self.keys(), keys, "{report}");
        for (action, times) in [
            ("auto-trust-reserved", 1),
            ("auto-trust-key", 2),
            ("auto-trust", 1),
            ("auto-trust-failed", 0),
            ("account-copy-reserved", 1),
            ("account-copy-key", 5),
            ("account-copy", 1),
            ("account-copy-failed", 0),
        ] {
            assert_eq!(self.count(action), times, "{action}: {report}");
        }
        self.assert_continued(COPIED);
        let priors = self.seat.rig.meta_row("harness_session_prior.main");
        assert_eq!(
            priors.split(',').next_back(),
            Some(format!("claude:{CARRIED}").as_str()),
            "the copy keeps its origin: {report}"
        );
    }

    /// The seat holds: no turn, and exactly `keys` and `reserved` copies so far.
    fn assert_held(&self, keys: &str, reserved: usize) {
        let report = self.report();
        assert_eq!(self.keys(), keys, "{report}");
        assert_eq!(self.count("account-copy-reserved"), reserved, "{report}");
        assert_eq!(self.count("account-copy"), 0, "no proven copy: {report}");
        assert!(self.seat.records(NOTICE_ACTION).is_empty(), "{report}");
        assert_eq!(self.turns(), 0, "no turn: {report}");
        let rig = &self.seat.rig;
        assert!(
            rig.tool_pid(&rig.main_pane, "claude").is_some(),
            "the held seat stays up: {report}"
        );
    }

    /// How many owner-channel lines name this pane after the copy reservation.
    fn owner_lines_after_the_reservation(&self) -> usize {
        self.owner_lines_after("account-copy-reserved")
    }

    /// Whether `event` is an owner-channel line that names this pane.
    fn names_the_seat(&self, event: &Event) -> bool {
        let pane = &self.seat.rig.main_pane;
        event.actor == "watchdog"
            && event.action == "chat"
            && event.target.as_deref().is_none_or(str::is_empty)
            && event
                .summary
                .as_deref()
                .is_some_and(|text| text.contains(pane.as_str()))
    }

    /// How many owner-channel lines name this pane after the first `action` row.
    fn owner_lines_after(&self, action: &str) -> usize {
        records(&self.seat.rig)
            .iter()
            .skip_while(|event| event.action != action)
            .filter(|event| self.names_the_seat(event))
            .count()
    }

    /// After the owner line that follows the first `action` row, the journal
    /// holds a fleet overview that verifiably reached this very seat.
    fn swept_after_the_owner_line(&self, action: &str) -> bool {
        records(&self.seat.rig)
            .iter()
            .skip_while(|event| event.action != action)
            .skip_while(|event| !self.names_the_seat(event))
            .any(|event| {
                event.action == "sweep-nudge"
                    && event.unverifiable.is_none()
                    && event
                        .summary
                        .as_deref()
                        .is_none_or(|text| !text.starts_with("[unconfirmed]"))
                    && ae::watchdog::event_is_addressed_to(
                        event,
                        &self.seat.rig.session,
                        "main",
                        self.seat.name,
                    )
            })
    }

    /// Claude's record of the copy appears only now.
    fn publish_the_late_record(&self) {
        let rig = &self.seat.rig;
        let pid = rig
            .tool_pid(&rig.main_pane, "claude")
            .expect("the seat that works in the copy");
        let record = rig.scratch.join(format!("home-b/sessions/{pid}.json"));
        assert!(!record.exists(), "no record so far");
        fs::rename(self.file("carry-record"), record).expect("the late record");
    }

    /// A person ends Claude and starts it again in the same pane, on the copy.
    /// The launch stays. With `recorded`, Claude's record proves the new start.
    fn restart_by_hand(&self, recorded: bool) {
        let rig = &self.seat.rig;
        let old = rig
            .tool_pid(&rig.main_pane, "claude")
            .expect("the old tool");
        let outcome = if recorded { "copy" } else { "lost" };
        fs::write(self.file("carry-outcome"), outcome).expect("the restart's outcome");
        // The tool is a child of the pane's shell, as in a production seat.
        let command = format!(
            "exec env AE_HOME={} HOME={} /bin/sh -c '{} {} --resume {COPIED}; exec /bin/sh'",
            rig.scratch.display(),
            rig.scratch.join("home").display(),
            rig.scratch.join("tools/claude").display(),
            rig.scratch.join("claude.pl").display(),
        );
        let work = rig.meta_row("work_dir");
        let pane = rig.main_pane.as_str();
        let respawn = ["respawn-pane", "-k", "-t", pane, "-c", &work, &command];
        assert!(rig.tmux(&respawn).0, "{command}");
        let end = Instant::now() + crate::support::SETUP_WAIT;
        while rig
            .tool_pid(pane, "claude")
            .is_none_or(|pid| pid == old || !self.file(&format!("drawn.{pid}")).exists())
        {
            assert!(Instant::now() < end, "no new start: {}", self.report());
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// The owner's policy, the screens and the resumed Claude that plays them.
fn stage_the_play(rig: &Rig, play: Play, account: &str) {
    let config = rig.scratch.join("config");
    let text = fs::read_to_string(&config).expect("fixture config");
    assert_eq!(text.matches("[workspace]\n").count(), 1);
    fs::write(
        &config,
        text.replace(
            "[workspace]\n",
            &format!("[workspace]\nauto_trust = {}\n", play.auto_trust),
        ),
    )
    .expect("trust policy");
    assert_eq!(account.matches("Copy to ").count(), 1);
    assert!(account.contains(LOGIN), "{account}");
    assert_eq!(CONFIRM.matches(LOGIN).count(), 1, "{CONFIRM}");
    let work = rig.meta_row("work_dir");
    for (name, body) in [
        (
            "carry-trust",
            TRUST.replace("/private/tmp/scratch-dialog-0000/work", &work),
        ),
        ("carry-account", account.to_owned()),
        ("carry-confirm", CONFIRM.replace(LOGIN, play.confirms)),
        ("carry-permission", PERMISSION.to_owned()),
        ("carry-stages", play.stages.to_owned()),
        ("carry-outcome", play.outcome.to_owned()),
        ("carry-keys", String::new()),
    ] {
        fs::write(rig.scratch.join(name), body).expect("playback fixture");
    }
    install_playback(rig, &work);
}

/// Only a resumed start plays the questions, and then the ordinary fake runs.
fn install_playback(rig: &Rig, work: &str) {
    const ANCHOR: &str = "my $shown = busy_now();";
    let playback = rig.scratch.join("carry-playback.pl");
    fs::write(
        &playback,
        PLAYBACK
            .replace("__ROOT__", &rig.scratch.display().to_string())
            .replace("__CARRIED__", CARRIED)
            .replace("__COPIED__", COPIED)
            .replace("__STRANGER__", STRANGER)
            .replace("__PARENT__", NEWER)
            .replace("__KEY__", &ae::carry::project_key(work.as_ref())),
    )
    .expect("vendor playback");
    let script = rig.scratch.join("claude.pl");
    let fake = fs::read_to_string(&script).expect("private Claude fixture");
    assert_eq!(fake.matches(ANCHOR).count(), 1, "one start of the fake");
    let play = format!(
        "if (grep {{ $_ eq '--resume' }} @ARGV) {{ my $ok = do '{}'; die($@ || $! || 'playback') unless $ok; }}\n{ANCHOR}",
        playback.display()
    );
    fs::write(&script, fake.replace(ANCHOR, &play)).expect("resumed Claude");
}

// ---- rulings 1, 2 and 3: both questions, one turn -------------------------

#[test]
fn carrylogin_trust_then_the_account_question_are_answered_and_one_turn_follows() {
    let night = Night::moved("cltrust", ANSWERED);
    let mut watch = night.watch("cl-trust");
    night.until(&mut watch, "the continued copy", || night.continued());
    let keys = format!("{TRUST_KEYS}{COPY_KEYS}");
    night.assert_both_answered(&keys);
    watch.steps.steps(3);
    night.assert_both_answered(&keys);
}

#[test]
fn carrylogin_the_account_question_then_trust_are_answered_and_one_turn_follows() {
    let night = Night::moved(
        "claccount",
        Play {
            stages: "account,confirm,trust,ready",
            ..ANSWERED
        },
    );
    let mut watch = night.watch("cl-account");
    night.until(&mut watch, "the continued copy", || night.continued());
    let keys = format!("{COPY_KEYS}{TRUST_KEYS}");
    night.assert_both_answered(&keys);
    watch.steps.steps(3);
    night.assert_both_answered(&keys);
}

/// The leg saw a steady idle composer and ended its one look. The question
/// comes after that, and before the turn that the seat is owed.
#[test]
fn carrylogin_a_late_account_question_is_answered_before_the_owed_turn() {
    let night = Night::moved(
        "cllate",
        Play {
            stages: "idle,account,confirm,ready",
            ..ANSWERED
        },
    );
    assert_eq!(night.stage(), "idle");
    night.go("account");
    let mut watch = night.watch("cl-late");
    night.until(&mut watch, "the continued copy", || night.continued());
    watch.steps.steps(3);
    let report = night.report();
    assert_eq!(night.keys(), COPY_KEYS, "{report}");
    assert_eq!(night.count("account-copy-reserved"), 1, "{report}");
    assert_eq!(night.count("account-copy"), 1, "{report}");
    assert_eq!(night.count("account-copy-failed"), 0, "{report}");
    night.assert_continued(COPIED);
}

/// Without an account question the expected conversation is the proof.
#[test]
fn carrylogin_trust_alone_gives_one_turn_in_the_carried_conversation() {
    let night = Night::moved(
        "clalone",
        Play {
            stages: "trust,ready",
            outcome: "same",
            ..ANSWERED
        },
    );
    let mut watch = night.watch("cl-alone");
    night.until(&mut watch, "the turn", || night.continued());
    watch.steps.steps(3);
    assert_eq!(night.keys(), TRUST_KEYS, "{}", night.report());
    night.assert_continued(CARRIED);
}

// ---- ruling 4: a restart, and a launch that is not the move's --------------

#[test]
fn carrylogin_a_new_watchdog_finishes_what_the_old_one_began() {
    let night = Night::moved(
        "clrestart",
        Play {
            stages: "trust,splash,account,confirm,ready",
            ..ANSWERED
        },
    );
    let mut first = night.watch("cl-first");
    night.until(&mut first, "the trust answer", || night.stage() == "splash");
    first.steps.step();
    night.assert_held(TRUST_KEYS, 0);
    drop(first);
    night.go("account");
    let mut second = night.watch("cl-second");
    night.until(&mut second, "the continued copy", || night.continued());
    second.steps.steps(3);
    night.assert_both_answered(&format!("{TRUST_KEYS}{COPY_KEYS}"));
}

// ---- ruling 7: every proof again after the trust answer --------------------

/// ae answers the trust question, then `change` happens, then the account
/// question comes. The same watchdog runs all the time, so a proof that it
/// remembers is as wrong as one that it never made. The restart test above is
/// the same play without a change, and there the question is answered.
fn changed_after_trust(tag: &str, change: impl Fn(&Rig)) {
    let night = Night::moved(
        tag,
        Play {
            stages: "trust,splash,account,confirm,ready",
            ..ANSWERED
        },
    );
    let mut watch = night.watch(tag);
    night.until(&mut watch, "the trust answer", || night.stage() == "splash");
    watch.steps.step();
    change(&night.seat.rig);
    night.go("account");
    watch.steps.steps(5);
    night.assert_held(TRUST_KEYS, 0);
    assert_eq!(night.stage(), "account");
}

/// The owner leaves only `listed` in `account_copy` after the trust answer.
fn only_listed_after_trust(tag: &str, listed: &str) {
    changed_after_trust(tag, |rig| {
        let config = rig.scratch.join("config");
        let text = fs::read_to_string(&config).expect("fixture config");
        let row = format!("account_copy = {BOTH}\n");
        assert_eq!(text.matches(&row).count(), 1);
        fs::write(
            config,
            text.replace(&row, &format!("account_copy = {listed}\n")),
        )
        .expect("the owner's new policy");
    });
}

#[test]
fn carrylogin_a_login_taken_off_the_list_after_trust_is_not_copied_to() {
    only_listed_after_trust("clpolicy", "copy-source");
}

/// The seat runs on the target now, so only the record of the move can say
/// which login the conversation leaves.
#[test]
fn carrylogin_a_source_login_taken_off_the_list_after_trust_is_not_copied_from() {
    only_listed_after_trust("clsource", "copy-target");
}

/// The obligation names the old launch. It never answers for a newer one.
#[test]
fn carrylogin_an_old_launch_never_answers_for_a_new_one() {
    changed_after_trust("cllaunch", |rig| rebind(rig, "launch_id.main", NEWER));
}

#[test]
fn carrylogin_another_store_after_trust_is_not_copied_to() {
    changed_after_trust("clstore", |rig| {
        let source = fs::canonicalize(rig.scratch.join("home-a")).expect("source store");
        rebind(
            rig,
            "config_home.main",
            source.to_str().expect("plain fixture path"),
        );
    });
}

#[test]
fn carrylogin_another_recorded_conversation_after_trust_is_not_copied() {
    changed_after_trust("clconv", |rig| {
        rebind(rig, "harness_session.main", STRANGER);
    });
}

fn restamp_the_session(rig: &Rig) {
    let stamp = ["set-option", "-t", &rig.session, "@ae_session_uuid", NEWER];
    assert!(rig.tmux(&stamp).0);
}

#[test]
fn carrylogin_a_pane_of_another_session_incarnation_gets_no_copy_key() {
    changed_after_trust("clpane", restamp_the_session);
}

// ---- ruling 8: a crash between the reservation and the proof ---------------

/// The seat at a late account question, with the reservation that an ae wrote
/// for this very start before it died.
fn crashed_after_reservation(tag: &str, outcome: &'static str) -> Night {
    let night = Night::moved(
        tag,
        Play {
            stages: "idle,account,confirm,ready",
            outcome,
            ..ANSWERED
        },
    );
    night.go("account");
    let rig = &night.seat.rig;
    let pid = rig
        .tool_pid(&rig.main_pane, "claude")
        .expect("the start that was reserved");
    night.seat.append(&format!(
        r#"{{"ts":"{}","actor":"watchdog","action":"account-copy-reserved","target":"{}","target_slot":"main","target_pane":"{}","ref":"main:{}:{pid}","summary":"copy-source -> copy-target"}}"#,
        ae::time::Timestamp::now(),
        night.seat.name,
        rig.main_pane,
        rig.meta_row("launch_id.main"),
    ));
    night
}

/// Held through two watchdogs, and the owner is told once.
fn held_and_named_once(night: &Night, tag: &str) {
    for run in ["a", "b"] {
        let mut watch = night.watch(&format!("{tag}-{run}"));
        watch.steps.steps(4);
        night.assert_held("", 1);
    }
    let lines = night.owner_lines_after_the_reservation();
    assert_eq!(lines, 1, "one owner line: {}", night.report());
}

#[test]
fn carrylogin_a_crash_before_the_copy_key_holds_and_is_named_once() {
    let night = crashed_after_reservation("clcrash", "copy");
    held_and_named_once(&night, "cl-crash");
    assert_eq!(night.stage(), "account");
}

/// The dead ae pressed its keys, and nothing says where Claude works now. An
/// idle composer is no reason to hand it the turn.
#[test]
fn carrylogin_a_crash_after_the_copy_key_holds_the_idle_seat_and_is_named_once() {
    let night = crashed_after_reservation("clgone", "lost");
    night.go("confirm");
    night.go("ready");
    held_and_named_once(&night, "cl-gone");
    held_turn_blocks_no_sweep(&night, "cl-gone-c", "account-copy-reserved");
    night.assert_held("", 1);
}

/// The seat was named once. The turn stays held, and the fleet overview goes on.
fn held_turn_blocks_no_sweep(night: &Night, channel: &str, since: &str) {
    let mut watch = night.watch(channel);
    night.until(&mut watch, "a sweep after the owner line", || {
        night.swept_after_the_owner_line(since)
    });
    watch.steps.steps(3);
    assert_eq!(night.owner_lines_after(since), 1, "{}", night.report());
}

// ---- rulings 3 and 9: only the conversation is a proof ---------------------

/// Every key landed and the composer is idle, but nothing proves the copy.
fn landed_without_proof(tag: &str, outcome: &'static str) -> Night {
    let night = Night::moved(
        tag,
        Play {
            outcome,
            ..ANSWERED
        },
    );
    let mut watch = night.watch(tag);
    night.until(&mut watch, "every key", || night.stage() == "ready");
    watch.steps.steps(5);
    night.assert_held(&format!("{TRUST_KEYS}{COPY_KEYS}"), 1);
    assert_eq!(night.seat.rig.meta_row("harness_session.main"), CARRIED);
    drop(watch);
    night
}

#[test]
fn carrylogin_landed_copy_keys_with_no_record_of_the_conversation_give_no_turn() {
    landed_without_proof("cllost", "lost");
}

#[test]
fn carrylogin_landed_copy_keys_into_a_foreign_conversation_give_no_turn() {
    let night = landed_without_proof("clother", "stranger");
    held_turn_blocks_no_sweep(&night, "cl-other-b", "account-copy-reserved");
    night.assert_held(&format!("{TRUST_KEYS}{COPY_KEYS}"), 1);
}

/// The live child is a real fork, but of another conversation.
#[test]
fn carrylogin_landed_copy_keys_into_a_fork_of_another_parent_give_no_turn() {
    let night = landed_without_proof("clfork", "foreign-fork");
    held_turn_blocks_no_sweep(&night, "cl-fork-b", "account-copy-reserved");
    night.assert_held(&format!("{TRUST_KEYS}{COPY_KEYS}"), 1);
}

/// The first Enter chose one login and the second question names another. ae
/// presses nothing more, and the turn follows once a person has answered.
#[test]
fn carrylogin_a_confirmation_for_another_login_waits_for_the_person() {
    let night = Night::moved(
        "clconfirm",
        Play {
            confirms: OTHER_LOGIN,
            ..ANSWERED
        },
    );
    let mut watch = night.watch("cl-confirm");
    night.until(&mut watch, "the second question", || {
        night.stage() == "confirm"
    });
    watch.steps.steps(5);
    let first = "account:Down\naccount:Down\naccount:Enter\n";
    let keys = format!("{TRUST_KEYS}{first}");
    night.assert_held(&keys, 1);
    assert_eq!(night.stage(), "confirm");
    assert_eq!(night.count("account-copy-failed"), 1, "{}", night.report());
    let lines = night.owner_lines_after_the_reservation();
    assert_eq!(lines, 1, "one owner line: {}", night.report());

    night.go("ready");
    night.until(&mut watch, "the turn after the person's answer", || {
        night.continued()
    });
    watch.steps.steps(3);
    night.assert_continued(COPIED);
    assert_eq!(night.keys(), keys, "ae pressed nothing more");
    let lines = night.owner_lines_after_the_reservation();
    assert_eq!(lines, 1, "no second owner line: {}", night.report());
}

/// Every key lands and Claude's record is gone.
const LOST: Play = Play {
    outcome: "lost",
    ..ANSWERED
};

/// ae's own answer ended without a proof and was journaled as failed. The next
/// cycle finds no proof either, and that says nothing to the owner yet.
fn one_failed_look(night: &Night, watch: &mut Watch) {
    night.until(watch, "the failed copy", || {
        night.count("account-copy-failed") == 1
    });
    watch.steps.step();
    night.assert_held(&format!("{TRUST_KEYS}{COPY_KEYS}"), 1);
    let named = night.owner_lines_after_the_reservation();
    assert_eq!(named, 0, "one failed look says nothing: {}", night.report());
}

/// After one failed look the record appears, or only after a `second` one, which
/// is the one that tells the owner.
fn late_record_releases_the_turn(tag: &str, second: bool) {
    let night = Night::moved(tag, LOST);
    let keys = format!("{TRUST_KEYS}{COPY_KEYS}");
    let mut watch = night.watch(tag);
    one_failed_look(&night, &mut watch);
    let lines = usize::from(second);
    if second {
        for look in ["the second failed look", "a later failed look"] {
            watch.steps.step();
            night.assert_held(&keys, 1);
            let named = night.owner_lines_after_the_reservation();
            assert_eq!(named, 1, "{look}: {}", night.report());
        }
    }

    night.publish_the_late_record();
    night.until(&mut watch, "the turn after the late proof", || {
        night.continued()
    });
    watch.steps.steps(3);
    night.assert_continued(COPIED);
    assert_eq!(night.keys(), keys, "{}", night.report());
    assert_eq!(night.count("account-copy-reserved"), 1);
    let named = night.owner_lines_after_the_reservation();
    assert_eq!(named, lines, "after the record: {}", night.report());
}

#[test]
fn carrylogin_a_late_fork_record_releases_the_held_turn_once() {
    late_record_releases_the_turn("cllaterec", true);
}

#[test]
fn carrylogin_one_failed_look_before_the_proof_tells_the_owner_nothing() {
    late_record_releases_the_turn("clonelook", false);
}

/// The failed copy is named, then a person starts Claude again on the copy: the
/// same launch and pane, a new process. The finished attempt of the old start
/// holds nothing, so only the proof decides about the turn, and the fleet
/// overview runs in both cases, alone or together with the turn.
fn restart_after_the_owner_line(tag: &str, recorded: bool) {
    let night = Night::moved(tag, LOST);
    let mut watch = night.watch(tag);
    one_failed_look(&night, &mut watch);
    let before = night.seat.rig.received().len();
    watch.steps.step();
    let named = night.owner_lines_after_the_reservation();
    assert_eq!(named, 1, "the owner line stands: {}", night.report());

    night.restart_by_hand(recorded);
    let keys = format!("{TRUST_KEYS}{COPY_KEYS}");
    if recorded {
        night.until(&mut watch, "the turn and the overview", || {
            let received = night.seat.rig.received();
            night.continued()
                && received
                    .get(before..)
                    .is_some_and(|late| late.contains(ae::watchdog::OVERVIEW_TRAILER))
        });
        watch.steps.steps(3);
        night.assert_continued(COPIED);
    } else {
        night.until(&mut watch, "a sweep after the owner line", || {
            night.swept_after_the_owner_line("account-copy-reserved")
        });
        watch.steps.steps(3);
        night.assert_held(&keys, 1);
        assert_eq!(night.seat.rig.meta_row("harness_session.main"), CARRIED);
    }
    assert_eq!(night.keys(), keys, "{}", night.report());
    assert_eq!(night.count("account-copy-reserved"), 1);
    let named = night.owner_lines_after_the_reservation();
    assert_eq!(named, 1, "no second owner line: {}", night.report());
}

#[test]
fn carrylogin_a_restart_by_hand_on_the_proven_copy_gives_the_one_turn() {
    restart_after_the_owner_line("clhand", true);
}

#[test]
fn carrylogin_a_restart_by_hand_without_a_proof_gives_no_turn_and_the_sweep_runs() {
    restart_after_the_owner_line("clhandno", false);
}

#[test]
fn carrylogin_a_trust_answer_that_opens_a_foreign_conversation_gives_no_turn() {
    let night = Night::moved(
        "clforeign",
        Play {
            stages: "trust,ready",
            outcome: "stranger",
            ..ANSWERED
        },
    );
    let mut watch = night.watch("cl-foreign");
    night.until(&mut watch, "the trust answer", || night.stage() == "ready");
    watch.steps.steps(5);
    night.assert_held(TRUST_KEYS, 0);
    drop(watch);
    held_turn_blocks_no_sweep(&night, "cl-foreign-b", "auto-trust");
    night.assert_held(TRUST_KEYS, 0);
}

// ---- ruling 5: every other prompt keeps its hold ---------------------------

/// The move is owed its turn, and a late prompt comes that ae may not answer.
fn late_prompt_is_held(tag: &str, asked: &str, play: Play, account: &str) {
    let night = Night::moved_with(tag, play, account);
    night.go(asked);
    let mut watch = night.watch(tag);
    watch.steps.steps(5);
    night.assert_held("", 0);
    assert_eq!(night.stage(), asked);
}

#[test]
fn carrylogin_a_login_outside_the_copy_list_keeps_the_late_question() {
    let play = Play {
        stages: "idle,account,confirm,ready",
        account_copy: "copy-source",
        ..ANSWERED
    };
    late_prompt_is_held("clunlisted", "account", play, &account_frame());
}

#[test]
fn carrylogin_a_selected_lasting_consent_is_never_confirmed() {
    const LASTING: &str = "Continue, and don't ask again for ";
    let lasting = ORGANIZATION.replace("❯ ", "  ").replacen(
        &format!("  {LASTING}"),
        &format!("❯ {LASTING}"),
        1,
    );
    assert_eq!(lasting.matches('❯').count(), 1, "{lasting}");
    let play = Play {
        stages: "idle,account,confirm,ready",
        ..ANSWERED
    };
    late_prompt_is_held("cllasting", "account", play, &lasting);
}

#[test]
fn carrylogin_a_late_permission_prompt_stays_the_humans() {
    let play = Play {
        stages: "idle,permission,ready",
        ..ANSWERED
    };
    late_prompt_is_held("clpermit", "permission", play, &account_frame());
}

#[test]
fn carrylogin_with_auto_trust_off_the_trust_question_stays_the_humans() {
    let night = Night::moved(
        "cltrustoff",
        Play {
            auto_trust: "off",
            ..ANSWERED
        },
    );
    let mut watch = night.watch("cl-trustoff");
    watch.steps.steps(5);
    night.assert_held("", 0);
    assert_eq!(night.count("auto-trust-reserved"), 0);
    assert_eq!(night.stage(), "trust");
}

// ---- the durable record of the copy ----------------------------------------

/// The continuation row can name the stores and the conversation of its copy.
/// A damaged field voids the whole row: a turn without a proven source is not
/// the row that was written. Rows from before the field stay readable.
#[test]
fn carrylogin_a_damaged_copy_field_voids_the_whole_continuation_row() {
    let read = |phase: &str, fate: &str, field: &str| {
        let text = format!(
            "meta_agent=true\nlaunch_id.main={NEWER}\nreseat_continuation.main={phase}:{fate}:{NEWER}{field}\n"
        );
        ae::meta::reseat_continuation(text.as_bytes())
    };
    let whole = format!(r#":["/a:x,y","implicit:/b","{CARRIED}"]"#);
    for (word, phase) in [
        ("owed", ae::meta::ContinuationPhase::Owed),
        ("claimed", ae::meta::ContinuationPhase::Claimed),
    ] {
        let row = Some(ae::meta::ReseatContinuation {
            launch: NEWER.to_owned(),
            fate: ae::meta::ContinuationFate::Carried,
            phase,
        });
        assert_eq!(read(word, "carried", ""), row, "{word}: an old row");
        assert_eq!(read(word, "carried", &whole), row, "{word}: a whole field");
    }
    assert!(read("owed", "kept", "").is_some(), "an old kept row");
    assert_eq!(
        read("owed", "kept", &whole),
        None,
        "a kept move copies nothing"
    );
    let long = "x".repeat(40_000);
    for (case, field) in [
        ("empty", ":".to_owned()),
        (
            "cut",
            r#":["/a:x,y","implicit:/b","22222222-2222"#.to_owned(),
        ),
        ("two strings", r#":["/a","/b"]"#.to_owned()),
        ("four strings", format!(r#":["/a","/b","{CARRIED}","/c"]"#)),
        ("no string", format!(r#":["/a",1,"{CARRIED}"]"#)),
        ("a relative source", format!(r#":["a","/b","{CARRIED}"]"#)),
        (
            "a relative target",
            format!(r#":["/a","implicit:b","{CARRIED}"]"#),
        ),
        ("one store twice", format!(r#":["/a","/a","{CARRIED}"]"#)),
        ("a control", format!(r#":["/a\u0007","/b","{CARRIED}"]"#)),
        ("no conversation id", r#":["/a","/b","latest"]"#.to_owned()),
        ("another spelling", format!(r#":["/a", "/b", "{CARRIED}"]"#)),
        ("too long", format!(r#":["/{long}","/b","{CARRIED}"]"#)),
        ("one more field", format!("{whole}:extra")),
    ] {
        assert_eq!(read("owed", "carried", &field), None, "{case}");
    }
}

/// The row that the real move wrote loses its copy field before the question
/// comes. Without a proven source login nobody but the human may answer it,
/// also when the rest still reads as a row from before the field.
#[test]
fn carrylogin_a_late_account_question_over_a_damaged_row_stays_the_humans() {
    for (tag, whole_field_lost) in [("clcut", false), ("clbare", true)] {
        let night = Night::moved(
            tag,
            Play {
                stages: "idle,account,confirm,ready",
                ..ANSWERED
            },
        );
        let rig = &night.seat.rig;
        let row = rig.meta_row("reseat_continuation.main");
        let bare = format!("owed:carried:{}", rig.meta_row("launch_id.main"));
        let field = row.strip_prefix(&bare).unwrap_or_default();
        assert!(
            field.starts_with(":[") && field.ends_with(&format!(r#""{CARRIED}"]"#)),
            "{tag}: the move records its copy: {row}"
        );
        let damaged = if whole_field_lost {
            bare
        } else {
            let half = field.get(..field.len() / 2).expect("plain fixture paths");
            format!("{bare}{half}")
        };
        rebind(rig, "reseat_continuation.main", &damaged);
        let meta = fs::read(rig.dir.join("meta")).expect("damaged meta");
        assert_eq!(
            ae::meta::reseat_continuation(&meta).is_some(),
            whole_field_lost,
            "{tag}: only the bare row still reads: {damaged}"
        );
        night.go("account");
        let mut watch = night.watch(tag);
        watch.steps.steps(5);
        night.assert_held("", 0);
        assert_eq!(night.stage(), "account", "{tag}");
    }
}
