//! The console's terminal: raw reads on a thread, the ownership reading, and
//! each act carried out. What any of it means is `console::input`'s to say.

use std::io::{IsTerminal as _, Read as _};
use std::os::fd::AsFd as _;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::input::{self, Effect, Input, Reading, Screen, Seen, Size};
use super::lane::Seat;
use super::needs::SeatRef;
use super::open::{self, Refusal};
use super::queue::{Answer, Dest, Leave, Line, Owner};
use super::shell::{Place, ShellArgv, popup_args, popup_client, refused, said};
use super::target::{self, RoleRoute, Target};
use super::waiting::Close;
use super::{Console, holder, submit};
use crate::inventory::ServerId;
use crate::relay::Reason;
use crate::tracked::ReasonClass;
use crate::{archive, clipboard, doors, lifecycle, meta, theme, time, tmux, tracked, transport};

/// Stamped terminal reads, until the terminal's input ends.
struct Reads(Option<Receiver<(Instant, Vec<u8>)>>);

/// What a wait for a read came to.
#[derive(Debug, PartialEq, Eq)]
enum Got {
    Read(Instant, Vec<u8>),
    /// The input just ended; every later wait sleeps to its deadline.
    Ended,
    Due,
}

impl Reads {
    fn wait(&mut self, deadline: Instant) -> Got {
        let left = deadline.saturating_duration_since(Instant::now());
        let Some(reads) = &self.0 else {
            std::thread::sleep(left);
            return Got::Due;
        };
        match reads.recv_timeout(left) {
            Ok((stamp, bytes)) => Got::Read(stamp, bytes),
            Err(RecvTimeoutError::Timeout) => Got::Due,
            Err(RecvTimeoutError::Disconnected) => {
                self.0 = None;
                Got::Ended
            }
        }
    }
}

/// A read `Ok(0)` that came back at least this late is the raw mode's read
/// timeout, never an end: `ae app`'s raw mode returns an empty read after
/// 100 ms without input, while a hung-up terminal answers at once.
const TICK_FLOOR: Duration = Duration::from_millis(50);

/// Fast empty reads, each a [`TICK_FLOOR`] apart, must go on this long with
/// no input between them before they end the input. One alone is no end: a
/// raw read's timeout can come back early (one ~33 ms read measured on macOS
/// under tmux), and no termios call tells a hung-up terminal from a live one
/// there, while a hung-up terminal answers empty at once, every read.
const HANGUP_AFTER: Duration = Duration::from_secs(1);

/// What an empty read means to a reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EmptyRead {
    /// The terminal waits for a byte (`ae chat`): empty is the end.
    Ends,
    /// The terminal's read times out (`ae app`): empty is usually a tick.
    MayTimeOut,
}

/// What an empty read meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ZeroRead {
    /// The read timeout: nothing was typed; read again.
    Tick,
    /// Too fast for a timeout: wait a [`TICK_FLOOR`], then read again.
    Wait,
    /// The input ended.
    Ended,
}

/// The run of fast empty reads a reader has seen: since when, if one runs.
#[derive(Debug, Default)]
pub(crate) struct Zeros {
    fast_since: Option<Instant>,
}

impl Zeros {
    /// What an empty read that took `elapsed` and returned at `now` meant.
    #[must_use]
    pub(crate) fn empty(&mut self, elapsed: Duration, now: Instant) -> ZeroRead {
        if elapsed >= TICK_FLOOR {
            self.fast_since = None;
            return ZeroRead::Tick;
        }
        let since = *self.fast_since.get_or_insert(now);
        if now.saturating_duration_since(since) >= HANGUP_AFTER {
            ZeroRead::Ended
        } else {
            ZeroRead::Wait
        }
    }

    /// A read returned bytes, or the reader was parked: whatever ran before
    /// is no evidence of an end.
    pub(crate) fn reset(&mut self) {
        self.fast_since = None;
    }
}

/// The handle that parks stdin's reader while another program owns the
/// terminal, so no key that program is sent is read here.
#[derive(Clone, Default)]
pub(crate) struct Pause(Arc<(Mutex<Parked>, Condvar)>);

/// Whether the reader is asked to park, and whether it has.
#[derive(Default)]
struct Parked {
    asked: bool,
    parked: bool,
}

impl Pause {
    fn state(&self) -> MutexGuard<'_, Parked> {
        self.0.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ask the reader to park and wait up to `within` for it to say it has.
    /// `false` takes the ask back: the reader is still reading.
    pub(crate) fn hold(&self, within: Duration) -> bool {
        let mut state = self.state();
        state.asked = true;
        self.0.1.notify_all();
        let deadline = Instant::now() + within;
        while !state.parked {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                state.asked = false;
                self.0.1.notify_all();
                return false;
            }
            state = match self.0.1.wait_timeout(state, left) {
                Ok((state, _)) => state,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
        true
    }

    /// Let the reader read again.
    pub(crate) fn release(&self) {
        let mut state = self.state();
        state.asked = false;
        self.0.1.notify_all();
    }

    /// The reader's side, between two reads: park while asked; whether it
    /// parked.
    fn checkpoint(&self) -> bool {
        let mut state = self.state();
        if !state.asked {
            return false;
        }
        state.parked = true;
        self.0.1.notify_all();
        while state.asked {
            state = self.0.1.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
        state.parked = false;
        true
    }
}

/// Read `stdin` unbuffered, stamping each read when it completes and before the
/// send that may block on a full channel: a stamp is when the read returned,
/// never when the send got through, and never how long the kernel held input.
/// Between two reads it parks while `pause` asks it to.
fn reader(
    mut stdin: std::fs::File,
    reads: &SyncSender<(Instant, Vec<u8>)>,
    pause: &Pause,
    empty: EmptyRead,
) {
    let mut buffer = [0; 4096];
    let mut zeros = Zeros::default();
    loop {
        if pause.checkpoint() {
            zeros.reset();
        }
        let started = Instant::now();
        let read = stdin.read(&mut buffer);
        if matches!(read, Ok(0)) && empty == EmptyRead::MayTimeOut {
            match zeros.empty(started.elapsed(), Instant::now()) {
                ZeroRead::Tick => continue,
                ZeroRead::Wait => {
                    std::thread::sleep(TICK_FLOOR);
                    continue;
                }
                ZeroRead::Ended => return,
            }
        }
        let stamp = Instant::now();
        crate::read_gate("@app-read");
        match read {
            Ok(0) => return,
            Ok(n) => {
                zeros.reset();
                if reads.send((stamp, buffer[..n].to_vec())).is_err() {
                    return;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

/// What the reader thread sends: each read's bytes and when it returned.
type StampedReads = Receiver<(Instant, Vec<u8>)>;

/// Stdin's raw reads, stamped, from a reader thread; `None` when stdin is
/// not a terminal ae can hold. The terminal waits for a byte, so an empty
/// read ends them.
pub(crate) fn stdin_reads() -> Option<Receiver<(Instant, Vec<u8>)>> {
    spawn_reader(EmptyRead::Ends).map(|(reads, _)| reads)
}

/// [`stdin_reads`] from a terminal whose reads time out, and the [`Pause`]
/// that parks its reader.
pub(crate) fn stdin_reads_pausable() -> Option<(StampedReads, Pause)> {
    spawn_reader(EmptyRead::MayTimeOut)
}

/// The reader thread over stdin, reading empty reads as `empty` says.
fn spawn_reader(empty: EmptyRead) -> Option<(StampedReads, Pause)> {
    let stdin = std::io::stdin();
    let owned = stdin
        .is_terminal()
        .then(|| stdin.as_fd().try_clone_to_owned())?
        .ok()?;
    let (send, reads) = sync_channel(8);
    let file = std::fs::File::from(owned);
    let pause = Pause::default();
    let parked = pause.clone();
    std::thread::spawn(move || reader(file, &send, &parked, empty));
    Some((reads, pause))
}

/// The lead pair a console asks, main seat first: exactly one seat in slot
/// `main`, and every name one an agent name may be — refused by name, never
/// dropped. The meta keeps a name verbatim, and an ask would read `%3` as a
/// pane or `--cross-session` as a flag.
pub(crate) fn pair_of(mut seats: Vec<Seat>) -> Result<Vec<Seat>, String> {
    if seats.iter().filter(|seat| seat.slot == "main").count() != 1 {
        return Err("the meta names no single main seat".to_owned());
    }
    let named = |seat: &&Seat| crate::config::is_agent_name(&seat.name);
    if let Some(bad) = seats.iter().find(|seat| !named(seat)) {
        return Err(format!("the {} seat is not an agent name", bad.slot));
    }
    seats.sort_by_key(|seat| seat.slot != "main");
    Ok(seats)
}

/// Whether `pair`, slots and names, is still the session's lead pair. A
/// seat's profile is how it runs, not where an ask goes, so a reseat of
/// either seat leaves the pair what it was; this is the one comparer.
pub(crate) fn still(pair: &[Seat], seats: Result<Vec<Seat>, String>) -> Result<(), String> {
    let now = pair_of(seats?)?;
    let same = |(was, is): (&Seat, &Seat)| was.slot == is.slot && was.name == is.name;
    if now.len() == pair.len() && pair.iter().zip(&now).all(same) {
        return Ok(());
    }
    Err("the lead pair changed since this chat opened - restart this chat".to_owned())
}

/// The writer lease on `console`'s session, taken without waiting; a refusal
/// names the app that holds it, or the lock node ae will not open. The holder
/// is named only from a record that parses; anything else reads `holder unknown`.
pub(crate) fn lease(console: &Console) -> Result<std::fs::File, String> {
    let store = crate::store::open(&console.dir);
    store.console_writer().map_err(|why| match why.kind() {
        std::io::ErrorKind::WouldBlock => {
            let at = holder_place(console);
            format!("an ae app is writing to {} ({at})", console.name)
        }
        kind => lease_unusable(kind),
    })
}

/// Whether `console`'s writer lease can be taken at all: another holder only
/// makes a waiting line wait, any other fault refuses its Send.
pub(crate) fn lease_usable(console: &Console) -> Result<(), String> {
    match crate::store::open(&console.dir).console_writer() {
        Ok(_) => Ok(()),
        Err(why) if why.kind() == std::io::ErrorKind::WouldBlock => Ok(()),
        Err(why) => Err(lease_unusable(why.kind())),
    }
}

/// Where `console`'s writer lease record says its holder is: `<session>:<window>`,
/// or `None` for a record that does not parse.
pub(crate) fn holder_at(console: &Console) -> Option<String> {
    let record = crate::store::open(&console.dir).console_writer_holder()?;
    let (session, window) = holder::parse(&record)?;
    Some(format!("{session}:{window}"))
}

/// Where a writer lease's holder sits in a refusal's words: `held at
/// <session>:<window>`, or `holder unknown` for a record that does not parse.
fn held_words(place: Option<&str>) -> String {
    place.map_or_else(
        || "holder unknown".to_owned(),
        |place| format!("held at {place}"),
    )
}

/// [`held_words`] of the record `console`'s writer lease keeps now.
fn holder_place(console: &Console) -> String {
    held_words(holder_at(console).as_deref())
}

/// Why the writer lease could not be taken, for any kind but another holder.
fn lease_unusable(kind: std::io::ErrorKind) -> String {
    match kind {
        std::io::ErrorKind::InvalidInput => "the writer lease is not a regular file".to_owned(),
        kind => format!("the writer lease could not be taken ({kind})"),
    }
}

/// What an `ae app`'s submit holds from its admission through that ask's
/// delivery: the writer lease, then the admission lock, each taken without
/// waiting so the loop's thread never stalls on either. Another holder of
/// either refuses at once, naming the lease's recorded holder when it is the
/// lease; an admission refused lets the lease go with it.
///
/// # Errors
///
/// Why the submit may not start now.
pub(crate) fn send_locks(console: &Console) -> Result<(std::fs::File, std::fs::File), String> {
    send_locks_classed(console).map_err(|why| why.text)
}

/// [`send_locks`], its refusal classed by the arm that failed: another holder
/// of either lock is `held`, a lock ae cannot take for another cause `other`.
pub(crate) fn send_locks_classed(
    console: &Console,
) -> Result<(std::fs::File, std::fs::File), Reason> {
    send_locks_placed(console).map_err(|(why, _)| why)
}

/// [`send_locks_classed`], and with a refusal the place of the lease's holder,
/// `<session>:<window>`. Only a refusal by the writer lease itself names one,
/// from the one read its own words use: a refused admission names none,
/// whatever record the free lease keeps from a holder that is gone.
pub(crate) fn send_locks_placed(
    console: &Console,
) -> Result<(std::fs::File, std::fs::File), (Reason, Option<String>)> {
    let store = crate::store::open(&console.dir);
    let busy = |at: String| {
        Reason::new(
            ReasonClass::Held,
            format!(
                "another window is sending to {}{at} — Enter retries",
                console.name
            ),
        )
    };
    let lease = store.console_writer().map_err(|why| match why.kind() {
        std::io::ErrorKind::WouldBlock => {
            let place = holder_at(console);
            (busy(format!(" ({})", held_words(place.as_deref()))), place)
        }
        kind => (Reason::new(ReasonClass::Other, lease_unusable(kind)), None),
    })?;
    let admission = store
        .console_admission_now()
        .map_err(|why| match why.kind() {
            std::io::ErrorKind::WouldBlock => (busy(String::new()), None),
            _ => (
                Reason::new(
                    ReasonClass::Other,
                    format!("the chat admission lock is not free ({why})"),
                ),
                None,
            ),
        })?;
    Ok((lease, admission))
}

/// Whether `console`'s pane `me` owns its session's input on `server`:
/// `None` when tmux did not answer.
pub(crate) fn owns(
    console: &Console,
    server: Option<&ServerId>,
    me: Option<&str>,
) -> Option<Result<(), String>> {
    let server = server?;
    let panes = transport::observe_window_panes(server, &console.name)?;
    let stamp = transport::observe_session_option(server, &console.name, theme::SESSION_ID_OPTION)?;
    Some(submit::owner(&panes, me, &stamp, &console.uuid))
}

/// Run `line`, the human's own command, in the session's work dir `dir`: a
/// popup on the tmux client whose active pane is `place`'s, or a detached
/// `/bin/sh` outside tmux. What to say when it started. The line goes to tmux
/// or the shell and nowhere else: it is never journaled, drafted or sent.
///
/// # Errors
///
/// Why nothing started.
pub(crate) fn shell(
    place: Place<'_>,
    dir: &str,
    line: &str,
) -> Result<(String, Option<transport::ShellWatch>), String> {
    if !lifecycle::dir_exists(std::path::Path::new(dir)) {
        return Err(format!("its work dir {dir} is gone"));
    }
    let Place::Tmux { server, pane } = place else {
        let argv = ShellArgv::of(line).ok_or("a fact failed its grammar")?;
        if let Some(watch) = transport::run_shell_line(&argv, std::path::Path::new(dir)) {
            return Ok((format!("! {line} - running in {dir}"), Some(watch)));
        }
        return Err("/bin/sh did not start".to_owned());
    };
    let clients = transport::observe_clients(server).ok_or("the tmux clients did not answer")?;
    let client = popup_client(&clients, pane)?;
    let args = popup_args(server, &client, dir, line).ok_or("a fact failed its grammar")?;
    if transport::open_popup(server, &args) {
        Ok((said(line, true), None))
    } else {
        Err("tmux did not start".to_owned())
    }
}

/// `seat`'s pane in `console`'s session on `server`, proven against the meta
/// and tmux NOW: the one proof `/open` makes, in the chat and in the app.
pub(crate) fn prove_open(
    server: &ServerId,
    console: &Console,
    seat: &SeatRef,
) -> Result<open::Target, Refusal> {
    let Ok(bytes) = meta::read_bytes(&console.dir) else {
        return Err(Refusal::Unread("the meta".to_owned()));
    };
    if archive::canonical_uuid(&lifecycle::meta_value(&bytes, "session_id")) != console.uuid {
        return Err(Refusal::SessionReplaced);
    }
    let meta = meta::Meta::parse(&String::from_utf8_lossy(&bytes));
    let session = &console.name;
    let session_id = transport::observe_session_id(server, session);
    let stamp = transport::observe_session_option(server, session, theme::SESSION_ID_OPTION);
    let slots = transport::observe_slots(server, session);
    let panes = transport::observe_window_panes(server, session);
    let members = transport::observe_picker_panes(server);
    open::target(&open::Facts {
        seat,
        roster: meta.roster(),
        bound_uuid: &console.uuid,
        session_id: session_id.as_deref(),
        uuid_stamp: stamp.as_deref(),
        slots: slots.as_deref(),
        panes: panes.as_deref(),
        members: members.as_deref(),
    })
}

/// One ask a writer with no composer of its own carries into the shared chat
/// of session `session` (a chat bridge): the incarnation and lead pair it
/// resolved, the seat it named if any, and the request id it mints.
pub(crate) struct External<'a> {
    pub(crate) dir: &'a std::path::Path,
    pub(crate) session: &'a str,
    pub(crate) session_id: &'a str,
    pub(crate) pair: &'a [String],
    pub(crate) seat: Option<&'a str>,
    pub(crate) body: String,
    pub(crate) forwarded: bool,
    pub(crate) minted: (time::Timestamp, u64),
}

/// What the plain-line router weighs, per pair seat in the pair's order: the
/// verdict `ae list` shows and the judged quota.
pub(crate) struct Standing {
    pub(crate) takes: Vec<crate::app::route::Take>,
    pub(crate) quota: Vec<Option<f64>>,
}

/// One external ask, carried or found already carried.
#[derive(Debug)]
pub(crate) struct Carried {
    pub(crate) id: String,
    pub(crate) seat: String,
    /// What the router said of its choice, when it said anything.
    pub(crate) note: Option<String>,
    pub(crate) outcome: submit::Outcome,
    /// The journal already recorded this ask: nothing was carried again.
    pub(crate) replayed: bool,
    /// What the carry wrote of itself, a failed delivery's own lines first:
    /// empty for a replay.
    pub(crate) wrote: String,
    /// What held a refused attempt, independent of the diagnostic's wording.
    pub(crate) wait: Option<tracked::WaitClass>,
}

/// [`submit_external_with`] on the world as it stands: the fleet's verdicts,
/// the pair's quota and the helpers' tracked path. Only delivery sees the quote.
///
/// # Errors
///
/// Why nothing was carried.
pub(crate) fn submit_external(
    root: &std::path::Path,
    ask: External<'_>,
    quote: Option<&str>,
) -> Result<Carried, String> {
    let (dir, session, pair) = (ask.dir, ask.session, ask.pair);
    let mut wrote = String::new();
    let mut wait = None;
    let mut carried = submit_external_with(
        ask,
        || read_standing(root, dir, session, pair),
        |carry| {
            let (said, _, failed) = carry.run_framed(quote);
            wait = failed.as_ref().and_then(|failure| failure.wait);
            wrote = failed.map_or_else(|| said.clone(), |failed| failed.said);
            said
        },
    )?;
    // The phone hears it too: a seat at its limit takes the line only much later. Only the
    // answer to a line sent now carries a note.
    if !carried.replayed && matches!(carried.outcome, submit::Outcome::Sent(..)) {
        carried.note = limit_note_in(root, session, &carried.seat).or(carried.note);
    }
    Ok(Carried {
        wrote,
        wait,
        ..carried
    })
}

/// What the person hears when their line goes to a seat at its usage limit.
fn limit_note_in(root: &std::path::Path, session: &str, seat: &str) -> Option<String> {
    let (_, world) = crate::fleet_read::current_world(root);
    let entry = world.sessions.iter().find(|entry| entry.name == session)?;
    entry.limit_note(seat)
}

/// The fleet's verdict and the judged quota of each `pair` seat of `session`.
fn read_standing(
    root: &std::path::Path,
    dir: &std::path::Path,
    session: &str,
    pair: &[String],
) -> Standing {
    let (_, world) = crate::fleet_read::current_world(root);
    let entry = world.sessions.iter().find(|entry| entry.name == session);
    let agents = entry.map(|entry| entry.agents.as_slice());
    let takes = pair
        .iter()
        .map(|name| {
            let agent = agents.and_then(|agents| agents.iter().find(|a| a.name == *name));
            crate::app::route::take(agent)
        })
        .collect();
    let read = crate::autoreseat::leg::pair_pressure(root, dir, time::Timestamp::now());
    let quota = pair
        .iter()
        .map(|name| {
            read.iter()
                .find(|(seat, _)| seat == name)
                .and_then(|(_, used)| *used)
        })
        .collect();
    Standing { takes, quota }
}

/// Carry `ask` into its session's shared chat through the console's own
/// admission and the helpers' tracked path, as the console: the seat it names,
/// else `decide` uses `standing` and the newest open ask in the journal.
/// The phone sees neither waiting cards nor the app's painted address.
/// Under the admission lock the incarnation of the session
/// and the lead pair are proven to be the ones `ask` resolved, and an ask the
/// journal already records under the same request id is answered from that
/// record and never carried again.
///
/// # Errors
///
/// Why nothing was carried.
pub(crate) fn submit_external_with(
    ask: External<'_>,
    standing: impl FnOnce() -> Standing,
    carry: impl FnOnce(Carry) -> String,
) -> Result<Carried, String> {
    let uuid = archive::canonical_uuid(ask.session_id);
    if uuid.is_empty() {
        return Err("the session records no usable session id".to_owned());
    }
    let console = Console::bound(ask.session.to_owned(), ask.dir.to_owned(), uuid);
    let Some(main) = ask.pair.first() else {
        return Err("the session has no lead pair".to_owned());
    };
    let text = if ask.forwarded {
        crate::relay::quoted(&ask.body)
    } else {
        ask.body
    };
    let (mut seat, body, note) = match ask.seat {
        Some(seat) if ask.pair.iter().any(|name| name == seat) => (seat.to_owned(), text, None),
        Some(seat) => return Err(format!("{seat} is not a lead-pair seat of {}", ask.session)),
        None => {
            let events = super::snapshot_in(&mut console.held.borrow_mut(), ask.dir)?;
            let items = super::lane::thread_items(&events);
            let Standing { takes, quota } = standing();
            let weighed: Vec<_> = ask
                .pair
                .iter()
                .zip(takes)
                .map(|(name, take)| (name.as_str(), take))
                .collect();
            let route =
                crate::app::route::decide(&weighed, &quota, crate::app::route::thread_seat(&items));
            let seat = if route.seat.is_empty() {
                main.clone()
            } else {
                route.seat
            };
            let body = match route.prefix {
                Some(prefix) => format!("{prefix}\n{text}"),
                None => text,
            };
            (seat, body, route.note)
        }
    };
    let mut ask_carry = Carry::minted(&console, &seat, body, ask.minted);
    if ask.forwarded {
        ask_carry.forwarded = true;
        ask_carry.body = format!("{}\n{}", tracked::FORWARDED, ask_carry.body);
    }
    let id = ask_carry.id().to_owned();
    let owns = || {
        let now = pair_of(console.seats()?)?;
        let names = now.iter().map(|seat| seat.name.as_str());
        if !names.eq(ask.pair.iter().map(String::as_str)) {
            return Err("the lead pair changed since the message was routed".to_owned());
        }
        let name = console.name();
        let routed = tracked::named_server(console.dir(), name, name);
        routed.map(drop).map_err(|why| why.message())
    };
    let admitted = submit::admit_external(
        &mut console.held.borrow_mut(),
        ask.dir,
        ask.session,
        &id,
        owns,
    )?;
    let (outcome, replayed) = match admitted {
        submit::Admission::Recorded(outcome) => {
            if let Some(recipient) = recorded_seat(&console, ask.pair, &id) {
                seat = recipient;
            }
            (outcome, true)
        }
        submit::Admission::Fresh(admitted) => {
            let outcome = admitted.finish(&mut console.held.borrow_mut(), &id, || carry(ask_carry));
            (outcome, false)
        }
    };
    Ok(Carried {
        id,
        seat,
        note,
        outcome,
        replayed,
        wrote: String::new(),
        wait: None,
    })
}

/// Admission kept its locked read here. Only the opening proves whom to
/// report and whether to book the main seat's reply watch. A steer alone or
/// an unproved recipient keeps the route, never a second delivery.
fn recorded_seat(console: &Console, pair: &[String], id: &str) -> Option<String> {
    let held = console.held.borrow();
    let (opening, _) = held
        .events()
        .into_iter()
        .zip(held.origins())
        .rfind(|(event, origin)| {
            **origin == crate::events::OriginMember::Absent
                && event.actor == tracked::CONSOLE_SINK
                && event.action == tracked::Kind::Ask.action()
                && event.reference.as_deref() == Some(id)
        })?;
    let index = match opening.target_slot.value()? {
        "main" => 0,
        "worker.0" => 1,
        _ => return None,
    };
    if opening.target_session_id.is_present()
        && opening.target_session_id.value() != Some(console.uuid())
    {
        return None;
    }
    opening.target.filter(|name| pair.get(index) == Some(name))
}

/// One ask of a seat, owned whole and ready to be carried: everything the
/// helpers' tracked path takes, so it can run on another thread.
pub(crate) struct Carry {
    dir: std::path::PathBuf,
    session: String,
    seat: String,
    body: String,
    id: String,
    now: time::Timestamp,
    entropy: u64,
    /// The relay this ask carries, recorded on the opening.
    relay: Option<tracked::RelayStamp>,
    forwarded: bool,
    redirect: Option<RoleRoute>,
}

impl Carry {
    /// The ask of `seat` from `console`, under a request id minted now.
    #[cfg_attr(not(test), expect(dead_code, reason = "the relay tests carry one ask"))]
    pub(crate) fn of(console: &Console, seat: &str, body: String) -> Self {
        Self::minted(
            console,
            seat,
            body,
            (time::Timestamp::now(), crate::entropy()),
        )
    }

    /// The ask of `seat` from `console`, under the request id `minted` names.
    fn minted(
        console: &Console,
        seat: &str,
        body: String,
        (now, entropy): (time::Timestamp, u64),
    ) -> Self {
        Self {
            dir: console.dir.clone(),
            session: console.name.clone(),
            seat: seat.to_owned(),
            body,
            id: tracked::request_id(tracked::Kind::Ask.id_prefix(), now, entropy),
            now,
            entropy,
            relay: None,
            forwarded: false,
            redirect: None,
        }
    }

    /// The ask an orchestrator relays to `seat`, under the request id it
    /// claimed; `body` is the ae-rendered sections, and the opening records
    /// `relay`.
    pub(crate) fn relayed(
        console: &Console,
        seat: &str,
        body: String,
        minted: (time::Timestamp, u64),
        relay: tracked::RelayStamp,
    ) -> Self {
        Self {
            relay: Some(relay),
            ..Self::minted(console, seat, body, minted)
        }
    }

    /// A waiting line's ask of `seat` from `console`, under the request id
    /// its Send minted from `minted`, so every attempt carries the same id.
    pub(crate) fn waiting(
        console: &Console,
        seat: &str,
        body: String,
        minted: (time::Timestamp, u64),
    ) -> Self {
        Self::minted(console, seat, body, minted)
    }

    /// Carry a waiting line's ask to the seat `bound` names, as its Send
    /// bound it: unattended under [`crate::deliver::Policy::QUEUED`], or,
    /// `attended`, a direct line's one carry. A queued line the queue chose to
    /// steer into the seat's running turn carries its `steering`. Also what
    /// the carry said when it returned before any delivery began.
    pub(crate) fn run_waiting<'a>(
        self,
        bound: &'a tracked::Bound,
        attended: bool,
        steering: Option<crate::deliver::steer::Steering<'a>>,
    ) -> (
        String,
        Option<tracked::Receipt>,
        Option<tracked::Failed>,
        Option<String>,
    ) {
        let sender = tracked::Sender {
            display: tracked::CONSOLE_SINK.to_owned(),
            slot: String::new(),
            session: self.session,
        };
        let (tail, mut said) = ([self.seat, self.body], Vec::new());
        let mut receipt = self
            .redirect
            .as_ref()
            .map(|_| tracked::Receipt::NotDelivered);
        let (mut failed, mut before) = (None, None);
        let extra = tracked::Extra {
            relay: None,
            receipt: Some(&mut receipt),
            failed: Some(&mut failed),
            seat: None,
            role: self.redirect.as_ref().map(RoleRoute::pin),
            origin: None,
            forwarded: self.forwarded,
            telegram_quote: None,
            direct: false,
            before: Some(&mut before),
        };
        let carried = tracked::Carried {
            queued: Some(bound),
            steering,
            ..tracked::Carried::default()
        };
        let (kind, own) = (tracked::Kind::Ask, own_session(&self.dir));
        let (dir, sink) = (&self.dir, &mut std::io::sink());
        let run = if attended {
            let defer = send_defer();
            tracked::run_attended(
                kind,
                dir,
                &tail,
                Some(&sender),
                &own,
                self.now,
                self.entropy,
                defer,
                extra,
                carried,
                sink,
                &mut said,
            )
        } else {
            let defer = crate::deliver::QUEUED_DEFER;
            tracked::run_carried(
                kind,
                dir,
                &tail,
                Some(&sender),
                &own,
                self.now,
                self.entropy,
                defer,
                extra,
                carried,
                sink,
                &mut said,
            )
        };
        if let Err(why) = run {
            said.extend(why.to_string().bytes());
        }
        (
            String::from_utf8_lossy(&said).into_owned(),
            receipt,
            failed,
            before,
        )
    }

    pub(crate) fn bind_role(mut self, route: Option<RoleRoute>) -> Self {
        self.redirect = route;
        self
    }

    /// The request id this ask is recorded under.
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    /// The seat this ask goes to.
    #[cfg_attr(not(test), expect(dead_code, reason = "read by the ingress tests"))]
    pub(crate) fn seat(&self) -> &str {
        &self.seat
    }

    /// The text this ask carries.
    #[cfg_attr(not(test), expect(dead_code, reason = "read by the ingress tests"))]
    pub(crate) fn body(&self) -> &str {
        &self.body
    }

    /// Carry the ask through the helpers' own tracked path, as the console,
    /// and say what the path wrote to its error stream.
    #[cfg_attr(not(test), expect(dead_code, reason = "the app tests' stock carry"))]
    pub(crate) fn run(self) -> String {
        self.run_typed().0
    }

    /// [`Carry::run`], and what the delivery did to the seat's input: `None`
    /// when it never began.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the ingress tests read its receipt")
    )]
    pub(crate) fn run_typed(self) -> (String, Option<tracked::Receipt>) {
        let (said, receipt, _) = self.run_relayed();
        (said, receipt)
    }

    /// [`Carry::run_typed`], and a failed delivery's [`tracked::Failed`]: what
    /// its variant names and exactly what the delivery itself wrote.
    pub(crate) fn run_relayed(self) -> (String, Option<tracked::Receipt>, Option<tracked::Failed>) {
        self.run_framed(None)
    }

    fn run_framed(
        self,
        quote: Option<&str>,
    ) -> (String, Option<tracked::Receipt>, Option<tracked::Failed>) {
        let sender = tracked::Sender {
            display: tracked::CONSOLE_SINK.to_owned(),
            slot: String::new(),
            session: self.session,
        };
        let (tail, mut said) = ([self.seat, self.body], Vec::new());
        let mut receipt = self
            .redirect
            .as_ref()
            .map(|_| tracked::Receipt::NotDelivered);
        let mut failed = None;
        let extra = tracked::Extra {
            relay: self.relay.as_ref(),
            receipt: Some(&mut receipt),
            failed: Some(&mut failed),
            seat: None,
            role: self.redirect.as_ref().map(RoleRoute::pin),
            origin: None,
            forwarded: self.forwarded,
            telegram_quote: quote,
            direct: false,
            before: None,
        };
        let run = tracked::run_with(
            tracked::Kind::Ask,
            &self.dir,
            &tail,
            Some(&sender),
            &own_session(&self.dir),
            self.now,
            self.entropy,
            send_defer(),
            extra,
            &mut std::io::sink(),
            &mut said,
        );
        if let Err(why) = run {
            said.extend(why.to_string().bytes());
        }
        (String::from_utf8_lossy(&said).into_owned(), receipt, failed)
    }
}

/// The writer lease and admission lock a relay holds on its target's chat
/// from its admission through its read-back.
pub(crate) struct RelayAdmitted {
    _lease: std::fs::File,
    _admission: std::fs::File,
}

/// Admit one relayed ask of `seat` into `console`'s session: the writer lease
/// and the admission lock, both without waiting, then, under them, the
/// incarnation the relay claimed — meta and tmux stamp both `console`'s uuid
/// on the recorded server — `pair` still the lead pair with `seat` in it,
/// `caller` re-proving the orchestrator, and the relay cap. `owner` says the
/// ask carries the owner's words, so a full cap is recorded for `seat`.
///
/// # Errors
///
/// Why nothing may be delivered.
pub(crate) fn admit_relay(
    console: &Console,
    pair: &[Seat],
    (seat, owner): (&str, bool),
    caller: impl FnOnce() -> Result<(), Reason>,
) -> Result<RelayAdmitted, Reason> {
    let stamp = |server: &ServerId, name: &str| {
        transport::observe_session_option(server, name, theme::SESSION_ID_OPTION)
    };
    admit_relay_with(console, pair, (seat, owner), caller, stamp)
}

/// [`admit_relay`], the target's tmux stamp read through `stamp`.
fn admit_relay_with(
    console: &Console,
    pair: &[Seat],
    (seat, owner): (&str, bool),
    caller: impl FnOnce() -> Result<(), Reason>,
    stamp: impl FnOnce(&ServerId, &str) -> Option<String>,
) -> Result<RelayAdmitted, Reason> {
    let (lease, admission) = send_locks_classed(console)?;
    let owns = || reprove_target(console, pair, seat, caller, stamp);
    submit::admit_relay(
        &mut console.held.borrow_mut(),
        &console.dir,
        &console.name,
        pair.iter().find(|lead| owner && lead.name == seat),
        owns,
    )?;
    Ok(RelayAdmitted {
        _lease: lease,
        _admission: admission,
    })
}

/// A target whose recorded server does not resolve: every resolve error is a
/// target that is not there, in the resolver's own words.
fn resolve_refusal(why: &tracked::ResolveError) -> Reason {
    Reason::new(ReasonClass::TargetMissing, why.message())
}

/// Under the target's locks, in order: `caller` re-proves the orchestrator,
/// then the incarnation the relay claimed (meta, then the tmux stamp `stamp`
/// reads on the recorded server), then the lead pair with `seat` in it.
/// Each refusal is classed where it is made.
fn reprove_target(
    console: &Console,
    pair: &[Seat],
    seat: &str,
    caller: impl FnOnce() -> Result<(), Reason>,
    stamp: impl FnOnce(&ServerId, &str) -> Option<String>,
) -> Result<(), Reason> {
    use crate::tracked::ReasonClass::{SessionReplaced, TargetMissing};
    caller()?;
    let bytes = meta::read_bytes(&console.dir)
        .map_err(|_| Reason::new(TargetMissing, "the target meta did not answer"))?;
    if archive::canonical_uuid(&lifecycle::meta_value(&bytes, "session_id")) != console.uuid {
        return Err(Reason::new(
            SessionReplaced,
            "the target session was replaced",
        ));
    }
    let name = console.name();
    let server =
        tracked::named_server(console.dir(), name, name).map_err(|why| resolve_refusal(&why))?;
    let stamp = stamp(&server, name);
    if stamp.as_deref().map(archive::canonical_uuid).as_deref() != Some(console.uuid.as_str()) {
        return Err(Reason::new(
            SessionReplaced,
            "the target session's tmux stamp is not the claimed one",
        ));
    }
    let seats = console.seats_classed()?;
    still(pair, Ok(seats)).map_err(|why| Reason::new(TargetMissing, why))?;
    if !pair.iter().any(|lead| lead.name == seat) {
        return Err(Reason::new(
            TargetMissing,
            format!("{seat} is no longer a lead-pair seat"),
        ));
    }
    Ok(())
}

/// A console that takes input from its terminal.
pub(super) struct Term {
    root: Option<PathBuf>,
    input: Input,
    recovery: submit::Recovery,
    clipboard: clipboard::Job<Instant>,
    /// Text for the next OSC 52 write when this terminal is outside tmux.
    clip: Option<String>,
    pair: Vec<Seat>,
    reads: Reads,
    server: Option<ServerId>,
    /// This console's own pane.
    me: Option<String>,
    /// What the last paint left on the terminal.
    screen: Screen,
}

impl Term {
    pub(super) fn follow_draft(&mut self, old: &std::path::Path, new: &std::path::Path) {
        if let Some(name) = old.file_name().and_then(|name| name.to_str()) {
            self.input.follow_draft(name, new);
        }
    }

    /// Input on this process's terminal for `console`'s lead pair. `Err` is
    /// the line saying why there is none: no usable pair, or no terminal.
    pub(super) fn start(console: &Console, root: PathBuf) -> Result<Self, String> {
        let off = |why: &str| format!("input off: {why}; this chat only reads\n");
        let pair = console.seats().and_then(pair_of).map_err(|why| off(&why))?;
        let Some(reads) = stdin_reads() else {
            return Err(off("stdin is not a terminal"));
        };
        let declared = doors::declared_server(crate::shape::current());
        let server = doors::launch_target(declared.as_ref());
        let me = doors::calling_pane_id();
        let parked = server
            .as_ref()
            .zip(me.as_deref())
            .is_some_and(|(server, me)| {
                let option = tmux::CHAT_PARKED_OPTION;
                // Unset answers empty; no answer leaves the line alone.
                transport::observe_pane_option(server, me, option).as_deref() != Some("")
            });
        Ok(Self {
            root: Some(root),
            input: Input::new(pair.iter().map(|seat| seat.name.clone()).collect()),
            recovery: crate::console::submit::Recovery::chat(parked),
            clipboard: None,
            clip: None,
            pair,
            reads: Reads(Some(reads)),
            server,
            me,
            screen: Screen::styled(console.printed.style().clone()),
        })
    }

    /// Whether this console owns its session's input: `None` when tmux did
    /// not answer.
    fn owns(&self, console: &Console) -> Option<Result<(), String>> {
        owns(console, self.server.as_ref(), self.me.as_deref())
    }

    /// Read ownership now and take the answer.
    pub(super) fn tick(&mut self, console: &Console) -> Vec<Effect> {
        if let Some(seats) = &console.roster {
            self.input.set_seats(seats.clone());
        }
        self.input.set_asking(console.printed.asking());
        let reading = match self.owns(console) {
            None => Reading::Unknown,
            Some(Ok(())) => Reading::Owner,
            Some(Err(why)) => Reading::NotOwner(why),
        };
        let mut effects = self.take(console, reading);
        effects.extend(self.refresh_targets(console));
        effects.extend(self.notice_waiting(console));
        effects
    }

    /// The quiet line for the kept lines no window holds, said once per change.
    fn notice_waiting(&mut self, console: &Console) -> Option<Effect> {
        let behind = self.input.offering();
        let typing = !behind && !self.input.draft().is_empty();
        if !self.input.taking() || self.recovery.parked || typing {
            return None;
        }
        let count = crate::lifecycle::waiting_lines(console.dir())?;
        let words = super::input::waiting_words(count, behind);
        let same = std::mem::replace(&mut self.input.quiet, words.clone()) == words;
        words.filter(|_| !same).map(Effect::Print)
    }

    /// The oldest kept line no window holds, offered if the composer can take it.
    fn claim_kept(&mut self, console: &Console) -> Vec<Effect> {
        if !self.input.taking() || self.input.offering() || !self.input.draft().is_empty() {
            return Vec::new();
        }
        let claimed = self
            .recovery
            .record(console.dir())
            .and_then(|record| submit::next_offer(&record).map_err(|why| why.to_string()));
        let Ok(Some(claim)) = claimed else {
            return Vec::new();
        };
        self.input.offer_found();
        let mut effects = self.input.restore_found(claim, "(prefix H)");
        effects.extend(self.notice_waiting(console));
        effects
    }

    /// Follow the fleet on the console's existing pass, independently of keys.
    fn refresh_targets(&mut self, console: &Console) -> Option<Effect> {
        let root = self.root.as_deref()?;
        let holder = crate::settings_menu::role_holder(root);
        let target = holder
            .as_ref()
            .ok()
            .map(|name| Target::of(&console.name, name.as_deref() == Some(&console.name)))
            .or_else(|| {
                self.input
                    .target()
                    .is_none()
                    .then(|| Target::of(&console.name, false))
            });
        let notice = target.and_then(|target| {
            let switched = self.input.target().is_some_and(|old| *old != target);
            let notice =
                switched.then(|| Effect::Print(format!("Target: {}", target::label(&target))));
            self.input.set_target(target);
            notice
        });
        let snapshot = crate::fleet_read::live_sessions(root);
        let running = snapshot
            .sessions
            .iter()
            .filter(|entry| entry.status == crate::digest::Status::Running)
            .map(|entry| &entry.candidate);
        let route = holder
            .ok()
            .flatten()
            .as_deref()
            .filter(|name| *name != console.name)
            .and_then(|name| {
                let record = running
                    .clone()
                    .filter(|candidate| candidate.name == name)
                    .find_map(|candidate| candidate.durable.as_ref())?;
                let dir = &record.path;
                let proof = target::prove_role(root, name, dir).ok()?;
                let other = Console::bound(name.to_owned(), dir.clone(), proof.0.clone());
                RoleRoute::bind(root, name, dir, proof, other.seats().ok()?)
            });
        self.input.set_route(route);
        self.input.set_running(Some(
            running.map(|candidate| candidate.name.clone()).collect(),
        ));
        notice
    }

    /// Take a fresh ownership `reading`; a promotion also restores the kept draft.
    fn take(&mut self, console: &Console, reading: Reading) -> Vec<Effect> {
        let was = self.input.taking();
        let mut effects = self.input.tick(reading, Instant::now());
        crate::clipboard::sweep(&mut self.input);
        let mut fresh = !was && self.input.taking() && !self.recovery.parked;
        if self.recovery.parked
            && self.input.taking()
            && self.input.draft().is_empty()
            && self.chat_shown(console)
        {
            (self.recovery.parked, fresh) = (false, true);
        }
        if fresh {
            if self.input.offering() {
                effects.extend(self.input.reoffer());
            } else if self.input.draft().is_empty() {
                effects.extend(self.recover(console));
            }
        }
        effects
    }

    /// Whether a line is kept here and a person's client shows this chat.
    fn chat_shown(&self, console: &Console) -> bool {
        let at = self.server.as_ref().zip(self.me.as_deref());
        !crate::store::draft_lines(console.dir()).is_empty()
            && at.is_some_and(|(server, me)| transport::pane_shown(server, &console.name, me))
    }

    /// This process's own kept line, else the oldest orphan's claim offered.
    fn recover(&mut self, console: &Console) -> Vec<Effect> {
        let record = match self.recovery.record(&console.dir) {
            Ok(record) => record,
            Err(why) => return self.input.restore(submit::Draft::Refused(why)),
        };
        let found = self.recovery.find(&record);
        self.input.restore_found(found, "(prefix H)")
    }

    /// Wait for the terminal until `deadline`; what its input did, every ask
    /// and close already carried out, or `None` when nothing was read and
    /// nothing happened. A read is always `Some`, so typed text is painted at
    /// once.
    pub(super) fn wait(&mut self, console: &mut Console, deadline: Instant) -> Option<Vec<Effect>> {
        let epoch = self.input.writer_epoch();
        if let Some(answer) = crate::clipboard::poll(&mut self.clipboard, epoch.as_ref())
            && self.owned(console).is_ok()
        {
            let result = crate::clipboard::finish(&mut self.input, answer);
            return Some(
                result
                    .err()
                    .map(|why| Effect::Print(format!("refused: {why}")))
                    .into_iter()
                    .collect(),
            );
        }
        let deadline = if self.clipboard.is_some() {
            deadline.min(Instant::now() + std::time::Duration::from_millis(100))
        } else {
            deadline
        };
        let deadline = if self.input.takes_escape() {
            deadline.min(Instant::now() + input::ESC_IDLE)
        } else {
            deadline
        };
        let deadline = if self.queue_busy() {
            deadline.min(Instant::now() + QUEUE_TICK)
        } else {
            deadline
        };
        let got = self.reads.wait(deadline);
        let read = got != Got::Due;
        let effects = match got {
            Got::Read(stamp, bytes) => {
                let reading_image = self
                    .clipboard
                    .as_ref()
                    .is_some_and(|(owner, _)| Some(*owner) == epoch);
                self.input
                    .chunk_with_clipboard(&bytes, stamp, reading_image)
            }
            Got::Ended => self.input.closed(),
            Got::Due => self.input.idle(Instant::now()),
        };
        crate::clipboard::sweep(&mut self.input);
        let act = |effect| match effect {
            Effect::DiscardDraft => {
                let result = self.owned(console).and_then(|()| {
                    self.recovery
                        .record(&console.dir)?
                        .clear()
                        .map_err(|why| why.to_string())
                });
                match result {
                    Ok(()) => {
                        self.input.discarded();
                        Effect::Print("kept line discarded".to_owned())
                    }
                    Err(why) => Effect::Print(format!("refused: {why}")),
                }
            }
            Effect::ImagePaste => {
                if self.owned(console).is_ok()
                    && let Some(epoch) = self.input.writer_epoch()
                {
                    crate::clipboard::start(&mut self.clipboard, epoch, console.dir().to_owned());
                }
                Effect::ImagePaste
            }
            Effect::Ask { raw, seat, body } => self.ask(console, &raw, &seat, body),
            Effect::Redirect { raw, body } => self.redirect(console, &raw, body),
            effect @ (Effect::Quit
            | Effect::Retry(_)
            | Effect::Confirm { .. }
            | Effect::Close(_)) => self.waiting_effect(console, effect),
            Effect::Copy(text) => {
                Effect::Print(self.copy_draft(&text, super::stdout_is_terminal()))
            }
            Effect::Open(seat) => Effect::Print(self.open(console, &seat)),
            Effect::Shell { raw, line } => self.bang(console, &raw, &line),
            Effect::More(handle) => match console.printed.more_last(&handle) {
                Ok(text) => console.printed.lane(text),
                Err(why) => Effect::Print(why),
            },
            Effect::Board => {
                let dir = console.dir().to_owned();
                console.printed.board(&dir, &console.name)
            }
            Effect::BoardBacklog => {
                let dir = console.dir().to_owned();
                console.printed.backlog(&dir)
            }
            effect => effect,
        };
        let mut effects: Vec<Effect> = effects.into_iter().map(act).collect();
        // A launch-opened chat that nobody looked at takes no kept line.
        if self.input.kept_wanted.take().is_some() && !self.recovery.parked {
            effects.extend(self.claim_kept(console));
        }
        effects.extend(self.waiting(console));
        (read || !effects.is_empty()).then_some(effects)
    }

    /// Copy the local draft to the buffer of this tmux server, or to the
    /// console's own terminal when it has no pane.
    fn copy_draft(&mut self, text: &str, tty: bool) -> String {
        if text.is_empty() {
            return clipboard::EMPTY_DRAFT.to_owned();
        }
        let count = clipboard::lines_word(text);
        match (&self.server, self.me.as_deref()) {
            (Some(server), Some(pane)) => clipboard::ship_tmux(server, pane, "chat", text, &count),
            (_, None) if tty => clipboard::stage_text(&mut self.clip, text, &count),
            _ => "copy failed: this chat has no usable terminal clipboard".to_owned(),
        }
    }

    /// `/open`: prove `seat`'s pane against the meta and tmux NOW, then select
    /// it inside this session, its identity guarded again by the select itself.
    fn open(&self, console: &Console, seat: &SeatRef) -> String {
        let name = &seat.name;
        let Some(server) = self.server.as_ref() else {
            return Refusal::Unread("tmux".to_owned()).line(name);
        };
        match prove_open(server, console, seat).map(|target| transport::open_seat(server, &target))
        {
            Err(refusal) => refusal.line(name),
            Ok(None) => {
                format!("refused: /open {name}: a fact failed its grammar; nothing selected")
            }
            Ok(Some((ran, stdout))) => open::outcome(ran, &stdout, name),
        }
    }

    /// `!`: the human's own line, in a popup on the client showing this owner
    /// chat. Only the owner runs it, read now; the app's lease is not asked,
    /// because a `!` line writes nothing to the session. A refusal puts the
    /// line back.
    fn bang(&mut self, console: &Console, raw: &[u8], line: &str) -> Effect {
        let unread = || Err("tmux did not answer who owns the input".to_owned());
        let started = self.owns(console).unwrap_or_else(unread).and_then(|()| {
            let (server, pane) = (self.server.as_ref().zip(self.me.as_deref()))
                .ok_or("this chat is not in a tmux pane")?;
            shell(Place::Tmux { server, pane }, &console.work_dir()?, line).map(|(words, _)| words)
        });
        started.map_or_else(
            |why| {
                self.input.put_back(raw);
                Effect::Print(refused(line, &why))
            },
            Effect::Print,
        )
    }

    /// The write that shows `text` and `effects` above the composer, drawn
    /// again for the pane as it is now: its size read every paint, its screen
    /// only after a narrowing.
    pub(super) fn paint(&mut self, text: &str, effects: &[Effect]) -> String {
        let mut out = self.painted(text, effects, Self::pane);
        if let Some(clip) = self.clip.take() {
            out.push_str(&clipboard::osc52(&clip));
        }
        out
    }

    /// `paint` with the pane read through `read`, asked only while a composer is
    /// shown or on the screen.
    fn painted(
        &mut self,
        text: &str,
        effects: &[Effect],
        read: impl Fn(&Self) -> Option<tmux::PaneSize>,
    ) -> String {
        let live = self.input.composing() || self.screen.drawn();
        let pane = if live { read(self) } else { None };
        let size = pane.map_or(Size::FALLBACK, |pane| Size {
            width: pane.width,
            height: pane.height,
        });
        let view_size = if self.input.warning_unpainted() {
            Size {
                height: size.height.saturating_sub(1),
                ..size
            }
        } else {
            size
        };
        let view = self.input.view(view_size);
        let seen = pane
            .filter(|_| self.screen.needs_seen(size))
            .and_then(|pane| self.seen(pane.cursor_y));
        input::paint_target(
            &mut self.screen,
            text,
            effects,
            view.as_ref(),
            size,
            seen.as_ref(),
            self.input.target(),
        )
    }

    pub(super) fn warning_painted(&mut self) {
        self.input.warning_painted(Instant::now());
    }

    /// The write that leaves the cursor below the composer.
    pub(super) fn settle(&mut self) -> String {
        self.screen.settle()
    }

    fn pane(&self) -> Option<tmux::PaneSize> {
        let (server, pane) = self.server.as_ref().zip(self.me.as_deref())?;
        transport::observe_pane_size(server, pane)
    }

    fn seen(&self, cursor_y: usize) -> Option<Seen> {
        let (server, pane) = self.server.as_ref().zip(self.me.as_deref())?;
        let capture = transport::capture_screen(server, pane, tmux::Styling::Plain)?;
        Some(Seen { cursor_y, capture })
    }

    /// Whether this chat owns the input and no app writes: the lease is
    /// tried under the admission and dropped at once.
    fn owned(&self, console: &Console) -> Result<(), String> {
        let unread = || Err("tmux did not answer who owns the input".to_owned());
        self.owns(console).unwrap_or_else(unread)?;
        lease(console).map(drop)
    }

    /// What a waiting line re-proves about this chat at every attempt.
    fn owner(&self, console: &Console) -> Owner {
        Owner::Chat {
            pair: self.pair.clone(),
            source: Self::dest(console, None),
            server: self.server.clone(),
            me: self.me.clone(),
        }
    }

    /// `console`'s session as a line's destination.
    fn dest(console: &Console, redirect: Option<RoleRoute>) -> Dest {
        Dest {
            dir: console.dir().to_path_buf(),
            session: console.name().to_owned(),
            uuid: console.uuid().to_owned(),
            redirect,
        }
    }

    /// `/quit`, `/retry`, its confirmation and `/close`: the waiting queue's
    /// first, then, for a close the queue does not hold, the open asks'.
    fn waiting_effect(&mut self, console: &mut Console, effect: Effect) -> Effect {
        match effect {
            Effect::Quit => {
                self.recovery.queue().quit_pressed(Instant::now());
                Effect::Lane(String::new())
            }
            Effect::Retry(id) => match self.recovery.queue().retry(&id) {
                Ok(words) => {
                    self.input.arm_retry(id);
                    Effect::Print(words)
                }
                Err(why) => Effect::Print(format!("refused: {why}")),
            },
            Effect::Confirm { id, yes } => match self.recovery.queue().confirm(&id, yes) {
                Ok(()) if yes => Effect::Print(format!("retrying {id}")),
                Ok(()) => Effect::Print(format!("{id} stays paused")),
                Err(why) => Effect::Print(format!("refused: {why}")),
            },
            Effect::Close(id) => {
                match self
                    .recovery
                    .queued()
                    .map(|queue| queue.close(id.as_deref()))
                {
                    Some(Close::Withdrawn(_)) => return Effect::Lane(String::new()),
                    Some(Close::Refused(why)) => return Effect::Print(format!("refused: {why}")),
                    Some(Close::NotMine) | None => {}
                }
                let waits = id.is_none().then(|| self.recovery.queued()?.close_waits());
                if let Some(refused) = waits.flatten() {
                    return Effect::Print(refused);
                }
                // An app sending holds the admission through its delivery:
                // its lease refuses at once rather than after that wait.
                let owns = |console: &Console| self.owned(console);
                let closed = owns(console).and_then(|()| console.close_typed(id.as_deref(), owns));
                Effect::Print(closed.unwrap_or_else(|why| format!("refused: {why}")))
            }
            effect => effect,
        }
    }

    /// Hand one line to this process's queue: its seat is bound now, and what
    /// becomes of it is printed as its row changes.
    fn queue(
        &mut self,
        source: &Console,
        raw: &[u8],
        (seat, body): (&str, String),
        dest: Dest,
    ) -> Result<(), String> {
        let carried = self.input.take_entered();
        // Another window holding the lease only makes the line wait.
        let unread = || Err("tmux did not answer who owns the input".to_owned());
        let ready = still(&self.pair, source.seats())
            .and_then(|()| self.owns(source).unwrap_or_else(unread))
            .and_then(|()| lease_usable(source))
            .and_then(|()| self.recovery.record(source.dir()).map(drop));
        if let Err(why) = ready {
            self.input.give_back(raw, carried);
            return Err(format!("refused: {why}"));
        }
        let line = Line {
            raw: raw.to_vec(),
            seat: seat.to_owned(),
            body,
            dest,
            owner: self.owner(source),
            provenance: carried.clone(),
        };
        let handed = self.recovery.queue().send(line, Instant::now());
        handed
            .map(drop)
            .inspect_err(|_| self.input.give_back(raw, carried))
    }

    /// Send one ask to a seat of this chat's own pair.
    fn ask(&mut self, console: &mut Console, raw: &[u8], seat: &str, body: String) -> Effect {
        let dest = Self::dest(console, None);
        match self.queue(console, raw, (seat, body), dest) {
            Ok(()) => (self.root.as_deref())
                .and_then(|root| limit_note_in(root, console.name(), seat))
                .map_or_else(|| Effect::Lane(String::new()), Effect::Print),
            Err(why) => Effect::Print(why),
        }
    }

    /// Send a draft to the orchestrator its confirmation proved.
    fn redirect(&mut self, source: &Console, raw: &[u8], body: String) -> Effect {
        let route = self.input.take_redirect();
        let name = route
            .as_ref()
            .map_or("orchestrator", |route| route.name.as_str())
            .to_owned();
        let Some(route) = route else {
            let carried = self.input.take_entered();
            self.input.give_back(raw, carried);
            return Effect::Print(format!(
                "refused: orchestrator target {name} · the orchestrator target is unproven"
            ));
        };
        let console = route.console();
        let seat = route.seat().to_owned();
        let dest = Self::dest(&console, Some(route));
        match self.queue(source, raw, (&seat, body), dest) {
            // The row says `queued` once the record is committed.
            Ok(()) => Effect::Print(format!("{name} · queuing…")),
            Err(why) => Effect::Print(format!("refused: orchestrator target {name} · {why}")),
        }
    }

    /// What this process's queue says now: each answer, each changed row, the
    /// quit, and the next recovered draft after a verified Send.
    fn waiting(&mut self, console: &mut Console) -> Vec<Effect> {
        let mut effects = Vec::new();
        let Some(queue) = self.recovery.queued() else {
            return effects;
        };
        let now = Instant::now();
        let answers = queue.answers();
        let rows = queue.rows();
        for answer in answers {
            match answer {
                Answer::Queued { .. } | Answer::Kept { .. } => {}
                Answer::Unsaved { why, .. } => effects.push(Effect::Print(why)),
                Answer::Paused { seat, why, .. } => {
                    let check = format!("check {seat} pane (prefix H)");
                    let line = super::input::unrecorded_line(&why, &check);
                    effects.push(Effect::Print(format!("{seat}: {line}")));
                }
                Answer::Consumed { dir } => {
                    if dir == console.dir() {
                        self.input.look_for_offer(now + REOFFER);
                    }
                }
                Answer::Settled(mut done) => {
                    // A line that came back with its record kept was refused on its
                    // way; a withdrawn one keeps no record.
                    let refused: Vec<bool> = done
                        .iter()
                        .map(|done| done.back.as_ref().is_some_and(|back| back.keep.is_some()))
                        .collect();
                    // Every line that came back, as one restore in Send order.
                    let backs = done.iter_mut().filter_map(|done| done.back.take());
                    if let Some((raw, carried)) = super::queue::gathered(backs) {
                        self.input.give_back(&raw, carried);
                    }
                    for (done, refused) in done.into_iter().zip(refused) {
                        if done.sent {
                            self.input.look_for_offer(now + REOFFER);
                        }
                        match (&done.via, done.sent, done.abandoned) {
                            // Its row is in the orchestrator's session, not this lane.
                            (Some(via), ..) if refused => effects.push(Effect::Print(format!(
                                "refused: orchestrator target {via} · {}",
                                done.words
                            ))),
                            (Some(via), ..) => {
                                effects.push(Effect::Print(format!("{via} · {}", done.words)));
                            }
                            (None, true, _) => console.printed.sent(&done.id, None),
                            // Its own abandonment row prints; the outcome stands beside it.
                            (None, false, true) => {
                                console
                                    .printed
                                    .outcome(&done.id, "not delivered".to_owned());
                            }
                            (None, false, false) => {
                                effects
                                    .push(Effect::Print(format!("{}: {}", done.seat, done.words)));
                            }
                        }
                    }
                }
            }
        }
        for row in self.input.rows_changed(rows) {
            effects.push(Effect::Print(format!("@{}: {}", row.seat, row.words)));
        }
        let leaving = queue.leaving(now, self.input.composer_free());
        match leaving {
            Some(Leave::Stay(words)) => effects.extend(self.input.stay(words).map(Effect::Print)),
            Some(Leave::Exit(words)) => {
                if !words.is_empty() {
                    effects.push(Effect::Print(words));
                }
                self.input.leave();
            }
            None => {}
        }
        if self.input.offer_due(now) {
            effects.extend(self.claim_kept(console));
        }
        effects
    }

    /// The ids of the messages this chat's own queue shows a row for.
    pub(super) fn waiting_ids(&self) -> std::collections::BTreeSet<String> {
        let rows = self.recovery.queued().map(super::queue::Queue::rows);
        rows.into_iter().flatten().map(|row| row.id).collect()
    }

    /// Whether a quit lets this chat leave.
    pub(super) fn leaving(&self) -> bool {
        self.input.leaving()
    }

    /// A quit that leaves takes the chat's window with it: the window's
    /// `remain-on-exit` would otherwise keep the ended chat on screen.
    pub(super) fn close_window(&self) {
        if let (Some(server), Some(pane)) = (&self.server, &self.me) {
            let op = crate::session_tmux::Op::SetWindowOption {
                target: pane,
                name: "remain-on-exit",
                value: "off",
            };
            let _ = transport::run_tmux_op(&crate::session_tmux::argv(server, &op));
        }
    }

    pub(super) fn idle_stamp(&self, stamp: &mut super::toggle::IdleStamp) {
        stamp.update(
            self.server.as_ref().zip(self.me.as_deref()),
            self.input.composer_free() && !self.queue_busy() && self.clipboard.is_none(),
            !self.input.draft().is_empty(),
            self.input.draft_on_disk(),
        );
    }

    /// Whether the chat polls its queue.
    fn queue_busy(&self) -> bool {
        self.recovery
            .queued()
            .is_some_and(super::queue::Queue::busy)
            || self.input.looking_for_offer()
    }
}

/// The session the helpers of the console in `dir` serve: the console's one
/// reading of it, for every carry.
pub(crate) fn own_session(dir: &std::path::Path) -> String {
    crate::own_session(dir)
}

/// How long an attended carry waits for a busy seat: the console's one
/// reading of the send helpers' defer.
fn send_defer() -> Duration {
    crate::send_defer()
}

/// How long a verified Send looks for the next recovered draft to offer.
const REOFFER: Duration = Duration::from_secs(5);

/// How long the input wait lasts while the queue has news to show.
const QUEUE_TICK: Duration = Duration::from_millis(100);

/// The A rows of the relay's reason cases that [`admit_relay`] owns, and H1:
/// each runs the admission whole on a target whose state reaches the arm, and
/// asserts the class word and the arm's own sentence. A31 has no row here: no
/// arm of this path grew a new sentence.
#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "tests build and inspect isolated session state"
)]
mod relay_reason_rows {
    use std::fs;
    use std::path::PathBuf;

    use super::{admit_relay_with, holder_at, resolve_refusal, send_locks_placed};
    use crate::console::Console;
    use crate::console::lane::Seat;
    use crate::inventory::ServerId;
    use crate::relay::Reason;
    use crate::store::SessionStore;
    use crate::tracked::ReasonClass::{
        self, CapFull, Held, Journal, Other, SessionReplaced, TargetMissing,
    };
    use crate::tracked::ResolveError;

    const WORK: &str = "0199c0de-1111-4890-abcd-ef0123456789";
    const OTHER: &str = "0199c0de-2222-4890-abcd-ef0123456789";

    /// One scratch target session `work` under `<root>/sessions`.
    struct Work(PathBuf);

    impl Work {
        fn new(tag: &str, meta: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("ae-admit-rows-{}-{tag}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("sessions/work")).expect("a session dir");
            let work = Self(root);
            work.meta(meta);
            work
        }

        fn dir(&self) -> PathBuf {
            self.0.join("sessions/work")
        }

        fn meta_path(&self) -> PathBuf {
            self.dir().join("meta")
        }

        fn meta(&self, meta: &str) {
            fs::write(self.meta_path(), meta).expect("a meta");
        }

        fn journal(&self, lines: &str) {
            fs::write(self.dir().join("events.jsonl"), lines).expect("a journal");
        }

        fn console(&self) -> Console {
            Console::bound("work".to_owned(), self.dir(), WORK.to_owned())
        }
    }

    impl Drop for Work {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A lead pair `boss` (main) and `peer`, both stamped current, on server
    /// `ae-rows`, without the rows `drop` starts, plus `extra`.
    fn meta(drop: &[&str], extra: &str) -> String {
        let stamp = crate::render::CONTEXT_VERSION;
        let rows = format!(
            "schema=2\nsession=work\nsession_id={WORK}\ntmux_server=ae-rows\nlayout=lead-pair\n\
             seat.main=boss\nseat.worker.0=peer\nagent_bin.main=claude\ncontext.main={stamp}\n\
             context.worker.0={stamp}\n"
        );
        let kept: String = rows
            .lines()
            .filter(|row| !drop.iter().any(|key| row.starts_with(key)))
            .flat_map(|row| [row, "\n"])
            .collect();
        kept + extra
    }

    fn seat(slot: &str, name: &str) -> Seat {
        Seat {
            slot: slot.to_owned(),
            name: name.to_owned(),
            profile: None,
        }
    }

    fn pair() -> Vec<Seat> {
        vec![seat("main", "boss"), seat("worker.0", "peer")]
    }

    #[allow(
        clippy::unnecessary_wraps,
        reason = "the stamp seam reads an optional tmux stamp"
    )]
    fn stamped(_: &ServerId, _: &str) -> Option<String> {
        Some(WORK.to_owned())
    }

    /// What the admission of a relay to `name` in `pair` refuses on `console`,
    /// the tmux stamp read through `stamp`.
    fn admitted(
        console: &Console,
        pair: &[Seat],
        name: &str,
        stamp: impl FnOnce(&ServerId, &str) -> Option<String>,
    ) -> Reason {
        match admit_relay_with(console, pair, (name, false), || Ok(()), stamp) {
            Err(reason) => reason,
            Ok(_) => panic!("{name} was admitted"),
        }
    }

    fn refused(work: &Work, stamp: impl FnOnce(&ServerId, &str) -> Option<String>) -> Reason {
        admitted(&work.console(), &pair(), "boss", stamp)
    }

    /// What the admission refuses when the meta reads `then` from the second
    /// read on: the first read and the stamp proved the claimed incarnation.
    fn reread(tag: &str, then: Option<&str>) -> Reason {
        let work = Work::new(tag, &meta(&[], ""));
        let path = work.meta_path();
        let then = then.map(str::to_owned);
        refused(&work, move |_, _| {
            match then {
                Some(meta) => fs::write(&path, meta).expect("a rewritten meta"),
                None => fs::remove_file(&path).expect("a removed meta"),
            }
            Some(WORK.to_owned())
        })
    }

    fn is(reason: &Reason, class: ReasonClass, text: &str) {
        assert_eq!((reason.class, reason.text.as_str()), (class, text));
    }

    fn starts(reason: &Reason, class: ReasonClass, head: &str) {
        assert_eq!(reason.class, class, "{reason:?}");
        assert!(reason.text.starts_with(head), "{reason:?}");
    }

    #[test]
    fn a0_a_sound_relay_is_admitted() {
        let work = Work::new("a0", &meta(&[], ""));
        let console = work.console();
        assert!(admit_relay_with(&console, &pair(), ("boss", false), || Ok(()), stamped).is_ok());
    }

    #[test]
    fn a03_a_held_writer_lease_is_held_and_names_its_holder() {
        let work = Work::new("a03", &meta(&[], ""));
        let lease = crate::store::open(&work.dir())
            .console_writer()
            .expect("the lease");
        SessionStore::console_writer_note(&lease, b"1 work 2\n").expect("a holder record");
        is(
            &refused(&work, stamped),
            Held,
            "another window is sending to work (held at work:2) — Enter retries",
        );
    }

    #[test]
    fn a04_a_held_target_admission_is_held() {
        let work = Work::new("a04", &meta(&[], ""));
        let _admission = crate::store::open(&work.dir())
            .console_admission_now()
            .expect("the admission");
        is(
            &refused(&work, stamped),
            Held,
            "another window is sending to work — Enter retries",
        );
    }

    #[test]
    fn a05_a_writer_lease_that_is_no_regular_file_is_other() {
        let work = Work::new("a05", &meta(&[], ""));
        fs::create_dir_all(work.dir().join(".console-writer.lock")).expect("a lock node");
        is(
            &refused(&work, stamped),
            Other,
            "the writer lease is not a regular file",
        );
    }

    #[test]
    fn a06_a_writer_lease_that_cannot_be_taken_is_other() {
        let work = Work::new("a06", &meta(&[], ""));
        let gone = Console::bound("work".to_owned(), work.0.join("gone"), WORK.to_owned());
        starts(
            &admitted(&gone, &pair(), "boss", stamped),
            Other,
            "the writer lease could not be taken (",
        );
    }

    #[test]
    fn a07_a_target_admission_lock_that_is_not_free_is_other() {
        let work = Work::new("a07", &meta(&[], ""));
        fs::create_dir_all(work.dir().join(".console-admission.lock")).expect("a lock node");
        starts(
            &refused(&work, stamped),
            Other,
            "the chat admission lock is not free (",
        );
    }

    #[test]
    fn a10_a_target_meta_that_does_not_answer_is_target_missing() {
        let work = Work::new("a10", &meta(&[], ""));
        fs::remove_file(work.meta_path()).expect("no meta");
        is(
            &refused(&work, stamped),
            TargetMissing,
            "the target meta did not answer",
        );
    }

    #[test]
    fn a11_a_meta_gone_at_the_lead_pair_read_is_target_missing() {
        starts(&reread("a11", None), TargetMissing, "meta unreadable (");
    }

    #[test]
    fn a12_a_replaced_target_is_session_replaced() {
        let work = Work::new(
            "a12",
            &meta(&["session_id="], &format!("session_id={OTHER}\n")),
        );
        is(
            &refused(&work, stamped),
            SessionReplaced,
            "the target session was replaced",
        );
    }

    #[test]
    fn a13_a_target_replaced_at_the_lead_pair_read_is_session_replaced() {
        let replaced = meta(&["session_id="], &format!("session_id={OTHER}\n"));
        is(
            &reread("a13", Some(&replaced)),
            SessionReplaced,
            "the session was replaced or renamed",
        );
    }

    #[test]
    fn a14_a_tmux_stamp_that_is_not_the_claimed_one_is_session_replaced() {
        let text = "the target session's tmux stamp is not the claimed one";
        let work = Work::new("a14", &meta(&[], ""));
        is(&refused(&work, |_, _| None), SessionReplaced, text);
        is(
            &refused(&work, |_, _| Some(OTHER.to_owned())),
            SessionReplaced,
            text,
        );
    }

    #[test]
    fn a15_a_target_with_no_usable_server_is_target_missing() {
        let work = Work::new("a15", &meta(&["tmux_server="], ""));
        let why = ResolveError::UnresolvableServer {
            session: "work".to_owned(),
        };
        is(&refused(&work, stamped), TargetMissing, &why.message());
        assert_eq!(
            why.message(),
            "Error: session 'work' records no usable tmux server — refresh or migrate the \
             session, then retry"
        );
    }

    /// Each resolve error is a target that is not there, in its own words.
    fn resolved(why: &ResolveError, text: &str) {
        let reason = resolve_refusal(why);
        is(&reason, TargetMissing, text);
        assert_eq!(reason.text, why.message());
    }

    #[test]
    fn a16_a_session_not_found_is_target_missing() {
        resolved(
            &ResolveError::SessionNotFound("work".to_owned()),
            "Error: session 'work' not found",
        );
    }

    #[test]
    fn a17_an_ambiguous_name_is_target_missing() {
        let why = ResolveError::Ambiguous {
            target: "boss".to_owned(),
            session: "work".to_owned(),
        };
        resolved(&why, "Error: ambiguous name 'boss' in session 'work'");
    }

    #[test]
    fn a18_an_agent_not_found_is_target_missing() {
        let why = crate::tracked::pick(&[], "boss", "work", "work").expect_err("no such name");
        resolved(&why, "Error: agent 'boss' not found in session 'work'");
    }

    #[test]
    fn a19_an_unreadable_roster_is_target_missing() {
        let why = ResolveError::RosterUnreadable {
            session: "work".to_owned(),
        };
        resolved(
            &why,
            "Error: agent roster unreadable in session 'work' — retry",
        );
    }

    #[test]
    fn a20_an_unreadable_target_identity_is_target_missing() {
        let why = ResolveError::TargetUnreadable {
            target: "boss".to_owned(),
        };
        resolved(
            &why,
            "Error: could not read target agent 'boss' identity — retry",
        );
    }

    #[test]
    fn a21_a_cross_session_shape_is_target_missing() {
        resolved(
            &ResolveError::CrossSessionShape("@work".to_owned()),
            "Error: cross-session target must be @session:agent, got '@work'",
        );
        resolved(
            &ResolveError::CrossSessionEmpty,
            "Error: cross-session target must be @session:agent",
        );
    }

    #[test]
    fn a22_a_lead_pair_changed_since_the_claim_is_target_missing() {
        let work = Work::new("a22", &meta(&[], ""));
        let claimed = vec![seat("main", "boss"), seat("worker.0", "other")];
        is(
            &admitted(&work.console(), &claimed, "boss", stamped),
            TargetMissing,
            "the lead pair changed since this chat opened - restart this chat",
        );
    }

    #[test]
    fn a23_no_single_main_seat_is_target_missing() {
        let work = Work::new("a23", &meta(&["seat.main="], ""));
        is(
            &refused(&work, stamped),
            TargetMissing,
            "the meta names no single main seat",
        );
    }

    #[test]
    fn a24_a_seat_without_an_agent_name_is_target_missing() {
        let work = Work::new("a24", &meta(&["seat.worker.0="], "seat.worker.0=a b\n"));
        is(
            &refused(&work, stamped),
            TargetMissing,
            "the worker.0 seat is not an agent name",
        );
    }

    #[test]
    fn a25_a_seat_no_longer_in_the_pair_is_target_missing() {
        let work = Work::new("a25", &meta(&[], ""));
        is(
            &admitted(&work.console(), &pair(), "nobody", stamped),
            TargetMissing,
            "nobody is no longer a lead-pair seat",
        );
    }

    #[test]
    fn a26_a_context_row_of_any_shape_holds_no_admitted_relay() {
        for (name, slot) in [("boss", "main"), ("peer", "worker.0")] {
            for value in [None, Some(""), Some("0"), Some("bogus")] {
                let key = format!("context.{slot}=");
                let row = value.map_or_else(String::new, |value| format!("{key}{value}\n"));
                let work = Work::new("a26", &meta(&[&key], &row));
                let admitted =
                    admit_relay_with(&work.console(), &pair(), (name, false), || Ok(()), stamped);
                assert!(
                    admitted.is_ok(),
                    "{name} with {row:?}: {:?}",
                    admitted.err()
                );
            }
        }
    }

    #[test]
    fn a27_a_full_relay_cap_is_cap_full_with_its_sentence_whole() {
        let work = Work::new("a27", &meta(&[], ""));
        let asks = (1..=9)
            .map(|n| {
                format!(
                    "{{\"ts\":\"2026-09-30T06:00:00Z\",\"actor\":\"console:local\",\
                     \"action\":\"ask\",\"target\":\"boss\",\
                     \"ref\":\"ae-20260930T060000Z-{n:08x}\",\"summary\":\"q\"}}\n"
                )
            })
            .collect::<Vec<_>>()
            .concat();
        work.journal(&asks);
        let reason = refused(&work, stamped);
        starts(
            &reason,
            CapFull,
            "cap-full: 9/9 console asks open, 0 accepted; open ids: ",
        );
        assert!(
            reason
                .member()
                .starts_with("cap-full: cap-full: 9/9 console asks open"),
            "{reason:?}"
        );
    }

    #[test]
    fn a28_a_target_journal_ending_in_a_partial_record_is_journal() {
        let work = Work::new("a28", &meta(&[], ""));
        work.journal("{\"ts\"");
        is(
            &refused(&work, stamped),
            Journal,
            "the journal ends in a partial record",
        );
    }

    #[test]
    fn a29_a_target_journal_line_that_is_no_record_is_journal() {
        let work = Work::new("a29", &meta(&[], ""));
        work.journal("x\n");
        starts(
            &refused(&work, stamped),
            Journal,
            "journal line 1 is not a record (",
        );
    }

    #[test]
    fn a30_an_unreadable_target_journal_is_journal() {
        use std::os::unix::fs::PermissionsExt as _;
        let work = Work::new("a30", &meta(&[], ""));
        work.journal("");
        let journal = work.dir().join("events.jsonl");
        fs::set_permissions(&journal, fs::Permissions::from_mode(0o000))
            .expect("the journal is locked");
        // Root still reads a locked file; the arm is then out of reach.
        if fs::File::open(&journal).is_err() {
            starts(
                &refused(&work, stamped),
                Journal,
                "the journal is unreadable (",
            );
        }
        fs::remove_file(&journal).expect("the locked journal is removed");
        fs::create_dir_all(&journal).expect("a journal node");
        is(
            &refused(&work, stamped),
            Journal,
            "the journal is a directory",
        );
    }

    #[test]
    fn a32_a_malformed_session_id_at_the_lead_pair_read_is_target_missing() {
        let malformed = meta(&["session_id="], "session_id=not-a-uuid\n");
        is(
            &reread("a32", Some(&malformed)),
            TargetMissing,
            "session_id is missing or malformed, so it cannot be bound",
        );
    }

    /// The place the lease's record names is read for a waiting line's row: a
    /// record that reads gives `<session>:<window>`, and an absent, empty or
    /// unreadable one gives none.
    #[test]
    fn h0_the_holder_place_is_read_only_from_a_record_that_parses() {
        let work = Work::new("h0", &meta(&[], ""));
        let console = work.console();
        // A holder that notes its place writes it once into its own lease.
        let read = |body: &[u8]| {
            let lease = crate::store::open(&work.dir())
                .console_writer()
                .expect("the lease");
            SessionStore::console_writer_note(&lease, body).expect("a holder record");
            holder_at(&console)
        };
        for (body, place) in [(&b"1 work 2\n"[..], "work:2"), (b"1 api 12\n", "api:12")] {
            assert_eq!(read(body).as_deref(), Some(place));
        }
        let unreadable: [&[u8]; 5] = [b"", b"2 work 2\n", b"1 work\n", b"1 work 2", b"1 wo rk 2\n"];
        for body in unreadable {
            assert_eq!(read(body), None, "{body:?}");
        }
    }

    #[test]
    fn h1_a_holder_named_like_a_class_stays_held() {
        let work = Work::new("h1", &meta(&[], ""));
        let lease = crate::store::open(&work.dir())
            .console_writer()
            .expect("the lease");
        SessionStore::console_writer_note(&lease, b"1 cap-full 3\n").expect("a holder record");
        let reason = refused(&work, stamped);
        is(
            &reason,
            Held,
            "another window is sending to work (held at cap-full:3) — Enter retries",
        );
        assert!(
            reason
                .member()
                .starts_with("held: another window is sending to work (held at cap-full:3)"),
            "{reason:?}"
        );
    }

    /// A refusal names a place only when the writer lease itself refused, from
    /// the read its own words use. An admission that alone refuses names none,
    /// whatever record the free lease keeps from a holder that is gone.
    #[test]
    fn h2_only_the_lease_refusal_names_the_holders_place() {
        let work = Work::new("h2", &meta(&[], ""));
        let console = work.console();
        let store = crate::store::open(&work.dir());
        let lease = store.console_writer().expect("the lease");
        SessionStore::console_writer_note(&lease, b"1 work 2\n").expect("a holder record");
        let (why, place) = send_locks_placed(&console).expect_err("the lease is held");
        is(
            &why,
            Held,
            "another window is sending to work (held at work:2) — Enter retries",
        );
        assert_eq!(place.as_deref(), Some("work:2"));
        // The holder is gone and its record stays: only the admission refuses.
        drop(lease);
        let admission = store.console_admission_now().expect("the admission");
        let (why, place) = send_locks_placed(&console).expect_err("the admission is held");
        is(
            &why,
            Held,
            "another window is sending to work — Enter retries",
        );
        assert_eq!(place, None);
        drop(admission);
        let (lease, admission) = send_locks_placed(&console).expect("both are free");
        drop((lease, admission));
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Effect, Got, Input, Reading, Reads, Screen, Seat, Term, ZeroRead, Zeros, pair_of, reader,
        still,
    };
    use crate::console::tests::{ID, Rig};
    use std::sync::mpsc::{RecvTimeoutError, sync_channel};
    use std::time::{Duration, Instant};

    #[test]
    fn only_a_second_of_nothing_but_fast_empty_reads_ends_the_input() {
        let (slow, quick) = (Duration::from_millis(100), Duration::ZERO);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut zeros = Zeros::default();
        // The measured transient: one early empty read, then ticks again.
        assert_eq!(
            zeros.empty(Duration::from_millis(33), at(0)),
            ZeroRead::Wait
        );
        assert_eq!(zeros.empty(slow, at(150)), ZeroRead::Tick);
        // A hung-up terminal: empty at once, every read, for a second.
        assert_eq!(zeros.empty(quick, at(200)), ZeroRead::Wait);
        assert_eq!(zeros.empty(quick, at(1199)), ZeroRead::Wait);
        assert_eq!(zeros.empty(quick, at(1200)), ZeroRead::Ended);
    }

    #[test]
    fn a_park_between_two_fast_empty_reads_is_no_evidence_of_an_end() {
        let start = Instant::now();
        let mut zeros = Zeros::default();
        assert_eq!(zeros.empty(Duration::ZERO, start), ZeroRead::Wait);
        // The reader parked for a pane view that lasted two seconds.
        zeros.reset();
        let back = start + Duration::from_secs(2);
        assert_eq!(zeros.empty(Duration::ZERO, back), ZeroRead::Wait);
    }

    #[test]
    fn the_reader_learns_whether_it_parked() {
        let pause = super::Pause::default();
        assert!(!pause.checkpoint(), "not asked: no park");
        // Asked before the reader runs, so it parks whatever the scheduling.
        pause.state().asked = true;
        let parked = pause.clone();
        let reader = std::thread::spawn(move || parked.checkpoint());
        assert!(pause.hold(Duration::from_secs(5)), "the reader parks");
        pause.release();
        assert!(reader.join().unwrap(), "a park is reported");
    }

    #[test]
    fn an_ended_input_is_said_once_and_every_later_wait_sleeps_to_its_deadline() {
        let (send, reads) = sync_channel(1);
        let stamp = Instant::now();
        send.send((stamp, b"x".to_vec())).unwrap();
        drop(send);
        let mut reads = Reads(Some(reads));
        let far = stamp + Duration::from_mins(1);
        assert_eq!(reads.wait(far), Got::Read(stamp, b"x".to_vec()));
        assert_eq!(reads.wait(far), Got::Ended);
        let start = Instant::now();
        for _ in 0..3 {
            assert_eq!(reads.wait(start + Duration::from_millis(40)), Got::Due);
        }
        assert!(start.elapsed() >= Duration::from_millis(40), "no spin");
    }

    #[test]
    fn a_read_that_fails_ends_the_input_and_is_never_retried() {
        let dir = std::fs::File::options()
            .read(true)
            .open(std::env::temp_dir())
            .unwrap();
        let (send, reads) = sync_channel(1);
        let pause = super::Pause::default();
        std::thread::spawn(move || reader(dir, &send, &pause, super::EmptyRead::Ends));
        let ended = reads.recv_timeout(Duration::from_secs(5));
        assert_eq!(ended, Err(RecvTimeoutError::Disconnected));
    }

    #[test]
    fn one_main_seat_and_only_agent_names_make_a_pair_and_nothing_is_dropped() {
        let seat = |slot: &str, name: &str| Seat {
            slot: slot.to_owned(),
            name: name.to_owned(),
            profile: None,
        };
        let (lead, colead) = (seat("main", "lead"), seat("worker.0", "colead"));
        let pair = Ok(vec![lead.clone(), colead.clone()]);
        assert_eq!(pair_of(vec![colead.clone(), lead.clone()]), pair);
        let none = Err("the meta names no single main seat".to_owned());
        assert_eq!(pair_of(vec![colead.clone()]), none);
        assert_eq!(pair_of(vec![lead.clone(), seat("main", "b")]), none);
        let bad = Err("the worker.0 seat is not an agent name".to_owned());
        assert_eq!(pair_of(vec![lead, seat("worker.0", "%9")]), bad);
        for main in ["%3", "--cross-session", "le\x1bad", ""] {
            let bad = Err("the main seat is not an agent name".to_owned());
            assert_eq!(pair_of(vec![seat("main", main), colead.clone()]), bad);
        }
    }

    #[test]
    fn a_tick_that_cannot_prove_ownership_promotes_and_restores_nothing() {
        let rig = Rig::new("term-restore");
        let meta =
            format!("session_id={ID}\nlayout=lead-pair\nseat.main=lead\nseat.worker.0=colead\n");
        std::fs::write(rig.0.join("s/meta"), meta).unwrap();
        let console = rig.console();
        crate::store::open(&console.dir)
            .publish_console_draft(b"kept")
            .unwrap();
        let pair = console.seats().and_then(pair_of).unwrap();
        let input = Input::new(pair.iter().map(|seat| seat.name.clone()).collect());
        let mut term = Term {
            root: None,
            recovery: crate::console::submit::Recovery::default(),
            input,
            pair,
            reads: Reads(None),
            clipboard: None,
            clip: None,
            server: None,
            me: None,
            screen: Screen::default(),
        };
        assert_eq!(term.tick(&console), [], "tmux unanswered is Unknown");
        assert_eq!(term.input.line(), None);
    }

    #[test]
    fn only_a_promotion_restores_the_kept_draft_and_each_promotion_restores_it_again() {
        let rig = Rig::new("term-promote");
        let meta =
            format!("session_id={ID}\nlayout=lead-pair\nseat.main=lead\nseat.worker.0=colead\n");
        std::fs::write(rig.0.join("s/meta"), meta).unwrap();
        let console = rig.console();
        let mut recovery = crate::console::submit::Recovery::default();
        recovery
            .record(&console.dir)
            .unwrap()
            .publish(b"kept")
            .unwrap();
        let pair = console.seats().and_then(pair_of).unwrap();
        let input = Input::new(pair.iter().map(|seat| seat.name.clone()).collect());
        let mut term = Term {
            root: None,
            recovery,
            input,
            pair,
            reads: Reads(None),
            clipboard: None,
            clip: None,
            server: None,
            me: None,
            screen: Screen::default(),
        };
        let said =
            "Kept line, maybe already sent: check lead, colead panes (prefix H) before Enter";
        let banner = Effect::Print(said.to_owned());
        assert_eq!(
            term.take(&console, Reading::Owner),
            [Effect::Paste(true), banner.clone()]
        );
        assert_eq!(term.input.line().as_deref(), Some("to lead> kept"));
        assert_eq!(
            term.take(&console, Reading::Owner),
            [],
            "an owner stays one"
        );
        assert_eq!(
            term.input.line().as_deref(),
            Some("to lead> kept"),
            "restored once"
        );
        let _ = term.take(&console, Reading::NotOwner("owned elsewhere".to_owned()));
        let accepting = Effect::Print("accepting input".to_owned());
        let again = [Effect::Paste(true), accepting, banner];
        assert_eq!(term.take(&console, Reading::Owner), again);
        assert_eq!(term.input.line().as_deref(), Some("to lead> kept"));
    }

    /// A terminal-less `Term` over a rig's lead pair.
    fn bare_term(tag: &str) -> (Rig, crate::console::Console, Term) {
        let rig = Rig::new(tag);
        let meta =
            format!("session_id={ID}\nlayout=lead-pair\nseat.main=lead\nseat.worker.0=colead\n");
        std::fs::write(rig.0.join("s/meta"), meta).unwrap();
        let console = rig.console();
        let pair = console.seats().and_then(pair_of).unwrap();
        let input = Input::new(pair.iter().map(|seat| seat.name.clone()).collect());
        let (reads, screen) = (Reads(None), Screen::default());
        let term = Term {
            root: None,
            recovery: crate::console::submit::Recovery::default(),
            input,
            pair,
            reads,
            clipboard: None,
            clip: None,
            server: None,
            me: None,
            screen,
        };
        (rig, console, term)
    }

    #[test]
    fn an_unreadable_role_census_does_not_change_the_known_target() {
        let (rig, console, mut term) = bare_term("term-role-census");
        let sessions = rig.0.join("sessions");
        let role = sessions.join("s");
        std::fs::create_dir_all(&role).unwrap();
        let path = rig.0.join("orchestrator.config");
        let meta = format!("meta_agent=true\nlocal_config={}\n", path.display());
        std::fs::write(role.join("meta"), meta).unwrap();
        term.root = Some(rig.0.clone());
        let expected = super::Target::Orchestrator("s".into());
        assert_eq!(term.refresh_targets(&console), None);
        assert_eq!(term.input.target(), Some(&expected));

        std::fs::create_dir(sessions.join("unreadable")).unwrap();
        assert!(crate::settings_menu::role_holder(&rig.0).is_err());
        assert_eq!(term.refresh_targets(&console), None);
        assert_eq!(term.input.target(), Some(&expected));

        std::fs::remove_dir(sessions.join("unreadable")).unwrap();
        std::fs::write(role.join("meta"), b"session=s\n").unwrap();
        assert_eq!(
            term.refresh_targets(&console),
            Some(Effect::Print("Target: to s".into()))
        );
    }

    #[test]
    fn the_pane_is_read_only_while_a_composer_is_taken_or_on_screen() {
        let (_rig, console, mut term) = bare_term("term-live");
        let calls = std::cell::Cell::new(0);
        let read = |_: &Term| {
            calls.set(calls.get() + 1);
            None
        };
        let _ = term.painted("", &[], read);
        assert_eq!(calls.get(), 0, "nothing taken, nothing drawn");
        let _ = term.take(&console, Reading::Owner);
        let _ = term.painted("", &[], read);
        assert_eq!(calls.get(), 1, "taken, not yet drawn");
        let _ = term.take(&console, Reading::NotOwner("elsewhere".to_owned()));
        let _ = term.painted("", &[], read);
        assert_eq!(calls.get(), 2, "no longer taken, still on the screen");
        let _ = term.settle();
        let _ = term.painted("", &[], read);
        assert_eq!(calls.get(), 2, "settled and not taken");
    }

    #[test]
    fn needs_open_first_read_only_draft_reads_pane_size_before_drawing() {
        let (_rig, console, mut term) = bare_term("term-open-first-reader");
        let _ = term.take(&console, Reading::NotOwner("elsewhere".to_owned()));
        let effects = term.input.chunk(b"/open scout", Instant::now());
        assert!(effects.is_empty(), "unfinished draft performs no act");
        assert!(!term.input.taking(), "read-only chat owns no input");
        assert!(term.input.composing(), "read-only draft is visible");
        assert!(!term.screen.drawn(), "this is the first draft paint");
        let calls = std::cell::Cell::new(0);
        let drawn = term.painted("", &[], |_| {
            calls.set(calls.get() + 1);
            Some(crate::tmux::PaneSize {
                width: 12,
                height: 8,
                cursor_y: 0,
            })
        });
        assert_eq!(
            calls.get(),
            1,
            "first read-only draft reads actual pane dimensions"
        );
        assert!(
            drawn.contains("\r\n"),
            "first draft draws more than one row in the narrow pane: {drawn:?}"
        );
    }

    #[test]
    fn draft_copy_outside_tmux_requires_a_terminal_and_writes_once_after_the_composer() {
        const OSC52: &str = "\x1b]52;c;aGVsbG8=\x07";
        let (_rig, console, mut term) = bare_term("term-copy");
        let _ = term.take(&console, Reading::Owner);
        let _ = term.input.chunk(b"hello", Instant::now());

        assert_eq!(term.copy_draft("", true), crate::clipboard::EMPTY_DRAFT);
        assert_eq!(
            term.copy_draft("hello", false),
            "copy failed: this chat has no usable terminal clipboard"
        );
        assert!(term.clip.is_none());

        let said = term.copy_draft("hello", true);
        assert_eq!(said, "sent 1 line to the terminal clipboard - unconfirmed");
        let out = term.paint("", &[Effect::Print(said)]);
        assert!(out.contains("to lead> hello"), "{out:?}");
        assert!(out.ends_with(OSC52), "{out:?}");
        assert_eq!(out.matches(OSC52).count(), 1);
        assert!(!term.paint("", &[]).contains(OSC52));
    }

    #[test]
    fn a_paint_with_no_tmux_answer_assumes_80_by_24_and_a_settle_ends_the_composer() {
        let (_rig, console, mut term) = bare_term("term-paint");
        assert_eq!(term.paint("", &[]), "", "nothing taken, nothing drawn");
        let _ = term.take(&console, Reading::Owner);
        let drawn = "\x1b[?7l\rto lead> \x1b7\x1b8\x1b[?7h";
        assert_eq!(term.paint("", &[]), drawn);
        assert_eq!(term.paint("x\n", &[]), format!("\r\x1b[Jx\n{drawn}"));
        assert_eq!(term.settle(), "\r\n");
        assert_eq!(term.settle(), "");
    }

    #[test]
    fn an_ask_after_the_meta_changed_its_lead_pair_is_refused_and_writes_nothing() {
        let (rig, head) = (
            Rig::new("term-pair"),
            format!("session_id={ID}\nlayout=lead-pair"),
        );
        let meta = |m: &str, c: &str| format!("{head}\nseat.main={m}\nseat.worker.0={c}\n");
        std::fs::write(rig.0.join("s/meta"), meta("lead", "colead")).unwrap();
        let mut console = rig.console();
        let (store, journal) = (crate::store::open(&console.dir), b"{\"ts\":\"x\"}\n");
        std::fs::write(rig.0.join("s/events.jsonl"), journal).unwrap();
        store.publish_console_draft(b"an earlier draft").unwrap();
        let pair = console.seats().and_then(pair_of).unwrap();
        let (input, reads, server, me) = (Input::default(), Reads(None), None, None);
        let screen = Screen::default();
        let mut term = Term {
            root: None,
            recovery: crate::console::submit::Recovery::default(),
            input,
            pair,
            reads,
            clipboard: None,
            clip: None,
            server,
            me,
            screen,
        };
        let changed = "the lead pair changed since this chat opened - restart this chat";
        for (main, colead, why) in [
            ("lead", "other", changed),
            ("colead", "lead", changed),
            ("lead", "%3", "the worker.0 seat is not an agent name"),
            ("lead", "colead", "tmux did not answer who owns the input"),
        ] {
            std::fs::write(rig.0.join("s/meta"), meta(main, colead)).unwrap();
            let said = term.ask(&mut console, b"hi", "lead", "hi".to_owned());
            assert_eq!(
                said,
                Effect::Print(format!("refused: {why}")),
                "{main} {colead}"
            );
        }
        let (draft, kept) = (store.console_draft().unwrap(), b"an earlier draft".to_vec());
        assert_eq!(
            draft,
            crate::store::SourceRead::Ready(kept),
            "the draft is untouched"
        );
        assert_eq!(store.container(), journal.to_vec(), "no ask was recorded");
        let deadline = Instant::now() + Duration::from_millis(20);
        assert_eq!(
            term.wait(&mut console, deadline),
            None,
            "a quiet terminal says nothing"
        );
        assert!(Instant::now() >= deadline, "and says it at its deadline");
    }

    /// The follow loop shows a typed character when it reads it, not with the
    /// next journal pass.
    #[test]
    fn a_typed_character_is_painted_before_the_next_pass() {
        /// The terminal and its typist in one: the first flush types the
        /// character, so it waits for the loop before the loop waits for it,
        /// and the first composer that shows it types `/quit`.
        struct Screenful {
            frame: Vec<u8>,
            keys: std::sync::mpsc::SyncSender<(Instant, Vec<u8>)>,
            typed: Option<Instant>,
            painted: Option<Duration>,
        }
        const SHOWN: &str = "to lead> %\x1b7";
        const PASS: Duration = Duration::from_secs(crate::board::follow::POLL_SECS);
        impl std::io::Write for Screenful {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.frame.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                let frame = String::from_utf8_lossy(&std::mem::take(&mut self.frame)).into_owned();
                let Some(typed) = self.typed else {
                    assert!(!frame.contains(SHOWN), "nothing was typed yet: {frame:?}");
                    let now = *self.typed.insert(Instant::now());
                    self.keys.try_send((now, b"%".to_vec())).unwrap();
                    return Ok(());
                };
                if self.painted.is_none() && frame.contains(SHOWN) {
                    self.painted = Some(typed.elapsed());
                    let quit = b"\x7f/quit\r".to_vec();
                    self.keys.try_send((Instant::now(), quit)).unwrap();
                } else if typed.elapsed() > PASS * 4 {
                    // A loop that never shows it or never leaves ends here.
                    return Err(std::io::ErrorKind::BrokenPipe.into());
                }
                Ok(())
            }
        }
        let (rig, mut console, mut term) = bare_term("term-typed");
        let seats = "layout=lead-pair\nseat.main=lead\nseat.worker.0=colead\n";
        let meta = format!("schema=2\nsession_id={ID}\n{seats}");
        std::fs::write(rig.0.join("s/meta"), meta).unwrap();
        let _ = term.take(&console, Reading::Owner);
        let (keys, reads) = sync_channel(1);
        term.reads = Reads(Some(reads));
        let mut screen = Screenful {
            frame: Vec::new(),
            keys,
            typed: None,
            painted: None,
        };
        let (out, err) = (&mut screen, &mut std::io::sink());
        let left = crate::console::pump(&mut console, Some(&mut term), true, out, err);
        let painted = screen.painted.expect("the composer showed the character");
        assert!(
            painted < PASS,
            "the typed character waited for the next pass: {painted:?}"
        );
        assert_eq!(left.unwrap(), 0, "/quit ends the chat");
    }

    #[test]
    fn only_slots_and_names_make_it_the_same_lead_pair() {
        let seat = |slot: &str, name: &str, profile: Option<&str>| Seat {
            slot: slot.to_owned(),
            name: name.to_owned(),
            profile: profile.map(str::to_owned),
        };
        let opened = [
            seat("main", "lead", Some("fable5")),
            seat("worker.0", "colead", Some("sol61x")),
        ];
        let now = |seats: Vec<Seat>| still(&opened, Ok(seats));
        let reseated = vec![
            seat("main", "lead", Some("opus55x")),
            seat("worker.0", "colead", None),
        ];
        assert_eq!(now(reseated), Ok(()), "a profile is not routing identity");
        let changed =
            Err("the lead pair changed since this chat opened - restart this chat".to_owned());
        let (lead, colead) = (opened[0].clone(), opened[1].clone());
        let renamed_main = vec![
            seat("main", "other", lead.profile.as_deref()),
            colead.clone(),
        ];
        let renamed_worker = vec![
            lead.clone(),
            seat("worker.0", "other", colead.profile.as_deref()),
        ];
        let swapped = vec![
            seat("main", "colead", lead.profile.as_deref()),
            seat("worker.0", "lead", colead.profile.as_deref()),
        ];
        let added = vec![
            lead.clone(),
            colead.clone(),
            seat("worker.1", "third", None),
        ];
        for (what, seats) in [
            ("a renamed main seat", renamed_main),
            ("a renamed colead", renamed_worker),
            ("names swapped between slots", swapped),
            ("a seat removed", vec![lead.clone()]),
            ("a seat added", added),
        ] {
            assert_eq!(now(seats), changed, "{what}");
        }
    }

    #[test]
    fn an_ask_after_a_reseat_clears_the_pair_check_and_stops_only_at_ownership() {
        let (rig, head) = (
            Rig::new("term-reseat"),
            format!("session_id={ID}\nlayout=lead-pair"),
        );
        let meta = |m: &str, c: &str| {
            format!(
                "{head}\nseat.main=lead\nprofile.main={m}\nseat.worker.0=colead\nprofile.worker.0={c}\n"
            )
        };
        std::fs::write(rig.0.join("s/meta"), meta("fable5", "sol61x")).unwrap();
        let mut console = rig.console();
        let pair = console.seats().and_then(pair_of).unwrap();
        assert_eq!(
            pair[0].profile.as_deref(),
            Some("fable5"),
            "profile rows parse"
        );
        let mut term = Term {
            root: None,
            recovery: crate::console::submit::Recovery::default(),
            input: Input::default(),
            pair,
            reads: Reads(None),
            clipboard: None,
            clip: None,
            server: None,
            me: None,
            screen: Screen::default(),
        };
        for (main, colead) in [
            ("opus55x", "sol61x"),
            ("fable5", "luna6m"),
            ("opus55x", "luna6m"),
        ] {
            std::fs::write(rig.0.join("s/meta"), meta(main, colead)).unwrap();
            let said = term.ask(&mut console, b"hi", "lead", "hi".to_owned());
            let stops = "refused: tmux did not answer who owns the input";
            assert_eq!(said, Effect::Print(stops.to_owned()), "{main} {colead}");
        }
    }

    #[test]
    fn a_fatal_follow_pass_prints_held_outcomes_before_exiting() {
        let (_rig, mut console, mut term) = bare_term("term-fatal-hold");
        console.printed.outcome("id", "sent id".to_owned());
        std::fs::write(
            console.dir.join("meta"),
            "session_id=0199c0de-bbbb-4890-abcd-ef0123456789\n",
        )
        .unwrap();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code =
            crate::console::pump(&mut console, Some(&mut term), true, &mut out, &mut err).unwrap();
        assert_eq!(code, crate::EXIT_UNAVAILABLE);
        assert_eq!(out, b"sent id\n", "fatal exit never drops a held outcome");
        assert!(
            String::from_utf8(err)
                .unwrap()
                .contains("no longer follows")
        );
    }

    /// appcue R2 frozen acceptance: the refusal names the recorded holder's place,
    /// else says it is unknown.
    use crate::console::Console;
    use crate::store::{SessionStore as Store, open};
    use std::fs::File;
    fn scratch() -> std::path::PathBuf {
        let dir = std::path::PathBuf::from(format!("/tmp/ae-cue-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
    fn refused(console: &Console) -> String {
        let Err(said) = super::lease(console) else {
            panic!("lease unheld")
        };
        said
    }
    #[test]
    fn refusal_names_the_holder_or_says_unknown_byte_exact() {
        let dir = scratch();
        let console = Console::bound("api".into(), dir.clone(), "uuid".into());
        let store = open(&dir);
        let mut held = store.console_writer().unwrap();
        let note = |held: &mut File, bytes: &[u8]| Store::console_writer_note(held, bytes).unwrap();
        let at = "an ae app is writing to api (held at alpha:2)";
        let unknown = "an ae app is writing to api (holder unknown)";
        note(&mut held, b"1 alpha 2\n");
        assert_eq!(refused(&console), at);
        note(&mut held, b"");
        assert_eq!(refused(&console), unknown);
        note(&mut held, &[b'x'; 161]);
        assert_eq!(refused(&console), unknown);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Frozen independent acceptance: tgchat-nav, OpenAI GPT-6.1-Sol.
    // Install byte-identically inside src/l5_ui/console/term.rs::tests.
    fn nav_external_rig(tag: &str) -> Rig {
        let rig = Rig::new(tag);
        std::fs::write(
                rig.0.join("s/meta"),
                format!("schema=2\nsession_id={ID}\nlayout=lead-pair\nseat.main=lead\nseat.worker.0=colead\ntmux_server_kind=socket\ntmux_server=/tmp/ae-nav-never-opened.sock\n"),
            ).unwrap();
        rig
    }

    #[test]
    fn a_forward_keeps_its_mark_above_the_route_and_quote() {
        let rig = nav_external_rig("external-forward");
        let dir = rig.0.join("s");
        let pair = vec!["lead".to_owned(), "colead".to_owned()];
        let ask = super::External {
            dir: &dir,
            session: "s",
            session_id: ID,
            pair: &pair,
            seat: None,
            forwarded: true,
            body: "phone question".to_owned(),
            minted: (crate::time::Timestamp::from_epoch(1_792_141_200), 77),
        };
        let standing = || super::Standing {
            takes: vec![crate::app::route::Take::Yes, crate::app::route::Take::Yes],
            quota: vec![Some(86.0), Some(60.0)],
        };
        super::submit_external_with(ask, standing, |carry| {
            assert_eq!(
                carry.body(),
                "Forwarded or sent through a bot, not the owner's own words:\n(routed to you: lead quota 86%)\n> phone question"
            );
            String::new()
        })
        .unwrap();
    }

    #[test]
    fn nav_production_external_submit_uses_normal_colead_route_and_replays_recorded_update() {
        let rig = nav_external_rig("nav-external-co-route");
        let dir = rig.0.join("s");
        let pair = vec!["lead".to_owned(), "colead".to_owned()];
        let store = crate::store::open(&dir);
        let _interactive_writer = store.console_writer().unwrap();
        store.publish_console_draft(b"app draft remains").unwrap();
        let external = || super::External {
            dir: &dir,
            session: "s",
            session_id: ID,
            pair: &pair,
            seat: None,
            forwarded: false,
            body: "phone question".to_owned(),
            minted: (crate::time::Timestamp::from_epoch(1_792_141_200), 77),
        };
        let standing = || super::Standing {
            takes: vec![crate::app::route::Take::Yes, crate::app::route::Take::Yes],
            quota: vec![Some(86.0), Some(60.0)],
        };
        let first = super::submit_external_with(external(), standing, |carry| {
                assert_eq!(carry.seat(), "colead", "external path bypassed normal pair chooser");
                assert_eq!(carry.body(), "(routed to you: lead quota 86%)\nphone question");
                assert_eq!(carry.id(), "ae-20261016T090000Z-0000004d");
                let id = carry.id();
                let recorded = format!(
                    r#"{{"ts":"2026-10-16T09:00:00Z","actor":"console:local","action":"ask","target":"colead","ref":"{id}","target_slot":"worker.0","target_session":"s","target_server":"/tmp/ae-nav-never-opened.sock","target_pane":"%2","target_session_uuid":"{ID}","summary":"phone question"}}"#,
                );
                store.append_event(&(recorded + "\n")).unwrap();
                String::new()
            }).unwrap();
        assert!(!first.replayed);
        assert_eq!(first.seat, "colead");
        assert!(matches!(
            first.outcome,
            crate::console::submit::Outcome::Sent(_, _)
        ));
        assert_eq!(
            store.console_draft().unwrap(),
            crate::store::SourceRead::Ready(b"app draft remains".to_vec())
        );
        let before = store.container();
        let replay = super::submit_external_with(external(), standing, |_| {
            panic!("checkpoint-loss replay carried a second ask")
        })
        .unwrap();
        assert!(
            replay.replayed,
            "recorded Telegram update not recognized after fresh Console construction"
        );
        assert_eq!(replay.id, first.id);
        assert_eq!(store.container(), before);
    }

    /// The bridge books its reply watch by the seat named here. A replay therefore names the
    /// recipient that its own record holds, wherever the router would send by then. Update 78
    /// is a later line: it proves that the router switched. Then each ask is replayed.
    #[test]
    fn a_replayed_phone_ask_names_the_seat_its_record_reached() {
        use crate::app::route::Take::{self, No, Yes};
        use crate::deliver::{DeferHeld::Viewed, Delivered, DeliveryVerification, Failure};
        use crate::tracked::{CONSOLE_SINK as ME, EventFields, record_tracked_delivery as record};
        const OUT: Take = No("out of quota");
        const STEPS: [(usize, u64); 5] = [(0, 77), (1, 77), (1, 78), (1, 77), (0, 78)];
        let at = crate::time::Timestamp::from_epoch(1_792_141_200);
        let pair = vec!["lead".to_owned(), "colead".to_owned()];
        let mut said = Vec::new();
        for (tag, takes) in [
            ("same", [[Yes, Yes], [Yes, Yes]]),
            ("lead-out", [[Yes, Yes], [OUT, Yes]]),
            ("lead-back", [[OUT, Yes], [Yes, OUT]]),
        ] {
            let rig = nav_external_rig(&format!("replay-seat-{tag}"));
            let dir = rig.0.join("s");
            said.push(STEPS.map(|(now, update)| {
                let replay = matches!((now, update), (1, 77) | (0, 78));
                let ask = super::External {
                    dir: &dir,
                    session: "s",
                    session_id: ID,
                    pair: &pair,
                    seat: None,
                    forwarded: false,
                    body: "phone question".to_owned(),
                    minted: (at, update),
                };
                let (takes, quota) = (takes[now].to_vec(), vec![None; 2]);
                let standing = || super::Standing { takes, quota };
                let carried = super::submit_external_with(ask, standing, |carry| {
                    assert!(!replay, "{tag}: a second carry of {update}");
                    let (seat, id, text) = (carry.seat(), carry.id(), carry.body());
                    // The product's own writer: first the lead refuses, then the seat takes it.
                    let refused = Err(Failure::Abandoned { held: Viewed });
                    let landed = Ok(Delivered {
                        body_file: "/m/ask.txt".to_owned(),
                        framed: String::new(),
                        verification: DeliveryVerification::Verified,
                    });
                    for (to, delivery, code) in [("lead", refused, 1), (seat, landed, 0)] {
                        let slot = if to == "lead" { "main" } else { "worker.0" };
                        let fields = EventFields {
                            target_session_id: ID,
                            ..EventFields::new(at, ME, "ask", to, id, "", "s", slot, "s", text, "")
                        };
                        let mut err = Vec::new();
                        let wrote = record(&dir, &fields, delivery, None, &mut err).unwrap();
                        assert_eq!((wrote, err.len()), (code, 0), "{tag}: a row was lost");
                    }
                    String::new()
                });
                let carried = carried.unwrap();
                assert_eq!(carried.replayed, replay, "{tag}: {update}");
                carried.seat
            }));
        }
        let want = [
            ["lead"; 5],
            ["lead", "lead", "colead", "lead", "colead"],
            ["colead", "colead", "lead", "colead", "lead"],
        ];
        assert_eq!(said, want, "77, its replay, 78, replay of 77, replay of 78");
    }

    #[test]
    fn nav_production_external_submit_refuses_replaced_session_or_pair_before_carry() {
        let rig = nav_external_rig("nav-external-refused-identity");
        let dir = rig.0.join("s");
        let actual = vec!["lead".to_owned(), "colead".to_owned()];
        let replaced = vec!["lead".to_owned(), "other".to_owned()];
        for (session_id, pair) in [
            ("0199c0de-bbbb-4890-abcd-ef0123456789", &actual),
            (ID, &replaced),
        ] {
            let result = super::submit_external_with(
                super::External {
                    dir: &dir,
                    session: "s",
                    session_id,
                    pair,
                    seat: None,
                    forwarded: false,
                    body: "must not paste".to_owned(),
                    minted: (crate::time::Timestamp::from_epoch(1_792_141_200), 78),
                },
                || super::Standing {
                    takes: vec![crate::app::route::Take::Yes; 2],
                    quota: vec![None; 2],
                },
                |_| panic!("stale session identity reached final delivery"),
            );
            assert!(result.is_err(), "replaced session/pair was accepted");
        }
        assert!(crate::store::open(&dir).container().is_empty());
    }

    #[test]
    fn a_typed_carry_says_what_the_path_wrote_and_what_it_did_to_the_seat() {
        let rig = nav_external_rig("run-typed-says");
        let dir = rig.0.join("s");
        let console = Console::bound("s".to_owned(), dir, ID.to_owned());
        let minted = (crate::time::Timestamp::from_epoch(1_792_141_200), 80);
        // A blank body is refused before anything is recorded or delivered, so
        // the same ask can be carried twice and says the same twice.
        let carry = || super::Carry::minted(&console, "colead", "  ".to_owned(), minted);
        let (said, receipt) = carry().run_typed();
        let (relayed, kept, failed) = carry().run_relayed();
        assert!(
            said.starts_with("ae: ask REFUSED"),
            "the refusal is what the path wrote: {said:?}"
        );
        assert_eq!(said, relayed);
        assert_eq!(receipt, kept);
        assert_eq!(receipt, None, "a delivery that never began has no receipt");
        assert!(failed.is_none(), "a refusal before delivery is no failure");
    }

    #[test]
    fn bang_shell_pure_popup_args_client_argv_and_work_dir_contract() {
        use crate::console::shell::popup_args;
        use crate::inventory::ServerId;
        use crate::meta::Selector;
        use std::path::PathBuf;

        let words = |items: &[&str]| items.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            popup_args(&ServerId::Ambient, "/dev/ttys003", "/w", "git status"),
            Some(words(&[
                "display-popup",
                "-EE",
                "-c",
                "/dev/ttys003",
                "-d",
                "/w",
                "--",
                "git status",
            ]))
        );
        assert_eq!(
            popup_args(
                &ServerId::Selected(Selector::Name("ae-x".to_owned())),
                "/dev/pts/1",
                "/work/dir",
                "-x",
            ),
            Some(words(&[
                "-L",
                "ae-x",
                "display-popup",
                "-EE",
                "-c",
                "/dev/pts/1",
                "-d",
                "/work/dir",
                "--",
                "-x",
            ]))
        );
        assert_eq!(
            popup_args(
                &ServerId::Selected(Selector::Socket(PathBuf::from("/tmp/s.sock"))),
                "/dev/ttys001",
                "/w",
                r"find . -exec rm {} \;",
            ),
            Some(words(&[
                "-S",
                "/tmp/s.sock",
                "display-popup",
                "-EE",
                "-c",
                "/dev/ttys001",
                "-d",
                "/w",
                "--",
                "find . -exec rm {} \\; ",
            ]))
        );
        assert!(
            popup_args(&ServerId::Ambient, "/dev/ttys003", "/w", "printf 'a\tb'").is_some(),
            "tab is permitted in shell line"
        );
        for (client, dir, line) in [
            ("", "/w", "ls"),
            ("-bad", "/w", "ls"),
            ("/dev/tty\n1", "/w", "ls"),
            ("/dev/ttys003", "", "ls"),
            ("/dev/ttys003", "relative/dir", "ls"),
            ("/dev/ttys003", "/tmp/semi;", "ls"),
            ("/dev/ttys003", "/tmp/a\nb", "ls"),
            ("/dev/ttys003", "/tmp/a\tb", "ls"),
            ("/dev/ttys003", "/w", ""),
            ("/dev/ttys003", "/w", "ls\n"),
            ("/dev/ttys003", "/w", "a\rb"),
            ("/dev/ttys003", "/w", "a\x1bb"),
            ("/dev/ttys003", "/w", "a\0b"),
        ] {
            assert_eq!(
                popup_args(&ServerId::Ambient, client, dir, line),
                None,
                "must reject ({client:?}, {dir:?}, {line:?})"
            );
        }
    }

    #[test]
    fn bang_shell_pure_popup_client_shell_argv_and_work_dir_contract() {
        use crate::console::shell::{ShellArgv, popup_client, work_dir};
        use crate::tmux::ObservedClient;

        let client = |name: &str, pane: &str, activity: u64| ObservedClient {
            name: name.to_owned(),
            session: "s".to_owned(),
            pane: pane.to_owned(),
            activity: Some(activity),
        };
        assert_eq!(
            popup_client(&[], "%1"),
            Err("no tmux client is showing this pane".to_owned())
        );
        assert_eq!(
            popup_client(&[client("/dev/ttys001", "%2", 50)], "%1"),
            Err("no tmux client is showing this pane".to_owned())
        );
        assert_eq!(
            popup_client(
                &[
                    client("/dev/ttys001", "%1", 20),
                    client("/dev/ttys002", "%1", 20),
                ],
                "%1",
            ),
            Err("two clients showing this pane were active in the same second".to_owned())
        );
        assert_eq!(
            popup_client(
                &[
                    client("/dev/ttys001", "%1", 10),
                    client("/dev/ttys002", "%1", 25),
                    client("/dev/ttys003", "%2", 99),
                ],
                "%1",
            ),
            Ok("/dev/ttys002".to_owned())
        );

        assert!(ShellArgv::of("git status").is_some());
        assert!(ShellArgv::of("a\tb").is_some());
        for bad in ["", "a\nb", "a\rb", "a\x1bb", "a\0b"] {
            assert!(
                ShellArgv::of(bad).is_none(),
                "ShellArgv must reject {bad:?}"
            );
        }

        assert_eq!(
            work_dir(b"session_id=x\nwork_dir=/tmp/w\n"),
            Ok("/tmp/w".to_owned())
        );
        for missing in [&b"session_id=x\n"[..], &b"session_id=x\nwork_dir=\n"[..]] {
            assert_eq!(
                work_dir(missing),
                Err("the session records no work dir".to_owned())
            );
        }
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test inspects its own fixture files"
    )]
    fn bang_term_shell_refuses_when_unowned_puts_line_back_and_never_touches_events_or_draft() {
        let (rig, mut console, mut term) = bare_term("term-bang-never-recorded");
        let store = crate::store::open(&console.dir);
        let journal = b"{\"ts\":\"x\"}\n";
        std::fs::write(rig.0.join("s/events.jsonl"), journal).unwrap();
        let _ = term.take(&console, Reading::Owner);
        store.publish_console_draft(b"earlier draft").unwrap();
        let (send, reads) = sync_channel(1);
        term.reads = Reads(Some(reads));
        send.send((Instant::now(), b"!echo secret\r".to_vec()))
            .unwrap();

        let got = term.wait(&mut console, Instant::now() + Duration::from_secs(1));
        assert_eq!(
            got,
            Some(vec![Effect::Print(
                "refused: ! echo secret: tmux did not answer who owns the input".to_owned()
            )])
        );
        assert_eq!(
            term.input.draft(),
            "!echo secret",
            "refused ! line put back"
        );
        assert_eq!(
            store.container(),
            journal.to_vec(),
            "events.jsonl untouched"
        );
        assert!(matches!(
            store.memo_source(),
            crate::store::SourceRead::Absent
        ));
        assert_eq!(
            store.console_draft().unwrap(),
            crate::store::SourceRead::Ready(b"earlier draft".to_vec()),
            "console.draft untouched"
        );
        assert!(
            !console.dir.join("messages").exists() && !rig.0.join("telegram").exists(),
            "no message body or Telegram outbox written"
        );
    }
}
