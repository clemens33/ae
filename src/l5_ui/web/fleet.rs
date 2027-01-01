//! The fleet line of `ae web` (`Sessions S · Agents N · Working W · Background B`): the running
//! sessions of the fleet read and the counts the app's sidebar summary shows
//! (agents, working, background and needs-you), folded by the app's own model from
//! the same reads, on a thread of its own so no page poll waits for tmux.
//!
//! `fold` feeds the app's [`crate::app::fleet::rows`] exactly as the app's
//! reader does and counts them with `crate::app::fleet::summary`. A [`Watch`]
//! reads every [`CADENCE`] while a page asked within [`IDLE`], and keeps the
//! newest count; a count older than [`STALE`] is no count, so a read that
//! hangs reads as unknown, never as an old number.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use super::clock::Clock;
use crate::console::needs::Section;
use crate::console::{self, Panes};
use crate::digest::Status;
use crate::inventory::ServerId;
use crate::listing::World;
use crate::theme::FleetOrder;
use crate::time::Timestamp;
use crate::tmux::PickerSession;

/// How often the fleet is read while a page asks: the app's own refresh.
pub const CADENCE: Duration = Duration::from_secs(crate::board::follow::POLL_SECS);

/// A count older than this is none: three missed reads.
pub const STALE: Duration = Duration::from_secs(3 * crate::board::follow::POLL_SECS);

/// How long after a page's last ask the fleet is still read.
pub const IDLE: Duration = Duration::from_mins(1);

/// How often the watch's thread looks whether a read is due or it is gone.
const WAKE: Duration = Duration::from_millis(250);

/// The fleet in numbers: the running sessions, then as the app's sidebar
/// summary counts it the live agents of the running sessions, how many of them
/// work, how many run background jobs and how many sessions need the human.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Count {
    /// Sessions the read proves running, the proved orchestrator not among
    /// them; each counts once, whatever its seats.
    pub sessions: usize,
    /// Live seats of the running sessions.
    pub agents: usize,
    /// Live seats with the working mark.
    pub working: usize,
    /// Live seats with the background mark.
    pub background: usize,
    /// Sessions that need the human.
    pub needy: usize,
    /// A running session's seats or a non-holder session's liveness are
    /// unknown. The session, agent, working and background counts are lower bounds.
    pub partial: bool,
    /// The fleet's ordinary counts are unavailable, but the relay read has a reason.
    pub unavailable: bool,
    /// The unread relay count or its proof failure.
    pub unread_relays: Option<crate::digest::UnreadRelayCount>,
    /// The first [`DEAD_SHOWN`] dead seats of the running sessions as (session, seat).
    pub dead: Vec<(String, String)>,
    /// How many dead seats there are.
    pub dead_total: usize,
    /// Name to checkpoint identity, sidebar verdict and last activity.
    pub live: BTreeMap<String, (String, &'static str, Option<i64>)>,
}

/// The most dead seats one count names.
pub const DEAD_SHOWN: usize = 20;

/// The dead seats of the running sessions, by `ae list`'s rule. A name that
/// `relaunch` would refuse is left out: the page offers the command to paste.
fn dead_seats(world: &World) -> Vec<(String, String)> {
    world
        .sessions
        .iter()
        .filter(|entry| {
            entry.status == Status::Running && crate::config::is_session_name(&entry.name)
        })
        .flat_map(|entry| {
            entry
                .agents
                .iter()
                .filter(|agent| {
                    (agent.alive == Some(false)
                        || agent.reason == Some(crate::attention::Reason::Dead))
                        && crate::config::is_agent_name(&agent.name)
                })
                .map(|agent| (entry.name.clone(), agent.name.clone()))
        })
        .collect()
}

/// The [`Count`] of one fleet read, folded as the app's reader folds it: the
/// seat facts of every session that is not stopped, the needs of every such
/// session that asks for attention, read by `needs`, the sidebar rows without
/// the proved role `holder`, then the sidebar's summary over every row,
/// stopped ones included. The human's fleet order only arranges the rows and
/// the summary adds them all, so the count reads no order.
///
/// `sessions` counts the running sessions of the same `world`, `holder` not
/// among them. A non-holder session whose liveness is unknown is not counted,
/// though the summary counts any seats it publishes, so it makes the count
/// `partial` as a running session with unknown seats does.
#[must_use]
pub(crate) fn fold(
    world: &World,
    dirs: &BTreeMap<String, PathBuf>,
    picker: Option<&[PickerSession]>,
    holder: Option<&str>,
    now: Timestamp,
    needs: &mut dyn FnMut(&str, &Path) -> Result<Section, String>,
) -> Count {
    let facts = world
        .sessions
        .iter()
        .filter(|entry| entry.status != Status::Stopped)
        .map(|entry| (entry.name.clone(), crate::app::facts_of(entry, picker, now)))
        .collect();
    let sections = world
        .sessions
        .iter()
        .filter(|entry| entry.attention.is_some() && entry.status != Status::Stopped)
        .filter_map(|entry| {
            let dir = dirs.get(&entry.name)?;
            let section = needs(&entry.name, dir).ok()?;
            Some((entry.name.clone(), section))
        })
        .collect();
    let rows = crate::app::fleet::rows(
        world,
        holder,
        &facts,
        &BTreeMap::new(),
        &FleetOrder::EMPTY,
        &sections,
        None,
        now,
    );
    let sum = crate::app::fleet::summary(&rows);
    let words: BTreeMap<_, _> = rows
        .rows
        .iter()
        .map(|row| {
            use crate::app::fleet::Counts;
            use crate::theme::Mark;
            let label = match &row.counts {
                Counts::Stopped => "stopped",
                _ if row.needy || row.mark == Mark::NeedsYou => "needs you",
                Counts::Marks(marks) => match marks
                    .iter()
                    .map(|m| m.0)
                    .find(|m| !matches!(m, Mark::Dead | Mark::Stale))
                {
                    Some(Mark::NeedsYou) => "needs you",
                    Some(Mark::Working | Mark::Background) => "works",
                    Some(Mark::WaitingAgent) => "waits",
                    Some(Mark::Idle | Mark::Done) => "rests",
                    _ => "unknown",
                },
                Counts::Unknown => "unknown",
            };
            (row.name.as_str(), label)
        })
        .collect();
    let others = || {
        world
            .sessions
            .iter()
            .filter(|entry| Some(entry.name.as_str()) != holder)
    };
    let mut dead = dead_seats(world);
    let dead_total = dead.len();
    dead.truncate(DEAD_SHOWN);
    Count {
        live: others()
            .filter_map(|entry| {
                let label = *words.get(entry.name.as_str())?;
                Some((
                    entry.name.clone(),
                    (entry.session_uuid.clone()?, label, entry.last_active_epoch),
                ))
            })
            .collect(),
        sessions: others()
            .filter(|entry| entry.status == Status::Running)
            .count(),
        agents: sum.agents,
        working: sum.working,
        background: sum.background,
        needy: sum.needy,
        partial: sum.unknown || others().any(|entry| entry.status == Status::Unknown),
        unavailable: false,
        unread_relays: world.unread_relay_count(),
        dead,
        dead_total,
    }
}

/// The fleet under state root `root` counted now, from the reads the app's
/// reader takes: one fleet read, the seats `server` publishes and the role
/// census; each session's needs from that read's own records and pane
/// listings. A lost fleet source makes the ordinary counts unavailable.
/// The result is absent if that read has no relay count or reason to show.
#[must_use]
pub fn read(root: &Path, server: Option<&ServerId>) -> Option<Count> {
    let now = Timestamp::now();
    let read = crate::fleet_read::world_read(root, &mut crate::session::RecordSnapshot::read);
    if read.world.losses > 0 {
        return unavailable(&read.world);
    }
    let records: BTreeMap<&Path, _> = read
        .snapshot
        .sessions
        .iter()
        .filter_map(|session| session.candidate.durable.as_ref())
        .map(|durable| (durable.path.as_path(), &durable.snapshot))
        .collect();
    let dirs: BTreeMap<String, PathBuf> = read
        .snapshot
        .sessions
        .iter()
        .filter_map(|session| {
            let durable = session.candidate.durable.as_ref()?;
            Some((session.candidate.name.clone(), durable.path.clone()))
        })
        .collect();
    let mut stamps = BTreeMap::new();
    let picker = server.and_then(|s| crate::transport::stamped_picker(s, &mut stamps));
    // A failed or damaged census proves no holder: nothing is hidden, as in
    // the app's sidebar.
    let holder = crate::settings_menu::role_holder(root).ok().flatten();
    // As the app's reader: tmux is asked again only for a session this read
    // holds no record of.
    let mut needs = |name: &str, dir: &Path| {
        let Some(snapshot) = records.get(dir) else {
            return console::needs_of(name, dir);
        };
        let panes = read
            .panes
            .get(dir)
            .cloned()
            .map_or(Panes::Observe, Panes::Listed);
        console::lead_pair_at(dir)
            .and_then(|lead_pair| console::needs_in(name, dir, snapshot, lead_pair, panes))
    };
    let mut count = fold(
        &read.world,
        &dirs,
        picker.as_deref(),
        holder.as_deref(),
        now,
        &mut needs,
    );
    let ids = crate::fleet_read::topic_ids(&read.snapshot);
    count.live.retain(|name, (id, word, _)| {
        let Some(&(uuid, record)) = ids.get(name.as_str()) else {
            return false;
        };
        let same_server = |(s, app): (&crate::meta::Selector, _)| {
            read.sockets.known_same(&ServerId::Selected(s.clone()), app)
        };
        uuid == id.as_str()
            && match stamps.get(name) {
                None => *word == "stopped",
                Some(stamp) => {
                    *word != "stopped"
                        && stamp == uuid
                        && record
                            .server
                            .entitles()
                            .zip(server)
                            .is_some_and(same_server)
                }
            }
    });
    Some(count)
}

/// A lost fleet census rules out the ordinary counts. The relay read may
/// still have a proved count or an explanation that must reach the page.
fn unavailable(world: &World) -> Option<Count> {
    world.unread_relay_count().map(|count| Count {
        unavailable: true,
        unread_relays: Some(count),
        ..Count::default()
    })
}

/// What a watch and its thread share: the newest read's count (`None` for a
/// failed read) with the moment it finished, and the moment a page last asked.
#[derive(Default)]
struct Slot {
    kept: Option<(Instant, Option<Count>)>,
    asked: Option<Instant>,
}

/// A thread that counts the fleet every [`CADENCE`] while a page asked within
/// [`IDLE`], and keeps the newest count. With no page asking it reads nothing.
/// The thread holds the slot only weakly: between reads it ends within
/// [`WAKE`] after the watch is dropped, and a read under way runs to its end
/// and then ends the thread without keeping its count.
pub struct Watch {
    slot: Arc<Mutex<Slot>>,
    clock: Arc<dyn Clock>,
}

impl Watch {
    /// Start counting with `read`, every moment taken from `clock`.
    ///
    /// # Errors
    ///
    /// Why the thread could not be started.
    pub fn start(
        clock: Arc<dyn Clock>,
        mut read: impl FnMut() -> Option<Count> + Send + 'static,
    ) -> std::io::Result<Self> {
        let slot: Arc<Mutex<Slot>> = Arc::default();
        let (shared, stamp) = (Arc::downgrade(&slot), Arc::clone(&clock));
        std::thread::Builder::new()
            .name("ae-web-fleet".to_owned())
            .spawn(move || {
                while let Some(due) = due(&shared, stamp.as_ref()) {
                    if due {
                        let count = read();
                        let Some(held) = shared.upgrade() else {
                            return;
                        };
                        held.lock().unwrap_or_else(PoisonError::into_inner).kept =
                            Some((stamp.now(), count));
                    }
                    std::thread::sleep(WAKE);
                }
            })?;
        Ok(Self { slot, clock })
    }

    /// A page polled: the fleet is read for [`IDLE`] from now.
    pub fn ask(&self) {
        // The moment is taken under the lock, so a later ask never loses to an
        // earlier one that waited for the slot.
        let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        slot.asked = Some(self.clock.now());
    }

    /// The newest read's count at once: `None` when no read has finished yet,
    /// the newest failed, or it is older than [`STALE`].
    #[must_use]
    pub fn count(&self) -> Option<Count> {
        let now = self.clock.now();
        let slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        let (at, count) = slot.kept.as_ref()?;
        if now.saturating_duration_since(*at) < STALE {
            count.clone()
        } else {
            None
        }
    }
}

/// Whether the thread reads now: a page asked within [`IDLE`] and no read
/// finished within [`CADENCE`]. `None` once the watch is gone.
fn due(shared: &Weak<Mutex<Slot>>, clock: &dyn Clock) -> Option<bool> {
    let held = shared.upgrade()?;
    let slot = held.lock().unwrap_or_else(PoisonError::into_inner);
    let now = clock.now();
    let wanted = slot
        .asked
        .is_some_and(|at| now.saturating_duration_since(at) < IDLE);
    let old = slot
        .kept
        .as_ref()
        .is_none_or(|(at, _)| now.saturating_duration_since(*at) >= CADENCE);
    Some(wanted && old)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super::{Count, DEAD_SHOWN, IDLE, STALE, Slot, Watch, due, fold};
    use crate::attention::Reason;
    use crate::digest::{AgentEntry, SessionEntry, Status};
    use crate::listing::World;
    use crate::time::Timestamp;
    use crate::web::clock::{Clock, ManualClock};

    const TICK: Duration = Duration::from_nanos(1);

    fn entry(name: &str, status: Status, attention: Option<Reason>) -> SessionEntry {
        let mut entry = SessionEntry::new(name, status);
        entry.attention = attention;
        entry
    }

    /// The app's reader reads a session's needs only when the session has
    /// attention and is not stopped (`app/loader.rs`, the needs fold); the
    /// web fold reads the same sessions, so its needy count is the sidebar's.
    #[test]
    fn the_fold_reads_needs_only_where_the_apps_reader_does() {
        let now = Timestamp::from_epoch(1_000);
        let world = World::new(
            now,
            vec![
                entry("asks", Status::Running, Some(Reason::WaitingUser)),
                entry("quiet", Status::Running, None),
                entry("gone", Status::Stopped, Some(Reason::WaitingUser)),
            ],
        );
        let dirs: BTreeMap<String, PathBuf> = ["asks", "quiet", "gone"]
            .into_iter()
            .map(|name| (name.to_owned(), PathBuf::from(name)))
            .collect();
        let mut read = Vec::new();
        let mut needs = |name: &str, _: &Path| {
            read.push(name.to_owned());
            Err("no needs in this test".to_owned())
        };
        let count = fold(&world, &dirs, None, None, now, &mut needs);
        assert_eq!(read, ["asks"], "only the running session that asks is read");
        assert_eq!(count.needy, 0, "an unread section needs nobody");
    }

    /// Oracle (owner words 2026-11-29 16:35Z, "how many ae sessions"): the session
    /// count is the running sessions whose seats the agent count sums. The proved
    /// role holder and a stopped session do not count; unknown liveness is no
    /// running session but lowers every count; a namesake without the role counts
    /// once, a session with no seat facts included.
    #[test]
    fn the_session_count_is_the_running_sessions_the_agent_count_sums() {
        let now = Timestamp::from_epoch(1_000);
        let world = World::new(
            now,
            vec![
                SessionEntry::new("a", Status::Running),
                SessionEntry::new("b", Status::Running),
                SessionEntry::new("c", Status::Unknown),
                SessionEntry::new("d", Status::Stopped),
                SessionEntry::new("orch", Status::Running),
            ],
        );
        let dirs = BTreeMap::new();
        let mut needs = |_: &str, _: &Path| Err("no needs in this test".to_owned());
        let held = fold(&world, &dirs, None, Some("orch"), now, &mut needs);
        assert_eq!(
            held.sessions, 2,
            "two running sessions, the proved holder not counted"
        );
        assert_eq!(held.agents, 0, "no seat facts are counted");
        assert!(held.partial, "an unread session lowers every count");
        let bare = fold(&world, &dirs, None, None, now, &mut needs);
        assert_eq!(
            bare.sessions, 3,
            "a namesake without the role is an ordinary session"
        );
        let empty = fold(
            &World::new(now, Vec::new()),
            &dirs,
            None,
            None,
            now,
            &mut needs,
        );
        assert_eq!(empty.sessions, 0);
        assert!(!empty.partial);
    }

    /// Oracle: an unknown-liveness session whose seats the listener's server
    /// publishes is no running session, but the existing agent rule counts its
    /// seat, so the read must be partial: the session count is a lower bound and
    /// the footer says so. Without this arm the `partial` OR is dead code.
    #[test]
    fn an_unproven_liveness_with_published_seats_still_lowers_the_counts() {
        let now = Timestamp::from_epoch(1_000);
        let world = World::new(now, vec![SessionEntry::new("half", Status::Unknown)]);
        let picker = [crate::tmux::PickerSession {
            name: "half".to_owned(),
            id: "$1".to_owned(),
            rank: 0,
            glyph: String::new(),
            main_pane: String::new(),
            branch: String::new(),
            agents: "v1;1000;3600;seat:profile:working:%1".to_owned(),
            activity: None,
            created_at: None,
            goal: String::new(),
        }];
        let dirs = BTreeMap::new();
        let mut needs = |_: &str, _: &Path| Err("no needs in this test".to_owned());
        let count = fold(&world, &dirs, Some(&picker), None, now, &mut needs);
        assert_eq!(count.sessions, 0, "unknown liveness is no running session");
        assert_eq!(count.agents, 1, "the agent rule counts its published seat");
        assert!(
            count.partial,
            "the session count is therefore a lower bound"
        );
    }

    #[test]
    fn rw_a_lost_fleet_source_preserves_independent_relay_evidence() {
        use crate::digest::{UnreadEntry, UnreadRelayCount, UnreadRelays};
        use crate::inventory::FailedSource;
        let mut entry = SessionEntry::new("orch", Status::Running);
        entry.unread_relays = Some(UnreadRelays {
            entries: vec![UnreadEntry {
                id: "ae-r".to_owned(),
                session: "work".to_owned(),
                mark: "retired".to_owned(),
            }],
            ..UnreadRelays::default()
        });
        let mut world = World::new(Timestamp::from_epoch(0), vec![entry]).with_losses(&[
            FailedSource::WorktreeRoot(PathBuf::from("/state/worktrees")),
        ]);
        assert_eq!(
            super::unavailable(&world),
            Some(Count {
                unavailable: true,
                unread_relays: Some(UnreadRelayCount::Known {
                    count: 1,
                    incomplete: false
                }),
                ..Count::default()
            })
        );
        world.sessions[0].unread_relays = None;
        world.relay_read.unknown = Some("session census lost".to_owned());
        assert_eq!(
            super::unavailable(&world),
            Some(Count {
                unavailable: true,
                unread_relays: Some(UnreadRelayCount::Unknown("session census lost".to_owned())),
                ..Count::default()
            })
        );
        world.relay_read.unknown = None;
        assert_eq!(super::unavailable(&world), None);
    }

    /// The dead seats are those of running sessions `ae list` marks dead; at
    /// most [`DEAD_SHOWN`] are named, and `dead_total` counts them all.
    #[test]
    fn the_dead_seats_of_running_sessions_are_named_up_to_the_cap() {
        let seat = |name: &str, alive, reason| AgentEntry {
            name: name.to_owned(),
            alive,
            reason,
            ..AgentEntry::default()
        };
        let now = Timestamp::from_epoch(1_000);
        let mut needs = |_: &str, _: &Path| Err("no needs in this test".to_owned());
        let mut count = |sessions| {
            let world = World::new(now, sessions);
            fold(&world, &BTreeMap::new(), None, None, now, &mut needs)
        };
        let mut live = SessionEntry::new("live", Status::Running);
        live.agents = vec![
            seat("up", Some(true), None),
            seat("gone", Some(false), None),
            seat("flagged", Some(true), Some(Reason::Dead)),
            seat("unseen", None, None),
        ];
        let mut stopped = SessionEntry::new("stopped", Status::Stopped);
        stopped.agents = vec![seat("cold", Some(false), None)];
        let mut unknown = SessionEntry::new("unknown", Status::Unknown);
        unknown.agents = vec![seat("lost", Some(false), None)];
        let named = count(vec![live, stopped, unknown]);
        let seats: Vec<(&str, &str)> = named
            .dead
            .iter()
            .map(|(session, seat)| (session.as_str(), seat.as_str()))
            .collect();
        assert_eq!(seats, [("live", "gone"), ("live", "flagged")]);
        assert_eq!(named.dead_total, 2);

        let mut many = SessionEntry::new("many", Status::Running);
        many.agents = (0..=DEAD_SHOWN)
            .map(|n| seat(&format!("seat{n}"), Some(false), None))
            .collect();
        let capped = count(vec![many]);
        assert_eq!(capped.dead.len(), DEAD_SHOWN);
        assert_eq!(capped.dead_total, DEAD_SHOWN + 1);
    }

    /// A count is kept while it is younger than STALE, and none from then on
    /// (the plan: the newest read's count while younger than STALE, else none).
    #[test]
    fn a_count_is_kept_while_it_is_younger_than_stale() {
        let clock = Arc::new(ManualClock::new(1_000));
        let count = Count {
            sessions: 1,
            agents: 2,
            working: 1,
            background: 0,
            needy: 0,
            partial: false,
            unavailable: false,
            unread_relays: None,
            dead: Vec::new(),
            dead_total: 0,
            live: BTreeMap::new(),
        };
        let watch = Watch {
            slot: Arc::new(Mutex::new(Slot {
                kept: Some((clock.now(), Some(count.clone()))),
                asked: None,
            })),
            clock: Arc::clone(&clock) as Arc<dyn Clock>,
        };
        clock.advance(
            STALE
                .checked_sub(TICK)
                .expect("STALE is longer than a tick"),
        );
        assert_eq!(watch.count(), Some(count), "just younger than STALE");
        clock.advance(TICK);
        assert_eq!(watch.count(), None, "a count STALE old is none");
    }

    /// The fleet is read for IDLE from a page's ask and not after (the plan:
    /// an ask reads for IDLE from now); once the last strong slot reference
    /// drops, `due` answers None.
    #[test]
    fn the_fleet_is_due_for_idle_after_an_ask_and_not_after() {
        let clock = ManualClock::new(1_000);
        let slot = Arc::new(Mutex::new(Slot {
            kept: None,
            asked: Some(clock.now()),
        }));
        let shared = Arc::downgrade(&slot);
        clock.advance(IDLE.checked_sub(TICK).expect("IDLE is longer than a tick"));
        assert_eq!(due(&shared, &clock), Some(true), "just inside IDLE");
        clock.advance(TICK);
        assert_eq!(
            due(&shared, &clock),
            Some(false),
            "an ask IDLE old reads nothing"
        );
        drop(slot);
        assert_eq!(
            due(&shared, &clock),
            None,
            "due is None once the slot is dropped"
        );
    }
}
