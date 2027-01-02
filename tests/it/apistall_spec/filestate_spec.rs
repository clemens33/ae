//! FROZEN ACCEPTANCE (filestate): with `[features] filestate = on` the watchdog reads the end of the
//! newest turn from the session file of Claude and of Codex, compares it with the screen and counts.
//! Nothing else reads it. The rig is the one of `tests/it/apistall_spec.rs`.
//!
//! ORACLE: the contract with the rulings of lead on `.local/journey/filestate.md`, 30 December 2026.
//! The rows have the shapes of Claude 2.1.358 and Codex 0.180.0 as measured on that day.
//! A pair of verdicts counts ONCE: when both sides stood for two cycles, and again only after one of
//! them changed. A summary, a local and a shell command of Claude start no turn, and an interruption
//! ends one. A failed Codex turn still counts as ended here. Every doubt is `unknown`, which is in no total.

use super::*;
use crate::cli::helper;
use ae::harness_state::{HarnessState, classify};
use ae::json::{Value, parse};
use ae::tool::ToolKind;
use std::time::SystemTime;

/// Stands in every text of the user, of the model, of an error and in a path.
const SECRET: &str = "marzipan";
const HOUR: Duration = Duration::from_hours(1);
const CLAUDE: &str = "2.1.358";
const CODEX: &str = "0.180.0";
const GROK: &str = "1.0.122";
/// The name of a second turn, as Claude and its module write one.
const SECOND_PROMPT: &str = "00000000-0000-4000-8000-0000000000b2";
/// The most bytes that the store may have.
const CAP: usize = 64 * 1024;

/// The end of a good turn as Claude draws it. Only the second row proves that the turn is over.
const DONE: &str = "⏺ Done.\n\n✻ Brewed for 3s · done 4:48 PM";

/// A disagreement as the last word of a [`Case`]: the verdict of the file, the one of the screen, and
/// its name in the store and in `ae doctor`.
const KINDS: [[&str; 4]; 4] = [
    ["running", "running", "idle", "file running/screen idle"],
    ["ended", "ended", "busy", "file ended/screen busy"],
    ["fails", "failed", "idle", "file failed/screen none"],
    ["hidden", "ended", "failed", "file none/screen failed"],
];

/// A seat: its name, its screen, what is wrong with its file, the rows of the file as words of
/// [`ROWS`], and what ae must count: `agree`, one of [`KINDS`], `unknown`, or `blind` for a failure
/// on the screen that a Codex file never names. Wrong can be: all is `old`er than the running tool,
/// the last row is `cut`, a `twin` in another session has the same conversation, a `double` of the
/// file, the tool works `elsewhere`, a `foreign` launch went on in the rollout or wrote it `alone`.
type Case = [&'static str; 5];

/// The rows of the session files: a word, the type of its row, and the rest of its message or payload.
/// Claude writes a row for each block of an answer, with the stop reason of the whole. So the row
/// `text` has no tool call, but its message goes on with one.
const ROWS: &str = r#"
user|user|"content":"read the plan __S__"},"promptSource":"typed"
end|assistant|"stop_reason":"end_turn","content":[{"type":"text","text":"__S__"}]}
text|assistant|"stop_reason":"tool_use","content":[{"type":"text","text":"__S__"}]}
call|assistant|"stop_reason":"tool_use","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"__S__"}}]}
named|user|"content":"go on __S__"},"promptId":"__NAMED__"
result|user|"content":[{"type":"tool_result","tool_use_id":"t1","content":"__S__"}]}
fail|assistant|"model":"<synthetic>","stop_reason":"stop_sequence","content":[{"type":"text","text":"API Error: 529 __S__"}]},"isApiErrorMessage":true,"error":"server_error"
summary|user|"content":"The session goes on. __S__"},"isCompactSummary":true
command|user|"content":"<command-name>/model</command-name>"}
clear|user|"content":"<command-name>/clear</command-name>"}
ls|user|"content":"<bash-input>ls</bash-input>"}
output|user|"content":"<local-command-stdout>__S__</local-command-stdout>"}
shell|user|"content":"<bash-input>ls __S__</bash-input>"}
stop|user|"content":[{"type":"text","text":"[Request interrupted by user]"}]}
meta|session_meta|"id":"__ID__","cwd":"/__S__","cli_version":"0.180.0"
mine|response_item|"type":"message","role":"developer","content":[{"type":"input_text","text":"AE_CODEX_LAUNCH_ID=__LAUNCH__"}]
theirs|response_item|"type":"message","role":"developer","content":[{"type":"input_text","text":"AE_CODEX_LAUNCH_ID=tok-of-another-launch"}]
a-starts|event_msg|"type":"task_started","turn_id":"a","root_turn_id":"a","turn_attribution":{"turn_id":"a","parent_turn_id":null,"root_turn_id":"a"}
b-starts|event_msg|"type":"task_started","turn_id":"b","root_turn_id":"b","turn_attribution":{"turn_id":"b","parent_turn_id":null,"root_turn_id":"b"}
b-below-a|event_msg|"type":"task_started","turn_id":"b","root_turn_id":"a","turn_attribution":{"turn_id":"b","parent_turn_id":"a","root_turn_id":"a"}
a-ends|event_msg|"type":"task_complete","turn_id":"a","root_turn_id":"a","last_agent_message":"__S__"
b-ends|event_msg|"type":"task_complete","turn_id":"b","root_turn_id":"a","last_agent_message":"__S__"
c-starts|event_msg|"type":"task_started","turn_id":"c","root_turn_id":"c","turn_attribution":{"turn_id":"c","parent_turn_id":null,"root_turn_id":"c"}
c-ends|event_msg|"type":"task_complete","turn_id":"c","root_turn_id":"c","last_agent_message":"__S__"
aborts|event_msg|"type":"turn_aborted","turn_id":null,"reason":"interrupted"
"#;

/// The session file of one seat.
pub(crate) struct Talk {
    client: &'static str,
    pub(crate) id: String,
    /// The launch id of the seat.
    pub(crate) launch: String,
    pub(crate) file: PathBuf,
}

/// This time as the tools write it.
fn stamp(at: SystemTime) -> String {
    let at = at.duration_since(SystemTime::UNIX_EPOCH).expect("a time");
    let whole = Timestamp::from_epoch(i64::try_from(at.as_secs()).expect("seconds")).to_string();
    format!("{}.{:03}Z", whole.trim_end_matches('Z'), at.subsec_millis())
}

impl Talk {
    /// The conversation of the seat number `at`. An id of Codex holds the time when it began.
    pub(crate) fn new(
        client: &'static str,
        at: usize,
        name: &str,
        home: &Path,
        root: &Path,
    ) -> Self {
        let mut id = format!("0199c0de-7777-4890-abcd-0000000000{at:02}");
        let mut file = format!("projects/{}/{id}.jsonl", ae::carry::project_key(root));
        if client == "codex" {
            let born = SystemTime::UNIX_EPOCH.elapsed().expect("a time");
            let hex = format!("{:012x}", born.as_millis());
            let now = stamp(SystemTime::now());
            id = format!("{}-{}-7da2-b14e-2f2efe68f5{at:02}", &hex[..8], &hex[8..]);
            let (day, time) = (now[..10].replace('-', "/"), now[..19].replace(':', "-"));
            file = format!("sessions/{day}/rollout-{time}-{id}.jsonl");
        }
        Self {
            client,
            id,
            launch: format!("tok-{name}"),
            file: home.join(file),
        }
    }

    /// The row of [`ROWS`] that `word` names, written at `at`. `child-` makes it one of a subagent.
    fn line(&self, word: &str, at: &str) -> String {
        let name = word.trim_start_matches("child-");
        let mut rows = ROWS.lines().filter_map(|row| row.split_once('|'));
        let (_, row) = rows.find(|row| row.0 == name).expect("SETUP: a known row");
        let (kind, rest) = row.split_once('|').expect("SETUP: a type");
        let side = name != word;
        let row = if self.client == "codex" {
            format!(r#"{{"timestamp":"{at}","type":"{kind}","payload":{{{rest}}}}}"#)
        } else {
            format!(
                r#"{{"isSidechain":{side},"type":"{kind}","message":{{"role":"{kind}",{rest},"uuid":"00000000-0000-4000-8000-000000000001","timestamp":"{at}","cwd":"/__S__","sessionId":"__ID__","version":"{CLAUDE}"}}"#
            )
        };
        let row = row.replace("__S__", SECRET).replace("__ID__", &self.id);
        let row = row.replace("__NAMED__", SECOND_PROMPT);
        row.replace("__LAUNCH__", &self.launch)
    }

    /// One more row of the kind `word`, written now.
    pub(crate) fn append(&self, word: &str) {
        let row = self.line(word, &stamp(SystemTime::now()));
        let mut file = fs::File::options().append(true).open(&self.file);
        let file = file.as_mut().expect("SETUP: the session file");
        writeln!(file, "{row}").expect("SETUP: one more row");
    }

    /// Write the whole file: what every file of the client begins with, and then the rows of `words`.
    pub(crate) fn write(&self, wrong: &str, words: &str) {
        let head = match wrong {
            _ if self.client == "claude" => "",
            "alone" => "meta theirs ",
            "foreign" => "meta mine theirs ",
            _ => "meta mine ",
        };
        let ago = if wrong == "old" { HOUR } else { Duration::ZERO };
        let then = SystemTime::now() - ago;
        let (words, at) = (format!("{head}{words}"), stamp(then));
        let rows: Vec<String> = words.split(' ').map(|word| self.line(word, &at)).collect();
        let last = if wrong == "cut" { "" } else { "\n" };
        fs::create_dir_all(self.file.parent().expect("a folder")).expect("SETUP: a folder");
        fs::write(&self.file, rows.join("\n") + last).expect("SETUP: a session file");
        let file = fs::File::options().write(true).open(&self.file);
        file.and_then(|file| file.set_modified(then))
            .expect("SETUP: the time of the file");
    }
}

/// Claude's own record of its running process, as `ae::forkid` reads it.
fn process_record(pid: &str, work_dir: &Path, id: &str) -> String {
    let cwd = work_dir.display();
    let (domain, born) = if cfg!(target_os = "linux") {
        let line = fs::read_to_string(format!("/proc/{pid}/stat")).expect("SETUP: a process");
        let fields = line.rsplit_once(") ").expect("SETUP: its fields").1;
        let born = fields.split(' ').nth(19).expect("SETUP: its start");
        ("linux::pid:[4026531836]", born.to_owned())
    } else {
        let mut ps = helper(Path::new("/bin/ps"));
        ps.args(["-p", pid, "-o", "lstart="]).env("LC_ALL", "C");
        let said = ps.env("TZ", "UTC0").output().expect("SETUP: ps").stdout;
        ("darwin", String::from_utf8_lossy(&said).trim().to_owned())
    };
    format!(
        r#"{{"pid":{pid},"procStart":"{born}","pidDomain":"{domain}","kind":"interactive","cwd":"{cwd}","sessionId":"{id}"}}"#
    )
}

fn number(value: Option<&Value>) -> usize {
    value.map_or(0, |value| value.render().parse().expect("a whole number"))
}

fn version(client: &str) -> &'static str {
    match client {
        "codex" => CODEX,
        "grok" => GROK,
        _ => CLAUDE,
    }
}

/// A session with one seat of `client` for each case, on the slots `worker.1` and up.
struct World {
    rig: Rig,
    client: &'static str,
    seats: Vec<(Seat, Talk)>,
}

impl World {
    fn new(tag: &str, client: &'static str, cases: &[Case]) -> Self {
        let slots: Vec<String> = (1..=cases.len()).map(|at| format!("worker.{at}")).collect();
        let both = slots.iter().zip(cases);
        let list: Vec<_> = both.map(|(at, case)| (&**at, case[0], client)).collect();
        let (rig, made) = session(tag, &list);
        let root = fs::canonicalize(&rig.root).expect("SETUP: the root");
        let home = root.join(format!("{client}-home"));
        let account = home.display();
        fs::create_dir_all(home.join("sessions")).expect("SETUP: the account");
        fs::create_dir_all(home.join("projects/other")).expect("SETUP: a second folder");
        let path = rig.tool.dir.join("meta");
        let mut meta = fs::read_to_string(&path).expect("SETUP: the meta");
        writeln!(meta, "work_dir={}", root.display()).expect("SETUP: a row");
        let mut seats = Vec::new();
        for (at, (seat, &[name, _, wrong, words, _])) in made.into_iter().zip(cases).enumerate() {
            let slot = &slots[at];
            let pid = fs::read_to_string(seat.dir.join("ready")).expect("SETUP: the tool");
            let pid = pid.trim();
            let talk = Talk::new(client, at, name, &home, &root);
            let (id, launch, version) = (&talk.id, &talk.launch, version(client));
            writeln!(
                meta,
                "harness_session.{slot}={id}\nconfig_home.{slot}={account}\n\
                 version.{slot}={version}\nlaunched.{slot}={slot}:{launch}:{pid}\n\
                 launched_model.{slot}=fable\nlaunched_effort.{slot}=-"
            )
            .expect("SETUP: the rows of a seat");
            talk.write(wrong, words);
            if wrong == "double" {
                let other = home.join(format!("projects/other/{id}.jsonl"));
                fs::copy(&talk.file, other).expect("SETUP: a copy");
            }
            if wrong == "twin" {
                let more = format!("harness_session.main={id}\nconfig_home.main={account}\n");
                beside(&rig, "another", "chief", &more);
            }
            seats.push((seat, talk));
        }
        fs::write(&path, meta).expect("SETUP: the meta of the seats");
        let world = Self { rig, client, seats };
        for (at, case) in cases.iter().enumerate() {
            world.shows(at, case[1]);
            world.works_in(at, case[2] == "elsewhere");
        }
        world
    }

    /// The running Claude of the seat number `at` works in the recorded conversation or `elsewhere`.
    fn works_in(&self, at: usize, elsewhere: bool) {
        let (seat, talk) = &self.seats[at];
        if self.client == "claude" {
            let pid = fs::read_to_string(seat.dir.join("ready")).expect("SETUP: the tool");
            let root = fs::canonicalize(&self.rig.root).expect("SETUP: the root");
            let other = if elsewhere { "0199c0df" } else { "0199c0de" };
            let id = talk.id.replace("0199c0de", other);
            let record = process_record(pid.trim(), &root, &id);
            let file = root.join(format!("claude-home/sessions/{}.json", pid.trim()));
            fs::write(file, record).expect("SETUP: the record of the process");
        }
    }

    fn switch(&self, value: Option<&str>) {
        let path = self.rig.root.join("config");
        let old = fs::read_to_string(&path).expect("SETUP: the config");
        let kept = old.split("[features]").next().unwrap_or_default();
        let row = value.map(|value| format!("[features]\nfilestate = {value}\n"));
        fs::write(&path, kept.to_owned() + &row.unwrap_or_default()).expect("SETUP: the switch");
    }

    /// The seat number `at` has this screen, and ae's own readers of a screen agree. A failure of
    /// Claude keeps a hint in the box, so its frame is neither idle nor busy.
    fn shows(&self, at: usize, screen: &str) {
        let (seat, client) = (&self.seats[at].0, self.client);
        let _ = fs::remove_file(seat.dir.join("busy"));
        match screen {
            "idle" if client == "claude" => seat.shows(&turn(client, DONE), ""),
            "idle" => seat.is_well(),
            "busy" => {
                seat.write("busy", "");
                seat.shows(&turn(client, "The first part."), "");
            }
            _ => seat.shows(&turn(client, &error(client)), RESEND),
        }
        let drawn = seat.screen(&self.rig);
        let read = match classify(&drawn, ToolKind::from_binary_name(client)) {
            HarnessState::Busy => "busy",
            _ if api_failure(&drawn, client).is_some() => "failed",
            HarnessState::Idle => "idle",
            _ => "nothing",
        };
        assert_eq!(read, screen, "SETUP: {}: {}", seat.name, drawn.trim_end());
    }

    fn watch(&self) -> Watchdog {
        watchdog(&self.rig, &self.rig.tool.dir, "1")
    }

    fn path(&self) -> PathBuf {
        self.rig.tool.dir.join("filestate.json")
    }

    /// The store: a small private file without a word of a turn or a path.
    #[track_caller]
    fn store(&self) -> Value {
        let path = self.path();
        let node = fs::symlink_metadata(&path).expect("a store beside the meta");
        assert!(node.file_type().is_file(), "a regular file");
        assert_eq!(node.permissions().mode() & 0o777, 0o600, "private");
        let text = fs::read_to_string(&path).expect("the store is text");
        assert!(text.len() <= CAP, "{} bytes", text.len());
        let root = self.rig.root.display().to_string();
        for word in [SECRET, "API Error", ".jsonl", root.as_str()] {
            assert!(!text.contains(word), "{word}: {text}");
        }
        let store = parse(&text).unwrap_or_else(|why| panic!("JSON: {why:?}: {text}"));
        assert_eq!(number(store.get("version")), 1, "{text}");
        store
    }

    /// Agreements, disagreements in the words of `ae doctor`, and failures that no file names.
    #[track_caller]
    fn counts(&self) -> (usize, String, usize) {
        let store = self.store();
        let of = store.get("clients").and_then(|all| all.get(self.client));
        let of = of.and_then(|all| all.get(version(self.client)));
        let of = of.unwrap_or_else(|| panic!("no counts: {}", store.render()));
        let kinds = KINDS.iter().filter_map(|[.., name]| {
            let count = number(of.get("disagree")?.get(name));
            (count > 0).then(|| format!("; {count} {name}"))
        });
        let (agree, blind) = (number(of.get("agree")), number(of.get("blind")));
        (agree, kinds.collect(), blind)
    }

    /// The disagreements that the store keeps: slot, file, screen.
    #[track_caller]
    fn last(&self) -> Vec<[String; 3]> {
        let store = self.store();
        let read = |row: &Value| {
            let cells = ["slot", "file", "screen", "ts", "client", "row"];
            let cells = cells.map(|key| row.get_str(key).unwrap_or_default().to_owned());
            let is_short = |text: &String| (1..=40).contains(&text.len());
            assert!(cells.iter().all(is_short), "{}", row.render());
            let [slot, file, screen, _, client, _] = cells;
            assert_eq!(client, self.client);
            [slot, file, screen]
        };
        match store.get("last") {
            Some(Value::Arr(rows)) => rows.iter().map(read).collect(),
            _ => panic!("a list: {}", store.render()),
        }
    }

    /// The lines of `ae doctor` about the file and the screen.
    fn doctor(&self) -> Vec<String> {
        let mut doctor = private(ae(), &self.rig, None);
        doctor.arg(ae::cli::DOCTOR).arg("--global");
        doctor.arg(self.rig.root.join("config"));
        let said = doctor.output().expect("doctor runs");
        let text = String::from_utf8_lossy(&said.stdout).into_owned();
        let own = |line: &str| Some(line[line.find("file and screen")?..].trim_end().to_owned());
        text.lines().filter_map(own).collect()
    }
}

/// Six cycles over all `cases` at once: each settled pair is counted one time, and `ae doctor` says
/// the same numbers.
fn judge(tag: &str, client: &'static str, cases: &[Case]) {
    let world = World::new(tag, client, cases);
    world.switch(Some("on"));
    let mut watch = world.watch();
    watch.steps(5);

    let count = |word: &str| cases.iter().filter(|case| case[4] == word).count();
    let (agree, blind) = (count("agree"), count("blind"));
    let (mut pairs, mut kinds) = (Vec::new(), String::new());
    for [word, file, screen, name] in KINDS {
        for (at, _) in cases.iter().enumerate().filter(|(_, case)| case[4] == word) {
            pairs.push([format!("worker.{}", at + 1).as_str(), file, screen].map(str::to_owned));
        }
        if count(word) > 0 {
            write!(kinds, "; {} {name}", count(word)).expect("a kind");
        }
    }
    let mut last = world.last();
    last.sort();
    pairs.sort();
    assert_eq!(last, pairs, "worker.1 is the first of {cases:?}");
    assert_eq!(world.counts(), (agree, kinds.clone(), blind));
    let (total, version) = (agree + pairs.len(), version(client));
    let never = ["", "; screen failed 1 times, which a codex file never says"][blind];
    let line = format!("file and screen agree {agree} of {total} times ({client} {version})");
    assert_eq!(world.doctor(), [line + &kinds + never]);
}

/// Kills: a tool call or a subagent's end taken for an end, an answered error that stays, the file of
/// another seat or start, a cut row read as an end, a summary or a command taken for a turn, and an
/// interrupted turn that runs for ever.
#[test]
fn a_claude_file_says_how_its_newest_turn_stands() {
    let cases = [
        ["done", "idle", "", "user end", "agree"],
        ["runs", "busy", "", "user", "agree"],
        ["asks", "idle", "", "user end user", "running"],
        ["speaks", "idle", "", "user text", "running"],
        ["calls", "idle", "", "user call", "running"],
        ["reads", "idle", "", "user call result", "running"],
        ["spoke", "busy", "", "user end", "ended"],
        ["child-ends", "idle", "", "user call child-end", "running"],
        ["child-asks", "idle", "", "user end child-user", "agree"],
        ["child-fails", "busy", "", "user call child-fail", "agree"],
        ["fails", "idle", "", "user fail", "fails"],
        ["failed", "failed", "", "user fail", "agree"],
        ["cured", "idle", "", "user fail user end", "agree"],
        ["again", "busy", "", "user fail user", "agree"],
        ["hidden", "failed", "", "user end", "hidden"],
        ["compact", "idle", "", "user end summary", "agree"],
        ["command", "idle", "", "user end command output", "agree"],
        ["shell", "idle", "", "user end shell", "agree"],
        ["stopped", "idle", "", "user text stop", "agree"],
        ["cut", "busy", "cut", "user end", "unknown"],
        ["old", "idle", "old", "user call", "unknown"],
        ["twin", "idle", "twin", "user", "unknown"],
        ["double", "idle", "double", "user", "unknown"],
        ["elsewhere", "idle", "elsewhere", "user", "unknown"],
    ];
    judge("fs-claude", "claude", &cases);
}

/// Kills: the end of a child turn that closes the turn of the root, an abort without an id that is
/// passed over, a rollout of another launch, and a failure on the screen that counts against Codex.
#[test]
fn a_codex_file_says_how_its_newest_turn_stands() {
    let below = "a-starts b-below-a b-ends";
    let cases = [
        ["done", "idle", "", "a-starts a-ends", "agree"],
        ["runs", "busy", "", "a-starts", "agree"],
        ["asks", "idle", "", "a-starts a-ends b-starts", "running"],
        ["spoke", "busy", "", "a-starts a-ends", "ended"],
        ["stopped", "busy", "", "a-starts aborts", "ended"],
        ["child", "idle", "", below, "running"],
        ["failed", "failed", "", "a-starts a-ends", "blind"],
        ["cut", "busy", "cut", "a-starts a-ends", "unknown"],
        ["old", "idle", "old", "a-starts", "unknown"],
        ["alone", "idle", "alone", "a-starts", "unknown"],
        ["foreign", "idle", "foreign", "a-starts", "unknown"],
    ];
    judge("fs-codex", "codex", &cases);
}

/// One Claude seat whose turn ended.
const SEAT: [Case; 1] = [["builder", "idle", "", "user end", "agree"]];

/// Kills: a slow cycle of either side that counts, a standing pair that counts in each cycle, and a
/// pair that never counts again.
#[test]
fn a_pair_counts_once_when_both_sides_stand() {
    let world = World::new("fs-settled", "claude", &SEAT);
    world.switch(Some("on"));
    let (mut watch, mut words) = (world.watch(), "user end".to_owned());
    for (change, cycles, agree, differ, why) in [
        ("", 3, 1, 0, "a standing pair counts once"),
        ("user", 1, 1, 0, "the screen is one cycle late at the start"),
        ("busy", 3, 2, 0, "both say that the turn runs"),
        ("end", 1, 2, 0, "the screen is one cycle late at the end"),
        ("idle", 3, 3, 0, "both say that it ended"),
        ("user", 1, 3, 0, "one cycle is no disagreement"),
        ("", 1, 3, 1, "two cycles are one"),
        ("", 3, 3, 1, "and it counts once"),
        ("end", 2, 4, 1, "the file ended too"),
        ("user", 2, 4, 2, "after a change it counts again"),
    ] {
        match change {
            "" => {}
            "busy" | "idle" => world.shows(0, change),
            row => {
                words = format!("{words} {row}");
                world.seats[0].1.write("", &words);
            }
        }
        watch.steps(cycles);
        let kinds = (differ > 0).then(|| format!("; {differ} {}", KINDS[0][3]));
        let counts = (agree, kinds.unwrap_or_default(), 0);
        assert_eq!(world.counts(), counts, "{why}");
        assert_eq!(world.last().len(), differ, "{why}");
    }
}

/// Kills: a proof of the file that is made once for each start. The tool goes on in a conversation that
/// ae does not record, so the old file stands still while the screen moves.
#[test]
fn a_file_that_the_running_tool_has_left_counts_nothing() {
    let world = World::new("fs-left", "claude", &SEAT);
    world.switch(Some("on"));
    let mut watch = world.watch();
    watch.steps(3);
    assert_eq!(world.counts(), (1, String::new(), 0), "SETUP: it counts");
    world.works_in(0, true);
    for screen in ["busy", "idle"] {
        world.shows(0, screen);
        watch.steps(3);
        assert_eq!(world.counts(), (1, String::new(), 0), "{screen}");
    }
}

/// Kills: a proof that outlives the marker of another launch in a small rollout that was proved before.
/// Nobody takes over the second seat, so its next turn counts.
#[test]
fn a_rollout_that_another_launch_took_over_counts_nothing_more() {
    let cases = ["lost", "kept"].map(|name| [name, "idle", "", "a-starts a-ends", "agree"]);
    let world = World::new("fs-taken", "codex", &cases);
    world.switch(Some("on"));
    let mut watch = world.watch();
    watch.steps(3);
    assert_eq!(world.counts(), (2, String::new(), 0), "SETUP: both count");
    for (word, seats, agree, differ) in [
        ("theirs", 1, 2, 0),
        ("a-starts", 2, 2, 1),
        ("a-ends", 2, 3, 1),
    ] {
        for (_, talk) in &world.seats[..seats] {
            let file = fs::File::options().append(true).open(&talk.file);
            let row = talk.line(word, &stamp(SystemTime::now())) + "\n";
            file.and_then(|mut file| file.write_all(row.as_bytes()))
                .expect("SETUP: one more row");
        }
        watch.steps(2);
        let kinds = (differ > 0).then(|| format!("; {differ} {}", KINDS[0][3]));
        let counts = (agree, kinds.unwrap_or_default(), 0);
        assert_eq!(world.counts(), counts, "{word}");
    }
    assert_eq!(world.last(), [["worker.2", "running", "idle"]]);
}

/// What a person and the other parts of ae see after five cycles of ten awake minutes. The file of
/// the first seat says `failed` over an idle screen, and the one of the second `ended` over an error.
fn seen(tag: &str, value: &str) -> (Vec<String>, String, BTreeSet<String>) {
    let cases = [
        ["quill", "idle", "", "user fail", "fails"],
        ["inkpot", "failed", "", "user end", "hidden"],
    ];
    let world = World::new(tag, "claude", &cases);
    world.switch(Some(value));
    let (rig, dir) = (&world.rig, &world.rig.tool.dir);
    let mut watch = watchdog(rig, dir, TEN_MINUTES);
    watch.steps(5);
    drop(watch);
    if value == "on" {
        assert_eq!(
            world.counts().1.matches(';').count(),
            2,
            "both files were read"
        );
    }
    let (quill, inkpot) = (&world.seats[0].0, &world.seats[1].0);
    quill.is_untouched("the file alone moves nothing");
    let tries = inkpot.goes_on().len();
    assert!(tries > 0, "SETUP: the error on the screen gets its turn");

    let plain = |text: &str| {
        let mut text = text.replace(&rig.home, "S");
        text.retain(|ch| !ch.is_ascii_digit());
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let rows = journal(dir).into_iter();
    let mut said: Vec<_> = rows
        .map(|row| format!("{} {} {:?}", row.actor, row.action, row.target))
        .collect();
    said.push(format!("{tries} tries"));
    let mut list = private(ae(), rig, None);
    let list = list.arg("list").output().expect("the list");
    let files = fs::read_dir(dir).expect("the session").flatten();
    let files = files.map(|file| plain(&file.file_name().to_string_lossy()));
    let files = files.filter(|name| name != "filestate.json").collect();
    (said, plain(&String::from_utf8_lossy(&list.stdout)), files)
}

/// Kills: every reader of the verdict beside the counter and `ae doctor`.
#[test]
fn nothing_else_changes_with_the_switch() {
    assert_eq!(seen("fs-with", "on"), seen("fs-sans", "off"));
}

/// Kills: a store, a line or a changed byte while the switch is off, and a switch that another word
/// turns on.
#[test]
fn off_leaves_no_store_and_no_line() {
    let world = World::new("fs-off", "claude", &SEAT);
    let runs = |value: Option<&str>, words: &str| {
        world.switch(value);
        let mut watch = world.watch();
        world.seats[0].1.write("", words);
        watch.steps(3);
        world.doctor().len()
    };
    for value in [None, Some("off"), Some("ON"), Some("yes")] {
        assert_eq!(runs(value, "user end"), 0, "{value:?}");
        assert!(!world.path().exists(), "{value:?}");
    }
    assert_eq!(runs(Some("on"), "user end"), 1);
    assert_eq!(world.counts().0, 1);
    let before = fs::read(world.path()).expect("the store");
    assert_eq!(runs(Some("off"), "user"), 0, "off again");
    assert_eq!(fs::read(world.path()).expect("the store"), before);
}

/// A whole store with 900 agreements and 50 disagreements of the slot `worker.9`.
fn full_store() -> String {
    let row = r#"{"ts":"2026-12-30T10:00:00Z","slot":"worker.9","client":"claude","file":"running","screen":"idle","row":"user"}"#;
    let (last, kind) = ([row; 50].join(","), KINDS[0][3]);
    format!(
        r#"{{"version":1,"clients":{{"claude":{{"{CLAUDE}":{{"agree":900,"blind":0,"unknown":{{}},"disagree":{{"{kind}":50}}}}}}}},"last":[{last}]}}"#
    )
}

/// Kills: a store that grows without end or forgets at a restart, one that a damaged or foreign file
/// stops, and one that reads or writes through a link.
#[test]
fn the_store_is_bounded_and_a_damaged_one_starts_again() {
    let world = World::new("fs-store", "claude", &SEAT);
    world.switch(Some("on"));
    let (path, talk) = (world.path(), &world.seats[0].1);
    let place = |text: &str| {
        fs::write(&path, text).expect("SETUP: a store");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("SETUP: private");
    };
    // The turn ends or starts under a new watchdog, so there is something to count.
    let settles = |words: &str| {
        let mut watch = world.watch();
        talk.write("", words);
        watch.steps(4);
    };
    let (whole, victim) = (full_store(), world.rig.root.join("victim"));
    place(&whole);
    settles("user");
    let last = world.last();
    assert_eq!(last.len(), 50, "the last 50");
    assert_eq!(last.iter().filter(|row| row[0] == "worker.9").count(), 49);
    assert_eq!(last[49][0], "worker.1", "the newest is the last one");
    assert!(world.counts().0 >= 900, "a restart forgets nothing");

    for (why, text) in [
        ("cut", whole[..whole.len() / 2].to_owned()),
        (
            "of version 2",
            whole.replace(r#""version":1"#, r#""version":2"#),
        ),
        ("too big", whole.clone() + &" ".repeat(CAP)),
        ("not ours", "agree = 900\n".to_owned()),
        ("a link", whole.clone()),
    ] {
        place(&text);
        if why == "a link" {
            fs::rename(&path, &victim).expect("SETUP: a file of somebody else");
            symlink(&victim, &path).expect("SETUP: a link to it");
        }
        settles("user end");
        let agree = world.counts().0;
        assert!((1..900).contains(&agree), "{why}: {agree}");
        settles("user");
    }
    assert_eq!(fs::read_to_string(&victim).expect("the file"), whole);

    // A store that cannot be written stops no cycle: each step below has to end.
    fs::remove_file(&path).expect("SETUP: no store");
    fs::create_dir(&path).expect("SETUP: a folder in its place");
    fs::write(path.join("kept"), "").expect("SETUP: a folder that is not empty");
    settles("user end");
    assert!(path.join("kept").exists(), "nothing of others is removed");
}

#[test]
fn hookstate165_codex_rollouts_feed_the_watchdog_without_a_hook() -> std::io::Result<()> {
    let cases = [
        ["runs", "busy", "", "a-starts", "running"],
        ["done", "idle", "", "a-starts a-ends", "ended"],
        ["failed", "idle", "", "a-starts a-ends", "failed"],
        ["foreign", "idle", "foreign", "a-starts", "ended"],
        ["approval", "idle", "", "a-starts", "asks"],
        ["unseen", "idle", "", "a-starts", "running"],
    ];
    let world = World::new("hs-cx", "codex", &cases);
    let path = &world.seats[2].1.file;
    let body = fs::read_to_string(path)?;
    let limit = r#""error":{"codex_error_info":"usage_limit_exceeded","message":"marzipan"}"#;
    let message = format!(r#""last_agent_message":"{SECRET}""#);
    fs::write(path, body.replace(&message, limit))?;
    let question = "  Would you like to run the following command?\n\n  Environment: local\n\n  $ touch test\n\n› 1. Yes, proceed (y)\n\n  Press enter to confirm or esc to cancel";
    for (i, bottom) in [(4, question), (5, "unclear")] {
        let seat = &world.seats[i].0;
        seat.write("bottom", bottom);
        seat.shows("", "");
    }
    world.switch(Some("off\nhookstate = on"));
    let mut watch = world.watch();
    watch.steps(2);
    assert!(!world.path().exists());
    let path = world.rig.tool.dir.join("hookstate.json");
    let text = fs::read_to_string(&path)?;
    assert!(!text.contains(SECRET));
    let doc = parse(text.trim()).expect("hook state");
    let seats = doc.get("seats").expect("seats");
    for (i, case) in cases.iter().enumerate() {
        let row = seats.get(&format!("worker.{}", i + 1)).expect("seat");
        let source = if matches!(i, 3 | 4) { "screen" } else { "file" };
        assert_eq!(row.get_str("source"), Some(source), "{text}");
        assert_eq!(row.get_str("state"), Some(case[4]), "{text}");
        assert!(row.get("record").is_none());
    }
    let mut list = private(ae(), &world.rig, None);
    let out = list.arg("list").arg("--json").output()?;
    let list = parse(String::from_utf8_lossy(&out.stdout).trim()).expect("list");
    let Some(Value::Arr(sessions)) = list.get("sessions") else {
        panic!("{list}")
    };
    let Some(Value::Arr(agents)) = sessions[0].get("agents") else {
        panic!("{list}")
    };
    for (name, source) in [("failed", "file"), ("foreign", "screen")] {
        let agent = agents.iter().find(|row| row.get_str("name") == Some(name));
        assert_eq!(agent.and_then(|a| a.get_str("state_source")), Some(source));
    }
    let at = number(doc.get("at"));
    let since = number(seats.get("worker.6").expect("unseen").get("unseen_since"));
    assert!(since > 0 && since <= at);
    for (age, visible) in [(59_000, false), (61_000, true)] {
        let data = doc.render().replace(
            &format!(r#""unseen_since":{since}"#),
            &format!(r#""unseen_since":{}"#, at - age),
        );
        fs::write(&path, data)?;
        if visible {
            watch.step();
            assert!(fs::read_to_string(&path)?.contains(&(at - age).to_string()));
        }
        let mut check = private(ae(), &world.rig, None);
        check.arg("doctor").arg("--global");
        let out = check.arg(world.rig.root.join("config")).output()?;
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(said.contains("hook state file: agree"), "{said}");
        assert!(!said.contains("worker.1 has no record"), "{said}");
        let line = "worker.6 reads running from its file and its screen is unknown";
        assert_eq!(said.contains(line), visible, "{said}");
    }
    let seat = &world.seats[5].0;
    fs::remove_file(seat.dir.join("bottom"))?;
    seat.is_well();
    watch.step();
    assert!(!fs::read_to_string(path)?.contains("unseen_since"));
    Ok(())
}

#[test]
fn askhold165_h8_only_the_titled_thread_can_hold_the_first_idle_look() {
    let cases = [
        ["same", "idle", "", "a-starts", "running"],
        ["away", "idle", "", "a-starts", "running"],
    ];
    let world = World::new("ah-thread", "codex", &cases);
    world.switch(Some("off\nhookstate = on"));
    let rig = &world.rig;
    let dir = &rig.tool.dir;
    let title = format!("{}...", &world.seats[0].1.id[..29]);
    let now = Timestamp::now().epoch();
    let ts = Timestamp::from_epoch(now - 300);
    let at = Timestamp::from_epoch(now - 10);
    for (i, (seat, _)) in world.seats.iter().enumerate() {
        let name = &seat.name;
        let slot = i + 1;
        let id = if i == 0 {
            &title
        } else {
            "0199c0de-7777-4890-abcd-00000..."
        };
        rig.tmux(&["select-pane", "-t", &seat.pane, "-T", id]);
        writes(
            dir,
            &format!(
                r#"{{"ts":"{ts}","actor":"{name}","actor_slot":"worker.{slot}","actor_session":"{}","action":"state","ref":"working","quiet_until":"{at}","summary":"building"}}"#,
                rig.home
            ),
        );
    }
    let mut watch = world.watch();
    // Booking spends the one wake attempt even when the subsequent paste is refused.
    let booked = |name| rows(dir, "quiet-expired", name).len();
    let check = |expected| {
        assert_eq!(
            (booked("same"), booked("away")),
            expected,
            "{}",
            fs::read_to_string(rig.root.join("watch.err")).unwrap_or_default()
        );
    };
    check((0, 1));
    watch.steps(1);
    check((1, 1));
}

#[test]
fn asklimit165_l3_l5_a_codex_limit_needs_two_looks_in_its_own_thread() -> std::io::Result<()> {
    let cases = [
        ["here", "idle", "", "a-starts a-ends", "failed"],
        ["away", "idle", "", "a-starts a-ends", "failed"],
    ];
    let world = World::new("al-title", "codex", &cases);
    world.switch(Some("off\nhookstate = on"));
    let rig = &world.rig;
    let dir = &rig.tool.dir;
    for (i, (seat, talk)) in world.seats.iter().enumerate() {
        let body = fs::read_to_string(&talk.file)?;
        let error = r#""error":{"codex_error_info":"usage_limit_exceeded","message":"marzipan"}"#;
        let message = format!(r#""last_agent_message":"{SECRET}""#);
        fs::write(&talk.file, body.replace(&message, error))?;
        let title = if i == 0 {
            &talk.id
        } else {
            "0199c0de-7777-4890-abcd-000000000001"
        };
        let title = format!("{}...", &title[..29]);
        rig.tmux(&["select-pane", "-t", &seat.pane, "-T", &title]);
    }
    let check = |expected| {
        let events = journal(dir);
        let lines: Vec<_> = events
            .iter()
            .filter(|row| {
                row.action == "chat"
                    && row
                        .reference
                        .as_deref()
                        .is_some_and(|key| key.starts_with("limit:"))
            })
            .collect();
        assert_eq!(rows(dir, "limit", "here").len(), expected, "{events:?}");
        assert_eq!(lines.len(), expected, "{events:?}");
        for row in lines {
            let line = row.summary.as_deref().expect("owner message");
            assert!(
                line.contains("here") && line.contains("Codex usage limit"),
                "{line}"
            );
            assert!(
                !line.contains("away") && !line.contains("marzipan"),
                "{line}"
            );
        }
        assert!(rows(dir, "limit", "away").is_empty());
    };
    let mut watch = world.watch();
    check(0);
    watch.step();
    check(1);
    watch.steps(2);
    check(1);
    assert!(rows(dir, "alert-cleared", "here").is_empty());
    world.seats[0].1.write("", "a-starts a-ends b-starts");
    world.shows(0, "busy");
    watch.steps(2);
    assert!(rows(dir, "alert-cleared", "here").iter().any(|e| {
        e.summary
            .as_deref()
            .is_some_and(|word| word.contains("usage limit cleared"))
    }));
    check(1);
    Ok(())
}

// ---- paircount179: the counts of the hook state compare the file and the screen of one moment ----
//
// ORACLE: brief `paircount179` with its change of 08:08Z. A count compares what was read beside the
// screen, and the later read is for display. A source that no other source answers is no count. A
// difference that still stands at the next look writes one row `hook-difference` into the journal,
// once for each time it comes, and the owner hears nothing of it. `hookstate.json` is version 2 and
// keeps no list; an older one reads as empty.

/// The action of the journal row of a difference that lasts.
const HS_DIFFERENCE: &str = "hook-difference";
/// The sources of the counts, in the order of their rank.
const HS_SOURCES: [&str; 3] = ["hook", "file", "screen"];

impl World {
    fn hooked(&self) {
        self.switch(Some("off\nhookstate = on"));
    }

    fn hs_path(&self) -> PathBuf {
        self.rig.tool.dir.join("hookstate.json")
    }

    /// `hookstate.json`: a small private file without a word of a turn, a conversation id, a path or
    /// a list.
    #[track_caller]
    fn hs_read(&self) -> Value {
        let path = self.hs_path();
        let node = fs::symlink_metadata(&path).expect("a published state");
        assert!(node.file_type().is_file(), "a regular file");
        assert_eq!(node.permissions().mode() & 0o777, 0o600, "private");
        let text = fs::read_to_string(&path).expect("the state is text");
        assert!(text.len() <= CAP, "{} bytes", text.len());
        self.hs_is_private(&text);
        let doc = parse(text.trim()).unwrap_or_else(|why| panic!("JSON: {why:?}: {text}"));
        assert_eq!(number(doc.get("v")), 2, "{text}");
        assert!(doc.get("last").is_none(), "no list: {text}");
        doc
    }

    #[track_caller]
    fn hs_is_private(&self, text: &str) {
        let root = self.rig.root.display().to_string();
        let ids = self.seats.iter().map(|(_, talk)| talk.id.as_str());
        for word in [SECRET, ".jsonl", root.as_str()].into_iter().chain(ids) {
            assert!(!text.contains(word), "{word}: {text}");
        }
    }

    /// The agreements and disagreements of `source`.
    #[track_caller]
    fn hs_count(&self, source: &str) -> (usize, usize) {
        let doc = self.hs_read();
        let of = doc.get("counts").and_then(|counts| counts.get(source));
        let of = of.unwrap_or_else(|| panic!("no counts of {source}: {}", doc.render()));
        (number(of.get("agree")), number(of.get("disagree")))
    }

    /// The summaries of the journal rows of differences that lasted, sorted.
    #[track_caller]
    fn hs_rows(&self) -> Vec<String> {
        let dir = &self.rig.tool.dir;
        let text = fs::read_to_string(dir.join("events.jsonl")).unwrap_or_default();
        for line in text.lines().filter(|line| line.contains(HS_DIFFERENCE)) {
            self.hs_is_private(line);
        }
        let mut rows = journal(dir);
        rows.retain(|row| row.action == HS_DIFFERENCE);
        let mut said: Vec<String> = rows
            .into_iter()
            .map(|row| {
                assert_eq!(row.actor, "watchdog", "{row:?}");
                assert_eq!(row.target.as_deref().unwrap_or_default(), "", "{row:?}");
                row.summary.unwrap_or_default()
            })
            .collect();
        said.sort();
        said
    }

    /// The lines of `ae doctor` about the hook state.
    fn hs_doctor(&self) -> Vec<String> {
        let mut doctor = private(ae(), &self.rig, None);
        doctor.arg(ae::cli::DOCTOR).arg("--global");
        doctor.arg(self.rig.root.join("config"));
        let said = doctor.output().expect("doctor runs");
        let text = String::from_utf8_lossy(&said.stdout).into_owned();
        let own = |line: &str| Some(line[line.find("hook state")?..].trim_end().to_owned());
        text.lines().filter_map(own).collect()
    }

    /// The activity clock of the session in `ae list --json`, and whether it wants a person.
    #[track_caller]
    fn hs_listed(&self) -> (Option<usize>, bool) {
        let mut list = private(ae(), &self.rig, None);
        let out = list.args(["list", "--json"]).output().expect("list runs");
        let list = parse(String::from_utf8_lossy(&out.stdout).trim()).expect("list");
        let Some(Value::Arr(sessions)) = list.get("sessions") else {
            panic!("{}", list.render())
        };
        let own = &sessions[0];
        let clock = own.get("last_active_epoch");
        let clock = clock.and_then(|clock| clock.render().parse().ok());
        let wanted = own.get("needs_attention") == Some(&Value::Bool(true));
        (clock, wanted)
    }

    /// The seat number `at` runs ae's module: its launch gets an id that can name a record folder.
    fn hs_module(&self, at: usize) -> PathBuf {
        let (slot, name) = (format!("worker.{}", at + 1), &self.seats[at].0.name);
        let launch = format!("7c9e6679-7425-40de-944b-e07fc1f90a{at:02}");
        let dir = &self.rig.tool.dir;
        let meta = fs::read_to_string(dir.join("meta")).expect("SETUP: the meta");
        let meta = meta.replace(&format!("tok-{name}"), &launch);
        fs::write(dir.join("meta"), meta).expect("SETUP: the launch of a module");
        let folder = dir.join("hookstate").join(format!("{slot}.{launch}"));
        fs::create_dir_all(&folder).expect("SETUP: the record folder");
        folder.join("state")
    }

    /// What the module of the seat number `at` records now: the phase of its turn `prompt`, and
    /// the class of a failed one.
    fn hs_record(&self, at: usize, phase: &str, class: &str, prompt: &str) -> String {
        let (seat, talk) = &self.seats[at];
        let pid = fs::read_to_string(seat.dir.join("ready")).expect("SETUP: the tool");
        let (pid, id) = (pid.trim(), &talk.id);
        let now = SystemTime::UNIX_EPOCH
            .elapsed()
            .expect("a time")
            .as_millis();
        format!(
            r#"{{"v":1,"n":1,"pid":{pid},"session":"{id}","prompt":"{prompt}","phase":"{phase}","class":"{class}","at":{now}}}"#
        )
    }
}

/// Each count line of `ae doctor` and each line that it had before; no line of a pair.
#[track_caller]
fn hs_only_counts(said: &[String]) {
    for line in said {
        let old = line.contains(": agree ")
            || line.contains("has no record of its module")
            || line.contains("its screen is unknown");
        assert!(old, "counts only: {said:?}");
    }
}

/// Kills: a count of the file or the record that a cycle read after its own delivery, a row for it,
/// and a published state that no longer shows the later read.
#[test]
fn paircount179_a_turn_that_a_delivery_starts_is_no_difference() {
    let cases = [
        ["reader", "idle", "", "user end", ""],
        ["module", "idle", "old", "user end", ""],
    ];
    let world = World::new("pc-deliver", "claude", &cases);
    world.hooked();
    let path = world.rig.tool.dir.join("meta");
    let meta = fs::read_to_string(&path).expect("SETUP: the meta");
    fs::write(&path, meta + "idle_nudge_secs=1\n").expect("SETUP: an early nudge");
    let record = world.hs_module(1);
    fs::write(&record, world.hs_record(1, "ended", "", "")).expect("SETUP: a record");
    // The first look counts one agreement. The nudge comes with the second look.
    let mut watch = world.watch();
    let talk = &world.seats[0].1;
    // A whole turn of another name ran since then, so that the second look has its own pair.
    talk.append("named");
    talk.append("end");
    let fresh = world.hs_record(1, "ended", "", SECOND_PROMPT);
    fs::write(&record, fresh).expect("SETUP: a record");
    // The nudge is due after one second of idle time, which the watchdog counts in whole seconds.
    // On a fast host the second look would come within the second of the first one.
    std::thread::sleep(Duration::from_millis(1100));
    // At the delivery each client starts a turn, before the cycle reads again.
    let row = talk.line("user", &stamp(SystemTime::now()));
    let moves = format!("row\t{}\t{row}", talk.file.display());
    let next = world.hs_record(1, "running", "", "");
    let second = format!("file\t{}\t{next}", record.display());
    for (at, moves) in [(0, moves), (1, second)] {
        world.seats[at].0.write("at_submit", &moves);
        world.seats[at].0.write("answer", DONE);
    }
    watch.step();
    let doc = world.hs_read();
    for (at, (seat, _)) in world.seats.iter().enumerate() {
        assert!(
            !seat.turns().is_empty(),
            "SETUP: the nudge of {}",
            seat.name
        );
        let slot = format!("worker.{}", at + 1);
        let published = doc.get("seats").and_then(|seats| seats.get(&slot));
        let state = published.and_then(|seat| seat.get_str("state"));
        assert_eq!(state, Some("running"), "the later read: {}", doc.render());
    }
    // Both turns end before the third look.
    talk.append("end");
    fs::write(&record, world.hs_record(1, "ended", "", "")).expect("SETUP: a record");
    watch.step();
    for source in ["hook", "file"] {
        assert_eq!(world.hs_count(source), (3, 0), "{source}: three looks");
    }
    assert!(world.hs_rows().is_empty(), "{:?}", world.hs_rows());
}

/// Kills: a difference that counts again at the next look, a row that is missing, doubled or holds
/// more than the names, a failed turn over an idle screen taken for a difference, a difference that
/// reaches a person, a chat or a brief, and a doctor line of a pair.
#[test]
fn paircount179_a_difference_that_lasts_is_counted_once_and_written_once() {
    let cases = [
        ["runs", "idle", "", "user", ""],
        ["works", "busy", "", "user end", ""],
        ["rests", "idle", "", "user end", ""],
        ["module", "busy", "old", "user end", ""],
        ["both", "idle", "", "user", ""],
        ["broke", "idle", "", "user fail", ""],
        ["limited", "idle", "old", "user end", ""],
    ];
    let world = World::new("pc-lasting", "claude", &cases);
    world.hooked();
    for (at, phase, class) in [(3, "ended", ""), (4, "ended", ""), (6, "failed", "api")] {
        let record = world.hs_module(at);
        let row = world.hs_record(at, phase, class, "");
        fs::write(&record, row).expect("SETUP: a record");
    }
    let mut watch = world.watch();
    watch.steps(4);
    let rows = [
        "worker.1 claude file running screen idle",
        "worker.2 claude file ended screen busy",
        "worker.4 claude hook ended screen busy",
    ];
    assert_eq!(world.hs_rows(), rows);
    assert_eq!(world.hs_count("file"), (2, 2), "failed over idle agrees");
    assert_eq!(world.hs_count("hook"), (2, 1), "a record outranks the file");
    // The rows of the differences are all that was written: no alert, chat or brief.
    let written = journal(&world.rig.tool.dir);
    let quiet = |row: &Event| row.action == HS_DIFFERENCE;
    assert!(written.iter().all(quiet), "{written:?}");
    assert!(!world.hs_listed().1, "no person is wanted");
    let said = world.hs_doctor();
    hs_only_counts(&said);
    let file = "hook state file: agree 2, disagree 2";
    assert!(said.iter().any(|line| line == file), "{said:?}");
}

/// Kills: a row for a difference of one look, one row for two times, a row that is activity of the
/// session, a look without a pair that starts the difference again, and a count that does not come
/// back after an agreement.
#[test]
fn paircount179_each_time_the_difference_comes_back_is_one_row() {
    let world = World::new("pc-again", "codex", &[["runs", "idle", "", "a-starts", ""]]);
    world.hooked();
    // The first frame of a seat shows a failed turn, and the watchdog reads 40 rows of history with
    // the screen. Left there, that row reads as throttling, and its two rows are activity.
    let pane = world.seats[0].0.pane.as_str();
    world.rig.tmux(&["clear-history", "-t", pane]);
    let reach = [
        "capture-pane",
        "-p",
        "-J",
        "-S",
        "-40",
        "-E",
        "-",
        "-t",
        pane,
    ];
    let read = world.rig.tmux(&reach);
    assert!(!read.contains('\u{25a0}'), "SETUP: no failed turn: {read}");
    let hour_ago = Timestamp::from_epoch(Timestamp::now().epoch() - 3600);
    let note =
        format!(r#"{{"ts":"{hour_ago}","actor":"lead","action":"memo","summary":"a note"}}"#);
    writes(&world.rig.tool.dir, &note);
    let mut watch = world.watch();
    let talk = &world.seats[0].1;
    // One look only: the turn ends before the next one.
    talk.write("", "a-starts a-ends");
    watch.steps(2);
    assert!(world.hs_rows().is_empty(), "{:?}", world.hs_rows());
    assert_eq!(world.hs_count("file"), (1, 1));

    let row = "worker.1 codex file running screen idle";
    let (clock, _) = world.hs_listed();
    assert!(clock.is_some(), "SETUP: the session has an activity clock");
    std::thread::sleep(Duration::from_millis(1100));
    talk.write("", "a-starts a-ends c-starts");
    watch.step();
    assert!(world.hs_rows().is_empty(), "the first look writes nothing");
    watch.steps(3);
    assert_eq!(world.hs_rows(), [row]);
    assert_eq!(world.hs_listed().0, clock, "the row is no activity");
    // One look at a screen without its box: the difference is the same one after it.
    world.seats[0].0.is_unreadable_once(&mut watch, false);
    let seen = world.hs_read().render();
    assert!(seen.contains("unseen_since"), "SETUP: no screen: {seen}");
    watch.steps(3);
    assert_eq!(world.hs_rows(), [row]);
    assert_eq!(world.hs_count("file"), (1, 2));

    talk.write("", "a-starts a-ends c-starts c-ends");
    watch.steps(2);
    talk.write("", "a-starts a-ends c-starts c-ends b-starts");
    watch.steps(3);
    assert_eq!(world.hs_rows(), [row, row]);
    assert_eq!(world.hs_count("file"), (2, 3));
}

/// Kills: an agreement of one source with itself, on the file, the record or the screen.
#[test]
fn paircount179_an_answer_that_nobody_corroborates_is_no_agreement() {
    let cases = [
        ["unseen", "idle", "", "user end", ""],
        ["blind", "idle", "old", "user end", ""],
        ["hooked", "idle", "old", "user end", ""],
        ["plain", "idle", "", "user end", ""],
    ];
    let world = World::new("pc-alone", "claude", &cases);
    world.hooked();
    let record = world.hs_module(2);
    let row = world.hs_record(2, "ended", "", "");
    fs::write(&record, row).expect("SETUP: a record");
    for at in [0, 2] {
        let seat = &world.seats[at].0;
        seat.write("bottom", "unclear");
        seat.shows("", "");
    }
    let mut watch = world.watch();
    watch.steps(3);
    let counts = HS_SOURCES.map(|source| world.hs_count(source));
    assert_eq!(
        counts,
        [(0, 0), (1, 0), (0, 0)],
        "{}",
        world.hs_read().render()
    );
    assert!(world.hs_rows().is_empty(), "{:?}", world.hs_rows());
}

/// A published state of version 2 with the counts of the file.
fn hs_store(agree: usize, disagree: usize) -> String {
    let now = SystemTime::UNIX_EPOCH
        .elapsed()
        .expect("a time")
        .as_millis();
    let none = r#"{"agree":0,"disagree":0}"#;
    format!(
        r#"{{"v":2,"at":{now},"every":3600,"seats":{{}},"counts":{{"hook":{none},"file":{{"agree":{agree},"disagree":{disagree}}},"screen":{none}}}}}"#
    )
}

/// Kills: counts from before the repair that a doctor shows or a watchdog carries on, and a damaged,
/// foreign or linked file that stops the counts or is written through. A file of version 2 goes on.
#[test]
fn paircount179_an_older_or_damaged_state_starts_at_zero() {
    let world = World::new("pc-store", "claude", &SEAT);
    world.hooked();
    let (path, victim) = (world.hs_path(), world.rig.root.join("victim"));
    let place = |text: &str| {
        fs::write(&path, text).expect("SETUP: a state");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("SETUP: private");
    };
    let whole = hs_store(900, 50);
    let old = whole.replacen(r#""v":2"#, r#""v":1"#, 1);
    place(&old);
    let said = world.hs_doctor();
    assert!(said.iter().all(|line| !line.contains("900")), "{said:?}");
    for (why, text) in [
        ("older", old),
        ("cut", whole[..whole.len() / 2].to_owned()),
        ("newer", whole.replacen(r#""v":2"#, r#""v":3"#, 1)),
        ("too big", whole.clone() + &" ".repeat(CAP)),
        ("not ours", "agree = 900\n".to_owned()),
        ("a link", whole.clone()),
    ] {
        place(&text);
        if why == "a link" {
            fs::rename(&path, &victim).expect("SETUP: a file of somebody else");
            symlink(&victim, &path).expect("SETUP: a link to it");
        }
        let _watch = world.watch();
        assert_eq!(world.hs_count("file"), (1, 0), "{why}");
    }
    assert_eq!(fs::read_to_string(&victim).expect("the file"), whole);
    place(&whole);
    let _watch = world.watch();
    assert_eq!(
        world.hs_count("file"),
        (901, 50),
        "a restart keeps the counts"
    );
    let file = "hook state file: agree 901, disagree 50";
    assert!(world.hs_doctor().iter().any(|line| line == file));
}

#[path = "grokstate_spec.rs"]
mod grok;

mod filefill_spec;
