//! For a long text ae pastes a pointer to the saved body. Each pointer must
//! stand whole in the Claude box of a lead pair, because ae presses no Enter on
//! a box that scrolls, and ae must prove it there. The body carries what the
//! pointer leaves out.

use super::{
    Boxed, FOOTER, HEIGHT, LAUNCH, PAIR_PANES, WIDE, edit_once, member, pair, read, recorded,
};
use ae::deliver::notice::{compose, prove};
use ae::json::Value;
use ae::tool::InputModel;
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

impl Long {
    /// The pointer that ae pastes for this text, and the file that it names.
    fn pointer(&self) -> (String, PathBuf) {
        let home = Path::new(SESSIONS).join(SENDING);
        let stem = if self.id.is_empty() {
            "msg-20261229T110540Z"
        } else {
            self.id
        };
        let file = home
            .join("messages")
            .join(format!("{stem}.{}.2ab5d8.txt", self.action));
        let pointer = compose(
            &self.action,
            self.id,
            self.sender,
            &file,
            123_456,
            self.reader,
            SENDING,
            &home,
        );
        let pointer =
            pointer.unwrap_or_else(|| panic!("a pointer for {} from {}", self.action, self.sender));
        (pointer, file)
    }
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
    let mut faults = Vec::new();
    for text in long_texts() {
        let (pointer, file) = text.pointer();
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

/// `rows` as a draft in the two kinds of boxes. Claude's stands between two rules,
/// and a blank row ends the one of Codex.
fn boxes(rows: &[String]) -> [(InputModel, String); 2] {
    let draft = rows.join("\n  ");
    let rule = "─".repeat(PAIR_PANES[0]);
    [
        (
            InputModel::BorderDelimited,
            format!("done\n\n{rule}\n❯\u{a0}{draft}\n{rule}\n  {FOOTER}\n"),
        ),
        (
            InputModel::StyleDelimited,
            format!("done\n\n› {draft}\n\n  gpt-6-sol high · ~/x\n"),
        ),
    ]
}

/// Drafts that are not the text of `rows`: another letter in one row, one row gone,
/// and the word of a person before or behind the text.
fn spoiled(rows: &[String]) -> Vec<Vec<String>> {
    let mut drafts = Vec::new();
    for at in 0..rows.len() {
        let mut other = rows.to_vec();
        other[at].pop();
        other[at].push('~');
        let mut gone = rows.to_vec();
        gone.remove(at);
        drafts.extend([other, gone]);
    }
    let mut before = rows.to_vec();
    before[0].insert_str(0, "wait ");
    let mut behind = rows.to_vec();
    behind[rows.len() - 1].push_str(" wait");
    drafts.extend([before, behind]);
    drafts
}

/// ae presses Enter only on a box that it proves to hold the pointer and nothing
/// else. In a narrow pane the sender and the id of a request do not fit on one row.
#[test]
fn ae_proves_every_pointer_in_the_box_of_a_lead_pair() {
    let mut faults = Vec::new();
    for text in long_texts() {
        let (pointer, _) = text.pointer();
        for columns in PAIR_PANES {
            let rows = wrapped(&pointer, columns);
            for (model, screen) in boxes(&rows) {
                if !prove(model, &screen, &pointer) {
                    faults.push(format!("{model:?}, {columns} columns, refused: {pointer}"));
                }
            }
            for draft in spoiled(&rows) {
                for (model, screen) in boxes(&draft) {
                    if prove(model, &screen, &pointer) {
                        faults.push(format!("{model:?}, {columns} columns, taken:\n{screen}"));
                    }
                }
            }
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

/// The Enter was lost in the same pane, and `resubmit` reads that box by its own rule.
#[test]
fn resubmit_accepts_a_long_ask_in_the_claude_pane_of_a_lead_pair() {
    for columns in PAIR_PANES {
        let seat = pair(&format!("fbaskre{columns}"), columns);
        seat.lose_enters();
        let (_, said, why) = ask_long(&seat);
        let lost = seat.enters();
        assert!(lost > 0, "the ask presses Enter: {said}{why}");
        seat.take_enters();
        let (code, said, why) = seat.helper(&["resubmit", seat.agent]);
        assert_eq!(code, Some(0), "{said}{why}\n{}", seat.screen());
        assert_eq!(seat.enters(), lost + 1, "one more Enter");
        assert_eq!(seat.received(), member(&seat.receipt(), "paste_pointer"));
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

// Kills: the short name, the name twice, a lost word, a wrong path, a weaker proof.
#[test]
fn a_review_from_another_session_names_it_in_full_or_stays_unsent() {
    let text = "Compare the two designs. ".repeat(4500);
    let mut faults = Vec::new();
    // In 39 columns 16 and 30 letters fit, but 20 to 29 do not, because of where rows break.
    // With 32 letters the words take 212 cells at least, and that box has 210.
    for (letters, columns) in [(16, 39), (16, 40), (30, 39), (32, 39)] {
        let seat = pair(&format!("fbfar{columns}x{letters}"), columns);
        let (root, sock) = (seat.rig.root.clone(), seat.rig.socket.clone());
        let world = super::ManuallyDrop::new(super::World { root, sock });
        let (session, to) = ("s".repeat(letters), format!("{}:colead", seat.rig.home));
        let far = world.session(&session, "lead", "");
        let (scope, fits) = (format!("@{session}"), letters < 32);
        seat.lose_enters();
        let words: [&str; 5] = [&scope, "review", "--cross-session", &to, &text];
        let told = world.run(Some(&far.pane), &words, &[]);
        let receipts = seat.rows("paste-receipt");
        assert_eq!(receipts.len(), 1, "SETUP: one receipt: {told:?}");
        let [id, paste, file] =
            ["ref", "paste_pointer", "body_file"].map(|key| member(&receipts[0], key));
        let (name, file) = (format!("{scope}:lead"), Path::new(file));
        let body = read(file);
        let size = format!("[{id}] LONG BODY {} B", body.len());
        let whole = paste.contains(&size) && paste.contains("read it") && paste.ends_with("⟧-⟧");
        let (lost, unsent) = (seat.enters(), told.2.contains("Nothing was submitted"));
        seat.take_enters();
        seat.helper(&["resubmit", seat.agent]);
        let checks = [
            ("name", paste.starts_with(&format!("⟦ae:msg from {name}⟧"))),
            ("name once", paste.matches(&name).count() == 1),
            ("words", whole),
            ("path", leads_to(paste, &seat.rig.tool.dir, file)),
            ("body", body.contains(&format!("{id} from {name}: {text}"))),
            ("refusal", unsent != fits),
            ("Enter", (lost > 0) == fits),
            ("Enter of resubmit", (seat.enters() > lost) == fits),
            ("turn", (seat.received() == paste) == fits),
        ];
        let failed = checks.iter().filter(|(_, met)| !met).map(|(what, _)| *what);
        faults.extend(failed.map(|what| format!("{letters} in {columns}, {what}: {paste}")));
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

// Kills: an upgrade that forgets the words it pasted for this reply, and a skipped comparison.
#[test]
fn a_receipt_that_an_older_ae_left_for_a_reply_under_a_full_name_stays_good() {
    let seat = pair("fbreplyold", WIDE);
    let (root, sock) = (seat.rig.root.clone(), seat.rig.socket.clone());
    let world = super::ManuallyDrop::new(super::World { root, sock });
    let far = world.session("other", "lead", "");
    let home = format!("@{}", seat.rig.home);
    let ask: [&str; 5] = [&home, "ask", "--cross-session", "other:lead", "Which one?"];
    let asked = world.run(Some(&seat.pane), &ask, &[]);
    assert_eq!(asked.0, Some(0), "SETUP: colead asks: {asked:?}");
    let id = asked.1.trim();
    let text = ["Compare the two designs."; 500].join(" ");
    seat.lose_enters();
    // The helper of the replier, with the name that the delivered reply command spells.
    let reply: [&str; 6] = ["@other", "reply", "--as", "@other:lead", id, &text];
    let told = world.run(Some(&far.pane), &reply, &[]);
    let (lost, receipts) = (seat.enters(), seat.rows("paste-receipt"));
    assert_eq!(receipts.len(), 1, "SETUP: one receipt: {told:?}");
    let [pointer, file] = ["paste_pointer", "body_file"].map(|key| member(&receipts[0], key));
    let body = read(Path::new(file));
    assert_eq!(body, format!("⟦ae:msg from @other:lead⟧\n[{id}] {text}"));
    let (bytes, name) = (body.len(), file.rsplit('/').next().unwrap_or_default());
    // The exact words that the releases 2026.12.141 to 2026.12.144 pasted for this reply.
    let older = format!(
        "⟦ae:msg from @other:lead⟧[{id}] LONG BODY {bytes} B: ../other/messages/{name} — read it first ⟧-⟧"
    );
    assert!(leads_to(&older, &seat.rig.tool.dir, Path::new(file)));
    seat.take_enters();
    let resubmitted = |from: &str, into: &str, mark: &str| {
        let hashes = [from, into].map(|text| ae::install::sha256_hex(text.as_bytes()));
        seat.journal_reads(&[(from, into), (&hashes[0], &hashes[1])]);
        seat.redraw(into, mark);
        let told = seat.helper(&["resubmit", seat.agent]);
        let words = told.2.contains("REFUSED — body");
        (told.0, words, seat.enters() - lost, seat.received())
    };
    let other = older.replace("first", "First");
    let refused = resubmitted(pointer, &other, "First");
    assert_eq!(refused, (Some(1), true, 0, String::new()), "one letter");
    let taken = resubmitted(&other, &older, "first");
    assert_eq!(taken, (Some(0), false, 1, older), "the older words");
}
