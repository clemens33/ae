//! Tell a lead once per refused set that the full cap refused an owner relay.
//! Refusal and receipt are journal rows, so both survive a restart.

use super::{Cycle, Event, Journal, SeatVerdict, Timestamp, blocknotice, in_lead_pair};
use crate::deliver::{Readiness, ready_now};
use crate::events::SessionKey;
use crate::session::chatasks::{TOLD, due_refusal};
use crate::store;

impl Cycle<'_> {
    pub(super) fn tell_refusals(
        &self,
        (verdicts, panes): (&[(String, SeatVerdict)], &[crate::tmux::WatchPane]),
        snapshot: &[Event],
        now: i64,
    ) {
        let id = crate::meta::session_id_in(self.meta_dir);
        let key = SessionKey::new(self.session, &id);
        let (meta_dir, session) = (self.meta_dir, self.session);
        for lead in &self.roster {
            let seat = (key, lead.slot.as_str());
            if !in_lead_pair(&lead.slot, self.lead_pair)
                || !blocknotice::can_hear(verdicts, &lead.slot)
                || due_refusal(snapshot, seat, now).is_none()
            {
                continue;
            }
            let lock = store::lock_path(&meta_dir.join(TOLD));
            let Ok(_held) = store::binding::watch_lock(&lock, std::time::Duration::ZERO) else {
                return;
            };
            // Judged again under the lock, right before the paste.
            let mut told = String::new();
            let compose = || {
                let events = self.notice_events()?;
                let (ids, text) = due_refusal(&events, seat, Timestamp::now().epoch())?;
                told = ids;
                // The quiet gate passes an empty box under a running turn.
                let (request, _) = self.lead_notice_request((lead, panes), (TOLD, "", ""))?;
                let ready = ready_now(&request);
                let free = matches!(ready, Readiness::Ready | Readiness::Unmodelled);
                free.then_some(text)
            };
            if self.tell_composed((lead, panes), (TOLD, ""), compose) {
                let (journal, mut err) = (Journal { meta_dir, session }, std::io::stderr());
                let seat = (lead.name.as_str(), lead.slot.as_str());
                let _ = journal.record_routed(TOLD, seat, "", &told, &mut err);
            }
        }
    }
}
