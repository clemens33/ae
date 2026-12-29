//! For a long text ae pastes a pointer to the saved body. Each pointer must
//! stand whole in the Claude box of a lead pair, because ae presses no Enter on
//! a box that scrolls. The body carries what the pointer leaves out.

use super::{Boxed, HEIGHT, LAUNCH, PAIR_PANES, WIDE, edit_once, member, pair, read, recorded};
use ae::deliver::notice::compose;
use ae::json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// The rows that the box shows in a pane of `HEIGHT` before it scrolls.
const ROOM: usize = 6;

const SESSIONS: &str = "/Users/somebody/.ae/sessions";
/// The session that sends, and whose directory holds the saved body.
const SENDING: &str = "aedev";
const ASK: &str = "ae-20261229T110540Z-0f3ad3ed";
const REVIEW: &str = "review-20261229T110540Z-0f3ad3ed";
/// A long name of a seat, and the names by which another session knows a sender.
const HEAVY: &str = "claude-reviewer-heavy";
const ABROAD: [&str; 3] = ["ae/orchestrator", "aedev:ownenter-driver", "human:chat"];

/// The actions whose pointer has words of its own today.
const NAMED: [&str; 8] = [
    "ask",
    "charter-update",
    "instructions-update",
    "interrupt",
    "reply",
    "review",
    "rules-update",
    "spawn",
];

/// Put `letter` behind the last row, or on a new one when the last is full.
fn put(rows: &mut Vec<Vec<char>>, edge: usize, letter: char) {
    if rows.last().is_none_or(|row| row.len() >= edge) {
        rows.push(Vec::new());
    }
    if let Some(row) = rows.last_mut() {
        row.push(letter);
    }
}

/// The rows that `text` takes in the box of a Claude pane of `columns`. A word
/// wider than a row starts on this one, unless a new row saves a break.
fn wrapped(text: &str, columns: usize) -> Vec<String> {
    let edge = columns - 4;
    let mut rows = vec![Vec::new()];
    for (at, word) in text.split(' ').enumerate() {
        if at > 0 {
            put(&mut rows, edge, ' ');
        }
        let used = rows.last().map_or(0, Vec::len);
        let size = word.chars().count();
        let breaks = if size > edge {
            (size - 1) / edge < 1 + (size - (edge - used) - 1) / edge
        } else {
            used > 0 && size > 0 && used + size > edge
        };
        if breaks {
            rows.push(Vec::new());
        }
        for letter in word.chars() {
            put(&mut rows, edge, letter);
        }
    }
    rows.iter()
        .map(|row| row.iter().collect::<String>().trim_matches(' ').to_owned())
        .collect()
}

#[test]
fn the_wrap_rule_is_the_one_of_the_recorded_client() {
    for ([columns, height, hidden], text, shown) in recorded() {
        let rows = wrapped(&text, columns);
        assert_eq!(
            rows.len(),
            hidden + shown.len(),
            "{columns}x{height}: {rows:?}"
        );
        assert_eq!(rows[hidden..], shown[..], "{columns}x{height}");
        if height == HEIGHT && hidden > 0 {
            assert_eq!(shown.len(), ROOM, "{columns}x{height}");
        }
    }
}

/// The actions to which `compose` gives words of their own, read from its
/// source, so that a new one is measured too.
fn named_actions() -> BTreeSet<String> {
    let (code, _) = include_str!("../../../src/l3_services/deliver/notice.rs")
        .split_once("#[cfg(test)]")
        .expect("the unit tests follow the code");
    let constants = include_str!("../../../src/l2_model/watchdog.rs");
    let words: Vec<&str> = code.split_whitespace().collect();
    let mut found = BTreeSet::new();
    for (word, after) in words.iter().zip(&words[1..]) {
        if !matches!(*after, "=>" | "|" | "if") {
            continue;
        }
        let name = word.rsplit("::").next().unwrap_or_default();
        let literal = name
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'));
        if let Some(action) = literal {
            found.insert(action.to_owned());
        } else if name.ends_with("_ACTION") {
            let (action, _) = constants
                .split_once(&format!("const {name}: &str = \""))
                .and_then(|(_, tail)| tail.split_once('"'))
                .unwrap_or_else(|| panic!("src/l2_model/watchdog.rs spells {name}"));
            found.insert(action.to_owned());
        }
    }
    found
}

/// A text too long to paste: its action, the id of its request, who sends it
/// and the session that reads it.
struct Long {
    action: String,
    id: &'static str,
    sender: &'static str,
    reader: &'static str,
}

/// Every kind of pointer, from the senders that make it longest.
fn long_texts() -> Vec<Long> {
    let mut actions = named_actions();
    for action in NAMED {
        assert!(actions.contains(action), "{action} is not in {actions:?}");
    }
    // All other actions share the words of `send`.
    actions.insert("send".to_owned());
    let mut texts = vec![Long {
        action: "auto-reseat-recover".to_owned(),
        id: LAUNCH,
        sender: "watchdog",
        reader: SENDING,
    }];
    for action in actions {
        let (ids, sender, abroad): (&[&'static str], _, &[&'static str]) = match action.as_str() {
            "ask" => (&[ASK], HEAVY, &ABROAD),
            "review" => (&[REVIEW], HEAVY, &ABROAD),
            "reply" => (&[ASK, REVIEW], HEAVY, &ABROAD),
            "spawn" => (&["spawn-spawned.12", ASK], HEAVY, &[]),
            "charter-update" | "instructions-update" | "rules-update" => (&[""], "watchdog", &[]),
            _ => (&[""], HEAVY, &ABROAD),
        };
        for &id in ids {
            let far = abroad.iter().map(|&sender| (sender, "other"));
            for (sender, reader) in std::iter::once((sender, SENDING)).chain(far) {
                texts.push(Long {
                    action: action.clone(),
                    id,
                    sender,
                    reader,
                });
            }
        }
    }
    texts
}

/// Whether a word of `pointer` is a path to `file`, for a reader who resolves it
/// from the directory `from` of their own session.
fn leads_to(pointer: &str, from: &Path, file: &Path) -> bool {
    pointer.split(' ').any(|word| {
        let mut end = PathBuf::new();
        for part in from.join(word).components() {
            if part == Component::ParentDir {
                end.pop();
            } else {
                end.push(part);
            }
        }
        end == file
    })
}

#[test]
fn every_pointer_stands_whole_in_the_claude_pane_of_a_lead_pair() {
    let home = Path::new(SESSIONS).join(SENDING);
    let mut faults = Vec::new();
    for text in long_texts() {
        let stem = if text.id.is_empty() {
            "msg-20261229T110540Z"
        } else {
            text.id
        };
        let file = home
            .join("messages")
            .join(format!("{stem}.{}.2ab5d8.txt", text.action));
        let pointer = compose(
            &text.action,
            text.id,
            text.sender,
            &file,
            123_456,
            text.reader,
            SENDING,
            &home,
        )
        .unwrap_or_else(|| panic!("a pointer for {} from {}", text.action, text.sender));
        for columns in PAIR_PANES {
            let rows = wrapped(&pointer, columns).len();
            if rows > ROOM {
                faults.push(format!("{rows} rows at {columns} columns: {pointer}"));
            }
        }
        // The reader of a request answers to its id. No other text has one.
        let id = match text.action.as_str() {
            "ask" | "review" | "reply" | "spawn" => text.id,
            _ => "-",
        };
        if !pointer.contains(&format!("[{id}] LONG BODY 123456 B")) || !pointer.contains("read it")
        {
            faults.push(format!("the id, the size and the order to read: {pointer}"));
        }
        if !leads_to(&pointer, &Path::new(SESSIONS).join(text.reader), &file) {
            faults.push(format!("a path to {}: {pointer}", file.display()));
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// `lead` asks `colead` a question that is too long to paste.
fn ask_long(seat: &Boxed) -> (Option<i32>, String, String) {
    seat.helper(&["ask", seat.agent, &"Compare the two designs. ".repeat(500)])
}

#[test]
fn a_long_ask_lands_in_the_claude_pane_of_a_lead_pair() {
    for columns in PAIR_PANES {
        let seat = pair(&format!("fbask{columns}"), columns);
        let (code, said, why) = ask_long(&seat);
        assert_eq!(code, Some(0), "{said}{why}\n{}", seat.screen());
        assert_eq!(seat.enters(), 1, "one Enter");
        let asked = seat.rows("ask");
        assert_eq!(asked.len(), 1, "one request");
        let id = member(&asked[0], "ref");
        let file = Path::new(member(&asked[0], "body_file"));
        let from = file.ancestors().nth(2).expect("the session's directory");
        let received = seat.received();
        assert!(
            received.contains(&format!("[{id}] LONG BODY ")) && leads_to(&received, from, file),
            "{received:?}"
        );
        // The pointer may leave out how to answer, because the body says it.
        let body = read(file);
        let (_, order) = body
            .split_once("Reply only with: ")
            .expect("the body names the reply command");
        assert!(order.contains(id), "{order}");
    }
}

#[test]
fn a_receipt_that_an_older_ae_left_for_a_long_ask_stays_good() {
    let seat = pair("fbaskold", WIDE);
    seat.lose_enters();
    let (_, said, why) = ask_long(&seat);
    let lost = seat.enters();
    let receipts = seat.rows("paste-receipt");
    assert_eq!(receipts.len(), 1, "SETUP: one receipt: {said}{why}");
    let [id, pointer, digest, file] = ["ref", "paste_pointer", "paste_pointer_sha256", "body_file"]
        .map(|name| member(&receipts[0], name));
    let bytes = read(Path::new(file)).len();
    let name = file.rsplit('/').next().unwrap_or_default();
    // The exact words that ae pasted up to 2026.12.140.
    let older = format!(
        "⟦ae:msg from lead⟧[{id}] LONG BODY {bytes} B in your session dir: messages/{name} — read it first; then run your reply helper: reply {id} ⟧{id}⟧"
    );
    let journal = seat.rig.tool.dir.join("events.jsonl");
    let json = |text: &str| Value::str(text).render();
    let hash = ae::install::sha256_hex(older.as_bytes());
    let changed = edit_once(&read(&journal), &json(pointer), &json(&older));
    let changed = edit_once(&changed, &json(digest), &json(&hash));
    fs::write(&journal, changed).expect("the receipt of an older ae");
    seat.redraw(&older, "helper:");
    seat.take_enters();
    let (code, said, why) = seat.helper(&["resubmit", seat.agent]);
    assert_eq!(code, Some(0), "{said}{why}\n{}", seat.screen());
    assert_eq!(seat.enters(), lost + 1, "one more Enter");
    assert_eq!(seat.received(), older);
}
