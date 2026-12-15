use super::{Hold, hold, steered, steers};
use crate::events::SessionKey;
use crate::relay::{ATTEMPT, RESULT};
use crate::requests::{Status, states_in};
use std::collections::BTreeSet;
use std::fmt::Write as _;

const S: &str = "fixture";
const SID: &str = "33333333-3333-4333-8333-333333333333";
const FILL: &str = r#"{"ts":"2026-09-02T00:00:00Z","actor":"human","action":"memo"}"#;
const ME: &str = r#","actor_slot":"main","actor_session":"fixture","actor_session_id":"33333333-3333-4333-8333-333333333333","caller_server":"/s","caller_pane":"%1","caller_session_uuid":"u""#;

fn record(actor: &str, action: &str, target: &str, id: &str, extra: &str) -> String {
    format!(
        r#"{{"ts":"2026-09-01T10:00:00Z","actor":"{actor}","action":"{action}","target":"{target}","ref":"{id}"{extra}}}"#
    )
}

fn ask(id: &str) -> String {
    record("lead", "ask", "worker", id, "")
}

fn answer(id: &str) -> String {
    record("worker", "reply", "lead", id, "")
}

fn withdraw(id: &str) -> String {
    record("lead", "cancel", "worker", id, "")
}

fn chat_ask(id: &str) -> String {
    let to = r#","target_slot":"main","target_session":"fixture","target_session_id":"33333333-3333-4333-8333-333333333333","target_server":"/s","target_pane":"%1","target_session_uuid":"u""#;
    record("console:local", "ask", "lead", id, to)
}

fn chat_reply(id: &str, from: &str) -> String {
    record("lead", "reply", "console:local", id, from)
}

fn seat_ask(id: &str, slot: &str) -> String {
    let to =
        format!(r#","target_slot":"{slot}","target_session":"{S}","target_session_id":"{SID}""#);
    record("lead", "ask", "worker", id, &to)
}

fn seat_accept(id: &str, slot: &str) -> String {
    let from =
        format!(r#","actor_slot":"{slot}","actor_session":"{S}","actor_session_id":"{SID}""#);
    record("worker", "accept", "lead", id, &from)
}

fn retire(slot: &str) -> String {
    record(
        "lead",
        "retire",
        "worker",
        "",
        &format!(r#","target_slot":"{slot}""#),
    )
}

fn claim(id: &str, mode: &str, cited: &str) -> String {
    let extra = format!(r#","relay_mode":"{mode}","owner_input":"{cited}""#);
    record("lead", ATTEMPT, "t:lead", id, &extra)
}

fn result(id: &str) -> String {
    record("lead", RESULT, "t:lead", id, r#","outcome":"sent""#)
}

const KEY: SessionKey<'static> = SessionKey {
    name: S,
    id: Some(SID),
};

fn refs(lines: &[String]) -> Vec<&str> {
    lines.iter().map(String::as_str).collect()
}

/// One steer row of `id` as the console writes it; a marker's digest is 64
/// times `a`.
fn steer(action: &str, id: &str) -> String {
    let said = match action {
        "steer-input" => format!("steer aabb0001 {}", "a".repeat(64)),
        _ => "steer".to_owned(),
    };
    record(
        "console:local",
        action,
        "",
        id,
        &format!(r#","summary":"{said}""#),
    )
}

/// A sent steer stays while a waiting copy has its text or the copies are
/// unknown, and its ask stays with the record that closed it, which would read
/// open again without it. With no such copy all of them may go.
#[test]
fn a_kept_steer_keeps_its_ask_and_what_closed_it() {
    let old = [
        steer("steer-input", "a1"),
        chat_ask("a1"),
        record("console:local", "cancel", "", "a1", ""),
    ];
    let marks = |copies: Option<&BTreeSet<String>>| steers(&refs(&old), &[FILL], KEY, copies);
    assert_eq!(marks(Some(&BTreeSet::from(["a".repeat(64)]))), [true; 3]);
    assert_eq!(marks(None), [true; 3]);
    assert_eq!(marks(Some(&BTreeSet::from(["b".repeat(64)]))), [false; 3]);
}

/// The verified ask that settled a kept steer stays when no console row closed
/// it: the marker alone would read as an interrupted message again. Once it is
/// answered no other rule holds it, so its answer stays with it.
#[test]
fn a_kept_steer_keeps_the_ask_that_settled_it_open_or_answered() {
    let copies = BTreeSet::from(["a".repeat(64)]);
    let open = vec![steer("steer-input", "a1"), chat_ask("a1")];
    let answered = [open.clone(), vec![chat_reply("a1", ME)]].concat();
    let marks = |old: &[String]| steers(&refs(old), &[FILL], KEY, Some(&copies));
    assert_eq!(
        (marks(&open), marks(&answered)),
        (vec![true; 2], vec![true; 3])
    );
}

/// A steer whose close is the window's first line keeps its older marker, and
/// nothing else of the dropped region stays for it.
#[test]
fn a_steer_the_cut_divides_stays_whole() {
    let old = [steer("steer-input", "a1"), FILL.to_owned()];
    let new = [steer("steer-closed", "a1"), FILL.to_owned()];
    let marks = steers(&refs(&old), &refs(&new), KEY, Some(&BTreeSet::new()));
    assert_eq!(marks, [true, false]);
}

#[test]
fn a_line_that_may_be_a_marker_stays_while_a_copy_may_lean_on_it() {
    let old = ["{\"ts\":\"2026-09-01T", " ", FILL];
    let marks = |copies: Option<&BTreeSet<String>>| steers(&old, &[FILL], KEY, copies);
    let copy = BTreeSet::from(["b".repeat(64)]);
    assert_eq!(marks(Some(&copy)), [true, false, false], "any copy");
    assert_eq!(marks(None), [true, false, false], "copies not known");
    assert_eq!(marks(Some(&BTreeSet::new())), [false; 3], "no copy");
}

#[test]
fn a_trim_asks_for_the_copies_by_the_decoded_action() {
    let spelled = ["steer-", "\\", "u0069nput"].concat();
    let marker = steer("steer-input", "a1");
    let escaped = marker.replace("steer-input", &spelled);
    assert_ne!(escaped, marker);
    for text in [marker.as_str(), escaped.as_str(), "{\"ts\""] {
        assert!(steered(&format!("{FILL}\n\n{text}\n")), "{text}");
    }
    assert!(!steered(&format!("{FILL}\n\n{}\n", ask("steer-input"))));
}

/// The hold of `old` before `new`, proven idempotent: what it publishes holds
/// exactly the same lines again and the cap takes nothing more.
fn held(old: &[String], new: &[String], cap: usize) -> (Vec<bool>, Hold) {
    let got = hold(&refs(old), &refs(new), &[], KEY, cap);
    assert_eq!(got.marks.len(), old.len());
    assert_eq!(got.marks.iter().filter(|mark| **mark).count(), got.kept);
    assert!(got.kept <= cap);
    let kept: Vec<String> = old
        .iter()
        .zip(&got.marks)
        .filter(|(_, mark)| **mark)
        .map(|(line, _)| line.clone())
        .collect();
    let again = hold(&refs(&kept), &refs(new), &[], KEY, cap);
    assert_eq!(again.marks, vec![true; kept.len()], "a second trim cuts");
    assert_eq!((again.kept, again.cut), (kept.len(), 0));
    (got.marks.clone(), got)
}

fn marks(old: &[String], new: &[String]) -> Vec<bool> {
    held(old, new, 4000).0
}

fn status(old: &[String], new: &[String], keep: &[bool], id: &str) -> Option<Status> {
    let mut text = String::new();
    let kept = old.iter().zip(keep).filter(|(_, keep)| **keep);
    for line in kept.map(|(line, _)| line).chain(new) {
        let _ = writeln!(text, "{line}");
    }
    states_in(text.as_bytes(), KEY)
        .into_iter()
        .find(|row| row.id == id.as_bytes())
        .map(|row| row.status)
}

#[test]
fn a_kept_opening_keeps_its_duplicates() {
    // Open, closed with its withdrawal in the window, and the newest opening
    // in the window itself: the reader that refuses two openings still does.
    let old = [ask("a"), ask("a"), FILL.to_owned()];
    assert_eq!(marks(&old, &[FILL.to_owned()]), [true, true, false]);
    assert_eq!(marks(&old, &[withdraw("a")]), [true, true, false]);
    assert_eq!(marks(&old[1..], &[ask("a"), answer("a")]), [true, false]);
    // A closed id that lies whole before the window goes whole.
    let old = [ask("a"), ask("a"), answer("a")];
    assert_eq!(marks(&old, &[FILL.to_owned()]), [false; 3]);
}

#[test]
fn a_close_between_two_openings_is_not_held() {
    let old = [ask("a"), answer("a"), ask("a")];
    assert_eq!(marks(&old, &[FILL.to_owned()]), [true, false, true]);
}

#[test]
fn a_late_withdrawal_keeps_the_answered_pair() {
    let old = [ask("a"), answer("a"), FILL.to_owned()];
    let new = [withdraw("a")];
    let keep = marks(&old, &new);
    assert_eq!(keep, [true, true, false]);
    assert_eq!(status(&old, &new, &keep, "a"), Some(Status::Cancelled));
    // An extra answer is no witness.
    assert_eq!(marks(&old, &[answer("a")]), [false; 3]);
}

#[test]
fn an_acceptance_is_no_witness_beside_the_answer() {
    let accept = record("worker", "accept", "lead", "a", "");
    let old = [ask("a"), accept];
    let new = [answer("a")];
    let keep = marks(&old, &new);
    assert_eq!(keep, [true, false]);
    assert_eq!(status(&old, &new, &keep, "a"), Some(Status::Replied));
}

#[test]
fn a_strangers_cancel_does_not_hide_the_withdrawal_in_the_window() {
    let old = [
        ask("a"),
        answer("a"),
        record("other", "cancel", "worker", "a", ""),
    ];
    let new = [withdraw("a")];
    let keep = marks(&old, &new);
    assert_eq!(keep, [true, true, false]);
    assert_eq!(status(&old, &new, &keep, "a"), Some(Status::Cancelled));
}

#[test]
fn a_misrouted_first_reply_does_not_hide_the_answer_in_the_window() {
    let old = [ask("a"), record("other", "reply", "lead", "a", "")];
    let new = [answer("a")];
    let keep = marks(&old, &new);
    assert_eq!(keep, [true, true]);
    assert_eq!(status(&old, &new, &keep, "a"), Some(Status::Replied));
}

#[test]
fn the_first_reply_the_chat_admits_keeps_its_ask() {
    let stale = ME.replace("%1", "%2");
    let old = [chat_ask("c"), chat_reply("c", &stale)];
    let new = [chat_reply("c", ME)];
    let keep = marks(&old, &new);
    assert_eq!(keep, [true, true]);
    assert_eq!(status(&old, &new, &keep, "c"), Some(Status::Replied));
    // Both in the dropped region: the chat admitted its answer, the thread goes.
    let old = [chat_ask("c"), chat_reply("c", &stale), chat_reply("c", ME)];
    assert_eq!(marks(&old, &[FILL.to_owned()]), [false; 3]);
    // A chat reply admits nothing of an agent's request.
    let old = [ask("c"), answer("c")];
    assert_eq!(marks(&old, &[chat_reply("c", ME)]), [false; 2]);
}

#[test]
fn only_parsed_records_hold_and_the_rest_keep_their_place() {
    let old = [
        "torn {".to_owned(),
        ask("a"),
        ask("a").replace('}', ""),
        record("lead", "reply", "lead", "nobody", ""),
        record("lead", "ask", "worker", "", ""),
    ];
    assert_eq!(
        marks(&old, &["torn".to_owned()]),
        [false, true, false, false, false]
    );
}

#[test]
fn a_line_another_rule_keeps_is_neither_counted_nor_capped() {
    let old = [ask("a"), ask("b"), ask("c")];
    let got = hold(&refs(&old), &[FILL], &[false, true, false], KEY, 1);
    assert_eq!(got.marks, [false, false, true]);
    assert_eq!((got.kept, got.cut), (1, 1));
    assert_eq!(
        got.notice(1).as_deref(),
        Some(
            "ae: resume kept 1 record(s) of open requests and relays that the trim would have cut; the 1-record cap dropped 1 older record(s)"
        )
    );
}

#[test]
fn nothing_held_says_nothing() {
    let got = hold(&[FILL], &[FILL], &[], KEY, 4000);
    assert_eq!(got.notice(4000), None);
    assert_eq!((got.kept, got.cut), (0, 0));
    // One unit above the cap drops whole.
    let old = [ask("a"), seat_accept("a", "w.0")];
    let got = hold(&refs(&old), &[FILL], &[], KEY, 1);
    assert_eq!((got.kept, got.cut, got.notice(1)), (0, 2, None));
}

#[test]
fn a_reasoned_retire_in_the_window_keeps_its_opening_by_request_id() {
    let old = [seat_ask("a", "spawned.0")];
    let drop = |slot| {
        record(
            "lead",
            "retire-request",
            "worker",
            "a",
            &format!(
                r#","target_slot":"{slot}","target_session":"{S}","target_session_id":"{SID}","summary":"cleanup""#
            ),
        )
    };
    for (slot, expected) in [
        ("spawned.0", Status::Retired),
        ("spawned.1", Status::Pending),
    ] {
        let newer = [drop(slot)];
        let keep = marks(&old, &newer);
        assert_eq!(keep, [true]);
        assert_eq!(status(&old, &newer, &keep, "a"), Some(expected));
    }
}

#[test]
fn a_retire_stays_only_where_a_reader_still_needs_it() {
    let old = [
        seat_ask("a", "w.0"),
        retire("w.1"),
        retire("w.0"),
        retire("w.0"),
    ];
    let accept = [seat_accept("a", "w.0")];
    assert_eq!(marks(&old, &accept), [true, false, true, false]);
    assert_eq!(marks(&old, &[FILL.to_owned()]), [false; 4]);
    // A retire before the opening ends nothing.
    let old = [retire("w.0"), seat_ask("a", "w.0")];
    assert_eq!(marks(&old, &accept), [false, true]);
    // A cancel in the window that withdraws nothing holds the opening, so the
    // retire stays: the row reads retired, not pending.
    let old = [seat_ask("a", "w.0"), retire("w.0")];
    let other = [record(
        "other",
        "cancel",
        "worker",
        "a",
        r#","actor_slot":"w.9","actor_session":"fixture""#,
    )];
    let keep = marks(&old, &other);
    assert_eq!(keep, [true, true]);
    assert_eq!(status(&old, &other, &keep, "a"), Some(Status::Retired));
    assert_eq!(marks(&old, &[withdraw("a")]), [true, true]);
}

#[test]
fn the_retire_of_the_askers_seat_stays_with_an_open_copy() {
    let asked = r#","actor_slot":"w.0","actor_session":"fixture","actor_session_id":"33333333-3333-4333-8333-333333333333","target_slot":"main","target_session":"elsewhere""#;
    let old = [
        record("worker", "ask", "elsewhere:lead", "a", asked),
        retire("w.0"),
    ];
    assert_eq!(marks(&old, &[FILL.to_owned()]), [true, true]);
}

#[test]
fn a_retire_the_chat_judges_by_name_alone_stays() {
    // The ask names another session id: pending for the ledger, retired for
    // the chat, which must not reopen it.
    let other = "44444444-4444-4444-8444-444444444444";
    let old = [chat_ask("c").replace(SID, other), retire("main")];
    let new = [FILL.to_owned()];
    assert_eq!(marks(&old, &new), [true, true]);
    assert_eq!(
        status(&old, &new, &[true, true], "c"),
        Some(Status::Pending)
    );
}

#[test]
fn a_shared_retire_goes_with_the_last_unit_that_needs_it() {
    let old = [seat_ask("a", "w.0"), seat_ask("b", "w.0"), retire("w.0")];
    let new = [seat_accept("a", "w.0"), seat_accept("b", "w.0")];
    assert_eq!(held(&old, &new, 3).0, [true, true, true]);
    assert_eq!(held(&old, &new, 2).0, [false, true, true]);
    assert_eq!(held(&old, &new, 1).0, [false, false, false]);
}

#[test]
fn a_relay_is_held_while_it_is_open_or_split() {
    let fill = [FILL.to_owned()];
    assert_eq!(marks(&[claim("r", "interim", "")], &fill), [true]);
    let done = [claim("r", "interim", ""), result("r")];
    assert_eq!(marks(&done, &fill), [false, false]);
    assert_eq!(marks(&done[..1], &done[1..]), [true]);
    assert_eq!(marks(&done[1..], &done[..1]), [true]);
    // A result with no claim is no relay.
    assert_eq!(marks(&done[1..], &fill), [false]);
    // An ambiguous open claim stays ambiguous.
    let twice = [claim("r", "interim", ""), claim("r", "interim", "")];
    assert_eq!(marks(&twice, &fill), [true, true]);
}

#[test]
fn a_bound_relay_waits_for_its_cited_ask() {
    let old = |mode: &str, cited: &str| [chat_ask("c"), claim("r", mode, cited), result("r")];
    let fill = [FILL.to_owned()];
    assert_eq!(marks(&old("bound", "c"), &fill), [true, true, true]);
    assert_eq!(marks(&old("attested", "c"), &fill), [true, false, false]);
    assert_eq!(marks(&old("bound", "x"), &fill), [true, false, false]);
    // Closed: the cited ask's answer is in the window, the relay is old.
    let closed = [chat_reply("c", ME)];
    assert_eq!(marks(&old("bound", "c"), &closed), [true, false, false]);
}

#[test]
fn an_unfinished_bound_relay_holds_the_answered_ask_it_cites() {
    let old = [
        chat_ask("c"),
        chat_reply("c", ME),
        chat_reply("c", ME),
        claim("r", "bound", "c"),
    ];
    let fill = [FILL.to_owned()];
    assert_eq!(marks(&old, &fill), [true, true, false, true]);
    // It goes with the relay, not before it and not after it.
    assert_eq!(held(&old, &fill, 2).0, [false; 4]);
    // A finished relay, and a mode that cites nothing, hold no answered ask.
    assert_eq!(marks(&old, &[result("r")]), [false, false, false, true]);
    let mut quoted = old;
    quoted[3] = claim("r", "attested", "c");
    assert_eq!(marks(&quoted, &fill), [false, false, false, true]);
}

/// `\u` and the four digits of `letter`, as JSON spells an escape.
fn escaped(letter: char) -> String {
    format!("{}u{:04x}", char::from(92), u32::from(letter))
}

#[test]
fn an_escaped_id_is_read_as_the_id_it_spells() {
    // The answer spells the first ask's id plainly and closes it; a raw key
    // would leave that ask open and not find the second.
    let old = [
        chat_ask(&format!("a{}", escaped('x'))),
        chat_reply("ax", ME),
        chat_ask(&format!("b{}", escaped('x'))),
        claim("r", "bound", "bx"),
        result("r"),
    ];
    let ids: Vec<Option<String>> = old
        .iter()
        .map(|line| crate::events::Event::parse_line(line).unwrap().reference)
        .collect();
    assert!(old[0].bytes().any(|byte| byte == 92) && old[2].bytes().any(|byte| byte == 92));
    assert_eq!(ids[0].as_deref(), Some("ax"));
    assert_eq!(ids[2].as_deref(), Some("bx"));
    assert_eq!(
        marks(&old, &[FILL.to_owned()]),
        [false, false, true, true, true]
    );
}

#[test]
fn two_spellings_the_sensor_confuses_stay_stable() {
    let slash = char::from(92);
    // Both spell one raw key; they decode to two ids.
    let first = ask(&format!("{slash}{}", escaped('a')));
    let second = ask(&escaped('a'));
    let key = |line: &str| crate::event_text::extract(line.as_bytes(), "ref");
    assert_eq!(key(&first), key(&second));
    let fill = [FILL.to_owned()];
    for old in [
        [first.clone(), second.clone()],
        [second.clone(), first.clone()],
    ] {
        for cap in 0..=2 {
            let got = held(&old, &fill, cap).1;
            assert_eq!(got.kept, cap.min(1), "cap {cap}");
        }
    }
    // A close that only shares the raw key closes nothing.
    let close = answer(&escaped('a'));
    assert_eq!(key(&first), key(&close));
    assert_eq!(marks(&[first, close], &fill), [true, false]);
}

#[test]
fn a_record_the_sensor_reads_answered_is_not_open() {
    // Spaced members: the sensor sees no routing key and admits the answer by
    // display. The pair is closed and goes.
    let route = r#","target_slot": "w.0","target_session": "fixture""#;
    let spaced = record("lead", "ask", "worker", "a", route);
    let event = crate::events::Event::parse_line(&spaced).unwrap();
    assert_eq!(event.target_slot.value(), Some("w.0"), "the ledger sees it");
    let old = [spaced, answer("a")];
    let new = [FILL.to_owned()];
    assert_eq!(status(&old, &[], &[true, true], "a"), Some(Status::Replied));
    assert_eq!(marks(&old, &new), [false, false]);
}

#[test]
fn a_cap_takes_deliveries_first_and_a_proof_whole() {
    let old = [
        chat_ask("c"),
        claim("r", "bound", "c"),
        result("r"),
        ask("a"),
    ];
    let fill = [FILL.to_owned()];
    assert_eq!(held(&old, &fill, 3).0, [true, true, false, true]);
    // The cited ask and its claim go together, open or answered.
    assert_eq!(held(&old, &fill, 2).0, [false, false, false, true]);
    assert_eq!(held(&old, &fill, 2).1.cut, 3);
    assert_eq!(held(&old, &fill, 0).0, [false; 4]);
    let open = [chat_ask("c"), claim("r", "bound", "c"), ask("a")];
    assert_eq!(held(&open, &fill, 2).0, [false, false, true]);
    let answered = [
        chat_ask("c"),
        chat_reply("c", ME),
        claim("r", "bound", "c"),
        ask("a"),
    ];
    assert_eq!(held(&answered, &fill, 3).0, [false, false, false, true]);
    // Two relays of one ask are one unit with it.
    let twice = [
        chat_ask("c"),
        claim("r", "bound", "c"),
        claim("s", "bound", "c"),
        ask("a"),
    ];
    assert_eq!(held(&twice, &fill, 3).0, [false, false, false, true]);
    // A result in the window leaves a closed relay its own unit.
    let split = [claim("r", "interim", ""), ask("a")];
    assert_eq!(held(&split, &[result("r")], 1).0, [false, true]);
}

#[test]
fn every_cap_publishes_a_stable_hold() {
    // `held` proves that a second hold over the kept journal drops nothing.
    let stale = ME.replace("%1", "%2");
    let old = [
        chat_ask("c"),
        claim("r", "bound", "c"),
        result("r"),
        chat_reply("c", &stale),
        chat_reply("c", &stale),
        seat_ask("a", "w.0"),
        seat_ask("b", "w.0"),
        retire("w.0"),
        claim("s", "bound", "d"),
        chat_ask("d"),
        result("s"),
        ask("e"),
        answer("e"),
        ask("f"),
        ask("f"),
        claim("t", "interim", ""),
        chat_ask("g"),
        claim("u", "bound", "g"),
    ];
    let new = [
        seat_accept("a", "w.0"),
        seat_accept("b", "w.0"),
        withdraw("e"),
        result("u"),
    ];
    let whole = held(&old, &new, old.len()).1;
    assert_eq!((whole.kept, whole.cut), (old.len(), 0));
    for cap in 0..old.len() {
        let got = held(&old, &new, cap).1;
        assert_eq!(got.kept + got.cut, old.len(), "cap {cap}");
    }
}

#[test]
fn an_overflow_counts_an_old_duplicate_it_takes() {
    // The limit: past the cap the refusal of a duplicated ask is not promised.
    let old = [ask("a"), ask("b")];
    let got = held(&old, &[ask("a")], 1).1;
    assert_eq!(got.marks, [false, true]);
    assert_eq!((got.kept, got.cut), (1, 1));
    assert!(
        got.notice(1)
            .is_some_and(|said| said.ends_with("; the 1-record cap dropped 1 older record(s)"))
    );
}

#[test]
fn a_cap_takes_no_second_acceptance_as_a_follow_up() {
    let accept = || record("worker", "accept", "lead", "a", "");
    let old = [ask("a"), accept(), accept(), ask("b")];
    assert_eq!(
        held(&old, &[FILL.to_owned()], 3).0,
        [false, false, false, true]
    );
}

#[test]
fn a_cap_spares_the_replies_a_status_reads() {
    let stale = ME.replace("%1", "%2");
    let wrong = record("other", "reply", "console:local", "c", "");
    let old = [
        chat_ask("c"),
        wrong,
        chat_reply("c", &stale),
        chat_reply("c", &stale),
    ];
    let fill = [FILL.to_owned()];
    assert_eq!(held(&old, &fill, 4).0, [true; 4]);
    assert_eq!(held(&old, &fill, 3).0, [true, true, true, false]);
    let keep = held(&old, &fill, 3).0;
    assert_eq!(status(&old, &fill, &keep, "c"), Some(Status::Replied));
}

#[test]
fn a_unit_goes_whole_by_its_oldest_record() {
    let old = [ask("a"), ask("b"), seat_accept("a", "w.0"), ask("c")];
    let fill = [FILL.to_owned()];
    assert_eq!(held(&old, &fill, 3).0, [false, true, false, true]);
    assert_eq!(held(&old, &fill, 3).1.cut, 2);
}
