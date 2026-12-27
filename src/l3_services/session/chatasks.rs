//! Which of the chat's own asks are still open, and whose reply answers one:
//! the one admission that [`crate::console`]'s lane draws by and that the
//! resume trim ([`super::trimhold`]) holds by.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::{ACCEPT, CANCEL, retired};
use crate::events::{Event, RoutingMember, SessionKey};
use crate::time::Timestamp;
use crate::tracked::EventFields;
use crate::watchdog::WATCHDOG_ACTOR;
use crate::{relay, reply, tracked};

/// The most console asks one session holds open at once.
pub const OPEN_CAP: usize = 10;

/// The most a relay may leave open: it never takes the owner's last slot.
pub const RELAY_CAP: usize = OPEN_CAP - 1;

/// The target's rows of an owner relay the full cap refused, and of its notice.
pub(crate) const WAITING: &str = "relay-cap-waiting";
pub(crate) const TOLD: &str = "relay-cap-told";

/// The ids of the console's asks still open in `session`'s journal, oldest
/// first. One forward pass: an ask with an id opens, and only three records close it —
/// an ADMITTED reply, the console's own cancel, and a retire
/// [`retired`] judges. A stale, unproven or spawned reply is
/// not the answer, so its ask stays open.
#[must_use]
pub fn open_asks<'a>(events: &'a [Event], session: &str) -> Vec<&'a str> {
    // As in the request sensor: one open ask per id, keyed by position.
    let mut open: BTreeMap<usize, &Event> = BTreeMap::new();
    let mut of_id: HashMap<&str, usize> = HashMap::new();
    for (at, event) in events.iter().enumerate() {
        let key = event.reference.as_deref().filter(|key| !key.is_empty());
        let console = event.actor == tracked::CONSOLE_SINK;
        let answer =
            event.action == reply::ACTION && event.target.as_deref() == Some(tracked::CONSOLE_SINK);
        if event.action == "retire" {
            let key = crate::events::SessionKey::named(session);
            open.retain(|_, ask| !retired(ask, event, key));
            continue;
        }
        let Some(key) = key else { continue };
        if console && event.action == tracked::Kind::Ask.action() {
            if let Some(older) = of_id.insert(key, at) {
                open.remove(&older);
            }
            open.insert(at, event);
        } else if (console && event.action == CANCEL) || answer {
            let Some(opened) = of_id.get(key).copied() else {
                continue;
            };
            let closes = |ask: &&Event| !answer || admission(ask, event).is_ok();
            if open.get(&opened).is_some_and(closes) {
                open.remove(&opened);
            }
        }
    }
    open.into_values()
        .filter_map(|ask| ask.reference.as_deref())
        .collect()
}

/// Of `open`, ids [`open_asks`] keeps in `events`, those the seat their kept
/// ask reached has accepted, in `open`'s order: after the newest console ask
/// of the id, an `accept` to the console from anyone but the console itself,
/// with that id, whose [`admission`] proves — the one acceptance row the
/// chat's lane draws. A newer ask of the id needs its own. Closing stays
/// [`open_asks`]'s alone: a closed id is not in `open`.
#[must_use]
pub(crate) fn accepted_asks<'a>(events: &[Event], open: &[&'a str]) -> Vec<&'a str> {
    let mut kept: HashMap<&str, (&Event, bool)> = HashMap::new();
    for event in events {
        let Some(key) = event.reference.as_deref().filter(|key| !key.is_empty()) else {
            continue;
        };
        let console = event.actor == tracked::CONSOLE_SINK;
        if console && event.action == tracked::Kind::Ask.action() {
            kept.insert(key, (event, false));
        } else if !console
            && event.action == ACCEPT
            && event.target.as_deref() == Some(tracked::CONSOLE_SINK)
            && let Some((ask, accepted)) = kept.get_mut(key)
            && !*accepted
        {
            *accepted = admission(ask, event).is_ok();
        }
    }
    open.iter()
        .copied()
        .filter(|id| kept.get(id).is_some_and(|(_, accepted)| *accepted))
        .collect()
}

/// What the ONE cap counts in `session`: the open asks not yet accepted, oldest
/// first, and how many were accepted.
pub(crate) fn blocking_asks<'a>(events: &'a [Event], session: &str) -> (Vec<&'a str>, usize) {
    let mut open = open_asks(events, session);
    let accepted = accepted_asks(events, &open);
    let taken: HashSet<&str> = accepted.iter().copied().collect();
    open.retain(|id| !taken.contains(id));
    (open, accepted.len())
}

/// The (actor, action) rows `by` routed to `seat`, a slot of a session.
fn cap_rows<'a>(
    events: &'a [Event],
    by: (&'a str, &'a str),
    (key, slot): (SessionKey<'a>, &'a str),
) -> impl DoubleEndedIterator<Item = &'a Event> {
    events.iter().filter(move |event| {
        let to = event.target_identity();
        (event.actor.as_str(), event.action.as_str()) == by
            && to.is_some_and(|to| to.matches(key.seat(slot)))
    })
}

/// Record, by ids alone and once per set, that the full cap refused the owner's
/// words to the seat (slot, name). `Err` says why no record stands.
pub(crate) fn record_refusal(
    dir: &std::path::Path,
    session: &str,
    (slot, name): (&str, &str),
    events: &[Event],
) -> Result<(), String> {
    let (asks, _) = blocking_asks(events, session);
    if !asks.iter().all(|id| tracked::is_request_id(id)) {
        return Err("an open ask has no valid id".to_owned());
    }
    let (set, id) = (asks.join(", "), crate::meta::session_id_in(dir));
    let (key, by, now) = (
        SessionKey::new(session, &id),
        relay::ECHO_ACTOR,
        Timestamp::now(),
    );
    let last = cap_rows(events, (by, WAITING), (key, slot)).next_back();
    if last.is_some_and(|row| row.summary.as_deref() == Some(set.as_str())) {
        return Ok(());
    }
    let mut row = EventFields::new(now, by, WAITING, name, "", "", "", slot, session, &set, "");
    row.target_session_id = key.id.unwrap_or("");
    let line = tracked::event_line_with(&row, "", &[]);
    let written = crate::store::open(dir).append_event(&line);
    written.map_err(|why| why.to_string())
}

/// The newest refused set and its notice, when `seat` is due to hear it: each id
/// still blocks, the set was never told, and the last notice is 15 minutes old.
pub(crate) fn due_refusal(
    events: &[Event],
    seat: (SessionKey<'_>, &str),
    now: i64,
) -> Option<(String, String)> {
    let refused = cap_rows(events, (relay::ECHO_ACTOR, WAITING), seat).next_back()?;
    let set = refused.summary.as_deref()?;
    let (mut asks, _) = blocking_asks(events, seat.0.name);
    asks.retain(|id| tracked::is_request_id(id) && set.split(", ").any(|one| one == *id));
    let held = cap_rows(events, (WATCHDOG_ACTOR, TOLD), seat)
        .any(|row| row.summary.as_deref() == Some(set) || now.saturating_sub(row.ts.epoch()) < 900);
    if held || asks.len() < RELAY_CAP || asks.join(", ") != set {
        return None;
    }
    let own = |id: &&str| {
        let by = (tracked::CONSOLE_SINK, tracked::Kind::Ask.action());
        cap_rows(events, by, seat).any(|ask| ask.reference.as_deref() == Some(*id))
    };
    let (mut mine, others): (Vec<&str>, Vec<&str>) = asks.into_iter().partition(own);
    if mine.is_empty() {
        mine.push("none");
    }
    let text = format!(
        "An owner order waits: its relay was refused because too many asks are open. Your blocking asks: {}. Other seat: {}. Reply to an ask you have answered, or accept one you take on. An accepted ask still needs its answer.",
        mine.join(", "),
        others.len()
    );
    Some((set.to_owned(), text))
}

/// Whether `reply` comes from the complete identity `ask` reached: no spawned
/// seat, no identity gap, and both five-tuples whole and equal. The error names
/// the first field that fails — `unproven` when a side lacks it or stamps it
/// empty, `stale` when the sides differ.
pub(crate) fn admission(ask: &Event, reply: &Event) -> Result<(), String> {
    let spawned = |slot: &RoutingMember| {
        slot.value()
            .is_some_and(|slot| slot.starts_with("spawned."))
    };
    if spawned(&ask.target_slot) || spawned(&reply.actor_slot) {
        return Err("spawned seat".to_owned());
    }
    if let Some(gap) = &reply.identity_gap {
        return Err(format!("unproven identity ({gap})"));
    }
    let fields = [
        ("slot", ask.target_slot.value(), reply.actor_slot.value()),
        (
            "session",
            ask.target_session.value(),
            reply.actor_session.value(),
        ),
        (
            "server",
            ask.target_server.as_deref(),
            reply.caller_server.as_deref(),
        ),
        (
            "pane",
            ask.target_pane.as_deref(),
            reply.caller_pane.as_deref(),
        ),
        (
            "session uuid",
            ask.target_session_uuid.as_deref(),
            reply.caller_session_uuid.as_deref(),
        ),
    ];
    // An empty stamp proves nothing, so two of them never compare equal.
    for (field, asked, answered) in fields {
        let (asked, answered) = (
            asked.filter(|v| !v.is_empty()),
            answered.filter(|v| !v.is_empty()),
        );
        match (asked, answered) {
            (Some(asked), Some(answered)) if asked == answered => {}
            (Some(_), Some(_)) => return Err(format!("stale {field}")),
            _ => return Err(format!("unproven {field}")),
        }
    }
    Ok(())
}

#[cfg(test)]
mod accepted {
    use super::super::trimhold::hold;
    use super::{accepted_asks, open_asks};
    use crate::events::{Event, SessionKey};

    const UUID: &str = "11111111-1111-4111-8111-111111111111";

    fn line(body: &str) -> Event {
        Event::parse_line(body).unwrap_or_else(|why| panic!("fixture: {why}: {body}"))
    }

    fn ask_line(id: &str) -> String {
        format!(
            concat!(
                r#"{{"ts":"2026-09-30T06:00:00Z","actor":"console:local","action":"ask","#,
                r#""target":"lead","ref":"{id}","target_slot":"main","target_session":"s","#,
                r#""target_server":"/t","target_pane":"%1","target_session_uuid":"{uuid}","#,
                r#""summary":"q"}}"#
            ),
            id = id,
            uuid = UUID,
        )
    }

    fn ask(id: &str) -> Event {
        line(&ask_line(id))
    }

    /// An accept of `id` by `actor` to `target`, stamped from pane `pane`.
    fn accept_line(id: &str, actor: &str, target: &str, pane: &str) -> String {
        format!(
            concat!(
                r#"{{"ts":"2026-09-30T06:02:00Z","actor":"{actor}","action":"accept","#,
                r#""target":"{target}","ref":"{id}","actor_slot":"main","#,
                r#""actor_session":"s","caller_server":"/t","caller_pane":"{pane}","#,
                r#""caller_session_uuid":"{uuid}","summary":"on it"}}"#
            ),
            actor = actor,
            target = target,
            id = id,
            pane = pane,
            uuid = UUID,
        )
    }

    fn accept(id: &str, actor: &str, target: &str, pane: &str) -> Event {
        line(&accept_line(id, actor, target, pane))
    }

    fn accepted(events: &[Event]) -> Vec<String> {
        let open = open_asks(events, "s");
        accepted_asks(events, &open)
            .into_iter()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn only_a_proving_accept_from_the_seat_to_the_console_counts() {
        let seat = [ask("a"), accept("a", "lead", "console:local", "%1")];
        assert_eq!(accepted(&seat), ["a"]);
        // The console's own record is never the seat's acceptance, even with
        // every stamp the seat's.
        let own = [
            ask("a"),
            accept("a", "console:local", "console:local", "%1"),
        ];
        assert!(accepted(&own).is_empty());
        let elsewhere = [ask("a"), accept("a", "lead", "colead", "%1")];
        assert!(accepted(&elsewhere).is_empty());
        let foreign = [ask("a"), accept("a", "lead", "console:local", "%9")];
        assert!(accepted(&foreign).is_empty());
    }

    #[test]
    fn a_later_proving_accept_counts_and_a_newer_ask_needs_its_own() {
        let late = [
            ask("a"),
            accept("a", "lead", "console:local", "%9"),
            accept("a", "lead", "console:local", "%1"),
        ];
        assert_eq!(accepted(&late), ["a"]);
        let renewed = [
            ask("a"),
            accept("a", "lead", "console:local", "%1"),
            ask("a"),
        ];
        assert!(accepted(&renewed).is_empty());
    }

    #[test]
    fn only_ids_still_open_are_named_in_their_order() {
        let events = [
            ask("b"),
            ask("a"),
            accept("a", "lead", "console:local", "%1"),
            accept("b", "lead", "console:local", "%1"),
            accept("c", "lead", "console:local", "%1"),
        ];
        assert_eq!(accepted(&events), ["b", "a"]);
        assert_eq!(accepted_asks(&events, &["a"]), ["a"]);
    }

    #[test]
    fn a_record_that_is_no_console_ask_does_not_reset_an_accepted_id() {
        let seat_ask = line(concat!(
            r#"{"ts":"2026-09-30T06:03:00Z","actor":"lead","action":"ask","#,
            r#""target":"colead","ref":"a","summary":"q"}"#
        ));
        let from_seat = [
            ask("a"),
            accept("a", "lead", "console:local", "%1"),
            seat_ask,
        ];
        assert_eq!(
            accepted(&from_seat),
            ["a"],
            "a seat's own ask is no renewal"
        );
        let from_console = [
            ask("a"),
            accept("a", "lead", "console:local", "%1"),
            accept("a", "console:local", "console:local", "%1"),
        ];
        assert_eq!(
            accepted(&from_console),
            ["a"],
            "the console's own accept is no renewal"
        );
    }

    fn texts(lines: &[String]) -> Vec<&str> {
        lines.iter().map(String::as_str).collect()
    }

    /// The journal once the resume trim (#364) has cut `dropped` down to the
    /// lines it holds, before `window`.
    fn trimmed(dropped: &[String], window: &[String]) -> Vec<Event> {
        let held = hold(
            &texts(dropped),
            &texts(window),
            &[],
            SessionKey::named("s"),
            4000,
        );
        dropped
            .iter()
            .zip(&held.marks)
            .filter(|(_, mark)| **mark)
            .map(|(text, _)| text)
            .chain(window)
            .map(|text| line(text))
            .collect()
    }

    /// What cap B reads from a journal: the console asks still open, those
    /// whose seat accepted them, and the ids that still count against the cap
    /// (open and not accepted), oldest first.
    #[derive(Debug, PartialEq, Eq)]
    struct Standing {
        open: Vec<String>,
        accepted: Vec<String>,
        counted: Vec<String>,
    }

    fn standing(events: &[Event]) -> Standing {
        let open = open_asks(events, "s");
        let accepted = accepted_asks(events, &open);
        let counted = open
            .iter()
            .filter(|id| !accepted.contains(id))
            .map(|id| (*id).to_owned())
            .collect();
        Standing {
            open: open.iter().map(|id| (*id).to_owned()).collect(),
            accepted: accepted.iter().map(|id| (*id).to_owned()).collect(),
            counted,
        }
    }

    #[test]
    fn the_resume_trim_holds_the_accept_row_of_an_open_ask() {
        let memo = r#"{"ts":"2026-09-30T07:00:00Z","actor":"human","action":"memo"}"#;
        // The status readers witness only the first accept, a stale one here.
        // The chat's lane, and so cap B, draws by the second, which proves.
        // Both rows lie in the dropped region, beside an ask nobody accepted.
        let dropped = [
            ask_line("a"),
            accept_line("a", "lead", "console:local", "%9"),
            accept_line("a", "lead", "console:local", "%1"),
            ask_line("b"),
        ];
        let kept = trimmed(&dropped, &[memo.to_owned()]);
        let whole: Vec<Event> = dropped.iter().map(|text| line(text)).collect();
        // Both asks stay open, the accepted one stays accepted and only the
        // other counts: the trimmed journal stands as the whole one does.
        assert_eq!(
            standing(&kept),
            Standing {
                open: vec!["a".to_owned(), "b".to_owned()],
                accepted: vec!["a".to_owned()],
                counted: vec!["b".to_owned()],
            }
        );
        assert_eq!(standing(&kept), standing(&whole));
        // A reply in the window closes the ask: the trim keeps its accept, and
        // the ask is not open, so it counts nowhere.
        let closed = [
            ask_line("a"),
            accept_line("a", "lead", "console:local", "%1"),
        ];
        let reply = concat!(
            r#"{"ts":"2026-09-30T07:00:00Z","actor":"lead","action":"reply","#,
            r#""target":"console:local","ref":"a","actor_slot":"main","actor_session":"s","#,
            r#""caller_server":"/t","caller_pane":"%1","#,
            r#""caller_session_uuid":"11111111-1111-4111-8111-111111111111","summary":"done"}"#
        );
        let shut = standing(&trimmed(&closed, &[reply.to_owned()]));
        assert!(shut.open.is_empty(), "{shut:?}");
        assert!(shut.counted.is_empty(), "{shut:?}");
    }

    #[test]
    fn a_trim_that_sheds_an_accept_before_a_newer_opening_counts_more_never_fewer() {
        let memo = r#"{"ts":"2026-09-30T07:00:00Z","actor":"human","action":"memo"}"#;
        // A seat ask of the same id after the console ask and its accept: only a
        // hand-written journal opens one id twice. The trim keeps both openings
        // and the accept lies before the newer one.
        let seat_ask = concat!(
            r#"{"ts":"2026-09-30T06:03:00Z","actor":"lead","action":"ask","#,
            r#""target":"colead","ref":"a","summary":"q"}"#
        );
        let dropped = [
            ask_line("a"),
            accept_line("a", "lead", "console:local", "%1"),
            seat_ask.to_owned(),
        ];
        let events: Vec<Event> = dropped.iter().map(|text| line(text)).collect();
        let before = standing(&events);
        let after = standing(&trimmed(&dropped, &[memo.to_owned()]));
        let named = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
        // As written, the ask is open and accepted, so it counts nowhere.
        assert_eq!(before.open, named(&["a"]));
        assert_eq!(before.accepted, named(&["a"]));
        assert!(before.counted.is_empty(), "{before:?}");
        // After the trim the ask is still open (its slot is not freed) and its
        // accept is shed, so it counts again: more, never fewer.
        assert_eq!(after.open, named(&["a"]), "{after:?}");
        assert!(after.accepted.is_empty(), "{after:?}");
        assert_eq!(after.counted, named(&["a"]), "{after:?}");
        assert!(after.counted.len() >= before.counted.len());
    }
}

#[cfg(test)]
mod refusal_notice {
    use super::{due_refusal, record_refusal};
    use crate::events::{Event, SessionKey};
    use crate::time::Timestamp;

    fn id(n: usize) -> String {
        format!("ae-20260930T060000Z-{n:08x}")
    }

    fn ask(n: usize, slot: &str) -> String {
        format!(
            r#"{{"ts":"2026-09-30T06:00:00Z","actor":"console:local","action":"ask","target":"x","ref":"{}","target_slot":"{slot}","target_session":"s"}}"#,
            id(n)
        )
    }

    fn row(ts: &str, (actor, action): (&str, &str), slot: &str, set: &str) -> String {
        format!(
            r#"{{"ts":"2026-09-30T{ts}Z","actor":"{actor}","action":"{action}","target":"x","target_slot":"{slot}","target_session":"s","summary":"{set}"}}"#
        )
    }

    const REFUSED: (&str, &str) = ("ae:relay", "relay-cap-waiting");
    const TOLD: (&str, &str) = ("watchdog", "relay-cap-told");

    fn set(ids: impl IntoIterator<Item = usize>) -> String {
        ids.into_iter().map(id).collect::<Vec<_>>().join(", ")
    }

    /// What main is due at 07:00:00 after nine asks, eight of them its own, and
    /// `rows`, read as the watchdog reads them: a line that is no event is gone.
    fn due(rows: &[String]) -> Option<(String, String)> {
        let asks = (1..=9).map(|n| ask(n, if n == 9 { "worker.0" } else { "main" }));
        let lines = asks.chain(rows.iter().cloned());
        let events: Vec<Event> = lines
            .filter_map(|line| Event::parse_line(&line).ok())
            .collect();
        let now = Timestamp::parse("2026-09-30T07:00:00Z").unwrap().epoch();
        due_refusal(&events, (SessionKey::named("s"), "main"), now)
    }

    #[test]
    fn a_standing_refusal_names_the_seats_own_asks_and_counts_the_others() {
        let (told, text) = due(&[row("06:01:00", REFUSED, "main", &set(1..=9))]).unwrap();
        assert_eq!(told, set(1..=9));
        assert!(text.contains(&format!("asks: {}. Other seat: 1.", set(1..=8))));
        assert!(!text.contains(&id(9)), "{text}");
    }

    #[test]
    fn a_new_owner_ask_keeps_the_refusal_and_a_replaced_ask_ends_it() {
        let refused = row("06:01:00", REFUSED, "main", &set(1..=9));
        assert!(due(&[refused.clone(), ask(10, "main")]).is_some());
        let cancel = format!(
            r#"{{"ts":"2026-09-30T06:02:00Z","actor":"console:local","action":"cancel","target":"x","ref":"{}"}}"#,
            id(1)
        );
        assert!(due(&[refused, cancel, ask(10, "main")]).is_none());
    }

    #[test]
    fn a_receipt_holds_its_set_for_good_and_any_other_set_for_900_seconds() {
        let refused = row("06:01:00", REFUSED, "main", &set(1..=9));
        let due = |ts, slot, told: &str| due(&[refused.clone(), row(ts, TOLD, slot, told)]);
        assert!(due("06:02:00", "main", &set(1..=9)).is_none());
        assert!(due("06:45:01", "main", &set(2..=10)).is_none());
        assert!(due("06:45:00", "main", &set(2..=10)).is_some());
        assert!(due("06:59:00", "worker.0", &set(1..=9)).is_some());
    }

    #[test]
    fn a_hostile_row_is_never_a_notice() {
        let whole = row("06:01:00", REFUSED, "main", &set(1..=9));
        let hostile = [
            whole.replace(r#""summary""#, r#""other""#),
            whole.replace(r#""target_slot":"main","#, ""),
            whole.replace(r#""target_slot":"main""#, r#""target_slot":7"#),
            whole.replace(r#""target_session":"s""#, r#""target_session":"t""#),
            whole.replace('}', r#","summary":"x"}"#),
            row("06:01:00", REFUSED, "spawned.3", &set(1..=9)),
            row("06:01:00", ("lead", REFUSED.1), "main", &set(1..=9)),
            row("06:01:00", REFUSED, "main", &set(1..=8)),
            row("06:01:00", REFUSED, "main", &set((1..=9).rev())),
            row("06:01:00", REFUSED, "main", &set([1; 9])),
            row("06:01:00", REFUSED, "main", &format!("{}, x", set(1..=9))),
            row("06:01:00", REFUSED, "main", ""),
        ];
        for line in hostile {
            assert!(due(std::slice::from_ref(&line)).is_none(), "{line}");
        }
        assert!(due(&[whole]).is_some());
    }

    #[test]
    fn a_refusal_with_an_id_that_is_no_id_records_nothing() {
        let line = ask(1, "main").replace(&id(1), "words of the owner");
        let events = [Event::parse_line(&line).unwrap()];
        let dir = std::path::Path::new("/nonexistent");
        let refused = record_refusal(dir, "s", ("main", "lead"), &events);
        assert_eq!(refused, Err("an open ask has no valid id".to_owned()));
    }
}
