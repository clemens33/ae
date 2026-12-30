//! `ae <name> --solo` on a recorded lead pair: the one owner-run action that
//! drops the colead.
//!
//! Two stages, because a prompt must never be held under the lifecycle lock.
//! [`prepare`] runs BEFORE the lock: it proves the roster may lose its colead,
//! classifies the caller, reads what the colead owes and how idle it is, asks
//! whoever has to be asked, and arms one drop on the identity it saw (the
//! session, the live tmux session, the colead's launch, its pane and the
//! server). [`execute`] runs
//! UNDER the lock: it takes the colead pane's delivery lock, proves everything
//! again on what it now reads, kills exactly the pane it was armed with and
//! removes the rows in the fenced hold the retire machinery already uses. A
//! session whose record has no fixed worker is no business of either: it takes
//! the ordinary `--solo` launch, unless the launch carries the continuation
//! token of a client prompt, which is only ever a drop and never a launch.
//!
//! The bound owner form enters through [`prepare_owner`] and exits after
//! [`execute`]. It never takes the launch or client paths.
//!
//! The rules for the human form, each with the stage that keeps it:
//!
//! - inside an ae session (a complete `TMUX` and `TMUX_PANE`), the drop ALWAYS
//!   asks the attached human through the tmux client, `-y` or not, and the
//!   process that asked exits at once; the human's `y` runs the continuation,
//!   which carries the identity the prompt named, so a session or colead that
//!   changed meanwhile is refused ([`prepare`], [`Seen::token`]);
//! - a caller with any of `TMUX`, `TMUX_PANE` or `AE_SESSION` but not a
//!   complete readable pair refuses before anything changes ([`asker`]);
//! - outside every ae session a colead with a positive idle proof drops
//!   without a prompt, even from a non-tty, and that proof is made again under
//!   the locks; any other colead needs the terminal confirmation or `-y`
//!   ([`prepare`], [`execute`]);
//! - a colead that owes tracked replies needs the interactive terminal prompt
//!   that lists them, and `-y` never covers it; under the delivery lock the
//!   closures the removal would write must be among the ones the human saw
//!   ([`prepare`], [`execute`]);
//! - a drop is made only on an observation that is whole: the record names
//!   exactly the requested session and a positive tmux server, a running tmux
//!   session of that name carries the recorded session uuid, a session counts
//!   as stopped only by the verdict a resume crosses, and a tmux server that
//!   cannot be read, two panes in the colead slot or a pane stamped for another
//!   agent refuse ([`observe_live`]).

use std::io::{self, BufRead, IsTerminal, Write};
use std::path::Path;
use std::time::Duration;

use super::{
    Facts, OwedReply, ProvenSeat, RemovalRefusal, RetireOptions, RetireRecord,
    copy_retirement_closures, drop_launch_artifacts, facts, record_local_retirement, retire_ledger,
    retire_line, retire_owed_guard,
};
use crate::events::{Event, RoutingMember, SessionKey};
use crate::inventory::ServerId;
use crate::lifecycle::ClientPrompt;
use crate::meta;
use crate::state::EXIT_FAILED;
use crate::time::Timestamp;
use crate::tmux::{ObservedSlot, SessionStamp, StopProbe};
use crate::transport;

/// The reason the retire record and every closed request carry.
const REASON: &str = "colead dropped";

/// The slot the colead of a lead pair runs in.
const SLOT: &str = "worker.0";

/// The closing line of every refusal that changed nothing.
const NOTHING: &str = "Nothing was dropped.";

/// How long a drop waits for a delivery that is in flight to the colead pane.
const DELIVERY_WAIT: Duration = Duration::from_secs(3);

/// What the launch hands the drop.
pub(crate) struct Request<'a> {
    /// The session's meta directory.
    pub(crate) dir: &'a Path,
    /// The session name, as typed.
    pub(crate) session: &'a str,
    /// `-y`: `None` when absent, `Some("")` for the bare word and
    /// `Some(token)` for the continuation of a client prompt, which names the
    /// identity the human agreed to. It never covers an owed reply and never
    /// replaces the client prompt inside a session.
    pub(crate) yes: Option<&'a str>,
    /// When the drop is asked.
    pub(crate) now: Timestamp,
    /// The human path asks for consent. Only the proved dispatcher can
    /// instead supply a stored owner approval and reach execution.
    pub(crate) human: bool,
    /// Whether the launch carries no option besides `--solo`, `-y` and the
    /// attach choice. The continuation of a client prompt can carry no other.
    pub(crate) bare: bool,
}

impl Request<'_> {
    /// Whether this is the continuation of a client prompt: a drop that is
    /// never an ordinary launch, whatever the record looks like by now.
    pub(crate) fn bound(&self) -> bool {
        self.yes.is_some_and(|token| !token.is_empty())
    }
}

/// What [`prepare`] decided.
pub(crate) enum Verdict {
    /// The record has no fixed worker: an ordinary `--solo` launch.
    Ordinary,
    /// A refusal, a declined prompt or the client prompt itself was said: the
    /// launch ends with this code and has changed nothing.
    Exit(u8),
    /// The drop is agreed: run [`execute`] under the lifecycle lock.
    Drop(Box<Armed>),
}

/// One agreed drop: the identity it may take, the owed replies the human saw
/// before agreeing, and whether the idle proof alone licensed it.
pub(crate) struct Armed {
    seen: Seen,
    accepted: Vec<Vec<u8>>,
    /// No human answered: the idle proof is the only licence, so it is proved
    /// again under the locks.
    implicit: bool,
}

/// The colead pane a drop may kill.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Pane {
    id: String,
    /// Its `@ae_agent` stamp, which is the colead's name.
    agent: String,
}

/// Where the colead's pane stands, as one whole observation says.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PaneState {
    /// The session is VERIFIED stopped on its server: no pane runs.
    Stopped,
    /// The session runs and no pane holds the colead slot.
    Missing,
    /// The pane that holds the slot.
    Held(Pane),
}

/// The identity one drop is about: the session, the live tmux session that
/// proved to be it, the colead's incarnation, its pane and the server. Two
/// readings that differ in any member are two different drops.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    session_id: String,
    name: String,
    proven: ProvenSeat,
    pane: PaneState,
    server: ServerId,
    /// The live tmux session as one isolated read proved it (server and
    /// session incarnation and the `@ae_session_uuid` stamp), or `None` when
    /// the session is verified stopped.
    stamp: Option<SessionStamp>,
}

impl Seen {
    /// The word a client prompt's continuation carries: `<session id>:<launch
    /// id>:<pane number, `s` for a stopped session, `n` for no pane>:<digest of
    /// the server and the live session incarnation>`, or `None` when a member
    /// cannot travel as one argv word.
    fn token(&self) -> Option<String> {
        let launch = self.proven.launch_id.as_deref()?;
        let pane = match &self.pane {
            PaneState::Stopped => "s",
            PaneState::Missing => "n",
            PaneState::Held(pane) => pane.id.trim_start_matches('%'),
        };
        let live =
            crate::install::sha256_hex(format!("{:?}|{:?}", self.server, self.stamp).as_bytes());
        let token = format!("{}:{launch}:{pane}:{}", self.session_id, &live[..16]);
        let travels = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | ':' | '-');
        (!self.session_id.is_empty() && token.chars().all(travels)).then_some(token)
    }
}

/// Who asks, as the caller's own markers say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asker {
    /// No marker: the owner's own terminal.
    Outside,
    /// A complete readable `TMUX` and `TMUX_PANE`: a pane of tmux, whose
    /// human the attached client reaches.
    Client,
}

/// How a caller reads. A caller that carries a marker without a complete
/// readable pair is refused; it is neither the owner's terminal nor a pane.
fn asker(err: &mut impl Write) -> io::Result<Result<Asker, u8>> {
    let tmux = crate::doors::tmux_env().is_some();
    let pane = crate::doors::calling_pane_id().is_some();
    let session = crate::doors::ae_session_env().is_some();
    if !(tmux || pane || session) {
        return Ok(Ok(Asker::Outside));
    }
    let readable = matches!(
        crate::doors::caller_server_reading(),
        crate::doors::CallerServer::Resolved(_)
    );
    if tmux && pane && readable {
        return Ok(Ok(Asker::Client));
    }
    writeln!(
        err,
        "Error: this caller carries an incomplete or unreadable tmux or ae marker (TMUX, TMUX_PANE, AE_SESSION), so ae cannot tell whom to ask. Run 'ae <name> --solo' from your own terminal outside tmux or from a pane of tmux itself; the colead stays."
    )?;
    Ok(Err(EXIT_FAILED))
}

/// One request the colead owes a reply to, as a prompt or a refusal lists it.
struct OwedAsk {
    id: Vec<u8>,
    kind: String,
    from: String,
    age: i64,
}

impl OwedAsk {
    fn line(&self) -> String {
        format!(
            "  {} {} from {} ({}s ago)",
            String::from_utf8_lossy(&self.id),
            self.kind,
            self.from,
            self.age
        )
    }
}

/// The requests the seat in `slot` owes, from the whole ledger, or why ae
/// cannot prove what is owed: an unreadable ledger or one that ends in an
/// unterminated line.
fn owed_asks(
    dir: &Path,
    key: SessionKey<'_>,
    slot: &str,
    now: Timestamp,
) -> Result<Vec<OwedAsk>, String> {
    let bytes = retire_ledger(crate::store::open(dir).events_source())
        .map_err(|why| format!("cannot read the request ledger ({why})"))?;
    if crate::event_text::unterminated(&bytes) {
        return Err(
            "the request ledger ends in an unterminated line, so ae cannot prove what the colead owes"
                .to_owned(),
        );
    }
    Ok(
        crate::requests::states_in(crate::event_text::complete_prefix(&bytes), key)
            .into_iter()
            .filter(|request| request.owed_by(key, slot))
            .map(|request| ask_of(request, now))
            .collect(),
    )
}

/// One request as a prompt or a refusal lists it.
fn ask_of(request: crate::requests::Request, now: Timestamp) -> OwedAsk {
    let cell = |text: &[u8]| crate::event_text::sanitize_menu_text(&String::from_utf8_lossy(text));
    OwedAsk {
        age: Timestamp::parse(&String::from_utf8_lossy(&request.at))
            .map_or(0, |sent| sent.seconds_until(now).max(0)),
        kind: cell(&request.kind),
        from: cell(&request.from),
        id: request.id,
    }
}

/// The one pane that holds the colead slot, or none, from one whole
/// observation of the session's slot roster. A roster with two panes in the
/// slot, a pane in the slot stamped for another agent, or the colead's stamp on
/// a pane of another slot is not a whole observation, and nothing is dropped
/// on it.
fn pick_pane(rows: Vec<ObservedSlot>, name: &str) -> Result<PaneState, String> {
    if let Some(stray) = rows
        .iter()
        .find(|row| row.slot != SLOT && !row.agent.is_empty() && row.agent == name)
    {
        return Err(format!(
            "the pane {} of slot '{}' is stamped for '{name}', so ae cannot tell which pane is the colead",
            stray.pane, stray.slot
        ));
    }
    let mut held = rows.into_iter().filter(|row| row.slot == SLOT);
    let Some(first) = held.next() else {
        return Ok(PaneState::Missing);
    };
    if held.next().is_some() {
        return Err(format!("two panes claim the colead slot {SLOT}"));
    }
    if first.agent != name {
        return Err(format!(
            "the pane {} in slot {SLOT} is stamped '{}', not '{name}'",
            first.pane, first.agent
        ));
    }
    Ok(PaneState::Held(Pane {
        id: first.pane,
        agent: first.agent,
    }))
}

/// The live session and the colead's pane, from the session's recorded
/// server and from nowhere else. A session that runs must be the tmux session
/// of EXACTLY this name whose `@ae_session_uuid` stamp is the recorded session
/// uuid: pane numbers and stamps of a same-name session born later prove
/// nothing. A session is stopped only by the verdict a resume crosses. The
/// stamp is read again after the panes, and a session that changed between the
/// two reads is refused.
fn observe_live(
    dir: &Path,
    facts: &Facts,
    (session, recorded, name): (&str, &str, &str),
) -> Result<(Option<SessionStamp>, PaneState), String> {
    let Some(stamp) = transport::observe_session_stamp(&facts.server, session) else {
        return match crate::session_launch::resume_absence(&facts.server, session, dir) {
            (StopProbe::Absent, _) => Ok((None, PaneState::Stopped)),
            (_, reason) => Err(reason.unwrap_or_else(|| {
                format!("ae cannot read session '{session}' on its recorded tmux server")
            })),
        };
    };
    if stamp.uuid.is_empty() {
        return Err(format!(
            "the tmux session '{session}' ({}) carries no ae session uuid, so ae cannot prove it is session {recorded}",
            stamp.session.id
        ));
    }
    if stamp.uuid != recorded {
        return Err(format!(
            "the tmux session '{session}' ({}) is session {}, not the recorded {recorded}",
            stamp.session.id,
            stamp.uuid.escape_debug()
        ));
    }
    let Some(rows) = transport::observe_slots(&facts.server, session) else {
        return Err(format!(
            "ae could not enumerate the panes of '{session}', so it cannot tell whether its colead runs"
        ));
    };
    let pane = pick_pane(rows, name)?;
    if pane == PaneState::Missing {
        crate::tracked::check_missing_seat(&facts.server, SLOT, name)?;
    }
    if transport::observe_session_stamp(&facts.server, session).as_ref() != Some(&stamp) {
        return Err(format!(
            "the tmux session '{session}' changed while ae read its panes"
        ));
    }
    Ok((Some(stamp), pane))
}

/// Everything one reading of the session says about its colead.
struct Read {
    seen: Seen,
    facts: Facts,
    owed: Vec<OwedAsk>,
}

/// The lone colead of `dir`'s record and the incarnation that proves it, or
/// the refusal said to the caller.
fn prove(dir: &Path, session: &str) -> Result<(String, ProvenSeat), String> {
    crate::identity::prove_colead(dir)
        .map_err(|why| format!("'{session}' cannot drop its colead: {why}"))
}

/// Read the colead's identity, its live session and pane and what it owes,
/// or say why ae cannot prove them. The record must name exactly the requested
/// session and a positive tmux server; a doubtful server never falls back to
/// the ambient one.
fn read(dir: &Path, session: &str, now: Timestamp) -> Result<Read, String> {
    let (name, proven) = prove(dir, session)?;
    let facts = facts(dir)?;
    let bytes = meta::read_bytes(dir).map_err(|why| format!("cannot read the meta: {why}"))?;
    if meta::sole_value(&bytes, "session") != Some(session.as_bytes()) {
        return Err(format!(
            "the record in '{session}' does not name exactly one session '{session}'"
        ));
    }
    let session_id = meta::session_id_of(&bytes);
    let recorded = crate::archive::canonical_uuid(&session_id);
    if recorded.is_empty() {
        return Err(format!("'{session}' records no canonical session uuid"));
    }
    let server = match crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes)).server_selector()
    {
        crate::meta::ServerSelector::Positive(selector) => ServerId::Selected(selector),
        _ => {
            return Err(format!(
                "'{session}' has no positive server record, so ae cannot tell which tmux server owns it"
            ));
        }
    };
    let facts = Facts { server, ..facts };
    let (stamp, pane) = observe_live(dir, &facts, (session, &recorded, &name))?;
    let owed = owed_asks(
        dir,
        SessionKey::new(&facts.session, &session_id),
        &proven.slot,
        now,
    )?;
    Ok(Read {
        seen: Seen {
            session_id,
            name,
            proven,
            pane,
            server: facts.server.clone(),
            stamp,
        },
        facts,
        owed,
    })
}

/// A live colead needs the charter's declaration and frame checks plus a
/// separate check for background work before an implicit drop.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Idle {
    /// No pane to interrupt: the session is stopped, no pane holds the slot,
    /// or the pane is a dead one tmux holds on screen. Dropping the rows takes
    /// nothing from anyone.
    NoPane,
    /// The current launch declared `done` or `waiting-user`, the composer is
    /// empty with no running turn or prompt, and a fresh capture shows no
    /// running background work.
    Proven,
    /// Anything else, with the first reason it does not hold.
    Unproven(&'static str),
}

/// Whether a declaration was made by the launch that runs now. A row that
/// names its launch is judged by that name. A row that names none is judged by
/// the seat's launch baseline, and the order of two stamps in one whole second
/// is not proved: the same rule `desk check` applies.
fn currency(
    witness: &RoutingMember,
    declared_at: i64,
    (launch, baseline): (&str, Option<i64>),
) -> Result<(), &'static str> {
    match witness {
        RoutingMember::Value(named) if named == launch => Ok(()),
        RoutingMember::Value(_) => Err("its declaration was made by an earlier launch"),
        RoutingMember::Invalid => Err("its declaration names an unreadable launch"),
        RoutingMember::Absent => match baseline {
            None => Err("its meta records no completed launch time to date the declaration by"),
            Some(epoch) if declared_at > epoch => Ok(()),
            Some(epoch) if declared_at == epoch => Err(
                "its declaration is in the same second as its launch, so their order is not proved",
            ),
            Some(_) => Err("its declaration is older than its current launch"),
        },
    }
}

/// The newest state declaration the colead's own seat made, from the session's
/// events in append order. A declaration of another seat is never read as its,
/// and a newer record of the colead that declares no state does not hide one.
fn newest_declaration(events: Vec<Event>, key: SessionKey<'_>, name: &str) -> Option<Event> {
    events.into_iter().rev().find(|event| {
        event.declared_state().is_some()
            && crate::watchdog::event_is_actor_in(event, key, SLOT, name)
    })
}

/// Why the plain rows of the colead's pane do not rule out background work.
fn background_gap(capture: Option<&str>, tool: crate::tool::ToolKind) -> Option<&'static str> {
    let Some(rows) = capture else {
        return Some("ae cannot read its pane to check for background work");
    };
    crate::harness_state::background_work(rows, tool)
        .map(|_| "its background work is still running")
}

/// The idle reading of the colead in `dir`'s session.
fn idle_of(dir: &Path, session: &str, read: &Read) -> Idle {
    let seen = &read.seen;
    let PaneState::Held(pane) = &seen.pane else {
        return Idle::NoPane;
    };
    match transport::observe_pane_dead(&read.facts.server, &pane.id) {
        None => return Idle::Unproven("ae cannot read whether its pane is dead"),
        Some(true) => return Idle::NoPane,
        Some(false) => {}
    }
    let Some(launch) = seen.proven.launch_id.as_deref() else {
        return Idle::Unproven("its launch id is not recorded");
    };
    let key = SessionKey::new(session, &seen.session_id);
    let declared = newest_declaration(crate::watchdog_daemon::read_events(dir), key, &seen.name);
    let Some(event) = declared else {
        return Idle::Unproven("it has declared no state");
    };
    if !matches!(event.declared_state(), Some("done" | "waiting-user")) {
        return Idle::Unproven("its newest declaration is not done or waiting-user");
    }
    let baseline = crate::session::read_meta(dir)
        .ok()
        .and_then(|parsed| parsed.launch_epoch(SLOT));
    if let Err(why) = currency(&event.actor_launch_id, event.ts.epoch(), (launch, baseline)) {
        return Idle::Unproven(why);
    }
    let binary = meta_value(dir, &format!("agent_bin.{SLOT}")).unwrap_or_default();
    if !crate::watchdog_daemon::pane_frame_is_idle(
        dir,
        &read.facts.session,
        &read.facts.server,
        (SLOT, &seen.name, &pane.id),
        &binary,
    ) {
        return Idle::Unproven("its composer is not shown empty, or its frame cannot be read");
    }
    // A shell can appear after the idle frame, even under the delivery lock.
    let capture =
        transport::capture_screen(&read.facts.server, &pane.id, crate::tmux::Styling::Plain);
    let tool = crate::tool::ToolKind::from_binary_name(&binary);
    background_gap(capture.as_deref(), tool).map_or(Idle::Proven, Idle::Unproven)
}

/// One `key=value` row of the session meta, or `None`.
fn meta_value(dir: &Path, key: &str) -> Option<String> {
    crate::meta::read_bytes(dir)
        .ok()
        .and_then(|bytes| {
            meta::first_value(&bytes, key).map(|v| String::from_utf8_lossy(v).into_owned())
        })
        .filter(|value| !value.is_empty())
}

/// The prompt tmux shows the attached human.
fn client_prompt(name: &str, session: &str) -> String {
    format!(
        "Drop the colead '{name}' of '{session}'? Its pane is killed; the lead and every spawned seat stay. (y/n)"
    )
}

/// The question a terminal is asked: what is dropped, why it needs asking and
/// what it owes.
fn terminal_question((session, name): (&str, &str), idle: &Idle, owed: &[OwedAsk]) -> String {
    let mut text = format!("Drop the colead of '{session}' ('{name}', {SLOT})?\n");
    match idle {
        Idle::Unproven(why) => {
            text.push_str("  It is not proven idle: ");
            text.push_str(why);
            text.push_str(". Its pane is killed in the middle of whatever it does.\n");
        }
        Idle::Proven | Idle::NoPane => text.push_str("  It is idle.\n"),
    }
    if !owed.is_empty() {
        text.push_str("  It owes tracked replies; dropping it closes them as retired:\n");
        for ask in owed {
            text.push_str(&ask.line());
            text.push('\n');
        }
    }
    text.push_str(
        "  The lead and every spawned seat stay; the session keeps running.\nContinue? [y/N] ",
    );
    text
}

/// Ask the terminal one question and read one line: whether it starts with
/// `y` or `Y`.
fn terminal_yes(question: &str, out: &mut impl Write) -> io::Result<bool> {
    write!(out, "{question}")?;
    out.flush()?;
    let mut reply = String::new();
    // A failed read may leave bytes in `reply` that are no answer; an empty
    // read leaves none, so it never starts with `y`.
    let answered = io::stdin().lock().read_line(&mut reply).is_ok();
    let reply = reply.trim_start();
    Ok(answered && (reply.starts_with('y') || reply.starts_with('Y')))
}

/// The refusal for a colead that owes tracked replies without a terminal that
/// could list them to a human.
fn owed_refusal(name: &str, owed: &[OwedAsk]) -> String {
    let mut text = format!(
        "Error: '{name}' owes tracked replies; terminal confirmation required. {NOTHING}\n"
    );
    for ask in owed {
        text.push_str(&ask.line());
        text.push('\n');
    }
    text.push_str(
        "Have the colead reply, ask the senders to withdraw their requests, or run 'ae <name> --solo' in a terminal and confirm; -y never covers owed replies.",
    );
    text
}

/// Say a refusal that changed nothing and end the launch.
fn refused(err: &mut impl Write, why: &str) -> io::Result<Verdict> {
    writeln!(err, "Error: {why}. {NOTHING}")?;
    Ok(Verdict::Exit(EXIT_FAILED))
}

/// The refusal of a continuation whose launch found no record of the session
/// at its preflight, whatever a later read says: the launch decided its lock,
/// its tmux floor and its first-launch path on that sight.
pub(crate) fn unseen_record_refusal(session: &str) -> String {
    format!(
        "Error: this launch found no record of '{session}' when it started, so the colead the confirmation named cannot be dropped, even if a record is back by now. Run 'ae {session} --solo' again. {NOTHING}"
    )
}

/// The refusal of a continuation whose session has nothing left to drop: the
/// record is gone, renamed or already solo. It is never an ordinary launch.
fn gone(req: &Request<'_>, err: &mut impl Write) -> io::Result<Verdict> {
    refused(
        err,
        &format!(
            "the confirmation named a colead of '{0}', and '{0}' has none to drop now: its record is gone, renamed or already solo",
            req.session
        ),
    )
}

/// Refuse a stopped session, an alias or an ambiguous UUID, on both sides of the lock.
pub(crate) fn prove_running(req: &Request<'_>, uuid: &str) -> Result<(), String> {
    use crate::lifecycle::bound::{Proof, prove};
    match prove(req.dir, req.session, uuid, "solo") {
        Proof::Proven { .. } => Ok(()),
        Proof::Absent { .. } => Err(format!("'{}' is stopped", req.session)),
        Proof::Refused(line) => Err(line),
    }
}

/// Before the lifecycle lock, bind the owner's answer to a running session and
/// this exact launch. The empty acceptance list also bars every later debt.
pub(crate) fn prepare_owner(req: &Request<'_>, uuid: &str) -> Result<Armed, String> {
    let refusal = |why: String| format!("Error: {why}. {NOTHING}");
    prove_running(req, uuid).map_err(refusal)?;
    let current = read(req.dir, req.session, req.now).map_err(refusal)?;
    if current.seen.session_id != uuid || current.seen.stamp.is_none() {
        return Err(refusal(format!(
            "'{}' is not running with uuid {uuid}",
            req.session
        )));
    }
    if !current.owed.is_empty() {
        return Err(owed_refusal(&current.seen.name, &current.owed));
    }
    owner_guard(req.dir, &current).map_err(refusal)?;
    Ok(Armed {
        seen: current.seen,
        accepted: Vec::new(),
        implicit: false,
    })
}

/// The owner covers an unproved idle state, including a draft or an unreadable
/// screen. Positive evidence of work always wins, even behind a draft.
fn owner_guard(dir: &Path, current: &Read) -> Result<(), String> {
    let PaneState::Held(pane) = &current.seen.pane else {
        return Ok(());
    };
    let server = &current.facts.server;
    if transport::observe_pane_dead(server, &pane.id) == Some(true) {
        return Ok(());
    }
    let Some(screen) = transport::capture_screen(server, &pane.id, crate::tmux::Styling::Plain)
    else {
        return Ok(());
    };
    let binary = meta_value(dir, &format!("agent_bin.{SLOT}")).unwrap_or_default();
    if crate::harness_state::running_turn(&screen, &binary) {
        return Err("the colead has a running turn".to_owned());
    }
    let tool = crate::tool::ToolKind::from_binary_name(&binary);
    background_gap(Some(&screen), tool).map_or(Ok(()), |why| Err(why.to_owned()))
}

/// Prove, classify, ask: the stage before the lifecycle lock. Nothing is
/// changed by it; a prompt it shows is answered before any lock is taken.
///
/// # Errors
///
/// Only a failure to write `out` or `err`.
pub(crate) fn prepare(
    req: &Request<'_>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<Verdict> {
    let Ok(bytes) = meta::read_bytes(req.dir) else {
        return if req.bound() {
            gone(req, err)
        } else {
            Ok(Verdict::Ordinary)
        };
    };
    let parsed = crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes));
    if !parsed
        .roster()
        .iter()
        .any(|entry| entry.slot.starts_with("worker."))
    {
        return if req.bound() {
            gone(req, err)
        } else {
            Ok(Verdict::Ordinary)
        };
    }
    // The record's own shape answers before the caller does: a pair this drop
    // can never take (another fixed worker, doubtful rows, no launch id) says
    // so to an agent as it does to the owner, and an agent is told it is not
    // its act only when the drop could happen at all.
    if let Err(why) = prove(req.dir, req.session) {
        return refused(err, &why);
    }
    if !req.human {
        return refused(
            err,
            &format!(
                "dropping the colead of '{0}' is the owner's own act: run 'ae {0} --solo' in a terminal or from a pane of the session",
                req.session
            ),
        );
    }
    let read = match read(req.dir, req.session, req.now) {
        Ok(read) => read,
        Err(why) => return refused(err, &why),
    };
    let asker = match asker(err)? {
        Ok(asker) => asker,
        Err(code) => return Ok(Verdict::Exit(code)),
    };
    decide(req, &read, asker, out, err)
}

/// The decision tree, on what was read: who must be asked, and whether `-y`
/// or a positive idle proof stands in for the asking.
fn decide(
    req: &Request<'_>,
    read: &Read,
    asker: Asker,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<Verdict> {
    let (session, name) = (req.session, read.seen.name.as_str());
    let armed = |implicit: bool| {
        Verdict::Drop(Box::new(Armed {
            seen: read.seen.clone(),
            accepted: read.owed.iter().map(|ask| ask.id.clone()).collect(),
            implicit,
        }))
    };
    if asker == Asker::Client {
        // Whatever token it carries, a pane of a session asks the human
        // again: the token fences the identity and grants nothing.
        if !req.bare {
            return refused(
                err,
                &format!(
                    "inside an ae session the drop takes no launch option besides --solo; run 'ae {session} --solo' alone"
                ),
            );
        }
        if !read.owed.is_empty() {
            writeln!(err, "{}", owed_refusal(name, &read.owed))?;
            return Ok(Verdict::Exit(EXIT_FAILED));
        }
        return ask_client(read, session, out, err);
    }
    if req.bound() && read.seen.token().as_deref() != req.yes {
        return refused(
            err,
            &format!(
                "the session, the colead, its pane or the server of '{session}' changed since the confirmation prompt named them"
            ),
        );
    }
    let idle = idle_of(req.dir, session, read);
    let tty = io::stdin().is_terminal();
    if !read.owed.is_empty() {
        if !tty {
            writeln!(err, "{}", owed_refusal(name, &read.owed))?;
            return Ok(Verdict::Exit(EXIT_FAILED));
        }
        let question = terminal_question((session, name), &idle, &read.owed);
        return confirmed(terminal_yes(&question, out)?, out, || armed(false));
    }
    let Idle::Unproven(why) = idle else {
        return Ok(armed(req.yes.is_none()));
    };
    if req.yes.is_some() {
        return Ok(armed(false));
    }
    if !tty {
        return refused(
            err,
            &format!(
                "the colead '{name}' of '{session}' is not proven idle ({why}), and there is no terminal to confirm on; pass -y to drop it anyway"
            ),
        );
    }
    let question = terminal_question((session, name), &Idle::Unproven(why), &read.owed);
    confirmed(terminal_yes(&question, out)?, out, || armed(false))
}

/// The verdict of one answered terminal question.
fn confirmed(
    yes: bool,
    out: &mut impl Write,
    armed: impl FnOnce() -> Verdict,
) -> io::Result<Verdict> {
    if yes {
        return Ok(armed());
    }
    writeln!(out, "{NOTHING}")?;
    Ok(Verdict::Exit(EXIT_FAILED))
}

/// Inside a session the human behind the attached client decides, always. The
/// continuation carries the identity the prompt names.
fn ask_client(
    read: &Read,
    session: &str,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<Verdict> {
    let name = read.seen.name.as_str();
    let Some(token) = read.seen.token() else {
        return refused(
            err,
            "ae cannot name the colead's identity as one word for the confirmation",
        );
    };
    let Some(argv) = crate::lifecycle::drop_colead_argv(session, &token) else {
        return refused(
            err,
            "ae cannot name its own executable, so it cannot hand the drop to the confirmation",
        );
    };
    match crate::lifecycle::confirm_on_client(
        &read.facts.server,
        session,
        &client_prompt(name, session),
        &argv,
    ) {
        ClientPrompt::Shown => {
            writeln!(
                out,
                "Asked the attached client to confirm dropping the colead '{name}' of '{session}'; nothing is dropped until it answers y."
            )?;
            Ok(Verdict::Exit(0))
        }
        ClientPrompt::Nobody => refused(
            err,
            &format!(
                "nobody is attached to '{session}' to confirm; run 'ae {session} --solo' in a terminal outside tmux, or attach and retry"
            ),
        ),
        ClientPrompt::Failed => refused(
            err,
            &format!(
                "tmux refused the confirmation prompt; run 'ae {session} --solo' in a terminal outside tmux"
            ),
        ),
    }
}

/// The line when the removal of the rows failed: after the pane is gone the
/// reader must know the colead is gone from tmux, that its seat record is not,
/// and how to finish.
fn removal_failure(session: &str, name: &str, pane_gone: bool, refusal: &RemovalRefusal) -> String {
    let why = match refusal {
        RemovalRefusal::Refused(why) => why.clone(),
        RemovalRefusal::Moved { now, proven } => format!(
            "the colead now resolves to slot '{now}', not the proven '{proven}'; nothing more was removed"
        ),
        RemovalRefusal::Replaced { slot } => format!(
            "slot '{slot}' now holds a new colead, not the one this drop proved; nothing more was removed"
        ),
    };
    if pane_gone {
        format!(
            "Error: the pane of the colead '{name}' was removed but its seat record in '{session}' was not ({why}). Partial outcome: run 'ae {session} --solo' again to finish; a dead colead pane counts as idle."
        )
    } else {
        format!("Error: the colead '{name}' of '{session}' was not dropped ({why}). {NOTHING}")
    }
}

/// What the launch does with the removal's answer: `Some(exit code)` after
/// saying a failure, `None` when the rows are gone and the drop goes on to its
/// record. The seam both a refused publish and a replaced colead cross.
fn removal_exit(
    removal: &Result<String, RemovalRefusal>,
    (session, name): (&str, &str),
    pane_gone: bool,
    err: &mut impl Write,
) -> io::Result<Option<u8>> {
    let Err(refusal) = removal else {
        return Ok(None);
    };
    writeln!(
        err,
        "{}",
        removal_failure(session, name, pane_gone, refusal)
    )?;
    Ok(Some(EXIT_FAILED))
}

/// Drop the armed colead: take its pane's delivery lock, prove its identity,
/// its idleness and what it owes again on what is read now, take exactly the
/// pane the drop was armed with, remove its rows and record the retirement,
/// all under the lifecycle lock the caller holds, which it hands in as
/// `_lifecycle` so that a drop cannot be run without one. Returns the exit code of a
/// failure, or `Ok(0)` once the colead is gone and the launch may go on as a
/// solo one.
///
/// # Errors
///
/// Only a failure to write `out` or `err`.
pub(crate) fn execute(
    req: &Request<'_>,
    armed: &Armed,
    _lifecycle: &std::fs::File,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let (dir, session) = (req.dir, req.session);
    let name = armed.seen.name.as_str();
    // The delivery lock first: from here no delivery to the pane starts, and
    // every reading below is made under it.
    let _delivery = if let PaneState::Held(pane) = &armed.seen.pane {
        let Some(held) = crate::deliver::lock_target(dir, &pane.id, DELIVERY_WAIT) else {
            writeln!(
                err,
                "Error: a delivery to the colead '{name}' is in flight. {NOTHING} Run 'ae {session} --solo' again."
            )?;
            return Ok(EXIT_FAILED);
        };
        Some(held)
    } else {
        None
    };
    let now = match read(dir, session, req.now) {
        Ok(now) => now,
        Err(why) => {
            writeln!(err, "Error: {why}. {NOTHING}")?;
            return Ok(EXIT_FAILED);
        }
    };
    if now.seen != armed.seen {
        writeln!(
            err,
            "Error: the session, the colead, its pane or the server of '{session}' changed while the drop waited for its answer. {NOTHING} Run 'ae {session} --solo' again."
        )?;
        return Ok(EXIT_FAILED);
    }
    if armed.implicit
        && let Idle::Unproven(why) = idle_of(dir, session, &now)
    {
        writeln!(
            err,
            "Error: the colead '{name}' is no longer proven idle ({why}). {NOTHING}"
        )?;
        return Ok(EXIT_FAILED);
    }
    let key = SessionKey::new(&now.facts.session, &armed.seen.session_id);
    let options = RetireOptions {
        keep_worktree: false,
        drop_owed: true,
        reason: REASON.to_owned(),
        now: req.now,
    };
    let Some(owed) = retire_owed_guard(dir, key, &armed.seen.proven.slot, name, &options, err)?
    else {
        return Ok(EXIT_FAILED);
    };
    // The closures the removal will write are the ones the human saw; the
    // refusal names the requests the guard found, not an earlier reading.
    let late: Vec<OwedAsk> = owed
        .iter()
        .filter(|reply| !armed.accepted.contains(&reply.request.id))
        .map(|reply| ask_of(reply.request.clone(), req.now))
        .collect();
    if !late.is_empty() {
        writeln!(err, "{}", owed_refusal(name, &late))?;
        return Ok(EXIT_FAILED);
    }
    // Only the stored approval reaches execution without a human. The
    // identity comparison above binds this reading to the approved uuid.
    if !req.human
        && let Err(why) = owner_guard(dir, &now)
    {
        writeln!(err, "Error: {why}. {NOTHING}")?;
        return Ok(EXIT_FAILED);
    }
    let pane_gone = match take_pane(&now.facts, session, armed, err)? {
        Ok(gone) => gone,
        Err(code) => return Ok(code),
    };
    remove_rows((req, armed), (&now.facts, key), (owed, pane_gone), out, err)
}

/// What the reads after a fenced kill prove about the pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
    /// The same live session reads twice around a whole census of the server's
    /// pane ids, and the pane is not among them.
    Gone,
    /// The same live session reads twice around the census, and the pane is
    /// still among its ids: the guard held nothing, or the kill never ran.
    Present,
    /// A read failed, a census line was doubtful or the session changed: ae
    /// cannot say whether the pane is there.
    Unproven,
}

/// The fate of `pane` from the reads after the kill: the live stamp before and
/// after one strict census of every pane id on the server. Only a census made
/// inside one proved session incarnation says anything.
fn fate_of(
    pane: &str,
    proved: &SessionStamp,
    (before, census, after): (
        Option<&SessionStamp>,
        Option<&[String]>,
        Option<&SessionStamp>,
    ),
) -> Fate {
    match (before, census, after) {
        (Some(first), Some(ids), Some(last)) if first == proved && last == proved => {
            if ids.iter().any(|id| id == pane) {
                Fate::Present
            } else {
                Fate::Gone
            }
        }
        _ => Fate::Unproven,
    }
}

/// The refusal when the pane is not proved gone: unchanged and guarded when it
/// reads present, an explicit uncertain outcome with the intact roster when the
/// reads cannot say. `ran` is whether tmux ran the fenced command at all.
fn unfinished(fate: Fate, ran: bool, (session, pane): (&str, &str)) -> String {
    match fate {
        Fate::Gone => String::new(),
        Fate::Present => format!(
            "Error: could not remove the colead pane {pane} ({}); the colead stays. {NOTHING} Run 'ae {session} --solo' again.",
            if ran {
                "its identity guard no longer held"
            } else {
                "tmux refused the fenced kill"
            }
        ),
        Fate::Unproven => format!(
            "Error: the outcome of dropping the colead pane {pane} is uncertain: {} and ae could not read the pane afterwards to prove it still runs or is gone. No seat record was removed and the roster is intact. Run 'ae {session} --solo' again: a gone colead pane counts as idle and the drop finishes, a pane that still runs is asked about again.",
            if ran {
                "the fenced kill ran"
            } else {
                "tmux refused the fenced kill"
            }
        ),
    }
}

/// Kill the pane the drop was armed with, when it had one: `Ok(true)` once it
/// is proved gone, `Ok(false)` when there was none to take. The kill is ONE
/// tmux command fenced to the live session stamp the drop proved and to the
/// pane's own slot and agent stamps, so a server or session replaced since the
/// read kills nothing. A false guard exits cleanly, so the pane must be proved
/// gone by [`fate_of`] before a row is touched; a pane that is present, or that
/// ae cannot read, is a refusal that changes no row.
fn take_pane(
    facts: &Facts,
    session: &str,
    armed: &Armed,
    err: &mut impl Write,
) -> io::Result<Result<bool, u8>> {
    let PaneState::Held(pane) = &armed.seen.pane else {
        return Ok(Ok(false));
    };
    let Some(proved) = armed.seen.stamp.as_ref() else {
        writeln!(
            err,
            "{}",
            unfinished(Fate::Present, false, (session, &pane.id))
        )?;
        return Ok(Err(EXIT_FAILED));
    };
    let ran = transport::kill_pane_fenced(&facts.server, proved, &pane.id, (SLOT, &pane.agent));
    let before = transport::observe_session_stamp(&facts.server, &facts.session);
    let census = transport::observe_pane_ids(&facts.server);
    let after = transport::observe_session_stamp(&facts.server, &facts.session);
    let fate = fate_of(
        &pane.id,
        proved,
        (before.as_ref(), census.as_deref(), after.as_ref()),
    );
    if fate == Fate::Gone {
        return Ok(Ok(true));
    }
    writeln!(err, "{}", unfinished(fate, ran, (session, &pane.id)))?;
    Ok(Err(EXIT_FAILED))
}

/// The roster entry the record holds for `slot`: the identity the retire
/// record keeps of the colead, never another seat's.
fn recorded_entry(dir: &Path, slot: &str) -> Option<meta::RosterEntry> {
    let parsed = crate::session::read_meta(dir).ok()?;
    parsed
        .roster()
        .iter()
        .find(|entry| entry.slot == slot)
        .cloned()
}

/// Remove the colead's rows in the fenced hold, with the retire record
/// written inside it, then close what it owed and redraw the manifest.
fn remove_rows(
    (req, armed): (&Request<'_>, &Armed),
    (facts, key): (&Facts, SessionKey<'_>),
    (owed, pane_gone): (Vec<OwedReply>, bool),
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let (dir, session) = (req.dir, req.session);
    let slot = armed.seen.proven.slot.as_str();
    let name = armed.seen.name.as_str();
    let identity = recorded_entry(dir, slot);
    let record = RetireRecord::new(req.now, "human", name, slot, identity.as_ref());
    let mut local = None;
    let cleanup = || {
        drop_launch_artifacts(dir, slot);
        let fields = record.fields();
        let line = retire_line(&fields, REASON, "");
        local = Some(record_local_retirement(
            dir, key, owed, &fields, REASON, &line,
        ));
    };
    let removal = crate::identity::remove_proven_colead(dir, name, &armed.seen.proven, cleanup);
    if let Some(code) = removal_exit(&removal, (session, name), pane_gone, err)? {
        return Ok(code);
    }
    facts.regenerate_manifest(dir);
    let recorded = match local {
        Some(Ok(copies)) => copy_retirement_closures(copies),
        Some(Err(why)) => Err(why),
        None => Err("the retire record was not written".to_owned()),
    };
    writeln!(
        out,
        "Dropped the colead '{name}' ({slot}) of '{session}'; the lead and every spawned seat stay."
    )?;
    if let Err(why) = recorded {
        writeln!(
            err,
            "Error: the colead '{name}' was dropped, but its request closures could not all be recorded:\n{why}"
        )?;
        return Ok(EXIT_FAILED);
    }
    if !pane_gone {
        writeln!(
            out,
            "No pane of the colead was found in this session, so nothing was closed."
        )?;
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::{
        Armed, Event, Facts, Fate, Idle, ObservedSlot, OwedAsk, Pane, PaneState, ProvenSeat,
        RemovalRefusal, Request, RoutingMember, Seen, ServerId, SessionKey, SessionStamp, Verdict,
        background_gap, client_prompt, currency, fate_of, newest_declaration, observe_live,
        owed_refusal, pick_pane, prepare, read, recorded_entry, removal_exit, removal_failure,
        take_pane, terminal_question, unfinished,
    };
    use crate::sgr::plain_text;
    use crate::state::EXIT_FAILED;
    use crate::tool::ToolKind;
    use crate::transport::quietwd_spec::Rig;

    fn ask() -> OwedAsk {
        OwedAsk {
            id: b"ae-20261221T090000Z-deadbeef".to_vec(),
            kind: "ask".to_owned(),
            from: "lead".to_owned(),
            age: 7,
        }
    }

    fn slot(pane: &str, slot: &str, agent: &str) -> ObservedSlot {
        ObservedSlot {
            pane: pane.to_owned(),
            slot: slot.to_owned(),
            agent: agent.to_owned(),
        }
    }

    fn held(id: &str) -> PaneState {
        PaneState::Held(Pane {
            id: id.to_owned(),
            agent: "colead".to_owned(),
        })
    }

    fn seen(launch: Option<&str>, pane: PaneState) -> Seen {
        Seen {
            session_id: "0199c0de-1111-4111-8111-111111111111".to_owned(),
            name: "colead".to_owned(),
            proven: ProvenSeat {
                slot: "worker.0".to_owned(),
                launch_id: launch.map(str::to_owned),
            },
            pane,
            server: ServerId::Ambient,
            stamp: None,
        }
    }

    fn stamp(session: &str, uuid: &str) -> SessionStamp {
        SessionStamp {
            server: crate::tmux::ServerIdentity {
                pid: "4242".to_owned(),
                start: "1800000000".to_owned(),
            },
            session: crate::tmux::SessionIdentity {
                id: session.to_owned(),
                created: "1800000001".to_owned(),
            },
            uuid: uuid.to_owned(),
        }
    }

    /// The continuation of a client prompt is only ever a drop: a record that
    /// is gone, renamed or already solo refuses it before anything is written,
    /// where the same launch without the token is an ordinary one.
    #[test]
    fn a_stale_continuation_refuses_where_a_bare_solo_launches() {
        let dir =
            std::path::PathBuf::from(format!("/tmp/ae-colead-drop-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the scratch dir");
        let ask = |dir: &std::path::Path, yes: Option<&str>| {
            let request = Request {
                dir,
                session: "pairs",
                yes,
                now: crate::time::Timestamp::from_epoch(1_800_000_000),
                human: true,
                bare: true,
            };
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let verdict = prepare(&request, &mut out, &mut err).expect("writes");
            (verdict, String::from_utf8(err).expect("text"))
        };
        let token = Some("0199c0de-1111-4111-8111-111111111111:tok-co:12:0a1b2c3d4e5f6071");
        // No record at all: gone, renamed or never made.
        let missing = dir.join("absent");
        assert!(matches!(ask(&missing, None).0, Verdict::Ordinary));
        let (verdict, said) = ask(&missing, token);
        assert!(matches!(verdict, Verdict::Exit(code) if code == EXIT_FAILED));
        assert!(said.contains("Nothing was dropped."), "{said}");
        assert!(said.contains("none to drop"), "{said}");
        // A record that is already solo.
        std::fs::write(
            dir.join("meta"),
            "schema=2\nlayout=lead-solo\nseat.main=lead\nlaunch_id.main=tok-m\n",
        )
        .expect("meta");
        assert!(matches!(ask(&dir, None).0, Verdict::Ordinary));
        assert!(matches!(ask(&dir, Some("")).0, Verdict::Ordinary));
        let (verdict, said) = ask(&dir, token);
        assert!(matches!(verdict, Verdict::Exit(code) if code == EXIT_FAILED));
        assert!(said.contains("already solo"), "{said}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    const UUID: &str = "0199c0de-1111-4111-8111-111111111111";
    const OTHER: &str = "0199c0de-2222-4222-8222-222222222222";

    /// A live private tmux server: the session `current` stamped `UUID`, its
    /// lead pane and a colead pane stamped for slot `worker.0`.
    struct Fence {
        rig: Rig,
        facts: Facts,
        colead: String,
    }

    fn live(tag: &str) -> Fence {
        let rig = Rig::new(tag);
        rig.must(&["set-option", "-t", "=current:", "@ae_session_uuid", UUID]);
        let colead = rig
            .must(&[
                "split-window",
                "-d",
                "-P",
                "-F",
                "#{pane_id}",
                "-t",
                "=current:",
                "exec sleep 600",
            ])
            .trim()
            .to_owned();
        rig.must(&["set-option", "-p", "-t", &colead, "@ae_slot", "worker.0"]);
        rig.must(&["set-option", "-p", "-t", &colead, "@ae_agent", "colead"]);
        let facts = Facts {
            session: "current".to_owned(),
            work_dir: String::new(),
            origin: String::new(),
            mode: String::new(),
            main_pane: String::new(),
            server: rig.server.clone(),
            global: None,
            local: None,
        };
        Fence { rig, facts, colead }
    }

    impl Fence {
        fn armed(&self, stamp: Option<SessionStamp>, pane: &str) -> Armed {
            Armed {
                seen: Seen {
                    session_id: UUID.to_owned(),
                    name: "colead".to_owned(),
                    proven: ProvenSeat {
                        slot: "worker.0".to_owned(),
                        launch_id: Some("tok-co".to_owned()),
                    },
                    pane: held(pane),
                    server: self.facts.server.clone(),
                    stamp,
                },
                accepted: Vec::new(),
                implicit: false,
            }
        }

        fn stamp(&self) -> SessionStamp {
            crate::transport::observe_session_stamp(&self.facts.server, "current")
                .expect("the stamp of the live session")
        }

        fn pane_listed(&self, pane: &str) -> bool {
            self.rig
                .must(&["list-panes", "-a", "-F", "#{pane_id}"])
                .lines()
                .any(|line| line.trim() == pane)
        }
    }

    /// The live proof reads the stamp of the session of exactly this name: the
    /// recorded uuid proves it and names its colead pane, another uuid and an
    /// unset one are refused with their own words.
    #[test]
    fn the_live_session_is_proved_by_its_stamp_uuid() {
        let fence = live("colead-live");
        let dir = fence.rig.path("meta");
        let proved = observe_live(&dir, &fence.facts, ("current", UUID, "colead")).expect("proved");
        assert_eq!(
            proved.0.as_ref().map(|stamp| stamp.uuid.as_str()),
            Some(UUID)
        );
        assert_eq!(proved.1, held(&fence.colead));
        let other = observe_live(&dir, &fence.facts, ("current", OTHER, "colead"))
            .expect_err("another recorded uuid");
        assert!(other.contains("not the recorded"), "{other}");
        fence
            .rig
            .must(&["set-option", "-u", "-t", "=current:", "@ae_session_uuid"]);
        let unset = observe_live(&dir, &fence.facts, ("current", UUID, "colead"))
            .expect_err("an unset stamp");
        assert!(unset.contains("carries no ae session uuid"), "{unset}");
    }

    /// The kill itself is fenced: with the stamp the drop proved it takes the
    /// colead pane and reads it gone; after the session was re-stamped, in
    /// another session incarnation, or on a pane re-stamped for another seat it
    /// kills nothing, says so, and the pane stays.
    #[test]
    fn the_pane_kill_is_fenced_to_the_proved_stamp_and_the_pane_stamps() {
        for tag in ["restamped", "other-session", "other-agent", "other-slot"] {
            let fence = live(&format!("colead-fence-{tag}"));
            let stamp = fence.stamp();
            let mut target = fence.colead.clone();
            match tag {
                "restamped" => {
                    fence
                        .rig
                        .must(&["set-option", "-t", "=current:", "@ae_session_uuid", OTHER]);
                }
                "other-session" => {
                    fence
                        .rig
                        .must(&["new-session", "-d", "-s", "twin", "exec sleep 600"]);
                    fence
                        .rig
                        .must(&["set-option", "-t", "=twin:", "@ae_session_uuid", UUID]);
                    target = fence
                        .rig
                        .must(&[
                            "split-window",
                            "-d",
                            "-P",
                            "-F",
                            "#{pane_id}",
                            "-t",
                            "=twin:",
                            "exec sleep 600",
                        ])
                        .trim()
                        .to_owned();
                    fence
                        .rig
                        .must(&["set-option", "-p", "-t", &target, "@ae_slot", "worker.0"]);
                    fence
                        .rig
                        .must(&["set-option", "-p", "-t", &target, "@ae_agent", "colead"]);
                }
                "other-agent" => {
                    fence.rig.must(&[
                        "set-option",
                        "-p",
                        "-t",
                        &fence.colead,
                        "@ae_agent",
                        "intruder",
                    ]);
                }
                _ => {
                    fence.rig.must(&[
                        "set-option",
                        "-p",
                        "-t",
                        &fence.colead,
                        "@ae_slot",
                        "worker.1",
                    ]);
                }
            }
            let armed = fence.armed(Some(stamp), &target);
            let mut err = Vec::new();
            let outcome = take_pane(&fence.facts, "current", &armed, &mut err).expect("writes");
            assert_eq!(outcome, Err(EXIT_FAILED), "{tag}");
            let said = String::from_utf8(err).expect("text");
            if tag == "restamped" {
                // The session is no longer the one proved: ae cannot say what
                // the pane id means, so the outcome is uncertain, not unchanged.
                assert!(said.contains("uncertain"), "{tag}: {said}");
                assert!(said.contains("roster is intact"), "{tag}: {said}");
            } else {
                assert!(said.contains("the colead stays"), "{tag}: {said}");
                assert!(said.contains("Nothing was dropped."), "{tag}: {said}");
            }
            assert!(fence.pane_listed(&target), "{tag}: the pane was killed");
        }
        let fence = live("colead-fence-control");
        let armed = fence.armed(Some(fence.stamp()), &fence.colead);
        let mut err = Vec::new();
        let outcome = take_pane(&fence.facts, "current", &armed, &mut err).expect("writes");
        assert_eq!(outcome, Ok(true), "{}", String::from_utf8_lossy(&err));
        assert!(
            !fence.pane_listed(&fence.colead),
            "the matching stamp kills"
        );
        let bare = live("colead-fence-nostamp");
        let nothing = bare.armed(None, &bare.colead);
        assert_eq!(
            take_pane(&bare.facts, "current", &nothing, &mut Vec::new()).expect("writes"),
            Err(EXIT_FAILED),
            "a drop with no proved live stamp kills nothing"
        );
        assert!(bare.pane_listed(&bare.colead));
    }

    /// The reads after the kill decide in ONE place: only a census made inside
    /// the same proved session on both sides says gone or present, and any
    /// missing read, changed stamp or doubtful census is uncertain, with its
    /// own words and no claim that nothing happened.
    #[test]
    fn the_reads_after_the_kill_decide_gone_present_or_uncertain() {
        let proved = stamp("$3", UUID);
        let reborn = stamp("$4", UUID);
        let ids = |rows: &[&str]| rows.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
        let with = ids(&["%1", "%12"]);
        let without = ids(&["%1"]);
        let fate = |before: Option<&SessionStamp>, census: Option<&[String]>, after| {
            fate_of("%12", &proved, (before, census, after))
        };
        let same = Some(&proved);
        assert_eq!(fate(same, Some(&without), same), Fate::Gone);
        assert_eq!(fate(same, Some(&with), same), Fate::Present);
        assert_eq!(fate(None, Some(&without), same), Fate::Unproven);
        assert_eq!(fate(same, None, same), Fate::Unproven);
        assert_eq!(fate(same, Some(&without), None), Fate::Unproven);
        assert_eq!(fate(Some(&reborn), Some(&without), same), Fate::Unproven);
        assert_eq!(fate(same, Some(&with), Some(&reborn)), Fate::Unproven);

        let said = |fate, ran| unfinished(fate, ran, ("pairs", "%12"));
        let present = said(Fate::Present, true);
        assert!(present.contains("the colead stays"), "{present}");
        assert!(present.contains("Nothing was dropped."), "{present}");
        assert!(present.contains("identity guard"), "{present}");
        let refused = said(Fate::Present, false);
        assert!(
            refused.contains("tmux refused the fenced kill"),
            "{refused}"
        );
        for ran in [true, false] {
            let unknown = said(Fate::Unproven, ran);
            assert!(unknown.contains("uncertain"), "{unknown}");
            assert!(unknown.contains("roster is intact"), "{unknown}");
            assert!(unknown.contains("ae pairs --solo"), "{unknown}");
            assert!(!unknown.contains("Nothing was dropped."), "{unknown}");
            assert!(!unknown.contains("the colead stays"), "{unknown}");
        }
        assert!(said(Fate::Unproven, true).contains("the fenced kill ran"));
        assert!(said(Fate::Gone, true).is_empty());
    }

    /// A record with two `session=` rows, or one that names another session,
    /// is no claim on this session, whatever its first row says.
    #[test]
    fn a_contradictory_or_foreign_session_row_refuses_before_any_probe() {
        let dir =
            std::path::PathBuf::from(format!("/tmp/ae-colead-drop-claim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the scratch dir");
        let pair = |session_rows: &str| {
            format!(
                "schema=2\n{session_rows}layout=lead-pair\nseat.main=lead\nlaunch_id.main=tok-m\nseat.worker.0=colead\nlaunch_id.worker.0=tok-co\n"
            )
        };
        let now = crate::time::Timestamp::from_epoch(1_800_000_000);
        for (tag, rows) in [
            ("twice", "session=pairs\nsession=other\n"),
            ("foreign", "session=other\n"),
        ] {
            std::fs::write(dir.join("meta"), pair(rows)).expect("meta");
            let refused = read(&dir, "pairs", now).err().expect(tag);
            assert!(
                refused.contains("does not name exactly one session 'pairs'"),
                "{tag}: {refused}"
            );
        }
        std::fs::write(dir.join("meta"), pair("session=pairs\n")).expect("meta");
        let next = read(&dir, "pairs", now).err().expect("no uuid yet");
        assert!(next.contains("canonical session uuid"), "{next}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A pair that can never be dropped says so to every caller: another fixed
    /// worker is named before the caller gate answers, and a lone colead meets
    /// that gate as before.
    #[test]
    fn a_record_that_can_never_drop_says_so_before_the_caller_gate() {
        let dir =
            std::path::PathBuf::from(format!("/tmp/ae-colead-drop-shape-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the scratch dir");
        let lone = "schema=2\nsession=pairs\nlayout=lead-pair\nseat.main=lead\nlaunch_id.main=tok-m\nseat.worker.0=colead\nlaunch_id.worker.0=tok-co\n";
        let crowded = format!("{lone}seat.worker.1=builder\nlaunch_id.worker.1=tok-b\n");
        for (tag, rows, named, gated) in [
            (
                "crowded",
                crowded.as_str(),
                "another fixed worker 'builder'",
                false,
            ),
            ("lone", lone, "is the owner's own act", true),
        ] {
            std::fs::write(dir.join("meta"), rows).expect("meta");
            let request = Request {
                dir: &dir,
                session: "pairs",
                yes: None,
                now: crate::time::Timestamp::from_epoch(1_800_000_000),
                human: false,
                bare: true,
            };
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let verdict = prepare(&request, &mut out, &mut err).expect("the writes");
            assert!(matches!(verdict, Verdict::Exit(EXIT_FAILED)), "{tag}");
            let said = String::from_utf8(err).expect("text");
            assert!(said.contains(named), "{tag}: {said}");
            assert_eq!(said.contains("owner's own act"), gated, "{tag}: {said}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A kill that landed before the rows failed to go says so, names the
    /// session, and tells the reader to run the same command again.
    #[test]
    fn a_publish_failure_after_the_kill_reports_a_partial_outcome_with_the_retry() {
        let refused = RemovalRefusal::Refused("cannot take the meta lock: busy".to_owned());
        let said = removal_failure("pairs", "colead", true, &refused);
        for word in [
            "pane of the colead 'colead' was removed",
            "was not (cannot take the meta lock: busy)",
            "Partial outcome",
            "ae pairs --solo",
            "dead colead pane counts as idle",
        ] {
            assert!(said.contains(word), "{word}: {said}");
        }
        assert!(!said.contains("Nothing was dropped."), "{said}");
    }

    /// The answer the removal gives crosses ONE seam: a refused publish after
    /// the pane is gone ends the launch with the failed exit and the partial
    /// outcome, a refused one before any kill says nothing was dropped, and a
    /// removed row set ends nothing.
    #[test]
    fn the_removal_answer_decides_the_exit_and_the_partial_outcome() {
        let mut err = Vec::new();
        let refused: Result<String, RemovalRefusal> = Err(RemovalRefusal::Refused(
            "cannot take the meta lock: busy".to_owned(),
        ));
        let code = removal_exit(&refused, ("pairs", "colead"), true, &mut err).expect("writes");
        assert_eq!(code, Some(EXIT_FAILED));
        let said = String::from_utf8(err).expect("text");
        assert!(said.contains("Partial outcome"), "{said}");
        assert!(said.contains("ae pairs --solo"), "{said}");

        let mut err = Vec::new();
        let code = removal_exit(&refused, ("pairs", "colead"), false, &mut err).expect("writes");
        assert_eq!(code, Some(EXIT_FAILED));
        let said = String::from_utf8(err).expect("text");
        assert!(said.contains("Nothing was dropped."), "{said}");
        assert!(!said.contains("Partial outcome"), "{said}");

        let mut err = Vec::new();
        let replaced: Result<String, RemovalRefusal> = Err(RemovalRefusal::Replaced {
            slot: "worker.0".to_owned(),
        });
        let code = removal_exit(&replaced, ("pairs", "colead"), true, &mut err).expect("writes");
        assert_eq!(code, Some(EXIT_FAILED));
        assert!(String::from_utf8(err).expect("text").contains("new colead"));

        let mut err = Vec::new();
        let removed: Result<String, RemovalRefusal> = Ok("worker.0".to_owned());
        let code = removal_exit(&removed, ("pairs", "colead"), true, &mut err).expect("writes");
        assert_eq!(code, None);
        assert!(err.is_empty());
    }

    /// A failure before the kill claims nothing partial and says nothing was
    /// dropped; a moved or replaced incarnation names the successor.
    #[test]
    fn a_failure_before_the_kill_says_nothing_was_dropped() {
        let refused = RemovalRefusal::Refused("cannot take the meta lock: busy".to_owned());
        let said = removal_failure("pairs", "colead", false, &refused);
        assert!(said.contains("Nothing was dropped."), "{said}");
        assert!(!said.contains("Partial outcome"), "{said}");
        let moved = RemovalRefusal::Moved {
            now: "worker.1".to_owned(),
            proven: "worker.0".to_owned(),
        };
        let said = removal_failure("pairs", "colead", true, &moved);
        assert!(
            said.contains("worker.1") && said.contains("worker.0"),
            "{said}"
        );
        let replaced = RemovalRefusal::Replaced {
            slot: "worker.0".to_owned(),
        };
        let said = removal_failure("pairs", "colead", true, &replaced);
        assert!(said.contains("new colead"), "{said}");
    }

    /// The owed refusal names every request id and its asker, never offers
    /// `-y` as the way out, and ends with the closing line a script greps.
    #[test]
    fn the_owed_refusal_lists_ids_and_never_offers_y() {
        let said = owed_refusal("colead", &[ask()]);
        assert!(said.contains("owes tracked replies"), "{said}");
        assert!(
            said.contains("ae-20261221T090000Z-deadbeef ask from lead (7s ago)"),
            "{said}"
        );
        assert!(said.contains("Nothing was dropped."), "{said}");
        assert!(said.contains("-y never covers owed replies"), "{said}");
    }

    /// The terminal question names the session and slot, the idle reading and
    /// every owed request, and ends on the `[y/N]` the prompt reads.
    #[test]
    fn the_terminal_question_names_the_session_slot_idle_reading_and_owed_asks() {
        let busy = Idle::Unproven("its composer is not shown empty");
        let said = terminal_question(("pairs", "colead"), &busy, &[ask()]);
        for word in [
            "'pairs'",
            "'colead'",
            "worker.0",
            "not proven idle",
            "ae-20261221T090000Z-deadbeef",
        ] {
            assert!(said.contains(word), "{word}: {said}");
        }
        assert!(said.ends_with("Continue? [y/N] "), "{said}");
        let idle = terminal_question(("pairs", "colead"), &Idle::Proven, &[]);
        assert!(idle.contains("It is idle."), "{idle}");
        assert!(!idle.contains("owes"), "{idle}");
    }

    /// The client prompt ends on the `(y/n)` tmux's confirm shows.
    #[test]
    fn the_client_prompt_asks_y_or_n() {
        let said = client_prompt("colead", "pairs");
        assert!(
            said.contains("'colead'") && said.contains("'pairs'"),
            "{said}"
        );
        assert!(said.ends_with("(y/n)"), "{said}");
    }

    /// The word a prompt's continuation carries names the session, the launch,
    /// the pane state and the server, differs when any of them differs
    /// (a stopped session, a missing pane and a held pane are three states),
    /// and exists only when every member can travel as one argv word.
    #[test]
    fn the_continuation_token_names_the_session_launch_pane_state_and_server() {
        let token = seen(Some("tok-co"), held("%12")).token().expect("a token");
        let head = "0199c0de-1111-4111-8111-111111111111:tok-co:";
        assert!(token.starts_with(&format!("{head}12:")), "{token}");
        let digest = token.rsplit(':').next().expect("a digest");
        assert_eq!(digest.len(), 16, "{token}");
        assert!(digest.chars().all(|ch| ch.is_ascii_hexdigit()), "{token}");
        let stopped = seen(Some("tok-co"), PaneState::Stopped)
            .token()
            .expect("token");
        let missing = seen(Some("tok-co"), PaneState::Missing)
            .token()
            .expect("token");
        assert!(stopped.starts_with(&format!("{head}s:")), "{stopped}");
        assert!(missing.starts_with(&format!("{head}n:")), "{missing}");
        assert_ne!(
            Some(token.clone()),
            seen(Some("tok-new"), held("%12")).token()
        );
        assert_ne!(
            Some(token.clone()),
            seen(Some("tok-co"), held("%13")).token()
        );
        assert_ne!(stopped, missing);
        let mut elsewhere = seen(Some("tok-co"), held("%12"));
        elsewhere.server = ServerId::Selected(crate::meta::Selector::Name("other".to_owned()));
        assert_ne!(Some(token.clone()), elsewhere.token(), "another server");
        let uuid = "0199c0de-1111-4111-8111-111111111111";
        let mut live = seen(Some("tok-co"), held("%12"));
        live.stamp = Some(stamp("$3", uuid));
        let first = live.token().expect("a token");
        assert_ne!(
            Some(token),
            live.token(),
            "a live stamp is part of the identity"
        );
        live.stamp = Some(stamp("$4", uuid));
        assert_ne!(
            Some(first.clone()),
            live.token(),
            "a reborn session of the same name"
        );
        live.stamp = Some(stamp("$3", "0199c0de-2222-4222-8222-222222222222"));
        assert_ne!(Some(first), live.token(), "another session uuid");
        assert_eq!(seen(None, held("%12")).token(), None, "no launch id");
        assert_eq!(
            seen(Some("tok co"), held("%12")).token(),
            None,
            "a space is not one word"
        );
        let mut nameless = seen(Some("tok-co"), held("%12"));
        nameless.session_id.clear();
        assert_eq!(nameless.token(), None, "no session id");
    }

    /// One whole observation names the colead pane or none; two claimants, a
    /// pane stamped for another agent and a stray stamp of the colead's own
    /// name are refused.
    #[test]
    fn a_pane_is_picked_only_from_a_whole_observation() {
        let lead = slot("%1", "main", "lead");
        let colead = slot("%2", "worker.0", "colead");
        assert_eq!(
            pick_pane(vec![lead.clone()], "colead"),
            Ok(PaneState::Missing)
        );
        assert_eq!(
            pick_pane(vec![lead.clone(), colead.clone()], "colead"),
            Ok(held("%2"))
        );
        let twin = slot("%3", "worker.0", "colead");
        assert!(
            pick_pane(vec![colead, twin], "colead")
                .expect_err("two claimants")
                .contains("two panes")
        );
        let other = slot("%4", "worker.0", "someone");
        assert!(
            pick_pane(vec![other], "colead")
                .expect_err("mismatched stamp")
                .contains("stamped 'someone'")
        );
        let stray = slot("%5", "spawned.1", "colead");
        assert!(
            pick_pane(vec![lead, stray], "colead")
                .expect_err("stray stamp")
                .contains("stamped for 'colead'")
        );
    }

    /// The retire record keeps the identity of the colead's own roster row:
    /// the lead's row beside it is not it, and a slot the record does not hold
    /// has none.
    #[test]
    fn the_retire_identity_is_the_roster_entry_of_the_colead_slot() {
        let dir = std::env::temp_dir().join(format!("ae-coleadrow-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("record dir");
        std::fs::write(
            dir.join("meta"),
            "schema=2\nlayout=lead-pair\nseat.main=lead\nprofile.main=lead-p\n\
             seat.worker.0=colead\nprofile.worker.0=co-p\n",
        )
        .expect("meta");
        let colead = recorded_entry(&dir, "worker.0").expect("the colead row");
        let absent = recorded_entry(&dir, "worker.3");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(colead.slot, "worker.0");
        assert_eq!(colead.name, "colead");
        assert_eq!(colead.profile.as_deref(), Some("co-p"));
        assert!(absent.is_none(), "{absent:?}");
    }

    /// The declaration the idle rule reads is the newest one of the colead's
    /// own seat: another seat's newer declaration is not it, a newer record of
    /// the colead that declares nothing does not hide it, an older declaration
    /// of the colead never wins over its newer one, and a log with no
    /// declaration of the colead names none.
    #[test]
    fn the_idle_rule_reads_the_newest_declaration_of_the_colead_seat_only() {
        let row = |ts: &str, actor: &str, action: &str, reference: &str, slot: &str| {
            let line = format!(
                r#"{{"ts":"2026-12-23T{ts}Z","actor":"claude:{actor}","action":"{action}","ref":"{reference}","actor_slot":"{slot}","actor_session":"pairs","actor_launch_id":"tok"}}"#
            );
            Event::parse_line(&line).expect("a readable event row")
        };
        let key = SessionKey::new("pairs", "0199c0de-1111-4111-8111-111111111111");
        let colead_working = row("09:59:00", "colead", "state", "working", "worker.0");
        let colead_done = row("10:00:00", "colead", "state", "done", "worker.0");
        let lead_working = row("10:01:00", "lead", "state", "working", "main");
        let colead_memo = row("10:02:00", "colead", "memo", "topic", "worker.0");

        let log = vec![
            colead_working,
            colead_done,
            lead_working.clone(),
            colead_memo,
        ];
        let found = newest_declaration(log, key, "colead").expect("the colead declared");
        assert_eq!(found.reference.as_deref(), Some("done"));
        assert_eq!(found.actor, "claude:colead");

        assert!(newest_declaration(vec![lead_working], key, "colead").is_none());
        assert!(newest_declaration(Vec::new(), key, "colead").is_none());
    }

    /// A declaration proves the current launch only by the launch it names, or,
    /// when it names none, by being strictly after the launch baseline. Each
    /// refusal keeps its own reason, so a swapped arm or a moved comparison
    /// shows in the text the owner reads.
    #[test]
    fn a_declaration_proves_only_the_current_launch() {
        let named = |id: &str| RoutingMember::Value(id.to_owned());
        assert_eq!(currency(&named("tok"), 5, ("tok", Some(100))), Ok(()));
        assert_eq!(
            currency(&named("old"), 500, ("tok", Some(100))),
            Err("its declaration was made by an earlier launch")
        );
        assert_eq!(
            currency(&RoutingMember::Invalid, 500, ("tok", Some(100))),
            Err("its declaration names an unreadable launch")
        );
        let absent = RoutingMember::Absent;
        assert_eq!(currency(&absent, 101, ("tok", Some(100))), Ok(()));
        assert_eq!(
            currency(&absent, 100, ("tok", Some(100))),
            Err(
                "its declaration is in the same second as its launch, so their order is not proved"
            ),
            "same second"
        );
        assert_eq!(
            currency(&absent, 99, ("tok", Some(100))),
            Err("its declaration is older than its current launch"),
            "older"
        );
        assert_eq!(
            currency(&absent, 500, ("tok", None)),
            Err("its meta records no completed launch time to date the declaration by"),
            "no baseline"
        );
    }

    const CLAUDE_RUNNING: &str = include_str!(
        "../../../tests/fixtures/harness-state/shellmark/shell1-fullscreen-2.1.357-80x24.esc"
    );
    const CLAUDE_ENDED: &str = include_str!(
        "../../../tests/fixtures/harness-state/shellmark/shell-ended-fullscreen-2.1.357-80x24.esc"
    );
    const CODEX_RUNNING: &str = include_str!(
        "../../../tests/fixtures/codex-composer/codex-background-terminal-0.180.0-80x30.esc"
    );
    const CODEX_ENDED: &str = include_str!(
        "../../../tests/fixtures/codex-composer/codex-background-ended-0.180.0-80x30.esc"
    );

    #[test]
    fn running_background_work_is_a_gap_that_names_it() {
        for (tool, raw) in [
            (ToolKind::Claude, CLAUDE_RUNNING),
            (ToolKind::Codex, CODEX_RUNNING),
        ] {
            let gap = background_gap(Some(&plain_text(raw)), tool);
            assert!(
                gap.is_some_and(|why| why.contains("background work")),
                "{tool:?}: {gap:?}"
            );
        }
    }

    #[test]
    fn ended_background_work_is_no_gap() {
        for (tool, raw) in [
            (ToolKind::Claude, CLAUDE_ENDED),
            (ToolKind::Codex, CODEX_ENDED),
        ] {
            assert_eq!(
                background_gap(Some(&plain_text(raw)), tool),
                None,
                "{tool:?}"
            );
        }
    }

    #[test]
    fn a_pane_without_a_capture_is_a_gap_that_says_it_cannot_be_read() {
        for tool in [ToolKind::Claude, ToolKind::Codex] {
            let gap = background_gap(None, tool);
            assert!(
                gap.is_some_and(|why| why.contains("read") && why.contains("background work")),
                "{tool:?}: {gap:?}"
            );
        }
    }
}
