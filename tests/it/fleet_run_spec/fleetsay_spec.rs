//! Acceptance of the slice fleetsay: a run introduces itself, says why a job has no answer and
//! closes with a result that a person can act on.
//!
//! ORACLE: the contract of the slice. Words for a person stand on stderr. The one line that `run`
//! prints on stdout, and every line that `status` printed before, keep their bytes.

use std::fs;
use std::path::Path;

use super::{
    AE, CLAUDE_LIMIT, Ended, HANGS, MIB, Rig, Start, byte_tree, claude, mkfifo, nap, read,
};

const GO_ON: &str = "Repeat the same command to go on: finished answers are kept";

/// The end of what Codex 0.180.0 wrote for a model that does not exist, recorded on 30 December
/// 2026. It repeats the prompt before it names the cause.
const CODEX_BAD_MODEL: &str = "OpenAI Codex v0.180.0\n--------\nmodel: gpt-9-nothere\n--------\nuser\nReply with the phrase in capital letters.\nNothing else.\n\nwarning: Model metadata for `gpt-9-nothere` not found. Defaulting to fallback metadata; this can degrade performance and cause issues.\nERROR: The 'gpt-9-nothere' model is not supported when using Codex with a ChatGPT account.\nERROR: The 'gpt-9-nothere' model is not supported when using Codex with a ChatGPT account.\n\n";
/// The same for Claude Code 2.1.358: the noise is on stderr, the cause is the result.
const CLAUDE_NOISE: &str =
    "[claude-code:unrecognized_model] {\"model\":\"claude-nothere-9\",\"query_source\":\"sdk\"}\n";
const CLAUDE_BAD_MODEL: &str = "There's an issue with the selected model (claude-nothere-9). It may not exist or you may not have access to it. Run --model to pick a different model.";

/// A run into `dir`, which may be relative to the project folder.
fn into(rig: &Rig, dir: &str, items: &str, using: &str, more: &[&str]) -> Ended {
    let mut words = vec![
        "fleet", "run", "--items", items, "--using", using, "--out", dir,
    ];
    words.extend(more);
    rig.call(&words, &[]).end()
}

fn status(rig: &Rig, dir: &str) -> Ended {
    rig.call(&["fleet", "status", dir], &[]).end()
}

/// The lines on stderr that introduce a run.
fn openings(err: &str) -> Vec<&str> {
    err.lines()
        .filter(|line| line.contains(" at a time"))
        .collect()
}

/// The rows of the jobs on stderr, in their order and without the number of seconds.
fn told(ended: &Ended) -> Vec<String> {
    let rows = ended.err.lines();
    let rows = rows.filter(|line| line.starts_with(|first: char| first.is_ascii_digit()));
    rows.map(|line| {
        let cells: Vec<&str> = line.splitn(4, ' ').collect();
        let [item, seat, state, rest] = cells[..] else {
            panic!("a row names item, seat, state and seconds: {line}");
        };
        let rest = rest.trim_start_matches(|digit: char| digit.is_ascii_digit());
        format!("{item} {seat} {state} {rest}")
    })
    .collect()
}

// ---- the prompt file and the start ----------------------------------------------------------

/// Kills: a run that pays for the same text once per item.
#[test]
fn a_prompt_without_the_item_is_refused_before_the_first_job() {
    let rig = Rig::new("fs1");
    let items = rig.list("items", &["topic-1", "topic-2"]);
    for text in ["Name one fruit.", "Name one {Item}.", "Name one { item }."] {
        let template = rig.list("noitem.txt", &[text]);
        let ended = rig.fleet(&items, "opus", &["--prompt", &template]);
        assert_eq!(ended.code, Some(2), "{text}: {ended:?}");
        let want = format!(
            "ae fleet: {template} has no {{item}}, so every job would get the same text. Write {{item}} where the line belongs\n"
        );
        assert_eq!(ended.err, want, "{text}");
        assert!(!Path::new(&rig.out()).exists(), "{text}: no DIR");
    }
    assert_eq!(rig.starts().len(), 0, "no client started");
    let template = rig.list("noitem.txt", &["Name one {item}."]);
    rig.fleet(&items, "opus", &["--prompt", &template])
        .counts(&rig.out(), [2, 0, 0, 0, 0]);
}

/// Kills: a product of items and seats without `--each`, a wrong unit of the limit, a second line.
#[test]
fn the_start_says_how_much_work_it_is() {
    let rig = Rig::new("fs2");
    let one = rig.list("one", &["topic-1"]);
    let three = rig.list("three", &["topic-1", "topic-2", "topic-3"]);
    let cases: [(&str, &str, &str, &[&str], &str); 5] = [
        (
            "each",
            &three,
            "opus,sol",
            &["--each", "--jobs", "2"],
            "3 items x 2 seats = 6 jobs, up to 2 at a time, limit 20 min per try",
        ),
        (
            "round",
            &three,
            "opus,sol",
            &[],
            "3 items = 3 jobs, shared by 2 seats, up to 4 at a time, limit 20 min per try",
        ),
        (
            "seat",
            &three,
            "opus",
            &["--timeout", "120"],
            "3 items x 1 seat = 3 jobs, up to 4 at a time, limit 2 min per try",
        ),
        (
            "lone",
            &one,
            "opus",
            &["--jobs", "1", "--timeout", "90"],
            "1 item x 1 seat = 1 job, up to 1 at a time, limit 90 s per try",
        ),
        (
            "pair",
            &one,
            "opus,sol",
            &["--each"],
            "1 item x 2 seats = 2 jobs, up to 4 at a time, limit 20 min per try",
        ),
    ];
    for (dir, items, using, more, size) in cases {
        let ended = into(&rig, dir, items, using, more);
        assert_eq!(ended.code, Some(0), "{dir}: {ended:?}");
        let want = format!("ae fleet: {size}, each in its own empty folder below {dir}/work");
        assert_eq!(openings(&ended.err), [want], "{dir}");
    }
}

/// Kills: a start line that comes with the first result.
#[test]
fn the_start_line_stands_before_the_first_job() {
    let rig = Rig::new("fs3");
    let items = rig.list("items", &["wait"]);
    rig.write(
        "plan/wait/run",
        "i=0; while [ ! -e \"$root/go\" ] && [ $i -lt 400 ]; do sleep 0.05; i=$((i + 1)); done\n",
    );
    let mut run = rig.start(&items, "opus", &[], &[]);
    run.until("the job started", || rig.started(1) == 1);
    let early = read(&run.err);
    rig.write("go", "");
    run.end().counts(&rig.out(), [1, 0, 0, 0, 0]);
    assert_eq!(openings(&early).len(), 1, "while the job runs: {early:?}");
}

#[test]
fn a_repeat_says_what_is_left_to_do() {
    let rig = Rig::new("fs4");
    let items = rig.list("items", &["topic-1", "broken", "topic-3"]);
    rig.act("plan/broken", "", "not today\n", 1);
    into(&rig, "o", &items, "opus", &[]);
    rig.forget("plan/broken");
    for left in [
        "; 2 finished answers kept, 1 to do",
        "; 3 finished answers kept, 0 to do",
    ] {
        let ended = into(&rig, "o", &items, "opus", &[]);
        assert_eq!(ended.code, Some(0), "{ended:?}");
        let want = format!(
            "ae fleet: 3 items x 1 seat = 3 jobs, up to 4 at a time, limit 20 min per try, each in its own empty folder below o/work{left}"
        );
        assert_eq!(openings(&ended.err), [want]);
    }
}

#[test]
fn the_help_of_the_run_explains_items_and_prompt() {
    let rig = Rig::new("fs5");
    let ended = rig.call(&["fleet", "run", "--help"], &[]).end();
    assert_eq!(ended.code, Some(0), "{ended:?}");
    for needle in ["one item per line", "{item}"] {
        assert!(ended.out.contains(needle), "names {needle}: {ended:?}");
    }
}

// ---- a job without an answer ----------------------------------------------------------------

/// Each failure of one seat: the row of the run and the row of `status` give the same reason and
/// the file that has all of it.
#[track_caller]
fn reasons(tag: &str, seat: &str, cases: &[(&str, &str, &str, u8, &str)]) {
    let rig = Rig::new(tag);
    let mut words = Vec::new();
    for (word, out, err, code, _) in cases {
        rig.act(&format!("plan/{word}"), out, err, *code);
        words.push(*word);
    }
    let items = rig.list("items", &words);
    let ended = into(&rig, "o", &items, seat, &["--jobs", "1"]);
    let looked = status(&rig, "o");
    let (mut rows, mut lines) = (Vec::new(), Vec::new());
    for (n, (word, _, _, _, reason)) in (1..).zip(cases) {
        rows.push(format!("{n} {seat} failed s: {reason} (o/{n}-1.err)"));
        lines.push(format!("{n} {word}"));
        lines.push(format!("  {seat} failed: {reason} (o/{n}-1.err)"));
    }
    assert_eq!(told(&ended), rows, "the rows of the run");
    let shown: Vec<&str> = looked.out.lines().skip(1).collect();
    assert_eq!(shown, lines, "the rows of status");
}

/// Kills: the last line of the whole file (half an answer), a lone `ERROR`, an empty reason, and a
/// text of ae that noise pushes away.
#[test]
fn a_failed_job_names_its_reason_and_its_file() {
    let over = "x".repeat(MIB + 1);
    let bad = "The 'gpt-9-nothere' model is not supported when using Codex with a ChatGPT account.";
    reasons(
        "fs6",
        "sol",
        &[
            ("badmodel", "", CODEX_BAD_MODEL, 1, bad),
            (
                "halfway",
                "half an answer\n",
                "error: connection lost\n",
                1,
                "connection lost",
            ),
            ("silent", "", "", 0, "no error output"),
            (
                "alone",
                "",
                "ERROR\n  the second line says it\n",
                1,
                "the second line says it",
            ),
            (
                "plain",
                "",
                "a first problem\nthe last line says it\n\n",
                1,
                "the last line says it",
            ),
            (
                "large",
                over.as_str(),
                "a late line\n",
                0,
                "stream exceeds 1 MiB",
            ),
        ],
    );
}

#[test]
fn a_failed_claude_job_names_the_words_of_its_result() {
    let result = claude(true, CLAUDE_BAD_MODEL);
    let half = claude(false, "only half of it");
    let running = "Background tasks still running after 600s; terminating.";
    let noise = format!("a harmless line\n{running}\n");
    reasons(
        "fs7",
        "opus",
        &[
            (
                "nomodel",
                result.as_str(),
                CLAUDE_NOISE,
                1,
                CLAUDE_BAD_MODEL,
            ),
            ("partial", half.as_str(), noise.as_str(), 0, running),
        ],
    );
}

/// Kills: a raw escape sequence on the terminal of a person, and a page of text in one row.
#[test]
fn a_reason_is_one_short_and_harmless_line() {
    let rig = Rig::new("fs8");
    let long = format!("the start of it {}", "wide ".repeat(200));
    rig.act(
        "plan/colour",
        "",
        "\u{1b}[31man\talarm\u{7}\u{202e} rings\u{1b}[0m\n",
        1,
    );
    rig.act("plan/long", "", &format!("{long}\n"), 1);
    let items = rig.list("items", &["colour", "long"]);
    let ended = into(&rig, "o", &items, "sol", &["--jobs", "1"]);
    let looked = status(&rig, "o");
    for text in [&ended.err, &looked.out] {
        let hidden =
            |ch: char| ch != '\n' && (ch.is_control() || ('\u{202a}'..='\u{202e}').contains(&ch));
        assert!(!text.contains(hidden), "a control character: {text:?}");
        let alarm = text.lines().find(|line| line.contains("alarm"));
        let alarm = alarm.unwrap_or_default();
        assert!(alarm.contains("rings"), "the words stay: {text:?}");
        assert!(alarm.ends_with("(o/1-1.err)"), "{text:?}");
        let row = text.lines().find(|line| line.contains("the start of it"));
        let row = row.unwrap_or_default();
        assert!(row.ends_with("… (o/2-1.err)"), "cut: {row:?}");
        // At most 200 characters of reason, and what stands around it.
        let count = row.chars().count();
        assert!((150..240).contains(&count), "{count} characters: {row:?}");
    }
    let whole = read(&rig.root.join("project/o/2-1.err"));
    assert!(whole.contains(long.trim_end()), "the file has all of it");
}

/// Kills: `tokens used` as the reason of a job that ran out of time.
#[test]
fn a_job_out_of_time_says_so() {
    let rig = Rig::new("fs9");
    rig.write(
        "plan/hang/run",
        "printf 'turn interrupted\\ntokens used\\n5,825\\n' >&2\nsleep 30\n",
    );
    let items = rig.list("items", &["hang", "topic-2"]);
    let ended = into(&rig, "o", &items, "sol", &["--jobs", "1", "--timeout", "1"]);
    let want = [
        "1 sol timeout s: time limit reached (o/1-1.err)",
        "2 sol ok s",
    ];
    assert_eq!(told(&ended), want);
    let want =
        "ok 1 failed 0 timeout 1 limit 0 skipped 0 o\n1 hang\n  sol time limit (o/1-1.err)\n";
    assert_eq!(status(&rig, "o").out, want);
}

/// Item 2 failed in the first run and is not started in the second one. Kills: the report of the
/// first run as the reason of a job that never started.
#[test]
fn a_usage_limit_is_told_apart_from_a_job_that_never_started() {
    let rig = Rig::new("fs10");
    let items = rig.list("items", &["broken", "broken"]);
    rig.act("plan/broken", "", "not today\n", 1);
    into(&rig, "o", &items, "opus", &["--jobs", "1"]);
    assert!(rig.root.join("project/o/2-1.err").exists(), "SETUP");
    rig.act("block/claude-default", &claude(true, CLAUDE_LIMIT), "", 1);
    let ended = into(&rig, "o", &items, "opus", &["--jobs", "1"]);
    let want = [
        format!("1 opus limit s: {CLAUDE_LIMIT} (o/1-1.err)"),
        "2 opus skipped s: not started, usage limit".to_owned(),
    ];
    assert_eq!(told(&ended), want);
    let want = format!(
        "ok 0 failed 0 timeout 0 limit 1 skipped 1 o\n1 broken\n  opus usage limit: {CLAUDE_LIMIT} (o/1-1.err)\n2 broken\n  opus not started, usage limit\n"
    );
    assert_eq!(status(&rig, "o").out, want);
}

/// The index names the seat of a job and not its place, so with several reports ae cannot know
/// which one belongs to it. Kills: the reason of one seat beside the name of another.
#[test]
fn status_with_each_names_a_report_only_when_it_is_the_only_one() {
    let rig = Rig::new("fs11");
    rig.act("plan/broken", "", "not today\n", 1);
    rig.act("block/codex-default", "", "error: no such account\n", 1);
    let items = rig.list("items", &["topic-1", "broken"]);
    let more = ["--each", "--jobs", "1"];
    let ended = into(&rig, "o", &items, "opus,sol,other", &more);
    let want = [
        "1 opus ok s",
        "1 sol failed s: no such account (o/1-2.err)",
        "1 other ok s",
        "2 opus failed s: not today (o/2-1.err)",
        "2 sol failed s: no such account (o/2-2.err)",
        "2 other failed s: not today (o/2-3.err)",
    ];
    assert_eq!(told(&ended), want, "the run knows the place");
    let want = "ok 2 failed 4 timeout 0 limit 0 skipped 0 o\n1 topic-1\n  sol failed: no such account (o/1-2.err)\n2 broken\n  opus failed (o/2-*.err)\n  sol failed (o/2-*.err)\n  other failed (o/2-*.err)\n";
    assert_eq!(status(&rig, "o").out, want);
}

// ---- the end --------------------------------------------------------------------------------

/// Kills: advice after a complete run, a count of items instead of jobs, and the words of the guard
/// after a normal end.
#[test]
fn the_end_counts_what_is_missing_and_names_the_way_on() {
    let rig = Rig::new("fs12");
    let last = |ended: &Ended| -> Vec<String> {
        let lines = ended.err.lines().filter(|line| line.contains("Repeat"));
        lines.map(str::to_owned).collect()
    };
    rig.act("plan/broken", "", "not today\n", 1);
    let items = rig.list("items", &["topic-1", "broken", "topic-3"]);
    let one = into(&rig, "one", &items, "opus", &[]);
    assert_eq!(
        last(&one),
        [format!("ae fleet: 1 of 3 jobs has no answer. {GO_ON}")]
    );
    let two = into(&rig, "two", &items, "opus,sol", &["--each"]);
    assert_eq!(
        last(&two),
        [format!("ae fleet: 2 of 6 jobs have no answer. {GO_ON}")]
    );
    rig.forget("plan/broken");
    let whole = into(&rig, "one", &items, "opus", &[]);
    assert_eq!((whole.code, last(&whole)), (Some(0), Vec::new()));
    for ended in [&one, &two, &whole] {
        assert!(!ended.err.contains("stopped"), "a normal end: {ended:?}");
    }
}

/// The control, green before and after: a script that reads stdout or the exit code sees no change.
#[test]
fn what_a_script_reads_keeps_its_bytes() {
    let rig = Rig::new("fs13");
    rig.act("plan/broken", "", "not today\n", 1);
    let items = rig.list("items", &["topic-1", "broken", "topic-3"]);
    let ended = into(&rig, "o", &items, "opus", &[]);
    let seconds = |out: &str| {
        let rest = out.strip_prefix("ok 2 failed 1 timeout 0 limit 0 skipped 0 ")?;
        let number = rest.strip_suffix(" seconds o\n")?;
        number.parse::<u64>().ok()
    };
    assert!(seconds(&ended.out).is_some(), "{ended:?}");
    assert_eq!(ended.code, Some(1), "{ended:?}");
    assert!(
        ended
            .err
            .lines()
            .any(|line| line.starts_with("1 opus ok ") && line.ends_with('s'))
    );
    let looked = status(&rig, "o");
    let old: Vec<&str> = looked
        .out
        .lines()
        .filter(|line| !line.starts_with("  "))
        .collect();
    let want = ["ok 2 failed 1 timeout 0 limit 0 skipped 0 o", "2 broken"];
    assert_eq!(old, want);
    assert_eq!((looked.code, looked.err.as_str()), (Some(0), ""));
}

/// Stop a run with two finished jobs and two that hang, and give the words of its guard.
fn stopped(tag: &str, signal: &str, words: &[&str], using: &str, more: &[&str]) -> Vec<String> {
    let rig = Rig::new(tag);
    let dir = rig.out();
    rig.act("plan/broken", "", "not today\n", 1);
    rig.write("plan/hang/run", HANGS);
    let items = rig.list("items", words);
    let mut run = rig.start(&items, using, more, &[]);
    let hanging = |start: &Start| words.get(start.item - 1) == Some(&"hang");
    run.until("two jobs finished and two running", || {
        let index = read(&Path::new(&dir).join("index.tsv"));
        index.matches('\n').count() == 2
            && rig.ticks() > 0
            && rig.starts().into_iter().filter(hanging).count() == 2
    });
    // The index comes before the count that the guard gets.
    nap(200);
    run.signal(signal);
    let ended = run.end();
    assert_ne!(ended.code, Some(0), "{ended:?}");
    rig.quiet();
    let lines = ended.err.lines().filter(|line| line.contains("Repeat"));
    lines.map(str::to_owned).collect()
}

/// Kills: silence after Ctrl-C, counts of the items only, and two lines for one stop.
#[test]
fn a_stopped_run_still_says_what_it_has_and_how_to_go_on() {
    let mixed = ["topic-1", "broken", "hang", "hang"];
    let want = format!(
        "ae fleet: stopped. ok 1 failed 1 timeout 0 limit 0 skipped 0 unfinished 2. {GO_ON}"
    );
    for (tag, signal) in [("fs14", "-INT"), ("fs15", "-KILL")] {
        let said = stopped(tag, signal, &mixed, "opus", &["--jobs", "2"]);
        assert_eq!(said, [want.as_str()], "{signal}");
    }
    let said = stopped(
        "fs16",
        "-TERM",
        &["topic-1", "hang"],
        "opus,sol",
        &["--each"],
    );
    let want = format!(
        "ae fleet: stopped. ok 2 failed 0 timeout 0 limit 0 skipped 0 unfinished 2. {GO_ON}"
    );
    assert_eq!(said, [want], "with --each every seat counts");
}

/// The control, green before and after: the stderr of this run is a full pipe that nobody reads.
/// Kills: a guard that writes before it ends the jobs, or that waits for its reader for ever.
#[test]
fn a_stuck_reader_keeps_no_job_and_no_guard_alive() {
    let rig = Rig::new("fs17");
    let dir = rig.out();
    let items = rig.list("items", &["hang"]);
    let pipe = rig.root.join("pipe");
    mkfifo(&pipe);
    rig.write(
        "plan/hang/run",
        &format!("yes >\"$root/pipe\" 2>/dev/null &\n{HANGS}"),
    );
    let pipe = pipe.display().to_string();
    // The shell holds the pipe open for reading and writing, so no writer ever sees its end.
    let script = "exec 3<>\"$1\"; shift; exec \"$@\" 2>&3";
    let call = [
        "-c", script, "sh", &pipe, AE, "fleet", "run", "--items", &items, "--using", "opus",
        "--out", &dir,
    ];
    let mut run = rig.spawn("/bin/sh", &call, &[]);
    run.until("the job runs", || rig.ticks() > 0);
    nap(700); // A smoke test: if `yes` fills the pipe later than this, it proves less.
    run.signal("-INT");
    let ended = run.end();
    assert_ne!(ended.code, Some(0), "{ended:?}");
    rig.quiet();
    rig.forget("plan/hang");
    rig.fleet(&items, "opus", &[]).completed(&dir, 1);
}

/// Kills: a job of a stopped run that is told as failed or as never started.
#[test]
fn status_says_no_result_yet_for_a_job_without_a_record() {
    let rig = Rig::new("fs18");
    rig.write("plan/hang/run", HANGS);
    let items = rig.list("items", &["hang", "topic-2"]);
    let call = [
        "fleet",
        "run",
        "--items",
        &items,
        "--using",
        "opus,sol,other",
        "--each",
        "--jobs",
        "1",
        "--out",
        "each",
    ];
    let mut each = rig.call(&call, &[]);
    each.until("the first job runs", || rig.ticks() > 0);
    let want = "ok 0 failed 0 timeout 0 limit 0 skipped 0 each\n1 hang\n  3 no result yet\n2 topic-2\n  3 no result yet\n";
    let during = status(&rig, "each");
    each.signal("-TERM");
    each.end();
    let after = status(&rig, "each");
    assert_eq!(during.out, want, "while it runs");
    assert_eq!(after.out, want, "after it was stopped");

    rig.act("plan/hang", "", "not today\n", 1);
    assert!(fs::remove_file(rig.root.join("plan/hang/run")).is_ok());
    rig.write("plan/topic-2/run", HANGS);
    assert!(fs::remove_file(rig.root.join("ticks")).is_ok());
    let call = [
        "fleet", "run", "--items", &items, "--using", "opus", "--jobs", "1", "--out", "single",
    ];
    let mut single = rig.call(&call, &[]);
    single.until("the second job runs", || rig.ticks() > 0);
    single.signal("-TERM");
    single.end();
    let want = "ok 0 failed 1 timeout 0 limit 0 skipped 0 single\n1 hang\n  opus failed: not today (single/1-1.err)\n2 topic-2\n  no result yet\n";
    assert_eq!(status(&rig, "single").out, want);
}

// ---- the folder -----------------------------------------------------------------------------

/// Kills: one text for three causes, a wrong first difference, and `items` for a change of the
/// prompt.
#[test]
fn a_folder_of_other_work_names_what_changed() {
    let rig = Rig::new("fs19");
    let items = rig.list("items", &["topic-1", "topic-2", "topic-3"]);
    let longer = rig.list("longer", &["topic-1", "topic-2", "topic-3", "topic-4"]);
    let other = rig.list("other", &["topic-1", "topic-9", "topic-3"]);
    let shorter = rig.list("shorter", &["topic-1", "topic-2"]);
    let template = rig.list("template", &["Look at {item}."]);
    let first = into(&rig, "o", &items, "opus,sol", &[]);
    assert_eq!(first.code, Some(0), "SETUP: {first:?}");
    let project = rig.root.join("project/o");
    let before = byte_tree(&project);
    let prompted: &[&str] = &["--prompt", &template];
    let split = "Take a new --out, or a file with only the new items";
    let cases: [(&str, &str, &[&str], String); 8] = [
        (
            &longer,
            "opus,sol",
            &[],
            format!("the items changed from item 4 on (3 before, 4 now). {split}"),
        ),
        (
            &other,
            "opus,sol",
            &[],
            format!("the items changed from item 2 on (3 before, 3 now). {split}"),
        ),
        (
            &shorter,
            "opus,sol",
            &[],
            format!("the items changed from item 3 on (3 before, 2 now). {split}"),
        ),
        (
            &items,
            "opus,sol",
            prompted,
            "the prompt or the seats changed. Take a new --out".to_owned(),
        ),
        (
            &items,
            "sol,opus",
            &[],
            "the prompt or the seats changed. Take a new --out".to_owned(),
        ),
        (
            &items,
            "opus,sol",
            &["--each"],
            "the prompt or the seats changed. Take a new --out".to_owned(),
        ),
        (
            &longer,
            "opus,sol",
            prompted,
            "the items changed from item 4 on (3 before, 4 now) and the prompt or the seats changed. Take a new --out".to_owned(),
        ),
        (
            &shorter,
            "opus",
            &[],
            "the items changed from item 3 on (3 before, 2 now) and the prompt or the seats changed. Take a new --out".to_owned(),
        ),
    ];
    for (list, using, more, why) in cases {
        let ended = into(&rig, "o", list, using, more);
        assert_eq!(
            ended.err,
            format!("ae fleet: o: {why}\n"),
            "{using} {more:?}"
        );
        assert_eq!(ended.code, Some(1), "{ended:?}");
    }
    assert_eq!(rig.starts().len(), 3, "no client started");
    assert_eq!(byte_tree(&project), before, "the folder stays as it is");
}

#[test]
fn a_second_start_says_that_a_run_is_still_active() {
    let rig = Rig::new("fs20");
    let items = rig.list("items", &["wait"]);
    rig.write(
        "plan/wait/run",
        "i=0; while [ ! -e \"$root/go\" ] && [ $i -lt 400 ]; do sleep 0.05; i=$((i + 1)); done\n",
    );
    let call = [
        "fleet", "run", "--items", &items, "--using", "opus", "--out", "o",
    ];
    let mut first = rig.call(&call, &[]);
    first.until("the job started", || rig.started(1) == 1);
    let second = rig.call(&call, &[]).end();
    rig.write("go", "");
    assert_eq!(first.end().code, Some(0));
    let want = "ae fleet: o: a run is still active in this folder. See ae fleet status o\n";
    assert_eq!((second.code, second.err.as_str()), (Some(1), want));
    assert_eq!(rig.starts().len(), 1, "the second run started nothing");
}

/// Kills: a parent that ae creates in silence, and the last folder named as the missing one.
#[test]
fn a_missing_parent_folder_is_named() {
    let rig = Rig::new("fs21");
    let items = rig.list("items", &["topic-1"]);
    let absolute = rig.path("gone/out");
    let gone = rig.path("gone");
    for (dir, parent) in [
        ("a/b", "a"),
        ("a/b/c", "a/b"),
        (absolute.as_str(), gone.as_str()),
    ] {
        let ended = into(&rig, dir, &items, "opus", &[]);
        let want = format!(
            "ae fleet: {dir}: the folder {parent} does not exist. ae creates only the last folder\n"
        );
        assert_eq!((ended.code, ended.err.as_str()), (Some(1), want.as_str()));
    }
    assert!(!rig.root.join("project/a").exists(), "nothing was created");
    assert!(!Path::new(&gone).exists(), "nothing was created");
    assert_eq!(rig.starts().len(), 0, "no client started");
    // The last folder alone is created, relative to the caller's folder.
    assert!(fs::create_dir(rig.root.join("project/a")).is_ok());
    let ended = into(&rig, "a/b", &items, "opus", &[]);
    assert_eq!(ended.code, Some(0), "{ended:?}");
}

// ---- from the product review ----------------------------------------------------------------

/// A client may print its error as JSON over several lines, or end with a rule or a bell. Kills:
/// `}`, `{` or nothing as the reason.
#[test]
fn a_reason_has_a_word_in_it() {
    reasons(
        "fs22",
        "sol",
        &[
            (
                "pretty",
                "",
                "request failed\n{\n  \"code\": 400\n}\n",
                1,
                "\"code\": 400",
            ),
            (
                "nested",
                "",
                "ERROR: {\n  \"message\": \"model not found\"\n}\n",
                1,
                "\"message\": \"model not found\"",
            ),
            ("ruled", "", "the cause\n--------\n", 1, "the cause"),
            ("bell", "", "the cause\n\u{7}\n", 1, "the cause"),
        ],
    );
}

/// The control, green before and after: the reader of stderr is gone before the run starts. Kills:
/// a start line that stops a run because nobody can read it.
#[test]
fn a_run_goes_on_when_nobody_reads_its_words() {
    let rig = Rig::new("fs23");
    let dir = rig.out();
    let items = rig.list("items", &["topic-1", "broken"]);
    rig.act("plan/broken", "", "not today\n", 1);
    let pipe = rig.root.join("pipe");
    mkfifo(&pipe);
    let pipe = pipe.display().to_string();
    let script = "exec 3<>\"$1\" 4>\"$1\" 3<&-; shift; exec \"$@\" 2>&4";
    let call = [
        "-c", script, "sh", &pipe, AE, "fleet", "run", "--items", &items, "--using", "opus",
        "--out", &dir,
    ];
    let ended = rig.spawn("/bin/sh", &call, &[]).end();
    ended.counts(&dir, [1, 1, 0, 0, 0]);
}
