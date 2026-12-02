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
//! `working` with an accepted deadline and no `retire` or `spawn` addressed
//! to the seat follows it. Tool starts, reseats, sends, asks, memos, pane
//! output and turns leave it standing. Its receipt is the first
//! [`DUE_ACTION`] record addressed to the seat AFTER the declaration in append
//! order. Identity is that position, never a timestamp or a deadline, so two
//! identical declarations in one second are two bounds.

use crate::events::{Event, SessionKey};
use crate::time::Timestamp;

use super::{accepted_bound, event_is_actor_in, event_is_addressed_to_in};

/// The watchdog's routed record that a quiet bound came due: written once, in
/// the first cycle at or after the bound, before the one wake is attempted.
pub const DUE_ACTION: &str = "quiet-expired";

/// The send helper action of the one wake at a quiet bound.
pub const WAKE_ACTION: &str = "quiet-wake";

/// One seat's current quiet bound, as [`quiet_bound`] folds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuietBound<'a> {
    /// The declaration's position in the journal, its identity.
    pub declared: usize,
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
}

/// The quiet bound of the seat at `slot` / `agent` in `session`, folded from
/// `events` in append order; `None` when the newest own declaration arms no
/// bound or a `retire` or `spawn` addressed to the seat follows it.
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
                        && event_is_addressed_to_in(later, session, slot, agent)
                })
                .map(|(position, _)| position);
            return Some(QuietBound {
                declared: at,
                until,
                reason: event.summary.as_deref().unwrap_or_default(),
                receipt,
            });
        }
        // A retire ends the seat and a spawn gives the slot a new one: either
        // after the declaration cancels the bound.
        if matches!(event.action.as_str(), "retire" | "spawn")
            && event_is_addressed_to_in(event, session, slot, agent)
        {
            return None;
        }
    }
    None
}

/// The summary of a [`DUE_ACTION`] record: the declaration's reason and, when
/// a condition held the wake, that condition. A held wake is spent all the same.
#[must_use]
pub fn due_summary(reason: &str, held: Option<&str>) -> String {
    match held {
        None => format!("quiet period over, one wake follows: {reason}"),
        Some(condition) => {
            format!("quiet period over, wake not sent ({condition}): {reason}")
        }
    }
}

/// The one wake's text.
#[must_use]
pub fn wake_text(reason: &str) -> String {
    format!(
        "[ae watchdog] Your quiet period (state working --until) is over. You declared: \
         {reason}. Check that job's log or exit file, then declare your state."
    )
}

#[cfg(test)]
mod tests {
    use super::{DUE_ACTION, accepted_bound, quiet_bound};
    use crate::events::{Event, SessionKey};

    const SID: &str = "11111111-1111-4111-8111-111111111111";

    fn events(lines: &[String]) -> Vec<Event> {
        lines
            .iter()
            .map(|line| Event::parse_line(line).unwrap_or_else(|why| panic!("{why:?}: {line}")))
            .collect()
    }

    fn bound(ts: &str, until: &str) -> String {
        format!(
            r#"{{"ts":"{ts}","actor":"lead","action":"state","ref":"working","summary":"job log x","quiet_until":"{until}","actor_slot":"main","actor_session":"s","actor_session_id":"{SID}"}}"#
        )
    }

    fn receipt(ts: &str) -> String {
        format!(
            r#"{{"ts":"{ts}","actor":"ae","action":"{DUE_ACTION}","target":"lead","target_slot":"main","target_session":"s","target_session_id":"{SID}","summary":"over"}}"#
        )
    }

    const T0: &str = "2026-08-26T12:00:00Z";
    const T1: &str = "2026-08-26T13:30:00Z";

    #[test]
    fn a_receipt_spends_only_the_declaration_before_it() {
        let key = SessionKey::new("s", SID);
        let one = events(&[bound(T0, T1), receipt(T1)]);
        let found = quiet_bound(&one, key, "main", "lead").expect("bound");
        assert_eq!((found.declared, found.receipt), (0, Some(1)));
        assert!(!found.holds(0) && !found.due(i64::MAX));
        let two = events(&[bound(T0, T1), receipt(T1), bound(T0, T1)]);
        let found = quiet_bound(&two, key, "main", "lead").expect("bound");
        assert_eq!((found.declared, found.receipt), (2, None));
        let at = found.until.epoch();
        assert!(found.holds(at - 1) && !found.holds(at));
        assert!(!found.due(at - 1) && found.due(at));
    }

    #[test]
    fn a_retire_or_spawn_after_the_declaration_cancels_and_before_it_does_not() {
        let key = SessionKey::new("s", SID);
        for action in ["retire", "spawn"] {
            let line = format!(
                r#"{{"ts":"{T0}","actor":"o","action":"{action}","target":"lead","target_slot":"main","target_session":"s","target_session_id":"{SID}"}}"#
            );
            let after = events(&[bound(T0, T1), line.clone()]);
            assert_eq!(quiet_bound(&after, key, "main", "lead"), None, "{action}");
            let before = events(&[line, bound(T0, T1)]);
            assert!(
                quiet_bound(&before, key, "main", "lead").is_some(),
                "{action}"
            );
        }
    }

    #[test]
    fn only_a_working_state_arms() {
        let done = Event::parse_line(&format!(
            r#"{{"ts":"{T0}","actor":"lead","action":"state","ref":"done","quiet_until":"{T1}"}}"#
        ))
        .expect("record");
        assert_eq!(accepted_bound(&done), None);
        let key = SessionKey::new("s", SID);
        let later = events(&[
            bound(T0, T1),
            format!(r#"{{"ts":"{T0}","actor":"lead","action":"done"}}"#),
        ]);
        assert_eq!(quiet_bound(&later, key, "main", "lead"), None);
    }
}
