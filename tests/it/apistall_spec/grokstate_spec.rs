//! FROZEN ACCEPTANCE (grokstate187): with `[features] filestate = on` the watchdog reads the end of
//! the newest turn from Grok's own files, compares it with the title that Grok sets for its pane and
//! counts as for Claude and Codex. Nothing else reads the files or the title.
//!
//! ORACLE: `.local/brief-grokstate187.md`, rulings 1 to 9, and the word of lead that an open
//! question leaves the count by the file, whatever the title says. The rows and the titles are those
//! of Grok 1.0.122, measured on 1 January 2027 against a stand-in of the model API; every text is
//! replaced. The record of each seat holds the rows of a real one (`tests/fixtures/grok-seat`).

use super::*;

/// The eight frames of the spinner that were measured.
const SPIN: [&str; 8] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"];
/// Grok's box with an empty input.
const BOX: &str = "  ╭──────────────────────────────────╮\n  │ ❯                                │\n  ╰──────── unknown · auto-review ───╯\n\n  Shift+Tab:mode  │  Ctrl+x:shortcuts";
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// The record that one real start and one spawn of Grok wrote.
const REAL: &str = include_str!("../../fixtures/grok-seat/meta");

/// The rows of `events.jsonl`: a word and the rest of the row.
const EVENTS: &str = r#"
start|"type":"turn_started","session_id":"__ID__","turn_number":__N__,"model_id":"grok-4.6","yolo_mode":false,"conversation_message_count":3,"session_relationship":"primary","schema_version":"1.0"
wait|"type":"phase_changed","phase":"waiting_for_model"
stream|"type":"phase_changed","phase":"streaming_text"
end|"type":"turn_ended","outcome":"completed"
ctrl-c|"type":"turn_ended","outcome":"cancelled","cancellation_category":"mid_turn_abort","cancellation_context":{"trigger":"ctrl_c"}
rejected|"type":"turn_ended","outcome":"cancelled","cancellation_category":"permission_rejected","cancellation_context":{"tool_name":"run_terminal_command","reason":"__S__"}
error|"type":"turn_ended","outcome":"error"
limited|"type":"turn_ended","outcome":"error"
tool|"type":"tool_started","tool_name":"run_terminal_command"
ran|"type":"tool_completed","tool_name":"run_terminal_command","duration_ms":7032,"outcome":"success","tool_call_id":"call_1"
permit?|"type":"permission_requested","tool_name":"run_terminal_command"
allow|"type":"permission_resolved","tool_name":"run_terminal_command","decision":"allow","wait_ms":8
deny|"type":"permission_resolved","tool_name":"run_terminal_command","decision":"deny","wait_ms":9569
ask|"type":"tool_started","tool_name":"ask_user_question"
asked|"type":"permission_requested","tool_name":"ask_user_question"
allowed|"type":"permission_resolved","tool_name":"ask_user_question","decision":"allow","wait_ms":0
answered|"type":"tool_completed","tool_name":"ask_user_question","duration_ms":9000,"outcome":"success","tool_call_id":"call_2"
"#;

/// What `updates.jsonl` holds for the turn that the event `word` ends.
fn ending(word: &str) -> Option<&'static str> {
    match word {
        "end" => Some(r#""stop_reason":"end_turn","elapsed_ms":187"#),
        "ctrl-c" | "rejected" => Some(r#""stop_reason":"cancelled","elapsed_ms":9741"#),
        "limited" => Some(
            r#""stop_reason":"rate_limit","error":{"code":-32003,"message":"Rate limited","data":"__S__"},"elapsed_ms":129781"#,
        ),
        "error" => Some(
            r#""stop_reason":"error","agent_result":"__S__","error":{"code":-32603,"message":"Internal error","data":{"message":"__S__","http_status":401}},"elapsed_ms":84"#,
        ),
        _ => None,
    }
}

/// The folder of a working directory below `sessions`, as Grok 1.0.122 names it: measured with a
/// space, `+`, `@`, `=`, `,`, brackets, `é`, `!`, `'`, `&` and `%`.
fn folder(cwd: &Path) -> String {
    let mut name = String::new();
    for byte in cwd.display().to_string().bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            name.push(char::from(byte));
        } else {
            write!(name, "%{byte:02X}").expect("a byte");
        }
    }
    name
}

/// The id of the conversation number `number`.
fn chat_id(number: usize) -> String {
    format!("01a2d0b5-0000-7000-8000-{number:012}")
}

/// One conversation of a Grok process, as files below a home.
struct Chat {
    id: String,
    dir: PathBuf,
}

impl Chat {
    fn new(home: &Path, cwd: &Path, number: usize) -> Self {
        let id = chat_id(number);
        let dir = home.join("sessions").join(folder(cwd)).join(&id);
        fs::create_dir_all(&dir).expect("SETUP: a conversation");
        Self { id, dir }
    }

    /// Both files anew with the rows of `words`, the first at `at` and each later one a millisecond
    /// after the one before it.
    fn write(&self, words: &str, at: SystemTime) {
        for file in ["events.jsonl", "updates.jsonl"] {
            fs::write(self.dir.join(file), "").expect("SETUP: a file of Grok");
        }
        self.append(words, at);
    }

    /// More rows behind those that stand, so that a turn which ends is still the one that began.
    fn append(&self, words: &str, at: SystemTime) {
        let stood = fs::read_to_string(self.dir.join("events.jsonl")).expect("SETUP: the rows");
        let mut turns = stood.matches(r#""type":"turn_started""#).count();
        let (mut events, mut updates) = (String::new(), String::new());
        let id = &self.id;
        for (later, word) in (0..).zip(words.split_whitespace()) {
            let mut rows = EVENTS.lines().filter_map(|row| row.split_once('|'));
            let (_, rest) = rows.find(|row| row.0 == word).expect("SETUP: a known row");
            let at = at + Duration::from_millis(later);
            let since = at.duration_since(SystemTime::UNIX_EPOCH).expect("a time");
            let (secs, micros) = (since.as_secs(), since.as_micros());
            let head = format!(
                r#""timestamp":{secs},"timestamp_us":{micros},"method":"_x.ai/session/update""#
            );
            let rest = rest.replace("__N__", &turns.to_string());
            writeln!(events, r#"{{"ts":"{}",{rest}}}"#, stamp(at)).expect("a row");
            if word == "start" {
                turns += 1;
                writeln!(
                    updates,
                    r#"{{{head},"params":{{"sessionId":"{id}","update":{{"sessionUpdate":"user_message_chunk","content":{{"type":"text","text":"__S__"}}}}}}}}"#
                )
                .expect("a row");
            }
            if let Some(rest) = ending(word) {
                writeln!(
                    updates,
                    r#"{{{head},"params":{{"sessionId":"{id}","update":{{"sessionUpdate":"turn_completed",{rest}}}}}}}"#
                )
                .expect("a row");
            }
        }
        for (file, text) in [("events.jsonl", events), ("updates.jsonl", updates)] {
            let text = text.replace("__ID__", id).replace("__S__", SECRET);
            let open = fs::File::options().append(true).open(self.dir.join(file));
            open.and_then(|mut file| file.write_all(text.as_bytes()))
                .expect("SETUP: more rows of Grok");
        }
    }
}

/// One entry of `active_sessions.json`: a chat, the process that has it open, and its start.
type Entry<'a> = (&'a Chat, u32, i64);

fn active(home: &Path, cwd: &Path, entries: &[Entry<'_>]) {
    let (cwd, opened) = (cwd.display(), stamp(SystemTime::now()));
    let rows: Vec<String> = entries
        .iter()
        .map(|(chat, pid, born)| {
            let (id, born) = (&chat.id, born * 1_000_000 + 917_123);
            format!(
                r#"{{"session_id":"{id}","pid":{pid},"pid_start":{born},"cwd":"{cwd}","opened_at":"{opened}"}}"#
            )
        })
        .collect();
    fs::create_dir_all(home).expect("SETUP: a home of Grok");
    let rows = format!("[{}]", rows.join(","));
    fs::write(home.join("active_sessions.json"), rows).expect("SETUP: the open chats");
}

/// The start of the process in seconds of the epoch, as `ps` prints it.
fn born(pid: u32) -> i64 {
    let mut ps = helper(Path::new("/bin/ps"));
    let pid = pid.to_string();
    ps.args(["-p", pid.as_str(), "-o", "lstart="]);
    let said = ps.env("LC_ALL", "C").env("TZ", "UTC0").output();
    let said = String::from_utf8_lossy(&said.expect("SETUP: ps").stdout).into_owned();
    let words: Vec<&str> = said.split_ascii_whitespace().collect();
    let [_, month, day, clock, year] = words[..] else {
        panic!("SETUP: the start of {pid}: {said}");
    };
    let month = MONTHS.iter().position(|name| *name == month);
    let month = month.expect("SETUP: a month") + 1;
    let born = Timestamp::parse(&format!("{year}-{month:02}-{day:0>2}T{clock}Z"));
    born.expect("SETUP: a time").epoch()
}

/// A session with one seat of Grok for each name, on the slots `worker.1` and up, each with an empty
/// box on its screen and the rows that ae wrote for a real spawned seat of Grok.
struct Grok {
    world: World,
    /// The folder that every seat works in.
    cwd: PathBuf,
    /// The process of each seat and when it began.
    born: Vec<(u32, i64)>,
}

impl Grok {
    fn new(tag: &str, names: &[&str]) -> Self {
        let slots: Vec<String> = (1..=names.len()).map(|at| format!("worker.{at}")).collect();
        let list: Vec<_> = slots
            .iter()
            .zip(names)
            .map(|(slot, name)| (&**slot, *name, "grok"))
            .collect();
        let (rig, made) = session(tag, &list);
        let cwd = fs::canonicalize(&rig.root).expect("SETUP: the root");
        let path = rig.tool.dir.join("meta");
        let mut meta = fs::read_to_string(&path).expect("SETUP: the meta");
        writeln!(meta, "work_dir={}", cwd.display()).expect("SETUP: a row");
        let config = rig.root.join("config");
        let text = fs::read_to_string(&config).expect("SETUP: the config");
        fs::write(&config, text + "[profiles]\ngrokp = grok\n").expect("SETUP: the profile");
        let (mut seats, mut births) = (Vec::new(), Vec::new());
        for (at, (seat, &name)) in made.into_iter().zip(names).enumerate() {
            let slot = &slots[at];
            let pid = fs::read_to_string(seat.dir.join("ready")).expect("SETUP: the tool");
            let pid: u32 = pid.trim().parse().expect("SETUP: a process");
            // `session` writes the seat, its client and its launch id. The instructions row is the
            // watchdog's own and names the launch of the recorded seat.
            let chat = chat_id(at);
            for row in REAL.lines() {
                let Some((key, value)) = row.split_once(".spawned.0=") else {
                    continue;
                };
                let value = match key {
                    "seat" | "agent_bin" | "launch_id" | "instructions" => continue,
                    "harness_session" => chat.as_str(),
                    _ => value,
                };
                writeln!(meta, "{key}.{slot}={value}").expect("SETUP: a row of a seat");
            }
            seat.write("bottom", BOX);
            seat.shows("", "");
            rig.tmux(&["clear-history", "-t", &seat.pane]);
            births.push((pid, born(pid)));
            let talk = Talk::new("grok", at, name, &cwd.join("grok-home"), &cwd);
            seats.push((seat, talk));
        }
        fs::write(&path, meta).expect("SETUP: the meta of the seats");
        let world = World {
            rig,
            client: "grok",
            seats,
        };
        Self {
            world,
            cwd,
            born: births,
        }
    }

    /// The record of the seat on `slot` now says `value` for `key`, which it held before.
    fn record(&self, key: &str, slot: &str, value: &str) {
        let path = self.world.rig.tool.dir.join("meta");
        let meta = fs::read_to_string(&path).expect("SETUP: the meta");
        let head = format!("{key}.{slot}=");
        assert!(meta.contains(&head), "SETUP: {head}: {meta}");
        let mut rows = String::new();
        for row in meta.lines() {
            let changed = row.starts_with(&head).then(|| format!("{head}{value}"));
            writeln!(rows, "{}", changed.as_deref().unwrap_or(row)).expect("a row");
        }
        fs::write(&path, rows).expect("SETUP: the meta of the seats");
    }

    /// The home of Grok that a seat has when nothing else names one.
    fn home(&self) -> PathBuf {
        self.world.rig.root.join(".grok")
    }

    fn chat(&self, home: &Path, number: usize, words: &str, at: SystemTime) -> Chat {
        let chat = Chat::new(home, &self.cwd, number);
        chat.write(words, at);
        chat
    }

    fn entry<'a>(&self, at: usize, chat: &'a Chat) -> Entry<'a> {
        let (pid, born) = self.born[at];
        (chat, pid, born)
    }

    /// The seat number `at` has this title, as Grok sets it with its escape sequence.
    fn titles(&self, at: usize, title: &str) {
        let (rig, pane) = (&self.world.rig, &self.world.seats[at].0.pane);
        rig.tmux(&["select-pane", "-t", pane, "-T", title]);
        let shown = rig.tmux(&["display-message", "-p", "-t", pane, "#{pane_title}"]);
        assert_eq!(shown.trim_end_matches('\n'), title, "SETUP: the title");
    }

    /// A watchdog that has no `GROK_HOME` of its own, or this one.
    fn watch(&self, home: Option<&Path>) -> Watchdog {
        watchdog_with(&self.world.rig, &self.world.rig.tool.dir, "1", |cmd| {
            match home {
                Some(home) => cmd.env("GROK_HOME", home),
                None => cmd.env_remove("GROK_HOME"),
            };
        })
    }

    /// The disagreements that the store keeps: slot, file, screen, row.
    #[track_caller]
    fn rows(&self) -> Vec<[String; 4]> {
        let store = self.world.store();
        let Some(Value::Arr(rows)) = store.get("last") else {
            panic!("a list: {}", store.render());
        };
        let read = |row: &Value| {
            let cells = ["slot", "file", "screen", "row"];
            cells.map(|key| row.get_str(key).unwrap_or_default().to_owned())
        };
        let mut rows: Vec<_> = rows.iter().map(read).collect();
        rows.sort();
        rows
    }
}

/// The session journal holds no word of a chat or a title.
#[track_caller]
fn journal_is_private(grok: &Grok) {
    let text = fs::read_to_string(grok.world.rig.tool.dir.join("events.jsonl"));
    let text = text.unwrap_or_default();
    assert!(!text.contains(SECRET), "{text}");
}

/// Kills: a title with a spinner that is not running, one without that is not resting, a retry or a
/// tool title that is not running, a question or a permission that was answered and still holds the
/// seat, one that an earlier turn left open, a cancelled or failed turn that runs for ever, a failed
/// turn over a resting title counted as a difference, and a chat name in the store or the journal.
#[test]
fn grokstate187_the_file_and_the_title_are_compared_as_for_the_other_clients() {
    let [s0, s1, s2, s3, s4, s5, s6, s7] = SPIN;
    let idle = format!("{SECRET} - grok");
    let running = |spin: &str| format!("{spin} - Responding - {SECRET} - grok");
    let waits = format!("{s1} - Waiting for response… - grok");
    let tool = format!("{s2} - wait… - {SECRET} - grok");
    let retries = format!("{s3} - Rate limited | Retrying (1/15) - {SECRET} - grok");
    let long = format!("{s4} - Responding - {SECRET} {SECRET} {SECRET} marz… - grok");
    let cases = [
        ("done", "start stream end", idle.clone(), "agree"),
        ("runs", "start stream", running(s0), "agree"),
        ("waits", "start wait", waits, "agree"),
        ("tools", "start tool permit? allow", tool, "agree"),
        ("retries", "start wait", retries, "agree"),
        ("long", "start stream", long, "agree"),
        ("stopped", "start stream ctrl-c", idle.clone(), "agree"),
        (
            "refused",
            "start tool permit? deny rejected",
            idle.clone(),
            "agree",
        ),
        (
            "answered",
            "start ask asked allowed answered end",
            idle.clone(),
            "agree",
        ),
        (
            "later",
            "start ask asked allowed ctrl-c start stream",
            running(s5),
            "agree",
        ),
        ("failed", "start error", idle.clone(), "agree"),
        ("limited", "start limited", idle.clone(), "agree"),
        ("fresh", "start end", "grok".to_owned(), "agree"),
        ("asleep", "start stream", idle.clone(), "running"),
        ("lingers", "start end", running(s6), "ended"),
        ("broke", "start error", running(s7), "failed"),
    ];
    let names: Vec<_> = cases.iter().map(|case| case.0).collect();
    let grok = Grok::new("gk-judge", &names);
    grok.world.switch(Some("on"));
    let chats: Vec<_> = cases
        .iter()
        .enumerate()
        .map(|(at, case)| grok.chat(&grok.home(), at, case.1, SystemTime::now()))
        .collect();
    let entries: Vec<_> = chats
        .iter()
        .enumerate()
        .map(|(at, c)| grok.entry(at, c))
        .collect();
    active(&grok.home(), &grok.cwd, &entries);
    for (at, case) in cases.iter().enumerate() {
        grok.titles(at, &case.2);
    }
    let mut watch = grok.watch(None);
    watch.steps(5);

    let row = |name: &str, file: &str, screen: &str, row: &str| {
        let at = names
            .iter()
            .position(|other| *other == name)
            .expect("a seat");
        [
            format!("worker.{}", at + 1),
            file.to_owned(),
            screen.to_owned(),
            row.to_owned(),
        ]
    };
    let mut expected = vec![
        row("asleep", "running", "idle", "turn_started"),
        row("lingers", "ended", "busy", "turn_ended"),
        row("broke", "failed", "busy", "turn_ended"),
    ];
    expected.sort();
    assert_eq!(grok.rows(), expected, "{names:?}");
    let agree = cases.iter().filter(|case| case.3 == "agree").count();
    let kinds = format!("; 1 {}; 1 {}; 1 {}", KINDS[0][3], KINDS[1][3], KINDS[2][3]);
    assert_eq!(grok.world.counts(), (agree, kinds.clone(), 0));
    let line = format!(
        "file and screen agree {agree} of {} times (grok {GROK})",
        agree + 3
    );
    assert_eq!(grok.world.doctor(), [line + &kinds]);
    journal_is_private(&grok);
}

/// Kills: a permission or a question that is counted because its title shows a spinner or is
/// resting, as for the moment before `Action required` and for a question, a title of another form
/// read as resting or running, and a title that is not there read as resting.
#[test]
fn grokstate187_an_open_question_and_another_title_stay_out_of_the_count() {
    let [.., s6, s7] = SPIN;
    let idle = format!("{SECRET} - grok");
    let permit = format!("{s7} - {SECRET}… - {SECRET} - grok");
    let asks = format!("⚠ Action required - {permit}");
    let question = format!("{s6} - Waiting for answers: {SECRET}?… - {SECRET} - grok");
    let cases = [
        ("asks", "start tool permit?", asks.as_str()),
        ("early", "start tool permit?", permit.as_str()),
        ("question", "start ask asked allowed", question.as_str()),
        ("plain", "start ask asked allowed", idle.as_str()),
        (
            "again",
            "start tool permit? allow ran tool permit?",
            permit.as_str(),
        ),
        ("warns", "start end", asks.as_str()),
        ("shell", "start end", "probe@host: ~/work"),
        ("other", "start end", "read the plan - codex"),
        ("empty", "start end", ""),
        ("counted", "start end", idle.as_str()),
    ];
    let names: Vec<_> = cases.iter().map(|case| case.0).collect();
    let grok = Grok::new("gk-out", &names);
    grok.world.switch(Some("on"));
    let chats: Vec<_> = cases
        .iter()
        .enumerate()
        .map(|(at, case)| grok.chat(&grok.home(), at, case.1, SystemTime::now()))
        .collect();
    let entries: Vec<_> = chats
        .iter()
        .enumerate()
        .map(|(at, c)| grok.entry(at, c))
        .collect();
    active(&grok.home(), &grok.cwd, &entries);
    for (at, case) in cases.iter().enumerate() {
        grok.titles(at, case.2);
    }
    let mut watch = grok.watch(None);
    watch.steps(5);
    assert_eq!(grok.world.counts(), (1, String::new(), 0));
    assert!(grok.rows().is_empty(), "{:?}", grok.rows());
    journal_is_private(&grok);
}

/// The words that every chat of the next cell holds: an ended turn and a running one.
const ENDED: &str = "start end";
const OPEN: &str = "start stream";

/// Kills: the first or the last entry of a process taken for its chat, the chat that wrote last taken
/// for the one that began last, a tie that counts, a process
/// that is not the one of the seat by its start or its pid, the recorded conversation taken when the
/// process has no entry, an entry that an earlier process with the same pid left, a process that is
/// gone and left a turn open, and a file that is not a plain file of the chat.
#[test]
fn grokstate187_the_chat_is_the_one_of_the_live_process_with_the_newest_turn() {
    let names = [
        "newer", "older", "renewed", "tie", "born", "other", "none", "reused", "gone", "link",
        "folder", "missing",
    ];
    let grok = Grok::new("gk-bind", &names);
    grok.world.switch(Some("on"));
    let (home, now) = (grok.home(), SystemTime::now());
    // Each of these pairs has a chat that wrote its last row after the other one began.
    let (before, after) = (
        now - Duration::from_millis(20),
        now + Duration::from_millis(20),
    );
    let chat = |number: usize, words: &str, at| grok.chat(&home, number, words, at);
    let (newer_old, newer_new) = (chat(0, OPEN, before), chat(1, OPEN, now));
    newer_old.append("end", after);
    let (older_new, older_old) = (chat(2, ENDED, now), chat(3, OPEN, before));
    older_old.append("stream", after);
    let (renewed, empty) = (chat(4, ENDED, before), chat(5, "", now));
    let (tie_one, tie_two) = (chat(6, OPEN, now), chat(7, OPEN, now));
    tie_two.append("end", after);
    let wrong_birth = chat(8, OPEN, now);
    let other = chat(9, OPEN, now);
    let recorded = chat(10, OPEN, now);
    let (reused_old, reused_new) = (chat(11, OPEN, now), chat(16, ENDED, before));
    let gone = chat(12, OPEN, now);
    let link = chat(13, OPEN, now);
    let kept = link.dir.join("kept.jsonl");
    fs::rename(link.dir.join("events.jsonl"), &kept).expect("SETUP: a file aside");
    symlink(&kept, link.dir.join("events.jsonl")).expect("SETUP: a link to it");
    let folder = chat(14, OPEN, now);
    fs::remove_file(folder.dir.join("events.jsonl")).expect("SETUP: no file");
    fs::create_dir(folder.dir.join("events.jsonl")).expect("SETUP: a folder in its place");
    let missing = chat(15, OPEN, now);
    fs::remove_file(missing.dir.join("events.jsonl")).expect("SETUP: no file");
    let (pid, birth) = grok.born[4];
    let mine = std::process::id();
    let entries = [
        grok.entry(0, &newer_old),
        grok.entry(0, &newer_new),
        grok.entry(1, &older_new),
        grok.entry(1, &older_old),
        grok.entry(2, &renewed),
        grok.entry(2, &empty),
        grok.entry(3, &tie_one),
        grok.entry(3, &tie_two),
        (&wrong_birth, pid, birth - 7),
        (&other, mine, born(mine)),
        (&reused_old, grok.born[7].0, grok.born[7].1 - 3600),
        grok.entry(7, &reused_new),
        grok.entry(8, &gone),
        grok.entry(9, &link),
        grok.entry(10, &folder),
        grok.entry(11, &missing),
    ];
    active(&home, &grok.cwd, &entries);
    grok.record("harness_session", "worker.7", &recorded.id);
    let resting = format!("{SECRET} - grok");
    let spinning = format!("{} - Responding - {resting}", SPIN[0]);
    for (at, name) in names.iter().enumerate() {
        let resting_seat = matches!(*name, "older" | "renewed" | "reused" | "gone");
        grok.titles(at, if resting_seat { &resting } else { &spinning });
    }
    let dead = &grok.world.seats[8].0;
    grok.world
        .rig
        .tmux(&["set-option", "-p", "-t", &dead.pane, "remain-on-exit", "on"]);
    dead.write("quit", "");
    wait_for("the end of the tool", || {
        let read = ["display-message", "-p", "-t", &dead.pane, "#{pane_dead}"];
        grok.world.rig.tmux(&read).trim() == "1"
    });
    let mut watch = grok.watch(None);
    watch.steps(5);
    assert_eq!(grok.world.counts(), (4, String::new(), 0), "{names:?}");
    assert!(grok.rows().is_empty(), "{:?}", grok.rows());
}

/// Kills: a chat that is looked for once, a new chat of the process that is never read, a damaged
/// list of open chats that counts, a running turn that is remembered by its start and never ends, a
/// folder name unlike Grok's own, and a difference of one look.
#[test]
fn grokstate187_each_look_reads_the_chat_anew_and_a_pair_counts_when_both_sides_stand() {
    let mut grok = Grok::new("gk-look", &["builder"]);
    grok.cwd = grok.cwd.join("w +x@y=z,(v)é~.-_!'&%a");
    grok.world.switch(Some("on"));
    let home = grok.home();
    let resting = format!("{SECRET} - grok");
    let spinning = format!("{} - Responding - {resting}", SPIN[2]);
    let first = grok.chat(&home, 0, ENDED, SystemTime::now());
    active(&home, &grok.cwd, &[grok.entry(0, &first)]);
    grok.titles(0, &resting);
    let mut watch = grok.watch(None);
    watch.steps(3);
    assert_eq!(
        grok.world.counts(),
        (1, String::new(), 0),
        "a standing pair counts once"
    );

    grok.titles(0, &spinning);
    watch.step();
    grok.titles(0, &resting);
    watch.steps(3);
    assert_eq!(
        grok.world.counts(),
        (2, String::new(), 0),
        "one look is no difference"
    );

    let second = grok.chat(&home, 1, OPEN, SystemTime::now());
    let both = [grok.entry(0, &first), grok.entry(0, &second)];
    active(&home, &grok.cwd, &both);
    grok.titles(0, &spinning);
    watch.steps(3);
    assert_eq!(
        grok.world.counts(),
        (3, String::new(), 0),
        "the new chat is the one"
    );

    let path = home.join("active_sessions.json");
    fs::write(&path, "[{").expect("SETUP: a damaged list");
    grok.titles(0, &resting);
    watch.steps(3);
    assert_eq!(
        grok.world.counts(),
        (3, String::new(), 0),
        "a damaged list counts nothing"
    );

    active(&home, &grok.cwd, &both);
    second.append("end", SystemTime::now());
    watch.steps(3);
    assert_eq!(
        grok.world.counts(),
        (4, String::new(), 0),
        "and then it is read again"
    );

    grok.titles(0, &spinning);
    watch.steps(2);
    let kinds = format!("; 1 {}", KINDS[1][3]);
    assert_eq!(
        grok.world.counts(),
        (4, kinds.clone(), 0),
        "two looks are a difference"
    );
    watch.steps(3);
    assert_eq!(grok.world.counts(), (4, kinds, 0), "and it counts once");
}

/// Every file below `at`, with its bytes.
fn tree(at: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(at).expect("SETUP: a folder").flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(tree(&path));
        } else {
            let bytes = fs::read(&path).expect("SETUP: a file");
            found.push((path, bytes));
        }
    }
    found.sort();
    found
}

/// Kills: a home of Grok that is not the one of the seat's profile, then of the watchdog, then of
/// the user, and a write below one.
#[test]
fn grokstate187_the_home_is_of_the_profile_then_of_the_watchdog_then_of_the_user() {
    let grok = Grok::new("gk-home", &["profiled", "plain"]);
    let root = grok.world.rig.root.clone();
    let (profile, inherited, user) = (root.join("one"), root.join("two"), grok.home());
    let config = root.join("config");
    let text = fs::read_to_string(&config).expect("SETUP: the config");
    let rows = format!(
        "[profiles]\ng1 = env GROK_HOME={} grok\n",
        profile.display()
    );
    fs::write(&config, text.replace("[profiles]\n", &rows)).expect("SETUP: the profiles");
    grok.record("profile", "worker.1", "g1");
    grok.world.switch(Some("on"));
    let now = SystemTime::now();
    // What the watchdog must read holds an ended turn, and every other home an open one.
    let mine = grok.chat(&profile, 0, ENDED, now);
    let decoy_one = grok.chat(&inherited, 1, OPEN, now);
    let decoy_two = grok.chat(&user, 2, OPEN, now);
    let plain = grok.chat(&inherited, 3, ENDED, now);
    let decoy_three = grok.chat(&user, 4, OPEN, now);
    active(&profile, &grok.cwd, &[grok.entry(0, &mine)]);
    let own = [grok.entry(0, &decoy_one), grok.entry(1, &plain)];
    active(&inherited, &grok.cwd, &own);
    let late = [grok.entry(0, &decoy_two), grok.entry(1, &decoy_three)];
    active(&user, &grok.cwd, &late);
    let resting = format!("{SECRET} - grok");
    for at in 0..2 {
        grok.titles(at, &resting);
    }
    let homes = || [&profile, &inherited, &user].map(|home| tree(home));
    let before = homes();
    let mut watch = grok.watch(Some(&inherited));
    watch.steps(5);
    assert_eq!(grok.world.counts(), (2, String::new(), 0));
    assert!(grok.rows().is_empty(), "{:?}", grok.rows());
    assert_eq!(homes(), before, "nothing is written below a home of Grok");
}

/// What a session shows when a seat of Grok runs by its file and rests by its title.
fn differing(tag: &str, value: Option<&str>) -> (Grok, Watchdog) {
    let grok = Grok::new(tag, &["builder"]);
    grok.world.switch(value);
    let chat = grok.chat(&grok.home(), 0, OPEN, SystemTime::now());
    active(&grok.home(), &grok.cwd, &[grok.entry(0, &chat)]);
    grok.titles(0, &format!("{SECRET} - grok"));
    let watch = grok.watch(None);
    (grok, watch)
}

/// Kills: a file of Grok that counts without the switch, and a count of the hook state, which has no
/// part for Grok.
#[test]
fn grokstate187_off_counts_nothing_and_the_hook_state_has_no_part_for_grok() {
    for (tag, value) in [("gk-unset", None), ("gk-off", Some("off"))] {
        let (grok, mut watch) = differing(tag, value);
        watch.steps(5);
        assert!(!grok.world.path().exists(), "{value:?}");
        assert!(grok.world.doctor().is_empty(), "{value:?}");
    }
    let (grok, mut watch) = differing("gk-hooks", Some("off\nhookstate = on"));
    watch.steps(5);
    assert!(!grok.world.path().exists(), "hookstate alone");
    for source in ["hook", "file", "screen"] {
        assert_eq!(grok.world.hs_count(source), (0, 0), "{source}");
    }
    let published = grok.world.hs_read();
    let seat = published
        .get("seats")
        .and_then(|seats| seats.get("worker.1"));
    assert!(seat.is_none(), "{}", published.render());
    assert!(grok.world.hs_rows().is_empty());
    let (grok, mut watch) = differing("gk-on", Some("on"));
    watch.steps(5);
    let kinds = format!("; 1 {}", KINDS[0][3]);
    assert_eq!(
        grok.world.counts(),
        (0, kinds, 0),
        "SETUP: it counts with the switch"
    );
}

/// What a person and the other parts of ae see when a difference stands and a message for that
/// seat is due: its box is empty, so the message goes in, whatever the file says.
fn seen_of(tag: &str, value: &str) -> (Vec<String>, String, BTreeSet<String>) {
    let (grok, mut watch) = differing(tag, Some(value));
    watch.steps(5);
    let (rig, dir) = (&grok.world.rig, &grok.world.rig.tool.dir);
    let seat = &grok.world.seats[0].0;
    seat.write("answer", "");
    let mut send = private(helper(&dir.join("send")), rig, Some(&rig.tool.pane));
    let outcome = send.args(["builder", "A due message."]).output();
    let outcome = outcome.expect("SETUP: the send helper");
    assert!(outcome.status.success(), "{value}: {outcome:?}");
    wait_for("the due message", || !seat.turns().is_empty());
    watch.steps(2);
    drop(watch);
    if value == "on" {
        assert_eq!(grok.rows().len(), 1, "SETUP: the file was read");
    }
    let turns = seat.turns();
    assert_eq!(turns.len(), 1, "{value}: {turns:?}");
    assert!(turns[0].contains("A due message."), "{value}: {turns:?}");
    let plain = |text: &str| {
        let mut text = text.replace(&rig.home, "S");
        text.retain(|ch| !ch.is_ascii_digit());
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let mut said: Vec<_> = journal(dir)
        .into_iter()
        .map(|row| format!("{} {} {:?}", row.actor, row.action, row.target))
        .collect();
    said.push(plain(&String::from_utf8_lossy(&outcome.stdout)));
    said.push(plain(&String::from_utf8_lossy(&outcome.stderr)));
    let mut list = private(ae(), rig, None);
    let list = list.arg("list").output().expect("the list");
    let files = fs::read_dir(dir).expect("the session").flatten();
    let files = files.map(|file| plain(&file.file_name().to_string_lossy()));
    let files = files.filter(|name| name != "filestate.json").collect();
    journal_is_private(&grok);
    (said, plain(&String::from_utf8_lossy(&list.stdout)), files)
}

/// Kills: every reader of the verdict beside the counter and `ae doctor`, as a delivery that the
/// file holds.
#[test]
fn grokstate187_nothing_else_changes_with_the_switch() {
    assert_eq!(seen_of("gk-with", "on"), seen_of("gk-sans", "off"));
}
