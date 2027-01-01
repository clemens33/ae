//! The one notice per account-consent episode (consent2354 lead rulings 3
//! and 6).
//!
//! A seat that stopped at the account-consent dialog waits on the human, and
//! ae never answers it here. The watchdog that names the dialog tells the
//! session's lead pair and every orchestrator session once, naming the seat's
//! spawner instead of telling it. When the held seat IS the orchestrator, it
//! tells the lead of every other reachable session and the owner channel (a
//! target-less `chat` line), never only itself.
//!
//! The receipt is a reservation, [`NOTICE_ACTION`], journaled before any
//! recipient receives a byte, under the session's notice lock and after the
//! journal is read again strictly, then read back strictly: a restart and a
//! second watchdog find it and tell nothing, and a journal ae cannot read
//! whole tells nothing. A recipient that refuses (an occupied composer, a dead
//! pane, one that cannot be observed or admitted) is booked and never retried
//! in the same episode. A recipient that asks has refused nothing: its copy
//! waits as a row and is paid once, while the notice still stands. An episode is one proven tool start of the seat from
//! its newest clear read, spawn or reseat: its reference names the start and the
//! count of the seat's boundaries, so a new start, or the next naming after a
//! clear, opens a new one. The owner-channel line carries the same reference.

use std::io::Write;

use super::{ACTOR, Acting, Cycle};
use crate::events::Event;

/// The reservation: one per episode, addressed to the held seat.
pub(crate) const NOTICE_ACTION: &str = "account-consent-notice";
/// What each delivery of the notice is booked as.
const TOLD_ACTION: &str = "account-consent-told";
/// What a recipient the notice never reached is booked as.
const UNTOLD_ACTION: &str = "account-consent-undelivered";
/// A copy whose recipient asked, with the notice's words, and the same copy once it is paid.
const WAITS_ACTION: &str = "notice-waits";
const PAID_ACTION: &str = "notice-paid";
/// The records that end an episode of the seat they are addressed to.
const BOUNDARIES: [&str; 3] = [
    "human-prompt-cleared",
    "spawn",
    crate::reseat::RESEAT_ACTION,
];
/// How long a delivery waits for a busy recipient before it is refused.
const DEFER: std::time::Duration = std::time::Duration::from_secs(2);

/// Whether `event` ends an episode of the seat `(session, slot, agent)`.
fn boundary(event: &Event, (session, slot, agent): (&str, &str, &str)) -> bool {
    BOUNDARIES.contains(&event.action.as_str())
        && crate::watchdog::event_is_addressed_to(event, session, slot, agent)
}

/// The episode the seat stands in at the end of `events` on the proven tool
/// `start`: the slot, the start, and how many boundaries of the seat the
/// journal holds in append order — a count, so two boundaries inside one
/// second never alias.
fn episode(events: &[Event], seat: (&str, &str, &str), start: &str) -> String {
    let since = events.iter().filter(|event| boundary(event, seat)).count();
    format!("{}:{start}:b{since}", seat.1)
}

/// How many reservations `events` holds for `episode`.
fn told(events: &[Event], episode: &str) -> usize {
    events
        .iter()
        .filter(|event| {
            event.action == NOTICE_ACTION && event.reference.as_deref() == Some(episode)
        })
        .count()
}

/// Whether `row` is the watchdog's `action` row of the notice `reference`.
fn of_notice(row: &Event, action: &str, reference: &str) -> bool {
    row.actor == ACTOR && row.action == action && row.reference.as_deref() == Some(reference)
}

/// Whether the copy of `reference` for the recipient `to` is paid.
fn paid(events: &[Event], reference: &str, to: &str) -> bool {
    events
        .iter()
        .any(|row| of_notice(row, PAID_ACTION, reference) && row.target.as_deref() == Some(to))
}

/// The journal, read strictly: doubt tells nothing.
fn ledger(dir: &std::path::Path) -> Option<Vec<Event>> {
    crate::autotrust::ledger(crate::store::open(dir).events_source().complete()).ok()
}

/// Whether the owner channel already carries THIS episode's line, after the
/// seat's newest boundary in append order: a watchdog chat line whose
/// reference is exactly this notice's episode, or exactly the sweep's own
/// reference for this naming (slot, launch, start and dialog). No other line
/// counts, whatever its words.
fn owner_told(events: &[Event], seat: (&str, &str, &str), references: [&str; 2]) -> bool {
    let from = events
        .iter()
        .rposition(|event| boundary(event, seat))
        .map_or(0, |at| at + 1);
    events[from..]
        .iter()
        .filter_map(super::told_of)
        .any(|reference| !reference.is_empty() && references.contains(&reference))
}

impl Cycle<'_> {
    /// Tell, once per episode, that the seat `on` stopped at the
    /// account-consent dialog. Called when the watchdog names the dialog.
    pub(super) fn tell_consent(&self, on: &Acting<'_>, err: &mut impl Write) {
        if on
            .seen
            .human_prompt
            .as_ref()
            .is_none_or(|prompt| prompt.kind != crate::watchdog::DialogKind::AccountSession)
        {
            return;
        }
        let Some((text, reference)) = self.reserve_consent(on, err) else {
            return;
        };
        self.tell_peers(on, TOLD_ACTION, (&text, &reference), err);
        if self.meta_agent && on.slot == "main" {
            if self.held_copy_notice(on) {
                return;
            }
            let owner = ("owner channel", on.slot);
            let mut failed = |why: &str| self.untold(TOLD_ACTION, owner, why, err);
            let Some(events) = ledger(self.meta_dir) else {
                return failed("the journal is unreadable");
            };
            let sweep = on
                .seen
                .human_prompt
                .as_ref()
                .map_or_else(String::new, |prompt| {
                    self.held_prompt_reference(on, super::accounting::prompt_identity(prompt))
                        .1
                });
            if !owner_told(
                &events,
                (self.session, on.slot, on.agent),
                [&reference, &sweep],
            ) {
                let line = crate::tracked::chat_line_for(
                    crate::time::Timestamp::now(),
                    ACTOR,
                    "",
                    &reference,
                    &text,
                );
                if let Err(why) = crate::store::open(self.meta_dir).append_event(&line) {
                    failed(&why.to_string());
                }
            }
        }
    }

    /// Pay a copy of the consent notice that waited, while the dialog still stands.
    pub(super) fn pay_consent(&self, on: &Acting<'_>, err: &mut impl Write) {
        let asked = on
            .seen
            .human_prompt
            .as_ref()
            .is_some_and(|prompt| prompt.kind == crate::watchdog::DialogKind::AccountSession);
        if let Some(start) = on.seen.start.as_deref().filter(|_| asked) {
            let reference = episode(on.events, (self.session, on.slot, on.agent), start);
            self.pay_waiting(on, TOLD_ACTION, &reference, err);
        }
    }

    /// Pay each copy of the notice `reference` that waited, once its recipient no longer asks.
    pub(super) fn pay_waiting(
        &self,
        on: &Acting<'_>,
        action: &str,
        reference: &str,
        err: &mut impl Write,
    ) {
        let waiting = |row: &&Event| of_notice(row, WAITS_ACTION, reference);
        for row in on.events.iter().filter(waiting) {
            let (Some(to), Some(text)) = (row.target.as_deref(), row.summary.as_deref()) else {
                continue;
            };
            if paid(on.events, reference, to) {
                continue;
            }
            let Some((session, agent)) = to.split_once(':') else {
                if let Some(slot) = row.target_slot.value()
                    && !self.helper.asks(slot)
                    && self.claim_copy((to, slot), reference, err)
                {
                    self.tell_seat((to, slot), action, text, err);
                }
                continue;
            };
            let orchestrator = self.meta_agent && on.slot == "main";
            self.for_other_sessions(!orchestrator, |dir, name, main| {
                if (name, main) == (session, agent)
                    && !crate::hookfile::asks(dir, "main")
                    && self.claim_copy((to, "main"), reference, err)
                {
                    self.tell_main(dir, name, main, action, text, err);
                }
            });
        }
    }

    /// Book the copy as paid before its first byte, so no restart and no
    /// second watchdog pays it again.
    fn claim_copy(&self, (to, slot): (&str, &str), reference: &str, err: &mut impl Write) -> bool {
        let lock = crate::store::lock_path(&self.meta_dir.join(NOTICE_ACTION));
        let Ok(_held) = crate::store::binding::watch_lock(&lock, crate::store::LOCK_WAIT) else {
            return false;
        };
        if ledger(self.meta_dir).is_none_or(|events| paid(&events, reference, to)) {
            return false;
        }
        let words = "the copy that waited is sent now";
        let booked = self
            .journal()
            .append_referring(PAID_ACTION, (to, slot), reference, words);
        if let Err(why) = &booked {
            let _ = writeln!(
                err,
                "ae: watchdog: {PAID_ACTION} for {to} not recorded: {why}"
            );
        }
        booked.is_ok()
    }

    /// Keep the copy of a recipient that asks: a later cycle pays it.
    fn keep_copy(&self, seat: (&str, &str), (text, reference): (&str, &str), err: &mut impl Write) {
        let journal = self.journal();
        let _ = journal.record_routed(WAITS_ACTION, seat, reference, text, err);
    }

    /// One delivery to a seat of this session. The send helper books its own
    /// refusal; a helper that never ran is booked here.
    fn tell_seat(
        &self,
        (name, slot): (&str, &str),
        action: &str,
        text: &str,
        err: &mut impl Write,
    ) {
        let delivered = self.deliver(name, text, action, text, None, Some(slot));
        if delivered.code.is_none() || delivered.stdout.trim() == crate::send::RETRYABLE_MARKER {
            let why = "the send helper did not run";
            self.untold(action, (name, slot), why, err);
        }
    }

    /// Only the orchestrator calls across ordinary sessions. A worker's
    /// API failure goes to its spawner, or to the local leads in its absence.
    pub(super) fn tell_peers(
        &self,
        on: &Acting<'_>,
        action: &str,
        (text, reference): (&str, &str),
        err: &mut impl Write,
    ) {
        let orchestrator = self.meta_agent && on.slot == "main";
        let worker = action != TOLD_ACTION && !super::in_lead_pair(on.slot, self.lead_pair);
        let spawner = super::deadnotice::recipient_seat(
            on.events,
            &self.roster,
            self.session,
            (on.slot, on.agent),
        )
        .filter(|_| worker);
        for entry in self
            .roster
            .iter()
            .filter(|entry| !orchestrator && entry.slot != on.slot)
            .filter(|entry| match spawner {
                Some(by) => by.slot == entry.slot,
                None => super::in_lead_pair(&entry.slot, self.lead_pair),
            })
        {
            let seat = (entry.name.as_str(), entry.slot.as_str());
            if self.helper.asks(&entry.slot) {
                self.keep_copy(seat, (text, reference), err);
            } else {
                self.tell_seat(seat, action, text, err);
            }
        }
        if !worker {
            self.for_other_sessions(!orchestrator, |dir, session, agent| {
                if crate::hookfile::asks(dir, "main") {
                    let to = format!("{session}:{agent}");
                    self.keep_copy((&to, "main"), (text, reference), err);
                } else {
                    self.tell_main(dir, session, agent, action, text, err);
                }
            });
        }
    }

    /// The notice's words and the episode's reference, journaled as its
    /// reservation under the session's notice lock; `None` when the episode
    /// already holds one or the reservation could not be written.
    fn reserve_consent(&self, on: &Acting<'_>, err: &mut impl Write) -> Option<(String, String)> {
        // Only a positively proven tool start opens an episode.
        let start = on.seen.start.as_deref().filter(|start| !start.is_empty())?;
        let lock = crate::store::lock_path(&self.meta_dir.join(NOTICE_ACTION));
        let _held = crate::store::binding::watch_lock(&lock, crate::store::LOCK_WAIT).ok()?;
        let events = ledger(self.meta_dir)?;
        let reference = episode(&events, (self.session, on.slot, on.agent), start);
        if told(&events, &reference) > 0 {
            return None;
        }
        let bytes = crate::meta::read_bytes(self.meta_dir).unwrap_or_default();
        let row = |key: &str| crate::lifecycle::meta_value(&bytes, &format!("{key}.{}", on.slot));
        let store = crate::seat_relaunch::recorded_store(&row("config_home")).to_owned();
        let store = if store.is_empty() {
            "an unknown client store".to_owned()
        } else {
            format!("client store {store}")
        };
        let profile = row("profile");
        let by = crate::autoreseat::spawner(&events, self.session, on.slot, on.agent)
            .map(|spawner| format!(", spawned by {spawner},"))
            .unwrap_or_default();
        let text = format!(
            "{}: session {}, {} (pane {}, slot {}){by} runs profile {profile} on {store}; \
             answer it in pane {}, or undo the move",
            crate::watchdog::CONSENT_STOP,
            self.session,
            on.agent,
            on.pane,
            on.slot,
            on.pane
        );
        self.journal()
            .record_routed(NOTICE_ACTION, (on.agent, on.slot), &reference, &text, err)
            .ok()?;
        // Only a reservation that reads back exactly once permits a delivery.
        (told(&ledger(self.meta_dir)?, &reference) == 1).then_some((text, reference))
    }

    /// Book a recipient the notice never reached: its name and why.
    fn untold(
        &self,
        action: &str,
        (recipient, slot): (&str, &str),
        why: &str,
        err: &mut impl Write,
    ) {
        let (row, kind) = if action == TOLD_ACTION {
            (UNTOLD_ACTION, "account-consent")
        } else {
            ("api-stall-undelivered", "API stall")
        };
        let _ = self.journal().record_routed(
            row,
            (recipient, slot),
            "",
            &format!("the {kind} notice did not reach {recipient}: {why}"),
            err,
        );
    }

    /// Every other live session under this state root on this server: its
    /// meta directory, its name and the agent of its main seat; orchestrator
    /// sessions when `orchestrators`, every other session otherwise.
    fn for_other_sessions(
        &self,
        orchestrators: bool,
        mut tell: impl FnMut(&std::path::Path, &str, &str),
    ) {
        let Some(root) = self.meta_dir.parent().and_then(std::path::Path::parent) else {
            return;
        };
        for record in crate::inventory::durable_meta_records(&crate::inventory::Roots::under(root))
            .records
            .into_iter()
            .filter(|record| record.name != self.session)
        {
            let _peer = crate::store::binding::peer(&record.path);
            let Ok(bytes) = crate::meta::read_bytes(&record.path) else {
                continue;
            };
            let orchestrator = crate::lifecycle::meta_value(&bytes, "meta_agent") == "true";
            let agent = crate::lifecycle::meta_value(&bytes, "seat.main");
            if orchestrator == orchestrators
                && !agent.is_empty()
                && crate::transport::observe_session_id(self.server, &record.name).is_some()
            {
                tell(&record.path, &record.name, &agent);
            }
        }
    }

    /// The notice to the main seat of another session, as ae's own leg: the
    /// public send refuses an orchestrator's main seat, whose initiation it
    /// cannot prove, and another session's helper cannot prove this sender.
    fn tell_main<W: Write>(
        &self,
        dir: &std::path::Path,
        session: &str,
        agent: &str,
        action: &str,
        text: &str,
        err: &mut W,
    ) {
        let recipient = format!("{session}:{agent}");
        let untold = |why: &str, err: &mut W| self.untold(action, (&recipient, "main"), why, err);
        let Some(panes) = crate::transport::observe_watch_panes(self.server, session) else {
            return untold("its panes could not be observed", err);
        };
        let mut main = panes
            .iter()
            .filter(|pane| pane.slot.as_deref() == Some("main"));
        let (Some(pane), None) = (main.next(), main.next()) else {
            return untold("it has no one main pane", err);
        };
        let bytes = crate::meta::read_bytes(dir).unwrap_or_default();
        let launch = crate::lifecycle::meta_value(&bytes, "launch_id.main");
        let request = crate::deliver::Request {
            dir,
            server: self.server,
            pane: &pane.pane_id,
            logged_target: agent,
            target_session: session,
            pane_slot: "main",
            own_session: session,
            action,
            reference: "",
            actor: ACTOR,
            body: text,
            shape: crate::deliver::Shape::Send,
            defer: DEFER,
            composed: crate::tool::Composed::NONE,
        };
        let guard = match crate::tracked::admit_leg(&request, ("main", &launch), err) {
            Ok(Some(guard)) => guard,
            Ok(None) => return untold("it was not admitted", err),
            Err(why) => return untold(&why.to_string(), err),
        };
        let Ok(_delivery) = crate::watchdog_lifecycle::hold_delivery(self.meta_dir, session, agent)
        else {
            return untold("the watchdog could not start a delivery", err);
        };
        match crate::deliver::deliver_checked(&request, Some(&guard), false, err) {
            Ok(Ok(_)) => {}
            Ok(Err(_)) => untold("the delivery did not land", err),
            Err(why) => untold(&why.to_string(), err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Event, owner_told};

    #[test]
    fn orgform_only_this_episodes_watchdog_chat_reaches_the_owner() {
        let seat = ("demo", "main", "lead");
        let episode = "main:tool-start:b0";
        let sweep = "human-prompt:main:launch:tool-start:abc";
        let told = |rows: &[Event]| owner_told(rows, seat, [episode, sweep]);
        let line = Event::parse_line(
            r#"{"ts":"2026-10-11T00:00:00Z","actor":"watchdog","action":"chat"}"#,
        )
        .expect("watchdog chat");
        let notice = Event {
            reference: Some(episode.to_owned()),
            ..line.clone()
        };
        assert!(!told(&[]), "no sweep line was written");
        assert!(told(std::slice::from_ref(&notice)), "episode receipt");
        assert!(
            told(&[Event {
                target: Some(String::new()),
                reference: Some(sweep.to_owned()),
                ..line.clone()
            }]),
            "sweep receipt"
        );
        for (why, row) in [
            (
                "actor",
                Event {
                    actor: "human".to_owned(),
                    ..notice.clone()
                },
            ),
            (
                "action",
                Event {
                    action: "send".to_owned(),
                    ..notice.clone()
                },
            ),
            (
                "target",
                Event {
                    target: Some("lead".to_owned()),
                    ..notice.clone()
                },
            ),
            ("absent reference", line.clone()),
            (
                "empty reference",
                Event {
                    reference: Some(String::new()),
                    ..line.clone()
                },
            ),
            (
                "different dialog",
                Event {
                    reference: Some(format!("{sweep}0")),
                    ..line
                },
            ),
        ] {
            assert!(!told(&[row]), "{why}");
        }
        let clear = Event {
            action: "human-prompt-cleared".to_owned(),
            target: Some("lead".to_owned()),
            reference: None,
            ..notice.clone()
        };
        assert!(
            !told(&[notice.clone(), clear.clone()]),
            "a line immediately before a clear is stale"
        );
        assert!(
            told(&[clear.clone(), notice.clone()]),
            "the next line counts"
        );
        let elsewhere = Event {
            target: Some("other".to_owned()),
            ..clear.clone()
        };
        assert!(
            told(&[notice.clone(), elsewhere]),
            "another seat cannot clear this notice"
        );
        assert!(
            !told(&[clear.clone(), notice, clear]),
            "only the last boundary counts"
        );
    }
}
