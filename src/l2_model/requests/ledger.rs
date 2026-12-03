//! The forward ledger fold and the identity checks that close a request.

use std::collections::{BTreeMap, HashMap};

use crate::events::{Event, Identity, RefMeaning, SessionKey};

/// The open request records, with their routing keys, oldest first.
///
/// Records that close a request:
///
/// * a `reply`, matched by REQUEST ID;
/// * a `cancel` by the request's own asker, matched by REQUEST ID;
/// * a `retire-request` for this REQUEST ID and its routed target;
/// * a [`retired`] seat, matched by SEAT — the slot at EITHER end of the
///   request, in this same session, which is what `session` supplies.
///
/// Retiring the seat a request was sent TO clears what nobody will answer;
/// retiring the seat that SENT it clears what nobody is left to read a reply
/// to — a retired worker's questions leave its target's inbox. Anything else
/// leaves the request open, however unanswerable it has become.
pub(crate) fn open_requests<'a>(events: &'a [Event], session: SessionKey<'_>) -> Vec<&'a Event> {
    let mut open = request_pass(events, session, |_, _| {});
    open.sort_by_key(|event| event.ts);
    open
}

/// Every closure [`open_requests`] performs, as the index of the closing
/// record in `events` and the request it closed, in stream order. A
/// re-opening under the same id replaces its request and closes nothing.
pub(crate) fn request_closures<'a>(
    events: &'a [Event],
    session: SessionKey<'_>,
) -> Vec<(usize, &'a Event)> {
    let mut closed = Vec::new();
    request_pass(events, session, |at, request| closed.push((at, request)));
    closed
}

/// The one request fold: still-open requests in stream order, reporting each
/// closure to `closed`.
fn request_pass<'a>(
    events: &'a [Event],
    session: SessionKey<'_>,
    mut closed: impl FnMut(usize, &'a Event),
) -> Vec<&'a Event> {
    // One forward pass over an append-only log, so a reply or a withdrawal that
    // appears BEFORE its request finds nothing open and closes nothing. A
    // retire rides the same pass for the same reason, and for one more: the
    // pass only ever REMOVES, so a name or a `spawned.<n>` slot handed to a
    // replacement cannot reopen a request the retire already closed.
    // At most one request is open per id, so the open set is keyed by position
    // and found by id: a large backlog costs no scan per reply.
    let mut open: BTreeMap<usize, &'a Event> = BTreeMap::new();
    let mut of_id: HashMap<&str, usize> = HashMap::new();
    for (at, event) in events.iter().enumerate() {
        // Before the `ref` gate: a retire's `ref` is the retired seat's harness
        // session id, which is not a request id, so the gate would skip it.
        if event.action == "retire" {
            open.retain(|_, request| {
                let ended = retired(request, event, session);
                if ended {
                    closed(at, request);
                }
                !ended
            });
            continue;
        }
        let RefMeaning::RequestId(id) = event.ref_meaning() else {
            continue;
        };
        let ends: fn(&Event, &Event, &str) -> bool = match event.action.as_str() {
            action if crate::events::opens_request(action) => {
                if let Some(older) = of_id.insert(id, at) {
                    open.remove(&older);
                }
                open.insert(at, event);
                continue;
            }
            "reply" => closes,
            "cancel" => withdrawn,
            crate::events::RETIRE_REQUEST => {
                |request, retire, _| dropped_by_retire(request, retire)
            }
            _ => continue,
        };
        let Some(opened) = of_id.get(id).copied() else {
            continue;
        };
        if let Some(request) = open.get(&opened).copied()
            && ends(request, event, id)
        {
            closed(at, request);
            open.remove(&opened);
        }
    }
    open.into_values().collect()
}

/// A reasoned closure may be mirrored in the asker's journal, so the record
/// pins the retiring seat's route. Console and relay asks reach lead-pair
/// seats, which the retire helper cannot remove.
pub(crate) fn dropped_by_retire(request: &Event, retire: &Event) -> bool {
    request.target_identity().is_some_and(|target| {
        matches!(target, Identity::Routed { .. } | Identity::Stable { .. })
            && retire
                .target_identity()
                .is_some_and(|seat| target.matches(seat))
    })
}

/// Whether `retire` closes `request` — closure by SEAT, not by request id.
///
/// It holds when the retire names the slot at EITHER end of the request and
/// the request is one this session gets to judge. Concretely, all three:
///
/// 1. the retire names the SLOT it removed, and
/// 2. the request's recorded `target_session` equals `session`, the session
///    being read — so the retire is recorded in the SAME session, and that
///    session has not been renamed since the request was recorded, and
/// 3. the request's target key OR its actor key is that slot in that session.
///
/// Whatever fails any condition stays open. That includes a CROSS-SESSION
/// request read in the CALLER's log, because the record is written into both
/// participants' logs carrying the TARGET's session in either copy, so the
/// sessions agree only in the target's log — the caller's copy resolves
/// elsewhere and is never judged here, whichever end the retire names. It
/// includes a request recorded BEFORE a rename, because a rename moves the
/// session directory and rewrites the meta (`crate::rename`) while the record
/// keeps the old name. It includes a party that vanished with no retire
/// record at all, since there is then nothing to match. None of these is
/// closed here and none is closed elsewhere.
///
/// The identity compared is the ROUTING KEY on both sides, never a display
/// name: a tracked request records `target_slot` and `target_session` for
/// every target it resolves (`crate::tracked`), and `actor_slot` and
/// `actor_session` for every sender it resolves, and a retire records the
/// slot it removed from the roster (`crate::spawn`). A retire spells no
/// `target_session` because the session that owns a seat is the one that
/// retires it, so `session` supplies that half. The session comparison is an
/// EQUALITY, not a presence test, which is why an absent roster entry closes
/// nothing by itself. A record carrying no actor key names its sender by
/// display only ([`Event::actor_identity`] returns [`Identity::Display`]),
/// and a display never matches the retire's routed key — a mixed pair has
/// nothing in common to compare — so sharing the retired seat's NAME closes
/// nothing.
///
/// A missing key on either side matches nothing: a retire that names no slot,
/// and a request missing either half of its own key, which is
/// [`Identity::Unassociated`].
pub(crate) fn retired(request: &Event, retire: &Event, session: SessionKey<'_>) -> bool {
    let Some(slot) = retire.target_slot.value() else {
        return false;
    };
    let retired = session.seat(slot);
    // The seat it was sent to is gone: nobody will answer.
    if request
        .target_identity()
        .is_some_and(|target| target.matches(retired))
    {
        return true;
    }
    // The seat that sent it is gone: nobody is left to read a reply. Only
    // for a request this session judges — one whose target lives here — so a
    // cross-session request read in the caller's log stays open.
    let judged_here = request
        .target_identity()
        .is_some_and(|target| session.holds(target));
    judged_here && retired_asker(request, retire, session)
}

/// The actor-seat comparison, also used by reply's authoritative asker-ledger
/// check. Unlike the inbox fold, that check can judge the caller's own ledger.
pub(crate) fn retired_asker(request: &Event, retire: &Event, session: SessionKey<'_>) -> bool {
    retire
        .target_slot
        .value()
        .is_some_and(|slot| request.actor_identity().matches(session.seat(slot)))
}

/// Whether `cancel` withdraws `request` — its own asker, taking it back.
///
/// A withdrawal is terminal: nobody is waiting on a request its sender
/// retracted, so it contributes no `unanswered` attention and a straggler reply
/// cannot reopen it (the forward pass has already dropped it).
///
/// Who may withdraw is [`crate::events::withdraws`]'s one definition, not a
/// rule of this reader's own: `compact --digest-only` opens its handover with a
/// session but no slot and withdraws it with neither, and a reader that only
/// compared routing keys would leave that request open forever.
pub(crate) fn withdrawn(request: &Event, cancel: &Event, cancel_ref: &str) -> bool {
    request.reference.as_deref() == Some(cancel_ref)
        && crate::events::withdraws(
            &crate::events::Asker {
                identity: request.actor_identity(),
                display: request.actor.as_bytes(),
                slotless: !request.actor_slot.is_present() && request.actor_session.is_present(),
            },
            &crate::events::Withdrawal {
                identity: cancel.actor_identity(),
                unrouted: !cancel.actor_slot.is_present()
                    && !cancel.actor_session.is_present()
                    && !cancel.target_slot.is_present()
                    && !cancel.target_session.is_present(),
            },
        )
}

/// Whether `reply` closes `request` — the mirror match, in full.
///
/// Beside the mirror sits the ONE ruled arm for an EXTERNAL slotless asker:
/// the chat bridges and ae's own verbs (`ae:seats:`, `ae:reboot:`) open with a
/// session and no slot, so the asker is [`Identity::Unassociated`] and the
/// mirror leaves the request pending. A reply naming that asker by display
/// answers it. The rule is [`crate::events::answers_external_asker`], shared
/// with the view's sensor, so the two readers of one ledger cannot disagree.
pub(crate) fn closes(request: &Event, reply: &Event, reply_ref: &str) -> bool {
    request.reference.as_deref() == Some(reply_ref) && speaks_for_target(request, reply)
}

/// Whether `record` is `request`'s TARGET speaking back to its asker — the
/// full mirror a reply closes by, plus [`crate::events::answers_external_asker`]'s
/// one arm. The ONE rule a reply and an acceptance are both judged by: who may
/// answer a request is who may accept it.
pub(crate) fn speaks_for_target(request: &Event, record: &Event) -> bool {
    let from_the_target = request
        .target_identity()
        .is_some_and(|target| target.matches(record.actor_identity()));
    let to_the_asker = record
        .target_identity()
        .is_some_and(|target| target.matches(request.actor_identity()));
    let named_external_asker = crate::events::answers_external_asker(
        request.actor_identity(),
        request.actor.as_bytes(),
        record.target.as_deref().unwrap_or_default().as_bytes(),
    );
    from_the_target && (to_the_asker || named_external_asker)
}
