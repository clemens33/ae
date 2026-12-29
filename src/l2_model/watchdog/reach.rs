//! The seat-level unreachable verdict (audit F9), read from the journal.
//!
//! A peer's delivery that the quiet gate refused is journalled as one
//! [`crate::tracked::ABANDONED_ACTION`] record whose summary is
//! `refused: <clause>; <sender words>`. Three such refusals of one seat
//! incarnation within [`REACH_WINDOW_SECS`], on a pane that drew nothing since
//! the first of them, mean the seat cannot be reached: the watchdog books one
//! standing `alert` ([`crate::events::SEAT_UNREACHABLE`]) that claims the
//! human.
//!
//! The folds here are pure. [`reach_refusals`] is the current RUN of counted
//! refusals, [`reach_due`] judges a run against the pane's last activity, and
//! [`reach_stand`] is the booked row that still stands. The run and the stand
//! end at the same things: a delivery that landed on the current incarnation
//! ([`reach_landing`], with the launch pin or the strict cut) and a new
//! incarnation cut ([`reach_cut`]).

use crate::events::{Event, RoutingMember, SessionKey};

use super::{
    AUTO_RESEAT_NOTICE_ACTION, DESK_TICK_ACTION, DONE_CHALLENGE_ACTION, LIMIT_PROBE_ACTION,
    LIMIT_WAKE_ACTION, NUDGE_ACTION, PRE_PASTE_MARKER, QUOTA_DELIVERY_ACTIONS, SWEEP_NUDGE_ACTION,
    TARGET_MOVED_ACTION, WAIT_CHALLENGE_ACTION, WATCHDOG_ACTOR, event_is_addressed_to_in,
    quietbound,
};

/// The span, in seconds, that three refused deliveries must fall within.
pub const REACH_WINDOW_SECS: u64 = 600;
/// How many refused deliveries in one window make a seat unreachable.
pub const REACH_THRESHOLD: usize = 3;

/// The `DeferHeld::describe()` clauses that count: the gate could not read
/// the composer, a human-only prompt held the pane, or a codex service wait
/// held it. A human at the pane, a dictation, a running turn, an interrupt's
/// Escape and an unproven notice never count.
pub const REACH_COUNTED: [&str; 3] = [
    "target stayed busy (composer unreadable)",
    "target stayed busy (human-only prompt on the pane)",
    "target stayed busy (codex service wait)",
];

/// The summary head of every refused delivery record.
const REFUSED_HEAD: &str = "refused: ";

/// The watchdog actions whose refused attempt carries
/// `send::REFUSED_PRE_PASTE` in its summary: a challenge, a moved nudge or a
/// quiet-period wake refused before its paste. No other producer writes it.
pub const PRE_PASTE_ACTIONS: [&str; 4] = [
    DONE_CHALLENGE_ACTION,
    WAIT_CHALLENGE_ACTION,
    TARGET_MOVED_ACTION,
    quietbound::WAKE_ACTION,
];

/// One counted refusal of the current run: its journal position, its
/// attempt time and its exact refusal clause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReachRefusal {
    pub pos: usize,
    pub ts: i64,
    pub clause: String,
}

/// The newest incarnation cut of a seat: a `spawn` or a conversation start
/// addressed to it, valid or damaged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReachCut {
    /// The cut's position in the events.
    pub pos: usize,
    /// The cut's second.
    pub ts: i64,
    /// The start key `<slot>:<launch>:<pid>` when the cut is a valid
    /// conversation start of this slot; `None` for a spawn or a damaged start.
    pub start: Option<String>,
}

impl ReachCut {
    /// The launch id of the cut's start key.
    #[must_use]
    pub fn launch(&self) -> Option<&str> {
        self.start.as_deref().and_then(|key| key.split(':').nth(1))
    }

    /// The start key, when it names the incarnation meta records as `launch`.
    #[must_use]
    pub fn current(&self, launch: Option<&str>) -> Option<&str> {
        launch
            .filter(|launch| self.launch() == Some(*launch))
            .and(self.start.as_deref())
    }
}

/// Whether `event` is a delivery that landed: a peer's or the human's turn
/// whose submit was confirmed, or a watchdog delivery that reached the pane.
/// It decides nothing about routing or the incarnation; [`reach_refusals`]
/// and [`reach_stand`] add both.
///
/// Independent of [`crate::events::landed`] on purpose: a `relay` is the
/// caller-side audit and never lands, and the watchdog's sweep, desk, quota
/// and quiet deliveries do.
#[must_use]
pub fn reach_landing(event: &Event) -> bool {
    let summary = event.summary.as_deref().unwrap_or_default();
    // Only positive proof that the submit reached the seat lands: a structured
    // `unverifiable` marker, even an empty one, or an unconfirmed summary is
    // doubt, never a landing.
    if event.unverifiable.is_some()
        || crate::tracked::summary_is_unconfirmed(event.summary.as_deref())
        || summary.starts_with(REFUSED_HEAD.trim_end())
    {
        return false;
    }
    match event.action.as_str() {
        "send" | "ask" | "review" | "reply" => true,
        "interrupt" => event
            .body_file
            .as_deref()
            .is_some_and(|file| !file.is_empty()),
        // The pre-paste marker is read only on the watchdog actions that
        // produce it (`send::refused_before_paste`); a peer body that quotes
        // the literal is still a landing.
        action
            if event.actor == WATCHDOG_ACTOR
                && PRE_PASTE_ACTIONS.contains(&action)
                && summary.contains(PRE_PASTE_MARKER) =>
        {
            false
        }
        action if event.actor == WATCHDOG_ACTOR => {
            [
                NUDGE_ACTION,
                SWEEP_NUDGE_ACTION,
                DESK_TICK_ACTION,
                DONE_CHALLENGE_ACTION,
                WAIT_CHALLENGE_ACTION,
                TARGET_MOVED_ACTION,
                QUOTA_DELIVERY_ACTIONS[0],
                QUOTA_DELIVERY_ACTIONS[1],
                quietbound::WAKE_ACTION,
                LIMIT_WAKE_ACTION,
            ]
            .contains(&action)
                || (matches!(action, LIMIT_PROBE_ACTION | super::API_RETRY_ACTION)
                    && event.outcome.as_deref() != Some("refused"))
                || (action == AUTO_RESEAT_NOTICE_ACTION
                    && event
                        .reference
                        .as_deref()
                        .is_some_and(crate::archive::is_canonical_uuid))
        }
        _ => false,
    }
}

/// The seat's newest incarnation cut in `events`, by position.
#[must_use]
pub fn reach_cut(
    events: &[Event],
    session: SessionKey<'_>,
    slot: &str,
    agent: &str,
) -> Option<ReachCut> {
    events.iter().enumerate().rev().find_map(|(pos, event)| {
        let decoded = crate::conversation::decode(event);
        let cut = (event.action == "spawn" || decoded.is_some())
            && event_is_addressed_to_in(event, session, slot, agent);
        cut.then(|| ReachCut {
            pos,
            ts: event.ts.epoch(),
            start: decoded
                .and_then(Result::ok)
                .map(|record| record.start_key)
                .filter(|key| {
                    key.strip_prefix(slot)
                        .is_some_and(|rest| rest.starts_with(':'))
                }),
        })
    })
}

/// The bound the run and the stand are read after: the cut, or no cut and
/// the session start as a strict second.
#[derive(Debug, Clone, Copy)]
struct Bound {
    pos: Option<usize>,
    ts: Option<i64>,
}

impl Bound {
    fn of(cut: Option<&ReachCut>, started_epoch: Option<i64>) -> Self {
        cut.map_or(
            Self {
                pos: None,
                ts: started_epoch,
            },
            |cut| Self {
                pos: Some(cut.pos),
                ts: Some(cut.ts),
            },
        )
    }

    /// Whether the record at `pos` stands after the cut in the journal.
    fn after(self, pos: usize) -> bool {
        self.pos.is_none_or(|cut| pos > cut)
    }

    /// Whether `ts` is strictly newer than the bound's second.
    fn newer(self, ts: i64) -> bool {
        self.ts.is_none_or(|bound| ts > bound)
    }

    /// Whether `event` at `pos` is a landing of the current incarnation: it
    /// stands after the cut, and its launch pin names `launch`, or it has no
    /// pin and is strictly newer than the cut.
    fn lands(self, event: &Event, pos: usize, launch: Option<&str>) -> bool {
        self.after(pos)
            && reach_landing(event)
            && match &event.target_launch_id {
                RoutingMember::Value(pin) => launch == Some(pin.as_str()),
                // A present but empty pin names no launch: no writer leaves
                // one, so it proves no landing at all.
                RoutingMember::Invalid => false,
                RoutingMember::Absent => self.newer(event.ts.epoch()),
            }
    }
}

/// Whether the record's actor is in the reader's session: a canonical
/// `actor_session_id` decides by id, a record without one by its session
/// name (absent or empty is a local legacy record), and a present but
/// unusable id, an empty one included, is no session at all.
fn same_session(event: &Event, session: SessionKey<'_>) -> bool {
    match &event.actor_session_id {
        RoutingMember::Value(id) if crate::events::is_session_id(id) => session.id == Some(id),
        RoutingMember::Value(_) | RoutingMember::Invalid => false,
        RoutingMember::Absent => match &event.actor_session {
            RoutingMember::Value(name) => name == session.name,
            RoutingMember::Absent | RoutingMember::Invalid => true,
        },
    }
}

/// A refusal run can also end on the box itself, for this exact start.
fn box_clear(event: &Event, cut: Option<&ReachCut>, launch: Option<&str>) -> bool {
    crate::events::box_recovered(event)
        && cut
            .and_then(|start| start.current(launch))
            .is_some_and(|id| event.reference.as_deref() == Some(id))
}

/// The counted clause of a refused delivery, exactly as the table spells it.
fn counted_clause(event: &Event) -> Option<&'static str> {
    // An unverifiable delivery neither clears nor counts, even on a row that
    // also carries a refused summary.
    if event.unverifiable.is_some() {
        return None;
    }
    let summary = event.summary.as_deref()?;
    let (clause, _) = summary.strip_prefix(REFUSED_HEAD)?.split_once("; ")?;
    REACH_COUNTED
        .iter()
        .copied()
        .find(|counted| *counted == clause)
}

/// The counted refusals of the seat's current run, in journal order: each a
/// same-session peer's refused delivery to the seat with a counted clause,
/// strictly newer than the cut, and after the newest landing of the current
/// incarnation. `launch` is the meta's launch id of the slot.
#[must_use]
pub fn reach_refusals(
    events: &[Event],
    session: SessionKey<'_>,
    slot: &str,
    agent: &str,
    started_epoch: Option<i64>,
    launch: Option<&str>,
) -> Vec<ReachRefusal> {
    let cut = reach_cut(events, session, slot, agent);
    let bound = Bound::of(cut.as_ref(), started_epoch);
    let mut run = Vec::new();
    for (pos, event) in events.iter().enumerate() {
        if !bound.after(pos) || !event_is_addressed_to_in(event, session, slot, agent) {
            continue;
        }
        if bound.lands(event, pos, launch) || box_clear(event, cut.as_ref(), launch) {
            run.clear();
            continue;
        }
        let counted = event.action == crate::tracked::ABANDONED_ACTION
            && event.actor != WATCHDOG_ACTOR
            && same_session(event, session)
            && bound.newer(event.ts.epoch());
        if let Some(clause) = counted.then(|| counted_clause(event)).flatten() {
            run.push(ReachRefusal {
                pos,
                ts: event.ts.epoch(),
                clause: clause.to_owned(),
            });
        }
    }
    run
}

/// Whether the run is due against the pane's last activity second: among
/// the refusals strictly newer than `activity`, in journal order, three
/// consecutive ones span at most [`REACH_WINDOW_SECS`]. The answer is the
/// FULL run's length and its newest clause. `None` activity never books.
#[must_use]
pub fn reach_due(refusals: &[ReachRefusal], activity: Option<i64>) -> Option<(u32, String)> {
    let activity = activity?;
    let window: Vec<i64> = refusals
        .iter()
        .map(|refusal| refusal.ts)
        .filter(|ts| *ts > activity)
        .collect();
    let span = i64::try_from(REACH_WINDOW_SECS).unwrap_or(i64::MAX);
    let due = window.windows(REACH_THRESHOLD).any(|three| {
        let (low, high) = three.iter().fold((i64::MAX, i64::MIN), |(low, high), ts| {
            (low.min(*ts), high.max(*ts))
        });
        high.saturating_sub(low) <= span
    });
    let newest = refusals.last()?;
    due.then(|| {
        (
            u32::try_from(refusals.len()).unwrap_or(u32::MAX),
            newest.clause.clone(),
        )
    })
}

/// The summary of the booked row: the run's length `count` and its newest
/// clause.
#[must_use]
pub fn reach_summary(count: u32, newest: &str) -> String {
    format!(
        "{} — {REACH_THRESHOLD} refused deliveries within {}m, {count} since the last delivery \
         that landed; newest: {newest}",
        crate::events::SEAT_UNREACHABLE,
        REACH_WINDOW_SECS / 60
    )
}

/// Whether `event` carries the booked row's head: any `alert` that opens with
/// [`crate::events::SEAT_UNREACHABLE`], valid or not. The incumbent alert
/// fold skips every one of them.
#[must_use]
pub fn reach_head(event: &Event) -> bool {
    event.action == "alert"
        && event
            .summary
            .as_deref()
            .is_some_and(|summary| summary.starts_with(crate::events::SEAT_UNREACHABLE))
}

/// The position of the seat's standing booked row: the watchdog's routed
/// `alert` with the head whose `ref` is the current start key, after the cut
/// and after the newest landing of the current incarnation. No current start
/// key (none, damaged, a spawn after it, or a launch the meta no longer
/// records as `launch`) stands nothing.
#[must_use]
pub fn reach_stand(
    events: &[Event],
    session: SessionKey<'_>,
    slot: &str,
    agent: &str,
    launch: Option<&str>,
) -> Option<usize> {
    let cut = reach_cut(events, session, slot, agent)?;
    let start = cut.current(launch)?;
    let bound = Bound::of(Some(&cut), None);
    let mut stand = None;
    for (pos, event) in events.iter().enumerate().skip(cut.pos + 1) {
        if !event_is_addressed_to_in(event, session, slot, agent) {
            continue;
        }
        if reach_head(event) {
            if event.actor == WATCHDOG_ACTOR && event.reference.as_deref() == Some(start) {
                stand = Some(pos);
            }
        } else if bound.lands(event, pos, launch) || box_clear(event, Some(&cut), launch) {
            stand = None;
        }
    }
    stand
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::Timestamp;

    const SID: &str = "33333333-3333-4333-8333-333333333333";
    const LAUNCH: &str = "11111111-1111-4111-8111-111111111111";

    fn line(ts: i64, rest: &str) -> Event {
        Event::parse_line(&format!(
            r#"{{"ts":"{}",{rest}}}"#,
            Timestamp::from_epoch(ts)
        ))
        .expect("a fixture line")
    }

    fn refused(ts: i64, unverifiable: &str) -> Event {
        line(
            ts,
            &format!(
                r#""actor":"worker","actor_slot":"spawned.1","actor_session":"current","action":"delivery-abandoned","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","summary":"refused: {}; send: status?"{unverifiable}"#,
                REACH_COUNTED[0]
            ),
        )
    }

    #[test]
    fn a_refusal_with_an_unverifiable_member_does_not_count() {
        // The lead ruling: an unverifiable delivery neither clears nor counts,
        // also on a hand-edited row that joins the marker to a refusal.
        let start = line(
            100,
            &format!(
                r#""actor":"watchdog","action":"conversation-new","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","ref":"main:{LAUNCH}:700 - pending","summary":"lead start chose pending""#
            ),
        );
        let events = [
            start,
            refused(101, ""),
            refused(102, r#","unverifiable":"unparseable-input""#),
            refused(103, r#","unverifiable":"""#),
            refused(104, ""),
        ];
        let run = reach_refusals(
            &events,
            SessionKey::named("current"),
            "main",
            "lead",
            Some(0),
            Some(LAUNCH),
        );
        let times: Vec<i64> = run.iter().map(|refusal| refusal.ts).collect();
        assert_eq!(times, vec![101, 104]);
    }

    fn start() -> Event {
        line(
            100,
            &format!(
                r#""actor":"watchdog","action":"conversation-new","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","ref":"main:{LAUNCH}:700 - pending","summary":"lead start chose pending""#
            ),
        )
    }

    /// A record addressed to the seat: `actor` and `action` with the rest of
    /// its fields in `extra`.
    fn to_seat(ts: i64, actor: &str, action: &str, extra: &str) -> Event {
        line(
            ts,
            &format!(
                r#""actor":"{actor}","actor_slot":"spawned.1","actor_session":"current","action":"{action}","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}"{extra}"#
            ),
        )
    }

    fn run_around(middle: Event) -> Vec<i64> {
        let events = [
            start(),
            refused(101, ""),
            refused(102, ""),
            middle,
            refused(104, ""),
        ];
        reach_refusals(
            &events,
            SessionKey::named("current"),
            "main",
            "lead",
            Some(0),
            Some(LAUNCH),
        )
        .iter()
        .map(|refusal| refusal.ts)
        .collect()
    }

    #[test]
    fn a_peer_interrupt_ends_the_run_only_with_a_body() {
        let body = r#","summary":"stop","body_file":"/m/interrupt.txt""#;
        assert_eq!(
            run_around(to_seat(103, "worker", "interrupt", body)),
            vec![104],
            "an interrupt that carried a body landed"
        );
        for bodyless in [
            r#","summary":"stop""#,
            r#","summary":"stop","body_file":"""#,
        ] {
            assert_eq!(
                run_around(to_seat(103, "worker", "interrupt", bodyless)),
                vec![101, 102, 104],
                "an Escape alone delivered nothing: {bodyless}"
            );
        }
    }

    #[test]
    fn the_pre_paste_marker_blocks_only_its_own_watchdog_actions() {
        let marked = r#","summary":"Idle nudge; refused pre-paste: dead pane""#;
        assert_eq!(
            run_around(to_seat(103, "watchdog", NUDGE_ACTION, marked)),
            vec![104],
            "a nudge never writes the marker, so quoting it does not block its landing"
        );
        assert_eq!(
            run_around(to_seat(103, "watchdog", DONE_CHALLENGE_ACTION, marked)),
            vec![101, 102, 104],
            "a challenge refused before its paste painted nothing"
        );
        assert_eq!(
            run_around(to_seat(
                103,
                "watchdog",
                DONE_CHALLENGE_ACTION,
                r#","summary":"done challenge""#
            )),
            vec![104],
            "a confirmed challenge without the marker landed"
        );
    }

    #[test]
    fn a_refusal_before_the_cut_in_journal_order_never_joins_the_run() {
        // The row stands before the newest start but carries a later second:
        // the cut bounds the run by position as well as by time.
        let events = [
            refused(150, ""),
            start(),
            refused(101, ""),
            refused(102, ""),
        ];
        let run: Vec<i64> = reach_refusals(
            &events,
            SessionKey::named("current"),
            "main",
            "lead",
            Some(0),
            Some(LAUNCH),
        )
        .iter()
        .map(|refusal| refusal.ts)
        .collect();
        assert_eq!(run, vec![101, 102]);
    }

    #[test]
    fn a_peer_record_under_a_watchdog_delivery_name_does_not_land() {
        assert_eq!(
            run_around(to_seat(
                103,
                "worker",
                NUDGE_ACTION,
                r#","summary":"Idle nudge""#
            )),
            vec![101, 102, 104],
            "only the watchdog writes its own deliveries"
        );
        assert_eq!(
            run_around(to_seat(
                103,
                "watchdog",
                NUDGE_ACTION,
                r#","summary":"Idle nudge""#
            )),
            vec![104],
            "the same row from the watchdog landed"
        );
    }

    #[test]
    fn only_an_auto_reseat_notice_with_a_conversation_ref_lands() {
        let conversation = format!(r#","summary":"reseated","ref":"{LAUNCH}""#);
        assert_eq!(
            run_around(to_seat(
                103,
                "watchdog",
                AUTO_RESEAT_NOTICE_ACTION,
                &conversation
            )),
            vec![104],
            "the notice names the new conversation it reached"
        );
        assert_eq!(
            run_around(to_seat(
                103,
                "watchdog",
                AUTO_RESEAT_NOTICE_ACTION,
                r#","summary":"reseated","ref":"main""#
            )),
            vec![101, 102, 104],
            "a notice without a conversation proves nothing"
        );
        assert_eq!(
            run_around(to_seat(
                103,
                "watchdog",
                AUTO_RESEAT_NOTICE_ACTION,
                r#","summary":"reseated""#
            )),
            vec![101, 102, 104],
            "a notice with no ref proves nothing"
        );
        assert_eq!(
            run_around(to_seat(103, "watchdog", "reseat-attempt", &conversation)),
            vec![101, 102, 104],
            "a conversation ref lands only on the notice"
        );
    }
}
