//! Slice topiclive184: a topic card shows the sessions of its `running` items
//! with their live state.
//!
//! Oracle: the owner order of 1 January 2027, the accepted design and the
//! lead's rulings. The orchestrator writes the same checkpoint as before, ae
//! binds each local name to the session that carries it at that moment, and
//! only a session still proven to be that one shows a word and an age. A name
//! that was used again, moved or lost shows its text alone.
//!
//! Every cell drives the real `ae memo` and the real `ae web` on a private
//! tmux server, or renders the state document from memo text.

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::Arc;

use ae::time::Timestamp;
use ae::topic::{self, Group, Source};
use ae::web::state::{Read as Snapshot, render};

use super::super::{Selector, ServerId, capture_tmux};
use super::{
    Duration, ORCH, OwnedChild, Path, Rig, Value, WAIT, Web, await_evidence, cli, fs, json, live,
    pane, publish, record, tmux, uuid, write,
};

/// A count older than 15 s is none; the rest is margin for a loaded host.
const EXPIRY: Duration = Duration::from_secs(40);
/// The state answer is rendered at most once per second.
const RENDER: Duration = Duration::from_millis(1_100);
const SCHEMA: &str = "schema=2\n";
/// A checkpoint with one local name, as its writer types it.
const WORK: &str = "state: moving | running: a (one)";

/// One line of a card: the name, its word and its last activity.
type Line = (String, Option<String>, Option<i64>);

fn told(name: &str, word: &str, at: Option<i64>) -> Line {
    (name.to_owned(), Some(word.to_owned()), at)
}

fn text_only(name: &str) -> Line {
    (name.to_owned(), None, None)
}

/// One desk, its proved orchestrator seat and the sessions a cell adds. The
/// rig's own session stands by with no session id and no ae marker.
struct Desk {
    rig: Rig,
    seat: PathBuf,
    pane: String,
    now: i64,
}

impl Desk {
    fn new(tag: &str) -> Self {
        let rig = Rig::new(tag, "codex", 0);
        let orch = pane(&rig, true, ORCH, "main");
        let overlay = rig.scratch.join("orchestrator.config");
        write(&overlay, "[workspace]\norchestrator = true\n");
        let role = format!(
            "{SCHEMA}layout=lead-pair\nmeta_agent=true\nlocal_config={}\nmain_pane={orch}\n",
            overlay.display()
        );
        record(&rig, ORCH, 3, &[("main", "lead")], &role);
        live(&rig, ORCH, 3);
        publish(&rig, ORCH, &[("lead", "idle", &orch, "")]);
        write(&rig.scratch.join("config"), "[workspace]\n");
        Self {
            seat: rig.scratch.join("sessions").join(ORCH),
            pane: orch,
            now: Timestamp::now().epoch(),
            rig,
        }
    }

    fn dir(&self, name: &str) -> PathBuf {
        self.rig.scratch.join("sessions").join(name)
    }

    /// A running session of one seat that publishes `state`.
    fn worker(&self, name: &str, index: u8, state: &str, ago: Option<i64>) -> String {
        let seat = worker(&self.rig, name, index, state);
        self.active(name, ago);
        seat
    }

    /// A stopped session: its record alone.
    fn stopped(&self, name: &str, index: u8, ago: Option<i64>) {
        record(&self.rig, name, index, &[("main", "lead")], SCHEMA);
        self.active(name, ago);
    }

    /// Where a second record of `name` stands, in the worktree layout.
    fn second(&self, name: &str) -> PathBuf {
        self.rig.scratch.join("worktrees/tree/.ae").join(name)
    }

    fn claimed_twice(&self, name: &str) {
        let second = self.second(name);
        fs::create_dir_all(&second)
            .and_then(|()| fs::copy(self.dir(name).join("meta"), second.join("meta")))
            .unwrap_or_else(|error| panic!("second record of {name}: {error}"));
    }

    /// An earlier seat of this desk, ended and archived with the memo `rows`.
    fn archived(&self, rows: &[(&str, &str)]) {
        let dir = self.dir("old-seat");
        fs::create_dir_all(dir.join("messages"))
            .and_then(|()| fs::create_dir_all(self.rig.scratch.join("archive")))
            .unwrap_or_else(|error| panic!("earlier seat: {error}"));
        let root = &self.rig.scratch;
        let meta = format!(
            "schema=2\nsession=old-seat\nsession_id={}\nsession_id_origin=session\n\
             mode=worktree\nlayout=lead-pair\nseat.main=lead\nseat.worker.0=colead\n\
             tmux_server_kind=socket\ntmux_server={}\nmeta_agent=true\nlocal_config={}\n",
            id(4),
            root.join("no-server").display(),
            root.join("orchestrator.config").display(),
        );
        write(&dir.join("meta"), &meta);
        write(&dir.join("events.jsonl"), "");
        let rows: Vec<String> = rows
            .iter()
            .map(|(slug, text)| format!("2026-12-01T12:00:00Z\tlead\ttopic-{slug}\t{text}\n"))
            .collect();
        write(&dir.join("memo.tsv"), &rows.concat());
        let out = cli::ae()
            .env("AE_HOME", root)
            .arg("_archive-publish")
            .arg(&dir)
            .args(["not-managed", "-", "-", "-", "2026-12-02T12:00:00Z"])
            .output()
            .unwrap_or_else(|error| panic!("archive the earlier seat: {error}"));
        assert!(
            out.status.success(),
            "archive the earlier seat: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        fs::remove_dir_all(&dir).unwrap_or_else(|error| panic!("earlier seat: {error}"));
    }

    fn active(&self, name: &str, ago: Option<i64>) {
        if let Some(ago) = ago {
            activity(&self.rig, name, self.now - ago);
        }
    }

    /// `ae memo add` in the session at `dir`, from `pane`: whether it
    /// succeeded and what it printed.
    fn tried(&self, (dir, pane): (&Path, &str), key: &str, text: &str) -> (bool, String) {
        let out = cli::ae()
            .env("TMUX", format!("{},0,0", self.rig.sock.display()))
            .env("TMUX_PANE", pane)
            .env_remove("AE_SENDER_OVERRIDE")
            .arg("_memo")
            .arg(dir)
            .args(["add", "--topic", key, text])
            .output()
            .unwrap_or_else(|error| panic!("memo add: {error}"));
        let said = [out.stdout, out.stderr].concat();
        (
            out.status.success(),
            String::from_utf8_lossy(&said).into_owned(),
        )
    }

    /// An `ae memo add` that saves its text and says so.
    fn add(&self, from: (&Path, &str), key: &str, text: &str) {
        assert_eq!(
            self.tried(from, key, text),
            (true, format!("saved under {key}\n")),
            "the checkpoint is saved"
        );
    }

    /// The seat's own checkpoint of topic `slug`.
    fn checkpoint(&self, slug: &str, text: &str) {
        self.add((&self.seat, &self.pane), &format!("topic-{slug}"), text);
    }

    /// A row of the seat's memo as a hand or an older ae left it.
    fn row(&self, slug: &str, text: &str) {
        let at = Timestamp::from_epoch(self.now);
        ae::store::open(&self.seat)
            .append_memo(format!("{at}\tlead\ttopic-{slug}\t{text}\n").as_bytes())
            .unwrap_or_else(|error| panic!("memo row: {error}"));
    }

    fn web(&self) -> (OwnedChild, Web) {
        Web::start(&self.rig.scratch, &self.rig.sock, &self.gates())
    }

    fn gates(&self) -> PathBuf {
        let gates = self.rig.scratch.join("read-gates");
        fs::create_dir_all(&gates).unwrap_or_else(|error| panic!("read gates: {error}"));
        gates
    }

    fn says(&self, name: &str, pane: &str, state: &str) {
        publish(&self.rig, name, &[("lead", state, pane, "")]);
    }
}

/// A running session of one seat, stamped with its own id, whose watchdog
/// published `state`; an empty `state` is a session that published nothing.
pub(crate) fn worker(rig: &Rig, name: &str, index: u8, state: &str) -> String {
    let seat = pane(rig, true, name, "main");
    record(rig, name, index, &[("main", "lead")], SCHEMA);
    live(rig, name, index);
    if !state.is_empty() {
        publish(rig, name, &[("lead", state, &seat, "")]);
    }
    seat
}

/// A stopped session: its record alone.
pub(crate) fn stopped(rig: &Rig, name: &str, index: u8) {
    record(rig, name, index, &[("main", "lead")], SCHEMA);
}

/// The id of the fixture session `index`.
pub(crate) fn id(index: u8) -> String {
    uuid(index)
}

/// One journal record of `name` at `epoch`: its last activity.
pub(crate) fn activity(rig: &Rig, name: &str, epoch: i64) {
    let at = Timestamp::from_epoch(epoch);
    journal(
        rig,
        name,
        &format!(r#"{{"ts":"{at}","actor":"lead","action":"memo","summary":"a note"}}"#),
    );
}

/// The one seat of `name` asks the human at `epoch`.
pub(crate) fn asks(rig: &Rig, name: &str, index: u8, (slot, agent): (&str, &str), epoch: i64) {
    let (at, id) = (Timestamp::from_epoch(epoch), uuid(index));
    journal(
        rig,
        name,
        &format!(
            r#"{{"ts":"{at}","actor":"{agent}","actor_slot":"{slot}","actor_session":"{name}","actor_session_id":"{id}","actor_launch_id":"launch-{agent}","action":"state","ref":"waiting-user","summary":"Which of the two releases goes first?"}}"#
        ),
    );
}

fn journal(rig: &Rig, name: &str, line: &str) {
    let path = rig.scratch.join("sessions").join(name).join("events.jsonl");
    write(&path, &format!("{line}\n"));
}

/// The listener process for a browser: its unspent startup link.
pub(crate) fn listener(rig: &Rig) -> (OwnedChild, u16, String) {
    let (child, port, line) =
        Web::listen(&rig.scratch, &rig.sock, &rig.scratch.join("no-gate"), None);
    let url = line
        .strip_prefix("ae web: ")
        .unwrap_or_else(|| panic!("missing ae web prefix on the startup line"));
    (child, port, url.to_owned())
}

/// The text column of every row of the memo at `dir`.
fn texts(dir: &Path) -> Vec<String> {
    fs::read_to_string(dir.join("memo.tsv"))
        .unwrap_or_else(|error| panic!("memo of {}: {error}", dir.display()))
        .lines()
        .map(|line| {
            let cells: Vec<&str> = line.split('\t').collect();
            assert_eq!(cells.len(), 4, "one row of four columns: {line:?}");
            cells[3].to_owned()
        })
        .collect()
}

fn names_an_id(text: &str) -> bool {
    text.contains("0199c0de-")
}

/// The `running` object of desk row `slug`.
fn running<'a>(document: &'a Value, slug: &str) -> &'a Value {
    let groups = match document.get("desk").and_then(|desk| desk.get("groups")) {
        Some(Value::Arr(groups)) => groups,
        other => panic!("desk groups: {other:?}"),
    };
    groups
        .iter()
        .filter_map(|group| match group.get("rows") {
            Some(Value::Arr(rows)) => Some(rows),
            _ => None,
        })
        .flatten()
        .find(|row| row.get_str("slug") == Some(slug))
        .and_then(|row| row.get("running"))
        .unwrap_or_else(|| panic!("desk row #{slug}"))
}

/// The session lines of desk row `slug` and how many more it counts.
fn lines(document: &Value, slug: &str) -> (Vec<Line>, i64) {
    let shown = running(document, slug);
    let Some(Value::Arr(found)) = shown.get("sessions") else {
        panic!("running.sessions of #{slug}: {shown}");
    };
    let Some(Value::Num(more)) = shown.get("sessions_more") else {
        panic!("running.sessions_more of #{slug}: {shown}");
    };
    let found = found
        .iter()
        .map(|line| {
            let name = line.get_str("name").unwrap_or_else(|| panic!("{line}"));
            let word = match line.get("state") {
                Some(Value::Null) => None,
                Some(Value::Str(word)) => Some(word.clone()),
                other => panic!("state of {name}: {other:?}"),
            };
            let at = match line.get("at") {
                Some(Value::Null) => None,
                Some(Value::Num(at)) => Some(*at),
                other => panic!("at of {name}: {other:?}"),
            };
            (name.to_owned(), word, at)
        })
        .collect();
    (found, *more)
}

/// Poll until every card of `wanted` shows exactly its lines and nothing
/// further, in ONE answer. Returns that answer.
fn shows(web: &Web, within: Duration, wanted: &[(&str, Vec<Line>)]) -> Value {
    let mut last = String::new();
    await_evidence(within, || {
        let document = web.state(None).json();
        let seen: Vec<_> = wanted
            .iter()
            .map(|(slug, _)| lines(&document, slug))
            .collect();
        let whole = wanted
            .iter()
            .zip(&seen)
            .all(|((_, want), (got, more))| got == want && *more == 0);
        last = format!("{seen:?}");
        whole.then_some(document)
    })
    .unwrap_or_else(|| panic!("wanted {wanted:?}, last saw {last}"))
}

/// The session names beside the work that runs are bound where they are
/// written: each local name that exactly one session with a readable id
/// carries, once, in first-occurrence order, in one field behind the writer's
/// own words. Every other name stays text and takes no good name with it: a
/// session without an id, a name two records claim, an id two names claim, a
/// session whose liveness ae cannot tell, a part of a name, another case, a
/// session of another machine and a name nobody has.
#[test]
fn topiclive_a_checkpoint_binds_each_session_it_can_prove() {
    let desk = Desk::new("tla");
    desk.worker("good-one", 10, "working", Some(60));
    desk.stopped("asleep", 11, Some(60));
    desk.worker("noid", 12, "working", Some(60));
    let bare = desk.dir("noid").join("meta");
    let text = fs::read_to_string(&bare).unwrap_or_else(|error| panic!("meta: {error}"));
    write(
        &bare,
        &text.replace(&format!("session_id={}\n", id(12)), ""),
    );
    desk.stopped("double", 13, Some(60));
    desk.claimed_twice("double");
    desk.stopped("twin-a", 14, Some(60));
    desk.stopped("twin-b", 14, Some(60));
    desk.stopped("lost", 15, Some(60));
    let unread = desk.dir("lost").join("meta");
    let text = fs::read_to_string(&unread).unwrap_or_else(|error| panic!("meta: {error}"));
    let text: String = text
        .lines()
        .filter(|row| !row.starts_with("tmux_server"))
        .fold(String::new(), |kept, row| kept + row + "\n");
    write(&unread, &text);

    // A card keeps five names, so each one here stands within the first five,
    // and a good name last proves that the ones before it were read.
    let (good, rest) = (id(10), id(11));
    let said = [
        (
            r"title: Bind | state: moving | running: build \| test (good-one); again (good-one); a (noid); b (double); c (twin-a); d (asleep) | next: read the log (lost)",
            format!("good-one={good};asleep={rest}"),
        ),
        (
            "state: moving | running: a (twin-b); b (lost); c (nothere); d (host/asleep); e (good-one)",
            format!("good-one={good}"),
        ),
        (
            "state: moving | running: a (good-on); b (GOOD-ONE); c (host/good-one); d (asleep)",
            format!("asleep={rest}"),
        ),
    ];
    for (at, (words, _)) in said.iter().enumerate() {
        desk.checkpoint(&format!("bind-{at}"), words);
    }
    assert_eq!(
        texts(&desk.seat),
        said.map(|(words, ids)| format!("{words} | running-ids: v1 {ids}")),
        "the writer's words, then one field with the proven sessions"
    );

    // Nothing proven: the words alone carry no id.
    let plain = "state: moving | running: a (nothere); b (host/good-one); read everything";
    desk.checkpoint("plain", plain);
    let saved = texts(&desk.seat);
    assert_eq!(saved.len(), 4, "{saved:?}");
    assert!(
        saved[3].starts_with(plain) && !names_an_id(&saved[3]),
        "{saved:?}"
    );
}

/// A memo that is no checkpoint of the orchestrator keeps every byte: another
/// key, a key that is no topic, a checkpoint without running work, an escaped
/// bar that is no field, and the same checkpoint from an ordinary session. One
/// bound checkpoint beside them proves that the session can be bound.
#[test]
fn topiclive_every_other_memo_keeps_its_bytes() {
    let desk = Desk::new("tlb");
    let worker = desk.worker("good-one", 10, "working", Some(60));
    let seat = (desk.seat.as_path(), desk.pane.as_str());
    let words = "state: moving | running: build (good-one)";
    let plain = [
        ("release-notes", words),
        ("topic-Not-A-Slug", words),
        ("topic-quiet", "title: Quiet | what: build (good-one)"),
        (
            "topic-escaped",
            r"what: read \| running: build (good-one) | state: quiet",
        ),
    ];
    for (key, text) in plain {
        desk.add(seat, key, text);
    }
    assert_eq!(texts(&desk.seat), plain.map(|(_, text)| text.to_owned()));

    let home = desk.dir("good-one");
    desk.add((&home, &worker), "topic-release", words);
    assert_eq!(texts(&home), [words], "an ordinary session binds nothing");

    desk.checkpoint("release", words);
    assert_eq!(
        texts(&desk.seat).last(),
        Some(&format!("{words} | running-ids: v1 good-one={}", id(10)))
    );
}

/// A checkpoint whose journal record fails is one row, bound like any other,
/// and the command says what failed, as for every memo.
#[test]
fn topiclive_a_failed_journal_record_leaves_one_bound_checkpoint() {
    let desk = Desk::new("tli");
    desk.worker("good-one", 10, "working", Some(60));
    let journal = desk.seat.join("events.jsonl");
    fs::remove_file(&journal)
        .and_then(|()| fs::create_dir(&journal))
        .unwrap_or_else(|error| panic!("a journal no record reaches: {error}"));
    let words = "state: moving | running: build (good-one)";
    let (saved, said) = desk.tried((&desk.seat, &desk.pane), "topic-cut", words);
    assert!(
        !saved && said.contains("memo recorded in memo.tsv but its event was not emitted"),
        "{said}"
    );
    assert_eq!(
        texts(&desk.seat),
        [format!("{words} | running-ids: v1 good-one={}", id(10))]
    );
}

/// A fleet read that lost one of its sources proves no name: a second session
/// of that name may sit in the part it could not read. The checkpoint is saved
/// all the same. With the source back, the same words are bound.
#[test]
fn topiclive_a_lost_part_of_the_fleet_binds_nothing_and_loses_no_checkpoint() {
    let desk = Desk::new("tlc");
    desk.worker("good-one", 10, "working", Some(60));
    let words = "state: moving | running: build (good-one)";
    let trees = desk.rig.scratch.join("worktrees");
    write(&trees, "a file where the fleet keeps its worktrees");
    desk.checkpoint("lost", words);
    fs::remove_file(&trees).unwrap_or_else(|error| panic!("worktrees: {error}"));
    desk.checkpoint("back", words);
    let saved = texts(&desk.seat);
    assert_eq!(
        saved.last(),
        Some(&format!("{words} | running-ids: v1 good-one={}", id(10))),
        "the whole fleet proves the name"
    );
    assert!(
        saved[0].starts_with(words) && !names_an_id(&saved[0]),
        "{saved:?}"
    );
}

/// The working and the waiting session of card `one` change places. The fleet
/// counts as before, so only the cards can give the answer its new tag.
fn trade_places(desk: &Desk, web: &Web, (works, waits): (&str, &str)) {
    let now = desk.now;
    let answer = web.state(None);
    let (tag, document) = (answer.header("etag").map(str::to_owned), answer.json());
    desk.says("s-works", works, "waiting-agent");
    desk.says("s-waits", waits, "working");
    let swapped = shows(
        web,
        WAIT,
        &[(
            "one",
            vec![
                told("s-works", "waits", Some(now - 60)),
                told("s-back", "works", Some(now - 120)),
                told("s-waits", "works", Some(now - 180)),
                told("s-asks", "needs you", Some(now - 240)),
                told("s-done", "rests", Some(now - 300)),
            ],
        )],
    );
    assert_eq!(
        swapped.get("fleet"),
        document.get("fleet"),
        "setup: the same totals"
    );
    let after = web.state(None).header("etag").map(str::to_owned);
    assert!(
        tag.is_some() && after.is_some() && after != tag,
        "{tag:?} and {after:?}"
    );
}

/// Each proven session shows one word of the owner's and the moment of its
/// last ae activity: a working or background seat works, a seat that waits for
/// an agent waits, a person's turn wins over work, a seat that is done or idle
/// rests, a stopped session is stopped, and a stale seat or one that published
/// nothing is unknown. No id and no session the cards do not name reaches the
/// page, and the topic answer, which a page may hold for longer, tells no
/// state at all.
#[test]
fn topiclive_a_card_tells_each_session_in_the_words_of_the_owner() {
    let desk = Desk::new("tld");
    let now = desk.now;
    let works = desk.worker("s-works", 10, "working", Some(60));
    let back = desk.worker("s-back", 11, "", Some(120));
    publish(&desk.rig, "s-back", &[("lead", "idle", &back, "1")]);
    let waits = desk.worker("s-waits", 12, "waiting-agent", Some(180));
    let main = pane(&desk.rig, true, "s-asks", "main");
    let peer = pane(&desk.rig, false, "s-asks", "worker.0");
    record(
        &desk.rig,
        "s-asks",
        13,
        &[("main", "lead"), ("worker.0", "peer")],
        SCHEMA,
    );
    live(&desk.rig, "s-asks", 13);
    publish(
        &desk.rig,
        "s-asks",
        &[
            ("lead", "working", &main, ""),
            ("peer", "waiting-user", &peer, ""),
        ],
    );
    asks(&desk.rig, "s-asks", 13, ("worker.0", "peer"), now - 240);
    desk.worker("s-done", 14, "done", Some(300));
    desk.worker("s-idle", 15, "idle", Some(360));
    desk.worker("s-stale", 16, "stale", Some(420));
    desk.worker("s-mute", 17, "", None);
    desk.stopped("s-off", 18, Some(480));
    desk.worker("s-unnamed", 19, "working", Some(540));
    desk.checkpoint(
        "one",
        "state: moving | running: a (s-works); b (s-back); c (s-waits); d (s-asks); e (s-done)",
    );
    desk.checkpoint(
        "two",
        "state: moving | running: f (s-idle); g (s-stale); h (s-mute); i (s-off); j (host/s-works)",
    );

    let (_child, web) = desk.web();
    let document = shows(
        &web,
        WAIT,
        &[
            (
                "one",
                vec![
                    told("s-works", "works", Some(now - 60)),
                    told("s-back", "works", Some(now - 120)),
                    told("s-waits", "waits", Some(now - 180)),
                    told("s-asks", "needs you", Some(now - 240)),
                    told("s-done", "rests", Some(now - 300)),
                ],
            ),
            (
                "two",
                vec![
                    told("s-idle", "rests", Some(now - 360)),
                    told("s-stale", "unknown", Some(now - 420)),
                    told("s-mute", "unknown", None),
                    told("s-off", "stopped", Some(now - 480)),
                    text_only("host/s-works"),
                ],
            ),
        ],
    );
    let whole = document.render();
    for index in 10..=19 {
        assert!(!whole.contains(&id(index)), "session id {index}: {whole}");
    }
    assert!(!whole.contains("s-unnamed"), "an unnamed session: {whole}");

    trade_places(&desk, &web, (&works, &waits));

    for slug in ["one", "two"] {
        let topic = web.authenticated(&format!("/api/topic/{slug}"), None);
        let fields = topic.json();
        let running = fields
            .get("fields")
            .and_then(|fields| fields.get("running"))
            .unwrap_or_else(|| panic!("running of #{slug}"));
        assert!(running.get("items").is_some(), "{running}");
        assert!(
            running.get("sessions").is_none(),
            "a held topic answer must not carry a state: {running}"
        );
    }
}

/// The ids decide, never the name. Each session below was proven first and
/// then changed: another session took its name, another stamp or none stands
/// on its tmux session, it was renamed, its record is gone, its record names
/// another tmux server that does not hold it, it lost the ae marker, a stopped
/// one came back as another, or a second record claims its name or its id. All
/// of them fall back to their text. A session that only stopped is stopped. A
/// stamp that is right again is believed again, and so is a session whose
/// second claim is gone.
#[test]
fn topiclive_a_name_used_again_never_shows_the_other_session() {
    let desk = Desk::new("tle");
    let now = desk.now;
    let (first, second) = (
        ["r-reborn", "r-stamp", "r-bare", "r-renamed", "r-gone"],
        ["r-away", "r-unowned", "r-ended", "r-cold", "r-same"],
    );
    let third = ["r-twice", "r-shared"];
    for (index, name) in (20..).zip(first.iter().chain(&second).chain(&third)) {
        if *name == "r-cold" {
            desk.stopped(name, index, Some(60));
        } else {
            desk.worker(name, index, "working", Some(60));
        }
    }
    let canary = desk.worker("r-canary", 40, "working", Some(60));
    let items = |names: &[&str]| {
        let items: Vec<String> = names.iter().map(|name| format!("work ({name})")).collect();
        format!("state: moving | running: {}", items.join("; "))
    };
    desk.checkpoint("first", &items(&first));
    desk.checkpoint("second", &items(&second));
    desk.checkpoint("third", &items(&third));
    desk.checkpoint("canary", &items(&["r-canary"]));

    let (_child, web) = desk.web();
    let all = |names: &[&str]| -> Vec<Line> {
        names
            .iter()
            .map(|name| {
                let word = if *name == "r-cold" {
                    "stopped"
                } else {
                    "works"
                };
                told(name, word, Some(now - 60))
            })
            .collect()
    };
    shows(
        &web,
        WAIT,
        &[
            ("first", all(&first)),
            ("second", all(&second)),
            ("third", all(&third)),
        ],
    );

    let _away = change_each(&desk);

    // Two flips of the canary: the second one is read by a fleet read that
    // started after every change above.
    for (state, word) in [("waiting-agent", "waits"), ("working", "works")] {
        desk.says("r-canary", &canary, state);
        shows(
            &web,
            WAIT,
            &[("canary", vec![told("r-canary", word, Some(now - 60))])],
        );
    }
    let document = web.state(None).json();
    assert_eq!(
        lines(&document, "first"),
        (first.map(text_only).to_vec(), 0),
        "another or no session stands behind each name"
    );
    assert_eq!(
        lines(&document, "second"),
        (
            vec![
                text_only("r-away"),
                text_only("r-unowned"),
                told("r-ended", "stopped", Some(now - 60)),
                text_only("r-cold"),
                told("r-same", "works", Some(now - 60)),
            ],
            0
        )
    );
    assert_eq!(
        lines(&document, "third"),
        (third.map(text_only).to_vec(), 0),
        "two records claim the name, or the id"
    );

    for claim in [desk.second("r-twice"), desk.dir("r-other")] {
        fs::remove_dir_all(&claim).unwrap_or_else(|error| panic!("second claim: {error}"));
    }
    let right = id(21);
    tmux(
        &desk.rig,
        &["set-option", "-t", "r-stamp", "@ae_session_uuid", &right],
    );
    let mut back = first.map(text_only).to_vec();
    back[1] = told("r-stamp", "works", Some(now - 60));
    shows(&web, WAIT, &[("first", back), ("third", all(&third))]);
}

/// Change every session of the cell but `r-same`, each in its own way, and
/// leave the second server that `r-away` now names.
fn change_each(desk: &Desk) -> Away {
    let rig = &desk.rig;
    record(rig, "r-reborn", 50, &[("main", "lead")], SCHEMA);
    live(rig, "r-reborn", 50);
    let other = id(51);
    tmux(
        rig,
        &["set-option", "-t", "r-stamp", "@ae_session_uuid", &other],
    );
    tmux(
        rig,
        &["set-option", "-u", "-t", "r-bare", "@ae_session_uuid"],
    );
    tmux(rig, &["rename-session", "-t", "r-renamed", "r-new-name"]);
    fs::rename(desk.dir("r-renamed"), desk.dir("r-new-name"))
        .unwrap_or_else(|error| panic!("rename the record: {error}"));
    swap(
        &desk.dir("r-new-name"),
        "session=r-renamed",
        "session=r-new-name",
    );
    tmux(rig, &["kill-session", "-t", "r-gone"]);
    fs::remove_dir_all(desk.dir("r-gone")).unwrap_or_else(|error| panic!("record: {error}"));
    let here = format!("tmux_server={}", rig.sock.display());
    let away = Away::start(rig);
    let there = format!("tmux_server={}", away.0.display());
    swap(&desk.dir("r-away"), &here, &there);
    tmux(
        rig,
        &["set-environment", "-u", "-t", "r-unowned", "AE_SESSION"],
    );
    tmux(rig, &["kill-session", "-t", "r-ended"]);
    swap(&desk.dir("r-cold"), &id(28), &id(52));
    desk.claimed_twice("r-twice");
    desk.stopped("r-other", 31, None);
    away
}

/// A second tmux server that answers and holds none of the desk's sessions.
struct Away(PathBuf, PathBuf);

impl Away {
    fn start(rig: &Rig) -> Self {
        let away = Self(rig.scratch.join("sock-away"), rig.scratch.clone());
        assert!(
            away.tmux(&[
                "-f",
                "/dev/null",
                "new-session",
                "-d",
                "-s",
                "elsewhere",
                "sleep",
                "600",
            ]),
            "setup: the second server"
        );
        away
    }

    fn tmux(&self, tail: &[&str]) -> bool {
        let server = ServerId::Selected(Selector::Socket(self.0.clone()));
        let mut args = ae::tmux::server_args(&server);
        args.extend(tail.iter().map(|arg| (*arg).to_owned()));
        capture_tmux(&args, &self.1).succeeded
    }
}

impl Drop for Away {
    fn drop(&mut self) {
        self.tmux(&["kill-server"]);
    }
}

/// Replace the one `old` in the meta at `dir` with `new`.
fn swap(dir: &Path, old: &str, new: &str) {
    let meta = dir.join("meta");
    let text = fs::read_to_string(&meta).unwrap_or_else(|error| panic!("meta: {error}"));
    assert_eq!(text.matches(old).count(), 1, "setup: one {old:?} in {text}");
    write(&meta, &text.replace(old, new));
}

/// A topic, the texts of its records in order and the lines its card shows.
type Case = (&'static str, Vec<String>, Vec<Line>);

/// The id fields of a hand or of another version, over the working session
/// `one` and the waiting session `two`, both last active `at`.
fn damaged(at: Option<i64>) -> Vec<Case> {
    let (one, two) = (id(10), id(11));
    let loud = one.to_ascii_uppercase();
    let both = "state: moving | running: a (one); b (two)";
    let bound = || vec![told("one", "works", at)];
    let bare = || vec![text_only("one")];
    vec![
        (
            "whole",
            vec![format!("{both} | running-ids: v1 one={one};two={two}")],
            vec![told("one", "works", at), told("two", "waits", at)],
        ),
        (
            "half",
            vec![format!("{both} | running-ids: v1 two={two}")],
            vec![text_only("one"), told("two", "waits", at)],
        ),
        ("old", vec![WORK.to_owned()], bare()),
        (
            "doubled",
            vec![format!("{WORK} | running-ids: v1 one={one};one={two}")],
            bare(),
        ),
        (
            "shared",
            vec![format!("{both} | running-ids: v1 one={one};two={one}")],
            vec![text_only("one"), text_only("two")],
        ),
        (
            "foreign",
            vec![format!("{WORK} | running-ids: v1 one={two}")],
            bare(),
        ),
        (
            "loud",
            vec![format!("{WORK} | running-ids: v1 one={loud}")],
            bare(),
        ),
        (
            "later-version",
            vec![format!("{WORK} | running-ids: v2 one={one}")],
            bare(),
        ),
        (
            "no-version",
            vec![format!("{WORK} | running-ids: one={one}")],
            bare(),
        ),
        (
            "emptied",
            vec![format!(
                "{WORK} | running-ids: v1 one={one} | running-ids: v1"
            )],
            bare(),
        ),
        (
            "elsewhere",
            vec![format!(
                "{WORK} | running-ids: v1 one={one} | running: b (two)"
            )],
            vec![text_only("two")],
        ),
        (
            "inherited",
            vec![
                format!("{WORK} | running-ids: v1 one={one}"),
                "last: a later note".to_owned(),
            ],
            bound(),
        ),
        (
            "replaced",
            vec![
                format!("{WORK} | running-ids: v1 one={one}"),
                WORK.to_owned(),
            ],
            bare(),
        ),
        (
            "orphan",
            vec![WORK.to_owned(), format!("running-ids: v1 one={one}")],
            bare(),
        ),
        (
            "remote",
            vec![format!(
                "state: moving | running: a (host/one) | running-ids: v1 host/one={one}"
            )],
            vec![text_only("host/one")],
        ),
    ]
}

/// The id field is a machine's line in a file a hand can edit. Only one whole,
/// canonical mapping of this very record binds a name: a doubled pair, one id
/// for two names, an id of another session, an id that is not canonical,
/// another version or none, and a mapping that a later one in the same record
/// replaces bind nothing. A later record inherits the running list whole or
/// replaces it whole: an id never moves to a list of another record. A record
/// copied with its id field is a new claim and binds nothing. The records of an
/// archived seat follow the same rules: a binding outlives the seat that wrote
/// it, and an old name alone stays a name.
#[test]
fn topiclive_a_damaged_or_borrowed_id_field_binds_nothing() {
    let desk = Desk::new("tlf");
    let at = Some(desk.now - 60);
    desk.worker("one", 10, "working", Some(60));
    desk.worker("two", 11, "waiting-agent", Some(60));
    let rows = damaged(at);
    for (slug, texts, _) in &rows {
        for text in texts {
            desk.row(slug, text);
        }
    }
    let bound = format!("{WORK} | running-ids: v1 one={}", id(10));
    desk.archived(&[("kept-ids", &bound), ("kept-name", WORK)]);
    desk.checkpoint("copied", &bound);
    let mut wanted: Vec<(&str, Vec<Line>)> = rows
        .iter()
        .map(|(slug, _, lines)| (*slug, lines.clone()))
        .collect();
    let bare = || vec![text_only("one")];
    wanted.push(("copied", bare()));
    wanted.push(("kept-ids", vec![told("one", "works", at)]));
    wanted.push(("kept-name", bare()));
    let (_child, web) = desk.web();
    shows(&web, WAIT, &wanted);
}

/// A state is only as good as the read behind it. While a fleet read hangs,
/// the last one ages, and past 15 s the card shows the names alone, as the
/// fleet line shows no count. The next finished read brings the words back.
#[test]
fn topiclive_an_old_fleet_read_tells_no_state() {
    let desk = Desk::new("tlg");
    let at = Some(desk.now - 60);
    desk.worker("one", 10, "working", Some(60));
    desk.checkpoint("held", "state: moving | running: a (one)");
    let hold = desk.gates().join("@world");
    let (_child, web) = desk.web();
    let fresh = || vec![("held", vec![told("one", "works", at)])];
    shows(&web, WAIT, &fresh());
    write(&hold, "");
    let aged = shows(&web, EXPIRY, &[("held", vec![text_only("one")])]);
    assert_eq!(aged.get("fleet"), Some(&Value::Null), "the same sample");
    fs::remove_file(&hold).unwrap_or_else(|error| panic!("release the read: {error}"));
    shows(&web, WAIT, &fresh());
}

/// A tmux in front of the real one that writes down each call.
fn counted_tmux(desk: &Desk) -> (PathBuf, PathBuf) {
    let bin = desk.rig.scratch.join("front");
    let log = desk.rig.scratch.join("tmux-calls");
    fs::create_dir_all(&bin).unwrap_or_else(|error| panic!("front: {error}"));
    write(&log, "");
    let shim = bin.join("tmux");
    write(
        &shim,
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nPATH=\"${{PATH#*:}}\"\nexport PATH\nexec tmux \"$@\"\n",
            log.display()
        ),
    );
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755))
        .unwrap_or_else(|error| panic!("front: {error}"));
    (bin, log)
}

/// The calls of one stretch of the log.
#[derive(Debug, Default)]
struct Spent {
    /// By tmux command.
    verbs: BTreeMap<String, usize>,
    /// Reads of a session's id stamp.
    stamps: usize,
    /// Session listings of the desk's own server.
    listings: usize,
}

/// How many calls `log` holds, and those after the first `seen` of them.
fn calls(log: &Path, seen: usize) -> (usize, Spent) {
    let text = fs::read_to_string(log).unwrap_or_else(|error| panic!("calls: {error}"));
    let all: Vec<&str> = text.lines().collect();
    let mut spent = Spent::default();
    for line in all.iter().skip(seen) {
        let mut words = line.split(' ');
        let mut socket = "";
        let verb = loop {
            match words.next() {
                Some("-S") => socket = words.next().unwrap_or_default(),
                Some("-L" | "-f") => {
                    let _ = words.next();
                }
                Some("-u") => {}
                Some(word) => break word,
                None => break "",
            }
        };
        *spent.verbs.entry(verb.to_owned()).or_insert(0) += 1;
        spent.stamps += usize::from(line.contains("@ae_session_uuid"));
        spent.listings += usize::from(verb == "list-sessions" && socket.ends_with("/sock"));
    }
    (all.len(), spent)
}

/// Thirty sessions on six cards cost no tmux call more than the same thirty
/// without a card: neither the fleet read nor the answer to a page asks tmux
/// about a session by itself, one fleet read still lists the sessions of a
/// server twice, for the census and for the picker, and the fleet line counts
/// as before.
#[test]
fn topiclive_thirty_sessions_cost_no_tmux_call_of_their_own() {
    let desk = Desk::new("tlh");
    let at = Some(desk.now - 60);
    let names: Vec<String> = (0..30).map(|nth| format!("w-{nth:02}")).collect();
    for (index, name) in (60..).zip(&names) {
        desk.worker(name, index, "working", Some(60));
    }
    desk.checkpoint("card-0", "state: moving | what: nothing runs yet");
    let (front, log) = counted_tmux(&desk);
    let gates = desk.gates();
    let (hold, trace) = (gates.join("@world"), gates.join("trace"));
    write(&hold, "");
    let (_child, port, link) = Web::listen(&desk.rig.scratch, &desk.rig.sock, &gates, Some(&front));
    let (_, code) = link.split_once("#c=").unwrap_or_else(|| panic!("{link}"));
    let web = Web::login(port, code);
    web.state(None);

    // The held reads of the fleet, and one page answer while it is held.
    let reached = |reads: usize| {
        await_evidence(EXPIRY, || {
            fs::read_to_string(&trace)
                .ok()
                .filter(|trace| trace.matches("held @world").count() >= reads)
        })
        .unwrap_or_else(|| panic!("fleet read {reads} never started"));
    };
    let answered = || {
        std::thread::sleep(RENDER);
        let (before, _) = calls(&log, 0);
        let document = web.state(None).json();
        let (after, spent) = calls(&log, before);
        (after, spent.verbs, document)
    };
    // Let the held read go and hold the next one: what lies between is one read.
    let one_read = |before: usize, reads: usize| {
        fs::remove_file(&hold).unwrap_or_else(|error| panic!("release the read: {error}"));
        await_evidence(WAIT, || (calls(&log, before).0 > before).then_some(()))
            .unwrap_or_else(|| panic!("the released read asked tmux nothing"));
        write(&hold, "");
        reached(reads);
        calls(&log, before).1
    };
    reached(1);
    let (mark, page_without, _) = answered();
    let without = one_read(mark, 2);

    for (card, names) in names.chunks(5).enumerate() {
        let items: Vec<String> = names.iter().map(|name| format!("work ({name})")).collect();
        desk.checkpoint(
            &format!("card-{card}"),
            &format!("state: moving | running: {}", items.join("; ")),
        );
    }
    let (mark, page_with, document) = answered();
    for card in 0..6 {
        let more = running(&document, &format!("card-{card}"));
        assert!(
            matches!(more.get("items"), Some(Value::Arr(items)) if items.len() == 5),
            "setup: the measured page has card {card}: {more}"
        );
    }
    let with = one_read(mark, 3);
    assert_eq!(
        with.verbs, without.verbs,
        "one fleet read with six cards and without"
    );
    assert_eq!(page_with, page_without, "one page answer");
    for spent in [&without, &with] {
        assert_eq!(spent.listings, 2, "the census and the picker: {spent:?}");
        assert!(spent.stamps <= 1, "one call reads every stamp: {spent:?}");
    }

    fs::remove_file(&hold).unwrap_or_else(|error| panic!("release the read: {error}"));
    let slugs: Vec<String> = (0..6).map(|card| format!("card-{card}")).collect();
    let wanted: Vec<(&str, Vec<Line>)> = slugs
        .iter()
        .zip(names.chunks(5))
        .map(|(slug, names)| {
            let lines = names.iter().map(|name| told(name, "works", at)).collect();
            (slug.as_str(), lines)
        })
        .collect();
    let document = shows(&web, WAIT, &wanted);
    let fleet = document.get("fleet").unwrap_or_else(|| panic!("no fleet"));
    for (key, count) in [("sessions", 30), ("agents", 30), ("working", 30)] {
        assert_eq!(fleet.get(key), Some(&Value::Num(count)), "{key}: {fleet}");
    }
}

/// The names of a running list: only a last ` (name)` with a session's
/// grammar, or `host/name` of another machine, each once in the writer's
/// order. Five are shown and the rest are counted, also those behind the six
/// items the list itself shows. A list that names nobody has no lines, and a
/// topic without running work has no list. Without a fleet no name has a
/// state.
#[test]
fn topiclive_a_card_names_five_sessions_and_counts_the_rest() {
    let long = "n".repeat(129);
    let many = r"state: moving | running: one \| more (a-1); two (b_2); again (a-1); three (host/remote); loose words; four(c3); five (d4) soon; no () name; two words (d 5); six (d4); seven (e5); eight (f6); nine (g7); ten (f6)";
    let memo = [
        ("many", many.to_owned()),
        ("none", "state: moving | running: loose words".to_owned()),
        ("long", format!("state: moving | running: one ({long})")),
        ("idle", "state: moving | what: one (a-1)".to_owned()),
    ]
    .map(|(slug, text)| format!("2026-12-31T08:00:00Z\tlead\ttopic-{slug}\t{text}\n"))
    .concat();
    let cards = topic::cards(&[Source {
        session: ORCH.to_owned(),
        uuid: uuid(3),
        incarnation: 0,
        memo: memo.into_bytes(),
    }]);
    let mut read = Snapshot::default();
    read.desk.groups = vec![(Group::Moving, cards)];
    let snapshot = render(Arc::new(read), "topiclive", 0, &[7; 32]);
    let document = std::str::from_utf8(&snapshot.body)
        .map_err(|error| error.to_string())
        .and_then(|body| json::parse(body).map_err(|error| format!("{error:?}")))
        .unwrap_or_else(|error| panic!("state document: {error}"));
    assert_eq!(running(&document, "idle"), &Value::Null);
    let (shown, more) = lines(&document, "many");
    assert_eq!(
        shown,
        ["a-1", "b_2", "host/remote", "d4", "e5"].map(text_only)
    );
    assert_eq!(more, 2, "f6 and g7, each once");
    let list = running(&document, "many");
    let Some(Value::Arr(items)) = list.get("items") else {
        panic!("{list}");
    };
    assert_eq!(items.len(), topic::RUNNING_SHOW, "the list keeps its items");
    assert_eq!(list.get("more"), Some(&Value::Num(8)), "{list}");
    assert_eq!(items[0].as_str(), Some("one | more (a-1)"), "{list}");
    for slug in ["none", "long"] {
        assert_eq!(lines(&document, slug), (Vec::new(), 0), "#{slug}");
    }
}
