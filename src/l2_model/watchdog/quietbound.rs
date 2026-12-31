//! The `state working --until` quiet period, read from the journal (#225 F6).
//!
//! A seat that declares `working --until <duration>` for its own running job
//! asks for no idle nudge until the bound and for exactly one wake at it. The
//! journal is the whole record: the declaration carries its absolute deadline
//! ([`crate::events::QUIET_UNTIL`]), and the watchdog's routed
//! [`DUE_ACTION`] record spends it. A restarted watchdog therefore reads the
//! same bound and the same spent wake, and an older core, which keeps the
//! `quiet_until` member outside its known keys, reads the plain `working`
//! state it always read.
//!
//! [`quiet_bound`] is the ONE fold. The bound is the seat's NEWEST own
//! declaration (any state, bare `done` included) when that declaration is
//! `working` with an accepted deadline and no `retire` of the seat or `spawn`
//! into it follows. Tool starts, reseats, sends, asks, memos, pane output and
//! turns leave it standing. Its receipt is the first [`DUE_ACTION`] record
//! the watchdog addressed to the seat AFTER the declaration in append order.
//! Identity is that position, never a timestamp or a deadline, so two
//! identical declarations in one second are two bounds. A writer that acts on
//! a fold read earlier compares the whole [`Witness`] instead, so a journal
//! rewritten in place cannot pass a different declaration off as the same.

use crate::events::{Event, SessionKey};
use crate::time::Timestamp;

use super::{WATCHDOG_ACTOR, accepted_bound, event_is_actor_in, event_is_addressed_to_in};

/// The watchdog's routed record that a quiet bound came due: written once, in
/// the first cycle at or after the bound, before the one wake is attempted.
pub const DUE_ACTION: &str = "quiet-expired";

/// The send helper action of the one wake at a quiet bound.
pub const WAKE_ACTION: &str = "quiet-wake";

/// The watchdog's routed record that a wake the settle held was not sent at
/// its release, because a condition held the seat then. It spends the wake and
/// paints nothing.
pub const HELD_ACTION: &str = "quiet-wake-held";

/// The constant opener of the wake text, which the footprint filter strips.
pub const WAKE_OPEN: &str = "Quiet period over: you declared working until ";

/// The constant close of the wake text.
pub const WAKE_CLOSE: &str = "\". Check your job's log or exit file and declare your state.";

/// The most reason characters a receipt or the wake quotes.
pub const REASON_CLIP: usize = 120;

/// What identifies one declaration to a writer that acts on an earlier read:
/// its journal position, its timestamp, its deadline and its reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Witness {
    /// The declaration's position in the journal.
    pub declared: usize,
    /// The declaration's `ts`.
    pub declared_ts: Timestamp,
    /// The accepted absolute deadline.
    pub until: Timestamp,
    /// The declaration's reason.
    pub reason: String,
}

/// One seat's current quiet bound, as [`quiet_bound`] folds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuietBound<'a> {
    /// The declaration's position in the journal, its identity.
    pub declared: usize,
    /// The declaration's `ts`.
    pub declared_ts: Timestamp,
    /// The accepted absolute deadline.
    pub until: Timestamp,
    /// The declaration's reason: the job and its log or exit file.
    pub reason: &'a str,
    /// The position of the [`DUE_ACTION`] record that spent it, if any.
    pub receipt: Option<usize>,
}

impl QuietBound<'_> {
    /// Whether the bound withholds the routine idle nudge at `now`.
    #[must_use]
    pub const fn holds(&self, now: i64) -> bool {
        self.receipt.is_none() && now < self.until.epoch()
    }

    /// Whether the bound is due at `now` and not yet spent.
    #[must_use]
    pub const fn due(&self, now: i64) -> bool {
        self.receipt.is_none() && now >= self.until.epoch()
    }

    /// The declaration's whole identity, owned.
    #[must_use]
    pub fn witness(&self) -> Witness {
        Witness {
            declared: self.declared,
            declared_ts: self.declared_ts,
            until: self.until,
            reason: self.reason.to_owned(),
        }
    }

    /// Whether this bound is the declaration `witness` names: the same
    /// position, timestamp, deadline and reason.
    #[must_use]
    pub fn is(&self, witness: &Witness) -> bool {
        self.declared == witness.declared
            && self.declared_ts == witness.declared_ts
            && self.until == witness.until
            && self.reason == witness.reason
    }
}

/// Whether `event` ends the seat at `slot` / `agent`, gives its slot a new seat
/// or starts it again: a `retire` addressed to it, or in the retire writer's own
/// shape (the slot with no session key at all) naming its slot; a `spawn`
/// addressed to it (the spawn writer names the new seat, keyless); or a start
/// row of the seat, since the job it waited on ended with the earlier process. A
/// retire that carries any session key is judged by its route alone, so one for
/// another session, or a malformed route, cancels nothing here.
fn cancels(event: &Event, session: SessionKey<'_>, slot: &str, agent: &str) -> bool {
    match event.action.as_str() {
        "retire" => {
            let slot_only = !event.target_session.is_present()
                && !event.target_session_id.is_present()
                && event.target_slot.value() == Some(slot);
            slot_only || event_is_addressed_to_in(event, session, slot, agent)
        }
        "spawn" => event_is_addressed_to_in(event, session, slot, agent),
        _ => crate::conversation::start_row(event, session, slot, agent),
    }
}

/// The quiet bound of the seat at `slot` / `agent` in `session`, folded from
/// `events` in append order; `None` when the newest own declaration arms no
/// bound or a retire or spawn of the seat follows it.
#[must_use]
pub fn quiet_bound<'a>(
    events: &'a [Event],
    session: SessionKey<'_>,
    slot: &str,
    agent: &str,
) -> Option<QuietBound<'a>> {
    for (at, event) in events.iter().enumerate().rev() {
        if event.declared_state().is_some() && event_is_actor_in(event, session, slot, agent) {
            let until = accepted_bound(event)?;
            let receipt = events
                .iter()
                .enumerate()
                .skip(at.saturating_add(1))
                .find(|(_, later)| {
                    later.action == DUE_ACTION
                        && later.actor == WATCHDOG_ACTOR
                        && event_is_addressed_to_in(later, session, slot, agent)
                })
                .map(|(position, _)| position);
            return Some(QuietBound {
                declared: at,
                declared_ts: event.ts,
                until,
                reason: event.summary.as_deref().unwrap_or_default(),
                receipt,
            });
        }
        if cancels(event, session, slot, agent) {
            return None;
        }
    }
    None
}

/// `HH:MMZ` of `ts`, the clock a seat reads its bound by.
#[must_use]
pub fn until_clock(ts: Timestamp) -> String {
    let text = ts.to_string();
    format!("{}Z", text.get(11..16).unwrap_or_default())
}

/// The reason as a receipt or the wake quotes it: one line of at most
/// [`REASON_CLIP`] characters, every control character a space, so a
/// hand-edited summary cannot widen or split the watchdog's footprint.
#[must_use]
pub fn clipped_reason(reason: &str) -> String {
    reason
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(REASON_CLIP)
        .collect()
}

/// The summary of a [`DUE_ACTION`] record: the deadline, the clipped reason
/// and, when a condition held the wake, that condition. A held wake is spent
/// all the same.
#[must_use]
pub fn due_summary(until: Timestamp, reason: &str, held: Option<&str>) -> String {
    let base = format!("working until {until} expired: {}", clipped_reason(reason));
    match held {
        None => base,
        Some(condition) => format!("{base}; not pasted: {condition}"),
    }
}

/// The summary of a [`HELD_ACTION`] record.
#[must_use]
pub fn held_summary(until: Timestamp, reason: &str, condition: &str) -> String {
    format!(
        "working until {until} expired: {}; not pasted at release: {condition}",
        clipped_reason(reason)
    )
}

/// The one wake's text: [`WAKE_OPEN`], the bound's clock, the clipped reason,
/// [`WAKE_CLOSE`].
#[must_use]
pub fn wake_text(until: Timestamp, reason: &str) -> String {
    format!(
        "{WAKE_OPEN}{}: \"{}{WAKE_CLOSE}",
        until_clock(until),
        clipped_reason(reason)
    )
}

/// Whether `line` is the delivered wake as an unornamented pane shows it:
/// the constant opener, a clock, the quoted reason and the constant close.
#[must_use]
pub fn is_wake_line(line: &str) -> bool {
    let body = line.trim_end();
    let Some(rest) = body.strip_prefix(WAKE_OPEN) else {
        return false;
    };
    let Some((clock, quoted)) = rest.split_at_checked(6) else {
        return false;
    };
    let clock = clock.as_bytes();
    let clock_ok = clock.len() == 6
        && clock[0].is_ascii_digit()
        && clock[1].is_ascii_digit()
        && clock[2] == b':'
        && clock[3].is_ascii_digit()
        && clock[4].is_ascii_digit()
        && clock[5] == b'Z';
    clock_ok
        && quoted
            .strip_prefix(": \"")
            .and_then(|tail| tail.strip_suffix(WAKE_CLOSE))
            .is_some_and(|reason| reason.chars().count() <= REASON_CLIP)
}

#[cfg(test)]
mod tests {
    use super::{
        DUE_ACTION, REASON_CLIP, Witness, accepted_bound, clipped_reason, is_wake_line,
        quiet_bound, wake_text,
    };
    use crate::events::{Event, SessionKey};
    use crate::time::Timestamp;
    use crate::tracked::EventFields;

    const SID: &str = "11111111-1111-4111-8111-111111111111";
    const T0: &str = "2026-08-26T12:00:00Z";
    const T1: &str = "2026-08-26T13:30:00Z";

    fn events(lines: &[String]) -> Vec<Event> {
        lines
            .iter()
            .map(|line| {
                Event::parse_line(line.trim_end()).unwrap_or_else(|why| panic!("{why:?}: {line}"))
            })
            .collect()
    }

    fn bound(ts: &str, until: &str) -> String {
        format!(
            r#"{{"ts":"{ts}","actor":"lead","action":"state","ref":"working","summary":"job log x","quiet_until":"{until}","actor_slot":"main","actor_session":"s","actor_session_id":"{SID}"}}"#
        )
    }

    fn receipt(actor: &str) -> String {
        format!(
            r#"{{"ts":"{T1}","actor":"{actor}","action":"{DUE_ACTION}","target":"lead","target_slot":"main","target_session":"s","target_session_id":"{SID}","summary":"over"}}"#
        )
    }

    fn key() -> SessionKey<'static> {
        SessionKey::new("s", SID)
    }

    #[test]
    fn a_watchdog_receipt_spends_only_the_declaration_before_it() {
        let one = events(&[bound(T0, T1), receipt("watchdog")]);
        let found = quiet_bound(&one, key(), "main", "lead").expect("bound");
        assert_eq!((found.declared, found.receipt), (0, Some(1)));
        assert!(!found.holds(0) && !found.due(i64::MAX));
        let two = events(&[bound(T0, T1), receipt("watchdog"), bound(T0, T1)]);
        let found = quiet_bound(&two, key(), "main", "lead").expect("bound");
        assert_eq!((found.declared, found.receipt), (2, None));
        let at = found.until.epoch();
        assert!(found.holds(at - 1) && !found.holds(at));
        assert!(!found.due(at - 1) && found.due(at));
    }

    #[test]
    fn a_receipt_from_any_other_actor_spends_nothing() {
        for actor in ["ae", "lead", "another"] {
            let forged = events(&[bound(T0, T1), receipt(actor)]);
            let found = quiet_bound(&forged, key(), "main", "lead").expect("bound");
            assert_eq!(found.receipt, None, "{actor} cannot spend the wake");
        }
    }

    #[test]
    fn the_witness_names_position_ts_deadline_and_reason() {
        let one = events(&[bound(T0, T1)]);
        let found = quiet_bound(&one, key(), "main", "lead").expect("bound");
        let witness = found.witness();
        assert!(found.is(&witness));
        let ts = Timestamp::parse("2026-08-26T12:00:01Z").expect("ts");
        for other in [
            Witness {
                declared: 1,
                ..witness.clone()
            },
            Witness {
                declared_ts: ts,
                ..witness.clone()
            },
            Witness {
                until: ts,
                ..witness.clone()
            },
            Witness {
                reason: "another job".to_owned(),
                ..witness.clone()
            },
        ] {
            assert!(!found.is(&other), "{other:?}");
        }
    }

    /// The real writers' shapes: `spawn` names the new seat keyless; `retire`
    /// names the seat and its slot and no session.
    #[test]
    fn product_shaped_retire_and_spawn_cancel_a_keyless_declaration() {
        let declared = format!(
            r#"{{"ts":"{T0}","actor":"runner","action":"state","ref":"working","summary":"job log x","quiet_until":"{T1}"}}"#
        );
        let at = Timestamp::parse(T0).expect("ts");
        let spawn = EventFields::new(at, "lead", "spawn", "runner", "", "", "", "", "", "go", "");
        let spawn = crate::tracked::event_line_with(&spawn, "", &[("birth", "b")]);
        let retire = EventFields::new(
            at,
            "lead",
            "retire",
            "runner",
            "",
            "",
            "",
            "spawned.1",
            "",
            "",
            "",
        );
        let retire = crate::tracked::event_line_with(&retire, "", &[]);
        let keyless = SessionKey::new("s", SID);
        let alone = events(std::slice::from_ref(&declared));
        assert!(quiet_bound(&alone, keyless, "spawned.1", "runner").is_some());
        for (writer, line) in [("spawn", spawn), ("retire", retire)] {
            let after = events(&[declared.clone(), line.clone()]);
            assert_eq!(
                quiet_bound(&after, keyless, "spawned.1", "runner"),
                None,
                "{writer} cancels"
            );
            let before = events(&[line, declared.clone()]);
            assert!(
                quiet_bound(&before, keyless, "spawned.1", "runner").is_some(),
                "{writer} before the declaration does not"
            );
        }
    }

    #[test]
    fn a_routed_retire_or_spawn_after_the_declaration_cancels() {
        for action in ["retire", "spawn"] {
            let line = format!(
                r#"{{"ts":"{T0}","actor":"o","action":"{action}","target":"lead","target_slot":"main","target_session":"s","target_session_id":"{SID}"}}"#
            );
            let after = events(&[bound(T0, T1), line.clone()]);
            assert_eq!(quiet_bound(&after, key(), "main", "lead"), None, "{action}");
            let before = events(&[line, bound(T0, T1)]);
            assert!(
                quiet_bound(&before, key(), "main", "lead").is_some(),
                "{action}"
            );
        }
    }

    /// The slot-only fallback is the retire writer's shape alone: a retire of
    /// the same slot routed to another session id, or with a malformed route,
    /// leaves the bound standing.
    #[test]
    fn a_same_slot_retire_routed_elsewhere_or_malformed_cancels_nothing() {
        const OTHER: &str = "22222222-2222-4222-8222-222222222222";
        for route in [
            format!(r#","target_session":"s","target_session_id":"{OTHER}""#),
            format!(r#","target_session":"t","target_session_id":"{OTHER}""#),
            r#","target_session":"t""#.to_owned(),
            format!(r#","target_session_id":"{OTHER}""#),
            r#","target_session":"""#.to_owned(),
            r#","target_session_id":"""#.to_owned(),
        ] {
            let retire = format!(
                r#"{{"ts":"{T0}","actor":"o","action":"retire","target":"lead","target_slot":"main"{route}}}"#
            );
            let after = events(&[bound(T0, T1), retire]);
            assert!(
                quiet_bound(&after, key(), "main", "lead").is_some(),
                "{route} cancels nothing"
            );
        }
        let legacy = format!(
            r#"{{"ts":"{T0}","actor":"o","action":"retire","target":"lead","target_slot":"main"}}"#
        );
        let after = events(&[bound(T0, T1), legacy]);
        assert_eq!(quiet_bound(&after, key(), "main", "lead"), None);
    }

    #[test]
    fn only_a_working_state_arms() {
        let done = Event::parse_line(&format!(
            r#"{{"ts":"{T0}","actor":"lead","action":"state","ref":"done","quiet_until":"{T1}"}}"#
        ))
        .expect("record");
        assert_eq!(accepted_bound(&done), None);
        let later = events(&[
            bound(T0, T1),
            format!(r#"{{"ts":"{T0}","actor":"lead","action":"done"}}"#),
        ]);
        assert_eq!(quiet_bound(&later, key(), "main", "lead"), None);
    }

    #[test]
    fn the_wake_is_one_bounded_line_the_filter_knows() {
        let until = Timestamp::parse(T1).expect("ts");
        let text = wake_text(until, "job\nlog x");
        assert!(!text.contains('\n'), "{text}");
        assert!(is_wake_line(&text), "{text}");
        let long = "x".repeat(REASON_CLIP * 3);
        let text = wake_text(until, &long);
        assert!(is_wake_line(&text));
        assert_eq!(clipped_reason(&long).chars().count(), REASON_CLIP);
        for prose in [
            "Quiet period over: you declared working until lunch, then left.",
            "Quiet period over: you declared working until 13:30Z: \"job\". Then stop.",
            &format!("{} trailing", wake_text(until, "job")),
        ] {
            assert!(!is_wake_line(prose), "{prose}");
        }
    }

    #[test]
    fn a_wake_with_any_malformed_clock_byte_is_not_a_wake_line() {
        let until = Timestamp::parse(T1).expect("ts");
        let text = wake_text(until, "job");
        assert_eq!(text.matches("13:30Z").count(), 1, "{text}");
        for clock in ["x3:30Z", "1x:30Z", "13x30Z", "13:x0Z", "13:3xZ", "13:30X"] {
            let bad = text.replacen("13:30Z", clock, 1);
            assert!(!is_wake_line(&bad), "{bad}");
        }
    }
}
