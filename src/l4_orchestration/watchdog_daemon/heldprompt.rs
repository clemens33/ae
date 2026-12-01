//! The five-minute line: a named human prompt that still stands after
//! [`AFTER_SECS`] is told once, as a target-less `chat` record.
//!
//! The journal decides it, so a daemon restart repeats nothing and moves no
//! age. [`standing`] folds the seat's records in APPEND ORDER: an episode opens
//! at the oldest `human-prompt` naming since the newest boundary and keeps that
//! record's age and words. A boundary is a `human-prompt-cleared`, a completed
//! trust answer or panel dismissal, a `spawn`, a `reseat` or an `ae _run` start
//! record (`conversation-*`), each addressed to the seat (by the session id where
//! the record carries one, so a live rename loses none), so a relaunched seat
//! that draws the same prompt is told again. A naming of another prompt
//! ([`identity`]) opens a new episode, and the prompt the pane shows now must be
//! the one the naming is about.
//!
//! Limits. A tool start that writes no record to the seat (a harness started by
//! hand) is no boundary, also when a previous daemon saw it: the same prompt drawn again without a clear read keeps
//! the first age and its one line. On one start, an ordinary seat's prompt that
//! changes and returns without a clear read keeps its first age, and the prompt
//! between is not told.

use std::io::Write;

use super::{ACTOR, Acting, Cycle, Event, Journal, read_events};
use crate::events::SessionKey;

/// How old an episode's naming must be.
const AFTER_SECS: i64 = 300;
/// The `ref` prefix of this module's line; the seat's slot follows.
const LINE: &str = "held-prompt:";
/// The `ref` prefix of the sweep's line, as `tell_held_prompt` writes it.
const SWEEP_LINE: &str = "human-prompt:";

/// The prompt a naming `summary` is about: its question and keys, without the
/// notice, which changes with the wording of a refusal. The same parts
/// [`super::accounting::prompt_identity`] reads, as the summary writes them.
fn identity(summary: &str) -> &str {
    let Some((head, rest)) = summary.split_once(" — press: ") else {
        return summary;
    };
    let keys = rest.split(" — ").next().unwrap_or(rest);
    &summary[..head.len() + " — press: ".len() + keys.len()]
}

/// An episode's oldest naming: its epoch and its summary, and whether a line
/// was already told for it.
struct Episode<'a> {
    first: i64,
    summary: &'a str,
    told: bool,
}

/// The prompt the pane shows now.
struct Drawn<'a> {
    /// [`identity`] of the prompt.
    identity: &'a str,
    /// The dialog hash that ends the `ref` of the sweep's own line for it.
    dialog: &'a str,
}

/// What a target-less line of this slot's watchdog is: this module's own, or
/// the sweep's for the dialog drawn now. The sweep's `ref` also names the launch
/// and the tool start it read, which one failed process read leaves empty; the
/// journal's boundaries say which episode the line is about, so neither counts.
enum Line {
    Own,
    Sweep,
}

fn told_line(event: &Event, slot: &str, dialog: &str) -> Option<Line> {
    if event.actor != ACTOR || event.action != "chat" {
        return None;
    }
    let reference = event.reference.as_deref()?;
    let seat = format!("{slot}:");
    let of_seat = |prefix: &str| reference.strip_prefix(prefix)?.strip_prefix(&seat);
    if of_seat(LINE).is_some() {
        Some(Line::Own)
    } else {
        of_seat(SWEEP_LINE)
            .and_then(|rest| rest.rsplit_once(':'))
            .is_some_and(|(_, named)| named == dialog)
            .then_some(Line::Sweep)
    }
}

/// Whether `event`, addressed to the seat, ends its episode.
fn ends(event: &Event) -> bool {
    [
        "human-prompt-cleared",
        "spawn",
        crate::reseat::RESEAT_ACTION,
        crate::autotrust::TRUSTED,
        crate::autotrust::DISMISSED,
    ]
    .contains(&event.action.as_str())
        || crate::conversation::decode(event).is_some()
}

/// The standing episode of the seat `(slot, agent)` in `events`, if any: the
/// fold in append order. `told_first` is a SWEEP line since the last naming or
/// boundary: the sweep writes its line right BEFORE the naming it is about, so
/// only that line may precede its episode. This module's own line always tells
/// the episode that stands when it is written.
fn standing<'a>(
    events: &'a [Event],
    session: SessionKey<'_>,
    (slot, agent): (&str, &str),
    drawn: &Drawn<'_>,
) -> Option<Episode<'a>> {
    let mut episode: Option<Episode<'a>> = None;
    let mut told_first = false;
    for event in events {
        match told_line(event, slot, drawn.dialog) {
            Some(Line::Own) => {
                if let Some(open) = episode.as_mut() {
                    open.told = true;
                }
                continue;
            }
            Some(Line::Sweep) => {
                told_first = true;
                if let Some(open) = episode.as_mut() {
                    open.told = true;
                }
                continue;
            }
            None => {}
        }
        if !crate::watchdog::event_is_addressed_to_in(event, session, slot, agent) {
            continue;
        }
        if ends(event) {
            episode = None;
            told_first = false;
        } else if event.actor == ACTOR && event.action == "human-prompt" {
            let summary = event.summary.as_deref().unwrap_or_default();
            let another = episode
                .as_ref()
                .is_some_and(|open| identity(open.summary) != identity(summary));
            if episode.is_none() || another {
                episode = Some(Episode {
                    first: event.ts.epoch(),
                    summary,
                    told: told_first,
                });
            }
            told_first = false;
        }
    }
    episode
}

/// The oldest naming of the standing episode of the seat `(slot, agent)`, when
/// it is about the prompt drawn now, is at least [`AFTER_SECS`] old at `now`
/// and is not told: its epoch and its summary. A naming stamped in the future
/// is not due.
fn owed<'a>(
    events: &'a [Event],
    session: SessionKey<'_>,
    seat: (&str, &str),
    drawn: &Drawn<'_>,
    now: i64,
) -> Option<(i64, &'a str)> {
    let open = standing(events, session, seat, drawn)?;
    let age = now.checked_sub(open.first)?;
    let current = identity(open.summary) == drawn.identity;
    (!open.told && current && age >= AFTER_SECS).then_some((open.first, open.summary))
}

impl Cycle<'_> {
    /// Tell the human once for a named prompt that has stood for
    /// [`AFTER_SECS`]: one journal line, no key, no `Notify`. A dead seat, an
    /// unreadable capture or a frame without the prompt writes nothing and
    /// moves no age. The cycle's own records are newer than its snapshot, so a
    /// line the snapshot owes is decided again on the journal as it stands.
    pub(super) fn tell_long_held(
        &self,
        on: &Acting<'_>,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        if on.seen.is_dead || !on.seen.capture_ok {
            return Ok(());
        }
        let Some(prompt) = &on.seen.human_prompt else {
            return Ok(());
        };
        let text =
            crate::board::terminal_text(&format!("{} — press: {}", prompt.question, prompt.keys));
        let dialog = format!("{:016x}", super::accounting::prompt_identity(prompt));
        let drawn = Drawn {
            identity: identity(&text),
            dialog: &dialog,
        };
        let id = crate::meta::session_id_in(self.meta_dir);
        let session = SessionKey::new(self.session, &id);
        let seat = (on.slot, on.agent);
        let now = on.seen.now_epoch;
        if owed(on.events, session, seat, &drawn, now).is_none() {
            return Ok(());
        }
        let fresh = read_events(self.meta_dir);
        let Some((first, summary)) = owed(&fresh, session, seat, &drawn, now) else {
            return Ok(());
        };
        let notice = format!("{} is waiting for you: {summary}", on.agent);
        Journal {
            meta_dir: self.meta_dir,
            session: self.session,
        }
        .record_referring(
            "chat",
            "",
            &format!("{LINE}{}:{first}", on.slot),
            &notice,
            err,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{AFTER_SECS, Drawn, Event, SessionKey, identity, owed};

    const PROMPT: &str = "Question? — press: Enter";
    const NOTICE: &str = "Question? — press: Enter — folder trust — attach to review and answer";
    const OTHER: &str = "Another? — press: Enter — login";
    const SWEEP: &str = "human-prompt:spawned.0:L:S:00";
    const ID: &str = "11111111-1111-4111-8111-111111111111";

    fn drawn(identity: &str) -> Drawn<'_> {
        Drawn {
            identity,
            dialog: "00",
        }
    }

    /// One record `age` seconds before `10_000`.
    fn event(age: i64, action: &str, fields: &str) -> Event {
        let ts = crate::time::Timestamp::from_epoch(10_000 - age);
        let line = format!(
            r#"{{"ts":"{ts}","actor":"watchdog","action":"{action}","actor_session":"s"{fields}}}"#
        );
        match Event::parse_line(&line) {
            Ok(event) => event,
            Err(why) => panic!("{line}: {why}"),
        }
    }

    fn naming(age: i64, summary: &str) -> Event {
        event(
            age,
            "human-prompt",
            &format!(r#","target":"w","summary":"{summary}""#),
        )
    }

    fn cleared(age: i64) -> Event {
        event(age, "human-prompt-cleared", r#","target":"w""#)
    }

    fn told(age: i64, reference: &str) -> Event {
        event(
            age,
            "chat",
            &format!(r#","ref":"{reference}","summary":"x""#),
        )
    }

    fn due(events: &[Event], drawn: &Drawn<'_>) -> Option<(i64, String)> {
        let session = SessionKey::new("s", ID);
        owed(events, session, ("spawned.0", "w"), drawn, 10_000)
            .map(|(first, summary)| (first, summary.to_owned()))
    }

    #[test]
    fn the_first_naming_since_the_boundary_gives_the_age_and_the_words() {
        let now = drawn(identity(NOTICE));
        assert_eq!(due(&[], &now), None);
        let due_at = Some((10_000 - AFTER_SECS, NOTICE.to_owned()));
        assert_eq!(due(&[naming(AFTER_SECS, NOTICE)], &now), due_at);
        assert_eq!(due(&[naming(AFTER_SECS - 1, NOTICE)], &now), None);
        assert_eq!(due(&[naming(-5, NOTICE)], &now), None, "a future naming");
        // A later naming of the same prompt, with other words, moves no age.
        let again = [naming(AFTER_SECS, NOTICE), naming(10, PROMPT)];
        assert_eq!(due(&again, &now), due_at);
        // A clear ends the episode; the naming after it starts its own.
        let cleared_one = [naming(900, NOTICE), cleared(800), naming(299, NOTICE)];
        assert_eq!(due(&cleared_one, &now), None);
        let newer = [naming(900, OTHER), cleared(800), naming(400, NOTICE)];
        assert_eq!(due(&newer, &now), Some((9_600, NOTICE.to_owned())));
        // The clear is judged by APPEND order, not by stamps.
        let appended = [naming(10, NOTICE), cleared(900), naming(310, NOTICE)];
        assert_eq!(due(&appended, &now), Some((9_690, NOTICE.to_owned())));
    }

    #[test]
    fn another_prompt_another_seat_and_the_current_prompt_are_proved() {
        let now = drawn(identity(NOTICE));
        let stale = [naming(900, OTHER)];
        assert_eq!(due(&stale, &now), None, "not the prompt drawn now");
        let replaced = [naming(900, OTHER), naming(400, NOTICE)];
        assert_eq!(due(&replaced, &now), Some((9_600, NOTICE.to_owned())));
        let elsewhere = event(
            900,
            "human-prompt",
            &format!(r#","target":"v","summary":"{NOTICE}""#),
        );
        assert_eq!(due(&[elsewhere], &now), None, "another seat");
        let spoofed = Event {
            actor: "w".to_owned(),
            ..naming(900, NOTICE)
        };
        assert_eq!(due(&[spoofed], &now), None, "not the watchdog's");
    }

    #[test]
    fn a_told_line_is_told_once_and_the_sweeps_own_line_counts() {
        let now = drawn(identity(NOTICE));
        let named = naming(400, NOTICE);
        let own = told(100, "held-prompt:spawned.0:9600");
        assert_eq!(due(&[named.clone(), own.clone()], &now), None);
        // Another seat's line, a near-miss reference and a person's chat are not.
        for reference in [
            "held-prompt:spawned.01:9600",
            "held-prompt:spawned.1:9600",
            "human-prompt:spawned.0:L:S:01",
            "human-prompt:spawned.0:L:S:00:01",
            "human-prompt:spawned.01:L:S:00",
            "human-prompt:spawned.0",
        ] {
            assert_eq!(
                due(&[named.clone(), told(100, reference)], &now),
                Some((9_600, NOTICE.to_owned())),
                "{reference}"
            );
        }
        let mut human = own;
        human.actor = "human".to_owned();
        assert_eq!(
            due(&[named.clone(), human], &now).map(|due| due.0),
            Some(9_600)
        );
        // The sweep writes its line right before its naming.
        let sweep_line = told(400, SWEEP);
        assert_eq!(due(&[sweep_line.clone(), named.clone()], &now), None);
        // Its `ref` names the start and launch that one cycle read, or none.
        for reference in [
            "human-prompt:spawned.0:L::00",
            "human-prompt:spawned.0:::00",
            "human-prompt:spawned.0:L:Tue Dec  1 09:00:00 2026:00",
        ] {
            let told_then = [told(400, reference), named.clone()];
            assert_eq!(due(&told_then, &now), None, "{reference}");
        }
        // This module's own line tells its own episode, not the next one.
        let second = [
            naming(900, OTHER),
            told(800, "held-prompt:spawned.0:9100"),
            naming(400, NOTICE),
        ];
        assert_eq!(due(&second, &now), Some((9_600, NOTICE.to_owned())));
        // A line of an earlier episode is not this episode's.
        let cleared_between = [sweep_line, named, cleared(399), naming(310, NOTICE)];
        assert_eq!(
            due(&cleared_between, &now),
            Some((9_690, NOTICE.to_owned()))
        );
    }

    #[test]
    fn a_seats_start_or_a_landed_answer_ends_the_episode() {
        let now = drawn(identity(NOTICE));
        let named = naming(900, NOTICE);
        for (action, fields) in [
            ("spawn", r#","target":"w""#),
            ("reseat", r#","target":"w""#),
            ("auto-trust", r#","target":"w""#),
            ("auto-dismiss", r#","target":"w""#),
            ("conversation-resumed", r#","target":"w","ref":"bad""#),
        ] {
            let after = event(500, action, fields);
            assert_eq!(due(&[named.clone(), after.clone()], &now), None, "{action}");
            let again = [named.clone(), after, naming(400, NOTICE)];
            assert_eq!(
                due(&again, &now),
                Some((9_600, NOTICE.to_owned())),
                "{action}: the next naming is a new episode"
            );
        }
        let elsewhere = event(500, "reseat", r#","target":"v""#);
        assert!(
            due(&[named.clone(), elsewhere], &now).is_some(),
            "another seat"
        );
    }

    /// A start records the session under the name it has then; a rename keeps
    /// the id, so the record is still this seat's. Another session's is not.
    #[test]
    fn a_boundary_recorded_before_a_rename_still_ends_the_episode() {
        let now = drawn(identity(NOTICE));
        let named = naming(900, NOTICE);
        let start = |id: &str| {
            let routed = format!(
                r#","target":"w","target_slot":"spawned.0","target_session":"before","target_session_id":"{id}","ref":"bad""#
            );
            event(500, "conversation-resumed", &routed)
        };
        let again = [named.clone(), start(ID), naming(400, NOTICE)];
        assert_eq!(due(&again, &now), Some((9_600, NOTICE.to_owned())));
        assert_eq!(due(&[named.clone(), start(ID)], &now), None);
        let foreign = start("22222222-2222-4222-8222-222222222222");
        let kept = [named, foreign, naming(400, NOTICE)];
        assert_eq!(due(&kept, &now), Some((9_100, NOTICE.to_owned())));
    }

    #[test]
    fn a_prompt_is_its_question_and_keys() {
        assert_eq!(identity(NOTICE), PROMPT);
        assert_eq!(identity(PROMPT), PROMPT);
        assert_eq!(identity("no keys here"), "no keys here");
        assert_ne!(identity(NOTICE), identity(OTHER));
    }
}
