//! Which of the chat's own asks are still open, and whose reply answers one:
//! the one admission that [`crate::console`]'s lane draws by and that the
//! resume trim ([`super::trimhold`]) holds by.

use std::collections::{BTreeMap, HashMap};

use super::{CANCEL, retired};
use crate::events::{Event, RoutingMember};
use crate::{reply, tracked};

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
