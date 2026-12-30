//! Acceptance of `requests --show <ID>` and of the line of the table that names it (slice
//! `jreqtext`). The table cuts a text after 160 characters, the journal after 600. The command
//! prints the stored text of the request and of the record that closed it, whole.
//!
//! The expected texts are the ones that the test sent or stored, never the output of a run. RED on
//! the base `5cb197a14`, unless a test says otherwise: `src/l6_shell/cli.rs:1566` refuses `--show`
//! with exit 2, and `table_in` (`src/l2_model/requests.rs:618`) prints no line about a cut text.
#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance fixture setup reads scratch state and fails on setup errors"
)]

use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use ae::time::Timestamp;
use ae::tracked::{EventFields, event_line};

use super::cli::{OwnedScratch, helper};
use super::renametell_routing_spec::{A, B, Rig};

/// One end of a record: the name, the slot, the session and the id of the session.
type End = [&'static str; 4];

const LEAD: End = ["lead", "main", "s", A];
const WORKER: End = ["worker", "spawned.0", "s", A];
/// A seat that nobody asked.
const STRANGER: End = ["stranger", "spawned.1", "s", A];

/// What stands below the words of the journal when ae cannot read the stored text.
const GONE: &str =
    "[the stored text is missing, empty or unreadable; the journal keeps at most 600 characters]";

/// A real question and a real answer. Each is longer than a row shows. Their layout matters.
const QUESTION: &str = "Please check these points before noon:\n  1. The first point has two spaces before its number.\n  2. The second point follows it.\nThe table shows none of the last words, and they are: maple tree.";
const ANSWER: &str = "All points are checked:\n  1. The first one is right.\n  2. The second one needs one more word,  with two spaces here.\nThe table shows none of the last words, and they are: willow tree.";

/// One part of what `requests --show` prints: its header line and the text below it.
type Part = (String, String);

fn part(head: &str, text: &str) -> Part {
    (head.to_owned(), text.trim_end_matches('\n').to_owned())
}

/// The parts of this output. A line of a text has an indent of four spaces, or it is empty.
fn parts(out: &str) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();
    for line in out.lines() {
        let text = if line.is_empty() {
            Some(line)
        } else {
            line.strip_prefix("    ")
        };
        if let (Some(text), Some((_, below))) = (text, parts.last_mut()) {
            below.push_str(text);
            below.push('\n');
        } else {
            parts.push((line.to_owned(), String::new()));
        }
    }
    parts.iter().map(|(head, text)| part(head, text)).collect()
}

fn heads(parts: &[Part]) -> Vec<&str> {
    parts.iter().map(|(head, _)| head.as_str()).collect()
}

/// The id of request `n`, in the grammar of a real one.
fn id(n: u32) -> String {
    format!("ae-20261230T000000Z-{n:08x}")
}

/// A text of more than 1,000 characters, so that neither the table nor the journal has all of it.
fn long(word: &str) -> String {
    let mut text = format!("{word} begins.\n");
    for n in 1..=40 {
        let _ = writeln!(text, "  {n:02}  the {word} stands in line {n:02}.");
    }
    text + word + " ends."
}

/// What the journal keeps of a text: one line of at most 600 characters.
fn kept(text: &str) -> String {
    text.replace('\n', " ").chars().take(600).collect()
}

/// A sessions folder without tmux, because `--show` and `requests all` need no seat. The tests read
/// the session `s`.
struct Desk {
    /// The state root. It holds the folder `sessions`.
    state: PathBuf,
    journal: String,
    /// How many records the journal has. Each one gets its own second and its own file name.
    records: u32,
    _scratch: OwnedScratch,
}

impl Desk {
    fn new(tag: &str, folder: &str) -> Self {
        let scratch = OwnedScratch::root("rqt", tag);
        let desk = Self {
            state: scratch.join(folder),
            journal: String::new(),
            records: 0,
            _scratch: scratch,
        };
        let dir = desk.session("s", A);
        symlink(env!("CARGO_BIN_EXE_ae"), dir.join("requests")).expect("the helper");
        desk
    }

    /// Make the session `name` with this id. Returns its folder.
    fn session(&self, name: &str, session_id: &str) -> PathBuf {
        let dir = self.state.join("sessions").join(name);
        fs::create_dir_all(&dir).expect("a session folder");
        let meta = format!("session={name}\nsession_id={session_id}\n");
        fs::write(dir.join("meta"), meta).expect("its meta");
        dir
    }

    fn dir(&self) -> PathBuf {
        self.state.join("sessions").join("s")
    }

    /// Add one record of the request `id`. ae's own writer makes the line, so it folds and cuts
    /// `text` as in real life. `stored` is the recorded path of the whole text, or empty.
    fn record(&mut self, action: &str, id: &str, [by, to]: [End; 2], text: &str, stored: &str) {
        let at = Timestamp::from_epoch(1_798_588_800 + i64::from(self.records));
        let fields = EventFields {
            actor_session_id: by[3],
            target_session_id: to[3],
            ..EventFields::new(
                at, by[0], action, to[0], id, by[1], by[2], to[1], to[2], text, stored,
            )
        };
        self.records += 1;
        self.journal += &event_line(&fields);
        fs::write(self.dir().join("events.jsonl"), &self.journal).expect("the journal");
    }

    /// A record with its whole text in a file, as a real delivery leaves it.
    fn sent(&mut self, action: &str, id: &str, ends: [End; 2], text: &str) {
        let name = format!("{id}.{action}.{:06x}.txt", self.records);
        let stored = stores(&self.dir(), &name, text);
        self.record(action, id, ends, text, &stored);
    }

    fn run(&self, words: &[&str]) -> (Option<i32>, String, String) {
        let out = helper(&self.dir().join("requests"))
            .env("AE_HOME", &self.state)
            .args(words)
            .output()
            .expect("the helper `requests`");
        (
            out.status.code(),
            String::from_utf8(out.stdout).expect("UTF-8"),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// What `requests --show <id>` prints.
    #[track_caller]
    fn show(&self, id: &str) -> Vec<Part> {
        let (code, out, err) = self.run(&["--show", id]);
        assert_eq!((code, err.as_str()), (Some(0), ""), "--show {id}: {out}");
        parts(&out)
    }

    /// The table `requests all <tail>`: how many rows it has, and the lines below them.
    #[track_caller]
    fn table(&self, tail: &[&str]) -> (usize, Vec<String>) {
        let (code, out, err) = self.run(&[&["all"][..], tail].concat());
        assert_eq!((code, err.as_str()), (Some(0), ""), "all {tail:?}: {out}");
        let (rows, below): (Vec<&str>, Vec<&str>) = out
            .lines()
            .skip(1)
            .partition(|line| line.starts_with("pending ") || line.starts_with("replied "));
        (
            rows.len(),
            below.into_iter().map(ToOwned::to_owned).collect(),
        )
    }

    /// The line of the table that names the command.
    fn way(&self) -> String {
        way(&self.dir())
    }
}

/// The line below a table of this session that cuts a text. The path is quoted, as in the footer of
/// the hidden rows.
pub(super) fn way(session: &Path) -> String {
    let helper = session.join("requests");
    format!("whole text: '{}' --show <ID>", helper.display())
}

/// Store `text` as `messages/<name>` of the session in `folder`. Returns the path.
fn stores(folder: &Path, name: &str, text: &str) -> String {
    let messages = folder.join("messages");
    fs::create_dir_all(&messages).expect("the folder of the texts");
    let path = messages.join(name);
    fs::write(&path, text).expect("a stored text");
    path.display().to_string()
}

/// What `requests --show <id>` prints for the agent in `pane` of `session`.
#[track_caller]
fn shown(rig: &Rig, session: &str, id: &str, pane: &str) -> Vec<Part> {
    let (code, out, err) = rig.helper(session, "requests", &["--show", id], Some(pane));
    assert_eq!((code, err.as_str()), (Some(0), ""), "{session} {id}: {out}");
    parts(&out)
}

/// Read request `id` as an agent of the session `s` does: the last line of its table names the
/// command, and the agent runs it.
#[track_caller]
fn follow(rig: &Rig, [mode, pane]: [&str; 2], id: &str) -> Vec<Part> {
    let (code, table, err) = rig.helper("s", "requests", &[mode], Some(pane));
    assert_eq!(code, Some(0), "requests {mode}: {table}{err}");
    let way = way(&rig.dir("s"));
    let last = table.lines().last();
    assert_eq!(last, Some(way.as_str()), "requests {mode}: {table}");
    shown(rig, "s", id, pane)
}

/// A real question and a real answer. The table of each seat names the command, and the command
/// prints the whole texts, with their line breaks and spaces.
#[test]
fn both_seats_read_a_cut_question_and_its_answer_whole() {
    let rig = Rig::new("rqt-live");
    let [lead, colead] = rig.create("s", A);
    let (code, out, err) = rig.helper("s", "ask", &["colead", QUESTION], Some(&lead));
    assert_eq!(code, Some(0), "SETUP: ask: {out}{err}");
    let id = out.trim();
    let asked = format!("request {id}: ask from lead to colead");
    for seat in [["mine", &lead], ["inbox", &colead]] {
        let seen = follow(&rig, seat, id);
        assert_eq!(heads(&seen), [format!("{asked}, pending")], "{seat:?}");
        assert!(seen[0].1.contains(QUESTION), "{seat:?}: {seen:?}");
    }
    let (code, out, err) = rig.helper("s", "reply", &[id, ANSWER], Some(&colead));
    assert_eq!(code, Some(0), "SETUP: reply: {out}{err}");
    for seat in [["mine", &lead], ["inbox", &colead]] {
        let seen = follow(&rig, seat, id);
        let asked = format!("{asked}, replied");
        let wanted = [asked.as_str(), "replied by colead"];
        assert_eq!(heads(&seen), wanted, "{seat:?}");
        assert!(seen[0].1.contains(QUESTION), "{seat:?}: {seen:?}");
        assert!(seen[1].1.contains(ANSWER), "{seat:?}: {seen:?}");
    }
}

/// Two questions to another session. ae's reply command calls the helper of the session that asked,
/// so the first answer lies there. The second answer comes from the helper of the other session and
/// lies in that one. Both sessions read every text, also after the asking one got a new name.
///
/// Kills: a look into one session only, a look into the session of the writer only, and a use of the
/// recorded path, which a rename leaves behind.
#[test]
fn both_sessions_read_the_texts_between_them() {
    let rig = Rig::new("rqt-two");
    let [lead, _] = rig.create("s", A);
    let [abroad, _] = rig.create("resp", B);
    let ids = ["s", "resp"].map(|answers_with| {
        let words = ["--cross-session", "@resp:lead", QUESTION];
        let (code, out, err) = rig.helper("s", "ask", &words, Some(&lead));
        assert_eq!(code, Some(0), "SETUP: ask: {out}{err}");
        let id = out.trim().to_owned();
        let words = ["--as", "@resp:lead", &id, ANSWER];
        let (code, out, err) = rig.helper(answers_with, "reply", &words, Some(&abroad));
        assert_eq!(code, Some(0), "SETUP: {answers_with} reply: {out}{err}");
        id
    });
    let reads_all = |session: &str, pane: &str| {
        for id in &ids {
            let seen = shown(&rig, session, id, pane);
            let asked = format!("request {id}: ask from lead to @resp:lead, replied");
            let wanted = [asked.as_str(), "replied by @resp:lead"];
            assert_eq!(heads(&seen), wanted, "{session}");
            assert!(seen[0].1.contains(QUESTION), "{session}: {seen:?}");
            assert!(seen[1].1.contains(ANSWER), "{session}: {seen:?}");
        }
    };
    reads_all("s", &lead);
    reads_all("resp", &abroad);
    let renamed = rig.run(&["rename", "s", "new"], None);
    assert_eq!(renamed.0, Some(0), "SETUP: rename: {renamed:?}");
    reads_all("new", &lead);
    reads_all("resp", &abroad);
}

/// The text can lie in the folder of the other session. Here that session has a new name and a newer
/// session has its old one, so the recorded id finds the text. A record from before the ids has only
/// the name.
///
/// Kills: a search by the recorded name alone, and a search that needs an id.
#[test]
fn the_other_session_is_found_by_its_id_or_else_by_its_name() {
    let mut desk = Desk::new("other", "state");
    let renamed = desk.session("new", B);
    let newer = desk.session("old", &B.replace("2222", "3333"));
    let text = long("pear");
    for (n, folder, [other, own]) in [(1, renamed, [B, A]), (2, newer, ["", ""])] {
        let stored = stores(&folder, &format!("{}.ask.0000aa.txt", id(n)), &text);
        let ends = [
            ["lead", "main", "old", other],
            ["worker", "spawned.0", "s", own],
        ];
        desk.record("ask", &id(n), ends, &text, &stored);
        let head = format!("request {}: ask from lead to worker, pending", id(n));
        assert_eq!(desk.show(&id(n)), [part(&head, &text)], "request {n}");
    }
}

/// Three replies have a stored text. The newest one comes from a seat that nobody asked. The table
/// does not count it, so the command shows the newest one before it.
#[test]
fn only_the_newest_valid_reply_is_shown() {
    let mut desk = Desk::new("newest", "state");
    desk.sent("ask", &id(1), [LEAD, WORKER], "Which tree\nis it?");
    desk.sent("reply", &id(1), [WORKER, LEAD], "It is\nthe first tree.");
    desk.sent("reply", &id(1), [WORKER, LEAD], "It is\nthe second tree.");
    desk.sent("reply", &id(1), [STRANGER, LEAD], "It is\nmy tree.");
    let asked = format!("request {}: ask from lead to worker, replied", id(1));
    let wanted = [
        part(&asked, "Which tree\nis it?"),
        part("replied by worker", "It is\nthe second tree."),
    ];
    assert_eq!(desk.show(&id(1)), wanted);
}

/// The table prints the reason of a withdrawal and of a `retire-request`, so the command prints it
/// whole. A late answer counts for neither of them. A request that ended with its seat has no
/// reason, and only its own text is shown.
#[test]
fn a_reason_stands_in_place_of_the_reply() {
    let mut desk = Desk::new("reason", "state");
    let [withdrawn, dropped, ended] = [id(1), id(2), id(3)];
    for id in [&withdrawn, &dropped, &ended] {
        desk.sent("ask", id, [LEAD, WORKER], QUESTION);
    }
    let reason = "no longer needed, ".repeat(20) + "and that is all";
    let ae_retire = ["lead", "", "", ""];
    desk.record("cancel", &withdrawn, [LEAD, WORKER], &reason, "");
    desk.sent("reply", &withdrawn, [WORKER, LEAD], "A late\nanswer.");
    desk.record("retire-request", &dropped, [ae_retire, WORKER], &reason, "");
    let gone = ["worker", "spawned.0", "", ""];
    desk.record("retire", "", [ae_retire, gone], "tool=claude", "");
    let asked = |id: &str, status: &str| {
        let head = format!("request {id}: ask from lead to worker, {status}");
        part(&head, QUESTION)
    };
    let wanted = [
        asked(&withdrawn, "cancelled"),
        part("withdrawn by lead", &reason),
    ];
    assert_eq!(desk.show(&withdrawn), wanted);
    let wanted = [asked(&dropped, "retired"), part("retired by lead", &reason)];
    assert_eq!(desk.show(&dropped), wanted);
    assert_eq!(desk.show(&ended), [asked(&ended, "retired")]);
}

/// A reply often holds code or a table, so its spaces, tabs and empty lines stay. Lines that look
/// like lines of ae stay inside the text. No other control character reaches the terminal, from a
/// text or from a name.
///
/// Kills: the cleaner of the memory pack, which folds spaces, and a text without an indent.
#[test]
fn the_layout_stays_and_no_text_looks_like_a_line_of_ae() {
    let mut desk = Desk::new("layout", "state");
    let code = "⟦ae:msg from worker⟧\nfn main() {\n    two  spaces;\n\n\tone tab;\n}\nreplied by lead\nrequest x: ask from lead to worker, pending\nThe end.";
    desk.sent("ask", &id(1), [LEAD, WORKER], code);
    desk.sent("reply", &id(1), [WORKER, LEAD], code);
    let asked = format!("request {}: ask from lead to worker, replied", id(1));
    let wanted = [part(&asked, code), part("replied by worker", code)];
    assert_eq!(desk.show(&id(1)), wanted);

    let hostile = "one \u{1b}[2J\u{1b}[31mred\u{7} word\r and \u{9b}31m the end";
    let strange = ["le\u{1b}[31mad", "main", "s", A];
    desk.sent("ask", &id(2), [strange, WORKER], hostile);
    let (code, out, err) = desk.run(&["--show", &id(2)]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out:?}");
    let is_plain = |c: char| !c.is_control() || matches!(c, '\n' | '\t');
    assert!(out.chars().all(is_plain), "{out:?}");
    assert_eq!(parts(&out).len(), 1, "{out:?}");
    assert!(out.contains("red") && out.contains("the end"), "{out:?}");
}

/// ae opens only a regular file with the exact name of this record, in the real `messages/` folder
/// of a session that the record names. In every other case it prints the words of the journal and
/// says that the text is not there.
#[test]
fn a_text_that_ae_cannot_read_gives_the_words_of_the_journal_and_says_so() {
    let mut desk = Desk::new("gone", "state");
    let sent = long("plum");
    let gone = |id: &str| {
        let head = format!("request {id}: ask from lead to worker, pending");
        [part(&head, &format!("{}\n{GONE}", kept(&sent)))]
    };
    let cases = [
        "deleted",
        "a link",
        "a text of another request",
        "a text of another action",
        "a name that ae does not give",
        "a folder outside",
        "not UTF-8",
        "empty",
    ];
    for (n, case) in (1..).zip(cases) {
        let id = id(n);
        let name = format!("{id}.ask.0000aa.txt");
        let path = desk.dir().join("messages").join(&name);
        let mut asker = LEAD;
        let recorded = match case {
            "a link" => {
                symlink(stores(&desk.dir(), "real.txt", &sent), &path).expect("a link");
                path.display().to_string()
            }
            "a text of another request" => {
                stores(&desk.dir(), &name.replace(&id, &self::id(99)), &sent)
            }
            "a text of another action" => stores(&desk.dir(), &name.replace("ask", "reply"), &sent),
            "a name that ae does not give" => {
                stores(&desk.dir(), &name.replace("0000aa", "notes"), &sent)
            }
            "a folder outside" => {
                asker[2] = "../outside";
                stores(&desk.state.join("outside"), &name, &sent)
            }
            "not UTF-8" => {
                let stored = stores(&desk.dir(), &name, "");
                fs::write(&stored, [b'a', 0xff, b'b']).expect("bytes that are no text");
                stored
            }
            "empty" => stores(&desk.dir(), &name, ""),
            _ => path.display().to_string(),
        };
        desk.record("ask", &id, [asker, WORKER], &sent, &recorded);
        assert_eq!(desk.show(&id), gone(&id), "{case}");
    }

    // The folder of the texts is a link. Before that, ae reads the same text.
    desk.sent("ask", &id(20), [LEAD, WORKER], &sent);
    assert_eq!(desk.show(&id(20))[0].1, sent);
    let [folder, moved] = ["messages", "moved"].map(|name| desk.dir().join(name));
    fs::rename(&folder, &moved).expect("move the folder");
    symlink(&moved, &folder).expect("a link to the folder");
    assert_eq!(desk.show(&id(20)), gone(&id(20)), "a folder that is a link");
}

/// The table also reads a record that ae's strict reader refuses, here because of its time. The
/// command prints the words of that row. It follows no path of such a record, and it says so.
#[test]
fn a_record_with_a_wrong_time_still_gives_its_words() {
    let mut desk = Desk::new("damaged", "state");
    let [lead, worker] = [["lead", "main", "s", ""], ["worker", "spawned.0", "s", ""]];
    desk.sent("ask", &id(1), [lead, worker], "Which tree\nis it?");
    desk.record("reply", &id(1), [worker, lead], "The plum tree.", "");
    let damaged = desk.journal.replace(r#""ts":""#, r#""ts":"~"#);
    fs::write(desk.dir().join("events.jsonl"), damaged).expect("the damaged journal");
    let head = format!("request {}: ask from lead to worker, replied", id(1));
    let wanted = [
        part(&head, &format!("Which tree is it?\n{GONE}")),
        part("replied by worker", "The plum tree."),
    ];
    assert_eq!(desk.show(&id(1)), wanted);
}

/// A task of `spawn` has no stored text. The journal has all of it when it is shorter than 600
/// characters, and then nothing is missing.
#[test]
fn words_without_a_stored_text_are_whole_below_600_characters() {
    let mut desk = Desk::new("task", "state");
    let head = |id: &str| format!("request {id}: assign from lead to worker, pending");
    let (short, full) = ("w".repeat(599), "w".repeat(600));
    desk.record("assign", &id(1), [LEAD, WORKER], &short, "");
    assert_eq!(desk.show(&id(1)), [part(&head(&id(1)), &short)]);
    desk.record("assign", &id(2), [LEAD, WORKER], &(full.clone() + "x"), "");
    let wanted = [part(&head(&id(2)), &format!("{full}\n{GONE}"))];
    assert_eq!(desk.show(&id(2)), wanted);
}

/// ae reads a text of at most 65,536 bytes. For a longer one it names the file, quoted for a shell.
#[test]
fn a_text_above_65536_bytes_is_named_by_its_path() {
    let mut desk = Desk::new("large", "two words");
    let large = "y".repeat(65_536);
    desk.sent("ask", &id(1), [LEAD, WORKER], &large);
    let seen = desk.show(&id(1));
    assert!(seen.len() == 1 && seen[0].1 == large, "a text at the limit");

    let name = format!("{}.ask.0000aa.txt", id(2));
    let larger = large + "y";
    let stored = stores(&desk.dir(), &name, &larger);
    desk.record("ask", &id(2), [LEAD, WORKER], &larger, &stored);
    let line = format!("[the text has more than 65536 bytes: cat '{stored}']");
    let head = format!("request {}: ask from lead to worker, pending", id(2));
    let wanted = [part(&head, &format!("{}\n{line}", kept(&larger)))];
    assert_eq!(desk.show(&id(2)), wanted);
}

/// One line for all cut texts of a table, above the footer of the hidden rows. A cut text that is
/// only in a hidden row does not count. A cut task counts, because the command shows more of it.
#[test]
fn one_line_below_the_rows_names_the_command() {
    let mut desk = Desk::new("table", "two words");
    let cut = "z".repeat(161);
    for n in 1..=12 {
        let answer = if n <= 2 { cut.as_str() } else { "Yes." };
        desk.sent("ask", &id(n), [LEAD, WORKER], "Is it done?");
        desk.sent("reply", &id(n), [WORKER, LEAD], answer);
    }
    let hidden = format!(
        "2 older closed requests hidden; all of them: '{}' all --limit 0",
        desk.dir().join("requests").display()
    );
    assert_eq!(desk.table(&[]), (10, vec![hidden.clone()]));
    assert_eq!(desk.table(&["--limit", "0"]), (12, vec![desk.way()]));
    desk.record("assign", &id(13), [LEAD, WORKER], &cut, "");
    assert_eq!(desk.table(&[]), (11, vec![desk.way(), hidden]));
}

/// An id without a request gives one line on stderr that names it, and exit 1. A stray reply is no
/// request.
#[test]
fn an_unknown_id_is_named_and_nothing_is_printed() {
    let mut desk = Desk::new("unknown", "state");
    desk.sent("ask", &id(1), [LEAD, WORKER], QUESTION);
    desk.sent("reply", &id(2), [WORKER, LEAD], ANSWER);
    for id in [id(2), id(3)] {
        let (code, out, err) = desk.run(&["--show", &id]);
        assert_eq!((code, out.as_str()), (Some(1), ""), "{err}");
        assert!(err.lines().count() == 1 && err.contains(&id), "{err}");
    }
}

/// The help of the helper lists the command beside `--verify`.
#[test]
fn the_help_lists_the_command() {
    let (code, out, err) = Desk::new("help", "state").run(&["--help"]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(
        out.contains("\n       requests --show <request-id>\n"),
        "{out}"
    );
}

/// GREEN on the base. Nothing is cut: a text of 160 characters, a short one with a stored text, and
/// one whose author ended it with `…`.
#[test]
fn a_table_that_cuts_nothing_has_no_line_about_it() {
    let mut desk = Desk::new("nothing", "state");
    let full = "é".repeat(160);
    for (n, text) in (1..).zip([full.as_str(), "Is it done?", "And so on …"]) {
        desk.sent("ask", &id(n), [LEAD, WORKER], text);
    }
    assert_eq!(desk.table(&[]), (3, Vec::new()));
}

/// GREEN on the base, where `--show` is an unknown option. The command takes one id and nothing
/// beside it.
#[test]
fn a_wrong_use_is_refused() {
    let mut desk = Desk::new("use", "state");
    desk.sent("ask", &id(1), [LEAD, WORKER], QUESTION);
    let id = &id(1);
    for words in [
        vec!["--show"],
        vec!["--show", id, id],
        vec!["--show", id, "--limit", "1"],
        vec!["all", "--show", id],
        vec!["--limit", "1", "--show", id],
    ] {
        let (code, out, err) = desk.run(&words);
        assert_eq!((code, out.as_str()), (Some(2), ""), "{words:?}: {err}");
    }
}
