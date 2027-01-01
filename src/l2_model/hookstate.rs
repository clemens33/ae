//! The state that a Claude seat's module records, and the one decision about a seat's state from
//! that record, the session file and the screen. Pure: the reader (`hookfile`) and the watchdog
//! bring the facts. Times are milliseconds since the epoch.

use crate::json::Value;

/// A record larger than this is not read.
pub const RECORD_CAP: usize = 512;
/// A question is one from this age on: a hook of the person can answer it sooner.
pub(crate) const ASK_AFTER_MS: u64 = 2_000;
/// The longest hold of a record that no other source confirms.
const HOLD_MS: u64 = 600_000;

/// What the module last saw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Running,
    Ended,
    Failed,
    Interrupted,
    Refused,
    Asks,
    Compacting,
    Gone,
}

/// The class of a failed turn or of a question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    None,
    Limit,
    Login,
    Api,
    Permission,
    Question,
}

/// One record file: names, ids and times, never text of the conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub n: u64,
    pub pid: u32,
    pub session: String,
    pub prompt: String,
    pub phase: Phase,
    pub class: Class,
    pub at: u64,
}

/// The record in `bytes`, hostile input: exactly its eight keys, each in its range.
#[must_use]
pub fn parse(bytes: &[u8]) -> Option<Record> {
    if bytes.len() > RECORD_CAP {
        return None;
    }
    let value = crate::json::parse(std::str::from_utf8(bytes).ok()?).ok()?;
    let Value::Obj(fields) = &value else {
        return None;
    };
    let number = |key: &str| match value.get(key) {
        Some(Value::Num(n)) => u64::try_from(*n).ok(),
        _ => None,
    };
    (fields.len() == 8 && number("v")? == 1).then_some(())?;
    let session = value.get_str("session")?;
    let prompt = value.get_str("prompt")?;
    let uuid = crate::archive::is_canonical_uuid;
    (uuid(session) && (prompt.is_empty() || uuid(prompt))).then_some(())?;
    let phase = match value.get_str("phase")? {
        "running" => Phase::Running,
        "ended" => Phase::Ended,
        "failed" => Phase::Failed,
        "interrupted" => Phase::Interrupted,
        "refused" => Phase::Refused,
        "asks" => Phase::Asks,
        "compacting" => Phase::Compacting,
        "gone" => Phase::Gone,
        _ => return None,
    };
    let class = match (phase, value.get_str("class")?) {
        (Phase::Failed, "limit") => Class::Limit,
        (Phase::Failed, "login") => Class::Login,
        (Phase::Failed, "api") => Class::Api,
        (Phase::Asks, "permission") => Class::Permission,
        (Phase::Asks, "question") => Class::Question,
        (Phase::Failed | Phase::Asks, _) => return None,
        (_, "") => Class::None,
        _ => return None,
    };
    Some(Record {
        n: number("n")?,
        pid: u32::try_from(number("pid")?).ok().filter(|&pid| pid > 0)?,
        session: session.to_owned(),
        prompt: prompt.to_owned(),
        phase,
        class,
        at: number("at")?,
    })
}

/// What the session file says of its last turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    Running,
    Ended,
    Failed,
}

/// The session file's last deciding row: its turn, that turn's prompt id, its time, the last
/// time the file grew and the class of a failed turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFact {
    pub turn: Turn,
    pub prompt: String,
    pub row_at: u64,
    pub grown_at: u64,
    pub class: Class,
}

/// What this cycle's screen says, in the order of the columns of the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Busy,
    Idle,
    Failed,
    Asks,
    Unknown,
}

/// The decided state of a seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Running,
    Ended,
    Failed,
    Asks,
    Unknown,
}

impl State {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Ended => "ended",
            Self::Failed => "failed",
            Self::Asks => "asks",
            Self::Unknown => "unknown",
        }
    }
}

/// The source that decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Hook,
    File,
    Screen,
    None,
}

impl Source {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hook => "hook",
            Self::File => "file",
            Self::Screen => "screen",
            Self::None => "none",
        }
    }
}

/// One decision. `conflict`: a source says otherwise. `counted`: this call adds one to the
/// counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub state: State,
    pub source: Source,
    pub class: Class,
    pub conflict: bool,
    pub counted: bool,
}

/// What a seat's earlier cycle saw and said.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Memory(Option<(Key, State, Source)>);

/// The conflict is the same while all of these are.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Key {
    launch: String,
    prompt: String,
    hook: Option<State>,
    file: Option<Turn>,
    screen: Screen,
    superseded: bool,
}

/// A state and the source that says it.
type Out = (State, Source);
const RH: Out = (State::Running, Source::Hook);
const EH: Out = (State::Ended, Source::Hook);
const FH: Out = (State::Failed, Source::Hook);
const AH: Out = (State::Asks, Source::Hook);
const RF: Out = (State::Running, Source::File);
const EF: Out = (State::Ended, Source::File);
const FF: Out = (State::Failed, Source::File);
const RS: Out = (State::Running, Source::Screen);
const ES: Out = (State::Ended, Source::Screen);
const FS: Out = (State::Failed, Source::Screen);
const AS: Out = (State::Asks, Source::Screen);
const UN: Out = (State::Unknown, Source::None);

/// One cell of the table.
#[derive(Clone, Copy)]
enum Cell {
    /// No source says otherwise.
    Is(Out),
    /// A source says otherwise.
    Not(Out),
    /// A source says otherwise, and the second answer counts from the second cycle in a row.
    Then(Out, Out),
    /// The second answer counts from [`HOLD_MS`] after the clock of the row; the flag says whether
    /// a source says otherwise.
    Late(bool, Out, Out),
}
use Cell::{Is, Late, Not, Then};

/// The design table: a row for each record and session file ([`row`]), a column for each screen in
/// the order of [`Screen`].
#[rustfmt::skip]
const TABLE: [[Cell; 5]; 14] = [
    // busy        idle                failed        asks    unknown
    [Is(RH),       Then(RH, ES),       Then(RH, FS), Is(AS), Is(RH)],              // hook runs
    [Is(RH),       Late(true, RH, ES), Not(RH),      Is(AS), Is(RH)],              //   file runs
    [Is(RH),       Not(EF),            Not(EF),      Is(AS), Then(RH, EF)],        //   file ended
    [Is(RH),       Not(FF),            Not(FF),      Is(AS), Then(RH, FF)],        //   file failed
    [Then(EH, RS), Is(EH),             Not(EH),      Is(AS), Is(EH)],              // hook ended
    [Then(EH, RS), Not(EH),            Not(EH),      Is(AS), Not(EH)],             //   file failed
    [Then(FH, RS), Is(FH),             Is(FH),       Is(AS), Is(FH)],              // hook failed
    [Then(FH, RS), Not(FH),            Not(FH),      Is(AS), Not(FH)],             //   file ended
    [Then(AH, RS), Then(AH, ES),       Then(AH, FS), Is(AH), Late(false, AH, UN)], // hook asks
    [Then(AH, RS), Then(AH, ES),       Then(AH, FS), Is(AH), Late(true, AH, UN)],  //   turn over
    [Is(RS),       Is(ES),             Is(FS),       Is(AS), Is(UN)],              // screen alone
    [Is(RF),       Then(RF, ES),       Then(RF, FS), Is(AS), Is(RF)],              // file runs
    [Then(EF, RS), Is(EF),             Not(EF),      Is(AS), Is(EF)],              // file ended
    [Then(FF, RS), Is(FF),             Is(FF),       Is(AS), Is(FF)],              // file failed
];

/// The row of [`TABLE`] for the state of a record and the turn of a session file.
const fn row(hook: Option<State>, file: Option<Turn>) -> usize {
    match (hook, file) {
        (Some(State::Running), None) => 0,
        (Some(State::Running), Some(Turn::Running)) => 1,
        (Some(State::Running), Some(Turn::Ended)) => 2,
        (Some(State::Running), Some(Turn::Failed)) => 3,
        (Some(State::Ended), Some(Turn::Failed)) => 5,
        (Some(State::Ended), _) => 4,
        (Some(State::Failed), Some(Turn::Ended)) => 7,
        (Some(State::Failed), _) => 6,
        (Some(State::Asks), Some(Turn::Ended | Turn::Failed)) => 9,
        (Some(State::Asks), _) => 8,
        (None | Some(State::Unknown), None) => 10,
        (None | Some(State::Unknown), Some(Turn::Running)) => 11,
        (None | Some(State::Unknown), Some(Turn::Ended)) => 12,
        (None | Some(State::Unknown), Some(Turn::Failed)) => 13,
    }
}

/// What a record says at `now`: nothing once the client is gone, and a question only from an age
/// on, sooner while the screen shows it.
fn state_of(record: &Record, screen: Screen, now: u64) -> Option<State> {
    match record.phase {
        Phase::Running | Phase::Compacting => Some(State::Running),
        Phase::Ended | Phase::Interrupted | Phase::Refused => Some(State::Ended),
        Phase::Failed => Some(State::Failed),
        Phase::Asks => (screen == Screen::Asks || now.saturating_sub(record.at) >= ASK_AFTER_MS)
            .then_some(State::Asks),
        Phase::Gone => None,
    }
}

/// The row of the session file that counts: while the client of a record is there, a row of an
/// older turn says nothing of the turn that the record names.
fn of_turn<'a>(file: Option<&'a FileFact>, hook: Option<&Record>) -> Option<&'a FileFact> {
    let held = hook.filter(|record| record.phase != Phase::Gone);
    file.filter(|row| held.is_none_or(|r| row.prompt == r.prompt || row.row_at > r.at))
}

/// The highest source that [`decide`] heard.
#[must_use]
pub fn heard(
    hook: Option<&Record>,
    file: Option<&FileFact>,
    screen: Screen,
    now: u64,
) -> Option<Source> {
    if hook.is_some_and(|record| state_of(record, screen, now).is_some()) {
        Some(Source::Hook)
    } else if of_turn(file, hook).is_some() {
        Some(Source::File)
    } else {
        (screen != Screen::Unknown).then_some(Source::Screen)
    }
}

/// A comparable observation, independent of which source wins. Launch and prompt stay in memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pair {
    launch: String,
    prompt: String,
    pub source: Source,
    pub word: &'static str,
    pub screen: &'static str,
    pub conflict: bool,
}

impl Memory {
    /// Take the inputs of the early decision before the watchdog can deliver a new turn.
    pub(crate) fn pair(self, rollout: Option<FileFact>) -> Option<Pair> {
        let (key, ..) = self.0?;
        // An ordinary title allows observation even where a hold needs a matching title.
        let (file, prompt) = rollout.map_or((key.file, key.prompt), |r| (Some(r.turn), r.prompt));
        let (state, source) = match (key.hook, file) {
            (Some(state), _) => (state, Source::Hook),
            (_, Some(Turn::Running)) => RF,
            (_, Some(Turn::Ended)) => EF,
            (_, Some(Turn::Failed)) => FF,
            _ => return None,
        };
        let (screen, seen) = match key.screen {
            Screen::Busy => ("busy", State::Running),
            Screen::Idle => ("idle", State::Ended),
            Screen::Failed => ("failed", State::Failed),
            // A question can coexist with a running turn.
            Screen::Asks if state == State::Asks => ("asks", State::Asks),
            Screen::Asks | Screen::Unknown => return None,
        };
        Some(Pair {
            launch: key.launch,
            prompt,
            source,
            word: state.as_str(),
            screen,
            conflict: state != seen && (state, seen) != (State::Failed, State::Ended),
        })
    }
}

/// Decide the state of the seat that `launch` runs. `hook` is a record that the reader bound to
/// the seat.
#[must_use]
pub fn decide(
    launch: &str,
    hook: Option<&Record>,
    file: Option<&FileFact>,
    screen: Screen,
    now: u64,
    memory: &mut Memory,
) -> Verdict {
    let said = hook.and_then(|record| state_of(record, screen, now));
    // A newer turn of the file drops the record.
    let file = of_turn(file, hook);
    let superseded = said.is_some()
        && hook
            .zip(file)
            .is_some_and(|(record, row)| row.prompt != record.prompt);
    let said = said.filter(|_| !superseded);
    let turn = file.map(|row| row.turn);
    let prompt = match (hook, file) {
        (Some(record), _) if !superseded => record.prompt.clone(),
        (_, Some(row)) => row.prompt.clone(),
        _ => String::new(),
    };
    let key = Key {
        launch: launch.to_owned(),
        prompt,
        hook: said,
        file: turn,
        screen,
        superseded,
    };
    let seen = memory.0.as_ref().filter(|(held, ..)| *held == key);
    // A question holds from its time, a running turn from the last growth of its file.
    let since = match (said, hook, file) {
        (Some(State::Asks), Some(record), _) => record.at,
        (_, _, Some(row)) => row.grown_at,
        _ => 0,
    };
    let late = now.saturating_sub(since) >= HOLD_MS;
    let (first, disputed, next) = match TABLE[row(said, turn)][screen as usize] {
        Is(out) => (out, false, None),
        Not(out) => (out, true, None),
        Then(out, next) => (out, true, seen.map(|_| next)),
        Late(disputed, out, next) => (out, disputed, late.then_some(next)),
    };
    let (state, source) = next.unwrap_or(first);
    let counted = seen.is_none_or(|(_, was, by)| (*was, *by) != (state, source));
    memory.0 = Some((key, state, source));
    let class = match (source, state) {
        (Source::Hook, State::Failed | State::Asks) => {
            hook.map_or(Class::None, |record| record.class)
        }
        (Source::File, State::Failed) => file.map_or(Class::None, |row| row.class),
        _ => Class::None,
    };
    Verdict {
        state,
        source,
        class,
        conflict: disputed || superseded || next.is_some(),
        counted,
    }
}

/// What the watchdog must not paste into a seat now: nothing, no turn of work, or anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Held {
    #[default]
    Free,
    Work,
    All,
}

/// The longest hold of an ended turn under a busy screen, which is a background job.
const JOB_HOLD_MS: u64 = 3_600_000;

/// What the verdict `state` holds at `now`. Running holds while the record or the file moved within
/// [`HOLD_MS`], a busy screen or not: a hung API looks busy too.
#[must_use]
pub fn held(
    state: State,
    hook: Option<&Record>,
    file: Option<&FileFact>,
    screen: Screen,
    now: u64,
) -> Held {
    if state == State::Asks {
        return Held::All;
    }
    let within = |at: u64, span: u64| now.saturating_sub(at) <= span;
    let moved = hook.map(|r| r.at).max(file.map(|r| r.grown_at));
    let running = state == State::Running && moved.is_some_and(|at| within(at, HOLD_MS));
    // The end of the last turn: as the record says, unless the file holds a newer turn.
    let row = of_turn(file, hook);
    let record = hook.filter(|record| row.is_none_or(|row| row.prompt == record.prompt));
    let ended = match record {
        Some(r) => (state_of(r, screen, now) == Some(State::Ended)).then_some(r.at),
        None => row.filter(|r| r.turn == Turn::Ended).map(|r| r.row_at),
    };
    let job = screen == Screen::Busy && ended.is_some_and(|at| within(at, JOB_HOLD_MS));
    if running || job {
        Held::Work
    } else {
        Held::Free
    }
}

#[cfg(test)]
#[path = "hookstate_spec.rs"]
mod spec;
