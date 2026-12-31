//! What a restore after a crash says about the seats that are not ready (slice `restoretell`): a
//! worker that ae holds back, a worker whose folder is gone, a start text that did not arrive, and
//! a question on the screen of a seat.
//!
//! ORACLE: the contract. A restore repeats the words of its start, each line once and in one order.
//! No expected line comes from a run of the tree under test. Each red test names what the base
//! `fdadddab9` does instead.

use super::bcrash_restore_spec::{crash_and_restore, said};
use super::{Fleet, success};
use crate::codexfake::{self, Plan, Question};
use crate::deadtool::{self, CODEX, CODEX_SAYS, DEAD};
use ae::events::Event;
use std::path::Path;
use std::time::Duration;

/// The record of a composed worker, named reader, in the slot `spawned.1`. The tests of the parser
/// call it sound. The settings of these fleets do not allow composed workers, so ae holds it back.
const COMPOSED: &str = include_str!("../../fuzz/seeds/meta_parse/compose-claude");

/// A Claude that asks about the account of its conversation, as measured.
const ASKS: &str = r#"$| = 1;
binmode(STDOUT, ':raw');
open(my $question, '<:raw', '__QUESTION__') or die "question: $!";
print "\e[H\e[2J";
while (my $row = <$question>) { $row =~ s/\n\z//; print "$row\r\n"; }
sleep 1 while 1;
"#;
const ACCOUNT: &str =
    include_str!("../fixtures/claude-copy-session/claude-2.1.354-account-team-80x24.txt");

/// What a Codex shows at its trust question, and what a person can do.
const TRUST: &str = "a prompt only the human may answer is up: \"Trust this folder?\" — press: \
                     enter continue · esc back · ⌃c quit — folder trust — attach to review and answer";

/// Add `rows` to the record of the session toy, as its spawns left them there.
fn plant(fleet: &Fleet, rows: &str) {
    let meta = fleet.dir("toy").join("meta");
    let grown =
        std::fs::read_to_string(&meta).and_then(|record| std::fs::write(&meta, record + rows));
    assert!(grown.is_ok(), "SETUP: the record: {grown:?}");
}

/// Two workers of toy that no start runs: reader of [`COMPOSED`], and dan in `slot`, whose folder is
/// gone. The answer is what a start says of reader and of dan.
pub(super) fn two_that_stay_down(fleet: &Fleet, slot: &str) -> [String; 2] {
    let gone = fleet.scratch.join("gone");
    let gone = gone.display();
    plant(
        fleet,
        &format!(
            "{COMPOSED}seat.{slot}=dan\nprofile.{slot}=idle\nagent_bin.{slot}=sleep\n\
             work_dir.{slot}={gone}\nlaunch_id.{slot}=11111111-1111-4111-8111-111111111111\n"
        ),
    );
    let word = "cc-work:claude-fable-5-2:high+mcp=none+skill=none";
    [
        format!(
            "holding reader ({word}): global config: {word}: compose is off. Run ae features \
             compose on. Stop, restore authority and resume, or retire the worker and spawn again."
        ),
        format!(
            "ae: dan is down. work_dir.{slot} is present but unusable (recorded target gone) — \
             restore the recorded path or retire the seat. After you restore {gone}, run ae @toy \
             relaunch dan."
        ),
    ]
}

/// Settings with two seats: lead, which runs `command`, and eve, a Codex whose tool ends at each
/// start. The layout leaves lead alone in its window. Nothing answers a question, and no watchdog and
/// no chat runs. The answer is what a start says of eve.
fn configure(fleet: &Fleet, command: &str) -> String {
    let ends = fleet.scratch.join("codex");
    deadtool::ends(&ends, CODEX);
    let settings = format!(
        "[profiles]\nidle = \"sleep 600\"\ntool = \"{command}\"\nends = \"{}\"\n\
         [roster]\nlead = tool\neve = ends\n\
         [workspace]\nmain = lead\nworkers = eve\nlayout = lead-solo\n\
         auto_trust = off\nwatchdog = false\nchat = off\n",
        ends.display()
    );
    let written = std::fs::create_dir(fleet.scratch.join(".claude"))
        .and_then(|()| std::fs::create_dir(fleet.scratch.join(".codex")))
        .and_then(|()| std::fs::write(fleet.home.join("config"), settings));
    assert!(written.is_ok(), "SETUP: the home of the fleet: {written:?}");
    format!(
        "ae: seat eve (worker.0) ended at its start: {CODEX_SAYS} — fix it, then run: ae @toy relaunch eve"
    )
}

/// The command of a process named `tool` that runs the perl program `script`. macOS names a script
/// after its interpreter.
fn native(fleet: &Fleet, tool: &str, script: &Path) -> String {
    let folder = fleet.scratch.join("native");
    let program = folder.join(tool);
    let made = std::fs::create_dir(&folder)
        .and_then(|()| std::fs::copy("/usr/bin/perl", &program).map(|_| ()));
    assert!(made.is_ok(), "SETUP: a program named {tool}: {made:?}");
    crate::warm::perl(&program);
    format!("{} {}", program.display(), script.display())
}

/// The pane of `slot` in toy.
fn pane_of(fleet: &Fleet, slot: &str) -> String {
    let (_, panes) = fleet.tmux(&[
        "list-panes",
        "-s",
        "-t",
        "=toy",
        "-F",
        "#{@ae_slot} #{pane_id}",
    ]);
    let mut rows = panes.lines().filter_map(|row| row.split_once(' '));
    let row = rows.find(|(owner, _)| *owner == slot);
    row.unwrap_or_else(|| panic!("no pane of {slot}: {panes}"))
        .1
        .to_owned()
}

/// Stop toy without a word in its journal, and start it again.
fn resume(fleet: &Fleet) -> std::process::Output {
    assert!(fleet.tmux(&["kill-session", "-t", "=toy"]).0, "SETUP: stop");
    fleet.run(&["--local", "toy", "--no-attach"])
}

/// lead is a Codex at its trust question. Its start text has to wait, and the answer to the question
/// does not bring it, so the person needs both lines.
///
/// RED on `fdadddab9`: the report names eve and the new conversation of lead, and nobody else.
///
/// Kills: a held worker behind all missing folders, the question above the lost text, a lost text
/// without its path, a second line for eve, whose start text did not arrive either, and seats that
/// are not ready below the seats that have ended.
#[test]
fn a_restore_names_each_seat_that_is_not_ready_in_one_order() {
    let fleet = Fleet::new("rtorder");
    let script = fleet.scratch.join("codex.pl");
    let eve = configure(&fleet, &native(&fleet, "codex", &script));
    let folder = std::fs::canonicalize(&fleet.project)
        .unwrap_or_else(|why| panic!("SETUP: the folder of lead: {why}"));
    let folder = folder.display().to_string();
    let known = Plan {
        starting: Duration::from_millis(300),
        folder: &folder,
        ..Plan::KNOWN
    };
    codexfake::install(&script, &fleet.scratch, known);
    fleet.launch("toy");
    // lead acted, so the conversation that the restore cannot find is a loss.
    let now = ae::time::Timestamp::now();
    let act = ae::state::event_line(now, "lead", "state", "working", "checking the build");
    ae::store::open(&fleet.dir("toy"))
        .append_event(&act)
        .unwrap_or_else(|why| panic!("SETUP: an act of lead: {why}"));
    let [reader, dan] = two_that_stay_down(&fleet, "spawned.2");
    let asks = Plan {
        question: Question::AfterStart,
        ..known
    };
    codexfake::install(&script, &fleet.scratch, asks);

    let report = said(&fleet, &crash_and_restore(&fleet, "toy").stdout);

    let pane = pane_of(&fleet, "main");
    let kept = fleet.dir("toy").join("undelivered.launch-main.txt");
    assert_eq!(
        report,
        [
            "ae: restoring toy",
            "ae: restored toy",
            &reader,
            &dan,
            &format!("ae: LAUNCH PROMPT NOT DELIVERED to main (pane {pane}): {TRUST}"),
            &format!("ae: the text is preserved at {}", kept.display()),
            "Session 'toy' seat lead (main) needs a human — folder trust — attach to review and answer",
            &eve,
            "Session 'toy': lead start chose a fresh conversation; no conversation id was recorded (no-id)",
        ]
    );
}

/// ae cannot say that toy is restored: lead holds at the question about its account, and the question
/// is the last line on stderr.
///
/// RED on `fdadddab9`: stderr has the last two lines and nothing about reader, dan and eve.
///
/// Kills: lines below the question, lines on stdout, where nobody reads them beside it, and a
/// question that stands twice.
#[test]
fn a_restore_that_stops_at_the_account_question_names_the_other_seats_above_it() {
    let fleet = Fleet::new("rtaccount");
    let (script, question) = (
        fleet.scratch.join("claude.pl"),
        fleet.scratch.join("question"),
    );
    let calm = std::fs::write(&script, "sleep 1 while 1;\n")
        .and_then(|()| std::fs::write(&question, ACCOUNT));
    assert!(calm.is_ok(), "SETUP: the tool of lead: {calm:?}");
    let eve = configure(&fleet, &native(&fleet, "claude", &script));
    fleet.launch("toy");
    let [reader, dan] = two_that_stay_down(&fleet, "spawned.2");
    let asks = ASKS.replace("__QUESTION__", &question.display().to_string());
    let asks = std::fs::write(&script, asks);
    assert!(asks.is_ok(), "SETUP: the question of lead: {asks:?}");

    let out = crash_and_restore(&fleet, "toy");

    let (pane, store) = (pane_of(&fleet, "main"), fleet.scratch.join(".claude"));
    assert_eq!(
        said(&fleet, &out.stderr),
        [
            "ae: starting lead (toy)".to_owned(),
            "ae: starting eve (toy)".to_owned(),
            reader,
            dan,
            eve,
            format!("Resuming session toy (dir: {})...", fleet.project.display()),
            format!(
                "Session 'toy' seat stopped at the account-consent dialog: lead (pane {pane}, slot \
                 main) from {} to tool; answer it in pane {pane}, or undo the move",
                store.display()
            ),
        ]
    );
    assert_eq!(said(&fleet, &out.stdout), ["ae: restoring toy"]);
}

/// The alerts behind the newest start row of toy, each with its writer, its seat, the slot and its
/// words, and what `ae next` says.
fn marks(fleet: &Fleet) -> (Vec<[String; 4]>, String) {
    let journal = std::fs::read_to_string(fleet.dir("toy").join("events.jsonl"))
        .unwrap_or_else(|why| panic!("the journal: {why}"));
    let start = journal.rfind("\"action\":\"session-start\"");
    let start = start.unwrap_or_else(|| panic!("SETUP: no start row: {journal}"));
    let alerts = journal[start..]
        .lines()
        .filter_map(|row| Event::parse_line(row).ok())
        .filter(|row| row.action == "alert")
        .map(|row| {
            let slot = row.target_slot.value().map(str::to_owned);
            [Some(row.actor), row.target, slot, row.summary].map(Option::unwrap_or_default)
        })
        .collect();
    let next = fleet.run(&["next"]);
    (alerts, String::from_utf8_lossy(&next.stdout).into_owned())
}

/// No setting turns the watchdog off, but this entry starts none (`AE_NO_AUTOSTART`), so each alert is
/// the start's own. A start that ae takes back marks nobody: the folder row of pat is broken, and ae
/// reads it after it has judged dan. ae holds reader back without a shell, so nothing would end a mark
/// of reader.
///
/// RED on `fdadddab9`: no alert after both starts, and `ae next` says that nobody needs attention.
///
/// Kills: a mark for a restore alone or a resume alone, one in front of the start row, one without the
/// folder or without the slot, one of a start that was taken back, and one of reader.
#[test]
fn a_worker_without_its_folder_is_marked_at_each_start() {
    let fleet = Fleet::new("rtmark");
    fleet.launch("toy");
    let [_, dan] = two_that_stay_down(&fleet, "spawned.2");
    let meta = fleet.dir("toy").join("meta");
    let sound = std::fs::read(&meta).unwrap_or_else(|why| panic!("SETUP: the record: {why}"));
    plant(
        &fleet,
        "seat.spawned.3=pat\nprofile.spawned.3=idle\nagent_bin.spawned.3=sleep\nwork_dir.spawned.3=\n",
    );
    let taken_back = resume(&fleet);
    let why = String::from_utf8_lossy(&taken_back.stderr);
    assert!(
        why.contains("ae: launch failed — rolling back 'toy'.") && why.contains(&dan),
        "SETUP: {why}"
    );
    assert_eq!(marks(&fleet), (vec![], String::new()), "{why}");
    let mended = std::fs::write(&meta, sound);
    assert!(mended.is_ok(), "SETUP: the record: {mended:?}");

    success(&fleet.run(&["--local", "toy", "--no-attach"]));
    let resumed = marks(&fleet);
    crash_and_restore(&fleet, "toy");
    let restored = marks(&fleet);

    let cause = dan.strip_prefix("ae: dan is down. ").unwrap_or_default();
    let words = format!("{DEAD}: {cause}");
    let marked = (
        vec![["watchdog", "dan", "spawned.2", &words].map(str::to_owned)],
        format!("toy  attn:dead  rank:6  dan  {words}\n"),
    );
    assert_eq!([resumed, restored], [marked.clone(), marked]);
}

/// A resume says each start and failure once and on stderr, with the lost start text
/// of a seat that has ended. Only a restore leaves that text out.
///
/// Kills: a line that moves to stdout or stands twice, and one that a start drops.
#[test]
fn a_resume_names_each_start_and_failure_once_on_stderr() {
    let fleet = Fleet::new("rtresume");
    let eve = configure(&fleet, "sleep 600");
    fleet.launch("toy");
    let [reader, dan] = two_that_stay_down(&fleet, "spawned.2");

    let out = resume(&fleet);

    success(&out);
    let (pane, kept) = (
        pane_of(&fleet, "worker.0"),
        fleet.dir("toy").join("undelivered.launch-worker.0.txt"),
    );
    let report = said(&fleet, &out.stderr);
    let stdout = said(&fleet, &out.stdout);
    assert!(
        report.iter().all(|line| !stdout.contains(line)),
        "{stdout:?}"
    );
    assert_eq!(
        report,
        [
            reader,
            dan,
            "ae: starting lead (toy)".to_owned(),
            "ae: starting eve (toy)".to_owned(),
            format!(
                "ae: LAUNCH PROMPT NOT DELIVERED to worker.0 (pane {pane}): the tool ended at its start"
            ),
            format!("ae: the text is preserved at {}", kept.display()),
            eve,
        ]
    );
}
