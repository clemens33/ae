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
//! journal is read again: a restart and a second watchdog find it and tell
//! nothing. A recipient that refuses (an occupied composer, a dead pane) is
//! booked by the delivery and never retried in the same episode. An episode
//! ends at a clear read, a spawn or a reseat of the seat; the next naming of
//! the dialog opens a new one.

use std::io::Write;

use super::{ACTOR, Acting, Cycle, Journal};
use crate::events::Event;

/// The reservation: one per episode, addressed to the held seat.
pub(crate) const NOTICE_ACTION: &str = "account-consent-notice";
/// What each delivery of the notice is booked as.
const TOLD_ACTION: &str = "account-consent-told";
/// How long a delivery waits for a busy recipient before it is refused.
const DEFER: std::time::Duration = std::time::Duration::from_secs(2);

/// Whether the episode of the seat `(slot, agent)` standing at the end of
/// `events` already holds its reservation.
fn told(events: &[Event], session: &str, slot: &str, agent: &str) -> bool {
    let mut told = false;
    for event in events {
        if !crate::watchdog::event_is_addressed_to(event, session, slot, agent) {
            continue;
        }
        match event.action.as_str() {
            NOTICE_ACTION => told = true,
            "human-prompt-cleared" | "spawn" | crate::reseat::RESEAT_ACTION => told = false,
            _ => {}
        }
    }
    told
}

/// Whether the owner channel already carries a line about the held seat's
/// dialog since its newest boundary: the sweep's own line may be it.
fn owner_told(events: &[Event], session: &str, slot: &str, agent: &str) -> bool {
    let mut told = false;
    for event in events {
        if event.actor == ACTOR
            && event.action == "chat"
            && event.target.as_deref().is_none_or(str::is_empty)
            && event.summary.as_deref().is_some_and(|summary| {
                summary.contains(crate::watchdog::CONSENT_STOP) && summary.contains(agent)
            })
        {
            told = true;
        } else if crate::watchdog::event_is_addressed_to(event, session, slot, agent)
            && [
                "human-prompt-cleared",
                "spawn",
                crate::reseat::RESEAT_ACTION,
            ]
            .contains(&event.action.as_str())
        {
            told = false;
        }
    }
    told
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
        let Some(text) = self.reserve_consent(on, err) else {
            return;
        };
        if self.meta_agent && on.slot == "main" {
            for (dir, _, lead) in self.other_sessions(false) {
                let vars = told_vars(&text);
                let _ = crate::transport::deliver(&dir.join("send"), &lead, &text, false, &vars);
            }
            let events = super::read_events(self.meta_dir);
            if !owner_told(&events, self.session, on.slot, on.agent) {
                let line = crate::chat_line(crate::time::Timestamp::now(), ACTOR, "", &text);
                let _ = crate::store::open(self.meta_dir).append_event(&line);
            }
            return;
        }
        for entry in self
            .roster
            .iter()
            .filter(|entry| entry.slot != on.slot)
            .filter(|entry| super::in_lead_pair(&entry.slot, self.lead_pair))
        {
            let _ = self.deliver(
                &entry.name,
                &text,
                TOLD_ACTION,
                &text,
                None,
                Some(&entry.slot),
            );
        }
        for (dir, session, agent) in self.other_sessions(true) {
            self.tell_orchestrator(&dir, &session, &agent, &text, err);
        }
    }

    /// The notice's words, journaled as the episode's reservation under the
    /// session's notice lock; `None` when the episode already holds one or
    /// the reservation could not be written.
    fn reserve_consent(&self, on: &Acting<'_>, err: &mut impl Write) -> Option<String> {
        let lock = crate::store::lock_path(&self.meta_dir.join(NOTICE_ACTION));
        let _held = crate::store::lock(&lock, crate::store::LOCK_WAIT).ok()?;
        let events = self.notice_events()?;
        if told(&events, self.session, on.slot, on.agent) {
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
        let reference = format!(
            "{}:{}",
            on.slot,
            on.seen.start.as_deref().unwrap_or_default()
        );
        Journal {
            meta_dir: self.meta_dir,
            session: self.session,
        }
        .record_routed(NOTICE_ACTION, (on.agent, on.slot), &reference, &text, err)
        .ok()?;
        // Only a reservation that landed permits a delivery.
        told(
            &super::read_events(self.meta_dir),
            self.session,
            on.slot,
            on.agent,
        )
        .then_some(text)
    }

    /// Every other live session under this state root on this server: its
    /// meta directory, its name and the agent of its main seat; orchestrator
    /// sessions when `orchestrators`, every other session otherwise.
    fn other_sessions(&self, orchestrators: bool) -> Vec<(std::path::PathBuf, String, String)> {
        let Some(root) = self.meta_dir.parent().and_then(std::path::Path::parent) else {
            return Vec::new();
        };
        crate::inventory::durable_meta_records(&crate::inventory::Roots::under(root))
            .records
            .into_iter()
            .filter(|record| record.name != self.session)
            .filter_map(|record| {
                let bytes = crate::meta::read_bytes(&record.path).ok()?;
                let orchestrator = crate::lifecycle::meta_value(&bytes, "meta_agent") == "true";
                let agent = crate::lifecycle::meta_value(&bytes, "seat.main");
                (orchestrator == orchestrators
                    && !agent.is_empty()
                    && crate::transport::observe_session_id(self.server, &record.name).is_some())
                .then_some((record.path, record.name, agent))
            })
            .collect()
    }

    /// The notice to an orchestrator's main seat, as ae's own leg: its public
    /// send refuses the role's main seat, whose initiation it cannot prove.
    fn tell_orchestrator(
        &self,
        dir: &std::path::Path,
        session: &str,
        agent: &str,
        text: &str,
        err: &mut impl Write,
    ) {
        let Some(panes) = crate::transport::observe_watch_panes(self.server, session) else {
            return;
        };
        let mut main = panes
            .iter()
            .filter(|pane| pane.slot.as_deref() == Some("main"));
        let (Some(pane), None) = (main.next(), main.next()) else {
            return;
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
            action: TOLD_ACTION,
            reference: "",
            actor: ACTOR,
            body: text,
            shape: crate::deliver::Shape::Send,
            defer: DEFER,
            composed: crate::tool::Composed::NONE,
        };
        let Ok(Some(guard)) = crate::tracked::admit_leg(&request, ("main", &launch), err) else {
            return;
        };
        let _ = crate::deliver::deliver_checked(&request, Some(&guard), false, err);
    }
}

/// The send helper's environment for one delivery of the notice.
fn told_vars(text: &str) -> [(&'static str, &str); 3] {
    [
        ("AE_SENDER_OVERRIDE", ACTOR),
        ("_AE_EVENT_ACTION", TOLD_ACTION),
        ("_AE_EVENT_SUMMARY", text),
    ]
}
