//! Acceptance of a damaged line in the files of a session (slice `bdoctor`). `ae doctor` names the
//! file, the line and what is wrong there, and counts the file as a failure. A command that reads
//! the file says once that it passed over a line. ae never changes a damaged line by itself.
//!
//! The expected words come from the contract, never from a run. Each red test names the line of
//! the base `9e5865630` that makes it fail. Each other test pins what must not change.
#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance fixture setup reads scratch state and fails on setup errors"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use ae::json::Value;

use super::cli::{OwnedScratch, ae};
use super::phase2::run_tmux;

/// The id of every session here.
const ID: &str = "d131f253-49d2-4951-8f4b-835258e62ba7";
/// The id of the session `desk`, which starts the others and writes to them.
const DESK: &str = "0b7d5c1e-6f0a-4c38-9a55-2f4e8c0d9b11";
/// An id from before the last start.
const OLD: &str = "7c1f0d3a-52b8-4e0d-8a6e-94f1c2b7d605";

/// What a reader says when the other lines still count.
const USED: &str = "the rest is used";
/// What a reader says when the damage makes every state of the session unknown.
const UNKNOWN: &str = "so states are unknown";

/// The row that follows the damaged files.
const HINT: &str = "stop the session if you can, then correct the line in an editor; in memo.tsv and \
                    events.jsonl you can also delete it. The conversations stay.";

const CONFIG: &str = "[profiles]\nsh = \"/bin/sh -c :\"\n\n[roster]\nlead = sh\n\n[workspace]\n\
                      main = lead\nworkers = \n";

/// Three memos. The first two have one topic.
const MEMO: &[u8] = b"2026-12-30T00:00:01Z\tlead\tplan\tdecision one\n\
    2026-12-30T00:00:02Z\tlead\tplan\tdecision two\n\
    2026-12-30T00:00:03Z\tbob\tgeneral\tdecision three\n";

/// How `memo` prints the first and the last one.
const FIRST: &str = "2026-12-30T00:00:01Z — lead [plan]\ndecision one\n\n";
const LAST: &str = "2026-12-30T00:00:03Z — bob\ndecision three\n\n";

/// The start of the second record of every journal, and the same with one damaged byte.
const RECORD: &[u8] = b"{\"ts\":\"2026-12-30T00:00:02Z\"";
const NO_RECORD: &[u8] = b"[\"ts\":\"2026-12-30T00:00:02Z\"";

/// One damage in a healthy file and what doctor says about it.
struct Damage {
    /// The session that has it.
    session: &'static str,
    from: &'static [u8],
    to: &'static [u8],
    /// The start of the line that doctor names.
    line: &'static [u8],
    words: &'static str,
}

const fn damage(
    session: &'static str,
    (from, to): (&'static [u8], &'static [u8]),
    line: &'static [u8],
    words: &'static str,
) -> Damage {
    Damage {
        session,
        from,
        to,
        line,
        words,
    }
}

/// Damage in a line of `meta` itself. `noname` and `badbase` also leave a row without its partner:
/// that is no second damage. The last five rows belong to readers of their own.
const META: [Damage; 18] = [
    damage(
        "noequals",
        (b"seat.main=lead", b"seat.main-lead"),
        b"seat.main-lead",
        "no '=' in this line",
    ),
    damage(
        "bytes",
        (b"layout=vertical", b"layout=vert\xffcal"),
        b"layout=vert",
        "not UTF-8 text",
    ),
    damage(
        "again",
        (b"agent_bin.main=claude", b"profile.main=claude"),
        b"profile.main=claude",
        "the same key as an earlier line",
    ),
    damage(
        "twins",
        (b"seat.worker.0=bob", b"seat.worker.0=lead"),
        b"seat.worker.0=lead",
        "a second seat with this name",
    ),
    damage(
        "badid",
        (b"session_id=d131f253", b"session_id=d131f25g"),
        b"session_id=",
        "session_id is not a UUID",
    ),
    damage(
        "badkind",
        (b"tmux_server_kind=socket", b"tmux_server_kind=socke_"),
        b"tmux_server_kind=",
        "tmux_server_kind is neither name nor socket",
    ),
    damage(
        "emptykind",
        (b"tmux_server_kind=socket", b"tmux_server_kind="),
        b"tmux_server_kind=",
        "tmux_server_kind is neither name nor socket",
    ),
    damage(
        "badserver",
        (b"tmux_server=/", b"tmux_server=_"),
        b"tmux_server=",
        "the value is not valid for this key",
    ),
    damage(
        "noname",
        (b"seat.main=lead", b"seat.main="),
        b"seat.main=",
        "the value is not valid for this key",
    ),
    damage(
        "badclient",
        (b"client.main=own", b"client.main=o n"),
        b"client.main=",
        "the value is not valid for this key",
    ),
    damage(
        "badhome",
        (b"config_home.main=implicit:", b"config_home.main=implicit_"),
        b"config_home.main=",
        "the value is not valid for this key",
    ),
    damage(
        "badbase",
        (b"config_home_base.main=/", b"config_home_base.main=_"),
        b"config_home_base.main=",
        "the value is not valid for this key",
    ),
    damage(
        "baddir",
        (b"work_dir.worker.0=/", b"work_dir.worker.0=_"),
        b"work_dir.worker.0=",
        "the value is not valid for this key",
    ),
    damage(
        "baredir",
        (b"work_dir.worker.0=/", b"work_dir.worker.0-/"),
        b"work_dir.worker.0-",
        "no '=' in this line",
    ),
    damage(
        "bareeffort",
        (b"agent_bin.main=claude", b"effort.main-one"),
        b"effort.main-one",
        "no '=' in this line",
    ),
    damage(
        "twoefforts",
        (
            b"agent_bin.main=claude",
            b"effort.main=one\neffort.main=two",
        ),
        b"effort.main=two",
        "the same key as an earlier line",
    ),
    damage(
        "bareslim",
        (b"agent_bin.main=claude", b"slim.main-on"),
        b"slim.main-on",
        "no '=' in this line",
    ),
    damage(
        "twoslims",
        (b"agent_bin.main=claude", b"slim.main=on\nslim.main=bare"),
        b"slim.main=bare",
        "the same key as an earlier line",
    ),
];

/// Damage in a key of `meta`. ae does not know the new key, so doctor names the row that misses it.
const PARTNERS: [Damage; 6] = [
    damage(
        "noseat",
        (b"seat.main=", b"sext.main="),
        b"profile.main=",
        "this profile has no seat row",
    ),
    damage(
        "noprofile",
        (b"profile.main=", b"prof_le.main="),
        b"seat.main=",
        "this seat has no profile row",
    ),
    damage(
        "noserver",
        (b"tmux_server=", b"tmux_servex="),
        b"tmux_server_kind=",
        "this kind has no tmux_server row",
    ),
    damage(
        "nokind",
        (b"tmux_server_kind=", b"tmux_server_kinx="),
        b"tmux_server=",
        "this path has no tmux_server_kind row",
    ),
    damage(
        "nobase",
        (b"config_home_base.main=", b"config_home_basx.main="),
        b"config_home.main=",
        "config_home and config_home_base do not match",
    ),
    damage(
        "nohome",
        (b"config_home.main=", b"config_hoxe.main="),
        b"config_home_base.main=",
        "config_home and config_home_base do not match",
    ),
];

/// Damage in the second line of `memo.tsv`.
const NOTES: [Damage; 3] = [
    damage(
        "short",
        (b"\tdecision two", b" decision two"),
        b"2026-12-30T00:00:02Z",
        "3 fields, not 4",
    ),
    damage(
        "long",
        (b"decision two", b"decision\ttwo"),
        b"2026-12-30T00:00:02Z",
        "5 fields, not 4",
    ),
    damage(
        "bytes",
        (b"decision two", b"decisi\xffn two"),
        b"2026-12-30T00:00:02Z",
        "not UTF-8 text",
    ),
];

/// Damage in the second line of `events.jsonl`, in the words of the parser of the journal.
const RECORDS: [Damage; 4] = [
    damage(
        "brace",
        (RECORD, NO_RECORD),
        NO_RECORD,
        "invalid json at byte 5: expected a comma or a closing bracket",
    ),
    damage(
        "key",
        (b"02Z\",\"action\"", b"02Z\",\"actiox\""),
        RECORD,
        "missing required key: action",
    ),
    damage(
        "stamp",
        (RECORD, b"{\"ts\":\"2026-12-30T00:00:0xZ\""),
        b"{\"ts\":\"2026-12-30T00:00:0xZ\"",
        "unreadable ts: 2026-12-30T00:00:0xZ",
    ),
    damage(
        "bytes",
        (b"question one", b"questi\xffn one"),
        RECORD,
        "not UTF-8 text",
    ),
];

/// One private state root. No tmux server runs unless a test starts one.
struct Rig {
    /// The owner of the folder: it stops the server and removes everything.
    _scratch: OwnedScratch,
    root: PathBuf,
}

/// What one command gave.
#[derive(Debug, PartialEq, Eq)]
struct Ran {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Rig {
    fn new(tag: &str) -> Self {
        let mut scratch = OwnedScratch::root("bdoctor", tag);
        let root = fs::canonicalize(scratch.path()).expect("a scratch folder");
        scratch.add_tmux_server(root.join("sock"));
        fs::create_dir_all(root.join("state/sessions")).expect("a state root");
        fs::write(root.join("config"), CONFIG).expect("a config");
        Self {
            _scratch: scratch,
            root,
        }
    }

    fn folder(&self, session: &str) -> PathBuf {
        self.root.join("state/sessions").join(session)
    }

    fn file(&self, session: &str, file: &str) -> PathBuf {
        self.folder(session).join(file)
    }

    /// The rows that ae writes for a session with two seats.
    fn meta(&self, session: &str) -> String {
        let root = self.root.display();
        format!(
            "schema=2\nmeta_version=4\nmode=local\norigin={root}\nsession={session}\n\
             session_id={ID}\ncreated=1500000000\nstarted=1500000000\nwork_dir={root}\n\
             layout=vertical\nconfig={root}/config\nmain_pane=%0\ntmux_server={root}/sock\n\
             tmux_server_kind=socket\nseat.main=lead\nprofile.main=sh\nagent_bin.main=claude\n\
             client.main=own\nconfig_home.main=implicit:{root}/home/.claude\n\
             config_home_base.main={root}/home\nseat.worker.0=bob\nprofile.worker.0=sh\n\
             agent_bin.worker.0=codex\nwork_dir.worker.0={root}\n"
        )
    }

    /// A healthy session that stopped long ago.
    fn session(&self, session: &str) {
        fs::create_dir_all(self.folder(session)).expect("a session folder");
        fs::write(self.file(session, "meta"), self.meta(session)).expect("a meta");
        fs::write(self.file(session, "memo.tsv"), MEMO).expect("memos");
        fs::write(self.file(session, "events.jsonl"), journal(session)).expect("a journal");
    }

    /// Replace the only `from` in a file of a session.
    fn damage(&self, session: &str, file: &str, from: &[u8], to: &[u8]) {
        let path = self.file(session, file);
        let bytes = fs::read(&path).expect("a file of the session");
        let found: Vec<usize> = (0..bytes.len())
            .filter(|at| bytes[*at..].starts_with(from))
            .collect();
        let [at] = found[..] else {
            panic!(
                "{} stands {} times in {}",
                from.escape_ascii(),
                found.len(),
                path.display()
            );
        };
        let next = [&bytes[..at], to, &bytes[at + from.len()..]].concat();
        fs::write(&path, next).expect("the damaged file");
    }

    /// One healthy session for each damage of `file`, then the damage.
    fn sessions(&self, file: &str, damages: &[Damage]) {
        for one in damages {
            self.session(one.session);
            self.damage(one.session, file, one.from, one.to);
        }
    }

    /// `<path>:<line>` of the only line of a file that starts with `start`.
    fn place(&self, session: &str, file: &str, start: &[u8]) -> String {
        let path = self.file(session, file);
        let bytes = fs::read(&path).expect("a file of the session");
        let found: Vec<usize> = bytes
            .split(|byte| *byte == b'\n')
            .enumerate()
            .filter(|(_, line)| line.starts_with(start))
            .map(|(above, _)| above + 1)
            .collect();
        let [line] = found[..] else {
            panic!("{} starts the lines {found:?}", start.escape_ascii());
        };
        format!("{}:{line}", path.display())
    }

    /// What a reader says about the only damaged line of a file.
    fn warning(&self, session: &str, file: &str, start: &[u8], effect: &str) -> String {
        let place = self.place(session, file, start);
        format!("ae: warning: 1 damaged line in {place}, {effect}; run 'ae doctor'")
    }

    fn run(&self, words: &[&str]) -> Ran {
        let out = ae()
            .env("AE_HOME", self.root.join("state"))
            .env("CONFIG_FILE", self.root.join("config"))
            .env("TMUX_TMPDIR", &self.root)
            .env("AE_TMUX_SERVER_KIND", "socket")
            .env("AE_TMUX_SERVER", self.root.join("sock"))
            .env("AE_NO_AUTOSTART", "1")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .current_dir(&self.root)
            .args(words)
            .output()
            .expect("the ae binary runs");
        Ran {
            code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    fn doctor(&self, more: &[&str]) -> Ran {
        let config = self.root.join("config").display().to_string();
        let mut words = vec!["doctor"];
        words.extend(more);
        words.extend(["--global", &config]);
        self.run(&words)
    }

    /// Start a session on the private tmux server, with one pane for the lead.
    fn start(&self, session: &str) {
        let marker = format!("AE_SESSION={session}");
        let pane = format!("={session}:");
        for words in [
            &[
                "new-session",
                "-d",
                "-s",
                session,
                "-e",
                &marker,
                "/bin/sh",
                "-c",
                "exec sleep 600",
            ][..],
            &["set-option", "-p", "-t", &pane, "@ae_slot", "main"],
        ] {
            let mut args = vec![
                "-S".to_owned(),
                self.root.join("sock").display().to_string(),
            ];
            args.extend(words.iter().map(|word| (*word).to_owned()));
            let (done, said) = run_tmux(&args, &self.root);
            assert!(done, "private tmux {words:?}: {said}");
        }
    }
}

/// Three records of a session: a state and two open questions of the lead.
fn journal(session: &str) -> String {
    let record = |second: u32, action: &str, rest: &str| {
        format!(
            r#"{{"ts":"2026-12-30T00:00:0{second}Z","action":"{action}","actor":"lead","actor_slot":"main","actor_session":"{session}",{rest}}}"#
        ) + "\n"
    };
    let ask = |second: u32, text: &str| {
        let rest = format!(
            r#""target":"bob","target_slot":"worker.0","target_session":"{session}","ref":"ae-20261230T00000{second}Z-0000000{second}","summary":"{text}""#
        );
        record(second, "ask", &rest)
    };
    let state = record(1, "state", r#""ref":"working","summary":"one""#);
    [state, ask(2, "question one"), ask(3, "question two")].concat()
}

/// The record that a start of `target` by the lead of `desk` writes.
fn started(second: u32, target: &str, id: &str) -> String {
    format!(
        r#"{{"ts":"2026-12-30T00:01:0{second}Z","actor":"@desk:lead","action":"session-start","target":"{target}","actor_slot":"main","actor_session":"desk","target_session":"{target}","actor_session_id":"{DESK}","target_session_id":"{id}","summary":"created via ae"}}"#
    )
}

/// A message that the lead of `desk` sends after a start: its ids are those of `desk`.
fn message(target: &str) -> String {
    format!(
        r#"{{"ts":"2026-12-30T00:01:09Z","actor":"@desk:lead","action":"send","target":"@desk:bob","actor_slot":"main","actor_session":"desk","target_session":"desk","actor_session_id":"{DESK}","target_session_id":"{DESK}","summary":"to {target}"}}"#
    )
}

/// The details of the rows with this level and label, in the order of the report.
fn rows<'a>(report: &'a str, level: &str, label: &str) -> Vec<&'a str> {
    report
        .lines()
        .filter_map(|line| {
            let after = line.strip_prefix(level)?.trim_start().strip_prefix(label)?;
            after.strip_prefix(' ').map(str::trim_start)
        })
        .collect()
}

/// What stderr says about damaged lines, sorted.
fn warnings(ran: &Ran) -> Vec<&str> {
    let mut found: Vec<&str> = ran
        .stderr
        .lines()
        .filter(|line| line.contains("damaged line"))
        .collect();
    found.sort_unstable();
    found
}

/// Every file of a session folder with its bytes.
fn contents(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(folder)
        .expect("a session folder")
        .map(|entry| {
            let entry = entry.expect("an entry");
            let bytes = fs::read(entry.path()).unwrap_or_default();
            (entry.file_name().to_string_lossy().into_owned(), bytes)
        })
        .collect()
}

/// The names of all fields in a JSON value, at any depth.
fn fields(value: &Value) -> BTreeSet<String> {
    match value {
        Value::Arr(values) => values.iter().flat_map(fields).collect(),
        Value::Obj(members) => members
            .iter()
            .flat_map(|(name, inner)| fields(inner).into_iter().chain([name.clone()]))
            .collect(),
        _ => BTreeSet::new(),
    }
}

/// Doctor names exactly the damaged line of `file` in each session, and fails.
fn doctor_names(rig: &Rig, file: &str, damages: &[Damage]) {
    rig.sessions(file, damages);
    let ran = rig.doctor(&[]);
    for one in damages {
        let place = rig.place(one.session, file, one.line);
        assert_eq!(
            rows(&ran.stdout, "FAIL", &format!("damaged:{}", one.session)),
            [format!("{place}: {}", one.words)],
            "{}: {}",
            one.session,
            ran.stdout
        );
    }
    assert!(
        ran.stdout
            .contains(&format!("Summary: {} failure(s)", damages.len())),
        "{}",
        ran.stdout
    );
    assert_eq!(ran.code, Some(1), "{}", ran.stdout);
}

// ---- ae doctor ----

/// Red: `src/l5_ui/doctor.rs:1291` and `:1367` never ask the parser what it refused.
#[test]
fn doctor_names_the_damaged_line_of_a_meta() {
    doctor_names(&Rig::new("meta"), "meta", &META);
}

/// The parser takes one carriage return as a part of the line end, but the next start copies it into
/// the new `meta`, and there the id is no id any more. An editor hides the character, so doctor
/// names the repair too. A file that was saved with such line endings has one damaged line: no
/// other line needs a repair before a start.
///
/// Red: `diagnosed` in `src/l2_model/meta/parse.rs` judges the id without the character.
///
/// Kills: a rule for a UUID alone or for each line, a rule that misses the last line of a file, and
/// words that call a good id no UUID or a bad one a good one.
#[test]
fn doctor_and_a_reader_name_an_id_that_ends_with_a_carriage_return() {
    const BAD: &str = "session_id is not a UUID";
    const HIDDEN: &str =
        "session_id ends with a carriage return; save the file with LF line endings";
    let rig = Rig::new("crid");
    let row = format!("session_id={ID}\n");
    let with = |session: &str, new: &str| rig.meta(session).replacen(&row, new, 1);
    let end = format!("session_id={ID}\r");
    let cases = [
        ("uuid", with("uuid", &format!("{end}\n")), Some(HIDDEN)),
        ("empty", with("empty", "session_id=\r\n"), Some(HIDDEN)),
        ("last", with("last", "") + &end, Some(HIDDEN)),
        ("file", rig.meta("file").replace('\n', "\r\n"), Some(HIDDEN)),
        ("double", with("double", &format!("{end}\r\n")), Some(BAD)),
        ("bad", with("bad", "session_id=d131f253\r\n"), Some(BAD)),
        (
            "other",
            rig.meta("other")
                .replacen("mode=local\n", "mode=local\r\n", 1),
            None,
        ),
    ];
    for (session, meta, _) in &cases {
        rig.session(session);
        assert_ne!(*meta, rig.meta(session), "SETUP: {session}");
        fs::write(rig.file(session, "meta"), meta).expect("the changed meta");
    }

    let ran = rig.doctor(&[]);
    let list = rig.run(&["list", "--all"]);
    let mut expected = Vec::new();
    for (session, _, words) in cases {
        let place = rig.place(session, "meta", b"session_id=");
        let named = words.map(|words| format!("{place}: {words}"));
        assert_eq!(
            rows(&ran.stdout, "FAIL", &format!("damaged:{session}")),
            Vec::from_iter(named.as_deref()),
            "{session}: {}",
            ran.stdout
        );
        if named.is_some() {
            expected.push(rig.warning(session, "meta", b"session_id=", USED));
        }
    }
    assert!(
        ran.stdout.contains("Summary: 6 failure(s)"),
        "{}",
        ran.stdout
    );
    assert_eq!(ran.code, Some(1), "{}", ran.stdout);
    expected.sort_unstable();
    assert_eq!(warnings(&list), expected, "{}", list.stderr);
}

/// Red: the same lines. Nobody compares a row with its partner.
#[test]
fn doctor_names_the_row_that_misses_its_partner() {
    doctor_names(&Rig::new("partner"), "meta", &PARTNERS);
}

/// Red: doctor never reads `memo.tsv`.
#[test]
fn doctor_names_the_damaged_line_of_a_memo() {
    doctor_names(&Rig::new("memo"), "memo.tsv", &NOTES);
}

/// Red: doctor reads `events.jsonl` only for `[orchestrator_wake]` (`src/l5_ui/doctor.rs:1860`).
#[test]
fn doctor_names_the_damaged_line_of_a_journal() {
    doctor_names(&Rig::new("journal"), "events.jsonl", &RECORDS);
}

/// Red: there is no such row today. A line with two faults counts once, a blank line only counts as
/// a line, and the hint comes once, after the last file.
#[test]
fn doctor_gives_one_row_per_file_with_the_number_of_its_damaged_lines() {
    let rig = Rig::new("count");
    rig.session("many");
    rig.damage("many", "meta", b"layout=vertical", b"layout=vert\xffcal");
    rig.damage("many", "meta", b"agent_bin.main=claude", b"mode=cla\xffde");
    rig.damage("many", "meta", b"client.main=own", b"client.main-own");
    rig.damage("many", "memo.tsv", b"\tdecision one", b" decision one");
    rig.damage("many", "memo.tsv", b"\tdecision three", b" decision three");
    rig.damage(
        "many",
        "events.jsonl",
        RECORD,
        &[&b"\n"[..], NO_RECORD].concat(),
    );
    let ran = rig.doctor(&[]);

    let mut found = rows(&ran.stdout, "FAIL", "damaged:many");
    found.sort_unstable();
    let meta = rig.place("many", "meta", b"layout=");
    let memo = rig.place("many", "memo.tsv", b"2026-12-30T00:00:01Z");
    let log = rig.file("many", "events.jsonl").display().to_string();
    assert_eq!(
        found,
        [
            format!("{log}:3: invalid json at byte 5: expected a comma or a closing bracket"),
            format!("{memo}: 3 fields, not 4 (1 of 2 damaged lines)"),
            format!("{meta}: not UTF-8 text (1 of 3 damaged lines)"),
        ],
        "{}",
        ran.stdout
    );
    assert_eq!(
        rows(&ran.stdout, "WARN", "damaged-hint"),
        [HINT],
        "{}",
        ran.stdout
    );
    let last = ran.stdout.rfind("damaged:many").expect("a damaged file");
    assert!(
        ran.stdout[last..].contains("damaged-hint"),
        "the hint follows the files: {}",
        ran.stdout
    );
    assert!(
        ran.stdout.contains("Summary: 3 failure(s)"),
        "{}",
        ran.stdout
    );
    assert_eq!(ran.code, Some(1), "{}", ran.stdout);
}

/// Red: doctor says nothing about a damaged id. The right one stands in the record of the last start
/// of this session. Every other id there belongs to somebody else or may be out of date.
#[test]
fn doctor_gives_the_id_that_the_last_start_recorded() {
    let rig = Rig::new("lastid");
    let known = format!("session_id is not a UUID; the last start recorded {ID}");
    let unknown = "session_id is not a UUID".to_owned();
    let no_record = r#"["ts":"2026-12-30T00:01:05Z"}"#.to_owned();
    let sessions = [
        (
            "message",
            vec![started(1, "message", ID), message("message")],
            &known,
        ),
        (
            "again",
            vec![started(1, "again", OLD), started(2, "again", ID)],
            &known,
        ),
        (
            "before",
            vec![no_record.clone(), started(1, "before", ID)],
            &known,
        ),
        ("after", vec![started(1, "after", ID), no_record], &unknown),
        ("renamed", vec![started(1, "earlier", ID)], &unknown),
        (
            "badstart",
            vec![started(1, "badstart", OLD), started(2, "badstart", "d131")],
            &unknown,
        ),
        ("nostart", vec![message("nostart")], &unknown),
    ];
    for (session, records, _) in &sessions {
        rig.session(session);
        rig.damage(
            session,
            "meta",
            b"session_id=d131f253",
            b"session_id=d131f25g",
        );
        fs::write(rig.file(session, "events.jsonl"), records.join("\n") + "\n").expect("a journal");
    }
    let ran = rig.doctor(&[]);
    for (session, _, words) in &sessions {
        let expected = format!("{}: {words}", rig.place(session, "meta", b"session_id="));
        let found = rows(&ran.stdout, "FAIL", &format!("damaged:{session}"));
        assert!(
            found.contains(&expected.as_str()),
            "{session}: no row {expected}: {}",
            ran.stdout
        );
    }
}

/// Red: doctor takes a file that it cannot read for an empty one.
#[test]
fn doctor_fails_on_a_file_that_it_cannot_read() {
    let rig = Rig::new("unread");
    for (session, file) in [("notes", "memo.tsv"), ("log", "events.jsonl")] {
        rig.session(session);
        let path = rig.file(session, file);
        fs::remove_file(&path).expect("no file");
        fs::create_dir(&path).expect("a folder in its place");
        let ran = rig.doctor(&[]);
        let found = rows(&ran.stdout, "FAIL", &format!("damaged:{session}"));
        let start = format!("{}: cannot be read (", path.display());
        assert!(
            matches!(found[..], [row] if row.starts_with(&start) && row.ends_with(')')),
            "{session}: {found:?}: {}",
            ran.stdout
        );
        assert_eq!(ran.code, Some(1), "{}", ran.stdout);
    }
}

/// Red: there is no such row today. The words of the parser repeat a part of the damaged record, so
/// they must not reach the terminal as they are.
#[test]
fn doctor_prints_a_damaged_record_short_and_without_control_characters() {
    let rig = Rig::new("control");
    rig.session("park");
    let stamp = [&br"\u001b]0;owned\u0007\r"[..], &[b'x'; 400]].concat();
    rig.damage("park", "events.jsonl", b"2026-12-30T00:00:02Z", &stamp);
    let ran = rig.doctor(&[]);
    let found = rows(&ran.stdout, "FAIL", "damaged:park");
    let [row] = found[..] else {
        panic!("one row for the journal, not {found:?}: {}", ran.stdout);
    };
    let place = format!("{}:2: ", rig.file("park", "events.jsonl").display());
    let words = row.strip_prefix(&place).unwrap_or_default();
    assert!(words.starts_with("unreadable ts: "), "{row:?}");
    assert!(
        words.chars().count() <= 120,
        "{} characters",
        words.chars().count()
    );
    assert!(
        !ran.stdout
            .chars()
            .any(|one| one.is_control() && one != '\n'),
        "{:?}",
        ran.stdout
    );
}

/// Control: what ae writes itself, what an older ae wrote and what a running ae has not finished is
/// no damage. A person or a newer ae may add a row that this ae does not know.
#[test]
fn doctor_finds_no_damage_in_a_healthy_session() {
    let rig = Rig::new("healthy");
    odd_but_healthy(&rig);
    let ran = rig.doctor(&[]);
    assert!(!ran.stdout.contains("damaged:"), "{}", ran.stdout);
    assert!(!ran.stdout.contains("damaged-hint"), "{}", ran.stdout);
    assert!(
        ran.stdout.contains("Summary: 0 failure(s)"),
        "{}",
        ran.stdout
    );
    assert_eq!(ran.code, Some(0), "{}", ran.stdout);
}

/// Sessions whose files look unusual and have no damaged line.
fn odd_but_healthy(rig: &Rig) {
    let kind = b"tmux_server_kind=socket\n";
    let server = format!("tmux_server={}/sock\n", rig.root.display());
    for session in [
        "whole", "rows", "named", "noserver", "noid", "bare", "tail", "crlf",
    ] {
        rig.session(session);
    }
    rig.damage(
        "rows",
        "meta",
        b"layout=vertical\n",
        b"layout=vertical\n\nfuture_key=yes\nagent.old=cl:lead\nprofile.old=cl\n\
          agent.older=cl:bob\ntier.main=fbst\n",
    );
    rig.damage("named", "meta", kind, b"");
    rig.damage("named", "meta", server.as_bytes(), b"tmux_server=work\n");
    rig.damage("noserver", "meta", kind, b"tmux_server_kind=\n");
    rig.damage("noserver", "meta", server.as_bytes(), b"tmux_server=\n");
    rig.damage(
        "noid",
        "meta",
        format!("session_id={ID}").as_bytes(),
        b"session_id=",
    );
    let crlf = rig.meta("crlf").replace('\n', "\r\n");
    fs::write(rig.file("crlf", "meta"), crlf).expect("a meta from another editor");
    fs::write(rig.file("bare", "meta"), "schema=2\nsession=bare\n").expect("a meta");
    fs::remove_file(rig.file("bare", "memo.tsv")).expect("no memos");
    fs::remove_file(rig.file("bare", "events.jsonl")).expect("no journal");
    for (file, second, unfinished) in [
        (
            "memo.tsv",
            &b"2026-12-30T00:00:02Z"[..],
            "2026-12-30T00:00:04Z\tbob\tpl",
        ),
        (
            "events.jsonl",
            RECORD,
            r#"{"ts":"2026-12-30T00:00:04Z","act"#,
        ),
    ] {
        rig.damage("tail", file, second, &[&b"\n"[..], second].concat());
        let path = rig.file("tail", file);
        let text = fs::read_to_string(&path).expect("a file of the session");
        fs::write(&path, text + unfinished).expect("an unfinished line");
    }
}

/// Red: today `--refresh` writes into a damaged meta and says OK. Control in the same report: damage
/// in the other files stops no refresh, and a healthy session is refreshed.
#[test]
fn a_refresh_does_not_touch_a_session_with_a_damaged_meta() {
    let rig = Rig::new("refresh");
    let places = [
        (
            "noequals",
            &b"seat.main=lead"[..],
            &b"seat.main-lead"[..],
            "no '=' in this line",
        ),
        (
            "bytes",
            b"layout=vertical",
            b"layout=vert\xffcal",
            "not UTF-8 text",
        ),
    ]
    .map(|(session, from, to, words)| {
        rig.session(session);
        rig.damage(session, "meta", from, to);
        (
            session,
            format!("{}: {words}", rig.place(session, "meta", &to[..11])),
        )
    });
    rig.session("noisy");
    rig.damage("noisy", "memo.tsv", b"\tdecision two", b" decision two");
    rig.damage("noisy", "events.jsonl", RECORD, NO_RECORD);
    rig.session("whole");
    let kept = ["memo.tsv", "events.jsonl"].map(|file| rig.file("noisy", file));
    let noisy = kept.clone().map(|path| fs::read(path).expect("a file"));
    let before = places
        .each_ref()
        .map(|(session, _)| contents(&rig.folder(session)));

    let alone = rig.doctor(&["--refresh", "noequals"]);
    let every = rig.doctor(&["--refresh"]);

    let after = places
        .each_ref()
        .map(|(session, _)| contents(&rig.folder(session)));
    for ((session, row), (before, after)) in places.iter().zip(before.iter().zip(&after)) {
        assert_eq!(
            after.keys().collect::<Vec<_>>(),
            before.keys().collect::<Vec<_>>(),
            "ae wrote new files beside the damaged meta of {session}"
        );
        assert!(after == before, "ae changed a file of {session}");
        assert_eq!(
            rows(&every.stdout, "FAIL", &format!("damaged:{session}")),
            [row]
        );
        assert!(
            !every.stdout.contains(&format!("refresh:{session}")),
            "{}",
            every.stdout
        );
    }
    assert_eq!(
        rows(&alone.stdout, "FAIL", "damaged:noequals"),
        [&places[0].1]
    );
    assert!(
        !alone.stdout.contains("refresh:noequals"),
        "{}",
        alone.stdout
    );
    let log = rig.place("noisy", "events.jsonl", NO_RECORD);
    let memo = rig.place("noisy", "memo.tsv", b"2026-12-30T00:00:02Z");
    let mut found = rows(&every.stdout, "FAIL", "damaged:noisy");
    found.sort_unstable();
    assert_eq!(
        found,
        [
            format!("{log}: invalid json at byte 5: expected a comma or a closing bracket"),
            format!("{memo}: 3 fields, not 4"),
        ],
        "{}",
        every.stdout
    );
    assert_eq!(rows(&every.stdout, "WARN", "damaged-hint"), [HINT]);
    assert_eq!((alone.code, every.code), (Some(1), Some(1)));
    for session in ["noisy", "whole"] {
        let label = format!("refresh:{session}");
        assert_eq!(
            rows(&every.stdout, "OK", &label).len(),
            1,
            "{}",
            every.stdout
        );
        assert!(rig.file(session, "workspace.md").is_file(), "{session}");
    }
    assert_eq!(kept.map(|path| fs::read(path).expect("a file")), noisy);
}

/// Control: doctor only reads. The damaged line stays as it is until a person corrects it.
#[test]
fn doctor_changes_no_byte_of_a_damaged_session() {
    let rig = Rig::new("bytes");
    rig.session("park");
    rig.damage("park", "meta", b"seat.main=lead", b"seat.main-lead");
    rig.damage("park", "memo.tsv", b"decision two", b"decisi\xffn two");
    rig.damage("park", "events.jsonl", RECORD, NO_RECORD);
    let before = contents(&rig.folder("park"));
    rig.doctor(&[]);
    assert_eq!(contents(&rig.folder("park")), before);
}

// ---- the commands that read ----

/// Red: `src/l2_model/memo.rs:318` passes over the line in silence. Control in the same runs: what
/// `memo` prints and its exit code stay as they are.
#[test]
fn a_memo_read_names_the_damaged_line_once() {
    let rig = Rig::new("reads");
    rig.sessions("memo.tsv", &NOTES);
    let both = format!("{FIRST}{LAST}");
    let cut = format!("{FIRST}2026-12-30T00:00:02Z — lead [plan]\ndecision\n\n{LAST}");
    let lossy = format!("{FIRST}2026-12-30T00:00:02Z — lead [plan]\ndecisi\u{fffd}n two\n\n{LAST}");
    for (session, words, stdout) in [
        ("short", &["read"][..], both.as_str()),
        ("short", &["read", "--all"], &both),
        ("short", &["list"], &both),
        ("short", &["show", "plan"], FIRST),
        ("short", &["tail"], &both),
        ("long", &["read", "--all"], &cut),
        ("bytes", &["read", "--all"], &lossy),
    ] {
        let target = format!("@{session}");
        let ran = rig.run(&[&[target.as_str(), "memo"][..], words].concat());
        let warning = rig.warning(session, "memo.tsv", b"2026-12-30T00:00:02Z", USED);
        let expected = Ran {
            code: Some(0),
            stdout: stdout.to_owned(),
            stderr: format!("{warning}\n"),
        };
        assert_eq!(ran, expected, "ae {target} memo {words:?}");
    }
}

/// Red: `src/l2_model/requests.rs` reads around the line in silence. It must name the same line as
/// doctor for every damage. Control in the same runs: the healthy question stays in the table.
#[test]
fn the_requests_table_names_the_damaged_line_once() {
    let rig = Rig::new("requests");
    rig.sessions("events.jsonl", &RECORDS);
    for one in &RECORDS {
        let ran = rig.run(&[&format!("@{}", one.session), "requests", "all"]);
        let warning = rig.warning(one.session, "events.jsonl", one.line, USED);
        assert_eq!(ran.stderr, format!("{warning}\n"), "{}", one.session);
        assert!(ran.stdout.contains("question two"), "{}", ran.stdout);
        assert!(!ran.stdout.contains("damaged"), "{}", ran.stdout);
        assert_eq!(ran.code, Some(0), "{}", one.session);
    }
}

/// Red: `src/l2_model/requests/text.rs:208` of the base `6716a91fa` says only that it knows no such
/// request. The damaged line can be that request, so the command names the line too. It is silent if
/// the table still has the request, and if no line is damaged.
#[test]
fn a_request_that_the_table_does_not_have_names_the_damaged_line() {
    let rig = Rig::new("show");
    rig.sessions("events.jsonl", &RECORDS);
    rig.session("park");
    let [asked, absent] = [2, 9].map(|n| format!("ae-20261230T00000{n}Z-0000000{n}"));
    for (session, id, found) in [
        ("brace", &asked, false),
        ("key", &asked, false),
        ("stamp", &asked, true),
        ("bytes", &asked, true),
        ("stamp", &absent, false),
        ("park", &asked, true),
        ("park", &absent, false),
    ] {
        let ran = rig.run(&[&format!("@{session}"), "requests", "--show", id]);
        let mut expected = Vec::new();
        if !found {
            expected.push(format!("ae: unknown request {id}"));
            expected.extend(
                RECORDS
                    .iter()
                    .filter(|one| one.session == session)
                    .map(|one| rig.warning(session, "events.jsonl", one.line, USED)),
            );
        }
        let mut said: Vec<&str> = ran.stderr.lines().collect();
        said.sort_unstable();
        assert_eq!(said, expected, "{session} {id}");
        assert_eq!(ran.code, Some(i32::from(!found)), "{session} {id}");
        if found {
            let head = format!("request {id}: ask from lead to bob, pending\n");
            assert!(ran.stdout.starts_with(&head), "{session}: {}", ran.stdout);
        } else {
            assert_eq!(ran.stdout, "", "{session} {id}");
        }
    }
}

/// Red: a brief leaves the lines out and says at most `unknown`. It reads some files more than once.
/// It does not judge a session that it does not show.
#[test]
fn a_brief_names_each_damaged_file_once() {
    let rig = Rig::new("brief");
    for session in ["park", "away"] {
        rig.session(session);
        rig.damage(
            session,
            "meta",
            b"agent_bin.worker.0=",
            b"agent_bin.worker.0-",
        );
        rig.damage(session, "memo.tsv", b"\tdecision two", b" decision two");
        rig.damage(session, "events.jsonl", RECORD, NO_RECORD);
    }
    let mut expected = [
        rig.warning("park", "meta", b"agent_bin.worker.0-", USED),
        rig.warning("park", "memo.tsv", b"2026-12-30T00:00:02Z", USED),
        rig.warning("park", "events.jsonl", NO_RECORD, UNKNOWN),
    ];
    expected.sort_unstable();
    for words in [
        &["brief", "park"][..],
        &["brief", "park", "--full"],
        &["brief", "park", "--seat", "lead"],
    ] {
        let ran = rig.run(words);
        assert_eq!(warnings(&ran), expected, "{words:?}: {}", ran.stderr);
        assert!(ran.stdout.contains("decision one"), "{}", ran.stdout);
        assert!(!ran.stdout.contains("damaged line"), "{}", ran.stdout);
        assert_eq!(ran.code, Some(0), "{words:?}: {}", ran.stderr);
    }
}

/// Red: a list shows a session as `unknown`, or without its lead, and names no file. It does not
/// read `memo.tsv`, so it does not judge it. Control: `--json` stays one document and gets no new
/// field. `degraded` stands there today.
#[test]
fn a_list_names_the_damaged_files_that_it_reads() {
    let rig = Rig::new("list");
    for session in ["both", "bytes", "whole"] {
        rig.session(session);
    }
    let document = |ran: &Ran| ae::json::parse(ran.stdout.trim_end()).expect("one document");
    let mut known = fields(&document(&rig.run(&["list", "--all", "--json"])));
    known.insert("degraded".to_owned());
    rig.damage("both", "meta", b"seat.main=lead", b"seat.main-lead");
    rig.damage("both", "memo.tsv", b"\tdecision two", b" decision two");
    rig.damage("both", "events.jsonl", RECORD, NO_RECORD);
    rig.damage("bytes", "meta", b"layout=vertical", b"layout=vert\xffcal");
    let mut expected = [
        rig.warning("both", "meta", b"seat.main-lead", USED),
        rig.warning("both", "events.jsonl", NO_RECORD, UNKNOWN),
        rig.warning("bytes", "meta", b"layout=", UNKNOWN),
    ];
    expected.sort_unstable();
    for words in [&["list", "--all"][..], &["list", "--all", "--json"]] {
        let ran = rig.run(words);
        assert_eq!(warnings(&ran), expected, "{words:?}: {}", ran.stderr);
        assert!(!ran.stdout.contains("damaged line"), "{}", ran.stdout);
        assert_eq!(ran.code, Some(0), "{words:?}: {}", ran.stderr);
        if words.contains(&"--json") {
            assert_eq!(fields(&document(&ran)), known, "{}", ran.stdout);
        }
    }
}

/// Red: the same silence. The scope decides, not a filter on states: the damage itself can hide a
/// session behind such a filter. `next` passes over an unknown session, so it names that one too.
#[test]
fn a_list_and_next_name_the_sessions_of_their_scope() {
    let rig = Rig::new("scope");
    for session in ["live", "lost", "park"] {
        rig.session(session);
    }
    rig.start("live");
    let healthy = rig.run(&["next"]);
    assert_eq!(healthy.stderr, "", "a healthy fleet");
    rig.damage("live", "events.jsonl", RECORD, NO_RECORD);
    rig.damage(
        "lost",
        "meta",
        b"tmux_server_kind=socket",
        b"tmux_server_kind=socke_",
    );
    rig.damage("park", "events.jsonl", RECORD, NO_RECORD);
    let live = rig.warning("live", "events.jsonl", NO_RECORD, UNKNOWN);
    let lost = rig.warning("lost", "meta", b"tmux_server_kind=", USED);
    let park = rig.warning("park", "events.jsonl", NO_RECORD, UNKNOWN);
    for (words, expected) in [
        (&["list"][..], vec![&live, &lost]),
        (&["list", "--needs-attn"], vec![&live, &lost]),
        (&["list", "--stopped"], vec![&park]),
        (&["list", "--all"], vec![&live, &lost, &park]),
        (&["brief"], vec![&live, &lost]),
        (&["next"], vec![&live, &lost]),
    ] {
        let ran = rig.run(words);
        assert_eq!(warnings(&ran), expected, "{words:?}: {}", ran.stderr);
        if words == ["next"] {
            assert_eq!(
                (ran.code, ran.stdout),
                (healthy.code, healthy.stdout.clone())
            );
        }
    }
}

/// Red: the same silence, for more than one line.
#[test]
fn a_reader_gives_the_number_of_damaged_lines_and_the_first_one() {
    let rig = Rig::new("plural");
    rig.session("park");
    rig.damage("park", "memo.tsv", b"\tdecision two", b" decision two");
    rig.damage("park", "memo.tsv", b"\tdecision three", b" decision three");
    rig.damage("park", "events.jsonl", RECORD, NO_RECORD);
    rig.damage("park", "events.jsonl", b"question two", b"questi\xffn two");
    let memo = rig.file("park", "memo.tsv").display().to_string();
    let log = rig.file("park", "events.jsonl").display().to_string();
    let text = |path: &str, effect: &str| {
        format!("ae: warning: 2 damaged lines in {path}:2 and later, {effect}; run 'ae doctor'")
    };
    for (words, expected) in [
        (&["@park", "memo", "read"][..], text(&memo, USED)),
        (&["@park", "requests", "all"], text(&log, USED)),
        (&["list", "--all"], text(&log, UNKNOWN)),
    ] {
        let ran = rig.run(words);
        assert_eq!(warnings(&ran), [expected], "{words:?}: {}", ran.stderr);
    }
}

/// Control: no reader warns about files without a damaged line, also when they look unusual.
#[test]
fn a_reader_says_nothing_about_a_healthy_session() {
    let rig = Rig::new("quiet");
    odd_but_healthy(&rig);
    for words in [
        &["list", "--all"][..],
        &["list", "--all", "--json"],
        &["next"],
        &["brief", "tail", "--full"],
        &["brief", "rows", "--seat", "lead"],
        &["@tail", "memo", "read", "--all"],
        &["@tail", "requests", "all"],
        &["@bare", "memo", "read"],
        &["@bare", "requests", "all"],
    ] {
        let ran = rig.run(words);
        assert!(warnings(&ran).is_empty(), "{words:?}: {}", ran.stderr);
        assert!(!ran.stdout.contains("damaged line"), "{}", ran.stdout);
    }
}

/// Control: a command that writes a memo says nothing new, and the damaged line stays as it is.
#[test]
fn a_memo_added_beside_a_damaged_line_leaves_the_line_alone() {
    let rig = Rig::new("added");
    rig.session("park");
    rig.damage("park", "memo.tsv", b"\tdecision two", b" decision two");
    rig.damage("park", "events.jsonl", RECORD, NO_RECORD);
    let before = contents(&rig.folder("park"));
    let ran = rig.run(&["@park", "memo", "add", "--topic", "plan", "decision four"]);
    assert_eq!((ran.code, ran.stderr.as_str()), (Some(0), ""));
    for file in ["memo.tsv", "events.jsonl"] {
        let after = fs::read(rig.file("park", file)).expect("a file of the session");
        assert!(after.starts_with(&before[file]), "{file} keeps its lines");
        assert!(after.len() > before[file].len(), "{file} has the new line");
    }
}
