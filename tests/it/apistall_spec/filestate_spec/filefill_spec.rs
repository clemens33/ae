//! FROZEN ACCEPTANCE (filefill207): a Codex seat that ae RESUMED is decided by its session file,
//! although the launch marker in that file is the one of an earlier start.
//!
//! ORACLE: the ruling W1 to W4 of lead, 2 January 2027.
//! W1. The process that ae recorded for this start lives, was born for this start, and its own command
//! line holds `resume <id>` as exact separate words, with the recorded conversation as the id.
//! W2. Then the file of that conversation belongs to this start. A launch marker older than the start
//! says nothing. A foreign marker at or after the start refutes, also while the file grows.
//! W3. Without W1 everything is as before: a file without the own marker decides nothing.
//! W4. A turn that began before this process does not run.
//!
//! Each seat is a real process in a private tmux, and `ps` shows the command line that Codex 0.180.0
//! had on that day. The stamp `launch_time` is later than the birth, as each of its writers in ae
//! takes it once the tool was seen. A verdict of the file always differs from the screen here, so that
//! it has a row of its own in the store. A seat that must not be decided has one beside it that is.

use super::*;

/// A seat: its name, its command line as a word of [`COMMANDS`], the rows of its file as words of
/// [`fill`], its screen, and the verdict of its file: `ended`, `running` or `unknown`.
type Fill = [&'static str; 5];

/// Another conversation than the recorded one.
const OTHER: &str = "0199c0de-7777-7890-abcd-0000000000ff";

/// What stands between `codex` and the instructions of the seat, one argument after each `|`.
/// The seats `unstamped`, `reused` and `gone` have the right command line and a wrong record: no
/// `launch_time`, one from an hour before the process was born, and the pid of a process that ended.
const COMMANDS: &str = "
resumed|--yolo|-m|gpt-6.2-sol|resume|__ID__|-c|model_reasoning_effort=max
plain|resume|__ID__
approval|-m|gpt-6.2-sol|-a|never|resume|__ID__|-c|model_reasoning_effort=medium
options|--model=gpt-6.2-sol|-s|read-only|-a|never|resume|__ID__
unstamped|--yolo|-m|gpt-6.2-sol|resume|__ID__
reused|--yolo|-m|gpt-6.2-sol|resume|__ID__
gone|--yolo|-m|gpt-6.2-sol|resume|__ID__
fresh|--yolo|-m|gpt-6.2-sol|-c|model_reasoning_effort=max
config|--yolo|-m|gpt-6.2-sol|-c|note=then resume __ID__
long-config|--yolo|--config|note=then resume __ID__|-m|gpt-6.2-sol
joined-config|--yolo|--config=note=then resume __ID__|-m|gpt-6.2-sol
prompt|--yolo|-m|gpt-6.2-sol|please resume __ID__ now
other|--yolo|-m|gpt-6.2-sol|resume|__OTHER__
longer|--yolo|-m|gpt-6.2-sol|resume|__ID__0
last|--yolo|-m|gpt-6.2-sol|resume|--last|-c|note=__ID__
nameless|--yolo|-m|gpt-6.2-sol|resume|-c|note=__ID__
fork|--yolo|-m|gpt-6.2-sol|fork|__ID__
";

/// The file of a seat that was resumed and then had a whole turn.
const TURN: &str = "old:meta old:theirs old:b-starts old:b-ends now:a-starts now:a-ends";

/// The arguments of the command line `name` for the conversation `id`. The instructions come last:
/// they have two lines and speak of other resumes, which are no words of the command.
fn argv(name: &str, id: &str) -> Vec<String> {
    let mut lines = COMMANDS.lines().filter_map(|line| line.split_once('|'));
    let (_, rest) = lines
        .find(|line| line.0 == name)
        .expect("SETUP: a command line");
    let rest = rest.replace("__ID__", id).replace("__OTHER__", OTHER);
    let mut words = vec!["codex".to_owned()];
    words.extend(rest.split('|').map(str::to_owned));
    words.push("-c".to_owned());
    let more = "y".repeat(900);
    words.push(format!(
        "developer_instructions=\"You are a seat. Never run codex resume --last or --fork .\nThen resume {OTHER} or the work. {more}\""
    ));
    words
}

/// Start the tool of `seat` again in its pane, so that the process table shows `words`.
///
/// The tool is perl, which would read the words of Codex itself. So it starts with as many arguments
/// in exactly as many bytes, and then it writes the words over them, each with its own end.
fn start_as(rig: &Rig, seat: &Seat, words: &[String]) {
    let dir = &seat.dir;
    let (bin, script) = (dir.join("codex"), dir.join("resumed.pl"));
    let old = fs::read_to_string(dir.join("tool.pl")).expect("SETUP: the tool");
    let own = format!(
        "use strict;\n{{ open(my $argv, '<:raw', '{}/argv') or die $!; local $/; $0 = <$argv>; }}\n",
        dir.display()
    );
    let new = old.replacen("use strict;\n", &own, 1);
    assert_ne!(new, old, "SETUP: the tool takes its words");
    fs::write(&script, new).expect("SETUP: the resumed tool");
    fs::write(dir.join("argv"), words.join("\0")).expect("SETUP: its words");

    let command = format!("{} {}", bin.display(), script.display());
    let bytes: usize = words.iter().map(|word| word.len() + 1).sum();
    let short = words.len() - 3;
    let rest = bytes
        .checked_sub(command.len() + 2 * short + 2)
        .filter(|rest| *rest > 0)
        .expect("SETUP: the words of Codex are longer than the paths of the tool");
    let command = format!("exec {command}{} {}", " x".repeat(short), "x".repeat(rest));
    fs::remove_file(dir.join("ready")).expect("SETUP: the first tool was ready");
    rig.tmux(&["respawn-pane", "-k", "-t", &seat.pane, &command]);
}

/// The pid of the tool that runs in `seat` now.
fn pid_of(seat: &Seat) -> String {
    let path = seat.dir.join("ready");
    let read = || fs::read_to_string(&path).unwrap_or_default();
    wait_for("the tool of a seat", || read().ends_with('\n'));
    read().trim().to_owned()
}

/// The process table shows `words` for `pid`. The instructions are last, and `ps` may draw their
/// line break in its own way.
fn is_shown(pid: &str, words: &[String]) {
    let mut ps = helper(Path::new("/bin/ps"));
    ps.args(["-ww", "-o", "args=", "-p", pid]);
    let said = ps.output().expect("SETUP: ps").stdout;
    let said = String::from_utf8_lossy(&said);
    let want = words[..words.len() - 1].join(" ") + " developer_instructions=\"You are a seat.";
    assert!(said.trim_start().starts_with(&want), "SETUP: {said}");
}

/// One row of a session file. Beside the words of [`ROWS`]: the header of another conversation, the
/// foreign marker in a compaction and in a message of the user, and six MiB of output.
fn row(talk: &Talk, word: &str, at: &str) -> String {
    match word {
        "other-meta" => talk.line("meta", at).replace(&talk.id, OTHER),
        "quote" => talk.line("theirs", at).replace("developer", "user"),
        "replay" => {
            let text = "AE_CODEX_LAUNCH_ID=tok-of-another-launch";
            format!(
                r#"{{"timestamp":"{at}","type":"compacted","payload":{{"message":"","replacement_history":[{{"type":"message","role":"developer","content":[{{"type":"input_text","text":"{text}"}}]}}]}}}}"#
            )
        }
        "bulk" => {
            let output = "o".repeat(100_000);
            let row = format!(
                r#"{{"timestamp":"{at}","type":"response_item","payload":{{"type":"function_call_output","call_id":"c","output":"{output}"}}}}"#
            );
            (row + "\n").repeat(63).trim_end().to_owned()
        }
        word => talk.line(word, at),
    }
}

/// Write the whole file of a seat whose start has the stamp `started`. Before each word stands its
/// time: `old`, two hours before; `born`, the second before the stamp, when the process ran already;
/// `first`, the second of the stamp; `now`; or `undated`.
fn fill(talk: &Talk, rows: &str, started: i64) {
    let second = |at: i64| {
        let whole = Timestamp::from_epoch(at).to_string();
        format!("{}.000Z", whole.trim_end_matches('Z'))
    };
    let mut text = String::new();
    for word in rows.split(' ') {
        let (when, word) = word.split_once(':').expect("SETUP: a time and a row");
        let at = match when {
            "old" => stamp(SystemTime::now() - HOUR * 2),
            "born" => second(started - 1),
            "first" => second(started),
            "undated" => String::new(),
            _ => stamp(SystemTime::now()),
        };
        text.push_str(&row(talk, word, &at));
        text.push('\n');
    }
    if rows.contains("bulk") {
        let cut = text.as_bytes()[4 * 1024 * 1024 - 1];
        assert_ne!(cut, b'\n', "SETUP: a window of 4 MiB ends inside a row");
    }
    fs::write(&talk.file, text).expect("SETUP: a session file");
}

/// A session with a seat for each of `cases`, all of them started again as their command lines say.
fn resumed(tag: &str, cases: &[Fill]) -> World {
    let first = |case: &Fill| [case[0], case[3], "", "a-starts", ""];
    let world = World::new(
        tag,
        "codex",
        &cases.iter().map(first).collect::<Vec<Case>>(),
    );
    let old: Vec<String> = world.seats.iter().map(|(seat, _)| pid_of(seat)).collect();
    for ((seat, talk), case) in world.seats.iter().zip(cases) {
        start_as(&world.rig, seat, &argv(case[1], &talk.id));
    }
    let new: Vec<String> = world.seats.iter().map(|(seat, _)| pid_of(seat)).collect();
    // So the second before the stamp is not before a birth, also when `ps` shows it one second late.
    std::thread::sleep(Duration::from_millis(2100));
    let started = Timestamp::now().epoch();

    let path = world.rig.tool.dir.join("meta");
    let mut meta = fs::read_to_string(&path).expect("SETUP: the meta");
    for (at, ((_, talk), case)) in world.seats.iter().zip(cases).enumerate() {
        let slot = format!("worker.{}", at + 1);
        let launched = |pid: &str| format!("launched.{slot}={slot}:{}:{pid}\n", talk.launch);
        assert!(meta.contains(&launched(&old[at])), "SETUP: {meta}");
        if case[1] != "gone" {
            meta = meta.replace(&launched(&old[at]), &launched(&new[at]));
        }
        let stamped = match case[1] {
            "unstamped" => None,
            "reused" => Some(started - 3600),
            _ => Some(started),
        };
        if let Some(stamped) = stamped {
            writeln!(meta, "launch_time.{slot}={stamped}").expect("SETUP: a row");
        }
        fill(talk, case[2], started);
        is_shown(&new[at], &argv(case[1], &talk.id));
    }
    fs::write(&path, meta).expect("SETUP: the meta of the resumed seats");
    for (at, case) in cases.iter().enumerate() {
        world.shows(at, case[3]);
    }
    world
}

/// The files that a watchdog decides in six cycles are the ones that `cases` name, with their verdicts.
#[track_caller]
fn decides(world: &World, cases: &[Fill]) {
    world.switch(Some("on"));
    let mut watch = world.watch();
    watch.steps(5);
    let name = |slot: &str| {
        let at = slot.trim_start_matches("worker.").parse::<usize>();
        cases[at.expect("a slot of a worker") - 1][0].to_owned()
    };
    let last = world.last();
    let got: BTreeSet<_> = last
        .iter()
        .map(|[slot, file, _]| (name(slot), file.clone()))
        .collect();
    let want = cases.iter().filter(|case| case[4] != "unknown");
    let want: BTreeSet<_> = want
        .map(|case| (case[0].to_owned(), case[4].to_owned()))
        .collect();
    assert_eq!(got, want, "the seats that their files decide");
    assert_eq!(last.len(), want.len(), "each of them once");
    assert_eq!(world.counts().0, 0, "no other file agrees with its screen");
}

/// Kills: a resumed seat that the screen decides because its marker is the one of an earlier start,
/// a birth that must equal the stamp, a command line that is refused for the other options of its
/// profile or for the words of its instructions, a marker of the own start that no longer proves,
/// and a foreign marker in a compaction or in a message of the user that refutes.
#[test]
fn filefill207_a_resumed_seat_is_decided_by_its_file() {
    let cases = [
        ["ended", "resumed", TURN, "busy", "ended"],
        [
            "runs",
            "resumed",
            "old:meta old:theirs old:b-starts old:b-ends now:a-starts",
            "idle",
            "running",
        ],
        [
            "no-marker",
            "resumed",
            "old:meta now:a-starts now:a-ends",
            "busy",
            "ended",
        ],
        [
            "own-marker",
            "resumed",
            "old:meta old:theirs now:mine now:a-starts now:a-ends",
            "busy",
            "ended",
        ],
        [
            "quoted",
            "resumed",
            "old:meta old:theirs now:replay now:quote now:a-starts now:a-ends now:replay",
            "busy",
            "ended",
        ],
        ["plain", "plain", TURN, "busy", "ended"],
        ["approval", "approval", TURN, "busy", "ended"],
        ["options", "options", TURN, "busy", "ended"],
    ];
    decides(&resumed("ff-file", &cases), &cases);
}

/// Kills: a witness from words that are no `resume` of the recorded conversation, and one from a
/// process that ae did not start for this launch.
#[test]
fn filefill207_a_start_that_resumed_nothing_proves_nothing() {
    let cases = [
        ["control", "resumed", TURN, "busy", "ended"],
        ["fresh", "fresh", TURN, "busy", "unknown"],
        ["config", "config", TURN, "busy", "unknown"],
        ["long-config", "long-config", TURN, "busy", "unknown"],
        ["joined-config", "joined-config", TURN, "busy", "unknown"],
        ["prompt", "prompt", TURN, "busy", "unknown"],
        ["other", "other", TURN, "busy", "unknown"],
        ["longer", "longer", TURN, "busy", "unknown"],
        ["last", "last", TURN, "busy", "unknown"],
        ["nameless", "nameless", TURN, "busy", "unknown"],
        ["fork", "fork", TURN, "busy", "unknown"],
    ];
    decides(&resumed("ff-words", &cases), &cases);
}

/// Kills: a pid that another process has now, one that is gone, and a birth that nothing proves.
#[test]
fn filefill207_another_process_than_the_recorded_one_proves_nothing() {
    let cases = [
        ["control", "resumed", TURN, "busy", "ended"],
        ["reused", "reused", TURN, "busy", "unknown"],
        ["gone", "gone", TURN, "busy", "unknown"],
        ["unstamped", "unstamped", TURN, "busy", "unknown"],
    ];
    decides(&resumed("ff-process", &cases), &cases);
}

/// Kills: a foreign marker of this start that is passed over, one between the birth of the process
/// and the stamp that is taken for an older one, one without a time that counts as old,
/// the file of another conversation, and a turn of an earlier process that runs for ever.
#[test]
fn filefill207_a_foreign_marker_since_the_start_refutes_the_file() {
    let cases = [
        ["control", "resumed", TURN, "busy", "ended"],
        [
            "before",
            "resumed",
            "old:meta old:theirs now:theirs now:a-starts now:a-ends",
            "busy",
            "unknown",
        ],
        [
            "behind",
            "resumed",
            "old:meta old:theirs now:a-starts now:a-ends now:theirs",
            "busy",
            "unknown",
        ],
        [
            "unstamped-yet",
            "resumed",
            "old:meta born:theirs now:a-starts now:a-ends",
            "busy",
            "unknown",
        ],
        [
            "same-second",
            "resumed",
            "old:meta first:theirs now:a-starts now:a-ends",
            "busy",
            "unknown",
        ],
        [
            "undated",
            "resumed",
            "old:meta undated:theirs now:a-starts now:a-ends",
            "busy",
            "unknown",
        ],
        [
            "other-file",
            "resumed",
            "old:other-meta old:theirs now:a-starts now:a-ends",
            "busy",
            "unknown",
        ],
        [
            "old-turn",
            "resumed",
            "old:meta old:theirs old:a-starts",
            "idle",
            "unknown",
        ],
    ];
    decides(&resumed("ff-marker", &cases), &cases);
}

/// Kills: a search that ends at the first 4 MiB, a long file without a marker that is given up, and a
/// foreign marker in its last MiB that nobody reads. A new watchdog decides the same seats again.
#[test]
fn filefill207_a_long_file_decides_after_each_start_of_the_watchdog() {
    let cases = [
        [
            "old-marker",
            "resumed",
            "old:meta old:theirs old:bulk now:a-starts now:a-ends",
            "busy",
            "ended",
        ],
        [
            "no-marker",
            "resumed",
            "old:meta old:bulk now:a-starts now:a-ends",
            "busy",
            "ended",
        ],
        [
            "taken",
            "resumed",
            "old:meta old:theirs old:bulk now:theirs now:a-starts now:a-ends",
            "busy",
            "unknown",
        ],
        [
            "fresh",
            "fresh",
            "old:meta old:theirs old:bulk now:a-starts now:a-ends",
            "busy",
            "unknown",
        ],
    ];
    let world = resumed("ff-long", &cases);
    decides(&world, &cases);
    fs::remove_file(world.path()).expect("the store of the first watchdog");
    decides(&world, &cases);
}

/// Kills: a witness that outlives a foreign marker in the growth of the file, one that comes back
/// with the next turn, with a new look at the process or with a new watchdog, and a refusal that
/// reaches the seat beside it.
#[test]
fn filefill207_a_foreign_marker_in_the_growth_refutes_for_good() {
    let cases = ["lost", "kept"].map(|name| [name, "resumed", TURN, "busy", "ended"]);
    let world = resumed("ff-growth", &cases);
    world.switch(Some("on"));
    let differs = |count: usize| format!("; {count} {}", KINDS[1][3]);
    {
        let mut watch = world.watch();
        watch.steps(4);
        assert_eq!(world.counts(), (0, differs(2), 0), "both files decide");
        for (word, seats, cycles, agree, differ) in [
            ("theirs", 1, 12, 0, 2),
            ("c-starts", 2, 3, 1, 2),
            ("c-ends", 2, 12, 1, 3),
        ] {
            for (_, talk) in &world.seats[..seats] {
                talk.append(word);
            }
            watch.steps(cycles);
            assert_eq!(world.counts(), (agree, differs(differ), 0), "{word}");
        }
    }
    let mut watch = world.watch();
    watch.steps(5);
    assert_eq!(world.counts(), (1, differs(4), 0), "a new watchdog");
    let slots: Vec<String> = world.last().into_iter().map(|[slot, ..]| slot).collect();
    let lost = slots.iter().filter(|slot| *slot == "worker.1").count();
    assert_eq!(lost, 1, "only before the foreign marker: {slots:?}");
}

/// What `ae` publishes of each seat names the file as its source, also after a restart. The seat with
/// a foreign marker and the one whose window shows another conversation stay with the screen.
///
/// Kills: a witness that only the measurement reads, and one that outranks the title of the window.
#[test]
fn filefill207_the_published_state_of_a_resumed_seat_comes_from_its_file() {
    let taken = "old:meta old:theirs now:theirs now:a-starts now:a-ends";
    let cases = [
        ["kept", "resumed", TURN, "idle", "file"],
        ["taken", "resumed", taken, "idle", "screen"],
        ["away", "resumed", TURN, "idle", "screen"],
    ];
    let world = resumed("ff-state", &cases);
    let title = format!("{}...", &OTHER[..29]);
    let pane = &world.seats[2].0.pane;
    world.rig.tmux(&["select-pane", "-t", pane, "-T", &title]);
    world.switch(Some("off\nhookstate = on"));
    let path = world.rig.tool.dir.join("hookstate.json");
    for start in ["first", "second"] {
        let mut watch = world.watch();
        watch.steps(3);
        let text = fs::read_to_string(&path).expect("the published state");
        let doc = parse(text.trim()).expect("JSON");
        let seats = doc.get("seats").expect("seats");
        for (at, case) in cases.iter().enumerate() {
            let seat = seats.get(&format!("worker.{}", at + 1)).expect("a seat");
            let source = seat.get_str("source");
            assert_eq!(source, Some(case[4]), "{}, {start}: {text}", case[0]);
            assert_eq!(seat.get_str("state"), Some("ended"), "{}: {text}", case[0]);
        }
        fs::remove_file(&path).expect("the state of this watchdog");
    }
}
