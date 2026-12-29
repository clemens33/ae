//! The context use Codex draws in its own status line, per seat in `ae list`.
//!
//! ORACLE: the requirement. A Codex seat whose main thread draws the item
//! `Context N% used` in the status line under its own box names N. The optional
//! JSON member `context_used_percent` holds every value from 0 to 100 as a number.
//! The table row shows the words `Context N% used` from 80 on (lead ruling,
//! 2026-12-29). The item `Context N% left` is the same value counted from the
//! other end: codex 0.180.0 drew both, and they gave 100 on all 101 steps. A
//! narrow pane wraps the line, also inside the item.
//!
//! Everything else says nothing in both renderings: no item, a cut or malformed
//! one, two that disagree, a side chat, a dialog, and quoted text in the
//! transcript, in a draft or in the history. The number is display only: it costs
//! no pane read and no other cell, and a roster without one keeps its exact bytes.
//!
//! PATH: the one of the Claude counter, on the same board: a frame in a real pane,
//! real stepped watchdog cycles, then the real `ae list` in both renderings. The
//! form of the roster fact is the product's choice, so no test names it. The
//! frames are in `tests/fixtures/codexcontext` (codex 0.180.0) and, for older
//! releases, in `tests/fixtures/harness-state`. A derived frame edits the status
//! line of a measured one.

use std::fmt::Write as _;

use ae::digest::Status;
use ae::json::Value;
use ae::time::Timestamp;
use ae::tmux::WatchPane;

use super::super::{agent, keys, live, pane, roster, session, triple};
use super::{ABOVE, Board, INTERVAL, NINE, ROSTER_BYTES, Seat, both, epoch_of, filled, put, shown};
use crate::support::edit_once;

/// The JSON member, a bare number in percent.
const MEMBER: &str = "context_used_percent";
/// The least use the table row shows, written out: the contract, not the
/// product's constant.
const ROW_FROM: u64 = 80;

macro_rules! frame {
    ($name:literal) => {
        include_str!(concat!("../fixtures/codexcontext/codex-", $name, ".txt"))
    };
}

macro_rules! older {
    ($name:literal) => {
        include_str!(concat!("../fixtures/harness-state/codex-", $name, ".txt"))
    };
}

/// The frame every derived case edits, its item, and what follows the item.
const IDLE: &str = frame!("idle-0.180.0-120x40");
const ITEM: &str = "Context 87% used";
const REST: &str = " · weekly 86% left";
/// The same box in a pane of 80 columns.
const SMALL: &str = frame!("idle-0.180.0-80x23");
/// Without a setting for its status line, Codex draws no context item.
const DEFAULT_LINE: &str = frame!("default-line-0.180.0-80x23");
const DRAFT: &str = frame!("draft-0.180.0-80x23");
const APPROVAL: &str = frame!("approval-0.180.0-80x23");
const SIDE_FOCUS: &str = frame!("side-focus-0.180.0-80x23");
/// The side chat has the focus, and only the tabs on top name it.
const SIDE_CUT: &str = frame!("side-cut-0.180.0-39x23");
/// The line stops inside the item: `Context 87%…`.
const CUT: &str = frame!("cut-0.180.0-31x23");

/// The measured frames whose own status line has the whole item.
const MEASURED: &[(&str, &str, u64)] = &[
    ("one-row", IDLE, 87),
    ("wrap-52", frame!("idle-0.180.0-52x23"), 87),
    ("wrap-44", frame!("idle-0.180.0-44x23"), 87),
    ("wrap-39", frame!("idle-0.180.0-39x23"), 87),
    ("wrap-24", frame!("idle-0.180.0-24x23"), 87),
    ("last", frame!("last-0.180.0-35x30"), 87),
    ("cut-behind", frame!("cut-0.180.0-36x23"), 87),
    ("busy", frame!("busy-0.180.0-39x23"), 87),
    ("busy-draft", frame!("busy-draft-0.180.0-80x23"), 87),
    ("queued", frame!("queued-0.180.0-80x23"), 87),
    ("compacting", frame!("compacting-0.180.0-80x23"), 87),
    ("compacted", frame!("compacted-0.180.0-80x23"), 2),
    ("draft", DRAFT, 87),
    ("draft-39", frame!("draft-0.180.0-39x23"), 87),
    ("draft-rows", frame!("draft-rows-0.180.0-80x23"), 87),
    ("shortcuts", frame!("shortcuts-0.180.0-80x23"), 87),
    ("slash", frame!("slash-0.180.0-80x23"), 87),
    ("plan", frame!("plan-0.180.0-80x23"), 87),
    ("full", frame!("full-0.180.0-39x23"), 100),
    ("left", frame!("left-0.180.0-80x23"), 87),
    ("left-44", frame!("left-0.180.0-44x23"), 87),
    ("both", frame!("both-0.180.0-39x23"), 87),
    // The main thread has the focus: its own number, never the side chat's 20%.
    ("beside-side", frame!("side-main-0.180.0-120x40"), 87),
    ("before-side", frame!("side-main-0.180.0-39x23"), 87),
    ("quote", frame!("quote-0.180.0-80x23"), 88),
];

/// The box without rules, and the releases before 0.180.0.
const UNRULED: &[(&str, &str, u64)] = &[
    ("shaded", frame!("shaded-0.180.0-80x23"), 87),
    ("shaded-44", frame!("shaded-0.180.0-44x23"), 87),
    ("shaded-39", frame!("shaded-0.180.0-39x23"), 87),
    ("shaded-busy", frame!("shaded-busy-0.180.0-80x23"), 87),
    ("r155", older!("idle-0.155.1-200x40"), 7),
    ("r156", older!("idle-0.156.1-200x40"), 8),
    ("r159", older!("idle-hint-0.159.2"), 10),
    ("r172-44", older!("idle-hint-wrap-0.172-44w"), 34),
    ("r172-80", older!("idle-hint-wrap-0.172-80w"), 24),
    (
        "r172-waits",
        older!("waiting-terminal-hint-wrap-0.172-80w"),
        17,
    ),
    ("r172-tip", older!("working-tip-hint-wrap-0.172-80w"), 37),
];

/// The measured frames without a whole item of the main thread under its box.
const SILENT: &[(&str, &str)] = &[
    // The side chat has the focus and hides the main thread. The hint in its box,
    // `Side from main thread` and `Agent` can all be gone. The tabs on top stay.
    ("side", SIDE_FOCUS),
    ("side-39", frame!("side-focus-0.180.0-39x23")),
    ("side-draft", frame!("side-draft-0.180.0-80x23")),
    ("side-draft-52", frame!("side-draft-0.180.0-52x23")),
    ("side-draft-39", frame!("side-draft-0.180.0-39x23")),
    ("side-draft-24", frame!("side-draft-0.180.0-24x23")),
    ("side-busy-24", frame!("side-busy-0.180.0-24x23")),
    ("side-cut", SIDE_CUT),
    // A dialog or a card in place of the box, the first one under a quoted box.
    ("quote-approval", frame!("quote-approval-0.180.0-80x30")),
    ("approval", APPROVAL),
    ("status", frame!("status-0.180.0-80x30")),
    ("statusline", frame!("statusline-0.180.0-80x23")),
    ("model", frame!("model-0.180.0-80x23")),
    // No item: the default line, and token counts.
    ("default-line", DEFAULT_LINE),
    ("tokens", frame!("tokens-0.180.0-80x23")),
    // Cut inside the item: `Context 87% use…`, `Context 87%…`, `Contex…`.
    ("cut-32", frame!("cut-0.180.0-32x23")),
    ("cut-31", CUT),
    ("cut-28", frame!("cut-0.180.0-28x23")),
];

/// Measured frames that show the main thread's own number in a place that may stay
/// unproven: beside a focused side chat, in Shell mode, under a draft without
/// rules, in a line whose first row is not a model, its effort and more, and as
/// `13% context left` on the hint row of a client without a status line.
const UNPROVEN: &[(&str, &str, u64)] = &[
    ("split", frame!("side-focus-0.180.0-120x40"), 87),
    ("shell", frame!("shell-0.180.0-80x23"), 87),
    ("shaded-draft", frame!("shaded-draft-0.180.0-80x23"), 87),
    ("item-first", frame!("item-first-0.180.0-80x23"), 87),
    ("item-alone", frame!("item-alone-0.180.0-80x23"), 87),
    ("no-effort", frame!("no-effort-0.180.0-80x23"), 87),
    ("start", frame!("start-0.180.0-80x23"), 0),
    ("last-21", frame!("last-0.180.0-21x30"), 87),
    ("empty-line", frame!("empty-line-0.180.0-80x23"), 87),
    ("empty-line-30", frame!("empty-line-0.180.0-30x23"), 87),
];

// ---------------------------------------------------------------------------
// what a listing says
// ---------------------------------------------------------------------------

/// What a listing says of one seat's context, as (table row, JSON member).
type Context = (Option<String>, Option<String>);

/// What both renderings say at `used` percent, or without a number.
fn says(used: Option<u64>) -> Context {
    let cell = used
        .filter(|used| *used >= ROW_FROM)
        .map(|used| format!("Context {used}% used"));
    (cell, used.map(|used| used.to_string()))
}

/// What the table row and the JSON entry of the seat `name` say. Every cell of
/// the row with a percentage or the word counts, so no other spelling of the
/// number passes as silence.
#[track_caller]
fn heard(table: &str, entry: &Value, name: &str) -> Context {
    let row = table
        .lines()
        .find(|row| row.split_whitespace().next() == Some(name))
        .unwrap_or_else(|| panic!("no row of {name}:\n{table}"));
    let cells: Vec<&str> = row
        .split(" · ")
        .map(str::trim)
        .filter(|cell| cell.contains('%') || cell.to_lowercase().contains("context"))
        .collect();
    let cell = (!cells.is_empty()).then(|| cells.join(" and "));
    // A member that is there must be the bare number: `null` is not silence.
    (cell, entry.get(MEMBER).map(Value::render))
}

/// What the listing of `board` says of each seat, and whether that is right. A
/// silent seat must still be proven by the roster, so silence is the evidence's
/// and not a lost join's.
#[track_caller]
fn check(board: &Board, seats: &[Seat], right: impl Fn(usize, &Context) -> bool) {
    let listing = board.list();
    let mut wrong = String::new();
    for (at, seat) in seats.iter().enumerate() {
        let entry = agent(&listing.session, &seat.name);
        let got = heard(&listing.table, entry, &seat.name);
        let client = entry.get_str("client");
        if !right(at, &got) || matches!(client, None | Some("unknown")) {
            let _ = writeln!(
                wrong,
                "{}: (row, json) {got:?}, client {client:?}",
                seat.name
            );
        }
    }
    assert!(wrong.is_empty(), "\n{wrong}\n{}", listing.table);
}

/// One named frame and the number it proves.
type Case = (String, String, Option<u64>);

/// Give each case a seat of its own and let one watchdog cycle read them all.
#[track_caller]
fn assert_cases(tag: &str, cases: &[Case]) {
    let mut board = Board::new(tag);
    let mut seats = Vec::new();
    for (name, frame, _) in cases {
        seats.push(board.seat(name, "codex", frame));
    }
    let _steps = board.watch(&format!("{tag}-steps"));
    check(&board, &seats, |at, got| *got == says(cases[at].2));
}

/// One seat after a cycle, which must name exactly `used`.
#[track_caller]
fn assert_used(board: &Board, seat: &Seat, used: Option<u64>) {
    let listing = board.list();
    let entry = agent(&listing.session, &seat.name);
    let got = heard(&listing.table, entry, &seat.name);
    assert_eq!(got, says(used), "{}:\n{}", seat.name, listing.table);
}

fn case(name: &str, frame: &str, used: Option<u64>) -> Case {
    (name.to_owned(), frame.to_owned(), used)
}

/// The idle frame whose status line says `text` in place of the item.
fn saying(text: &str) -> String {
    edit_once(IDLE, ITEM, text)
}

/// The last five rows of the small idle frame, its whole box, at 99%.
fn older_box() -> String {
    let rows: Vec<&str> = SMALL.lines().collect();
    let whole = rows[rows.len() - 5..].join("\n");
    assert!(whole.starts_with('─'), "SETUP: the upper rule: {whole}");
    edit_once(&whole, ITEM, "Context 99% used")
}

// ---------------------------------------------------------------------------
// the reading
// ---------------------------------------------------------------------------

#[test]
fn codexcontext_each_measured_status_line_names_its_use() {
    let mut cases: Vec<Case> = MEASURED
        .iter()
        .map(|(name, frame, used)| case(name, frame, Some(*used)))
        .collect();
    // The item ends the line, and another row than the usual hint follows it.
    for (name, frame) in [
        ("last-queue", frame!("busy-draft-0.180.0-80x23")),
        ("last-close", frame!("shortcuts-0.180.0-80x23")),
    ] {
        cases.push(case(name, &edit_once(frame, REST, ""), Some(87)));
    }
    assert_cases("cxm", &cases);
}

#[test]
fn codexcontext_older_releases_and_a_box_without_rules_name_it_too() {
    let cases: Vec<Case> = UNRULED
        .iter()
        .map(|(name, frame, used)| case(name, frame, Some(*used)))
        .collect();
    assert_cases("cxo", &cases);
}

#[test]
fn codexcontext_the_json_names_every_use_and_the_row_only_from_80_percent() {
    let mut cases = Vec::new();
    for used in [0, 1, 42, 79, 80, 81, 99, 100] {
        let item = format!("Context {used}% used");
        cases.push(case(&format!("used-{used}"), &saying(&item), Some(used)));
    }
    // The other form of the same item, on both sides of the same limit.
    for left in [0, 1, 20, 21, 100] {
        let item = format!("Context {left}% left");
        cases.push(case(
            &format!("left-{left}"),
            &saying(&item),
            Some(100 - left),
        ));
    }
    assert_cases("cxl", &cases);
}

#[test]
fn codexcontext_a_side_chat_a_dialog_a_cut_or_a_missing_item_says_nothing() {
    let mut cases: Vec<Case> = SILENT
        .iter()
        .map(|(name, frame)| case(name, frame, None))
        .collect();
    // The other places where the end of a pane can cut the item.
    for (name, rest) in [
        ("cut-digit", "Context 8…"),
        ("cut-share", "Context 87…"),
        ("cut-word", "Context…"),
    ] {
        cases.push(case(name, &edit_once(CUT, "Context 87%…", rest), None));
    }
    // The same cycle reads a whole item, so the silence above is a verdict.
    cases.push(case("whole", SMALL, Some(87)));
    assert_cases("cxs", &cases);
}

#[test]
fn codexcontext_malformed_or_contradicting_items_say_nothing() {
    let broken = [
        "Context 101% used",
        "Context 343% used",
        "Context 18446744073709551703% used",
        "Context 101% left",
        "Context 087% used",
        "Context 00% used",
        "Context -87% used",
        "Context +87% used",
        "Context 87.5% used",
        "Context 87 % used",
        "Context % used",
        "Context \u{668}\u{667}% used",
        "Context 87% Used",
        "context 87% used",
        "Context  87% used",
        "Context 87% used.",
        "Context 87% used soon",
        "Old Context 87% used",
        "Context 87%",
        "Context used 87%",
        "87% used",
        // A title or a folder can hold the words too: two values prove nothing.
        "Context 99% used · Context 87% used",
        "Context 87% used · Context 99% used",
        "Context 87% used · Context 14% left",
        "Context 13% left · Context 99% used",
    ];
    let mut cases: Vec<Case> = broken
        .iter()
        .enumerate()
        .map(|(at, text)| case(&format!("broken-{at}"), &saying(text), None))
        .collect();
    let folder = " · ~/Context 87% used · ";
    let folder = edit_once(&saying("main"), " · ~/work · ", folder);
    cases.push(case("folder", &folder, None));
    // Measured: the conversation has the title `Context 99% used`.
    cases.push(case("title", frame!("title-0.180.0-120x40"), None));
    cases.push(case("whole", IDLE, Some(87)));
    assert_cases("cxw", &cases);
}

#[test]
fn codexcontext_another_number_on_the_screen_is_never_the_seats() {
    let mut board = Board::new("cxq");
    let quote = frame!("quote-0.180.0-80x23");
    let old = older_box();
    let mut cases = vec![
        // The transcript quotes a box at 99%, and the seat's own line has no item.
        case(
            "quote-alone",
            &edit_once(quote, " · Context 88% used", ""),
            None,
        ),
        // The box of an earlier client, at the left edge of the screen.
        case("older-box", &format!("{old}\n\n{SMALL}"), Some(87)),
        case("older-alone", &format!("{old}\n\n{DEFAULT_LINE}"), None),
        case("older-dialog", &format!("{old}\n\n{APPROVAL}"), None),
    ];
    // The box holds a draft that says the item, over a line with one and without.
    let draft = edit_once(DRAFT, "› half a thought", "› Context 99% used");
    cases.push(case("drafted", &draft, Some(87)));
    let draft = edit_once(&draft, &format!(" · {ITEM}"), "");
    cases.push(case("drafted-alone", &draft, None));
    let mut seats = Vec::new();
    for (name, frame, _) in &cases {
        seats.push(board.seat(name, "codex", frame));
    }
    let mut unproven = Vec::new();
    for (name, frame, _) in UNPROVEN {
        unproven.push(board.seat(name, "codex", frame));
    }
    let _steps = board.watch("cxq-steps");

    check(&board, &seats, |at, got| *got == says(cases[at].2));
    // Silence is allowed here, another number never.
    check(&board, &unproven, |at, got| {
        *got == says(None) || *got == says(Some(UNPROVEN[at].2))
    });
}

// ---------------------------------------------------------------------------
// the cycle
// ---------------------------------------------------------------------------

#[test]
fn codexcontext_each_cycle_replaces_or_clears_the_number_while_the_model_is_held() {
    let mut board = Board::new("cxh");
    let seat = board.seat("scout", "codex", SMALL);
    let mut steps = board.watch("cxh-steps");
    let held = |board: &Board| {
        assert_eq!(
            live(agent(&board.list().session, "scout")),
            triple("codex", "gpt-6.2-sol", "high"),
            "SETUP: the seat's identity stands"
        );
    };
    held(&board);
    assert_used(&board, &seat, Some(87));

    for (frame, used) in [
        (APPROVAL, None),
        (frame!("compacting-0.180.0-80x23"), Some(87)),
        (frame!("compacted-0.180.0-80x23"), Some(2)),
        (SIDE_FOCUS, None),
        (frame!("left-0.180.0-80x23"), Some(87)),
        (DEFAULT_LINE, None),
        (frame!("full-0.180.0-39x23"), Some(100)),
    ] {
        board.show(&seat, frame);
        steps.step();
        held(&board);
        assert_used(&board, &seat, used);
    }

    // An older box scrolled off, still among the rows a cycle reads: neither the
    // current box without an item nor a dialog takes its number. The tabs of a side
    // chat are then not the first row of the read, and its number stays silent.
    for frame in [DEFAULT_LINE, APPROVAL, SIDE_CUT] {
        board.show(&seat, SMALL);
        board.draw(&seat, frame);
        let rows = board
            .rig
            .tmux(&["capture-pane", "-p", "-S", "-40", "-t", &seat.pane])
            .1;
        assert!(rows.contains(ITEM), "SETUP: the old box is history: {rows}");
        steps.step();
        assert_used(&board, &seat, None);
    }
}

#[test]
fn codexcontext_changes_only_the_display_and_reads_no_pane_twice() {
    let mut board = Board::new("cxd");
    let seat = board.seat("scout", "codex", IDLE);
    let clear = edit_once(IDLE, &format!(" · {ITEM}"), "");
    let twin = board.seat("twin", "codex", &clear);
    let mut steps = board.watch("cxd-steps");

    let earlier = board.captures().len();
    steps.step();
    let cycle = board.captures().split_off(earlier);
    let reads = |seat: &Seat| -> Vec<String> {
        let own = cycle
            .iter()
            .filter(|call| call.split(' ').any(|word| word == seat.pane));
        own.map(|call| call.replace(&seat.pane, "PANE")).collect()
    };
    assert_eq!(reads(&seat).len(), 1, "one read a cycle: {cycle:#?}");
    assert_eq!(reads(&seat), reads(&twin), "the same read as its twin");

    let earlier = board.captures().len();
    let listing = board.list();
    assert_eq!(board.captures().len(), earlier, "ae list reads no pane");

    // Two seats that differ in the item alone agree on everything else.
    let rest = |seat: &Seat| -> Vec<(String, String)> {
        let entry = agent(&listing.session, &seat.name);
        let members = keys(entry).into_iter();
        members
            .filter(|key| !["ref", "name", "slot", "pane", MEMBER].contains(key))
            .map(|key| {
                let value = entry.get(key).map(Value::render);
                (key.to_owned(), value.unwrap_or_default())
            })
            .collect()
    };
    assert_eq!(rest(&seat), rest(&twin), "every other member");
    for option in ["@ae_pane_state", "@ae_pane_accent"] {
        let drawn = |seat: &Seat| {
            board
                .rig
                .tmux(&["show-options", "-pqv", "-t", &seat.pane, option])
        };
        assert_eq!(drawn(&seat), drawn(&twin), "{option}");
    }
    // `background_task` is the documented last member, with and without it.
    for seat in [&seat, &twin] {
        let members = keys(agent(&listing.session, &seat.name));
        assert_eq!(members.last(), Some(&"background_task"), "{members:?}");
        assert!(!seat.dir.join("typed").exists(), "nothing is typed");
    }
    assert_used(&board, &seat, Some(87));
    assert_used(&board, &twin, None);

    // The app and the picker read the same seats beside the number.
    let fact = board.raw();
    let now = Timestamp::now().epoch();
    let picked = ae::tmux::parse_picker_agents(&fact, now).unwrap_or_default();
    let picked: Vec<&str> = picked.iter().map(|agent| agent.name.as_str()).collect();
    assert_eq!(picked, ["lead", "scout", "twin"], "{fact}");
}

// ---------------------------------------------------------------------------
// the roster fact
// ---------------------------------------------------------------------------

#[test]
fn codexcontext_a_roster_without_an_item_keeps_its_exact_bytes() {
    let mut board = Board::new("cxb");
    let seat = board.seat("scout", "codex", DEFAULT_LINE);
    let mut steps = board.watch("cxb-steps");
    let plain = format!(
        "v3;EPOCH;{INTERVAL};lead:fake-opencode:dead:{}:opencode::::;\
         scout:fake-codex:idle:{}:codex:gpt-6.2-sol:high::",
        board.rig.main_pane, seat.pane
    );
    assert_eq!(board.timeless(), plain);

    board.show(&seat, SMALL);
    steps.step();
    assert_used(&board, &seat, Some(87));

    board.show(&seat, DEFAULT_LINE);
    steps.step();
    assert_eq!(board.timeless(), plain, "the bytes come back");
}

#[test]
fn codexcontext_a_full_roster_drops_the_number_and_nothing_else() {
    let mut board = Board::new("cxf");
    let seat = board.seat("scout", "codex", DEFAULT_LINE);
    let mut steps = board.watch("cxf-steps");
    let record = board.rig.dir.join("meta");
    let meta = board.rig.meta();
    let bare = board.raw().len();

    // Not one byte is free: the roster is what it is without a number.
    put(&record, &filled(&meta, ROSTER_BYTES - bare));
    steps.step();
    let without = board.timeless();
    assert_eq!(board.raw().len(), ROSTER_BYTES, "SETUP: {without}");
    board.show(&seat, SMALL);
    steps.step();
    assert_eq!(board.timeless(), without, "a full roster");
    assert_used(&board, &seat, None);

    // With room again the number shows, and it costs no other cell.
    put(&record, &meta);
    steps.step();
    assert_eq!(
        live(agent(&board.list().session, &seat.name)),
        triple("codex", "gpt-6.2-sol", "high")
    );
    assert_used(&board, &seat, Some(87));
}

/// One listing of a published roster fact, without a pane or a process.
struct Join<'a> {
    meta: &'a str,
    panes: Vec<WatchPane>,
    alive: Option<bool>,
    status: Status,
    now: i64,
}

impl<'a> Join<'a> {
    /// A running session at `now` whose seats are alive.
    fn new(meta: &'a str, panes: Vec<WatchPane>, now: i64) -> Self {
        Self {
            meta,
            panes,
            alive: Some(true),
            status: Status::Running,
            now,
        }
    }

    /// The table and the JSON entry of the seat `name` from `fact`.
    fn listed(&self, fact: &str, name: &str) -> (String, Value) {
        let roster = roster(self.meta);
        let alive = vec![self.alive; roster.len()];
        let mut entry = session(self.status, &roster, &alive);
        let now = Timestamp::from_epoch(self.now);
        ae::session::enrich_list_json(&mut entry, &roster, Some(fact), Some(&self.panes), now);
        let table = ae::listing::table_at(&[&entry], now);
        (table, agent(&entry.to_json(), name).clone())
    }

    #[track_caller]
    fn says(&self, fact: &str, name: &str) -> Context {
        let (table, entry) = self.listed(fact, name);
        heard(&table, &entry, name)
    }
}

/// The one listed pane of `seat`.
fn own(seat: &Seat) -> Vec<WatchPane> {
    vec![pane(&seat.pane, &seat.slot, &seat.name)]
}

#[test]
fn codexcontext_a_stale_unjoined_or_stopped_seat_is_silent() {
    let mut board = Board::new("cxu");
    let seat = board.seat("scout", "codex", SMALL);
    let _steps = board.watch("cxu-steps");
    let (fact, meta) = (board.raw(), board.rig.meta());
    let epoch: i64 = epoch_of(&fact).parse().unwrap_or_default();

    // The control: the roster as published, up to two of its intervals old.
    for age in [0, 120] {
        let whole = Join::new(&meta, own(&seat), epoch + age);
        assert_eq!(whole.says(&fact, "scout"), says(Some(87)), "{fact}");
    }

    let profile = format!("profile.{}=fake-codex\n", seat.slot);
    let moved = edit_once(&meta, &profile, &profile.replace("codex", "claude"));
    let away = || pane("%99", &seat.slot, "scout");
    let mut double = own(&seat);
    double.push(away());
    let fresh = |panes| Join::new(&meta, panes, epoch);
    for (why, join) in [
        ("a stale roster", Join::new(&meta, own(&seat), epoch + 121)),
        ("another profile", Join::new(&moved, own(&seat), epoch)),
        ("two panes", fresh(double)),
        ("another pane", fresh(vec![away()])),
    ] {
        assert_eq!(join.says(&fact, "scout"), says(None), "{why}");
    }
    for alive in [Some(false), None] {
        let mut left = fresh(own(&seat));
        left.alive = alive;
        assert_eq!(left.says(&fact, "scout"), says(None), "alive {alive:?}");
    }
    for status in [Status::Stopped, Status::Unknown] {
        let mut ended = fresh(own(&seat));
        ended.status = status;
        assert_eq!(ended.says(&fact, "scout"), says(None), "{status:?}");
    }
}

#[test]
fn codexcontext_a_use_never_reads_as_the_counter_of_another_tool() {
    let mut board = Board::new("cxt");
    let seat = board.seat("scout", "codex", SMALL);
    let peer = board.seat("peer", "claude", ABOVE);
    let _steps = board.watch("cxt-steps");
    let (fact, meta) = (board.raw(), board.rig.meta());
    let now = Timestamp::now().epoch();

    // Each seat shows its own words, and only those.
    let whole = Join::new(&meta, own(&seat), now);
    let (table, entry) = whole.listed(&fact, "scout");
    assert_eq!(shown(&table, &entry, "scout"), both(None), "{table}");
    assert_eq!(heard(&table, &entry, "scout"), says(Some(87)), "{table}");
    let (table, entry) = Join::new(&meta, own(&peer), now).listed(&fact, "peer");
    assert_eq!(shown(&table, &entry, "peer"), both(Some(NINE)), "{table}");
    assert_eq!(entry.get(MEMBER), None, "{table}");

    // The record of a seat changed after the cycle: 87% of Codex is no counter of
    // Claude Code, 9% of Claude Code is no use of Codex, and a third tool has none.
    for (seat, was) in [(&seat, "codex"), (&peer, "claude")] {
        let binary = |tool: &str| format!("agent_bin.{}={tool}\n", seat.slot);
        for tool in ["claude", "codex", "opencode"] {
            if tool == was {
                continue;
            }
            let moved = edit_once(&meta, &binary(was), &binary(tool));
            let join = Join::new(&moved, own(seat), now);
            let (table, entry) = join.listed(&fact, &seat.name);
            let got = (
                heard(&table, &entry, &seat.name),
                shown(&table, &entry, &seat.name),
            );
            assert_eq!(got, (says(None), both(None)), "{was} to {tool}: {table}");
        }
    }
}

#[test]
fn codexcontext_a_damaged_roster_shows_a_use_or_nothing() {
    let mut board = Board::new("cxr");
    let seat = board.seat("scout", "codex", SMALL);
    let _steps = board.watch("cxr-steps");
    let (fact, meta) = (board.raw(), board.rig.meta());
    let join = Join::new(&meta, own(&seat), Timestamp::now().epoch());
    assert_eq!(join.says(&fact, "scout"), says(Some(87)), "{fact}");

    for (at, old) in fact.char_indices() {
        let (head, tail) = fact.split_at(at);
        let rest = &tail[old.len_utf8()..];
        let mut damaged = vec![
            head.to_owned(),
            format!("{head}{rest}"),
            format!("{head}{old}{tail}"),
        ];
        for new in "0189u:;% -.|#\u{1b}\u{fc}".chars() {
            damaged.push(format!("{head}{new}{rest}"));
        }
        for fact in &damaged {
            let got = join.says(fact, "scout");
            let used: Option<u64> = got.1.as_deref().and_then(|used| used.parse().ok());
            assert!(used.is_none_or(|used| used <= 100), "from {fact:?}");
            assert_eq!(got, says(used), "the renderings agree on {fact:?}");
        }
    }
}
