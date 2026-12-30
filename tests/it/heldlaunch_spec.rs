//! What a launch does about a question on a seat's screen (slice jnarrow, rows 1 to 4 of its
//! contract): a window wide enough for the lead pair, one mark in the journal before the launch
//! ends, and ae's own answer to its own question that comes late.
//!
//! Real launches on a private tmux server. The stand-ins draw measured screens and keep every byte
//! that reaches them.

use super::super::dialogseat_live_spec::{MCP40_80, install_fakes};
use super::*;
use crate::codexfake::{self, Plan, Question};
use ae::events::Event;

const TOO_NARROW: &str = "folder trust: the pane is too narrow for the folder path, widen it; \
                          attach to answer it in the pane";
/// How the question of the measured Claude screen begins.
const CLAUDE_ASKS: &str = "Quick safety check";
/// Looks at a starting Codex before its question comes. A launch that takes the empty box for ready
/// makes two in all. The last look has eight, so only the watch before it gets to the larger number.
const LAST_LOOKS: usize = 4;
const WATCH_LOOKS: usize = 12;
/// Longer than any launch looks: only the question ends this start.
const STARTS_LONG: Duration = Duration::from_mins(1);

/// A stand-in for a Codex 0.180.0 in a folder too long for one row. It draws what the real one drew
/// in a pane of about its own width.
const LONG_FOLDER: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
system('stty raw -echo 2>/dev/null');
binmode(STDOUT, ':raw');
$| = 1;
my $columns = (split ' ', `stty size`)[1];
open(my $frame, '<:raw', '__DIR__/' . ($columns < 60 ? 'narrow' : 'wide')) or die "frame: $!";
my $screen = do { local $/; <$frame> };
$screen =~ s/\s+\z//;
$screen =~ s/\n/\r\n/g;
open(my $typed, '>:raw', '__DIR__/typed') or die "typed: $!";
print "\e[H\e[2J$screen";
while (sysread(STDIN, my $bytes, 4096)) { syswrite($typed, $bytes); }
"#;

/// Breaks the journal once the launch has written its start row, and draws the question after that.
const BREAKS_JOURNAL: &str = r#"use strict;
use warnings;
my $journal = '__JOURNAL__';
for (1 .. 1000) {
    if (open(my $rows, '<', $journal)) { local $/; last if (<$rows> // '') =~ /"session-start"/; }
    select(undef, undef, undef, 0.02);
}
rename($journal, "$journal.away") or die "journal: $!";
mkdir($journal) or die "journal: $!";
do "$ARGV[0]/vendor.pl";
die $@ if $@;
"#;

/// One lead that runs `command`, or with `pair` a lead that sleeps and a colead that runs it. The
/// settings ask for a watchdog, and nothing leaves the rig.
fn configure(rig: &Rig, command: &str, pair: bool) {
    let seats = if pair {
        "lead = idle\ncolead = asks\n\n[workspace]\nmain = lead\nworkers = colead\nlayout = lead-pair"
    } else {
        "lead = asks\n\n[workspace]\nmain = lead\nlayout = vertical"
    };
    let settings = format!(
        "[profiles]\nidle = \"sleep 600\"\nasks = \"{command}\"\n\n[roster]\n{seats}\nwatchdog = true\n\
         chat = off\nquota = off\nauto_upgrade = off\n"
    );
    assert!(std::fs::write(&rig.config, settings).is_ok(), "settings");
}

/// A lead that runs a real process named `claude`, which draws the measured settings question.
/// `script` runs in it instead of the plain stand-in when it is not empty.
fn claude_asks(rig: &Rig, script: &str) -> PathBuf {
    let root = std::fs::canonicalize(rig.scratch.path())
        .unwrap_or_else(|why| panic!("the scratch folder: {why}"));
    install_fakes(&root, MCP40_80);
    crate::warm::perl(&root.join("bin/claude"));
    let file = if script.is_empty() {
        "vendor.pl"
    } else {
        assert!(std::fs::write(root.join("first.pl"), script).is_ok());
        "first.pl"
    };
    configure(
        rig,
        &format!("{0}/bin/claude {0}/{file} {0}", root.display()),
        false,
    );
    root
}

/// A lead that runs a real process named `codex`: ae answers only in front of one live process of
/// the tool. The question names `folder` and comes when the test asks for it, else the tool is
/// ready after `starting`. The window is 200x50 on every ae, as the frames are.
fn codex_asks(rig: &Rig, folder: &Path, starting: Duration) {
    let native = rig.scratch.join("native");
    let (tool, script) = (native.join("codex"), rig.scratch.join("codex.pl"));
    assert!(
        std::fs::create_dir(&native).is_ok(),
        "a folder for the tool"
    );
    assert!(
        std::fs::copy("/usr/bin/perl", &tool).is_ok(),
        "a native tool"
    );
    crate::warm::perl(&tool);
    codexfake::install(
        &script,
        &rig.scratch,
        Plan {
            question: Question::OnAsk,
            folder: &folder.display().to_string(),
            starting,
            ..Plan::KNOWN
        },
    );
    bare_session(rig, &rig.sock, "keeper");
    let size = ["set-option", "-g", "default-size", "200x50"];
    assert!(rig.tmux(&size).0, "the size of a new session");
    configure(
        rig,
        &format!("{} {}", tool.display(), script.display()),
        false,
    );
}

/// A launch that starts no watchdog although the settings ask for one, so all rows are its own.
/// `first` goes in front of the `PATH`.
fn launch_alone(rig: &Rig, session: &str, first: Option<&Path>) -> Ended {
    let mut command = rig.launch_command_no_autostart(&["--local", session]);
    // ae reads `auto_trust` from the settings that its environment names, not from `--global`. A
    // real start names one file for both.
    command.env("CONFIG_FILE", &rig.config);
    if let Some(first) = first {
        let path = crate::cli::shadowed_path();
        command.env("PATH", format!("{}:{path}", first.display()));
    }
    let out = command
        .output()
        .unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
    let [said, warned] =
        [out.stdout, out.stderr].map(|text| String::from_utf8_lossy(&text).into_owned());
    (out.status.code(), said, warned)
}

fn records(rig: &Rig, session: &str, action: &str) -> Vec<Event> {
    std::fs::read_to_string(rig.dir(session).join("events.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| Event::parse_line(line).ok())
        .filter(|event| event.action == action)
        .collect()
}

/// The words of the newest of exactly `count` marks. Each is the watchdog's own record of `seat`.
#[track_caller]
fn marked(rig: &Rig, session: &str, seat: &str, count: usize) -> String {
    let marks = records(rig, session, "human-prompt");
    assert_eq!(marks.len(), count, "one mark for each launch: {marks:?}");
    assert!(
        marks
            .iter()
            .all(|mark| mark.actor == "watchdog" && mark.target.as_deref() == Some(seat)),
        "{marks:?}"
    );
    let newest = marks.last().and_then(|mark| mark.summary.clone());
    newest.unwrap_or_default()
}

/// `ae next` sends the person to `seat`, and says why in words that begin with `question`.
#[track_caller]
fn next_names(rig: &Rig, session: &str, seat: &str, question: &str) {
    let (code, out, err) = public(rig, &["next"]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    let line = format!("{session}  attn:blocked  rank:3  {seat}  waits at a question: {question}");
    assert!(out.starts_with(&line), "{out:?} is not {line:?}");
}

/// Row 1. tmux gives a session without a size 80x24, so a lead pair got 39 and 40 columns.
///
/// RED on `e8612405a`: `main 39 of 80x24`.
///
/// Kills: a size for the first start alone, and one that a worker's own window does not get.
#[test]
fn a_new_session_has_a_window_wide_enough_for_its_lead_pair() {
    if skip() {
        return;
    }
    let rig = Rig::idle("heldwidth");
    let session = "heldwidth";
    std::fs::write(&rig.config, SOLO_OVERRIDE_CONFIG).expect("a lead pair and a builder");
    rig.without_chat();
    for start in ["fresh", "resumed"] {
        let (code, out, err) = rig.launch(&["--local", session]);
        assert_eq!(code, Some(0), "{start}: {out}\n{err}");
        let size = "#{@ae_slot} #{pane_width} of #{window_width}x#{window_height}";
        let (_, panes) = rig.tmux(&["list-panes", "-s", "-t", session, "-F", size]);
        let width = |slot: &str| {
            let pane = panes.lines().find_map(|pane| pane.strip_prefix(slot));
            let width = pane.and_then(|pane| pane.trim().strip_suffix(" of 200x50"));
            width.map(str::to_owned)
        };
        let mut pair = [width("main "), width("worker.0 ")];
        pair.sort();
        let wanted = ["100", "99"].map(|width| Some(width.to_owned()));
        assert_eq!(pair, wanted, "{start}: {panes}");
        assert_eq!(
            width("worker.1 ").as_deref(),
            Some("200"),
            "{start}: {panes}"
        );
        if start == "fresh" {
            stop(&rig, session);
        }
    }
}

/// Control: the size is where a session starts. A person's own terminal still sets it.
#[test]
fn an_attached_terminal_still_sets_the_size_of_the_window() {
    if skip() {
        return;
    }
    let rig = Rig::idle("heldattach");
    rig.without_chat();
    let (code, out, err) = rig.launch(&["--local", "heldattach"]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    let attach = format!(
        "exec env -u TMUX tmux -S '{}' attach-session -t '=heldattach'",
        rig.sock.display()
    );
    let viewer = [
        "new-session",
        "-d",
        "-x",
        "120",
        "-y",
        "40",
        "-s",
        "viewer",
        &attach,
    ];
    assert!(rig.tmux(&viewer).0, "a person's terminal");
    observe(
        |args| rig.tmux(args),
        &[
            "display-message",
            "-p",
            "-t",
            "=heldattach:",
            "#{window_width}",
        ],
        Instant::now() + WITNESS_WAIT,
        |width| width.trim() == "120",
    );
}

/// Rows 2, 4, 5 and 6, with the watchdog that this launch starts. Its own second look is a minute away.
///
/// RED on `e8612405a`: no mark, and for that minute `ae next` says that nobody needs you.
///
/// Kills: a mark that waits for the watchdog, two marks, words that blame the version of Codex, and
/// a key into a question that ae cannot read.
#[test]
fn a_launch_marks_the_question_that_it_finds_at_once() {
    if skip() {
        return;
    }
    let rig = Rig::idle("heldmark");
    let session = "heldmark";
    let codex = rig.bin.join("codex");
    let fake = LONG_FOLDER.replace("__DIR__", &rig.scratch.display().to_string());
    for (file, text) in [
        (
            rig.scratch.join("narrow"),
            include_str!("../fixtures/codex-trust/codex-trust-longpath-0.180.0-39x23.txt"),
        ),
        (
            rig.scratch.join("wide"),
            include_str!("../fixtures/codex-trust/codex-trust-longpath-0.180.0-99x49.txt"),
        ),
        (codex.clone(), fake.as_str()),
    ] {
        std::fs::write(file, text).expect("the stand-in");
    }
    std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o755)).expect("a program");
    crate::warm::script(&codex);
    configure(&rig, &codex.display().to_string(), true);

    let (code, out, err) = rig.launch(&["--local", session]);

    assert_eq!(code, Some(0), "{out}\n{err}");
    assert_eq!(
        marked(&rig, session, "colead", 1),
        format!("Trust this folder? — press: enter continue · esc back · ⌃c quit — {TOO_NARROW}")
    );
    next_names(&rig, session, "colead", "Trust this folder?\n");
    let list = public(&rig, &["list", "--needs-attn"]).1;
    assert!(
        list.contains(" · waits at a question: Trust this folder?") && !list.contains("press:"),
        "{list}"
    );
    let brief = public(&rig, &["brief", session]).1;
    let need = brief.split_once("needs you:").map_or("", |(_, need)| need);
    assert!(
        need.contains("colead") && need.contains("Trust this folder?"),
        "{brief}"
    );
    let told = format!("Session '{session}' seat colead (worker.0) needs a human — {TOO_NARROW}");
    assert!(out.lines().any(|line| line == told), "{out}");
    let typed = std::fs::read_to_string(rig.scratch.join("typed")).expect("the stand-in drew");
    assert_eq!(typed, "", "no key reached the question");
}

/// Row 4 on a resume, whose reason was gone with the attach, and the end of the mark: a watchdog that
/// never saw the question takes it away.
///
/// RED on `e8612405a`: no mark after the first launch.
///
/// Kills: a mark for fresh launches alone, a resume that trusts the mark of an earlier start, and a
/// mark that nothing takes away.
#[test]
fn a_mark_comes_with_each_launch_and_goes_with_the_question() {
    if skip() {
        return;
    }
    let rig = Rig::idle("heldresume");
    let session = "heldresume";
    let root = claude_asks(&rig, "");
    for launch in 1..=2 {
        if launch == 2 {
            stop(&rig, session);
        }
        let (code, out, err) = launch_alone(&rig, session, None);
        assert_eq!(code, Some(0), "{out}\n{err}");
        marked(&rig, session, "lead", launch);
        next_names(&rig, session, "lead", CLAUDE_ASKS);
    }

    let idle = include_str!("../fixtures/harness-state/claude-idle-167x40.txt");
    std::fs::write(root.join("answered"), idle).expect("the screen after the answer");
    std::fs::rename(root.join("answered"), root.join("next")).expect("the answer");
    observe(
        |args| rig.tmux(args),
        &["capture-pane", "-p", "-t", session],
        Instant::now() + WITNESS_WAIT,
        |screen| screen.contains("Crunched for 16s") && !screen.contains(CLAUDE_ASKS),
    );
    let watch = ["watchdog", "start", session, "--", "--interval", "1"];
    let (code, out, err) = public(&rig, &watch);
    assert_eq!(code, Some(0), "setup: the watchdog: {out}\n{err}");
    crate::support::evidence("the end of the mark", || {
        let gone = records(&rig, session, "human-prompt-cleared");
        (gone.len() == 1)
            .then_some(())
            .ok_or_else(|| format!("{gone:?}"))
    });
    let (code, out, _) = public(&rig, &["next"]);
    assert_eq!((code, out.as_str()), (Some(1), ""), "nobody needs you");
}

/// RED on `e8612405a`: stderr says nothing, because that ae has no record to lose.
///
/// Kills: a launch that ends as failed, or without its lines, because the mark has no place.
#[test]
fn a_journal_that_takes_no_mark_stops_no_launch() {
    if skip() {
        return;
    }
    let rig = Rig::idle("heldjournal");
    let session = "heldjournal";
    let journal = rig.dir(session).join("events.jsonl");
    let breaks = BREAKS_JOURNAL.replace("__JOURNAL__", &journal.display().to_string());
    claude_asks(&rig, &breaks);

    let (code, out, err) = launch_alone(&rig, session, None);

    assert!(journal.is_dir(), "setup: the journal takes no row");
    assert_eq!(code, Some(0), "{out}\n{err}");
    for told in [
        "Session 'heldjournal' seat lead (main) needs a human — folder trust",
        "Session 'heldjournal' started.",
    ] {
        assert!(out.contains(told), "{out}");
    }
    assert!(
        err.lines()
            .any(|line| line.contains("lead") && line.contains("not recorded")),
        "stderr names the seat and the lost mark: {err}"
    );
}

/// Row 3. The question comes after the launch saw the ready box, so only its last look is left.
///
/// RED on `e8612405a`: the launch says that the seat needs a human. The watchdog answers a minute later.
///
/// Kills: a line or a mark for a question that ae answers itself.
#[test]
fn a_launch_answers_its_own_question_that_comes_late() {
    if skip() {
        return;
    }
    let rig = Rig::idle("heldown");
    let session = "heldown";
    let folder = std::fs::canonicalize(&rig.project).expect("the seat's folder");
    codex_asks(&rig, &folder, Duration::from_millis(300));
    let late = codexfake::ask_before_the_last_look(&rig.scratch);

    let (code, out, err) = launch_alone(&rig, session, Some(&late));

    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(
        rig.scratch.join("codex.ask").is_file(),
        "setup: the question came: {out}\n{err}"
    );
    assert!(!out.contains("needs a human"), "{out}\n{err}");
    assert_eq!(
        codexfake::taken(&rig.scratch),
        ["enter question", "trusted"]
    );
    assert_eq!(records(&rig, session, "auto-trust").len(), 1, "{err}");
    let marks = records(&rig, session, "human-prompt");
    assert!(marks.is_empty(), "{marks:?}");
}

/// Row 3 for a question that names another folder: ae refuses it while it waits for the seat. The
/// last look tells the person, and does not try again. The real Codex draws its empty box first and
/// asks up to 6 s later, so the question comes only behind [`WATCH_LOOKS`] at that box.
///
/// RED on `cb66a93e4`: the launch takes that box for ready, looks twice in all and tells nobody.
///
/// Kills: a watch that ends while Codex still starts and leaves the wait to the last look, a second
/// try in the same launch, and an Enter for a folder that is not the seat's.
#[test]
fn a_question_that_ae_refused_is_told_once_and_not_tried_again() {
    if skip() {
        return;
    }
    let rig = Rig::idle("heldother");
    let other = std::fs::canonicalize(rig.scratch.path()).expect("another folder");
    codex_asks(&rig, &other, STARTS_LONG);
    let late = codexfake::ask_after_looks(&rig.scratch, WATCH_LOOKS);

    let (code, out, err) = launch_alone(&rig, "heldother", Some(&late));

    assert_eq!(code, Some(0), "{out}\n{err}");
    for (words, text) in [
        ("auto_trust did not answer the trust prompt", &err),
        ("needs a human — folder trust", &out),
    ] {
        assert_eq!(text.matches(words).count(), 1, "{words}: {out}\n{err}");
    }
    let taken = codexfake::taken(&rig.scratch);
    assert!(taken.is_empty(), "no key: {taken:?}");
}

/// Row 4 with `auto_trust` off: nothing waits for the seat, so only the last look can tell the
/// person about a Codex that still starts.
///
/// RED on `cb66a93e4`: the last look takes the first empty box for ready and tells nobody.
///
/// Kills: a launch that waits for a starting Codex only where it may answer.
#[test]
fn without_auto_trust_the_last_look_waits_for_a_starting_codex() {
    if skip() {
        return;
    }
    let rig = Rig::idle("heldoff");
    let session = "heldoff";
    let folder = std::fs::canonicalize(&rig.project).expect("the seat's folder");
    codex_asks(&rig, &folder, STARTS_LONG);
    let settings = std::fs::read_to_string(&rig.config).expect("the rig's settings");
    std::fs::write(&rig.config, settings + "auto_trust = off\n").expect("the settings");
    let late = codexfake::ask_after_looks(&rig.scratch, LAST_LOOKS);

    let (code, out, err) = launch_alone(&rig, session, Some(&late));

    assert_eq!(code, Some(0), "{out}\n{err}");
    let told = "needs a human — folder trust";
    assert_eq!(out.matches(told).count(), 1, "{out}\n{err}");
    assert!(!err.contains("auto_trust"), "{err}");
    let taken = codexfake::taken(&rig.scratch);
    assert!(taken.is_empty(), "no key: {taken:?}");
    let mark = marked(&rig, session, "lead", 1);
    assert!(mark.contains("Trust this folder?"), "{mark}");
}

/// Row 4 for the line that a resume prints about another account.
///
/// RED on `e8612405a`: no mark.
///
/// Kills: a mark for the other questions alone, and the name of an account in the journal.
#[test]
fn a_seat_held_at_the_account_question_is_marked_too() {
    if skip() {
        return;
    }
    let rig = Rig::new("heldconsent", &["claude"], None);
    let session = "heldconsent";
    let settings = std::fs::read_to_string(&rig.config).expect("the rig's settings");
    let watched = "watchdog = true\nchat = off\nquota = off\n";
    let settings = settings.replace("watchdog = false\n", watched);
    assert!(
        settings.contains(watched),
        "the settings ask for a watchdog"
    );
    std::fs::write(&rig.config, settings).expect("the settings");
    consent_session_held(&rig, session);

    let (code, out, err) = launch_alone(&rig, session, None);

    assert_eq!(code, Some(3), "{out}\n{err}");
    let mark = marked(&rig, session, "lead", 1);
    assert!(
        mark.contains("stopped at the account-consent dialog") && !mark.contains("@example.com"),
        "{mark}"
    );
    let question = "This session belongs to another account";
    next_names(&rig, session, "lead", question);
}
