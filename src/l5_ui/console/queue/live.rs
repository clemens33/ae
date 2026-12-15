//! The queue's production I/O: the seat proof through the helpers' own
//! binding, each line's own draft record, and one attempt through the
//! console's locks, admission and tracked path.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::{Bind, Carrying, Dest, Io, Owner, Step, direct_uncertain};
use crate::console::waiting::{self, Admission, Attempt, Key, RecordProof, Row, Settled};
use crate::console::{Console, submit, term};
use crate::deliver::{self, Readiness};
use crate::store::{self, DraftRecord};
use crate::tracked::{self, ReasonClass, WaitClass};

/// How long a save waits for a busy draft guard before it gives up.
const SAVE_BOUND: Duration = Duration::from_secs(30);

/// The body a Send's seat proof is made with: the words are proven again by
/// every attempt.
const PROOF_BODY: &str = "a waiting line";

/// The records this process holds: every waiting line's own, and each
/// session's composer record a window registered.
#[derive(Default)]
pub(crate) struct Live {
    records: Mutex<HashMap<(PathBuf, String), DraftRecord>>,
    composers: Mutex<HashMap<PathBuf, Arc<DraftRecord>>>,
    /// The line whose attempt the writer lease refused last, and the place its
    /// refusal named: taken once by [`Io::held_at`], so a lease record that
    /// no refusal read is never named.
    refused: Mutex<Option<(String, String)>>,
    #[cfg(test)]
    carry: Mutex<Option<super::TestCarry>>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Live {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Carry each ask through `carry` from now on.
    #[cfg(test)]
    pub(crate) fn carry_with(&self, carry: super::TestCarry) {
        *locked(&self.carry) = Some(carry);
    }

    /// The seat a test carry stands for: a unit test has no tmux pane, so
    /// the seat named in `dest`'s recorded server is taken as proven, and
    /// every lock and admission stays real. `None` without a test carry.
    #[cfg(test)]
    fn fixture_seat(&self, dest: &Dest, seat: &str) -> Option<Result<tracked::Bound, String>> {
        locked(&self.carry).as_ref()?;
        let console = dest.console();
        let name = console.name();
        let server = tracked::named_server(console.dir(), name, name);
        Some(
            server
                .map_err(|why| why.message())
                .map(|server| tracked::Bound {
                    server,
                    session: crate::tmux::SessionIdentity {
                        id: "$0".to_owned(),
                        created: "0".to_owned(),
                    },
                    pane: "%1".to_owned(),
                    slot: "main".to_owned(),
                    name: seat.to_owned(),
                    launch: String::new(),
                }),
        )
    }

    /// A seat outside a test is always read from tmux.
    #[cfg(not(test))]
    #[expect(
        clippy::unused_self,
        reason = "the test build stands a fixture seat in for tmux"
    )]
    fn fixture_seat(&self, _: &Dest, _: &str) -> Option<Result<tracked::Bound, String>> {
        None
    }

    /// What holds a queued line's seat now, from one read of it before
    /// anything is typed; `None` when it is ready. A direct line and a
    /// fixture seat, which has no pane, are not read.
    fn not_ready(&self, item: &Carrying, console: &Console) -> Option<WaitClass> {
        if item.direct || self.fixture_seat(&item.dest, &item.seat).is_some() {
            return None;
        }
        let own = term::own_session(console.dir());
        seat_not_ready(&item.dest.dir, &item.dest.session, &own, &item.bound)
    }

    /// One ask carried: through the test's carry when one is set.
    #[cfg(test)]
    fn carry(&self, carry: term::Carry, (bound, attended): (&tracked::Bound, bool)) -> Carried {
        let test = locked(&self.carry).clone();
        match test {
            Some(test) => (test(carry), None, None, None),
            None => carry.run_waiting(bound, attended),
        }
    }

    /// One ask carried through the tracked path.
    #[cfg(not(test))]
    #[expect(
        clippy::unused_self,
        reason = "the test build carries through a seam it holds"
    )]
    fn carry(&self, carry: term::Carry, (bound, attended): (&tracked::Bound, bool)) -> Carried {
        carry.run_waiting(bound, attended)
    }

    /// Forget `stale`, a composer record whose session was replaced, so the
    /// same instance can open the new one; a record adopted since stays.
    pub(crate) fn evict(&self, stale: &Arc<DraftRecord>) {
        if let Some(dir) = stale.dir() {
            let mut composers = locked(&self.composers);
            if composers
                .get(&dir)
                .is_some_and(|held| Arc::ptr_eq(held, stale))
            {
                composers.remove(&dir);
            }
        }
    }

    /// The composer record of its session: a recovered draft is consumed
    /// through it, and a quit keeps an unsaved line in it.
    pub(crate) fn adopt(&self, composer: &Arc<DraftRecord>) {
        if let Some(dir) = composer.dir() {
            locked(&self.composers).insert(dir, Arc::clone(composer));
        }
    }
}

/// What one carry said, its receipt, its failure, and what it said before
/// any delivery began.
type Carried = (
    String,
    Option<tracked::Receipt>,
    Option<tracked::Failed>,
    Option<String>,
);

/// What holds the seat `bound` names in session `session` (state directory
/// `dir`, sent from `own`) now, from one read before anything is typed;
/// `None` when it is ready or ae cannot read its input box.
pub(crate) fn seat_not_ready(
    dir: &std::path::Path,
    session: &str,
    own: &str,
    bound: &tracked::Bound,
) -> Option<WaitClass> {
    match deliver::ready_now(&request((dir, session), bound, own)) {
        Readiness::Ready | Readiness::Unmodelled => None,
        Readiness::Dead => Some(WaitClass::NotRunning),
        Readiness::Held(gate) => gate.waitable(),
    }
}

/// Whether ae can read the input box of the seat `bound` names in session
/// `session` (state directory `dir`, sent from `own`).
pub(crate) fn seat_modelled(
    dir: &std::path::Path,
    session: &str,
    own: &str,
    bound: &tracked::Bound,
) -> bool {
    deliver::modelled(&request((dir, session), bound, own))
}

/// The session `dir` and `session` name, as a delivery request for
/// `bound`'s pane.
fn request<'a>(
    (dir, session): (&'a std::path::Path, &'a str),
    bound: &'a tracked::Bound,
    own: &'a str,
) -> deliver::Request<'a> {
    deliver::Request {
        dir,
        server: &bound.server,
        pane: &bound.pane,
        logged_target: &bound.name,
        target_session: session,
        pane_slot: &bound.slot,
        own_session: own,
        action: tracked::Kind::Ask.action(),
        reference: "",
        actor: tracked::CONSOLE_SINK,
        body: PROOF_BODY,
        shape: deliver::Shape::Send,
        defer: Duration::ZERO,
        composed: crate::tool::Composed::NONE,
    }
}

/// The place of an app's pane in the writer lease its attempt holds, as the
/// app's own submit wrote it: emptied before the lease goes (a crash skips
/// this). A chat writes none.
struct Holder<'a>(Option<&'a std::fs::File>);

impl<'a> Holder<'a> {
    fn note(lease: &'a std::fs::File, owner: &Owner) -> Self {
        let Owner::App { holder, .. } = owner else {
            return Self(None);
        };
        let _ = store::SessionStore::console_writer_note(lease, holder);
        Self(Some(lease))
    }
}

impl Drop for Holder<'_> {
    fn drop(&mut self) {
        if let Some(lease) = self.0 {
            let _ = store::SessionStore::console_writer_note(lease, b"");
        }
    }
}

/// The window that sent the line still owns what it proved at the Send, and
/// the destination is still the session it was.
fn owns(owner: &Owner, dest: &Dest, console: &Console) -> Result<(), String> {
    match owner {
        Owner::App { pair, source, .. } => term::still(pair, source.console().seats())?,
        Owner::Chat {
            pair,
            source,
            server,
            me,
        } => {
            let source = source.console();
            term::still(pair, source.seats())?;
            term::owns(&source, server.as_ref(), me.as_deref())
                .unwrap_or_else(|| Err("tmux did not answer who owns the input".to_owned()))?;
        }
        #[cfg(test)]
        Owner::Fake(check) => return check(),
    }
    if let Some(route) = &dest.redirect {
        return route.verify(console);
    }
    let name = console.name();
    tracked::named_server(console.dir(), name, name)
        .map(drop)
        .map_err(|why| why.message())
}

/// The first line of `said` that holds text.
fn first_line(said: &str) -> &str {
    said.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("it can no longer be proven")
}

/// Which field of the seat moved between two proofs.
pub(crate) fn moved(then: &tracked::Bound, now: &tracked::Bound) -> &'static str {
    if then.server != now.server {
        "server"
    } else if then.session != now.session {
        "tmux session"
    } else if then.pane != now.pane {
        "pane"
    } else if then.slot != now.slot {
        "slot"
    } else if then.name != now.name {
        "name"
    } else {
        "launch"
    }
}

/// End the attempt before any input with `words`, the line's words back.
fn failed(begin: &mut dyn FnMut() -> Result<(), String>, words: String) -> Step {
    match begin() {
        Ok(()) => Step::Settled(Settled::Failed(words)),
        Err(_) => Step::Stopped,
    }
}

impl Io for Live {
    fn bind(&self, dest: &Dest, seat: &str) -> Result<Bind, String> {
        let console = dest.console();
        let sender = tracked::Sender {
            display: tracked::CONSOLE_SINK.to_owned(),
            slot: String::new(),
            session: console.name().to_owned(),
        };
        let own = term::own_session(console.dir());
        if let Some(fixture) = self.fixture_seat(dest, seat) {
            let bound = fixture?;
            let key = Key {
                session: dest.uuid.clone(),
                slot: bound.slot.clone(),
                name: bound.name.clone(),
            };
            return Ok(Bind {
                key,
                bound,
                direct: false,
            });
        }
        let tail = [seat.to_owned(), PROOF_BODY.to_owned()];
        let bound = tracked::bind_ask(console.dir(), &own, &sender, &tail)?;
        let direct = !seat_modelled(&dest.dir, &dest.session, &own, &bound);
        Ok(Bind {
            key: Key {
                session: dest.uuid.clone(),
                slot: bound.slot.clone(),
                name: bound.name.clone(),
            },
            bound,
            direct,
        })
    }

    fn publish(&self, dest: &Dest, record: &str, bytes: &[u8]) -> Result<RecordProof, String> {
        let until = Instant::now() + SAVE_BOUND;
        let draft = loop {
            match DraftRecord::open(&dest.dir, record) {
                Ok(draft) => break draft,
                Err(why)
                    if why.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < until => {}
                Err(why) => return Err(why.to_string()),
            }
        };
        let published = loop {
            match draft.publish(bytes) {
                Err(why)
                    if why.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < until => {}
                done => break done,
            }
        };
        if let Err(why) = published {
            let _ = draft.retire();
            return Err(why.to_string());
        }
        locked(&self.records).insert((dest.dir.clone(), record.to_owned()), draft);
        Ok(RecordProof {
            record: record.to_owned(),
        })
    }

    fn close_steer(&self, dest: &Dest, id: &str) -> Result<(), String> {
        submit::close_steer(dest.console().dir(), id)
    }

    fn delete(&self, dest: &Dest, record: &str) -> Result<(), String> {
        let held = locked(&self.records).remove(&(dest.dir.clone(), record.to_owned()));
        let draft = match held {
            Some(draft) => draft,
            None => DraftRecord::open(&dest.dir, record).map_err(|why| why.to_string())?,
        };
        draft.retire().map_err(|why| why.to_string())
    }

    fn consume(&self, _: &Dest, claim: &store::Claim) -> Result<(), String> {
        let dir = claim.record.parent().map(PathBuf::from).unwrap_or_default();
        let composer = locked(&self.composers).get(&dir).cloned();
        let composer = composer.ok_or("the recovered draft's composer is gone")?;
        composer
            .consume(claim)
            .map(drop)
            .map_err(|why| why.to_string())
    }

    fn kept(&self, dest: &Dest, record: &str) -> Option<Vec<u8>> {
        let records = locked(&self.records);
        let draft = records.get(&(dest.dir.clone(), record.to_owned()))?;
        match draft.own() {
            Ok(store::SourceRead::Ready(line)) if !line.is_empty() => Some(line),
            _ => None,
        }
    }

    fn held_at(&self, item: &Carrying) -> Option<String> {
        take_place(&mut locked(&self.refused), &item.id)
    }

    fn fallback(&self, dest: &Dest, line: &str) -> Result<(), String> {
        let composer = locked(&self.composers).get(&dest.dir).cloned();
        let composer = composer.ok_or("this session has no composer record")?;
        match composer.publish_if_empty(line.as_bytes()) {
            Ok(true) => Ok(()),
            Ok(false) => Err("the composer record holds another line".to_owned()),
            Err(why) => Err(why.to_string()),
        }
    }

    fn attempt(&self, item: &Carrying, begin: &mut dyn FnMut() -> Result<(), String>) -> Step {
        let console = item.dest.console();
        // The seat as the Send bound it, before any lock or read.
        match self.bind(&item.dest, &item.seat) {
            Ok(now) if now.bound == item.bound => {}
            Ok(now) => {
                let field = moved(&item.bound, &now.bound);
                return failed(
                    begin,
                    format!("{} changed while waiting ({field})", item.seat),
                );
            }
            Err(why) => {
                let why = first_line(&why).to_owned();
                return failed(
                    begin,
                    format!("{} changed while waiting ({why})", item.seat),
                );
            }
        }
        // The console's writer lease and admission, without waiting.
        let (lease, lock) = match term::send_locks_placed(&console) {
            Ok(locks) => {
                *locked(&self.refused) = None;
                locks
            }
            Err((why, place)) if why.class == ReasonClass::Held => {
                *locked(&self.refused) = place.map(|place| (item.id.clone(), place));
                return hold(item.direct, WaitClass::Held, begin);
            }
            Err((why, _)) => return failed(begin, why.text),
        };
        let _holder = Holder::note(&lease, &item.owner);
        let mut held = crate::events::Held::default();
        let owned = || owns(&item.owner, &item.dest, &console);
        let admitted = match submit::admit_external_locked(
            &mut held,
            console.dir(),
            console.name(),
            &item.id,
            owned,
            lock,
        ) {
            Ok(submit::Admission::Fresh(admitted)) => admitted,
            Ok(submit::Admission::Recorded(outcome)) => {
                // Its ask row already exists: that row decides, nothing is typed.
                if begin().is_err() {
                    return Step::Stopped;
                }
                let attempt = Attempt {
                    admission: Admission::Admitted,
                    row: Row::of(&outcome),
                    before: None,
                    failed: None,
                };
                return Step::Settled(waiting::settle(&attempt, &item.seat));
            }
            Err(why) if why.starts_with("cap-full:") => {
                return hold(item.direct, WaitClass::CapFull, begin);
            }
            Err(why) => return failed(begin, why),
        };
        // One read of the seat before anything is typed.
        if let Some(class) = self.not_ready(item, &console) {
            return hold(item.direct, class, begin);
        }
        if begin().is_err() {
            return Step::Stopped;
        }
        let carry = term::Carry::waiting(&console, &item.seat, item.body.clone(), item.minted)
            .bind_role(item.dest.redirect.clone());
        let pinned = (&item.bound, item.direct);
        let (mut failure, mut before) = (None, None);
        let finished = admitted.finish_with_receipt(&mut held, &item.id, || {
            let (said, receipt, fault, returned) = self.carry(carry, pinned);
            failure = fault;
            before = returned;
            (said, receipt)
        });
        if item.direct {
            let events = crate::console::complete_in(&mut held, console.dir())
                .map(|(events, _)| events)
                .unwrap_or_default();
            if direct_uncertain(&events, &item.id, true) {
                return Step::DirectUncertain;
            }
        }
        let attempt = Attempt {
            admission: Admission::Admitted,
            row: Row::of(&finished.outcome),
            before: before.as_deref(),
            failed: failure.as_ref(),
        };
        // An unknown outcome names what its delivery said, when it said any.
        match (waiting::settle(&attempt, &item.seat), &finished.outcome) {
            (Settled::Unknown(_), submit::Outcome::Unknown(_, said)) if !said.trim().is_empty() => {
                Step::Settled(Settled::Unknown(said.clone()))
            }
            // A direct line's one attempt waited and its delivery journaled the
            // abandonment row: that row is this attempt's, and the line fails.
            (settled @ Settled::Rearm(_), submit::Outcome::NotDelivered(_)) if item.direct => {
                Step::Abandoned(settled)
            }
            (settled, _) => Step::Settled(settled),
        }
    }
}

/// The place a refusal named for the line `id`, taken once; the place named
/// for another line stays where it is.
fn take_place(refused: &mut Option<(String, String)>, id: &str) -> Option<String> {
    match refused.take() {
        Some((of, place)) if of == id => Some(place),
        other => {
            *refused = other;
            None
        }
    }
}

/// A seat, lock or cap that is not free before the attempt began: a queued
/// line waits for `class`; a direct line gets its one attempt and never waits.
fn hold(direct: bool, class: WaitClass, begin: &mut dyn FnMut() -> Result<(), String>) -> Step {
    if !direct {
        return Step::Hold(class);
    }
    match begin() {
        Ok(()) => Step::Settled(Settled::Rearm(class)),
        Err(_) => Step::Stopped,
    }
}

#[cfg(test)]
mod tests {
    use super::take_place;

    /// A refusal's place goes to the line it was read for, and once.
    #[test]
    fn a_refused_place_is_taken_once_by_its_own_line_only() {
        let mut refused = Some(("a1".to_owned(), "work:0".to_owned()));
        assert_eq!(take_place(&mut refused, "a2"), None);
        assert_eq!(
            refused,
            Some(("a1".to_owned(), "work:0".to_owned())),
            "the place of another line stays"
        );
        assert_eq!(take_place(&mut refused, "a1").as_deref(), Some("work:0"));
        assert_eq!(refused, None);
        assert_eq!(take_place(&mut refused, "a1"), None);
    }
}
