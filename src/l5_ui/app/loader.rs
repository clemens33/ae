//! The one background reader of `ae app`: every read of the world the app
//! draws — the fleet, the looks, whether the writer may still write, each session's
//! lane — happens on this thread, so a key never waits behind one. The UI thread
//! owns the model and the frame and folds what arrives here.
//!
//! Each answer names what it describes: a look or a lane is tagged with its
//! session (and a lane with the identity its console is bound to and a read
//! sequence), so nothing read for one session can be drawn under another.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::{Duration, Instant};

pub(super) use self::ending::EndingAsk;
pub(super) use self::seat::Said;
use super::handover::{self, View};
use super::journals::Journals;
use super::menu::Dialog;
use super::peek::{self, Body};
use super::saved;
use super::{REFRESH, facts_of, filedoor, fleet, proven_pane, reader};
use crate::console::input::Reading;
use crate::console::lane::{Lane, Seat};
use crate::console::link::Base;
use crate::console::needs::{SeatRef, Section};
use crate::console::target::{RoleRoute, prove_role};
use crate::console::{self, Console, Panes, Reach, term};
use crate::digest::{SessionEntry, Status};
use crate::inventory::{FailedSource, ServerId};
use crate::listing::World;
use crate::session_menu::{self, CellRow};
use crate::stats_store::disk;
use crate::stats_store::maint::REFRESH as STATS_REFRESH;
use crate::time::Timestamp;
use crate::tool_stats::incr::Coverage;
use crate::tool_stats::store::{self, Loaded};
use crate::{theme, tmux, transport};

#[cfg(test)]
mod early_settings_spec;

#[cfg(test)]
mod end_reader_spec;
mod ending;
#[cfg(test)]
mod foldertree_spec;
#[cfg(test)]
mod peek_spec;
#[cfg(test)]
mod read_spec;
#[cfg(test)]
mod records_spec;
#[cfg(test)]
mod relayquiet_spec;
#[cfg(test)]
mod s5_loader;
#[cfg(test)]
mod s5_red;
mod seat;
#[cfg(test)]
#[path = "loader_tools_spec.rs"]
mod tools_spec;
#[cfg(test)]
mod web_parity_spec;

/// The most sessions whose consoles are kept read, home and the selection
/// among them.
pub(super) const KEEP: usize = 64;

/// What the UI asks of the reader.
pub(super) enum Request {
    /// The session the UI shows now.
    Focus(Option<String>),
    /// The session the open orchestrator panel shows beside it, or none: read
    /// through every stage as the selection is, never instead of it.
    Panel(Option<String>),
    /// Read this session again: the UI wrote into it.
    Reread(String),
    /// The writer to re-prove each fleet read, `None` once it stopped.
    Writing(Option<Box<Binding>>),
    /// The settings overlay opened (`true`) or closed, pinned to a generation.
    Settings { open: bool, generation: u64 },
    /// The peek panel opened on this seat, or closed (`None`).
    Peek(Option<Box<PeekAsk>>),
    /// The reader opened on this file, or closed (`None`): read once.
    Read(Option<Box<ReadAsk>>),
    /// A card menu's Activity… or Memos… chosen, or abandoned (`None`): read once.
    Records(Option<Box<RecordsAsk>>),
    /// An End just handed to its owner: watch for its result.
    Ending(Box<EndingAsk>),
    /// The Statistics tab is shown (`shown`) or no longer shown under this
    /// overlay generation.
    Stats { generation: u64, shown: bool },
    /// A Skills, MCP servers or Tools page of the Statistics tab is shown
    /// (`shown`) for `ask`, or no longer shown, under this overlay generation.
    Tools {
        generation: u64,
        shown: bool,
        ask: crate::tool_stats::Ask,
    },
    /// The panel opened with no orchestrator running, under this generation:
    /// start or resume the canonical seat, or say why none starts.
    Seat(u64),
    /// The full panel's topic list wants its read (`true`), every refresh,
    /// or no more of it.
    Topics(bool),
    /// Open this state root's `ae web` in the browser, signed in.
    OpenWeb,
}

/// What an open peek panel asks the reader to capture, every refresh: the
/// seat as the frame drew it, bound to the incarnation and the tmux server the
/// app proved at the key press. The capture proves it again each time.
#[derive(Clone)]
pub(super) struct PeekAsk {
    /// The panel's generation: its answers carry it back.
    pub(super) generation: u64,
    pub(super) session: String,
    /// The `session_id` the roster came from.
    pub(super) uuid: String,
    /// The session's record directory.
    pub(super) dir: PathBuf,
    pub(super) seat: SeatRef,
    /// The tmux server the app runs on.
    pub(super) server: ServerId,
}

/// What an open reader asks the reader thread to read, once: the file as the
/// link named it, in the session's link base, and the facts the panel's
/// status needs. The panel's generation rides the answer back.
#[derive(Clone)]
pub(super) struct ReadAsk {
    pub(super) generation: u64,
    /// The absolute path the link resolved to, as written.
    pub(super) path: String,
    pub(super) line: Option<usize>,
    /// How many file links the turn holds, the first of which this is.
    pub(super) links: usize,
    /// Where the path may be read: the session's work dir and the viewer's home.
    pub(super) base: Base,
}

/// What a card menu's Activity… or Memos… asks the reader to read, once: the
/// card as the frame drew it. The reader folds the rows through the tmux
/// session menu's own folds, under the same identity rule, and the answer
/// carries the generation back.
#[derive(Clone)]
pub(super) struct RecordsAsk {
    /// The ask's generation: its answer carries it back.
    pub(super) generation: u64,
    pub(super) dialog: Dialog,
    pub(super) session: String,
    /// The `session_id` the card was drawn from.
    pub(super) uuid: String,
    /// The session's record directory.
    pub(super) dir: PathBuf,
    /// The card drew a running session: its identity is the live tmux option,
    /// as the tmux menu reads it. A stopped session has none, so the card's
    /// own incarnation stands in for it.
    pub(super) live: bool,
}

/// What a writer proved at its entry, proved again by each fleet read.
pub(super) struct Binding {
    /// The entry it answers: a proof for another entry is dropped unread.
    pub(super) entry: u64,
    /// Bound to the incarnation the entry proved.
    pub(super) console: Console,
    pub(super) seats: Vec<Seat>,
}

impl Binding {
    /// The `(name, session_id)` its input is kept under.
    pub(super) fn key(&self) -> (String, String) {
        let console = &self.console;
        (console.name().to_owned(), console.uuid().to_owned())
    }
}

/// What wakes the UI: keys, the end of its input, or an answer.
pub(super) enum Wake {
    Keys(Instant, Vec<u8>),
    Closed,
    Answer(Box<Answer>),
    /// One line for the flash, from the Statistics store's upkeep thread.
    Notice(String),
    /// The upkeep thread stopped, said once: the flash, and a line the
    /// Statistics tab keeps for the rest of this process.
    StatsStopped(String),
    /// What became of the reset the Statistics tab of `generation` asked for.
    StatsReset {
        generation: u64,
        outcome: Result<disk::Reset, disk::Refused>,
    },
    /// What became of the orchestrator profile pick of `generation`.
    OrchestratorPick {
        generation: u64,
        outcome: Result<crate::config::Applied, crate::config::ApplyRefusal>,
    },
}

/// One answer from the reader.
#[allow(
    clippy::large_enum_variant,
    reason = "every answer travels boxed in `Wake::Answer`; boxing a variant too buys nothing"
)]
pub(super) enum Answer {
    Fleet(FleetRead),
    /// Session `name`'s drawn look and the viewer's zone.
    Look {
        name: String,
        look: Option<theme::Look>,
        zone: Option<String>,
    },
    /// Whether writer `entry` may still write, read at `at`.
    Owned {
        entry: u64,
        reading: Reading,
        at: Instant,
    },
    View(ViewRead),
    /// The settings overlay's bodies for `generation`. Quota rides every
    /// answer; config, about and instructions ride the first per open, then
    /// stay.
    Settings {
        generation: u64,
        quota: Vec<crate::quota::view::Scope>,
        config: Option<super::settings::ConfigView>,
        about: Option<super::settings::AboutFacts>,
        instructions: Option<super::settings::InstructionsView>,
        /// This generation's live-seat snapshot; `None` when none was read.
        live_seats: Option<crate::quota::LiveSeats>,
    },
    /// The orchestrator profile row and the profiles a launch accepts, read
    /// once per open of the overlay with its config.
    OrchestratorProfile {
        generation: u64,
        view: super::settings::OrchestratorView,
    },
    /// What the command link says to this app, after every fleet read.
    Core(Option<super::upgrade::Upgrade>),
    /// The view the restart that started this app handed over, written at
    /// `at` (epoch seconds). Sent once, before the first fleet read.
    Handover {
        view: View,
        at: i64,
    },
    /// The view the durable file holds, read once at start when no handover
    /// was admitted. It is hostile input already parsed, and a preference
    /// only: it is never older than it may be.
    Saved(View),
    /// One capture of the open peek panel's pane, or the refusal that stood
    /// in its place, read at `at` for `generation`.
    Peek {
        generation: u64,
        at: Instant,
        body: Body,
    },
    /// The file the open reader asked for, decoded, or why it is not shown,
    /// read for `generation`.
    Read {
        generation: u64,
        body: reader::Body,
    },
    /// The rows a card menu's dialog shows, or the gap that stands in their
    /// place, read for `generation`.
    Records {
        generation: u64,
        rows: Vec<CellRow>,
    },
    /// What became of the End the app handed over for session `name`.
    Ended {
        name: String,
        line: String,
    },
    /// What the Statistics store shows, read for `generation`.
    Stats {
        generation: u64,
        glance: Box<disk::Glance>,
    },
    /// The shown tool-statistics page, folded for `generation`.
    Tools {
        generation: u64,
        view: Box<crate::tool_stats::View>,
    },
    /// Whether the orchestrator this fleet read found is one proven
    /// incarnation: sent right after each [`Answer::Fleet`].
    Orchestrator(Proof),
    /// The kept lines of session `name` that no window holds, counted at.
    Waiting(String, usize, Instant),
    /// The actual role holder and its bound redirect route, if running.
    ComposerRole {
        holder: Option<String>,
        route: Option<RoleRoute>,
    },
    /// What the panel's seat ask of `generation` came to.
    Seat {
        generation: u64,
        said: Said,
    },
    /// How pressed each lead-pair seat of session `name` (bound to `id`) is,
    /// by seat name: its own account's judged quota, `None` when unknown.
    Pressure {
        name: String,
        id: String,
        pressure: Pressure,
    },
    /// The panel's orchestrator seat, bound to `id`, as one fresh read of its
    /// pane saw its dictation.
    Voice {
        id: String,
        mic: super::draw::Mic,
    },
    /// One read of the topic list, sent by its own thread.
    Topics(Box<super::topics::TopicRead>),
    /// What the web control came to, as the hint row says it.
    Web {
        line: String,
    },
}

/// Whether the orchestrator a fleet read found is one incarnation, proven by
/// the owners the session menu proves a card with: its live
/// `@ae_session_uuid`, the meta it names ([`session_menu::correlated`]) and
/// the one `session_id` the meta records ([`sole_uuid`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) enum Proof {
    /// No orchestrator runs: none is recorded, or it is stopped.
    #[default]
    Absent,
    /// It runs as this incarnation.
    Proven(String),
    /// It runs, and the proof failed for this reason.
    Gap(String),
}

/// The [`Proof`] of the orchestrator `read` lists: the seat named
/// `orchestrator` only while it is the role `holder` of state root `root`. A
/// namesake without the role, or a holder under another name, is no seat
/// here: the panel's seat ask says what it is. A role census that failed
/// proves no absence: a running seat is then unproven, never absent.
fn orchestrator_proof(
    read: &FleetRead,
    root: &Path,
    holder: Result<Option<&str>, &str>,
) -> (Proof, Option<RoleRoute>) {
    let name = crate::orchestrator::ORCHESTRATOR_SESSION;
    let running = |name: &str| {
        read.world
            .sessions
            .iter()
            .any(|entry| entry.name == name && entry.status == Status::Running)
    };
    let holder = match holder {
        Ok(Some(holder)) if running(holder) => holder,
        Err(why) if running(name) => return (Proof::Gap(format!("role census: {why}")), None),
        _ => return (Proof::Absent, None),
    };
    let Some(dir) = read.dirs.get(holder) else {
        return (Proof::Absent, None);
    };
    let proved = prove_role(root, holder, dir);
    let panel = if holder == name {
        match &proved {
            Ok((uuid, _)) => Proof::Proven(uuid.clone()),
            Err(why) => Proof::Gap(why.clone()),
        }
    } else {
        Proof::Absent
    };
    let route = proved.ok().and_then(|proof| {
        let pair = read.pairs.get(holder)?.as_ref().ok()?;
        RoleRoute::bind(root, holder, dir, proof, pair.clone())
    });
    (panel, route)
}

/// How pressed each lead-pair seat of a session is, by seat name: its own
/// account's judged quota, `None` when unknown.
pub(super) type Pressure = Vec<(String, Option<f64>)>;

/// One read of the fleet.
pub(super) struct FleetRead {
    pub(super) dirs: BTreeMap<String, PathBuf>,
    /// Each session's recorded `session_id`, canonical or empty.
    pub(super) ids: BTreeMap<String, String>,
    /// The `ids` its raw meta names exactly once, in this same read: the only
    /// identity a session menu may act on.
    pub(super) sole: BTreeMap<String, String>,
    pub(super) world: World,
    pub(super) facts: BTreeMap<String, fleet::Facts>,
    pub(super) needs: BTreeMap<String, Section>,
    pub(super) fleet: fleet::Fleet,
    /// Each session's lead pair as its meta names it now.
    pub(super) pairs: BTreeMap<String, Result<Vec<Seat>, String>>,
    /// No durable source failed: a session missing from `dirs` is gone.
    pub(super) scanned: bool,
}

impl FleetRead {
    fn local_sessions(
        &mut self,
        snapshot: &crate::liveness::Snapshot,
        sockets: &crate::fleet_read::SocketPaths,
        app: Option<&ServerId>,
    ) {
        // The picker skips sessions without an attention rank. The fleet still
        // saw those sessions and knows which socket answered for each.
        for session in &snapshot.sessions {
            let candidate = &session.candidate;
            let Some(fact @ fleet::Facts::OtherServer) = self.facts.get_mut(&candidate.name) else {
                continue;
            };
            let recorded = candidate
                .durable
                .as_ref()
                .and_then(|record| record.server.entitles())
                .map(|selector| ServerId::Selected(selector.clone()));
            let server = candidate
                .live
                .as_ref()
                .map(|live| &live.server)
                .or(recorded.as_ref());
            *fact = match server
                .zip(app)
                .and_then(|(on, here)| sockets.same_socket(on, here))
            {
                Some(true) if candidate.live.is_some() => fleet::Facts::NotPublished,
                Some(false) => fleet::Facts::OtherServer,
                _ => fleet::Facts::Unconfirmed,
            };
        }
    }

    /// An incomplete read can lose the old folder before it sees the new one.
    /// Keep the last proven id of home through that gap.
    pub(super) fn follow_home(&self, home: &mut Option<String>, proof: &mut Option<String>) {
        let Some(old) = home.as_deref() else {
            return;
        };
        if let Some(id) = proof.as_deref()
            && let Some(new) = self.renamed(old, id)
        {
            *home = Some(new.to_owned());
        } else if let Some(id) = self.sole.get(old).filter(|id| !id.is_empty()) {
            *proof = Some(id.clone());
        }
    }

    /// Follow the recorded incarnation only if the previous name no longer
    /// identifies it and exactly one new session proves this same uuid.
    pub(super) fn renamed(&self, old: &str, id: &str) -> Option<&str> {
        if !self.scanned
            || id.is_empty()
            || self
                .ids
                .get(old)
                .is_some_and(|now| now.is_empty() || now == id)
        {
            return None;
        }
        let mut matches = self.ids.iter().filter(|(_, now)| *now == id);
        let (name, _) = matches.next()?;
        (matches.next().is_none() && self.sole.get(name).is_some_and(|one| one == id))
            .then_some(name.as_str())
    }
}

/// One stage of a standing console's lane, as every view of a session reads it.
pub(crate) struct LaneRead {
    /// The lane so far; a needs gap or a failed read is named in its coverage.
    pub(crate) lane: Lane,
    /// The needs section, when it was read.
    pub(crate) needs: Option<Section>,
    /// Whether the console answered: `false` leaves the lane its failure alone.
    pub(crate) read: bool,
    /// The line that stands while the main seat's busy steer is off.
    pub(crate) steer: Option<String>,
}

/// One stage of `console`'s lane toward `reach`, the global config at `global`
/// read afresh so a changed `relay_replies` shows on the next read, and the
/// session's records read by `records`. The app's panel and `ae web` share it.
pub(crate) fn read_lane(
    console: &mut Console,
    reach: Reach,
    global: &Path,
    records: &mut dyn FnMut(&Path) -> crate::session::RecordSnapshot,
) -> LaneRead {
    console.relay_replies(crate::config::global_relay_replies(Some(global)));
    match console.read_staged(reach, records) {
        Ok(read) => {
            let mut lane = read.lane;
            let needs = match read.needs {
                Ok(section) => Some(section),
                Err(why) => {
                    lane.coverage.push(format!("needs you unread: {why}"));
                    None
                }
            };
            LaneRead {
                lane,
                needs,
                read: true,
                steer: read.steer,
            }
        }
        Err(why) => LaneRead {
            lane: Lane {
                items: Vec::new(),
                coverage: vec![why],
            },
            needs: None,
            read: false,
            steer: None,
        },
    }
}

/// One read of session `name` through its console.
pub(super) struct ViewRead {
    pub(super) name: String,
    /// The `session_id` the console is bound to.
    pub(super) id: String,
    pub(super) seq: u64,
    pub(super) lane: Lane,
    pub(super) needs: Option<Section>,
    /// The roster `/open` names, after a settled read.
    pub(super) roster: Option<Vec<SeatRef>>,
    /// [`LaneRead::steer`].
    pub(super) steer: Option<String>,
}

/// How eagerly a session is kept read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tier {
    /// The selection and home: read again every refresh.
    Hot,
    /// The sidebar neighbours, two each side: read again only once stale
    /// AND older than the last change of selection.
    Warm,
    /// The rest: read once.
    Cold,
}

/// The sessions to keep read, most wanted first: the selection, home, the
/// neighbours one then two rows away (below before above), then the rest in
/// sidebar order — at most [`KEEP`].
pub(super) fn order(
    rows: &[String],
    selected: Option<&str>,
    home: Option<&str>,
) -> Vec<(String, Tier)> {
    let mut out: Vec<(String, Tier)> = Vec::new();
    let mut add = |name: &str, tier| {
        if out.len() < KEEP && !out.iter().any(|(kept, _)| kept == name) {
            out.push((name.to_owned(), tier));
        }
    };
    selected
        .into_iter()
        .chain(home)
        .for_each(|name| add(name, Tier::Hot));
    if let Some(at) = selected.and_then(|name| rows.iter().position(|row| row == name)) {
        for step in [1, 2] {
            let below = rows.get(at + step);
            let above = at.checked_sub(step).and_then(|at| rows.get(at));
            below
                .into_iter()
                .chain(above)
                .for_each(|name| add(name, Tier::Warm));
        }
    }
    for name in rows {
        add(name, Tier::Cold);
    }
    out
}

/// What the reader does next.
enum Job {
    Fleet,
    Look(String),
    View(String),
    Settings,
    Read(Box<ReadAsk>),
    Records(Box<RecordsAsk>),
    Peek(Box<PeekAsk>),
    /// One read of the shown Statistics tab's store.
    Stats,
    /// One unit of the tool-statistics reader, and the shown page's answer.
    Tools,
    Wait(Instant),
}

/// The shown Statistics tab's watch on the store: the overlay generation it
/// answers, when its last read completed, and what that read answered.
struct Watch {
    generation: u64,
    last: Option<Instant>,
    sent: Option<disk::Glance>,
}

/// The shown tool-statistics page's watch: the overlay generation and the
/// page it answers, when its last read completed, and what it answered.
struct ToolsWatch {
    generation: u64,
    ask: crate::tool_stats::Ask,
    last: Option<Instant>,
    sent: Option<crate::tool_stats::View>,
}

/// What the hint row says to a web control used while its last use still runs.
const WEB_BUSY: &str = "ae web is starting…";
/// The web thread's phases: none runs, it asks a listener, it starts one.
const WEB_IDLE: u8 = 0;
const WEB_ASKING: u8 = 1;
const WEB_STARTING: u8 = 2;

/// How often the shown tool-statistics page reads its small documents again;
/// an always-due background sweep cannot hold it off longer.
const TOOLS_REFRESH: Duration = Duration::from_secs(1);

/// The paths the settings reads resolve through, selected once by the UI.
#[derive(Debug, Clone, Default)]
pub(super) struct SettingsPaths {
    /// The operator's home, where default client config homes live.
    pub(super) home: Option<PathBuf>,
    /// The current global ae config.
    pub(super) global: PathBuf,
    /// The invocation-local ae config, when there is one.
    pub(super) local: Option<PathBuf>,
}

/// What a session's owed asks were read from: the journal's resets and cursor,
/// the session's id and its start.
type ReadOf = (u64, Option<crate::events::Cursor>, String, Option<i64>);

/// A session's owed asks as last read.
#[derive(Default)]
struct Owed {
    of: Option<ReadOf>,
    asks: BTreeMap<String, String>,
}

/// Everything the reader holds between reads.
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent facts of one reader's state, no flag pair names a mode"
)]
pub(super) struct Reader {
    root: PathBuf,
    home: Option<String>,
    home_id: Option<String>,
    server: Option<ServerId>,
    /// The server and pane this app runs in, from tmux's own markers.
    own: Option<(ServerId, String)>,
    /// The version an exec restart meant this app to be, when it landed in
    /// another core: such an app never restarts again.
    landed: Option<String>,
    /// The durable view file to read at start, when this start was handed no
    /// view by an exec restart: `None` reads nothing.
    saved: Option<PathBuf>,
    /// The version the command link already named at this app's first look,
    /// when not its own: this core did not arrive through that link, and an
    /// exec of it would only land here again.
    unlinked: Option<String>,
    looked: bool,
    writing: Option<Box<Binding>>,
    consoles: BTreeMap<String, Console>,
    /// When each session's last read COMPLETED.
    read_at: BTreeMap<String, Instant>,
    dirs: BTreeMap<String, PathBuf>,
    ids: BTreeMap<String, String>,
    rows: Vec<String>,
    selected: Option<String>,
    /// The session the open orchestrator panel shows, read as the selection is.
    panel: Option<String>,
    focus_at: Instant,
    fleet_at: Option<Instant>,
    live_facts: Option<(Vec<crate::quota::LiveSeatFact>, bool, i64)>,
    rereads: BTreeSet<String>,
    looks: BTreeSet<String>,
    /// Sessions whose look has already been sent to the app for this incarnation.
    read_looks: BTreeSet<String>,
    /// Home's look is drawn, so no other session's look dresses the app.
    home_drawn: bool,
    seq: u64,
    settings_paths: SettingsPaths,
    /// The open overlay's generation and its last quota read, if any.
    settings: Option<(u64, Option<Instant>)>,
    /// Config and about already read for the open overlay.
    settings_full: bool,
    /// The open peek panel's ask and when its last capture COMPLETED.
    peek: Option<(Box<PeekAsk>, Option<Instant>)>,
    /// The open reader's ask while it is unread: one shot, gone once answered.
    read: Option<Box<ReadAsk>>,
    /// A card menu's dialog ask while it is unread: one shot, gone once answered.
    records: Option<Box<RecordsAsk>>,
    /// The Ends handed to their owners and not heard of yet.
    endings: Vec<EndingAsk>,
    /// The panel's seat ask not yet handed to its own thread.
    seat: Option<u64>,
    /// Whether the web control was used and its thread is not yet started.
    web: bool,
    /// The web thread's phase: idle, asking, or starting `ae web` and waiting
    /// for it. A use while it is not idle starts nothing more.
    web_phase: Arc<AtomicU8>,
    /// The session the open overlay's instructions tab is for: the selection
    /// when it opened, never retargeted while it stays open.
    settings_session: Option<String>,
    /// The agy answer held between settings reads, so an open overlay asks once per TTL.
    agy: crate::quota::AgyCache,
    /// Raw quota history held across the settings overlay's two-second refreshes.
    history: crate::quota::HistoryCache,
    /// The one agy ask out on its own thread, landed by the next settings read.
    flight: Option<Flight>,
    /// The fleet's journals as last read.
    journals: Journals,
    /// What [`Reader::read_world`] last read of each session's owed asks.
    owed: BTreeMap<PathBuf, Owed>,
    /// The shown Statistics tab's watch on the store, if any.
    stats: Option<Watch>,
    /// The shown tool-statistics page's watch, if any.
    tools: Option<ToolsWatch>,
    /// The tool-statistics view and its coverage as last read from
    /// `stats/tools/`, and the epoch read before them: the coverage only
    /// when its generation is the view's.
    tools_cache: Option<(
        crate::tool_stats::incr::Published,
        Option<Coverage>,
        Option<u64>,
    )>,
    /// Sessions whose last stage read was answered: one still staging is due
    /// again at once, one whose read failed waits its tier.
    answered: BTreeSet<String>,
    /// The incarnation, read time and lead-pair pressure last seen under each name.
    pressure: BTreeMap<String, (String, Instant, Pressure)>,
    /// The clock of the topic list's read, which runs on a thread of its own.
    topics: super::topics::Leg,
    /// What that read reads: the web page's collector, a test's stand-in.
    topics_read: super::topics::TopicsRead,
}

/// How long a session's seat pressure stands before its quota files are read
/// again: the vendor's numbers move slowly and the read is bounded, not free.
const PRESSURE_TTL: Duration = Duration::from_mins(1);

/// An agy ask running off the reader: the home and epoch it was asked for, and where its
/// answer and completion epoch arrive.
struct Flight {
    home: PathBuf,
    asked_at: i64,
    done: Receiver<(crate::transport::AgyRun, i64)>,
}

/// The latest verified stop since this launch. An "already stopped" reply
/// proves no time, and an unreadable launch cannot exclude an older stop.
fn stopped_at(records: &crate::session::RecordSnapshot, start: i64) -> Option<i64> {
    let events = &records.events.as_ref()?.events;
    events
        .iter()
        .rev()
        .find(|event| {
            event.ts.epoch() >= start
                && crate::watchdog_state::is_clean_stop(event)
                && event.summary.as_deref() != Some(crate::watchdog_state::ALREADY_STOPPED_SUMMARY)
        })
        .map(|event| event.ts.epoch())
}

/// The records, needs and orchestrator proof for one fleet read.
struct Sources<'a> {
    stop: &'a dyn Fn(&Path, i64) -> Option<i64>,
    needs: &'a mut dyn FnMut(&str, &Path) -> Result<Section, String>,
    holder: Option<&'a str>,
}

/// Start the reader on its own thread; answers arrive on `wake`.
///
/// # Errors
///
/// Why the thread could not be started.
pub(super) fn spawn(
    reader: Reader,
    wake: Sender<Wake>,
) -> std::io::Result<(Sender<Request>, std::thread::JoinHandle<()>)> {
    let (ask, asks) = std::sync::mpsc::channel();
    let handle = std::thread::Builder::new()
        .name("ae-app-reader".to_owned())
        .spawn(move || reader.run(&asks, &wake))?;
    Ok((ask, handle))
}

impl Reader {
    pub(super) fn new(root: PathBuf, home: Option<String>, server: Option<ServerId>) -> Self {
        Self {
            root,
            home,
            home_id: None,
            server,
            own: None,
            landed: None,
            saved: None,
            unlinked: None,
            looked: false,
            writing: None,
            consoles: BTreeMap::new(),
            read_at: BTreeMap::new(),
            dirs: BTreeMap::new(),
            ids: BTreeMap::new(),
            rows: Vec::new(),
            selected: None,
            panel: None,
            focus_at: Instant::now(),
            fleet_at: None,
            live_facts: None,
            rereads: BTreeSet::new(),
            looks: BTreeSet::new(),
            read_looks: BTreeSet::new(),
            home_drawn: false,
            seq: 0,
            settings_paths: SettingsPaths::default(),
            settings: None,
            settings_full: false,
            peek: None,
            read: None,
            records: None,
            endings: Vec::new(),
            seat: None,
            web: false,
            web_phase: Arc::new(AtomicU8::new(WEB_IDLE)),
            settings_session: None,
            agy: crate::quota::AgyCache::default(),
            history: crate::quota::HistoryCache::default(),
            flight: None,
            journals: Journals::default(),
            owed: BTreeMap::new(),
            stats: None,
            tools: None,
            tools_cache: None,
            answered: BTreeSet::new(),
            pressure: BTreeMap::new(),
            topics: super::topics::Leg::default(),
            topics_read: super::topics::READ,
        }
    }

    /// The paths the settings reads resolve through; set once before spawn.
    pub(super) fn settings_paths(&mut self, paths: SettingsPaths) -> &mut Self {
        self.settings_paths = paths;
        self
    }

    /// The server and pane this app runs in, when tmux names both; set once
    /// before spawn.
    pub(super) fn own_pane(&mut self, server: Option<ServerId>, pane: Option<String>) -> &mut Self {
        self.own = server.zip(pane);
        self
    }

    /// The version an exec restart meant this app to be, when it is not this
    /// one; set once before spawn.
    pub(super) fn landed(&mut self, version: Option<String>) -> &mut Self {
        self.landed = version;
        self
    }

    /// The durable view file this start may restore from; set once before
    /// spawn, and only when no exec restart handed a view on.
    pub(super) fn saved(&mut self, path: Option<PathBuf>) -> &mut Self {
        self.saved = path;
        self
    }

    /// A reader whose topic list reads through `read` instead of the web
    /// page's collector: a test holds and counts it.
    #[cfg(test)]
    pub(super) fn with_topics_read(mut self, read: super::topics::TopicsRead) -> Self {
        self.topics_read = read;
        self
    }

    /// Read until the UI is gone.
    fn run(mut self, asks: &Receiver<Request>, wake: &Sender<Wake>) {
        let send = |answer| wake.send(Wake::Answer(Box::new(answer))).is_ok();
        if let Some((view, at)) = self.handover() {
            if !send(Answer::Handover { view, at }) {
                return;
            }
        } else if let Some(held) = self.saved.take().and_then(|path| saved::read_file(&path))
            && !send(Answer::Saved(held.view))
        {
            return;
        }
        loop {
            loop {
                match asks.try_recv() {
                    Ok(request) => self.take(request),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
            if let Some(generation) = self.seat.take()
                && let Some(answer) = self.ask_seat(generation, wake)
                && !send(answer)
            {
                return;
            }
            if std::mem::take(&mut self.web)
                && let Some(answer) = self.ask_web(wake)
                && !send(answer)
            {
                return;
            }
            let now = Instant::now();
            self.topics_leg(now, wake);
            let job = self.next(now);
            let fleet = matches!(job, Job::Fleet);
            let answers = match job {
                Job::Fleet => self.fleet(),
                Job::Look(name) => vec![self.look(&name)],
                Job::View(name) => self.view_answers(&name),
                Job::Settings => self.settings_answers(),
                Job::Read(ask) => vec![self.read(&ask)],
                Job::Records(ask) => vec![self.records(&ask)],
                Job::Peek(ask) => vec![self.peek(&ask)],
                Job::Stats => self.stats_read(now).into_iter().collect(),
                Job::Tools => self.tools_step(now).into_iter().collect(),
                Job::Wait(until) => {
                    // The topic list's next read is not kept waiting either.
                    let until = self.topics.due(now).map_or(until, |due| until.min(due));
                    match asks.recv_timeout(until.saturating_duration_since(Instant::now())) {
                        Ok(request) => self.take(request),
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                    Vec::new()
                }
            };
            if !answers.into_iter().all(send) {
                return;
            }
            // The fleet is drawn before the command link is read.
            if fleet && !send(Answer::Core(self.core())) {
                return;
            }
        }
    }

    /// The view the restart that started this app handed over: read, and
    /// unset whatever it was, only by the app that proves it is the chat of
    /// its home session; it counts only when it is for this pane, this
    /// version and fresh. Anything else is today's default view.
    fn handover(&self) -> Option<(View, i64)> {
        let ((server, pane), home) = (self.own.as_ref()?, self.home.as_deref()?);
        let text = transport::observe_session_option(server, home, handover::OPTION)?;
        let panes = transport::observe_window_panes(server, home)?;
        let uuid = transport::observe_session_option(server, home, theme::SESSION_ID_OPTION)?;
        let dir = console::locate(&self.root, home);
        let bound = dir
            .as_deref()
            .map(console::recorded_uuid)
            .unwrap_or_default();
        console::toggle::own_chat(&panes, pane, &uuid, &bound).ok()?;
        let id = transport::observe_session_id(server, home)?;
        let _ = transport::clear_option(server, tmux::OptionScope::Session, &id, handover::OPTION);
        let held = handover::parse(&text)?;
        let now = Timestamp::now().epoch();
        held.admits(pane, crate::shape::VERSION, now)
            .then_some((held.view, held.at))
    }

    pub(super) fn take(&mut self, request: Request) {
        match request {
            Request::Focus(selected) => {
                // The composer's caption needs the selected session's look
                // even when home supplies the look for the rest of the app.
                if let Some(name) = selected.as_ref().filter(|name| {
                    self.home.as_ref() != Some(*name) && !self.read_looks.contains(*name)
                }) {
                    self.looks.insert(name.clone());
                }
                // If Settings opened with no selected or home session, it
                // reads for the first selection, at once.
                if let Some((generation, _)) = self.settings
                    && self.settings_session.is_none()
                    && let Some(name) = &selected
                {
                    self.settings_session = Some(name.clone());
                    self.settings_full = false;
                    self.settings = Some((generation, None));
                }
                self.selected = selected;
                self.focus_at = Instant::now();
                self.evict();
            }
            Request::Panel(panel) => {
                if let Some(name) = panel.as_ref().filter(|name| {
                    self.home.as_ref() != Some(*name) && !self.read_looks.contains(*name)
                }) {
                    self.looks.insert(name.clone());
                }
                self.panel = panel;
                self.evict();
            }
            Request::Reread(name) => drop(self.rereads.insert(name)),
            Request::Writing(binding) => self.writing = binding,
            Request::Settings { open, generation } => {
                self.stats = None;
                self.tools = None;
                if open {
                    self.settings = Some((generation, None));
                    self.settings_full = false;
                    self.settings_session = self.selected.clone().or_else(|| self.home.clone());
                } else {
                    self.settings = None;
                    self.settings_full = false;
                    self.settings_session = None;
                }
            }
            Request::Peek(ask) => self.peek = ask.map(|ask| (ask, None)),
            Request::Read(ask) => self.read = ask,
            Request::Records(ask) => self.records = ask,
            Request::Ending(ask) => {
                self.endings.retain(|held| held.name != ask.name);
                self.endings.push(*ask);
            }
            Request::Seat(generation) => self.seat = Some(generation),
            Request::Topics(wanted) => self.topics.want(wanted),
            Request::OpenWeb => self.web = true,
            // Hidden, the watch goes; shown, a fresh one is due at once and
            // answers whatever it reads. A stale overlay's arm is dropped.
            Request::Stats { generation, shown } => {
                if !shown {
                    self.stats = None;
                } else if matches!(self.settings, Some((open, _)) if open == generation) {
                    self.stats = Some(Watch {
                        generation,
                        last: None,
                        sent: None,
                    });
                }
            }
            // Hidden, the watch goes (the cache stays); shown, the page of
            // `ask` answers at once, then on every change. A stale overlay's
            // arm is dropped.
            Request::Tools {
                generation,
                shown,
                ask,
            } => {
                if !shown {
                    self.tools = None;
                } else if matches!(self.settings, Some((open, _)) if open == generation) {
                    self.tools = Some(ToolsWatch {
                        generation,
                        ask,
                        last: None,
                        sent: None,
                    });
                }
            }
        }
    }

    /// One read of the Statistics store for the watched tab, completed at
    /// `now`: an answer only when what it shows changed since the last one.
    /// The overlay's session is resolved at each read, so an id the fleet
    /// learns after the tab opened is used from the next read on.
    pub(super) fn stats_read(&mut self, now: Instant) -> Option<Answer> {
        let this = (self.settings_session.as_ref()).and_then(|name| self.ids.get(name));
        let watch = self.stats.as_mut()?;
        let glance = disk::glance(&mut disk::Files::at(&self.root), this.map(String::as_str));
        watch.last = Some(now);
        if watch.sent.as_ref() == Some(&glance) {
            return None;
        }
        watch.sent = Some(glance.clone());
        Some(Answer::Stats {
            generation: watch.generation,
            glance: Box::new(glance),
        })
    }

    /// One read of the shown tool-statistics page at `now`: the small
    /// coverage document, the view only when its generation moved, then the
    /// page's answer when it changed. Never a transcript: the upkeep thread
    /// alone reads those (plan r4 §5).
    pub(super) fn tools_step(&mut self, now: Instant) -> Option<Answer> {
        let watch = self.tools.as_ref()?;
        let ask = watch.ask.clone();
        let generation = watch.generation;
        let mut files = disk::Files::at(&self.root);
        // A reset or a repair starts the generations again under a new
        // epoch, so the held view is the store's only for the epoch read
        // here, before the documents: a view read after it is never older.
        let epoch = disk::active_epoch(&mut files).ok().flatten();
        let coverage = match store::load_coverage(&mut files) {
            Loaded::Ok(coverage) => Some(coverage),
            _ => None,
        };
        // A view of another epoch is never drawn, even while the new
        // epoch has no view of its own yet.
        if (self.tools_cache.as_ref()).is_some_and(|(_, _, at)| *at != epoch) {
            self.tools_cache = None;
        }
        let held = (self.tools_cache.as_ref()).map(|(view, _, at)| (*at, view.generation));
        let moved = (coverage.as_ref()).map(|coverage| (epoch, coverage.generation));
        if (held.is_none() || moved != held)
            && let Loaded::Ok(view) = store::load_view(&mut files)
        {
            self.tools_cache = Some((view, None, epoch));
        }
        if let Some((view, held, _)) = &mut self.tools_cache {
            // Never two generations in one answer.
            *held = coverage.filter(|coverage| coverage.generation == view.generation);
        }
        let caps = crate::tool_stats::Caps::SLICE;
        let view = if let Some((published, coverage, _)) = &self.tools_cache {
            let mut view = crate::tool_stats::incr::combine(published, &ask, &caps);
            if let Some(coverage) = coverage {
                coverage.apply(&mut view, &ask);
            }
            view
        } else {
            // Nothing published yet: the first build is under way.
            let empty = crate::tool_stats::incr::Published {
                generation: 0,
                convs: Vec::new(),
                over_cap: 0,
            };
            let mut view = crate::tool_stats::incr::combine(&empty, &ask, &caps);
            if view.state == crate::tool_stats::State::NoSupported {
                view.state = crate::tool_stats::State::Numbers;
            }
            view
        };
        let watch = self.tools.as_mut()?;
        watch.last = Some(now);
        if watch.sent.as_ref() == Some(&view) {
            return None;
        }
        watch.sent = Some(view.clone());
        Some(Answer::Tools {
            generation,
            view: Box::new(view),
        })
    }

    /// When the shown tool-statistics page reads next, `None` with no watch.
    fn tools_due(&self, now: Instant) -> Option<Instant> {
        let watch = self.tools.as_ref()?;
        Some(watch.last.map_or(now, |at| at + TOOLS_REFRESH))
    }

    /// When the watched Statistics tab reads next, `None` with no watch.
    fn stats_due(&self, now: Instant) -> Option<Instant> {
        let watch = self.stats.as_ref()?;
        Some(watch.last.map_or(now, |at| at + STATS_REFRESH))
    }

    /// Whether session `name` has a console to read through.
    fn readable(&self, name: &str) -> bool {
        self.dirs.contains_key(name)
    }

    /// When session `name` of `tier` is next due, `None` for never.
    fn due(&self, name: &str, tier: Tier, now: Instant) -> Option<Instant> {
        let Some(at) = self.read_at.get(name) else {
            return Some(now);
        };
        if self.staging(name, self.reach(name)) {
            return Some(now);
        }
        match tier {
            Tier::Hot => Some(*at + REFRESH),
            Tier::Warm => (*at < self.focus_at).then_some(*at + REFRESH),
            Tier::Cold => None,
        }
    }

    /// The first job due at `now` by priority — the fleet until it is first
    /// read, a reread, a look, the selection, the fleet, home, the
    /// neighbours, the rest — else a wait until the earliest falls due.
    /// The open overlay's settings read immediately, then every refresh,
    /// below the looks so it never starves the main view. The shown
    /// Statistics tab's first read per show follows the selection and fleet,
    /// before the other sessions; every later refresh only when nothing is due.
    fn next(&self, now: Instant) -> Job {
        let Some(fleet_at) = self.fleet_at else {
            return Job::Fleet;
        };
        if let Some(name) = self.rereads.iter().find(|name| self.readable(name)) {
            return Job::View(name.clone());
        }
        if let Some(name) = self.looks.first() {
            return Job::Look(name.clone());
        }
        if let Some((_, last)) = self.settings {
            let due = last.map_or(now, |at| at + REFRESH);
            if due <= now {
                return Job::Settings;
            }
        }
        if let Some(ask) = &self.read {
            return Job::Read(ask.clone());
        }
        if let Some(ask) = &self.records {
            return Job::Records(ask.clone());
        }
        if let Some((ask, last)) = &self.peek
            && last.is_none_or(|at| at + peek::PEEK_EVERY <= now)
        {
            return Job::Peek(ask.clone());
        }
        let mut order = self
            .kept()
            .into_iter()
            .filter(|(name, _)| self.readable(name))
            .map(|(name, tier)| (Some(name.clone()), self.due(&name, tier, now)))
            .peekable();
        let mut candidates = Vec::new();
        if let Some(first) = order.next_if(|(name, _)| *name == self.selected) {
            candidates.push(first);
        }
        candidates.push((None, Some(fleet_at + REFRESH)));
        // What the visible UI waits on: the selected session's view and the fleet.
        let visible = candidates.len();
        candidates.extend(order);
        let due = |(_, due): &&(Option<String>, Option<Instant>)| due.is_some_and(|due| due <= now);
        if let Some((name, _)) = candidates[..visible].iter().find(due) {
            return name.clone().map_or(Job::Fleet, Job::View);
        }
        // A tab just shown reads its first glance before the background sweep
        // of the other sessions, once per show; every later read waits below.
        if self
            .stats
            .as_ref()
            .is_some_and(|watch| watch.last.is_none())
        {
            return Job::Stats;
        }
        // The shown tool page answers next (cached or progress, no transcript
        // IO), then once a second ahead of the background sweep: one small
        // read, then the sweep goes on.
        let tools = self.tools_due(now);
        if tools.is_some_and(|due| due <= now) {
            return Job::Tools;
        }
        if let Some((name, _)) = candidates[visible..].iter().find(due) {
            return name.clone().map_or(Job::Fleet, Job::View);
        }
        let stats = self.stats_due(now);
        if stats.is_some_and(|due| due <= now) {
            return Job::Stats;
        }
        let until = candidates
            .iter()
            .filter_map(|(_, due)| *due)
            .chain(stats)
            .chain(tools)
            .fold(fleet_at + REFRESH, Instant::min);
        // A first settings read never waits: it is due at once, above.
        let until = match self.settings {
            Some((_, Some(last))) => until.min(last + REFRESH),
            _ => until,
        };
        let until = match self.peek {
            Some((_, Some(last))) => until.min(last + peek::PEEK_EVERY),
            _ => until,
        };
        Job::Wait(until.min(now + REFRESH))
    }

    /// Read the fleet again: home's look (and the selection's when home's is
    /// not drawn), whether the writer may still write, then `ae list`'s world folded into
    /// the sidebar.
    pub(super) fn fleet(&mut self) -> Vec<Answer> {
        let mut answers: Vec<Answer> = self
            .home
            .clone()
            .map(|home| self.look(&home))
            .into_iter()
            .collect();
        if let Some(name) = self.undressed() {
            answers.push(self.look(&name));
        }
        let now = Timestamp::now();
        let read = self.read_world();
        let crate::fleet_read::WorldRead {
            snapshot,
            world,
            panes,
            sockets,
            ..
        } = read;
        let records: BTreeMap<&Path, _> = snapshot
            .sessions
            .iter()
            .filter_map(|session| session.candidate.durable.as_ref())
            .map(|durable| (durable.path.as_path(), &durable.snapshot))
            .collect();
        let dirs: BTreeMap<String, PathBuf> = snapshot
            .sessions
            .iter()
            .filter_map(|session| {
                let durable = session.candidate.durable.as_ref()?;
                Some((session.candidate.name.clone(), durable.path.clone()))
            })
            .collect();
        let picker = self
            .server
            .as_ref()
            .and_then(transport::observe_picker_sessions);
        let incomplete = world.losses > 0 || !snapshot.incomplete.is_empty();
        self.live_facts = (!incomplete || !world.sessions.is_empty()).then(|| {
            (
                fleet_live_facts(
                    &snapshot,
                    &world,
                    &panes,
                    &sockets,
                    self.server.as_ref(),
                    picker.as_deref(),
                ),
                incomplete,
                world.now.epoch(),
            )
        });
        // Needs from this read's own records and pane listings; tmux is asked
        // again only for a session this read did not find Running.
        let mut needs = |name: &str, dir: &Path| {
            let Some(snapshot) = records.get(dir) else {
                return console::needs_of(name, dir);
            };
            let panes = panes
                .get(dir)
                .cloned()
                .map_or(Panes::Observe, Panes::Listed);
            console::lead_pair_at(dir)
                .and_then(|lead_pair| console::needs_in(name, dir, snapshot, lead_pair, panes))
        };
        // A failed or damaged census proves no holder: nothing is hidden, and
        // the panel's seat ask tells why. The proof keeps the failure.
        let census = crate::settings_menu::role_holder(&self.root);
        let holder = census.clone().ok().flatten();
        let mut sources = Sources {
            stop: &|dir, start| stopped_at(records.get(dir)?, start),
            needs: &mut needs,
            holder: holder.as_deref(),
        };
        let mut read = Self::fold_from(
            self.home.as_deref(),
            dirs,
            world,
            picker.as_deref(),
            &crate::fleet_order(),
            now,
            &mut sources,
        );
        read.local_sessions(&snapshot, &sockets, self.server.as_ref());
        let lost = |source: &FailedSource| !matches!(source, FailedSource::Server(_));
        read.scanned = !snapshot.incomplete.iter().any(lost);
        self.follow_names(&read);
        answers.extend(self.owned());
        self.fleet_at = Some(Instant::now());
        self.refresh_caption_looks(&read.ids);
        self.dirs.clone_from(&read.dirs);
        self.ids.clone_from(&read.ids);
        self.rows = read.fleet.rows.iter().map(|row| row.name.clone()).collect();
        self.evict();
        let census = census
            .as_ref()
            .map(Option::as_deref)
            .map_err(String::as_str);
        let (proof, route) = orchestrator_proof(&read, &self.root, census);
        answers.push(Answer::Fleet(read));
        answers.push(Answer::Orchestrator(proof));
        answers.push(Answer::ComposerRole { holder, route });
        answers.extend(self.ended());
        answers
    }

    /// `ae list`'s world, each idle seat of a running session marked with the
    /// ask it owes. A journal is read for that again only when its bytes, the
    /// session's id or its start changed.
    fn read_world(&mut self) -> crate::fleet_read::WorldRead {
        let journals = &mut self.journals;
        let mut read = crate::fleet_read::world_read(&self.root, &mut |dir| journals.snapshot(dir));
        let idle = |entry: &&mut SessionEntry| {
            let idle = crate::harness_state::HarnessState::Idle;
            entry.status == Status::Running && entry.agents.iter().any(|seat| seat.observed == idle)
        };
        for entry in read.world.sessions.iter_mut().filter(idle) {
            let durable = read.snapshot.sessions.iter().find_map(|session| {
                let durable = session.candidate.durable.as_ref()?;
                (session.candidate.name == entry.name).then_some(durable)
            });
            let Some(durable) = durable else { continue };
            let events = durable.snapshot.events.as_ref();
            let of = (
                journals.resets(&durable.path),
                events.map(|events| events.cursor),
                crate::meta::session_id_in(&durable.path),
                entry.started_epoch,
            );
            let held = self.owed.entry(durable.path.clone()).or_default();
            if held.of.as_ref() != Some(&of) {
                held.asks = crate::launch::owed_before_start(&durable.path, entry);
                held.of = Some(of);
            }
            crate::launch::mark_owed(entry, &held.asks);
        }
        read
    }

    /// What each pending End's records say now, carried by the fleet read: no
    /// pending End, no read. A watch that told or was replaced is over. Only
    /// a stat that says `NotFound` is gone: any other failure proves nothing
    /// of a directory that may still hold the session.
    fn ended(&mut self) -> Vec<Answer> {
        let mut answers = Vec::new();
        self.endings.retain(|ask| {
            let events = crate::store::open(&ask.dir).events_source();
            let gone = crate::lifecycle::path_metadata(&ask.dir)
                .is_err_and(|why| why.kind() == std::io::ErrorKind::NotFound);
            let uuid = sole_uuid(&ask.dir);
            match ending::seen(ask, &events, gone, uuid.as_deref(), ask.asked.elapsed()) {
                ending::Seen::Pending => true,
                ending::Seen::Replaced => false,
                ending::Seen::Told(line) => {
                    answers.push(Answer::Ended {
                        name: ask.name.clone(),
                        line,
                    });
                    false
                }
            }
        });
        answers
    }

    /// What the command link says to this app, read with the fleet: once per
    /// refresh, from the installed shape only. The first look, itself
    /// included, fixes the version this app never execs into.
    fn core(&mut self) -> Option<super::upgrade::Upgrade> {
        let shape = crate::shape::current();
        let upgrade = super::upgrade::seen(
            shape,
            |_| super::upgrade::link_version(crate::doors::home().as_deref()),
            || crate::autoupgrade::automatic(shape, crate::doors::no_autostart()),
            || self.restart(),
        );
        if !std::mem::replace(&mut self.looked, true) {
            self.unlinked = upgrade.as_ref().map(|upgrade| upgrade.version.clone());
        }
        upgrade.map(|upgrade| super::upgrade::unlinked(upgrade, self.unlinked.as_deref()))
    }

    /// How this app moves to the linked core: by its own pane's stamp, a chat
    /// window's proven respawn or an exec of the link. An app an exec landed
    /// in another core does not move again.
    fn restart(&self) -> Result<super::upgrade::Via, String> {
        if let Some(version) = &self.landed {
            return Err(format!(
                "restarted for ae {version} but running ae {}",
                crate::shape::VERSION
            ));
        }
        let stamp =
            (self.own.as_ref()).map(|(server, pane)| transport::observe_pane_console(server, pane));
        super::upgrade::via(
            stamp.as_ref().map(Option::as_deref),
            || self.chat_restart(),
            || super::upgrade::link_path(crate::doors::home().as_deref()),
        )
    }

    /// The restart of this app in its own pane, proven as the chat window of
    /// home, the session it was started for.
    fn chat_restart(&self) -> Result<crate::console::toggle::Restart, String> {
        let (Some((server, pane)), Some(home)) = (&self.own, &self.home) else {
            return Err("this app runs in no tmux pane of a home session".to_owned());
        };
        let dir = self.dirs.get(home).map(PathBuf::as_path);
        crate::console::toggle::restart_plan(server, pane, home, &self.root, dir)
    }

    /// [`Reader::fold_from`] with every needs read now and nothing
    /// kept: the full read a kept one must equal.
    #[cfg(test)]
    pub(super) fn fold(
        &self,
        dirs: BTreeMap<String, PathBuf>,
        world: World,
        picker: Option<&[tmux::PickerSession]>,
        order: &theme::FleetOrder,
        now: Timestamp,
    ) -> FleetRead {
        let holder = crate::settings_menu::role_holder(&self.root).ok().flatten();
        let mut sources = Sources {
            stop: &|dir, start| stopped_at(&crate::session::RecordSnapshot::read(dir), start),
            needs: &mut console::needs_of,
            holder: holder.as_deref(),
        };
        let home = self.home.as_deref();
        Self::fold_from(home, dirs, world, picker, order, now, &mut sources)
    }

    /// Fold one read of the fleet: the seat facts of every live session, the
    /// stopped ones' verified stops, the needs of every live session that
    /// asks for attention, each session's identity, the sidebar rows and
    /// each lead pair — the needs read from `sources`.
    fn fold_from(
        home: Option<&str>,
        dirs: BTreeMap<String, PathBuf>,
        world: World,
        picker: Option<&[tmux::PickerSession]>,
        order: &theme::FleetOrder,
        now: Timestamp,
        sources: &mut Sources<'_>,
    ) -> FleetRead {
        let facts = world
            .sessions
            .iter()
            .filter(|entry| entry.status != Status::Stopped)
            .map(|entry| (entry.name.clone(), facts_of(entry, picker, now)))
            .collect();
        // An unverified stop keeps the start for sorting alone.
        let mut stops = BTreeMap::new();
        let moments: BTreeMap<String, i64> = world
            .sessions
            .iter()
            .filter(|entry| entry.status == Status::Stopped)
            .filter_map(|entry| {
                let dir = dirs.get(&entry.name)?;
                match crate::inventory::last_live(dir) {
                    tmux::Evidence::At(start) => {
                        let stop = (sources.stop)(dir, start);
                        stops.insert(entry.name.clone(), stop);
                        Some((entry.name.clone(), stop.unwrap_or(start)))
                    }
                    _ => None,
                }
            })
            .collect();
        let needs = world
            .sessions
            .iter()
            .filter(|entry| entry.attention.is_some() && entry.status != Status::Stopped)
            .filter_map(|entry| {
                let dir = dirs.get(&entry.name)?;
                let section = (sources.needs)(&entry.name, dir).ok()?;
                Some((entry.name.clone(), section))
            })
            .collect();
        let mut fleet = fleet::rows(
            &world,
            sources.holder,
            &facts,
            &moments,
            order,
            &needs,
            home,
            now,
        );
        for row in &mut fleet.rows {
            if let fleet::Line2::NotRunning { stopped_secs, .. } = &mut row.line2 {
                *stopped_secs = stops
                    .get(&row.name)
                    .copied()
                    .flatten()
                    .map(|at| now.epoch().saturating_sub(at).max(0));
            }
        }
        // Each identity and its lead pair from one console, so they agree.
        let (ids, pairs): (BTreeMap<String, String>, _) = dirs
            .iter()
            .map(|(name, dir)| {
                let console = Console::open(name.clone(), dir.clone());
                let pair = console.seats().and_then(term::pair_of);
                let id = console.uuid().to_owned();
                ((name.clone(), id), (name.clone(), pair))
            })
            .unzip();
        let sole = (ids.iter())
            .filter_map(|(name, id)| {
                let one = sole_uuid(dirs.get(name)?)?;
                (one == *id).then(|| (name.clone(), one))
            })
            .collect();
        FleetRead {
            dirs,
            ids,
            sole,
            world,
            facts,
            needs,
            fleet,
            pairs,
            scanned: true,
        }
    }

    /// The sessions to keep read: the [`order`] of the selection, home and the
    /// rows, with the open panel's session hot right after the selection.
    fn kept(&self) -> Vec<(String, Tier)> {
        let mut kept = order(&self.rows, self.selected.as_deref(), self.home.as_deref());
        if let Some(panel) = &self.panel
            && !kept.iter().any(|(name, _)| name == panel)
        {
            let at = usize::from(self.selected.is_some()).min(kept.len());
            kept.insert(at, (panel.clone(), Tier::Hot));
        }
        kept
    }

    /// Drop every foreign console no longer kept: out of the [`order`], gone
    /// from the fleet, moved, or bound to an identity its session no longer
    /// records. Its next read opens it afresh.
    fn evict(&mut self) {
        let keep: Vec<String> = self.kept().into_iter().map(|(name, _)| name).collect();
        let (dirs, ids) = (&self.dirs, &self.ids);
        self.consoles.retain(|name, console| {
            keep.contains(name)
                && dirs.get(name).is_some_and(|dir| dir == console.dir())
                && ids.get(name).is_some_and(|id| id == console.uuid())
        });
        let consoles = &self.consoles;
        self.read_at.retain(|name, _| consoles.contains_key(name));
        self.answered.retain(|name| consoles.contains_key(name));
        // A session keeps its minute even when its console falls out of view.
        self.pressure
            .retain(|name, (id, _, _)| ids.get(name) == Some(id));
        let fleet: Vec<PathBuf> = dirs.values().cloned().collect();
        self.journals.retain(&fleet);
        self.owed.retain(|dir, _| fleet.contains(dir));
    }

    /// Keep the cached caption looks for this fleet's incarnations and
    /// requeue any missing look currently on screen.
    fn refresh_caption_looks(&mut self, ids: &BTreeMap<String, String>) {
        self.read_looks.retain(|name| {
            ids.get(name)
                .is_some_and(|id| self.ids.get(name).is_none_or(|old| old == id))
        });
        for name in self.selected.iter().chain(&self.panel).filter(|name| {
            self.home.as_ref() != Some(*name)
                && ids.contains_key(*name)
                && !self.read_looks.contains(*name)
        }) {
            self.looks.insert(name.clone());
        }
    }

    /// The selection whose look a fleet read reads beside home's: one while
    /// home's is not drawn, and never home's twice.
    fn undressed(&self) -> Option<String> {
        self.selected
            .clone()
            .filter(|name| !self.home_drawn && self.home.as_ref() != Some(name))
    }

    /// Session `name`'s drawn look, and whether home's is drawn.
    pub(super) fn look(&mut self, name: &str) -> Answer {
        let (look, zone) = match self.dirs.get(name) {
            Some(dir) => {
                let server = crate::session_launch::recorded_server_resolved(dir);
                console::look_on(server.as_ref(), name, true)
            }
            None => console::look_of(name, true),
        };
        self.noted(name, look.is_some());
        Answer::Look {
            name: name.to_owned(),
            look,
            zone,
        }
    }

    /// Session `name`'s look is read, `drawn` or not: home's says whether
    /// home's is drawn.
    fn noted(&mut self, name: &str, drawn: bool) {
        self.looks.remove(name);
        self.read_looks.insert(name.to_owned());
        if self.home.as_deref() == Some(name) {
            self.home_drawn = drawn;
        }
    }

    /// One staged read of session `name`, and, for the selection or home, how
    /// pressed its lead pair is beside it.
    fn view_answers(&mut self, name: &str) -> Vec<Answer> {
        let mut answers: Vec<Answer> = self.stage(name).into_iter().collect();
        let hot = self.selected.as_deref() == Some(name) || self.home.as_deref() == Some(name);
        let id = match answers.first() {
            Some(Answer::View(view)) if hot => Some(view.id.clone()),
            _ => None,
        };
        if let Some(id) = id {
            let pressure = self.pressure_at(name, Instant::now());
            answers.push(Answer::Pressure {
                name: name.to_owned(),
                id,
                pressure,
            });
            let (at, dir) = (Instant::now(), self.dirs.get(name));
            if let Some(count) = dir.and_then(|dir| crate::lifecycle::waiting_lines(dir)) {
                answers.push(Answer::Waiting(name.to_owned(), count, at));
            }
        }
        // The panel's seat: its pane proven NOW, as `/open` proves it, then
        // one capture read for the mic.
        let shown = match answers.first() {
            Some(Answer::View(view)) if self.panel.as_deref() == Some(name) => {
                Some((view.id.clone(), view.roster.clone()))
            }
            _ => None,
        };
        if let Some((id, Some(roster))) = shown
            && let Some(mic) = self.voice_read(name, &id, &roster)
        {
            answers.push(Answer::Voice { id, mic });
        }
        answers
    }

    /// One read of session `name`'s main seat for the panel's mic: `None`
    /// when the reader knows no server, record or main seat to read.
    fn voice_read(&self, name: &str, id: &str, roster: &[SeatRef]) -> Option<super::draw::Mic> {
        let dir = self.dirs.get(name)?;
        // The server the session records, as the look read and the outside
        // pane view take it: the proof below refuses any other.
        let server = &crate::session_launch::recorded_server_resolved(dir)?;
        let seat = roster.iter().find(|seat| seat.slot == "main")?;
        Some(match proven_pane(server, name, id, dir, Ok(seat)) {
            Ok(target) => super::panel::mic_read(server, dir, &target.pane),
            Err(_) => super::draw::Mic::Unknown,
        })
    }

    /// How pressed each lead-pair seat of session `name` is, by seat name: its
    /// own account's judged quota. The quota files are read at most once per
    /// [`PRESSURE_TTL`] per session; a session the reader does not know has
    /// none. Starts no process: [`crate::quota::observe`] reads files only.
    fn pressure_at(&mut self, name: &str, now: Instant) -> Pressure {
        let Some(dir) = self.dirs.get(name) else {
            return Vec::new();
        };
        // The view's console can already be newer than the last fleet read.
        let id = self.consoles.get(name).map_or_else(
            || console::recorded_uuid(dir),
            |console| console.uuid().to_owned(),
        );
        if id.is_empty() {
            self.pressure.remove(name);
            return Vec::new();
        }
        if let Some((owner, read_at, kept)) = self.pressure.get(name)
            && *owner == id
            && now.saturating_duration_since(*read_at) < PRESSURE_TTL
        {
            return kept.clone();
        }
        let read = crate::autoreseat::leg::pair_pressure(&self.root, dir, Timestamp::now());
        // An empty read found no seat to judge: not an answer to keep.
        if read.is_empty() {
            self.pressure.remove(name);
        } else {
            self.pressure
                .insert(name.to_owned(), (id, now, read.clone()));
        }
        read
    }

    fn follow_names(&mut self, read: &FleetRead) {
        // The folder may move between the prior proof and the fleet read.
        // Re-prove the pair at its one new address before reporting a loss.
        if let Some(binding) = &mut self.writing
            && let Some(new) = read.renamed(binding.console.name(), binding.console.uuid())
            && let Some(dir) = read.dirs.get(new)
        {
            binding.console = Console::bound(
                new.to_owned(),
                dir.clone(),
                binding.console.uuid().to_owned(),
            );
        }
        read.follow_home(&mut self.home, &mut self.home_id);
    }

    /// Whether the writer may still write, read now.
    pub(super) fn owned(&self) -> Option<Answer> {
        let bound = self.writing.as_ref()?;
        let reading = reading(&bound.console, &bound.seats);
        Some(Answer::Owned {
            entry: bound.entry,
            reading,
            at: Instant::now(),
        })
    }

    /// Session `name` read through every stage, predecessors too whatever
    /// the selection: the answer of the last, each read by [`Reader::stage_at`].
    #[cfg(test)]
    pub(super) fn view(&mut self, name: &str) -> Option<Answer> {
        let mut answer = self.stage_at(name, Reach::Every);
        while self.staging(name, Reach::Every) {
            answer = self.stage_at(name, Reach::Every);
        }
        answer
    }

    /// How far session `name`'s staged reads go: predecessors only for the
    /// selection.
    fn reach(&self, name: &str) -> Reach {
        if self.selected.as_deref() == Some(name) || self.panel.as_deref() == Some(name) {
            Reach::Every
        } else {
            Reach::Current
        }
    }

    /// Whether session `name`'s last read was answered and its console has a
    /// stage left at `reach`.
    fn staging(&self, name: &str, reach: Reach) -> bool {
        self.answered.contains(name)
            && self
                .consoles
                .get(name)
                .is_some_and(|console| console.staging(reach))
    }

    /// Read one stage of session `name` through its console, as far as its
    /// [`Reader::reach`] goes.
    pub(super) fn stage(&mut self, name: &str) -> Option<Answer> {
        self.stage_at(name, self.reach(name))
    }

    /// Read one stage of session `name` toward `reach`: its lane, with any
    /// needs gap named in its coverage, its needs and its roster.
    fn stage_at(&mut self, name: &str, reach: Reach) -> Option<Answer> {
        self.rereads.remove(name);
        let dir = self.dirs.get(name)?.clone();
        let console = self
            .consoles
            .entry(name.to_owned())
            .or_insert_with(|| Console::open_standing(name.to_owned(), dir));
        let journals = &mut self.journals;
        let LaneRead {
            lane,
            needs,
            read,
            steer,
        } = read_lane(console, reach, &self.settings_paths.global, &mut |dir| {
            journals.snapshot(dir)
        });
        if read {
            self.answered.insert(name.to_owned());
        } else {
            self.answered.remove(name);
        }
        let roster = console.roster().map(<[SeatRef]>::to_vec);
        let id = console.uuid().to_owned();
        self.read_at.insert(name.to_owned(), Instant::now());
        self.seq += 1;
        Some(Answer::View(ViewRead {
            name: name.to_owned(),
            id,
            seq: self.seq,
            lane,
            needs,
            roster,
            steer,
        }))
    }

    /// One capture of the open peek panel's pane: the seat's pane proven NOW,
    /// as `/open` proves it, then its screen as plain text; a refusal or a
    /// failed capture is the body instead, by name. The read gate holds the
    /// whole read before anything is touched.
    fn peek(&mut self, ask: &PeekAsk) -> Answer {
        crate::read_gate("peek");
        let proof = proven_pane(
            &ask.server,
            &ask.session,
            &ask.uuid,
            &ask.dir,
            Ok(&ask.seat),
        );
        let body = match proof {
            Err(why) => peek::refused(&ask.seat.name, &why),
            Ok(target) => {
                let screen = transport::capture_seat(&ask.server, &target, peek::HISTORY);
                peek::captured(screen.as_ref().map(|(ran, text)| (*ran, text.as_str())))
            }
        };
        let at = Instant::now();
        if let Some((_, last)) = self.peek.as_mut() {
            *last = Some(at);
        }
        Answer::Peek {
            generation: ask.generation,
            at,
            body,
        }
    }

    /// The file the open reader asked for, read once: through the one door,
    /// then decoded, or the folder it asked for, listed as its bounded tree's
    /// rows. Every refusal, the door's or the decoder's, is the one
    /// gap `refused: read <path>: <why>`. The read gate holds the whole read
    /// before anything is touched; the ask is gone once it is answered.
    pub(super) fn read(&mut self, ask: &ReadAsk) -> Answer {
        crate::read_gate("reader");
        let roots = filedoor::Roots {
            dir: ask.base.dir.as_ref().map(PathBuf::from),
            home: ask.base.home.as_ref().map(PathBuf::from),
        };
        let gap = |why: &str| reader::Body::Gap(format!("refused: read {}: {why}", ask.path));
        let body = match filedoor::open(Path::new(&ask.path), &roots, reader::MAX_BYTES) {
            filedoor::Read::Refused(why) => gap(&why),
            filedoor::Read::Tree(tree) => reader::Body::Tree {
                lines: reader::tree_lines(&tree),
            },
            filedoor::Read::Bytes { bytes, size } => match reader::decode(&bytes, size) {
                reader::Body::Gap(why) => gap(&why),
                text => text,
            },
        };
        if (self.read.as_ref()).is_some_and(|held| held.generation == ask.generation) {
            self.read = None;
        }
        Answer::Read {
            generation: ask.generation,
            body,
        }
    }

    /// The rows a card menu's dialog shows, read once: the live identity
    /// option (a stopped session's card stands in for it), the meta, and — only
    /// when those two name one incarnation — the events or the memos, folded by
    /// the tmux session menu's own `activity_cells` and `memo_cells`. A gap is
    /// a row, never a guess. The ask is gone once it is answered.
    fn records(&mut self, ask: &RecordsAsk) -> Answer {
        let option = if ask.live {
            match crate::session_launch::recorded_server_resolved(&ask.dir) {
                Some(server) => session_menu::live_identity(&server, &ask.session),
                None => tmux::OptionReading::Unknown,
            }
        } else {
            match ask.uuid.as_str() {
                "" => tmux::OptionReading::Vacant,
                uuid => tmux::OptionReading::Set(uuid.to_owned()),
            }
        };
        let meta = session_menu::MetaSource::read(&ask.dir);
        let proven = session_menu::correlated(&option, &meta);
        let store = crate::store::open(&ask.dir);
        let now = Timestamp::now();
        let rows = match ask.dialog {
            Dialog::Memos => {
                let memo = if proven {
                    store.memo_source()
                } else {
                    crate::store::SourceRead::Absent
                };
                session_menu::memo_cells(&option, &meta, &memo, now)
            }
            Dialog::Activity => {
                let events = if proven {
                    store.events_source()
                } else {
                    crate::store::SourceRead::Absent
                };
                session_menu::activity_cells(&option, &meta, &events, now)
            }
        };
        if (self.records.as_ref()).is_some_and(|held| held.generation == ask.generation) {
            self.records = None;
        }
        Answer::Records {
            generation: ask.generation,
            rows,
        }
    }

    /// The settings answer, and with the first of an open the orchestrator
    /// profile facts that ride beside the config.
    fn settings_answers(&mut self) -> Vec<Answer> {
        let first = !self.settings_full;
        let mut answers = vec![self.settings()];
        if first {
            answers.push(self.orchestrator());
        }
        answers
    }

    /// The orchestrator row of the current global, the profiles a launch
    /// accepts and what the saved orchestrator session recorded.
    fn orchestrator(&self) -> Answer {
        let (generation, _) = self.settings.unwrap_or((0, None));
        let paths = &self.settings_paths;
        // The scan, not `console::locate`: a source that failed to enumerate
        // means a saved orchestrator may be hiding there, so no record found
        // is then an unknown profile, never "no session".
        let scan =
            crate::inventory::durable_meta_records(&crate::inventory::Roots::under(&self.root));
        let meta_dir = (scan.records.iter())
            .find(|record| record.name == crate::orchestrator::ORCHESTRATOR_SESSION)
            .map(|record| record.path.clone());
        let view = super::settings::resolve_orchestrator(
            meta_dir.as_deref(),
            &paths.global,
            paths.home.as_deref(),
        );
        Answer::OrchestratorProfile {
            generation,
            view: if scan.incomplete.is_empty() {
                view
            } else {
                view.with_incomplete_lookup()
            },
        }
    }

    /// The open overlay's bodies for its generation: quota every time,
    /// config, about and instructions once per open. The read gate holds the whole read
    /// before anything is touched.
    fn settings(&mut self) -> Answer {
        crate::read_gate("settings");
        let (generation, _) = self.settings.unwrap_or((0, None));
        let paths = self.settings_paths.clone();
        self.land();
        let (quota, keys) = {
            let roots = crate::inventory::Roots::under(&self.root);
            let now = crate::time::Timestamp::now().epoch();
            let inputs = crate::quota::Inputs {
                home: paths.home.as_deref(),
                global: Some(paths.global.as_path()),
                local: paths.local.as_deref(),
                sessions: Some(roots.sessions()),
                now,
            };
            let (quota, keys, due) = crate::quota::view_held_keyed(
                &inputs,
                &self.agy,
                self.flight.is_some(),
                &mut self.history,
            );
            if let Some(home) = due {
                self.fly(home, now);
            }
            (quota, keys)
        };
        let (config, about, instructions) = if self.settings_full {
            (None, None, None)
        } else {
            let home_dir = self
                .home
                .as_deref()
                .and_then(|home| crate::console::locate(&self.root, home));
            let selected_dir = (self.settings_session.as_deref())
                .and_then(|name| crate::console::locate(&self.root, name));
            let config = super::settings::resolve_config(selected_dir.as_deref(), &paths.global);
            let about_dir = home_dir.unwrap_or_else(|| self.root.join("sessions"));
            let about = self.about(&about_dir, &paths.global);
            (Some(config), Some(about), Some(self.instructions()))
        };
        self.settings = Some((generation, Some(Instant::now())));
        self.settings_full = true;
        Answer::Settings {
            generation,
            quota,
            config,
            about,
            instructions,
            live_seats: self.live_facts.as_ref().map(|(facts, incomplete, at)| {
                let mut seats = crate::quota::project_live_seats(facts, &keys, *incomplete);
                for group in &mut seats.groups {
                    group.observed_at = Some(*at);
                }
                seats
            }),
        }
    }

    /// Settle the agy ask that has finished; one that ended without an answer is a failure.
    fn land(&mut self) {
        let Some(flight) = &self.flight else {
            return;
        };
        let (answer, done_at) = match flight.done.try_recv() {
            Ok(done) => done,
            Err(TryRecvError::Disconnected) => (crate::transport::AgyRun::Failed, flight.asked_at),
            Err(TryRecvError::Empty) => return,
        };
        self.agy
            .settle(&flight.home, flight.asked_at, done_at, answer);
        self.flight = None;
    }

    /// Ask agy for `home` on its own thread, detached and never waited for: the reader keeps
    /// answering, and the next settings read after it finishes lands the answer.
    fn fly(&mut self, home: PathBuf, asked_at: i64) {
        let (send, done) = std::sync::mpsc::channel();
        let (leg, asked) = (self.agy.leg(), home.clone());
        let spawned = std::thread::Builder::new()
            .name("ae-app-agy".to_owned())
            .spawn(move || {
                let _ = send.send(crate::quota::ask(&leg, &asked, asked_at));
            });
        if spawned.is_err() {
            let failed = crate::transport::AgyRun::Failed;
            self.agy.settle(&home, asked_at, asked_at, failed);
            return;
        }
        self.flight = Some(Flight {
            home,
            asked_at,
            done,
        });
    }

    /// Start the topic list's read when it is due, on its own thread and
    /// detached: the reader never waits on it, so no key, fleet or lane read
    /// does. The thread answers on `wake` itself, then sends the read's cache
    /// back for the next one; one that does not start drops the cache, and the
    /// next read starts on a fresh one.
    fn topics_leg(&mut self, now: Instant, wake: &Sender<Wake>) {
        self.topics.land();
        let Some((mut sticky, back)) = self.topics.start(now) else {
            return;
        };
        let (root, read, wake) = (self.root.clone(), self.topics_read, wake.clone());
        let _ = std::thread::Builder::new()
            .name("ae-app-topics".to_owned())
            .spawn(move || {
                let (column, seat) = read(&root, &mut sticky);
                let read = super::topics::TopicRead { column, seat };
                let _ = wake.send(Wake::Answer(Box::new(Answer::Topics(Box::new(read)))));
                let _ = back.send(sticky);
            });
    }

    /// Ask for the orchestrator seat of panel `generation` on its own thread,
    /// detached: discovery and a start can take the launch's whole wait, and
    /// the reader keeps answering. The thread answers on `wake` itself; the
    /// answer returned here is the refusal when no thread starts.
    fn ask_seat(&self, generation: u64, wake: &Sender<Wake>) -> Option<Answer> {
        let (root, wake) = (self.root.clone(), wake.clone());
        let launch = self.server.clone();
        let invoking = self.own.as_ref().map(|(server, _)| server.clone());
        let spawned = std::thread::Builder::new()
            .name("ae-app-seat".to_owned())
            .spawn(move || {
                let said = seat::ask(&root, invoking.as_ref(), launch.as_ref());
                let answer = Answer::Seat { generation, said };
                let _ = wake.send(Wake::Answer(Box::new(answer)));
            });
        spawned.is_err().then(|| Answer::Seat {
            generation,
            said: Said::Waiting(Some(
                "orchestrator not started: its start thread could not run".to_owned(),
            )),
        })
    }

    /// Ask this state root's `ae web` to open a browser, on its own thread,
    /// detached: the answer waits for the listener's opener, and the reader
    /// keeps answering. With no `ae web` running, on macOS, the thread first
    /// starts one in its own tmux session on the app's server and says so.
    /// The thread answers on `wake` itself. A use while the thread runs starts
    /// nothing: during a start it is told so, during an ask the hint row keeps
    /// what it shows. The answer returned here is that word, or the refusal
    /// when no thread starts.
    fn ask_web(&self, wake: &Sender<Wake>) -> Option<Answer> {
        use crate::web::local_link;
        let taken = self.web_phase.compare_exchange(
            WEB_IDLE,
            WEB_ASKING,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
        match taken {
            Ok(_) => {}
            Err(WEB_STARTING) => {
                return Some(Answer::Web {
                    line: WEB_BUSY.to_owned(),
                });
            }
            Err(_) => return None,
        }
        let (root, wake) = (self.root.clone(), wake.clone());
        let (server, phase) = (self.server.clone(), Arc::clone(&self.web_phase));
        let spawned = std::thread::Builder::new()
            .name("ae-app-web".to_owned())
            .spawn(move || {
                let tell = |line: &str| {
                    let answer = Answer::Web {
                        line: line.to_owned(),
                    };
                    let _ = wake.send(Wake::Answer(Box::new(answer)));
                };
                // Heard only when a start begins: from then on a repeat use is
                // told that `ae web` is starting.
                let progress = |line: &str| {
                    phase.store(WEB_STARTING, Ordering::SeqCst);
                    tell(line);
                };
                let line = match server {
                    Some(server) => {
                        let port = local_link::app_port();
                        let starter = local_link::TmuxStarter::new(server, &root);
                        let wait = local_link::READY_WAIT;
                        local_link::open_or_start(&root, port, wait, &starter, &progress)
                    }
                    None => local_link::open(&root),
                };
                phase.store(WEB_IDLE, Ordering::SeqCst);
                tell(&line);
            });
        if spawned.is_ok() {
            return None;
        }
        self.web_phase.store(WEB_IDLE, Ordering::SeqCst);
        Some(Answer::Web {
            line: local_link::Failure::Refused.to_string(),
        })
    }

    /// The instructions tab for the session the overlay opened on: its records
    /// are located the way home's are, so a stopped session renders the same.
    fn instructions(&self) -> super::settings::InstructionsView {
        match self.settings_session.as_deref() {
            Some(name) => super::settings::resolve_instructions(
                crate::console::locate(&self.root, name).as_deref(),
                name,
            ),
            None => super::settings::InstructionsView::Gap("no session selected".to_owned()),
        }
    }

    /// The about tab's read facts for the home session at `home_dir`.
    fn about(
        &self,
        home_dir: &std::path::Path,
        current_global: &std::path::Path,
    ) -> super::settings::AboutFacts {
        let (tmux_version, tmux_verdict) = match self.server.as_ref() {
            Some(server) => {
                let probe = crate::transport::observe_tmux_floor(server);
                (probe.found().to_owned(), probe.verdict().as_str())
            }
            None => (String::new(), "unknown"),
        };
        let server = match crate::session_launch::recorded_server_resolved(home_dir) {
            Some(crate::inventory::ServerId::Ambient) => "ambient".to_owned(),
            Some(selected) => crate::tmux::server_args(&selected).join(" "),
            None => "unresolvable".to_owned(),
        };
        super::settings::AboutFacts {
            tmux_version,
            tmux_verdict,
            state_root: self.root.display().to_string(),
            config_file: current_global.display().to_string(),
            server,
        }
    }
}

/// Whether `console`'s session may be written, as the composer takes it:
/// its incarnation and lead pair are still the `seats` it opened with.
pub(super) fn reading(console: &Console, seats: &[Seat]) -> Reading {
    match term::still(seats, console.seats()) {
        Ok(()) => Reading::Owner,
        Err(why) => Reading::NotOwner(why),
    }
}

/// The canonical `session_id` the raw meta in `dir` names exactly once, as
/// it reads now; `None` for a doubled, absent or unreadable row.
pub(super) use crate::console::target::sole_uuid;

fn fleet_live_facts(
    snapshot: &crate::liveness::Snapshot,
    world: &World,
    panes: &crate::fleet_read::ListedPanes,
    sockets: &crate::fleet_read::SocketPaths,
    server: Option<&ServerId>,
    picker: Option<&[crate::tmux::PickerSession]>,
) -> Vec<crate::quota::LiveSeatFact> {
    let mut facts = Vec::new();
    for (classified, entry) in snapshot.sessions.iter().zip(&world.sessions) {
        if entry.status == crate::digest::Status::Stopped {
            continue;
        }
        let record = classified.candidate.durable.as_ref();
        let roster = record
            .and_then(|record| record.snapshot.meta.as_ref())
            .map_or(&[][..], crate::meta::Meta::roster);
        let recorded = record
            .and_then(|record| record.server.entitles())
            .map(|selector| ServerId::Selected(selector.clone()));
        let fact = picker
            .and_then(|rows| rows.iter().find(|row| row.name == entry.name))
            .map(|row| row.agents.as_str());
        let listed: Option<Vec<_>> = record
            .and_then(|record| panes.get(&record.path))
            .and_then(Option::as_ref)
            .map(|agents| {
                agents
                    .iter()
                    .filter_map(|agent| {
                        Some(crate::tmux::WatchPane {
                            pane_id: agent.pane_id.clone()?,
                            slot: Some(agent.slot.clone()),
                            agent: None,
                            current_command: String::new(),
                            pane_pid: None,
                            observed: String::new(),
                            window: None,
                        })
                    })
                    .collect()
            });
        facts.extend(live_session(
            entry,
            roster,
            (sockets, recorded.as_ref(), server),
            fact,
            listed.as_deref(),
            world.now,
        ));
    }
    facts
}

/// Same fleet pass for the durable account, socket proof and pane proof.
fn live_session(
    entry: &crate::digest::SessionEntry,
    roster: &[crate::meta::RosterEntry],
    proof: (
        &crate::fleet_read::SocketPaths,
        Option<&ServerId>,
        Option<&ServerId>,
    ),
    fact: Option<&str>,
    panes: Option<&[crate::tmux::WatchPane]>,
    now: Timestamp,
) -> Vec<crate::quota::LiveSeatFact> {
    let (sockets, recorded, app) = proof;
    let same = recorded
        .zip(app)
        .is_some_and(|(recorded, app)| sockets.known_same(recorded, app));
    crate::quota::live_seat_facts(entry, roster, fact, panes, same, now)
}

#[cfg(test)]
mod tests {
    //! Oracles: the brief's rulings 2 and 3 (priority, cadence), ruling
    //! appuse-b R-B5/R-B7 (what keeps home writable), the fixture root's own
    //! records and the existing owners' coverage words.

    #[test]
    fn live_runtime_requires_the_recorded_socket_answer_to_match_the_app() {
        use crate::{
            digest::{AgentEntry, SessionEntry, Status},
            inventory::ServerId,
            meta::{Meta, Selector},
            time::Timestamp,
            tmux::WatchPane,
        };
        let recorded = ServerId::Selected(Selector::Name("ae".into()));
        let app = ServerId::Selected(Selector::Socket("/tmp/ae".into()));
        let meta = Meta::parse("seat.main=lead\nprofile.main=cl\nagent_bin.main=claude\n");
        let mut entry = SessionEntry::new("spec", Status::Running);
        entry.agents.push(AgentEntry {
            name: "lead".into(),
            reference: "lead".into(),
            alias: "cl".into(),
            alive: Some(true),
            ..AgentEntry::default()
        });
        let panes = [WatchPane {
            pane_id: "%3".into(),
            slot: Some("main".into()),
            agent: None,
            current_command: String::new(),
            pane_pid: None,
            observed: String::new(),
            window: None,
        }];
        let no_read = |_: &ServerId| -> Option<String> {
            panic!("new socket read");
        };
        for (answer, expected) in [("/tmp/ae", Some("Spec")), ("/tmp/other", None)] {
            let sockets =
                crate::fleet_read::SocketPaths::primed(no_read, &recorded, Some(answer.into()));
            let facts = super::live_session(
                &entry,
                meta.roster(),
                (&sockets, Some(&recorded), Some(&app)),
                Some("v2;2000000;60;lead:cl:working:%3:claude:Spec:xhigh:"),
                Some(&panes),
                Timestamp::from_epoch(2_000_000),
            );
            assert_eq!(facts[0].model.as_deref(), expected);
        }
    }
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use super::{Answer, Binding, Job, KEEP, Reader, Request, Tier, Wake, order};
    use crate::app::fleet::Line2;
    use crate::app::journals::tests::metered;
    use crate::app::tests::{ID, Root, entry, meta, session};
    use crate::app::{REFRESH, fleet_spec};
    use crate::attention::Reason;
    use crate::console::input::Key;
    use crate::console::input::Reading;
    use crate::console::{Console, term};
    use crate::digest::Status;
    use crate::listing::World;
    use crate::theme::FleetOrder;
    use crate::time::Timestamp;
    use ratatui_core::{buffer::Buffer, buffer::Cell, layout::Rect};

    fn rows(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn coverage(answer: Option<Answer>) -> Vec<String> {
        match answer {
            Some(Answer::View(view)) => view.lane.coverage,
            _ => panic!("a lane read"),
        }
    }

    fn viewing(job: &Job) -> Option<&str> {
        match job {
            Job::View(name) => Some(name),
            _ => None,
        }
    }

    /// Ruling 3: the selection, home, then the neighbours one then two rows
    /// away, then the rest in sidebar order, at most KEEP, each once.
    #[test]
    fn the_order_is_selection_home_neighbours_then_the_rest() {
        let fleet: Vec<String> = (0..KEEP + 4).map(|at| format!("s{at}")).collect();
        let kept = order(&fleet, Some("s5"), Some("s0"));
        let names: Vec<&str> = kept.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names.len(), KEEP);
        assert_eq!(names[..8], ["s5", "s0", "s6", "s4", "s7", "s3", "s1", "s2"]);
        let rest: Vec<String> = (8..KEEP).map(|at| format!("s{at}")).collect();
        assert_eq!(names[8..], rest);
        let tiers: Vec<Tier> = kept.iter().map(|(_, tier)| *tier).collect();
        assert_eq!(tiers[..2], [Tier::Hot, Tier::Hot]);
        assert!(tiers[2..6].iter().all(|tier| *tier == Tier::Warm));
        assert!(tiers[6..].iter().all(|tier| *tier == Tier::Cold));
        let edge = order(&rows(&["a", "b", "c"]), Some("a"), Some("b"));
        assert_eq!(
            edge,
            [
                ("a".to_owned(), Tier::Hot),
                ("b".to_owned(), Tier::Hot),
                ("c".to_owned(), Tier::Warm)
            ],
            "home stays hot as a neighbour; nothing above the top row"
        );
        let unselected = order(&rows(&["a", "b"]), None, Some("b"));
        assert_eq!(
            unselected,
            [("b".to_owned(), Tier::Hot), ("a".to_owned(), Tier::Cold)]
        );
    }

    /// Ruling 3 and I4: the fleet before anything is read; then a reread, a
    /// look, the selection, the fleet, home, a never-read neighbour; each due
    /// a REFRESH after its read COMPLETED; a neighbour again only once stale
    /// AND older than the last change of selection; the rest never twice.
    #[test]
    fn each_read_falls_due_by_its_priority_and_completion() {
        let root = Root::new("next");
        let mut reader = Reader::new(root.0.clone(), Some("api".to_owned()), None);
        let now = Instant::now();
        assert!(matches!(reader.next(now), Job::Fleet), "nothing read yet");
        reader.fleet_at = Some(now);
        reader.rows = rows(&["api", "web", "ops", "far", "end", "cold"]);
        for name in ["api", "web", "ops", "far", "end", "cold"] {
            reader.dirs.insert(name.to_owned(), PathBuf::from(name));
        }
        reader.take(Request::Focus(Some("ops".to_owned())));
        reader.focus_at = now;
        assert!(matches!(reader.next(now), Job::Look(ref name) if name == "ops"));
        reader.looks.clear();
        reader.rereads.insert("api".to_owned());
        assert_eq!(viewing(&reader.next(now)), Some("api"), "a reread first");
        reader.rereads.clear();
        for expected in ["ops", "api", "far", "web", "end", "cold"] {
            assert_eq!(viewing(&reader.next(now)), Some(expected));
            reader.read_at.insert(expected.to_owned(), now);
        }
        let later = now + REFRESH;
        assert!(matches!(reader.next(now), Job::Wait(until) if until == later));
        assert_eq!(viewing(&reader.next(later)), Some("ops"), "selection first");
        reader
            .read_at
            .insert("ops".to_owned(), later + Duration::from_secs(9));
        assert!(
            matches!(reader.next(later), Job::Fleet),
            "a slow read starves nothing"
        );
        reader.fleet_at = Some(later);
        assert_eq!(viewing(&reader.next(later)), Some("api"));
        reader.read_at.insert("api".to_owned(), later);
        assert!(
            matches!(reader.next(later), Job::Wait(_)),
            "a neighbour read after the last focus waits"
        );
        reader.focus_at = later;
        assert!(
            matches!(reader.next(later), Job::View(ref name) if name == "far" || name == "web" || name == "end")
        );
        for name in ["far", "web", "end"] {
            reader.read_at.insert(name.to_owned(), later);
        }
        let much_later = later + REFRESH * 10;
        reader.fleet_at = Some(much_later);
        for name in ["ops", "api"] {
            reader.read_at.insert(name.to_owned(), much_later);
        }
        assert!(
            matches!(reader.next(much_later), Job::Wait(_)),
            "the rest is read once; a neighbour once per focus"
        );
    }

    /// A selection with no console to read through is never read: the
    /// reader goes on to the rest instead of asking for it again and again.
    #[test]
    fn an_unreadable_selection_is_never_read() {
        let root = Root::new("ghost");
        let mut reader = Reader::new(root.0.clone(), Some("api".to_owned()), None);
        let now = Instant::now();
        reader.fleet_at = Some(now);
        reader.rows = rows(&["ghost", "api", "web"]);
        reader.dirs.insert("web".to_owned(), PathBuf::from("web"));
        reader.take(Request::Focus(Some("ghost".to_owned())));
        reader.looks.clear();
        assert_eq!(
            viewing(&reader.next(now)),
            Some("web"),
            "neither the dir-less selection nor an unopened home"
        );
    }

    /// The open panel's session is no fleet row, yet it is kept read hot
    /// right after the selection, and only once when the selection or home
    /// already keeps it.
    #[test]
    fn the_open_panel_session_is_kept_hot_after_the_selection_once() {
        let orch = crate::orchestrator::ORCHESTRATOR_SESSION;
        let root = Root::new("panel");
        let mut reader = Reader::new(root.0.clone(), None, None);
        reader.rows = rows(&["a", "b", "c"]);
        reader.take(Request::Focus(Some("b".to_owned())));
        reader.take(Request::Panel(Some(orch.to_owned())));
        let kept = |reader: &Reader| -> Vec<(String, Tier)> { reader.kept() };
        assert_eq!(
            kept(&reader),
            vec![
                ("b".to_owned(), Tier::Hot),
                (orch.to_owned(), Tier::Hot),
                ("c".to_owned(), Tier::Warm),
                ("a".to_owned(), Tier::Warm),
            ]
        );
        let mut homed = Reader::new(root.0.clone(), Some(orch.to_owned()), None);
        homed.rows = rows(&["a"]);
        homed.take(Request::Panel(Some(orch.to_owned())));
        assert_eq!(
            kept(&homed),
            vec![(orch.to_owned(), Tier::Hot), ("a".to_owned(), Tier::Cold)]
        );
    }

    /// Ruling 3: a neighbour read before the last change of selection is read
    /// again a REFRESH after that read completed, not sooner.
    #[test]
    fn a_stale_neighbour_waits_out_its_refresh() {
        let root = Root::new("warm");
        let mut reader = Reader::new(root.0.clone(), None, None);
        let read = Instant::now();
        reader.rows = rows(&["a", "b"]);
        reader.take(Request::Focus(Some("a".to_owned())));
        reader.looks.clear();
        for name in ["a", "b"] {
            reader.dirs.insert(name.to_owned(), PathBuf::from(name));
            reader.read_at.insert(name.to_owned(), read);
        }
        let now = read + REFRESH / 2;
        reader.focus_at = now;
        reader.fleet_at = Some(now);
        assert!(matches!(reader.next(now), Job::Wait(until) if until == read + REFRESH));
        reader.read_at.insert("a".to_owned(), now);
        assert_eq!(viewing(&reader.next(read + REFRESH)), Some("b"));
    }

    /// A focus queues a missing caption look while a fleet read still uses
    /// home to dress the app whenever home's look is drawn.
    #[test]
    fn a_foreign_focus_queues_one_caption_look_while_home_still_dresses_the_app() {
        let root = Root::new("looks");
        let mut reader = Reader::new(root.0.clone(), Some("api".to_owned()), None);
        reader.take(Request::Focus(Some("api".to_owned())));
        assert!(
            reader.looks.is_empty(),
            "home's look rides every fleet read"
        );
        assert_eq!(reader.undressed(), None, "home's look once");
        reader.take(Request::Focus(Some("web".to_owned())));
        assert!(reader.looks.contains("web"));
        assert_eq!(reader.undressed().as_deref(), Some("web"));
        reader.home_drawn = true;
        assert_eq!(reader.undressed(), None, "a drawn home dresses the app");
        reader.looks.clear();
        reader.take(Request::Focus(Some("ops".to_owned())));
        assert_eq!(reader.looks, BTreeSet::from(["ops".to_owned()]));
        reader.noted("ops", true);
        reader.take(Request::Focus(Some("api".to_owned())));
        reader.take(Request::Focus(Some("ops".to_owned())));
        assert!(reader.looks.is_empty(), "the cached caption look is reused");
        assert_eq!(
            reader.undressed(),
            None,
            "the caption leaves home in charge"
        );
    }

    #[test]
    fn a_relaunched_selection_reads_its_caption_look_again() {
        let root = Root::new("caption-relaunch");
        let mut reader = Reader::new(root.0.clone(), Some("api".to_owned()), None);
        let now = Instant::now();
        reader.fleet_at = Some(now);
        reader.ids = BTreeMap::from([("ops".to_owned(), "old-incarnation".to_owned())]);
        reader.take(Request::Focus(Some("ops".to_owned())));
        reader.noted("ops", true);

        let same = reader.ids.clone();
        reader.refresh_caption_looks(&same);
        assert!(
            !matches!(reader.next(now), Job::Look(_)),
            "the same incarnation reuses the caption look"
        );

        let replaced = BTreeMap::from([("ops".to_owned(), "new-incarnation".to_owned())]);
        reader.refresh_caption_looks(&replaced);
        assert!(
            matches!(reader.next(now), Job::Look(name) if name == "ops"),
            "the new incarnation of the selected name needs its own look"
        );
    }

    /// Only home's own look says whether home's look is drawn.
    #[test]
    fn only_homes_look_says_home_is_drawn() {
        let root = Root::new("drawn");
        let mut reader = Reader::new(root.0.clone(), Some("api".to_owned()), None);
        reader.looks.insert("web".to_owned());
        reader.noted("web", true);
        assert!(!reader.home_drawn);
        assert!(reader.looks.is_empty(), "a read look is no longer asked");
        reader.noted("api", true);
        assert!(reader.home_drawn);
        reader.noted("web", false);
        assert!(reader.home_drawn, "a foreign look leaves it");
        reader.noted("api", false);
        assert!(!reader.home_drawn);
    }

    /// I3: a foreign console bound to an identity its session no longer
    /// records is dropped, and so is its read stamp, so it reads afresh.
    #[test]
    fn a_console_bound_to_a_replaced_identity_is_dropped() {
        let root = Root::new("evict");
        let dir = session(&root, "web", "");
        let mut reader = Reader::new(root.0.clone(), None, None);
        reader.rows = rows(&["web"]);
        reader.dirs.insert("web".to_owned(), dir);
        reader.ids.insert("web".to_owned(), ID.to_owned());
        assert!(matches!(reader.view("web"), Some(Answer::View(view)) if view.id == ID));
        reader.read_at.insert("api".to_owned(), Instant::now());
        reader.evict();
        assert!(
            reader.consoles.contains_key("web"),
            "the same identity stays"
        );
        assert!(
            reader.read_at.contains_key("web") && !reader.read_at.contains_key("api"),
            "only a kept console keeps its read stamp"
        );
        let other = "0199c0de-0000-4890-abcd-ef0123456789";
        reader.ids.insert("web".to_owned(), other.to_owned());
        reader.evict();
        assert!(!reader.consoles.contains_key("web"));
        assert!(!reader.read_at.contains_key("web"), "due again");
    }

    /// A redrawn lane keeps the coverage that still stands: the board's
    /// follow reports a gap once (the chat prints it once), and every later
    /// read of the same session, home or foreign, still shows it.
    #[test]
    fn standing_coverage_survives_every_later_read() {
        let root = Root::new("coverage");
        let mut reader = Reader::new(root.0.clone(), Some("api".to_owned()), None);
        let api = root.0.join("sessions").join("api");
        reader.dirs.insert("api".to_owned(), api);
        let first = coverage(reader.view("api"));
        assert!(
            first.iter().any(|row| row.contains("api:lead")),
            "a seat with no conversation is a gap: {first:?}"
        );
        assert_eq!(
            coverage(reader.view("api")),
            first,
            "the home gap still stands"
        );
        let mut foreign = Reader::new(root.0.clone(), None, None);
        foreign
            .dirs
            .insert("api".to_owned(), root.0.join("sessions").join("api"));
        assert_eq!(coverage(foreign.view("api")), first);
        assert_eq!(
            coverage(foreign.view("api")),
            first,
            "a foreign view keeps it too"
        );
    }

    /// #19: each viewed foreign session reads through its own console.
    #[test]
    fn each_viewed_session_reads_through_its_own_console() {
        let root = Root::new("cache");
        let mut reader = Reader::new(root.0.clone(), None, None);
        for name in ["web", "ops"] {
            reader
                .dirs
                .insert(name.to_owned(), session(&root, name, ""));
        }
        for (viewed, other) in [("web", "ops"), ("ops", "web"), ("web", "ops")] {
            let coverage = coverage(reader.view(viewed)).join("\n");
            assert!(
                coverage.contains(&format!("{viewed}:lead")),
                "{viewed}: {coverage}"
            );
            assert!(
                !coverage.contains(&format!("{other}:")),
                "{viewed}: {coverage}"
            );
        }
    }

    /// R6: the selection's stages run back to back before a neighbour is
    /// read; a neighbour stops after its current conversations and is not due
    /// again for its predecessors, and selecting it makes them due at once.
    #[test]
    fn the_selection_stages_first_and_only_a_selection_reads_predecessors() {
        const BOTH: &str = "pane turns — loading: the current conversations, then the earlier ones";
        const EARLIER: &str = "pane turns — loading: the earlier conversations";
        let root = Root::new("stages");
        let tail = "harness_session_prior.main=claude:0199c0de-bbbb-4890-abcd-ef0123456789\n";
        let mut reader = Reader::new(root.0.clone(), None, None);
        reader.fleet_at = Some(Instant::now());
        reader.rows = rows(&["web", "ops"]);
        for name in ["web", "ops"] {
            reader
                .dirs
                .insert(name.to_owned(), session(&root, name, tail));
            reader.ids.insert(name.to_owned(), ID.to_owned());
        }
        let select = |reader: &mut Reader, name: &str| {
            reader.take(Request::Focus(Some(name.to_owned())));
            reader.looks.clear();
        };
        select(&mut reader, "web");
        let mut read = Vec::new();
        for _ in 0..8 {
            let Some(name) = viewing(&reader.next(Instant::now())).map(str::to_owned) else {
                break;
            };
            let coverage = coverage(reader.stage(&name));
            let loading = coverage.into_iter().find(|gap| gap.contains("loading:"));
            read.push((name, loading));
        }
        let stage = |name: &str, gap: Option<&str>| (name.to_owned(), gap.map(str::to_owned));
        assert_eq!(
            read,
            [
                stage("web", Some(BOTH)),
                stage("web", Some(EARLIER)),
                stage("web", None),
                stage("ops", Some(BOTH)),
                stage("ops", Some(EARLIER)),
            ],
            "the neighbour waits for its predecessors"
        );
        select(&mut reader, "ops");
        let job = reader.next(Instant::now());
        assert_eq!(viewing(&job), Some("ops"), "a new selection reads them now");
        let gaps = coverage(reader.stage("ops"));
        assert!(!gaps.iter().any(|gap| gap.contains("loading:")), "{gaps:?}");
    }

    /// A stage read that fails is no progress: it waits its tier, never spins.
    #[test]
    fn a_failed_stage_read_waits_its_tier() {
        let root = Root::new("stuck");
        let mut reader = Reader::new(root.0.clone(), None, None);
        let now = Instant::now();
        reader.fleet_at = Some(now);
        reader.rows = rows(&["web"]);
        let dir = session(&root, "web", "");
        reader.dirs.insert("web".to_owned(), dir.clone());
        reader.take(Request::Focus(Some("web".to_owned())));
        reader.looks.clear();
        assert!(!coverage(reader.stage("web")).is_empty());
        assert_eq!(viewing(&reader.next(now)), Some("web"), "staging: due now");
        std::fs::remove_file(dir.join("meta")).expect("meta gone");
        let failed = coverage(reader.stage("web"));
        assert!(failed[0].contains("meta unreadable"), "{failed:?}");
        assert!(
            matches!(reader.next(Instant::now()), Job::Wait(_)),
            "a failed read waits"
        );
    }

    /// A view is the settled read whatever the selection: a neighbour's
    /// predecessors are read too, never left loading.
    #[test]
    fn a_view_of_a_neighbour_reads_its_predecessors_too() {
        let root = Root::new("whole");
        let tail = "harness_session_prior.main=claude:0199c0de-bbbb-4890-abcd-ef0123456789\n";
        let mut reader = Reader::new(root.0.clone(), None, None);
        reader.rows = rows(&["web", "ops"]);
        for name in ["web", "ops"] {
            let dir = session(&root, name, tail);
            reader.dirs.insert(name.to_owned(), dir);
            reader.ids.insert(name.to_owned(), ID.to_owned());
        }
        reader.take(Request::Focus(Some("web".to_owned())));
        let gaps = coverage(reader.view("ops"));
        assert!(!gaps.iter().any(|gap| gap.contains("loading:")), "{gaps:?}");
        assert!(
            gaps.iter().any(|gap| gap.contains("predecessor 1")),
            "{gaps:?}"
        );
    }

    /// #9-13, #37-39: the fold over one read. Seat facts for every session
    /// still running, no stop time for a stopped one that has only its own
    /// launch row, needs only for a running session that asks for
    /// attention, each session's recorded identity, and the home pair.
    #[test]
    fn one_read_folds_facts_life_and_needs_by_status() {
        const LAUNCHED: i64 = 1_759_000_000;
        let root = Root::new("absorb");
        let dirs: BTreeMap<String, PathBuf> = [
            ("run", ""),
            ("stop", &*format!("launch_time.main={LAUNCHED}\n")),
            ("unk", ""),
        ]
        .into_iter()
        .map(|(name, tail)| (name.to_owned(), session(&root, name, tail)))
        .collect();
        let world = World::new(
            Timestamp::now(),
            vec![
                entry("run", Status::Running, Some(Reason::Blocked)),
                entry("stop", Status::Stopped, Some(Reason::Blocked)),
                entry("unk", Status::Unknown, None),
            ],
        );
        let reader = Reader::new(root.0.clone(), Some("api".to_owned()), None);
        let read = reader.fold(dirs, world, None, &FleetOrder::EMPTY, Timestamp::now());
        let keys = |map: Vec<&String>| map.into_iter().cloned().collect::<Vec<_>>();
        assert_eq!(keys(read.facts.keys().collect()), ["run", "unk"]);
        assert_eq!(keys(read.needs.keys().collect()), ["run"]);
        let stopped = read.fleet.rows.iter().find(|row| row.name == "stop");
        assert!(
            matches!(
                stopped.map(|row| &row.line2),
                Some(Line2::NotRunning {
                    stopped_secs: None,
                    ..
                })
            ),
            "a launch row is no evidence of a stop"
        );
        let rows = &read.needs["run"].rows;
        let seats: Vec<&str> = rows.iter().map(|row| row.seat.name.as_str()).collect();
        assert_eq!(
            seats,
            ["lead", "colead"],
            "every roster seat of the session"
        );
        let pair: Vec<bool> = rows.iter().map(|row| row.lead_pair).collect();
        assert_eq!(
            pair,
            [true, true],
            "a lead-pair session's worker.0 is of the pair"
        );
        assert!(read.ids.values().all(|id| id == ID), "{:?}", read.ids);
        let pair = read.pairs["run"].as_deref().map(crate::app::names);
        assert_eq!(pair, Ok(vec!["lead".to_owned(), "colead".to_owned()]));
    }

    /// R-B5/R-B7: a writer may write while the incarnation and lead pair its
    /// entry proved stand, re-read each time: a replaced session, a changed
    /// pair or a meta that is gone is not; the answer names its entry.
    #[test]
    fn a_writer_may_write_only_while_its_entrys_incarnation_and_pair_stand() {
        let root = Root::new("owned");
        let mut reader = Reader::new(root.0.clone(), Some("api".to_owned()), None);
        assert!(reader.owned().is_none(), "no writer, no proof");
        let dir = root.0.join("sessions").join("api");
        let console = Console::bound("api".to_owned(), dir, ID.to_owned());
        let seats = console.seats().and_then(term::pair_of).expect("the pair");
        let binding = Binding {
            entry: 7,
            console,
            seats,
        };
        reader.take(Request::Writing(Some(Box::new(binding))));
        let read = |reader: &Reader| match reader.owned() {
            Some(Answer::Owned {
                entry: 7, reading, ..
            }) => reading,
            _ => panic!("an ownership answer for entry 7"),
        };
        assert_eq!(read(&reader), Reading::Owner);
        for (id, peer) in [
            (ID.replace("1234", "bbbb"), "colead"),
            (ID.to_owned(), "peer"),
        ] {
            meta(&root, &id, peer);
            assert!(matches!(read(&reader), Reading::NotOwner(_)));
        }
        std::fs::remove_file(root.0.join("sessions").join("api").join("meta")).expect("gone");
        assert!(matches!(read(&reader), Reading::NotOwner(_)));
        meta(&root, ID, "colead");
        assert_eq!(read(&reader), Reading::Owner);
        reader.take(Request::Writing(None));
        assert!(reader.owned().is_none(), "a stopped writer, no proof");
    }

    /// The leg runs off the reader: the first read asks once and pends, the
    /// landing paints the window, later reads and a reopen reuse it.
    #[test]
    fn the_settings_read_asks_agy_once_across_refreshes() {
        use std::sync::atomic::Ordering;
        let (_root, mut reader, _) =
            quotacache_setup("settings-agy", "[profiles]\na = agy\n", false);
        let (gate, leg) = quotacache_gated();
        reader.agy = crate::quota::AgyCache::new(leg);
        let entered = gate.entered;
        std::thread::scope(|scope| {
            scope.spawn(move || {
                if let Ok(release) = entered.recv_timeout(QUOTACACHE_GUARD) {
                    let _ = release.send(());
                }
            });
            reader.take(Request::Settings {
                open: true,
                generation: 1,
            });
            let first = quotacache_read(&mut reader);
            assert!(
                quotacache_only(&first)
                    .iter()
                    .any(|only| only.contains(QUOTACACHE_PENDING)),
                "pending first: {first:?}"
            );
            let landed = quotacache_spin(&mut reader, |quota| {
                quota
                    .iter()
                    .map(|scope| scope.windows.len())
                    .collect::<Vec<_>>()
                    == [1]
            });
            let windows: Vec<usize> = landed.iter().map(|scope| scope.windows.len()).collect();
            assert_eq!(windows, [1], "the landing paints the window");
            assert_eq!(gate.calls.load(Ordering::SeqCst), 1);
            reader.take(Request::Settings {
                open: false,
                generation: 1,
            });
            reader.take(Request::Settings {
                open: true,
                generation: 2,
            });
            let reopened = quotacache_read(&mut reader);
            assert!(
                reopened.iter().any(|scope| !scope.windows.is_empty()),
                "retained rows"
            );
            assert_eq!(gate.calls.load(Ordering::SeqCst), 1, "no new flight");
        });
    }

    /// The instructions tab is for the session selected when the overlay
    /// opened (home when nothing is), read once and never retargeted by a
    /// later focus; an empty selection is a named gap.
    #[test]
    fn the_instructions_tab_stays_on_the_session_selected_at_open() {
        use crate::app::settings::InstructionsView as View;
        let root = Root::new("settings-capture");
        let _ = session(&root, "web", "work_dir=/w\n");
        let mut reader = Reader::new(root.0.clone(), Some("api".to_owned()), None);
        let read = |reader: &mut Reader, selected: Option<&str>, refocus: Option<&str>| {
            reader.take(Request::Focus(selected.map(str::to_owned)));
            reader.take(Request::Settings {
                open: true,
                generation: 1,
            });
            reader.take(Request::Focus(refocus.map(str::to_owned)));
            let Answer::Settings { instructions, .. } = reader.settings() else {
                panic!("a settings answer");
            };
            reader.take(Request::Settings {
                open: false,
                generation: 1,
            });
            instructions
        };
        let first = read(&mut reader, Some("web"), Some("api"));
        assert!(matches!(first, Some(View::Ready(p)) if p.session == "web"));
        let home = read(&mut reader, None, None);
        assert!(matches!(home, Some(View::Ready(p)) if p.session == "api"));
        reader.home = None;
        let none = read(&mut reader, None, None);
        assert!(matches!(none, Some(View::Gap(why)) if why.contains("no session selected")));
    }

    /// The first settings read of an open carries the profile the saved
    /// orchestrator session recorded, from the session NAMED orchestrator and
    /// no other; a repeat read of the same open does not read it again.
    #[test]
    fn the_first_settings_read_of_an_open_carries_the_orchestrator_sessions_profile() {
        use crate::app::settings::OrchestratorView;
        let root = Root::new("settings-orchestrator");
        let (home, global) = (root.0.join("home"), root.0.join("config"));
        std::fs::create_dir_all(&home).expect("scratch home");
        std::fs::write(
            &global,
            "[profiles]\na = /bin/echo a\n[roster]\norchestrator = a\n",
        )
        .expect("identity config");
        let _ = session(&root, "orchestrator", "profile.main=recorded_orch\n");
        let _ = session(&root, "other", "profile.main=other_profile\n");
        let mut reader = Reader::new(root.0.clone(), None, None);
        reader.settings_paths(super::SettingsPaths {
            home: Some(home),
            global,
            local: None,
        });
        reader.take(Request::Settings {
            open: true,
            generation: 3,
        });
        let profile = |answers: &[Answer]| {
            answers.iter().find_map(|answer| match answer {
                Answer::OrchestratorProfile {
                    generation,
                    view: OrchestratorView::Ready(ready),
                } => Some((*generation, ready.recorded.clone())),
                _ => None,
            })
        };
        let first = reader.settings_answers();
        assert_eq!(
            profile(&first),
            Some((3, Some("recorded_orch".to_owned()))),
            "the first read of the open names the orchestrator session's profile"
        );
        let repeat = reader.settings_answers();
        assert!(
            !repeat
                .iter()
                .any(|answer| matches!(answer, Answer::OrchestratorProfile { .. })),
            "the same open does not read the profile again, in any view"
        );
    }

    /// I11: a settings read completed at t cannot reread at t or
    /// t+REFRESH/2; the reader waits until exactly t+REFRESH, then the
    /// settings read is due again. An open overlay reads immediately; a
    /// close stops the settings job.
    #[test]
    fn a_completed_settings_read_waits_a_full_refresh() {
        let root = Root::new("settings-due");
        let mut reader = Reader::new(root.0.clone(), None, None);
        let t = Instant::now();
        reader.fleet_at = Some(t);
        reader.take(Request::Settings {
            open: true,
            generation: 7,
        });
        assert!(
            matches!(reader.next(t), Job::Settings),
            "a first settings read never waits"
        );
        reader.settings = Some((7, Some(t)));
        assert!(
            matches!(reader.next(t), Job::Wait(until) if until == t + REFRESH),
            "a fresh completion waits the full refresh"
        );
        let half = t + REFRESH / 2;
        assert!(
            matches!(reader.next(half), Job::Wait(until) if until == t + REFRESH),
            "half a refresh later the deadline has not moved"
        );
        assert!(
            matches!(reader.next(t + REFRESH), Job::Settings),
            "at the deadline the settings read is due"
        );
        reader.take(Request::Settings {
            open: false,
            generation: 7,
        });
        assert!(
            matches!(reader.next(t + REFRESH), Job::Fleet),
            "a close stops the settings job"
        );
    }

    /// I12: the wait shortens to the settings deadline when a completed
    /// settings read predates the fleet read; at that deadline the
    /// settings read is due, and after a close the fleet deadline
    /// remains.
    #[test]
    fn the_wait_shortens_to_an_earlier_settings_deadline() {
        let root = Root::new("settings-wait");
        let mut reader = Reader::new(root.0.clone(), None, None);
        let t = Instant::now();
        let last = t
            .checked_sub(REFRESH / 2)
            .expect("a representable time before now");
        reader.fleet_at = Some(t);
        reader.settings = Some((7, Some(last)));
        assert!(
            matches!(reader.next(t), Job::Wait(until) if until == last + REFRESH),
            "the wait ends at the earlier settings deadline, not the fleet one"
        );
        assert!(
            matches!(reader.next(last + REFRESH), Job::Settings),
            "at the settings deadline the read is due"
        );
        reader.take(Request::Settings {
            open: false,
            generation: 7,
        });
        assert!(
            matches!(reader.next(t), Job::Wait(until) if until == t + REFRESH),
            "after a close the fleet deadline remains"
        );
    }

    /// R-B4 ext: a fleet read of a state root ae reads whole is complete;
    /// one whose sessions ae could not list is not.
    #[test]
    fn a_state_root_read_whole_is_a_complete_fleet_read() {
        use std::os::unix::fs::PermissionsExt;
        let root = Root::new("scanned");
        let mut reader = Reader::new(root.0.clone(), None, None);
        let mut scanned = || {
            reader.fleet().into_iter().find_map(|answer| match answer {
                Answer::Fleet(read) => Some(read.scanned),
                _ => None,
            })
        };
        assert_eq!(scanned(), Some(true));
        let sessions = root.0.join("sessions");
        let mode = |bits| std::fs::set_permissions(&sessions, PermissionsExt::from_mode(bits));
        mode(0o000).expect("unreadable");
        let unread = scanned();
        mode(0o755).expect("readable again");
        assert_eq!(unread, Some(false), "an unlisted sessions root");
    }

    /// The reader under test, with every parse its fleet and view reads caused.
    struct Metered {
        reader: Reader,
        costs: u64,
    }

    impl fleet_spec::ReaderFiles for Metered {
        fn fleet(&mut self) -> super::FleetRead {
            let fleet = |answer| match answer {
                Answer::Fleet(read) => Some(read),
                _ => None,
            };
            let reader = &mut self.reader;
            metered(&mut self.costs, || reader.fleet())
                .into_iter()
                .find_map(fleet)
                .expect("a fleet read")
        }
        fn view(&mut self, name: &str) -> Option<super::ViewRead> {
            let reader = &mut self.reader;
            match metered(&mut self.costs, || reader.view(name))? {
                Answer::View(read) => Some(read),
                _ => panic!("a view read"),
            }
        }
        fn costs(&self) -> u64 {
            self.costs
        }
        fn cached_dirs(&self) -> BTreeSet<PathBuf> {
            self.reader.journals.cached_dirs()
        }
    }

    fn reader(root: &Path) -> Metered {
        Metered {
            reader: Reader::new(root.to_path_buf(), None, None),
            costs: 0,
        }
    }

    #[test]
    fn a_kept_fleet_read_and_view_equal_full_reads_across_every_change() {
        fleet_spec::reader_changes(reader);
    }

    #[test]
    fn an_idle_fleet_and_view_parse_nothing_and_a_changed_journal_once() {
        fleet_spec::reader_costs(reader);
    }

    #[test]
    fn a_kept_fleet_read_observes_each_recorded_server_now() {
        fleet_spec::reader_servers(reader);
    }

    fn ask(generation: u64, dir: &Path) -> Box<super::PeekAsk> {
        Box::new(super::PeekAsk {
            generation,
            session: "api".to_owned(),
            uuid: ID.to_owned(),
            dir: dir.to_path_buf(),
            seat: crate::console::needs::SeatRef {
                slot: "worker.0".to_owned(),
                name: "colead".to_owned(),
            },
            server: crate::inventory::ServerId::Ambient,
        })
    }

    /// A new open replaces the old ask and is due at once, a close forgets it.
    #[test]
    fn a_peek_ask_replaces_the_last_and_starts_due() {
        let mut reader = Reader::new(PathBuf::from("/nonexistent"), None, None);
        let dir = Path::new("/nonexistent/api");
        reader.take(Request::Peek(Some(ask(1, dir))));
        reader.peek.as_mut().expect("ask").1 = Some(Instant::now());
        reader.take(Request::Peek(Some(ask(2, dir))));
        let (held, last) = reader.peek.as_ref().expect("ask");
        assert_eq!((held.generation, *last), (2, None));
        reader.take(Request::Peek(None));
        assert!(reader.peek.is_none());
    }

    /// A pane the proof cannot read comes back as the refusal, by seat and
    /// reason, under the asker's generation, and its completion — not its
    /// start — is what the cadence counts from.
    #[test]
    fn a_peek_the_proof_cannot_read_answers_a_named_refusal_and_stamps_its_completion() {
        let mut reader = Reader::new(PathBuf::from("/nonexistent"), None, None);
        let dir = Path::new("/nonexistent/api");
        let asked = ask(7, dir);
        reader.take(Request::Peek(Some(asked.clone())));
        let Answer::Peek {
            generation,
            at,
            body,
        } = reader.peek(&asked)
        else {
            panic!("a peek answers a peek");
        };
        assert_eq!(generation, 7);
        let crate::app::peek::Body::Gap(why) = body else {
            panic!("a refusal is a gap");
        };
        // Which proof step refuses depends on the ambient tmux server.
        assert!(why.starts_with("refused: peek colead: "), "{why}");
        assert_eq!(reader.peek.as_ref().expect("ask").1, Some(at));
        let early = reader.next(at + Duration::from_secs(1));
        assert!(!matches!(early, Job::Peek(_)), "not due a second later");
    }

    /// quotacache frozen acceptance: cached quota first, the leg off the
    /// reader. Oracle: human ae-20261013T112254Z-09bc7e09, plan 9d0a6855,
    /// rev2 words. Base API only: every RED is an assertion or an expired
    /// hang guard on the unchanged tree, never a missing symbol.
    const QUOTACACHE_GUARD: Duration = Duration::from_secs(10);
    const QUOTACACHE_REPORT: &str = r#"{"status":"SUCCESS","num_turns":0,"command":{"name":"usage",
      "data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-5h",
      "window":"5h","remaining_fraction":0.75,"reset_time":"2099-01-01T00:00:00Z"}]}]}}}"#;
    const QUOTACACHE_PENDING: &str = "asking agy /quota";

    /// A quota fixture root plus its reader: `home/` with an optional claude
    /// cache, `config` global, and the reader pointed at both.
    /// A claude account directory whose usage cache reads `percent` on its
    /// weekly window, fetched now; the canonical directory.
    fn account(dir: &Path, percent: u32) -> PathBuf {
        std::fs::create_dir_all(dir).expect("account dir");
        let fetched = Timestamp::now().epoch().saturating_mul(1000);
        let cache = format!(
            "{{\"cachedUsageUtilization\":{{\"fetchedAtMs\":{fetched},\"utilization\":{{\"limits\":[{{\"kind\":\"weekly_all\",\"percent\":{percent},\"resets_at\":\"2099-01-01T00:00:00Z\"}}]}}}}}}"
        );
        std::fs::write(dir.join(".claude.json"), cache).expect("usage cache");
        std::fs::canonicalize(dir).expect("canonical account")
    }

    /// A state root whose `api` session runs two claude seats on accounts
    /// reading `lead` and `colead` percent (`None`: no cache for that account),
    /// under a global config declaring both and `workspace` as extra lines.
    fn pressure_setup(
        tag: &str,
        (lead, colead): (Option<u32>, Option<u32>),
        workspace: &str,
    ) -> (Root, Reader, [PathBuf; 2]) {
        let root = Root::new(tag);
        let homes = [("lead", lead), ("colead", colead)].map(|(seat, percent)| {
            let dir = root.0.join("accounts").join(seat);
            if let Some(percent) = percent {
                return account(&dir, percent);
            }
            std::fs::create_dir_all(&dir).expect("account dir");
            std::fs::canonicalize(&dir).expect("canonical account")
        });
        let config = format!(
            "[clients]\nla = claude config_home={}\nlb = claude config_home={}\n[profiles]\na = la\nb = lb\n{workspace}",
            homes[0].display(),
            homes[1].display()
        );
        std::fs::write(root.0.join("config"), config).expect("global config");
        let tail = format!(
            "agent_bin.main=claude\nagent_bin.worker.0=claude\nconfig_home.main={}\nconfig_home.worker.0={}\nprofile.main=a\nprofile.worker.0=b\n",
            homes[0].display(),
            homes[1].display()
        );
        let dir = session(&root, "api", &tail);
        let mut reader = Reader::new(root.0.clone(), None, None);
        reader.dirs.insert("api".to_owned(), dir);
        (root, reader, homes)
    }

    fn seats(read: &[(String, Option<f64>)]) -> Vec<(&str, Option<f64>)> {
        read.iter()
            .map(|(name, used)| (name.as_str(), *used))
            .collect()
    }

    /// The pressure of each lead-pair seat is its own account's judged
    /// percentage by seat name, in roster order.
    #[test]
    fn each_lead_pair_seat_reads_its_own_accounts_pressure() {
        let (_root, mut reader, _homes) = pressure_setup("pressure-own", (Some(86), Some(40)), "");
        let read = reader.pressure_at("api", Instant::now());
        assert_eq!(seats(&read), [("lead", Some(86.0)), ("colead", Some(40.0))]);
    }

    #[test]
    fn a_seat_whose_account_ae_cannot_read_is_unknown_not_zero() {
        let (_root, mut reader, _homes) = pressure_setup("pressure-gap", (Some(86), None), "");
        let read = reader.pressure_at("api", Instant::now());
        assert_eq!(seats(&read), [("lead", Some(86.0)), ("colead", None)]);
    }

    #[test]
    fn quota_off_reads_every_seat_unknown() {
        let (_root, mut reader, _homes) = pressure_setup(
            "pressure-off",
            (Some(90), Some(10)),
            "[workspace]\nquota = off\n",
        );
        let read = reader.pressure_at("api", Instant::now());
        assert_eq!(seats(&read), [("lead", None), ("colead", None)]);
    }

    /// The selection's and home's view reads carry their lead pair's pressure
    /// beside the view, bound to the incarnation read; a neighbour's carries
    /// none.
    #[test]
    fn the_selection_and_home_read_their_pressure_beside_the_view() {
        let (_root, mut reader, _homes) = pressure_setup("pressure-view", (Some(86), Some(40)), "");
        let pressure = |answers: Vec<Answer>| {
            assert!(
                matches!(answers.first(), Some(Answer::View(_))),
                "the view comes first"
            );
            answers.into_iter().find_map(|answer| match answer {
                Answer::Pressure { name, id, pressure } => Some((name, id, pressure)),
                _ => None,
            })
        };
        assert!(
            pressure(reader.view_answers("api")).is_none(),
            "a neighbour"
        );
        reader.selected = Some("api".to_owned());
        let (name, id, read) = pressure(reader.view_answers("api")).expect("the selection");
        assert_eq!((name.as_str(), id.as_str()), ("api", ID));
        assert_eq!(seats(&read), [("lead", Some(86.0)), ("colead", Some(40.0))]);
        reader.selected = None;
        reader.home = Some("api".to_owned());
        assert!(pressure(reader.view_answers("api")).is_some(), "home");
    }

    /// A read that found nothing to judge by is no answer to keep: the next
    /// read, inside the minute, looks again.
    #[test]
    fn an_unreadable_meta_is_not_kept_as_an_answer() {
        let (root, mut reader, _homes) = pressure_setup("pressure-meta", (Some(86), Some(40)), "");
        let meta = root.0.join("sessions/api/meta");
        let away = meta.with_extension("away");
        std::fs::rename(&meta, &away).expect("meta gone");
        let start = Instant::now();
        assert!(reader.pressure_at("api", start).is_empty());
        std::fs::rename(&away, &meta).expect("meta back");
        let again = reader.pressure_at("api", start + Duration::from_secs(1));
        assert_eq!(
            seats(&again),
            [("lead", Some(86.0)), ("colead", Some(40.0))]
        );
    }

    #[test]
    fn a_session_the_reader_does_not_know_has_no_pressure() {
        let (_root, mut reader, _homes) = pressure_setup("pressure-none", (Some(90), Some(10)), "");
        assert!(reader.pressure_at("ghost", Instant::now()).is_empty());
    }

    /// The quota files are read at most once a minute per session: a read
    /// inside the minute is the kept answer, one past it reads again.
    #[test]
    fn the_pressure_stands_for_a_minute_then_is_read_again() {
        let (_root, mut reader, homes) = pressure_setup("pressure-ttl", (Some(86), Some(40)), "");
        let start = Instant::now();
        let first = reader.pressure_at("api", start);
        assert_eq!(seats(&first)[1], ("colead", Some(40.0)));
        account(&homes[1], 10);
        let within = reader.pressure_at("api", start + Duration::from_secs(59));
        assert_eq!(within, first, "the kept answer inside the minute");
        let past = reader.pressure_at("api", start + Duration::from_mins(1));
        assert_eq!(
            seats(&past)[1],
            ("colead", Some(10.0)),
            "read again at the minute"
        );
    }

    /// Record session `name` as `id`, each seat on the other's account; its directory.
    fn crossed(root: &Root, name: &str, id: &str, of: &[PathBuf; 2]) -> std::io::Result<PathBuf> {
        let dir = root.0.join("sessions").join(name);
        std::fs::create_dir_all(&dir)?;
        let (lead, colead) = (of[1].display(), of[0].display());
        let meta = format!(
            "schema=2\nsession_id={id}\nlayout=lead-pair\nseat.main=lead\nseat.worker.0=colead\nagent_bin.main=claude\nagent_bin.worker.0=claude\nconfig_home.main={lead}\nconfig_home.worker.0={colead}\n"
        );
        std::fs::write(dir.join("meta"), meta).map(|()| dir)
    }

    /// A session replaced under its name inside the minute is weighed by its own accounts.
    #[test]
    fn a_replaced_sessions_plain_line_weighs_its_own_quota() {
        let next = ID.replace("1234", "bbbb");
        let read = [false, true].map(|gone| {
            let (root, mut reader, homes) = pressure_setup("pressure-b", (Some(86), Some(40)), "");
            (reader.selected, reader.home_drawn) = (Some("api".to_owned()), true);
            let mut app = crate::app::App::new(Some("api".to_owned()), None, None, None);
            let mut refresh = |reader: &mut Reader| {
                let answers = reader.fleet().into_iter().chain(reader.view_answers("api"));
                answers.for_each(|answer| app.answer(answer));
                let (id, kept) = app.pressures.get("api").cloned().unwrap_or_default();
                let used: Vec<f64> = kept.iter().filter_map(|seat| seat.1).collect();
                let (seat, body, _) = app.routed("api", b"hi", String::new(), "hi".to_owned());
                format!("{id} {used:?} {seat}: {body}")
            };
            let old = format!("{ID} [86.0, 40.0] colead: (routed to you: lead quota 86%)\nhi");
            assert_eq!(refresh(&mut reader), old, "setup: the old session");
            std::fs::remove_dir_all(root.0.join("sessions/api")).expect("the old session ends");
            let _ = gone.then(|| reader.fleet());
            assert_eq!(reader.dirs.contains_key("api"), !gone, "setup: seen gone");
            let dir = crossed(&root, "api", &next, &homes).expect("its replacement");
            let own = crate::autoreseat::leg::pair_pressure(&root.0, &dir, Timestamp::now());
            assert_eq!(seats(&own)[0], ("lead", Some(40.0)), "setup: its quota");
            refresh(&mut reader)
        });
        let own = format!("{next} [40.0, 86.0] lead: hi");
        assert_eq!(read, [own.as_str(); 2], "never seen gone, seen gone");
    }

    /// A session that stays keeps its minute while a neighbour is replaced.
    #[test]
    fn a_replaced_neighbour_leaves_a_sessions_minute_alone() {
        let (root, mut reader, homes) = pressure_setup("pressure-web", (Some(86), Some(40)), "");
        crossed(&root, "web", &ID.replace("1234", "cccc"), &homes).expect("a neighbour");
        reader.fleet();
        reader.view_answers("web");
        let start = Instant::now();
        let first = reader.pressure_at("web", start);
        assert_eq!(seats(&first)[0], ("lead", Some(40.0)), "setup: web");
        account(&homes[1], 10);
        crossed(&root, "api", &ID.replace("1234", "bbbb"), &homes).expect("replaced");
        reader.fleet();
        let within = reader.pressure_at("web", start + Duration::from_secs(59));
        assert_eq!(within, first, "the same session inside the minute");
        let past = reader.pressure_at("web", start + Duration::from_mins(1));
        assert_eq!(seats(&past)[0], ("lead", Some(10.0)), "at the minute");
    }

    /// The lead's pane as the last slow scan left it, the records that land after it,
    /// how many seats then wait, the line typed next, and what it shows and queues.
    type Step<'a> = (&'a str, &'a [&'a str], usize, &'a str, &'a str);
    const BUSY: &str = "set-option -p -t =api: @ae_observed busy";
    const IDLE: &str = "set-option -p -t =api: @ae_observed idle";
    const GONE: &str = "kill-pane -t =api:";
    const LEAD_WAITS: &str = r#""actor":"lead","action":"state","ref":"waiting-user","actor_slot":"main","actor_session":"api","summary":"pick one""#;
    const LEAD_ASKED: &str = r#""actor":"console:local","action":"ask","target":"lead","ref":"ae-20260930T060000Z-0000000a","target_slot":"main","target_session":"api","target_server":"/t","target_pane":"%1","target_session_uuid":"0199c0de-1234-4890-abcd-ef0123456789","summary":"q""#;
    const LEAD_REPLIED: &str = r#""actor":"lead","action":"reply","target":"console:local","ref":"ae-20260930T060000Z-0000000a","actor_slot":"main","actor_session":"api","caller_server":"/t","caller_pane":"%1","caller_session_uuid":"0199c0de-1234-4890-abcd-ef0123456789","summary":"a""#;
    const LEAD_LIMIT: &str = r#""actor":"_watchdog","action":"limit","target":"lead","summary":"vendor usage limit reached""#;
    const COLEAD_WAITS: &str = r#""actor":"colead","action":"state","ref":"waiting-user","actor_slot":"worker.0","actor_session":"api","summary":"pick one""#;
    const COLEAD_ASKED: &str = r#""actor":"console:local","action":"ask","target":"colead","ref":"ae-20260930T060000Z-0000000b","target_slot":"worker.0","target_session":"api","target_server":"/t","target_pane":"%2","target_session_uuid":"0199c0de-1234-4890-abcd-ef0123456789","summary":"q""#;
    const COLEAD_RETIRED: &str = r#""actor":"ae","action":"retire","target_slot":"worker.0""#;
    const TO_LEAD: &str = "lead (auto) | lead: hi";
    const TO_COLEAD: &str = "colead (auto) | colead";
    const COLEAD_KEEPS: &str = "colead (auto) | colead: hi";
    const SPILLED_BUSY: &str = "colead (auto) | colead: (routed to you: lead busy)\nhi";
    const SPILLED_LIMIT: &str = "colead (auto) | colead: (routed to you: lead out of quota)\nhi";
    const SPILLED_QUOTA: &str = "colead (auto) | colead: (routed to you: lead quota 86%)\nhi";
    const SPILLED_GONE: &str = "colead (auto) | colead: (routed to you: lead not running)\nhi";

    /// What live session `api` shows and queues per step. Every line stays queued to the end.
    fn addressed(tag: &str, quota: (Option<u32>, Option<u32>), steps: &[Step]) -> Vec<String> {
        let rig = crate::transport::quietwd_spec::Rig::new(tag);
        // Separate words: a pane that shows a shell reads as a seat that is gone.
        rig.must(&["new-session", "-d", "-s", "api", "sleep", "600"]);
        rig.must(&["split-window", "-d", "-t", "=api:", "sleep", "600"]);
        rig.must(&["set-environment", "-t", "=api", "AE_SESSION", "api"]);
        rig.must(&["set-option", "-p", "-t", "=api:", "@ae_slot", "main"]);
        rig.must(&["set-option", "-p", "-t", "=api:.+", "@ae_slot", "worker.0"]);
        rig.must(&["set-option", "-p", "-t", "=api:.+", "@ae_observed", "idle"]);
        let (root, mut reader, homes) = pressure_setup(tag, quota, "");
        (reader.selected, reader.home_drawn) = (Some("api".to_owned()), true);
        let [lead, colead] = homes.map(|home| home.display().to_string());
        let tail = format!(
            "agent_bin.main=claude\nagent_bin.worker.0=claude\nconfig_home.main={lead}\nconfig_home.worker.0={colead}\ntmux_server_kind=socket\ntmux_server={}\n",
            crate::tmux::server_args(&rig.server)[1]
        );
        let events = session(&root, "api", &tail).join(crate::store::EVENTS);
        let mut app = crate::app::App::new(Some("api".to_owned()), None, None, None);
        let first = Timestamp::now().epoch() - 100;
        let (mut journal, mut shown) = (Vec::<&str>::new(), Vec::new());
        for (pane, records, waiting, line, _) in steps {
            rig.must(&pane.split(' ').collect::<Vec<_>>());
            journal.extend(*records);
            let dated = journal.iter().zip(first..).map(|(record, at)| {
                format!("{{\"ts\":\"{}\",{record}}}\n", Timestamp::from_epoch(at))
            });
            let wrote = std::fs::write(&events, dated.collect::<Vec<_>>().concat());
            assert!(wrote.is_ok(), "setup: {wrote:?}");
            let answers = reader.fleet().into_iter().chain(reader.view_answers("api"));
            answers.for_each(|answer| app.answer(answer));
            app.write(true);
            assert!(app.composing(), "setup: {:?}", app.held);
            app.compose(Key::Text(line.as_bytes().to_vec()), Instant::now());
            let mut frame = Buffer::empty(Rect::new(0, 0, 160, 45));
            app.frame(&mut frame);
            let drawn: String = frame.content.iter().map(Cell::symbol).collect();
            let cards = drawn.matches("DECISION · waiting-user").count();
            assert_eq!(cards, *waiting, "setup: {drawn}");
            let address = drawn.split("to api · ").nth(1).unwrap_or_default();
            shown.push(address.split(' ').take(2).collect::<Vec<_>>().join(" "));
            app.compose(Key::Enter, Instant::now());
        }
        assert_eq!(app.queued.len(), steps.len(), "setup: not queued");
        let sent = shown.iter().zip(&app.queued);
        sent.map(|(shown, ask)| format!("{shown} | {}: {}", ask.seat, ask.body))
            .collect()
    }

    /// Steps 1 and 4 pin that the one seat waiting for the human gets the line,
    /// whatever the last slow scan says. The other steps keep their rule.
    /// Step 8 does so over an open ask, step 6 for the last answer and newest waiting line.
    #[test]
    fn the_seat_that_waits_for_the_human_gets_the_plain_line() {
        let steps: [Step; 9] = [
            (BUSY, &[], 0, "hi", SPILLED_BUSY),
            (BUSY, &[LEAD_WAITS], 1, "hi", TO_LEAD),
            (BUSY, &[], 1, "@colead hi", "colead (named) | colead: hi"),
            (BUSY, &[COLEAD_WAITS], 2, "hi", SPILLED_BUSY),
            (IDLE, &[LEAD_ASKED, LEAD_REPLIED], 1, "hi", TO_COLEAD),
            (IDLE, &[COLEAD_RETIRED], 0, "hi", TO_LEAD),
            (BUSY, &[], 0, "hi", TO_LEAD),
            (BUSY, &[LEAD_WAITS, LEAD_LIMIT], 1, "hi", SPILLED_LIMIT),
            (BUSY, &[LEAD_WAITS, COLEAD_ASKED], 1, "hi", TO_LEAD),
        ];
        let mut seen = addressed("nr-w", (None, None), &steps);
        // Whether a waiting colead gets a header line stays open.
        seen[4].truncate(TO_COLEAD.len());
        assert_eq!(seen, steps.map(|step| step.4));
    }

    /// The lead has just answered and still looks busy: the next line stays with it. No other
    /// line waits here. RED on `a620a86d2`: the colead gets it.
    #[test]
    fn a_line_after_the_answer_of_a_busy_lead_goes_to_the_lead() {
        let step: Step = (BUSY, &[LEAD_ASKED, LEAD_REPLIED], 0, "hi", TO_LEAD);
        assert_eq!(addressed("nr-a", (None, None), &[step]), [TO_LEAD]);
    }

    /// Step 1 pins that a waiting lead comes before its quota; a gone one does not.
    #[test]
    fn a_waiting_lead_comes_before_its_quota_unless_it_is_gone() {
        let steps: [Step; 3] = [
            (IDLE, &[], 0, "hi", SPILLED_QUOTA),
            (IDLE, &[LEAD_WAITS], 1, "hi", TO_LEAD),
            (GONE, &[], 1, "hi", SPILLED_GONE),
        ];
        let seen = addressed("nr-q", (Some(86), Some(40)), &steps);
        assert_eq!(seen, steps.map(|step| step.4));
    }

    const COLEAD_REPLY: &str = r#""actor":"colead","action":"reply","target":"console:local","ref":"ae-20260930T060000Z-0000000b","actor_slot":"worker.0","actor_session":"api","caller_server":"/t","caller_pane":"%2","caller_session_uuid":"0199c0de-1234-4890-abcd-ef0123456789","summary":"a""#;
    const COLEAD_LIMIT: &str = r#""actor":"_watchdog","action":"limit","target":"colead","summary":"vendor usage limit reached""#;
    const WAIT_MOVES: [&str; 3] = [LEAD_ASKED, LEAD_REPLIED, COLEAD_WAITS];
    const NAMED: &str = "colead (auto) | lead: hi";
    const HELD: &str = "lead (auto) | draft i, lead not running";

    /// Each step lands at the `|`, after the frame with the first keys. The seat of that frame
    /// keeps the line (0, 1). If it is gone, draft and cursor stay (3) for the next Enter (4).
    const LATE: [Step; 7] = [
        (IDLE, &[COLEAD_REPLY, LEAD_WAITS], 1, "hi|\r", COLEAD_KEEPS),
        (BUSY, &WAIT_MOVES, 1, "h|i\r", TO_LEAD),
        (IDLE, &[COLEAD_RETIRED], 0, "|@lead hi\r", NAMED),
        (GONE, &[], 0, "i\x1b[D|\r", HELD),
        (IDLE, &[], 0, "h|\r", SPILLED_GONE),
        (IDLE, &[COLEAD_LIMIT], 0, "hi|", "colead (auto) | draft hi"),
        (IDLE, &[], 0, "|\r", TO_LEAD),
    ];

    /// What [`LATE`] shows and queues, turn by turn as the loop does. At home in `orchestrator`
    /// the app writes in its panel. `redrawn`: panel open, change drawn before the last keys.
    fn pressed_late(name: &str, redrawn: bool) -> [String; 7] {
        let rig = crate::transport::quietwd_spec::Rig::new("nr-c");
        let run = |line: &str| rig.must(&line.replace("api", name).split(' ').collect::<Vec<_>>());
        run("new-session -d -s api sleep 600");
        run("split-window -d -t =api: sleep 600");
        run("set-environment -t =api AE_SESSION api");
        run("set-option -t =api: @ae_session_uuid 0199c0de-1234-4890-abcd-ef0123456789");
        run("set-option -p -t =api: @ae_slot main");
        run("set-option -p -t =api:.+ @ae_slot worker.0");
        let root = Root::new("nr-c");
        let home = root.0.display();
        let role = format!("meta_agent=true\nlocal_config={home}/orchestrator.config\n");
        let tail = format!(
            "agent_bin.main=claude\nagent_bin.worker.0=claude\ntmux_server_kind=socket\ntmux_server={}\n{}",
            crate::tmux::server_args(&rig.server)[1],
            if name == "api" { "" } else { &role }
        );
        let events = session(&root, name, &tail).join(crate::store::EVENTS);
        let mut reader = Reader::new(root.0.clone(), None, None);
        let first = Timestamp::now().epoch() - 100;
        let mut journal = Vec::<String>::new();
        let mut land = |pane: &str, records: &[&str]| -> Vec<Wake> {
            run(pane);
            journal.extend(records.iter().map(|record| record.replace("api", name)));
            let dated = journal.iter().zip(first..).map(|(record, at)| {
                format!("{{\"ts\":\"{}\",{record}}}\n", Timestamp::from_epoch(at))
            });
            let wrote = std::fs::write(&events, dated.collect::<Vec<_>>().concat());
            assert!(wrote.is_ok(), "setup: {wrote:?}");
            let answers = reader.fleet().into_iter().chain(reader.view_answers(name));
            answers.map(|one| Wake::Answer(Box::new(one))).collect()
        };
        let mut keys = crate::console::input::Keys::app();
        let (told, wakes) = std::sync::mpsc::channel();
        let mut turn = |app: &mut crate::app::App, landed: Vec<Wake>, read, typed: &str| {
            let mut landed = landed.into_iter().chain([Wake::Keys(read, typed.into())]);
            assert!(landed.all(|wake| told.send(wake).is_ok()), "setup: wakes");
            let stays = crate::app::drain(app, &mut keys, &wakes, &mut None);
            assert!(stays.is_some(), "setup: the app quit");
            let mut frame = Buffer::empty(Rect::new(0, 0, 240, 45));
            app.frame(&mut frame);
            app.frame_shown(Instant::now());
            frame.content.iter().map(Cell::symbol).collect::<String>()
        };
        let mut app = crate::app::App::new(Some(name.to_owned()), None, None, None);
        turn(&mut app, land(IDLE, &[COLEAD_ASKED]), Instant::now(), "");
        if redrawn {
            app.open_panel(false);
            app.focus_column(false);
        }
        turn(&mut app, Vec::new(), Instant::now(), "i");
        assert!(app.composing(), "setup: {:?}", app.held);
        let to = format!("to {name} · ");
        LATE.map(|(pane, records, waiting, line, _)| {
            let (typed, pressed) = line.split_once('|').unwrap_or_default();
            let drawn = turn(&mut app, Vec::new(), Instant::now(), typed);
            let address = drawn.split(&to).nth(1).unwrap_or_default();
            let address = address.split(' ').take(2).collect::<Vec<_>>().join(" ");
            let press = Instant::now();
            let mut landed = land(pane, records);
            if redrawn {
                turn(&mut app, std::mem::take(&mut landed), press, "");
            }
            turn(&mut app, landed, press, pressed);
            let after = turn(&mut app, Vec::new(), press, "");
            let cards = after.matches("DECISION · waiting-user").count();
            assert_eq!(cards, waiting, "setup: {after}");
            // Only a reason this step added counts: an older one may stay in the lane.
            let hits = |frame: &str| frame.matches("lead not running").count();
            let why = ["", ", lead not running"][usize::from(hits(&after) > hits(&drawn))];
            let draft = app.writer_input().map(crate::console::input::Input::draft);
            let sent = app.queued.drain(..).map(|ask| ask.seat + ": " + &ask.body);
            let became = sent.reduce(|all, one| all + " + " + &one);
            let kept = format!("draft {}{why}", draft.unwrap_or_default());
            format!("{address} | {}", became.unwrap_or(kept))
        })
    }

    /// What lands between the last frame and the Enter never moves a line in silence.
    #[test]
    fn a_line_goes_to_the_seat_its_frame_showed_or_stays_a_draft() {
        assert_eq!(pressed_late("api", false), LATE.map(|step| step.4));
    }

    /// The same for an Enter read before the frame that shows the change.
    #[test]
    fn an_enter_read_before_the_new_frame_keeps_the_seat_it_saw() {
        assert_eq!(pressed_late("api", true), LATE.map(|step| step.4));
    }

    #[test]
    fn the_orchestrator_panel_keeps_the_seat_its_own_frame_showed() {
        assert_eq!(pressed_late("orchestrator", true), LATE.map(|step| step.4));
    }

    fn quotacache_setup(tag: &str, config: &str, claude: bool) -> (Root, Reader, PathBuf) {
        let root = Root::new(tag);
        let (home, global) = (root.0.join("home"), root.0.join("config"));
        std::fs::create_dir_all(&home).expect("scratch home");
        if claude {
            let fetched = crate::time::Timestamp::now().epoch().saturating_mul(1000);
            let cache = format!(
                "{{\"cachedUsageUtilization\":{{\"fetchedAtMs\":{fetched},\"utilization\":{{\"limits\":[{{\"kind\":\"session\",\"percent\":11,\"resets_at\":\"2099-01-01T00:00:00Z\"}}]}}}}}}"
            );
            std::fs::write(home.join(".claude.json"), cache).expect("claude cache");
        }
        std::fs::write(&global, config).expect("identity config");
        let mut reader = Reader::new(root.0.clone(), None, None);
        reader.settings_paths(super::SettingsPaths {
            home: Some(home),
            global: global.clone(),
            local: None,
        });
        (root, reader, global)
    }

    /// A leg that announces each call and waits for its release; unreleased
    /// calls time out, so failures reap their worker instead of leaking it.
    struct QuotacacheGate {
        entered: std::sync::mpsc::Receiver<std::sync::mpsc::Sender<()>>,
        calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    fn quotacache_gated() -> (
        QuotacacheGate,
        impl Fn(&std::path::Path) -> crate::transport::AgyRun + Send + Sync,
    ) {
        let (entered_tx, entered) = std::sync::mpsc::channel();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = std::sync::Arc::clone(&calls);
        let leg = move |_: &std::path::Path| {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let (release, held) = std::sync::mpsc::channel();
            let _ = entered_tx.send(release);
            let _ = held.recv_timeout(Duration::from_secs(30));
            crate::transport::AgyRun::Done {
                text: QUOTACACHE_REPORT.to_owned(),
            }
        };
        (QuotacacheGate { entered, calls }, leg)
    }

    fn quotacache_fast(
        answer: crate::transport::AgyRun,
    ) -> (
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
        impl Fn(&std::path::Path) -> crate::transport::AgyRun + Send + Sync,
    ) {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = std::sync::Arc::clone(&calls);
        let leg = move |_: &std::path::Path| {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            answer.clone()
        };
        (calls, leg)
    }

    /// The next settings answer on `wake`; the guard is a hang guard only.
    fn quotacache_next_settings(
        wake: &std::sync::mpsc::Receiver<super::Wake>,
    ) -> (u64, Vec<crate::quota::view::Scope>) {
        let end = Instant::now() + QUOTACACHE_GUARD;
        loop {
            let wait = end.saturating_duration_since(Instant::now());
            match wake.recv_timeout(wait) {
                Ok(super::Wake::Answer(boxed)) => {
                    if let Answer::Settings {
                        generation, quota, ..
                    } = *boxed
                    {
                        return (generation, quota);
                    }
                }
                Ok(_) => {}
                Err(err) => panic!("a settings answer within {QUOTACACHE_GUARD:?}: {err}"),
            }
        }
    }

    fn quotacache_only(quota: &[crate::quota::view::Scope]) -> Vec<String> {
        quota
            .iter()
            .filter_map(|scope| scope.only.clone())
            .collect()
    }

    fn quotacache_read(reader: &mut Reader) -> Vec<crate::quota::view::Scope> {
        let Answer::Settings { quota, .. } = reader.settings() else {
            panic!("a settings answer");
        };
        quota
    }

    /// Read until `ready` or the guard lapses; returns the last quota. The
    /// guard is a hang guard only: passing needs the asserted values.
    fn quotacache_spin(
        reader: &mut Reader,
        ready: impl Fn(&[crate::quota::view::Scope]) -> bool,
    ) -> Vec<crate::quota::view::Scope> {
        let mut quota = Vec::new();
        let end = Instant::now() + QUOTACACHE_GUARD;
        while Instant::now() < end {
            quota = quotacache_read(reader);
            if ready(&quota) {
                break;
            }
            std::thread::yield_now();
        }
        quota
    }

    /// Cold open answers locals and pending words while the leg is held.
    /// Base blocks in the leg, so the guard expires.
    #[test]
    fn cold_open_answers_locals_and_pending_while_the_leg_is_held() {
        use std::sync::atomic::Ordering;
        let (_root, mut reader, _) =
            quotacache_setup("quotacache-cold", "[profiles]\na = agy\nc = claude\n", true);
        let (gate, leg) = quotacache_gated();
        reader.agy = crate::quota::AgyCache::new(leg);
        let (wake_tx, wake) = std::sync::mpsc::channel();
        let (ask, reader_done) = super::spawn(reader, wake_tx).expect("reader spawns");
        let mut app = crate::app::App::new(Some("api".to_owned()), None, None, Some(ask));
        app.open_settings();
        let release = gate
            .entered
            .recv_timeout(QUOTACACHE_GUARD)
            .expect("the leg flies");
        let (generation, quota) = quotacache_next_settings(&wake);
        assert_eq!(generation, 1, "the open generation answers");
        assert_eq!(gate.calls.load(Ordering::SeqCst), 1, "one flight");
        let local = quota
            .iter()
            .find(|scope| scope.profiles == "c")
            .expect("the claude scope");
        assert_eq!(local.windows.len(), 1, "its cached window: {local:?}");
        let asking = quotacache_only(&quota);
        assert!(
            asking.iter().any(|only| only.contains(QUOTACACHE_PENDING)),
            "pending words: {asking:?}"
        );
        let leg = quota
            .iter()
            .find(|scope| scope.profiles == "a")
            .expect("the leg scope");
        assert!(leg.windows.is_empty(), "no leg rows yet: {leg:?}");
        let _ = release.send(());
        drop(app);
        reader_done.join().expect("the reader exits");
    }

    /// A reread and the fleet are answered while the settings leg is held:
    /// the shared reader keeps scheduling. Base sits in the leg.
    #[test]
    fn reread_answers_while_the_settings_leg_is_held() {
        use std::sync::atomic::Ordering;
        let (root, mut reader, _) =
            quotacache_setup("quotacache-reread", "[profiles]\na = agy\n", false);
        reader
            .dirs
            .insert("web".to_owned(), session(&root, "web", ""));
        reader.rows = rows(&["web"]);
        reader.ids.insert("web".to_owned(), ID.to_owned());
        reader.fleet_at = Some(Instant::now());
        let (gate, leg) = quotacache_gated();
        reader.agy = crate::quota::AgyCache::new(leg);
        let (wake_tx, wake) = std::sync::mpsc::channel();
        let (ask, reader_done) = super::spawn(reader, wake_tx).expect("reader spawns");
        ask.send(Request::Settings {
            open: true,
            generation: 7,
        })
        .expect("open");
        let release = gate
            .entered
            .recv_timeout(QUOTACACHE_GUARD)
            .expect("the leg flies");
        ask.send(Request::Reread("web".to_owned())).expect("reread");
        let end = Instant::now() + QUOTACACHE_GUARD;
        let (mut viewed, mut fleeted) = (false, false);
        while !(viewed && fleeted) {
            let wait = end.saturating_duration_since(Instant::now());
            match wake.recv_timeout(wait) {
                Ok(super::Wake::Answer(boxed)) if matches!(*boxed, Answer::View(_)) => {
                    viewed = true;
                }
                Ok(super::Wake::Answer(boxed)) if matches!(*boxed, Answer::Fleet(_)) => {
                    fleeted = true;
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        assert!(viewed, "a View answer while held");
        assert!(fleeted, "a Fleet answer while held");
        assert_eq!(gate.calls.load(Ordering::SeqCst), 1, "one flight");
        let _ = release.send(());
        drop(ask);
        reader_done.join().expect("the reader exits");
    }

    /// Escape closes while the first leg flies; reopen answers at once with
    /// no second flight. Base never answers while held. (Landing is pinned
    /// by the amended refresh test below.)
    #[test]
    fn close_reopen_answers_at_once_without_a_second_flight() {
        use std::sync::atomic::Ordering;
        let (_root, mut reader, _) =
            quotacache_setup("quotacache-reopen", "[profiles]\na = agy\n", false);
        let (gate, leg) = quotacache_gated();
        reader.agy = crate::quota::AgyCache::new(leg);
        let (wake_tx, wake) = std::sync::mpsc::channel();
        let (ask, reader_done) = super::spawn(reader, wake_tx).expect("reader spawns");
        let mut app = crate::app::App::new(Some("api".to_owned()), None, None, Some(ask));
        let at = Instant::now();
        app.open_settings();
        let release = gate
            .entered
            .recv_timeout(QUOTACACHE_GUARD)
            .expect("the leg flies");
        let (first, _) = quotacache_next_settings(&wake);
        assert_eq!(first, 1, "the open generation answers while held");
        assert!(
            crate::app::settings_key(&mut app, &crate::console::input::Key::Escape, at)
                .expect("close")
        );
        assert!(!app.model.settings_open(), "Escape closes");
        app.open_settings();
        let (second, quota) = quotacache_next_settings(&wake);
        assert_eq!(second, 2, "reopen answers at once");
        assert_eq!(
            gate.calls.load(Ordering::SeqCst),
            1,
            "no second flight while one flies"
        );
        assert!(
            quotacache_only(&quota)
                .iter()
                .any(|only| only.contains(QUOTACACHE_PENDING)),
            "still pending: {quota:?}"
        );
        let _ = release.send(());
        drop(app);
        reader_done.join().expect("the reader exits");
    }

    /// A completion landed after the config dropped the leg shows no leg
    /// rows; restoring the config shows the landed rows with no new call.
    #[test]
    fn config_change_rejects_the_stale_completion() {
        use std::sync::atomic::Ordering;
        let (_root, mut reader, global) = quotacache_setup(
            "quotacache-config",
            "[profiles]\na = agy\nc = claude\n",
            true,
        );
        let (gate, leg) = quotacache_gated();
        reader.agy = crate::quota::AgyCache::new(leg);
        let entered = gate.entered;
        std::thread::scope(|scope| {
            scope.spawn(move || {
                if let Ok(release) = entered.recv_timeout(QUOTACACHE_GUARD) {
                    let _ = release.send(());
                }
            });
            reader.take(Request::Settings {
                open: true,
                generation: 1,
            });
            let first = quotacache_read(&mut reader);
            assert!(
                quotacache_only(&first)
                    .iter()
                    .any(|only| only.contains(QUOTACACHE_PENDING)),
                "pending first: {first:?}"
            );
            std::fs::write(&global, "[profiles]\nc = claude\n").expect("config drops the leg");
            let dropped = quotacache_read(&mut reader);
            assert!(
                !dropped.iter().any(|scope| scope.profiles == "a"),
                "no stale leg rows: {dropped:?}"
            );
            std::fs::write(&global, "[profiles]\na = agy\nc = claude\n")
                .expect("config restores the leg");
            let restored = quotacache_spin(&mut reader, |quota| {
                quota
                    .iter()
                    .any(|scope| scope.profiles == "a" && !scope.windows.is_empty())
            });
            assert!(
                restored
                    .iter()
                    .any(|scope| scope.profiles == "a" && !scope.windows.is_empty()),
                "the landing is honored under the current config"
            );
            std::fs::write(&global, "[profiles]\nc = claude\n").expect("config drops the leg");
            let landed = quotacache_read(&mut reader);
            assert!(
                !landed.iter().any(|scope| scope.profiles == "a"),
                "landed, still no leg rows: {landed:?}"
            );
            assert_eq!(gate.calls.load(Ordering::SeqCst), 1, "one flight");
        });
    }

    /// A read for a new home re-asks and shows pending: the old home's
    /// answer is never shown under the new one. Base answers rows.
    #[test]
    fn new_home_reasks_and_shows_pending() {
        use std::sync::atomic::Ordering;
        let (root, mut reader, _) =
            quotacache_setup("quotacache-home", "[profiles]\na = agy\n", false);
        let home_b = root.0.join("home-b");
        std::fs::create_dir_all(&home_b).expect("second home");
        let (calls, leg) = quotacache_fast(crate::transport::AgyRun::Done {
            text: QUOTACACHE_REPORT.to_owned(),
        });
        reader.agy = crate::quota::AgyCache::new(leg);
        reader.take(Request::Settings {
            open: true,
            generation: 1,
        });
        let first = quotacache_read(&mut reader);
        assert!(
            quotacache_only(&first)
                .iter()
                .any(|only| only.contains(QUOTACACHE_PENDING)),
            "pending first: {first:?}"
        );
        reader.settings_paths.home = Some(home_b);
        let moved = quotacache_read(&mut reader);
        assert!(
            moved.iter().all(|scope| scope.windows.is_empty()),
            "no old-home rows under the new one: {moved:?}"
        );
        assert!(
            quotacache_only(&moved)
                .iter()
                .any(|only| only.contains(QUOTACACHE_PENDING)),
            "the new home pends its own ask: {moved:?}"
        );
        let relanded = quotacache_spin(&mut reader, |quota| {
            quota.iter().any(|scope| !scope.windows.is_empty())
        });
        assert!(
            relanded.iter().any(|scope| !scope.windows.is_empty()),
            "the new home lands its rows"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2, "one flight per home");
    }

    /// The first failure keeps today's words, invents no rows, and leaves
    /// locals intact. (Kept-prior needs fabricated age: driver GREEN-side.)
    #[test]
    fn first_failure_keeps_words_and_local_rows() {
        use std::sync::atomic::Ordering;
        let (_root, mut reader, _) = quotacache_setup(
            "quotacache-failure",
            "[profiles]\na = agy\nc = claude\n",
            true,
        );
        let (calls, leg) = quotacache_fast(crate::transport::AgyRun::Failed);
        reader.agy = crate::quota::AgyCache::new(leg);
        reader.take(Request::Settings {
            open: true,
            generation: 1,
        });
        let failed = quotacache_spin(&mut reader, |quota| {
            quotacache_only(quota)
                .iter()
                .any(|only| only.contains("gave no usable answer"))
        });
        assert!(
            quotacache_only(&failed)
                .iter()
                .any(|only| only.contains("gave no usable answer")),
            "failure words land"
        );
        let scope = failed
            .iter()
            .find(|scope| scope.profiles == "a")
            .expect("the leg scope");
        assert!(scope.windows.is_empty(), "no invented rows: {scope:?}");
        let local = failed
            .iter()
            .find(|scope| scope.profiles == "c")
            .expect("the claude scope");
        assert_eq!(local.windows.len(), 1, "locals intact: {local:?}");
        assert_eq!(calls.load(Ordering::SeqCst), 1, "one flight");
    }

    /// A config with no leg starts none: locals answer, the counter stays 0.
    #[test]
    fn config_without_a_leg_starts_none() {
        use std::sync::atomic::Ordering;
        let (_root, mut reader, _) =
            quotacache_setup("quotacache-noleg", "[profiles]\nc = claude\n", true);
        let (calls, leg) = quotacache_fast(crate::transport::AgyRun::Done {
            text: QUOTACACHE_REPORT.to_owned(),
        });
        reader.agy = crate::quota::AgyCache::new(leg);
        reader.take(Request::Settings {
            open: true,
            generation: 1,
        });
        let quota = quotacache_read(&mut reader);
        assert!(!quota.is_empty(), "locals answer");
        assert_eq!(calls.load(Ordering::SeqCst), 0, "no flight");
    }

    /// P4 / Q2 = A: the Tools answer draws a coverage line that the real
    /// tool-statistics reader produced (one unsupported grok seat), from
    /// `tools/coverage` of the view's generation, and equals the reader's
    /// own page: the loader reads the store, never a transcript.
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "owned fixture IO: the epoch and coverage files this test made"
    )]
    fn tools_answer_draws_a_reader_produced_coverage_line() {
        use super::{Answer, Reader, Request};
        use crate::tool_stats::{Ask, Caps, Filter, GapKind, Page, Scope};
        use crate::tool_stats_fixture::{self as f, Fixture};
        let root = Fixture::new();
        let home = root.store("store-a");
        let meta = root.meta("alpha", f::S, "claude", f::C, Some("work"), "store-a")
            + &format!(
                "seat.g1=g1\nprofile.g1=fixture-profile\nagent_bin.g1=grok\nconfig_home.g1={}\nharness_session.g1={}\n",
                home.display(),
                f::D
            );
        root.live("alpha", &meta, "");
        let mut maintainer = crate::stats_store::maint::Maintainer::new(
            &root.0,
            crate::stats_store::disk::LIMITS,
            std::time::Duration::from_millis(100),
        );
        for _ in 0..100 {
            let _ = maintainer.step();
            if root.0.join("stats/epoch").is_file() {
                break;
            }
        }
        assert!(root.0.join("stats/epoch").is_file(), "an epoch is proven");
        root.claude("store-a", f::C, f::CLASSES.as_bytes());
        let mut tools =
            crate::usage::calls_read::Reader::new(root.0.clone(), Some(root.home()), Caps::SLICE);
        tools.round();
        while tools.step().is_some() {}
        assert!(
            root.0.join("stats/tools/coverage").is_file(),
            "positive control: the reader published its coverage"
        );
        let ask = Ask {
            page: Page::Tools,
            scope: Scope::All,
            filter: Filter::All,
        };
        let mut loader = Reader::new(root.0.clone(), None, None);
        // The settings overlay of generation 7 is open: only its arm counts.
        loader.settings = Some((7, Some(std::time::Instant::now())));
        loader.take(Request::Tools {
            generation: 7,
            shown: true,
            ask: ask.clone(),
        });
        let Some(Answer::Tools {
            generation: 7,
            view,
        }) = loader.tools_step(std::time::Instant::now())
        else {
            panic!("the shown page is answered");
        };
        assert!(
            view.gaps
                .iter()
                .any(|line| line.kind == GapKind::Unsupported("grok".into()) && line.count == 1),
            "the reader's coverage line is drawn: {:?}",
            view.gaps
        );
        assert_eq!(*view, tools.view(&ask), "the reader's own page");
    }

    /// The store a P4-1 reset test builds, publishes and reads back.
    #[allow(
        clippy::disallowed_methods,
        clippy::expect_used,
        reason = "owned fixture IO: the epoch these tests made"
    )]
    mod reset_store {
        use crate::stats_store::disk;
        use crate::tool_stats::Caps;
        use crate::tool_stats_fixture::Fixture;

        /// A real S5 first build: the epoch.
        pub(super) fn build(root: &Fixture) {
            let mut maintainer = crate::stats_store::maint::Maintainer::new(
                &root.0,
                disk::LIMITS,
                std::time::Duration::from_millis(100),
            );
            for _ in 0..100 {
                let _ = maintainer.step();
                if root.0.join("stats/epoch").is_file() {
                    break;
                }
            }
        }

        /// A real tool-statistics reader's whole round: its publication.
        pub(super) fn publish(root: &Fixture) -> crate::usage::calls_read::Reader {
            let mut tools = crate::usage::calls_read::Reader::new(
                root.0.clone(),
                Some(root.home()),
                Caps::SLICE,
            );
            tools.round();
            while tools.step().is_some() {}
            tools
        }

        pub(super) fn epoch(root: &Fixture) -> Option<u64> {
            disk::active_epoch(&mut disk::Files::at(&root.0)).expect("a readable epoch")
        }

        pub(super) fn generation(root: &Fixture) -> u64 {
            match crate::tool_stats::store::load_view(&mut disk::Files::at(&root.0)) {
                crate::tool_stats::store::Loaded::Ok(view) => view.generation,
                _ => panic!("a published view"),
            }
        }
    }

    /// #288 P4 r1 P4-1: one loader across a real store reset. The view the
    /// rebuilt store publishes has the generation of the view the loader
    /// drew before, but other counts: the loader draws the new view.
    #[test]
    #[allow(
        clippy::disallowed_methods,
        clippy::expect_used,
        reason = "owned fixture IO: the epoch this test made"
    )]
    fn tools_answer_follows_a_reset_that_reuses_the_generation() {
        use super::{Answer, Reader, Request};
        use crate::stats_store::disk;
        use crate::tool_stats::{Ask, Filter, Page, Scope};
        use crate::tool_stats_fixture::{self as f, Fixture};
        use reset_store::{build, epoch, generation, publish};
        fn shown(loader: &mut Reader, ask: &Ask, shown: bool) {
            loader.take(Request::Tools {
                generation: 7,
                shown,
                ask: ask.clone(),
            });
        }
        let root = Fixture::new();
        root.live(
            "alpha",
            &root.meta("alpha", f::S, "claude", f::C, Some("work"), "store-a"),
            &f::event("ordinary", "epoch fixture"),
        );
        build(&root);
        let before = epoch(&root);
        assert!(before.is_some(), "an epoch is proven");
        let transcript = root.claude(
            "store-a",
            f::C,
            f::call("one", "one", "Read", "model-a", "{}").as_bytes(),
        );
        let first = publish(&root);
        let held = generation(&root);
        let ask = Ask {
            page: Page::Tools,
            scope: Scope::All,
            filter: Filter::All,
        };
        let mut loader = Reader::new(root.0.clone(), None, None);
        loader.settings = Some((7, Some(std::time::Instant::now())));
        shown(&mut loader, &ask, true);
        let Some(Answer::Tools { view: drawn, .. }) = loader.tools_step(std::time::Instant::now())
        else {
            panic!("the shown page is answered");
        };
        assert_eq!(*drawn, first.view(&ask), "control: the first view is drawn");
        shown(&mut loader, &ask, false);
        assert!(
            disk::reset(&root.0, disk::RESET_WAIT).is_ok(),
            "the store is reset"
        );
        build(&root);
        assert_ne!(epoch(&root), before, "control: the reset moved the epoch");
        assert!(
            matches!(
                crate::tool_stats::store::load_view(&mut disk::Files::at(&root.0)),
                crate::tool_stats::store::Loaded::Absent
            ),
            "control: the new epoch has no Tools publication yet"
        );
        // r2 P4-1 continuation: shown before the new epoch's first Tools
        // publication, the old epoch's view is not drawn as current numbers.
        shown(&mut loader, &ask, true);
        let Some(Answer::Tools { view: early, .. }) = loader.tools_step(std::time::Instant::now())
        else {
            panic!("the shown page is answered before the first publication");
        };
        assert!(
            early.rows.is_empty() && early.items == 0,
            "the old epoch's numbers are not drawn: {:?}",
            early.rows
        );
        shown(&mut loader, &ask, false);
        Fixture::rewrite(
            &transcript,
            (f::call("one", "one", "Grep", "model-b", "{}")
                + &f::call("two", "two", "Grep", "model-b", "{}"))
                .as_bytes(),
        );
        let second = publish(&root);
        assert_eq!(
            generation(&root),
            held,
            "control: the rebuilt view reuses the generation"
        );
        assert_ne!(
            second.view(&ask),
            first.view(&ask),
            "control: the rebuilt view counts other calls"
        );
        shown(&mut loader, &ask, true);
        let Some(Answer::Tools { view, .. }) = loader.tools_step(std::time::Instant::now()) else {
            panic!("the shown page is answered again");
        };
        assert_eq!(
            *view,
            second.view(&ask),
            "the rebuilt store's view is drawn"
        );
    }

    /// loader.rs:742 and :766 (#288 mutants slot 1): in one epoch, a later
    /// publication replaces the held view at the next shown step; before any
    /// publication the page is the first build under way, never the
    /// unsupported-harness state.
    #[test]
    #[allow(
        clippy::disallowed_methods,
        clippy::expect_used,
        reason = "owned fixture IO: the epoch this test made"
    )]
    fn tools_answer_follows_each_publication_of_one_epoch() {
        use super::{Answer, Reader, Request};
        use crate::tool_stats::{Ask, Filter, Page, Scope, State};
        use crate::tool_stats_fixture::{self as f, Fixture};
        use reset_store::{build, epoch, generation, publish};
        fn answer(loader: &mut Reader, ask: &Ask) -> crate::tool_stats::View {
            loader.take(Request::Tools {
                generation: 7,
                shown: true,
                ask: ask.clone(),
            });
            let Some(Answer::Tools { view, .. }) = loader.tools_step(std::time::Instant::now())
            else {
                panic!("the shown page is answered");
            };
            loader.take(Request::Tools {
                generation: 7,
                shown: false,
                ask: ask.clone(),
            });
            *view
        }
        let root = Fixture::new();
        root.live(
            "alpha",
            &root.meta("alpha", f::S, "claude", f::C, Some("work"), "store-a"),
            &f::event("ordinary", "epoch fixture"),
        );
        build(&root);
        let proven = epoch(&root);
        assert!(proven.is_some(), "an epoch is proven");
        let ask = Ask {
            page: Page::Tools,
            scope: Scope::All,
            filter: Filter::All,
        };
        let mut loader = Reader::new(root.0.clone(), None, None);
        loader.settings = Some((7, Some(std::time::Instant::now())));
        let early = answer(&mut loader, &ask);
        assert_eq!(
            early.state,
            State::Numbers,
            "nothing published: the first build is under way"
        );
        let transcript = root.claude(
            "store-a",
            f::C,
            f::call("one", "one", "Read", "model-a", "{}").as_bytes(),
        );
        let first = publish(&root);
        let held = generation(&root);
        assert_eq!(
            answer(&mut loader, &ask),
            first.view(&ask),
            "control: the first view"
        );
        Fixture::rewrite(
            &transcript,
            (f::call("one", "one", "Read", "model-a", "{}")
                + &f::call("two", "two", "Grep", "model-b", "{}"))
                .as_bytes(),
        );
        let second = publish(&root);
        assert_eq!(epoch(&root), proven, "control: one epoch");
        assert!(generation(&root) > held, "control: a later generation");
        assert_ne!(
            second.view(&ask),
            first.view(&ask),
            "control: the later publication counts otherwise"
        );
        assert_eq!(
            answer(&mut loader, &ask),
            second.view(&ask),
            "the later publication is drawn"
        );
    }

    /// A `W` while the web thread starts `ae web` starts nothing and says so;
    /// one while it only asks starts nothing and says nothing new. The phase
    /// is idle again once that thread answers.
    #[test]
    fn a_web_ask_while_one_runs_starts_nothing_and_the_phase_ends_with_its_thread() {
        use super::{WEB_ASKING, WEB_IDLE, WEB_STARTING};
        use std::sync::atomic::Ordering;
        let root = Root::new("webbusy");
        let reader = Reader::new(root.0.clone(), None, None);
        let (wake, woken) = std::sync::mpsc::channel();
        reader.web_phase.store(WEB_STARTING, Ordering::SeqCst);
        let Some(Answer::Web { line }) = reader.ask_web(&wake) else {
            panic!("a starting web control answers at once");
        };
        assert_eq!(line, "ae web is starting…");
        reader.web_phase.store(WEB_ASKING, Ordering::SeqCst);
        assert!(
            reader.ask_web(&wake).is_none(),
            "an asking one says nothing new"
        );
        assert!(
            woken.recv_timeout(Duration::from_millis(300)).is_err(),
            "no second thread asks or starts"
        );
        assert_eq!(reader.web_phase.load(Ordering::SeqCst), WEB_ASKING, "kept");
        reader.web_phase.store(WEB_IDLE, Ordering::SeqCst);
        assert!(
            reader.ask_web(&wake).is_none(),
            "a free control starts its thread"
        );
        let Ok(Wake::Answer(answer)) = woken.recv_timeout(Duration::from_secs(10)) else {
            panic!("no answer from the web thread");
        };
        assert!(matches!(*answer, Answer::Web { .. }));
        assert_eq!(
            reader.web_phase.load(Ordering::SeqCst),
            WEB_IDLE,
            "the phase ends with the thread"
        );
    }

    /// The app's `W`: the reader notes it, and the thread it starts answers on
    /// the wake channel in its own words. This root has no listener.
    #[test]
    fn a_web_ask_is_noted_and_answered_by_its_own_thread() {
        let root = Root::new("web");
        let mut reader = Reader::new(root.0.clone(), None, None);
        assert!(!reader.web);
        reader.take(Request::OpenWeb);
        assert!(reader.web, "taken for the next turn of the loop");
        let (wake, woken) = std::sync::mpsc::channel();
        assert!(reader.ask_web(&wake).is_none(), "the thread answers itself");
        let Ok(Wake::Answer(answer)) = woken.recv_timeout(Duration::from_secs(10)) else {
            panic!("no answer from the web thread");
        };
        let Answer::Web { line } = *answer else {
            panic!("another answer");
        };
        assert_eq!(line, "ae web is not running · start it with `ae web`");
    }
}
