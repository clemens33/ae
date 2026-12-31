//! `ae chat` — the human's lane of a session, as a program.
//!
//! A READ view of data ae already keeps: it answers nothing, and what it
//! writes is its own — an ask it submits and `/close`'s withdrawal of one.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::board::{self, Generations, Inputs, Replies, Row, follow::Follow, terminal_text};
use crate::config::RelayReplies;
use crate::events::{Event, Held, OriginMember};
use crate::store::{self, Oversized, SourceRead};
use crate::{
    archive, doors, inventory, lifecycle, meta, reply, session, session_menu, theme, tmux, tracked,
    transport, usage, watchdog_daemon,
};
use lane::{Kind, Seat};

pub mod card;
pub mod deskview;
pub(crate) mod fold;
pub mod holder;
pub mod input;
pub mod lane;
pub mod link;
pub mod needs;
pub mod open;
pub(crate) mod queue;
pub mod relay_verify;
pub mod shell;
mod steer_notice;
pub mod submit;
pub mod target;
pub(crate) mod term;
pub mod toggle;
pub mod view;
pub(crate) mod waiting;
pub(crate) mod wrap;

/// The usage text.
pub const USAGE: &str = "Usage: ae chat [session] [--follow] [--all]\n\n  session   the session to read (default: the session this pane belongs to)\n  --follow  keep printing what is new every 5 s until interrupted (Ctrl-C to stop)\n  --all     show every assistant reply of the lead pair (default: only the replies to lines you typed in its pane) and, in an orchestrator chat, the raw relay answer lines (default: hidden, unless relay_replies = on)\n";

/// A parsed `ae chat` argv.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Args {
    pub session: Option<String>,
    pub follow: bool,
    pub all: bool,
    /// Hidden: take input from the terminal, as the console window does.
    pub input: bool,
}

/// The argv did not parse; the offending token, when there is one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage(pub Option<String>);

impl Usage {
    /// The stderr text, offending token first when one was named.
    #[must_use]
    pub fn render(&self) -> String {
        match &self.0 {
            Some(token) => format!("ae chat: unexpected {token}\n{USAGE}"),
            None => USAGE.to_owned(),
        }
    }
}

/// Read `tail` — everything after the word `chat` (or its alias `console`).
///
/// # Errors
///
/// [`Usage`] for an unknown flag or a second session name.
pub fn parse(tail: &[String]) -> Result<Args, Usage> {
    let mut args = Args::default();
    for token in tail {
        match token.as_str() {
            "--follow" => args.follow = true,
            "--all" => args.all = true,
            "--input" => args.input = true,
            flag if flag.starts_with('-') => return Err(Usage(Some(token.clone()))),
            name if args.session.is_none() => args.session = Some(name.to_owned()),
            _ => return Err(Usage(Some(token.clone()))),
        }
    }
    Ok(args)
}

/// One console: the session it is bound to and what it has printed of it.
pub(crate) struct Console {
    name: String,
    dir: PathBuf,
    uuid: String,
    replies: Replies,
    /// Whether the lane draws the raw relay answer echo: hidden unless asked,
    /// and only ever hidden in an orchestrator session's own chat.
    relay: RelayReplies,
    home: Option<PathBuf>,
    printed: view::Printed,
    rows: Vec<Row>,
    follow: Option<Follow>,
    /// The last journal read whole, which every later read must begin with.
    journal: Option<Vec<Event>>,
    /// The same prefix proof the follow, submit and close reads use.
    held: RefCell<Held>,
    /// The strict read [`Console::find_paused`] folds, held for itself: the
    /// lane's own read hands `held` to its snapshot.
    steers: Held,
    /// The interrupted steers the last proved read found: what stays shown
    /// while another act holds the admission.
    paused: Vec<lane::Item>,
    /// The ids this console has shown paused and no `/close` has ended yet: the
    /// close of one ends the pause ([`Console::close_shown`]).
    paused_shown: BTreeSet<String>,
    /// The messages this chat's own queue shows already, as of this pass.
    waiting: BTreeSet<String>,
    bodies: RefCell<BTreeMap<String, (store::Identity, lane::Body)>>,
    /// Every roster seat as the last meta read named them: what `/open` takes.
    roster: Option<Vec<needs::SeatRef>>,
    /// A view that redraws its whole lane each read (`ae app`): its lane
    /// carries every coverage reason that still stands, not only the new ones
    /// the chat prints once.
    standing: bool,
    /// How far a standing view's reads have come into the transcripts.
    staged: Staged,
    /// The tmux server whose `@ae_session_uuid` this console proves its
    /// records against: set by `ae chat` alone, so a view that reads a
    /// session it does not sit in (`ae app`, the relay) never asks tmux.
    proof: Option<inventory::ServerId>,
    /// The fleet feed an orchestrator's chat draws: its one read of the
    /// fleet journal per refresh, and which rows it shows.
    fleet: crate::fleetfeed::Feed,
    /// What this console waits to say, and the chat has said, of a busy steer
    /// that is off.
    steer: steer_notice::Notice,
}

/// How far a staged read may go into the lead pair's transcripts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reach {
    /// The current conversations: a session the app is not showing.
    Current,
    /// Then every recorded predecessor: the session it shows.
    Every,
}

/// How far a console's reads have come into its lead pair's transcripts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Stage {
    /// Nothing read yet.
    #[default]
    Unread,
    /// The journal alone was answered.
    Journal,
    /// The current conversations are read and followed; predecessors are not.
    Current,
    /// Every recorded predecessor is read too, or none was recorded.
    Every,
}

/// A console's stage, and the gaps its predecessors left: no poll revisits
/// one, so each stands for the console's life.
#[derive(Debug, Default)]
struct Staged {
    stage: Stage,
    earlier: Vec<board::Coverage>,
}

/// The one coverage row naming what a staged lane still lacks at `stage`;
/// `priors` says whether a kept seat records a predecessor.
fn loading(stage: Stage, priors: bool) -> Option<&'static str> {
    match stage {
        Stage::Unread | Stage::Every => None,
        Stage::Journal if priors => {
            Some("pane turns — loading: the current conversations, then the earlier ones")
        }
        Stage::Journal => Some("pane turns — loading: the current conversations"),
        Stage::Current => Some("pane turns — loading: the earlier conversations"),
    }
}

/// What the journal's console steers say, as one strict read found them.
struct Steered {
    /// The newest marker of each steer that still pauses, in journal order.
    markers: Vec<Event>,
    /// Every steer of the console's own origin, by id.
    states: BTreeMap<String, tracked::SteerState>,
    /// A marker of either origin that names no id or has a malformed origin, or
    /// an unfinished last line, may hide another.
    partial: bool,
}

/// Why a read cannot say that it found every interrupted steer.
const DAMAGED_JOURNAL: &str = "the journal holds a damaged or unfinished record";

/// What [`Console::lead_pair`] proves by one read of the meta: the seats,
/// whether any records a predecessor, the parsed meta, whether it records the
/// orchestrator role, and the bytes read.
type Proved = (Vec<Seat>, bool, meta::Meta, bool, Vec<u8>);

/// One read of a console's session: the lane, the "needs you" section and
/// what the print needs to know about how settled the read was.
pub(crate) struct Read {
    pub(crate) lane: lane::Lane,
    pub(crate) needs: Result<needs::Section, String>,
    /// The line every view shows while the main seat's busy steer is off.
    pub(crate) steer: Option<String>,
    board_gaps: usize,
    settled: bool,
    /// The journal was rewritten: the last read's length and this one's.
    rebased: Option<(usize, usize)>,
}

impl Console {
    /// A console on session `name` recorded at `dir`, nothing read yet.
    pub(crate) fn open(name: String, dir: PathBuf) -> Self {
        Self::of(name, recorded_uuid(&dir), dir)
    }

    /// [`Console::open`] bound to incarnation `uuid`.
    fn of(name: String, uuid: String, dir: PathBuf) -> Self {
        Self {
            uuid,
            name,
            dir,
            replies: Replies::ToHuman,
            relay: RelayReplies::Hidden,
            home: doors::home(),
            printed: view::Printed::default(),
            rows: Vec::new(),
            follow: None,
            journal: None,
            held: RefCell::default(),
            steers: Held::default(),
            paused: Vec::new(),
            paused_shown: BTreeSet::new(),
            waiting: BTreeSet::new(),
            bodies: RefCell::default(),
            roster: None,
            standing: false,
            staged: Staged::default(),
            proof: None,
            fleet: crate::fleetfeed::Feed::default(),
            steer: steer_notice::Notice::default(),
        }
    }

    /// This console's ruling on the raw relay answer echo: the global
    /// `relay_replies`, which a view reads where it opens its consoles.
    pub(crate) fn relay_replies(&mut self, setting: RelayReplies) {
        self.relay = setting;
    }

    /// [`Console::open`] for a view that redraws its lane on every read.
    pub(crate) fn open_standing(name: String, dir: PathBuf) -> Self {
        Self {
            standing: true,
            ..Self::open(name, dir)
        }
    }

    /// [`Console::open`] bound to incarnation `uuid` rather than the one the
    /// meta records now: what a writer proved at its entry.
    pub(crate) fn bound(name: String, dir: PathBuf, uuid: String) -> Self {
        Self::of(name, uuid, dir)
    }

    /// The session this console follows.
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// The session's state directory.
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// The canonical `session_id` this console is bound to, or empty.
    pub(crate) fn uuid(&self) -> &str {
        &self.uuid
    }

    /// `/close [which]` under the admission lock `lock` the caller already
    /// holds and the ownership `owns` proves.
    pub(crate) fn close_owned(
        &self,
        which: Option<&str>,
        owns: impl FnOnce() -> Result<(), String>,
        lock: std::fs::File,
    ) -> Result<Closed, String> {
        submit::close_owned_locked(
            &mut self.held.borrow_mut(),
            &self.dir,
            &self.name,
            which,
            owns,
            lock,
        )
    }

    /// `/close <id>` of a message this window showed paused ([`Kind::Paused`]),
    /// under the admission lock `_lock` and the ownership `owns` proves: it ends
    /// the pause and never withdraws an ask. The notice says which it was.
    ///
    /// # Errors
    ///
    /// Why the pause still stands.
    pub(crate) fn close_shown(
        &self,
        id: &str,
        owns: impl FnOnce() -> Result<(), String>,
        _lock: std::fs::File,
    ) -> Result<String, String> {
        owns()?;
        close_paused(&mut self.held.borrow_mut(), &self.dir, id)
    }

    /// The chat's own `/close [which]`, under the admission it takes here and
    /// the ownership `owns` proves: of a message it has shown paused,
    /// [`Console::close_shown`], once; of anything else the ask's close.
    ///
    /// # Errors
    ///
    /// Why nothing ended.
    pub(crate) fn close_typed(
        &mut self,
        which: Option<&str>,
        owns: impl FnOnce(&Self) -> Result<(), String>,
    ) -> Result<String, String> {
        let this = &*self;
        let owned = || owns(this);
        let Some(id) = which.filter(|id| this.paused_shown.contains(*id)) else {
            let mut held = this.held.borrow_mut();
            let closed = submit::close_owned_held(&mut held, &this.dir, &this.name, which, owned);
            return closed.map(|closed| closed.line());
        };
        let lock = store::open(&this.dir).console_admission();
        let lock = lock.map_err(|why| format!("the chat admission lock is not free ({why})"))?;
        let ended = this.close_shown(id, owned, lock)?;
        self.paused_shown.remove(id);
        let row = |item: &lane::Item| matches!(&item.kind, Kind::Paused { id: of } if of == id);
        self.paused.retain(|item| !row(item));
        Ok(ended)
    }

    /// Every roster seat as the last read that read its needs and meta named
    /// them, staged or not: what `/open` takes, `None` before one.
    pub(crate) fn roster(&self) -> Option<&[needs::SeatRef]> {
        self.roster.as_deref()
    }

    /// The session's identity and lead-pair seats, read from its meta NOW:
    /// `Err` says why this console no longer follows the session it opened.
    pub(crate) fn seats(&self) -> Result<Vec<Seat>, String> {
        self.seats_classed().map_err(|why| why.text)
    }

    /// [`Console::seats`], its refusal classed by the arm that failed: a
    /// replaced session apart from a meta that cannot be read or bound.
    pub(crate) fn seats_classed(&self) -> Result<Vec<Seat>, crate::relay::Reason> {
        self.lead_pair().map(|(seats, ..)| seats)
    }

    /// The work dir the session's meta records now: where a `!` line runs.
    ///
    /// # Errors
    ///
    /// The meta did not answer, or records no absolute work dir.
    pub(crate) fn work_dir(&self) -> Result<String, String> {
        let bytes =
            meta::read_bytes(&self.dir).map_err(|_| "the meta did not answer".to_owned())?;
        shell::work_dir(&bytes)
    }

    /// Where a path in a turn resolves: the work dir the session's meta records
    /// now, and this console's home. A meta that cannot be read or names no
    /// work dir leaves the dir out, so relative paths stay text.
    fn link_base(&self) -> link::Base {
        let dir = meta::read_bytes(&self.dir)
            .map(|bytes| lifecycle::meta_value(&bytes, "work_dir"))
            .ok()
            .filter(|dir| !dir.is_empty());
        let home = (self.home.as_deref()).and_then(Path::to_str);
        link::Base {
            dir,
            home: home.map(str::to_owned),
        }
    }

    /// [`Console::seats`], whether any of them records a predecessor, the meta
    /// they were read from, whether those same bytes record the orchestrator
    /// role, and the bytes.
    fn lead_pair(&self) -> Result<Proved, crate::relay::Reason> {
        use crate::relay::Reason;
        use crate::tracked::ReasonClass::{SessionReplaced, TargetMissing};
        let bytes = meta::read_bytes(&self.dir)
            .map_err(|err| Reason::new(TargetMissing, format!("meta unreadable ({err})")))?;
        let uuid = archive::canonical_uuid(&lifecycle::meta_value(&bytes, "session_id"));
        if uuid.is_empty() {
            return Err(Reason::new(
                TargetMissing,
                "session_id is missing or malformed, so it cannot be bound",
            ));
        }
        if uuid != self.uuid {
            return Err(Reason::new(
                SessionReplaced,
                "the session was replaced or renamed",
            ));
        }
        let lead_pair = lifecycle::meta_value(&bytes, "layout") == "lead-pair";
        let meta = meta::Meta::parse(&String::from_utf8_lossy(&bytes));
        let roster = meta.roster();
        let kept = roster
            .iter()
            .filter(|entry| watchdog_daemon::in_lead_pair(&entry.slot, lead_pair));
        let priors = kept
            .clone()
            .any(|entry| !meta.harness_session_prior(&entry.slot).is_empty());
        let seat = |entry: &meta::RosterEntry| Seat {
            slot: entry.slot.clone(),
            name: entry.name.clone(),
            profile: entry.profile.clone(),
        };
        let orchestrator = meta::meta_agent_role(&bytes) == meta::MetaAgentRole::Role;
        Ok((kept.map(seat).collect(), priors, meta, orchestrator, bytes))
    }

    /// Follow a live rename only inside the same stamped session window.
    /// A reused name, an unrelated pane and an ambiguous id prove nothing.
    fn follow_pane(&mut self, term: &mut term::Term) -> bool {
        if let Some(server) = self.proof.as_ref()
            && let Some(pane) = doors::calling_pane_id()
            && !self.uuid.is_empty()
            && let Some((name, _)) = transport::observe_pane_place(server, &pane)
            && name != self.name
            && transport::observe_pane_console(server, &pane).as_deref() == Some(self.uuid.as_str())
            && let Some(root) = self.dir.parent().and_then(Path::parent)
            && let Some(dir) = locate(root, &name)
            && meta::session_id_in(&dir) == self.uuid
        {
            term.follow_draft(&self.dir, &dir);
            self.dir = dir;
            self.name = name;
            return true;
        }
        false
    }

    /// One pass: [`Console::read`], then the text this console has not
    /// printed yet.
    fn pass(&mut self) -> Result<String, String> {
        if let Some(gap) = self.withheld() {
            self.steer.unread();
            return self.withheld_pass(&gap);
        }
        let read = self.read()?;
        let mut text = read
            .rebased
            .map(|(last, now)| self.printed.rebase(last, now))
            .unwrap_or_default();
        let size = pane_size(&self.printed);
        self.printed.set_width(size.map(|size| size.width));
        text.push_str(&self.printed.step(&read.lane, read.board_gaps, read.settled));
        if let Some(line) = read.steer.and_then(|line| self.steer.unsaid(line)) {
            text.push_str(&self.printed.note(&line));
        }
        let now = crate::time::Timestamp::now();
        let needs_size = size.filter(|_| self.printed.dressed());
        text.push_str(&self.printed.needs(&read.needs, needs_size, now));
        self.printed.keep(read.lane);
        Ok(text)
    }

    /// Whether `meta` names the session this console opened, and no other.
    fn claimed_by(&self, meta: &[u8]) -> bool {
        let uuid = meta::session_id_of(meta);
        !uuid.is_empty() && uuid == self.uuid
    }

    /// The meta bytes on disk, where [`Console::claimed_by`] holds.
    #[cfg(test)]
    fn bound_meta(&self) -> Option<Vec<u8>> {
        (meta::read_bytes(&self.dir).ok()).filter(|bytes| self.claimed_by(bytes))
    }

    /// The line that stands while the main seat's busy steer is off, judged by
    /// the meta bytes the lane was read by, against the state root that holds
    /// this session, not the caller's own.
    fn steer_standing(&mut self, meta: &[u8]) -> Option<String> {
        if !self.claimed_by(meta) {
            self.steer.unread();
            return None;
        }
        let off = crate::run::steer::off(
            meta,
            crate::watchdog::MAIN_SLOT,
            inventory::Roots::home_of(&self.dir),
            |start| {
                crate::deliver::receipt::identity_of(start.pid).as_deref() == Some(&*start.identity)
            },
        );
        self.steer.standing(off, std::time::Instant::now())
    }

    /// Why this chat draws none of its session's records: tmux carries an
    /// `@ae_session_uuid` the meta does not name, the verdict the tmux session
    /// menu draws its own rows by. Only an id tmux CARRIES can contradict the
    /// meta: a session it has no id for (stopped, unstamped, or tmux silent) is
    /// no mismatch, so its chat draws as it always did.
    fn withheld(&self) -> Option<String> {
        let server = self.proof.as_ref()?;
        let option = session_menu::live_identity(server, &self.name);
        if !matches!(option, tmux::OptionReading::Set(_)) {
            return None;
        }
        session_menu::correlation_gap(&option, &session_menu::MetaSource::read(&self.dir))
    }

    /// The pass of a chat whose records are withheld for `gap`: still proves
    /// the console follows the session it opened, and draws the gap once.
    fn withheld_pass(&mut self, gap: &str) -> Result<String, String> {
        self.seats()?;
        let lane = lane::Lane {
            items: Vec::new(),
            coverage: vec![format!("session records — withheld ({gap})")],
        };
        Ok(self.printed.step(&lane, 0, false))
    }

    /// One read: the first reads everything, each later one asks the board's
    /// follow for the new transcript bytes and proves the journal prefix before
    /// parsing only its append. A rewrite, shrink or replacement reads whole.
    pub(crate) fn read(&mut self) -> Result<Read, String> {
        let mut held = self.held.take();
        let read = self
            .read_with(&mut |dir| session::RecordSnapshot::read_with(dir, || held.session(dir)));
        self.held.replace(held);
        read
    }

    /// [`Console::read`] with the session's records read by `records`.
    pub(crate) fn read_with(
        &mut self,
        records: &mut dyn FnMut(&Path) -> session::RecordSnapshot,
    ) -> Result<Read, String> {
        self.read_through(None, records)
    }

    /// One stage of a standing view's read toward `reach`: the journal alone,
    /// then the current conversations, then for `Every` their predecessors —
    /// each answer the whole lane so far — and once none is left, the follow.
    pub(crate) fn read_staged(
        &mut self,
        reach: Reach,
        records: &mut dyn FnMut(&Path) -> session::RecordSnapshot,
    ) -> Result<Read, String> {
        self.read_through(Some(reach), records)
    }

    /// Whether a [`Console::read_staged`] toward `reach` would still read a stage.
    pub(crate) fn staging(&self, reach: Reach) -> bool {
        match self.staged.stage {
            Stage::Unread | Stage::Journal => true,
            Stage::Current => reach == Reach::Every,
            Stage::Every => false,
        }
    }

    /// One read, staged toward `reach`, or whole when there is none.
    fn read_through(
        &mut self,
        reach: Option<Reach>,
        records: &mut dyn FnMut(&Path) -> session::RecordSnapshot,
    ) -> Result<Read, String> {
        let (seats, priors, meta, orchestrator, bytes) = self
            .lead_pair()
            .inspect_err(|_| self.steer.unread())
            .map_err(|why| why.text)?;
        let slots: Vec<&str> = seats.iter().map(|seat| seat.slot.as_str()).collect();
        let keep = |entry: &meta::RosterEntry| slots.contains(&entry.slot.as_str());
        let sessions = [usage::SessionInput {
            name: self.name.clone(),
            path: self.dir.clone(),
        }];
        let home = self.home.clone();
        let inputs = Inputs {
            home: home.as_deref(),
            sessions: &sessions,
            replies: self.replies,
        };
        // A stage reads the roster this read proved, never a re-read meta.
        let meta = board::SuppliedMeta {
            path: &sessions[0].path,
            meta: &meta,
        };
        let seen = self.observe(&inputs, &meta, &keep, reach, priors);
        // A rescan re-reads a rewritten transcript, so a record at the same file
        // and offset is the NEW words: the shared collect keeps the first.
        let fresh: BTreeSet<(&str, u64)> = seen
            .rows
            .iter()
            .map(|row| (row.file.as_str(), row.offset))
            .collect();
        self.rows
            .retain(|row| !fresh.contains(&(row.file.as_str(), row.offset)));
        self.rows.extend(seen.rows.iter().cloned());
        self.rows = board::collect(std::mem::take(&mut self.rows));
        let board_gaps = seen.coverage.len();
        let coverage = match (&self.follow, self.standing) {
            (Some(follow), true) => {
                let earlier = &self.staged.earlier;
                standing_coverage(follow, earlier, &seats, &self.name, seen.coverage)
            }
            _ => seen.coverage,
        };
        let observation = board::Observation {
            rows: self.rows.clone(),
            coverage,
            ..board::Observation::default()
        };
        crate::read_gate(&self.name);
        let snapshot = records(&self.dir);
        let needs = self.needs(&snapshot, &seats);
        self.keep_roster(&needs, snapshot.meta.as_ref());
        let read = snapshot.events.as_ref();
        let read = read.map(|read| (read.cursor.offset, read.skipped.len()));
        let events = snapshot.events.map(|read| read.events).unwrap_or_default();
        let read_gap = read.is_none().then(|| "journal — unreadable".to_owned());
        // A journal no longer beginning with the last read was rewritten (resume
        // trims its head): positions name other records, so the thread reprints.
        let rebased = match (&read_gap, &self.journal) {
            (None, Some(last)) if !events.starts_with(last) => Some((last.len(), events.len())),
            _ => None,
        };
        let body = |event: &Event| self.body(event);
        let origins = RefCell::new(BTreeMap::new());
        let via = |origin: &str| {
            let mut origins = origins.borrow_mut();
            let known = origins.entry(origin.to_owned());
            known.or_insert_with(|| self.origin(origin)).clone()
        };
        let chat = if orchestrator {
            lane::Chat::Orchestrator(self.relay)
        } else {
            lane::Chat::Ordinary
        };
        let mut lane = lane::fold_via(
            &self.name,
            &seats,
            &events,
            &observation,
            read.map_or(0, |(_, skipped)| skipped),
            &body,
            &via,
            chat,
        );
        lane.keep_current_prompts(snapshot.meta.as_ref());
        // An orchestrator's chat also draws the fleet's lifecycle lines: one
        // read of the fleet journal for this refresh, never one per frame.
        if orchestrator && let Some(root) = self.dir.parent().and_then(Path::parent) {
            let (rows, skipped, unreadable) = self.fleet.pick(root, crate::time::Timestamp::now());
            lane = lane.with_fleet(lane::fleet_items(&rows), skipped, unreadable);
        }
        let journal_read = read_gap.is_none();
        let settled = journal_read && self.staged.stage == Stage::Every;
        lane.coverage.extend(read_gap);
        self.stand_paused(&events, read, orchestrator, &seats, &mut lane);
        lane.coverage
            .extend(loading(self.staged.stage, priors).map(str::to_owned));
        if journal_read {
            self.journal = Some(events);
        }
        let steer = self.steer_standing(&bytes);
        Ok(Read {
            lane,
            needs,
            steer,
            board_gaps,
            settled,
            rebased,
        })
    }

    /// Only a read whose needs and meta were read replaces the seats `/open`
    /// may name.
    fn keep_roster(&mut self, needs: &Result<needs::Section, String>, meta: Option<&meta::Meta>) {
        let (Ok(_), Some(meta)) = (needs, meta) else {
            return;
        };
        let seat = |entry: &meta::RosterEntry| needs::SeatRef {
            slot: entry.slot.clone(),
            name: entry.name.clone(),
        };
        self.roster = Some(meta.roster().iter().map(seat).collect());
    }

    /// Stand the console's busy steers that stopped before their receipt last in
    /// `lane`, as the queue's own rows stand, and name in its coverage why some
    /// cannot be shown. `read` is where the complete records of `events` end and
    /// how many lines among them are no record, `None` for a journal that could
    /// not be read. `events` without a marker ask for no strict read, and only
    /// when nothing is damaged do they prove that nothing is interrupted.
    fn stand_paused(
        &mut self,
        events: &[Event],
        read: Option<(u64, usize)>,
        orchestrator: bool,
        seats: &[Seat],
        lane: &mut lane::Lane,
    ) {
        let gap = if events.iter().any(is_steer_marker) {
            self.find_paused(seats)
        } else if orchestrator || !self.paused.is_empty() {
            let hidden = self.may_hide(read);
            if hidden.is_none() {
                self.paused.clear();
            }
            hidden.map(|why| format!("some may be missing: {why}"))
        } else {
            // Only the orchestrator's own seat is ever steered
            // ([`crate::run::steer`]), so no other session lacks a row.
            None
        };
        for item in &self.paused {
            if let Kind::Paused { id } = &item.kind
                && !self.waiting.contains(id)
            {
                self.paused_shown.insert(id.clone());
                lane.items.push(item.clone());
            }
        }
        lane.coverage
            .extend(gap.map(|why| format!("interrupted sends — {why}")));
    }

    /// Why a journal read without a marker may still hide one; `None` when every
    /// line of it is a whole record.
    fn may_hide(&self, read: Option<(u64, usize)>) -> Option<&'static str> {
        let Some((end, skipped)) = read else {
            return Some("the journal is unreadable");
        };
        let store = store::open(&self.dir);
        // Bytes past the last whole record are an unfinished one, or a record
        // appended since that read.
        let more = || {
            let length = store.events_identity().map(|file| file.status().2);
            length.is_some_and(|length| length > end) && store.events_source().unterminated()
        };
        (skipped > 0 || more()).then_some(DAMAGED_JOURNAL)
    }

    /// Read which steers are interrupted into `self.paused`; the answer is why
    /// that is not all of them.
    ///
    /// A steer holds the console admission from its marker until its receipt is
    /// decided, so an unsettled marker is an interrupted steer only while that
    /// lock is free: it is tried without waiting, and the rows come from a read
    /// under it. While another act holds it no row is added or rebuilt, and one
    /// already shown goes only once its id is settled. A journal with no
    /// unsettled marker asks for no lock.
    fn find_paused(&mut self, seats: &[Seat]) -> Option<String> {
        let mut read = self.steered();
        let mut busy = false;
        if matches!(&read, Ok(steered) if !steered.markers.is_empty()) {
            match store::open(&self.dir).console_admission_now() {
                Ok(_admission) => read = self.steered(),
                Err(why) if why.kind() == std::io::ErrorKind::WouldBlock => busy = true,
                Err(why) => read = Err(format!("the chat admission lock is not free ({why})")),
            }
        }
        let steered = match read {
            Ok(steered) => steered,
            Err(why) => return Some(format!("not shown: {why}")),
        };
        self.paused.retain(|row| match &row.kind {
            Kind::Paused { id } => match steered.states.get(id) {
                Some(state) => busy && state.pauses(),
                None => steered.partial,
            },
            _ => false,
        });
        if !busy {
            let rows = steered.markers.iter();
            let rows: Vec<_> = rows.map(|marker| self.paused_row(marker, seats)).collect();
            self.paused.extend(rows);
        }
        let damaged = || format!("some may be missing: {DAMAGED_JOURNAL}");
        steered.partial.then(damaged)
    }

    /// One strict read of the journal's complete lines as the console's own
    /// steers.
    fn steered(&mut self) -> Result<Steered, String> {
        let (events, unfinished) = complete_in(&mut self.steers, &self.dir)?;
        let states = steers_of(&self.steers, &events, tracked::SteerOrigin::Console)?.states;
        let mut newest: BTreeMap<&str, usize> = BTreeMap::new();
        let mut partial = unfinished;
        for (at, (event, member)) in events.iter().zip(self.steers.origins()).enumerate() {
            if !is_steer_marker(event) {
                continue;
            }
            let id = event.reference.as_deref().unwrap_or_default();
            if id.is_empty() || *member == OriginMember::Malformed {
                partial = true;
            } else if *member == OriginMember::Absent
                && states.get(id).is_some_and(tracked::SteerState::pauses)
            {
                newest.insert(id, at);
            }
        }
        let mut order: Vec<usize> = newest.into_values().collect();
        order.sort_unstable();
        let markers = order.into_iter().filter_map(|at| events.get(at).cloned());
        Ok(Steered {
            markers: markers.collect(),
            states,
            partial,
        })
    }

    /// The row of the interrupted steer `marker`: its text by the one rule for a
    /// stored ask, so a body that is missing or belongs to another id shows no
    /// words, and the row stands without them.
    fn paused_row(&self, marker: &Event, seats: &[Seat]) -> lane::Item {
        let mut ask = marker.clone();
        tracked::Kind::Ask.action().clone_into(&mut ask.action);
        let said = match ask_body(&self.dir, &ask) {
            lane::Body::Whole(text) => excerpt(&text),
            _ => String::new(),
        };
        let main = seats
            .iter()
            .find(|seat| seat.slot == crate::watchdog::MAIN_SLOT);
        let main = main.map_or("the lead", |seat| seat.name.as_str());
        lane::paused_item(marker, main, &said)
    }

    /// Where a relayed ask's `origin` points NOW: the one session in this
    /// state root whose meta `session_id` it is, by name. Read afresh each
    /// read, so a rename or a changed meta shows with no journal change.
    fn origin(&self, origin: &str) -> lane::Via {
        if !crate::events::is_session_id(origin) {
            return lane::Via::Unreadable;
        }
        let Some(root) = self.dir.parent().and_then(Path::parent) else {
            return lane::Via::Unavailable;
        };
        let names = lifecycle::sessions_with_id(root, origin).ok();
        // None, several, or a name no session may go by: no one name to show.
        match names.as_deref() {
            Some([name]) if lifecycle::name_is_usable(root, name) => lane::Via::Named(name.clone()),
            _ => lane::Via::Unavailable,
        }
    }

    /// Only a positively read whole body is memoized. The store checks both
    /// its directory and node without following links before a cache hit.
    fn body(&self, event: &Event) -> lane::Body {
        let name = event
            .body_file
            .as_deref()
            .map(Path::new)
            .and_then(Path::file_name)
            .and_then(|name| name.to_str());
        let Some(name) = name else {
            return body_for(&self.dir, event);
        };
        let identity = store::body_identity(&self.dir.join("messages"), name);
        let mut bodies = self.bodies.borrow_mut();
        if let (Some(now), Some((then, body))) = (identity, bodies.get(name))
            && now == *then
        {
            // Validate the event as well: a rewritten journal may name the
            // same file for a different request or with a refused parent.
            let recorded = Path::new(event.body_file.as_deref().unwrap_or(""));
            let action = if event.action == tracked::Kind::Ask.action() {
                "ask"
            } else {
                reply::ACTION
            };
            if recorded.parent().and_then(Path::file_name) == Some("messages".as_ref())
                && is_body_name(event.reference.as_deref().unwrap_or(""), action, name)
            {
                return body.clone();
            }
        }
        bodies.remove(name);
        let body = body_for(&self.dir, event);
        if let (Some(identity), lane::Body::Whole(_)) = (identity, &body) {
            bodies.insert(name.to_owned(), (identity, body.clone()));
        }
        body
    }

    /// The transcript half of one read, as far as `reach` and the stage reached
    /// allow: nothing for a staged first read, the chat's one whole read, a
    /// standing view's stages — all of them when there is no `reach` — or the
    /// follow once none is left. `priors`: a kept seat records a predecessor.
    fn observe(
        &mut self,
        inputs: &Inputs<'_>,
        meta: &board::SuppliedMeta<'_>,
        keep: &dyn Fn(&meta::RosterEntry) -> bool,
        reach: Option<Reach>,
        priors: bool,
    ) -> board::Observation {
        match (self.staged.stage, reach) {
            (Stage::Unread, Some(_)) => {
                self.staged.stage = Stage::Journal;
                board::Observation::default()
            }
            (Stage::Unread | Stage::Journal, None) if !self.standing => {
                let first = board::observe_selected(inputs, None, None, keep);
                self.follow = Some(Follow::seeded(&first.seeds, &first.coverage, None));
                self.staged.stage = Stage::Every;
                first
            }
            (Stage::Unread | Stage::Journal, _) => {
                let mut seen = self.current(inputs, meta, keep, priors);
                if reach.is_none() && self.staged.stage == Stage::Current {
                    let earlier = self.earlier(inputs, meta, keep);
                    seen.rows.extend(earlier.rows);
                    seen.coverage.extend(earlier.coverage);
                }
                seen
            }
            (Stage::Current, None | Some(Reach::Every)) => self.earlier(inputs, meta, keep),
            (Stage::Current | Stage::Every, _) => match self.follow.as_mut() {
                Some(follow) => board::follow_poll_selected(inputs, follow, keep),
                None => board::Observation::default(),
            },
        }
    }

    /// The current conversations, read whole: the follow is seeded here.
    fn current(
        &mut self,
        inputs: &Inputs<'_>,
        meta: &board::SuppliedMeta<'_>,
        keep: &dyn Fn(&meta::RosterEntry) -> bool,
        priors: bool,
    ) -> board::Observation {
        crate::read_gate("@board-current");
        let first = board::observe_generations(
            inputs,
            None,
            Some(meta),
            keep,
            Generations::Current,
            &board::Scope::default(),
        );
        self.follow = Some(Follow::seeded(&first.seeds, &first.coverage, None));
        self.staged.stage = if priors { Stage::Current } else { Stage::Every };
        first
    }

    /// Every recorded predecessor, read once.
    fn earlier(
        &mut self,
        inputs: &Inputs<'_>,
        meta: &board::SuppliedMeta<'_>,
        keep: &dyn Fn(&meta::RosterEntry) -> bool,
    ) -> board::Observation {
        crate::read_gate("@board-earlier");
        let earlier = board::observe_generations(
            inputs,
            None,
            Some(meta),
            keep,
            Generations::Earlier,
            &board::Scope::default(),
        );
        self.staged.earlier.clone_from(&earlier.coverage);
        self.staged.stage = Stage::Every;
        earlier
    }

    /// The "needs you" section: EVERY roster seat's verdict, as `ae list` reads
    /// it, from the records `snapshot` holds, what tmux lists of the session's
    /// panes now and the watchdog's beat. The conversation stays the lead pair's.
    fn needs(
        &self,
        snapshot: &session::RecordSnapshot,
        seats: &[Seat],
    ) -> Result<needs::Section, String> {
        // The seats are the lead pair, so `worker.0` is among them exactly
        // when the layout is `lead-pair`.
        let lead_pair = seats.iter().any(|seat| seat.slot == "worker.0");
        needs_in(&self.name, &self.dir, snapshot, lead_pair, Panes::Observe)
    }
}

/// What [`needs_in`] takes of a session's panes.
pub(crate) enum Panes {
    /// Ask tmux now.
    Observe,
    /// What the same read already listed: `None` when it listed none.
    Listed(Option<Vec<session::AgentRuntime>>),
}

/// The "needs you" section of session `name` at `dir`, from the records
/// `snapshot` holds: [`Console::needs`]'s fold, for a caller with no console.
pub(crate) fn needs_in(
    name: &str,
    dir: &Path,
    snapshot: &session::RecordSnapshot,
    lead_pair: bool,
    panes: Panes,
) -> Result<needs::Section, String> {
    let meta = snapshot.meta.as_ref();
    let agents = match panes {
        Panes::Listed(agents) => agents,
        Panes::Observe => meta
            .and_then(|meta| meta.server_selector().entitles().cloned())
            .map(inventory::ServerId::Selected)
            .zip(meta)
            .and_then(|(server, meta)| crate::fleet_read::observed_agents(&server, name, meta)),
    };
    let runtime_read = agents.is_some();
    let mut runtime = session::SessionRuntime::new(if runtime_read {
        crate::digest::Status::Running
    } else {
        crate::digest::Status::Unknown
    });
    runtime.agents = agents.unwrap_or_default();
    let now = crate::time::Timestamp::now();
    let unanswered = session::DEFAULT_UNANSWERED_SECS;
    let entry = session::entry_from(snapshot, name, &runtime, now, unanswered);
    needs::fold(&needs::Inputs {
        session: name,
        snapshot,
        entry: &entry,
        runtime: &runtime,
        runtime_read,
        beat: crate::watchdog_glue::beat_modified(dir),
        lead_pair,
        now,
    })
}

/// The coverage a redrawn lane carries: every reason the follow holds as
/// standing, then every gap the predecessors left, for a seat the roster names
/// NOW, in roster order (a dropped seat's held reason is no gap of this
/// session), then any this read alone reported (a rescan).
fn standing_coverage(
    follow: &Follow,
    earlier: &[board::Coverage],
    seats: &[Seat],
    session: &str,
    fresh: Vec<board::Coverage>,
) -> Vec<board::Coverage> {
    let rank = |actor: &str| {
        seats
            .iter()
            .position(|seat| actor == format!("{session}:{}", seat.name))
    };
    let mut ranked: Vec<_> = follow
        .standing()
        .into_iter()
        .chain(earlier.iter().cloned())
        .filter_map(|item| Some((rank(&item.actor)?, item)))
        .collect();
    ranked.sort_by_key(|(rank, _)| *rank);
    let mut all: Vec<_> = ranked.into_iter().map(|(_, item)| item).collect();
    for item in fresh {
        if !all.contains(&item) {
            all.push(item);
        }
    }
    all
}

/// The "needs you" section of session `name` at `dir`, read now: the meta
/// says whether it runs a lead pair, the records say the rest.
pub(crate) fn needs_of(name: &str, dir: &Path) -> Result<needs::Section, String> {
    let lead_pair = lead_pair_at(dir)?;
    let snapshot = session::RecordSnapshot::read(dir);
    needs_in(name, dir, &snapshot, lead_pair, Panes::Observe)
}

/// Whether the meta at `dir` names a lead-pair layout, read now.
pub(crate) fn lead_pair_at(dir: &Path) -> Result<bool, String> {
    let bytes = meta::read_bytes(dir).map_err(|err| format!("meta unreadable ({err})"))?;
    Ok(lifecycle::meta_value(&bytes, "layout") == "lead-pair")
}

/// A console ask's or reply's stored body, read only from THIS session's
/// `messages/`: the recorded path must end in a `messages` directory and a
/// name the writer gives this request, and the read takes that name from `dir`
/// itself, never the recorded directory, so no record can point the console
/// elsewhere. The file is read at most [`reply::CONSOLE_BODY_CAP`] bytes, and
/// an ask's is the delivered envelope, so only [`tracked::uncompose_ask`]'s or,
/// for a dispatcher's relay, [`tracked::uncompose_relay`]'s answer is the whole
/// text.
pub(crate) fn body_for(dir: &Path, event: &Event) -> lane::Body {
    read_body(dir, event, Envelope::Either)
}

/// [`body_for`] for an ask that must be the human's own: only the chat's
/// envelope reads, so a relay's frame is never mistaken for owner words.
pub(crate) fn ask_body(dir: &Path, event: &Event) -> lane::Body {
    read_body(dir, event, Envelope::Human)
}

/// [`body_for`] for a relay that must be the dispatcher's own: only the
/// `ae/orchestrator` envelope reads, so no chat or recovery envelope stands in.
pub(crate) fn relay_body(dir: &Path, event: &Event) -> lane::Body {
    read_body(dir, event, Envelope::Dispatcher)
}

/// Which delivered envelope a stored ask body may be read out of.
#[derive(Clone, Copy)]
enum Envelope {
    /// The chat's own.
    Human,
    /// The dispatcher's relay frame.
    Dispatcher,
    /// Either, for display and archives.
    Either,
}

fn read_body(dir: &Path, event: &Event, envelope: Envelope) -> lane::Body {
    const CAP: u64 = reply::CONSOLE_BODY_CAP as u64;
    let Some(recorded) = event.body_file.as_deref().map(Path::new) else {
        return lane::Body::OldCore;
    };
    let id = event.reference.as_deref().unwrap_or("");
    let (action, noun) = match event.action.as_str() {
        action if action == tracked::Kind::Ask.action() => (action, "an ask"),
        _ => (reply::ACTION, "a reply"),
    };
    let in_messages = recorded.parent().and_then(Path::file_name) == Some("messages".as_ref());
    let name = recorded.file_name().and_then(|name| name.to_str());
    let Some(name) = name.filter(|name| in_messages && is_body_name(id, action, name)) else {
        return lane::Body::Refused(format!("not {noun} body in this session's messages"));
    };
    count_body_read();
    match store::read_capped_in(&dir.join("messages"), name, CAP) {
        Ok(SourceRead::Ready(bytes)) => match String::from_utf8(bytes) {
            Err(_) => lane::Body::NotUtf8,
            Ok(text) if action == reply::ACTION => lane::Body::Whole(text),
            Ok(text) => match envelope {
                Envelope::Human => tracked::uncompose_ask(&text, id),
                Envelope::Dispatcher => tracked::uncompose_relay(&text, id),
                Envelope::Either => tracked::uncompose_ask(&text, id)
                    .or_else(|| tracked::uncompose_relay(&text, id)),
            }
            .map_or_else(
                || lane::Body::Refused("not the envelope ae delivers an ask in".to_owned()),
                |whole| lane::Body::Whole(whole.to_owned()),
            ),
        },
        Ok(SourceRead::Absent) => lane::Body::Missing,
        Ok(SourceRead::Invalid(what)) => lane::Body::Refused(what),
        Ok(SourceRead::Unreadable(why)) => lane::Body::Refused(format!("unreadable ({why})")),
        Err(Oversized) => lane::Body::Oversized,
    }
}

/// The whole stored body of an ask or reply `event` of the session at `dir`,
/// read by the chat's own rule, or `None` where it shows the summary instead.
pub(crate) fn stored_body(dir: &Path, event: &Event) -> Option<String> {
    match body_for(dir, event) {
        lane::Body::Whole(text) => Some(text),
        _ => None,
    }
}

/// The body files [`body_for`] reads are counted by tests alone.
#[cfg(not(test))]
const fn count_body_read() {}

#[cfg(test)]
use chatperf_spec::count_body_read;

/// `<id>.<action>.<six lowercase hex>.txt` — the name `deliver::store_body`
/// publishes a request's ask or reply under.
fn is_body_name(id: &str, action: &str, name: &str) -> bool {
    body_nonce(id, action, name).is_some()
}

pub(crate) use crate::requests::{body_nonce, is_body_nonce};

/// The body nonce of the stored body `event` names.
pub(crate) fn stored_nonce(event: &Event) -> Option<&str> {
    let name = Path::new(event.body_file.as_deref()?)
        .file_name()?
        .to_str()?;
    body_nonce(event.reference.as_deref()?, &event.action, name)
}

/// `/close [id]`: one `cancel` for the console's own request `which`, or the
/// newest of its open asks in `session` when there is none, appended only when
/// the journal read under its lock holds that ask unanswered and unclosed. The
/// newest is chosen from that same read, so a reply landing meanwhile cannot
/// make it name an ask already closed.
///
/// # Errors
///
/// Why nothing was appended, by name.
pub fn close(dir: &Path, session: &str, which: Option<&str>) -> Result<Closed, String> {
    close_held(&mut Held::default(), dir, session, which)
}

pub(crate) fn close_held(
    held: &mut Held,
    dir: &Path,
    session: &str,
    which: Option<&str>,
) -> Result<Closed, String> {
    if let Some(id) = which.filter(|id| pauses(held, dir, id)) {
        submit::close_steer(dir, id)?;
        return Ok(Closed {
            id: id.to_owned(),
            summary: String::new(),
        });
    }
    let mut closed = None;
    let decided = store::open(dir).append_event_decided(|journal| -> Result<String, String> {
        let key = store::open(dir)
            .events_identity()
            .map(store::Identity::file_key);
        let events = snapshot_at(held, journal, key)?;
        let newest = lane::open_asks(&events, session).last().copied();
        let id = which
            .or(newest)
            .ok_or_else(|| "no open ask to close".to_owned())?;
        lane::may_close(&events, id)?;
        let asked = events.iter().rev().find(|event| {
            let ask = tracked::Kind::Ask.action();
            event.actor == tracked::CONSOLE_SINK
                && event.action == ask
                && event.reference.as_deref() == Some(id)
        });
        let summary = asked.and_then(|event| event.summary.clone());
        closed = Some(Closed {
            id: id.to_owned(),
            summary: summary.unwrap_or_default(),
        });
        let (now, summary) = (crate::time::Timestamp::now(), "closed from the console");
        let line = crate::state::event_line(now, tracked::CONSOLE_SINK, lane::CANCEL, id, summary);
        Ok(line)
    });
    decided.map_err(|why| why.to_string())??;
    closed.ok_or_else(|| "no ask was closed".to_owned())
}

/// Whether the journal at `dir` holds `id` as a paused busy steer of this
/// console. One it cannot read strictly says no: the close of an ask, which
/// reads it again under its lock, then names the reason.
fn pauses(held: &mut Held, dir: &Path, id: &str) -> bool {
    let read = snapshot_in(held, dir)
        .and_then(|events| steers_of(held, &events, tracked::SteerOrigin::Console));
    read.is_ok_and(|steers| {
        let state = steers.states.get(id);
        state.is_some_and(tracked::SteerState::pauses)
    })
}

/// End the pause of `id`, a message a window of this session showed paused: its
/// close is journaled while the journal still reads it paused. One that its own
/// verified ask or a withdrawal has settled since needs no row, and this close
/// was never meant for that ask, so it journals nothing.
///
/// # Errors
///
/// Why the pause still stands: the journal cannot be read strictly, holds a
/// damaged steer record of either origin, which may be one of `id`, or took no
/// row.
fn close_paused(held: &mut Held, dir: &Path, id: &str) -> Result<String, String> {
    let events = snapshot_in(held, dir)?;
    let own = steers_of(held, &events, tracked::SteerOrigin::Console)?;
    let web = steers_of(held, &events, tracked::SteerOrigin::Web)?;
    if own.damaged || web.damaged {
        return Err(DAMAGED_JOURNAL.to_owned());
    }
    let state = own.states.get(id);
    if !state.is_some_and(tracked::SteerState::pauses) {
        return Ok(format!(
            "{id} is no longer paused, so nothing was closed; /close {id} again closes its ask if that is open"
        ));
    }
    submit::close_steer(dir, id)?;
    let (id, summary) = (id.to_owned(), String::new());
    Ok(Closed { id, summary }.line())
}

/// Whether `event` is the marker a busy steer writes before its paste.
fn is_steer_marker(event: &Event) -> bool {
    event.actor == tracked::CONSOLE_SINK && event.action == tracked::STEER_INPUT_ACTION
}

/// The ask a `/close` withdrew: its request id and the summary its ask recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Closed {
    pub id: String,
    pub summary: String,
}

impl Closed {
    /// The notice naming it: the id and the first [`CLOSED_CHARS`] characters
    /// of its words, made inert; the id alone when it recorded none.
    #[must_use]
    pub fn line(&self) -> String {
        let head = excerpt(&self.summary);
        if head.is_empty() {
            return format!("closed {}", self.id);
        }
        format!("closed {}: {head}", self.id)
    }
}

/// The first [`CLOSED_CHARS`] characters of an ask's words, made inert and
/// on one line, `…` when cut; empty when it said nothing. What a close
/// quotes of the ask it withdrew, in its notice and in every app's lane.
pub(crate) fn excerpt(said: &str) -> String {
    let bare = said.strip_prefix(tracked::UNCONFIRMED_SUMMARY_PREFIX);
    let said = terminal_text(bare.unwrap_or(said)).replace(['\n', '\t'], " ");
    let head: String = said.chars().take(CLOSED_CHARS).collect();
    if head.trim().is_empty() {
        return String::new();
    }
    let more = said.chars().nth(CLOSED_CHARS).is_some();
    format!("{head}{}", if more { "…" } else { "" })
}

/// The most characters of an ask's words a close notice quotes.
pub(crate) const CLOSED_CHARS: usize = 80;

/// What a strict read says of a journal whose last line is unfinished.
pub(crate) const PARTIAL_RECORD: &str = "the journal ends in a partial record";

/// The journal as `/close` decides on it: every complete line an [`Event`],
/// or a refusal naming the first that is not — never a guess past it.
#[doc(hidden)]
pub fn snapshot(journal: SourceRead) -> Result<Vec<Event>, String> {
    let bytes = match journal {
        SourceRead::Ready(bytes) => bytes,
        SourceRead::Absent => Vec::new(),
        SourceRead::Invalid(what) => return Err(format!("the journal is {what}")),
        SourceRead::Unreadable(why) => return Err(format!("the journal is unreadable ({why})")),
    };
    count_strict(bytes.len());
    let text = String::from_utf8(bytes).map_err(|_| "the journal is not UTF-8".to_owned())?;
    if !text.is_empty() && !text.ends_with('\n') {
        return Err(PARTIAL_RECORD.to_owned());
    }
    let lines = text.lines().enumerate();
    lines
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(at, line)| {
            Event::parse_line(line)
                .map_err(|why| format!("journal line {} is not a record ({why})", at + 1))
        })
        .collect()
}

/// Strict differential entrypoint; the runtime supplies file identity too.
#[doc(hidden)]
pub fn snapshot_from(held: &mut Held, journal: SourceRead) -> Result<Vec<Event>, String> {
    snapshot_at(held, journal, held.key())
}

#[doc(hidden)]
pub fn snapshot_at(
    held: &mut Held,
    journal: SourceRead,
    key: Option<(u64, u64)>,
) -> Result<Vec<Event>, String> {
    let bytes = match journal {
        SourceRead::Ready(bytes) => bytes,
        SourceRead::Absent => Vec::new(),
        other => {
            *held = Held::default();
            return snapshot(other);
        }
    };
    // SourceRead already classified the node. An identity observation racing
    // that read can affect cost only: the exact bytes prove correctness.
    let start = held.strict_prefix(&bytes, key);
    let base = held.lines();
    let tail = &bytes[start..];
    count_strict(tail.len());
    let text = std::str::from_utf8(tail).map_err(|_| "the journal is not UTF-8".to_owned())?;
    if !text.is_empty() && !text.ends_with('\n') {
        return Err(PARTIAL_RECORD.to_owned());
    }
    let mut events = held.events();
    let mut origins = held.origins().to_vec();
    for (at, line) in text
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
    {
        let (event, origin) = Event::parse_line_with_origin(line)
            .map_err(|why| format!("journal line {} is not a record ({why})", base + at + 1))?;
        events.push(event);
        origins.push(origin);
    }
    held.keep_strict(bytes, events.clone(), origins);
    Ok(events)
}

fn snapshot_in(held: &mut Held, dir: &Path) -> Result<Vec<Event>, String> {
    let store = store::open(dir);
    let source = store.events_source();
    snapshot_at(
        held,
        source,
        store.events_identity().map(store::Identity::file_key),
    )
}

/// [`snapshot_in`] as a reader that holds no journal lock takes it: the
/// complete lines read strictly, and whether an unfinished one followed them.
/// A caller that needs a record to be absent refuses an unfinished journal.
fn complete_in(held: &mut Held, dir: &Path) -> Result<(Vec<Event>, bool), String> {
    let store = store::open(dir);
    let source = store.events_source();
    let unfinished = source.unterminated();
    let key = store.events_identity().map(store::Identity::file_key);
    Ok((snapshot_at(held, source.complete(), key)?, unfinished))
}

/// The busy steers of `origin` in the journal `held` last read strictly as
/// `events` ([`snapshot_at`]): each steer or ask row of
/// [`tracked::CONSOLE_SINK`], with the strict origin member the held parse
/// read from the same line, so no line is parsed again. A read whose origins
/// do not pair with its events is refused.
pub(crate) fn steers_of(
    held: &Held,
    events: &[Event],
    origin: tracked::SteerOrigin,
) -> Result<tracked::SteerStates, String> {
    let origins = held.origins();
    if origins.len() != events.len() {
        return Err("the journal read does not pair its records".to_owned());
    }
    let read = [
        tracked::STEER_INPUT_ACTION,
        tracked::STEER_WITHDRAWN_ACTION,
        tracked::STEER_CLOSED_ACTION,
        tracked::Kind::Ask.action(),
    ];
    let rows: Vec<_> = events
        .iter()
        .zip(origins)
        .filter(|(event, _)| {
            event.actor == tracked::CONSOLE_SINK && read.contains(&event.action.as_str())
        })
        .map(|(event, member)| (event.clone(), *member))
        .collect();
    Ok(tracked::steer_states(&rows, origin))
}

/// The console's own [`steers_of`] over a fresh strict read of `dir`'s journal
/// without its lock: an unfinished last line, which may be a marker, refuses.
pub(crate) fn steers_in(dir: &Path) -> Result<tracked::SteerStates, String> {
    let mut held = Held::default();
    let (events, unfinished) = complete_in(&mut held, dir)?;
    if unfinished {
        return Err(PARTIAL_RECORD.to_owned());
    }
    steers_of(&held, &events, tracked::SteerOrigin::Console)
}

/// The bytes a strict read hands its parser are counted by tests alone, in
/// the same tally as [`crate::events::EventLog::drain`]'s.
#[cfg(not(test))]
const fn count_strict(_: usize) {}
#[cfg(test)]
use crate::events::count_parsed as count_strict;

/// The session directory `name` records, or why there is none.
pub(crate) fn locate(root: &Path, name: &str) -> Option<PathBuf> {
    let roots = inventory::Roots::under(root);
    let scan = inventory::durable_meta_records(&roots);
    scan.records
        .iter()
        .find(|record| record.name == name)
        .map(|record| record.path.clone())
}

/// The canonical `session_id` the session's meta records, or empty.
pub(crate) fn recorded_uuid(dir: &Path) -> String {
    meta::read_bytes(dir)
        .map(|bytes| archive::canonical_uuid(&lifecycle::meta_value(&bytes, "session_id")))
        .unwrap_or_default()
}

/// How this chat is drawn: plain unless stdout is a terminal and the session's
/// look is drawn. Only then does it ask tmux — for the session's palette and
/// icons, and once for the viewer's clock zone.
fn dress(name: &str, seats: &[Seat], base: &link::Base) -> view::Style {
    let tty = stdout_is_terminal();
    let (look, zone) = look_of(name, tty);
    view::Style::resolve(tty, look, zone.as_deref(), lead_name(seats)).with_base(base.clone())
}

/// Whether turns fold: the keys that type `/more` come from a terminal and the
/// rows it would count go to one, so a redirected chat prints every turn whole.
fn folding(input_terminal: bool, output_terminal: bool) -> bool {
    input_terminal && output_terminal
}

/// Whether this chat's output is a terminal, the one place that asks.
fn stdout_is_terminal() -> bool {
    use std::io::IsTerminal as _;
    std::io::stdout().is_terminal()
}

/// Session `name`'s drawn look and the viewer's zone, asked of tmux only for
/// a terminal (`tty`) and the zone only for a look that is drawn: the ONE
/// reading the chat and `ae app` both dress by.
pub(crate) fn look_of(name: &str, tty: bool) -> (Option<theme::Look>, Option<String>) {
    let declared = doors::declared_server(crate::shape::current());
    let server = doors::launch_target(declared.as_ref());
    look_on(server.as_ref(), name, tty)
}

pub(crate) fn look_on(
    server: Option<&inventory::ServerId>,
    name: &str,
    tty: bool,
) -> (Option<theme::Look>, Option<String>) {
    let server = server.filter(|_| tty);
    let look = server.and_then(|server| transport::observe_look(server, name));
    let look =
        look.map(|read| theme::Look::read(&read.icons, &read.palette, &read.drawn, &read.motion));
    let zone = || server.and_then(|server| transport::observe_zone(server, name));
    let zone = view::Style::wanted(tty, look).then(zone).flatten();
    (look, zone)
}

/// The name of the seat in the `main` slot, whose rows wear the lead hue; empty
/// when no seat holds it.
fn lead_name(seats: &[Seat]) -> &str {
    seats
        .iter()
        .find(|seat| seat.slot == "main")
        .map_or("", |seat| seat.name.as_str())
}

/// `ae chat [session] [--follow] [--all]`.
///
/// # Errors
///
/// [`crate::error::Error::Io`] when `out` or `err` cannot be written.
pub fn run(
    tail: &[String],
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let args = match parse(tail) {
        Ok(args) => args,
        Err(usage) => {
            write!(err, "{}", terminal_text(&usage.render()))?;
            return Ok(crate::entry::EXIT_USAGE);
        }
    };
    let Some(root) = crate::doors::state_root(crate::shape::current()) else {
        writeln!(err, "ae: {}", crate::shape::NO_STATE_ROOT)?;
        return Ok(crate::EXIT_UNAVAILABLE);
    };
    let Some(name) = args.session.clone().or_else(crate::calling_session_name) else {
        writeln!(
            err,
            "ae chat: no session named and this pane is in none\n{USAGE}"
        )?;
        return Ok(crate::EXIT_UNAVAILABLE);
    };
    let Some(dir) = locate(&root, &name) else {
        writeln!(
            err,
            "{}",
            terminal_text(&format!("ae chat: no session named {name}"))
        )?;
        return Ok(crate::EXIT_UNAVAILABLE);
    };
    let mut console = Console::open(name, dir);
    let global = doors::config_file(crate::shape::current(), &root);
    console.relay_replies(crate::config::global_relay_replies(Some(&global)));
    if args.all {
        console.replies = Replies::All;
        console.relay_replies(RelayReplies::Shown);
    }
    let declared = doors::declared_server(crate::shape::current());
    console.proof = doors::launch_target(declared.as_ref());
    match console.seats() {
        Ok(seats) => {
            console.printed =
                view::Printed::styled(dress(&console.name, &seats, &console.link_base()));
            write!(out, "{}", console.printed.headline(&console.name, &seats))?;
        }
        Err(why) => {
            writeln!(
                err,
                "{}",
                terminal_text(&format!("ae chat: {}: {why}", console.name))
            )?;
            return Ok(crate::EXIT_UNAVAILABLE);
        }
    }
    let mut term = None;
    if args.input {
        match term::Term::start(&console, root) {
            Ok(started) => {
                term = args.follow.then_some(started);
                // A fold is read whole only through `/more` on a terminal: a
                // redirected chat prints every turn whole.
                console
                    .printed
                    .set_fold(folding(term.is_some(), stdout_is_terminal()));
            }
            Err(off) => write!(out, "{}", console.printed.style().dim(&off))?,
        }
    }
    let code = pump(&mut console, term.as_mut(), args.follow, out, err);
    if term.is_some() {
        let restored = write!(out, "{}", input::RESTORE).and_then(|()| out.flush());
        if let Ok(status) = code {
            crate::error::with_status(status, restored)?;
        }
    }
    code
}

/// The size in cells of the pane this chat draws in, asked of tmux through the
/// pane-size door; `None` when the console is neither dressed nor folding, is in
/// no tmux pane or tmux does not answer, and then its rows are not wrapped.
fn pane_size(printed: &view::Printed) -> Option<input::Size> {
    if !printed.dressed() && !printed.folds() {
        return None;
    }
    let declared = doors::declared_server(crate::shape::current());
    let server = doors::launch_target(declared.as_ref())?;
    let pane = doors::calling_pane_id()?;
    let size = transport::observe_pane_size(&server, &pane)?;
    Some(input::Size {
        width: size.width,
        height: size.height,
    })
}

/// Print each pass, and between passes take the terminal's input when there
/// is a `term`, until the console stops following.
fn pump(
    console: &mut Console,
    mut term: Option<&mut term::Term>,
    follow: bool,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let poll = std::time::Duration::from_secs(board::follow::POLL_SECS);
    let mut idle = toggle::IdleStamp::default();
    let mut next = std::time::Instant::now();
    loop {
        if std::time::Instant::now() >= next {
            console.waiting = term
                .as_deref()
                .map(term::Term::waiting_ids)
                .unwrap_or_default();
            if let Some(window) = term.as_deref_mut() {
                console.follow_pane(window);
            }
            let pass = console.pass().or_else(|why| {
                if term
                    .as_deref_mut()
                    .is_some_and(|window| console.follow_pane(window))
                {
                    console.pass()
                } else {
                    Err(why)
                }
            });
            let text = match pass {
                Ok(text) => text,
                Err(why) => {
                    let text = format!(
                        "ae chat: {}: {why} — this chat no longer follows it; reopen it with prefix h (or ae chat <session>)",
                        console.name
                    );
                    let settled = match term.as_deref_mut() {
                        Some(term) => {
                            write!(out, "{}{}", term.settle(), console.printed.flush_outcomes())
                                .and_then(|()| out.flush())
                        }
                        None => Ok(()),
                    };
                    writeln!(err, "{}", terminal_text(&text))?;
                    crate::error::with_status(crate::EXIT_UNAVAILABLE, settled)?;
                    return Ok(crate::EXIT_UNAVAILABLE);
                }
            };
            match term.as_deref_mut() {
                Some(term) => {
                    let effects = term.tick(console);
                    term.idle_stamp(&mut idle);
                    write!(out, "{}", term.paint(&text, &effects))?;
                }
                None => write!(out, "{text}")?,
            }
            out.flush()?;
            if !follow {
                return Ok(0);
            }
            next = std::time::Instant::now() + poll;
        }
        match term.as_deref_mut() {
            Some(term) => {
                if let Some(effects) = term.wait(console, next) {
                    term.idle_stamp(&mut idle);
                    write!(out, "{}", term.paint("", &effects))?;
                    out.flush()?;
                    term.warning_painted();
                }
                if term.leaving() {
                    term.close_window();
                    return Ok(0);
                }
            }
            None => std::thread::sleep(next.saturating_duration_since(std::time::Instant::now())),
        }
    }
}

#[cfg(test)]
#[path = "console/waiting_spec.rs"]
#[allow(
    clippy::unchecked_time_subtraction,
    reason = "the frozen chatq1 acceptance reads the instant one millisecond before a limit it built forward from its own clock"
)]
mod waiting_spec;

#[cfg(test)]
#[path = "console/queue_spec.rs"]
mod queue_spec;

#[cfg(test)]
#[path = "console/recovery_spec.rs"]
mod recovery_spec;

#[cfg(test)]
#[path = "console/queue_driver_spec.rs"]
mod queue_driver_spec;

#[cfg(test)]
#[path = "console/applink_chat_spec.rs"]
mod applink_chat_spec;

#[cfg(test)]
#[path = "console/appread_link_spec.rs"]
mod appread_link_spec;

#[cfg(test)]
#[path = "console/oldprompt_spec.rs"]
mod oldprompt_spec;

#[cfg(test)]
#[path = "console/input/pastehold_spec.rs"]
mod pastehold_spec;

#[cfg(test)]
#[path = "../../tests/it/longpaste_console_spec.rs"]
mod longpaste_spec;

#[cfg(test)]
#[path = "../../tests/it/chatperf_console_spec.rs"]
mod chatperf_spec;

#[cfg(test)]
#[path = "../../tests/it/chatperf_strict_spec.rs"]
mod chatperf_strict_spec;

#[cfg(test)]
#[path = "../../tests/it/chatperf_driver.rs"]
mod chatperf_driver;

#[cfg(test)]
pub(crate) mod tests {
    use super::{Console, Replies, lane::Body, view::Printed};
    use crate::events::Event;
    use crate::store::{SourcePresence, SourceRead, source_presence};
    use std::fs;
    use std::path::PathBuf;

    pub(super) const ID: &str = "0199c0de-aaaa-4890-abcd-ef0123456789";
    const REQ: &str = "ae-20260930T060000Z-0000abcd";

    /// A lead-pair session directory under a scratch that removes itself.
    pub(super) struct Rig(pub(super) PathBuf);

    impl Rig {
        pub(super) fn new(tag: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("ae-console-{}-{tag}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("s")).expect("a scratch dir");
            fs::write(root.join("s/meta"), format!("schema=2\nsession_id={ID}\nlayout=lead-pair\nseat.main=lead\nagent_bin.main=claude\nharness_session.main={ID}\nconfig_home.main={}\n", root.join("claude").display())).expect("meta");
            Self(root)
        }

        /// Built by the constructor, so a field a later slice adds takes its
        /// own default here too.
        pub(super) fn console(&self) -> Console {
            let mut console = Console::bound("s".to_owned(), self.0.join("s"), ID.to_owned());
            console.replies = Replies::Off;
            console.home = Some(self.0.clone());
            console
        }

        /// The lead's one-line transcript, its mtime `secs` after now.
        fn transcript(&self, words: &str, secs: u64) {
            let dir = self.0.join("claude/projects/w");
            fs::create_dir_all(&dir).expect("a project dir");
            let path = dir.join(format!("{ID}.jsonl"));
            let line = format!(
                r#"{{"type":"user","timestamp":"2026-09-30T06:00:00Z","message":{{"role":"user","content":"{words}"}}}}"#
            );
            fs::write(&path, line + "\n").expect("transcript");
            let later = std::time::SystemTime::now() + std::time::Duration::from_secs(secs);
            let file = fs::File::options().write(true).open(&path).expect("reopen");
            file.set_modified(later).expect("mtime");
        }

        fn journal(&self, lines: &[&str]) {
            fs::write(self.0.join("s/events.jsonl"), lines.join("\n") + "\n").expect("journal");
        }

        /// The text of the session's own file `name`.
        fn text(&self, name: &str) -> String {
            match crate::store::read_source(&self.0.join("s").join(name)) {
                SourceRead::Ready(bytes) => String::from_utf8(bytes).expect("text"),
                other => panic!("{name}: {other:?}"),
            }
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A reply to console request `REQ` naming `path` as its body.
    fn with_body(path: &str) -> Event {
        let line = format!(
            r#"{{"ts":"2026-09-30T06:01:00Z","actor":"lead","action":"reply","target":"console:local","ref":"{REQ}","body_file":"{path}"}}"#
        );
        Event::parse_line(&line).expect("a reply record")
    }

    #[test]
    fn a_chat_folds_only_with_a_terminal_both_ways() {
        let table = [(false, false), (false, true), (true, false), (true, true)];
        assert_eq!(
            table.map(|(i, o)| super::folding(i, o)),
            [false, false, false, true]
        );
    }

    #[test]
    fn an_ask_file_that_is_not_the_delivered_envelope_shows_its_summary_and_no_raw_frame() {
        let rig = Rig::new("bad-ask");
        let dir = rig.0.join("s");
        fs::create_dir_all(dir.join("messages")).expect("messages");
        let name = format!("{REQ}.ask.00000a.txt");
        let raw = "⟦ae:msg from human:chat⟧\nREQUEST x: half a frame\nno footer";
        fs::write(dir.join("messages").join(&name), raw).expect("a valid UTF-8 file");
        let record = format!(
            r#"{{"ts":"2026-09-30T06:00:00Z","actor":"console:local","action":"ask","target":"lead","ref":"{REQ}","body_file":"/x/messages/{name}","summary":"SUMMARY"}}"#
        );
        let ask = Event::parse_line(&record).expect("an ask record");
        let body = super::body_for(&dir, &ask);
        assert!(
            matches!(&body, Body::Refused(why) if why.contains("not the envelope")),
            "{body:?}"
        );
        let lane = super::lane::fold(
            "s",
            &[],
            &[ask],
            &crate::board::Observation::default(),
            0,
            &|e| super::body_for(&dir, e),
        );
        let shown = Printed::default().step(&lane, 0, true);
        assert_eq!(lane.items[0].body, "SUMMARY");
        assert!(
            lane.coverage
                .join(" ")
                .contains("ask to lead — body refused: not the envelope")
        );
        assert!(
            shown.contains("you → lead · body refused: not the envelope"),
            "{shown}"
        );
        assert!(
            !shown.contains("half a frame") && !shown.contains("⟦ae:msg"),
            "{shown}"
        );
    }

    #[test]
    fn a_console_reply_body_is_read_only_from_this_sessions_messages() {
        let rig = Rig::new("bodies");
        let dir = rig.0.join("s");
        let name = |hex: &str| format!("{REQ}.reply.{hex}.txt");
        let messages = dir.join("messages");
        fs::create_dir_all(&messages).expect("messages");
        fs::write(messages.join(name("00000a")), "whole ü\n  indented").expect("a body");
        fs::write(messages.join(name("00000b")), vec![b'x'; 65_537]).expect("a big body");
        fs::write(messages.join(name("00000c")), [0xff, 0xfe]).expect("bytes");
        fs::write(rig.0.join("outside"), "secret").expect("outside");
        std::os::unix::fs::symlink(rig.0.join("outside"), messages.join(name("00000d")))
            .expect("link");
        let body = |path: &str| super::body_for(&dir, &with_body(path));
        let at = |hex: &str| format!("/elsewhere/messages/{}", name(hex));
        // Read from THIS session's messages, never from the recorded directory,
        // wherever it is: a foreign `messages`, or one reached through `..`.
        let foreign = rig.0.join("foreign/messages");
        fs::create_dir_all(&foreign).expect("a foreign messages dir");
        fs::write(foreign.join(name("00000a")), "FOREIGN").expect("a foreign body");
        let whole = Body::Whole("whole ü\n  indented".to_owned());
        let foreign = format!("{}/{}", foreign.display(), name("00000a"));
        for path in [
            at("00000a"),
            foreign,
            format!("/x/../y/messages/{}", name("00000a")),
        ] {
            assert_eq!(body(&path), whole, "{path}");
        }
        assert_eq!(body(&at("00000b")), Body::Oversized);
        assert_eq!(body(&at("00000c")), Body::NotUtf8);
        assert_eq!(body(&at("00000d")), Body::Refused("a symlink".to_owned()));
        assert_eq!(body(&at("00000e")), Body::Missing);
        let refused = Body::Refused("not a reply body in this session's messages".to_owned());
        for path in [
            format!("{}/../outside", messages.display()),
            format!("/x/messages/../{}", name("00000a")),
            format!("/x/other/{}", name("00000a")),
            format!("/x/messages/{REQ}.ask.00000a.txt"),
            format!("/x/messages/{REQ}.reply.00000A.txt"),
            "/x/messages/other.reply.00000a.txt".to_owned(),
        ] {
            assert_eq!(body(&path), refused, "{path}");
        }
        fs::rename(&messages, dir.join("real")).expect("move");
        std::os::unix::fs::symlink(dir.join("real"), &messages).expect("linked messages");
        let linked = Body::Refused("its directory is a symlink".to_owned());
        assert_eq!(body(&at("00000a")), linked);
        let old = r#"{"ts":"2026-09-30T06:01:00Z","actor":"lead","action":"reply","ref":"r"}"#;
        let old = Event::parse_line(old).expect("an old-core reply");
        assert_eq!(super::body_for(&dir, &old), Body::OldCore);
    }

    #[test]
    fn a_pass_shows_an_admitted_answer_whole_from_its_stored_body() {
        let rig = Rig::new("answer");
        let file = rig.0.join(format!("s/messages/{REQ}.reply.0000aa.txt"));
        fs::create_dir_all(rig.0.join("s/messages")).expect("messages");
        fs::write(&file, "line one\nline two").expect("a body");
        let ask = format!(
            r#"{{"ts":"2026-09-30T06:00:00Z","actor":"console:local","action":"ask","target":"lead","ref":"{REQ}","target_slot":"main","target_session":"s","target_server":"/t","target_pane":"%1","target_session_uuid":"{ID}","summary":"q"}}"#
        );
        let answer = format!(
            r#"{{"ts":"2026-09-30T06:01:00Z","actor":"lead","action":"reply","target":"console:local","ref":"{REQ}","actor_slot":"main","actor_session":"s","caller_server":"/t","caller_pane":"%1","caller_session_uuid":"{ID}","body_file":"{}","summary":"line one line two"}}"#,
            file.display()
        );
        rig.journal(&[&ask, &answer]);
        let shown = rig.console().pass().expect("a pass");
        let whole = "lead answers\n  line one\n  line two";
        assert!(shown.contains(whole), "{shown}");
    }

    /// The marker a busy steer of `REQ` writes before its paste.
    fn steer_marker() -> String {
        format!(
            r#"{{"ts":"2026-09-30T06:00:00Z","actor":"console:local","action":"steer-input","ref":"{REQ}","summary":"steer aabb0001 {}"}}"#,
            "a".repeat(64)
        )
    }

    /// The console's verified ask `id`.
    fn verified_ask(id: &str) -> String {
        format!(
            r#"{{"ts":"2026-09-30T06:05:00Z","actor":"console:local","action":"ask","target":"lead","ref":"{id}","target_slot":"main","target_session":"s","target_server":"/t","target_pane":"%1","target_session_uuid":"{ID}","summary":"q"}}"#
        )
    }

    /// One read of `console`: its lane's last item, how many paused rows it
    /// has, and what its coverage says of interrupted sends.
    fn steers_read(console: &mut Console) -> (Option<String>, usize, String) {
        let lane = console.read().expect("a read").lane;
        let paused = |item: &&super::lane::Item| matches!(item.kind, super::Kind::Paused { .. });
        let gap = lane
            .coverage
            .iter()
            .find(|gap| gap.starts_with("interrupted sends"));
        (
            lane.items.last().map(|item| item.body.clone()),
            lane.items.iter().filter(paused).count(),
            gap.cloned().unwrap_or_default(),
        )
    }

    /// A running send holds the admission from its marker to its receipt, so a
    /// marker is an interrupted send only while that lock is free. A row already
    /// shown stays while another act holds it, until its own ask settles it, and
    /// an id the window's queue shows gets no second row.
    #[test]
    fn an_unsettled_marker_is_a_pause_only_while_no_act_holds_the_admission() {
        let rig = Rig::new("steer-admission");
        let (marker, other) = (steer_marker(), verified_ask("ae-20260930T060400Z-0000dcba"));
        rig.journal(&[&marker, &other]);
        let mut console = rig.console();
        let store = crate::store::open(&rig.0.join("s"));
        let sending = store.console_admission_now().expect("a send's admission");
        let (_, rows, gap) = steers_read(&mut console);
        assert_eq!((rows, gap.as_str()), (0, ""), "a send in progress");
        drop(sending);
        let words = format!(
            "paused: the message may have landed in lead's running turn (steered), so it is not resent — check lead; /close {REQ}"
        );
        let shown = (Some(words), 1, String::new());
        assert_eq!(steers_read(&mut console), shown, "last, below a later ask");
        let act = store.console_admission_now().expect("another act");
        assert_eq!(steers_read(&mut console), shown, "one already shown stays");
        let proven = console.paused.clone();
        let again = marker.replace("06:00:00Z", "06:01:00Z");
        let second = marker.replace(REQ, "ae-20260930T060200Z-0000beef");
        rig.journal(&[&marker, &other, &again, &second]);
        assert_eq!(steers_read(&mut console), shown);
        assert_eq!(console.paused, proven, "kept as it was proved, none added");
        rig.journal(&[&marker, &other]);
        console.waiting.insert(REQ.to_owned());
        assert_eq!(steers_read(&mut console).1, 0, "the queue shows it");
        console.waiting.clear();
        assert_eq!(steers_read(&mut console), shown);
        rig.journal(&[&marker, &other, &verified_ask(REQ)]);
        assert_eq!(steers_read(&mut console).1, 0, "its own ask settles it");
        drop(act);
        assert_eq!(steers_read(&mut console).1, 0);
    }

    /// A journal whose steers are all settled asks for no lock, whatever its
    /// last line holds. An unfinished line, a marker that names no id and a line
    /// no strict read takes are each named.
    #[test]
    fn a_settled_steer_asks_for_no_admission_and_damage_is_named() {
        let rig = Rig::new("steer-coverage");
        let mut console = rig.console();
        let mut read = |text: &str| {
            fs::write(rig.0.join("s/events.jsonl"), text).expect("journal");
            let (_, rows, gap) = steers_read(&mut console);
            (rows, gap)
        };
        let marker = steer_marker();
        let closed = marker.replace("steer-input", "steer-closed");
        let settled = format!("{marker}\n{closed}\n");
        let damaged = "interrupted sends — some may be missing: the journal holds a damaged or unfinished record";
        assert_eq!(read(&settled), (0, String::new()));
        assert_eq!(read(&format!("{settled}{{\"ts\"")), (0, damaged.to_owned()));
        let nameless = marker.replace(&format!(r#""ref":"{REQ}","#), "");
        assert_ne!(nameless, marker);
        assert_eq!(read(&format!("{nameless}\n")), (0, damaged.to_owned()));
        let lock = || source_presence(&rig.0.join("s/.console-admission.lock"));
        assert_eq!(lock(), SourcePresence::Absent, "no unsettled marker");
        assert_eq!(read(&format!("{marker}\n")), (1, String::new()));
        assert_eq!(lock(), SourcePresence::Regular, "an unsettled one asks");
        let (rows, gap) = read(&format!("{marker}\nnot a record\n"));
        assert_eq!(rows, 1, "what was shown stands");
        assert!(
            gap.starts_with("interrupted sends — not shown: journal line 2"),
            "{gap}"
        );
    }

    /// Each id has one row, in the order of the newest markers, however often the
    /// journal is read.
    #[test]
    fn an_interrupted_steer_has_one_row_at_its_newest_marker() {
        let rig = Rig::new("steer-newest");
        let first = steer_marker();
        let second = first.replace(REQ, "ae-20260930T060200Z-0000beef");
        rig.journal(&[&first, &second, &first]);
        let mut console = rig.console();
        assert_eq!(steers_read(&mut console).1, 2);
        assert_eq!(
            steers_read(&mut console).1,
            2,
            "no second row by a new read"
        );
        let ids: Vec<_> = console.paused.iter().map(|row| row.kind.clone()).collect();
        let row = |id: &str| super::Kind::Paused { id: id.to_owned() };
        assert_eq!(ids, [row("ae-20260930T060200Z-0000beef"), row(REQ)]);
    }

    /// The close of one shown pause takes its own row only: another one stays,
    /// also while an act that holds the admission lets no row be built again.
    #[test]
    fn a_close_of_a_shown_pause_leaves_every_other_row() {
        let rig = Rig::new("steer-close-other");
        let other = "ae-20260930T060200Z-0000beef";
        let first = steer_marker();
        rig.journal(&[&first, &first.replace(REQ, other)]);
        let mut console = rig.console();
        assert_eq!(steers_read(&mut console).1, 2);
        let closed = console.close_typed(Some(REQ), |_| Ok(()));
        assert_eq!(closed, Ok(format!("closed {REQ}")));
        let store = crate::store::open(&rig.0.join("s"));
        let act = store.console_admission_now().expect("another act");
        assert_eq!(steers_read(&mut console).1, 1, "the other one stays");
        let left: Vec<_> = console.paused.iter().map(|row| row.kind.clone()).collect();
        assert_eq!(
            left,
            [super::Kind::Paused {
                id: other.to_owned()
            }]
        );
        drop(act);
    }

    /// A journal without one whole marker proves that nothing is interrupted only
    /// when nothing in it is damaged: what was shown stands, and the lane names
    /// the gap. One that nothing was shown of names it in the orchestrator's
    /// session alone, because no other seat is ever steered.
    #[test]
    fn a_damaged_or_unreadable_journal_is_no_proof_that_nothing_is_interrupted() {
        let gap = |why: &str| format!("interrupted sends — some may be missing: {why}");
        let damaged = gap("the journal holds a damaged or unfinished record");
        let unread = gap("the journal is unreadable");
        let marker = steer_marker();
        let torn = marker.trim_end_matches('}');
        let journals = [
            (Some(format!("{torn}\n")), &damaged),
            (Some(torn.to_owned()), &damaged),
            (None, &unread),
        ];
        for (at, (journal, gap)) in journals.into_iter().enumerate() {
            let rig = Rig::new(&format!("steer-blind-{at}"));
            let path = rig.0.join("s/events.jsonl");
            rig.journal(&[&marker]);
            let mut showed = rig.console();
            let (row, rows, _) = steers_read(&mut showed);
            assert_eq!(rows, 1);
            if let Some(text) = &journal {
                fs::write(&path, text).expect("a damaged journal");
            } else {
                fs::remove_file(&path).expect("remove");
                fs::create_dir(&path).expect("a directory where the journal was");
            }
            assert_eq!(steers_read(&mut showed), (row, 1, gap.clone()), "{at}");
            let (_, rows, said) = steers_read(&mut rig.console());
            assert_eq!((rows, said.as_str()), (0, ""), "{at}: never steered");
            let seat = rig.text("meta") + "meta_agent=true\n";
            fs::write(rig.0.join("s/meta"), seat).expect("the orchestrator's meta");
            let (_, rows, said) = steers_read(&mut rig.console());
            assert_eq!((rows, &said), (0, gap), "{at}: the orchestrator's");
            if journal.is_none() {
                fs::remove_dir(&path).expect("restore");
            }
            rig.journal(&[&verified_ask("ae-20260930T060400Z-0000dcba")]);
            let (_, rows, said) = steers_read(&mut showed);
            assert_eq!((rows, said.as_str()), (0, ""), "{at}: a whole journal");
        }
    }

    /// `/close <id>` of a message this chat showed paused ends the pause and
    /// nothing else. While the journal reads it paused its close is journaled.
    /// Once its ask or a withdrawal settled it, seen by a read or not, the close
    /// journals nothing, and only the next one closes the ask.
    #[test]
    fn a_close_of_a_shown_pause_never_withdraws_the_ask_that_settled_it() {
        let rig = Rig::new("steer-close-row");
        let actions = || -> Vec<String> {
            let journal = rig.text("events.jsonl");
            let events = journal.lines().map(Event::parse_line);
            let action = |event: Result<Event, _>| event.expect("a record").action;
            events.map(action).collect()
        };
        let typed = |console: &mut Console, which| console.close_typed(which, |_| Ok(()));
        let (marker, ask) = (steer_marker(), verified_ask(REQ));
        let showed = || {
            rig.journal(&[&marker]);
            let mut console = rig.console();
            assert_eq!(steers_read(&mut console).1, 1);
            console
        };
        let mut console = showed();
        let bare = typed(&mut console, None).expect_err("a bare close takes no pause");
        assert!(bare.contains("no open ask"), "{bare}");
        assert_eq!(typed(&mut console, Some(REQ)), Ok(format!("closed {REQ}")));
        assert_eq!(actions(), ["steer-input", "steer-closed"]);
        assert_eq!(steers_read(&mut console).1, 0);
        for seen in [false, true] {
            let mut console = showed();
            rig.journal(&[&marker, &ask]);
            if seen {
                assert_eq!(steers_read(&mut console).1, 0);
            }
            let said = typed(&mut console, Some(REQ)).expect("the pause ended");
            assert!(said.contains("nothing was closed"), "{said}");
            assert_eq!(actions(), ["steer-input", "ask"], "seen: {seen}");
            typed(&mut console, Some(REQ)).expect("the next close is the ask's");
            assert_eq!(actions(), ["steer-input", "ask", super::lane::CANCEL]);
        }
        let mut console = showed();
        let withdrawn = marker
            .replace("steer-input", "steer-withdrawn")
            .replace(&format!(" {}", "a".repeat(64)), "");
        rig.journal(&[&marker, &withdrawn]);
        let said = typed(&mut console, Some(REQ)).expect("the pause ended");
        assert!(said.contains("nothing was closed"), "{said}");
        assert_eq!(actions(), ["steer-input", "steer-withdrawn"]);
    }

    /// A journal with a line that is no record, or with a steer marker of either
    /// origin that names no id, cannot settle a shown pause: its close refuses
    /// and stays the pause's, also after a verified ask, until the journal is
    /// whole again.
    #[test]
    fn a_damaged_journal_never_ends_the_close_of_a_shown_pause() {
        let rig = Rig::new("steer-close-damage");
        let journal = || rig.text("events.jsonl");
        let (marker, ask) = (steer_marker(), verified_ask(REQ));
        let nameless = marker.replace(&format!(r#""ref":"{REQ}","#), "");
        let web = nameless.replace(r#""summary""#, r#""origin":"web:local","summary""#);
        assert!(nameless != marker && web != nameless);
        let kinds = [
            ("no record", "not a record"),
            ("console", nameless.as_str()),
            ("web", web.as_str()),
        ];
        let seen = kinds.map(|(kind, damage)| {
            rig.journal(&[&marker]);
            let mut console = rig.console();
            assert_eq!(steers_read(&mut console).1, 1);
            rig.journal(&[&marker, &ask, damage]);
            let before = journal();
            let mut close = || console.close_typed(Some(REQ), |_| Ok(()));
            let refused = [close().is_err(), close().is_err()];
            let silent = journal() == before;
            rig.journal(&[&marker, &ask]);
            let whole = journal();
            let ended = close().is_ok_and(|said| said.contains("nothing was closed"));
            (kind, refused, silent, ended && journal() == whole)
        });
        let kept = |kind| (kind, [true, true], true, true);
        assert_eq!(seen, ["no record", "console", "web"].map(kept));
    }

    /// `/close <id>` from a console that showed no pause: an id that still pauses
    /// gets its steer's close, any other the ask's.
    #[test]
    fn a_close_of_an_id_no_lane_showed_paused_is_the_ordinary_one() {
        let rig = Rig::new("steer-close-id");
        let dir = rig.0.join("s");
        let last = || {
            let journal = rig.text("events.jsonl");
            let last = journal.lines().next_back().map(Event::parse_line);
            last.expect("a line").expect("a record").action
        };
        rig.journal(&[&steer_marker()]);
        super::close(&dir, "s", Some(REQ)).expect("the steer closes");
        assert_eq!(last(), "steer-closed");
        rig.journal(&[&steer_marker(), &verified_ask(REQ)]);
        super::close(&dir, "s", Some(REQ)).expect("its ask closes");
        assert_eq!(last(), super::lane::CANCEL);
    }

    /// The close notice quotes the ask's recorded words without the unconfirmed
    /// tag, inert and cut at 80 characters; an ask that recorded none names its id.
    #[test]
    fn a_close_notice_names_the_ask_by_its_first_words() {
        let line = |summary: &str| {
            let id = "ae-1".to_owned();
            super::Closed {
                id,
                summary: summary.to_owned(),
            }
            .line()
        };
        assert_eq!(line(""), "closed ae-1");
        assert_eq!(line("[unconfirmed] fix it"), "closed ae-1: fix it");
        assert!(!line("a\x1b[31mb").contains('\x1b'), "made inert");
        let (exact, long) = ("w".repeat(80), "w".repeat(81));
        assert_eq!(line(&exact), format!("closed ae-1: {exact}"));
        assert_eq!(line(&long), format!("closed ae-1: {exact}…"));
    }

    /// `/close` appends one console `cancel` only to an open console ask of
    /// THIS journal; any refusal, a journal it cannot read whole included,
    /// leaves every journal byte-identical.
    #[test]
    fn a_close_withdraws_only_an_open_console_ask_of_this_journal() {
        let rig = Rig::new("close");
        let (dir, other) = (rig.0.join("s"), rig.0.join("t"));
        let journal = |dir: &PathBuf| crate::store::open(dir).container();
        let ask = format!(
            r#"{{"ts":"2026-09-30T06:00:00Z","actor":"console:local","action":"ask","target":"lead","ref":"{REQ}","target_slot":"main","target_session":"s","target_server":"/t","target_pane":"%1","target_session_uuid":"{ID}"}}"#
        );
        let answer = format!(
            r#"{{"ts":"2026-09-30T06:01:00Z","actor":"lead","action":"reply","target":"console:local","ref":"{REQ}","actor_slot":"main","actor_session":"s","caller_server":"/t","caller_pane":"%1","caller_session_uuid":"{ID}"}}"#
        );
        fs::create_dir_all(&other).expect("another session");
        fs::write(other.join("events.jsonl"), format!("{ask}\n")).expect("its journal");
        rig.journal(&[&ask]);
        let named = super::close(&dir, "s", Some(REQ));
        assert_eq!(
            named,
            Ok(super::Closed {
                id: REQ.to_owned(),
                summary: String::new()
            })
        );
        let closed = journal(&dir);
        let cancel = format!(r#""actor":"console:local","action":"cancel","ref":"{REQ}","#);
        assert!(
            String::from_utf8_lossy(&closed)
                .lines()
                .last()
                .is_some_and(|l| l.contains(&cancel))
        );
        let states = crate::requests::states(&closed);
        assert_eq!(states.len(), 1, "{states:?}");
        assert_eq!(states[0].status, crate::requests::Status::Cancelled);
        for (bytes, why) in [
            (closed, "that ask is already closed".to_owned()),
            (
                format!("{WORK}\n\n").into(),
                "no chat ask with that id in this journal".to_owned(),
            ),
            (
                format!("{ask}\n{answer}\n").into(),
                "that ask is already answered".to_owned(),
            ),
            (
                format!("{ask}\n{{not json\n").into(),
                "journal line 2 is not a record".to_owned(),
            ),
            (
                format!("{ask}\n{{\"ts\"").into(),
                "the journal ends in a partial record".to_owned(),
            ),
            (
                b"{}\n\xff\n".to_vec(),
                "the journal is not UTF-8".to_owned(),
            ),
        ] {
            fs::write(dir.join("events.jsonl"), &bytes).expect("a journal");
            let result = super::close(&dir, "s", Some(REQ));
            assert!(
                result.as_ref().is_err_and(|got| got.starts_with(&why)),
                "{result:?}"
            );
            assert_eq!(journal(&dir), bytes, "a refusal writes nothing");
        }
        assert_eq!(
            journal(&other),
            format!("{ask}\n").as_bytes(),
            "never another session's"
        );
        let refless =
            b"{\"ts\":\"2026-09-30T06:00:00Z\",\"actor\":\"console:local\",\"action\":\"ask\"}\n";
        fs::write(dir.join("events.jsonl"), refless).expect("a journal");
        assert!(
            super::close(&dir, "s", Some("")).is_err(),
            "a close needs an id"
        );
        assert_eq!(journal(&dir), refless, "and writes nothing");
        fs::rename(dir.join("events.jsonl"), rig.0.join("real")).expect("move");
        std::os::unix::fs::symlink(rig.0.join("real"), dir.join("events.jsonl")).expect("link");
        let linked = Err("the journal is a symlink".to_owned());
        assert_eq!(super::close(&dir, "s", Some(REQ)), linked);
    }

    /// Record a predecessor of the lead's that has no transcript, and a
    /// `colead` with none either, when `colead` holds.
    fn missing(rig: &Rig, colead: bool) {
        let bytes = crate::meta::read_bytes(&rig.0.join("s")).expect("meta");
        let text = String::from_utf8(bytes).expect("utf-8 meta");
        let prior = "harness_session_prior.main=claude:0199c0de-bbbb-4890-abcd-ef0123456789\n";
        let colead = if colead {
            let store = rig.0.join("claude");
            format!(
                "seat.worker.0=colead\nagent_bin.worker.0=claude\nharness_session.worker.0=0199c0de-cccc-4890-abcd-ef0123456789\nconfig_home.worker.0={}\n",
                store.display()
            )
        } else {
            String::new()
        };
        fs::write(rig.0.join("s/meta"), format!("{text}{prior}{colead}")).expect("meta");
    }

    /// R1: the journal stage reads no transcript byte — an unreadable current
    /// transcript is first named by the current stage — and with no
    /// predecessor recorded that stage completes the read.
    #[test]
    fn the_journal_stage_reads_no_transcript_and_no_predecessor_settles_at_current() {
        use std::os::unix::fs::PermissionsExt as _;
        let rig = Rig::new("staged-current");
        rig.journal(&[SAY_A]);
        rig.transcript("current", 0);
        let path = rig.0.join(format!("claude/projects/w/{ID}.jsonl"));
        let mode = |bits| fs::set_permissions(&path, fs::Permissions::from_mode(bits));
        mode(0o000).expect("unreadable");
        let mut console = Console {
            standing: true,
            ..rig.console()
        };
        let mut records = |dir: &std::path::Path| crate::session::RecordSnapshot::read(dir);
        let every = super::Reach::Every;
        let journal = console.read_staged(every, &mut records).expect("journal");
        let current = console.read_staged(every, &mut records).expect("current");
        mode(0o600).expect("readable");
        let journal_gaps = ["pane turns — loading: the current conversations"];
        assert_eq!(journal.lane.coverage, journal_gaps);
        assert_eq!(current.lane.coverage, ["s:lead — transcript unreadable"]);
        assert!(current.settled && !console.staging(every));
    }

    /// A standing view's whole read after its journal stage reads both
    /// transcript stages in one pass.
    #[test]
    fn a_whole_read_after_the_journal_stage_reads_every_stage_at_once() {
        let rig = Rig::new("staged-whole");
        rig.journal(&[SAY_A]);
        rig.transcript("current", 0);
        missing(&rig, false);
        let mut console = Console {
            standing: true,
            ..rig.console()
        };
        let mut records = |dir: &std::path::Path| crate::session::RecordSnapshot::read(dir);
        let every = super::Reach::Every;
        console.read_staged(every, &mut records).expect("journal");
        let whole = console.read().expect("whole");
        assert!(whole.settled && !console.staging(every));
        assert_eq!(
            whole.lane.coverage,
            ["s:lead — predecessor 1: transcript not found"]
        );
        assert!(whole.lane.items.iter().any(|item| item.body == "current"));
    }

    /// The chat's whole read keeps the board's one-pass order: a seat's
    /// predecessors' gaps before the next seat's.
    #[test]
    fn the_chat_names_each_seats_gaps_in_the_boards_one_pass_order() {
        let rig = Rig::new("chat-order");
        rig.journal(&[]);
        rig.transcript("current", 0);
        missing(&rig, true);
        let read = rig.console().read().expect("chat read");
        assert_eq!(
            read.lane.coverage,
            [
                "s:lead — predecessor 1: transcript not found",
                "s:colead — transcript not found"
            ]
        );
    }

    const ASK: &str = r#"{"ts":"2026-09-30T06:00:00Z","actor":"lead","action":"state","ref":"waiting-user","summary":"ship it?"}"#;
    const SAY_A: &str =
        r#"{"ts":"2026-09-30T06:01:00Z","actor":"lead","action":"chat","summary":"aaaa"}"#;
    const SAY_B: &str =
        r#"{"ts":"2026-09-30T06:01:00Z","actor":"lead","action":"chat","summary":"bbbb"}"#;
    const WORK: &str = r#"{"ts":"2026-09-30T06:02:00Z","actor":"lead","action":"state","ref":"working","summary":"go"}"#;

    #[test]
    fn a_replaced_same_size_journal_shows_its_new_record_and_a_cleared_card_closes() {
        let rig = Rig::new("journal");
        let mut console = rig.console();
        rig.journal(&[ASK, SAY_A]);
        let first = console.pass().expect("first pass");
        assert!(
            first.contains("DECISION lead") && first.contains("aaaa"),
            "{first}"
        );
        assert_eq!(console.pass().expect("quiet"), "");
        assert_eq!(SAY_A.len(), SAY_B.len());
        rig.journal(&[ASK, SAY_B]);
        let swapped = console.pass().expect("replaced");
        assert!(
            swapped.contains("bbbb") && !swapped.contains("aaaa"),
            "{swapped}"
        );
        rig.journal(&[ASK, SAY_B, WORK]);
        let closed = console.pass().expect("answered");
        assert!(
            closed.contains("-- closed: DECISION lead · waiting-user"),
            "{closed}"
        );
    }

    #[test]
    fn a_same_size_rewrite_of_a_transcript_prints_its_new_words_on_the_next_pass() {
        let rig = Rig::new("rewrite");
        let mut console = rig.console();
        rig.transcript("aaaa", 0);
        let first = console.pass().expect("first pass");
        assert!(first.contains("aaaa"), "{first}");
        rig.transcript("bbbb", 2);
        let second = console.pass().expect("rewritten");
        assert!(
            second.contains("bbbb") && second.contains("rescanned"),
            "{second}"
        );
    }

    /// Console ask `n`: its own request id and words.
    fn asked(n: u8, words: &str) -> String {
        format!(
            r#"{{"ts":"2026-09-30T06:0{n}:00Z","actor":"console:local","action":"ask","target":"lead","ref":"ae-20260930T06000{n}Z-0000abcd","summary":"{words}"}}"#
        )
    }

    const REWRITTEN: &str = "-- journal rewritten";

    #[test]
    fn a_journal_trimmed_at_its_head_is_named_and_hides_no_newer_console_row() {
        let (rig, three) = (Rig::new("trimmed"), asked(3, "charlie"));
        let mut console = rig.console();
        rig.journal(&[&asked(1, "alpha"), &asked(2, "bravo"), &three]);
        assert!(console.pass().expect("first").contains("charlie"));
        rig.journal(&[&three, &asked(4, "delta")]);
        let got = console.pass().expect("trimmed");
        let notice = format!("{REWRITTEN} (3 records before, 2 now)");
        assert!(got.contains(&notice) && got.contains("delta"), "{got}");
        assert!(!got.contains("alpha"), "{got}");
        let quiet = console.pass().expect("unchanged");
        assert_eq!(quiet, "", "one notice per rewrite");
    }

    #[test]
    fn a_rewritten_head_is_named_even_across_an_unreadable_read() {
        let (rig, two) = (Rig::new("head"), asked(2, "bravo"));
        let mut console = rig.console();
        rig.journal(&[&asked(1, "alpha"), &two]);
        assert!(console.pass().expect("first").contains("alpha"));
        rig.journal(&[&asked(5, "echo"), &two]);
        let got = console.pass().expect("swapped");
        assert!(got.contains(REWRITTEN) && got.contains("echo"), "{got}");
        let path = rig.0.join("s/events.jsonl");
        fs::remove_file(&path).expect("remove");
        fs::create_dir(&path).expect("a directory where the journal was");
        assert!(!console.pass().expect("unreadable").contains(REWRITTEN));
        fs::remove_dir(&path).expect("restore");
        rig.journal(&[&asked(6, "foxtrot"), &two]);
        let got = console.pass().expect("rewritten while unread");
        assert!(got.contains(REWRITTEN) && got.contains("foxtrot"), "{got}");
    }

    #[test]
    fn a_transiently_unreadable_journal_neither_closes_a_card_nor_reprints_it() {
        let rig = Rig::new("unreadable");
        let mut console = rig.console();
        rig.journal(&[ASK]);
        assert!(console.pass().expect("first").contains("DECISION lead"));
        let path = rig.0.join("s/events.jsonl");
        fs::remove_file(&path).expect("remove");
        fs::create_dir(&path).expect("a directory where the journal was");
        let blind = console.pass().expect("unreadable");
        assert!(
            blind.contains("journal — unreadable") && !blind.contains("closed"),
            "{blind}"
        );
        fs::remove_dir(&path).expect("restore");
        rig.journal(&[ASK]);
        assert_eq!(console.pass().expect("recovered"), "");
    }

    /// A following console sleeps its poll out between passes: the deadline
    /// it waits for is ahead of it, never behind.
    #[test]
    fn a_following_console_waits_its_poll_out_before_it_passes_again() {
        use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
        use std::time::{Duration, Instant};
        struct Flushes(Sender<Instant>);
        impl std::io::Write for Flushes {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                let gone = |_| std::io::ErrorKind::BrokenPipe.into();
                self.0.send(Instant::now()).map_err(gone)
            }
        }
        let rig = Rig::new("cadence");
        let (mut console, (send, flushed)) = (rig.console(), channel());
        let pump = std::thread::spawn(move || {
            let (out, err) = (&mut Flushes(send), &mut std::io::sink());
            super::pump(&mut console, None, true, out, err)
        });
        let first = flushed
            .recv_timeout(Duration::from_secs(30))
            .expect("a first pass");
        let again = flushed.recv_timeout(Duration::from_secs(1));
        assert_eq!(
            again,
            Err(RecvTimeoutError::Timeout),
            "a pass inside the poll"
        );
        fs::write(rig.0.join("s/meta"), "schema=2\n").expect("the session ends");
        let code = pump.join().expect("the pump returns").expect("its writes");
        assert_eq!(code, crate::EXIT_UNAVAILABLE);
        let poll = Duration::from_secs(super::board::follow::POLL_SECS);
        assert!(
            first.elapsed() >= poll,
            "the next pass waited the whole poll"
        );
    }

    #[test]
    fn a_console_stops_when_its_session_is_replaced_renamed_or_gone() {
        let rig = Rig::new("bound");
        let mut console = rig.console();
        assert!(console.pass().is_ok());
        let other =
            "session_id=0199c0de-bbbb-4890-abcd-ef0123456789\nlayout=lead-pair\nseat.main=lead\n";
        fs::write(rig.0.join("s/meta"), format!("schema=2\n{other}")).expect("replaced");
        assert!(
            console.pass().is_err(),
            "a new session id is not this session"
        );
        fs::remove_dir_all(rig.0.join("s")).expect("gone");
        assert!(
            console.pass().is_err(),
            "a missing directory is not this session"
        );
    }

    /// The whole argv grammar: every flag arm, the one-session guard and the
    /// unknown-flag arm, each with the token a refusal names.
    #[test]
    fn the_argv_grammar_accepts_flags_and_one_session_in_any_order_and_names_a_refusal() {
        let args = |session: Option<&str>, follow, all| {
            Ok(super::Args {
                session: session.map(str::to_owned),
                follow,
                all,
                input: false,
            })
        };
        let refused = |token: &str| Err(super::Usage(Some(token.to_owned())));
        let input = Ok(super::Args {
            input: true,
            ..super::Args::default()
        });
        let cases: [(&[&str], Result<super::Args, super::Usage>); 13] = [
            (&["--input"], input),
            (&[], args(None, false, false)),
            (&["s"], args(Some("s"), false, false)),
            (&["--follow"], args(None, true, false)),
            (&["--all"], args(None, false, true)),
            (&["s", "--follow", "--all"], args(Some("s"), true, true)),
            (&["--all", "--follow", "s"], args(Some("s"), true, true)),
            (&["--follow", "s", "--all"], args(Some("s"), true, true)),
            (&["--frob"], refused("--frob")),
            (&["-"], refused("-")),
            (&["s", "--frob"], refused("--frob")),
            (&["s", "t"], refused("t")),
            (&["--follow", "s", "t", "--all"], refused("t")),
        ];
        for (words, want) in cases {
            let words: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
            assert_eq!(super::parse(&words), want, "{words:?}");
        }
    }

    #[test]
    fn the_lead_hue_belongs_to_the_main_slot_whatever_order_the_seats_come_in() {
        let seat = |slot: &str, name: &str| super::Seat {
            slot: slot.to_owned(),
            name: name.to_owned(),
            profile: None,
        };
        let pair = [seat("worker.0", "colead"), seat("main", "lead")];
        assert_eq!(super::lead_name(&pair), "lead");
        assert_eq!(super::lead_name(&pair[..1]), "");
        assert_eq!(super::lead_name(&[]), "");
    }

    /// B3-F2: a redrawn lane carries the standing gaps of the CURRENT roster,
    /// in roster order, then this read's own (a rescan) once each; a held
    /// reason of an actor the roster no longer names is gone.
    #[test]
    fn a_redrawn_lane_unions_the_standing_gaps_of_the_current_roster_in_its_order() {
        let gap = |actor: &str, reason: &str| crate::board::Coverage {
            actor: actor.to_owned(),
            reason: reason.to_owned(),
        };
        let seat = |slot: &str, name: &str| super::Seat {
            slot: slot.to_owned(),
            name: name.to_owned(),
            profile: None,
        };
        let held = [
            gap("s:colead", "torn last record"),
            gap("s:gone", "unknown tool: out of scope"),
            gap("s:lead", "no conversation"),
        ];
        let follow = super::Follow::seeded(&[], &held, None);
        let seats = [seat("main", "lead"), seat("worker.0", "colead")];
        let fresh = vec![
            gap("s:lead", "no conversation"),
            gap("s:lead", "transcript replaced — rescanned"),
        ];
        assert_eq!(
            super::standing_coverage(&follow, &[], &seats, "s", fresh),
            [
                gap("s:lead", "no conversation"),
                gap("s:colead", "torn last record"),
                gap("s:lead", "transcript replaced — rescanned"),
            ]
        );
    }

    /// B3-F2 through real reads: a standing gap stays while it stands, goes
    /// when its seat reads whole again, and goes when the roster drops the
    /// seat it belonged to.
    #[test]
    fn a_standing_gap_clears_when_its_seat_reads_or_leaves_the_roster() {
        let rig = Rig::new("standing");
        let meta = rig.0.join("s/meta");
        let lead = format!(
            "schema=2\nsession_id={ID}\nlayout=lead-pair\nseat.main=lead\nagent_bin.main=claude\nharness_session.main={ID}\nconfig_home.main={}\n",
            rig.0.join("claude").display()
        );
        let pair = format!("{lead}seat.worker.0=colead\n");
        fs::write(&meta, &pair).expect("lead pair");
        let mut console = rig.console();
        console.standing = true;
        let mut coverage = || console.read().expect("a read").lane.coverage;
        let has = |rows: &[String], actor: &str| rows.iter().any(|row| row.contains(actor));
        let first = coverage();
        assert!(
            has(&first, "s:lead") && has(&first, "s:colead"),
            "{first:?}"
        );
        assert_eq!(coverage(), first, "both gaps still stand");
        rig.transcript("hello", 0);
        let read = coverage();
        assert!(!has(&read, "s:lead"), "the lead reads whole: {read:?}");
        assert!(has(&read, "s:colead"), "the colead gap stands: {read:?}");
        fs::write(&meta, &lead).expect("lead alone");
        let alone = coverage();
        assert!(
            !has(&alone, "s:colead"),
            "no ghost of a dropped seat: {alone:?}"
        );
    }

    /// A seat that never had a turn holds no gap, also when the view first read it
    /// before its start was on record. An `OpenCode` seat then has no follow line.
    #[test]
    fn chatfirst155_an_unused_seat_leaves_a_standing_view_quiet() {
        let rig = Rig::new("unstarted");
        // Claude makes its config home at start; without one the store is unreadable.
        fs::create_dir_all(rig.0.join("claude")).expect("a config home");
        let meta = rig.0.join("s/meta");
        let pair = fs::read_to_string(&meta).expect("meta")
            + "seat.worker.0=colead\nagent_bin.worker.0=opencode\nharness_session.worker.0=pending\n";
        fs::write(&meta, pair).expect("lead pair");
        let standing = || {
            let mut console = rig.console();
            console.standing = true;
            console
        };
        let lane = |console: &mut super::Console| console.read().expect("a read").lane.coverage;
        let mut view = standing();
        assert_eq!(lane(&mut view).len(), 2, "no start on record yet");
        let [first, second] = [("main", "lead"), ("worker.0", "colead")].map(|(slot, name)| {
            format!(
                r#"{{"ts":"2026-09-30T06:00:00Z","actor":"watchdog","action":"conversation-new","target":"{name}","target_slot":"{slot}","target_session":"s","target_session_id":"{ID}","ref":"{slot}:{ID}:42 - pending"}}"#
            )
        });
        rig.journal(&[&first, &second]);
        let read = lane(&mut view);
        assert!(read.is_empty(), "the follow drops what stood: {read:?}");
        let read = lane(&mut standing());
        assert!(read.is_empty(), "a first read shows none: {read:?}");
        let ask = r#"{"ts":"2026-09-30T06:01:00Z","actor":"colead","action":"ask","target":"lead","ref":"q"}"#;
        rig.journal(&[&first, &second, ask]);
        assert_eq!(lane(&mut view).len(), 2, "used seats keep their lines");
    }

    #[test]
    fn the_steer_line_is_judged_by_the_meta_the_lane_was_read_by() {
        let rig = Rig::new("steer-one-read");
        let dir = rig.0.join("sessions").join("orchestrator");
        fs::create_dir_all(&dir).expect("a session dir");
        let pid = std::process::id();
        let identity = crate::deliver::receipt::identity_of(pid).expect("SETUP: this process");
        let meta = format!(
            "schema=2\nsession_id={ID}\nlayout=lead-pair\nmeta_agent=true\nlocal_config={}\n\
             seat.main=lead\nagent_bin.main=codex\nlaunch_id.main=L\nversion.main=0.179.0\n\
             steer_off.main=version\nsteer_off_start.main=main:L:{pid}:{identity}\n",
            rig.0.join("orchestrator.config").display()
        );
        fs::write(dir.join("meta"), &meta).expect("meta");
        let mut console = Console::bound("orchestrator".to_owned(), dir, ID.to_owned());
        console.replies = Replies::Off;
        console.home = Some(rig.0.clone());
        // A later start, which records nothing, lands during the read.
        let later = meta.replace("launch_id.main=L\n", "launch_id.main=M\n");
        assert_ne!(later, meta, "SETUP: the launch id");
        let read = console
            .read_with(&mut |dir| {
                fs::write(dir.join("meta"), &later).expect("a later start");
                crate::session::RecordSnapshot::read(dir)
            })
            .expect("read");
        assert_eq!(
            read.steer.as_deref(),
            Some(
                "codex busy steer is off: codex 0.179.0 is not measured (measured: 0.177.4, 0.178.0); messages wait until the turn ends"
            )
        );
    }

    #[test]
    fn only_the_session_this_console_opened_is_read_for_its_steer() {
        let rig = Rig::new("steer-bound");
        let dir = rig.0.join("s");
        let console = rig.console();
        assert!(console.bound_meta().is_some(), "the session it opened");
        let meta = rig.text("meta");
        let other = meta.replace(ID, "99999999-2222-4333-8444-555555555555");
        assert_ne!(other, meta, "SETUP: the recorded id");
        fs::write(dir.join("meta"), format!("{meta}{other}")).expect("two claims");
        assert_eq!(console.bound_meta(), None, "two ids are no identity");
        fs::write(dir.join("meta"), other).expect("a replacement at its path");
        assert_eq!(console.bound_meta(), None, "another session");
        fs::write(dir.join("meta"), "schema=2\nlayout=lead-pair\n").expect("no id");
        assert_eq!(console.bound_meta(), None, "no id");
        fs::remove_file(dir.join("meta")).expect("no meta");
        assert_eq!(console.bound_meta(), None, "no meta");
    }

    /// #60: a vertical session's `worker.0` is no lead-pair seat, whatever the
    /// console's own pair holds (needs.rs
    /// `worker_zero_is_of_the_lead_pair_only_in_a_lead_pair_layout`).
    #[test]
    fn only_a_lead_pair_layout_reads_as_a_lead_pair() {
        let rig = Rig::new("lead-pair-at");
        let dir = rig.0.join("s");
        assert_eq!(super::lead_pair_at(&dir), Ok(true));
        let layout = format!("schema=2\nsession_id={ID}\nlayout=vertical\n");
        fs::write(dir.join("meta"), layout).expect("meta");
        assert_eq!(super::lead_pair_at(&dir), Ok(false));
        fs::remove_file(dir.join("meta")).expect("no meta");
        assert!(
            super::lead_pair_at(&dir).is_err(),
            "an absent meta is no answer"
        );
    }

    #[test]
    fn a_vertical_sessions_worker_zero_is_not_of_the_pair() {
        let rig = Rig::new("vertical-needs");
        fs::write(
            rig.0.join("s/meta"),
            format!(
                "schema=2\nsession_id={ID}\nlayout=vertical\nseat.main=lead\nseat.worker.0=colead\n"
            ),
        )
        .expect("meta");
        let console = rig.console();
        let snapshot = crate::session::RecordSnapshot::read(&rig.0.join("s"));
        let pair = [super::lane::Seat {
            slot: "main".to_owned(),
            name: "lead".to_owned(),
            profile: None,
        }];
        let section = console.needs(&snapshot, &pair).expect("a section");
        let lead_pair: Vec<bool> = section.rows.iter().map(|row| row.lead_pair).collect();
        assert_eq!(lead_pair, [true, false]);
    }

    /// Frozen R2 regression: predecessors are never polled, so a failed
    /// predecessor remains a named gap after a successful current append.
    #[test]
    fn appload_failed_predecessor_coverage_survives_current_follow() {
        use std::io::Write as _;

        let rig = Rig::new("appload-prior-gap");
        rig.journal(&[]);
        rig.transcript("current", 0);
        let meta = rig.0.join("s/meta");
        let bytes = String::from_utf8(crate::meta::read_bytes(&rig.0.join("s")).expect("meta"))
            .expect("fixture UTF-8");
        fs::write(
            &meta,
            format!(
                "{bytes}harness_session_prior.main=claude:0199c0de-bbbb-4890-abcd-ef0123456789\n"
            ),
        )
        .expect("missing predecessor recorded");
        let mut console = Console::open_standing("s".to_owned(), rig.0.join("s"));
        let first = console.read().expect("complete read");
        let gap = first
            .lane
            .coverage
            .iter()
            .find(|line| line.contains("predecessor 1:"))
            .expect("missing predecessor named")
            .clone();
        let file = rig.0.join(format!("claude/projects/w/{ID}.jsonl"));
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(file)
            .expect("current append");
        writeln!(file, "{{\"type\":\"user\",\"timestamp\":\"2026-09-30T06:03:00Z\",\"message\":{{\"role\":\"user\",\"content\":\"appended human words\"}}}}").expect("committed append");
        let later = console.read().expect("follow append");
        assert!(
            later
                .lane
                .items
                .iter()
                .any(|item| item.body == "appended human words"),
            "actual follow read, not a retained snapshot"
        );
        assert!(
            later.lane.coverage.contains(&gap),
            "R2: a failed predecessor stays named after current-generation follow: {:?}",
            later.lane.coverage
        );
        assert!(
            console
                .read()
                .expect("idle follow")
                .lane
                .coverage
                .contains(&gap),
            "standing gap also survives an idle poll"
        );
    }

    /// Frozen two-generation fixture: fixed oracle words and stamps, no
    /// dependence on the implementation's stage machinery.
    fn appload_staged_fixture(tag: &str) -> (Rig, Console) {
        let rig = Rig::new(tag);
        rig.journal(&[SAY_A]);
        rig.transcript("current human", 0);
        let meta = rig.0.join("s/meta");
        let bytes = String::from_utf8(crate::meta::read_bytes(&rig.0.join("s")).expect("meta"))
            .expect("fixture UTF-8");
        fs::write(
            &meta,
            format!(
                "{bytes}harness_session_prior.main=claude:0199c0de-bbbb-4890-abcd-ef0123456789\n"
            ),
        )
        .expect("predecessor recorded");
        fs::write(rig.0.join("claude/projects/w/0199c0de-bbbb-4890-abcd-ef0123456789.jsonl"), "{\"type\":\"user\",\"timestamp\":\"2026-09-29T06:00:00Z\",\"message\":{\"role\":\"user\",\"content\":\"earlier human\"}}\n").expect("committed predecessor");
        let console = Console::open_standing("s".to_owned(), rig.0.join("s"));
        (rig, console)
    }

    #[test]
    fn appload_each_stage_names_its_missing_turns_and_replaces_the_lane() {
        let (rig, mut console) = appload_staged_fixture("appload-stages");
        let mut records = |dir: &std::path::Path| crate::session::RecordSnapshot::read(dir);
        let reach = super::Reach::Every;
        let mut expected = Console::open_standing("s".to_owned(), rig.0.join("s"));
        let full = expected.read().expect("complete reference read");
        let body =
            |read: &super::Read, words: &str| read.lane.items.iter().any(|item| item.body == words);

        let journal = console
            .read_staged(reach, &mut records)
            .expect("journal stage");
        assert!(body(&journal, "aaaa"), "R1: journal already visible");
        assert!(
            !body(&journal, "current human") && !body(&journal, "earlier human"),
            "R1: no transcript turn in journal-only answer"
        );
        assert_eq!(
            journal.lane.coverage,
            ["pane turns — loading: the current conversations, then the earlier ones"]
        );
        assert!(
            !journal.settled && console.staging(reach),
            "R3: journal-only answer is unsettled"
        );
        assert!(
            console.follow.is_none(),
            "R4: no transcript seed before the current read"
        );

        let current = console
            .read_staged(reach, &mut records)
            .expect("current stage");
        assert!(body(&current, "aaaa") && body(&current, "current human"));
        assert!(
            !body(&current, "earlier human"),
            "R6: priors never join the current stage"
        );
        assert_eq!(
            current.lane.coverage,
            ["pane turns — loading: the earlier conversations"]
        );
        assert!(
            !current.settled && console.staging(reach),
            "R3: predecessors still missing"
        );

        let earlier = console
            .read_staged(reach, &mut records)
            .expect("predecessor stage");
        assert!(
            earlier.settled && !console.staging(reach),
            "all stages complete"
        );
        assert_eq!(
            earlier.lane, full.lane,
            "complete staged lane equals the complete owner fold"
        );
        for words in ["aaaa", "current human", "earlier human"] {
            assert_eq!(
                earlier
                    .lane
                    .items
                    .iter()
                    .filter(|item| item.body == words)
                    .count(),
                1,
                "R1: no duplicated {words} after replacement"
            );
        }
    }

    #[test]
    fn appload_an_unsettled_stage_never_closes_an_already_open_card() {
        let (rig, mut console) = appload_staged_fixture("appload-card");
        rig.journal(&[ASK]);
        let mut before = Console::open_standing("s".to_owned(), rig.0.join("s"));
        let read = before.read().expect("standing card before replacement");
        let mut printed = Printed::default();
        assert!(
            printed
                .step(&read.lane, read.board_gaps, read.settled)
                .contains("DECISION lead"),
            "oracle starts with an open card"
        );
        rig.journal(&[WORK]);
        let mut records = |dir: &std::path::Path| crate::session::RecordSnapshot::read(dir);
        for stage in ["journal", "current"] {
            let read = console
                .read_staged(super::Reach::Every, &mut records)
                .expect(stage);
            assert!(!read.settled, "R3: {stage} cannot prove a card cleared");
            let text = printed.step(&read.lane, read.board_gaps, read.settled);
            assert!(
                !text.contains("-- closed:"),
                "R3: {stage} stage closed a card: {text}"
            );
        }
        let read = console
            .read_staged(super::Reach::Every, &mut records)
            .expect("complete");
        assert!(read.settled);
        assert!(
            printed
                .step(&read.lane, read.board_gaps, read.settled)
                .contains("-- closed: DECISION lead"),
            "closure permitted only after all stages land"
        );
    }

    #[test]
    fn appload_current_reach_defers_predecessors_until_selection() {
        let (_rig, mut console) = appload_staged_fixture("appload-reach");
        let mut records = |dir: &std::path::Path| crate::session::RecordSnapshot::read(dir);
        let current = super::Reach::Current;
        console.read_staged(current, &mut records).expect("journal");
        let read = console.read_staged(current, &mut records).expect("current");
        assert!(
            !console.staging(current) && console.staging(super::Reach::Every),
            "R6: background current generation is done, priors wait for selection"
        );
        assert!(
            !read.settled
                && read
                    .lane
                    .coverage
                    .iter()
                    .any(|gap| gap == "pane turns — loading: the earlier conversations")
        );
        let follow = console
            .read_staged(current, &mut records)
            .expect("background follow");
        assert!(
            !follow
                .lane
                .items
                .iter()
                .any(|item| item.body == "earlier human"),
            "background never reads predecessors"
        );
        assert!(
            !follow.settled,
            "R3: deferred stages remain missing even during follow"
        );
        let selected = console
            .read_staged(super::Reach::Every, &mut records)
            .expect("new selection predecessors");
        assert!(
            selected.settled
                && selected
                    .lane
                    .items
                    .iter()
                    .any(|item| item.body == "earlier human")
        );
        assert!(
            !selected
                .lane
                .coverage
                .iter()
                .any(|gap| gap.contains("loading:"))
        );
    }

    #[test]
    fn appload_follow_keeps_bytes_appended_between_current_and_prior_stages() {
        use std::io::Write as _;

        let (rig, mut console) = appload_staged_fixture("appload-follow");
        let path = rig.0.join(format!("claude/projects/w/{ID}.jsonl"));
        let partial = "{\"type\":\"user\",\"timestamp\":\"2026-09-30T06:03:00Z\",\"message\":{\"role\":\"user\",\"content\":\"joined after current\"}}\n";
        let split = partial.len() / 2;
        let mut append = fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .expect("current file");
        append
            .write_all(&partial.as_bytes()[..split])
            .expect("torn tail before stage");
        let mut records = |dir: &std::path::Path| crate::session::RecordSnapshot::read(dir);
        console
            .read_staged(super::Reach::Every, &mut records)
            .expect("journal");
        console
            .read_staged(super::Reach::Every, &mut records)
            .expect("current with torn tail");
        append
            .write_all(&partial.as_bytes()[split..])
            .expect("commit between stages");
        console
            .read_staged(super::Reach::Every, &mut records)
            .expect("prior");
        for poll in 0..2 {
            let read = console
                .read_staged(super::Reach::Every, &mut records)
                .expect("follow");
            assert_eq!(
                read.lane
                    .items
                    .iter()
                    .filter(|item| item.body == "joined after current")
                    .count(),
                1,
                "R4: committed tail is neither skipped nor duplicated at poll {poll}"
            );
            for words in ["current human", "earlier human"] {
                assert_eq!(
                    read.lane
                        .items
                        .iter()
                        .filter(|item| item.body == words)
                        .count(),
                    1,
                    "R4: existing source survives each poll exactly once"
                );
            }
        }
    }
}
