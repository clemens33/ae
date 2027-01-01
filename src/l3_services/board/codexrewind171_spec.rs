//! codexrewind171 C1. When a person edits an earlier message, Codex 0.180.0 keeps the id of the
//! conversation and writes on in a new file, `rollout-<time>-<id>_<segment>.jsonl`, in the day
//! folder of the edit. These cells ask the readers of the current conversation for that file.
//! The id of a segment carries the time of the edit; the name carries local time. Usage counts the
//! turns of every file of the conversation, each once (C1b).

use super::filestate::{Carry, ends_mid_turn, fact_now};
use super::follow::Follow;
use super::{Inputs, Replies, Role, Row, follow_poll, launch_cursor, observe, rollout_clients};
use crate::hookstate::Turn;
use crate::meta::Meta;
use crate::tool::ToolKind;
use crate::usage::SessionInput;
use std::path::PathBuf;

/// A `UUIDv7` of 2026-09-08, and segment ids that carry the later times of the edits.
const ID: &str = "01a08046-1974-7352-ade3-81a786200795";
const SAME_DAY: &str = "01a0805a-59c0-7000-8000-000000000001"; // 2026-09-08 09:30 UTC
const SAME_DAY_AGAIN: &str = "01a08068-1560-7000-8000-000000000001"; // 2026-09-08 09:45 UTC
const LATER: &str = "01a099fe-ae80-7000-8000-000000000001"; // 2026-09-13 09:00 UTC
const LATEST: &str = "01a09a35-9d00-7000-8000-000000000001"; // 2026-09-13 10:00 UTC
const NEXT_MONTH: &str = "01a0fc0e-7100-7000-8000-000000000001"; // 2026-10-02 10:00 UTC
const SINCE: i64 = 1_788_858_000; // 2026-09-08 09:00 UTC
const START: &str = "main:tok:4242";
const CLIENT: &str = "11111111-2222-4333-8444-555555555555";
const LOOK: i64 = 1_789_293_660; // 2026-09-13 10:01 UTC

const T0: &str = "2026-09-08T09:00:00.000Z";
const T1: &str = "2026-09-08T09:00:01.000Z";
const T2: &str = "2026-09-08T09:00:02.000Z";
const T3: &str = "2026-09-08T09:00:03.000Z";
const E0: &str = "2026-09-08T09:30:00.000Z";
const E1: &str = "2026-09-08T09:30:01.000Z";
const L0: &str = "2026-09-13T10:00:00.000Z";
const L1: &str = "2026-09-13T10:00:01.000Z";

fn row(at: &str, kind: &str, payload: &str) -> String {
    format!(r#"{{"timestamp":"{at}","type":"{kind}","payload":{payload}}}"#)
}

/// The head of a first file, and of a file that an edit of the first message starts.
fn head(at: &str) -> String {
    row(at, "session_meta", &format!(r#"{{"id":"{ID}"}}"#))
}

/// The head of a file that an edit of a later message starts: it refers to the first file.
fn edited_head(at: &str) -> String {
    let base = format!(r#"{{"thread_id":"{ID}","end_ordinal_exclusive":5,"end_byte_offset":900}}"#);
    row(
        at,
        "session_meta",
        &format!(r#"{{"id":"{ID}","history_base":{base}}}"#),
    )
}

fn marker(at: &str, launch: &str) -> String {
    row(
        at,
        "response_item",
        &format!(
            r#"{{"type":"message","role":"developer","content":[{{"type":"input_text","text":"AE_CODEX_LAUNCH_ID={launch}"}}]}}"#
        ),
    )
}

fn said(at: &str, text: &str) -> String {
    row(
        at,
        "response_item",
        &format!(
            r#"{{"type":"message","role":"user","content":[{{"type":"input_text","text":"{text}"}}]}}"#
        ),
    )
}

fn replied(at: &str, text: &str) -> String {
    row(
        at,
        "response_item",
        &format!(
            r#"{{"type":"message","role":"assistant","content":[{{"type":"output_text","text":"{text}"}}]}}"#
        ),
    )
}

fn started(at: &str, turn: &str) -> String {
    row(
        at,
        "event_msg",
        &format!(
            r#"{{"type":"task_started","turn_id":"{turn}","root_turn_id":"{turn}","turn_attribution":{{"turn_id":"{turn}","root_turn_id":"{turn}","parent_turn_id":null}}}}"#
        ),
    )
}

fn completed(at: &str, turn: &str) -> String {
    row(
        at,
        "event_msg",
        &format!(r#"{{"type":"task_complete","turn_id":"{turn}","root_turn_id":"{turn}"}}"#),
    )
}

fn landed(at: &str, client: &str) -> String {
    row(
        at,
        "event_msg",
        &format!(
            r#"{{"type":"item_completed","thread_id":"{ID}","item":{{"type":"UserMessage","client_id":"{client}"}}}}"#
        ),
    )
}

fn model(at: &str) -> String {
    row(at, "turn_context", r#"{"model":"gpt-5.6-luna"}"#)
}

/// A token count that states the account's limit windows: five hours and seven days.
fn limits(at: &str, short: u64, weekly: u64) -> String {
    let window = |used: u64, minutes: u64, resets: i64| {
        format!(r#"{{"used_percent":{used},"window_minutes":{minutes},"resets_at":{resets}}}"#)
    };
    let both = format!(
        r#"{{"limit_id":"codex","plan_type":"pro","primary":{},"secondary":{}}}"#,
        window(short, 300, LOOK + 7_200),
        window(weekly, 10_080, LOOK + 259_200)
    );
    row(
        at,
        "event_msg",
        &format!(r#"{{"type":"token_count","rate_limits":{both}}}"#),
    )
}

/// The first file of the conversation.
fn first() -> String {
    format!("2026/09/08/rollout-2026-09-08T09-00-00-{ID}.jsonl")
}

/// The file of an edit made on `date` at local `time`.
fn edit(date: &str, time: &str, segment: &str) -> String {
    let day = date.replace('-', "/");
    format!("{day}/rollout-{date}T{time}-{ID}_{segment}.jsonl")
}

/// A first file with the launch marker and one ended turn.
fn first_rows() -> Vec<String> {
    vec![
        head(T0),
        marker(T0, "tok"),
        said(T1, "ONE"),
        started(T1, "a"),
        completed(T2, "a"),
    ]
}

/// A folder's change time can be one kernel tick coarse: let it pass before a write into a
/// folder that ae has listed.
fn tick() {
    std::thread::sleep(std::time::Duration::from_millis(20));
}

fn times(rows: &[Row], body: &str) -> usize {
    rows.iter().filter(|row| row.body == body).count()
}

/// One session with one Codex seat, over its own Codex home.
struct Rig {
    root: PathBuf,
    meta: String,
}

impl Rig {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("ae-cxrew-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["session", "codex/sessions", "work"] {
            std::fs::create_dir_all(root.join(dir)).expect("a fixture folder");
        }
        let root = std::fs::canonicalize(root).expect("a true path");
        let meta = format!(
            "seat.main=lead\nagent_bin.main=codex\nharness_session.main={ID}\n\
             config_home.main={}/codex\nlaunch_id.main=tok\nlaunched.main={START}\n\
             launched_model.main=-\nlaunched_effort.main=-\nlaunch_time.main={SINCE}\n",
            root.display()
        );
        std::fs::write(root.join("session/meta"), &meta).expect("a session record");
        Self { root, meta }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.join("codex/sessions").join(name)
    }

    fn write(&self, name: &str, rows: &[String]) {
        let path = self.path(name);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a day folder");
        std::fs::write(path, rows.join("\n") + "\n").expect("a rollout");
    }

    fn append(&self, name: &str, line: &str) {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(self.path(name))
            .expect("the rollout");
        writeln!(file, "{line}").expect("a row");
    }

    fn meta(&self) -> Meta {
        Meta::parse(&self.meta)
    }

    fn sessions(&self) -> Vec<SessionInput> {
        vec![SessionInput {
            name: "spec".to_owned(),
            path: self.root.join("session"),
        }]
    }

    /// The last turn as the watchdog reads it now.
    fn turn(&self, carry: &mut Carry) -> Option<Turn> {
        let meta = self.meta();
        let dir = self.root.join("session");
        fact_now(
            carry,
            &dir,
            &meta,
            &meta.roster()[0],
            ToolKind::Codex,
            START,
        )
        .map(|fact| fact.turn)
    }

    /// A few later looks, as the watchdog makes one in each cycle.
    fn later(&self, carry: &mut Carry, wanted: Turn) -> Option<Turn> {
        let mut seen = None;
        for _ in 0..9 {
            seen = self.turn(carry);
            if seen == Some(wanted) {
                break;
            }
        }
        seen
    }

    /// The percentages of the limit windows of a seat whose profile names a client with its
    /// default home, as `ae quota` and the app read them from these rollouts.
    fn windows(&self, rollouts: &[(String, Vec<String>)]) -> Vec<String> {
        for (name, rows) in rollouts {
            let path = self.root.join(".codex/sessions").join(name);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("a day folder");
            std::fs::write(path, rows.join("\n") + "\n").expect("a rollout");
        }
        let config = self.root.join("config");
        std::fs::write(
            &config,
            "[clients]\ncx = codex\n[profiles]\np = cx --model sol\n",
        )
        .expect("a config");
        let sessions = self.root.join("sessions");
        std::fs::create_dir_all(sessions.join("spec")).expect("a session folder");
        let meta = format!(
            "schema=2\nseat.main=lead\nprofile.main=p\nharness_session.main={ID}\nagent_bin.main=codex\n"
        );
        std::fs::write(sessions.join("spec/meta"), meta).expect("a session record");
        let mut cache = crate::quota::AgyCache::new(|_| panic!("no paid ask in a spec"));
        let inputs = crate::quota::Inputs {
            home: Some(&self.root),
            global: Some(&config),
            local: None,
            sessions: Some(&sessions),
            now: LOOK,
        };
        let mut used: Vec<String> = crate::quota::view_cached(&inputs, &mut cache)
            .into_iter()
            .flat_map(|scope| scope.windows)
            .filter_map(|window| window.raw)
            .collect();
        used.sort();
        used
    }

    fn usage(&self, now: i64) -> (crate::usage::Observation, String) {
        let sessions = self.sessions();
        let prices = crate::usage::prices::Book::default();
        let seats = crate::usage::observe(&crate::usage::Inputs {
            home: None,
            sessions: &sessions,
            prices: &prices,
            now,
        });
        let hourly = crate::usage::observe_hourly(&crate::usage::HourlyInputs {
            home: None,
            sessions: &sessions,
            now,
        });
        (seats, crate::usage::hourly::render(&hourly, true))
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn board(sessions: &[SessionInput]) -> Inputs<'_> {
    Inputs {
        home: None,
        sessions,
        replies: Replies::Off,
    }
}

#[test]
fn codexrewind171_a_fresh_reading_takes_the_file_of_the_latest_edit() {
    // After a watchdog restart nothing is kept: the marker stands only in the first file.
    let rig = Rig::new("fresh");
    rig.write(&first(), &first_rows());
    let newest = edit("2026-10-02", "10-00-00", NEXT_MONTH);
    let edited = [
        edited_head("2026-10-02T10:00:00.000Z"),
        started("2026-10-02T10:00:01.000Z", "b"),
    ];
    rig.write(&newest, &edited);
    assert_eq!(rig.turn(&mut Carry::new()), Some(Turn::Running));
}

#[test]
fn codexrewind171_a_bound_reading_moves_to_a_newer_file_and_follows_it() {
    let rig = Rig::new("bound");
    rig.write(&first(), &first_rows());
    let mut carry = Carry::new();
    assert_eq!(
        rig.turn(&mut carry),
        Some(Turn::Ended),
        "bound to the first file"
    );
    let newest = edit("2026-09-13", "10-00-00", LATEST);
    rig.write(&newest, &[edited_head(L0), started(L1, "b")]);
    assert_eq!(rig.later(&mut carry, Turn::Running), Some(Turn::Running));
    rig.append(&newest, &completed(L1, "b"));
    assert_eq!(rig.later(&mut carry, Turn::Ended), Some(Turn::Ended));
}

#[test]
fn codexrewind171_edits_on_the_same_day_are_followed_in_their_folder() {
    // The usual edit: the new file lies beside the first one, and the next edit beside both.
    let rig = Rig::new("sameday");
    rig.write(&first(), &first_rows());
    let mut carry = Carry::new();
    assert_eq!(
        rig.turn(&mut carry),
        Some(Turn::Ended),
        "bound to the first file"
    );
    let once = edit("2026-09-08", "09-30-00", SAME_DAY);
    tick();
    rig.write(&once, &[edited_head(E0), started(E1, "b")]);
    assert_eq!(rig.later(&mut carry, Turn::Running), Some(Turn::Running));
    assert_eq!(rig.turn(&mut Carry::new()), Some(Turn::Running), "fresh");
    let twice = edit("2026-09-08", "09-45-00", SAME_DAY_AGAIN);
    let at = "2026-09-08T09:45:00.000Z";
    tick();
    rig.write(
        &twice,
        &[edited_head(at), started(at, "c"), completed(at, "c")],
    );
    assert_eq!(rig.later(&mut carry, Turn::Ended), Some(Turn::Ended));
}

#[test]
fn codexrewind171_the_marker_of_an_edit_of_the_first_message_proves_the_launch() {
    // A resumed seat: the first file names an older start, the new file the present one.
    let rig = Rig::new("firstedit");
    let mut rows = first_rows();
    rows[1] = marker(T0, "old");
    rig.write(&first(), &rows);
    let newest = edit("2026-09-13", "10-00-00", LATEST);
    let edited = [
        head(L0),
        marker(L0, "tok"),
        said(L1, "TWO"),
        started(L1, "b"),
    ];
    rig.write(&newest, &edited);
    assert_eq!(rig.turn(&mut Carry::new()), Some(Turn::Running));
    let meta = rig.meta();
    assert!(launch_cursor(&meta.roster()[0], "tok").is_some());
}

#[test]
fn codexrewind171_an_edit_does_not_prove_another_launch() {
    // The first file names another start than the seat's, and the file of the edit names none.
    let rig = Rig::new("foreign");
    let mut rows = first_rows();
    rows[1] = marker(T0, "other");
    rig.write(&first(), &rows);
    let newest = edit("2026-09-13", "10-00-00", LATEST);
    rig.write(&newest, &[edited_head(L0), started(L1, "b")]);
    assert_eq!(rig.turn(&mut Carry::new()), None);
    let meta = rig.meta();
    let entry = &meta.roster()[0];
    assert!(launch_cursor(entry, "tok").is_none());
    let dir = rig.root.join("session");
    let world = (dir.as_path(), &meta, None);
    assert!(!ends_mid_turn(world, entry, ToolKind::Codex, SINCE));
}

#[test]
fn codexrewind171_a_clock_set_back_does_not_bring_an_older_file_back() {
    let rig = Rig::new("clock");
    rig.write(&first(), &first_rows());
    // The second edit has the later segment id and the earlier local time in its name. Its file is
    // written first here, so the file time does not decide either.
    let newer = edit("2026-09-13", "09-30-00", LATEST);
    rig.write(&newer, &[edited_head(L0), started(L1, "c")]);
    let older = edit("2026-09-13", "10-00-00", LATER);
    let nine = "2026-09-13T09:00:00.000Z";
    rig.write(
        &older,
        &[edited_head(nine), started(nine, "b"), completed(nine, "b")],
    );
    assert_eq!(rig.turn(&mut Carry::new()), Some(Turn::Running));
}

#[test]
fn codexrewind171_a_cut_turn_in_the_new_file_counts_as_mid_turn() {
    let rig = Rig::new("midturn");
    rig.write(&first(), &first_rows());
    let newest = edit("2026-09-13", "10-00-00", LATEST);
    rig.write(&newest, &[edited_head(L0), started(L1, "b")]);
    let meta = rig.meta();
    let dir = rig.root.join("session");
    let entry = &meta.roster()[0];
    let world = (dir.as_path(), &meta, None);
    assert!(ends_mid_turn(world, entry, ToolKind::Codex, SINCE));
}

#[test]
fn codexrewind171_a_message_that_lands_in_the_new_file_is_received() {
    let rig = Rig::new("receipt");
    rig.write(&first(), &first_rows());
    let newest = edit("2026-09-13", "10-00-00", LATEST);
    rig.write(
        &newest,
        &[edited_head(L0), started(L1, "b"), completed(L1, "b")],
    );
    let meta = rig.meta();
    let entry = &meta.roster()[0];
    let cursor = launch_cursor(entry, "tok").expect("the first file proves the launch");
    rig.append(&newest, &landed(L1, CLIENT));
    let since = rollout_clients(entry, ID, Some(&cursor)).expect("a reading after the add");
    assert!(since.contains(CLIENT), "after the add: {since:?}");
    let whole = rollout_clients(entry, ID, None).expect("a whole reading");
    assert!(whole.contains(CLIENT), "a whole reading: {whole:?}");
}

#[test]
fn codexrewind171_the_board_shows_every_turn_once() {
    let rig = Rig::new("board");
    let mut rows = first_rows();
    rows.extend([
        said(T3, "TWO-EDITED-AWAY"),
        started(T3, "b"),
        completed(T3, "b"),
    ]);
    rig.write(&first(), &rows);
    let newest = edit("2026-09-13", "10-00-00", LATEST);
    let edited = [
        edited_head(L0),
        said(L1, "TWO-AGAIN"),
        started(L1, "c"),
        completed(L1, "c"),
    ];
    rig.write(&newest, &edited);
    let sessions = rig.sessions();
    let seen = observe(&board(&sessions), None);
    let counts = ["ONE", "TWO-EDITED-AWAY", "TWO-AGAIN"].map(|body| times(&seen.rows, body));
    assert_eq!(counts, [1, 1, 1], "{:?}", seen.coverage);
}

#[test]
fn codexrewind171_the_replies_view_keeps_only_answers_across_both_files() {
    // The chat shows what answers a line that the person typed, also from the earlier file.
    let rig = Rig::new("replies");
    let mut rows = first_rows();
    rows.extend([
        replied(T2, "ANSWER-ONE"),
        said(T3, "\u{27e6}ae:msg from lead\u{27e7}"),
        replied(T3, "AGENT-REPLY"),
    ]);
    rig.write(&first(), &rows);
    let newest = edit("2026-09-13", "10-00-00", LATEST);
    let edited = [edited_head(L0), said(L1, "TWO"), replied(L1, "ANSWER-TWO")];
    rig.write(&newest, &edited);
    let sessions = rig.sessions();
    let chat = Inputs {
        home: None,
        sessions: &sessions,
        replies: Replies::ToHuman,
    };
    let seen = observe(&chat, None);
    let bodies = ["ONE", "ANSWER-ONE", "AGENT-REPLY", "TWO", "ANSWER-TWO"];
    let counts = bodies.map(|body| times(&seen.rows, body));
    assert_eq!(counts, [1, 1, 0, 1, 1], "{:?}", seen.coverage);
    assert!(
        seen.rows.iter().all(|row| row.role != Role::Boundary),
        "{:?}",
        seen.rows
    );
}

#[test]
fn codexrewind171_a_live_board_goes_on_with_the_new_file() {
    let rig = Rig::new("follow");
    rig.write(&first(), &first_rows());
    let sessions = rig.sessions();
    let inputs = board(&sessions);
    let seeded = observe(&inputs, None);
    assert_eq!(times(&seeded.rows, "ONE"), 1);
    let mut follow = Follow::seeded(&seeded.seeds, &seeded.coverage, None);
    let newest = edit("2026-09-13", "10-00-00", LATEST);
    rig.write(&newest, &[edited_head(L0), said(L1, "TWO-AGAIN")]);
    let next = follow_poll(&inputs, &mut follow);
    let counts = ["TWO-AGAIN", "ONE"].map(|body| times(&next.rows, body));
    assert_eq!(counts, [1, 0], "{:?}", next.coverage);
}

#[test]
fn codexrewind171_the_one_conversation_file_is_the_newest_one() {
    let rig = Rig::new("onefile");
    rig.write(&first(), &first_rows());
    let older = edit("2026-09-08", "09-30-00", SAME_DAY);
    rig.write(&older, &[edited_head(E0), started(E1, "b")]);
    let newest = edit("2026-09-13", "10-00-00", LATEST);
    rig.write(&newest, &[edited_head(L0), started(L1, "c")]);
    let home = rig.root.join("codex");
    let work = rig.root.join("work");
    let find = || crate::run::conversation_file(ToolKind::Codex, ID, &home, &work);
    assert_eq!(find(), Ok(rig.path(&newest)));
    let copy = format!("2026/09/09/rollout-2026-09-09T09-00-00-{ID}.jsonl");
    rig.write(&copy, &first_rows());
    assert!(find().is_err(), "two files without a segment stay two");
}

#[test]
fn codexrewind171_the_limit_windows_come_from_the_newest_file() {
    let rig = Rig::new("limits");
    let mut rows = first_rows();
    rows.push(limits(T3, 10, 5));
    let edited = vec![edited_head(L0), limits(L1, 70, 40)];
    let newest = edit("2026-09-13", "10-00-00", LATEST);
    let used = rig.windows(&[(first(), rows), (newest, edited)]);
    assert_eq!(used, ["40%", "70%"]);
}

/// A token count with the counters of the conversation so far and of the last call, each as input
/// (cached input included), cached input and output.
fn counters(at: &str, total: [u64; 3], last: [u64; 3]) -> String {
    let usage = |[input, cached, output]: [u64; 3]| {
        format!(
            r#"{{"input_tokens":{input},"cached_input_tokens":{cached},"output_tokens":{output},"total_tokens":{}}}"#,
            input + output
        )
    };
    let info = format!(
        r#"{{"total_token_usage":{},"last_token_usage":{}}}"#,
        usage(total),
        usage(last)
    );
    row(
        at,
        "event_msg",
        &format!(r#"{{"type":"token_count","info":{info}}}"#),
    )
}

/// A first file with three turns. The edits of these cells drop the last of them or more.
fn billed_first() -> Vec<String> {
    let mut rows = first_rows();
    rows.extend([
        model(T3),
        counters(T3, [1_000, 400, 100], [1_000, 400, 100]),
        counters(T3, [2_500, 1_400, 150], [1_500, 1_000, 50]),
        counters(T3, [4_100, 2_800, 190], [1_600, 1_400, 40]),
    ]);
    rows
}

/// The file of an edit that kept the first turn: its totals go on from that turn. Its two turns ran
/// at `one` and at `two`.
fn billed_edit(one: &str, two: &str) -> Vec<String> {
    vec![
        edited_head(E0),
        model(E1),
        counters(one, [1_700, 700, 120], [700, 300, 20]),
        counters(two, [3_600, 2_400, 135], [1_900, 1_700, 15]),
    ]
}

/// The billed input, the cached input and the output of the seat.
fn billed(seen: &crate::usage::Observation) -> [u64; 3] {
    let tokens = &seen.sessions[0].seats[0].tokens;
    [tokens.input, tokens.cache_read, tokens.output]
}

/// The known tokens and the coverage of each of the six hours of the seat.
fn hours(report: &str) -> Vec<(i64, String)> {
    use crate::json::Value;
    fn items(value: &crate::json::Value, key: &str) -> Vec<crate::json::Value> {
        match value.get(key) {
            Some(crate::json::Value::Arr(items)) => items.clone(),
            other => panic!("{key}: {other:?}"),
        }
    }
    let report = crate::json::parse(report.trim()).expect("a report");
    let session = items(&report, "sessions").remove(0);
    let seat = items(&session, "seats").remove(0);
    items(&seat, "hours")
        .iter()
        .map(|hour| match hour.get("known_tokens") {
            Some(Value::Num(tokens)) => {
                let coverage = hour.get_str("coverage").unwrap_or_default();
                (*tokens, coverage.to_owned())
            }
            other => panic!("known_tokens: {other:?}"),
        })
        .collect()
}

fn complete(tokens: [i64; 6]) -> Vec<(i64, String)> {
    tokens.map(|known| (known, "complete".to_owned())).to_vec()
}

/// Codex bills every turn once, in the file that holds it. The first file starts at zero. A file of
/// an edit starts at what it kept, its first total less its first last call.
///
/// Kills: the first file alone, the newest file alone, a sum of the last totals (the kept turns
/// twice) and one run of counters over all files.
#[test]
fn codexrewind171_usage_counts_every_billed_turn_once() {
    let rig = Rig::new("billed");
    rig.write(&first(), &billed_first());
    rig.write(
        &edit("2026-09-08", "09-30-00", SAME_DAY),
        &billed_edit(E1, E1),
    );
    // A second edit, days later, that kept the first turn of the edit before.
    let again = [
        edited_head(L0),
        model(L1),
        counters(L1, [2_200, 900, 130], [500, 200, 10]),
    ];
    rig.write(&edit("2026-09-13", "10-00-00", LATEST), &again);
    let (seen, _) = rig.usage(LOOK);
    // 4100, 2800, 190 and 2600, 2000, 35 and 500, 200, 10; cached input is not billed as input.
    assert_eq!(billed(&seen), [2_200, 5_000, 235]);
    assert!(!seen.sessions[0].seats[0].approximate, "{seen:?}");
}

/// Kills: a first turn of an edit that is lost, hours before it that count as unknown, and one run of
/// counters over both files.
#[test]
fn codexrewind171_the_hours_hold_the_turns_of_both_files() {
    let rig = Rig::new("hours");
    rig.write(&first(), &billed_first());
    rig.write(
        &edit("2026-09-08", "09-30-00", SAME_DAY),
        &billed_edit("2026-09-08T10:40:00.000Z", "2026-09-08T11:20:00.000Z"),
    );
    // 11:30: the hours from 06:00 to 11:00.
    let (_, report) = rig.usage(SINCE + 9_000);
    assert_eq!(hours(&report), complete([0, 0, 0, 4_290, 720, 1_915]));
}

/// GREEN on C1: a guard.
///
/// Kills: a seat that reads as unreadable, or hours that read as unknown, because the newest file
/// has no count yet.
#[test]
fn codexrewind171_an_edit_with_no_count_yet_keeps_the_numbers() {
    let rig = Rig::new("nocount");
    rig.write(&first(), &billed_first());
    rig.write(
        &edit("2026-09-08", "09-30-00", SAME_DAY),
        &[edited_head(E0)],
    );
    let (seen, report) = rig.usage(SINCE + 3_600);
    let seat = &seen.sessions[0].seats[0];
    assert_eq!(seat.coverage, crate::usage::Coverage::Read, "{seen:?}");
    assert_eq!(seat.model, "gpt-5.6-luna");
    assert_eq!(billed(&seen), [1_300, 2_800, 190]);
    // 10:00: the hours from 05:00 to 10:00.
    assert_eq!(hours(&report), complete([0, 0, 0, 0, 4_290, 0]));
}

/// The edited message is long, as with a picture in it: the first count of the edit lies past 256 KiB.
///
/// Kills: a start value that is read from a short first part of a large file.
#[test]
fn codexrewind171_the_start_value_is_found_behind_a_long_first_message() {
    let rig = Rig::new("longedit");
    rig.write(&first(), &billed_first());
    let long = "x".repeat(400 * 1024);
    let mut edited = vec![edited_head(E0), said(E1, &long)];
    edited.extend(billed_edit(E1, E1).into_iter().skip(1));
    rig.write(&edit("2026-09-08", "09-30-00", SAME_DAY), &edited);
    let (seen, _) = rig.usage(SINCE + 3_600);
    let seat = &seen.sessions[0].seats[0];
    assert_eq!(seat.coverage, crate::usage::Coverage::Read, "{seen:?}");
    assert_eq!(billed(&seen), [1_900, 4_800, 225]);
}

/// Without its first last call a file of an edit has no start value: ae does not guess one.
#[test]
fn codexrewind171_an_edit_without_a_start_value_is_unreadable() {
    let rig = Rig::new("nostart");
    rig.write(&first(), &billed_first());
    let alone = r#"{"type":"token_count","info":{"total_token_usage":{"input_tokens":1700,"cached_input_tokens":700,"output_tokens":120}}}"#;
    let edited = [edited_head(E0), model(E1), row(E1, "event_msg", alone)];
    rig.write(&edit("2026-09-08", "09-30-00", SAME_DAY), &edited);
    let (seen, _) = rig.usage(SINCE + 3_600);
    let coverage = &seen.sessions[0].seats[0].coverage;
    assert!(
        matches!(coverage, crate::usage::Coverage::Unreadable(_)),
        "{seen:?}"
    );
}
