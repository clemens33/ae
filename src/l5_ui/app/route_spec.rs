//! Where a plain line goes in the app. The oracle is the routing ruling of 30 December 2026:
//! the only seat with a card, then the open ask, then the seat that answered last for ten
//! minutes, then the older rules. Every check reads the address row and the send, at the times
//! of the fixture. RED and CONTROL name the expected result on `a620a86d2`.

use std::fmt::Write as _;
use std::path::Path;

use super::super::App;
use super::super::flight::Queued;
use super::super::loader::{Answer, ViewRead};
use crate::attention::Reason;
use crate::board::{Observation, Role, Row};
use crate::console::lane::{Body, Kind, Lane, Seat, fold};
use crate::console::needs::SeatRef;
use crate::console::target::RoleRoute;
use crate::digest::{AgentEntry, SessionEntry, Status};
use crate::events::Event;
use crate::harness_state::HarnessState;
use crate::listing::World;
use crate::time::Timestamp;

const ID: &str = "0199c0de-1234-4890-abcd-ef0123456789";
/// The second that every time of a fixture counts from.
const START: i64 = 1_790_748_000;
const PAIR: [(&str, &str, &str); 2] = [("lead", "main", "%1"), ("colead", "worker.0", "%2")];

pub(in crate::l5_ui::app) const TO_LEAD: &str = "lead: hi";
pub(in crate::l5_ui::app) const LEAD_BUSY: &str =
    "colead: (routed to you: lead busy)\nhi [sent to colead (lead busy)]";
const LEAD_OUT: &str =
    "colead: (routed to you: lead out of quota)\nhi [sent to colead (lead out of quota)]";
const LEAD_PRESSED: &str =
    "colead: (routed to you: lead quota 86%)\nhi [sent to colead (lead quota 86%)]";
const COLEAD_ANSWERED: &str = "colead: hi [sent to colead (colead answered you last)]";
const COLEAD_OPEN: &str = "colead: hi [sent to colead (your open ask is with colead)]";

/// Ask 1 at second 0, answered at second 10.
pub(in crate::l5_ui::app) const LEAD: &str = "0 me ask 1 lead, 10 lead reply 1 me";
const COLEAD: &str = "0 me ask 1 colead, 10 colead reply 1 me";

/// What the fleet read says of a seat: its frame, and why it cannot take a line.
pub(in crate::l5_ui::app) type How = (HarnessState, Option<Reason>);
pub(in crate::l5_ui::app) const IDLE: How = (HarnessState::Idle, None);
pub(in crate::l5_ui::app) const BUSY: How = (HarnessState::Busy, None);
const LIMIT: How = (HarnessState::Idle, Some(Reason::Limit));
const BLOCKED: How = (HarnessState::Idle, Some(Reason::Blocked));

/// The journal record `<second> <actor> <action> <ref> <target>`: `me` is the chat of the owner,
/// one digit is an ask id, `-` is nobody, and the action `relay` is a relayed ask. Every summary
/// reads as a finished move of the lead, which only a `reseat` record means.
fn record(words: &str) -> Event {
    let words = words.replace(" me", " console:local");
    let words: Vec<_> = words.split_whitespace().collect();
    let [at, actor, action, about, target] = words[..] else {
        panic!("setup: {words:?}");
    };
    let at = Timestamp::from_epoch(START + at.parse::<i64>().unwrap_or(i64::MIN / 2));
    let id = ["", "ae-20260930T060000Z-0000000"][usize::from(about.len() == 1)];
    let kind = action.replace("relay", "ask");
    let mut text = format!(
        r#"{{"ts":"{at}","actor":"{actor}","action":"{kind}","ref":"{id}{about}","target":"{target}","summary":"reseated lead to m1""#
    );
    if action == "relay" {
        let _ = write!(text, r#","relay_origin":"{ID}","relay_mode":"bound""#);
    }
    for (side, proof, who) in [("actor", "caller", actor), ("target", "target", target)] {
        for (_, slot, pane) in PAIR.iter().filter(|(name, ..)| *name == who) {
            let _ = write!(
                text,
                r#","{side}_slot":"{slot}","{side}_session":"api","{proof}_server":"/t","{proof}_pane":"{pane}","{proof}_session_uuid":"{ID}""#
            );
        }
    }
    text.push('}');
    Event::parse_line(&text).unwrap_or_else(|why| panic!("{text}: {why:?}"))
}

fn seats() -> Vec<Seat> {
    let seats = PAIR.map(|(name, slot, _)| Seat {
        slot: slot.to_owned(),
        name: name.to_owned(),
        profile: None,
    });
    seats.to_vec()
}

/// The lane of a journal, its records split by commas, and of the turns `rows`.
pub(in crate::l5_ui::app) fn lane(journal: &str, rows: Vec<Row>) -> Lane {
    let events: Vec<_> = journal.split(',').map(record).collect();
    let typed = Observation {
        rows,
        ..Observation::default()
    };
    fold("api", &seats(), &events, &typed, 0, &|_| Body::OldCore)
}

/// The fleet as read at second `now`, with the lead and the colead in `states`.
pub(in crate::l5_ui::app) fn fleet(app: &mut App, now: i64, states: [How; 2]) {
    let mut entry = SessionEntry::new("api", Status::Running);
    let agents = PAIR.iter().zip(states);
    let agents = agents.map(|((name, slot, _), (observed, reason))| AgentEntry {
        name: (*name).to_owned(),
        slot: Some((*slot).to_owned()),
        alive: Some(true),
        observed,
        reason,
        ..AgentEntry::default()
    });
    entry.agents = agents.collect();
    app.world = World::new(Timestamp::from_epoch(START + now), vec![entry]);
}

/// Read number `seq` of the session lands: its lane, with the pair as its roster.
pub(in crate::l5_ui::app) fn land(app: &mut App, seq: u64, lane: Lane) {
    let roster = seats().into_iter();
    let roster = roster.map(|Seat { slot, name, .. }| SeatRef { slot, name });
    app.answer(Answer::View(ViewRead {
        name: "api".to_owned(),
        id: ID.to_owned(),
        seq,
        lane,
        needs: None,
        roster: Some(roster.collect()),
        steer: None,
    }));
}

fn app(lane: Lane, now: i64, states: [How; 2]) -> App {
    let mut app = App::new(None, None, None, None);
    app.fleeted = true;
    app.ids.insert("api".to_owned(), ID.to_owned());
    app.pair = PAIR.map(|(name, ..)| name.to_owned()).to_vec();
    fleet(&mut app, now, states);
    land(&mut app, 1, lane);
    app
}

/// Seat, body and note of the plain line `hi`; the address row names the same seat.
pub(in crate::l5_ui::app) fn sent(app: &App) -> String {
    let (seat, body, note) = app.routed("api", b"hi", "nobody".to_owned(), "hi".to_owned());
    let address = app.destination("api");
    assert_eq!(address, Some((seat.clone(), false)), "the address row");
    let note = note.map(|note| format!(" [{note}]")).unwrap_or_default();
    format!("{seat}: {body}{note}")
}

fn goes(journal: &str, now: i64, states: [How; 2]) -> String {
    sent(&app(lane(journal, Vec::new()), now, states))
}

/// RED: the open ask wins. Kills: the open ask first, and a card that counts for an idle seat only.
#[test]
fn the_only_seat_with_a_card_comes_before_an_open_ask() {
    for state in [IDLE, BUSY] {
        let lead = "0 me ask 1 colead, 1 lead state waiting-user -";
        assert_eq!(goes(lead, 5, [state, IDLE]), TO_LEAD);
        let colead = "0 me ask 1 lead, 1 colead state waiting-user -";
        assert_eq!(goes(colead, 5, [IDLE, state]), "colead: hi");
    }
}

/// CONTROL. All cards of the pair count, also of a seat that is out. Only then the seat of an only
/// card must be able to take the line, else the open ask decides, then the older rules. Kills: a
/// count of usable cards, an order of cards, a last answer that decides beside a card.
#[test]
fn an_unusable_card_and_two_cards_leave_the_older_rules() {
    let open = "0 me ask 1 colead, 5 lead state waiting-user -";
    assert_eq!(goes(open, 10, [LIMIT, IDLE]), COLEAD_OPEN);
    let replied = format!("{COLEAD}, 15 lead state waiting-user -");
    assert_eq!(goes(&replied, 20, [LIMIT, IDLE]), LEAD_OUT);
    for [one, two] in [["lead", "colead"], ["colead", "lead"]] {
        let cards = format!("15 {one} state waiting-user -, 15 {two} state waiting-user -");
        assert_eq!(goes(&cards, 20, [BUSY, IDLE]), LEAD_BUSY);
        assert_eq!(goes(&cards, 20, [LIMIT, IDLE]), LEAD_OUT);
        let open = format!("0 me ask 1 colead, {cards}");
        assert_eq!(goes(&open, 20, [BUSY, IDLE]), COLEAD_OPEN);
        let fresh = format!("{LEAD}, {cards}");
        assert_eq!(goes(&fresh, 20, [BUSY, IDLE]), LEAD_BUSY);
    }
}

/// RED: a busy lead loses the line, an idle lead takes it from the colead. Kills: a shorter limit,
/// a rule for the lead only, the first of two answers, stamps as order, a fleet notice as message.
#[test]
fn the_seat_that_answered_last_keeps_the_line_for_ten_minutes() {
    for now in [10, 610] {
        assert_eq!(goes(LEAD, now, [BUSY, IDLE]), TO_LEAD);
        assert_eq!(goes(COLEAD, now, [IDLE, IDLE]), COLEAD_ANSWERED);
        assert_eq!(goes(COLEAD, now, [IDLE, BUSY]), COLEAD_ANSWERED);
    }
    let twice = format!("{LEAD}, 700 lead reply 1 me");
    assert_eq!(goes(&twice, 1300, [BUSY, IDLE]), TO_LEAD);
    let back = "20 me ask 1 lead, 5 lead reply 1 me";
    assert_eq!(goes(back, 10, [BUSY, IDLE]), TO_LEAD);
    // An open ask with a seat that is out, and one accepted and closed before, end nothing.
    let open = format!("0 me ask 2 colead, {LEAD}");
    assert_eq!(goes(&open, 15, [BUSY, LIMIT]), TO_LEAD);
    let closed = format!("0 me ask 2 colead, 0 colead accept 2 me, 0 me cancel 2 colead, {LEAD}");
    assert_eq!(goes(&closed, 15, [BUSY, LIMIT]), TO_LEAD);
    let mut noted = lane(LEAD, Vec::new());
    let mut notice = noted.items[0].clone();
    let (id, words) = ("f-1".to_owned(), "web created".to_owned());
    (notice.kind, notice.record) = (Kind::Fleet { id, words }, None);
    notice.micros = (START + 11) * 1_000_000;
    noted.items.push(notice);
    let mut app = app(noted, 9, [BUSY, IDLE]);
    for (now, want) in [(9, LEAD_BUSY), (12, TO_LEAD), (611, LEAD_BUSY)] {
        fleet(&mut app, now, [BUSY, IDLE]);
        assert_eq!(sent(&app), want, "the fleet read of second {now}");
    }
}

/// CONTROL. Kills: each kind of row that the rule forgets, and an equal second read as older.
#[test]
fn any_newer_row_ends_the_time_of_the_answer() {
    for at in [10, 15] {
        for newer in [
            "AT me ask 2 colead, AT me delivery-abandoned 2 colead",
            "AT me ask 2 colead, AT me cancel 2 colead",
            "AT me ask 2 lead, AT me cancel 2 lead",
            "AT lead state waiting-user -, AT lead state working -",
            "AT colead state waiting-user -, AT colead state working -",
            "AT lead chat say -",
            "AT colead chat say -",
            "AT watchdog chat say -",
            "AT telegram:42 send r-1 lead",
            "AT lead reply r-1 telegram:42",
            "AT colead reply 9 me",
        ] {
            let journal = format!("{LEAD}, {newer}").replace("AT", &at.to_string());
            assert_eq!(goes(&journal, 20, [BUSY, IDLE]), LEAD_BUSY, "{journal}");
        }
        for role in [Role::Human, Role::Assistant] {
            let typed = Row {
                ts: (START + at) * 1_000_000,
                actor: "api:colead".to_owned(),
                role,
                body: "typed in the pane".to_owned(),
                source: crate::tool::ToolKind::Claude,
                file: "f".to_owned(),
                offset: 0,
                generation: 0,
            };
            let app = app(lane(LEAD, vec![typed]), 20, [BUSY, IDLE]);
            assert_eq!(sent(&app), LEAD_BUSY, "{role:?}");
        }
        let prompt = format!("{LEAD}, {at} watchdog human-prompt r-1 colead");
        let queued = "lead: hi [queued for lead (lead busy, colead blocked)]";
        assert_eq!(goes(&prompt, 20, [BUSY, BLOCKED]), queued);
        // Without the acceptance the lead keeps this line: the test above.
        let taken = format!("0 me ask 2 colead, {LEAD}, {at} colead accept 2 me");
        let last = lane(&taken, Vec::new()).items.pop().map(|item| item.kind);
        assert!(matches!(last, Some(Kind::Accepted { .. })), "{last:?}");
        let queued = "lead: hi [queued for lead (lead busy, colead out of quota)]";
        assert_eq!(goes(&taken, 20, [BUSY, LIMIT]), queued);
    }
}

/// CONTROL. Kills: an answer to an older, closed, moved or relayed ask, an order by stamps, and
/// an open ask that a newer answer of the other seat hides.
#[test]
fn only_the_answer_to_the_newest_direct_ask_decides() {
    for journal in [
        "0 me ask 1 lead, 1 me ask 2 colead, 2 me cancel 2 colead, 10 lead reply 1 me",
        "0 me ask 2 colead, 1 me ask 1 lead, 10 lead reply 1 me, 12 colead reply 2 me",
        "0 me ask 1 lead, 1 me cancel 1 lead, 10 lead reply 1 me",
        "0 me ask 1 lead, 1 human reseat r-1 lead, 10 lead reply 1 me",
        "0 me relay 1 lead, 10 lead reply 1 me",
        "8 me ask 1 lead, 9 lead reply 1 me, 1 me ask 2 colead, 2 me cancel 2 colead",
    ] {
        assert_eq!(goes(journal, 15, [BUSY, IDLE]), LEAD_BUSY, "{journal}");
    }
    let open = format!("0 me ask 2 colead, {LEAD}");
    assert_eq!(goes(&open, 15, [BUSY, IDLE]), COLEAD_OPEN);
    assert_eq!(goes(&open, 5000, [BUSY, IDLE]), COLEAD_OPEN);
}

/// CONTROL. Kills: a longer limit, no limit, an answer newer than the fleet read, and a line to a
/// seat that cannot take it, that left, or whose place is not proved.
#[test]
fn an_old_answer_or_a_seat_that_is_not_there_decides_nothing() {
    for now in [9, 611] {
        assert_eq!(goes(LEAD, now, [BUSY, IDLE]), LEAD_BUSY);
        assert_eq!(goes(COLEAD, now, [IDLE, IDLE]), TO_LEAD);
    }
    assert_eq!(goes(COLEAD, 15, [IDLE, LIMIT]), TO_LEAD);
    assert_eq!(goes(LEAD, 15, [LIMIT, IDLE]), LEAD_OUT);
    let changes: [fn(&mut App); 4] = [
        |app| app.world.sessions[0].agents[1].slot = Some("spawned.3".to_owned()),
        |app| app.world.sessions[0].agents.truncate(1),
        |app| app.shown.get_mut("api").expect("a lane").roster = None,
        |app| app.pair[1] = "scout".to_owned(),
    ];
    for (at, change) in changes.iter().enumerate() {
        let mut app = app(lane(COLEAD, Vec::new()), 15, [IDLE, IDLE]);
        change(&mut app);
        assert_eq!(sent(&app), TO_LEAD, "change {at}");
    }
}

/// The next line after `journal` with the used quota of both seats in percent, 0 for unknown.
fn pressed(journal: &str, states: [How; 2], used: [u8; 2]) -> String {
    let mut app = app(lane(journal, Vec::new()), 15, states);
    let used = used.map(|percent| (percent > 0).then(|| f64::from(percent)));
    let read = ["lead", "colead"].map(str::to_owned).into_iter().zip(used);
    let read = (ID.to_owned(), read.collect());
    app.pressures.insert("api".to_owned(), read);
    sent(&app)
}

/// CONTROL. Kills: a last answer that beats the quota, and words other than the older ones.
#[test]
fn a_pressed_seat_gives_the_line_up_as_before() {
    assert_eq!(pressed(LEAD, [IDLE, IDLE], [86, 40]), LEAD_PRESSED);
    assert_eq!(pressed(LEAD, [BUSY, IDLE], [86, 40]), LEAD_BUSY);
    assert_eq!(pressed(COLEAD, [IDLE, IDLE], [40, 86]), TO_LEAD);
    assert_eq!(pressed(COLEAD, [IDLE, BUSY], [40, 86]), TO_LEAD);
}

/// RED. Kills: a second set of limits, and an unknown quota that counts as pressed or as free.
#[test]
fn a_seat_that_is_not_pressed_keeps_the_line() {
    for used in [[79, 40], [86, 67], [86, 0], [0, 40]] {
        assert_eq!(pressed(LEAD, [BUSY, IDLE], used), TO_LEAD, "{used:?}");
    }
    assert_eq!(pressed(COLEAD, [BUSY, IDLE], [40, 86]), COLEAD_ANSWERED);
}

/// The next line after `journal` with the lead in `state`, behind the waiting lines
/// `<session it was typed in> <its session> <seat>`. A redirect always goes to the main seat.
fn behind(journal: &str, state: How, lines: &str) -> String {
    let mut app = app(lane(journal, Vec::new()), 15, [state, IDLE]);
    let uuid = |name: &str| match name {
        "web" => ID.replace("1234", "1235"),
        "desk" => ID.replace("1234", "1236"),
        _ => ID.to_owned(),
    };
    for text in lines.split(", ") {
        let words: Vec<_> = text.split(' ').map(str::to_owned).collect();
        let proof = (uuid(&words[1]), crate::inventory::ServerId::Ambient);
        let away = RoleRoute::bind(Path::new("r"), &words[1], Path::new("d"), proof, seats());
        let main = away.as_ref().map(RoleRoute::seat);
        let own = words[0] == words[1];
        assert!(own || main == Some(words[2].as_str()), "setup: {text}");
        app.queued.push(Queued {
            key: (words[0].clone(), uuid(&words[0])),
            entry: 1,
            raw: b"hi".to_vec(),
            seat: words[2].clone(),
            body: "hi".to_owned(),
            about: words[0].clone(),
            note: None,
            redirect: away.filter(|_| !own),
            provenance: crate::console::queue::Provenance::default(),
        });
    }
    sent(&app)
}

/// RED. Kills: any waiting line as an end, the oldest line, and a line to another session.
#[test]
fn the_newest_waiting_line_to_the_answering_seat_keeps_the_next_one_there() {
    assert_eq!(behind(LEAD, BUSY, "api api lead"), TO_LEAD);
    assert_eq!(behind(LEAD, BUSY, "api api colead, api api lead"), TO_LEAD);
    assert_eq!(behind(LEAD, BUSY, "api api lead, web web colead"), TO_LEAD);
    assert_eq!(behind(LEAD, BUSY, "api api colead, web api lead"), TO_LEAD);
    let away = behind(COLEAD, IDLE, "api api colead, api desk lead");
    assert_eq!(away, COLEAD_ANSWERED);
}

/// CONTROL. Kills: a waiting line that nobody reads, and one that is read by its origin only.
#[test]
fn the_newest_waiting_line_to_the_other_seat_ends_the_time_of_the_answer() {
    for lines in [
        "api api colead",
        "api api lead, api api colead",
        "api api colead, web web lead",
    ] {
        assert_eq!(behind(LEAD, BUSY, lines), LEAD_BUSY, "{lines}");
    }
    let redirected = behind(COLEAD, IDLE, "api api colead, web api lead");
    assert_eq!(redirected, TO_LEAD);
}
