//! One fleet read's owner: one record snapshot per durable source, one
//! cache, one assembly. [`world_read`] is the read; the rest serves it.

use crate::attention::Reason;
use crate::{
    digest, doors, inventory, listing, liveness, meta, read_gate, session, shape, time, tmux,
    transport,
};

/// The socket path each server answers with, asked once per server.
///
/// One read per DISTINCT server, however many sessions name it: a fleet on one
/// server is one question, not one per row.
pub(crate) struct SocketPaths {
    /// Who is asked. A parameter so the collision the cache exists to catch can
    /// be proven without two real servers.
    resolve: fn(&inventory::ServerId) -> Option<String>,
    seen: Vec<(inventory::ServerId, Option<String>)>,
}

impl SocketPaths {
    /// A cache that asks tmux.
    pub(crate) const fn live() -> Self {
        Self {
            resolve: transport::observe_socket_path,
            seen: Vec::new(),
        }
    }

    /// [`Self::live`] already knowing what the CALLER server answered its own
    /// batched read, so the picker's stopped scan does not ask the same server
    /// twice.
    pub(crate) fn for_caller(caller: &inventory::ServerId, socket: Option<String>) -> Self {
        Self {
            resolve: transport::observe_socket_path,
            seen: vec![(caller.clone(), socket)],
        }
    }

    /// A cache that asks `resolve`.
    #[cfg(test)]
    pub(crate) const fn asking(resolve: fn(&inventory::ServerId) -> Option<String>) -> Self {
        Self {
            resolve,
            seen: Vec::new(),
        }
    }

    /// [`Self::for_caller`] with `resolve` in tmux's place.
    #[cfg(test)]
    pub(crate) fn primed(
        resolve: fn(&inventory::ServerId) -> Option<String>,
        caller: &inventory::ServerId,
        socket: Option<String>,
    ) -> Self {
        Self {
            resolve,
            seen: vec![(caller.clone(), socket)],
        }
    }

    /// What `server` calls its own socket, or `None` when it did not answer.
    fn of(&mut self, server: &inventory::ServerId) -> Option<String> {
        if let Some((_, path)) = self.seen.iter().find(|(known, _)| known == server) {
            return path.clone();
        }
        let path = (self.resolve)(server);
        self.seen.push((server.clone(), path.clone()));
        path
    }

    /// Whether both server spellings answered with the same socket path.
    /// Unknown is never equal, even when the spellings themselves match.
    pub(crate) fn proven_same(
        &mut self,
        left: &inventory::ServerId,
        right: &inventory::ServerId,
    ) -> bool {
        let left = self.of(left);
        left.is_some() && self.of(right) == left
    }

    /// Reuse this fleet read's proof; an uncached app socket is already held
    /// from tmux's own marker. A cached failure always wins over that spelling.
    pub(crate) fn known_same(
        &self,
        recorded: &inventory::ServerId,
        app: &inventory::ServerId,
    ) -> bool {
        self.same_socket(recorded, app) == Some(true)
    }

    /// The sidebar may claim another server only when both paths are known.
    pub(crate) fn same_socket(
        &self,
        recorded: &inventory::ServerId,
        app: &inventory::ServerId,
    ) -> Option<bool> {
        let cached = |server| self.seen.iter().find(|(known, _)| known == server);
        let path = cached(recorded)?.1.as_deref()?;
        let other = match cached(app) {
            Some((_, answer)) => answer.as_deref()?,
            None => {
                let inventory::ServerId::Selected(meta::Selector::Socket(socket)) = app else {
                    return None;
                };
                socket.to_str()?
            }
        };
        Some(path == other)
    }

    /// Keep the first spelling of each server whose socket identity tmux can
    /// prove. Recorded pointers precede the default named entitlement, so a
    /// durable record retains its own spelling when both name one server.
    pub(crate) fn deduplicated(
        &mut self,
        servers: Vec<inventory::ServerId>,
    ) -> Vec<inventory::ServerId> {
        let mut paths: Vec<String> = Vec::new();
        let mut distinct = Vec::new();
        for server in servers {
            let path = self.of(&server);
            if path.as_ref().is_some_and(|path| paths.contains(path)) {
                continue;
            }
            if let Some(path) = path {
                paths.push(path);
            }
            distinct.push(server);
        }
        distinct
    }

    /// Whether two spellings were proven to name one socket while building a
    /// de-duplicated entitlement set.
    pub(crate) fn equivalent(
        &self,
        left: &inventory::ServerId,
        right: &inventory::ServerId,
    ) -> bool {
        if left == right {
            return true;
        }
        let known = |server: &inventory::ServerId| {
            self.seen
                .iter()
                .find(|(candidate, _)| candidate == server)
                .and_then(|(_, path)| path.as_deref())
        };
        known(left).is_some() && known(left) == known(right)
    }
}

/// Fleet discovery with one opportunistic source: ae's built-in server is
/// useful before any meta points at it, but its cold absence is not inventory
/// loss. Once a durable record names it, an unanswered query is loss again.
/// Warm launches record the socket spelling instead; that server's own failed
/// socket query still carries the loss while the unused name stays optional.
struct FleetDiscovery<'a, D> {
    inner: &'a D,
    default_is_optional: bool,
    /// Which sessions each recorded server holds, for the boot-time reading of
    /// a server whose socket went with the host.
    recorded: &'a inventory::RecordedOn,
    boot: Option<i64>,
    now: i64,
    /// What each server answered during this read, a failure included, so the
    /// inventory and the classification see ONE answer per server.
    settled: std::cell::RefCell<Vec<(inventory::ServerId, ServerAnswer)>>,
}

/// What one enumeration of a server answered.
type ServerAnswer = std::result::Result<Vec<inventory::DiscoveredSession>, inventory::QueryFailed>;

impl<D: inventory::Discovery> inventory::Discovery for FleetDiscovery<'_, D> {
    fn enumerate(&self, server: &inventory::ServerId) -> ServerAnswer {
        let known = self
            .settled
            .borrow()
            .iter()
            .find(|(asked, _)| asked == server)
            .map(|(_, answer)| answer.clone());
        if let Some(answer) = known {
            return answer;
        }
        let answer = self.ask(server);
        self.settled
            .borrow_mut()
            .push((server.clone(), answer.clone()));
        answer
    }
}

impl<D: inventory::Discovery> FleetDiscovery<'_, D> {
    /// The fresh question behind `enumerate`, asked at most once per server per
    /// read: its answer stands for both phases, and a failure is not retried
    /// into a different verdict.
    fn ask(&self, server: &inventory::ServerId) -> ServerAnswer {
        match self.inner.enumerate(server) {
            Err(_) if self.default_is_optional && server == &crate::instance::own_server() => {
                Ok(Vec::new())
            }
            // A REBOOT, and the listing's version of the resume's proof: this
            // server did not answer, its socket is not there at all, and every
            // session ae recorded on it was last live before the host booted.
            // None of them can be on it, so it enumerated EMPTY rather than
            // failing — the rows read `stopped` instead of `unknown` and the
            // listing stops calling itself incomplete over it. One gap in that
            // evidence, and it is a failed source again.
            Err(failed)
                if self.recorded.all_predate(server, self.boot, self.now)
                    && transport::server_socket_missing(server) =>
            {
                let _ = failed;
                Ok(Vec::new())
            }
            answer => answer,
        }
    }
}

/// The classified snapshot AND the world `ae list` shows right now — the real
/// route, returned in both halves so it can be observed from outside.
#[must_use]
pub fn current_world(root: &std::path::Path) -> (liveness::Snapshot, listing::World) {
    let read = world_read(root, &mut session::RecordSnapshot::read);
    (read.snapshot, read.world)
}

/// One [`current_world`] read, and what tmux listed of each Running record's
/// panes during it.
pub(crate) struct WorldRead {
    pub(crate) snapshot: liveness::Snapshot,
    pub(crate) world: listing::World,
    pub(crate) panes: ListedPanes,
    pub(crate) pids: SeatPids,
    pub(crate) sockets: SocketPaths,
}

/// What one listed pane shows of a seat: its root pid and foreground command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SeatPane {
    pub(crate) pane_id: Option<String>,
    pub(crate) pid: Option<u32>,
    pub(crate) command: Option<String>,
}

/// Each Running record's listed pane per slot by its state directory; `None`
/// where more than one pane carries the slot.
pub(crate) type SeatPids = std::collections::BTreeMap<
    std::path::PathBuf,
    std::collections::BTreeMap<String, Option<SeatPane>>,
>;

/// Each Running record's panes by its state directory: `None` when the read
/// listed none (no recorded server, no meta, or tmux did not answer).
pub(crate) type ListedPanes =
    std::collections::BTreeMap<std::path::PathBuf, Option<Vec<session::AgentRuntime>>>;

/// The slots whose pane one read proved closed, by state directory.
type ClosedSeats = std::collections::BTreeMap<std::path::PathBuf, Vec<String>>;

/// Display inventory may recognize a stale socket. The watchdog and the live
/// scan keep strict discovery, sharing the same observation order and cache.
pub(crate) struct Reader<const DISPLAY: bool>;

pub(crate) use display_read as world_read;

pub(crate) fn display_read(
    root: &std::path::Path,
    read: &mut dyn FnMut(&std::path::Path) -> session::RecordSnapshot,
) -> WorldRead {
    Reader::<true>::world_read(root, read)
}

pub(crate) type Strict = Reader<false>;

impl<const DISPLAY: bool> Reader<DISPLAY> {
    /// [`current_world`] with each durable record read by `read`.
    pub(crate) fn world_read(
        root: &std::path::Path,
        read: &mut dyn FnMut(&std::path::Path) -> session::RecordSnapshot,
    ) -> WorldRead {
        read_gate("@world");
        let scan = inventory::durable_records_with(&inventory::Roots::under(root), read);
        let (snapshot, sockets) = Self::classify(scan);
        // Criterion 3 only: the opposed disk must change HERE, on this function's
        // path, not after it returns.
        #[cfg(debug_assertions)]
        AFTER_CLASSIFY.with(|slot| {
            if let Some(hook) = slot.get() {
                hook(root);
            }
        });
        let (runtimes, panes, pids, closed) = observed_runtimes(&snapshot);
        let mut world = listing::Presentation::enter(&snapshot).world_with(
            time::Timestamp::now(),
            session::DEFAULT_UNANSWERED_SECS,
            &runtimes,
        );
        attach_unread_relays(root, &snapshot, &mut world);
        say_closed(&snapshot, &closed, &mut world);
        if DISPLAY {
            mark_cut_turns(&mut world, &snapshot);
        }
        WorldRead {
            snapshot,
            world,
            panes,
            pids,
            sockets,
        }
    }
}

/// The local clock offset of `session`'s server in seconds, when it answers one.
pub(crate) fn clock_offset(server: &inventory::ServerId, session: &str) -> Option<i64> {
    let zone = transport::observe_clock_zone(server, session);
    crate::watchdog::schedwake::zone_offset(zone.as_deref()).ok()
}

/// Each limited seat's recorded reset, in the clock of its session's server.
fn mark_limit_resets(
    entry: &mut digest::SessionEntry,
    events: &[crate::events::Event],
    (server, session): (&inventory::ServerId, &str),
    now: i64,
) {
    let mut zone = None;
    for agent in &entry.agents {
        let (Some(Reason::Limit), Some(slot)) = (agent.reason, agent.slot.as_deref()) else {
            continue;
        };
        let seat = (slot, agent.name.as_str());
        let Some(reset) = crate::watchdog::limit_reset_of(events, session, seat, now) else {
            continue;
        };
        if let Some(offset) = *zone.get_or_insert_with(|| clock_offset(server, session)) {
            let words = crate::watchdog::reset_words(reset.at, now, offset);
            entry.limit_resets.insert(agent.name.clone(), words);
        }
    }
}

/// A seat whose turn was cut, with none since, needs the human unless its pane is busy.
/// The same walk notes each limited seat's reset.
fn mark_cut_turns(world: &mut listing::World, snapshot: &liveness::Snapshot) {
    let home = doors::home();
    for (entry, classified) in world.sessions.iter_mut().zip(&snapshot.sessions) {
        let Some(record) = classified.candidate.durable.as_ref() else {
            continue;
        };
        let (Some(meta), Some(read), Some(selector)) = (
            record.snapshot.meta.as_ref(),
            record.snapshot.events.as_ref(),
            record.server.entitles(),
        ) else {
            continue;
        };
        let server = inventory::ServerId::Selected(selector.clone());
        for agent in &mut entry.agents {
            let row = meta
                .roster()
                .iter()
                .find(|row| Some(&row.slot) == agent.slot.as_ref());
            // Panes are listed for a running session alone; an observation keeps its place.
            let (Some(pane), Some(row), None) =
                (agent.pane.as_deref(), row, &agent.observed_attention)
            else {
                continue;
            };
            let at = (record.name.as_str(), record.path.as_path());
            let ever = (home.as_deref(), i64::MAX);
            let Some((cut, words)) = crate::board::open_cut(&read.events, at, row, ever) else {
                continue;
            };
            let binary = row.binary.as_deref().unwrap_or_default();
            let screen = transport::capture_screen(&server, pane, tmux::Styling::Escapes);
            let screen = screen.unwrap_or_default();
            if crate::harness_state::running_turn(&crate::deliver::printed_rows(&screen), binary) {
                continue;
            }
            agent.reason = agent.reason.or(Some(Reason::Blocked));
            agent.observed_attention = Some(digest::ObservedAttention {
                reason: Reason::Blocked,
                record: Some(digest::ObservedAttentionRecord {
                    action: crate::conversation::TURN_CUT.to_owned(),
                    summary: words.to_owned(),
                    at: cut,
                    seat_unreachable: false,
                    unreachable_lead: false,
                }),
            });
        }
        entry.attention = Reason::rollup(entry.agents.iter().filter_map(|agent| agent.reason));
        let at = (&server, record.name.as_str());
        mark_limit_resets(entry, &read.events, at, world.now.epoch());
    }
}

/// Attach the one proved orchestrator's relay evidence from this very
/// snapshot. A lost canonical census or damaged or duplicate role claims
/// prove no holder. Legacy nested states cannot hold a relay's bound target.
fn attach_unread_relays(
    root: &std::path::Path,
    snapshot: &liveness::Snapshot,
    world: &mut listing::World,
) {
    use inventory::{FailedSource, Layout};
    use meta::MetaAgentRole;
    let census_lost = snapshot
        .incomplete
        .iter()
        .any(|source| matches!(source, FailedSource::CanonicalRoot(_)));
    let mut holders = Vec::new();
    let mut first_problem = None;
    let mut targets = Vec::new();
    for (at, classified) in snapshot.sessions.iter().enumerate() {
        let Some(record) = classified
            .candidate
            .durable
            .as_ref()
            .filter(|record| record.layout == Layout::Canonical)
        else {
            continue;
        };
        let Some(meta) = record.snapshot.meta.as_ref() else {
            world.relay_read.plausible.insert(record.name.clone());
            first_problem.get_or_insert_with(|| format!("meta unreadable: {}", record.name));
            continue;
        };
        let role = meta.role_in(root);
        if role != MetaAgentRole::Absent {
            world.relay_read.plausible.insert(record.name.clone());
        }
        match role {
            MetaAgentRole::Absent => {}
            MetaAgentRole::Role => holders.push((at, record, meta)),
            MetaAgentRole::Damaged => {
                first_problem.get_or_insert_with(|| format!("damaged role: {}", record.name));
            }
        }
        if let Some(uuid) = meta.session_id() {
            let events = record
                .snapshot
                .events
                .as_ref()
                .filter(|read| read.drained && !read.lost_records())
                .map(|read| read.events.as_slice());
            targets.push(crate::relay::RelayTarget {
                name: &record.name,
                uuid,
                strict: meta.relay_target_id().is_some(),
                events,
            });
        }
    }
    if world.relay_read.plausible.is_empty() {
        return;
    }
    world.relay_read.unknown = if census_lost {
        Some("session census lost".to_owned())
    } else if first_problem.is_some() {
        first_problem
    } else if holders.len() > 1 {
        let names = holders
            .iter()
            .map(|(_, record, _)| record.name.as_str())
            .collect::<Vec<_>>();
        Some(format!("several orchestrator claims: {}", names.join(", ")))
    } else {
        None
    };
    if world.relay_read.unknown.is_some() {
        return;
    }
    let Some((at, record, meta)) = holders.first().copied() else {
        return;
    };
    let Some(uuid) = meta.session_id() else {
        world.relay_read.unknown = Some("own session id unreadable".to_owned());
        return;
    };
    let Some(journal) = record
        .snapshot
        .events
        .as_ref()
        .filter(|read| !read.lost_records())
    else {
        world.relay_read.unknown = Some("own journal unreadable".to_owned());
        return;
    };
    if !journal.drained {
        world.relay_read.unknown = Some("own journal incomplete".to_owned());
        return;
    }
    let Some(entry) = world
        .sessions
        .get_mut(at)
        .filter(|entry| entry.name == snapshot.sessions[at].candidate.name)
    else {
        world.relay_read.unknown = Some("session evidence unpaired".to_owned());
        return;
    };
    entry.unread_relays = Some(crate::relay::unread(uuid, &journal.events, &targets));
}

/// Strict fleet liveness without reading journals, panes or runtimes.
pub(crate) fn live_sessions(root: &std::path::Path) -> liveness::Snapshot {
    let scan = inventory::durable_meta_records(&inventory::Roots::under(root));
    Strict::classify(scan).0
}

/// One-to-one durable identities for topic checkpoints. Count even the
/// unknown rows before discarding them: they too can make a name ambiguous.
pub(crate) fn topic_ids(
    snapshot: &liveness::Snapshot,
) -> std::collections::BTreeMap<&str, (&str, &inventory::DurableRecord)> {
    use std::collections::BTreeMap;
    let mut names = BTreeMap::new();
    let mut ids = BTreeMap::new();
    let mut result = BTreeMap::new();
    if !snapshot.complete() {
        return result;
    }
    for row in &snapshot.sessions {
        let name = row.candidate.name.as_str();
        *names.entry(name).or_insert(0) += 1;
        let Some(record) = &row.candidate.durable else {
            continue;
        };
        if let Some(id) = record
            .snapshot
            .meta
            .as_ref()
            .and_then(meta::Meta::session_id)
        {
            *ids.entry(id).or_insert(0) += 1;
            if row.status != digest::Status::Unknown {
                result.insert(name, (id, record));
            }
        }
    }
    result.retain(|name, (id, _)| names.get(*name) == Some(&1) && ids.get(*id) == Some(&1));
    result
}

struct InventoryTmux<'a>(Option<&'a std::path::Path>);

impl inventory::Discovery for InventoryTmux<'_> {
    fn enumerate(&self, server: &inventory::ServerId) -> ServerAnswer {
        transport::Tmux::discover(server, |line| {
            self.0
                .is_some_and(|root| stale_socket(root, server, line).is_some())
        })
    }
}

/// Only tmux's exact clean-exit line for the private socket under this caller's
/// root counts. A plain file can also give connection refused on Linux.
fn stale_socket(root: &std::path::Path, server: &inventory::ServerId, line: &str) -> Option<()> {
    use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
    let uid = crate::store::node_meta(root).ok()?.uid();
    let base = crate::run::env_lookup("TMUX_TMPDIR").filter(|value| !value.is_empty());
    let base = base.as_deref().unwrap_or("/tmp");
    if base.contains(['\n', '\r', '\u{fffd}']) {
        return None;
    }
    let base = doors::canonical_strict_dir(base.as_ref()).ok()?;
    let dir = base.join(format!("tmux-{uid}"));
    let socket = dir.join(crate::instance::own_server_name());
    if server != &crate::instance::own_server()
        && !matches!(server, inventory::ServerId::Selected(meta::Selector::Socket(path))
            if path.as_os_str() == socket.as_os_str())
    {
        return None;
    }
    let folder = crate::store::node_meta(&dir).ok()?;
    let node = crate::store::node_meta(&socket).ok()?;
    (folder.is_dir()
        && folder.uid() == uid
        && folder.mode() & 0o022 == 0
        && node.uid() == uid
        && node.file_type().is_socket()
        && line == format!("no server running on {}\n", socket.to_str()?))
    .then_some(())
}

impl<const DISPLAY: bool> Reader<DISPLAY> {
    fn classify(scan: inventory::DurableScan) -> (liveness::Snapshot, SocketPaths) {
        // No caller server: fleet discovery spans recorded destinations plus ae's
        // own default server. A recorded socket may be another spelling of `-L
        // ae`; tmux's own socket answer is the only proof that lets us query it
        // once without losing the durable record's preferred spelling.
        let entitled = inventory::entitled_servers(None, &scan.records);
        let mut sockets = SocketPaths::live();
        let entitled = sockets.deduplicated(entitled);
        let default_recorded = scan.records.iter().any(|record| {
            record.server.entitles()
                == Some(&meta::Selector::Name(crate::instance::own_server_name()))
        });
        let first = scan.records.first().filter(|_| DISPLAY);
        let home = first.and_then(|row| inventory::Roots::home_of(&row.path));
        let home = home.map(std::path::Path::to_path_buf);
        let tmux = InventoryTmux(home.as_deref());
        let recorded = inventory::RecordedOn::of(&scan.records);
        let discovery = FleetDiscovery {
            inner: &tmux,
            default_is_optional: !default_recorded,
            recorded: &recorded,
            boot: doors::boot_time(shape::current()),
            now: time::Timestamp::now().epoch(),
            settled: std::cell::RefCell::default(),
        };
        let taken = inventory::take_entitled(scan, entitled, &discovery, |left, right| {
            sockets.equivalent(left, right)
        });
        // The SAME discovery, and so the same ANSWER per server, for the
        // classification: a server the boot-time proof read as empty must read as
        // empty in both phases, or the rows would go `unknown` under a listing that
        // no longer says anything is missing.
        (liveness::classify(taken, &discovery), sockets)
    }
}

/// What tmux says RIGHT NOW about every classified candidate, in snapshot
/// order, and each Running record's panes it listed. Each server holding a
/// Running record is asked ONCE (`list-panes -a`), the branch riding on that
/// same format. Seats with no pane cost one ownership census per server for the
/// whole read ([`close_unproven`]).
fn observed_runtimes(
    snapshot: &liveness::Snapshot,
) -> (
    Vec<session::SessionRuntime>,
    ListedPanes,
    SeatPids,
    ClosedSeats,
) {
    let mut panes = ListedPanes::new();
    let mut pids = SeatPids::new();
    let mut closed = ClosedSeats::new();
    let mut proofs = crate::tracked::Proofs::default();
    let mut asked: Vec<(inventory::ServerId, Option<tmux::ServerPanes>)> = Vec::new();
    let runtimes = snapshot
        .sessions
        .iter()
        .map(|classified| {
            let mut runtime = session::SessionRuntime::new(classified.status);
            if classified.status != digest::Status::Running {
                return runtime;
            }
            let Some(record) = classified.candidate.durable.as_ref() else {
                return runtime;
            };
            let listed = panes.entry(record.path.clone()).or_insert(None);
            let Some(selector) = record.server.entitles() else {
                return runtime;
            };
            let server = inventory::ServerId::Selected(selector.clone());
            let at = asked
                .iter()
                .position(|(known, _)| *known == server)
                .unwrap_or_else(|| {
                    asked.push((server.clone(), transport::observe_all_panes(&server)));
                    asked.len() - 1
                });
            let session = asked[at]
                .1
                .as_ref()
                .and_then(|answer| answer.session(&record.name));
            runtime.branch = session.and_then(|rows| rows.branch.clone());
            if let Some(rows) = session {
                let seats = pids.entry(record.path.clone()).or_default();
                for pane in &rows.panes {
                    if let Some(slot) = &pane.slot {
                        seats
                            .entry(slot.clone())
                            .and_modify(|held| *held = None)
                            .or_insert_with(|| {
                                Some(SeatPane {
                                    pane_id: pane.pane_id.clone(),
                                    pid: pane.pid,
                                    command: pane.command.clone(),
                                })
                            });
                    }
                }
            }
            *listed = record
                .snapshot
                .meta
                .as_ref()
                .zip(session)
                .map(|(meta, rows)| {
                    let (dir, name) = (&record.path, &record.name);
                    let mut agents = agents_from_panes(&rows.panes, meta);
                    let gone = close_unproven(&mut proofs, dir, name, meta, &mut agents);
                    closed.insert(dir.clone(), gone);
                    agents
                });
            if let Some(agents) = listed {
                runtime.agents.clone_from(agents);
            }
            runtime
        })
        .collect();
    (runtimes, panes, pids, closed)
}

/// The monitor and the chat are unmarked panes, so a seat with no pane reads
/// unknown or dead. The proof `ae send` uses tells a closed one apart: it is
/// dead. Each seat with no pane is proved here, once; the slots proved closed
/// are returned. A slot that any pane of the server carries proves none.
fn close_unproven(
    proofs: &mut crate::tracked::Proofs,
    dir: &std::path::Path,
    session: &str,
    meta: &meta::Meta,
    agents: &mut [session::AgentRuntime],
) -> Vec<String> {
    let mut closed = Vec::new();
    let paneless = agents
        .iter_mut()
        .filter(|agent| agent.pane_id.is_none() && agent.alive != Some(true));
    for agent in paneless {
        let seat = meta.roster().iter().find(|seat| seat.slot == agent.slot);
        if seat.and_then(|seat| proofs.gone(dir, session, &seat.name)) == Some(true) {
            (agent.alive, agent.alert) = (Some(false), Some(crate::attention::Reason::Dead));
            closed.push(agent.slot.clone());
        }
    }
    closed
}

/// Every view of a seat whose pane is proved closed says so.
fn say_closed(snapshot: &liveness::Snapshot, closed: &ClosedSeats, world: &mut listing::World) {
    for (classified, entry) in snapshot.sessions.iter().zip(&mut world.sessions) {
        let record = classified.candidate.durable.as_ref();
        let slots = record.and_then(|record| closed.get(&record.path));
        for slot in slots.into_iter().flatten() {
            let held = |agent: &&mut digest::AgentEntry| agent.slot.as_ref() == Some(slot);
            if let Some(agent) = entry.agents.iter_mut().find(held) {
                agent.say_pane_closed(&entry.name, world.now);
            }
        }
    }
}

/// What tmux says RIGHT NOW of each roster seat of session `name` on `server`;
/// `None` when it did not list the session's panes.
pub(crate) fn observed_agents(
    server: &inventory::ServerId,
    name: &str,
    meta: &meta::Meta,
) -> Option<Vec<session::AgentRuntime>> {
    let panes = transport::observe_panes(server, name)?;
    Some(agents_from_panes(&panes, meta))
}

/// The roster seats of `meta` as `panes` show them.
fn agents_from_panes(
    panes: &[tmux::ObservedPane],
    meta: &meta::Meta,
) -> Vec<session::AgentRuntime> {
    let slots: Vec<String> = meta
        .roster()
        .iter()
        .map(|entry| entry.slot.clone())
        .collect();
    liveness::agent_runtimes(panes, &slots)
}

#[cfg(debug_assertions)]
thread_local! {
    static AFTER_CLASSIFY: std::cell::Cell<Option<fn(&std::path::Path)>> =
        const { std::cell::Cell::new(None) };
}

/// Arm a callback between classification and [`listing::Presentation::enter`].
#[cfg(debug_assertions)]
pub fn set_after_classify_hook(hook: Option<fn(&std::path::Path)>) {
    AFTER_CLASSIFY.with(|slot| slot.set(hook));
}

#[cfg(test)]
mod socket_spec;

#[cfg(test)]
mod relaywake_unknown_spec;

#[cfg(test)]
mod world_spec;

#[cfg(test)]
mod tests {
    fn rw_classified(
        name: &str,
        meta: &str,
        events: Vec<crate::events::Event>,
        drained: bool,
    ) -> crate::liveness::Classified {
        use crate::digest::Status;
        use crate::events::{Cursor, Drain};
        use crate::inventory::{Candidate, DurableRecord, Layout};
        use crate::liveness::Classified;
        use crate::meta::{Meta, ServerSelector};
        use crate::session::{MetaRead, RecordSnapshot, SessionRead};
        use std::path::PathBuf;
        Classified {
            candidate: Candidate::durable(DurableRecord {
                path: PathBuf::from(format!("/state/sessions/{name}")),
                name: name.to_owned(),
                layout: Layout::Canonical,
                server: ServerSelector::Missing,
                meta_read: MetaRead::Parsed,
                snapshot: RecordSnapshot {
                    meta: Some(Meta::parse(meta)),
                    meta_read: MetaRead::Parsed,
                    events: Some(SessionRead::from_drain(&Drain {
                        events,
                        cursor: Cursor::default(),
                        skipped: Vec::new(),
                        drained,
                    })),
                    legacy_created_epoch: None,
                },
            }),
            status: Status::Stopped,
        }
    }

    #[test]
    fn rw_the_fleet_read_requires_drained_own_and_target_journals() {
        use crate::digest::{SessionEntry, Status};
        use crate::events::Event;
        use crate::liveness::Snapshot;
        use std::path::Path;
        const OWN: &str = "11111111-1111-4111-8111-111111111111";
        const TARGET: &str = "22222222-2222-4222-8222-222222222222";
        let event = |line: String| {
            Event::parse_line(&line).unwrap_or_else(|why| panic!("fixture: {why}: {line}"))
        };
        let claim = event(format!(
            r#"{{"ts":"2026-12-18T10:00:00Z","actor":"lead","action":"relay-attempt","ref":"ae-r","actor_session_id":"{OWN}","target_slot":"main","target_session_id":"{TARGET}"}}"#
        ));
        let ask = event(format!(
            r#"{{"ts":"2026-12-18T10:00:00Z","actor":"console:local","action":"ask","target":"lead","ref":"ae-r","relay_origin":"{OWN}","target_slot":"main","target_session":"work","target_session_id":"{TARGET}"}}"#
        ));
        let retire = event(
            r#"{"ts":"2026-12-18T10:01:00Z","actor":"ae","action":"retire","target_slot":"main"}"#
                .to_owned(),
        );
        let root = Path::new("/state");
        let stats = |own_drained, target_drained, role: &str, target_ending: &str, strict_twin| {
            let mut snapshot = Snapshot {
                sessions: vec![
                    rw_classified(
                        "orch",
                        &format!("session_id={OWN}\n{role}"),
                        vec![claim.clone()],
                        own_drained,
                    ),
                    rw_classified(
                        "work",
                        &format!("session_id={TARGET}{target_ending}"),
                        vec![ask.clone(), retire.clone()],
                        target_drained,
                    ),
                ],
                incomplete: Vec::new(),
            };
            if strict_twin {
                snapshot.sessions.push(rw_classified(
                    "twin",
                    &format!("session_id={TARGET}\n"),
                    vec![ask.clone(), retire.clone()],
                    target_drained,
                ));
            }
            let mut world = crate::listing::World::new(
                crate::time::Timestamp::from_epoch(0),
                snapshot
                    .sessions
                    .iter()
                    .map(|record| SessionEntry::new(&record.candidate.name, Status::Stopped))
                    .collect(),
            );
            super::attach_unread_relays(root, &snapshot, &mut world);
            world.sessions.remove(0).unread_relays
        };
        let role = "meta_agent=true\nlocal_config=/state/orchestrator.config\n";
        let complete =
            stats(true, true, role, "\n", false).unwrap_or_else(|| panic!("proved role"));
        assert_eq!(complete.entries.len(), 1);
        assert_eq!(complete.entries[0].mark, "retired");
        assert!(!complete.incomplete);
        assert!(
            stats(false, true, role, "\n", false).is_none(),
            "undrained own journal carries the prior pulse"
        );
        let partial =
            stats(true, false, role, "\n", false).unwrap_or_else(|| panic!("proved role"));
        assert!(partial.entries.is_empty() && partial.incomplete);
        assert!(partial.claimed_ids.contains("ae-r"));
        let crlf = stats(true, true, role, "\r\n", false).unwrap_or_else(|| panic!("proved role"));
        assert!(crlf.entries.is_empty() && crlf.incomplete);
        let with_strict =
            stats(true, true, role, "\r\n", true).unwrap_or_else(|| panic!("proved role"));
        assert_eq!(with_strict.entries.len(), 1);
        assert_eq!(with_strict.entries[0].session, "twin");
        assert!(!with_strict.incomplete);
        for damaged in [
            "",
            "meta_agent=true\n",
            "meta_agent=true\r\nlocal_config=/state/orchestrator.config\n",
            "meta_agent=true\nmeta_agent=true\nlocal_config=/state/orchestrator.config\n",
        ] {
            assert!(
                stats(true, true, damaged, "\n", false).is_none(),
                "{damaged:?}"
            );
        }
    }

    #[test]
    fn rw_an_unproved_own_id_or_unpaired_world_cannot_hide_a_relay_read() {
        use crate::digest::{SessionEntry, Status};
        use crate::liveness::Snapshot;
        use std::path::Path;
        let role = "meta_agent=true\nlocal_config=/state/orchestrator.config\n";
        let root = Path::new("/state");
        let read = |meta: &str, name: &str| {
            let snapshot = Snapshot {
                sessions: vec![rw_classified("orch", meta, Vec::new(), true)],
                incomplete: Vec::new(),
            };
            let mut world = crate::listing::World::new(
                crate::time::Timestamp::from_epoch(0),
                vec![SessionEntry::new(name, Status::Stopped)],
            );
            super::attach_unread_relays(root, &snapshot, &mut world);
            assert!(world.sessions[0].unread_relays.is_none());
            world.relay_line()
        };
        assert_eq!(
            read(role, "orch").as_deref(),
            Some("relay replies unread: unknown (own session id unreadable)")
        );
        let meta = format!("session_id=11111111-1111-4111-8111-111111111111\n{role}");
        assert_eq!(
            read(&meta, "other").as_deref(),
            Some("relay replies unread: unknown (session evidence unpaired)")
        );
    }

    #[test]
    fn live_seat_socket_proof_is_cache_only_and_unknown_never_matches() {
        use crate::{inventory::ServerId, meta::Selector};
        let name = |s: &str| ServerId::Selected(Selector::Name(s.into()));
        let socket = |s: &str| ServerId::Selected(Selector::Socket(s.into()));
        let (recorded, alias) = (name("ae"), name("alias"));
        let no_read = |_: &ServerId| -> Option<String> {
            panic!("new socket read");
        };
        let mut cache = super::SocketPaths::primed(no_read, &recorded, Some("/tmp/ae".into()));
        cache.seen.push((alias.clone(), Some("/tmp/ae".into())));
        assert!(cache.known_same(&recorded, &alias));
        assert!(cache.known_same(&recorded, &socket("/tmp/ae")));
        assert!(!cache.known_same(&recorded, &socket("/private/tmp/ae")));
        assert!(!cache.known_same(&recorded, &socket("/tmp/other")));
        assert!(!cache.known_same(&name("uncached"), &name("uncached")));
        assert!(!cache.known_same(&socket("/tmp/new"), &socket("/tmp/new")));
        cache
            .seen
            .push((socket("/tmp/ae"), Some("/tmp/elsewhere".into())));
        assert!(!cache.known_same(&recorded, &socket("/tmp/ae")));
        cache.seen.push((name("failed"), None));
        assert!(!cache.known_same(&recorded, &name("failed")));
        assert!(!cache.known_same(&name("failed"), &alias));
        cache.seen.push((socket("/tmp/missing"), None));
        assert!(!cache.known_same(&recorded, &socket("/tmp/missing")));
    }

    fn aliased_socket_of(server: &crate::inventory::ServerId) -> Option<String> {
        match server {
            crate::inventory::ServerId::Selected(crate::meta::Selector::Name(name))
                if name == crate::doors::DEFAULT_SERVER_NAME =>
            {
                Some("/private/tmux/ae".to_owned())
            }
            crate::inventory::ServerId::Selected(crate::meta::Selector::Socket(path)) => {
                Some(path.display().to_string())
            }
            _ => None,
        }
    }

    fn named(name: &str) -> crate::inventory::ServerId {
        crate::inventory::ServerId::Selected(crate::meta::Selector::Name(name.to_owned()))
    }

    #[test]
    fn a_recorded_socket_suppresses_the_default_name_only_when_tmux_proves_the_alias() {
        let recorded = crate::inventory::ServerId::Selected(crate::meta::Selector::Socket(
            "/private/tmux/ae".into(),
        ));
        let default = named(crate::doors::DEFAULT_SERVER_NAME);
        let unresolved = crate::inventory::ServerId::Ambient;
        let mut sockets = super::SocketPaths::asking(aliased_socket_of);
        let candidates = vec![recorded.clone(), default.clone(), unresolved.clone()];
        assert_eq!(
            sockets.deduplicated(candidates),
            [recorded.clone(), unresolved],
            "the durable spelling wins; an unproved server is never discarded"
        );
        assert!(sockets.equivalent(&recorded, &default));
    }

    /// Every candidate keeps its runtime, in snapshot order, and every Running
    /// record is in the pane map even when nothing could be listed for it.
    #[test]
    fn each_running_record_has_a_pane_entry_and_every_candidate_a_runtime() {
        use crate::digest::Status;
        let classified = |name: &str, status| crate::liveness::Classified {
            candidate: crate::inventory::Candidate {
                name: name.to_owned(),
                durable: Some(crate::inventory::DurableRecord {
                    path: std::path::PathBuf::from(format!("/ae-no-such-root/{name}")),
                    name: name.to_owned(),
                    layout: crate::inventory::Layout::Canonical,
                    server: crate::meta::ServerSelector::Missing,
                    meta_read: crate::session::MetaRead::Absent,
                    snapshot: crate::session::RecordSnapshot::default(),
                }),
                live: None,
            },
            status,
        };
        let snapshot = crate::liveness::Snapshot {
            sessions: vec![
                classified("up", Status::Running),
                classified("down", Status::Stopped),
            ],
            incomplete: Vec::new(),
        };
        let (runtimes, panes, _, _) = super::observed_runtimes(&snapshot);
        let statuses: Vec<Status> = runtimes.iter().map(|runtime| runtime.status).collect();
        assert_eq!(statuses, [Status::Running, Status::Stopped]);
        let listed = std::path::PathBuf::from("/ae-no-such-root/up");
        assert_eq!(panes, super::ListedPanes::from([(listed, None)]));
    }

    /// R1: both phases of one read consume ONE answer per server, a failure
    /// stays a failure, and two servers are asked independently.
    #[test]
    fn a_fleet_read_asks_each_server_once_and_a_failure_stays_failed() {
        use crate::inventory::{DiscoveredSession, Discovery, QueryFailed, RecordedOn, ServerId};
        use crate::meta::Selector;
        use std::cell::RefCell;
        struct Counting {
            asked: RefCell<Vec<ServerId>>,
            dead: ServerId,
        }
        impl Discovery for Counting {
            fn enumerate(&self, server: &ServerId) -> Result<Vec<DiscoveredSession>, QueryFailed> {
                self.asked.borrow_mut().push(server.clone());
                if *server == self.dead {
                    return Err(QueryFailed);
                }
                Ok(vec![DiscoveredSession {
                    name: "up".to_owned(),
                    marker: Some("up".to_owned()),
                }])
            }
        }
        let live = ServerId::Selected(Selector::Socket("/ae-no-such/live.sock".into()));
        let dead = ServerId::Selected(Selector::Socket("/ae-no-such/dead.sock".into()));
        let inner = Counting {
            asked: RefCell::new(Vec::new()),
            dead: dead.clone(),
        };
        let recorded = RecordedOn::default();
        let discovery = super::FleetDiscovery {
            inner: &inner,
            default_is_optional: false,
            recorded: &recorded,
            boot: None,
            now: 0,
            settled: RefCell::default(),
        };
        for _ in 0..2 {
            assert_eq!(
                discovery.enumerate(&live),
                Ok(vec![DiscoveredSession {
                    name: "up".to_owned(),
                    marker: Some("up".to_owned()),
                }])
            );
            assert_eq!(discovery.enumerate(&dead), Err(QueryFailed));
        }
        assert_eq!(
            *inner.asked.borrow(),
            [live, dead],
            "each server is asked once, in first-asked order; a failure is not retried"
        );
    }
}
