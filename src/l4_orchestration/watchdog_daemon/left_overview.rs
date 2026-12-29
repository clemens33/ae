//! A fleet overview whose paste was left in the composer: the key its send row
//! and its note share, and what the journal says of it on every route.

use super::{ACTOR, Acting, Cycle, Event, Journal, OverviewReading, Timestamp, tracked};
use crate::events::overview_hash;
use crate::watchdog::{AUTO_RESEAT_NOTICE_ACTION, AUTO_RESEAT_RECOVER_ACTION, SWEEP_NUDGE_ACTION};
use std::cmp::Ordering;
use std::io::Write;

/// The key of one paste of `overview`: what it shows, and which paste it is.
pub(super) fn mint(overview: &OverviewReading) -> String {
    use std::hash::{BuildHasher, RandomState};

    let entropy = RandomState::new().hash_one(std::process::id());
    let occurrence = tracked::request_id("ov", Timestamp::now(), entropy);
    format!("{}:{occurrence}", overview.hash)
}

impl OverviewReading {
    /// The send helper journals before the watchdog books, sometimes a second earlier.
    pub(super) fn verified(&self, events: &[Event]) -> Option<i64> {
        let last = self.checkpoint.last_delivered_at?;
        let routes = [SWEEP_NUDGE_ACTION, AUTO_RESEAT_NOTICE_ACTION];
        let at = events.iter().rposition(|row| {
            row.actor == ACTOR && (row.action == SWEEP_NUDGE_ACTION || row.overview.is_some())
        })?;
        let row = &events[at];
        (routes.contains(&row.action.as_str())
            && row.ts.epoch() <= last
            && overview_hash(row_key(row)?)? == self.checkpoint.hash.as_deref()?
            && row.unverifiable.is_none()
            && row.summary.is_some()
            && (unconfirmed(row).is_none()
                || recovered(&events[..at], row, &events[at + 1..], last)))
        .then_some(last)
    }
}

/// Recovery reopens this name under the current session after a live rename.
fn body_name(row: &Event) -> Option<&std::ffi::OsStr> {
    std::path::Path::new(row.body_file.as_deref()?).file_name()
}

/// Recovery submits the original paste without booking again. Its two rows
/// name the same stored body, published once per paste. Only the original
/// carries the overview occurrence. Never search behind a newer overview.
fn recovered(before: &[Event], paste: &Event, after: &[Event], last: i64) -> bool {
    let Some(name) = body_name(paste) else {
        return false;
    };
    if paste.action != AUTO_RESEAT_NOTICE_ACTION
        || paste.target.is_none()
        || paste.reference.is_none()
        || before
            .iter()
            .any(|row| row.overview == paste.overview || body_name(row) == Some(name))
    {
        return false;
    }
    // A competing notice of this launch breaks the chain even if its body
    // differs. A different launch cannot use this paste's body as evidence.
    let mut rows = after.iter().filter(|row| {
        row.overview == paste.overview
            || body_name(row) == Some(name)
            || (row.actor == ACTOR
                && row.target == paste.target
                && row.reference == paste.reference
                && matches!(
                    row.action.as_str(),
                    AUTO_RESEAT_RECOVER_ACTION | AUTO_RESEAT_NOTICE_ACTION
                ))
    });
    let (Some(spent), Some(landed), None) = (rows.next(), rows.next(), rows.next()) else {
        return false;
    };
    let Some(summary) = landed.summary.as_deref() else {
        return false;
    };
    let matches_paste = |row: &Event| {
        row.actor == ACTOR
            && row.target == paste.target
            && row.reference == paste.reference
            && body_name(row) == Some(name)
            && row.overview.is_none()
            && row.unverifiable.is_none()
    };
    matches_paste(spent)
        && matches_paste(landed)
        && spent.action == AUTO_RESEAT_RECOVER_ACTION
        && landed.action == AUTO_RESEAT_NOTICE_ACTION
        && spent.ts.epoch() >= last
        && spent.ts == landed.ts
        && !summary.starts_with(tracked::UNPROVED_SUMMARY_PREFIX)
        && !tracked::summary_is_unconfirmed(Some(summary))
        && paste
            .summary
            .as_deref()
            .and_then(|text| text.strip_prefix(tracked::UNCONFIRMED_SUMMARY_PREFIX))
            == Some(summary)
}

const NOTE_PREFIX: &str = "overview-unconfirmed:";

/// The key of the overview the watchdog's send row `event` carried.
fn row_key(event: &Event) -> Option<&str> {
    (event.actor == ACTOR)
        .then_some(event.overview.as_deref())
        .flatten()
}

/// [`row_key`] of a row that left its paste unconfirmed.
fn unconfirmed(event: &Event) -> Option<&str> {
    row_key(event).filter(|_| tracked::summary_is_unconfirmed(event.summary.as_deref()))
}

/// The key the note `event` was told under.
fn note(event: &Event) -> Option<&str> {
    super::told_of(event)?.strip_prefix(NOTE_PREFIX)
}

/// The paste `event` stands for: its own row's, or a note's whose row is
/// missing. A note of a journaled paste says nothing of when that paste was.
fn paste_key<'a>(events: &[Event], event: &'a Event) -> Option<&'a str> {
    let rowless = |key: &&str| !events.iter().any(|row| row_key(row) == Some(*key));
    row_key(event).or_else(|| note(event).filter(rowless))
}

/// Whether a paste of this very overview was left to the human and no overview
/// has been booked since: it is never pasted again, alone or joined.
///
/// A booking is stamped with its own row's second or later. Within that second
/// the journal's order decides, so that a paste after the booked one counts and
/// one before it does not.
pub(super) fn left_to_human(events: &[Event], overview: &OverviewReading) -> bool {
    let hash_at = |event| paste_key(events, event).and_then(overview_hash);
    let booked = |from: usize, event: &Event| {
        let (Some(last), Some(hash)) = (
            overview.checkpoint.last_delivered_at,
            overview.checkpoint.hash.as_deref(),
        ) else {
            return false;
        };
        let mut since = events.iter().skip(from);
        match event.ts.epoch().cmp(&last) {
            Ordering::Less => true,
            Ordering::Greater => false,
            Ordering::Equal => {
                since.any(|row| row.ts.epoch() == last && hash_at(row) == Some(hash))
            }
        }
    };
    events.iter().enumerate().any(|(at, event)| {
        let left = unconfirmed(event).is_some() || row_key(event).is_none();
        left && hash_at(event) == Some(overview.hash.as_str()) && !booked(at, event)
    })
}

/// The keys of the overviews left in the composer whose note is still owed.
fn owed(events: &[Event]) -> Vec<&str> {
    events
        .iter()
        .filter(|event| event.action == SWEEP_NUDGE_ACTION)
        .filter_map(unconfirmed)
        .filter(|key| !events.iter().any(|event| note(event) == Some(*key)))
        .collect()
}

impl Cycle<'_> {
    /// Tell the human that the overview pasted as `key` waits in a composer ae
    /// may not submit ([`crate::send::STAGED_MARKER`]).
    pub(super) fn tell_left_overview(
        &self,
        on: &Acting<'_>,
        key: &str,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        Journal {
            meta_dir: self.meta_dir,
            session: self.session,
        }
        .tell_once(
            &format!("{NOTE_PREFIX}{key}"),
            &format!(
                "The submit of the fleet overview for {} is unconfirmed: pane {} may still hold its text, alone or with other text. Check the pane: edit the text and press Enter to send it, or clear it (Ctrl-U).",
                on.agent, on.pane
            ),
            err,
        )
    }

    /// Every note a journaled paste still owes: its append failed, or a stop
    /// came first.
    pub(super) fn tell_owed_overviews(
        &self,
        on: &Acting<'_>,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        for key in owed(on.events) {
            self.tell_left_overview(on, key, err)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Journal, NOTE_PREFIX, OverviewReading, left_to_human, mint, owed};
    use crate::events::{Event, overview_hash};

    const HASH: &str = "0123456789abcdef0123456789abcdef";

    fn row(at: i64, action: &str, rest: &str) -> Event {
        let ts = crate::time::Timestamp::from_epoch(at);
        let line = format!(r#"{{"ts":"{ts}","actor":"watchdog","action":"{action}"{rest}}}"#);
        Event::parse_line(&line).expect("a readable row")
    }

    fn paste(at: i64, action: &str, summary: &str, occurrence: &str) -> Event {
        let rest = format!(
            r#","target":"orchestrator","summary":"{summary}","overview":"{HASH}:{occurrence}""#
        );
        row(at, action, &rest)
    }

    fn told(at: i64, occurrence: &str) -> Event {
        let rest = format!(r#","ref":"{NOTE_PREFIX}{HASH}:{occurrence}","summary":"check it""#);
        row(at, "chat", &rest)
    }

    fn reading(hash: &str, last: Option<i64>) -> OverviewReading {
        OverviewReading {
            rendered: String::new(),
            hash: hash.to_owned(),
            checkpoint: crate::watchdog_state::OverviewCheckpoint {
                hash: last.map(|_| "e".repeat(32)),
                outstanding_since: None,
                last_delivered_at: last,
            },
            standing: None,
        }
    }

    #[test]
    fn chatlag_a_left_overview_is_known_by_its_hash_on_either_route_since_the_last_booking() {
        let proofless = "[unconfirmed] [unproved] fleet overview changed";
        for action in ["sweep-nudge", "auto-reseat-notice"] {
            let events = [paste(10, action, proofless, "ov-1")];
            assert!(left_to_human(&events, &reading(HASH, None)), "{action}");
            assert!(left_to_human(&events, &reading(HASH, Some(9))), "{action}");
            assert!(!left_to_human(&events, &booked(HASH, 10)), "{action}");
            let other = "f".repeat(32);
            assert!(!left_to_human(&events, &reading(&other, None)), "{action}");
        }
        assert!(left_to_human(&[told(10, "ov-1")], &reading(HASH, Some(9))));
        let landed = [paste(10, "sweep-nudge", "fleet overview changed", "ov-1")];
        assert!(!left_to_human(&landed, &reading(HASH, None)));
        let legacy = row(10, "sweep-nudge", r#","summary":"[unconfirmed] old""#);
        assert!(!left_to_human(&[legacy], &reading(HASH, None)));
    }

    fn booked(hash: &str, last: i64) -> OverviewReading {
        let mut reading = reading(HASH, Some(last));
        reading.checkpoint.hash = Some(hash.to_owned());
        reading
    }

    #[test]
    fn chatlag_the_journal_order_settles_the_second_of_a_booking() {
        let other = "f".repeat(32);
        let left = paste(10, "sweep-nudge", "[unconfirmed] changed", "ov-1");
        let rest = format!(r#","summary":"changed","overview":"{other}:ov-2""#);
        let next = row(10, "sweep-nudge", &rest);
        // The other overview was booked first: this one is still the human's.
        let after = [next.clone(), left.clone()];
        assert!(left_to_human(&after, &booked(&other, 10)));
        // This one first, then the other: this one may come due again.
        let before = [left.clone(), next.clone()];
        assert!(!left_to_human(&before, &booked(&other, 10)));
        // Its note came late, after the other's booking.
        let late = [left.clone(), next.clone(), told(30, "ov-1")];
        assert!(!left_to_human(&late, &booked(&other, 20)));
        // A note of the booked one, told in that second after the other paste.
        let key = format!("{other}:ov-2");
        let mut noted = vec![next.clone(), left.clone()];
        let rest = format!(r#","ref":"{NOTE_PREFIX}{key}","summary":"check it""#);
        noted.push(row(10, "chat", &rest));
        assert!(left_to_human(&noted, &booked(&other, 10)));
        // A note whose own row was never written stands for the paste.
        let alone = [next, told(30, "ov-9")];
        assert!(left_to_human(&alone, &booked(&other, 20)));
    }

    #[test]
    fn chatlag_every_left_overview_owes_its_own_note_until_it_is_told() {
        let left = |occurrence| paste(10, "sweep-nudge", "[unconfirmed] changed", occurrence);
        let landed = paste(20, "sweep-nudge", "changed", "ov-3");
        let joined = paste(30, "auto-reseat-notice", "[unconfirmed] moved", "ov-4");
        let legacy = row(5, "sweep-nudge", r#","summary":"[unconfirmed] old""#);
        let key = |occurrence: &str| format!("{HASH}:{occurrence}");
        let mut events = vec![legacy, left("ov-1"), left("ov-2"), landed, joined];
        assert_eq!(owed(&events), [key("ov-1"), key("ov-2")]);
        events.push(told(40, "ov-2"));
        assert_eq!(owed(&events), [key("ov-1")]);
        events.push(told(41, "ov-1"));
        assert!(owed(&events).is_empty());
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test writes and reads its isolated event ledger"
    )]
    fn chatlag_two_watchdogs_with_one_debt_write_one_note() {
        let dir = std::env::temp_dir().join(format!("ae-left-overview-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the isolated state directory");
        let journal = Journal {
            meta_dir: &dir,
            session: "orchestrator",
        };
        let mut err = Vec::new();
        for (reference, rows) in [("first", 1), ("first", 1), ("second", 2)] {
            let reference = format!("{NOTE_PREFIX}{HASH}:{reference}");
            journal
                .tell_once(&reference, "check it", &mut err)
                .expect("told");
            let text = std::fs::read_to_string(dir.join("events.jsonl")).expect("the journal");
            assert_eq!(text.lines().count(), rows, "{text}");
        }
        assert!(err.is_empty(), "{}", String::from_utf8_lossy(&err));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chatlag_a_minted_key_reads_back_as_its_overview() {
        assert_eq!(overview_hash(&mint(&reading(HASH, None))), Some(HASH));
    }

    #[test]
    fn orchpulse_a_left_change_turn_is_known_by_the_hash_it_was_pasted_under() {
        use crate::pulse::{SeatKind, Sighting};
        use std::collections::BTreeSet;

        let item =
            crate::pulse::seat("alpha", "lead", SeatKind::Blocked, "why").expect("a seat item");
        let first: BTreeSet<String> = [item].into_iter().collect();
        let pasted = crate::pulse::turn_hash(HASH, &first);
        assert_ne!(pasted, HASH);
        let rest = format!(
            r#","target":"orchestrator","summary":"[unconfirmed] [unproved] fleet overview changed","overview":"{pasted}:ov-1""#
        );
        let events = [row(10, "sweep-nudge", &rest)];
        let plain = reading(HASH, None);

        // The set it told is read again: the paste is the change turn's form.
        let settled = Sighting {
            told: Some(first.clone()),
            now: first.clone(),
            retired: BTreeSet::new(),
        };
        let left = plain
            .left_form(&events, Some(&settled))
            .expect("left under its turn hash");
        assert_eq!(left.hash, pasted);

        // A newer set is pending: the plain form still reflects the set told.
        let newer = Sighting {
            told: Some(first),
            now: BTreeSet::new(),
            retired: BTreeSet::new(),
        };
        assert!(newer.pending());
        let left = plain
            .left_form(&events, Some(&newer))
            .expect("left under the plain form");
        assert_eq!(left.hash, pasted);

        // Without a pulse the bare fleet hash is not that paste.
        assert!(plain.left_form(&events, None).is_none());
    }

    /// An older overview, a paste joined in `old`, its one Enter and its receipt
    /// in `folder`, then the turn of the next launch.
    fn recovery(folder: &str) -> Vec<Event> {
        let leg = |at: i64, action: &str, launch: &str, place: &str, said: &str| {
            let body = format!("/{place}/messages/{launch}.auto-reseat-notice.0a1b2c.txt");
            let seat = format!(r#","target":"orchestrator","ref":"{launch}","body_file":"{body}""#);
            row(at, action, &format!(r#"{seat},"summary":"{said}""#))
        };
        let joined = format!(r#"[unconfirmed] moved","overview":"{HASH}:ov-1"#);
        vec![
            paste(5, "sweep-nudge", "changed", "ov-0"),
            leg(10, "auto-reseat-notice", "l-1", "old", &joined),
            leg(12, "auto-reseat-recover", "l-1", folder, "one Enter"),
            leg(12, "auto-reseat-notice", "l-1", folder, "moved"),
            leg(20, "auto-reseat-notice", "l-2", folder, "moved"),
        ]
    }

    #[test]
    fn joinproof_the_receipt_of_a_recovered_paste_proves_its_overview() {
        assert_eq!(booked(HASH, 11).verified(&recovery("old")), Some(11));
    }

    #[test]
    fn joinproof_a_session_renamed_before_the_recovery_keeps_that_proof() {
        assert_eq!(booked(HASH, 11).verified(&recovery("new")), Some(11));
    }

    #[test]
    fn joinproof_a_recovery_with_one_wrong_link_proves_nothing() {
        type Edit = fn(&mut Vec<Event>);
        let wrong: [(&str, Edit); 12] = [
            ("no spend", |r| drop(r.remove(2))),
            ("no receipt", |r| drop(r.remove(3))),
            ("wrong order", |r| r.swap(2, 3)),
            ("two receipts", |r| r.insert(4, r[3].clone())),
            ("two turns", |r| r[4].reference = Some("l-1".to_owned())),
            ("unverifiable", |r| r[3].unverifiable = Some("x".to_owned())),
            ("another text", |r| r[3].summary = Some("stayed".to_owned())),
            ("another actor", |r| "human".clone_into(&mut r[3].actor)),
            ("another seat", |r| r[3].target = Some("lead".to_owned())),
            ("other launch", |r| r[3].reference = r[4].reference.take()),
            ("another body", |r| r[3].body_file = r[4].body_file.take()),
            ("unconfirmed", |r| {
                r[3].summary = Some("[unconfirmed] moved".to_owned());
            }),
        ];
        for (why, edit) in wrong {
            let mut rows = recovery("old");
            edit(&mut rows);
            assert_eq!(booked(HASH, 11).verified(&rows), None, "{why}");
        }
        let rows = recovery("old");
        assert_eq!(booked(HASH, 13).verified(&rows), None, "a newer booking");
    }
}
