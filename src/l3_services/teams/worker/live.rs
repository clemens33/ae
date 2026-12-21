//! The real effects beside the wire: the session's shared chat, the strict
//! journal sensor, the quota answer and the local outage row.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::store::LocalTarget;
use super::{Effects, Unreadable};
use crate::events::{self, Event, RoutingMember};
use crate::store::{self, SourceRead};
use crate::telegram::bridge::SharedChat;
use crate::telegram::inbound::{Origin, Refusal, Submit, Submitted};
use crate::telegram::routing::{self, Target};
use crate::{deliver, meta, tracked};

/// The journal of `dir`, read strictly: every complete line a record, no
/// partial last line, valid UTF-8. Absent reads as empty.
fn strict_events(dir: &Path) -> Result<Vec<Event>, Unreadable> {
    let bytes = match store::open(dir).events_source() {
        SourceRead::Ready(bytes) => bytes,
        SourceRead::Absent => return Ok(Vec::new()),
        SourceRead::Invalid(_) | SourceRead::Unreadable(_) => return Err(Unreadable),
    };
    let text = String::from_utf8(bytes).map_err(|_| Unreadable)?;
    if !text.is_empty() && !text.ends_with('\n') {
        return Err(Unreadable);
    }
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| Event::parse_line(line).map_err(|_| Unreadable))
        .collect()
}

/// Whether `dir`'s journal records the console ask `id` for the incarnation
/// `session_id`: the one proof that a recovered carry happened.
///
/// # Errors
/// The journal cannot be read strictly.
pub fn journal_replayed(dir: &Path, session_id: &str, id: &str) -> Result<bool, Unreadable> {
    Ok(strict_events(dir)?.iter().any(|event| {
        event.actor == crate::tracked::CONSOLE_SINK
            && event.action == "ask"
            && event.reference.as_deref() == Some(id)
            && matches!(&event.target_session_id, RoutingMember::Value(sid) if sid == session_id)
    }))
}

/// Whether any opening in `dir`'s journal already carries the request `id`.
///
/// # Errors
/// The journal cannot be read strictly.
pub fn journal_claimed(dir: &Path, id: &str) -> Result<bool, Unreadable> {
    Ok(strict_events(dir)?.iter().any(|event| {
        events::opens_request(&event.action) && event.reference.as_deref() == Some(id)
    }))
}

/// The actor of the bridge's own rows in a session journal.
const ACTOR: &str = "teams";

/// The action of the local outage row.
const NOTIFY_ACTION: &str = "send";

/// How long the local row waits for a busy seat; the next failure tick tries
/// again.
const NOTIFY_DEFER: Duration = Duration::from_secs(2);

/// The most bytes of a session meta the local row reads.
const META_CAP: u64 = 1 << 20;

/// Whether `dir`'s journal records the bridge's local row `id` for the
/// incarnation `session_id`: the one proof that it was delivered.
///
/// # Errors
/// The journal cannot be read strictly.
fn journal_notified(dir: &Path, session_id: &str, id: &str) -> Result<bool, Unreadable> {
    Ok(strict_events(dir)?.iter().any(|event| {
        event.actor == ACTOR
            && event.action == NOTIFY_ACTION
            && event.reference.as_deref() == Some(id)
            && matches!(&event.target_session_id, RoutingMember::Value(sid) if sid == session_id)
    }))
}

/// Where a pin read from the halt file stands against this bridge's fleet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pin<'t> {
    /// The pin is `<root>/sessions/<name>`, both real directories.
    Fleet(&'t str),
    /// The pin is not in this fleet, or its directory is gone: final.
    Outside,
    /// A directory of a well-formed pin could not be read: proves nothing.
    Unproven,
}

/// Judge `target`'s pin: its session name and its directory must spell this
/// bridge's own `<root>/sessions/<name>`, and the sessions directory and the
/// session directory must each be a real directory, not a link. Nothing else
/// of a pin is trusted.
fn fleet_pin<'t>(root: &Path, target: &'t LocalTarget) -> Pin<'t> {
    let sessions = root.join("sessions");
    let Some(name) = target
        .session_dir
        .file_name()
        .and_then(|name| name.to_str())
    else {
        return Pin::Outside;
    };
    if !crate::config::is_session_name(name) || target.session_dir != sessions.join(name) {
        return Pin::Outside;
    }
    for dir in [sessions.as_path(), target.session_dir.as_path()] {
        match store::classify_directory(dir) {
            Ok(()) => {}
            Err(SourceRead::Unreadable(_)) => return Pin::Unproven,
            Err(_) => return Pin::Outside,
        }
    }
    Pin::Fleet(name)
}

/// The pinned session's name and meta when the pin is admissible: in this
/// bridge's fleet, its meta naming the pinned incarnation once, and the
/// pinned seat its main seat. A pin that is not is refused, never
/// retargeted.
fn admissible<'t>(root: &Path, target: &'t LocalTarget) -> Result<(&'t str, Vec<u8>), Submitted> {
    let hard = |why: &str| Submitted::No(Refusal::Hard, why.to_owned());
    let own = match fleet_pin(root, target) {
        Pin::Fleet(name) => name,
        Pin::Outside => return Err(hard("the pinned seat is outside this fleet")),
        Pin::Unproven => {
            return Err(Submitted::No(
                Refusal::Transient,
                "the pinned seat's directory cannot be read".to_owned(),
            ));
        }
    };
    let meta_path = store::open(&target.session_dir).meta_path();
    let Ok(SourceRead::Ready(bytes)) = store::read_capped(&meta_path, META_CAP) else {
        return Err(Submitted::No(
            Refusal::Transient,
            "the seat's session meta cannot be read".to_owned(),
        ));
    };
    if meta::sole_value(&bytes, "session_id") != Some(target.session_id.as_bytes()) {
        return Err(hard("the seat's session is another incarnation"));
    }
    if meta::sole_value(&bytes, "seat.main") != Some(target.seat.as_bytes()) {
        return Err(hard("the pinned seat is not its session's main seat"));
    }
    Ok((own, bytes))
}

/// Deliver the fixed local row `text` to `target`'s seat as ae's own leg,
/// the way the watchdog tells a seat: admitted against the seat's slot and
/// launch, never with the owner's authority, and bound to the pinned
/// incarnation from the admission through the proof row, which is written
/// only after a verified delivery.
fn notify_seat(root: &Path, target: &LocalTarget, text: &str, id: &str) -> Submitted {
    let seat = target.seat.clone();
    let refused = |why: &str| Submitted::No(Refusal::Transient, why.to_owned());
    let (own, bytes) = match admissible(root, target) {
        Ok(admitted) => admitted,
        Err(refusal) => return refusal,
    };
    let dir = target.session_dir.as_path();
    if journal_notified(dir, &target.session_id, id) == Ok(true) {
        return Submitted::Replayed {
            id: id.to_owned(),
            seat,
        };
    }
    let Ok((resolved, server)) = tracked::resolve_on(&seat, own, dir) else {
        return refused("the seat cannot be resolved");
    };
    if resolved.slot != "main" {
        return Submitted::No(Refusal::Hard, "the seat is not the main seat".to_owned());
    }
    let launch = match tracked::launch_row(&bytes, &resolved.slot) {
        tracked::LaunchRow::Legacy => "",
        tracked::LaunchRow::Token(token) => token,
        tracked::LaunchRow::Damaged(why) => return refused(why),
    };
    let request = deliver::Request {
        dir,
        server: &server,
        pane: &resolved.pane,
        logged_target: &seat,
        target_session: own,
        pane_slot: &resolved.slot,
        own_session: own,
        action: NOTIFY_ACTION,
        reference: id,
        actor: ACTOR,
        body: text,
        shape: deliver::Shape::Send,
        defer: NOTIFY_DEFER,
        composed: crate::tool::Composed::NONE,
    };
    let mut said = Vec::new();
    let Ok(Some(guard)) = tracked::admit_leg(&request, (&resolved.slot, launch), &mut said) else {
        return refused("the seat was not admitted");
    };
    // The guard's snapshot must correlate the pane and its record on the
    // pinned incarnation, and every later check of it requires the same.
    if !guard.bound_to(&target.session_id) {
        return Submitted::No(
            Refusal::Hard,
            "the seat's live session is not the pinned incarnation".to_owned(),
        );
    }
    let delivered = match deliver::deliver_checked(&request, Some(&guard), false, &mut said) {
        Ok(Ok(delivered)) => delivered,
        // Input may have reached the seat: never tried again.
        Ok(Err(failure)) if input_possible(&failure) => {
            return Submitted::Unconfirmed {
                id: id.to_owned(),
                seat,
            };
        }
        Ok(Err(_)) | Err(_) => return refused("the seat took no input"),
    };
    let row = Row {
        dir,
        session: own,
        slot: &resolved.slot,
        target,
        text,
        id,
    };
    // Only a verified delivery to the still bound seat whose proof row is
    // durable is sent.
    let verified = matches!(
        delivered.verification,
        deliver::DeliveryVerification::Verified
    );
    let bound = matches!(guard.check_at(deliver::Stage::Entered, &mut said), Ok(true));
    if !verified || !bound || !row.record(delivered) {
        return Submitted::Unconfirmed {
            id: id.to_owned(),
            seat,
        };
    }
    Submitted::Sent {
        id: id.to_owned(),
        seat,
        note: None,
    }
}

/// Whether a failed delivery may have put input into the seat's pane.
const fn input_possible(failure: &deliver::Failure) -> bool {
    matches!(
        failure,
        deliver::Failure::Unconfirmed { notice: false, .. }
            | deliver::Failure::Unproved { .. }
            | deliver::Failure::Paste { .. }
            | deliver::Failure::Steered { .. }
            | deliver::Failure::Refused {
                stage: deliver::Stage::Pasted | deliver::Stage::Entered,
                ..
            }
            | deliver::Failure::Gone {
                stage: deliver::Stage::Pasted | deliver::Stage::Entered,
                ..
            }
    )
}

/// The proof row of one delivered local row.
struct Row<'a> {
    dir: &'a Path,
    session: &'a str,
    slot: &'a str,
    target: &'a LocalTarget,
    text: &'a str,
    id: &'a str,
}

impl Row<'_> {
    /// Record the `send` row that proves the delivery to the pinned
    /// incarnation, through the one recorder of tracked deliveries; whether
    /// it is durable.
    fn record(&self, delivered: deliver::Delivered) -> bool {
        let fields = tracked::EventFields {
            ts: crate::time::Timestamp::now(),
            actor: ACTOR,
            action: NOTIFY_ACTION,
            target: &self.target.seat,
            reference: self.id,
            actor_slot: "",
            actor_session: "",
            target_slot: self.slot,
            target_session: self.session,
            actor_session_id: "",
            target_session_id: &self.target.session_id,
            target_server: "",
            target_pane: "",
            target_session_uuid: "",
            caller_server: "",
            caller_pane: "",
            caller_session_uuid: "",
            identity_gap: "",
            summary: self.text,
            body_file: "",
        };
        let mut said = Vec::new();
        matches!(
            tracked::record_tracked_delivery(self.dir, &fields, Ok(delivered), None, &mut said),
            Ok(0)
        )
    }
}

/// The effects a running bridge uses: the shared chat by the console's own
/// admission, the strict journal sensor, and the stored quota.
#[derive(Debug)]
pub struct Live {
    chat: SharedChat,
    home: PathBuf,
    config: PathBuf,
}

impl Live {
    /// The effects under the ae state root `root`, reading quota with the
    /// user's `home` and global `config`.
    #[must_use]
    pub fn new(root: PathBuf, home: PathBuf, config: PathBuf) -> Self {
        Self {
            chat: SharedChat {
                root,
                echoes: crate::telegram::Echoes::default(),
            },
            home,
            config,
        }
    }
}

impl Submit for Live {
    fn submit(&self, target: &Target, text: &str, origin: &Origin) -> Submitted {
        self.chat.submit(target, text, origin)
    }
}

impl Effects for Live {
    fn replayed(&self, dir: &Path, session_id: &str, id: &str) -> Result<bool, Unreadable> {
        journal_replayed(dir, session_id, id)
    }

    fn claimed(&self, dir: &Path, id: &str) -> Result<bool, Unreadable> {
        journal_claimed(dir, id)
    }

    fn quota(&self, now: i64) -> String {
        let sessions = self.chat.root.join("sessions");
        let inputs = crate::quota::Inputs {
            home: Some(&self.home),
            global: Some(&self.config),
            local: None,
            sessions: Some(&sessions),
            now,
        };
        routing::render_quota(&crate::quota::view_stored(&inputs))
    }

    fn notify(&self, target: &LocalTarget, text: &str, id: &str) -> Submitted {
        notify_seat(&self.chat.root, target, text, id)
    }

    fn notified(&self, target: &LocalTarget, id: &str) -> Result<bool, Unreadable> {
        // A pin outside this fleet proves nothing, and no journal of it is
        // read; an unproven directory leaves the proof pending.
        match fleet_pin(&self.chat.root, target) {
            Pin::Fleet(_) => {}
            Pin::Outside => return Ok(false),
            Pin::Unproven => return Err(Unreadable),
        }
        journal_notified(&target.session_dir, &target.session_id, id)
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::disallowed_methods,
        reason = "test code plants and inspects its scratch sessions directly"
    )]

    use std::fs;
    use std::path::{Path, PathBuf};

    use super::super::store::LocalTarget;
    use super::{Effects, Live};
    use crate::telegram::inbound::{Refusal, Submitted};

    const SID: &str = "0199c0de-1111-4890-abcd-ef0123456789";
    const OTHER: &str = "0199c0de-2222-4890-abcd-ef0123456789";
    const ID: &str = "0199c0de-4444-4890-abcd-ef0123456789";

    fn scratch(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("ae-live-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("scratch root");
        root
    }

    /// A session `name` under `root` whose meta records `sid` and main seat `lead`.
    fn session(root: &Path, name: &str, sid: &str) -> PathBuf {
        let dir = root.join("sessions").join(name);
        fs::create_dir_all(&dir).expect("session dir");
        fs::write(
            dir.join("meta"),
            format!("schema=2\nsession={name}\nsession_id={sid}\nlayout=lead-pair\nseat.main=lead\nmeta_agent=true\n"),
        )
        .expect("meta");
        dir
    }

    fn live(root: &Path) -> Live {
        Live::new(root.to_owned(), root.join("home"), root.join("config"))
    }

    fn proof_row(dir: &Path, sid: &str) {
        let line = crate::tracked::event_line(&crate::tracked::EventFields {
            target_session_id: sid,
            ..crate::tracked::EventFields::new(
                crate::time::Timestamp::from_epoch(1_797_768_600),
                "teams",
                "send",
                "lead",
                ID,
                "",
                "",
                "main",
                "orch",
                "Teams gateway unreachable since 12:00Z",
                "",
            )
        });
        fs::write(dir.join("events.jsonl"), line).expect("journal");
    }

    fn hard(outcome: &Submitted) -> bool {
        matches!(outcome, Submitted::No(Refusal::Hard, _))
    }

    #[test]
    fn a_pin_outside_this_fleet_is_refused_before_any_journal_read_or_input() {
        let root = scratch("outside");
        let elsewhere = scratch("outside-other");
        let dir = session(&elsewhere, "orch", SID);
        proof_row(&dir, SID);
        let before = fs::read(dir.join("events.jsonl")).expect("journal");
        let target = LocalTarget {
            session_dir: dir.clone(),
            session_id: SID.to_owned(),
            seat: "lead".to_owned(),
        };
        let effects = live(&root);
        let outcome = effects.notify(&target, "row", ID);
        assert!(hard(&outcome), "{outcome:?}");
        assert_eq!(
            effects.notified(&target, ID),
            Ok(false),
            "an outside pin proves nothing, whatever its journal holds"
        );
        assert_eq!(fs::read(dir.join("events.jsonl")).expect("journal"), before);
        // The same directory reached through another name is outside too.
        let dotted = LocalTarget {
            session_dir: root
                .join("sessions")
                .join("..")
                .join("sessions")
                .join("orch"),
            ..target
        };
        assert!(hard(&effects.notify(&dotted, "row", ID)));
        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_dir_all(elsewhere);
    }

    #[test]
    fn a_pin_through_a_linked_sessions_directory_is_outside_the_fleet() {
        let root = scratch("linked");
        let elsewhere = scratch("linked-other");
        let dir = session(&elsewhere, "orch", SID);
        proof_row(&dir, SID);
        let before = fs::read(dir.join("events.jsonl")).expect("journal");
        std::os::unix::fs::symlink(elsewhere.join("sessions"), root.join("sessions"))
            .expect("link the sessions directory");
        let target = LocalTarget {
            session_dir: root.join("sessions").join("orch"),
            session_id: SID.to_owned(),
            seat: "lead".to_owned(),
        };
        let effects = live(&root);
        let outcome = effects.notify(&target, "row", ID);
        assert!(hard(&outcome), "{outcome:?}");
        assert_eq!(effects.notified(&target, ID), Ok(false));
        assert_eq!(fs::read(dir.join("events.jsonl")).expect("journal"), before);
        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_dir_all(elsewhere);
    }

    #[test]
    fn an_unreadable_fleet_directory_leaves_the_proof_pending() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = scratch("unproven");
        let dir = session(&root, "orch", SID);
        proof_row(&dir, SID);
        let target = LocalTarget {
            session_dir: dir,
            session_id: SID.to_owned(),
            seat: "lead".to_owned(),
        };
        let effects = live(&root);
        let sessions = root.join("sessions");
        // Not searchable: the session directory's metadata cannot be read.
        fs::set_permissions(&sessions, fs::Permissions::from_mode(0o600)).expect("chmod");
        let proof = effects.notified(&target, ID);
        let outcome = effects.notify(&target, "row", ID);
        fs::set_permissions(&sessions, fs::Permissions::from_mode(0o700)).expect("restore");
        assert_eq!(
            proof,
            Err(super::Unreadable),
            "an unproven read is not a miss"
        );
        assert!(
            matches!(outcome, Submitted::No(Refusal::Transient, _)),
            "{outcome:?}"
        );
        assert_eq!(effects.notified(&target, ID), Ok(true));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_pin_of_another_incarnation_or_seat_is_refused_before_input() {
        let root = scratch("incarnation");
        let dir = session(&root, "orch", OTHER);
        let effects = live(&root);
        let pinned = LocalTarget {
            session_dir: dir.clone(),
            session_id: SID.to_owned(),
            seat: "lead".to_owned(),
        };
        let outcome = effects.notify(&pinned, "row", ID);
        assert!(hard(&outcome), "{outcome:?}");
        assert!(
            !dir.join("events.jsonl").exists(),
            "a refused pin writes no row"
        );
        let _ = session(&root, "orch", SID);
        let colead = LocalTarget {
            seat: "colead".to_owned(),
            ..pinned
        };
        let outcome = effects.notify(&colead, "row", ID);
        assert!(hard(&outcome), "{outcome:?}");
        assert!(!dir.join("events.jsonl").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn the_proof_needs_the_pinned_incarnation_in_this_fleet() {
        let root = scratch("proof");
        let dir = session(&root, "orch", SID);
        let effects = live(&root);
        let target = LocalTarget {
            session_dir: dir.clone(),
            session_id: SID.to_owned(),
            seat: "lead".to_owned(),
        };
        assert_eq!(effects.notified(&target, ID), Ok(false));
        proof_row(&dir, OTHER);
        assert_eq!(effects.notified(&target, ID), Ok(false));
        proof_row(&dir, SID);
        assert_eq!(effects.notified(&target, ID), Ok(true));
        let _ = fs::remove_dir_all(root);
    }
}
